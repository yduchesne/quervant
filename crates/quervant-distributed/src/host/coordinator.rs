//! Production Coordinator/Authority supervisor composition.
//!
//! One guarded Coordinator driver owns election, renewal and guarded placement.
//! `PublicationService::renew` is the sole due-renewal/D05 tick route; there is
//! no parallel `Coordinator::run` or legacy scheduler. One independently owned
//! instruction worker executes at most one configured instruction phase per
//! exclusive Coordinator turn. The Authority listener serves only the existing
//! authenticated Search Node publication and reconciliation methods.

#![allow(clippy::manual_async_fn)]

use std::future::Future;
use std::sync::Arc;
use std::time::Duration;

use quervant_core::remote::RemoteTransferConfig;
use quervant_objectstore::{ConditionalObjectStore, S3ObjectStore};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use crate::control::activation::{ActivationProbe, ActivationRequest};
use crate::control::placement::{ObjectStorePointerReader, PointerReader};
use crate::control::{ChangeOutcome, Connector, ControlError, CoordinatorDriver, EtcdFactory};
use crate::publication::{GrantId, PublicationVerifier};
use crate::rpc::authority::AuthorityServer;
use crate::rpc::lifecycle::{EtcdEnrollmentFreshness, LifecycleEndpointConfig, LifecycleTransport};
use crate::service::application::{
    AuthorityScope, PublicationService, RenewalOutcome, TrustedOutcome,
};
use crate::service::{PeerBinding, RpcLimits};

use super::backoff::{RetryBackoff, is_recoverable_transport};
use super::build_s3_store;
use super::config::{CoordinatorConfig, HostError, LocalInstruction};

const INSTRUCTION_WAIT: Duration = Duration::from_millis(100);

async fn wait_or_cancel(cancel: &CancellationToken, delay: Duration) {
    tokio::select! {
        biased;
        () = cancel.cancelled() => {}
        () = tokio::time::sleep(delay) => {}
    }
}

fn coordinator_retryable(error: ControlError) -> bool {
    is_recoverable_transport(error)
        || matches!(error, ControlError::LeaseLost | ControlError::NotLeader)
}

/// Whether an instruction failure is a recoverable connection/leadership or
/// uncertainty failure that uses the bounded 1/2/4/5-second retry series.
fn instruction_backoff_error(error: ControlError) -> bool {
    coordinator_retryable(error)
}

/// Whether an instruction failure is a semantic prerequisite that must wait
/// for fresh control evidence without advancing either the instruction or its
/// failure backoff.
fn instruction_wait_error(error: ControlError) -> bool {
    matches!(
        error,
        ControlError::StaleAssignment
            | ControlError::NotFound
            | ControlError::InvalidLifecycle
            | ControlError::NotInitialized
            | ControlError::AlreadyInitialized
            | ControlError::MissingAuthority
            | ControlError::Revoked
            | ControlError::LimitExceeded
    )
}

/// One bounded native instruction-phase outcome.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum InstructionPhaseOutcome {
    /// The current configured instruction completed and the worker advances.
    Completed,
    /// One sub-phase completed (grant allocation before exact installation);
    /// the instruction remains current for its next independent turn.
    Progressed,
    /// Renewal is due/failed, the turn is busy, or a semantic prerequisite is
    /// missing; wait for fresh evidence without consuming backoff.
    WaitForEvidence,
    /// A recoverable connection/leadership/uncertainty failure; retry this
    /// same instruction under the capped 1/2/4/5-second backoff.
    Retryable,
    /// An invalid configuration or permanent identity failure terminates the
    /// instruction worker.
    Fatal,
}

/// Bounded instruction worker state: validated immutable list plus one
/// retained exact grant identity and one shared failure-backoff sequence.
pub(crate) struct InstructionState {
    instructions: Vec<LocalInstruction>,
    next: usize,
    allocated: Option<(crate::catalog::LogicalShardId, GrantId)>,
    backoff: RetryBackoff,
}

impl InstructionState {
    pub(crate) fn new(instructions: Vec<LocalInstruction>) -> Self {
        Self {
            instructions,
            next: 0,
            allocated: None,
            backoff: RetryBackoff::new(),
        }
    }

    #[cfg(test)]
    pub(crate) fn len(&self) -> usize {
        self.instructions.len()
    }

    #[cfg(test)]
    pub(crate) fn next(&self) -> usize {
        self.next
    }

    #[cfg(test)]
    pub(crate) fn allocated(&self) -> Option<GrantId> {
        self.allocated.map(|(_, grant_id)| grant_id)
    }

    pub(crate) fn is_complete(&self) -> bool {
        self.next >= self.instructions.len()
    }

    fn complete_instruction(&mut self) {
        self.next = self.next.saturating_add(1);
        self.backoff.reset();
    }
}

#[cfg(test)]
fn instruction_outcome_token(outcome: InstructionPhaseOutcome) -> &'static str {
    match outcome {
        InstructionPhaseOutcome::Completed => "COMPLETED",
        InstructionPhaseOutcome::Progressed => "PROGRESSED",
        InstructionPhaseOutcome::WaitForEvidence => "WAIT_FOR_EVIDENCE",
        InstructionPhaseOutcome::Retryable => "RETRYABLE",
        InstructionPhaseOutcome::Fatal => "FATAL",
    }
}

#[cfg(test)]
fn instruction_error_token(error: ControlError) -> &'static str {
    match error {
        ControlError::InvalidInput => "INVALID_INPUT",
        ControlError::LimitExceeded => "LIMIT_EXCEEDED",
        ControlError::NotInitialized => "NOT_INITIALIZED",
        ControlError::AlreadyInitialized => "ALREADY_INITIALIZED",
        ControlError::WrongCluster => "WRONG_CLUSTER",
        ControlError::UnsupportedFormat => "UNSUPPORTED_FORMAT",
        ControlError::CorruptMetadata => "CORRUPT_METADATA",
        ControlError::Unavailable => "UNAVAILABLE",
        ControlError::Deadline => "DEADLINE",
        ControlError::PermissionDenied => "PERMISSION_DENIED",
        ControlError::SnapshotExpired => "SNAPSHOT_EXPIRED",
        ControlError::Conflict => "CONFLICT",
        ControlError::AmbiguousWrite => "AMBIGUOUS_WRITE",
        ControlError::LeaseUncertain => "LEASE_UNCERTAIN",
        ControlError::LeaseLost => "LEASE_LOST",
        ControlError::NotLeader => "NOT_LEADER",
        ControlError::NodeBusy => "NODE_BUSY",
        ControlError::NotFound => "NOT_FOUND",
        ControlError::InvalidLifecycle => "INVALID_LIFECYCLE",
        ControlError::StaleAssignment => "STALE_ASSIGNMENT",
        ControlError::InvalidTransition => "INVALID_TRANSITION",
        ControlError::StaleEntry => "STALE_ENTRY",
        ControlError::OperationConflict => "OPERATION_CONFLICT",
        ControlError::MissingAuthority => "MISSING_AUTHORITY",
        ControlError::InvalidAuthority => "INVALID_AUTHORITY",
        ControlError::Revoked => "REVOKED",
    }
}

/// Execute at most one configured instruction phase under one exclusive
/// Coordinator turn.
pub(crate) async fn instruction_phase<C: Connector, S: ConditionalObjectStore + 'static>(
    service: &PublicationService<C, S>,
    state: &mut InstructionState,
) -> InstructionPhaseOutcome {
    let Some(instruction) = state.instructions.get(state.next).copied() else {
        return InstructionPhaseOutcome::Completed;
    };
    let classify = |error: ControlError| {
        if instruction_backoff_error(error) {
            InstructionPhaseOutcome::Retryable
        } else if instruction_wait_error(error) {
            InstructionPhaseOutcome::WaitForEvidence
        } else {
            InstructionPhaseOutcome::Fatal
        }
    };
    match instruction {
        LocalInstruction::BootstrapEnrollment => match service.trusted_bootstrap_enrollment().await
        {
            TrustedOutcome::Completed(_) => {
                state.complete_instruction();
                InstructionPhaseOutcome::Completed
            }
            TrustedOutcome::Deferred => InstructionPhaseOutcome::WaitForEvidence,
            TrustedOutcome::Failed(error) => classify(error),
        },
        LocalInstruction::EnrolNode(node, incarnation) => {
            match service.trusted_enrol_node(node, incarnation).await {
                TrustedOutcome::Completed(_) => {
                    state.complete_instruction();
                    InstructionPhaseOutcome::Completed
                }
                TrustedOutcome::Deferred => InstructionPhaseOutcome::WaitForEvidence,
                TrustedOutcome::Failed(error) => classify(error),
            }
        }
        LocalInstruction::RevokeNode(node, incarnation) => {
            match service.trusted_revoke_node(node, incarnation).await {
                TrustedOutcome::Completed(_) => {
                    state.complete_instruction();
                    InstructionPhaseOutcome::Completed
                }
                TrustedOutcome::Deferred => InstructionPhaseOutcome::WaitForEvidence,
                TrustedOutcome::Failed(error) => classify(error),
            }
        }
        LocalInstruction::AllocateGrant(shard) => {
            match service.trusted_allocate_writer_grant(shard).await {
                TrustedOutcome::Completed(grant) => {
                    state.allocated = Some((shard, grant.grant_id()));
                    state.complete_instruction();
                    InstructionPhaseOutcome::Completed
                }
                TrustedOutcome::Deferred => InstructionPhaseOutcome::WaitForEvidence,
                TrustedOutcome::Failed(error) => classify(error),
            }
        }
        LocalInstruction::InstallOwner(shard) => {
            // Allocate/replay exactly once in a separate turn when no matching
            // grant identity has been retained, then install the exact ID.
            let Some(grant_id) = state
                .allocated
                .filter(|(allocated_shard, _)| *allocated_shard == shard)
                .map(|(_, grant_id)| grant_id)
            else {
                return match service.trusted_allocate_writer_grant(shard).await {
                    TrustedOutcome::Completed(grant) => {
                        state.allocated = Some((shard, grant.grant_id()));
                        InstructionPhaseOutcome::Progressed
                    }
                    TrustedOutcome::Deferred => InstructionPhaseOutcome::WaitForEvidence,
                    TrustedOutcome::Failed(error) => classify(error),
                };
            };
            match service.trusted_install_owner(shard, grant_id).await {
                TrustedOutcome::Completed(_) => {
                    state.allocated = None;
                    state.complete_instruction();
                    InstructionPhaseOutcome::Completed
                }
                TrustedOutcome::Deferred => InstructionPhaseOutcome::WaitForEvidence,
                TrustedOutcome::Failed(error) => classify(error),
            }
        }
        LocalInstruction::ActivateIndex {
            index,
            provisioning_operation,
            activation_operation,
        } => {
            let request =
                ActivationRequest::new(index, provisioning_operation, activation_operation);
            #[cfg(test)]
            let observed_attempt =
                crate::host::test_support::begin_instruction_attempt(activation_operation);
            match service.trusted_activate_index(request).await {
                TrustedOutcome::Completed(_) => {
                    #[cfg(test)]
                    let before = state.next;
                    state.complete_instruction();
                    #[cfg(test)]
                    crate::host::test_support::finish_instruction_attempt(
                        observed_attempt,
                        activation_operation,
                        instruction_outcome_token(InstructionPhaseOutcome::Completed),
                        "NONE",
                        state.next != before,
                    );
                    InstructionPhaseOutcome::Completed
                }
                TrustedOutcome::Deferred => {
                    #[cfg(test)]
                    crate::host::test_support::finish_instruction_attempt(
                        observed_attempt,
                        activation_operation,
                        instruction_outcome_token(InstructionPhaseOutcome::WaitForEvidence),
                        "DEFERRED",
                        false,
                    );
                    InstructionPhaseOutcome::WaitForEvidence
                }
                TrustedOutcome::Failed(error) => {
                    let classified = classify(error);
                    #[cfg(test)]
                    crate::host::test_support::finish_instruction_attempt(
                        observed_attempt,
                        activation_operation,
                        instruction_outcome_token(classified),
                        instruction_error_token(error),
                        false,
                    );
                    classified
                }
            }
        }
    }
}

trait InstructionSource: Send {
    fn is_complete(&self) -> bool;
    fn phase(&mut self) -> impl Future<Output = InstructionPhaseOutcome> + Send;
    fn next_retry_delay(&mut self) -> Duration;
}

struct ServiceInstructionSource<C: Connector, S: ConditionalObjectStore + 'static> {
    service: Arc<PublicationService<C, S>>,
    state: InstructionState,
}

impl<C, S> InstructionSource for ServiceInstructionSource<C, S>
where
    C: Connector + Send + Sync + 'static,
    S: ConditionalObjectStore + Send + Sync + 'static,
{
    fn is_complete(&self) -> bool {
        self.state.is_complete()
    }

    fn phase(&mut self) -> impl Future<Output = InstructionPhaseOutcome> + Send {
        async move { instruction_phase(&self.service, &mut self.state).await }
    }

    fn next_retry_delay(&mut self) -> Duration {
        self.state.backoff.next_delay()
    }
}

async fn instruction_loop_with<I: InstructionSource>(
    mut source: I,
    cancel: CancellationToken,
    fatal: mpsc::Sender<HostError>,
) {
    loop {
        if cancel.is_cancelled() {
            return;
        }
        if source.is_complete() {
            cancel.cancelled().await;
            return;
        }
        match source.phase().await {
            InstructionPhaseOutcome::Completed | InstructionPhaseOutcome::Progressed => {
                // One phase per turn; yield so the independent renewal route
                // can mark itself Due and take priority at the next release.
                tokio::task::yield_now().await;
            }
            InstructionPhaseOutcome::WaitForEvidence => {
                wait_or_cancel(&cancel, INSTRUCTION_WAIT).await;
            }
            InstructionPhaseOutcome::Retryable => {
                let delay = source.next_retry_delay();
                #[cfg(test)]
                crate::host::test_support::record_instruction_retry_schedule(delay);
                wait_or_cancel(&cancel, delay).await;
            }
            InstructionPhaseOutcome::Fatal => {
                let _ = fatal.send(HostError::ControlFatal).await;
                return;
            }
        }
    }
}

pub(crate) async fn instruction_loop<C, S>(
    service: Arc<PublicationService<C, S>>,
    instructions: Vec<LocalInstruction>,
    cancel: CancellationToken,
    fatal: mpsc::Sender<HostError>,
) where
    C: Connector + Send + Sync + 'static,
    S: ConditionalObjectStore + Send + Sync + 'static,
{
    let source = ServiceInstructionSource {
        service,
        state: InstructionState::new(instructions),
    };
    instruction_loop_with(source, cancel, fatal).await;
}

trait RenewalSource: Send + Sync {
    fn renew(&self) -> impl Future<Output = RenewalOutcome> + Send;
}

impl RenewalSource for PublicationService<EtcdFactory, S3ObjectStore> {
    fn renew(&self) -> impl Future<Output = RenewalOutcome> + Send {
        async move { PublicationService::renew(self).await }
    }
}

async fn renewal_loop<S: RenewalSource + ?Sized>(
    service: Arc<S>,
    cancel: CancellationToken,
    fatal: mpsc::Sender<HostError>,
) {
    let mut backoff = RetryBackoff::new();
    loop {
        if cancel.is_cancelled() {
            return;
        }
        match RenewalSource::renew(service.as_ref()).await {
            RenewalOutcome::Renewed(_) => {
                backoff.reset();
                wait_or_cancel(&cancel, backoff.steady_delay()).await;
            }
            RenewalOutcome::Deferred => {
                // A deferred renewal remains due and publication admission stays
                // closed; retry the single due route without a parallel tick.
                wait_or_cancel(&cancel, Duration::from_millis(100)).await;
            }
            RenewalOutcome::Failed(error) => {
                if coordinator_retryable(error) {
                    let delay = backoff.next_delay();
                    wait_or_cancel(&cancel, delay).await;
                } else {
                    let _ = fatal.send(HostError::ControlFatal).await;
                    return;
                }
            }
        }
    }
}

trait CoordinatorSettlement: Send + Sync {
    fn close_service(&self);
    fn active_application_work(&self) -> u64;
    fn resign(&self) -> impl Future<Output = TrustedOutcome<ChangeOutcome>> + Send;
}

impl CoordinatorSettlement for PublicationService<EtcdFactory, S3ObjectStore> {
    fn close_service(&self) {
        self.close();
    }

    fn active_application_work(&self) -> u64 {
        self.active_work()
    }

    fn resign(&self) -> impl Future<Output = TrustedOutcome<ChangeOutcome>> + Send {
        async move { PublicationService::trusted_resign(self).await }
    }
}

#[allow(clippy::too_many_arguments)]
async fn supervise_coordinator<S: CoordinatorSettlement + 'static>(
    service: Arc<S>,
    mut server_task: Option<tokio::task::JoinHandle<Result<(), HostError>>>,
    mut renewal_task: Option<tokio::task::JoinHandle<()>>,
    mut instruction_task: Option<tokio::task::JoinHandle<()>>,
    server_cancel: CancellationToken,
    renewal_cancel: CancellationToken,
    instruction_cancel: CancellationToken,
    mut fatal_rx: mpsc::Receiver<HostError>,
    shutdown: CancellationToken,
) -> Result<(), HostError> {
    let mut outcome = Ok(());
    let mut joined_clean = true;
    let mut server_selected = None;
    let mut renewal_selected = None;
    let mut instruction_selected = None;
    tokio::select! {
        biased;
        () = shutdown.cancelled() => {}
        error = fatal_rx.recv() => {
            outcome = Err(error.unwrap_or(HostError::ControlFatal));
        }
        result = server_task.as_mut().expect("server task"), if server_task.is_some() => {
            server_selected = Some(result);
        }
        result = renewal_task.as_mut().expect("renewal task"), if renewal_task.is_some() => {
            renewal_selected = Some(result);
        }
        result = instruction_task.as_mut().expect("instruction task"), if instruction_task.is_some() => {
            instruction_selected = Some(result);
        }
    }
    if let Some(result) = server_selected {
        server_task = None;
        if !server_cancel.is_cancelled() {
            match result {
                Ok(Ok(())) => outcome = Err(HostError::ServerFailed),
                Ok(Err(error)) => {
                    joined_clean = false;
                    outcome = Err(error);
                }
                Err(_) => {
                    joined_clean = false;
                    outcome = Err(HostError::TaskFailed);
                }
            }
        }
    }
    if let Some(result) = renewal_selected {
        renewal_task = None;
        if !renewal_cancel.is_cancelled() {
            match result {
                Ok(()) => outcome = Err(HostError::ControlFatal),
                Err(_) => {
                    joined_clean = false;
                    outcome = Err(HostError::TaskFailed);
                }
            }
        }
    }
    if let Some(result) = instruction_selected {
        instruction_task = None;
        if !instruction_cancel.is_cancelled() {
            match result {
                Ok(()) => outcome = Err(HostError::ControlFatal),
                Err(_) => {
                    joined_clean = false;
                    outcome = Err(HostError::TaskFailed);
                }
            }
        }
    }

    service.close_service();
    server_cancel.cancel();
    renewal_cancel.cancel();
    instruction_cancel.cancel();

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
                joined_clean = false;
                if outcome.is_ok() {
                    outcome = Err(error);
                }
            }
            Some(Err(_)) => {
                joined_clean = false;
                if outcome.is_ok() {
                    outcome = Err(HostError::TaskFailed);
                }
            }
            None => {
                joined_clean = false;
                if outcome.is_ok() {
                    outcome = Err(HostError::TaskFailed);
                }
            }
        }
    }
    if renewal_task.is_some() {
        match join_pending_task(
            &mut renewal_task,
            Duration::from_secs(3),
            Duration::from_secs(2),
        )
        .await
        {
            Some(Ok(())) => {}
            Some(Err(_)) => {
                joined_clean = false;
                if outcome.is_ok() {
                    outcome = Err(HostError::TaskFailed);
                }
            }
            None => {
                joined_clean = false;
                if outcome.is_ok() {
                    outcome = Err(HostError::TaskFailed);
                }
            }
        }
    }
    if instruction_task.is_some() {
        match join_pending_task(
            &mut instruction_task,
            Duration::from_secs(12),
            Duration::from_secs(2),
        )
        .await
        {
            Some(Ok(())) => {}
            Some(Err(_)) => {
                joined_clean = false;
                if outcome.is_ok() {
                    outcome = Err(HostError::TaskFailed);
                }
            }
            None => {
                joined_clean = false;
                if outcome.is_ok() {
                    outcome = Err(HostError::TaskFailed);
                }
            }
        }
    }
    if joined_clean && service.active_application_work() == 0 {
        match service.resign().await {
            TrustedOutcome::Completed(_) => {}
            TrustedOutcome::Deferred | TrustedOutcome::Failed(_) => {
                if outcome.is_ok() {
                    outcome = Err(HostError::TaskFailed);
                }
            }
        }
        return outcome;
    }
    if outcome.is_ok() {
        outcome = Err(HostError::TaskFailed);
    }
    if server_task.is_none()
        && renewal_task.is_none()
        && instruction_task.is_none()
        && service.active_application_work() == 0
    {
        return outcome;
    }
    // Any still-pending worker handle or active application call is owned by
    // one exceptional process-lifetime settlement task. It never resigns or
    // drops the closed service until actual joins and active_work == 0.
    let _settlement = tokio::spawn(settle_coordinator_owned_work(
        server_task,
        renewal_task,
        instruction_task,
        Arc::clone(&service),
    ));
    outcome
}

async fn settle_coordinator_owned_work<S: CoordinatorSettlement + 'static>(
    server_task: Option<tokio::task::JoinHandle<Result<(), HostError>>>,
    renewal_task: Option<tokio::task::JoinHandle<()>>,
    instruction_task: Option<tokio::task::JoinHandle<()>>,
    service: Arc<S>,
) {
    if let Some(task) = server_task {
        let _ = task.await;
    }
    if let Some(task) = renewal_task {
        let _ = task.await;
    }
    if let Some(task) = instruction_task {
        let _ = task.await;
    }
    while service.active_application_work() != 0 {
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    // Keep the closed service owned until this point; never issue an uncertain
    // resignation after an abort-join timeout.
}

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

/// Build and run one Coordinator/Authority host from its validated private
/// configuration path.
pub async fn run_coordinator(
    config_path: &std::path::Path,
    shutdown: CancellationToken,
) -> Result<(), HostError> {
    let path = config_path.to_str().ok_or(HostError::InvalidArguments)?;
    if !config_path.is_absolute() {
        return Err(HostError::InvalidArguments);
    }
    let mut config = CoordinatorConfig::load(path)?;
    let authority_store = Arc::new(build_s3_store(
        &config.s3_endpoint,
        &config.s3_region,
        &config.s3_bucket,
        &config.s3_prefix,
        &config.authority_access,
        &config.authority_secret,
        true,
    )?);
    let connector = EtcdFactory::new(config.endpoints.clone());
    let freshness_connector = EtcdFactory::new(config.endpoints.clone());
    let freshness: Arc<dyn crate::control::lifecycle::EnrollmentFreshness> = Arc::new(
        EtcdEnrollmentFreshness::new(freshness_connector, config.enrollment_roster.clone())
            .map_err(|_| HostError::InvalidConfig)?,
    );
    let mut lifecycle_endpoints = Vec::with_capacity(config.lifecycle_endpoints.len());
    for (node, incarnation, endpoint, pinned_leaf, tls) in config.lifecycle_endpoints.drain(..) {
        lifecycle_endpoints.push(
            LifecycleEndpointConfig::new(node, incarnation, endpoint, tls, pinned_leaf)
                .map_err(|_| HostError::TlsConfig)?,
        );
    }
    let transport = LifecycleTransport::new(
        config.cluster,
        config.native,
        config.enrollment_roster.clone(),
        lifecycle_endpoints,
        freshness,
    )
    .map_err(|_| HostError::InvalidConfig)?;
    let probe = transport.reader_slot_probe();
    #[cfg(test)]
    let probe = crate::host::test_support::wrap_reader_slot_probe(probe);
    let pointer: Arc<dyn PointerReader> =
        Arc::new(ObjectStorePointerReader::new(Arc::clone(&authority_store)));
    let activation_probe: Arc<dyn ActivationProbe> = transport;
    let driver = CoordinatorDriver::with_guarded_placement(
        connector,
        config.coordinator_id,
        config.enrollment_roster.clone(),
        config.capacity_roster.clone(),
        Arc::clone(&pointer),
        probe,
    )
    .map_err(|_| HostError::InvalidConfig)?;
    let bindings: Vec<PeerBinding> = config
        .enrollment_roster
        .entries()
        .iter()
        .map(|entry| {
            PeerBinding::new(
                *entry.fingerprint(),
                entry.principal_id(),
                crate::service::ServiceRole::SearchNode,
            )
            .map_err(|_| HostError::InvalidConfig)
        })
        .collect::<Result<Vec<_>, _>>()?;
    let scope = AuthorityScope::new(config.cluster, config.native, config.scope_shard)
        .map_err(|_| HostError::InvalidConfig)?;
    let verifier = PublicationVerifier::new(config.verification_workspace.clone()).with_transfer(
        RemoteTransferConfig::default()
            .with_max_total_http_requests(4)
            .with_max_concurrent_ranges(2)
            .with_max_concurrent_segment_fills(2),
    );
    let service = Arc::new(
        PublicationService::new(bindings, driver, scope, authority_store, verifier)
            .map_err(|_| HostError::InvalidConfig)?
            .with_activation(activation_probe, Arc::clone(&pointer)),
    );
    let authority_tls = config.take_authority_tls()?;
    let server = AuthorityServer::new(authority_tls, Arc::clone(&service))
        .map_err(|_| HostError::TlsConfig)?;
    let listener = tokio::net::TcpListener::bind(config.authority_bind)
        .await
        .map_err(|_| HostError::ListenerBind)?;
    let instructions = config.instructions.clone();
    let limits = RpcLimits::default();
    let _ = limits;

    let server_cancel = CancellationToken::new();
    let renewal_cancel = CancellationToken::new();
    let instruction_cancel = CancellationToken::new();
    let (fatal_tx, fatal_rx) = mpsc::channel(4);
    let server_stop = server_cancel.clone();
    let server_task = Some(tokio::spawn(async move {
        server
            .serve(listener, server_stop)
            .await
            .map_err(|_| HostError::ServerFailed)
    }));
    let renewal_stop = renewal_cancel.clone();
    let renewal_fatal = fatal_tx.clone();
    let renewal_service = Arc::clone(&service);
    let renewal_task = Some(tokio::spawn(async move {
        renewal_loop(renewal_service, renewal_stop, renewal_fatal).await;
    }));
    let instruction_stop = instruction_cancel.clone();
    let instruction_fatal = fatal_tx.clone();
    let instruction_service = Arc::clone(&service);
    let instruction_task = Some(tokio::spawn(async move {
        instruction_loop(
            instruction_service,
            instructions,
            instruction_stop,
            instruction_fatal,
        )
        .await;
    }));

    supervise_coordinator(
        service,
        server_task,
        renewal_task,
        instruction_task,
        server_cancel,
        renewal_cancel,
        instruction_cancel,
        fatal_rx,
        shutdown,
    )
    .await
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    #[test]
    fn instruction_state_is_bounded_and_backoff_resets_only_on_completion() {
        let mut state = InstructionState::new(vec![
            LocalInstruction::BootstrapEnrollment,
            LocalInstruction::BootstrapEnrollment,
        ]);
        assert_eq!(state.len(), 2);
        assert_eq!(state.next(), 0);
        assert_eq!(state.allocated(), None);
        assert!(!state.is_complete());
        let delays: Vec<u64> = (0..5)
            .map(|_| state.backoff.next_delay().as_secs())
            .collect();
        assert_eq!(delays, vec![1, 2, 4, 5, 5]);
        // A progressed sub-phase keeps the consecutive failure series, while a
        // completed instruction resets it only after success.
        state.next = 1;
        assert_eq!(state.backoff.next_delay().as_secs(), 5);
        state.allocated = Some((
            crate::catalog::RoutingTopology::new(2)
                .unwrap()
                .shard(
                    crate::catalog::ClusterId::from_bytes([0x21; 16]).unwrap(),
                    crate::catalog::IndexId::new(1).unwrap(),
                    0,
                )
                .unwrap(),
            crate::publication::GrantId::from_parts(
                crate::publication::RecoveryGeneration::new(1).unwrap(),
                crate::publication::OwnerEpoch::new(1).unwrap(),
            ),
        ));
        state.complete_instruction();
        assert_eq!(state.next(), 2);
        assert!(state.is_complete());
        assert_eq!(state.backoff.next_delay().as_secs(), 1);
        assert!(
            state.allocated.is_some(),
            "grant identity persists until consumed"
        );
    }

    #[test]
    fn instruction_error_classes_separate_backoff_wait_and_fatal() {
        for backoff in [
            ControlError::Unavailable,
            ControlError::Deadline,
            ControlError::Conflict,
            ControlError::AmbiguousWrite,
            ControlError::LeaseUncertain,
            ControlError::LeaseLost,
            ControlError::NotLeader,
        ] {
            assert!(
                instruction_backoff_error(backoff)
                    && !instruction_wait_error(backoff)
                    && coordinator_retryable(backoff),
                "{backoff:?}"
            );
        }
        for wait in [
            ControlError::StaleAssignment,
            ControlError::NotFound,
            ControlError::InvalidLifecycle,
            ControlError::NotInitialized,
        ] {
            assert!(
                instruction_wait_error(wait)
                    && !instruction_backoff_error(wait)
                    && !instruction_retryable_fatal(wait),
                "{wait:?}"
            );
        }
        for fatal in [
            ControlError::PermissionDenied,
            ControlError::WrongCluster,
            ControlError::CorruptMetadata,
            ControlError::InvalidInput,
        ] {
            assert!(instruction_retryable_fatal(fatal), "{fatal:?}");
        }
    }

    fn instruction_retryable_fatal(error: ControlError) -> bool {
        !instruction_backoff_error(error) && !instruction_wait_error(error)
    }
    struct ScriptedRenewal {
        results: Mutex<std::collections::VecDeque<RenewalOutcome>>,
        started: tokio::time::Instant,
        times: Arc<Mutex<Vec<Duration>>>,
        in_flight: Arc<std::sync::atomic::AtomicU64>,
        max_in_flight: Arc<std::sync::atomic::AtomicU64>,
        done: Arc<tokio::sync::Notify>,
        cancel: CancellationToken,
    }

    impl RenewalSource for ScriptedRenewal {
        fn renew(&self) -> impl Future<Output = RenewalOutcome> + Send {
            async move {
                let current = self
                    .in_flight
                    .fetch_add(1, std::sync::atomic::Ordering::SeqCst)
                    + 1;
                self.max_in_flight
                    .fetch_max(current, std::sync::atomic::Ordering::SeqCst);
                let next = self.results.lock().unwrap().pop_front();
                let Some(outcome) = next else {
                    self.in_flight
                        .fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
                    self.cancel.cancelled().await;
                    return RenewalOutcome::Failed(ControlError::Unavailable);
                };
                self.times
                    .lock()
                    .unwrap()
                    .push(tokio::time::Instant::now().duration_since(self.started));
                self.in_flight
                    .fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
                if self.results.lock().unwrap().is_empty() {
                    self.done.notify_one();
                }
                outcome
            }
        }
    }

    #[tokio::test(start_paused = true)]
    async fn renewal_loop_exact_backoff_deferred_reset_and_fatal() {
        use crate::control::{CoordinatorTick, LeadershipTerm};
        let term = LeadershipTerm::new(1).unwrap();
        let started = tokio::time::Instant::now();
        let times = Arc::new(Mutex::new(Vec::new()));
        let in_flight = Arc::new(std::sync::atomic::AtomicU64::new(0));
        let max_in_flight = Arc::new(std::sync::atomic::AtomicU64::new(0));
        let done = Arc::new(tokio::sync::Notify::new());
        let cancel = CancellationToken::new();
        let mut results = std::collections::VecDeque::new();
        for _ in 0..6 {
            results.push_back(RenewalOutcome::Failed(ControlError::Unavailable));
        }
        results.push_back(RenewalOutcome::Renewed(CoordinatorTick::Stable { term }));
        results.push_back(RenewalOutcome::Deferred);
        results.push_back(RenewalOutcome::Failed(ControlError::Unavailable));
        results.push_back(RenewalOutcome::Renewed(CoordinatorTick::Stable { term }));
        let source = Arc::new(ScriptedRenewal {
            results: Mutex::new(results),
            started,
            times: Arc::clone(&times),
            in_flight: Arc::clone(&in_flight),
            max_in_flight: Arc::clone(&max_in_flight),
            done: Arc::clone(&done),
            cancel: cancel.clone(),
        });
        let (fatal_tx, mut fatal_rx) = mpsc::channel(2);
        let stop = cancel.clone();
        let service = Arc::clone(&source);
        let task = tokio::spawn(async move {
            renewal_loop(service, stop, fatal_tx).await;
        });
        done.notified().await;
        tokio::time::advance(Duration::from_secs(2)).await;
        for _ in 0..4 {
            tokio::task::yield_now().await;
        }
        cancel.cancel();
        task.await.expect("renewal task");
        assert!(fatal_rx.try_recv().is_err());
        let recorded = times.lock().unwrap().clone();
        let millis: Vec<u64> = recorded.iter().map(|d| d.as_millis() as u64).collect();
        assert_eq!(
            millis,
            vec![
                0, 1000, 3000, 7000, 12000, 17000, 22000, 23000, 23100, 24100
            ],
            "capped 1/2/4/5 retry spacing, Deferred 100ms wait and reset after success"
        );
        assert_eq!(
            max_in_flight.load(std::sync::atomic::Ordering::SeqCst),
            1,
            "one outstanding renewal attempt"
        );

        // A non-retryable failure terminates with the fixed fatal error.
        let cancel = CancellationToken::new();
        let source = Arc::new(ScriptedRenewal {
            results: Mutex::new(std::collections::VecDeque::from([
                RenewalOutcome::Failed(ControlError::PermissionDenied),
                RenewalOutcome::Renewed(CoordinatorTick::Stable { term }),
            ])),
            started: tokio::time::Instant::now(),
            times: Arc::new(Mutex::new(Vec::new())),
            in_flight: Arc::new(std::sync::atomic::AtomicU64::new(0)),
            max_in_flight: Arc::new(std::sync::atomic::AtomicU64::new(0)),
            done: Arc::new(tokio::sync::Notify::new()),
            cancel: cancel.clone(),
        });
        let (fatal_tx, mut fatal_rx) = mpsc::channel(2);
        renewal_loop(source.clone(), cancel, fatal_tx).await;
        assert_eq!(fatal_rx.recv().await, Some(HostError::ControlFatal));
        assert_eq!(source.times.lock().unwrap().len(), 1);
    }

    struct ScriptedInstruction {
        results: std::collections::VecDeque<InstructionPhaseOutcome>,
        backoff: RetryBackoff,
        started: tokio::time::Instant,
        times: Arc<Mutex<Vec<Duration>>>,
        done: Arc<tokio::sync::Notify>,
    }

    impl InstructionSource for ScriptedInstruction {
        fn is_complete(&self) -> bool {
            self.results.is_empty()
        }

        fn phase(&mut self) -> impl Future<Output = InstructionPhaseOutcome> + Send {
            async move {
                self.times
                    .lock()
                    .unwrap()
                    .push(tokio::time::Instant::now().duration_since(self.started));
                let outcome = self
                    .results
                    .pop_front()
                    .unwrap_or(InstructionPhaseOutcome::Completed);
                if outcome == InstructionPhaseOutcome::Completed {
                    self.backoff.reset();
                }
                if self.results.is_empty() {
                    self.done.notify_one();
                }
                outcome
            }
        }

        fn next_retry_delay(&mut self) -> Duration {
            self.backoff.next_delay()
        }
    }

    #[tokio::test(start_paused = true)]
    async fn instruction_loop_waits_yields_backoff_reset_and_fatal() {
        let started = tokio::time::Instant::now();
        let times = Arc::new(Mutex::new(Vec::new()));
        let done = Arc::new(tokio::sync::Notify::new());
        let cancel = CancellationToken::new();
        let results = std::collections::VecDeque::from([
            InstructionPhaseOutcome::Retryable,
            InstructionPhaseOutcome::Retryable,
            InstructionPhaseOutcome::Retryable,
            InstructionPhaseOutcome::Retryable,
            InstructionPhaseOutcome::Retryable,
            InstructionPhaseOutcome::Retryable,
            InstructionPhaseOutcome::Completed,
            InstructionPhaseOutcome::Progressed,
            InstructionPhaseOutcome::Retryable,
            InstructionPhaseOutcome::Retryable,
            InstructionPhaseOutcome::WaitForEvidence,
            InstructionPhaseOutcome::Retryable,
        ]);
        let source = ScriptedInstruction {
            results,
            backoff: RetryBackoff::new(),
            started,
            times: Arc::clone(&times),
            done: Arc::clone(&done),
        };
        let (fatal_tx, mut fatal_rx) = mpsc::channel(2);
        let stop = cancel.clone();
        let task = tokio::spawn(async move {
            instruction_loop_with(source, stop, fatal_tx).await;
        });
        done.notified().await;
        for _ in 0..8 {
            tokio::task::yield_now().await;
        }
        cancel.cancel();
        task.await.expect("instruction task");
        assert!(fatal_rx.try_recv().is_err());
        let recorded = times.lock().unwrap().clone();
        let millis: Vec<u64> = recorded.iter().map(|d| d.as_millis() as u64).collect();
        assert_eq!(
            millis,
            vec![
                0, 1000, 3000, 7000, 12000, 17000, 22000, 22000, 22000, 23000, 25000, 25100
            ],
            "capped retry backoff, completed reset, Progressed yield and WaitForEvidence wait"
        );

        let source = ScriptedInstruction {
            results: std::collections::VecDeque::from([InstructionPhaseOutcome::Fatal]),
            backoff: RetryBackoff::new(),
            started: tokio::time::Instant::now(),
            times: Arc::new(Mutex::new(Vec::new())),
            done: Arc::new(tokio::sync::Notify::new()),
        };
        let (fatal_tx, mut fatal_rx) = mpsc::channel(2);
        instruction_loop_with(source, CancellationToken::new(), fatal_tx).await;
        assert_eq!(fatal_rx.recv().await, Some(HostError::ControlFatal));
    }

    struct FakeSettlement {
        closed: std::sync::atomic::AtomicBool,
        active: std::sync::atomic::AtomicU64,
        resigns: std::sync::atomic::AtomicU64,
        on_drop: Option<tokio::sync::oneshot::Sender<u64>>,
    }

    impl FakeSettlement {
        fn new() -> Arc<Self> {
            Self::with_drop_notice(None)
        }

        fn with_drop_notice(on_drop: Option<tokio::sync::oneshot::Sender<u64>>) -> Arc<Self> {
            Arc::new(Self {
                closed: std::sync::atomic::AtomicBool::new(false),
                active: std::sync::atomic::AtomicU64::new(0),
                resigns: std::sync::atomic::AtomicU64::new(0),
                on_drop,
            })
        }
    }

    impl Drop for FakeSettlement {
        fn drop(&mut self) {
            if let Some(notice) = self.on_drop.take() {
                let count = self.resigns.load(std::sync::atomic::Ordering::SeqCst);
                let _ = notice.send(count);
            }
        }
    }

    impl CoordinatorSettlement for FakeSettlement {
        fn close_service(&self) {
            self.closed.store(true, std::sync::atomic::Ordering::SeqCst);
        }

        fn active_application_work(&self) -> u64 {
            self.active.load(std::sync::atomic::Ordering::SeqCst)
        }

        fn resign(&self) -> impl Future<Output = TrustedOutcome<ChangeOutcome>> + Send {
            async move {
                self.resigns
                    .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                TrustedOutcome::Completed(ChangeOutcome::Changed)
            }
        }
    }

    #[derive(Clone, Copy, Debug)]
    enum Worker {
        Server,
        Renewal,
        Instruction,
    }

    #[derive(Clone, Copy, Debug)]
    enum SelectedResult {
        Ok,
        TypedError,
        Panic,
    }

    async fn selected_handles(
        worker: Worker,
        result: SelectedResult,
        server_len: &CancellationToken,
        renewal_len: &CancellationToken,
        instruction_len: &CancellationToken,
    ) -> (
        Option<tokio::task::JoinHandle<Result<(), HostError>>>,
        Option<tokio::task::JoinHandle<()>>,
        Option<tokio::task::JoinHandle<()>>,
    ) {
        let pending_server = {
            let stop = server_len.clone();
            || {
                tokio::spawn(async move {
                    stop.cancelled().await;
                    Ok(())
                })
            }
        };
        let pending_renewal = {
            let stop = renewal_len.clone();
            || {
                tokio::spawn(async move {
                    stop.cancelled().await;
                })
            }
        };
        let pending_instruction = {
            let stop = instruction_len.clone();
            || {
                tokio::spawn(async move {
                    stop.cancelled().await;
                })
            }
        };
        match worker {
            Worker::Server => {
                let handle = match result {
                    SelectedResult::Ok => tokio::spawn(async { Ok(()) }),
                    SelectedResult::TypedError => {
                        tokio::spawn(async { Err(HostError::ServerFailed) })
                    }
                    SelectedResult::Panic => tokio::spawn(async {
                        panic!("selected server panic");
                        #[allow(unreachable_code)]
                        Ok(())
                    }),
                };
                (
                    Some(handle),
                    Some(pending_renewal()),
                    Some(pending_instruction()),
                )
            }
            Worker::Renewal => {
                let handle = match result {
                    SelectedResult::Ok => tokio::spawn(async {}),
                    SelectedResult::TypedError | SelectedResult::Panic => tokio::spawn(async {
                        panic!("selected renewal panic");
                    }),
                };
                (
                    Some(pending_server()),
                    Some(handle),
                    Some(pending_instruction()),
                )
            }
            Worker::Instruction => {
                let handle = match result {
                    SelectedResult::Ok => tokio::spawn(async {}),
                    SelectedResult::TypedError | SelectedResult::Panic => tokio::spawn(async {
                        panic!("selected instruction panic");
                    }),
                };
                (
                    Some(pending_server()),
                    Some(pending_renewal()),
                    Some(handle),
                )
            }
        }
    }

    #[tokio::test]
    async fn coordinator_supervisor_consumes_each_selected_handle_once() {
        for worker in [Worker::Server, Worker::Renewal, Worker::Instruction] {
            for result in [
                SelectedResult::Ok,
                SelectedResult::TypedError,
                SelectedResult::Panic,
            ] {
                if matches!(worker, Worker::Renewal | Worker::Instruction)
                    && matches!(result, SelectedResult::TypedError)
                {
                    continue;
                }
                let service = FakeSettlement::new();
                let server_len = CancellationToken::new();
                let renewal_len = CancellationToken::new();
                let instruction_len = CancellationToken::new();
                let (server, renewal, instruction) =
                    selected_handles(worker, result, &server_len, &renewal_len, &instruction_len)
                        .await;
                let (fatal_tx, fatal_rx) = mpsc::channel(2);
                let _keep = fatal_tx;
                let outcome = supervise_coordinator(
                    Arc::clone(&service),
                    server,
                    renewal,
                    instruction,
                    server_len,
                    renewal_len,
                    instruction_len,
                    fatal_rx,
                    CancellationToken::new(),
                )
                .await;
                assert!(service.closed.load(std::sync::atomic::Ordering::SeqCst));
                let expected_resign = matches!(result, SelectedResult::Ok);
                assert_eq!(
                    service.resigns.load(std::sync::atomic::Ordering::SeqCst),
                    u64::from(expected_resign),
                    "unexpected resignation for {worker:?} {result:?}"
                );
                match (worker, result) {
                    (Worker::Server, SelectedResult::Ok) => {
                        assert_eq!(outcome, Err(HostError::ServerFailed))
                    }
                    (Worker::Server, SelectedResult::TypedError) => {
                        assert_eq!(outcome, Err(HostError::ServerFailed))
                    }
                    (Worker::Renewal | Worker::Instruction, SelectedResult::Ok) => {
                        assert_eq!(outcome, Err(HostError::ControlFatal))
                    }
                    _ => assert_eq!(outcome, Err(HostError::TaskFailed)),
                }
            }
        }
    }

    #[tokio::test]
    async fn coordinator_supervisor_fatal_and_shutdown_join_pending_once() {
        let service = FakeSettlement::new();
        let server_cancel = CancellationToken::new();
        let renewal_cancel = CancellationToken::new();
        let instruction_cancel = CancellationToken::new();
        let (fatal_tx, fatal_rx) = mpsc::channel(2);
        let pending = |token: CancellationToken| {
            tokio::spawn(async move {
                token.cancelled().await;
            })
        };
        let server = Some(tokio::spawn({
            let token = server_cancel.clone();
            async move {
                token.cancelled().await;
                Ok(())
            }
        }));
        let renewal = Some(pending(renewal_cancel.clone()));
        let instruction = Some(pending(instruction_cancel.clone()));
        fatal_tx
            .send(HostError::ControlFatal)
            .await
            .expect("fatal send");
        let outcome = supervise_coordinator(
            Arc::clone(&service),
            server,
            renewal,
            instruction,
            server_cancel,
            renewal_cancel,
            instruction_cancel,
            fatal_rx,
            CancellationToken::new(),
        )
        .await;
        assert_eq!(outcome, Err(HostError::ControlFatal));
        assert_eq!(service.resigns.load(std::sync::atomic::Ordering::SeqCst), 1);

        let service = FakeSettlement::new();
        let server_cancel = CancellationToken::new();
        let renewal_cancel = CancellationToken::new();
        let instruction_cancel = CancellationToken::new();
        let (fatal_tx, fatal_rx) = mpsc::channel(2);
        let _keep = fatal_tx;
        let server = Some(tokio::spawn({
            let token = server_cancel.clone();
            async move {
                token.cancelled().await;
                Ok(())
            }
        }));
        let renewal = Some(tokio::spawn({
            let token = renewal_cancel.clone();
            async move { token.cancelled().await }
        }));
        let instruction = Some(tokio::spawn({
            let token = instruction_cancel.clone();
            async move { token.cancelled().await }
        }));
        let shutdown = CancellationToken::new();
        shutdown.cancel();
        let outcome = supervise_coordinator(
            Arc::clone(&service),
            server,
            renewal,
            instruction,
            server_cancel,
            renewal_cancel,
            instruction_cancel,
            fatal_rx,
            shutdown,
        )
        .await;
        assert_eq!(outcome, Ok(()));
        assert_eq!(service.resigns.load(std::sync::atomic::Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn coordinator_supervisor_retains_nonjoining_handle_without_resignation() {
        let (notice, dropped) = tokio::sync::oneshot::channel();
        let service = FakeSettlement::with_drop_notice(Some(notice));
        let weak = Arc::downgrade(&service);
        let server_cancel = CancellationToken::new();
        let renewal_cancel = CancellationToken::new();
        let instruction_cancel = CancellationToken::new();
        let (fatal_tx, fatal_rx) = mpsc::channel(2);
        let _keep = fatal_tx;
        // A queued blocking task can still be aborted. Start the shutdown
        // clock only after the worker has entered its non-abortable section.
        let (started, ready) = tokio::sync::oneshot::channel();
        let (release, gate) = tokio::sync::oneshot::channel();
        let worker = tokio::task::spawn_blocking(move || {
            started.send(()).expect("signal worker entry");
            gate.blocking_recv().expect("release worker");
            Ok(())
        });
        let handle = worker.abort_handle();
        let server = Some(worker);
        tokio::time::timeout(Duration::from_secs(10), ready)
            .await
            .expect("worker startup deadline")
            .expect("worker started");
        tokio::time::pause();
        let renewal = Some(tokio::spawn({
            let token = renewal_cancel.clone();
            async move { token.cancelled().await }
        }));
        let instruction = Some(tokio::spawn({
            let token = instruction_cancel.clone();
            async move { token.cancelled().await }
        }));
        let shutdown = CancellationToken::new();
        shutdown.cancel();
        let supervisor = tokio::spawn(supervise_coordinator(
            service,
            server,
            renewal,
            instruction,
            server_cancel,
            renewal_cancel,
            instruction_cancel,
            fatal_rx,
            shutdown,
        ));
        for _ in 0..16 {
            if supervisor.is_finished() {
                break;
            }
            tokio::time::advance(Duration::from_secs(8)).await;
            tokio::task::yield_now().await;
        }
        // Real thread scheduling and final destruction need a real clock.
        tokio::time::resume();
        let outcome = tokio::time::timeout(Duration::from_secs(1), supervisor)
            .await
            .expect("supervisor settles timeouts")
            .expect("supervisor task");
        assert_eq!(outcome, Err(HostError::TaskFailed));
        let retained = weak.upgrade().expect("service retained by settlement task");
        assert!(retained.closed.load(std::sync::atomic::Ordering::SeqCst));
        assert_eq!(
            retained.resigns.load(std::sync::atomic::Ordering::SeqCst),
            0,
            "no uncertain resignation while a worker is live"
        );
        drop(retained);
        assert!(weak.upgrade().is_some());
        assert!(!handle.is_finished());
        release.send(()).expect("release blocked server");
        let resigns = tokio::time::timeout(Duration::from_secs(10), dropped)
            .await
            .expect("settlement did not release service")
            .expect("final resignation count");
        assert!(handle.is_finished());
        assert_eq!(resigns, 0, "no resignation during exceptional settlement");
        assert!(
            weak.upgrade().is_none(),
            "exceptional settlement releases service only after actual join"
        );
    }
}
