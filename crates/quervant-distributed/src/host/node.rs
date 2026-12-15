//! Production Search Node supervisor composition.
//!
//! One host owns one locked persistent root, one guarded membership session,
//! one shared proof owner for the reader/writer adapters, one bounded
//! reconciliation loop, one local slot observer and one authenticated lifecycle
//! listener. The membership loop is independent of storage bootstrap and only
//! schedules one second after each completed successful tick.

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
    WriterAuthority, WriterConfig, WriterError, WriterLifecycle, WriterPublicationTransport,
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
use crate::control::ControlEndpoints;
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

struct NodeRuntime<S: quervant_objectstore::ObjectStore + 'static> {
    reader: Arc<ReaderLifecycle<S>>,
    writer: Arc<WriterLifecycle<S>>,
    reader_authority: Arc<GuardedReaderAuthority>,
    node: NodeId,
    incarnation: Incarnation,
    known_readers: BTreeMap<AssignmentKey, Assignment>,
    known_writers: BTreeMap<AssignmentKey, Assignment>,
    desired_drains: Vec<Assignment>,
    cycles: u64,
    report_attempts: u64,
    enrolled_once: bool,
}

impl<S: quervant_objectstore::ObjectStore + 'static> NodeRuntime<S> {
    async fn reconcile_cycle(&mut self, view: &ControlView) -> Result<(), HostError> {
        let work = collect_desired_work(view, self.node, self.incarnation)?;
        self.reconcile_work(work).await?;
        self.cycles = self.cycles.saturating_add(1);
        Ok(())
    }

    async fn reconcile_work(&mut self, work: DesiredWork) -> Result<(), HostError> {
        // Start eligible replacements/reconciliations before retiring removed
        // assignments, so capacity overlap is respected by the local owner.
        let mut desired_readers = BTreeMap::new();
        for (key, (assignment, mode)) in &work.readers {
            desired_readers.insert(*key, *assignment);
            match mode {
                ReaderMode::Assign => {
                    self.known_readers.insert(*key, *assignment);
                    match self.reader.reconcile(*assignment).await {
                        Ok(_) => {
                            self.enrolled_once = true;
                            self.report_attempts = self.report_attempts.saturating_add(1);
                            let _ = self
                                .reader_authority
                                .report_status(&self.reader, *assignment)
                                .await;
                        }
                        Err(ReaderError::EnrollmentUnavailable) if self.enrolled_once => {
                            return Err(HostError::ControlFatal);
                        }
                        Err(_) => {}
                    }
                }
                ReaderMode::Drain => {
                    self.known_readers.insert(*key, *assignment);
                    let _ = self.reader.cancel(*assignment);
                    if self.reader.status(*assignment).observation == ReaderObservation::Released {
                        self.report_attempts = self.report_attempts.saturating_add(1);
                        let _ = self
                            .reader_authority
                            .report_status(&self.reader, *assignment)
                            .await;
                    }
                }
            }
        }
        let mut desired_writers = BTreeMap::new();
        for (key, assignment) in &work.writers {
            desired_writers.insert(*key, *assignment);
            self.known_writers.insert(*key, *assignment);
            match self.writer.reconcile(*assignment).await {
                Ok(_) => self.enrolled_once = true,
                Err(WriterError::EnrollmentUnavailable) if self.enrolled_once => {
                    return Err(HostError::ControlFatal);
                }
                Err(_) => {}
            }
        }
        // Retire assignments that disappeared from the current desired view.
        let stale_readers: Vec<(AssignmentKey, Assignment)> = self
            .known_readers
            .iter()
            .filter(|(key, _)| !desired_readers.contains_key(key))
            .map(|(key, assignment)| (*key, *assignment))
            .collect();
        for (key, assignment) in stale_readers {
            let _ = self.reader.cancel(assignment);
            self.known_readers.remove(&key);
        }
        let stale_writers: Vec<(AssignmentKey, Assignment)> = self
            .known_writers
            .iter()
            .filter(|(key, _)| !desired_writers.contains_key(key))
            .map(|(key, assignment)| (*key, *assignment))
            .collect();
        for (key, assignment) in stale_writers {
            let _ = self.writer.cancel(assignment);
            self.known_writers.remove(&key);
        }
        self.desired_drains = work
            .readers
            .values()
            .filter(|(_, mode)| *mode == ReaderMode::Drain)
            .map(|(assignment, _)| *assignment)
            .collect();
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
    is_fatal_control(error)
        || error == crate::control::ControlError::Conflict
        || error == crate::control::ControlError::AmbiguousWrite
        || error == crate::control::ControlError::LeaseUncertain
}

async fn membership_loop(
    share: Arc<NodeProofShare>,
    cancel: CancellationToken,
    fatal: mpsc::Sender<HostError>,
) {
    let mut backoff = RetryBackoff::new();
    loop {
        if cancel.is_cancelled() {
            return;
        }
        let result = {
            let mut agent = share.agent().lock_owned().await;
            agent.tick().await
        };
        match result {
            Ok(NodeTick::Registered { .. } | NodeTick::Renewed { .. }) => {
                backoff.reset();
                wait_or_cancel(&cancel, backoff.steady_delay()).await;
            }
            Ok(NodeTick::Busy) => {
                wait_or_cancel(&cancel, backoff.next_delay()).await;
            }
            Err(error) => {
                share.clear_completed();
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

async fn reconcile_loop<S: quervant_objectstore::ObjectStore + 'static>(
    endpoints: ControlEndpoints,
    runtime: &mut NodeRuntime<S>,
    cancel: CancellationToken,
    fatal: mpsc::Sender<HostError>,
) {
    let mut reader = ControlReader::new(endpoints);
    let mut backoff = RetryBackoff::new();
    loop {
        if cancel.is_cancelled() {
            return;
        }
        match reader.view().await {
            Ok(view) => {
                backoff.reset();
                if let Err(error) = runtime.reconcile_cycle(&view).await {
                    let _ = fatal.send(error).await;
                    return;
                }
                wait_or_cancel(&cancel, RECONCILE_DELAY).await;
            }
            Err(error) => {
                if is_fatal_control(error) && !is_recoverable_transport(error) {
                    let _ = fatal.send(HostError::ControlFatal).await;
                    return;
                }
                let delay = backoff.next_delay();
                wait_or_cancel(&cancel, delay).await;
            }
        }
    }
}

async fn drain_runtime<S: quervant_objectstore::ObjectStore + 'static>(
    runtime: &mut NodeRuntime<S>,
) {
    let started = Instant::now();
    let _ = runtime.reader.shutdown();
    let _ = runtime.writer.shutdown();
    let deadline = started + MAX_DRAIN_WAIT;
    loop {
        let reader_owner = runtime.reader.owner().snapshot();
        let writer_owner = runtime.writer.owner().snapshot();
        if reader_owner.cleanup_pending || writer_owner.cleanup_pending {
            // Unresolved cleanup remains charged for restart; never wait on a
            // quarantine that cannot settle without a later safe retry.
            break;
        }
        if reader_owner.records == 0 && writer_owner.records == 0 {
            break;
        }
        if Instant::now() >= deadline {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    for assignment in runtime.desired_drains.clone() {
        if runtime.reader.status(assignment).observation == ReaderObservation::Released {
            let _ = runtime
                .reader_authority
                .report_status(&runtime.reader, assignment)
                .await;
        }
    }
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
    let mut server_task = tokio::spawn(async move {
        server
            .serve(listener, server_stop)
            .await
            .map_err(|_| HostError::ServerFailed)
    });
    let membership_share = Arc::clone(&share);
    let membership_stop = membership_cancel.clone();
    let membership_fatal = fatal_tx.clone();
    let mut membership_task = tokio::spawn(async move {
        membership_loop(membership_share, membership_stop, membership_fatal).await;
    });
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
    let reconcile_task = tokio::spawn(async move {
        let mut runtime = runtime;
        reconcile_loop(
            reconcile_endpoints,
            &mut runtime,
            reconcile_stop,
            reconcile_fatal,
        )
        .await;
        runtime
    });

    let mut outcome = Ok(());
    tokio::select! {
        biased;
        () = shutdown.cancelled() => {}
        error = fatal_rx.recv() => {
            outcome = Err(error.unwrap_or(HostError::ControlFatal));
        }
        result = &mut server_task => {
            if !server_cancel.is_cancelled() {
                outcome = Err(match result {
                    Ok(Ok(())) => HostError::ServerFailed,
                    Ok(Err(error)) => error,
                    Err(_) => HostError::TaskFailed,
                });
            }
        }
        result = &mut membership_task => {
            if !membership_cancel.is_cancelled() {
                outcome = Err(match result {
                    Ok(()) => HostError::ControlFatal,
                    Err(_) => HostError::TaskFailed,
                });
            }
        }
    }

    // Close admission and stop background loops before draining physical work.
    server_cancel.cancel();
    membership_cancel.cancel();
    reconcile_cancel.cancel();
    service.close();
    let _ = tokio::time::timeout(Duration::from_secs(6), &mut server_task).await;
    if !server_task.is_finished() {
        server_task.abort();
    }
    let _ = tokio::time::timeout(Duration::from_secs(2), &mut membership_task).await;
    if !membership_task.is_finished() {
        membership_task.abort();
    }
    let runtime = match tokio::time::timeout(Duration::from_secs(3), reconcile_task).await {
        Ok(Ok(mut runtime)) => {
            drain_runtime(&mut runtime).await;
            runtime
        }
        _ => {
            // Reconstruct a bounded drain view from the actual owners if the
            // task did not join within the bound.
            let mut runtime = NodeRuntime {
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
            drain_runtime(&mut runtime).await;
            runtime
        }
    };
    tracing::debug!(
        target: "quervant_distributed::host",
        cycles = runtime.cycles,
        report_attempts = runtime.report_attempts,
        event_kind = "search_node_stopped"
    );
    // Attempt the existing leave only after owned resources are settled. A
    // failed leave remains a clean residue accounting decision for restart.
    {
        let mut agent = share.agent().lock_owned().await;
        let _ = agent.leave().await;
    }
    drop(lock);
    outcome
}
