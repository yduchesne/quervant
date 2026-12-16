//! Production Coordinator/Authority supervisor composition.
//!
//! One guarded Coordinator driver owns election, renewal and guarded placement.
//! `PublicationService::renew` is the sole due-renewal/D05 tick route; there is
//! no parallel `Coordinator::run` or legacy scheduler. One independently owned
//! instruction worker executes at most one configured instruction phase per
//! exclusive Coordinator turn. The Authority listener serves only the existing
//! authenticated Search Node publication and reconciliation methods.

use std::sync::Arc;
use std::time::Duration;

use quervant_core::remote::RemoteTransferConfig;
use quervant_objectstore::{ConditionalObjectStore, S3ObjectStore};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use crate::control::placement::ObjectStorePointerReader;
use crate::control::{Connector, ControlError, CoordinatorDriver, EtcdFactory};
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
    }
}

pub(crate) async fn instruction_loop<C: Connector, S: ConditionalObjectStore + 'static>(
    service: Arc<PublicationService<C, S>>,
    instructions: Vec<LocalInstruction>,
    cancel: CancellationToken,
    fatal: mpsc::Sender<HostError>,
) {
    let mut state = InstructionState::new(instructions);
    loop {
        if cancel.is_cancelled() {
            return;
        }
        if state.is_complete() {
            cancel.cancelled().await;
            return;
        }
        match instruction_phase(&service, &mut state).await {
            InstructionPhaseOutcome::Completed | InstructionPhaseOutcome::Progressed => {
                // One phase per turn; yield so the independent renewal route
                // can mark itself Due and take priority at the next release.
                tokio::task::yield_now().await;
            }
            InstructionPhaseOutcome::WaitForEvidence => {
                wait_or_cancel(&cancel, INSTRUCTION_WAIT).await;
            }
            InstructionPhaseOutcome::Retryable => {
                let delay = state.backoff.next_delay();
                wait_or_cancel(&cancel, delay).await;
            }
            InstructionPhaseOutcome::Fatal => {
                let _ = fatal.send(HostError::ControlFatal).await;
                return;
            }
        }
    }
}

async fn renewal_loop(
    service: Arc<PublicationService<EtcdFactory, S3ObjectStore>>,
    cancel: CancellationToken,
    fatal: mpsc::Sender<HostError>,
) {
    let mut backoff = RetryBackoff::new();
    loop {
        if cancel.is_cancelled() {
            return;
        }
        match service.renew().await {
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
    let pointer = Arc::new(ObjectStorePointerReader::new(Arc::clone(&authority_store)));
    let driver = CoordinatorDriver::with_guarded_placement(
        connector,
        config.coordinator_id,
        config.enrollment_roster.clone(),
        config.capacity_roster.clone(),
        pointer,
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
            .map_err(|_| HostError::InvalidConfig)?,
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
    let (fatal_tx, mut fatal_rx) = mpsc::channel(4);
    let server_stop = server_cancel.clone();
    let mut server_task = tokio::spawn(async move {
        server
            .serve(listener, server_stop)
            .await
            .map_err(|_| HostError::ServerFailed)
    });
    let renewal_stop = renewal_cancel.clone();
    let renewal_fatal = fatal_tx.clone();
    let renewal_service = Arc::clone(&service);
    let mut renewal_task = tokio::spawn(async move {
        renewal_loop(renewal_service, renewal_stop, renewal_fatal).await;
    });
    let instruction_stop = instruction_cancel.clone();
    let instruction_fatal = fatal_tx.clone();
    let instruction_service = Arc::clone(&service);
    let mut instruction_task = tokio::spawn(async move {
        instruction_loop(
            instruction_service,
            instructions,
            instruction_stop,
            instruction_fatal,
        )
        .await;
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
        result = &mut renewal_task => {
            if !renewal_cancel.is_cancelled() {
                outcome = Err(match result {
                    Ok(()) => HostError::ControlFatal,
                    Err(_) => HostError::TaskFailed,
                });
            }
        }
        result = &mut instruction_task => {
            if !instruction_cancel.is_cancelled() {
                outcome = Err(match result {
                    Ok(()) => HostError::ControlFatal,
                    Err(_) => HostError::TaskFailed,
                });
            }
        }
    }

    service.close();
    server_cancel.cancel();
    renewal_cancel.cancel();
    instruction_cancel.cancel();
    let mut joined_clean = true;
    match tokio::time::timeout(Duration::from_secs(6), &mut server_task).await {
        Ok(Ok(Ok(()))) => {}
        Ok(Ok(Err(error))) => {
            if outcome.is_ok() {
                outcome = Err(error);
            }
            joined_clean = false;
        }
        Ok(Err(_)) => {
            if outcome.is_ok() {
                outcome = Err(HostError::TaskFailed);
            }
            joined_clean = false;
        }
        Err(_) => {
            server_task.abort();
            let _ = tokio::time::timeout(Duration::from_secs(2), &mut server_task).await;
            if outcome.is_ok() {
                outcome = Err(HostError::TaskFailed);
            }
            joined_clean = false;
        }
    }
    match tokio::time::timeout(Duration::from_secs(3), &mut renewal_task).await {
        Ok(Ok(())) => {}
        Ok(Err(_)) => {
            if outcome.is_ok() {
                outcome = Err(HostError::TaskFailed);
            }
            joined_clean = false;
        }
        Err(_) => {
            renewal_task.abort();
            let _ = tokio::time::timeout(Duration::from_secs(2), &mut renewal_task).await;
            if outcome.is_ok() {
                outcome = Err(HostError::TaskFailed);
            }
            joined_clean = false;
        }
    }
    match tokio::time::timeout(Duration::from_secs(12), &mut instruction_task).await {
        Ok(Ok(())) => {}
        Ok(Err(_)) => {
            if outcome.is_ok() {
                outcome = Err(HostError::TaskFailed);
            }
            joined_clean = false;
        }
        Err(_) => {
            instruction_task.abort();
            let _ = tokio::time::timeout(Duration::from_secs(2), &mut instruction_task).await;
            if outcome.is_ok() {
                outcome = Err(HostError::TaskFailed);
            }
            joined_clean = false;
        }
    }
    if joined_clean && service.active_work() == 0 {
        match service.trusted_resign().await {
            TrustedOutcome::Completed(_) => {}
            TrustedOutcome::Deferred | TrustedOutcome::Failed(_) => {
                if outcome.is_ok() {
                    outcome = Err(HostError::TaskFailed);
                }
            }
        }
    } else if outcome.is_ok() {
        outcome = Err(HostError::TaskFailed);
    }
    outcome
}

#[cfg(test)]
mod tests {
    use super::*;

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
}
