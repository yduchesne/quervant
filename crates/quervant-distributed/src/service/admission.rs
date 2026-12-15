//! Peer identity, role policy, limits and non-blocking work admission.
//!
//! Identity is derived exclusively from a verified TLS leaf certificate
//! fingerprint matched against immutable static operator configuration. Request
//! bodies and request metadata never contribute identity, role or authority.
//! Work admission is non-blocking: an overloaded service rejects immediately
//! rather than queueing, so no unbounded waiter set can form.

use std::sync::Arc;
use std::time::Duration;

use sha2::{Digest, Sha256};
use tokio::sync::{OwnedSemaphorePermit, Semaphore};
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;

use super::ServiceStats;
use super::error::{ErrorCode, ServiceError};
use super::negotiation::{self, ValidatedHeader};
use super::types::{
    ApplicationMethod, HARD_MAX_TIMEOUT_MS, LifecycleMethod, MAX_INTERVAL_MS, MAX_MESSAGE_BYTES,
    MAX_PROBE_PAYLOAD_BYTES, MAX_PROBE_SAMPLES, MAX_SAMPLE_BYTES, Method, Negotiated, Principal,
    ProbeInput, ProbeSpec, RequestContext, RequestId, ServiceRole, TransportLimits,
};

/// Maximum number of configured peer bindings.
pub const MAX_PEER_BINDINGS: usize = 64;

/// Maximum accepted length of a principal identifier.
pub const MAX_PRINCIPAL_ID_LEN: usize = 64;

/// Maximum accepted DER length of a single leaf certificate.
pub const MAX_LEAF_DER_BYTES: usize = 65_536;

/// Maximum accepted number of certificates in a presented chain.
pub const MAX_CHAIN_CERTS: usize = 8;

/// Hard maximum number of concurrently accepted TCP connections.
pub const HARD_MAX_CONNECTIONS: u32 = 64;

/// Hard maximum of globally active application work units.
pub const HARD_MAX_ACTIVE_WORK: u32 = 64;

/// A static, operator-supplied binding from a leaf certificate fingerprint to a
/// principal identifier and an internal role.
///
/// Bindings are provisioned out of band and are never edited at runtime. A
/// binding is not a cluster membership grant, a tenant grant or a shard
/// ownership grant.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PeerBinding {
    fingerprint: [u8; 32],
    principal_id: String,
    role: ServiceRole,
}

impl PeerBinding {
    /// Creates a binding.
    ///
    /// # Errors
    ///
    /// Returns [`ConfigError`] when the fingerprint is all zero or the principal
    /// identifier is empty, longer than 64 characters or contains a character
    /// outside `[A-Za-z0-9_.-]`.
    pub fn new(
        fingerprint: [u8; 32],
        principal_id: impl Into<String>,
        role: ServiceRole,
    ) -> Result<Self, ConfigError> {
        let principal_id = principal_id.into();
        if fingerprint == [0u8; 32] {
            return Err(ConfigError::ZeroFingerprint);
        }
        if principal_id.is_empty() || principal_id.len() > MAX_PRINCIPAL_ID_LEN {
            return Err(ConfigError::InvalidPrincipalId);
        }
        if !principal_id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'.' | b'-'))
        {
            return Err(ConfigError::InvalidPrincipalId);
        }
        Ok(Self {
            fingerprint,
            principal_id,
            role,
        })
    }

    /// Returns the SHA-256 fingerprint of the bound leaf certificate.
    #[must_use]
    pub const fn fingerprint(&self) -> &[u8; 32] {
        &self.fingerprint
    }

    /// Returns the operator-configured principal identifier.
    #[must_use]
    pub fn principal_id(&self) -> &str {
        &self.principal_id
    }

    /// Returns the internal role bound to this identity.
    #[must_use]
    pub const fn role(&self) -> ServiceRole {
        self.role
    }
}

/// A server configuration error detected before any network binding.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ConfigError {
    /// No peer binding was configured.
    NoPeerBindings,
    /// More than [`MAX_PEER_BINDINGS`] bindings were configured.
    TooManyPeerBindings,
    /// A binding fingerprint is all zero.
    ZeroFingerprint,
    /// Two bindings share a fingerprint.
    DuplicateFingerprint,
    /// A principal identifier is empty, over-long or contains invalid characters.
    InvalidPrincipalId,
    /// Two bindings share a principal identifier.
    DuplicatePrincipalId,
    /// A limit is outside its accepted range.
    InvalidLimit(&'static str),
    /// A required TLS material field is empty.
    EmptyTlsMaterial,
    /// A TLS material field exceeds its accepted size.
    OversizedTlsMaterial,
    /// The configured TLS DNS name is empty, over-long, non-ASCII or a wildcard.
    InvalidDnsName,
}

impl std::fmt::Display for ConfigError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(match self {
            Self::NoPeerBindings => "no peer bindings configured",
            Self::TooManyPeerBindings => "too many peer bindings configured",
            Self::ZeroFingerprint => "zero certificate fingerprint",
            Self::DuplicateFingerprint => "duplicate certificate fingerprint",
            Self::InvalidPrincipalId => "invalid principal identifier",
            Self::DuplicatePrincipalId => "duplicate principal identifier",
            Self::InvalidLimit(name) => match *name {
                "max_message_bytes" => "invalid max_message_bytes limit",
                "max_timeout_ms" => "invalid max_timeout_ms limit",
                "max_probe_samples" => "invalid max_probe_samples limit",
                "max_sample_bytes" => "invalid max_sample_bytes limit",
                "max_interval_ms" => "invalid max_interval_ms limit",
                "max_probe_payload_bytes" => "invalid max_probe_payload_bytes limit",
                "max_connections" => "invalid max_connections limit",
                "max_active_work" => "invalid max_active_work limit",
                "max_active_work_per_principal" => "invalid max_active_work_per_principal limit",
                _ => "invalid limit",
            },
            Self::EmptyTlsMaterial => "empty TLS material",
            Self::OversizedTlsMaterial => "oversized TLS material",
            Self::InvalidDnsName => "invalid TLS DNS name",
        })
    }
}

impl std::error::Error for ConfigError {}

/// Server-side operational limits.
///
/// The defaults are the D01 production defaults. Values are validated once at
/// server construction; no limit may exceed its hard maximum.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RpcLimits {
    max_message_bytes: u32,
    max_timeout_ms: u32,
    max_probe_samples: u32,
    max_sample_bytes: u32,
    max_interval_ms: u32,
    max_probe_payload_bytes: u32,
    max_connections: u32,
    max_active_work: u32,
    max_active_work_per_principal: u32,
}

impl Default for RpcLimits {
    fn default() -> Self {
        Self {
            max_message_bytes: MAX_MESSAGE_BYTES as u32,
            max_timeout_ms: HARD_MAX_TIMEOUT_MS,
            max_probe_samples: MAX_PROBE_SAMPLES,
            max_sample_bytes: MAX_SAMPLE_BYTES,
            max_interval_ms: MAX_INTERVAL_MS,
            max_probe_payload_bytes: MAX_PROBE_PAYLOAD_BYTES as u32,
            max_connections: 16,
            max_active_work: 16,
            max_active_work_per_principal: 4,
        }
    }
}

impl RpcLimits {
    /// Sets the maximum application work budget in milliseconds.
    #[must_use]
    pub const fn with_max_timeout_ms(mut self, value: u32) -> Self {
        self.max_timeout_ms = value;
        self
    }

    /// Sets the maximum diagnostic sample count.
    #[must_use]
    pub const fn with_max_probe_samples(mut self, value: u32) -> Self {
        self.max_probe_samples = value;
        self
    }

    /// Sets the maximum diagnostic bytes per sample.
    #[must_use]
    pub const fn with_max_sample_bytes(mut self, value: u32) -> Self {
        self.max_sample_bytes = value;
        self
    }

    /// Sets the maximum diagnostic inter-sample interval in milliseconds.
    #[must_use]
    pub const fn with_max_interval_ms(mut self, value: u32) -> Self {
        self.max_interval_ms = value;
        self
    }

    /// Sets the maximum total diagnostic payload in bytes.
    #[must_use]
    pub const fn with_max_probe_payload_bytes(mut self, value: u32) -> Self {
        self.max_probe_payload_bytes = value;
        self
    }

    /// Sets the maximum counted TCP connections.
    #[must_use]
    pub const fn with_max_connections(mut self, value: u32) -> Self {
        self.max_connections = value;
        self
    }

    /// Sets the global maximum of active application work units.
    #[must_use]
    pub const fn with_max_active_work(mut self, value: u32) -> Self {
        self.max_active_work = value;
        self
    }

    /// Sets the per-principal maximum of active application work units.
    #[must_use]
    pub const fn with_max_active_work_per_principal(mut self, value: u32) -> Self {
        self.max_active_work_per_principal = value;
        self
    }

    /// Validates the limit set.
    ///
    /// # Errors
    ///
    /// Returns [`ConfigError::InvalidLimit`] when a value is zero where nonzero
    /// is required, exceeds its hard maximum, or when the per-principal limit is
    /// greater than the global limit.
    pub fn validate(&self) -> Result<(), ConfigError> {
        if self.max_message_bytes != MAX_MESSAGE_BYTES as u32 {
            return Err(ConfigError::InvalidLimit("max_message_bytes"));
        }
        if self.max_timeout_ms == 0 || self.max_timeout_ms > HARD_MAX_TIMEOUT_MS {
            return Err(ConfigError::InvalidLimit("max_timeout_ms"));
        }
        if self.max_probe_samples == 0 || self.max_probe_samples > MAX_PROBE_SAMPLES {
            return Err(ConfigError::InvalidLimit("max_probe_samples"));
        }
        if self.max_sample_bytes == 0 || self.max_sample_bytes > MAX_SAMPLE_BYTES {
            return Err(ConfigError::InvalidLimit("max_sample_bytes"));
        }
        if self.max_interval_ms > MAX_INTERVAL_MS {
            return Err(ConfigError::InvalidLimit("max_interval_ms"));
        }
        if self.max_probe_payload_bytes == 0
            || self.max_probe_payload_bytes > MAX_PROBE_PAYLOAD_BYTES as u32
        {
            return Err(ConfigError::InvalidLimit("max_probe_payload_bytes"));
        }
        if self.max_connections == 0 || self.max_connections > HARD_MAX_CONNECTIONS {
            return Err(ConfigError::InvalidLimit("max_connections"));
        }
        if self.max_active_work == 0 || self.max_active_work > HARD_MAX_ACTIVE_WORK {
            return Err(ConfigError::InvalidLimit("max_active_work"));
        }
        if self.max_active_work_per_principal == 0
            || self.max_active_work_per_principal > self.max_active_work
        {
            return Err(ConfigError::InvalidLimit("max_active_work_per_principal"));
        }
        Ok(())
    }

    /// Returns the maximum encoded message size in bytes.
    #[must_use]
    pub const fn max_message_bytes(&self) -> u32 {
        self.max_message_bytes
    }

    /// Returns the maximum application work budget in milliseconds.
    #[must_use]
    pub const fn max_timeout_ms(&self) -> u32 {
        self.max_timeout_ms
    }

    /// Returns the maximum diagnostic sample count.
    #[must_use]
    pub const fn max_probe_samples(&self) -> u32 {
        self.max_probe_samples
    }

    /// Returns the maximum diagnostic bytes per sample.
    #[must_use]
    pub const fn max_sample_bytes(&self) -> u32 {
        self.max_sample_bytes
    }

    /// Returns the maximum diagnostic inter-sample interval in milliseconds.
    #[must_use]
    pub const fn max_interval_ms(&self) -> u32 {
        self.max_interval_ms
    }

    /// Returns the maximum total diagnostic payload in bytes.
    #[must_use]
    pub const fn max_probe_payload_bytes(&self) -> u32 {
        self.max_probe_payload_bytes
    }

    /// Returns the maximum counted TCP connections.
    #[must_use]
    pub const fn max_connections(&self) -> u32 {
        self.max_connections
    }

    /// Returns the global maximum of active application work units.
    #[must_use]
    pub const fn max_active_work(&self) -> u32 {
        self.max_active_work
    }

    /// Returns the per-principal maximum of active application work units.
    #[must_use]
    pub const fn max_active_work_per_principal(&self) -> u32 {
        self.max_active_work_per_principal
    }

    /// Builds the advertised wire/domain limits.
    #[must_use]
    pub(crate) fn transport_limits(&self) -> TransportLimits {
        TransportLimits::new(
            self.max_message_bytes,
            self.max_timeout_ms,
            self.max_probe_samples,
            self.max_sample_bytes,
            self.max_interval_ms,
            self.max_probe_payload_bytes,
        )
    }
}

struct AuthEntry {
    fingerprint: [u8; 32],
    principal_id: String,
    role: ServiceRole,
    permits: Arc<Semaphore>,
}

/// A verified caller principal plus its per-principal admission handle.
#[derive(Clone)]
pub(crate) struct AuthenticatedPeer {
    principal: Principal,
    fingerprint: [u8; 32],
    permits: Arc<Semaphore>,
}

impl AuthenticatedPeer {
    pub(crate) fn principal(&self) -> &Principal {
        &self.principal
    }

    /// The exact SHA-256 leaf fingerprint that authenticated this peer.
    pub(crate) const fn fingerprint(&self) -> &[u8; 32] {
        &self.fingerprint
    }
}

/// An admitted publication-authority application call and everything it owns.
///
/// The verified [`AuthenticatedPeer`] is retained so the D05-A issuer can
/// consume the exact authenticated leaf fingerprint; the principal is never
/// reconstructed from a request field or certificate subject. The context owns
/// the per-call cancellation token, monotonic deadline and the global and
/// per-principal work permits, which are released only when the context is
/// dropped after the application call actually exits.
#[allow(dead_code)]
pub(crate) struct ApplicationContext {
    peer: AuthenticatedPeer,
    request_id: RequestId,
    method: ApplicationMethod,
    negotiated: Negotiated,
    deadline: Instant,
    cancel: CancellationToken,
    _permits: WorkPermits,
}

#[allow(dead_code)]
impl ApplicationContext {
    /// Returns the verified peer for the sealed D05-A issuer.
    pub(crate) fn peer(&self) -> &AuthenticatedPeer {
        &self.peer
    }

    /// Returns the validated correlation identifier.
    pub(crate) const fn request_id(&self) -> RequestId {
        self.request_id
    }

    /// Returns the invoked application method.
    pub(crate) const fn method(&self) -> ApplicationMethod {
        self.method
    }

    /// Returns the method capability the caller was required to present.
    pub(crate) const fn capability(&self) -> u32 {
        self.method.required_capability()
    }

    /// Returns the negotiated version and enabled capabilities.
    pub(crate) fn negotiated(&self) -> &Negotiated {
        &self.negotiated
    }

    /// Returns the monotonic application deadline.
    pub(crate) const fn deadline(&self) -> Instant {
        self.deadline
    }

    /// Returns true when the per-call cancellation token is cancelled.
    pub(crate) fn is_cancelled(&self) -> bool {
        self.cancel.is_cancelled()
    }

    /// Returns a clone of the per-call cancellation token.
    pub(crate) fn cancellation_token(&self) -> CancellationToken {
        self.cancel.clone()
    }

    /// Checks that the call may still make progress.
    ///
    /// The deadline is checked before cancellation, exactly as the D01 context
    /// does, so an expired call is never reported as an ordinary cancellation.
    pub(crate) fn check_live(&self) -> Result<(), ServiceError> {
        if Instant::now() >= self.deadline {
            return Err(ServiceError::new(
                ErrorCode::DeadlineExceeded,
                Some(self.request_id),
            ));
        }
        if self.cancel.is_cancelled() {
            return Err(ServiceError::new(
                ErrorCode::Cancelled,
                Some(self.request_id),
            ));
        }
        Ok(())
    }
}

/// An admitted Search Node lifecycle observation call and everything it owns.
///
/// It mirrors [`ApplicationContext`] for the separate lifecycle endpoint: the
/// verified peer is retained for authorization provenance and the per-call
/// cancellation token and global/per-principal work permits are released only
/// when the context is dropped after the observation exits.
#[allow(dead_code)]
pub(crate) struct LifecycleContext {
    peer: AuthenticatedPeer,
    request_id: RequestId,
    method: LifecycleMethod,
    negotiated: Negotiated,
    deadline: Instant,
    cancel: CancellationToken,
    _permits: WorkPermits,
}

#[allow(dead_code)]
impl LifecycleContext {
    /// Returns the verified peer that invoked this call.
    pub(crate) fn peer(&self) -> &AuthenticatedPeer {
        &self.peer
    }

    /// Returns the validated correlation identifier.
    pub(crate) const fn request_id(&self) -> RequestId {
        self.request_id
    }

    /// Returns the invoked lifecycle method.
    pub(crate) const fn method(&self) -> LifecycleMethod {
        self.method
    }

    /// Returns the method capability the caller was required to present.
    pub(crate) const fn capability(&self) -> u32 {
        self.method.required_capability()
    }

    /// Returns the negotiated version and enabled capabilities.
    pub(crate) fn negotiated(&self) -> &Negotiated {
        &self.negotiated
    }

    /// Returns the monotonic application deadline.
    pub(crate) const fn deadline(&self) -> Instant {
        self.deadline
    }

    /// Returns true when the per-call cancellation token is cancelled.
    pub(crate) fn is_cancelled(&self) -> bool {
        self.cancel.is_cancelled()
    }

    /// Returns a clone of the per-call cancellation token.
    pub(crate) fn cancellation_token(&self) -> CancellationToken {
        self.cancel.clone()
    }

    /// Checks that the call may still make progress.
    ///
    /// The deadline is checked before cancellation so an expired call is never
    /// reported as an ordinary cancellation.
    pub(crate) fn check_live(&self) -> Result<(), ServiceError> {
        if Instant::now() >= self.deadline {
            return Err(ServiceError::new(
                ErrorCode::DeadlineExceeded,
                Some(self.request_id),
            ));
        }
        if self.cancel.is_cancelled() {
            return Err(ServiceError::new(
                ErrorCode::Cancelled,
                Some(self.request_id),
            ));
        }
        Ok(())
    }
}

/// Immutable static identity configuration.
pub(crate) struct AuthRegistry {
    entries: Vec<AuthEntry>,
}

impl AuthRegistry {
    /// Builds the registry from validated operator configuration.
    ///
    /// # Errors
    ///
    /// Returns [`ConfigError`] when the binding count, fingerprints or principal
    /// identifiers violate the configuration contract.
    pub(crate) fn new(bindings: &[PeerBinding], per_principal: u32) -> Result<Self, ConfigError> {
        if bindings.is_empty() {
            return Err(ConfigError::NoPeerBindings);
        }
        if bindings.len() > MAX_PEER_BINDINGS {
            return Err(ConfigError::TooManyPeerBindings);
        }
        let mut entries: Vec<AuthEntry> = Vec::with_capacity(bindings.len());
        for binding in bindings {
            if binding.fingerprint == [0u8; 32] {
                return Err(ConfigError::ZeroFingerprint);
            }
            if entries
                .iter()
                .any(|entry| entry.fingerprint == binding.fingerprint)
            {
                return Err(ConfigError::DuplicateFingerprint);
            }
            if entries
                .iter()
                .any(|entry| entry.principal_id == binding.principal_id)
            {
                return Err(ConfigError::DuplicatePrincipalId);
            }
            entries.push(AuthEntry {
                fingerprint: binding.fingerprint,
                principal_id: binding.principal_id.clone(),
                role: binding.role,
                permits: Arc::new(Semaphore::new(per_principal as usize)),
            });
        }
        Ok(Self { entries })
    }

    /// Resolves a presented leaf certificate to an enrolled principal.
    ///
    /// Matching is exact SHA-256 equality over the DER leaf certificate. A chain
    /// issuer fingerprint, a certificate subject and any request metadata are
    /// never consulted.
    pub(crate) fn authenticate_leaf(&self, leaf_der: &[u8]) -> Option<AuthenticatedPeer> {
        if leaf_der.is_empty() || leaf_der.len() > MAX_LEAF_DER_BYTES {
            return None;
        }
        let digest = Sha256::digest(leaf_der);
        let fingerprint = digest.as_slice();
        self.entries
            .iter()
            .find(|entry| entry.fingerprint.as_slice() == fingerprint)
            .map(|entry| AuthenticatedPeer {
                principal: Principal::new(entry.principal_id.clone(), entry.role),
                fingerprint: entry.fingerprint,
                permits: Arc::clone(&entry.permits),
            })
    }
}

/// Returns whether the publication-authority role policy allows `role` to
/// invoke one application method.
///
/// The publication-authority application surface is exclusively for the
/// authenticated Search Node that owns the writer incarnation. No coordination,
/// aggregator or publication-authority principal may invoke it, and the D01
/// node-control role table below is unaffected.
#[must_use]
pub(crate) fn application_role_allows(role: ServiceRole, method: ApplicationMethod) -> bool {
    match method {
        ApplicationMethod::PublishGeneration | ApplicationMethod::ReconcilePublication => {
            matches!(role, ServiceRole::SearchNode)
        }
    }
}

/// Returns whether the lifecycle observation role policy allows `role` to
/// invoke one lifecycle method.
///
/// Only the authenticated Coordinator control-plane role may observe a Search
/// Node slot. SearchNode, Authority, Aggregator and IndexingCoordinator roles
/// are refused before body dispatch; the D01 and Authority role tables are
/// unchanged.
#[must_use]
pub(crate) fn lifecycle_role_allows(role: ServiceRole, method: LifecycleMethod) -> bool {
    match method {
        LifecycleMethod::ObserveSlot => matches!(role, ServiceRole::Coordinator),
    }
}

/// Returns whether the D01 method-role policy allows `role` to invoke `method`.
///
/// D01 registers only the internal node-control endpoint, which is designated as
/// a Search Node *transport* endpoint. Coordination roles may negotiate and run
/// transport diagnostics; data-plane and publication roles may not.
#[must_use]
pub(crate) fn role_allows(role: ServiceRole, method: Method) -> bool {
    // Fail closed by construction: both matches are exhaustive with no wildcard,
    // so adding a role or a method is a compile error at this authorization
    // boundary rather than a silently inherited permission.
    match method {
        Method::Negotiate => match role {
            ServiceRole::Coordinator
            | ServiceRole::QueryAggregator
            | ServiceRole::IndexingCoordinator => true,
            ServiceRole::SearchNode | ServiceRole::PublicationAuthority => false,
        },
        Method::ProbeTransport => match role {
            ServiceRole::Coordinator
            | ServiceRole::QueryAggregator
            | ServiceRole::IndexingCoordinator => true,
            ServiceRole::SearchNode | ServiceRole::PublicationAuthority => false,
        },
    }
}

/// The D01 transport role designation reported by negotiation.
pub(crate) const ENDPOINT_ROLE: ServiceRole = ServiceRole::SearchNode;

/// A held pair of global and per-principal admission permits.
///
/// Both permits are released when the owning [`RequestContext`] is dropped, on
/// every path: unary completion, error, deadline, cancellation and shutdown.
pub(crate) struct WorkPermits {
    _global: OwnedSemaphorePermit,
    _principal: OwnedSemaphorePermit,
    stats: Arc<ServiceStats>,
}

impl WorkPermits {
    /// Acquires one global and one per-principal permit without waiting.
    ///
    /// A failed per-principal acquisition immediately releases the global
    /// permit it held, so no reservation leaks.
    pub(crate) fn try_acquire(
        global: &Arc<Semaphore>,
        principal: &Arc<Semaphore>,
        stats: Arc<ServiceStats>,
    ) -> Option<Self> {
        let global = Arc::clone(global).try_acquire_owned().ok()?;
        let per_principal = Arc::clone(principal).try_acquire_owned().ok()?;
        stats.work_acquired();
        Some(Self {
            _global: global,
            _principal: per_principal,
            stats,
        })
    }
}

impl Drop for WorkPermits {
    fn drop(&mut self) {
        self.stats.work_released();
    }
}

/// A reason a `grpc-timeout` metadata value could not be used.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum GrpcTimeoutError {
    /// The value is not `1..=8` ASCII digits followed by exactly one unit letter.
    Malformed,
    /// The value parses but denotes a zero duration.
    Zero,
}

/// Parses a `grpc-timeout` value into a duration.
///
/// # Errors
///
/// Returns [`GrpcTimeoutError::Malformed`] for any syntactic violation and
/// [`GrpcTimeoutError::Zero`] for a syntactically valid zero duration.
pub(crate) fn parse_grpc_timeout(raw: &str) -> Result<Duration, GrpcTimeoutError> {
    if raw.is_empty() || !raw.is_ascii() || raw.len() > 9 {
        return Err(GrpcTimeoutError::Malformed);
    }
    let (digits, unit) = raw.split_at(raw.len() - 1);
    if digits.is_empty() || digits.len() > 8 {
        return Err(GrpcTimeoutError::Malformed);
    }
    if !digits.bytes().all(|byte| byte.is_ascii_digit()) {
        return Err(GrpcTimeoutError::Malformed);
    }
    let value: u64 = digits.parse().map_err(|_| GrpcTimeoutError::Malformed)?;
    let duration = match unit {
        "H" => Duration::from_secs(
            value
                .checked_mul(3_600)
                .ok_or(GrpcTimeoutError::Malformed)?,
        ),
        "M" => Duration::from_secs(value.checked_mul(60).ok_or(GrpcTimeoutError::Malformed)?),
        "S" => Duration::from_secs(value),
        "m" => Duration::from_millis(value),
        "u" => Duration::from_micros(value),
        "n" => Duration::from_nanos(value),
        _ => return Err(GrpcTimeoutError::Malformed),
    };
    if duration.is_zero() {
        return Err(GrpcTimeoutError::Zero);
    }
    Ok(duration)
}

/// Computes the monotonic application deadline for one call.
///
/// The effective budget is the minimum of the validated body budget and a
/// presented `grpc-timeout`. Invalid header syntax is a typed invalid request; a
/// zero header duration is a typed deadline failure, never an unlimited call.
pub(crate) fn deadline_from(
    now: Instant,
    request_id: super::types::RequestId,
    body_timeout_ms: u32,
    grpc_timeout: Option<&str>,
) -> Result<Instant, ServiceError> {
    let body = Duration::from_millis(u64::from(body_timeout_ms));
    let effective = match grpc_timeout {
        None => body,
        Some(raw) => match parse_grpc_timeout(raw) {
            Ok(header) => header.min(body),
            Err(GrpcTimeoutError::Malformed) => {
                return Err(ServiceError::new(
                    ErrorCode::InvalidRequest,
                    Some(request_id),
                ));
            }
            Err(GrpcTimeoutError::Zero) => {
                return Err(ServiceError::new(
                    ErrorCode::DeadlineExceeded,
                    Some(request_id),
                ));
            }
        },
    };
    if effective.is_zero() {
        return Err(ServiceError::new(
            ErrorCode::DeadlineExceeded,
            Some(request_id),
        ));
    }
    now.checked_add(effective)
        .ok_or_else(|| ServiceError::new(ErrorCode::Internal, Some(request_id)))
}

/// Validates a diagnostic shape against the configured limits.
///
/// # Errors
///
/// Returns [`ErrorCode::InvalidRequest`] for an out-of-range field and
/// [`ErrorCode::ResourceExhausted`] when valid fields exceed the configured total
/// payload budget.
pub(crate) fn validate_probe_spec(
    input: &ProbeInput,
    limits: &RpcLimits,
    request_id: super::types::RequestId,
) -> Result<ProbeSpec, ServiceError> {
    if input.sample_count == 0 || input.sample_count > limits.max_probe_samples {
        return Err(ServiceError::new(
            ErrorCode::InvalidRequest,
            Some(request_id),
        ));
    }
    if input.sample_bytes == 0 || input.sample_bytes > limits.max_sample_bytes {
        return Err(ServiceError::new(
            ErrorCode::InvalidRequest,
            Some(request_id),
        ));
    }
    if input.interval_ms > limits.max_interval_ms {
        return Err(ServiceError::new(
            ErrorCode::InvalidRequest,
            Some(request_id),
        ));
    }
    let total_payload = u64::from(input.sample_count)
        .checked_mul(u64::from(input.sample_bytes))
        .ok_or_else(|| ServiceError::new(ErrorCode::Internal, Some(request_id)))?;
    if total_payload > u64::from(limits.max_probe_payload_bytes) {
        return Err(ServiceError::new(
            ErrorCode::ResourceExhausted,
            Some(request_id),
        ));
    }
    Ok(ProbeSpec::new(
        input.sample_count,
        input.sample_bytes,
        input.interval_ms,
        total_payload,
    ))
}

/// Admission: the only path that can create a [`RequestContext`].
pub(crate) struct Admission {
    limits: RpcLimits,
    registry: Arc<AuthRegistry>,
    global: Arc<Semaphore>,
    shutdown: CancellationToken,
    stats: Arc<ServiceStats>,
}

impl Admission {
    pub(crate) fn new(
        limits: RpcLimits,
        registry: Arc<AuthRegistry>,
        shutdown: CancellationToken,
        stats: Arc<ServiceStats>,
    ) -> Self {
        Self {
            limits,
            global: Arc::new(Semaphore::new(limits.max_active_work as usize)),
            registry: Arc::clone(&registry),
            shutdown,
            stats,
        }
    }

    pub(crate) fn limits(&self) -> &RpcLimits {
        &self.limits
    }

    /// Returns the number of currently held global work permits.
    pub(crate) fn active_work(&self) -> u64 {
        self.stats.snapshot().active_work()
    }

    #[cfg(test)]
    pub(crate) fn registry(&self) -> &AuthRegistry {
        &self.registry
    }

    pub(crate) fn shutdown_token(&self) -> &CancellationToken {
        &self.shutdown
    }

    /// Returns a clonable handle to the shared bounded service statistics.
    pub(crate) fn shared_stats(&self) -> Arc<ServiceStats> {
        Arc::clone(&self.stats)
    }

    /// Resolves a presented leaf certificate, or reports an authentication failure.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorCode::Unauthenticated`] when no enrolled binding matches.
    pub(crate) fn authenticate(
        &self,
        leaf_der: Option<&[u8]>,
    ) -> Result<AuthenticatedPeer, ServiceError> {
        leaf_der
            .and_then(|der| self.registry.authenticate_leaf(der))
            .ok_or_else(|| ServiceError::early(ErrorCode::Unauthenticated))
    }

    /// Applies the method-role policy for an authenticated identity.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorCode::Forbidden`] when the role may not invoke the method.
    pub(crate) fn authorize(
        &self,
        peer: &AuthenticatedPeer,
        method: Method,
    ) -> Result<(), ServiceError> {
        if role_allows(peer.principal().role(), method) {
            Ok(())
        } else {
            Err(ServiceError::early(ErrorCode::Forbidden))
        }
    }

    /// Applies the publication-authority application role policy.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorCode::Forbidden`] when the authenticated role is not a
    /// Search Node.
    pub(crate) fn authorize_application(
        &self,
        peer: &AuthenticatedPeer,
        method: ApplicationMethod,
    ) -> Result<(), ServiceError> {
        if application_role_allows(peer.principal().role(), method) {
            Ok(())
        } else {
            Err(ServiceError::early(ErrorCode::Forbidden))
        }
    }

    /// Applies the lifecycle observation role policy.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorCode::Forbidden`] when the authenticated role is not the
    /// Coordinator control-plane role.
    pub(crate) fn authorize_lifecycle(
        &self,
        peer: &AuthenticatedPeer,
        method: LifecycleMethod,
    ) -> Result<(), ServiceError> {
        if lifecycle_role_allows(peer.principal().role(), method) {
            Ok(())
        } else {
            Err(ServiceError::early(ErrorCode::Forbidden))
        }
    }

    /// Admits one Search Node lifecycle observation call.
    ///
    /// The order matches the D01 envelope path: lifecycle negotiation for the
    /// exact method, effective deadline, shutdown and nonblocking permits. No
    /// permit is consumed and no observation is dispatched on failure.
    ///
    /// # Errors
    ///
    /// Returns a typed error for version/capability, deadline, shutdown or
    /// overload rejection.
    pub(crate) fn admit_lifecycle(
        &self,
        peer: AuthenticatedPeer,
        method: LifecycleMethod,
        header: &ValidatedHeader,
        grpc_timeout: Option<&str>,
    ) -> Result<LifecycleContext, ServiceError> {
        let request_id = header.request_id;
        let negotiated = negotiation::negotiate_lifecycle(header, method)?;
        let deadline = deadline_from(Instant::now(), request_id, header.timeout_ms, grpc_timeout)?;

        if Instant::now() >= deadline {
            return Err(ServiceError::new(
                ErrorCode::DeadlineExceeded,
                Some(request_id),
            ));
        }
        if self.shutdown.is_cancelled() {
            return Err(ServiceError::new(ErrorCode::Unavailable, Some(request_id)));
        }

        let permits =
            WorkPermits::try_acquire(&self.global, &peer.permits, Arc::clone(&self.stats))
                .ok_or_else(|| ServiceError::new(ErrorCode::ResourceExhausted, Some(request_id)))?;

        Ok(LifecycleContext {
            peer,
            request_id,
            method,
            negotiated,
            deadline,
            cancel: self.shutdown.child_token(),
            _permits: permits,
        })
    }

    /// Admits one publication-authority application call.
    ///
    /// The order matches the D01 envelope path: header negotiation for the
    /// exact application method, effective deadline, shutdown and nonblocking
    /// permits. The verified peer is returned with the context so the D05-A
    /// issuer receives the authenticated fingerprint rather than a
    /// request-supplied identity.
    ///
    /// # Errors
    ///
    /// Returns a typed error for version/capability, deadline, shutdown or
    /// overload rejection. No permit is consumed and no work is dispatched on
    /// failure.
    pub(crate) fn admit_application(
        &self,
        peer: AuthenticatedPeer,
        method: ApplicationMethod,
        header: &ValidatedHeader,
        grpc_timeout: Option<&str>,
    ) -> Result<ApplicationContext, ServiceError> {
        let request_id = header.request_id;
        let negotiated = negotiation::negotiate_application(header, method)?;
        let deadline = deadline_from(Instant::now(), request_id, header.timeout_ms, grpc_timeout)?;

        if Instant::now() >= deadline {
            return Err(ServiceError::new(
                ErrorCode::DeadlineExceeded,
                Some(request_id),
            ));
        }
        if self.shutdown.is_cancelled() {
            return Err(ServiceError::new(ErrorCode::Unavailable, Some(request_id)));
        }

        let permits =
            WorkPermits::try_acquire(&self.global, &peer.permits, Arc::clone(&self.stats))
                .ok_or_else(|| ServiceError::new(ErrorCode::ResourceExhausted, Some(request_id)))?;

        Ok(ApplicationContext {
            peer,
            request_id,
            method,
            negotiated,
            deadline,
            cancel: self.shutdown.child_token(),
            _permits: permits,
        })
    }

    /// Admits a `Negotiate` call.
    ///
    /// # Errors
    ///
    /// Returns a typed error for negotiation, deadline, shutdown or overload
    /// rejection. No permit is consumed and no work is dispatched on failure.
    pub(crate) fn admit_negotiate(
        &self,
        peer: AuthenticatedPeer,
        header: &ValidatedHeader,
        grpc_timeout: Option<&str>,
    ) -> Result<RequestContext, ServiceError> {
        self.admit(peer, Method::Negotiate, header, grpc_timeout)
    }

    /// Admits a `ProbeTransport` call and validates its shape.
    ///
    /// # Errors
    ///
    /// Returns a typed error for negotiation, deadline, shape, shutdown or
    /// overload rejection.
    pub(crate) fn admit_probe(
        &self,
        peer: AuthenticatedPeer,
        header: &ValidatedHeader,
        probe: &ProbeInput,
        grpc_timeout: Option<&str>,
    ) -> Result<(RequestContext, ProbeSpec), ServiceError> {
        let spec = validate_probe_spec(probe, &self.limits, header.request_id)?;
        let context = self.admit(peer, Method::ProbeTransport, header, grpc_timeout)?;
        Ok((context, spec))
    }

    fn admit(
        &self,
        peer: AuthenticatedPeer,
        method: Method,
        header: &ValidatedHeader,
        grpc_timeout: Option<&str>,
    ) -> Result<RequestContext, ServiceError> {
        let request_id = header.request_id;
        let negotiated = negotiation::negotiate(header, method)?;
        let deadline = deadline_from(Instant::now(), request_id, header.timeout_ms, grpc_timeout)?;

        if Instant::now() >= deadline {
            return Err(ServiceError::new(
                ErrorCode::DeadlineExceeded,
                Some(request_id),
            ));
        }
        if self.shutdown.is_cancelled() {
            return Err(ServiceError::new(ErrorCode::Unavailable, Some(request_id)));
        }

        let permits =
            WorkPermits::try_acquire(&self.global, &peer.permits, Arc::clone(&self.stats))
                .ok_or_else(|| ServiceError::new(ErrorCode::ResourceExhausted, Some(request_id)))?;

        Ok(RequestContext::new(
            Principal::new(
                peer.principal().principal_id().to_owned(),
                peer.principal().role(),
            ),
            request_id,
            method,
            negotiated,
            deadline,
            self.shutdown.child_token(),
            permits,
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::service::types::{CAP_TRANSPORT_PROBE_V1, PROTOCOL_V1, RequestId};

    fn binding(byte: u8, id: &str, role: ServiceRole) -> PeerBinding {
        PeerBinding::new([byte; 32], id, role).expect("valid binding")
    }

    fn header_with(timeout_ms: u32) -> ValidatedHeader {
        ValidatedHeader {
            request_id: RequestId::new(&[1u8; 16]).expect("valid id"),
            supported_versions: vec![PROTOCOL_V1],
            required_capabilities: Vec::new(),
            optional_capabilities: Vec::new(),
            timeout_ms,
        }
    }

    #[test]
    fn u03_binding_validation_bounds_and_uniqueness() {
        assert!(PeerBinding::new([1u8; 32], "a", ServiceRole::Coordinator).is_ok());
        assert_eq!(
            PeerBinding::new([0u8; 32], "a", ServiceRole::Coordinator).err(),
            Some(ConfigError::ZeroFingerprint)
        );
        assert_eq!(
            PeerBinding::new([1u8; 32], "", ServiceRole::Coordinator).err(),
            Some(ConfigError::InvalidPrincipalId)
        );
        assert_eq!(
            PeerBinding::new([1u8; 32], "a".repeat(65), ServiceRole::Coordinator).err(),
            Some(ConfigError::InvalidPrincipalId)
        );
        for bad in ["é", "a b", "a/b", "a:b", "a\n"] {
            assert_eq!(
                PeerBinding::new([1u8; 32], bad, ServiceRole::Coordinator).err(),
                Some(ConfigError::InvalidPrincipalId),
                "{bad:?}"
            );
        }
        // 64 characters is the accepted maximum.
        assert!(PeerBinding::new([1u8; 32], "a".repeat(64), ServiceRole::Coordinator).is_ok());

        let one = vec![binding(1, "coordinator", ServiceRole::Coordinator)];
        assert!(AuthRegistry::new(&one, 1).is_ok());

        let mut sixty_four = Vec::new();
        for index in 0..64u8 {
            sixty_four.push(binding(
                index + 1,
                &format!("principal-{index}"),
                ServiceRole::Coordinator,
            ));
        }
        assert!(AuthRegistry::new(&sixty_four, 1).is_ok());

        let mut sixty_five = sixty_four.clone();
        sixty_five.push(binding(200, "principal-64", ServiceRole::Coordinator));
        assert_eq!(
            AuthRegistry::new(&sixty_five, 1).err(),
            Some(ConfigError::TooManyPeerBindings)
        );
        assert_eq!(
            AuthRegistry::new(&[], 1).err(),
            Some(ConfigError::NoPeerBindings)
        );

        let duplicate_fingerprint = vec![
            binding(7, "first", ServiceRole::Coordinator),
            binding(7, "second", ServiceRole::SearchNode),
        ];
        assert_eq!(
            AuthRegistry::new(&duplicate_fingerprint, 1).err(),
            Some(ConfigError::DuplicateFingerprint)
        );

        let duplicate_id = vec![
            binding(8, "same", ServiceRole::Coordinator),
            binding(9, "same", ServiceRole::Coordinator),
        ];
        assert_eq!(
            AuthRegistry::new(&duplicate_id, 1).err(),
            Some(ConfigError::DuplicatePrincipalId)
        );
    }

    #[test]
    fn u04_leaf_authentication_is_exact_sha256_of_der() {
        // Published SHA-256 test vector: sha256("abc").
        let der = b"abc";
        let expected: [u8; 32] = [
            0xba, 0x78, 0x16, 0xbf, 0x8f, 0x01, 0xcf, 0xea, 0x41, 0x41, 0x40, 0xde, 0x5d, 0xae,
            0x22, 0x23, 0xb0, 0x03, 0x61, 0xa3, 0x96, 0x17, 0x7a, 0x9c, 0xb4, 0x10, 0xff, 0x61,
            0xf2, 0x00, 0x15, 0xad,
        ];
        assert_eq!(Sha256::digest(der).as_slice(), expected.as_slice());

        let registry = AuthRegistry::new(
            &[PeerBinding::new(expected, "alpha", ServiceRole::Coordinator).unwrap()],
            2,
        )
        .expect("registry");
        let peer = registry.authenticate_leaf(der).expect("enrolled leaf");
        assert_eq!(peer.principal().principal_id(), "alpha");
        assert_eq!(peer.principal().role(), ServiceRole::Coordinator);

        assert!(registry.authenticate_leaf(b"abd").is_none());
        assert!(registry.authenticate_leaf(b"").is_none());
        assert!(
            registry
                .authenticate_leaf(&vec![0u8; MAX_LEAF_DER_BYTES + 1])
                .is_none()
        );
    }

    #[test]
    fn u05_role_table_for_both_methods() {
        let allowed = [
            ServiceRole::Coordinator,
            ServiceRole::QueryAggregator,
            ServiceRole::IndexingCoordinator,
        ];
        let denied = [ServiceRole::SearchNode, ServiceRole::PublicationAuthority];
        for role in allowed {
            assert!(role_allows(role, Method::Negotiate), "{role:?}");
            assert!(role_allows(role, Method::ProbeTransport), "{role:?}");
        }
        for role in denied {
            assert!(!role_allows(role, Method::Negotiate), "{role:?}");
            assert!(!role_allows(role, Method::ProbeTransport), "{role:?}");
        }
        assert_eq!(ENDPOINT_ROLE, ServiceRole::SearchNode);
    }

    #[test]
    fn u05_authorize_rejects_wrong_role_before_dispatch() {
        let registry = Arc::new(
            AuthRegistry::new(&[binding(3, "search-node", ServiceRole::SearchNode)], 1)
                .expect("registry"),
        );
        let admission = Admission::new(
            RpcLimits::default(),
            registry,
            CancellationToken::new(),
            Arc::new(ServiceStats::new()),
        );
        assert_eq!(
            admission
                .authenticate(Some(&[0u8; 4]))
                .err()
                .map(|e| e.code()),
            Some(ErrorCode::Unauthenticated)
        );

        // Wrong role still authenticates, then is forbidden for both methods.
        let registry = Arc::new(
            AuthRegistry::new(
                &[
                    PeerBinding::new(sha_of(b"leaf"), "search-node", ServiceRole::SearchNode)
                        .expect("binding"),
                ],
                1,
            )
            .expect("registry"),
        );
        let admission = Admission::new(
            RpcLimits::default(),
            registry,
            CancellationToken::new(),
            Arc::new(ServiceStats::new()),
        );
        let peer = admission
            .authenticate(Some(b"leaf"))
            .expect("authenticated");
        assert_eq!(
            admission
                .authorize(&peer, Method::Negotiate)
                .err()
                .map(|e| e.code()),
            Some(ErrorCode::Forbidden)
        );
        let peer = admission
            .authenticate(Some(b"leaf"))
            .expect("authenticated");
        assert_eq!(
            admission
                .authorize(&peer, Method::ProbeTransport)
                .err()
                .map(|e| e.code()),
            Some(ErrorCode::Forbidden)
        );
    }

    fn sha_of(data: &[u8]) -> [u8; 32] {
        let digest = Sha256::digest(data);
        let mut out = [0u8; 32];
        out.copy_from_slice(digest.as_slice());
        out
    }

    #[test]
    fn u06_limit_validation_bounds() {
        assert!(RpcLimits::default().validate().is_ok());

        let bad = [
            RpcLimits::default().with_max_timeout_ms(0),
            RpcLimits::default().with_max_timeout_ms(HARD_MAX_TIMEOUT_MS + 1),
            RpcLimits::default().with_max_probe_samples(0),
            RpcLimits::default().with_max_probe_samples(129),
            RpcLimits::default().with_max_sample_bytes(0),
            RpcLimits::default().with_max_sample_bytes(8_193),
            RpcLimits::default().with_max_interval_ms(1_001),
            RpcLimits::default().with_max_probe_payload_bytes(0),
            RpcLimits::default().with_max_probe_payload_bytes(1_048_577),
            RpcLimits::default().with_max_connections(0),
            RpcLimits::default().with_max_connections(65),
            RpcLimits::default().with_max_active_work(0),
            RpcLimits::default().with_max_active_work(65),
            RpcLimits::default().with_max_active_work_per_principal(0),
            RpcLimits::default()
                .with_max_active_work(2)
                .with_max_active_work_per_principal(3),
        ];
        for limits in bad {
            assert!(limits.validate().is_err(), "{limits:?}");
        }
        // Accepted boundaries.
        assert!(
            RpcLimits::default()
                .with_max_timeout_ms(1)
                .with_max_probe_samples(1)
                .with_max_sample_bytes(1)
                .with_max_interval_ms(0)
                .with_max_probe_payload_bytes(1)
                .with_max_connections(1)
                .with_max_active_work(1)
                .with_max_active_work_per_principal(1)
                .validate()
                .is_ok()
        );
        assert!(
            RpcLimits::default()
                .with_max_connections(HARD_MAX_CONNECTIONS)
                .with_max_active_work(HARD_MAX_ACTIVE_WORK)
                .with_max_active_work_per_principal(HARD_MAX_ACTIVE_WORK)
                .validate()
                .is_ok()
        );
        assert_eq!(
            RpcLimits::default().transport_limits().max_message_bytes(),
            16_384
        );
    }

    #[test]
    fn u14_timeout_parsing_all_units_and_rejections() {
        let cases = [
            ("1H", Some(Duration::from_secs(3_600))),
            ("1M", Some(Duration::from_secs(60))),
            ("1S", Some(Duration::from_secs(1))),
            ("1m", Some(Duration::from_millis(1))),
            ("1u", Some(Duration::from_micros(1))),
            ("1n", Some(Duration::from_nanos(1))),
            ("12345678S", Some(Duration::from_secs(12_345_678))),
            ("8m", Some(Duration::from_millis(8))),
        ];
        for (raw, expected) in cases {
            assert_eq!(parse_grpc_timeout(raw).ok(), expected, "{raw}");
        }
        for raw in [
            "",
            "S",
            "1",
            "1s",
            "1X",
            "-1S",
            " 1S",
            "1S ",
            "123456789S",
            "١S",
            "1SS",
        ] {
            assert_eq!(
                parse_grpc_timeout(raw).err(),
                Some(GrpcTimeoutError::Malformed),
                "{raw:?}"
            );
        }
        for raw in ["0n", "0u", "0m", "0S", "0M", "0H", "0000n"] {
            assert_eq!(
                parse_grpc_timeout(raw).err(),
                Some(GrpcTimeoutError::Zero),
                "{raw}"
            );
        }
    }

    #[test]
    fn u14_deadline_takes_the_minimum_of_body_and_header() {
        let now = Instant::now();
        let id = RequestId::new(&[2u8; 16]).expect("id");

        let body_shorter = deadline_from(now, id, 100, Some("20m")).expect("deadline");
        assert_eq!(body_shorter - now, Duration::from_millis(20));

        let header_shorter = deadline_from(now, id, 20, Some("100m")).expect("deadline");
        assert_eq!(header_shorter - now, Duration::from_millis(20));

        let no_header = deadline_from(now, id, 250, None).expect("deadline");
        assert_eq!(no_header - now, Duration::from_millis(250));

        assert_eq!(
            deadline_from(now, id, 100, Some("broken"))
                .err()
                .map(|e| e.code()),
            Some(ErrorCode::InvalidRequest)
        );
        assert_eq!(
            deadline_from(now, id, 100, Some("0S"))
                .err()
                .map(|e| e.code()),
            Some(ErrorCode::DeadlineExceeded)
        );
    }

    #[tokio::test(start_paused = true)]
    async fn u14_exact_deadline_boundary_rejects_at_equality() {
        let id = RequestId::new(&[3u8; 16]).expect("id");
        let now = Instant::now();
        let deadline = deadline_from(now, id, 100, None).expect("deadline");
        tokio::time::advance(Duration::from_millis(99)).await;
        assert!(Instant::now() < deadline);
        tokio::time::advance(Duration::from_millis(1)).await;
        assert!(
            Instant::now() >= deadline,
            "at-equality must count as expired"
        );
    }

    #[test]
    fn u12_probe_shape_bounds_and_product_budget() {
        let id = RequestId::new(&[4u8; 16]).expect("id");
        let limits = RpcLimits::default();

        let ok = validate_probe_spec(
            &ProbeInput {
                sample_count: 1,
                sample_bytes: 1,
                interval_ms: 0,
            },
            &limits,
            id,
        )
        .expect("min shape");
        assert_eq!(ok.total_payload(), 1);

        let ok = validate_probe_spec(
            &ProbeInput {
                sample_count: 128,
                sample_bytes: 8_192,
                interval_ms: 1_000,
            },
            &limits,
            id,
        )
        .expect("max shape");
        assert_eq!(ok.total_payload(), 1_048_576);

        for (count, bytes, interval, expected) in [
            (0, 1, 0, ErrorCode::InvalidRequest),
            (129, 1, 0, ErrorCode::InvalidRequest),
            (u32::MAX, 1, 0, ErrorCode::InvalidRequest),
            (1, 0, 0, ErrorCode::InvalidRequest),
            (1, 8_193, 0, ErrorCode::InvalidRequest),
            (1, u32::MAX, 0, ErrorCode::InvalidRequest),
            (1, 1, 1_001, ErrorCode::InvalidRequest),
            (1, 1, u32::MAX, ErrorCode::InvalidRequest),
        ] {
            assert_eq!(
                validate_probe_spec(
                    &ProbeInput {
                        sample_count: count,
                        sample_bytes: bytes,
                        interval_ms: interval,
                    },
                    &limits,
                    id
                )
                .err()
                .map(|e| e.code()),
                Some(expected),
                "{count}x{bytes}@{interval}"
            );
        }

        // Lowered total budget: exact fit accepted, one over rejected.
        let lowered = limits.with_max_probe_payload_bytes(1_024);
        assert!(
            validate_probe_spec(
                &ProbeInput {
                    sample_count: 2,
                    sample_bytes: 512,
                    interval_ms: 0,
                },
                &lowered,
                id
            )
            .is_ok()
        );
        assert_eq!(
            validate_probe_spec(
                &ProbeInput {
                    sample_count: 1,
                    sample_bytes: 1_025,
                    interval_ms: 0,
                },
                &lowered,
                id
            )
            .err()
            .map(|e| e.code()),
            Some(ErrorCode::ResourceExhausted)
        );
    }

    #[tokio::test]
    async fn u15_permit_accounting_global_then_principal() {
        let registry = Arc::new(
            AuthRegistry::new(
                &[
                    binding(11, "alpha", ServiceRole::Coordinator),
                    binding(12, "beta", ServiceRole::Coordinator),
                ],
                1,
            )
            .expect("registry"),
        );
        let stats = Arc::new(ServiceStats::new());
        let admission = Admission::new(
            RpcLimits::default()
                .with_max_active_work(2)
                .with_max_active_work_per_principal(1),
            Arc::clone(&registry),
            CancellationToken::new(),
            Arc::clone(&stats),
        );
        let header = header_with(5_000);

        let alpha_peer = registry.authenticate_leaf(b"alpha-leaf");
        assert!(alpha_peer.is_none());
        let alpha = AuthenticatedPeer {
            principal: Principal::new("alpha".to_owned(), ServiceRole::Coordinator),
            permits: Arc::new(Semaphore::new(1)),
            fingerprint: [1u8; 32],
        };
        let beta = AuthenticatedPeer {
            principal: Principal::new("beta".to_owned(), ServiceRole::Coordinator),
            permits: Arc::new(Semaphore::new(1)),
            fingerprint: [1u8; 32],
        };

        let first = admission
            .admit_negotiate(
                AuthenticatedPeer {
                    principal: Principal::new("alpha".to_owned(), ServiceRole::Coordinator),
                    permits: Arc::clone(&alpha.permits),
                    fingerprint: [1u8; 32],
                },
                &header,
                None,
            )
            .expect("first alpha admitted");
        assert_eq!(stats.snapshot().active_work(), 1);

        // Second alpha call is rejected by the per-principal limit and must
        // return the global reservation it briefly held.
        let second = admission.admit_negotiate(
            AuthenticatedPeer {
                principal: Principal::new("alpha".to_owned(), ServiceRole::Coordinator),
                permits: Arc::clone(&alpha.permits),
                fingerprint: [1u8; 32],
            },
            &header,
            None,
        );
        assert_eq!(
            second.err().map(|e| e.code()),
            Some(ErrorCode::ResourceExhausted)
        );
        assert_eq!(admission.global.available_permits(), 1);

        // Beta may take the remaining global slot.
        let beta_context = admission
            .admit_negotiate(
                AuthenticatedPeer {
                    principal: Principal::new("beta".to_owned(), ServiceRole::Coordinator),
                    permits: Arc::clone(&beta.permits),
                    fingerprint: [1u8; 32],
                },
                &header,
                None,
            )
            .expect("beta admitted");
        assert_eq!(stats.snapshot().active_work(), 2);

        // Global is now full.
        let third = admission.admit_negotiate(
            AuthenticatedPeer {
                principal: Principal::new("beta".to_owned(), ServiceRole::Coordinator),
                permits: Arc::clone(&beta.permits),
                fingerprint: [1u8; 32],
            },
            &header,
            None,
        );
        assert_eq!(
            third.err().map(|e| e.code()),
            Some(ErrorCode::ResourceExhausted)
        );

        drop(first);
        drop(beta_context);
        assert_eq!(stats.snapshot().active_work(), 0);
        assert_eq!(admission.global.available_permits(), 2);
        assert_eq!(alpha.permits.available_permits(), 1);
        assert_eq!(beta.permits.available_permits(), 1);
    }

    #[tokio::test]
    async fn u16_shutdown_rejects_new_work_as_unavailable() {
        let registry = Arc::new(
            AuthRegistry::new(&[binding(21, "alpha", ServiceRole::Coordinator)], 1)
                .expect("registry"),
        );
        let shutdown = CancellationToken::new();
        let stats = Arc::new(ServiceStats::new());
        let admission = Admission::new(
            RpcLimits::default(),
            Arc::clone(&registry),
            shutdown.clone(),
            Arc::clone(&stats),
        );
        let peer = AuthenticatedPeer {
            principal: Principal::new("alpha".to_owned(), ServiceRole::Coordinator),
            permits: Arc::new(Semaphore::new(1)),
            fingerprint: [1u8; 32],
        };
        shutdown.cancel();
        assert_eq!(
            admission
                .admit_negotiate(peer, &header_with(1_000), None)
                .err()
                .map(|e| e.code()),
            Some(ErrorCode::Unavailable)
        );
        assert_eq!(stats.snapshot().active_work(), 0);
        assert_eq!(admission.global.available_permits(), 16);
    }

    #[tokio::test(start_paused = true)]
    async fn u16_expired_context_reports_deadline() {
        let registry = Arc::new(
            AuthRegistry::new(&[binding(22, "alpha", ServiceRole::Coordinator)], 1)
                .expect("registry"),
        );
        let admission = Admission::new(
            RpcLimits::default(),
            registry,
            CancellationToken::new(),
            Arc::new(ServiceStats::new()),
        );
        let peer = AuthenticatedPeer {
            principal: Principal::new("alpha".to_owned(), ServiceRole::Coordinator),
            permits: Arc::new(Semaphore::new(1)),
            fingerprint: [1u8; 32],
        };
        let context = admission
            .admit_negotiate(peer, &header_with(100), None)
            .expect("admitted");
        assert!(context.check_live().is_ok());
        tokio::time::advance(Duration::from_millis(100)).await;
        assert_eq!(
            context.check_live().err().map(|e| e.code()),
            Some(ErrorCode::DeadlineExceeded)
        );
        // Deadline wins over cancellation.
        context.cancellation_token().cancel();
        assert_eq!(
            context.check_live().err().map(|e| e.code()),
            Some(ErrorCode::DeadlineExceeded)
        );
    }

    #[test]
    fn u10_probe_shape_rejected_before_any_permit_is_taken() {
        let registry = Arc::new(
            AuthRegistry::new(&[binding(23, "alpha", ServiceRole::Coordinator)], 1)
                .expect("registry"),
        );
        let stats = Arc::new(ServiceStats::new());
        let admission = Admission::new(
            RpcLimits::default(),
            registry,
            CancellationToken::new(),
            Arc::clone(&stats),
        );
        let peer = AuthenticatedPeer {
            principal: Principal::new("alpha".to_owned(), ServiceRole::Coordinator),
            permits: Arc::new(Semaphore::new(1)),
            fingerprint: [1u8; 32],
        };
        assert_eq!(
            admission
                .admit_probe(
                    peer,
                    &header_with(1_000),
                    &ProbeInput {
                        sample_count: 0,
                        sample_bytes: 1,
                        interval_ms: 0,
                    },
                    None,
                )
                .err()
                .map(|e| e.code()),
            Some(ErrorCode::InvalidRequest)
        );
        assert_eq!(stats.snapshot().active_work(), 0);
        assert_eq!(admission.global.available_permits(), 16);
    }

    #[test]
    fn cap_transport_probe_constant_is_capability_two() {
        assert_eq!(CAP_TRANSPORT_PROBE_V1, 2);
    }
}
