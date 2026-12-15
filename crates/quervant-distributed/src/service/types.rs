//! Transport-neutral service contract types.
//!
//! Nothing in this module references Tonic, Prost, HTTP or generated DTO types.
//! The [`crate::rpc`] module owns the one authoritative mapping between these
//! domain types and the internal protobuf wire format.

use std::fmt;
use std::pin::Pin;

use futures::Stream;
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;

use super::admission::WorkPermits;
use super::error::{ErrorCode, ServiceError};

/// The protocol version implemented by this build.
pub const PROTOCOL_V1: u32 = 1;

/// Capability: version/capability negotiation is implemented.
pub const CAP_NEGOTIATION_V1: u32 = 1;

/// Capability: bounded transport diagnostic streaming is implemented.
pub const CAP_TRANSPORT_PROBE_V1: u32 = 2;

/// Capability: authorized generation publication is implemented.
///
/// This is an application capability on the separate publication-authority
/// surface. It is deliberately **not** part of the D01 node-control
/// [`SUPPORTED_CAPABILITIES`] advertisement.
pub const CAP_PUBLISH_GENERATION_V1: u32 = 3;

/// Capability: authorized historical publication reconciliation is implemented.
pub const CAP_RECONCILE_PUBLICATION_V1: u32 = 4;

/// Capability: authenticated read-only slot lifecycle observation is implemented.
///
/// This is an application capability on the separate Search Node lifecycle
/// surface. It is deliberately **not** part of the D01 node-control `[1, 2]`
/// advertisement or the Authority `[3, 4]` advertisement.
pub const CAP_OBSERVE_SLOT_V1: u32 = 5;

/// Capabilities advertised by the D01 node-control surface, sorted ascending.
pub const SUPPORTED_CAPABILITIES: [u32; 2] = [CAP_NEGOTIATION_V1, CAP_TRANSPORT_PROBE_V1];

/// Capabilities supported by the separate publication-authority surface.
pub const SUPPORTED_APPLICATION_CAPABILITIES: [u32; 2] =
    [CAP_PUBLISH_GENERATION_V1, CAP_RECONCILE_PUBLICATION_V1];

/// Capabilities supported by the separate lifecycle observation surface.
pub const SUPPORTED_LIFECYCLE_CAPABILITIES: [u32; 1] = [CAP_OBSERVE_SLOT_V1];

/// Protocol versions implemented by this build, ascending.
pub(crate) const SUPPORTED_VERSIONS: [u32; 1] = [PROTOCOL_V1];

/// Maximum number of `supported_versions` entries a caller may offer.
pub const MAX_SUPPORTED_VERSIONS: usize = 8;

/// Maximum number of `required_capabilities` entries a caller may require.
pub const MAX_REQUIRED_CAPABILITIES: usize = 16;

/// Maximum number of `optional_capabilities` entries a caller may offer.
pub const MAX_OPTIONAL_CAPABILITIES: usize = 16;

/// Maximum combined number of capability entries across both lists.
pub const MAX_CAPABILITY_ENTRIES: usize = 16;

/// Hard maximum diagnostic sample count.
pub const MAX_PROBE_SAMPLES: u32 = 128;

/// Hard maximum diagnostic bytes per sample.
pub const MAX_SAMPLE_BYTES: u32 = 8_192;

/// Hard maximum diagnostic inter-sample interval in milliseconds.
pub const MAX_INTERVAL_MS: u32 = 1_000;

/// Hard maximum total diagnostic payload in bytes (1 MiB).
pub const MAX_PROBE_PAYLOAD_BYTES: u64 = 1_048_576;

/// Hard maximum application work budget in milliseconds.
pub const HARD_MAX_TIMEOUT_MS: u32 = 10_000;

/// Encoded protobuf message ceiling in bytes, in both directions.
pub const MAX_MESSAGE_BYTES: usize = 16_384;

/// An internally meaningful node role.
///
/// Roles are transport identity attributes resolved from a verified TLS leaf
/// certificate against static operator configuration. They are never carried in
/// a request body or request metadata, and they are not shard ownership grants,
/// index identities or tenant identities.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd)]
#[repr(u32)]
pub enum ServiceRole {
    /// Cluster control-plane coordinator.
    Coordinator = 1,
    /// Query fan-out and result-merging aggregator.
    QueryAggregator = 2,
    /// Indexing coordinator.
    IndexingCoordinator = 3,
    /// Search node (data plane).
    SearchNode = 4,
    /// Publication authority (writer fencing / commit publication).
    PublicationAuthority = 5,
}

impl ServiceRole {
    /// Returns the stable numeric representation.
    #[must_use]
    pub const fn as_u32(self) -> u32 {
        self as u32
    }

    /// Resolves a role from its stable numeric representation.
    #[must_use]
    pub const fn from_u32(value: u32) -> Option<Self> {
        Some(match value {
            1 => Self::Coordinator,
            2 => Self::QueryAggregator,
            3 => Self::IndexingCoordinator,
            4 => Self::SearchNode,
            5 => Self::PublicationAuthority,
            _ => return None,
        })
    }
}

/// A method on the internal node-control surface.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Method {
    /// Version and capability negotiation.
    Negotiate,
    /// Bounded finite transport diagnostic stream.
    ProbeTransport,
}

impl Method {
    /// Returns the stable method name used in diagnostics.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Negotiate => "Negotiate",
            Self::ProbeTransport => "ProbeTransport",
        }
    }
}

/// A method on the separate publication-authority application surface.
///
/// These methods are not part of the D01 node-control endpoint and do not
/// change its `[1, 2]` capability advertisement. Each call is independently
/// authenticated, version-checked and capability-checked; no negotiation
/// result is cached between calls.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ApplicationMethod {
    /// Authorized publication of one prepared shard generation.
    PublishGeneration,
    /// Read-only reconciliation of one complete original publication intent.
    ReconcilePublication,
}

impl ApplicationMethod {
    /// Returns the stable method identifier.
    #[must_use]
    pub const fn id(self) -> u32 {
        match self {
            Self::PublishGeneration => CAP_PUBLISH_GENERATION_V1,
            Self::ReconcilePublication => CAP_RECONCILE_PUBLICATION_V1,
        }
    }

    /// Returns the capability a caller must require for this method.
    #[must_use]
    pub const fn required_capability(self) -> u32 {
        self.id()
    }

    /// Returns the stable method name used in diagnostics.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::PublishGeneration => "PublishGeneration",
            Self::ReconcilePublication => "ReconcilePublication",
        }
    }
}

/// A method on the separate Search Node lifecycle observation surface.
///
/// ObserveSlot is read-only: it never mutates placement, opens or drains a
/// handle, publishes, or reconciles an authority pointer.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LifecycleMethod {
    /// Observe one exact installed reader or writer slot.
    ObserveSlot,
}

impl LifecycleMethod {
    /// Returns the stable method identifier.
    #[must_use]
    pub const fn id(self) -> u32 {
        match self {
            Self::ObserveSlot => CAP_OBSERVE_SLOT_V1,
        }
    }

    /// Returns the capability a caller must require for this method.
    #[must_use]
    pub const fn required_capability(self) -> u32 {
        self.id()
    }

    /// Returns the stable method name used in diagnostics.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::ObserveSlot => "ObserveSlot",
        }
    }
}

/// A validated correlation identifier.
///
/// Exactly 16 bytes, not all zero. This is a correlation value only: it is not
/// an idempotency key, a session identifier or an authorization token.
#[derive(Clone, Copy, Eq, PartialEq, Ord, PartialOrd)]
pub struct RequestId([u8; 16]);

impl RequestId {
    /// Validates caller-supplied correlation bytes.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorCode::InvalidRequest`] when the length is not exactly 16
    /// bytes or when every byte is zero.
    pub fn new(bytes: &[u8]) -> Result<Self, ServiceError> {
        let array: [u8; 16] = bytes
            .try_into()
            .map_err(|_| ServiceError::invalid_request())?;
        if array == [0u8; 16] {
            return Err(ServiceError::invalid_request());
        }
        Ok(Self(array))
    }

    /// Returns the validated bytes.
    #[must_use]
    pub const fn as_bytes(&self) -> &[u8; 16] {
        &self.0
    }

    /// Returns the validated bytes.
    #[must_use]
    pub const fn to_bytes(self) -> [u8; 16] {
        self.0
    }

    /// Formats the identifier as 32 lowercase hexadecimal characters.
    #[must_use]
    pub fn to_hex(self) -> String {
        const HEX: &[u8; 16] = b"0123456789abcdef";
        let mut out = String::with_capacity(32);
        for byte in self.0 {
            out.push(HEX[usize::from(byte >> 4)] as char);
            out.push(HEX[usize::from(byte & 0x0f)] as char);
        }
        out
    }
}

impl fmt::Debug for RequestId {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("RequestId(")?;
        formatter.write_str(&self.to_hex())?;
        formatter.write_str(")")
    }
}

impl fmt::Display for RequestId {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.to_hex())
    }
}

/// Unvalidated call envelope as decoded at the transport boundary.
///
/// The service validator owns every check; this type performs none.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct HeaderInput {
    /// Caller-supplied correlation bytes.
    pub request_id: Vec<u8>,
    /// Caller-supplied supported protocol versions.
    pub supported_versions: Vec<u32>,
    /// Caller-supplied required capability identifiers.
    pub required_capabilities: Vec<u32>,
    /// Caller-supplied optional capability identifiers.
    pub optional_capabilities: Vec<u32>,
    /// Caller-supplied application work budget in milliseconds.
    pub timeout_ms: u32,
}

/// Unvalidated diagnostic-shape request as decoded at the transport boundary.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct ProbeInput {
    /// Requested diagnostic sample count.
    pub sample_count: u32,
    /// Requested bytes per diagnostic sample.
    pub sample_bytes: u32,
    /// Requested inter-sample interval in milliseconds.
    pub interval_ms: u32,
}

/// The negotiated protocol version and enabled capability set.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Negotiated {
    version: u32,
    enabled: Vec<u32>,
}

impl Negotiated {
    pub(crate) fn new(version: u32, enabled: Vec<u32>) -> Self {
        Self { version, enabled }
    }

    /// Returns the selected protocol version.
    #[must_use]
    pub const fn version(&self) -> u32 {
        self.version
    }

    /// Returns the enabled capability identifiers, sorted ascending.
    #[must_use]
    pub fn enabled(&self) -> &[u32] {
        &self.enabled
    }
}

/// An authenticated caller principal.
///
/// A principal is derived from a verified TLS leaf certificate fingerprint bound
/// to a static operator configuration entry. It is not a tenant, index, shard or
/// document identity.
#[derive(Clone)]
pub struct Principal {
    principal_id: String,
    role: ServiceRole,
}

impl Principal {
    pub(crate) fn new(principal_id: String, role: ServiceRole) -> Self {
        Self { principal_id, role }
    }

    /// Returns the operator-configured principal identifier.
    ///
    /// This value is internal configuration data and must not be written to
    /// logs, error messages or telemetry by default.
    #[must_use]
    pub fn principal_id(&self) -> &str {
        &self.principal_id
    }

    /// Returns the authenticated role.
    #[must_use]
    pub const fn role(&self) -> ServiceRole {
        self.role
    }
}

impl fmt::Debug for Principal {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Principal")
            .field("principal_id", &"<redacted>")
            .field("role", &self.role)
            .finish()
    }
}

/// Advertised transport limits returned by negotiation.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TransportLimits {
    max_message_bytes: u32,
    max_timeout_ms: u32,
    max_probe_samples: u32,
    max_sample_bytes: u32,
    max_interval_ms: u32,
    max_probe_payload_bytes: u32,
}

impl TransportLimits {
    pub(crate) fn new(
        max_message_bytes: u32,
        max_timeout_ms: u32,
        max_probe_samples: u32,
        max_sample_bytes: u32,
        max_interval_ms: u32,
        max_probe_payload_bytes: u32,
    ) -> Self {
        Self {
            max_message_bytes,
            max_timeout_ms,
            max_probe_samples,
            max_sample_bytes,
            max_interval_ms,
            max_probe_payload_bytes,
        }
    }

    /// Returns the maximum encoded protobuf message size in bytes.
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
}

/// The result of a successful negotiation.
///
/// This says nothing about shard readiness, cluster membership, leadership,
/// index usability or query execution.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct NegotiationResult {
    request_id: RequestId,
    selected_version: u32,
    supported_capabilities: Vec<u32>,
    enabled_capabilities: Vec<u32>,
    server_role: ServiceRole,
    limits: TransportLimits,
}

impl NegotiationResult {
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn new(
        request_id: RequestId,
        selected_version: u32,
        supported_capabilities: Vec<u32>,
        enabled_capabilities: Vec<u32>,
        server_role: ServiceRole,
        limits: TransportLimits,
    ) -> Self {
        Self {
            request_id,
            selected_version,
            supported_capabilities,
            enabled_capabilities,
            server_role,
            limits,
        }
    }

    /// Returns the echoed correlation identifier.
    #[must_use]
    pub const fn request_id(&self) -> RequestId {
        self.request_id
    }

    /// Returns the selected protocol version.
    #[must_use]
    pub const fn selected_version(&self) -> u32 {
        self.selected_version
    }

    /// Returns the capabilities this server supports, sorted ascending.
    #[must_use]
    pub fn supported_capabilities(&self) -> &[u32] {
        &self.supported_capabilities
    }

    /// Returns the capabilities enabled for this call, sorted ascending.
    #[must_use]
    pub fn enabled_capabilities(&self) -> &[u32] {
        &self.enabled_capabilities
    }

    /// Returns the transport role designation of this endpoint.
    #[must_use]
    pub const fn server_role(&self) -> ServiceRole {
        self.server_role
    }

    /// Returns the advertised transport limits.
    #[must_use]
    pub const fn limits(&self) -> TransportLimits {
        self.limits
    }
}

/// A validated diagnostic-shape specification.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ProbeSpec {
    sample_count: u32,
    sample_bytes: u32,
    interval_ms: u32,
    total_payload: u64,
}

impl ProbeSpec {
    pub(crate) fn new(
        sample_count: u32,
        sample_bytes: u32,
        interval_ms: u32,
        total_payload: u64,
    ) -> Self {
        Self {
            sample_count,
            sample_bytes,
            interval_ms,
            total_payload,
        }
    }

    /// Returns the number of samples that will be produced.
    #[must_use]
    pub const fn sample_count(&self) -> u32 {
        self.sample_count
    }

    /// Returns the number of bytes in each sample.
    #[must_use]
    pub const fn sample_bytes(&self) -> u32 {
        self.sample_bytes
    }

    /// Returns the inter-sample interval in milliseconds.
    #[must_use]
    pub const fn interval_ms(&self) -> u32 {
        self.interval_ms
    }

    /// Returns the exact total diagnostic payload in bytes.
    #[must_use]
    pub const fn total_payload(&self) -> u64 {
        self.total_payload
    }
}

/// One event of a bounded finite transport diagnostic stream.
///
/// These events are transport diagnostics. They are not search results, shard
/// data, cursors, progress for a query or any other application payload.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ProbeEvent {
    /// Stream start: the verified negotiation transcript and the exact shape.
    Start {
        /// The verified negotiation transcript.
        negotiated: NegotiationResult,
        /// The exact requested sample count.
        sample_count: u32,
        /// The exact requested bytes per sample.
        sample_bytes: u32,
        /// The exact requested inter-sample interval in milliseconds.
        interval_ms: u32,
    },
    /// A deterministic diagnostic sample.
    Sample {
        /// 1-based sample sequence number.
        sequence: u32,
        /// Sample payload; every byte equals `sequence % 251`.
        data: Vec<u8>,
    },
    /// Stream end: exact totals for the completed transcript.
    End {
        /// Terminal sequence number, exactly `sample_count + 1`.
        sequence: u32,
        /// Number of samples emitted, exactly `sample_count`.
        emitted_samples: u32,
        /// Total payload bytes emitted, exactly `sample_count * sample_bytes`.
        payload_bytes: u64,
    },
}

/// A service result.
pub type ServiceResult<T> = Result<T, ServiceError>;

/// A demand-facing service result stream.
pub type ResultStream<T> = Pin<Box<dyn Stream<Item = ServiceResult<T>> + Send + 'static>>;

/// The transport-neutral internal control service contract.
///
/// Implementations receive an already-admitted [`RequestContext`]: authentication,
/// authorization, envelope validation, negotiation, deadline computation and work
/// admission have all happened before either method is invoked.
pub trait InternalControlService: Send + Sync + 'static {
    /// Negotiates the protocol version and capability set for one call.
    ///
    /// # Errors
    ///
    /// Returns a typed [`ServiceError`] when the call is no longer live or an
    /// internal invariant fails.
    fn negotiate(&self, context: RequestContext) -> ServiceResult<NegotiationResult>;

    /// Starts one bounded finite transport diagnostic stream.
    ///
    /// # Errors
    ///
    /// Returns a typed [`ServiceError`] when the call cannot be admitted or the
    /// service is shutting down.
    fn probe_transport(
        &self,
        context: RequestContext,
        spec: ProbeSpec,
    ) -> ServiceResult<ResultStream<ProbeEvent>>;
}

/// An admitted call and everything it owns.
///
/// A context owns its per-call cancellation token, its monotonic deadline and
/// its global and per-principal work permits. It cannot be cloned, and it has no
/// public constructor: only the crate-internal admission path can create one
/// from a verified TLS identity.
pub struct RequestContext {
    principal: Principal,
    request_id: RequestId,
    method: Method,
    negotiated: Negotiated,
    deadline: Instant,
    cancel: CancellationToken,
    _permits: WorkPermits,
}

impl RequestContext {
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn new(
        principal: Principal,
        request_id: RequestId,
        method: Method,
        negotiated: Negotiated,
        deadline: Instant,
        cancel: CancellationToken,
        permits: WorkPermits,
    ) -> Self {
        Self {
            principal,
            request_id,
            method,
            negotiated,
            deadline,
            cancel,
            _permits: permits,
        }
    }

    /// Returns the authenticated caller principal.
    #[must_use]
    pub fn principal(&self) -> &Principal {
        &self.principal
    }

    /// Returns the validated correlation identifier.
    #[must_use]
    pub const fn request_id(&self) -> RequestId {
        self.request_id
    }

    /// Returns the invoked method.
    #[must_use]
    pub const fn method(&self) -> Method {
        self.method
    }

    /// Returns the negotiated version and enabled capabilities.
    #[must_use]
    pub fn negotiated(&self) -> &Negotiated {
        &self.negotiated
    }

    /// Returns the monotonic application work deadline.
    #[must_use]
    pub const fn deadline(&self) -> Instant {
        self.deadline
    }

    /// Returns true when the per-call cancellation token is cancelled.
    #[must_use]
    pub fn is_cancelled(&self) -> bool {
        self.cancel.is_cancelled()
    }

    /// Returns a clone of the per-call cancellation token.
    ///
    /// Cancelling the returned token cancels this call. This is intended for the
    /// crate-internal producer/stream plumbing, not as an authorization facility.
    #[must_use]
    pub fn cancellation_token(&self) -> CancellationToken {
        self.cancel.clone()
    }

    /// Checks that the call may still make progress.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorCode::DeadlineExceeded`] at or after the deadline, then
    /// [`ErrorCode::Cancelled`] when the per-call token is cancelled.
    pub fn check_live(&self) -> ServiceResult<()> {
        let now = Instant::now();
        if now >= self.deadline {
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

impl fmt::Debug for RequestContext {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("RequestContext")
            .field("request_id", &self.request_id)
            .field("method", &self.method)
            .field("version", &self.negotiated.version())
            .field("deadline", &self.deadline)
            .finish_non_exhaustive()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn constants_match_the_frozen_contract() {
        assert_eq!(PROTOCOL_V1, 1);
        assert_eq!(CAP_NEGOTIATION_V1, 1);
        assert_eq!(CAP_TRANSPORT_PROBE_V1, 2);
        assert_eq!(CAP_PUBLISH_GENERATION_V1, 3);
        assert_eq!(CAP_RECONCILE_PUBLICATION_V1, 4);
        assert_eq!(SUPPORTED_CAPABILITIES, [1, 2]);
        assert_eq!(SUPPORTED_APPLICATION_CAPABILITIES, [3, 4]);
        assert_eq!(ApplicationMethod::PublishGeneration.id(), 3);
        assert_eq!(ApplicationMethod::ReconcilePublication.id(), 4);
        assert_eq!(
            ApplicationMethod::PublishGeneration.required_capability(),
            CAP_PUBLISH_GENERATION_V1
        );
        assert_eq!(SUPPORTED_VERSIONS, [1]);
        assert_eq!(MAX_MESSAGE_BYTES, 16_384);
        assert_eq!(MAX_PROBE_SAMPLES, 128);
        assert_eq!(MAX_SAMPLE_BYTES, 8_192);
        assert_eq!(MAX_INTERVAL_MS, 1_000);
        assert_eq!(MAX_PROBE_PAYLOAD_BYTES, 1_048_576);
        assert_eq!(HARD_MAX_TIMEOUT_MS, 10_000);
    }

    #[test]
    fn request_id_accepts_only_sixteen_nonzero_bytes() {
        let id = RequestId::new(&[1u8; 16]).expect("valid");
        assert_eq!(id.as_bytes(), &[1u8; 16]);
        assert_eq!(id.to_hex(), "01".repeat(16));
        assert!(RequestId::new(&[]).is_err());
        assert!(RequestId::new(&[1u8; 15]).is_err());
        assert!(RequestId::new(&[1u8; 17]).is_err());
        assert!(RequestId::new(&[0u8; 16]).is_err());
        // A single nonzero byte is sufficient.
        let mut bytes = [0u8; 16];
        bytes[15] = 0x7f;
        assert!(RequestId::new(&bytes).is_ok());
    }

    #[test]
    fn request_id_debug_is_bounded_hex() {
        let id = RequestId::new(&[0x0f; 16]).expect("valid");
        let rendered = format!("{id:?}");
        assert_eq!(rendered, format!("RequestId({})", "0f".repeat(16)));
        assert_eq!(id.to_string(), "0f".repeat(16));
    }

    #[test]
    fn roles_and_methods_round_trip() {
        let roles = [
            (1, ServiceRole::Coordinator),
            (2, ServiceRole::QueryAggregator),
            (3, ServiceRole::IndexingCoordinator),
            (4, ServiceRole::SearchNode),
            (5, ServiceRole::PublicationAuthority),
        ];
        for (value, role) in roles {
            assert_eq!(role.as_u32(), value);
            assert_eq!(ServiceRole::from_u32(value), Some(role));
        }
        assert_eq!(ServiceRole::from_u32(0), None);
        assert_eq!(ServiceRole::from_u32(6), None);
        assert_eq!(Method::Negotiate.as_str(), "Negotiate");
        assert_eq!(Method::ProbeTransport.as_str(), "ProbeTransport");
    }

    #[test]
    fn principal_debug_redacts_the_identifier() {
        let principal = Principal::new("coordinator-1".to_owned(), ServiceRole::Coordinator);
        assert_eq!(principal.principal_id(), "coordinator-1");
        assert_eq!(principal.role(), ServiceRole::Coordinator);
        let rendered = format!("{principal:?}");
        assert!(!rendered.contains("coordinator-1"));
        assert!(rendered.contains("redacted"));
        assert!(rendered.contains("Coordinator"));
    }

    #[test]
    fn negotiation_result_and_limits_expose_read_only_values() {
        let id = RequestId::new(&[3u8; 16]).expect("valid");
        let limits = TransportLimits::new(16_384, 10_000, 128, 8_192, 1_000, 1_048_576);
        let result = NegotiationResult::new(
            id,
            1,
            vec![1, 2],
            vec![1, 2],
            ServiceRole::SearchNode,
            limits,
        );
        assert_eq!(result.request_id(), id);
        assert_eq!(result.selected_version(), 1);
        assert_eq!(result.supported_capabilities(), &[1, 2]);
        assert_eq!(result.enabled_capabilities(), &[1, 2]);
        assert_eq!(result.server_role(), ServiceRole::SearchNode);
        assert_eq!(result.limits(), limits);
        assert_eq!(limits.max_message_bytes(), 16_384);
        assert_eq!(limits.max_timeout_ms(), 10_000);
        assert_eq!(limits.max_probe_samples(), 128);
        assert_eq!(limits.max_sample_bytes(), 8_192);
        assert_eq!(limits.max_interval_ms(), 1_000);
        assert_eq!(limits.max_probe_payload_bytes(), 1_048_576);
    }

    #[test]
    fn probe_spec_exposes_checked_shape() {
        let spec = ProbeSpec::new(3, 17, 0, 51);
        assert_eq!(spec.sample_count(), 3);
        assert_eq!(spec.sample_bytes(), 17);
        assert_eq!(spec.interval_ms(), 0);
        assert_eq!(spec.total_payload(), 51);
    }

    #[test]
    fn negotiated_exposes_version_and_sorted_capabilities() {
        let negotiated = Negotiated::new(1, vec![1, 2]);
        assert_eq!(negotiated.version(), 1);
        assert_eq!(negotiated.enabled(), &[1, 2]);
    }
}
