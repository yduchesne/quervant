//! Production Search Node and Coordinator/Authority host composition (D05-G2).
//!
//! Each binary accepts one absolute, operator-owned private JSON config path,
//! validates every identity, trust material and resource limit before binding a
//! listener, and then owns one bounded supervisor task set for membership,
//! reconciliation, authenticated RPC serving and graceful drain.

mod backoff;
mod config;
pub(crate) mod coordinator;
mod lock;
mod node;

use std::time::Duration;

use quervant_objectstore::{
    ObjectStoreError, S3Config, S3ObjectStore, rustfs_reference_capabilities,
};

#[cfg(test)]
pub(crate) use config::LocalInstruction;
pub use config::{HostError, process_runtime_threads, validate_process_environment};
pub use coordinator::run_coordinator;
pub use node::run_search_node;

#[cfg(test)]
pub(crate) mod test_support;
#[cfg(test)]
mod tests;
#[cfg(test)]
#[path = "tests/real.rs"]
mod tests_real;

pub(crate) fn build_s3_store(
    endpoint: &str,
    region: &str,
    bucket: &str,
    prefix: &str,
    access_key: &str,
    secret_key: &str,
    conditional_versioned_update: bool,
) -> Result<S3ObjectStore, HostError> {
    let mut config = if conditional_versioned_update {
        S3Config::new(
            endpoint.to_owned(),
            region.to_owned(),
            bucket.to_owned(),
            access_key.to_owned(),
            secret_key.to_owned(),
        )
        .with_capabilities(rustfs_reference_capabilities().with_conditional_versioned_update(true))
    } else {
        S3Config::rustfs(
            endpoint.to_owned(),
            region.to_owned(),
            bucket.to_owned(),
            access_key.to_owned(),
            secret_key.to_owned(),
        )
    }
    .with_timeouts(Duration::from_secs(3), Duration::from_secs(20));
    if !prefix.is_empty() {
        config = config.with_prefix(prefix.to_owned());
    }
    S3ObjectStore::new(config).map_err(map_store_error)
}

fn map_store_error(_error: ObjectStoreError) -> HostError {
    HostError::StoreConfig
}

/// Wait for SIGINT/SIGTERM and cancel the shared host shutdown token.
pub async fn wait_for_shutdown_signal(shutdown: tokio_util::sync::CancellationToken) {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        let mut terminate = match signal(SignalKind::terminate()) {
            Ok(signal) => signal,
            Err(_) => {
                let _ = tokio::signal::ctrl_c().await;
                shutdown.cancel();
                return;
            }
        };
        tokio::select! {
            _ = tokio::signal::ctrl_c() => {}
            _ = terminate.recv() => {}
        }
    }
    #[cfg(not(unix))]
    {
        let _ = tokio::signal::ctrl_c().await;
    }
    shutdown.cancel();
}
