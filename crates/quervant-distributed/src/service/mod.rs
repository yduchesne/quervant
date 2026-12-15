//! Transport-neutral internal service contracts, admission and lifecycle.
//!
//! The [`InternalControlService`] trait is the real first service trait of the
//! distributed foundation. It carries no transport types: Tonic, Prost, HTTP and
//! generated DTOs appear only in [`crate::rpc`].
//!
//! A service instance owns immutable configuration, admission state, bounded
//! diagnostic statistics and a shutdown/registration lock. It never installs a
//! global tracing subscriber and never creates a Tokio runtime.

pub mod admission;
// The E2 transport composes this seam; until then it is exercised by the
// in-crate application acceptance tests only.
#[allow(dead_code)]
pub(crate) mod application;
pub mod error;
#[allow(dead_code)]
pub(crate) mod lifecycle;
mod negotiation;
mod probe;
pub mod types;

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};

use tokio_util::sync::CancellationToken;
use tokio_util::task::TaskTracker;

pub use admission::{ConfigError, MAX_PEER_BINDINGS, PeerBinding, RpcLimits};
pub use error::{ErrorCode, ServiceError};
pub(crate) use negotiation::{ValidatedHeader, validate_header};
pub use types::{
    ApplicationMethod, CAP_NEGOTIATION_V1, CAP_OBSERVE_SLOT_V1, CAP_PUBLISH_GENERATION_V1,
    CAP_RECONCILE_PUBLICATION_V1, CAP_TRANSPORT_PROBE_V1, HARD_MAX_TIMEOUT_MS, HeaderInput,
    InternalControlService, LifecycleMethod, MAX_CAPABILITY_ENTRIES, MAX_INTERVAL_MS,
    MAX_MESSAGE_BYTES, MAX_OPTIONAL_CAPABILITIES, MAX_PROBE_PAYLOAD_BYTES, MAX_PROBE_SAMPLES,
    MAX_REQUIRED_CAPABILITIES, MAX_SAMPLE_BYTES, MAX_SUPPORTED_VERSIONS, Method, Negotiated,
    NegotiationResult, PROTOCOL_V1, Principal, ProbeEvent, ProbeInput, ProbeSpec, RequestContext,
    RequestId, ResultStream, SUPPORTED_APPLICATION_CAPABILITIES, SUPPORTED_CAPABILITIES,
    SUPPORTED_LIFECYCLE_CAPABILITIES, ServiceResult, ServiceRole, TransportLimits,
};

use admission::{Admission, AuthRegistry, ENDPOINT_ROLE};

/// A point-in-time view of the service's bounded diagnostic counters.
///
/// These counters are diagnostics, not authoritative cluster accounting. They
/// are individual atomics, so a snapshot is not a linearizable multi-counter
/// read; tests assert them at quiescent barriers.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct ServiceStatsSnapshot {
    negotiate_dispatched: u64,
    probe_dispatched: u64,
    active_work: u64,
    active_producers: u64,
    peak_active_producers: u64,
    samples_enqueued: u64,
    samples_received: u64,
    completed_producers: u64,
    deadline_stops: u64,
    cancelled_stops: u64,
    internal_stops: u64,
    active_connections: u64,
    peak_accepted_connections: u64,
}

impl ServiceStatsSnapshot {
    /// Returns the number of dispatched `Negotiate` calls.
    #[must_use]
    pub const fn negotiate_dispatched(&self) -> u64 {
        self.negotiate_dispatched
    }

    /// Returns the number of dispatched `ProbeTransport` calls.
    #[must_use]
    pub const fn probe_dispatched(&self) -> u64 {
        self.probe_dispatched
    }

    /// Returns the number of currently held global work permits.
    #[must_use]
    pub const fn active_work(&self) -> u64 {
        self.active_work
    }

    /// Returns the number of currently running diagnostic producers.
    #[must_use]
    pub const fn active_producers(&self) -> u64 {
        self.active_producers
    }

    /// Returns the peak number of concurrently running diagnostic producers.
    #[must_use]
    pub const fn peak_active_producers(&self) -> u64 {
        self.peak_active_producers
    }

    /// Returns the number of diagnostic samples enqueued by a producer.
    #[must_use]
    pub const fn samples_enqueued(&self) -> u64 {
        self.samples_enqueued
    }

    /// Returns the number of diagnostic samples observed by a consumer.
    #[must_use]
    pub const fn samples_received(&self) -> u64 {
        self.samples_received
    }

    /// Returns the number of producers that completed a full transcript.
    #[must_use]
    pub const fn completed_producers(&self) -> u64 {
        self.completed_producers
    }

    /// Returns the number of producers that stopped on a deadline.
    #[must_use]
    pub const fn deadline_stops(&self) -> u64 {
        self.deadline_stops
    }

    /// Returns the number of producers that stopped on cancellation.
    #[must_use]
    pub const fn cancelled_stops(&self) -> u64 {
        self.cancelled_stops
    }

    /// Returns the number of producers that stopped on an internal failure.
    #[must_use]
    pub const fn internal_stops(&self) -> u64 {
        self.internal_stops
    }

    /// Returns the number of currently accepted TCP connections.
    #[must_use]
    pub const fn active_connections(&self) -> u64 {
        self.active_connections
    }

    /// Returns the peak number of concurrently accepted TCP connections.
    #[must_use]
    pub const fn peak_accepted_connections(&self) -> u64 {
        self.peak_accepted_connections
    }
}

fn bump(counter: &AtomicU64) -> u64 {
    counter
        .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |value| {
            Some(value.saturating_add(1))
        })
        .unwrap_or(u64::MAX)
        .saturating_add(1)
}

fn drop_one(counter: &AtomicU64) {
    let _ = counter.fetch_update(Ordering::Relaxed, Ordering::Relaxed, |value| {
        Some(value.saturating_sub(1))
    });
}

/// Bounded diagnostic counters for operators and tests.
#[derive(Debug, Default)]
pub struct ServiceStats {
    negotiate_dispatched: AtomicU64,
    probe_dispatched: AtomicU64,
    active_work: AtomicU64,
    active_producers: AtomicU64,
    peak_active_producers: AtomicU64,
    samples_enqueued: AtomicU64,
    samples_received: AtomicU64,
    completed_producers: AtomicU64,
    deadline_stops: AtomicU64,
    cancelled_stops: AtomicU64,
    internal_stops: AtomicU64,
    active_connections: AtomicU64,
    peak_accepted_connections: AtomicU64,
}

impl ServiceStats {
    /// Creates a zeroed counter set.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Returns a snapshot of every counter.
    #[must_use]
    pub fn snapshot(&self) -> ServiceStatsSnapshot {
        ServiceStatsSnapshot {
            negotiate_dispatched: self.negotiate_dispatched.load(Ordering::Relaxed),
            probe_dispatched: self.probe_dispatched.load(Ordering::Relaxed),
            active_work: self.active_work.load(Ordering::Relaxed),
            active_producers: self.active_producers.load(Ordering::Relaxed),
            peak_active_producers: self.peak_active_producers.load(Ordering::Relaxed),
            samples_enqueued: self.samples_enqueued.load(Ordering::Relaxed),
            samples_received: self.samples_received.load(Ordering::Relaxed),
            completed_producers: self.completed_producers.load(Ordering::Relaxed),
            deadline_stops: self.deadline_stops.load(Ordering::Relaxed),
            cancelled_stops: self.cancelled_stops.load(Ordering::Relaxed),
            internal_stops: self.internal_stops.load(Ordering::Relaxed),
            active_connections: self.active_connections.load(Ordering::Relaxed),
            peak_accepted_connections: self.peak_accepted_connections.load(Ordering::Relaxed),
        }
    }

    pub(crate) fn negotiate_dispatched(&self) {
        bump(&self.negotiate_dispatched);
    }

    pub(crate) fn probe_dispatched(&self) {
        bump(&self.probe_dispatched);
    }

    pub(crate) fn work_acquired(&self) {
        bump(&self.active_work);
    }

    pub(crate) fn work_released(&self) {
        drop_one(&self.active_work);
    }

    pub(crate) fn producer_started(&self) {
        let active = bump(&self.active_producers);
        let _ =
            self.peak_active_producers
                .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |peak| {
                    Some(peak.max(active))
                });
    }

    pub(crate) fn producer_released(&self) {
        drop_one(&self.active_producers);
    }

    pub(crate) fn producer_completed(&self) {
        bump(&self.completed_producers);
    }

    pub(crate) fn producer_deadline_stop(&self) {
        bump(&self.deadline_stops);
    }

    pub(crate) fn producer_cancelled_stop(&self) {
        bump(&self.cancelled_stops);
    }

    pub(crate) fn producer_internal_stop(&self) {
        bump(&self.internal_stops);
    }

    pub(crate) fn sample_enqueued(&self) {
        bump(&self.samples_enqueued);
    }

    pub(crate) fn sample_received(&self) {
        bump(&self.samples_received);
    }

    pub(crate) fn connection_accepted(&self) {
        let active = bump(&self.active_connections);
        let _ = self.peak_accepted_connections.fetch_update(
            Ordering::Relaxed,
            Ordering::Relaxed,
            |peak| Some(peak.max(active)),
        );
    }

    pub(crate) fn connection_released(&self) {
        drop_one(&self.active_connections);
    }
}

/// Shutdown state and the diagnostic-producer tracker.
///
/// A single synchronous mutex protects `closing` *and* task registration, which
/// is what actually forbids spawning after shutdown: `TaskTracker::close` alone
/// still permits spawning.
struct Lifecycle {
    closing: bool,
    tracker: TaskTracker,
}

/// The D01 internal control service implementation.
///
/// This implementation performs real work: it returns the configured
/// negotiation transcript and runs the bounded finite transport-diagnostic
/// producer. It does not fabricate shard, query or readiness behaviour.
pub struct FoundationService {
    admission: Admission,
    stats: Arc<ServiceStats>,
    lifecycle: Mutex<Lifecycle>,
}

impl std::fmt::Debug for FoundationService {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("FoundationService")
            .field("limits", self.admission.limits())
            .field("stats", &self.stats.snapshot())
            .finish_non_exhaustive()
    }
}

impl FoundationService {
    /// Builds a service from validated limits and static peer bindings.
    ///
    /// # Errors
    ///
    /// Returns [`ConfigError`] when the limits or bindings violate the
    /// configuration contract.
    pub fn new(limits: RpcLimits, bindings: Vec<PeerBinding>) -> Result<Arc<Self>, ConfigError> {
        limits.validate()?;
        let registry = Arc::new(AuthRegistry::new(
            &bindings,
            limits.max_active_work_per_principal(),
        )?);
        let shutdown = CancellationToken::new();
        let stats = Arc::new(ServiceStats::new());
        let admission = Admission::new(limits, registry, shutdown, Arc::clone(&stats));
        Ok(Arc::new(Self {
            admission,
            stats,
            lifecycle: Mutex::new(Lifecycle {
                closing: false,
                tracker: TaskTracker::new(),
            }),
        }))
    }

    /// Returns the configured operational limits.
    #[must_use]
    pub fn limits(&self) -> RpcLimits {
        *self.admission.limits()
    }

    /// Returns a snapshot of the bounded diagnostic counters.
    #[must_use]
    pub fn stats(&self) -> ServiceStatsSnapshot {
        self.stats.snapshot()
    }

    pub(crate) fn stats_handle(&self) -> Arc<ServiceStats> {
        Arc::clone(&self.stats)
    }

    pub(crate) fn admission(&self) -> &Admission {
        &self.admission
    }

    fn lifecycle(&self) -> Result<MutexGuard<'_, Lifecycle>, ServiceError> {
        self.lifecycle
            .lock()
            .map_err(|_| ServiceError::early(ErrorCode::Internal))
    }

    /// Starts a checked shutdown: no new probe may register afterwards.
    ///
    /// Registration and the `closing` flag share one synchronous lock, so an
    /// admitted-but-unregistered call cannot start after this returns. This is
    /// idempotent and does **not** wait for admitted work.
    ///
    /// # Errors
    ///
    /// Returns a typed failure when the lifecycle lock is poisoned. In that case
    /// admission is still cancelled, but tracker closure is *not* proven, so the
    /// caller must not report a clean shutdown.
    pub(crate) fn close_checked(&self) -> ServiceResult<()> {
        match self.lifecycle.lock() {
            Ok(mut lifecycle) => {
                if !lifecycle.closing {
                    lifecycle.closing = true;
                    self.admission.shutdown_token().cancel();
                    lifecycle.tracker.close();
                }
                Ok(())
            }
            Err(_) => {
                // Fail closed: refuse new work, but never claim a proven drain.
                self.admission.shutdown_token().cancel();
                Err(ServiceError::early(ErrorCode::Internal))
            }
        }
    }

    /// Best-effort shutdown signal.
    ///
    /// This exists for compatibility and for RAII guards. It discards the checked
    /// result deliberately and therefore proves nothing about drain; production
    /// serving uses the checked `FoundationService::close_checked` for any success claim.
    pub fn close(&self) {
        let _ = self.close_checked();
    }

    /// Waits until every tracked diagnostic producer has finished.
    ///
    /// # Errors
    ///
    /// Returns a typed failure when the lifecycle lock is poisoned, rather than
    /// pretending the tracker was observed.
    pub(crate) async fn wait_for_producers(&self) -> ServiceResult<()> {
        let tracker = match self.lifecycle.lock() {
            Ok(lifecycle) => lifecycle.tracker.clone(),
            Err(_) => return Err(ServiceError::early(ErrorCode::Internal)),
        };
        tracker.wait().await;
        Ok(())
    }

    fn negotiation_result(&self, context: &RequestContext) -> NegotiationResult {
        NegotiationResult::new(
            context.request_id(),
            context.negotiated().version(),
            SUPPORTED_CAPABILITIES.to_vec(),
            context.negotiated().enabled().to_vec(),
            ENDPOINT_ROLE,
            self.admission.limits().transport_limits(),
        )
    }
}

impl InternalControlService for FoundationService {
    fn negotiate(&self, context: RequestContext) -> ServiceResult<NegotiationResult> {
        if context.method() != Method::Negotiate {
            return Err(ServiceError::new(
                ErrorCode::Internal,
                Some(context.request_id()),
            ));
        }
        context.check_live()?;
        self.stats.negotiate_dispatched();
        Ok(self.negotiation_result(&context))
    }

    fn probe_transport(
        &self,
        context: RequestContext,
        spec: ProbeSpec,
    ) -> ServiceResult<ResultStream<ProbeEvent>> {
        if context.method() != Method::ProbeTransport {
            return Err(ServiceError::new(
                ErrorCode::Internal,
                Some(context.request_id()),
            ));
        }
        context.check_live()?;
        let request_id = context.request_id();
        let negotiation = self.negotiation_result(&context);
        let handle = probe::open(context, spec, negotiation, Arc::clone(&self.stats));

        // Registration and the closing check share one synchronous lock, so an
        // admitted-but-unregistered call cannot start after `close()`.
        let lifecycle = self
            .lifecycle()
            .map_err(|error| ServiceError::new(error.code(), Some(request_id)))?;
        if lifecycle.closing {
            drop(lifecycle);
            drop(handle);
            return Err(ServiceError::new(ErrorCode::Cancelled, Some(request_id)));
        }
        lifecycle.tracker.spawn(handle.producer);
        drop(lifecycle);
        self.stats.probe_dispatched();
        Ok(handle.stream)
    }
}

#[cfg(test)]
mod tests {
    use super::negotiation::ValidatedHeader;
    use super::*;
    use sha2::{Digest, Sha256};

    fn binding(byte: u8, id: &str, role: ServiceRole) -> PeerBinding {
        PeerBinding::new([byte; 32], id, role).expect("binding")
    }

    fn sha_of(data: &[u8]) -> [u8; 32] {
        let digest = Sha256::digest(data);
        let mut out = [0u8; 32];
        out.copy_from_slice(digest.as_slice());
        out
    }

    fn service() -> Arc<FoundationService> {
        FoundationService::new(
            RpcLimits::default(),
            vec![binding(1, "coordinator", ServiceRole::Coordinator)],
        )
        .expect("service")
    }

    fn probe_service() -> Arc<FoundationService> {
        FoundationService::new(
            RpcLimits::default(),
            vec![
                PeerBinding::new(sha_of(b"leaf"), "coordinator", ServiceRole::Coordinator)
                    .expect("binding"),
            ],
        )
        .expect("service")
    }

    fn probe_header() -> ValidatedHeader {
        ValidatedHeader {
            request_id: RequestId::new(&[1u8; 16]).expect("id"),
            supported_versions: vec![PROTOCOL_V1],
            required_capabilities: vec![CAP_TRANSPORT_PROBE_V1],
            optional_capabilities: vec![],
            timeout_ms: 1_000,
        }
    }

    #[test]
    fn u01_wrapper_and_service_construction_preserve_core() {
        assert_eq!(crate::core_project_name(), "quervant-core");
        let service = service();
        assert_eq!(service.limits().max_message_bytes(), 16_384);
        assert_eq!(service.stats().negotiate_dispatched(), 0);
        assert_eq!(service.admission().limits().max_active_work(), 16);
    }

    #[test]
    fn invalid_config_is_rejected_before_any_listener() {
        assert_eq!(
            FoundationService::new(RpcLimits::default(), Vec::new()).err(),
            Some(ConfigError::NoPeerBindings)
        );
        assert!(
            FoundationService::new(
                RpcLimits::default().with_max_active_work(0),
                vec![binding(1, "a", ServiceRole::Coordinator)]
            )
            .is_err()
        );
        assert!(
            FoundationService::new(
                RpcLimits::default(),
                vec![
                    binding(1, "a", ServiceRole::Coordinator),
                    binding(1, "b", ServiceRole::Coordinator)
                ]
            )
            .is_err()
        );
    }

    #[tokio::test]
    async fn u02_service_is_send_sync_and_trait_object_usable() {
        fn assert_send_sync<T: Send + Sync + 'static>() {}
        fn takes_dyn(service: &dyn InternalControlService) {
            let _ = service;
        }
        assert_send_sync::<FoundationService>();
        assert_send_sync::<ServiceStats>();

        let service = service();
        takes_dyn(service.as_ref());
        let stream: crate::service::ResultStream<ProbeEvent> = Box::pin(futures::stream::empty());
        fn assert_send<T: Send + 'static>(_: T) {}
        assert_send(stream);
    }

    #[tokio::test]
    async fn u17_close_is_idempotent_and_prevents_registration() {
        let service = probe_service();
        assert_eq!(service.stats().active_producers(), 0);

        let peer = service
            .admission()
            .registry()
            .authenticate_leaf(b"leaf")
            .expect("enrolled");
        let (context, spec) = service
            .admission()
            .admit_probe(
                peer,
                &probe_header(),
                &ProbeInput {
                    sample_count: 2,
                    sample_bytes: 4,
                    interval_ms: 0,
                },
                None,
            )
            .expect("admitted");
        assert_eq!(service.stats().active_work(), 1);

        // Close before registration: the admitted context must not start work.
        service.close();
        service.close();
        let refused = <FoundationService as InternalControlService>::probe_transport(
            service.as_ref(),
            context,
            spec,
        );
        let error = match refused {
            Err(error) => error,
            Ok(_) => panic!("probe must be refused after close"),
        };
        assert_eq!(error.code(), ErrorCode::Cancelled);
        assert_eq!(service.stats().active_work(), 0, "permits released");
        assert_eq!(service.stats().active_producers(), 0, "no producer spawned");

        service.wait_for_producers().await.expect("tracker drained");
        assert_eq!(service.stats().active_producers(), 0);
    }

    #[tokio::test]
    async fn u16_negotiate_after_close_is_refused_at_admission() {
        let service = probe_service();
        service.close();
        let peer = service
            .admission()
            .registry()
            .authenticate_leaf(b"leaf")
            .expect("enrolled");
        let error = service
            .admission()
            .admit_probe(
                peer,
                &probe_header(),
                &ProbeInput {
                    sample_count: 1,
                    sample_bytes: 1,
                    interval_ms: 0,
                },
                None,
            )
            .expect_err("refused");
        assert_eq!(error.code(), ErrorCode::Unavailable);
        assert_eq!(service.stats().active_work(), 0);
    }

    #[tokio::test]
    async fn u16_method_mismatch_is_an_internal_invariant_violation() {
        let service = probe_service();
        let peer = service
            .admission()
            .registry()
            .authenticate_leaf(b"leaf")
            .expect("enrolled");
        let (context, _spec) = service
            .admission()
            .admit_probe(
                peer,
                &probe_header(),
                &ProbeInput {
                    sample_count: 1,
                    sample_bytes: 1,
                    interval_ms: 0,
                },
                None,
            )
            .expect("admitted");
        let error =
            <FoundationService as InternalControlService>::negotiate(service.as_ref(), context)
                .expect_err("mismatched method");
        assert_eq!(error.code(), ErrorCode::Internal);
    }

    // ------------------------------------------- F1-S06 / F1-S07 / F1-A01

    /// Poisons the lifecycle mutex by panicking while holding its guard.
    fn poison_lifecycle(service: &FoundationService) {
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _guard = service.lifecycle.lock().expect("lock");
            panic!("F1 poison");
        }));
        assert!(
            service.lifecycle.lock().is_err(),
            "F1 lifecycle must be poisoned"
        );
    }

    #[tokio::test]
    async fn f1_s06_poisoned_lifecycle_fails_closed() {
        let service = probe_service();
        poison_lifecycle(&service);

        let error = service.close_checked().expect_err("F1-S06 poisoned close");
        assert_eq!(error.code(), ErrorCode::Internal, "F1-S06");
        assert!(
            service.admission().shutdown_token().is_cancelled(),
            "F1-S06 admission must still be cancelled"
        );

        let tracker = service.wait_for_producers().await;
        assert!(tracker.is_err(), "F1-S06 tracker drain is not proven");
        assert_eq!(
            tracker.err().map(|error| error.code()),
            Some(ErrorCode::Internal),
            "F1-S06"
        );
        // The checked public wrapper never panics or claims success.
        service.close();
    }

    #[tokio::test]
    async fn f1_s07_poisoned_registration_fails_with_the_validated_id() {
        let service = probe_service();
        let peer = service
            .admission()
            .registry()
            .authenticate_leaf(b"leaf")
            .expect("enrolled");
        let (context, spec) = service
            .admission()
            .admit_probe(
                peer,
                &probe_header(),
                &ProbeInput {
                    sample_count: 1,
                    sample_bytes: 1,
                    interval_ms: 0,
                },
                None,
            )
            .expect("admitted");
        let request_id = context.request_id();
        poison_lifecycle(&service);

        let error = match <FoundationService as InternalControlService>::probe_transport(
            service.as_ref(),
            context,
            spec,
        ) {
            Err(error) => error,
            Ok(_) => panic!("F1-S07 poisoned registration must fail"),
        };
        assert_eq!(error.code(), ErrorCode::Internal, "F1-S07");
        assert_eq!(
            error.request_id(),
            Some(request_id),
            "F1-S07 post-envelope error must carry the validated id"
        );
        assert_eq!(service.stats().probe_dispatched(), 0, "F1-S07 no dispatch");
        assert_eq!(service.stats().active_producers(), 0, "F1-S07 no producer");
        assert_eq!(service.stats().active_work(), 0, "F1-S07 permits released");
    }

    #[test]
    fn f1_a01_every_role_method_pair_is_explicit() {
        // Independent expectations, one row per (role, method).
        let expected = [
            (ServiceRole::Coordinator, Method::Negotiate, true),
            (ServiceRole::Coordinator, Method::ProbeTransport, true),
            (ServiceRole::QueryAggregator, Method::Negotiate, true),
            (ServiceRole::QueryAggregator, Method::ProbeTransport, true),
            (ServiceRole::IndexingCoordinator, Method::Negotiate, true),
            (
                ServiceRole::IndexingCoordinator,
                Method::ProbeTransport,
                true,
            ),
            (ServiceRole::SearchNode, Method::Negotiate, false),
            (ServiceRole::SearchNode, Method::ProbeTransport, false),
            (ServiceRole::PublicationAuthority, Method::Negotiate, false),
            (
                ServiceRole::PublicationAuthority,
                Method::ProbeTransport,
                false,
            ),
        ];
        assert_eq!(expected.len(), 10, "F1-A01 five roles x two methods");
        for (role, method, allowed) in expected {
            assert_eq!(
                admission::role_allows(role, method),
                allowed,
                "F1-A01 {role:?}/{method:?}"
            );
        }
    }
}
