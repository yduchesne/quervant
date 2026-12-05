//! Real mTLS client wrapper with end-to-end deadlines and transcript validation.
//!
//! The wrapper never retries an application call, never re-establishes a channel
//! itself and never trusts a bare `OK` status: every successful reply and every
//! stream frame is validated against the values this client actually requested.

use std::fmt;
use std::time::Duration;

use tokio::time::Instant;

use crate::service::{
    ConfigError, ErrorCode, HARD_MAX_TIMEOUT_MS, HeaderInput, MAX_MESSAGE_BYTES, NegotiationResult,
    PROTOCOL_V1, ProbeEvent, ProbeInput, RequestId, ServiceError, ServiceRole,
};

use super::codec;
use super::tls::ClientTlsMaterial;
use super::wire;

/// Fixed connect/handshake bound for the client.
pub(crate) const CONNECT_TIMEOUT: Duration = Duration::from_secs(3);

/// Hard maximum for a single call's end-to-end budget.
pub(crate) const MAX_CALL_TIMEOUT: Duration = Duration::from_secs(12);

/// Lowest accepted lowered HTTP/2 initial stream window.
pub const MIN_STREAM_WINDOW: u32 = 16_384;
/// Default (and maximum) HTTP/2 initial stream window.
pub const MAX_STREAM_WINDOW: u32 = 65_536;
/// Lowest accepted lowered HTTP/2 initial connection window.
pub const MIN_CONNECTION_WINDOW: u32 = 32_768;
/// Default (and maximum) HTTP/2 initial connection window.
pub const MAX_CONNECTION_WINDOW: u32 = 262_144;

/// Fixed bounded client service buffer size.
pub(crate) const CLIENT_BUFFER_SIZE: usize = 8;
/// Fixed bounded client concurrency limit.
pub(crate) const CLIENT_CONCURRENCY_LIMIT: usize = 8;

/// A fixed, typed reason a peer response violated the protocol.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ProtocolViolation {
    /// A unary reply was malformed or inconsistent with the request.
    Reply,
    /// A stream transcript was malformed, incomplete or over-long.
    Transcript,
}

/// A transport-level failure classification.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TransportFailure {
    /// The connection could not be established.
    Connect,
    /// A TLS or connection failure that Tonic does not distinguish further.
    TlsOrConnect,
    /// The call failed with a gRPC status that carried no usable typed detail.
    Status(tonic::Code),
    /// The caller's own end-to-end deadline elapsed.
    Deadline,
    /// The stream or channel closed unexpectedly.
    Closed,
}

/// A failed client call.
#[derive(Debug)]
pub enum CallError {
    /// A typed remote application error with a verified status detail.
    Remote(ServiceError),
    /// A transport-level failure.
    Transport(TransportFailure),
    /// The peer's response violated the protocol.
    ProtocolViolation(ProtocolViolation),
}

impl CallError {
    /// Returns the stable domain code used to report this failure.
    #[must_use]
    pub fn domain_code(&self) -> ErrorCode {
        match self {
            Self::Remote(error) => error.code(),
            Self::ProtocolViolation(_) => ErrorCode::IncompleteStream,
            Self::Transport(failure) => match failure {
                TransportFailure::Deadline => ErrorCode::DeadlineExceeded,
                TransportFailure::Closed => ErrorCode::Cancelled,
                TransportFailure::Connect | TransportFailure::TlsOrConnect => {
                    ErrorCode::Unavailable
                }
                TransportFailure::Status(code) => grpc_to_domain(*code),
            },
        }
    }

    /// Returns the verified remote service error, when there is one.
    #[must_use]
    pub fn as_service_error(&self) -> Option<&ServiceError> {
        match self {
            Self::Remote(error) => Some(error),
            Self::Transport(_) | Self::ProtocolViolation(_) => None,
        }
    }
}

fn grpc_to_domain(code: tonic::Code) -> ErrorCode {
    match code {
        tonic::Code::InvalidArgument => ErrorCode::InvalidRequest,
        tonic::Code::Unauthenticated => ErrorCode::Unauthenticated,
        tonic::Code::PermissionDenied => ErrorCode::Forbidden,
        tonic::Code::FailedPrecondition => ErrorCode::IncompatibleProtocol,
        tonic::Code::ResourceExhausted => ErrorCode::ResourceExhausted,
        tonic::Code::DeadlineExceeded => ErrorCode::DeadlineExceeded,
        tonic::Code::Cancelled => ErrorCode::Cancelled,
        tonic::Code::Unavailable => ErrorCode::Unavailable,
        tonic::Code::Unimplemented => ErrorCode::UnsupportedOperation,
        _ => ErrorCode::Internal,
    }
}

impl fmt::Display for CallError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::Remote(error) => error.code().message(),
            Self::ProtocolViolation(ProtocolViolation::Reply) => "invalid reply",
            Self::ProtocolViolation(ProtocolViolation::Transcript) => "incomplete stream",
            Self::Transport(TransportFailure::Connect) => "connection failed",
            Self::Transport(TransportFailure::TlsOrConnect) => "secure connection failed",
            Self::Transport(TransportFailure::Status(_)) => "transport status failure",
            Self::Transport(TransportFailure::Deadline) => "deadline exceeded",
            Self::Transport(TransportFailure::Closed) => "stream closed",
        })
    }
}

impl std::error::Error for CallError {}

fn local_invalid_request() -> CallError {
    CallError::Remote(ServiceError::early(ErrorCode::InvalidRequest))
}

/// Client configuration.
pub struct ClientConfig {
    endpoint: String,
    tls: ClientTlsMaterial,
    stream_window: u32,
    connection_window: u32,
}

impl ClientConfig {
    /// Creates a client configuration for an explicit `https://` endpoint.
    ///
    /// # Errors
    ///
    /// Returns [`ConfigError::InvalidDnsName`] when the endpoint is not an
    /// explicit, whitespace-free `https://` URI.
    pub fn new(endpoint: impl Into<String>, tls: ClientTlsMaterial) -> Result<Self, ConfigError> {
        let endpoint = endpoint.into();
        let Some(rest) = endpoint.strip_prefix("https://") else {
            return Err(ConfigError::InvalidDnsName);
        };
        if rest.is_empty()
            || rest.chars().any(char::is_whitespace)
            || rest.contains("://")
            || rest.contains('#')
        {
            return Err(ConfigError::InvalidDnsName);
        }
        Ok(Self {
            endpoint,
            tls,
            stream_window: MAX_STREAM_WINDOW,
            connection_window: MAX_CONNECTION_WINDOW,
        })
    }

    /// Lowers the HTTP/2 windows for real backpressure tests.
    ///
    /// Values may only be lowered within the D01 floor/ceiling; they can never be
    /// raised. The server never sees these settings.
    ///
    /// # Errors
    ///
    /// Returns [`ConfigError::InvalidLimit`] when a window is out of range.
    pub fn with_lowered_windows(
        mut self,
        stream_window: u32,
        connection_window: u32,
    ) -> Result<Self, ConfigError> {
        if !(MIN_STREAM_WINDOW..=MAX_STREAM_WINDOW).contains(&stream_window) {
            return Err(ConfigError::InvalidLimit("stream_window"));
        }
        if !(MIN_CONNECTION_WINDOW..=MAX_CONNECTION_WINDOW).contains(&connection_window) {
            return Err(ConfigError::InvalidLimit("connection_window"));
        }
        self.stream_window = stream_window;
        self.connection_window = connection_window;
        Ok(self)
    }

    /// Returns the configured endpoint.
    #[must_use]
    pub fn endpoint(&self) -> &str {
        &self.endpoint
    }

    /// Returns the TLS material.
    #[must_use]
    pub fn tls(&self) -> &ClientTlsMaterial {
        &self.tls
    }

    /// Returns the HTTP/2 initial stream window.
    #[must_use]
    pub const fn stream_window(&self) -> u32 {
        self.stream_window
    }

    /// Returns the HTTP/2 initial connection window.
    #[must_use]
    pub const fn connection_window(&self) -> u32 {
        self.connection_window
    }
}

impl fmt::Debug for ClientConfig {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ClientConfig")
            .field("endpoint", &self.endpoint)
            .field("tls", &self.tls)
            .field("stream_window", &self.stream_window)
            .field("connection_window", &self.connection_window)
            .finish()
    }
}

/// A connected internal node-control client.
pub struct RpcClient {
    inner: wire::internal_node_control_client::InternalNodeControlClient<tonic::transport::Channel>,
}

impl fmt::Debug for RpcClient {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.debug_struct("RpcClient").finish_non_exhaustive()
    }
}

impl RpcClient {
    /// Connects to the configured endpoint with mutual TLS.
    ///
    /// # Errors
    ///
    /// Returns a typed transport failure for an unusable endpoint, TLS
    /// configuration rejection, connection failure or connect timeout.
    pub async fn connect(config: ClientConfig) -> Result<Self, CallError> {
        let endpoint = tonic::transport::Endpoint::from_shared(config.endpoint.clone())
            .map_err(|_| CallError::Transport(TransportFailure::Connect))?;
        let tls = config.tls.client_tls_config();
        let endpoint = endpoint
            .tls_config(tls)
            .map_err(|_| CallError::Transport(TransportFailure::TlsOrConnect))?
            .connect_timeout(CONNECT_TIMEOUT)
            .timeout(MAX_CALL_TIMEOUT)
            .buffer_size(CLIENT_BUFFER_SIZE)
            .concurrency_limit(CLIENT_CONCURRENCY_LIMIT)
            .initial_stream_window_size(config.stream_window)
            .initial_connection_window_size(config.connection_window)
            .http2_adaptive_window(false)
            .max_frame_size(MAX_MESSAGE_BYTES as u32);

        let channel = tokio::time::timeout(CONNECT_TIMEOUT, endpoint.connect())
            .await
            .map_err(|_| CallError::Transport(TransportFailure::Deadline))?
            .map_err(|_| CallError::Transport(TransportFailure::TlsOrConnect))?;

        let inner = wire::internal_node_control_client::InternalNodeControlClient::new(channel)
            .max_decoding_message_size(MAX_MESSAGE_BYTES)
            .max_encoding_message_size(MAX_MESSAGE_BYTES);
        Ok(Self { inner })
    }

    /// Negotiates the protocol with the peer.
    ///
    /// # Errors
    ///
    /// Returns a typed remote error for server-side rejection, a transport
    /// failure, or a protocol violation for an inconsistent success reply.
    pub async fn negotiate(
        &mut self,
        header: HeaderInput,
        call_timeout: Duration,
    ) -> Result<NegotiationResult, CallError> {
        let deadline = absolute_deadline(call_timeout)?;
        let validated = crate::service::validate_header(&header, HARD_MAX_TIMEOUT_MS)
            .map_err(CallError::Remote)?;
        let request_id = validated.request_id;

        let mut request = tonic::Request::new(wire::NegotiateRequest {
            header: Some(codec::header_to_wire(&header)),
        });
        request.set_timeout(remaining(deadline));

        let reply = tokio::time::timeout_at(deadline, self.inner.negotiate(request))
            .await
            .map_err(|_| CallError::Transport(TransportFailure::Deadline))?
            .map_err(|status| codec::call_error_from_status(status, request_id))?
            .into_inner();

        codec::validate_negotiation_reply(&reply, &header, request_id)
    }

    /// Starts a bounded finite transport diagnostic stream.
    ///
    /// # Errors
    ///
    /// Returns a typed remote error for server-side rejection or a transport
    /// failure. The returned reader validates the transcript independently.
    pub async fn probe_transport(
        &mut self,
        header: HeaderInput,
        spec: ProbeInput,
        call_timeout: Duration,
    ) -> Result<ProbeReader, CallError> {
        let deadline = absolute_deadline(call_timeout)?;
        let validated = crate::service::validate_header(&header, HARD_MAX_TIMEOUT_MS)
            .map_err(CallError::Remote)?;
        let request_id = validated.request_id;
        // Client-side shape check against the D01 hard maxima; the server applies
        // its own configured limits.
        crate::service::admission::validate_probe_spec(
            &spec,
            &crate::service::RpcLimits::default(),
            request_id,
        )
        .map_err(CallError::Remote)?;

        let mut request = tonic::Request::new(wire::ProbeRequest {
            header: Some(codec::header_to_wire(&header)),
            sample_count: spec.sample_count,
            sample_bytes: spec.sample_bytes,
            interval_ms: spec.interval_ms,
        });
        request.set_timeout(remaining(deadline));

        let stream = tokio::time::timeout_at(deadline, self.inner.probe_transport(request))
            .await
            .map_err(|_| CallError::Transport(TransportFailure::Deadline))?
            .map_err(|status| codec::call_error_from_status(status, request_id))?
            .into_inner();

        Ok(ProbeReader {
            stream: Some(stream),
            request_id,
            requested: spec,
            header,
            deadline,
            state: TranscriptState::NeedStart,
            next_sample: 1,
            finished: false,
        })
    }
}

fn absolute_deadline(call_timeout: Duration) -> Result<Instant, CallError> {
    if call_timeout.is_zero() || call_timeout > MAX_CALL_TIMEOUT {
        return Err(local_invalid_request());
    }
    Instant::now()
        .checked_add(call_timeout)
        .ok_or(CallError::Transport(TransportFailure::Deadline))
}

fn remaining(deadline: Instant) -> Duration {
    let remaining = deadline.saturating_duration_since(Instant::now());
    if remaining.is_zero() {
        Duration::from_nanos(1)
    } else {
        remaining
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum TranscriptState {
    NeedStart,
    Samples,
    NeedEnd,
    Done,
}

/// A demand-facing reader over a validated diagnostic transcript.
///
/// `End` is only yielded after a clean EOF has been observed, so transport
/// truncation is never reported as a successful completion.
pub struct ProbeReader {
    stream: Option<tonic::Streaming<wire::ProbeFrame>>,
    request_id: RequestId,
    requested: ProbeInput,
    header: HeaderInput,
    deadline: Instant,
    state: TranscriptState,
    next_sample: u32,
    finished: bool,
}

impl fmt::Debug for ProbeReader {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ProbeReader")
            .field("request_id", &self.request_id)
            .field("state", &self.state)
            .finish_non_exhaustive()
    }
}

impl ProbeReader {
    /// Returns the next transcript event, or `None` at the end of the stream.
    ///
    /// # Errors
    ///
    /// Returns exactly one error on any transport failure, remote status or
    /// protocol violation; subsequent calls return `Ok(None)`.
    pub async fn next_event(&mut self) -> Result<Option<ProbeEvent>, CallError> {
        if self.finished {
            return Ok(None);
        }
        let Some(mut stream) = self.stream.take() else {
            self.finished = true;
            return Ok(None);
        };
        match self.advance(&mut stream).await {
            Ok(Some(event)) => {
                if !self.finished {
                    self.stream = Some(stream);
                }
                Ok(Some(event))
            }
            Ok(None) => {
                self.finished = true;
                Ok(None)
            }
            Err(error) => {
                self.finished = true;
                Err(error)
            }
        }
    }

    async fn advance(
        &mut self,
        stream: &mut tonic::Streaming<wire::ProbeFrame>,
    ) -> Result<Option<ProbeEvent>, CallError> {
        if self.state == TranscriptState::Done {
            return Ok(None);
        }

        let frame = match tokio::time::timeout_at(self.deadline, stream.message()).await {
            Err(_) => return Err(CallError::Transport(TransportFailure::Deadline)),
            Ok(Err(status)) => {
                return Err(codec::call_error_from_status(status, self.request_id));
            }
            Ok(Ok(None)) => {
                return Err(CallError::ProtocolViolation(ProtocolViolation::Transcript));
            }
            Ok(Ok(Some(frame))) => frame,
        };

        if !codec::frame_matches(&frame, self.request_id) {
            return Err(CallError::ProtocolViolation(ProtocolViolation::Transcript));
        }

        match self.state {
            TranscriptState::NeedStart => self.start(frame),
            TranscriptState::Samples => self.sample(frame),
            TranscriptState::NeedEnd => self.end(stream, frame).await,
            TranscriptState::Done => Ok(None),
        }
    }

    fn start(&mut self, frame: wire::ProbeFrame) -> Result<Option<ProbeEvent>, CallError> {
        if frame.sequence != 0 {
            return Err(CallError::ProtocolViolation(ProtocolViolation::Transcript));
        }
        let Some(wire::probe_frame::Event::Start(start)) = frame.event else {
            return Err(CallError::ProtocolViolation(ProtocolViolation::Transcript));
        };
        let Some(negotiated) = start.negotiated else {
            return Err(CallError::ProtocolViolation(ProtocolViolation::Transcript));
        };
        let negotiation =
            codec::validate_negotiation_reply(&negotiated, &self.header, self.request_id)?;
        if negotiation.server_role() != ServiceRole::SearchNode
            || negotiation.selected_version() != PROTOCOL_V1
        {
            return Err(CallError::ProtocolViolation(ProtocolViolation::Transcript));
        }
        if (start.sample_count, start.sample_bytes, start.interval_ms)
            != (
                self.requested.sample_count,
                self.requested.sample_bytes,
                self.requested.interval_ms,
            )
        {
            return Err(CallError::ProtocolViolation(ProtocolViolation::Transcript));
        }
        let limits = negotiation.limits();
        if start.sample_count > limits.max_probe_samples()
            || start.sample_bytes > limits.max_sample_bytes()
            || start.interval_ms > limits.max_interval_ms()
        {
            return Err(CallError::ProtocolViolation(ProtocolViolation::Transcript));
        }
        if u64::from(start.sample_count) * u64::from(start.sample_bytes)
            > u64::from(limits.max_probe_payload_bytes())
        {
            return Err(CallError::ProtocolViolation(ProtocolViolation::Transcript));
        }

        self.state = TranscriptState::Samples;
        self.next_sample = 1;
        Ok(Some(ProbeEvent::Start {
            negotiated: negotiation,
            sample_count: start.sample_count,
            sample_bytes: start.sample_bytes,
            interval_ms: start.interval_ms,
        }))
    }

    fn sample(&mut self, frame: wire::ProbeFrame) -> Result<Option<ProbeEvent>, CallError> {
        if frame.sequence != self.next_sample {
            return Err(CallError::ProtocolViolation(ProtocolViolation::Transcript));
        }
        let Some(wire::probe_frame::Event::Sample(sample)) = frame.event else {
            return Err(CallError::ProtocolViolation(ProtocolViolation::Transcript));
        };
        if sample.data.len() != self.requested.sample_bytes as usize {
            return Err(CallError::ProtocolViolation(ProtocolViolation::Transcript));
        }
        let expected = u8::try_from(self.next_sample % 251)
            .map_err(|_| CallError::ProtocolViolation(ProtocolViolation::Transcript))?;
        if !sample.data.iter().all(|byte| *byte == expected) {
            return Err(CallError::ProtocolViolation(ProtocolViolation::Transcript));
        }
        let sequence = self.next_sample;
        self.next_sample = self
            .next_sample
            .checked_add(1)
            .ok_or(CallError::ProtocolViolation(ProtocolViolation::Transcript))?;
        if self.next_sample > self.requested.sample_count {
            self.state = TranscriptState::NeedEnd;
        }
        Ok(Some(ProbeEvent::Sample {
            sequence,
            data: sample.data,
        }))
    }

    async fn end(
        &mut self,
        stream: &mut tonic::Streaming<wire::ProbeFrame>,
        frame: wire::ProbeFrame,
    ) -> Result<Option<ProbeEvent>, CallError> {
        let expected_sequence = self
            .requested
            .sample_count
            .checked_add(1)
            .ok_or(CallError::ProtocolViolation(ProtocolViolation::Transcript))?;
        if frame.sequence != expected_sequence {
            return Err(CallError::ProtocolViolation(ProtocolViolation::Transcript));
        }
        let Some(wire::probe_frame::Event::End(end)) = frame.event else {
            return Err(CallError::ProtocolViolation(ProtocolViolation::Transcript));
        };
        let expected_payload =
            u64::from(self.requested.sample_count) * u64::from(self.requested.sample_bytes);
        if end.emitted_samples != self.requested.sample_count
            || end.payload_bytes != expected_payload
        {
            return Err(CallError::ProtocolViolation(ProtocolViolation::Transcript));
        }

        // A terminal frame is not enough: require a clean EOF as well.
        match tokio::time::timeout_at(self.deadline, stream.message()).await {
            Ok(Ok(None)) => {}
            Ok(Err(status)) => {
                return Err(codec::call_error_from_status(status, self.request_id));
            }
            Err(_) => return Err(CallError::Transport(TransportFailure::Deadline)),
            Ok(Ok(Some(_))) => {
                return Err(CallError::ProtocolViolation(ProtocolViolation::Transcript));
            }
        }

        self.state = TranscriptState::Done;
        Ok(Some(ProbeEvent::End {
            sequence: end_sequence(end.emitted_samples),
            emitted_samples: end.emitted_samples,
            payload_bytes: end.payload_bytes,
        }))
    }

    /// Returns whether a validated terminal `End` has been delivered.
    #[must_use]
    pub fn is_complete(&self) -> bool {
        self.state == TranscriptState::Done
    }
}

fn end_sequence(emitted_samples: u32) -> u32 {
    emitted_samples.saturating_add(1)
}

impl Drop for ProbeReader {
    fn drop(&mut self) {
        // Dropping before End is an intentional cancel, never a completion.
        self.stream = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn config_requires_explicit_https_endpoint() {
        let tls = super::super::test_support::client_material();
        assert!(ClientConfig::new("https://127.0.0.1:443", tls).is_ok());
        for bad in [
            "http://127.0.0.1:80",
            "127.0.0.1:80",
            "https://",
            "https://has space",
            "https://x/#frag",
        ] {
            let tls = super::super::test_support::client_material();
            assert!(
                ClientConfig::new(bad, tls).is_err(),
                "{bad:?} must be rejected"
            );
        }
    }

    #[test]
    fn u06_lowered_windows_are_bounded() {
        let config = ClientConfig::new(
            "https://localhost:50051",
            super::super::test_support::client_material(),
        )
        .expect("config");
        assert_eq!(config.stream_window(), MAX_STREAM_WINDOW);
        assert_eq!(config.connection_window(), MAX_CONNECTION_WINDOW);

        let lowered = ClientConfig::new(
            "https://localhost:50051",
            super::super::test_support::client_material(),
        )
        .expect("config")
        .with_lowered_windows(MIN_STREAM_WINDOW, MIN_CONNECTION_WINDOW)
        .expect("lowered");
        assert_eq!(lowered.stream_window(), MIN_STREAM_WINDOW);
        assert_eq!(lowered.connection_window(), MIN_CONNECTION_WINDOW);

        for (stream, connection) in [
            (MIN_STREAM_WINDOW - 1, MIN_CONNECTION_WINDOW),
            (MAX_STREAM_WINDOW + 1, MAX_CONNECTION_WINDOW),
            (MIN_STREAM_WINDOW, MIN_CONNECTION_WINDOW - 1),
            (MAX_STREAM_WINDOW, MAX_CONNECTION_WINDOW + 1),
        ] {
            let config = ClientConfig::new(
                "https://localhost:50051",
                super::super::test_support::client_material(),
            )
            .expect("config");
            assert!(config.with_lowered_windows(stream, connection).is_err());
        }
    }

    #[test]
    fn call_timeout_bounds() {
        assert!(absolute_deadline(Duration::ZERO).is_err());
        assert!(absolute_deadline(MAX_CALL_TIMEOUT + Duration::from_millis(1)).is_err());
        assert!(absolute_deadline(Duration::from_millis(1)).is_ok());
        assert!(absolute_deadline(MAX_CALL_TIMEOUT).is_ok());
        let deadline = Instant::now() + Duration::from_secs(1);
        assert!(!remaining(deadline).is_zero());
    }

    #[test]
    fn call_error_mapping_is_typed_and_fixed() {
        assert_eq!(
            CallError::ProtocolViolation(ProtocolViolation::Transcript).domain_code(),
            ErrorCode::IncompleteStream
        );
        assert_eq!(
            CallError::Transport(TransportFailure::Deadline).domain_code(),
            ErrorCode::DeadlineExceeded
        );
        assert_eq!(
            CallError::Transport(TransportFailure::Closed).domain_code(),
            ErrorCode::Cancelled
        );
        assert_eq!(
            CallError::Transport(TransportFailure::Connect).domain_code(),
            ErrorCode::Unavailable
        );
        assert_eq!(
            CallError::Transport(TransportFailure::Status(tonic::Code::PermissionDenied))
                .domain_code(),
            ErrorCode::Forbidden
        );
        assert_eq!(
            CallError::Remote(ServiceError::early(ErrorCode::Forbidden)).domain_code(),
            ErrorCode::Forbidden
        );
        assert!(
            CallError::Remote(ServiceError::early(ErrorCode::Forbidden))
                .as_service_error()
                .is_some()
        );
        assert!(
            CallError::Transport(TransportFailure::Closed)
                .as_service_error()
                .is_none()
        );
    }

    #[test]
    fn u32_error_display_is_fixed_and_secret_free() {
        let error = CallError::Transport(TransportFailure::Status(tonic::Code::Internal));
        assert_eq!(error.to_string(), "transport status failure");
        let remote = CallError::Remote(ServiceError::early(ErrorCode::Forbidden));
        assert_eq!(remote.to_string(), "operation forbidden");
        let violation = CallError::ProtocolViolation(ProtocolViolation::Reply);
        assert_eq!(violation.to_string(), "invalid reply");
    }
}
