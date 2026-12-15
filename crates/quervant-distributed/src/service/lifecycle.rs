//! Transport-neutral Search Node lifecycle observation service admission (D05-G).
//!
//! The service reuses D01 verified-peer admission, limits, deadline and
//! nonblocking global/per-principal permits, adds only the Coordinator-only
//! lifecycle role and capability-5 negotiation path, and dispatches exactly one
//! read-only local owner observation. No request body, status text or cached
//! result can prove readiness; a cancelled or expired call never returns a
//! positive observation.

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use tokio_util::sync::CancellationToken;

use crate::control::lifecycle::{LifecycleHost, LifecycleRequest, LifecycleResult, SlotObserver};

use super::ServiceStats;
use super::admission::{
    Admission, AuthRegistry, AuthenticatedPeer, ConfigError, PeerBinding, RpcLimits,
};
use super::error::{ErrorCode, ServiceError};
use super::negotiation::{ValidatedHeader, validate_header};
use super::types::{HeaderInput, LifecycleMethod};

/// Bounded diagnostic counters for the lifecycle observation endpoint.
#[derive(Debug, Default)]
pub(crate) struct LifecycleStats {
    observed: AtomicU64,
    pre_dispatch_rejections: AtomicU64,
}

/// A point-in-time view of the bounded lifecycle counters.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) struct LifecycleStatsSnapshot {
    observed: u64,
    pre_dispatch_rejections: u64,
}

impl LifecycleStatsSnapshot {
    /// Calls that reached exactly one local owner observation.
    #[must_use]
    pub(crate) const fn observed(&self) -> u64 {
        self.observed
    }

    /// Calls refused before any owner observation.
    #[must_use]
    pub(crate) const fn pre_dispatch_rejections(&self) -> u64 {
        self.pre_dispatch_rejections
    }
}

/// The Search Node lifecycle observation service.
pub(crate) struct LifecycleService {
    admission: Admission,
    host: LifecycleHost,
    observer: Arc<dyn SlotObserver>,
    stats: LifecycleStats,
    shared_stats: Arc<ServiceStats>,
}

impl LifecycleStats {
    /// Returns a point-in-time snapshot of the bounded lifecycle counters.
    pub(crate) fn snapshot(&self) -> LifecycleStatsSnapshot {
        LifecycleStatsSnapshot {
            observed: self.observed.load(Ordering::Relaxed),
            pre_dispatch_rejections: self.pre_dispatch_rejections.load(Ordering::Relaxed),
        }
    }
}

impl std::fmt::Debug for LifecycleService {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("LifecycleService")
            .field("host", &self.host)
            .field("limits", &self.admission.limits())
            .field("stats", &self.stats.snapshot())
            .finish_non_exhaustive()
    }
}

impl LifecycleService {
    /// Builds a lifecycle service from validated limits, peer bindings, the
    /// exact host incarnation and its actual owner observer.
    ///
    /// # Errors
    ///
    /// Returns [`ConfigError`] when the limits or bindings violate the D01
    /// configuration contract.
    pub(crate) fn new(
        limits: RpcLimits,
        bindings: Vec<PeerBinding>,
        host: LifecycleHost,
        observer: Arc<dyn SlotObserver>,
    ) -> Result<Arc<Self>, ConfigError> {
        limits.validate()?;
        let registry = Arc::new(AuthRegistry::new(
            &bindings,
            limits.max_active_work_per_principal(),
        )?);
        let shutdown = CancellationToken::new();
        let shared_stats = Arc::new(ServiceStats::new());
        let admission = Admission::new(limits, registry, shutdown, Arc::clone(&shared_stats));
        Ok(Arc::new(Self {
            admission,
            host,
            observer,
            stats: LifecycleStats::default(),
            shared_stats,
        }))
    }

    /// Returns the configured limits.
    #[must_use]
    pub(crate) fn limits(&self) -> RpcLimits {
        *self.admission.limits()
    }

    /// Returns the exact host identity.
    #[must_use]
    pub(crate) const fn host(&self) -> LifecycleHost {
        self.host
    }

    /// Returns the shared connection/work statistics handle.
    #[must_use]
    pub(crate) fn shared_stats(&self) -> Arc<ServiceStats> {
        Arc::clone(&self.shared_stats)
    }

    /// Returns the number of currently held global work permits.
    #[must_use]
    pub(crate) fn active_work(&self) -> u64 {
        self.admission.active_work()
    }

    /// Returns a snapshot of the bounded lifecycle counters.
    #[must_use]
    pub(crate) fn stats(&self) -> LifecycleStatsSnapshot {
        self.stats.snapshot()
    }

    /// Closes admission; admitted work retains its permits until it exits.
    pub(crate) fn close(&self) {
        self.admission.shutdown_token().cancel();
    }

    /// Records one refused call before any owner observation.
    pub(crate) fn record_pre_dispatch_rejection(&self) {
        self.stats
            .pre_dispatch_rejections
            .fetch_add(1, Ordering::Relaxed);
    }

    /// Authenticates a verified TLS leaf and applies the Coordinator-only
    /// lifecycle role policy.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorCode::Unauthenticated`] when no enrolled binding matches
    /// and [`ErrorCode::Forbidden`] when the authenticated role is not the
    /// Coordinator control-plane role.
    pub(crate) fn authenticate_caller(
        &self,
        leaf_der: Option<&[u8]>,
        method: LifecycleMethod,
    ) -> Result<AuthenticatedPeer, ServiceError> {
        let peer = self.admission.authenticate(leaf_der)?;
        self.admission.authorize_lifecycle(&peer, method)?;
        Ok(peer)
    }

    /// Consumes one already-authenticated peer for header validation, lifecycle
    /// negotiation, deadline calculation, shutdown and nonblocking work
    /// admission.
    ///
    /// # Errors
    ///
    /// Returns a fixed, redacted [`ServiceError`] for any refusal before body
    /// interpretation and before any permit is held on failure.
    pub(crate) fn admit_authenticated_envelope(
        &self,
        peer: AuthenticatedPeer,
        method: LifecycleMethod,
        header: &HeaderInput,
        grpc_timeout: Option<&str>,
    ) -> Result<super::admission::LifecycleContext, ServiceError> {
        let validated: ValidatedHeader =
            validate_header(header, self.admission.limits().max_timeout_ms())?;
        self.admission
            .admit_lifecycle(peer, method, &validated, grpc_timeout)
    }

    /// Checks that a decoded request belongs to this exact host incarnation.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorCode::Forbidden`] when any cluster, native or node
    /// incarnation identity differs from the configured host.
    pub(crate) fn validate_host_scope(
        &self,
        context: &super::admission::LifecycleContext,
        request: &LifecycleRequest,
    ) -> Result<(), ServiceError> {
        if request.cluster != self.host.cluster()
            || request.native != self.host.native()
            || request.assignment.node_id() != self.host.node()
            || request.assignment.incarnation() != self.host.incarnation()
        {
            return Err(ServiceError::new(
                ErrorCode::Forbidden,
                Some(context.request_id()),
            ));
        }
        Ok(())
    }

    /// Dispatches one read-only local owner observation.
    ///
    /// The call is checked live before and after the single owner observation,
    /// so a deadline expiry or cancellation can never yield a positive result.
    ///
    /// # Errors
    ///
    /// Returns the validated context's typed deadline/cancellation error, or a
    /// forbidden scope error from [`Self::validate_host_scope`].
    pub(crate) fn observe(
        &self,
        context: &super::admission::LifecycleContext,
        request: &LifecycleRequest,
    ) -> Result<LifecycleResult, ServiceError> {
        context.check_live()?;
        self.validate_host_scope(context, request)?;
        let result = self.observer.observe(request);
        context.check_live()?;
        self.stats.observed.fetch_add(1, Ordering::Relaxed);
        Ok(result)
    }
}
