//! Production Coordinator/Authority supervisor composition.
//!
//! One guarded Coordinator driver owns election, renewal and guarded placement.
//! `PublicationService::renew` is the sole due-renewal/D05 tick route; there is
//! no parallel `Coordinator::run` or legacy scheduler. The Authority listener
//! serves only the existing authenticated Search Node publication and
//! reconciliation methods.

use std::sync::Arc;
use std::time::Duration;

use quervant_core::remote::RemoteTransferConfig;
use quervant_objectstore::S3ObjectStore;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use crate::control::placement::ObjectStorePointerReader;
use crate::control::{ChangeOutcome, ControlError, CoordinatorDriver, EtcdFactory};
use crate::publication::PublicationVerifier;
use crate::rpc::authority::AuthorityServer;
use crate::rpc::lifecycle::{EtcdEnrollmentFreshness, LifecycleEndpointConfig, LifecycleTransport};
use crate::service::application::{AuthorityScope, PublicationService, RenewalOutcome};
use crate::service::{PeerBinding, RpcLimits};

use super::backoff::{RetryBackoff, is_recoverable_transport};
use super::build_s3_store;
use super::config::{CoordinatorConfig, HostError, LocalInstruction};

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

fn instruction_retryable(error: ControlError) -> bool {
    matches!(
        error,
        ControlError::NotLeader
            | ControlError::LeaseLost
            | ControlError::LeaseUncertain
            | ControlError::Unavailable
            | ControlError::Deadline
            | ControlError::AmbiguousWrite
            | ControlError::Conflict
            | ControlError::StaleAssignment
            | ControlError::NotFound
            | ControlError::InvalidLifecycle
    )
}

async fn run_instruction(
    service: &PublicationService<EtcdFactory, S3ObjectStore>,
    instruction: LocalInstruction,
) -> Result<ChangeOutcome, ControlError> {
    match instruction {
        LocalInstruction::BootstrapEnrollment => {
            match service.trusted_bootstrap_enrollment().await {
                Ok(outcome) => Ok(outcome),
                Err(ControlError::AlreadyInitialized) => Ok(ChangeOutcome::Unchanged),
                Err(error) => Err(error),
            }
        }
        LocalInstruction::EnrolNode(node, incarnation) => {
            service.trusted_enrol_node(node, incarnation).await
        }
        LocalInstruction::RevokeNode(node, incarnation) => {
            service.trusted_revoke_node(node, incarnation).await
        }
        LocalInstruction::AllocateGrant(shard) => service
            .trusted_allocate_writer_grant(shard)
            .await
            .map(|_| ChangeOutcome::Changed),
        LocalInstruction::InstallOwner(shard) => service
            .trusted_allocate_and_install_owner(shard)
            .await
            .map(|_| ChangeOutcome::Changed),
    }
}

async fn process_instructions(
    service: &PublicationService<EtcdFactory, S3ObjectStore>,
    instructions: &[LocalInstruction],
    next: &mut usize,
) -> Result<(), HostError> {
    while let Some(instruction) = instructions.get(*next) {
        match run_instruction(service, *instruction).await {
            Ok(_) => {
                *next += 1;
            }
            Err(error) if instruction_retryable(error) => return Ok(()),
            Err(_) => return Err(HostError::ControlFatal),
        }
    }
    let _ = service;
    Ok(())
}

async fn renewal_loop(
    service: Arc<PublicationService<EtcdFactory, S3ObjectStore>>,
    instructions: Vec<LocalInstruction>,
    mut next_instruction: usize,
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
                if let Err(error) =
                    process_instructions(&service, &instructions, &mut next_instruction).await
                {
                    let _ = fatal.send(error).await;
                    return;
                }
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
        renewal_loop(
            renewal_service,
            instructions,
            0,
            renewal_stop,
            renewal_fatal,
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
    }

    server_cancel.cancel();
    renewal_cancel.cancel();
    service.close();
    let _ = tokio::time::timeout(Duration::from_secs(6), &mut server_task).await;
    if !server_task.is_finished() {
        server_task.abort();
    }
    let _ = tokio::time::timeout(Duration::from_secs(2), &mut renewal_task).await;
    if !renewal_task.is_finished() {
        renewal_task.abort();
    }
    let _ = service.trusted_resign().await;
    outcome
}
