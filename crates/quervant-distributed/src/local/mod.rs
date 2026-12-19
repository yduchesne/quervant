//! D05-B2 bounded local lifecycle ownership.
//!
//! This module owns exactly one reviewable concern: the admission, reservation,
//! cancellation, settlement and cleanup of one bounded local lifecycle
//! operation on one node. It is crate-private because production proof
//! acquisition does not exist in D05-B2: no public constructor accepts an
//! [`Assignment`], a [`ControlView`], a D03 report or caller-supplied booleans
//! as readiness. D05-C/F and G2 wire the real lease/workspace/activation
//! sources; until then only the controlled native test fixture implements
//! [`LocalProofSource`].
//!
//! One owner is bound at construction to one validated D05-B [`CapacityEntry`]
//! (profile, immutable share, host and private workspace identity) and to the
//! roster's single logical/native cluster identity. It therefore cannot donate
//! capacity from an absent node: every share stays reserved in the fixed
//! cluster total.
//!
//! The lifecycle is a finite, supervisor-owned state machine:
//!
//! ```text
//! trusted proof -> queued -> opening -> active -> retiring -> released
//!                      \-> cancelled/deadline/cleanup-pending -> released
//! ```
//!
//! * Queue entries, opening, active and retiring handles, model pins and owned
//!   cleanup all carry the exact [`Assignment`] plus a checked monotone local
//!   `u64` generation. Duplicate or stale input never installs and never
//!   releases another operation.
//! * A new admission revalidates the supplied proof, folds every owned physical
//!   charge once (at most sixteen reader plus eight writer records), and asks
//!   D05-B [`CapacityRoster::prepare`] plus
//!   [`PreparedCapacity::open_eligibility`] before reserving a slot, memory and
//!   workspace. An unchanged observation performs no charge scan and no task.
//! * Opening a reader holds one bootstrap gate; either role holds one shared
//!   materialization gate. Only those temporary gates are released when the
//!   open task actually settles. The role slot, memory and workspace charge is
//!   retained until settlement, the last model pin and verified cleanup.
//! * Opening, drain, revocation and shutdown close new admission immediately.
//!   A new model pin or explicit store scope additionally requires open
//!   admission and one fresh exact assignment proof at its own commitment.
//!   An opening is cancelled at its own 120-second deadline, while a drain keeps
//!   already admitted work until the earlier applicable opening deadline or the
//!   30-second grace expiry. Explicit cancellation, proof loss and shutdown
//!   cancel immediately. No timeout, unwind or future drop asserts task
//!   termination or refunds an unresolved reservation.
//! * Every scoped store call owns a guard from invocation to actual provider
//!   settlement. Its absolute deadline is the earlier of the operation's phase
//!   boundary and the observed lease, and the final logical dispatch rechecks
//!   that bound for PUT, GET, HEAD and DELETE. The GET commit acquires the owner
//!   lock and then the credit lock and only then samples the deadline, so a
//!   contended credit wait cannot debit or dispatch past the bound. A call
//!   dropped after dispatch retains its charge and provider capacity and
//!   quarantines admission; owner drop fences surviving scopes.
//! * Any observed loss of the bound node's proof is a lifecycle event, not a
//!   mere refusal: every retained record is fenced (liveness false, token
//!   cancelled, admission closed) before the typed refusal returns, so an
//!   already issued scope cannot dispatch afterwards. Exact desired or
//!   placement removal retires only its own record, and a foreign invalid
//!   assignment changes no owned work.
//! * A failed or unwound cleanup quarantines node admission and keeps the
//!   charge. A returned failure may be retried; an uncertain unwind may not,
//!   and a clean owned cleanup releases exactly once. Quarantine is derived from
//!   every retained record, so clearing one failure can never reopen admission
//!   while another unresolved charge remains.
//!
//! There is no production start route, durable state, physical Core reader or
//! writer, publication authority or RPC here. An installed model handle is a
//! reserved future handle, never physical readiness or a D03 `Released` report.
//! Real lease freshness, provider cancellation after process loss, actual
//! reader/writer cleanup, physical disk quotas and cross-process workspace
//! exclusivity remain deferred to D05-C/F/G2.

mod reader;
mod store;
mod writer;

#[cfg(test)]
pub(crate) use writer::{
    CoreStage, LocalWriterTarget, WriterOperationError, WriterOperationOutcome,
};

#[cfg(test)]
#[path = "../../tests/support/reader_real.rs"]
mod reader_real;
#[cfg(test)]
mod reader_tests;
#[cfg(test)]
mod tests;
#[cfg(test)]
#[path = "../../tests/support/writer_real.rs"]
mod writer_real;
#[cfg(test)]
mod writer_tests;

#[cfg(test)]
pub(crate) mod test_wait {
    use std::sync::mpsc;
    use std::time::Duration;

    use super::{LocalOperationId, LocalOwner};

    pub(crate) const LOCAL_WAIT_BOUND: Duration = Duration::from_secs(10);

    /// One absolute real-clock deadline that also wakes under paused Tokio
    /// time. Dropping it cancels the watchdog thread before its deadline.
    pub(crate) struct Deadline {
        expired: tokio::sync::oneshot::Receiver<()>,
        cancel: Option<mpsc::Sender<()>>,
    }

    impl Deadline {
        pub(crate) fn new(limit: Duration) -> Self {
            let deadline = std::time::Instant::now() + limit;
            let (expired_tx, expired) = tokio::sync::oneshot::channel();
            let (cancel_tx, cancel_rx) = mpsc::channel::<()>();
            std::thread::spawn(move || {
                let remaining = deadline.saturating_duration_since(std::time::Instant::now());
                if cancel_rx.recv_timeout(remaining).is_err() {
                    let _ = expired_tx.send(());
                }
            });
            Self {
                expired,
                cancel: Some(cancel_tx),
            }
        }

        pub(crate) async fn expired(&mut self) {
            let _ = (&mut self.expired).await;
        }
    }

    impl Drop for Deadline {
        fn drop(&mut self) {
            if let Some(cancel) = self.cancel.take() {
                let _ = cancel.send(());
            }
        }
    }

    /// Abort-on-drop ownership for one spawned test task. Ordinary failure
    /// paths explicitly abort and reap before panicking; unexpected unwinding
    /// still requests cancellation during Drop.
    pub(crate) struct OwnedTask<T> {
        handle: Option<tokio::task::JoinHandle<T>>,
    }

    impl<T> OwnedTask<T> {
        pub(crate) fn new(handle: tokio::task::JoinHandle<T>) -> Self {
            Self {
                handle: Some(handle),
            }
        }

        pub(crate) fn handle_mut(&mut self) -> &mut tokio::task::JoinHandle<T> {
            self.handle
                .as_mut()
                .expect("owned task handle remains available until completion")
        }

        pub(crate) fn is_finished(&self) -> bool {
            self.handle
                .as_ref()
                .is_some_and(tokio::task::JoinHandle::is_finished)
        }
    }

    impl<T> Drop for OwnedTask<T> {
        fn drop(&mut self) {
            if let Some(handle) = self.handle.take() {
                handle.abort();
            }
        }
    }

    /// Bound one exact test stage with a real-clock deadline that still wakes
    /// under paused Tokio time. The deadline starts once and is not reset by
    /// intermediate notifications.
    pub(crate) async fn try_bounded_stage_wait<F: std::future::Future>(
        limit: Duration,
        stage: &str,
        diagnostic: impl FnOnce() -> String,
        future: F,
    ) -> Result<F::Output, String> {
        let mut deadline = Deadline::new(limit);
        let future = future;
        tokio::pin!(future);
        tokio::select! {
            output = &mut future => Ok(output),
            () = deadline.expired() => Err(format!(
                "stage wait timed out after {limit:?}: stage={stage} last_state={}",
                diagnostic()
            )),
        }
    }

    pub(crate) async fn bounded_stage_wait<F: std::future::Future>(
        limit: Duration,
        stage: &str,
        diagnostic: impl FnOnce() -> String,
        future: F,
    ) -> F::Output {
        try_bounded_stage_wait(limit, stage, diagnostic, future)
            .await
            .unwrap_or_else(|error| panic!("{error}"))
    }

    /// Wait for one exact stage arrival while selecting against premature
    /// completion of the same owned future and one real-clock deadline.
    pub(crate) async fn try_stage_arrival<F>(
        limit: Duration,
        stage: &str,
        diagnostic: impl FnOnce() -> String,
        mut arrived: tokio::sync::oneshot::Receiver<()>,
        future: F,
    ) -> Result<(), String>
    where
        F: std::future::Future,
        F::Output: std::fmt::Debug,
    {
        let mut deadline = Deadline::new(limit);
        let future = future;
        tokio::pin!(future);
        tokio::select! {
            biased;
            completion = &mut future => Err(format!(
                "stage completed before arrival: stage={stage} completion={completion:?} last_state={}",
                diagnostic()
            )),
            arrived = &mut arrived => match arrived {
                Ok(()) => Ok(()),
                Err(_) => Err(format!(
                    "stage arrival sender lost: stage={stage} last_state={}",
                    diagnostic()
                )),
            },
            () = deadline.expired() => Err(format!(
                "stage wait timed out after {limit:?}: stage={stage} last_state={}",
                diagnostic()
            )),
        }
    }

    pub(crate) async fn abort_and_reap_stage_task<T: Send + 'static>(
        handle: &mut tokio::task::JoinHandle<T>,
        limit: Duration,
        stage: &str,
        diagnostic: impl FnOnce() -> String,
    ) {
        handle.abort();
        let mut deadline = Deadline::new(limit);
        tokio::select! {
            outcome = &mut *handle => match outcome {
                Err(error) if error.is_cancelled() => {}
                Err(error) => panic!(
                    "{stage}: checked abort join failed: {error:?} last_state={}",
                    diagnostic()
                ),
                Ok(_) => panic!(
                    "{stage}: expected an aborted stage task but it completed last_state={}",
                    diagnostic()
                ),
            },
            () = deadline.expired() => panic!(
                "{stage}: aborted stage task did not terminate within {limit:?} last_state={}",
                diagnostic()
            ),
        }
    }

    pub(crate) async fn wait_settled(
        owner: &LocalOwner,
        id: LocalOperationId,
        limit: Duration,
    ) -> Result<(), String> {
        wait_settled_with(owner, id, limit, || {}).await
    }

    pub(crate) async fn wait_settled_hooked<F: FnOnce()>(
        owner: &LocalOwner,
        id: LocalOperationId,
        limit: Duration,
        before_await: F,
    ) -> Result<(), String> {
        wait_settled_with(owner, id, limit, before_await).await
    }

    async fn wait_settled_with<F: FnOnce()>(
        owner: &LocalOwner,
        id: LocalOperationId,
        limit: Duration,
        before_await: F,
    ) -> Result<(), String> {
        let mut before_await = Some(before_await);
        let mut deadline = Deadline::new(limit);
        loop {
            let notified = owner.inner.settled.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            match owner.operation(id) {
                None => return Ok(()),
                Some(record) if record.settled => return Ok(()),
                Some(_) => {}
            }
            if let Some(hook) = before_await.take() {
                hook();
            }
            tokio::select! {
                biased;
                () = deadline.expired() => {
                    let record = owner.operation(id);
                    if record.is_none() || record.is_some_and(|record| record.settled) {
                        return Ok(());
                    }
                    let snapshot = owner.snapshot();
                    return Err(format!(
                        "wait_settled timed out after {limit:?}: operation={id:?} expected=settled last_record={record:?} last_owner_snapshot={snapshot:?}"
                    ));
                }
                () = notified => {}
            }
        }
    }

    pub(crate) async fn wait_released(
        owner: &LocalOwner,
        id: LocalOperationId,
        limit: Duration,
    ) -> Result<(), String> {
        let mut deadline = Deadline::new(limit);
        loop {
            let notified = owner.inner.released.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            if owner.operation(id).is_none() {
                return Ok(());
            }
            tokio::select! {
                biased;
                () = deadline.expired() => {
                    let record = owner.operation(id);
                    if record.is_none() {
                        return Ok(());
                    }
                    let snapshot = owner.snapshot();
                    return Err(format!(
                        "wait_released timed out after {limit:?}: operation={id:?} expected=released last_record={record:?} last_owner_snapshot={snapshot:?}"
                    ));
                }
                () = notified => {}
            }
        }
    }

    pub(crate) async fn wait_records(
        owner: &LocalOwner,
        expected: usize,
        limit: Duration,
    ) -> Result<(), String> {
        let mut deadline = Deadline::new(limit);
        loop {
            let settled = owner.inner.settled.notified();
            let released = owner.inner.released.notified();
            tokio::pin!(settled);
            tokio::pin!(released);
            settled.as_mut().enable();
            released.as_mut().enable();
            let snapshot = owner.snapshot();
            if snapshot.records == expected {
                return Ok(());
            }
            tokio::select! {
                biased;
                () = deadline.expired() => {
                    let snapshot = owner.snapshot();
                    if snapshot.records == expected {
                        return Ok(());
                    }
                    return Err(format!(
                        "wait_records timed out after {limit:?}: operation=records expected={expected} last_owner_snapshot={snapshot:?}"
                    ));
                }
                () = settled => {}
                () = released => {}
            }
        }
    }

    pub(crate) async fn wait_uncertain(
        owner: &LocalOwner,
        id: LocalOperationId,
        limit: Duration,
    ) -> Result<(), String> {
        let mut deadline = Deadline::new(limit);
        loop {
            let settled = owner.inner.settled.notified();
            tokio::pin!(settled);
            settled.as_mut().enable();
            let record = owner.operation(id);
            if record.is_some_and(|record| record.uncertain) {
                return Ok(());
            }
            tokio::select! {
                biased;
                () = deadline.expired() => {
                    let record = owner.operation(id);
                    if record.is_some_and(|record| record.uncertain) {
                        return Ok(());
                    }
                    let snapshot = owner.snapshot();
                    return Err(format!(
                        "wait_operation_uncertain timed out after {limit:?}: operation={id:?} expected=uncertain last_record={record:?} last_owner_snapshot={snapshot:?}"
                    ));
                }
                () = settled => {}
            }
        }
    }
}

use std::collections::VecDeque;
use std::fmt;
use std::future::Future;
use std::panic::AssertUnwindSafe;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, Weak};
use std::time::Duration;

use futures::FutureExt;
use quervant_objectstore::ObjectStoreError;
use tokio::sync::Notify;
use tokio::task::JoinHandle;
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;

use crate::capacity::{
    CapacityDenial, CapacityEntry, CapacityRoster, ChargePhase, EffectiveCapacity, NodeShare,
    NodeUsage, PhysicalCharge, PhysicalRole, charge_usage,
};
use crate::catalog::{ClusterId, LogicalShardId};
use crate::control::types::{CORE_FORMAT_MAJOR, CORE_FORMAT_MINOR};
use crate::control::{
    Assignment, AssignmentRole, ControlError, ControlView, Incarnation, NodeId, NodeMode,
    NodeProfile, NodeStatus, PlacementPolicy, ReaderMode,
};

pub(crate) use reader::RecoveryDomain;
#[cfg(test)]
pub(crate) use reader::TransitionProbes;
#[allow(unused_imports)]
pub(crate) use reader::{
    GuardedReaderAuthority, InProcessReaderProbe, LocalReaderTarget, ReaderAuthority, ReaderConfig,
    ReaderError, ReaderEvidence, ReaderLifecycle, ReaderObservation, ReaderPin,
};
pub(crate) use store::{ScopeRenewal, ScopedObjectStore, StoreGate, StoreScope};
#[allow(unused_imports)]
pub(crate) use writer::{
    GuardedWriterAuthority, WriterAuthority, WriterAuthorityFailure, WriterConfig, WriterError,
    WriterEvidence, WriterLifecycle, WriterObservation, WriterPublicationTransport,
    WriterWorkGuard,
};

/// Maximum retained reader records (matches the D05-B reader ceiling).
pub(crate) const MAX_READER_RECORDS: usize = 16;
/// Maximum retained writer records (matches the D05-B writer ceiling).
pub(crate) const MAX_WRITER_RECORDS: usize = 8;
/// Maximum retained local operation records.
pub(crate) const MAX_LOCAL_RECORDS: usize = MAX_READER_RECORDS + MAX_WRITER_RECORDS;
/// The bounded physical open deadline.
pub(crate) const OPEN_DEADLINE: Duration = Duration::from_secs(120);
/// The bounded graceful drain interval.
pub(crate) const DRAIN_INTERVAL: Duration = Duration::from_secs(30);

// ---------------------------------------------------------------------------
// Identity, proof and typed outcomes.
// ---------------------------------------------------------------------------

/// The opaque deterministic identity of one local target within an assignment.
///
/// D05-C supplies the complete target digest (frozen schema/routing plus the
/// selected committed descriptor or the validated empty target). D05-B2 itself
/// never interprets it: it only distinguishes targets so two different
/// selections for the same assignment cannot be coalesced by mistake.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) struct OperationTarget([u8; 32]);

impl OperationTarget {
    /// Construct one checked opaque target identity.
    pub(crate) const fn from_bytes(bytes: [u8; 32]) -> Self {
        Self(bytes)
    }

    /// The exact opaque bytes, for diagnostics and equality.
    pub(crate) const fn as_bytes(self) -> [u8; 32] {
        self.0
    }
}

impl fmt::Debug for OperationTarget {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_tuple("OperationTarget")
            .field(&self.0)
            .finish()
    }
}

/// One checked monotone local operation identity.
///
/// The assignment embeds the exact cluster, index, shard, role, node,
/// incarnation and assignment revision. The generation is allocated only by a
/// successful admission and is never reused or wrapped.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) struct LocalOperationId {
    assignment: Assignment,
    generation: u64,
}

impl LocalOperationId {
    /// The exact assignment this operation belongs to.
    pub(crate) const fn assignment(self) -> Assignment {
        self.assignment
    }

    /// The checked nonzero local operation generation.
    pub(crate) const fn generation(self) -> u64 {
        self.generation
    }

    /// Build one exact operation identity from a validated assignment and a
    /// nonzero local generation.
    pub(crate) fn for_assignment(assignment: Assignment, generation: u64) -> Option<Self> {
        (generation != 0).then_some(Self {
            assignment,
            generation,
        })
    }

    /// Build one exact operation identity for a crate test fixture only.
    #[cfg(test)]
    pub(crate) fn test_operation(
        assignment: Assignment,
        generation: u64,
    ) -> crate::control::ControlResult<Self> {
        Self::for_assignment(assignment, generation).ok_or(ControlError::InvalidInput)
    }
}

impl fmt::Debug for LocalOperationId {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("LocalOperationId")
            .field("shard", &self.assignment.shard())
            .field("role", &self.assignment.role())
            .field("node", &self.assignment.node_id())
            .field("generation", &self.generation)
            .finish()
    }
}

/// Why a supplied proof could not support an admission or activation.
///
/// No variant carries a lease token, provider detail or credential.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum ProofFailure {
    /// The proof source is unavailable or uncertain.
    SourceUnavailable,
    /// The observed catalog cluster/native identity is not the bound one.
    WrongCluster,
    /// The bound node is absent from the observed view.
    UnknownNode,
    /// The observed profile no longer matches the immutable configuration.
    ProfileMismatch,
    /// The view does not contain the exact desired assignment.
    NotDesired,
    /// The observed assignment names another node.
    WrongNode,
    /// No live lease proof exists.
    LeaseMissing,
    /// The lease proof has expired.
    LeaseExpired,
    /// The lease proof belongs to another node or incarnation.
    LeaseMismatch,
    /// The node is not enabled, live or observed.
    NodeNotLive,
    /// The durable and live incarnations disagree.
    IncarnationChanged,
    /// The live advertisement does not contain a configured role.
    RoleNotAdvertised,
    /// The live advertisement does not match the current Core format.
    FormatMismatch,
    /// The managed index or shard placement is absent from the view.
    UnknownPlacement,
}

impl fmt::Display for ProofFailure {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::SourceUnavailable => "local proof source unavailable",
            Self::WrongCluster => "proof cluster mismatch",
            Self::UnknownNode => "proof node absent",
            Self::ProfileMismatch => "proof profile mismatch",
            Self::NotDesired => "assignment not currently desired",
            Self::WrongNode => "assignment names another node",
            Self::LeaseMissing => "local lease proof missing",
            Self::LeaseExpired => "local lease proof expired",
            Self::LeaseMismatch => "local lease proof mismatch",
            Self::NodeNotLive => "node not live",
            Self::IncarnationChanged => "node incarnation changed",
            Self::RoleNotAdvertised => "role not advertised",
            Self::FormatMismatch => "core format mismatch",
            Self::UnknownPlacement => "index or shard placement absent",
        })
    }
}

/// A local lease proof supplied only by the controlled proof seam.
///
/// The value is deliberately constructible only by the test fixture in
/// D05-B2; there is no public or production constructor. It binds one exact
/// node incarnation to a bounded absolute expiry. Possessing it is necessary
/// but never sufficient: the owner also requires the matching desired
/// assignment, live membership and configuration agreement.
#[derive(Clone, Copy, Debug)]
pub(crate) struct LocalLeaseProof {
    node: NodeId,
    incarnation: Incarnation,
    valid_until: Instant,
}

impl LocalLeaseProof {
    /// Controlled fixture construction (no production issuer exists in B2).
    #[cfg(test)]
    pub(crate) fn fixture(node: NodeId, incarnation: Incarnation, valid_until: Instant) -> Self {
        Self::observed(node, incarnation, valid_until)
    }

    /// Bind one proof already derived from a guarded node session.
    ///
    /// This is crate-private specifically so a caller cannot fabricate a lease:
    /// the D05-C guarded authority mints it from the exact held session validity
    /// returned by the checked etcd observation. It does not mint authority on
    /// its own.
    pub(crate) const fn observed(
        node: NodeId,
        incarnation: Incarnation,
        valid_until: Instant,
    ) -> Self {
        Self {
            node,
            incarnation,
            valid_until,
        }
    }

    fn matches(self, assignment: Assignment) -> bool {
        self.node == assignment.node_id() && self.incarnation == assignment.incarnation()
    }

    fn is_fresh(self, now: Instant) -> bool {
        now < self.valid_until
    }

    /// The observed absolute lease expiry used to bound active I/O scopes.
    pub(crate) const fn valid_until(self) -> Instant {
        self.valid_until
    }
}

/// One bounded observation from the trusted local proof source.
///
/// The desired list is the exact set of assignments the control plane currently
/// wants on this node. It is observed separately from the view so a
/// contradictory view/desire pair fails closed instead of being reconciled
/// away.
#[derive(Clone)]
pub(crate) struct ProofSnapshot {
    view: Arc<ControlView>,
    desired: Arc<[Assignment]>,
    lease: Option<LocalLeaseProof>,
}

impl ProofSnapshot {
    pub(crate) fn new(
        view: Arc<ControlView>,
        desired: Arc<[Assignment]>,
        lease: Option<LocalLeaseProof>,
    ) -> Self {
        Self {
            view,
            desired,
            lease,
        }
    }

    pub(crate) fn view(&self) -> &ControlView {
        &self.view
    }

    pub(crate) fn desired(&self) -> &[Assignment] {
        &self.desired
    }

    pub(crate) fn lease(&self) -> Option<LocalLeaseProof> {
        self.lease
    }
}

/// The private admission-proof seam.
///
/// D05-B2 ships no production implementation: only the controlled native test
/// fixture supplies a snapshot. A source failure can therefore never become a
/// positive readiness claim.
pub(crate) trait LocalProofSource: Send + Sync {
    /// Observe the current view, desired assignments and local lease proof.
    fn observe(&self) -> Result<ProofSnapshot, ProofFailure>;
}

/// One shared guarded-node proof owner used by both the reader and writer
/// authority adapters of a single production Search Node host.
///
/// Both adapters share one `Arc<tokio::sync::Mutex<NodeAgent>>` and one
/// completed snapshot source, so one host has exactly one membership session
/// and one proof observation cache. The synchronous view remains bounded and
/// every lifecycle boundary still performs its own fresh async observation.
pub(crate) struct NodeProofShare {
    agent: Arc<tokio::sync::Mutex<crate::control::NodeAgent>>,
    completed: Mutex<Option<ProofSnapshot>>,
}

impl NodeProofShare {
    pub(crate) fn new(agent: crate::control::NodeAgent) -> Self {
        Self {
            agent: Arc::new(tokio::sync::Mutex::new(agent)),
            completed: Mutex::new(None),
        }
    }

    pub(crate) fn agent(&self) -> Arc<tokio::sync::Mutex<crate::control::NodeAgent>> {
        Arc::clone(&self.agent)
    }

    pub(crate) fn clear_completed(&self) {
        if let Ok(mut completed) = self.completed.lock() {
            *completed = None;
        }
    }

    pub(crate) fn completed(&self) -> Result<ProofSnapshot, ProofFailure> {
        let completed = self
            .completed
            .lock()
            .map_err(|_| ProofFailure::SourceUnavailable)?;
        completed.clone().ok_or(ProofFailure::SourceUnavailable)
    }

    pub(crate) fn store_completed(&self, snapshot: ProofSnapshot) -> Result<(), ProofFailure> {
        *self
            .completed
            .lock()
            .map_err(|_| ProofFailure::SourceUnavailable)? = Some(snapshot);
        Ok(())
    }
}

/// The closed local lifecycle failure set.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum LocalError {
    /// The supplied proof does not support admission or activation.
    Unproven(ProofFailure),
    /// D05-B refused the candidate for the precise reason.
    Capacity(CapacityDenial),
    /// D05-B preparation or eligibility arithmetic failed closed.
    CapacityConfig(ControlError),
    /// The finite queue or role record bound is full.
    QueueFull,
    /// New admission is closed by drain, shutdown or lost proof.
    AdmissionClosed,
    /// The named operation still owns unresolved physical cleanup.
    CleanupPending(LocalOperationId),
    /// The monotone local generation is exhausted.
    GenerationExhausted,
    /// The identity is not an owned operation.
    UnknownOperation,
    /// The configuration cannot be applied (missing runtime or invalid charge).
    InvalidConfiguration,
    /// The operation was cancelled by an applicable deadline.
    Deadline(LocalOperationId),
    /// The operation was cancelled explicitly.
    Cancelled(LocalOperationId),
    /// A stale generation or replaced record was observed.
    Stale(LocalOperationId),
}

impl fmt::Display for LocalError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unproven(reason) => write!(formatter, "local admission unproven: {reason}"),
            Self::Capacity(reason) => write!(formatter, "local admission capacity: {reason}"),
            Self::CapacityConfig(error) => {
                write!(formatter, "local capacity configuration: {error}")
            }
            Self::QueueFull => formatter.write_str("local lifecycle queue full"),
            Self::AdmissionClosed => formatter.write_str("local admission closed"),
            Self::CleanupPending(id) => write!(formatter, "cleanup pending for {id:?}"),
            Self::GenerationExhausted => {
                formatter.write_str("local operation generation exhausted")
            }
            Self::UnknownOperation => formatter.write_str("unknown local operation"),
            Self::InvalidConfiguration => formatter.write_str("invalid local configuration"),
            Self::Deadline(id) => write!(formatter, "local operation deadline for {id:?}"),
            Self::Cancelled(id) => write!(formatter, "local operation cancelled for {id:?}"),
            Self::Stale(id) => write!(formatter, "stale local operation {id:?}"),
        }
    }
}

impl std::error::Error for LocalError {}

/// One verified cleanup failure. The reason is not retained: admission is
/// quarantined and the same owned callback may be retried.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) struct CleanupFailure;

/// The outcome of one queued admission observation.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum AdmitOutcome {
    /// A new generation and queue entry were allocated.
    Admitted(LocalOperationId),
    /// An identical unresolved operation already owns this assignment.
    Coalesced(LocalOperationId),
}

/// The outcome of one closing event.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum DrainOutcome {
    /// Every owned operation was released.
    Complete,
    /// Physical work, a pin or verified cleanup is still unresolved.
    Pending {
        /// Retained operation records.
        outstanding: u32,
        /// Whether a failed cleanup currently quarantines admission.
        cleanup_pending: bool,
    },
}

/// One deterministic reconciliation summary. Duplicate events produce an empty
/// report and perform no new task or charge scan.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct ReconcileReport {
    /// The proof source itself failed.
    pub(crate) proof_failed: bool,
    /// New admission was closed by this observation.
    pub(crate) admission_closed: bool,
    /// Operations cooperatively cancelled by this observation.
    pub(crate) cancelled: u32,
    /// Operations cancelled by an applicable deadline.
    pub(crate) deadlines: u32,
    /// Operations released after settlement, pins and cleanup.
    pub(crate) released: u32,
    /// Records still retaining charges.
    pub(crate) pending: u32,
    /// Admission is quarantined by a failed cleanup.
    pub(crate) cleanup_pending: bool,
}

/// One bounded usage snapshot in the D05-B units.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Usage {
    reader_slots: u64,
    writer_slots: u64,
    bootstrap_slots: u64,
    materialization_slots: u64,
    memory_mib: u64,
    workspace_mib: u64,
}

impl Usage {
    fn from_node_usage(usage: NodeUsage) -> Self {
        Self {
            reader_slots: usage.reader_slots(),
            writer_slots: usage.writer_slots(),
            bootstrap_slots: usage.bootstrap_slots(),
            materialization_slots: usage.materialization_slots(),
            memory_mib: usage.memory_mib(),
            workspace_mib: usage.workspace_mib(),
        }
    }

    fn max_with(&mut self, other: Self) {
        self.reader_slots = self.reader_slots.max(other.reader_slots);
        self.writer_slots = self.writer_slots.max(other.writer_slots);
        self.bootstrap_slots = self.bootstrap_slots.max(other.bootstrap_slots);
        self.materialization_slots = self.materialization_slots.max(other.materialization_slots);
        self.memory_mib = self.memory_mib.max(other.memory_mib);
        self.workspace_mib = self.workspace_mib.max(other.workspace_mib);
    }

    pub(crate) const fn reader_slots(self) -> u64 {
        self.reader_slots
    }

    pub(crate) const fn writer_slots(self) -> u64 {
        self.writer_slots
    }

    pub(crate) const fn bootstrap_slots(self) -> u64 {
        self.bootstrap_slots
    }

    pub(crate) const fn materialization_slots(self) -> u64 {
        self.materialization_slots
    }

    pub(crate) const fn memory_mib(self) -> u64 {
        self.memory_mib
    }

    pub(crate) const fn workspace_mib(self) -> u64 {
        self.workspace_mib
    }
}

/// One explicit owner observation. Producing it scans the bounded records; it
/// is never used by an idle reconcile tick.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct OwnerSnapshot {
    pub(crate) records: usize,
    pub(crate) queued: usize,
    pub(crate) unsettled_tasks: usize,
    pub(crate) pins: u32,
    pub(crate) predispatch_calls: u32,
    pub(crate) active_calls: u32,
    pub(crate) tasks_started: u64,
    pub(crate) charge_scans: u64,
    pub(crate) released: u64,
    pub(crate) peak: Usage,
    pub(crate) held: Usage,
    pub(crate) admission_closed: bool,
    pub(crate) cleanup_pending: bool,
}

/// The explicit lifecycle phase of one owned operation.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Phase {
    Queued,
    Opening,
    Active,
    Retiring,
}

/// The typed terminal intent recorded for one operation.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum OperationOutcome {
    Installed,
    Cancelled,
    Deadline,
    ProofRejected,
    OpenFailed,
    CleanupPending,
}

/// One bounded operation observation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct OperationSnapshot {
    pub(crate) generation: u64,
    pub(crate) phase: Phase,
    pub(crate) pins: u32,
    pub(crate) calls_waiting: u32,
    pub(crate) calls_active: u32,
    pub(crate) uncertain: bool,
    pub(crate) settled: bool,
    pub(crate) cleanup_done: bool,
    pub(crate) outcome: Option<OperationOutcome>,
    /// The complete local target identity once a target-aware lifecycle bound
    /// it, or `None` for an ordinary B2 operation or a provisional reader
    /// reservation that has not selected its target yet.
    pub(crate) target: Option<OperationTarget>,
}

impl OperationSnapshot {
    /// Whether the operation still retains a physical charge.
    pub(crate) fn charged(&self) -> bool {
        self.phase != Phase::Queued
    }
}

/// The future returned by an opening task body.
pub(crate) type OpenFuture = Pin<Box<dyn Future<Output = OpenOutcome> + Send + 'static>>;

/// The result of one supervised open attempt.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum OpenOutcome {
    /// The attempt reached the point where installation may be considered.
    Opened,
    /// The attempt failed and will be cleaned up.
    Failed,
}

type CleanupRunner = Box<dyn FnMut() -> Result<(), CleanupFailure> + Send + 'static>;

/// One owned opening attempt: its supervised body and its owned cleanup.
pub(crate) struct OpenWork {
    body: Box<dyn FnOnce(OperationScope) -> OpenFuture + Send + 'static>,
    cleanup: CleanupRunner,
}

impl OpenWork {
    pub(crate) fn new(
        body: Box<dyn FnOnce(OperationScope) -> OpenFuture + Send + 'static>,
        cleanup: CleanupRunner,
    ) -> Self {
        Self { body, cleanup }
    }
}

/// The admission context handed to one supervised opening task.
///
/// Only [`LocalOwner::dispatch_next`] constructs this value, so the scoped
/// data-store wrapper is reachable only from an admitted operation.
pub(crate) struct OperationScope {
    owner: Arc<OwnerInner>,
    id: LocalOperationId,
    cancellation: CancellationToken,
    live: Arc<AtomicBool>,
    gate: Arc<StoreGate>,
    deadline: Instant,
}

impl OperationScope {
    /// The exact owned operation identity.
    pub(crate) fn id(&self) -> LocalOperationId {
        self.id
    }

    /// The cooperative cancellation token.
    pub(crate) fn cancellation(&self) -> &CancellationToken {
        &self.cancellation
    }

    /// Whether this operation has already been cancelled.
    pub(crate) fn is_cancelled(&self) -> bool {
        self.cancellation.is_cancelled() || !self.live.load(Ordering::Acquire)
    }

    /// The bounded absolute open deadline.
    pub(crate) fn deadline(&self) -> Instant {
        self.deadline
    }

    /// Whether the owning supervisor has been dropped.
    pub(crate) fn owner_alive(&self) -> bool {
        self.owner.is_alive()
    }

    /// Wrap one supplied store with this operation's node-wide bounds.
    pub(crate) fn store<S: quervant_objectstore::ObjectStore>(
        &self,
        inner: Arc<S>,
    ) -> ScopedObjectStore<S> {
        self.store_scope().wrap(inner)
    }

    /// Wrap one supplied store with a renewable operation scope and its
    /// private renewal handle.
    pub(crate) fn store_renewable<S: quervant_objectstore::ObjectStore>(
        &self,
        inner: Arc<S>,
    ) -> (ScopedObjectStore<S>, ScopeRenewal) {
        self.store_scope().wrap_renewable(inner)
    }

    fn store_scope(&self) -> StoreScope {
        StoreScope::new(
            Arc::clone(&self.owner),
            self.id,
            Arc::clone(&self.gate),
            self.cancellation.clone(),
            Arc::clone(&self.live),
            self.deadline,
        )
    }
}

/// One retained model pin.
///
/// Dropping the guard releases the pin and drives owned cleanup/release when
/// every other condition already holds. A pin never confers proof or authority.
pub(crate) struct PinGuard {
    inner: Arc<OwnerInner>,
    id: LocalOperationId,
}

impl PinGuard {
    /// The pinned operation identity.
    pub(crate) const fn id(&self) -> LocalOperationId {
        self.id
    }
}

impl fmt::Debug for PinGuard {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("PinGuard")
            .field("id", &self.id)
            .finish()
    }
}

impl Drop for PinGuard {
    fn drop(&mut self) {
        self.inner.release_pin(self.id);
    }
}

// ---------------------------------------------------------------------------
// Owned state.
// ---------------------------------------------------------------------------

#[cfg(test)]
#[derive(Clone)]
pub(crate) struct LifecycleWatch {
    inner: Arc<LifecycleWatchInner>,
}

#[cfg(test)]
struct LifecycleWatchInner {
    state: Mutex<LifecycleWatchState>,
    changed: Notify,
}

#[cfg(test)]
#[derive(Default)]
struct LifecycleWatchState {
    cancelled_at: Option<Instant>,
    released_at: Option<Instant>,
    hold_notifications: bool,
    pending_notification: bool,
}

#[cfg(test)]
impl LifecycleWatch {
    fn new() -> Self {
        Self {
            inner: Arc::new(LifecycleWatchInner {
                state: Mutex::new(LifecycleWatchState::default()),
                changed: Notify::new(),
            }),
        }
    }

    fn record_cancellation(&self, at: Instant) {
        let notify = {
            let mut state = self.inner.state.lock().expect("lifecycle watch lock");
            if state.cancelled_at.is_some() {
                return;
            }
            state.cancelled_at = Some(at);
            if state.hold_notifications {
                state.pending_notification = true;
                false
            } else {
                true
            }
        };
        if notify {
            self.inner.changed.notify_waiters();
        }
    }

    fn record_release(&self, at: Instant) {
        let notify = {
            let mut state = self.inner.state.lock().expect("lifecycle watch lock");
            if state.released_at.is_some() {
                return;
            }
            state.released_at = Some(at);
            if state.hold_notifications {
                state.pending_notification = true;
                false
            } else {
                true
            }
        };
        if notify {
            self.inner.changed.notify_waiters();
        }
    }

    pub(crate) fn cancelled_at(&self) -> Option<Instant> {
        self.inner
            .state
            .lock()
            .expect("lifecycle watch lock")
            .cancelled_at
    }

    pub(crate) fn released_at(&self) -> Option<Instant> {
        self.inner
            .state
            .lock()
            .expect("lifecycle watch lock")
            .released_at
    }

    pub(crate) async fn wait_cancellation(&self) -> Instant {
        loop {
            let notified = self.inner.changed.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            if let Some(at) = self.cancelled_at() {
                return at;
            }
            notified.await;
        }
    }

    pub(crate) async fn wait_release(&self) -> Instant {
        loop {
            let notified = self.inner.changed.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            if let Some(at) = self.released_at() {
                return at;
            }
            notified.await;
        }
    }

    pub(crate) fn hold_notifications(&self) {
        let mut state = self.inner.state.lock().expect("lifecycle watch lock");
        state.hold_notifications = true;
    }

    pub(crate) fn release_notifications(&self) {
        let notify = {
            let mut state = self.inner.state.lock().expect("lifecycle watch lock");
            state.hold_notifications = false;
            std::mem::take(&mut state.pending_notification)
        };
        if notify {
            self.inner.changed.notify_waiters();
        }
    }
}

struct OperationRecord {
    id: LocalOperationId,
    /// The complete local target identity, when the operation was admitted by
    /// a target-aware lifecycle. Ordinary B2 operations leave it absent.
    target: Option<OperationTarget>,
    role: PhysicalRole,
    policy: PlacementPolicy,
    phase: Phase,
    bootstrapping: bool,
    materializing: bool,
    pins: u32,
    /// Calls that registered but have not reached the provider dispatch point.
    calls_waiting: u32,
    /// Calls whose provider future is dispatched but has not settled.
    calls_active: u32,
    /// The provider outcome of a dropped or unwound dispatched call is unknown.
    uncertain: bool,
    /// Active F2 materialization permit holders on this record.
    materialization_reservations: u8,
    /// A released permit held charged until calls settle or the record releases.
    materialization_deferred: bool,
    cancellation: CancellationToken,
    live: Arc<AtomicBool>,
    opening_deadline: Instant,
    /// Whether a reconcile report already counted this operation's deadline.
    deadline_reported: bool,
    settled: bool,
    outcome: Option<OperationOutcome>,
    cleanup: Option<CleanupRunner>,
    cleanup_done: bool,
    cleanup_running: bool,
    task: Option<JoinHandle<()>>,
    #[cfg(test)]
    lifecycle_watch: Option<LifecycleWatch>,
}

impl OperationRecord {
    fn queued(
        id: LocalOperationId,
        role: PhysicalRole,
        policy: PlacementPolicy,
        now: Instant,
    ) -> Self {
        Self::queued_target(id, None, role, policy, now)
    }

    fn queued_target(
        id: LocalOperationId,
        target: Option<OperationTarget>,
        role: PhysicalRole,
        policy: PlacementPolicy,
        now: Instant,
    ) -> Self {
        Self {
            id,
            target,
            role,
            policy,
            phase: Phase::Queued,
            bootstrapping: false,
            materializing: false,
            pins: 0,
            calls_waiting: 0,
            calls_active: 0,
            uncertain: false,
            materialization_reservations: 0,
            materialization_deferred: false,
            cancellation: CancellationToken::new(),
            live: Arc::new(AtomicBool::new(false)),
            opening_deadline: now,
            deadline_reported: false,
            settled: false,
            outcome: None,
            cleanup: None,
            cleanup_done: false,
            cleanup_running: false,
            task: None,
            #[cfg(test)]
            lifecycle_watch: None,
        }
    }

    fn charge(&self, node: NodeId) -> Result<PhysicalCharge, LocalError> {
        let phase = match self.phase {
            Phase::Queued => ChargePhase::Proposed,
            Phase::Opening | Phase::Active => ChargePhase::Active,
            Phase::Retiring => ChargePhase::Retiring,
        };
        let materializing = self.materializing
            || self.materialization_reservations > 0
            || self.materialization_deferred;
        PhysicalCharge::new(
            node,
            self.role,
            self.policy,
            phase,
            self.bootstrapping,
            materializing,
        )
        .map_err(|_| LocalError::InvalidConfiguration)
    }

    /// Close this operation's admission and signal cooperative cancellation.
    fn retire(&mut self) {
        self.live.store(false, Ordering::Release);
        self.cancellation.cancel();
        #[cfg(test)]
        if let Some(watch) = &self.lifecycle_watch {
            watch.record_cancellation(Instant::now());
        }
        self.phase = Phase::Retiring;
    }

    /// Retire this operation with the first terminal reason that applies.
    ///
    /// A previous `Installed` label described a successful activation, not a
    /// retirement, so it is replaced by the actual terminal reason; an already
    /// recorded terminal reason (explicit cancellation, deadline or an earlier
    /// proof rejection) always wins.
    fn retire_with(&mut self, reason: OperationOutcome) {
        self.retire();
        if self.outcome.is_none() || self.outcome == Some(OperationOutcome::Installed) {
            self.outcome = Some(reason);
        }
    }

    /// Whether this record is an unresolved failure that must keep node
    /// admission quarantined until it is independently settled.
    ///
    /// A dropped dispatched call is uncertain, and a returned cleanup failure is
    /// retained as `CleanupPending`. Every such record blocks new admission on
    /// its own; there is no single mutable quarantine identity.
    fn blocks_admission(&self) -> bool {
        self.uncertain || self.outcome == Some(OperationOutcome::CleanupPending)
    }

    /// The opening deadline, shortened by an applicable drain boundary.
    fn opening_boundary(&self, node_deadline: Option<Instant>) -> Instant {
        node_deadline.map_or(self.opening_deadline, |deadline| {
            self.opening_deadline.min(deadline)
        })
    }

    /// The current phase boundary, independent of a previously issued scope.
    fn phase_deadline(&self, node_deadline: Option<Instant>) -> Option<Instant> {
        match self.phase {
            Phase::Opening => Some(self.opening_boundary(node_deadline)),
            Phase::Active => node_deadline,
            Phase::Queued | Phase::Retiring => None,
        }
    }

    /// The single phase-aware due decision for calls and lifecycle scans.
    fn due_outcome(
        &self,
        node_deadline: Option<Instant>,
        now: Instant,
    ) -> Option<OperationOutcome> {
        self.phase_deadline(node_deadline)
            .filter(|deadline| now >= *deadline)
            .map(|_| match self.phase {
                Phase::Opening => OperationOutcome::Deadline,
                Phase::Active => OperationOutcome::Cancelled,
                Phase::Queued | Phase::Retiring => unreachable!("no phase deadline"),
            })
    }

    /// Fence this exact record when its current phase boundary is due. Its
    /// charges remain owned until the usual settlement and cleanup path.
    fn retire_if_due(
        &mut self,
        node_deadline: Option<Instant>,
        now: Instant,
    ) -> Option<OperationOutcome> {
        let outcome = self.due_outcome(node_deadline, now)?;
        self.retire_with(outcome);
        Some(outcome)
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Admission {
    Open,
    Draining(Instant),
    Shutdown,
    Closed,
}

impl Admission {
    const fn is_open(self) -> bool {
        matches!(self, Self::Open)
    }

    const fn deadline(self) -> Option<Instant> {
        match self {
            Self::Draining(deadline) => Some(deadline),
            Self::Open | Self::Shutdown | Self::Closed => None,
        }
    }
}

struct OwnerState {
    admission: Admission,
    /// The first successfully admitted incarnation. This owner's lifetime is
    /// bound to it; a coherent rollover requires a fresh owner.
    lifetime: Option<Incarnation>,
    node_deadline: Option<Instant>,
    next_generation: u64,
    queue: VecDeque<LocalOperationId>,
    records: Vec<OperationRecord>,
    /// Predispatch wrapper invocations across the whole node.
    predispatch_waiting: u32,
    /// The single retained supervision timer, if it has been started.
    timer: Option<JoinHandle<()>>,
    tasks_started: u64,
    charge_scans: u64,
    released: u64,
    peak: Usage,
}

impl OwnerState {
    fn record(&self, id: LocalOperationId) -> Option<&OperationRecord> {
        self.records.iter().find(|record| record.id == id)
    }

    fn record_mut(&mut self, id: LocalOperationId) -> Option<&mut OperationRecord> {
        self.records.iter_mut().find(|record| record.id == id)
    }

    /// Keep admission/quarantine refusal priority while fencing a matching
    /// record whose phase boundary is already due. Closed and shutdown owners
    /// have already cancelled their records; only drain may retain live work.
    fn replay_gate(
        &mut self,
        assignment: Assignment,
        now: Instant,
    ) -> Option<(LocalError, Option<LocalOperationId>)> {
        let refusal = match self.admission {
            Admission::Open => self.quarantine().map(LocalError::CleanupPending),
            Admission::Draining(_) => Some(LocalError::AdmissionClosed),
            Admission::Shutdown | Admission::Closed => {
                return Some((LocalError::AdmissionClosed, None));
            }
        };
        let error = refusal?;
        let node_deadline = self.node_deadline;
        let retired = self.find_assignment(assignment).and_then(|id| {
            self.record_mut(id)
                .and_then(|record| record.retire_if_due(node_deadline, now))
                .map(|_| id)
        });
        Some((error, retired))
    }

    /// Validate one call at the current locked boundary. The boolean on error
    /// identifies a newly retired record whose cleanup must be driven unlocked.
    fn call_record(
        &mut self,
        id: LocalOperationId,
        deadline: Instant,
        now: Instant,
    ) -> Result<&mut OperationRecord, (ObjectStoreError, bool)> {
        let node_deadline = self.node_deadline;
        let Some(record) = self.record_mut(id) else {
            return Err((ObjectStoreError::Cancelled, false));
        };
        if !matches!(record.phase, Phase::Opening | Phase::Active)
            || !record.live.load(Ordering::Acquire)
            || record.cancellation.is_cancelled()
            || record.uncertain
        {
            return Err((ObjectStoreError::Cancelled, false));
        }
        if let Some(outcome) = record.due_outcome(node_deadline, now) {
            // A grace boundary earlier than the issued scope is cancellation;
            // an earlier scope/opening deadline keeps its timeout result.
            let error = if node_deadline.is_some_and(|grace| grace < deadline && now >= grace) {
                ObjectStoreError::Cancelled
            } else if now >= deadline {
                ObjectStoreError::Timeout
            } else {
                ObjectStoreError::Cancelled
            };
            record.retire_with(outcome);
            return Err((error, true));
        }
        if now >= deadline {
            return Err((ObjectStoreError::Timeout, false));
        }
        Ok(record)
    }

    fn find_assignment(&self, assignment: Assignment) -> Option<LocalOperationId> {
        self.records
            .iter()
            .find(|record| record.id.assignment == assignment)
            .map(|record| record.id)
    }

    /// The exact target identity already admitted for one assignment.
    fn find_target(
        &self,
        assignment: Assignment,
        target: OperationTarget,
    ) -> Option<LocalOperationId> {
        self.records
            .iter()
            .find(|record| record.id.assignment == assignment && record.target == Some(target))
            .map(|record| record.id)
    }

    /// The retained operation of one assignment that matches the supplied
    /// scoped target, where `None` selects the target-unknown form.
    fn find_scoped_target(
        &self,
        assignment: Assignment,
        target: Option<OperationTarget>,
    ) -> Option<LocalOperationId> {
        match target {
            Some(target) => self.find_target(assignment, target),
            None => self
                .records
                .iter()
                .find(|record| {
                    record.id.assignment == assignment
                        && record.target.is_none()
                        && record.phase != Phase::Retiring
                })
                .map(|record| record.id),
        }
    }

    fn admission_error(&self) -> Result<(), LocalError> {
        if self.admission.is_open() {
            Ok(())
        } else {
            Err(LocalError::AdmissionClosed)
        }
    }

    fn close_new(&mut self, admission: Admission) -> bool {
        let changed = match (self.admission, admission) {
            (Admission::Open, _)
            | (Admission::Draining(_), Admission::Shutdown | Admission::Closed) => {
                self.admission = admission;
                true
            }
            _ => false,
        };
        if let Some(deadline) = admission.deadline() {
            self.node_deadline = Some(
                self.node_deadline
                    .map_or(deadline, |current| current.min(deadline)),
            );
        }
        changed
    }

    fn discard_queued(&mut self, id: LocalOperationId) {
        self.queue.retain(|queued| *queued != id);
        self.records.retain(|record| record.id != id);
    }

    /// Remove every queued attempt without touching a retained reservation.
    fn discard_all_queued(&mut self) {
        self.records.retain(|record| record.phase != Phase::Queued);
        self.queue.clear();
    }

    /// The first retained record, in stable record order, that must keep new
    /// admission quarantined.
    ///
    /// Quarantine is derived from the bounded retained set on every observation
    /// rather than stored in one scalar: releasing one verified record can never
    /// clear another unresolved charge. The scan touches at most
    /// [`MAX_LOCAL_RECORDS`] records, allocates nothing and performs no remote
    /// I/O; it runs only at admission and control observations, never per
    /// provider call or token.
    fn quarantine(&self) -> Option<LocalOperationId> {
        self.records
            .iter()
            .find(|record| record.blocks_admission())
            .map(|record| record.id)
    }

    fn release(&mut self, id: LocalOperationId) {
        #[cfg(test)]
        let watch = self
            .records
            .iter()
            .find(|record| record.id == id)
            .and_then(|record| record.lifecycle_watch.clone());
        self.records.retain(|record| record.id != id);
        #[cfg(test)]
        if let Some(watch) = watch {
            watch.record_release(Instant::now());
        }
        self.released = self.released.saturating_add(1);
    }

    /// Mark every surviving record's first terminal reason as a proof rejection.
    ///
    /// Queued attempts are already discarded by [`Self::cancel_all`]; retained
    /// reservations keep an earlier cancellation or deadline reason but replace a
    /// success label with the observed proof loss.
    fn mark_proof_rejected(&mut self) {
        for record in &mut self.records {
            record.retire_with(OperationOutcome::ProofRejected);
        }
    }

    /// Cancel every non-queued record and discard every queued record.
    ///
    /// Cancellation is synchronous; physical release still requires the task to
    /// settle and owned cleanup to succeed, and is driven by the caller.
    fn cancel_all(&mut self, report: &mut ReconcileReport) {
        let mut queued = [None; MAX_LOCAL_RECORDS];
        let mut queued_count = 0;
        for record in &mut self.records {
            if record.phase == Phase::Queued {
                queued[queued_count] = Some(record.id);
                queued_count += 1;
                continue;
            }
            let already = record.phase == Phase::Retiring && !record.live.load(Ordering::Acquire);
            if !already {
                report.cancelled = report.cancelled.saturating_add(1);
            }
            record.retire();
        }
        for id in queued[..queued_count].iter().flatten() {
            self.discard_queued(*id);
        }
    }
}

/// The scope of one observed proof loss.
///
/// The classification comes from the observed view, the observed lease and this
/// owner's bound identity, never from an error variant alone: `WrongCluster`,
/// `LeaseMismatch` and `IncarnationChanged` can describe either the bound node's
/// state or a foreign caller's request.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum ProofLoss {
    /// The refused request is not owned work: no retained record changes.
    None,
    /// Only the exact owned assignment lost current desire or placement.
    Exact,
    /// The bound node's whole proof is no longer current, so every retained
    /// record is fenced and this owner cannot reopen.
    Node,
}

/// One observed proof refusal together with the lifecycle loss it establishes.
///
/// The failure is the first caller's established typed reason; the loss is what
/// the owner must apply to its retained records before returning it.
struct ProofRefusal {
    failure: ProofFailure,
    loss: ProofLoss,
}

impl ProofRefusal {
    /// The established typed refusal for the first caller.
    fn into_error(self) -> LocalError {
        LocalError::Unproven(self.failure)
    }
}

struct AdmittedProof {
    view: Arc<ControlView>,
    policy: PlacementPolicy,
    lease_until: Instant,
}

/// The kind of new acquisition that must pass the shared admission gate.
///
/// A pin adds one owned model reference; an explicit scope adds no pin and only
/// borrows the already admitted operation for a bounded interval.
#[derive(Clone, Copy, PartialEq, Eq)]
enum AcquisitionKind {
    /// A retained model pin on an existing handle.
    Pin,
    /// A newly issued explicit scope on an existing handle.
    Scope,
}

impl AcquisitionKind {
    /// The established typed refusal when admission is closed.
    const fn closed(self, id: LocalOperationId) -> LocalError {
        match self {
            Self::Pin => LocalError::AdmissionClosed,
            Self::Scope => LocalError::Cancelled(id),
        }
    }
}

/// One proof-checked acquisition committed under the owner lock.
struct Acquisition {
    phase: Phase,
    opening_boundary: Instant,
    lease_until: Instant,
    committed_at: Instant,
    node_deadline: Option<Instant>,
    cancellation: CancellationToken,
    live: Arc<AtomicBool>,
}

impl fmt::Debug for OwnerInner {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("OwnerInner")
            .field("node", &self.node)
            .field("cluster", &self.cluster)
            .finish_non_exhaustive()
    }
}

/// One retained node-wide materialization permit for an active writer
/// operation. Dropping it releases the permit only when no provider call is
/// unsettled or uncertain; an uncertain record keeps the materialization
/// charge until verified release.
pub(crate) struct MaterializationGuard {
    inner: Arc<OwnerInner>,
    id: LocalOperationId,
    active: bool,
}

impl MaterializationGuard {
    pub(crate) const fn id(&self) -> LocalOperationId {
        self.id
    }
}

impl fmt::Debug for MaterializationGuard {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("MaterializationGuard")
            .field("id", &self.id)
            .finish()
    }
}

impl Drop for MaterializationGuard {
    fn drop(&mut self) {
        if self.active {
            self.active = false;
            self.inner.release_materialization(self.id);
        }
    }
}

struct OwnerInner {
    cluster: ClusterId,
    native: u64,
    entry: CapacityEntry,
    node: NodeId,
    share: NodeShare,
    effective: EffectiveCapacity,
    roster: CapacityRoster,
    proof: Arc<dyn LocalProofSource>,
    gate: Arc<StoreGate>,
    /// The separate supervisor-liveness fence. A surviving scope or guard that
    /// still retains this inner value cannot dispatch after owner drop.
    alive: AtomicBool,
    state: Mutex<OwnerState>,
    settled: Notify,
    released: Notify,
    /// Wakes the retained supervision timer when deadlines change or the owner
    /// is dropped. `notify_one` stores a permit, so no wake can be lost.
    timer_wake: Notify,
    #[cfg(test)]
    reconcile_clock_offset: Mutex<Duration>,
    #[cfg(test)]
    reconcile_before_lock: Mutex<Option<Box<dyn FnOnce() + Send>>>,
    #[cfg(test)]
    reconcile_after_scan: Mutex<Option<Box<dyn FnOnce() + Send>>>,
    #[cfg(test)]
    dispatch_after_capacity: Mutex<Option<Box<dyn FnOnce() + Send>>>,
}

impl OwnerInner {
    fn reconcile_now(&self) -> Instant {
        let now = Instant::now();
        #[cfg(test)]
        let now = now
            + *self
                .reconcile_clock_offset
                .lock()
                .expect("reconcile clock lock");
        now
    }

    #[cfg(test)]
    fn run_reconcile_hook(hook: &Mutex<Option<Box<dyn FnOnce() + Send>>>) {
        if let Some(hook) = hook.lock().expect("reconcile hook lock").take() {
            hook();
        }
    }

    fn lock(&self) -> MutexGuard<'_, OwnerState> {
        self.state.lock().expect("local owner lock")
    }

    fn is_alive(&self) -> bool {
        self.alive.load(Ordering::Acquire)
    }

    fn profile(&self) -> NodeProfile {
        *self.entry.profile()
    }

    /// Check the observed node membership and immutable configuration agreement.
    fn node_failure(&self, snapshot: &ProofSnapshot, now: Instant) -> Result<(), ProofFailure> {
        let view = snapshot.view();
        let catalog = view.catalog_view();
        if catalog.cluster_id() != self.cluster || catalog.native_id() != self.native {
            return Err(ProofFailure::WrongCluster);
        }
        let Some(node) = view
            .nodes()
            .iter()
            .find(|node| node.profile().node_id() == self.node)
        else {
            return Err(ProofFailure::UnknownNode);
        };
        if *node.profile() != self.profile() {
            return Err(ProofFailure::ProfileMismatch);
        }
        if node.mode() != NodeMode::Enabled || node.status() != NodeStatus::Active {
            return Err(ProofFailure::NodeNotLive);
        }
        let Some(live) = node.live_incarnation() else {
            return Err(ProofFailure::NodeNotLive);
        };
        if node.last_incarnation() != Some(live) {
            return Err(ProofFailure::IncarnationChanged);
        }
        let Some(advertisement) = node.advertisement() else {
            return Err(ProofFailure::NodeNotLive);
        };
        let roles = self.profile().roles();
        if (roles.has_reader() && !advertisement.roles().has_reader())
            || (roles.has_writer() && !advertisement.roles().has_writer())
        {
            return Err(ProofFailure::RoleNotAdvertised);
        }
        if advertisement.format_major() != CORE_FORMAT_MAJOR
            || advertisement.format_minor() != CORE_FORMAT_MINOR
        {
            return Err(ProofFailure::FormatMismatch);
        }
        let Some(lease) = snapshot.lease() else {
            return Err(ProofFailure::LeaseMissing);
        };
        if !lease.is_fresh(now) {
            return Err(ProofFailure::LeaseExpired);
        }
        Ok(())
    }

    /// The exact index policy for one desired placement, or `None` when the
    /// view no longer carries the assignment.
    fn placement(view: &ControlView, assignment: Assignment) -> Option<PlacementPolicy> {
        let index = view
            .managed()
            .iter()
            .find(|index| index.index_id() == assignment.shard().index())?;
        let shard = index
            .shards()
            .iter()
            .find(|shard| shard.shard() == assignment.shard())?;
        let desired = match assignment.role() {
            AssignmentRole::Reader => shard.readers().iter().any(|reader| {
                *reader.assignment() == assignment && reader.desired_mode() == ReaderMode::Assign
            }),
            AssignmentRole::WriterIntent => shard.writer() == Some(assignment),
        };
        desired.then(|| index.policy())
    }

    /// Validate one exact assignment against one observed snapshot.
    ///
    /// This is the single admission-proof decision used at admission, queued
    /// dispatch, installation and reconciliation. It checks the bound cluster
    /// and node identity, immutable profile and share, live/last membership, the
    /// exact assignment incarnation, the exact node, the matching fresh lease,
    /// current desire and current placement. A coherent membership rollover that
    /// leaves an old assignment or old lease behind can therefore never admit,
    /// dispatch, install or survive reconciliation.
    fn validate_assignment(
        &self,
        snapshot: &ProofSnapshot,
        assignment: Assignment,
        now: Instant,
    ) -> Result<PlacementPolicy, ProofFailure> {
        self.node_failure(snapshot, now)?;
        if assignment.shard().cluster() != self.cluster {
            return Err(ProofFailure::WrongCluster);
        }
        if assignment.node_id() != self.node {
            return Err(ProofFailure::WrongNode);
        }
        let Some(lease) = snapshot.lease() else {
            return Err(ProofFailure::LeaseMissing);
        };
        if !lease.matches(assignment) {
            return Err(ProofFailure::LeaseMismatch);
        }
        let Some(node) = snapshot
            .view()
            .nodes()
            .iter()
            .find(|node| node.profile().node_id() == self.node)
        else {
            return Err(ProofFailure::UnknownNode);
        };
        let Some(live) = node.live_incarnation() else {
            return Err(ProofFailure::NodeNotLive);
        };
        // The exact assignment incarnation must be the current live AND durable
        // incarnation. A coherent new incarnation invalidates an old assignment
        // even when its old lease is still fresh.
        if live != assignment.incarnation()
            || node.last_incarnation() != Some(assignment.incarnation())
        {
            return Err(ProofFailure::IncarnationChanged);
        }
        if !snapshot.desired().contains(&assignment) {
            return Err(ProofFailure::NotDesired);
        }
        Self::placement(snapshot.view(), assignment).ok_or(ProofFailure::UnknownPlacement)
    }

    /// The single cheap and commit-time decision for one new pin or explicit
    /// scope. The caller holds the owner lock.
    ///
    /// Before the proof observation this refuses unknown, queued, retiring and
    /// already-closed identities without any proof scan. After the observation
    /// it rechecks admission, quarantine, identity, phase, liveness,
    /// cancellation and the opening deadline so a concurrent retirement cannot
    /// authorize a stale acquisition.
    fn check_acquisition(
        &self,
        state: &mut OwnerState,
        id: LocalOperationId,
        kind: AcquisitionKind,
        now: Instant,
    ) -> Result<Instant, (LocalError, bool)> {
        if !self.is_alive() {
            return Err((kind.closed(id), false));
        }
        let node_deadline = state.node_deadline;
        let record = state
            .record_mut(id)
            .ok_or((LocalError::UnknownOperation, false))?;
        match record.phase {
            Phase::Opening | Phase::Active => {}
            Phase::Queued => {
                return Err((
                    match kind {
                        AcquisitionKind::Pin => LocalError::Stale(id),
                        AcquisitionKind::Scope => LocalError::Cancelled(id),
                    },
                    false,
                ));
            }
            Phase::Retiring => return Err((LocalError::Cancelled(id), false)),
        }
        if !record.live.load(Ordering::Acquire)
            || record.cancellation.is_cancelled()
            || record.uncertain
        {
            return Err((LocalError::Cancelled(id), false));
        }
        let due = record.retire_if_due(node_deadline, now);
        let boundary = record.opening_boundary(node_deadline);
        if let Some(outcome) = due {
            // Preserve the preexisting refusal precedence while fencing the
            // observed deadline, even when admission has already closed.
            let error = if !state.admission.is_open() {
                kind.closed(id)
            } else if let Some(pending) = state.quarantine() {
                LocalError::CleanupPending(pending)
            } else if outcome == OperationOutcome::Deadline {
                LocalError::Deadline(id)
            } else {
                LocalError::Cancelled(id)
            };
            return Err((error, true));
        }
        if !state.admission.is_open() {
            return Err((kind.closed(id), false));
        }
        if let Some(pending) = state.quarantine() {
            return Err((LocalError::CleanupPending(pending), false));
        }
        Ok(boundary)
    }

    /// Whether one observed snapshot no longer carries the bound node's whole
    /// proof, relative to this owner's accepted lifetime.
    ///
    /// This is the single node-versus-exact decision used by reconciliation, new
    /// acquisition, replay, queued dispatch and installation. It classifies from
    /// the observed view and lease only, so a foreign caller's `WrongCluster`,
    /// `LeaseMismatch` or `IncarnationChanged` cannot fence healthy owned work.
    fn node_loss(
        &self,
        snapshot: &ProofSnapshot,
        lifetime: Option<Incarnation>,
        now: Instant,
    ) -> bool {
        if self.node_failure(snapshot, now).is_err() {
            return true;
        }
        let Some(live) = snapshot
            .view()
            .nodes()
            .iter()
            .find(|node| node.profile().node_id() == self.node)
            .and_then(|node| node.live_incarnation())
        else {
            return true;
        };
        // A coherent rollover away from the accepted lifetime cannot be
        // reconciled in place: the old owner is fenced and a fresh owner is
        // required for the new incarnation.
        if lifetime.is_some_and(|bound| bound != live) {
            return true;
        }
        // The local lease proof must still name this node's current incarnation.
        // A lease for another node or another incarnation is node-wide loss.
        !snapshot
            .lease()
            .is_some_and(|lease| lease.node == self.node && lease.incarnation == live)
    }

    /// Classify one observed proof refusal for one requested assignment.
    fn classify_loss(
        &self,
        snapshot: &ProofSnapshot,
        assignment: Assignment,
        owned: bool,
        now: Instant,
    ) -> ProofLoss {
        if self.node_loss(snapshot, None, now) {
            return ProofLoss::Node;
        }
        // The bound node's proof is healthy. Only an assignment this owner
        // already accepted can be the exact record that lost desire/placement;
        // anything else is the caller's own identity problem.
        if !owned
            || assignment.shard().cluster() != self.cluster
            || assignment.node_id() != self.node
        {
            return ProofLoss::None;
        }
        let live = snapshot
            .view()
            .nodes()
            .iter()
            .find(|node| node.profile().node_id() == self.node)
            .and_then(|node| node.live_incarnation());
        // An owned record bound to an incarnation the node no longer runs is
        // node-wide rollover loss, not an exact placement change.
        if live != Some(assignment.incarnation())
            || !snapshot
                .lease()
                .is_some_and(|lease| lease.matches(assignment))
        {
            return ProofLoss::Node;
        }
        ProofLoss::Exact
    }

    /// Observe and validate one proof at a checked boundary.
    ///
    /// `owned` states whether the exact assignment is already a retained
    /// operation of this owner, which is what makes an observed loss this
    /// owner's lifecycle event instead of a foreign caller's refusal.
    fn prove(
        &self,
        assignment: Assignment,
        owned: bool,
        now: Instant,
    ) -> Result<AdmittedProof, ProofRefusal> {
        let snapshot = self.proof.observe().map_err(|failure| ProofRefusal {
            failure,
            loss: ProofLoss::Node,
        })?;
        match self.validate_assignment(&snapshot, assignment, now) {
            Ok(policy) => {
                let lease_until = snapshot
                    .lease()
                    .ok_or(ProofRefusal {
                        failure: ProofFailure::LeaseMissing,
                        loss: ProofLoss::Node,
                    })?
                    .valid_until();
                Ok(AdmittedProof {
                    view: Arc::clone(&snapshot.view),
                    policy,
                    lease_until,
                })
            }
            Err(failure) => Err(ProofRefusal {
                failure,
                loss: self.classify_loss(&snapshot, assignment, owned, now),
            }),
        }
    }

    /// Fence owned work for one observed proof loss, then drive eligible release.
    ///
    /// Every affected record's liveness flag is cleared and its token cancelled
    /// under the owner lock before this returns, so a previously issued scope
    /// cannot dispatch after known proof loss. Cleanup callbacks still run outside
    /// the lock and fencing never refunds an old charge.
    fn apply_loss(&self, loss: ProofLoss, assignment: Assignment) {
        if loss == ProofLoss::None {
            return;
        }
        let mut ids = [None; MAX_LOCAL_RECORDS];
        let count = {
            let mut state = self.lock();
            let (fenced, count) = Self::fence_locked(&mut state, loss, assignment);
            ids.copy_from_slice(&fenced);
            count
        };
        for id in ids[..count].iter().flatten() {
            let _ = self.drive_release(*id);
        }
    }

    /// Apply one observed proof loss to the retained records under the caller's
    /// already-held owner lock.
    ///
    /// Returns the identities whose eligible release the caller must drive after
    /// unlocking. A node-wide loss on an owner that never accepted a lifetime and
    /// retains no record is a plain refusal: it changes no state and still
    /// requires a fresh valid observation before any work.
    fn fence_locked(
        state: &mut OwnerState,
        loss: ProofLoss,
        assignment: Assignment,
    ) -> ([Option<LocalOperationId>; MAX_LOCAL_RECORDS], usize) {
        let mut ids = [None; MAX_LOCAL_RECORDS];
        match loss {
            ProofLoss::None => (ids, 0),
            ProofLoss::Exact => {
                let mut count = 0;
                for record in &mut state.records {
                    if record.id.assignment != assignment {
                        continue;
                    }
                    if record.phase == Phase::Queued {
                        continue;
                    }
                    record.retire_with(OperationOutcome::ProofRejected);
                    ids[count] = Some(record.id);
                    count += 1;
                }
                if count == 0 {
                    if let Some(id) = state.find_assignment(assignment) {
                        state.discard_queued(id);
                    }
                    return (ids, 0);
                }
                (ids, count)
            }
            ProofLoss::Node => {
                if state.lifetime.is_none() && state.records.is_empty() {
                    return (ids, 0);
                }
                state.close_new(Admission::Closed);
                let mut report = ReconcileReport::default();
                state.cancel_all(&mut report);
                state.mark_proof_rejected();
                let mut count = 0;
                for record in &state.records {
                    ids[count] = Some(record.id);
                    count += 1;
                }
                (ids, count)
            }
        }
    }

    fn next_generation(&self, state: &mut OwnerState) -> Result<u64, LocalError> {
        let next = state
            .next_generation
            .checked_add(1)
            .ok_or(LocalError::GenerationExhausted)?;
        state.next_generation = next;
        Ok(next)
    }

    /// Release one operation exactly once, after settlement, pins, every owned
    /// store call and verified cleanup. A failed or uncertain cleanup
    /// quarantines admission and keeps the record.
    fn drive_release(&self, id: LocalOperationId) -> Result<(), LocalError> {
        let mut runner = {
            let mut state = self.lock();
            let Some(record) = state.record_mut(id) else {
                return Ok(());
            };
            if record.phase != Phase::Retiring
                || !record.settled
                || record.pins > 0
                || record.calls_waiting > 0
                || record.calls_active > 0
            {
                return Ok(());
            }
            if record.uncertain {
                return Err(LocalError::CleanupPending(id));
            }
            // Exactly one invocation owns the in-flight cleanup. A concurrent
            // retry must not release while the owned callback is still running.
            if record.cleanup_running {
                return Ok(());
            }
            match record.cleanup.take() {
                Some(runner) => {
                    record.cleanup_running = true;
                    runner
                }
                None => {
                    record.cleanup_done = true;
                    state.release(id);
                    drop(state);
                    self.released.notify_waiters();
                    return Ok(());
                }
            }
        };
        // The callback runs outside the owner lock. An unwind is not a verified
        // failure: retain the typed uncertain ownership instead of releasing.
        let result = std::panic::catch_unwind(AssertUnwindSafe(&mut runner));
        let mut state = self.lock();
        let Some(record) = state.record_mut(id) else {
            return Ok(());
        };
        record.cleanup_running = false;
        record.cleanup = Some(runner);
        match result {
            Ok(Ok(())) => {
                record.cleanup_done = true;
                state.release(id);
                drop(state);
                self.released.notify_waiters();
                Ok(())
            }
            Ok(Err(CleanupFailure)) => {
                record.outcome = Some(OperationOutcome::CleanupPending);
                Err(LocalError::CleanupPending(id))
            }
            Err(_panic) => {
                // A callback that unwound may have performed a partial action.
                // Retain its charge and refuse an automatic retry until an
                // independent observer verifies the residual state.
                record.uncertain = true;
                record.outcome = Some(OperationOutcome::CleanupPending);
                Err(LocalError::CleanupPending(id))
            }
        }
    }

    /// Register one predispatch call attempt before any wrapper wait.
    fn begin_call(
        self: &Arc<Self>,
        id: LocalOperationId,
        deadline: Instant,
    ) -> Result<store::CallGuard, ObjectStoreError> {
        let mut state = self.lock();
        let now = Instant::now();
        if !self.is_alive() {
            return Err(ObjectStoreError::Cancelled);
        }
        let waiting = state.predispatch_waiting;
        let record = match state.call_record(id, deadline, now) {
            Ok(record) => record,
            Err((error, retired)) => {
                drop(state);
                if retired {
                    let _ = self.drive_release(id);
                }
                return Err(error);
            }
        };
        // The predispatch waiter bound is separate from the lifecycle queue and
        // never consumes a provider permit while the call waits.
        let limit = self.share.queue_items();
        if u64::from(waiting) >= limit {
            return Err(ObjectStoreError::LimitExceeded {
                limit,
                requested: u64::from(waiting).saturating_add(1),
            });
        }
        record.calls_waiting = record.calls_waiting.saturating_add(1);
        state.predispatch_waiting = waiting.saturating_add(1);
        drop(state);
        Ok(store::CallGuard::waiting(Arc::clone(self), id))
    }

    /// Recheck the exact owner and operation liveness and the scope deadline at
    /// the logical dispatch point. Only a successful transition counts the call
    /// as dispatched.
    fn dispatch_call(
        &self,
        id: LocalOperationId,
        deadline: Instant,
    ) -> Result<(), ObjectStoreError> {
        let mut state = self.lock();
        let now = Instant::now();
        if !self.is_alive() {
            return Err(ObjectStoreError::Cancelled);
        }
        let record = match state.call_record(id, deadline, now) {
            Ok(record) => record,
            Err((error, retired)) => {
                drop(state);
                if retired {
                    let _ = self.drive_release(id);
                }
                return Err(error);
            }
        };
        record.calls_waiting = record.calls_waiting.saturating_sub(1);
        record.calls_active = record.calls_active.saturating_add(1);
        state.predispatch_waiting = state.predispatch_waiting.saturating_sub(1);
        Ok(())
    }

    /// The combined final GET dispatch point.
    ///
    /// The liveness, deadline and GET-credit decision and the
    /// waiting-to-active transition are one ordered commit under the fixed
    /// owner-then-bucket lock order. The deadline and liveness decision is
    /// sampled only after the credit lock is held, so a contended credit wait
    /// cannot debit and dispatch past the scope bound. `Ok(false)` means another
    /// GET consumed the observed credit: nothing was debited or dispatched and
    /// the caller must release its permit and resume the finite credit wait. No
    /// lock is held across provider I/O.
    fn dispatch_get(
        &self,
        id: LocalOperationId,
        deadline: Instant,
        bytes: u64,
    ) -> Result<bool, ObjectStoreError> {
        let mut state = self.lock();
        let mut budget = self.gate.commit_budget();
        let now = self.gate.commit_now();
        if !self.is_alive() {
            return Err(ObjectStoreError::Cancelled);
        }
        let record = match state.call_record(id, deadline, now) {
            Ok(record) => record,
            Err((error, retired)) => {
                drop(budget);
                drop(state);
                if retired {
                    let _ = self.drive_release(id);
                }
                return Err(error);
            }
        };
        if !StoreGate::try_debit(&mut budget, now, bytes) {
            return Ok(false);
        }
        record.calls_waiting = record.calls_waiting.saturating_sub(1);
        record.calls_active = record.calls_active.saturating_add(1);
        state.predispatch_waiting = state.predispatch_waiting.saturating_sub(1);
        Ok(true)
    }

    /// A predispatch call ended without any provider work. Its waiting count is
    /// released and eligible cleanup may proceed.
    fn abandon_wait(&self, id: LocalOperationId) {
        {
            let mut state = self.lock();
            state.predispatch_waiting = state.predispatch_waiting.saturating_sub(1);
            if let Some(record) = state.record_mut(id) {
                record.calls_waiting = record.calls_waiting.saturating_sub(1);
                Self::maybe_release_deferred_materialization(record);
            }
        }
        let _ = self.drive_release(id);
    }

    /// A dispatched provider call settled normally. Its active count is released
    /// and eligible cleanup may proceed for this operation only.
    fn finish_call(&self, id: LocalOperationId) {
        {
            let mut state = self.lock();
            if let Some(record) = state.record_mut(id) {
                record.calls_active = record.calls_active.saturating_sub(1);
                Self::maybe_release_deferred_materialization(record);
            }
        }
        let _ = self.drive_release(id);
    }

    /// A dispatched call future was dropped before its provider outcome became
    /// observable. The operation charge and provider capacity are retained and
    /// node admission is quarantined until independent verification.
    fn uncertain_call(&self, id: LocalOperationId) {
        let mut retained = false;
        {
            let mut state = self.lock();
            if let Some(record) = state.record_mut(id) {
                record.calls_active = record.calls_active.saturating_sub(1);
                record.uncertain = true;
                retained = true;
            }
        }
        if retained {
            self.settled.notify_waiters();
        }
    }

    /// The single settlement path for one supervised task.
    fn settle(&self, id: LocalOperationId, outcome: OpenOutcome) {
        let observed_at = Instant::now();
        // One observed proof assessment governs this installation and, on
        // node-wide loss, every other retained record.
        let proof = matches!(outcome, OpenOutcome::Opened)
            .then(|| self.prove(id.assignment, true, observed_at));
        let mut ids = [None; MAX_LOCAL_RECORDS];
        let mut count = 0;
        {
            let mut state = self.lock();
            let committed_at = Instant::now();
            let lease_fresh = matches!(
                &proof,
                Some(Ok(admitted)) if committed_at < admitted.lease_until
            );
            // An observed expiry at the final commitment is node-wide loss.
            let loss = match &proof {
                Some(Ok(_)) if lease_fresh => ProofLoss::None,
                Some(Ok(_)) => ProofLoss::Node,
                Some(Err(refusal)) => refusal.loss,
                None => ProofLoss::None,
            };
            let node_deadline = state.node_deadline;
            let admission_open = state.admission.is_open();
            let Some(record) = state.record_mut(id) else {
                // A late completion for a stale generation has no installation
                // or release effect on any newer record.
                drop(state);
                self.settled.notify_waiters();
                return;
            };
            if record.settled {
                return;
            }
            record.settled = true;
            record.task = None;
            // Opening has actually ended: the temporary open gates are released
            // now even if cancellation or cleanup keeps the role charge.
            record.bootstrapping = false;
            record.materializing = false;
            if record.phase == Phase::Opening {
                let deadline = record.opening_boundary(node_deadline);
                // Drain closes installation immediately even though the existing
                // opening work may still finish its issued scopes during grace.
                let installed = matches!(outcome, OpenOutcome::Opened)
                    && admission_open
                    && record.live.load(Ordering::Acquire)
                    && lease_fresh
                    && committed_at < deadline;
                if installed {
                    record.phase = Phase::Active;
                    record.outcome = Some(OperationOutcome::Installed);
                } else {
                    let reason = match outcome {
                        OpenOutcome::Failed => OperationOutcome::OpenFailed,
                        OpenOutcome::Opened if committed_at >= deadline => {
                            OperationOutcome::Deadline
                        }
                        OpenOutcome::Opened if !lease_fresh || matches!(&proof, Some(Err(_))) => {
                            OperationOutcome::ProofRejected
                        }
                        OpenOutcome::Opened => OperationOutcome::Cancelled,
                    };
                    // The first cancellation reason wins: a late completion must
                    // not rewrite drain/deadline/revocation into another label.
                    record.retire_with(reason);
                }
            } else if record.phase == Phase::Active || record.phase == Phase::Retiring {
                record.retire_with(OperationOutcome::Cancelled);
            }
            // Node-wide observed loss fences every owned record, including any
            // record that had already retired for another reason. Old charges
            // stay retained until actual settlement and one verified cleanup.
            if loss == ProofLoss::Node {
                state.close_new(Admission::Closed);
                let mut report = ReconcileReport::default();
                state.cancel_all(&mut report);
                state.mark_proof_rejected();
            }
            for record in &state.records {
                ids[count] = Some(record.id);
                count += 1;
            }
        }
        for id in ids[..count].iter().flatten() {
            let _ = self.drive_release(*id);
        }
        self.settled.notify_waiters();
    }

    /// Clear a deferred materialization hold once the record has no unsettled
    /// or uncertain provider call and is not retiring.
    fn maybe_release_deferred_materialization(record: &mut OperationRecord) {
        if record.materialization_deferred
            && record.materialization_reservations == 0
            && record.calls_waiting == 0
            && record.calls_active == 0
            && !record.uncertain
            && record.phase != Phase::Retiring
        {
            record.materialization_deferred = false;
        }
    }

    /// Release one active materialization permit guard. It never drives
    /// cleanup or retries a failed cleanup; the owning pin/task settlement path
    /// performs the single verified release or explicit retry.
    fn release_materialization(&self, id: LocalOperationId) {
        let mut state = self.lock();
        if let Some(record) = state.record_mut(id) {
            record.materialization_reservations =
                record.materialization_reservations.saturating_sub(1);
            if record.materialization_reservations == 0 {
                record.materialization_deferred = !(record.calls_waiting == 0
                    && record.calls_active == 0
                    && !record.uncertain
                    && record.phase != Phase::Retiring);
            }
        }
    }

    fn release_pin(&self, id: LocalOperationId) {
        {
            let mut state = self.lock();
            if let Some(record) = state.record_mut(id) {
                record.pins = record.pins.saturating_sub(1);
            }
        }
        // A cleanup failure here quarantines admission instead of succeeding.
        let _ = self.drive_release(id);
    }

    /// The earliest deadline this supervisor must observe.
    ///
    /// Only an opening or active record needs a timer. An already-expired drain
    /// boundary is not a deadline of its own: otherwise the driver would spin
    /// after every owned timeline became retiring.
    fn next_deadline(state: &OwnerState) -> Option<Instant> {
        let mut next: Option<Instant> = None;
        for record in &state.records {
            if let Some(deadline) = record.phase_deadline(state.node_deadline) {
                next = Some(next.map_or(deadline, |current| current.min(deadline)));
            }
        }
        next
    }

    /// Signal cancellation for every operation whose phase-specific deadline has
    /// arrived. A timer never marks a task or provider call settled and never
    /// releases a reservation.
    fn expire_due(&self) -> bool {
        let mut expired = [None; MAX_LOCAL_RECORDS];
        let mut count = 0;
        {
            let mut state = self.lock();
            loop {
                // A repeated pass is only possible when a still-live boundary
                // crossed during the prior pass; it retires at least one of the
                // bounded records and performs no I/O or allocation.
                let now = Instant::now();
                let node_deadline = state.node_deadline;
                let mut next: Option<Instant> = None;
                for record in &mut state.records {
                    if let Some(outcome) = record.due_outcome(node_deadline, now) {
                        record.retire_with(outcome);
                        expired[count] = Some(record.id);
                        count += 1;
                    } else if let Some(deadline) = record.phase_deadline(node_deadline) {
                        next = Some(next.map_or(deadline, |current| current.min(deadline)));
                    }
                }
                if !next.is_some_and(|deadline| Instant::now() >= deadline) {
                    break;
                }
            }
        }
        if count == 0 {
            return false;
        }
        for id in expired[..count].iter().flatten() {
            let _ = self.drive_release(*id);
        }
        true
    }

    /// Start the single retained supervision timer when a runtime-backed
    /// operation first needs it. The timer holds only a weak owner reference, so
    /// it never extends the owner's lifetime.
    fn ensure_timer(inner: &Arc<Self>) {
        {
            let mut state = inner.lock();
            if state.timer.is_some() {
                drop(state);
                inner.timer_wake.notify_one();
                return;
            }
            let Ok(runtime) = tokio::runtime::Handle::try_current() else {
                return;
            };
            let weak = Arc::downgrade(inner);
            state.timer = Some(runtime.spawn(async move { Self::timer_loop(weak).await }));
        }
        inner.timer_wake.notify_one();
    }

    async fn timer_loop(weak: Weak<Self>) {
        loop {
            let Some(inner) = weak.upgrade() else {
                return;
            };
            let now = Instant::now();
            if inner.expire_due() {
                continue;
            }
            let next = {
                let state = inner.lock();
                if !inner.is_alive() {
                    return;
                }
                Self::next_deadline(&state)
            };
            match next {
                Some(deadline) if deadline > now => {
                    tokio::select! {
                        () = tokio::time::sleep_until(deadline) => {}
                        () = inner.timer_wake.notified() => {}
                    }
                }
                Some(_) => tokio::task::yield_now().await,
                None => inner.timer_wake.notified().await,
            }
        }
    }
}

impl Drop for LocalOwner {
    fn drop(&mut self) {
        // Fence every surviving scope and guard before requesting cancellation.
        self.inner.alive.store(false, Ordering::Release);
        let mut ids = [None; MAX_LOCAL_RECORDS];
        let mut count = 0;
        {
            let mut state = self.inner.lock();
            state.discard_all_queued();
            for record in &mut state.records {
                record.retire();
                ids[count] = Some(record.id);
                count += 1;
            }
        }
        for id in ids[..count].iter().flatten() {
            let _ = self.inner.drive_release(*id);
        }
        self.inner.timer_wake.notify_one();
    }
}

/// The supervisor-owned, node-scoped local lifecycle owner.
pub(crate) struct LocalOwner {
    inner: Arc<OwnerInner>,
}

impl fmt::Debug for LocalOwner {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("LocalOwner")
            .field("node", &self.inner.node)
            .field("cluster", &self.inner.cluster)
            .finish_non_exhaustive()
    }
}

impl LocalOwner {
    /// Bind one owner to one validated roster entry.
    ///
    /// # Errors
    ///
    /// Returns [`LocalError::InvalidConfiguration`] when the node is absent from
    /// the roster.
    pub(crate) fn new(
        roster: CapacityRoster,
        node: NodeId,
        proof: Arc<dyn LocalProofSource>,
    ) -> Result<Self, LocalError> {
        let entry = roster
            .entry(node)
            .ok_or(LocalError::InvalidConfiguration)?
            .clone();
        let share = entry.share();
        let effective = entry.effective_capacity();
        let gate = Arc::new(StoreGate::new(share));
        Ok(Self {
            inner: Arc::new(OwnerInner {
                cluster: roster.cluster_id(),
                native: roster.native(),
                entry,
                node,
                share,
                effective,
                roster,
                proof,
                gate,
                alive: AtomicBool::new(true),
                state: Mutex::new(OwnerState {
                    admission: Admission::Open,
                    lifetime: None,
                    node_deadline: None,
                    next_generation: 0,
                    queue: VecDeque::new(),
                    records: Vec::with_capacity(MAX_LOCAL_RECORDS),
                    predispatch_waiting: 0,
                    timer: None,
                    tasks_started: 0,
                    charge_scans: 0,
                    released: 0,
                    peak: Usage::default(),
                }),
                settled: Notify::new(),
                released: Notify::new(),
                timer_wake: Notify::new(),
                #[cfg(test)]
                reconcile_clock_offset: Mutex::new(Duration::ZERO),
                #[cfg(test)]
                reconcile_before_lock: Mutex::new(None),
                #[cfg(test)]
                reconcile_after_scan: Mutex::new(None),
                #[cfg(test)]
                dispatch_after_capacity: Mutex::new(None),
            }),
        })
    }

    /// The bound node identity.
    pub(crate) fn node(&self) -> NodeId {
        self.inner.node
    }

    /// The immutable effective capacity of the bound entry.
    pub(crate) fn effective_capacity(&self) -> EffectiveCapacity {
        self.inner.effective
    }

    /// The immutable configured share of the bound entry.
    pub(crate) fn share(&self) -> NodeShare {
        self.inner.share
    }

    /// An explicit bounded owner observation (not used on idle ticks).
    pub(crate) fn snapshot(&self) -> OwnerSnapshot {
        let state = self.inner.lock();
        let mut held = Usage::default();
        let mut unsettled_tasks = 0;
        let mut pins = 0_u32;
        for record in &state.records {
            if record.phase != Phase::Queued
                && let Ok(charge) = record.charge(self.inner.node)
                && let Ok(usage) = charge_usage([charge])
            {
                let usage = Usage::from_node_usage(usage);
                held.reader_slots = held.reader_slots.saturating_add(usage.reader_slots);
                held.writer_slots = held.writer_slots.saturating_add(usage.writer_slots);
                held.bootstrap_slots = held.bootstrap_slots.saturating_add(usage.bootstrap_slots);
                held.materialization_slots = held
                    .materialization_slots
                    .saturating_add(usage.materialization_slots);
                held.memory_mib = held.memory_mib.saturating_add(usage.memory_mib);
                held.workspace_mib = held.workspace_mib.saturating_add(usage.workspace_mib);
            }
            if !record.settled && record.phase != Phase::Queued {
                unsettled_tasks += 1;
            }
            pins = pins.saturating_add(record.pins);
        }
        OwnerSnapshot {
            records: state.records.len(),
            queued: state.queue.len(),
            unsettled_tasks,
            pins,
            predispatch_calls: state.predispatch_waiting,
            active_calls: state.records.iter().map(|record| record.calls_active).sum(),
            tasks_started: state.tasks_started,
            charge_scans: state.charge_scans,
            released: state.released,
            peak: state.peak,
            held,
            admission_closed: !state.admission.is_open(),
            cleanup_pending: state.quarantine().is_some(),
        }
    }

    /// The provider-call permits that a dropped dispatched future retained.
    #[cfg(test)]
    pub(crate) fn available_provider_calls(&self) -> usize {
        self.inner.gate.available_provider_calls()
    }

    /// The retained GET credit units, used only by the deadline negative
    /// controls to observe that an expired call never debited the bucket.
    #[cfg(test)]
    pub(crate) fn available_get_credit(&self) -> u128 {
        self.inner.gate.get_credit_units()
    }

    /// The node-wide store gate, used only by deterministic controls that park a
    /// provider call before its credit or dispatch commitment.
    #[cfg(test)]
    pub(crate) fn gate(&self) -> &StoreGate {
        &self.inner.gate
    }

    /// Reserve one node-wide materialization slot for an already active writer
    /// operation through one fresh exact proof and the existing B2 capacity
    /// accounting. The target record's full writer workspace charge is part of
    /// the prepared usage exactly once.
    pub(crate) fn reserve_materialization(
        &self,
        id: LocalOperationId,
    ) -> Result<MaterializationGuard, LocalError> {
        let observed_at = Instant::now();
        {
            let mut state = self.inner.lock();
            if let Err((error, retired)) =
                self.inner
                    .check_acquisition(&mut state, id, AcquisitionKind::Scope, Instant::now())
            {
                drop(state);
                if retired {
                    let _ = self.inner.drive_release(id);
                }
                return Err(error);
            }
        }
        let proof = match self.inner.prove(id.assignment, true, observed_at) {
            Ok(proof) => proof,
            Err(refusal) => {
                self.inner.apply_loss(refusal.loss, id.assignment);
                return Err(refusal.into_error());
            }
        };
        let mut state = self.inner.lock();
        let committed_at = Instant::now();
        if let Err((error, retired)) =
            self.inner
                .check_acquisition(&mut state, id, AcquisitionKind::Scope, committed_at)
        {
            drop(state);
            if retired {
                let _ = self.inner.drive_release(id);
            }
            return Err(error);
        }
        if committed_at >= proof.lease_until {
            drop(state);
            self.inner.apply_loss(ProofLoss::Node, id.assignment);
            return Err(LocalError::Unproven(ProofFailure::LeaseExpired));
        }
        let (role, policy, reserved) = {
            let record = state.record(id).ok_or(LocalError::UnknownOperation)?;
            if record.phase != Phase::Active || record.role != PhysicalRole::Writer {
                return Err(LocalError::AdmissionClosed);
            }
            (
                record.role,
                record.policy,
                record.materialization_reservations > 0 || record.materialization_deferred,
            )
        };
        if reserved {
            return Err(LocalError::Capacity(CapacityDenial::Materialization));
        }
        let mut charges: [Option<PhysicalCharge>; MAX_LOCAL_RECORDS + 1] =
            [None; MAX_LOCAL_RECORDS + 1];
        let mut count = 0usize;
        for record in &state.records {
            if record.id == id || record.phase == Phase::Queued {
                continue;
            }
            charges[count] = Some(record.charge(self.inner.node)?);
            count += 1;
        }
        let candidate = PhysicalCharge::new(
            self.inner.node,
            role,
            policy,
            ChargePhase::Active,
            false,
            true,
        )
        .map_err(|_| LocalError::InvalidConfiguration)?;
        let owned_count = count;
        charges[count] = Some(candidate);
        count += 1;
        let usage = charge_usage(charges[..count].iter().flatten().copied())
            .map_err(LocalError::CapacityConfig)?;
        state.charge_scans = state.charge_scans.saturating_add(1);
        let decision = {
            let prepared = self
                .inner
                .roster
                .prepare(
                    proof.view.as_ref(),
                    charges[..owned_count].iter().flatten().copied(),
                )
                .map_err(LocalError::CapacityConfig)?;
            prepared
                .open_eligibility(&candidate)
                .map_err(LocalError::CapacityConfig)?
        };
        if let Some(denial) = decision.denial() {
            return Err(LocalError::Capacity(denial));
        }
        let record = state.record_mut(id).ok_or(LocalError::UnknownOperation)?;
        record.materialization_reservations = 1;
        state.peak.max_with(Usage::from_node_usage(usage));
        Ok(MaterializationGuard {
            inner: Arc::clone(&self.inner),
            id,
            active: true,
        })
    }

    /// Run one synchronous exact-operation confirmation decision while holding
    /// the B2 owner-state lock.
    ///
    /// The closure runs only when the same record is still `Active`, live,
    /// un-cancelled, non-uncertain, within its fresh proof scope deadline and
    /// applicable phase/drain deadline, and under open owner admission. The
    /// caller must perform only bounded local state mutation inside `action`:
    /// no owner re-entry, await, Core close or cleanup runs while this lock is
    /// held.
    pub(crate) fn finalize_active_operation<R>(
        &self,
        id: LocalOperationId,
        assignment: Assignment,
        proof_deadline: Instant,
        action: impl FnOnce() -> R,
    ) -> Option<R> {
        let state = self.inner.lock();
        if !state.admission.is_open() {
            return None;
        }
        let record = state.record(id)?;
        if record.id.assignment != assignment
            || record.phase != Phase::Active
            || !record.live.load(Ordering::Acquire)
            || record.cancellation.is_cancelled()
            || record.uncertain
            || record.blocks_admission()
        {
            return None;
        }
        let now = Instant::now();
        if now >= proof_deadline {
            return None;
        }
        let node_deadline = state.node_deadline;
        if record.due_outcome(node_deadline, now).is_some() {
            return None;
        }
        if record
            .phase_deadline(node_deadline)
            .is_some_and(|deadline| now >= deadline)
        {
            return None;
        }
        Some(action())
    }

    /// One explicit operation observation.
    pub(crate) fn operation(&self, id: LocalOperationId) -> Option<OperationSnapshot> {
        let state = self.inner.lock();
        state.record(id).map(|record| OperationSnapshot {
            generation: record.id.generation,
            phase: record.phase,
            pins: record.pins,
            calls_waiting: record.calls_waiting,
            calls_active: record.calls_active,
            uncertain: record.uncertain,
            settled: record.settled,
            cleanup_done: record.cleanup_done,
            outcome: record.outcome,
            target: record.target,
        })
    }

    /// Every retained operation identity of one exact assignment.
    ///
    /// The scan touches at most [`MAX_LOCAL_RECORDS`] records and performs no
    /// remote I/O, so a lifecycle observation can be derived from all actual B2
    /// state instead of a private history that may lag it.
    pub(crate) fn assignment_operations(&self, assignment: Assignment) -> Vec<LocalOperationId> {
        let state = self.inner.lock();
        state
            .records
            .iter()
            .filter(|record| record.id.assignment == assignment)
            .map(|record| record.id)
            .collect()
    }

    /// Whether any retained operation record belongs to this exact assignment.
    ///
    /// This is the bounded local test used to keep per-assignment selection lanes
    /// and diagnostic metadata tied to actual B2 state.
    pub(crate) fn operation_retained(&self, assignment: Assignment) -> bool {
        let state = self.inner.lock();
        state
            .records
            .iter()
            .any(|record| record.id.assignment == assignment)
    }

    /// Whether any retained writer operation still belongs to one shard.
    ///
    /// The bounded writer floor guard uses this to retain its last validated
    /// comparison binding until local ownership of the shard is actually
    /// released, without conflating a different shard or reader record.
    pub(crate) fn shard_operation_retained(&self, shard: LogicalShardId) -> bool {
        let state = self.inner.lock();
        state.records.iter().any(|record| {
            record.role == PhysicalRole::Writer && record.id.assignment.shard() == shard
        })
    }

    /// The exact retiring operation of one assignment whose owned cleanup is
    /// still quarantined, if any.
    ///
    /// This selects the record that actually carries `CleanupPending`, never a
    /// newer history entry, so a successor that is already active can never be
    /// mistaken for the predecessor whose cleanup must be retried.
    pub(crate) fn pending_cleanup(&self, assignment: Assignment) -> Option<LocalOperationId> {
        let state = self.inner.lock();
        state
            .records
            .iter()
            .find(|record| {
                record.id.assignment == assignment
                    && record.phase == Phase::Retiring
                    && record.outcome == Some(OperationOutcome::CleanupPending)
            })
            .map(|record| record.id)
    }

    /// Bind the complete local target identity of one provisional operation.
    ///
    /// A provisional reservation is keyed by its exact assignment before the
    /// target is known; the supervised body binds the selected target exactly
    /// once under the per-assignment selection lane. A second, different
    /// binding is refused, so no later selection can substitute a target into
    /// an already charged reservation.
    ///
    /// # Errors
    ///
    /// Returns [`LocalError::UnknownOperation`] for an unowned identity,
    /// [`LocalError::Stale`] when the operation is no longer queued or opening,
    /// and [`LocalError::InvalidConfiguration`] for a divergent rebind.
    pub(crate) fn bind_target(
        &self,
        id: LocalOperationId,
        target: OperationTarget,
    ) -> Result<(), LocalError> {
        let mut state = self.inner.lock();
        let record = state.record_mut(id).ok_or(LocalError::UnknownOperation)?;
        if !matches!(record.phase, Phase::Queued | Phase::Opening) {
            return Err(LocalError::Stale(id));
        }
        match record.target {
            None => {
                record.target = Some(target);
                Ok(())
            }
            Some(bound) if bound == target => Ok(()),
            Some(_) => Err(LocalError::InvalidConfiguration),
        }
    }

    /// Observe one desired assignment and enqueue it exactly once.
    ///
    /// An identical unresolved operation is coalesced before any generation,
    /// queue entry or charge is allocated.
    ///
    /// # Errors
    ///
    /// Returns a typed proof, admission, quarantine, queue or generation
    /// refusal.
    pub(crate) fn admit_operation(
        &self,
        assignment: Assignment,
    ) -> Result<AdmitOutcome, LocalError> {
        let now = Instant::now();
        let owned;
        {
            let mut state = self.inner.lock();
            // Closed admission and an unresolved quarantine always win over a
            // replay result, even when a matching record is still retained.
            if let Some((error, retired)) = state.replay_gate(assignment, Instant::now()) {
                drop(state);
                if let Some(id) = retired {
                    let _ = self.inner.drive_release(id);
                }
                return Err(error);
            }
            // One bounded exact scan supplies both the replay identity and the
            // owned/foreign classification of an observed loss.
            let existing = state.find_assignment(assignment);
            owned = existing.is_some();
            if let Some(existing) = existing {
                if state
                    .record(existing)
                    .is_some_and(|record| record.phase == Phase::Retiring)
                {
                    return Err(LocalError::Cancelled(existing));
                }
                let node_deadline = state.node_deadline;
                let due = state
                    .record_mut(existing)
                    .and_then(|record| record.retire_if_due(node_deadline, Instant::now()));
                if let Some(outcome) = due {
                    drop(state);
                    let _ = self.inner.drive_release(existing);
                    return Err(match outcome {
                        OperationOutcome::Deadline => LocalError::Deadline(existing),
                        OperationOutcome::Cancelled => LocalError::Cancelled(existing),
                        _ => unreachable!("due phase outcome"),
                    });
                }
            }
        }
        // A valid replay still observes fresh proof; it performs no new task,
        // store call, generation or physical-charge scan.
        let proof = match self.inner.prove(assignment, owned, now) {
            Ok(proof) => proof,
            Err(refusal) => {
                // An observed loss is applied to the retained records before the
                // typed refusal returns, so no issued scope can dispatch after it.
                self.inner.apply_loss(refusal.loss, assignment);
                return Err(refusal.into_error());
            }
        };
        let role = role_of(assignment);
        let policy = proof.policy;
        let incarnation = assignment.incarnation();
        let mut state = self.inner.lock();
        if let Some((error, retired)) = state.replay_gate(assignment, Instant::now()) {
            drop(state);
            if let Some(id) = retired {
                let _ = self.inner.drive_release(id);
            }
            return Err(error);
        }
        // The observed lease must still be fresh at the final admission
        // transition; a lease that expired after the proof observation cannot
        // enqueue new work and is node-wide loss.
        if Instant::now() >= proof.lease_until {
            drop(state);
            self.inner.apply_loss(ProofLoss::Node, assignment);
            return Err(LocalError::Unproven(ProofFailure::LeaseExpired));
        }
        // One owner lifetime is bound to its first admitted incarnation. A
        // coherent rollover closes this owner to new work and retires its old
        // records; a fresh owner is required for the new incarnation.
        if let Some(bound) = state.lifetime {
            if bound != incarnation {
                drop(state);
                self.inner.apply_loss(ProofLoss::Node, assignment);
                return Err(LocalError::AdmissionClosed);
            }
        } else {
            state.lifetime = Some(incarnation);
        }
        if let Some(existing) = state.find_assignment(assignment) {
            if state
                .record(existing)
                .is_some_and(|record| record.phase == Phase::Retiring)
            {
                return Err(LocalError::Cancelled(existing));
            }
            let node_deadline = state.node_deadline;
            let due = state
                .record_mut(existing)
                .and_then(|record| record.retire_if_due(node_deadline, Instant::now()));
            if let Some(outcome) = due {
                drop(state);
                let _ = self.inner.drive_release(existing);
                return Err(match outcome {
                    OperationOutcome::Deadline => LocalError::Deadline(existing),
                    OperationOutcome::Cancelled => LocalError::Cancelled(existing),
                    _ => unreachable!("due phase outcome"),
                });
            }
            return Ok(AdmitOutcome::Coalesced(existing));
        }
        if u64::try_from(state.queue.len()).unwrap_or(u64::MAX) >= self.inner.share.queue_items() {
            return Err(LocalError::QueueFull);
        }
        let retained = state
            .records
            .iter()
            .filter(|record| record.role == role)
            .count();
        let record_cap = match role {
            PhysicalRole::Reader => MAX_READER_RECORDS,
            PhysicalRole::Writer => MAX_WRITER_RECORDS,
        };
        if retained >= record_cap {
            return Err(LocalError::QueueFull);
        }
        let generation = self.inner.next_generation(&mut state)?;
        let id = LocalOperationId {
            assignment,
            generation,
        };
        state
            .records
            .push(OperationRecord::queued(id, role, policy, now));
        state.queue.push_back(id);
        Ok(AdmitOutcome::Admitted(id))
    }

    /// Observe one desired assignment together with its complete local target.
    ///
    /// An identical `(assignment, target)` operation is coalesced before any
    /// generation, queue entry or charge is allocated. A different target for
    /// the same assignment closes the predecessor's new-pin admission and
    /// admits one successor; the predecessor keeps its charge, workspace and
    /// pins until it actually settles and cleans up. The D05-B capacity scan at
    /// dispatch decides whether the overlap is affordable.
    ///
    /// # Errors
    ///
    /// Returns a typed proof, admission, quarantine, queue or generation
    /// refusal.
    pub(crate) fn admit_target_operation(
        &self,
        assignment: Assignment,
        target: OperationTarget,
    ) -> Result<AdmitOutcome, LocalError> {
        self.admit_scoped_operation(assignment, Some(target))
    }

    /// Reserve one provisional operation for an assignment whose target is not
    /// known yet.
    ///
    /// This is the target-unknown form of [`Self::admit_target_operation`]: a
    /// D05-C reader reservation is charged before its preselection QPUB read and
    /// binds the selected target exactly once inside its supervised body. A
    /// retired predecessor that still owns its charge, workspace and pins is
    /// retained unchanged; only a stale queued attempt is discarded.
    ///
    /// # Errors
    ///
    /// As [`Self::admit_target_operation`], plus [`LocalError::Stale`] for a
    /// retained opening/active provisional reservation that is not eligible for
    /// a second body.
    pub(crate) fn admit_provisional_operation(
        &self,
        assignment: Assignment,
    ) -> Result<AdmitOutcome, LocalError> {
        self.admit_scoped_operation(assignment, None)
    }

    fn admit_scoped_operation(
        &self,
        assignment: Assignment,
        target: Option<OperationTarget>,
    ) -> Result<AdmitOutcome, LocalError> {
        let now = Instant::now();
        {
            let mut state = self.inner.lock();
            // Closed admission and an unresolved quarantine always win over a
            // replay result, even when a matching record is still retained.
            if let Some((error, retired)) = state.replay_gate(assignment, Instant::now()) {
                drop(state);
                if let Some(id) = retired {
                    let _ = self.inner.drive_release(id);
                }
                return Err(error);
            }
            if let Some(existing) = state.find_scoped_target(assignment, target) {
                if state
                    .record(existing)
                    .is_some_and(|record| record.phase == Phase::Retiring)
                {
                    return Err(LocalError::Cancelled(existing));
                }
                let node_deadline = state.node_deadline;
                let due = state
                    .record_mut(existing)
                    .and_then(|record| record.retire_if_due(node_deadline, Instant::now()));
                if let Some(outcome) = due {
                    drop(state);
                    let _ = self.inner.drive_release(existing);
                    return Err(match outcome {
                        OperationOutcome::Deadline => LocalError::Deadline(existing),
                        OperationOutcome::Cancelled => LocalError::Cancelled(existing),
                        _ => unreachable!("due phase outcome"),
                    });
                }
            }
        }
        // A valid replay still observes fresh proof; a changed target also needs
        // fresh proof before the predecessor is fenced.
        let owned = {
            let state = self.inner.lock();
            state
                .records
                .iter()
                .any(|record| record.id.assignment == assignment)
        };
        let proof = match self.inner.prove(assignment, owned, now) {
            Ok(proof) => proof,
            Err(refusal) => {
                self.inner.apply_loss(refusal.loss, assignment);
                return Err(refusal.into_error());
            }
        };
        let role = role_of(assignment);
        let policy = proof.policy;
        let incarnation = assignment.incarnation();
        let mut retired = [None; MAX_LOCAL_RECORDS];
        let mut retired_count = 0;
        let id = {
            let mut state = self.inner.lock();
            if let Some((error, due)) = state.replay_gate(assignment, Instant::now()) {
                drop(state);
                if let Some(id) = due {
                    let _ = self.inner.drive_release(id);
                }
                return Err(error);
            }
            if Instant::now() >= proof.lease_until {
                drop(state);
                self.inner.apply_loss(ProofLoss::Node, assignment);
                return Err(LocalError::Unproven(ProofFailure::LeaseExpired));
            }
            if let Some(bound) = state.lifetime {
                if bound != incarnation {
                    drop(state);
                    self.inner.apply_loss(ProofLoss::Node, assignment);
                    return Err(LocalError::AdmissionClosed);
                }
            } else {
                state.lifetime = Some(incarnation);
            }
            // An exact target replay after the proof observation owns no new
            // generation and retires nothing.
            if let Some(existing) = state.find_scoped_target(assignment, target) {
                if state
                    .record(existing)
                    .is_some_and(|record| record.phase == Phase::Retiring)
                {
                    return Err(LocalError::Cancelled(existing));
                }
                let node_deadline = state.node_deadline;
                let due = state
                    .record_mut(existing)
                    .and_then(|record| record.retire_if_due(node_deadline, Instant::now()));
                if let Some(outcome) = due {
                    drop(state);
                    let _ = self.inner.drive_release(existing);
                    return Err(match outcome {
                        OperationOutcome::Deadline => LocalError::Deadline(existing),
                        OperationOutcome::Cancelled => LocalError::Cancelled(existing),
                        _ => unreachable!("due phase outcome"),
                    });
                }
                return Ok(AdmitOutcome::Coalesced(existing));
            }
            // Close every predecessor's new-pin admission before allocating the
            // successor. Queued predecessors are discarded with no charge; a
            // live predecessor keeps its charge, workspace and pins.
            //
            // A target-unknown reservation must never retire the caller's own
            // in-flight attempt: a retained queued attempt is stale and a
            // retained opening/active attempt is not eligible for a second body.
            if target.is_none()
                && let Some(record) = state.records.iter().find(|record| {
                    record.id.assignment == assignment
                        && record.target.is_none()
                        && record.phase != Phase::Retiring
                })
            {
                let existing = record.id;
                if record.phase == Phase::Queued {
                    state.discard_queued(existing);
                } else {
                    return Err(LocalError::Stale(existing));
                }
            }
            let mut discarded = [None; MAX_LOCAL_RECORDS];
            let mut discarded_count = 0;
            for record in &mut state.records {
                if record.id.assignment != assignment {
                    continue;
                }
                if target.is_some() && record.target == target {
                    continue;
                }
                if record.phase == Phase::Queued {
                    discarded[discarded_count] = Some(record.id);
                    discarded_count += 1;
                } else if record.phase != Phase::Retiring {
                    record.retire_with(OperationOutcome::Cancelled);
                    retired[retired_count] = Some(record.id);
                    retired_count += 1;
                }
            }
            for id in discarded[..discarded_count].iter().flatten() {
                state.discard_queued(*id);
            }
            if u64::try_from(state.queue.len()).unwrap_or(u64::MAX)
                >= self.inner.share.queue_items()
            {
                return Err(LocalError::QueueFull);
            }
            let retained = state
                .records
                .iter()
                .filter(|record| record.role == role)
                .count();
            let record_cap = match role {
                PhysicalRole::Reader => MAX_READER_RECORDS,
                PhysicalRole::Writer => MAX_WRITER_RECORDS,
            };
            if retained >= record_cap {
                return Err(LocalError::QueueFull);
            }
            let generation = self.inner.next_generation(&mut state)?;
            let id = LocalOperationId {
                assignment,
                generation,
            };
            state.records.push(OperationRecord::queued_target(
                id, target, role, policy, now,
            ));
            state.queue.push_back(id);
            id
        };
        for id in retired[..retired_count].iter().flatten() {
            let _ = self.inner.drive_release(*id);
        }
        Ok(AdmitOutcome::Admitted(id))
    }

    /// Start the head queued operation once proof and D05-B capacity both admit.
    ///
    /// The owned proof is revalidated on this boundary. A refusal caused by
    /// capacity leaves the operation queued with no charge; a proof refusal
    /// cleans only this queued attempt.
    ///
    /// # Errors
    ///
    /// Returns a typed admission, proof, capacity or configuration refusal.
    pub(crate) fn dispatch_next(
        &self,
        work: OpenWork,
    ) -> Result<Option<LocalOperationId>, LocalError> {
        let id = {
            let state = self.inner.lock();
            state.admission_error()?;
            if let Some(pending) = state.quarantine() {
                return Err(LocalError::CleanupPending(pending));
            }
            let Some(id) = state.queue.front().copied() else {
                return Ok(None);
            };
            if !state
                .record(id)
                .is_some_and(|record| record.phase == Phase::Queued)
            {
                return Err(LocalError::Stale(id));
            }
            id
        };
        self.dispatch_queued(id, work).map(Some)
    }

    /// Start one exact queued operation once proof and D05-B capacity admit.
    ///
    /// The lifecycle addresses the operation it actually admitted instead of
    /// whichever attempt happens to sit at the queue head, so one assignment's
    /// parked provider I/O never lets a different assignment's work be started
    /// with the wrong body.
    ///
    /// # Errors
    ///
    /// Returns a typed admission, proof, capacity or configuration refusal.
    pub(crate) fn dispatch(&self, id: LocalOperationId, work: OpenWork) -> Result<(), LocalError> {
        self.dispatch_queued(id, work).map(|_| ())
    }

    fn dispatch_queued(
        &self,
        id: LocalOperationId,
        work: OpenWork,
    ) -> Result<LocalOperationId, LocalError> {
        let now = Instant::now();
        let opening_deadline = now
            .checked_add(OPEN_DEADLINE)
            .ok_or(LocalError::InvalidConfiguration)?;
        let proof = match self.inner.prove(id.assignment, true, now) {
            Ok(proof) => proof,
            Err(refusal) => {
                // Only owned records are dispatched, so an observed loss here is
                // an exact or node-wide lifecycle event, not a foreign refusal.
                self.inner.apply_loss(refusal.loss, id.assignment);
                let mut state = self.inner.lock();
                // Defensive: an owned attempt never stays queued after a refusal
                // even if no loss scope applied.
                if state
                    .record(id)
                    .is_some_and(|record| record.phase == Phase::Queued)
                {
                    state.discard_queued(id);
                }
                return Err(refusal.into_error());
            }
        };
        let role = role_of(id.assignment);
        let policy = proof.policy;
        let mut state = self.inner.lock();
        state.admission_error()?;
        if let Some(pending) = state.quarantine() {
            return Err(LocalError::CleanupPending(pending));
        }
        if !state
            .record(id)
            .is_some_and(|record| record.phase == Phase::Queued)
        {
            return Err(LocalError::Stale(id));
        }
        // The proof may have consumed the entire opening budget. Refuse before
        // the bounded physical-charge scan, while preserving lease-loss priority.
        let checked_at = Instant::now();
        if checked_at >= proof.lease_until {
            drop(state);
            self.inner.apply_loss(ProofLoss::Node, id.assignment);
            return Err(LocalError::Unproven(ProofFailure::LeaseExpired));
        }
        if checked_at >= opening_deadline {
            state.discard_queued(id);
            return Err(LocalError::Deadline(id));
        }

        // One bounded scan of every owned physical charge, once per handle.
        let mut charges: [Option<PhysicalCharge>; MAX_LOCAL_RECORDS + 1] =
            [None; MAX_LOCAL_RECORDS + 1];
        let mut count = 0;
        for record in &state.records {
            if record.id == id || record.phase == Phase::Queued {
                continue;
            }
            charges[count] = Some(record.charge(self.inner.node)?);
            count += 1;
        }
        let candidate = PhysicalCharge::new(
            self.inner.node,
            role,
            policy,
            ChargePhase::Proposed,
            role == PhysicalRole::Reader,
            true,
        )
        .map_err(|_| LocalError::InvalidConfiguration)?;
        let owned_count = count;
        charges[count] = Some(candidate);
        count += 1;
        // The prepared summary contains only already-owned charges: the
        // candidate is evaluated by `open_eligibility`, which adds its own slot,
        // memory, workspace, bootstrap and materialization costs exactly once.
        let usage = charge_usage(charges[..count].iter().flatten().copied())
            .map_err(LocalError::CapacityConfig)?;
        state.charge_scans = state.charge_scans.saturating_add(1);
        let decision = {
            let prepared = self
                .inner
                .roster
                .prepare(
                    proof.view.as_ref(),
                    charges[..owned_count].iter().flatten().copied(),
                )
                .map_err(LocalError::CapacityConfig)?;
            prepared
                .open_eligibility(&candidate)
                .map_err(LocalError::CapacityConfig)?
        };
        if let Some(denial) = decision.denial() {
            return Err(LocalError::Capacity(denial));
        }
        #[cfg(test)]
        OwnerInner::run_reconcile_hook(&self.inner.dispatch_after_capacity);
        // A start requires an owned runtime before any reservation bookkeeping
        // changes; the typed refusal leaves the queued attempt untouched.
        let runtime =
            tokio::runtime::Handle::try_current().map_err(|_| LocalError::InvalidConfiguration)?;
        // Only an admitted candidate contributes to the recorded node peak.
        // The observed lease must still be fresh after the bounded charge scan
        // and D05-B preparation; otherwise the observed expiry is node-wide loss
        // and no task, charge or provider call is created.
        let checked_at = Instant::now();
        if checked_at >= proof.lease_until {
            drop(state);
            self.inner.apply_loss(ProofLoss::Node, id.assignment);
            return Err(LocalError::Unproven(ProofFailure::LeaseExpired));
        }
        if checked_at >= opening_deadline {
            state.discard_queued(id);
            return Err(LocalError::Deadline(id));
        }
        state.peak.max_with(Usage::from_node_usage(usage));

        let store_deadline = opening_deadline.min(proof.lease_until);
        let operation_scope = {
            let record = state.record_mut(id).ok_or(LocalError::Stale(id))?;
            record.phase = Phase::Opening;
            record.policy = policy;
            record.opening_deadline = opening_deadline;
            record.deadline_reported = false;
            record.bootstrapping = role == PhysicalRole::Reader;
            record.materializing = true;
            record.live.store(true, Ordering::Release);
            record.cleanup = Some(work.cleanup);
            OperationScope {
                owner: Arc::clone(&self.inner),
                id,
                cancellation: record.cancellation.clone(),
                live: Arc::clone(&record.live),
                gate: Arc::clone(&self.inner.gate),
                deadline: store_deadline,
            }
        };
        let inner = Arc::clone(&self.inner);
        let body = work.body;
        let task = runtime.spawn(async move {
            // Supervise both body construction and future polling: either panic
            // becomes a failed attempt that still reaches owned settlement.
            let attempt = AssertUnwindSafe(async move { body(operation_scope).await })
                .catch_unwind()
                .await;
            let outcome = match attempt {
                Ok(outcome) => outcome,
                Err(_panic) => OpenOutcome::Failed,
            };
            inner.settle(id, outcome);
        });
        let record = state.record_mut(id).ok_or(LocalError::Stale(id))?;
        record.task = Some(task);
        state.tasks_started = state.tasks_started.saturating_add(1);
        state.queue.retain(|queued| *queued != id);
        drop(state);
        OwnerInner::ensure_timer(&self.inner);
        Ok(id)
    }

    /// Build the bounded data-store scope of one admitted operation.
    ///
    /// A new pin or explicit scope requires open admission and one fresh exact
    /// assignment proof. An opening scope is bounded by the earlier of the
    /// operation's opening boundary and the observed lease expiry. An installed
    /// active handle has no opening deadline; it is bounded by 120 seconds from
    /// issuance, the observed lease expiry and any earlier drain boundary. No
    /// scope extends an existing cancellation boundary.
    ///
    /// # Errors
    ///
    /// Returns [`LocalError::UnknownOperation`], [`LocalError::AdmissionClosed`],
    /// [`LocalError::Cancelled`], [`LocalError::Deadline`] or a typed proof
    /// refusal when the operation may no longer issue calls.
    pub(crate) fn store_scope(&self, id: LocalOperationId) -> Result<StoreScope, LocalError> {
        let acquired = self.acquire(id, AcquisitionKind::Scope)?;
        self.store_scope_from_acquisition(id, acquired)
    }

    fn store_scope_from_acquisition(
        &self,
        id: LocalOperationId,
        acquired: Acquisition,
    ) -> Result<StoreScope, LocalError> {
        let deadline = match acquired.phase {
            Phase::Opening => acquired.opening_boundary.min(acquired.lease_until),
            Phase::Active => {
                let mut deadline =
                    (acquired.committed_at + OPEN_DEADLINE).min(acquired.lease_until);
                if let Some(node_deadline) = acquired.node_deadline {
                    deadline = deadline.min(node_deadline);
                }
                let now = Instant::now();
                if now >= deadline {
                    // An expiry of the captured lease between commitment and scope
                    // return is node-wide proof loss, not a plain deadline.
                    if now >= acquired.lease_until {
                        self.inner.apply_loss(ProofLoss::Node, id.assignment);
                    }
                    return Err(LocalError::Deadline(id));
                }
                deadline
            }
            Phase::Queued | Phase::Retiring => return Err(LocalError::Cancelled(id)),
        };
        Ok(StoreScope::new(
            Arc::clone(&self.inner),
            id,
            Arc::clone(&self.inner.gate),
            acquired.cancellation,
            acquired.live,
            deadline,
        ))
    }

    /// Renew one opening-issued writer scope from a fresh exact B2 acquisition
    /// and return a fresh admitted scope bound to the same proof.
    pub(crate) fn renew_store_scope(
        &self,
        id: LocalOperationId,
        renewal: &ScopeRenewal,
    ) -> Result<StoreScope, LocalError> {
        if renewal.id() != id {
            return Err(LocalError::Stale(id));
        }
        let acquired = self.acquire(id, AcquisitionKind::Scope)?;
        let scope = self.store_scope_from_acquisition(id, acquired)?;
        let live = self.scope_live(id)?;
        renewal.renew(
            id,
            id.assignment(),
            id.assignment().incarnation(),
            scope.deadline(),
            scope.cancellation(),
            live,
        )?;
        Ok(scope)
    }

    /// Acquire one pin and one current store scope together from a single
    /// fresh B2 proof acquisition, renewing the supplied opening scope.
    pub(crate) fn pin_with_scope(
        &self,
        id: LocalOperationId,
        renewal: &ScopeRenewal,
    ) -> Result<(PinGuard, StoreScope), LocalError> {
        if renewal.id() != id {
            return Err(LocalError::Stale(id));
        }
        let acquired = self.acquire(id, AcquisitionKind::Pin)?;
        let guard = PinGuard {
            inner: Arc::clone(&self.inner),
            id,
        };
        let scope = match self.store_scope_from_acquisition(id, acquired) {
            Ok(scope) => scope,
            Err(error) => {
                drop(guard);
                return Err(error);
            }
        };
        let live = match self.scope_live(id) {
            Ok(live) => live,
            Err(error) => {
                drop(guard);
                return Err(error);
            }
        };
        if let Err(error) = renewal.renew(
            id,
            id.assignment(),
            id.assignment().incarnation(),
            scope.deadline(),
            scope.cancellation(),
            live,
        ) {
            drop(guard);
            return Err(error);
        }
        Ok((guard, scope))
    }

    fn scope_live(&self, id: LocalOperationId) -> Result<Arc<AtomicBool>, LocalError> {
        let state = self.inner.lock();
        state
            .record(id)
            .map(|record| Arc::clone(&record.live))
            .ok_or(LocalError::UnknownOperation)
    }

    /// The one new-acquisition gate shared by [`Self::pin`] and explicit
    /// [`Self::store_scope`].
    ///
    /// Cheap refusals perform no proof scan. A successful acquisition observes
    /// exactly one fresh exact-assignment proof outside the owner lock, then
    /// rechecks owner admission, quarantine, identity, phase, liveness,
    /// cancellation and both absolute time bounds under the lock before it
    /// increments a pin or returns the data needed to issue a scope.
    fn acquire(
        &self,
        id: LocalOperationId,
        kind: AcquisitionKind,
    ) -> Result<Acquisition, LocalError> {
        let observed_at = Instant::now();
        {
            let mut state = self.inner.lock();
            if let Err((error, retired)) =
                self.inner
                    .check_acquisition(&mut state, id, kind, Instant::now())
            {
                drop(state);
                if retired {
                    let _ = self.inner.drive_release(id);
                }
                return Err(error);
            }
        }
        let proof = match self.inner.prove(id.assignment, true, observed_at) {
            Ok(proof) => proof,
            Err(refusal) => {
                // An observed loss fences the owned work before the refusal
                // returns; a previously issued scope cannot dispatch afterwards.
                self.inner.apply_loss(refusal.loss, id.assignment);
                return Err(refusal.into_error());
            }
        };
        let mut state = self.inner.lock();
        // Sample the commitment time under the owner lock so a long lock wait
        // cannot let an already-expired lease authorize the pin or scope.
        let committed_at = Instant::now();
        let opening_boundary =
            match self
                .inner
                .check_acquisition(&mut state, id, kind, committed_at)
            {
                Ok(boundary) => boundary,
                Err((error, retired)) => {
                    drop(state);
                    if retired {
                        let _ = self.inner.drive_release(id);
                    }
                    return Err(error);
                }
            };
        // The observed lease must still be fresh at the exact commitment. A
        // lease that expired during proof observation and validation is an
        // observed node-wide loss, not a plain refusal.
        if committed_at >= proof.lease_until {
            drop(state);
            self.inner.apply_loss(ProofLoss::Node, id.assignment);
            return Err(LocalError::Unproven(ProofFailure::LeaseExpired));
        }
        let node_deadline = state.node_deadline;
        let record = state.record_mut(id).ok_or(LocalError::UnknownOperation)?;
        if kind == AcquisitionKind::Pin {
            record.pins = record
                .pins
                .checked_add(1)
                .ok_or(LocalError::InvalidConfiguration)?;
        }
        Ok(Acquisition {
            phase: record.phase,
            opening_boundary,
            lease_until: proof.lease_until,
            committed_at,
            node_deadline,
            cancellation: record.cancellation.clone(),
            live: Arc::clone(&record.live),
        })
    }

    /// Retain one model pin on an opening or active operation.
    ///
    /// # Errors
    ///
    /// Returns a typed refusal for an unknown, queued, retiring, cancelled or
    /// closed-admission operation.
    pub(crate) fn pin(&self, id: LocalOperationId) -> Result<PinGuard, LocalError> {
        self.acquire(id, AcquisitionKind::Pin)?;
        Ok(PinGuard {
            inner: Arc::clone(&self.inner),
            id,
        })
    }

    /// Mark one owned operation cancelled without driving physical cleanup.
    ///
    /// Returns `Ok(true)` when the retained record now requires the caller to
    /// drive release with [`Self::drive_release_after_cancel`], `Ok(false)` when
    /// a queued attempt was discarded before reservation, and
    /// [`LocalError::UnknownOperation`] for an unowned identity. This state-only
    /// phase lets a caller order exact cancellation under its own transition
    /// lock and run Core close and workspace removal after releasing that lock.
    pub(crate) fn request_cancel(&self, id: LocalOperationId) -> Result<bool, LocalError> {
        let mut state = self.inner.lock();
        let Some(record) = state.record(id) else {
            return Err(LocalError::UnknownOperation);
        };
        if record.phase == Phase::Queued {
            state.discard_queued(id);
            return Ok(false);
        }
        if let Some(record) = state.record_mut(id) {
            record.retire_with(OperationOutcome::Cancelled);
        }
        Ok(true)
    }

    /// Drive release for an operation whose cancellation was requested with
    /// [`Self::request_cancel`]. Callers must not hold unrelated transition
    /// locks across this call because owned cleanup may perform synchronous I/O.
    pub(crate) fn drive_release_after_cancel(
        &self,
        id: LocalOperationId,
    ) -> Result<(), LocalError> {
        self.inner.drive_release(id)
    }

    /// Cancel one owned operation (or discard it before reservation).
    ///
    /// # Errors
    ///
    /// Returns [`LocalError::UnknownOperation`] for an unowned identity and
    /// [`LocalError::CleanupPending`] when the owned cleanup fails.
    pub(crate) fn cancel(&self, id: LocalOperationId) -> Result<(), LocalError> {
        if self.request_cancel(id)? {
            self.inner.drive_release(id)
        } else {
            Ok(())
        }
    }

    /// Retire one owned operation. Semantically identical to [`Self::cancel`]
    /// and provided for the explicit desired-removal path.
    ///
    /// # Errors
    ///
    /// As [`Self::cancel`].
    pub(crate) fn retire(&self, id: LocalOperationId) -> Result<(), LocalError> {
        self.cancel(id)
    }

    /// Retry the same owned cleanup after [`LocalError::CleanupPending`].
    ///
    /// # Errors
    ///
    /// Returns [`LocalError::CleanupPending`] while the operation still has an
    /// unsettled task, a retained pin or a failing cleanup.
    pub(crate) fn retry_cleanup(&self, id: LocalOperationId) -> Result<(), LocalError> {
        {
            let state = self.inner.lock();
            let record = state.record(id).ok_or(LocalError::UnknownOperation)?;
            if record.phase != Phase::Retiring
                || !record.settled
                || record.pins > 0
                || record.calls_waiting > 0
                || record.calls_active > 0
                || record.cleanup_running
                || record.uncertain
            {
                return Err(LocalError::CleanupPending(id));
            }
        }
        self.inner.drive_release(id)
    }

    /// Close new admission and begin the bounded graceful drain.
    ///
    /// Queued attempts are discarded and installation becomes impossible
    /// immediately, but already admitted work and its issued scopes finish
    /// during the grace interval. Cancellation is signalled only at the earlier
    /// applicable opening deadline or the 30-second grace expiry.
    pub(crate) fn begin_drain(&self) -> DrainOutcome {
        self.close(Admission::Draining(Instant::now() + DRAIN_INTERVAL))
    }

    /// Close new admission and signal immediate cooperative shutdown.
    pub(crate) fn shutdown(&self) -> DrainOutcome {
        self.close(Admission::Shutdown)
    }

    fn close(&self, admission: Admission) -> DrainOutcome {
        let mut ids = [None; MAX_LOCAL_RECORDS];
        let mut count = 0;
        {
            let mut state = self.inner.lock();
            state.close_new(admission);
            if matches!(admission, Admission::Draining(_)) {
                state.discard_all_queued();
                let node_deadline = state.node_deadline;
                let now = Instant::now();
                for record in &mut state.records {
                    record.retire_if_due(node_deadline, now);
                }
            } else {
                let mut report = ReconcileReport::default();
                state.cancel_all(&mut report);
            }
            for record in &state.records {
                ids[count] = Some(record.id);
                count += 1;
            }
        }
        for id in ids[..count].iter().flatten() {
            let _ = self.inner.drive_release(*id);
        }
        // The supervised timer handles future expiry; this pass also fences
        // boundaries already due when a repeated drain is observed.
        OwnerInner::ensure_timer(&self.inner);
        let state = self.inner.lock();
        if state.records.is_empty() && state.quarantine().is_none() {
            DrainOutcome::Complete
        } else {
            DrainOutcome::Pending {
                outstanding: u32::try_from(state.records.len()).unwrap_or(u32::MAX),
                cleanup_pending: state.quarantine().is_some(),
            }
        }
    }

    /// Observe one proof and apply every lifecycle consequence.
    ///
    /// An unchanged or duplicate observation performs no task, store call or
    /// physical charge scan; it can only release already-settled operations.
    pub(crate) fn reconcile(&self) -> ReconcileReport {
        let observed = self.inner.proof.observe();
        // The test boundary can consume time after observation but before the
        // owner lock, just as lock contention can in production.
        #[cfg(test)]
        OwnerInner::run_reconcile_hook(&self.inner.reconcile_before_lock);
        let before_released;
        let mut report = ReconcileReport::default();
        let mut ids = [None; MAX_LOCAL_RECORDS];
        let mut count = 0;
        {
            let mut state = self.inner.lock();
            // A proof that expired while this lock was contended cannot make a
            // lifecycle decision using a stale pre-lock sample.
            let now = self.inner.reconcile_now();
            before_released = state.released;
            // One node-versus-exact classification from the single observed
            // snapshot decides whether the whole owner or only an exact record
            // is fenced.
            let node_lost = match &observed {
                Err(_) => true,
                Ok(snapshot) => self.inner.node_loss(snapshot, state.lifetime, now),
            };
            let mut earliest_live_deadline: Option<Instant> = None;
            if node_lost {
                report.proof_failed = observed.is_err();
                // An owner that never accepted a lifetime and owns no record has
                // nothing to fence; it still requires a fresh valid observation
                // before any work, so a transient failure does not poison it.
                if state.lifetime.is_some() || !state.records.is_empty() {
                    report.admission_closed = state.close_new(Admission::Closed);
                    state.cancel_all(&mut report);
                    state.mark_proof_rejected();
                }
            } else if let Ok(snapshot) = &observed {
                let node_deadline = state.node_deadline;
                let mut discard = [None; MAX_LOCAL_RECORDS];
                let mut discard_count = 0;
                for record in &mut state.records {
                    // One observed snapshot drives the same exact per-assignment
                    // validator used at admission, dispatch and installation.
                    let valid = self
                        .inner
                        .validate_assignment(snapshot, record.id.assignment, now)
                        .is_ok();
                    if record.phase == Phase::Queued {
                        if !valid {
                            discard[discard_count] = Some(record.id);
                            discard_count += 1;
                        }
                        continue;
                    }
                    let due = record.due_outcome(node_deadline, now);
                    // A timer may already have retired an overdue opening and
                    // recorded its deadline outcome without reconcile observing
                    // it; report that deadline exactly once.
                    let unreported_deadline = record.outcome == Some(OperationOutcome::Deadline)
                        && !record.deadline_reported;
                    if (due.is_some() || unreported_deadline) && !record.deadline_reported {
                        report.deadlines = report.deadlines.saturating_add(1);
                        record.deadline_reported = true;
                    }
                    if due.is_some() || !valid {
                        let already =
                            record.phase == Phase::Retiring && !record.live.load(Ordering::Acquire);
                        if !already {
                            report.cancelled = report.cancelled.saturating_add(1);
                        }
                        record.retire_with(due.unwrap_or(OperationOutcome::ProofRejected));
                    }
                    if let Some(deadline) = record.phase_deadline(node_deadline) {
                        earliest_live_deadline = Some(
                            earliest_live_deadline
                                .map_or(deadline, |current| current.min(deadline)),
                        );
                    }
                }
                for id in discard[..discard_count].iter().flatten() {
                    state.discard_queued(*id);
                }
            }
            #[cfg(test)]
            OwnerInner::run_reconcile_hook(&self.inner.reconcile_after_scan);
            // The bounded exact-record pass can itself cross the captured
            // lease boundary. Fence the whole owner while the decision remains
            // locked, using the same observation and no placement rescan.
            let final_now = self.inner.reconcile_now();
            let lease_crossed = !node_lost
                && (state.lifetime.is_some() || !state.records.is_empty())
                && observed
                    .as_ref()
                    .ok()
                    .and_then(ProofSnapshot::lease)
                    .is_some_and(|lease| !lease.is_fresh(final_now));
            if lease_crossed {
                report.admission_closed = state.close_new(Admission::Closed);
                state.cancel_all(&mut report);
                state.mark_proof_rejected();
            } else if !node_lost
                && earliest_live_deadline.is_some_and(|deadline| final_now >= deadline)
            {
                let node_deadline = state.node_deadline;
                for record in &mut state.records {
                    if let Some(outcome) = record.due_outcome(node_deadline, final_now) {
                        if !record.deadline_reported {
                            report.deadlines = report.deadlines.saturating_add(1);
                            record.deadline_reported = true;
                        }
                        report.cancelled = report.cancelled.saturating_add(1);
                        record.retire_with(outcome);
                    }
                }
            }
            for record in &state.records {
                ids[count] = Some(record.id);
                count += 1;
            }
        }
        for id in ids[..count].iter().flatten() {
            let _ = self.inner.drive_release(*id);
        }
        {
            let state = self.inner.lock();
            report.released =
                u32::try_from(state.released.saturating_sub(before_released)).unwrap_or(u32::MAX);
            report.pending = u32::try_from(state.records.len()).unwrap_or(u32::MAX);
            report.cleanup_pending = state.quarantine().is_some();
        }
        report
    }

    /// Await the actual settlement of one supervised task.
    ///
    /// The waiter is registered with the notification *before* the settlement
    /// state is inspected, so a settlement between the check and the await can
    /// never be lost.
    ///
    /// # Errors
    ///
    /// Returns [`LocalError::UnknownOperation`] when no record exists.
    pub(crate) async fn wait_settled(&self, id: LocalOperationId) -> Result<(), LocalError> {
        self.wait_settled_with(id, || {}).await
    }

    async fn wait_settled_with<F: FnOnce()>(
        &self,
        id: LocalOperationId,
        before_await: F,
    ) -> Result<(), LocalError> {
        let mut before_await = Some(before_await);
        loop {
            let notified = self.inner.settled.notified();
            tokio::pin!(notified);
            // Register the waiter before inspecting state. `notify_waiters`
            // from `settle` can therefore never be missed.
            notified.as_mut().enable();
            {
                let state = self.inner.lock();
                match state.record(id) {
                    // An absent record has no unsettled task: settlement and
                    // owned release already happened.
                    None => return Ok(()),
                    Some(record) if record.settled => return Ok(()),
                    Some(_) => {}
                }
            }
            if let Some(hook) = before_await.take() {
                hook();
            }
            notified.await;
        }
    }

    /// Await actual record release after settlement, pins and verified cleanup.
    pub(crate) async fn wait_released(&self, id: LocalOperationId) -> Result<(), LocalError> {
        loop {
            let notified = self.inner.released.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            {
                let state = self.inner.lock();
                if state.record(id).is_none() {
                    return Ok(());
                }
            }
            notified.await;
        }
    }

    /// Test-only deterministic check/notify interleaving hook.
    #[cfg(test)]
    pub(crate) async fn wait_settled_hooked(
        &self,
        id: LocalOperationId,
        hook: impl FnOnce(),
    ) -> Result<(), LocalError> {
        self.wait_settled_with(id, hook).await
    }

    /// Inject a generation value for the overflow negative control.
    #[cfg(test)]
    pub(crate) fn force_next_generation(&self, value: u64) {
        self.inner.lock().next_generation = value;
    }

    /// Inject one-shot time consumption at the final GET credit-lock boundary.
    #[cfg(test)]
    pub(crate) fn force_commit_clock_offset(&self, offset: Option<Duration>) {
        self.inner.gate.set_commit_clock_offset(offset);
    }

    /// How many final GET commits sampled their monotone time.
    #[cfg(test)]
    pub(crate) fn credit_commit_samples(&self) -> u32 {
        self.inner.gate.commit_samples()
    }

    /// Arm one test-only lifecycle witness for an existing retained operation.
    ///
    /// Registration happens under the owner lock before any drain, deadline or
    /// explicit cancellation can transition the target. The witness records the
    /// source instants of the first cancellation and exact record removal.
    #[cfg(test)]
    pub(crate) fn watch_lifecycle(
        &self,
        id: LocalOperationId,
    ) -> Result<LifecycleWatch, LocalError> {
        let mut state = self.inner.lock();
        let record = state.record_mut(id).ok_or(LocalError::UnknownOperation)?;
        match record.phase {
            Phase::Opening | Phase::Active => {}
            Phase::Queued => return Err(LocalError::Stale(id)),
            Phase::Retiring => return Err(LocalError::Cancelled(id)),
        }
        if record.cancellation.is_cancelled() || !record.live.load(Ordering::Acquire) {
            return Err(LocalError::Cancelled(id));
        }
        if record.lifecycle_watch.is_some() {
            return Err(LocalError::InvalidConfiguration);
        }
        let watch = LifecycleWatch::new();
        record.lifecycle_watch = Some(watch.clone());
        Ok(watch)
    }

    /// Shorten one opening boundary so the acquisition deadline branch can be
    /// exercised deterministically before the supervision timer runs.
    #[cfg(test)]
    pub(crate) fn force_opening_boundary(&self, id: LocalOperationId, boundary: Instant) {
        if let Some(record) = self.inner.lock().record_mut(id) {
            record.opening_deadline = boundary;
        }
    }

    /// Advance only the supervision observation clock for deterministic
    /// deadline retirement controls.
    #[cfg(test)]
    pub(crate) fn force_reconcile_clock_offset(&self, offset: Duration) {
        *self
            .inner
            .reconcile_clock_offset
            .lock()
            .expect("reconcile clock lock") = offset;
    }

    /// Drive the real settlement path with an explicit identity so a stale
    /// generation can be exercised without fabricating state.
    #[cfg(test)]
    pub(crate) fn settle_for_test(&self, id: LocalOperationId, outcome: OpenOutcome) {
        self.inner.settle(id, outcome);
    }
}

fn role_of(assignment: Assignment) -> PhysicalRole {
    match assignment.role() {
        AssignmentRole::Reader => PhysicalRole::Reader,
        AssignmentRole::WriterIntent => PhysicalRole::Writer,
    }
}
