//! Production Search Node supervisor composition.
//!
//! One host owns one locked persistent root, one guarded membership session,
//! one shared proof owner for the reader/writer adapters, one bounded
//! reconciliation loop, one local slot observer and one authenticated lifecycle
//! listener. The membership loop is independent of storage bootstrap and only
//! schedules one second after each completed successful tick.

#![allow(clippy::manual_async_fn)]

use std::collections::BTreeMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

use quervant_core::remote::RemoteTransferConfig;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use crate::control::lifecycle::{LifecycleHost, LocalSlotObserver, SlotObserver};
use crate::control::{
    Advertisement, Assignment, AssignmentRole, ControlReader, ControlView, Incarnation, NodeAgent,
    NodeId, NodeTick, ReaderMode,
};
use crate::local::{
    GuardedReaderAuthority, GuardedWriterAuthority, LocalOwner, LocalProofSource, NodeProofShare,
    ReaderAuthority, ReaderConfig, ReaderError, ReaderLifecycle, ReaderObservation,
    WriterAuthority, WriterConfig, WriterError, WriterLifecycle, WriterObservation,
    WriterPublicationTransport,
};
use crate::rpc::authority::{AuthorityCallResult, AuthorityClient, AuthorityClientConfig};
use crate::rpc::client::{CallError, TransportFailure};
use crate::rpc::lifecycle::LifecycleServer;
use crate::rpc::tls::ClientTlsMaterial;
use crate::service::lifecycle::LifecycleService;
use crate::service::{HeaderInput, RpcLimits};

use super::backoff::{RetryBackoff, is_fatal_control, is_recoverable_transport};
use super::build_s3_store;
use super::config::{HostError, NodeConfig};
use super::lock::NodeRootLock;
use std::time::Instant;

const READER_DIR: &str = "reader";
const WRITER_DIR: &str = "writer";
const LOCK_FILE: &str = ".quervant-node.lock";
const MAX_HOST_READER_ASSIGNMENTS: usize = 128;
const MAX_HOST_WRITER_ASSIGNMENTS: usize = 128;
const MAX_DRAIN_WAIT: Duration = Duration::from_secs(30);
const RECONCILE_DELAY: Duration = Duration::from_millis(250);

type AssignmentKey = (u64, u32, u8, u64, u64, u64);

fn assignment_key(assignment: Assignment) -> AssignmentKey {
    (
        assignment.shard().index().get(),
        assignment.shard().shard(),
        match assignment.role() {
            AssignmentRole::Reader => 1,
            AssignmentRole::WriterIntent => 2,
        },
        assignment.node_id().get(),
        assignment.incarnation().get(),
        assignment.assignment_revision().get(),
    )
}

fn validate_root_layout(lock: &NodeRootLock) -> Result<(), HostError> {
    let entries = std::fs::read_dir(lock.root()).map_err(|_| HostError::UnsafeFile)?;
    for entry in entries {
        let entry = entry.map_err(|_| HostError::UnsafeFile)?;
        let name = entry.file_name();
        let allowed = name == READER_DIR || name == WRITER_DIR || name == LOCK_FILE;
        if !allowed {
            return Err(HostError::UnsafeFile);
        }
        let metadata =
            std::fs::symlink_metadata(entry.path()).map_err(|_| HostError::UnsafeFile)?;
        if metadata.file_type().is_symlink() {
            return Err(HostError::UnsafeFile);
        }
        if name == LOCK_FILE {
            if !metadata.file_type().is_file() {
                return Err(HostError::UnsafeFile);
            }
        } else if !metadata.file_type().is_dir() {
            return Err(HostError::UnsafeFile);
        }
    }
    Ok(())
}

/// Lazy owner of one healthy Authority channel for the unchanged node security
/// context. It connects only when a writer publication operation needs it and
/// reuses the connected channel while its endpoint/TLS/pin configuration stays
/// identical. A transport failure discards the cached channel for the next
/// fresh connection attempt.
struct LazyAuthorityPublisher {
    endpoint: String,
    cert: Vec<u8>,
    key: Vec<u8>,
    ca: Vec<u8>,
    dns_name: String,
    pinned_leaf: [u8; 32],
    client: tokio::sync::Mutex<Option<Arc<AuthorityClient>>>,
}

impl LazyAuthorityPublisher {
    fn new(config: &NodeConfig) -> Self {
        Self {
            endpoint: config.authority_endpoint.clone(),
            cert: config.authority_cert.clone(),
            key: config.authority_key.clone(),
            ca: config.authority_ca.clone(),
            dns_name: config.authority_dns_name.clone(),
            pinned_leaf: config.authority_pinned_leaf,
            client: tokio::sync::Mutex::new(None),
        }
    }

    async fn connected(&self) -> Result<Arc<AuthorityClient>, CallError> {
        let mut guard = self.client.lock().await;
        if let Some(client) = guard.as_ref() {
            return Ok(Arc::clone(client));
        }
        let tls = ClientTlsMaterial::new(
            self.cert.clone(),
            self.key.clone(),
            self.ca.clone(),
            self.dns_name.clone(),
        )
        .map_err(|_| CallError::Transport(TransportFailure::TlsOrConnect))?;
        let config = AuthorityClientConfig::new(self.endpoint.clone(), tls, self.pinned_leaf)
            .map_err(|_| CallError::Transport(TransportFailure::TlsOrConnect))?;
        let client = Arc::new(AuthorityClient::connect(config).await?);
        *guard = Some(Arc::clone(&client));
        #[cfg(test)]
        super::test_support::record_authority_channel();
        Ok(client)
    }

    async fn invalidate_if_same(&self, client: &Arc<AuthorityClient>) {
        let mut guard = self.client.lock().await;
        if guard
            .as_ref()
            .is_some_and(|cached| Arc::ptr_eq(cached, client))
        {
            *guard = None;
        }
    }
}

impl WriterPublicationTransport for LazyAuthorityPublisher {
    fn publish_generation<'a>(
        &'a self,
        header: HeaderInput,
        attempt: crate::publication::PublishAttempt,
        timeout: Duration,
        cancel: &'a CancellationToken,
    ) -> Pin<Box<dyn Future<Output = Result<AuthorityCallResult, CallError>> + Send + 'a>> {
        Box::pin(async move {
            let client = self.connected().await?;
            let result = client
                .publish_generation(header, attempt, timeout, cancel)
                .await;
            if matches!(result, Err(CallError::Transport(_))) {
                self.invalidate_if_same(&client).await;
            }
            result
        })
    }

    fn reconcile_publication<'a>(
        &'a self,
        header: HeaderInput,
        intent: crate::publication::PublicationIntent,
        timeout: Duration,
        cancel: &'a CancellationToken,
    ) -> Pin<Box<dyn Future<Output = Result<AuthorityCallResult, CallError>> + Send + 'a>> {
        Box::pin(async move {
            let client = self.connected().await?;
            let result = client
                .reconcile_publication(header, intent, timeout, cancel)
                .await;
            if matches!(result, Err(CallError::Transport(_))) {
                self.invalidate_if_same(&client).await;
            }
            result
        })
    }
}

#[derive(Default)]
struct DesiredWork {
    readers: BTreeMap<AssignmentKey, (Assignment, ReaderMode)>,
    writers: BTreeMap<AssignmentKey, Assignment>,
}

fn collect_desired_work(
    view: &ControlView,
    node: NodeId,
    incarnation: Incarnation,
) -> Result<DesiredWork, HostError> {
    let mut work = DesiredWork::default();
    for managed in view.managed() {
        for shard in managed.shards() {
            if let Some(writer) = shard.writer()
                && writer.node_id() == node
                && writer.incarnation() == incarnation
            {
                work.writers.entry(assignment_key(writer)).or_insert(writer);
                if work.writers.len() > MAX_HOST_WRITER_ASSIGNMENTS {
                    return Err(HostError::ControlFatal);
                }
            }
            for reader in shard.readers() {
                let assignment = *reader.assignment();
                if assignment.node_id() != node || assignment.incarnation() != incarnation {
                    continue;
                }
                work.readers
                    .entry(assignment_key(assignment))
                    .or_insert((assignment, reader.desired_mode()));
                if work.readers.len() > MAX_HOST_READER_ASSIGNMENTS {
                    return Err(HostError::ControlFatal);
                }
            }
        }
    }
    Ok(work)
}

/// The bounded local-status reporting seam used by the host reconcile cycle.
///
/// Production binds it to the shared [`GuardedReaderAuthority`]; the native
/// host fixture supplies an exact recording reporter without weakening the
/// lifecycle's fresh evidence path.
trait NodeReportAuthority: Send + Sync {
    fn report_status<'a, S: quervant_objectstore::ObjectStore + 'static>(
        &'a self,
        lifecycle: &'a ReaderLifecycle<S>,
        assignment: Assignment,
    ) -> Pin<
        Box<
            dyn Future<Output = Result<crate::control::GuardedReportOutcome, ReaderError>>
                + Send
                + 'a,
        >,
    >;

    fn clear_completed(&self);
}

impl NodeReportAuthority for GuardedReaderAuthority {
    fn report_status<'a, S: quervant_objectstore::ObjectStore + 'static>(
        &'a self,
        lifecycle: &'a ReaderLifecycle<S>,
        assignment: Assignment,
    ) -> Pin<
        Box<
            dyn Future<Output = Result<crate::control::GuardedReportOutcome, ReaderError>>
                + Send
                + 'a,
        >,
    > {
        Box::pin(GuardedReaderAuthority::report_status(
            self, lifecycle, assignment,
        ))
    }

    fn clear_completed(&self) {
        GuardedReaderAuthority::clear_completed(self);
    }
}

struct NodeRuntime<S: quervant_objectstore::ObjectStore + 'static, R: NodeReportAuthority> {
    reader: Arc<ReaderLifecycle<S>>,
    writer: Arc<WriterLifecycle<S>>,
    reader_authority: Arc<R>,
    node: NodeId,
    incarnation: Incarnation,
    known_readers: BTreeMap<AssignmentKey, Assignment>,
    known_writers: BTreeMap<AssignmentKey, Assignment>,
    desired_drains: Vec<Assignment>,
    cycles: u64,
    report_attempts: u64,
    enrolled_once: bool,
}

impl<S: quervant_objectstore::ObjectStore + 'static, R: NodeReportAuthority> NodeRuntime<S, R> {
    async fn reconcile_cycle(&mut self, view: &ControlView) -> Result<(), HostError> {
        let work = collect_desired_work(view, self.node, self.incarnation)?;
        self.reconcile_work(work).await?;
        self.cycles = self.cycles.saturating_add(1);
        #[cfg(test)]
        self.publish_cycle_snapshot();
        Ok(())
    }

    #[cfg(test)]
    fn publish_cycle_snapshot(&self) {
        let Some(hooks) = super::test_support::active() else {
            return;
        };
        let owner = self.reader.owner().snapshot();
        hooks.publish(super::test_support::HostCycleSnapshot {
            cycles: self.cycles,
            report_attempts: self.report_attempts,
            records: owner.records,
            queued: owner.queued,
            unsettled_tasks: owner.unsettled_tasks,
            pins: owner.pins,
            predispatch_calls: owner.predispatch_calls,
            active_calls: owner.active_calls,
            tasks_started: owner.tasks_started,
            released: owner.released,
            peak_reader_slots: owner.peak.reader_slots(),
            peak_writer_slots: owner.peak.writer_slots(),
            peak_materialization_slots: owner.peak.materialization_slots(),
            peak_memory_mib: owner.peak.memory_mib(),
            peak_workspace_mib: owner.peak.workspace_mib(),
            reader_core_opens: self.reader.core_opens(),
            reader_qpub_reads: self.reader.qpub_reads(),
            reader_evidence_observations: self.reader.evidence_observations(),
            writer_core_opens: self.writer.core_opens(),
            writer_qpub_reads: self.writer.qpub_reads(),
            writer_evidence_observations: self.writer.evidence_observations(),
            authority_channels: hooks.authority_channels(),
            control_view_attempts: hooks.control_view_attempts(),
            control_view_completions: hooks.control_view_completions(),
            control_connect_attempts: hooks.control_connect_attempts(),
            control_physical_dials: hooks.control_physical_dials(),
            membership_attempts: hooks.membership_attempts(),
            membership_completions: hooks.membership_completions(),
            reconcile_attempts: hooks.reconcile_attempts(),
            reconcile_completions: hooks.reconcile_completions(),
        });
    }

    async fn reconcile_work(&mut self, work: DesiredWork) -> Result<(), HostError> {
        // Derive exact stale identities and every desired Drain identity from
        // the already collected bounded maps before any awaited work.
        let stale_readers: Vec<(AssignmentKey, Assignment)> = self
            .known_readers
            .iter()
            .filter(|(key, _)| !work.readers.contains_key(key))
            .map(|(key, assignment)| (*key, *assignment))
            .collect();
        let stale_writers: Vec<(AssignmentKey, Assignment)> = self
            .known_writers
            .iter()
            .filter(|(key, _)| !work.writers.contains_key(key))
            .map(|(key, assignment)| (*key, *assignment))
            .collect();
        let desired_drains: Vec<Assignment> = work
            .readers
            .values()
            .filter(|(_, mode)| *mode == ReaderMode::Drain)
            .map(|(assignment, _)| *assignment)
            .collect();
        // Close new admission and positive probes synchronously for each
        // removed identity and each desired Drain while retaining installed
        // handles, pins and charges so eligible replacement can overlap before
        // physical retirement. No earlier Assign reconciliation may interleave.
        for (_, assignment) in &stale_readers {
            self.reader.fence_assignment(*assignment);
        }
        for assignment in &desired_drains {
            self.reader.fence_assignment(*assignment);
        }
        for (_, assignment) in &stale_writers {
            self.writer.fence_assignment(*assignment);
        }
        // Retain exact desired Drain identities and their cleanup/report intent
        // before any awaited work so an early cancel or fatal error cannot lose
        // them.
        self.desired_drains = desired_drains.clone();
        for assignment in &desired_drains {
            self.known_readers
                .insert(assignment_key(*assignment), *assignment);
        }
        for (key, (assignment, mode)) in &work.readers {
            if *mode == ReaderMode::Assign {
                self.known_readers.insert(*key, *assignment);
                let reader_result = self.reader.reconcile(*assignment).await;
                #[cfg(test)]
                super::test_support::record_assignment_reconcile(
                    "READER",
                    *assignment,
                    match &reader_result {
                        Ok(_) => "OK",
                        Err(crate::local::ReaderError::WorkspaceResidue) => "WORKSPACE_RESIDUE",
                        Err(crate::local::ReaderError::EnrollmentUnavailable) => {
                            "ENROLLMENT_UNAVAILABLE"
                        }
                        Err(_) => "REFUSED",
                    },
                );
                match reader_result {
                    Ok(_) => {
                        self.enrolled_once = true;
                        self.report_attempts = self.report_attempts.saturating_add(1);
                        if self
                            .reader_authority
                            .report_status(&self.reader, *assignment)
                            .await
                            .is_err()
                        {
                            self.reader_authority.clear_completed();
                        }
                    }
                    Err(ReaderError::EnrollmentUnavailable) if self.enrolled_once => {
                        return Err(HostError::ControlFatal);
                    }
                    Err(_) => {}
                }
            }
        }
        // Retire exact desired Drain rows only after Assign reconciliation and
        // report Released only for an exact desired Drain after observed
        // physical release.
        for assignment in &desired_drains {
            let _ = self.reader.cancel(*assignment);
            if self.reader.status(*assignment).observation == ReaderObservation::Released {
                self.report_attempts = self.report_attempts.saturating_add(1);
                if self
                    .reader_authority
                    .report_status(&self.reader, *assignment)
                    .await
                    .is_err()
                {
                    self.reader_authority.clear_completed();
                }
            }
        }
        for (key, assignment) in &work.writers {
            self.known_writers.insert(*key, *assignment);
            let writer_result = self.writer.reconcile(*assignment).await;
            #[cfg(test)]
            super::test_support::record_assignment_reconcile(
                "WRITER",
                *assignment,
                match &writer_result {
                    Ok(_) => "OK",
                    Err(crate::local::WriterError::WorkspaceResidue) => "WORKSPACE_RESIDUE",
                    Err(crate::local::WriterError::EnrollmentUnavailable) => {
                        "ENROLLMENT_UNAVAILABLE"
                    }
                    Err(_) => "REFUSED",
                },
            );
            match writer_result {
                Ok(_) => self.enrolled_once = true,
                Err(WriterError::EnrollmentUnavailable) if self.enrolled_once => {
                    return Err(HostError::ControlFatal);
                }
                Err(_) => {}
            }
        }
        // Retire stale identities only after replacement work has started or
        // completed. Keep failed cleanup identities so a later cycle retries
        // only their exact owned cleanup.
        for (key, assignment) in stale_readers {
            let _ = self.reader.retire_assignment(assignment);
            if self.reader.status(assignment).observation == ReaderObservation::Released {
                self.known_readers.remove(&key);
            }
        }
        for (key, assignment) in stale_writers {
            let _ = self.writer.retire_assignment(assignment);
            if self.writer.status(assignment).observation == WriterObservation::Released {
                self.known_writers.remove(&key);
            }
        }
        Ok(())
    }
}

async fn wait_or_cancel(cancel: &CancellationToken, delay: Duration) {
    tokio::select! {
        biased;
        () = cancel.cancelled() => {}
        () = tokio::time::sleep(delay) => {}
    }
}

fn node_error_fatal(error: crate::control::ControlError) -> bool {
    is_fatal_control(error) || !is_recoverable_transport(error)
}

struct NodeMembershipSource {
    share: Arc<NodeProofShare>,
}

impl NodeMembershipSource {
    fn new(share: Arc<NodeProofShare>) -> Self {
        Self { share }
    }
}

trait MembershipSource: Send {
    fn tick(&mut self) -> impl Future<Output = crate::control::ControlResult<NodeTick>> + Send;
    fn clear_completed(&mut self);
}

impl MembershipSource for NodeMembershipSource {
    fn tick(&mut self) -> impl Future<Output = crate::control::ControlResult<NodeTick>> + Send {
        async move {
            let mut agent = self.share.agent().lock_owned().await;
            agent.tick().await
        }
    }

    fn clear_completed(&mut self) {
        self.share.clear_completed();
    }
}

async fn membership_loop<M: MembershipSource>(
    mut source: M,
    cancel: CancellationToken,
    fatal: mpsc::Sender<HostError>,
) {
    #[cfg(test)]
    super::test_support::block_if_configured(super::test_support::BlockPoint::Membership);
    let mut backoff = RetryBackoff::new();
    #[cfg(test)]
    let mut paused_once = false;
    loop {
        if cancel.is_cancelled() {
            return;
        }
        #[cfg(test)]
        let result = {
            super::test_support::record_membership_attempt();
            let attempt =
                super::test_support::begin_loop_attempt(super::test_support::LoopKind::Membership);
            let result = super::test_support::with_loop_attribution(
                super::test_support::LoopKind::Membership,
                attempt,
                source.tick(),
            )
            .await;
            super::test_support::record_membership_completion();
            super::test_support::complete_loop_attempt(
                super::test_support::LoopKind::Membership,
                attempt,
                super::test_support::membership_result_class(&result),
            );
            result
        };
        #[cfg(not(test))]
        let result = source.tick().await;
        #[cfg(test)]
        let was_registered = matches!(result, Ok(NodeTick::Registered { .. }));
        match result {
            Ok(NodeTick::Registered { .. } | NodeTick::Renewed { .. }) => {
                #[cfg(test)]
                if was_registered && !paused_once {
                    paused_once = true;
                    super::test_support::pause_membership_after_register(&cancel).await;
                    if cancel.is_cancelled() {
                        return;
                    }
                }
                #[cfg(test)]
                if let Some(fault) =
                    super::test_support::loop_fault(super::test_support::BlockPoint::Membership)
                {
                    match fault {
                        super::test_support::LoopFault::Return => return,
                        super::test_support::LoopFault::Panic => {
                            panic!("scripted membership worker panic")
                        }
                    }
                }
                backoff.reset();
                wait_or_cancel(&cancel, backoff.steady_delay()).await;
            }
            Ok(NodeTick::Busy) => {
                wait_or_cancel(&cancel, backoff.next_delay()).await;
            }
            Err(error) => {
                source.clear_completed();
                if node_error_fatal(error) || !is_recoverable_transport(error) {
                    let _ = fatal.send(HostError::ControlFatal).await;
                    return;
                }
                let delay = backoff.next_delay();
                wait_or_cancel(&cancel, delay).await;
            }
        }
    }
}

trait ReconcileViewSource: Send {
    fn view(&mut self) -> impl Future<Output = crate::control::ControlResult<ControlView>> + Send;
}

impl ReconcileViewSource for ControlReader {
    fn view(&mut self) -> impl Future<Output = crate::control::ControlResult<ControlView>> + Send {
        async move { ControlReader::view(self).await }
    }
}

trait ReconcileCycle {
    fn reconcile_cycle<'a>(
        &'a mut self,
        view: &'a ControlView,
    ) -> impl Future<Output = Result<(), HostError>> + Send + 'a;
}

impl<S, R> ReconcileCycle for NodeRuntime<S, R>
where
    S: quervant_objectstore::ObjectStore + Send + Sync + 'static,
    R: NodeReportAuthority + 'static,
{
    fn reconcile_cycle<'a>(
        &'a mut self,
        view: &'a ControlView,
    ) -> impl Future<Output = Result<(), HostError>> + Send + 'a {
        async move { NodeRuntime::reconcile_cycle(self, view).await }
    }
}

async fn reconcile_loop<V: ReconcileViewSource, T: ReconcileCycle + ?Sized>(
    mut views: V,
    runtime: &mut T,
    cancel: CancellationToken,
    fatal: mpsc::Sender<HostError>,
) {
    #[cfg(test)]
    super::test_support::block_if_configured(super::test_support::BlockPoint::Reconcile);
    let mut backoff = RetryBackoff::new();
    loop {
        if cancel.is_cancelled() {
            return;
        }
        #[cfg(test)]
        super::test_support::integration_reconcile_gate(&cancel).await;
        #[cfg(test)]
        let (view, attempt_id) = {
            super::test_support::record_reconcile_attempt();
            super::test_support::record_control_view_attempt();
            let attempt =
                super::test_support::begin_loop_attempt(super::test_support::LoopKind::View);
            let view = super::test_support::with_loop_attribution(
                super::test_support::LoopKind::View,
                attempt,
                views.view(),
            )
            .await;
            super::test_support::record_reconcile_completion();
            super::test_support::record_control_view_completion();
            super::test_support::complete_loop_attempt(
                super::test_support::LoopKind::View,
                attempt,
                super::test_support::view_result_class(&view),
            );
            (view, attempt)
        };
        #[cfg(not(test))]
        let view = views.view().await;
        match view {
            Ok(view) => {
                backoff.reset();
                if let Err(error) = runtime.reconcile_cycle(&view).await {
                    let _ = fatal.send(error).await;
                    return;
                }
                #[cfg(test)]
                if let Some(fault) =
                    super::test_support::loop_fault(super::test_support::BlockPoint::Reconcile)
                {
                    match fault {
                        super::test_support::LoopFault::Return => return,
                        super::test_support::LoopFault::Panic => {
                            panic!("scripted reconcile worker panic")
                        }
                    }
                }
                wait_or_cancel(&cancel, RECONCILE_DELAY).await;
            }
            Err(error) => {
                if is_fatal_control(error) && !is_recoverable_transport(error) {
                    let _ = fatal.send(HostError::ControlFatal).await;
                    return;
                }
                let delay = backoff.next_delay();
                #[cfg(test)]
                if super::test_support::r05_skip_reconcile_wait(attempt_id) {
                    continue;
                }
                wait_or_cancel(&cancel, delay).await;
            }
        }
    }
}

pub(super) fn owner_physically_settled(owner: &crate::local::OwnerSnapshot) -> bool {
    owner.records == 0
        && owner.queued == 0
        && owner.unsettled_tasks == 0
        && owner.pins == 0
        && owner.predispatch_calls == 0
        && owner.active_calls == 0
        && !owner.cleanup_pending
}

async fn drain_runtime<S: quervant_objectstore::ObjectStore + 'static, R: NodeReportAuthority>(
    runtime: &mut NodeRuntime<S, R>,
    service: &LifecycleService,
) -> bool {
    let deadline = Instant::now() + MAX_DRAIN_WAIT;
    let mut settled = false;
    loop {
        // Retry only the exact owned cleanup identities already retained by
        // this host; foreign entries are never touched.
        for assignment in runtime.known_readers.values() {
            let _ = runtime.reader.retry_cleanup(*assignment);
        }
        for assignment in runtime.known_writers.values() {
            let _ = runtime.writer.retry_cleanup(*assignment);
        }
        for assignment in runtime.desired_drains.clone() {
            let _ = runtime.reader.retry_cleanup(assignment);
        }
        let owner = runtime.reader.owner().snapshot();
        let workspace_clean =
            runtime.reader.verified_workspace_clean() && runtime.writer.verified_workspace_clean();
        if owner_physically_settled(&owner) && workspace_clean && service.active_work() == 0 {
            settled = true;
            break;
        }
        if owner.cleanup_pending || !workspace_clean {
            // A dirty or failing/quarantined workspace remains charged for
            // restart; a timeout is never proof of release.
            break;
        }
        if Instant::now() >= deadline {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    if settled {
        // Report actual Released only for exact desired Drain rows whose
        // lifecycle independently reports physical release.
        for assignment in runtime.desired_drains.clone() {
            if runtime.reader.status(assignment).observation == ReaderObservation::Released {
                runtime.report_attempts = runtime.report_attempts.saturating_add(1);
                if runtime
                    .reader_authority
                    .report_status(&runtime.reader, assignment)
                    .await
                    .is_err()
                {
                    runtime.reader_authority.clear_completed();
                    return false;
                }
            }
        }
    }
    settled
}

struct QuarantineState<S: quervant_objectstore::ObjectStore + 'static, R: NodeReportAuthority> {
    lock: Option<NodeRootLock>,
    server_task: Option<tokio::task::JoinHandle<Result<(), HostError>>>,
    membership_task: Option<tokio::task::JoinHandle<()>>,
    reconcile_task: Option<tokio::task::JoinHandle<NodeRuntime<S, R>>>,
    runtime: Option<NodeRuntime<S, R>>,
    service: Option<Arc<LifecycleService>>,
}

/// Retain process ownership of the root lock until every detached owned task
/// has actually joined and the shared owner/workspace/service settlement is
/// verified. If settlement cannot be verified, keep the lock without polling
/// for the remaining process lifetime.
async fn quarantine_owned_work<
    S: quervant_objectstore::ObjectStore + 'static,
    R: NodeReportAuthority,
>(
    mut state: QuarantineState<S, R>,
    early_drop_lock: bool,
) {
    if early_drop_lock {
        drop(state.lock.take());
        #[cfg(test)]
        super::test_support::record_quarantine_decision(
            super::test_support::QuarantineDecision::EarlyDrop,
        );
    }
    let mut joined_clean = true;
    if let Some(task) = state.server_task.take()
        && !matches!(task.await, Ok(Ok(())))
    {
        joined_clean = false;
    }
    if let Some(task) = state.membership_task.take()
        && !matches!(task.await, Ok(()))
    {
        joined_clean = false;
    }
    if let Some(task) = state.reconcile_task.take() {
        match task.await {
            Ok(runtime) => state.runtime = Some(runtime),
            Err(_) => joined_clean = false,
        }
    }
    if joined_clean
        && let Some(runtime) = state.runtime.take()
        && let Some(service) = state.service.as_ref()
    {
        let mut runtime = runtime;
        if drain_runtime(&mut runtime, service).await {
            tracing::debug!(
                target: "quervant_distributed::host",
                cycles = runtime.cycles,
                report_attempts = runtime.report_attempts,
                event_kind = "search_node_quarantine_settled"
            );
            drop(state.lock.take());
            #[cfg(test)]
            super::test_support::record_quarantine_decision(
                super::test_support::QuarantineDecision::Settled,
            );
            return;
        }
    }
    // Keep the lock owned by this process-owned task until process
    // termination; do not poll, retry, leave or claim successful shutdown.
    let _retained_lock = state.lock.take();
    #[cfg(test)]
    super::test_support::record_quarantine_decision(
        super::test_support::QuarantineDecision::Retained,
    );
    std::future::pending::<()>().await;
}

/// One typed result from the node supervisor's one-time biased selection.
#[derive(Debug)]
enum NodeSelected<M, R> {
    Shutdown,
    Fatal(HostError),
    Server(Result<Result<(), HostError>, tokio::task::JoinError>),
    Membership(Result<M, tokio::task::JoinError>),
    Reconcile(Result<R, tokio::task::JoinError>),
}

/// Wait once on shutdown, the fatal channel and the owned worker handles while
/// preserving biased priority and consuming the selected handle exactly once.
async fn select_node_worker<M, R>(
    shutdown: &CancellationToken,
    fatal_rx: &mut mpsc::Receiver<HostError>,
    server_task: &mut Option<tokio::task::JoinHandle<Result<(), HostError>>>,
    membership_task: &mut Option<tokio::task::JoinHandle<M>>,
    reconcile_task: &mut Option<tokio::task::JoinHandle<R>>,
) -> NodeSelected<M, R> {
    let selected = tokio::select! {
        biased;
        () = shutdown.cancelled() => NodeSelected::Shutdown,
        error = fatal_rx.recv() => NodeSelected::Fatal(error.unwrap_or(HostError::ControlFatal)),
        result = server_task.as_mut().expect("server task"), if server_task.is_some() => {
            NodeSelected::Server(result)
        }
        result = membership_task.as_mut().expect("membership task"), if membership_task.is_some() => {
            NodeSelected::Membership(result)
        }
        result = reconcile_task.as_mut().expect("reconcile task"), if reconcile_task.is_some() => {
            NodeSelected::Reconcile(result)
        }
    };
    match &selected {
        NodeSelected::Server(_) => *server_task = None,
        NodeSelected::Membership(_) => *membership_task = None,
        NodeSelected::Reconcile(_) => *reconcile_task = None,
        NodeSelected::Shutdown | NodeSelected::Fatal(_) => {}
    }
    selected
}

/// Run the real lifecycle server task, optionally raced against the private
/// one-shot test trigger at this spawned task boundary.
async fn run_lifecycle_server_worker(
    server: LifecycleServer,
    listener: tokio::net::TcpListener,
    stop: CancellationToken,
) -> Result<(), HostError> {
    #[cfg(test)]
    if super::test_support::server_fault_enabled() {
        let serve = server.serve(listener, stop);
        tokio::pin!(serve);
        return tokio::select! {
            biased;
            outcome = super::test_support::await_server_fault() => match outcome {
                super::test_support::ServerTaskOutcome::Ok => Ok(()),
                super::test_support::ServerTaskOutcome::Error => Err(HostError::ServerFailed),
                super::test_support::ServerTaskOutcome::Panic => {
                    panic!("scripted server worker panic")
                }
            },
            result = &mut serve => result.map_err(|_| HostError::ServerFailed),
        };
    }
    server
        .serve(listener, stop)
        .await
        .map_err(|_| HostError::ServerFailed)
}

/// Build and run one Search Node host from its validated private config path.
pub async fn run_search_node(
    config_path: &std::path::Path,
    shutdown: CancellationToken,
) -> Result<(), HostError> {
    let path = config_path.to_str().ok_or(HostError::InvalidArguments)?;
    if !config_path.is_absolute() {
        return Err(HostError::InvalidArguments);
    }
    let mut config = NodeConfig::load(path)?;
    let lock = NodeRootLock::acquire(config.workspace_root.clone())?;
    validate_root_layout(&lock)?;
    lock.verify_identity()?;
    let _residue = lock.residue();

    let reader_store = Arc::new(build_s3_store(
        &config.s3_endpoint,
        &config.s3_region,
        &config.s3_bucket,
        &config.s3_prefix,
        &config.reader_access,
        &config.reader_secret,
        false,
    )?);
    let writer_store = Arc::new(build_s3_store(
        &config.s3_endpoint,
        &config.s3_region,
        &config.s3_bucket,
        &config.s3_prefix,
        &config.writer_access,
        &config.writer_secret,
        false,
    )?);
    let own_profile = config
        .capacity_roster
        .entry(config.node)
        .ok_or(HostError::InvalidConfig)?
        .profile();
    let advert =
        Advertisement::new(own_profile.roles(), 1, 0).map_err(|_| HostError::InvalidConfig)?;
    let agent = NodeAgent::new_guarded(
        config.endpoints.clone(),
        config.node,
        advert,
        config.incarnation,
    );
    let share = Arc::new(NodeProofShare::new(agent));
    let reader_authority = Arc::new(GuardedReaderAuthority::shared(
        Arc::clone(&share),
        config.enrollment.clone(),
    ));
    let writer_authority = Arc::new(GuardedWriterAuthority::shared(
        Arc::clone(&share),
        config.enrollment.clone(),
    ));
    let owner = Arc::new(
        LocalOwner::new(
            config.capacity_roster.clone(),
            config.node,
            Arc::clone(&reader_authority) as Arc<dyn LocalProofSource>,
        )
        .map_err(|_| HostError::InvalidConfig)?,
    );
    let mut reader_config = ReaderConfig::new(lock.root().join(READER_DIR));
    reader_config.transfer = RemoteTransferConfig::default()
        .with_max_total_http_requests(4)
        .with_max_concurrent_ranges(2)
        .with_max_concurrent_segment_fills(2);
    let reader = Arc::new(ReaderLifecycle::new(
        Arc::clone(&owner),
        Arc::clone(&reader_authority) as Arc<dyn ReaderAuthority>,
        Arc::clone(&reader_store),
        reader_config,
    ));
    let publisher = Arc::new(LazyAuthorityPublisher::new(&config));
    let mut writer_config = WriterConfig::new(lock.root().join(WRITER_DIR));
    writer_config.transfer = RemoteTransferConfig::default()
        .with_max_total_http_requests(4)
        .with_max_concurrent_ranges(2)
        .with_max_concurrent_segment_fills(2);
    writer_config = writer_config.with_publisher(publisher as Arc<dyn WriterPublicationTransport>);
    let writer = Arc::new(WriterLifecycle::new(
        Arc::clone(&owner),
        Arc::clone(&writer_authority) as Arc<dyn WriterAuthority>,
        writer_store,
        writer_config,
    ));
    #[cfg(test)]
    if super::test_support::active().is_some() {
        super::test_support::install_runtime(super::test_support::HostRuntimeAccess {
            owner: Arc::clone(&owner),
            reader: Arc::clone(&reader),
            reader_store: Arc::clone(&reader_store),
            writer: Arc::clone(&writer),
        });
    }

    let host = LifecycleHost::new(
        config.cluster,
        config.native,
        config.node,
        config.incarnation,
    )
    .map_err(|_| HostError::InvalidConfig)?;
    let observer: Arc<dyn SlotObserver> = Arc::new(
        LocalSlotObserver::new(
            config.cluster,
            config.native,
            config.node,
            config.incarnation,
            Some(Arc::clone(&reader)),
            Some(Arc::clone(&writer)),
        )
        .map_err(|_| HostError::InvalidConfig)?,
    );
    let service = LifecycleService::new(
        RpcLimits::default(),
        config.peer_bindings.clone(),
        host,
        observer,
    )
    .map_err(|_| HostError::InvalidConfig)?;
    #[cfg(test)]
    super::test_support::install_lifecycle_service(Arc::clone(&service));
    let server_tls = config.take_lifecycle_tls()?;
    let server =
        LifecycleServer::new(server_tls, Arc::clone(&service)).map_err(|_| HostError::TlsConfig)?;
    let listener = tokio::net::TcpListener::bind(config.lifecycle_bind)
        .await
        .map_err(|_| HostError::ListenerBind)?;

    let server_cancel = CancellationToken::new();
    let membership_cancel = CancellationToken::new();
    let reconcile_cancel = CancellationToken::new();
    let (fatal_tx, mut fatal_rx) = mpsc::channel(4);

    let server_stop = server_cancel.clone();
    let mut server_task = Some(tokio::spawn(run_lifecycle_server_worker(
        server,
        listener,
        server_stop,
    )));
    let membership_share = Arc::clone(&share);
    let membership_stop = membership_cancel.clone();
    let membership_fatal = fatal_tx.clone();
    let mut membership_task = Some(tokio::spawn(async move {
        membership_loop(
            NodeMembershipSource::new(membership_share),
            membership_stop,
            membership_fatal,
        )
        .await;
    }));
    let runtime = NodeRuntime {
        reader: Arc::clone(&reader),
        writer: Arc::clone(&writer),
        reader_authority: Arc::clone(&reader_authority),
        node: config.node,
        incarnation: config.incarnation,
        known_readers: BTreeMap::new(),
        known_writers: BTreeMap::new(),
        desired_drains: Vec::new(),
        cycles: 0,
        report_attempts: 0,
        enrolled_once: false,
    };
    let reconcile_endpoints = config.endpoints.clone();
    let reconcile_stop = reconcile_cancel.clone();
    let reconcile_fatal = fatal_tx.clone();
    let mut reconcile_task = Some(tokio::spawn(async move {
        let mut runtime = runtime;
        reconcile_loop(
            ControlReader::new(reconcile_endpoints),
            &mut runtime,
            reconcile_stop,
            reconcile_fatal,
        )
        .await;
        runtime
    }));

    let mut outcome = Ok(());
    let mut runtime = None;
    let selected = select_node_worker(
        &shutdown,
        &mut fatal_rx,
        &mut server_task,
        &mut membership_task,
        &mut reconcile_task,
    )
    .await;
    #[cfg(test)]
    super::test_support::record_supervisor_selection(match &selected {
        NodeSelected::Shutdown => super::test_support::SupervisorSelectionKind::Shutdown,
        NodeSelected::Fatal(_) => super::test_support::SupervisorSelectionKind::Fatal,
        NodeSelected::Server(_) => super::test_support::SupervisorSelectionKind::Server,
        NodeSelected::Membership(_) => super::test_support::SupervisorSelectionKind::Membership,
        NodeSelected::Reconcile(_) => super::test_support::SupervisorSelectionKind::Reconcile,
    });
    match selected {
        NodeSelected::Shutdown => {}
        NodeSelected::Fatal(error) => outcome = Err(error),
        NodeSelected::Server(result) => {
            if !server_cancel.is_cancelled() {
                outcome = Err(match result {
                    Ok(Ok(())) => HostError::ServerFailed,
                    Ok(Err(error)) => error,
                    Err(_) => HostError::TaskFailed,
                });
            }
        }
        NodeSelected::Membership(result) => {
            if !membership_cancel.is_cancelled() {
                outcome = Err(match result {
                    Ok(()) => HostError::ControlFatal,
                    Err(_) => HostError::TaskFailed,
                });
            }
        }
        NodeSelected::Reconcile(result) => {
            if !reconcile_cancel.is_cancelled() {
                match result {
                    Ok(runtime_result) => {
                        runtime = Some(runtime_result);
                        if outcome.is_ok() {
                            outcome = Err(HostError::TaskFailed);
                        }
                    }
                    Err(_) => {
                        if outcome.is_ok() {
                            outcome = Err(HostError::TaskFailed);
                        }
                    }
                }
            }
        }
    }

    // Close physical admission, clear completed proof and close the lifecycle
    // service before stopping background loops or waiting for any task.
    let _ = reader.shutdown();
    let _ = writer.shutdown();
    share.clear_completed();
    service.close();
    server_cancel.cancel();
    membership_cancel.cancel();
    reconcile_cancel.cancel();

    let mut all_joined = true;
    if server_task.is_some() {
        match join_pending_task(
            &mut server_task,
            Duration::from_secs(6),
            Duration::from_secs(2),
        )
        .await
        {
            Some(Ok(Ok(()))) => {}
            Some(Ok(Err(error))) => {
                if outcome.is_ok() {
                    outcome = Err(error);
                }
            }
            Some(Err(_)) => {
                if outcome.is_ok() {
                    outcome = Err(HostError::TaskFailed);
                }
            }
            None => {
                all_joined = false;
                if outcome.is_ok() {
                    outcome = Err(HostError::TaskFailed);
                }
            }
        }
    }
    if membership_task.is_some() {
        match join_pending_task(
            &mut membership_task,
            Duration::from_secs(2),
            Duration::from_secs(2),
        )
        .await
        {
            Some(Ok(())) => {}
            Some(Err(_)) => {
                if outcome.is_ok() {
                    outcome = Err(HostError::TaskFailed);
                }
            }
            None => {
                all_joined = false;
                if outcome.is_ok() {
                    outcome = Err(HostError::TaskFailed);
                }
            }
        }
    }
    if reconcile_task.is_some() {
        match join_pending_task(
            &mut reconcile_task,
            Duration::from_secs(3),
            Duration::from_secs(2),
        )
        .await
        {
            Some(Ok(runtime_result)) => {
                runtime = Some(runtime_result);
            }
            Some(Err(_)) => {
                if outcome.is_ok() {
                    outcome = Err(HostError::TaskFailed);
                }
            }
            None => {
                all_joined = false;
                if outcome.is_ok() {
                    outcome = Err(HostError::TaskFailed);
                }
            }
        }
    }
    let mut physically_settled = false;
    if all_joined && let Some(runtime_result) = runtime.as_mut() {
        physically_settled = drain_runtime(runtime_result, &service).await;
        tracing::debug!(
            target: "quervant_distributed::host",
            cycles = runtime_result.cycles,
            report_attempts = runtime_result.report_attempts,
            event_kind = "search_node_stopped"
        );
    }
    if all_joined && physically_settled && runtime.is_some() {
        // Attempt leave only after verified physical settlement, and never
        // report a successful shutdown when leave is uncertain or failed.
        let leave = {
            let mut agent = share.agent().lock_owned().await;
            agent.leave().await
        };
        #[cfg(test)]
        {
            let owner = reader.owner().snapshot();
            super::test_support::record_settlement(super::test_support::HostSettlementSnapshot {
                clean: true,
                settled: physically_settled,
                records: owner.records,
                queued: owner.queued,
                unsettled_tasks: owner.unsettled_tasks,
                pins: owner.pins,
                predispatch_calls: owner.predispatch_calls,
                active_calls: owner.active_calls,
                service_active_work: service.active_work(),
                leave_attempted: true,
                leave_succeeded: leave.is_ok(),
            });
        }
        if leave.is_err() && outcome.is_ok() {
            outcome = Err(HostError::TaskFailed);
        }
        drop(lock);
        return outcome;
    }
    if outcome.is_ok() {
        outcome = Err(HostError::TaskFailed);
    }
    #[cfg(test)]
    {
        let owner = reader.owner().snapshot();
        super::test_support::record_settlement(super::test_support::HostSettlementSnapshot {
            clean: false,
            settled: false,
            records: owner.records,
            queued: owner.queued,
            unsettled_tasks: owner.unsettled_tasks,
            pins: owner.pins,
            predispatch_calls: owner.predispatch_calls,
            active_calls: owner.active_calls,
            service_active_work: service.active_work(),
            leave_attempted: false,
            leave_succeeded: false,
        });
    }
    // Retain the lock together with every unjoined handle and recovered
    // runtime in one process-owned quarantine task before returning failure.
    let _quarantine = tokio::spawn(quarantine_owned_work(
        QuarantineState {
            lock: Some(lock),
            server_task,
            membership_task,
            reconcile_task,
            runtime,
            service: Some(Arc::clone(&service)),
        },
        quarantine_early_drop_lock_for_test(),
    ));
    outcome
}

/// Poll one still-pending owned handle at most once per primary/abort-join
/// budget. A completed handle is always cleared so it can never be polled a
/// second time; an outstanding abort timeout retains the handle for quarantine.
async fn join_pending_task<T>(
    task: &mut Option<tokio::task::JoinHandle<T>>,
    primary: Duration,
    abort_join: Duration,
) -> Option<Result<T, tokio::task::JoinError>> {
    let handle = task.as_mut()?;
    match tokio::time::timeout(primary, handle).await {
        Ok(result) => {
            *task = None;
            Some(result)
        }
        Err(_) => {
            if let Some(handle) = task.as_mut() {
                handle.abort();
            }
            match tokio::time::timeout(abort_join, task.as_mut()?).await {
                Ok(result) => {
                    *task = None;
                    Some(result)
                }
                Err(_) => None,
            }
        }
    }
}

fn quarantine_early_drop_lock_for_test() -> bool {
    #[cfg(test)]
    {
        QUARANTINE_EARLY_DROP_LOCK.with(|flag| flag.get())
    }
    #[cfg(not(test))]
    {
        false
    }
}

#[cfg(test)]
thread_local! {
    pub(super) static QUARANTINE_EARLY_DROP_LOCK: std::cell::Cell<bool> =
        const { std::cell::Cell::new(false) };
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicU64, Ordering};

    use quervant_core::contract::document::Cardinality;
    use quervant_core::contract::schema::{FieldDefinition, FieldOptions, Schema};
    use quervant_core::contract::value::FieldType;
    use quervant_objectstore::{
        ByteRange, ContentDescriptor, FakeObjectStore, ObjectKey, ObjectMetadata, ObjectStore,
        ObjectStoreCapabilities, ObjectStoreError, PutOutcome, PutPrecondition, TransferLimits,
    };
    use tokio::sync::oneshot;

    use crate::capacity::{CapacityEntry, CapacityRoster, NodeShare};
    use crate::catalog::codec::RecoveryControl;
    use crate::catalog::{
        CatalogVersion, ClusterId, IndexId, LogicalShardId, RoutingTopology, SchemaVersion,
    };
    use crate::control::placement::{SlotProbeRequest, SlotProbeResult};
    use crate::control::{
        Advertisement, AssignmentRevision, AssignmentRole, ControlView, FailureDomain,
        GuardedReportOutcome, ManagedIndexView, NodeCapacity, NodeMode, NodeProfile, NodeStatus,
        NodeView, PlacementPolicy, ReaderMode, ReaderPlacementView, RoleMask, ShardPlacementView,
    };
    use crate::local::{
        LocalLeaseProof, LocalProofSource, ProofFailure, ProofSnapshot, ReaderEvidence,
        ReaderLifecycle, ReaderObservation, RecoveryDomain, WriterAuthority,
        WriterAuthorityFailure, WriterEvidence, WriterLifecycle,
    };
    use crate::publication::{
        GrantId, InstalledOwner, OwnerEpoch, PublicationPointer, RecoveryGeneration, Transition,
        pointer_key,
    };

    const NATIVE: u64 = 0x0102_0304_0506_0708;
    const SCHEMA_SHA: [u8; 32] = [0x11; 32];

    fn cid() -> ClusterId {
        ClusterId::from_bytes([0x21; 16]).unwrap()
    }

    fn nid() -> NodeId {
        NodeId::new(1).unwrap()
    }

    fn inc() -> Incarnation {
        Incarnation::new(1).unwrap()
    }

    fn reader_assignment(shard: u32) -> Assignment {
        Assignment::new(
            shard_id(shard),
            AssignmentRole::Reader,
            nid(),
            inc(),
            AssignmentRevision::new(1).unwrap(),
        )
        .unwrap()
    }

    fn writer_assignment(shard: u32) -> Assignment {
        Assignment::new(
            shard_id(shard),
            AssignmentRole::WriterIntent,
            nid(),
            inc(),
            AssignmentRevision::new(1).unwrap(),
        )
        .unwrap()
    }

    fn shard_id(number: u32) -> LogicalShardId {
        RoutingTopology::new(2)
            .unwrap()
            .shard(cid(), IndexId::new(1).unwrap(), number)
            .unwrap()
    }

    fn policy() -> PlacementPolicy {
        PlacementPolicy::new(1, 1, 1, 1, 1).unwrap()
    }

    fn profile() -> NodeProfile {
        NodeProfile::new(
            nid(),
            FailureDomain::new(1).unwrap(),
            RoleMask::BOTH,
            NodeCapacity::new(2, 1, 1, 4096, 4096).unwrap(),
        )
        .unwrap()
    }

    fn share() -> NodeShare {
        NodeShare::new(2, 1, 1, 32, 8192, 16384, 8, 128, 64).unwrap()
    }

    fn schema() -> Schema {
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

    fn routing() -> RoutingTopology {
        RoutingTopology::new(2).unwrap()
    }

    fn control_view(desired: &[Assignment]) -> ControlView {
        let readers = |shard: LogicalShardId| {
            desired
                .iter()
                .filter(|assignment| {
                    assignment.role() == AssignmentRole::Reader && assignment.shard() == shard
                })
                .map(|assignment| ReaderPlacementView {
                    assignment: *assignment,
                    desired_mode: ReaderMode::Assign,
                    observed: crate::control::ObservedReader::NotObserved,
                })
                .collect::<Vec<_>>()
        };
        let writer = |shard: LogicalShardId| {
            desired.iter().copied().find(|assignment| {
                assignment.role() == AssignmentRole::WriterIntent && assignment.shard() == shard
            })
        };
        ControlView {
            catalog_view: crate::catalog::CatalogView::new(
                cid(),
                NATIVE,
                1,
                CatalogVersion::new(0),
            )
            .unwrap(),
            term: 1,
            leader: None,
            state_revision: 1,
            last_writing_term: 1,
            nodes: vec![NodeView {
                profile: profile(),
                mode: NodeMode::Enabled,
                last_incarnation: Some(inc()),
                live_incarnation: Some(inc()),
                advertisement: Some(Advertisement::new(RoleMask::BOTH, 1, 0).unwrap()),
                status: NodeStatus::Active,
            }],
            managed: vec![ManagedIndexView {
                index_id: IndexId::new(1).unwrap(),
                schema_version: SchemaVersion::INITIAL,
                schema_sha: SCHEMA_SHA,
                routing: routing(),
                policy: policy(),
                catalog_current: true,
                shards: [shard_id(0), shard_id(1)]
                    .into_iter()
                    .map(|shard| ShardPlacementView {
                        shard,
                        writer: writer(shard),
                        readers: readers(shard),
                        diagnostics: Vec::new(),
                    })
                    .collect(),
            }],
        }
    }

    fn owner_pointer(shard: LogicalShardId) -> PublicationPointer {
        let epoch = OwnerEpoch::new(1).unwrap();
        let recovery = RecoveryGeneration::new(1).unwrap();
        let owner = InstalledOwner::new(
            nid(),
            inc(),
            epoch,
            GrantId::from_parts(recovery, epoch),
            recovery,
        )
        .unwrap();
        match PublicationPointer::initial(shard)
            .install_owner(
                crate::publication::PointerRevision::new(1).unwrap(),
                shard,
                recovery,
                owner,
            )
            .unwrap()
        {
            Transition::Changed(pointer) => pointer,
            Transition::Unchanged => panic!("owner installation must change pointer"),
        }
    }

    struct Pause {
        arrived: oneshot::Sender<()>,
        release: oneshot::Receiver<()>,
    }

    struct PauseStore {
        inner: Arc<FakeObjectStore>,
        pause: Mutex<Option<(String, Pause)>>,
        gets: AtomicU64,
    }

    impl PauseStore {
        fn new(inner: Arc<FakeObjectStore>) -> Self {
            Self {
                inner,
                pause: Mutex::new(None),
                gets: AtomicU64::new(0),
            }
        }

        fn arm_get(&self, needle: &str) -> (oneshot::Receiver<()>, oneshot::Sender<()>) {
            let (arrived, arrived_rx) = oneshot::channel();
            let (release_tx, release_rx) = oneshot::channel();
            *self.pause.lock().unwrap() = Some((
                needle.to_owned(),
                Pause {
                    arrived,
                    release: release_rx,
                },
            ));
            (arrived_rx, release_tx)
        }
    }

    impl ObjectStore for PauseStore {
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
            self.gets.fetch_add(1, Ordering::SeqCst);
            let pause = {
                let mut guard = self.pause.lock().unwrap();
                match guard.as_ref() {
                    Some((needle, _)) if key.as_str().contains(needle.as_str()) => {
                        guard.take().map(|(_, pause)| pause)
                    }
                    _ => None,
                }
            };
            if let Some(pause) = pause {
                let _ = pause.arrived.send(());
                let _ = pause.release.await;
            }
            self.inner.get(key, range, limits).await
        }

        async fn head(&self, key: &ObjectKey) -> Result<ObjectMetadata, ObjectStoreError> {
            self.inner.head(key).await
        }

        async fn delete(&self, key: &ObjectKey) -> Result<(), ObjectStoreError> {
            self.inner.delete(key).await
        }
    }

    struct TestProof {
        desired: Mutex<Vec<Assignment>>,
    }

    impl TestProof {
        fn set_desired(&self, desired: Vec<Assignment>) {
            *self.desired.lock().unwrap() = desired;
        }

        fn desired_arc(&self) -> Arc<[Assignment]> {
            Arc::from(self.desired.lock().unwrap().clone().into_boxed_slice())
        }

        fn lease() -> LocalLeaseProof {
            LocalLeaseProof::fixture(
                nid(),
                inc(),
                tokio::time::Instant::now() + Duration::from_secs(3600),
            )
        }
    }

    impl LocalProofSource for TestProof {
        fn observe(&self) -> Result<ProofSnapshot, ProofFailure> {
            let desired = self.desired_arc();
            Ok(ProofSnapshot::new(
                Arc::new(control_view(&desired)),
                desired,
                Some(Self::lease()),
            ))
        }
    }

    impl crate::local::ReaderAuthority for TestProof {
        fn observe_reader<'a>(
            &'a self,
            assignment: Assignment,
        ) -> Pin<Box<dyn Future<Output = Result<ReaderEvidence, ProofFailure>> + Send + 'a>>
        {
            Box::pin(async move {
                let desired = self.desired_arc();
                let recovery = RecoveryControl::initial(assignment.shard());
                let recovery = RecoveryDomain::from_control(assignment.shard(), &recovery);
                Ok(ReaderEvidence::new(
                    ProofSnapshot::new(
                        Arc::new(control_view(&desired)),
                        desired,
                        Some(Self::lease()),
                    ),
                    schema(),
                    SchemaVersion::INITIAL,
                    SCHEMA_SHA,
                    routing(),
                    recovery,
                    true,
                ))
            })
        }
    }

    struct UnavailableWriterAuthority;

    impl LocalProofSource for UnavailableWriterAuthority {
        fn observe(&self) -> Result<ProofSnapshot, ProofFailure> {
            Err(ProofFailure::SourceUnavailable)
        }
    }

    impl WriterAuthority for UnavailableWriterAuthority {
        fn observe_writer<'a>(
            &'a self,
            _assignment: Assignment,
        ) -> Pin<Box<dyn Future<Output = Result<WriterEvidence, WriterAuthorityFailure>> + Send + 'a>>
        {
            Box::pin(async {
                Err(WriterAuthorityFailure::Uncertain(
                    ProofFailure::SourceUnavailable,
                ))
            })
        }
    }

    struct RecordingReports {
        reports: Mutex<Vec<(Assignment, ReaderObservation)>>,
        clears: AtomicU64,
    }

    impl RecordingReports {
        fn new() -> Self {
            Self {
                reports: Mutex::new(Vec::new()),
                clears: AtomicU64::new(0),
            }
        }
    }

    impl NodeReportAuthority for RecordingReports {
        fn report_status<'a, S: ObjectStore + 'static>(
            &'a self,
            lifecycle: &'a ReaderLifecycle<S>,
            assignment: Assignment,
        ) -> Pin<Box<dyn Future<Output = Result<GuardedReportOutcome, ReaderError>> + Send + 'a>>
        {
            Box::pin(async move {
                self.reports
                    .lock()
                    .unwrap()
                    .push((assignment, lifecycle.status(assignment).observation));
                Ok(GuardedReportOutcome::Unchanged)
            })
        }

        fn clear_completed(&self) {
            self.clears.fetch_add(1, Ordering::SeqCst);
        }
    }

    fn desired_work(
        readers: Vec<(Assignment, ReaderMode)>,
        writers: Vec<Assignment>,
    ) -> DesiredWork {
        DesiredWork {
            readers: readers
                .into_iter()
                .map(|(assignment, mode)| (assignment_key(assignment), (assignment, mode)))
                .collect(),
            writers: writers
                .into_iter()
                .map(|assignment| (assignment_key(assignment), assignment))
                .collect(),
        }
    }

    fn workspace_entries(path: &std::path::Path) -> usize {
        match std::fs::read_dir(path) {
            Ok(entries) => entries.count(),
            Err(_) => 0,
        }
    }

    #[tokio::test]
    async fn quarantine_lock_oracle_detects_early_drop_until_task_joins() {
        let run = |early_drop: bool| async move {
            let root = tempfile::Builder::new()
                .prefix("quervant-host-f2-")
                .tempdir()
                .unwrap();
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                std::fs::set_permissions(root.path(), std::fs::Permissions::from_mode(0o700))
                    .unwrap();
            }
            let path = root.path().to_path_buf();
            let lock = NodeRootLock::acquire(path.clone()).expect("first root lock");
            // A completed owned task lets the quarantine reach its explicit
            // retained-ownership decision; no fixed yield count is used.
            let joined = tokio::spawn(async {});
            let state = QuarantineState::<FakeObjectStore, RecordingReports> {
                lock: Some(lock),
                server_task: None,
                membership_task: Some(joined),
                reconcile_task: None,
                runtime: None,
                service: None,
            };
            let baseline = crate::host::test_support::quarantine_observation_sequence();
            let quarantine = tokio::spawn(quarantine_owned_work(state, early_drop));
            let after_early = if early_drop {
                crate::host::test_support::wait_quarantine_decision(
                    baseline,
                    crate::host::test_support::QuarantineDecision::EarlyDrop,
                    Duration::from_secs(2),
                )
                .await
                .expect("early-drop quarantine decision")
            } else {
                baseline
            };
            crate::host::test_support::wait_quarantine_decision(
                after_early,
                crate::host::test_support::QuarantineDecision::Retained,
                Duration::from_secs(2),
            )
            .await
            .expect("retained quarantine decision");
            let contested = NodeRootLock::acquire(path.clone());
            quarantine.abort();
            let _ = quarantine.await;
            // The quarantine future has emitted its decision and retains the
            // lock in a pending await when ownership was not dropped.
            (contested.err(), root)
        };
        let (retained, _root) = run(false).await;
        assert_eq!(
            retained,
            Some(HostError::LockBusy),
            "non-early-drop quarantine must retain the root lock"
        );
        let (dropped, _root) = run(true).await;
        assert!(
            dropped.is_none(),
            "early lock drop must make the contention oracle fail"
        );
    }

    #[tokio::test]
    async fn reconcile_fences_desired_drain_before_a_parked_earlier_assign_open() {
        let root = tempfile::Builder::new()
            .prefix("quervant-host-f1-")
            .tempdir()
            .unwrap();
        let reader_root = root.path().join(READER_DIR);
        let writer_root = root.path().join(WRITER_DIR);
        let fake = Arc::new(FakeObjectStore::immutable());
        for number in [0u32, 1] {
            let shard = shard_id(number);
            let key = pointer_key(shard).unwrap();
            fake.insert_raw(&key, &owner_pointer(shard).encode().unwrap());
        }
        let store = Arc::new(PauseStore::new(Arc::clone(&fake)));
        let proof = Arc::new(TestProof {
            desired: Mutex::new(Vec::new()),
        });
        let roster = CapacityRoster::new(
            cid(),
            NATIVE,
            vec![CapacityEntry::new(profile(), share(), 1, "/var/lib/quervant/node-1").unwrap()],
        )
        .unwrap();
        let owner = Arc::new(LocalOwner::new(roster, nid(), proof.clone()).unwrap());
        let reader = Arc::new(ReaderLifecycle::new(
            Arc::clone(&owner),
            proof.clone(),
            Arc::clone(&store),
            ReaderConfig::new(&reader_root),
        ));
        let writer = Arc::new(WriterLifecycle::new(
            Arc::clone(&owner),
            Arc::new(UnavailableWriterAuthority),
            Arc::clone(&store),
            WriterConfig::new(&writer_root),
        ));
        let reports = Arc::new(RecordingReports::new());
        let mut runtime = NodeRuntime {
            reader: Arc::clone(&reader),
            writer: Arc::clone(&writer),
            reader_authority: Arc::clone(&reports),
            node: nid(),
            incarnation: inc(),
            known_readers: BTreeMap::new(),
            known_writers: BTreeMap::new(),
            desired_drains: Vec::new(),
            cycles: 0,
            report_attempts: 0,
            enrolled_once: false,
        };

        let shard0 = reader_assignment(0);
        let shard1 = reader_assignment(1);
        proof.set_desired(vec![shard1]);
        runtime
            .reconcile_work(desired_work(vec![(shard1, ReaderMode::Assign)], Vec::new()))
            .await
            .unwrap();
        let pin = reader
            .pin(shard1)
            .await
            .expect("active pinned Drain target");
        let pinned_status = reader.status(shard1);
        let pinned_operation = pinned_status.operation.expect("installed operation");
        let before = owner.snapshot();
        assert_eq!(before.records, 1);
        assert_eq!(before.pins, 1);

        // The later shard1 Drain has an active held pin; shard0 Assign sorts
        // first and is parked inside its QPUB provider read.
        proof.set_desired(vec![shard0, shard1]);
        let (arrived, release) = store.arm_get(pointer_key(shard_id(0)).unwrap().as_str());
        let cycle = runtime.reconcile_work(desired_work(
            vec![(shard0, ReaderMode::Assign), (shard1, ReaderMode::Drain)],
            Vec::new(),
        ));
        let (cycle_result, ()) = tokio::join!(cycle, async {
            arrived.await.expect("earlier Assign parked at QPUB GET");
            // The Drain fence was installed synchronously before this await.
            assert!(matches!(
                reader.pin(shard1).await,
                Err(ReaderError::Unavailable)
            ));
            assert_eq!(
                reader.probe_slot(&SlotProbeRequest::new(NATIVE, shard1, None).unwrap()),
                SlotProbeResult::Unavailable
            );
            assert_ne!(
                reader.status(shard1).observation,
                ReaderObservation::Released
            );
            let parked = owner.snapshot();
            assert_eq!(parked.pins, 1, "old pin remains held while parked");
            assert!(
                parked.records >= before.records,
                "old charge and identity remain retained"
            );
            assert!(
                parked.held.reader_slots() >= before.held.reader_slots()
                    && parked.held.workspace_mib() >= before.held.workspace_mib(),
                "old charge remains held"
            );
            assert!(
                owner
                    .operation(pinned_operation)
                    .is_some_and(|operation| operation.charged()),
                "pinned operation retains its charge"
            );
            assert!(
                !reports
                    .reports
                    .lock()
                    .unwrap()
                    .iter()
                    .any(|(assignment, observation)| *assignment == shard1
                        && *observation == ReaderObservation::Released),
                "no premature Released report"
            );
            drop(pin);
            assert_ne!(
                reader.status(shard1).observation,
                ReaderObservation::Released,
                "retirement remains pending until the earlier Assign completes"
            );
            release.send(()).expect("release parked Assign");
        });
        cycle_result.expect("parked Assign cycle completes");
        // The drain row settled and reported Released in that cycle.
        assert_eq!(
            reader.status(shard1).observation,
            ReaderObservation::Released
        );
        assert!(
            reports
                .reports
                .lock()
                .unwrap()
                .iter()
                .any(|(assignment, observation)| *assignment == shard1
                    && *observation == ReaderObservation::Released),
            "exact desired Drain Released was reported"
        );
        assert_eq!(runtime.desired_drains, vec![shard1]);
        assert_eq!(owner.snapshot().records, 1, "only shard0 remains");
        assert_eq!(workspace_entries(&reader_root), 0);

        // Stable Assign control: no extra physical open or task.
        let opens = reader.core_opens();
        let tasks = owner.snapshot().tasks_started;
        let entries = workspace_entries(&reader_root);
        runtime
            .reconcile_work(desired_work(
                vec![(shard0, ReaderMode::Assign), (shard1, ReaderMode::Drain)],
                Vec::new(),
            ))
            .await
            .unwrap();
        assert_eq!(reader.core_opens(), opens, "zero extra open");
        assert_eq!(owner.snapshot().tasks_started, tasks, "zero extra task");
        assert_eq!(workspace_entries(&reader_root), entries);

        // Stale-writer prepass control: a writer identity removed before
        // awaited work is fenced/retired with zero physical opens.
        let writer0 = writer_assignment(0);
        runtime
            .reconcile_work(desired_work(
                vec![(shard0, ReaderMode::Assign)],
                vec![writer0],
            ))
            .await
            .unwrap();
        assert_eq!(writer.core_opens(), 0);
        assert!(runtime.known_writers.contains_key(&assignment_key(writer0)));
        runtime
            .reconcile_work(desired_work(vec![(shard0, ReaderMode::Assign)], Vec::new()))
            .await
            .unwrap();
        assert_eq!(writer.core_opens(), 0, "stale writer zero extra open");
        assert!(!runtime.known_writers.contains_key(&assignment_key(writer0)));
        let _ = (reader_root, writer_root);
    }
    struct ScriptedMembership {
        results: std::collections::VecDeque<crate::control::ControlResult<NodeTick>>,
        started: tokio::time::Instant,
        times: Arc<Mutex<Vec<Duration>>>,
        in_flight: Arc<AtomicU64>,
        max_in_flight: Arc<AtomicU64>,
        clears: Arc<AtomicU64>,
        done: Arc<tokio::sync::Notify>,
        cancel: CancellationToken,
        pending_entered: Option<tokio::sync::oneshot::Sender<()>>,
    }

    impl MembershipSource for ScriptedMembership {
        fn tick(&mut self) -> impl Future<Output = crate::control::ControlResult<NodeTick>> + Send {
            async move {
                let current = self.in_flight.fetch_add(1, Ordering::SeqCst) + 1;
                self.max_in_flight.fetch_max(current, Ordering::SeqCst);
                let Some(result) = self.results.pop_front() else {
                    self.in_flight.fetch_sub(1, Ordering::SeqCst);
                    if let Some(entered) = self.pending_entered.take() {
                        let _ = entered.send(());
                    }
                    self.cancel.cancelled().await;
                    return Err(crate::control::ControlError::Unavailable);
                };
                self.times
                    .lock()
                    .unwrap()
                    .push(tokio::time::Instant::now().duration_since(self.started));
                self.in_flight.fetch_sub(1, Ordering::SeqCst);
                if self.results.is_empty() {
                    self.done.notify_one();
                }
                result
            }
        }

        fn clear_completed(&mut self) {
            self.clears.fetch_add(1, Ordering::SeqCst);
        }
    }

    #[tokio::test(start_paused = true)]
    async fn membership_loop_exact_backoff_busy_reset_and_cancel() {
        let started = tokio::time::Instant::now();
        let times = Arc::new(Mutex::new(Vec::new()));
        let in_flight = Arc::new(AtomicU64::new(0));
        let max_in_flight = Arc::new(AtomicU64::new(0));
        let clears = Arc::new(AtomicU64::new(0));
        let done = Arc::new(tokio::sync::Notify::new());
        let cancel = CancellationToken::new();
        let mut results = std::collections::VecDeque::new();
        for _ in 0..6 {
            results.push_back(Err(crate::control::ControlError::Unavailable));
        }
        results.push_back(Ok(NodeTick::Registered { incarnation: inc() }));
        results.push_back(Ok(NodeTick::Busy));
        results.push_back(Err(crate::control::ControlError::Unavailable));
        results.push_back(Ok(NodeTick::Renewed { incarnation: inc() }));
        let source = ScriptedMembership {
            results,
            started,
            times: Arc::clone(&times),
            in_flight: Arc::clone(&in_flight),
            max_in_flight: Arc::clone(&max_in_flight),
            clears: Arc::clone(&clears),
            done: Arc::clone(&done),
            cancel: cancel.clone(),
            pending_entered: None,
        };
        let (fatal_tx, mut fatal_rx) = mpsc::channel(2);
        let stop = cancel.clone();
        let task = tokio::spawn(async move {
            membership_loop(source, stop, fatal_tx).await;
        });
        done.notified().await;
        // The scripted loop has consumed the last result; advance through its
        // final steady wait so the following pending tick records the time.
        tokio::time::advance(Duration::from_secs(2)).await;
        for _ in 0..4 {
            tokio::task::yield_now().await;
        }
        cancel.cancel();
        task.await.expect("membership task");
        assert!(fatal_rx.try_recv().is_err(), "no fatal result");
        let recorded = times.lock().unwrap().clone();
        let seconds: Vec<u64> = recorded.iter().map(|elapsed| elapsed.as_secs()).collect();
        assert_eq!(
            seconds,
            vec![0, 1, 3, 7, 12, 17, 22, 23, 24, 26],
            "exact capped backoff, Busy spacing and reset after success"
        );
        assert_eq!(
            clears.load(Ordering::SeqCst),
            8,
            "six failures, post-reset failure and the cancelled pending tick"
        );
        assert_eq!(
            max_in_flight.load(Ordering::SeqCst),
            1,
            "one outstanding tick"
        );
        assert_eq!(in_flight.load(Ordering::SeqCst), 0);
    }

    #[tokio::test(start_paused = true)]
    async fn membership_loop_fatal_closes_without_retry_and_cancel_stops() {
        let started = tokio::time::Instant::now();
        let times = Arc::new(Mutex::new(Vec::new()));
        let clears = Arc::new(AtomicU64::new(0));
        let cancel = CancellationToken::new();
        let source = ScriptedMembership {
            results: std::collections::VecDeque::from([
                Err(crate::control::ControlError::PermissionDenied),
                Ok(NodeTick::Renewed { incarnation: inc() }),
            ]),
            started,
            times: Arc::clone(&times),
            in_flight: Arc::new(AtomicU64::new(0)),
            max_in_flight: Arc::new(AtomicU64::new(0)),
            clears: Arc::clone(&clears),
            done: Arc::new(tokio::sync::Notify::new()),
            cancel: cancel.clone(),
            pending_entered: None,
        };
        let (fatal_tx, mut fatal_rx) = mpsc::channel(2);
        membership_loop(source, cancel.clone(), fatal_tx).await;
        assert_eq!(fatal_rx.recv().await, Some(HostError::ControlFatal));
        assert_eq!(times.lock().unwrap().len(), 1, "no retry after fatal");
        assert_eq!(clears.load(Ordering::SeqCst), 1);

        // Cancellation during the healthy steady wait exits without another tick.
        let started = tokio::time::Instant::now();
        let times = Arc::new(Mutex::new(Vec::new()));
        let cancel = CancellationToken::new();
        let (pending_entered_tx, pending_entered_rx) = tokio::sync::oneshot::channel();
        let done = Arc::new(tokio::sync::Notify::new());
        let in_flight = Arc::new(AtomicU64::new(0));
        let source = ScriptedMembership {
            results: std::collections::VecDeque::from([Ok(NodeTick::Renewed {
                incarnation: inc(),
            })]),
            started,
            times: Arc::clone(&times),
            in_flight: Arc::clone(&in_flight),
            max_in_flight: Arc::new(AtomicU64::new(0)),
            clears: Arc::new(AtomicU64::new(0)),
            done: Arc::clone(&done),
            cancel: cancel.clone(),
            pending_entered: Some(pending_entered_tx),
        };
        let (fatal_tx, mut fatal_rx) = mpsc::channel(2);
        let stop = cancel.clone();
        let task = tokio::spawn(async move {
            membership_loop(source, stop, fatal_tx).await;
        });
        tokio::time::timeout(Duration::from_secs(2), done.notified())
            .await
            .expect("first membership tick completed");
        assert_eq!(times.lock().unwrap().len(), 1);
        tokio::time::advance(Duration::from_secs(1)).await;
        tokio::time::timeout(Duration::from_secs(2), pending_entered_rx)
            .await
            .expect("scripted pending membership tick entered")
            .expect("pending membership signal");
        cancel.cancel();
        tokio::time::timeout(Duration::from_secs(2), task)
            .await
            .expect("membership worker joins after cancel")
            .expect("membership cancel");
        assert!(fatal_rx.try_recv().is_err());
        assert_eq!(
            times.lock().unwrap().len(),
            1,
            "no extra tick after cancellation"
        );
        assert_eq!(in_flight.load(Ordering::SeqCst), 0);
    }

    struct ScriptedView {
        results: std::collections::VecDeque<crate::control::ControlResult<ControlView>>,
        started: tokio::time::Instant,
        times: Arc<Mutex<Vec<Duration>>>,
        in_flight: Arc<AtomicU64>,
        max_in_flight: Arc<AtomicU64>,
        done: Arc<tokio::sync::Notify>,
        cancel: CancellationToken,
    }

    impl ReconcileViewSource for ScriptedView {
        fn view(
            &mut self,
        ) -> impl Future<Output = crate::control::ControlResult<ControlView>> + Send {
            async move {
                let current = self.in_flight.fetch_add(1, Ordering::SeqCst) + 1;
                self.max_in_flight.fetch_max(current, Ordering::SeqCst);
                let Some(result) = self.results.pop_front() else {
                    self.in_flight.fetch_sub(1, Ordering::SeqCst);
                    self.cancel.cancelled().await;
                    return Err(crate::control::ControlError::Unavailable);
                };
                self.times
                    .lock()
                    .unwrap()
                    .push(tokio::time::Instant::now().duration_since(self.started));
                self.in_flight.fetch_sub(1, Ordering::SeqCst);
                if self.results.is_empty() {
                    self.done.notify_one();
                }
                result
            }
        }
    }

    struct ScriptedRuntime {
        cycles: u64,
        fail_on_cycle: Option<u64>,
    }

    impl ReconcileCycle for ScriptedRuntime {
        fn reconcile_cycle<'a>(
            &'a mut self,
            _view: &'a ControlView,
        ) -> impl Future<Output = Result<(), HostError>> + Send + 'a {
            async move {
                self.cycles = self.cycles.saturating_add(1);
                if self.fail_on_cycle == Some(self.cycles) {
                    Err(HostError::TaskFailed)
                } else {
                    Ok(())
                }
            }
        }
    }

    #[tokio::test(start_paused = true)]
    async fn reconcile_loop_exact_backoff_stable_attempts_and_fatal() {
        let started = tokio::time::Instant::now();
        let times = Arc::new(Mutex::new(Vec::new()));
        let in_flight = Arc::new(AtomicU64::new(0));
        let max_in_flight = Arc::new(AtomicU64::new(0));
        let done = Arc::new(tokio::sync::Notify::new());
        let cancel = CancellationToken::new();
        let view = |number: u32| control_view(&[reader_assignment(number % 2)]);
        let results = std::collections::VecDeque::from([
            Err(crate::control::ControlError::Unavailable),
            Err(crate::control::ControlError::Unavailable),
            Err(crate::control::ControlError::Unavailable),
            Err(crate::control::ControlError::Unavailable),
            Ok(view(0)),
            Ok(view(1)),
            Ok(view(0)),
        ]);
        let source = ScriptedView {
            results,
            started,
            times: Arc::clone(&times),
            in_flight: Arc::clone(&in_flight),
            max_in_flight: Arc::clone(&max_in_flight),
            done: Arc::clone(&done),
            cancel: cancel.clone(),
        };
        let mut runtime = ScriptedRuntime {
            cycles: 0,
            fail_on_cycle: None,
        };
        let (fatal_tx, mut fatal_rx) = mpsc::channel(2);
        let stop = cancel.clone();
        let task = tokio::spawn(async move {
            reconcile_loop(source, &mut runtime, stop, fatal_tx).await;
            runtime.cycles
        });
        done.notified().await;
        for _ in 0..8 {
            tokio::task::yield_now().await;
        }
        cancel.cancel();
        let cycles = task.await.expect("reconcile task");
        assert!(fatal_rx.try_recv().is_err());
        assert_eq!(cycles, 3, "one completed cycle per successful view");
        let recorded = times.lock().unwrap().clone();
        let millis: Vec<u64> = recorded.iter().map(|d| d.as_millis() as u64).collect();
        assert_eq!(
            millis,
            vec![0, 1000, 3000, 7000, 12000, 12250, 12500],
            "exact 1/2/4/5 backoff followed by 250ms stable cadence"
        );
        assert_eq!(max_in_flight.load(Ordering::SeqCst), 1);

        // Fatal control error immediately signals the host without retry.
        let started = tokio::time::Instant::now();
        let source = ScriptedView {
            results: std::collections::VecDeque::from([Err(
                crate::control::ControlError::PermissionDenied,
            )]),
            started,
            times: Arc::new(Mutex::new(Vec::new())),
            in_flight: Arc::new(AtomicU64::new(0)),
            max_in_flight: Arc::new(AtomicU64::new(0)),
            done: Arc::new(tokio::sync::Notify::new()),
            cancel: CancellationToken::new(),
        };
        let mut runtime = ScriptedRuntime {
            cycles: 0,
            fail_on_cycle: None,
        };
        let (fatal_tx, mut fatal_rx) = mpsc::channel(2);
        reconcile_loop(source, &mut runtime, CancellationToken::new(), fatal_tx).await;
        assert_eq!(fatal_rx.recv().await, Some(HostError::ControlFatal));
        assert_eq!(runtime.cycles, 0);
    }
    async fn wait_handle_ready<T>(handle: &tokio::task::JoinHandle<T>) {
        for _ in 0..1024 {
            if handle.is_finished() {
                return;
            }
            tokio::task::yield_now().await;
        }
        panic!("worker handle did not become ready");
    }

    #[tokio::test]
    async fn node_supervisor_selection_priority_and_single_consumption() {
        // Biased explicit shutdown wins a simultaneous ready worker set and
        // leaves every handle pending for the caller's bounded join phase.
        let shutdown = CancellationToken::new();
        let (fatal_tx, mut fatal_rx) = mpsc::channel(2);
        let _keep = fatal_tx;
        let mut server_task = Some(tokio::spawn(async { Ok(()) }));
        let mut membership_task = Some(tokio::spawn(async {}));
        let mut reconcile_task = Some(tokio::spawn(async { 9u32 }));
        wait_handle_ready(server_task.as_ref().unwrap()).await;
        wait_handle_ready(membership_task.as_ref().unwrap()).await;
        wait_handle_ready(reconcile_task.as_ref().unwrap()).await;
        shutdown.cancel();
        let selected = select_node_worker(
            &shutdown,
            &mut fatal_rx,
            &mut server_task,
            &mut membership_task,
            &mut reconcile_task,
        )
        .await;
        assert!(matches!(selected, NodeSelected::Shutdown));
        assert!(server_task.is_some());
        assert!(membership_task.is_some());
        assert!(reconcile_task.is_some());
        let _ = server_task.take().unwrap().await;
        let _ = membership_task.take().unwrap().await;
        let _ = reconcile_task.take().unwrap().await;

        // A completed server worker selected before shutdown yields its typed
        // failure and leaves pending ownership exactly once.
        let shutdown = CancellationToken::new();
        let (fatal_tx, mut fatal_rx) = mpsc::channel(2);
        let _keep = fatal_tx;
        let membership_stop = CancellationToken::new();
        let reconcile_stop = CancellationToken::new();
        let mut server_task = Some(tokio::spawn(async { Err(HostError::ServerFailed) }));
        let membership_wait = membership_stop.clone();
        let mut membership_task = Some(tokio::spawn(async move {
            membership_wait.cancelled().await;
        }));
        let reconcile_wait = reconcile_stop.clone();
        let mut reconcile_task = Some(tokio::spawn(async move {
            reconcile_wait.cancelled().await;
            5u32
        }));
        wait_handle_ready(server_task.as_ref().unwrap()).await;
        let selected = select_node_worker(
            &shutdown,
            &mut fatal_rx,
            &mut server_task,
            &mut membership_task,
            &mut reconcile_task,
        )
        .await;
        match selected {
            NodeSelected::Server(Ok(Err(HostError::ServerFailed))) => {}
            other => panic!("unexpected selected worker result: {other:?}"),
        }
        assert!(
            server_task.is_none(),
            "selected server ownership consumed once"
        );
        assert!(
            join_pending_task(
                &mut server_task,
                Duration::from_millis(50),
                Duration::from_millis(50)
            )
            .await
            .is_none()
        );
        assert!(membership_task.is_some());
        assert!(reconcile_task.is_some());
        membership_stop.cancel();
        reconcile_stop.cancel();
        assert!(matches!(
            join_pending_task(
                &mut membership_task,
                Duration::from_secs(1),
                Duration::from_secs(1)
            )
            .await,
            Some(Ok(()))
        ));
        assert!(matches!(
            join_pending_task(
                &mut reconcile_task,
                Duration::from_secs(1),
                Duration::from_secs(1)
            )
            .await,
            Some(Ok(5))
        ));

        // Fatal-channel selection preserves all pending handles and joins them
        // under their shutdown tokens without treating them as selected.
        let shutdown = CancellationToken::new();
        let (fatal_tx, mut fatal_rx) = mpsc::channel(2);
        let server_stop = CancellationToken::new();
        let membership_stop = CancellationToken::new();
        let reconcile_stop = CancellationToken::new();
        let server_wait = server_stop.clone();
        let mut server_task = Some(tokio::spawn(async move {
            server_wait.cancelled().await;
            Ok(())
        }));
        let membership_wait = membership_stop.clone();
        let mut membership_task = Some(tokio::spawn(async move {
            membership_wait.cancelled().await;
        }));
        let reconcile_wait = reconcile_stop.clone();
        let mut reconcile_task = Some(tokio::spawn(async move {
            reconcile_wait.cancelled().await;
            11u32
        }));
        fatal_tx
            .send(HostError::ControlFatal)
            .await
            .expect("fatal send");
        let selected = select_node_worker(
            &shutdown,
            &mut fatal_rx,
            &mut server_task,
            &mut membership_task,
            &mut reconcile_task,
        )
        .await;
        assert!(matches!(
            selected,
            NodeSelected::Fatal(HostError::ControlFatal)
        ));
        assert!(server_task.is_some());
        assert!(membership_task.is_some());
        assert!(reconcile_task.is_some());
        server_stop.cancel();
        membership_stop.cancel();
        reconcile_stop.cancel();
        assert!(matches!(
            join_pending_task(
                &mut server_task,
                Duration::from_secs(1),
                Duration::from_secs(1)
            )
            .await,
            Some(Ok(Ok(())))
        ));
        assert!(matches!(
            join_pending_task(
                &mut membership_task,
                Duration::from_secs(1),
                Duration::from_secs(1)
            )
            .await,
            Some(Ok(()))
        ));
        assert!(matches!(
            join_pending_task(
                &mut reconcile_task,
                Duration::from_secs(1),
                Duration::from_secs(1)
            )
            .await,
            Some(Ok(11))
        ));
        assert!(server_task.is_none());
        assert!(membership_task.is_none());
        assert!(reconcile_task.is_none());
    }
}
