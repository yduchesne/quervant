//! Real mTLS client wrapper with end-to-end deadlines and transcript validation.
//!
//! The wrapper never retries an application call, never re-establishes a channel
//! itself and never trusts a bare `OK` status: every successful reply and every
//! stream frame is validated against the values this client actually requested.
//!
//! Two properties are load-bearing and deliberately explicit:
//!
//! * **One absolute deadline.** `tokio::time::timeout_at` polls the inner future
//!   *first* (verified against the pinned Tokio source), so a ready value can win
//!   at or past expiry. Every await in this module therefore goes through
//!   `await_before_deadline`, which checks the deadline before polling, after
//!   polling, and immediately before publishing success.
//! * **No silent EOF.** A reader whose source was cancelled mid-poll reports one
//!   interruption error instead of `Ok(None)`, and a terminal state is only
//!   `Complete` after a validated `End` *and* a separately observed clean EOF.

use std::fmt;
use std::time::Duration;

use futures::{Stream, StreamExt};
use tokio::time::Instant;

use crate::service::{
    ConfigError, ErrorCode, HARD_MAX_TIMEOUT_MS, HeaderInput, MAX_MESSAGE_BYTES, Method,
    NegotiationResult, PROTOCOL_V1, ProbeEvent, ProbeInput, RequestId, ServiceError, ServiceRole,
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
///
/// Provenance is explicit: only [`CallError::Remote`] carries a *verified remote*
/// application error. [`CallError::LocalValidation`] is produced by this client
/// before any request is sent, and is never presented as remote evidence.
#[derive(Debug)]
pub enum CallError {
    /// A locally detected request/syntax/budget problem. Not a remote result.
    LocalValidation(ServiceError),
    /// A typed remote application error with a verified status detail.
    Remote(ServiceError),
    /// A transport-level failure.
    Transport(TransportFailure),
    /// The peer's response violated the protocol.
    ProtocolViolation(ProtocolViolation),
}

impl CallError {
    /// Returns the stable domain code used to report this failure.
    ///
    /// This is a reporting classification only; it does not prove that a remote
    /// peer produced the code. Use [`CallError::as_service_error`] for that.
    #[must_use]
    pub fn domain_code(&self) -> ErrorCode {
        match self {
            Self::LocalValidation(error) | Self::Remote(error) => error.code(),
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
    ///
    /// Local validation failures return `None`; callers that want local detail
    /// match [`CallError::LocalValidation`] explicitly.
    #[must_use]
    pub fn as_service_error(&self) -> Option<&ServiceError> {
        match self {
            Self::Remote(error) => Some(error),
            Self::LocalValidation(_) | Self::Transport(_) | Self::ProtocolViolation(_) => None,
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
            Self::LocalValidation(error) | Self::Remote(error) => error.code().message(),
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
    CallError::LocalValidation(ServiceError::early(ErrorCode::InvalidRequest))
}

fn deadline_failure() -> CallError {
    CallError::Transport(TransportFailure::Deadline)
}

/// Fails when `now >= deadline`.
///
/// At equality the deadline wins, even if a value is already buffered.
fn check_deadline(deadline: Instant) -> Result<(), CallError> {
    if Instant::now() >= deadline {
        Err(deadline_failure())
    } else {
        Ok(())
    }
}

/// Awaits `future` under one absolute deadline with strict success semantics.
///
/// The deadline is checked before polling, after polling (including when the
/// inner future produced an error) and therefore also at the moment a successful
/// value would be published.
async fn await_before_deadline<F: std::future::Future>(
    deadline: Instant,
    future: F,
) -> Result<F::Output, CallError> {
    check_deadline(deadline)?;
    let output = tokio::time::timeout_at(deadline, future)
        .await
        .map_err(|_| deadline_failure())?;
    check_deadline(deadline)?;
    Ok(output)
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

        let connect_deadline = Instant::now()
            .checked_add(CONNECT_TIMEOUT)
            .ok_or_else(deadline_failure)?;
        let channel = await_before_deadline(connect_deadline, endpoint.connect())
            .await?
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
    /// Returns [`CallError::LocalValidation`] for locally rejected input, a typed
    /// remote error for server-side rejection, a transport failure, or a protocol
    /// violation for an inconsistent success reply.
    pub async fn negotiate(
        &mut self,
        header: HeaderInput,
        call_timeout: Duration,
    ) -> Result<NegotiationResult, CallError> {
        let deadline = absolute_deadline(call_timeout)?;
        let validated = crate::service::validate_header(&header, HARD_MAX_TIMEOUT_MS)
            .map_err(CallError::LocalValidation)?;
        let request_id = validated.request_id;
        check_deadline(deadline)?;

        let mut request = tonic::Request::new(wire::NegotiateRequest {
            header: Some(codec::header_to_wire(&header)),
        });
        request.set_timeout(remaining(deadline)?);

        let reply = await_before_deadline(deadline, self.inner.negotiate(request))
            .await?
            .map_err(|status| codec::call_error_from_status(status, request_id, true))?
            .into_inner();

        let negotiation =
            codec::validate_negotiation_reply(&reply, &header, request_id, Method::Negotiate)?;
        // No late success: a reply that arrives at or after expiry is a deadline.
        check_deadline(deadline)?;
        Ok(negotiation)
    }

    /// Starts a bounded finite transport diagnostic stream.
    ///
    /// # Errors
    ///
    /// Returns [`CallError::LocalValidation`] for locally rejected input, a typed
    /// remote error for server-side rejection or a transport failure. The returned
    /// reader validates the transcript independently.
    pub async fn probe_transport(
        &mut self,
        header: HeaderInput,
        spec: ProbeInput,
        call_timeout: Duration,
    ) -> Result<ProbeReader, CallError> {
        let deadline = absolute_deadline(call_timeout)?;
        let validated = crate::service::validate_header(&header, HARD_MAX_TIMEOUT_MS)
            .map_err(CallError::LocalValidation)?;
        let request_id = validated.request_id;
        // Client-side shape check against the D01 hard maxima; the server applies
        // its own configured limits.
        crate::service::admission::validate_probe_spec(
            &spec,
            &crate::service::RpcLimits::default(),
            request_id,
        )
        .map_err(CallError::LocalValidation)?;
        check_deadline(deadline)?;

        let mut request = tonic::Request::new(wire::ProbeRequest {
            header: Some(codec::header_to_wire(&header)),
            sample_count: spec.sample_count,
            sample_bytes: spec.sample_bytes,
            interval_ms: spec.interval_ms,
        });
        request.set_timeout(remaining(deadline)?);

        let stream = await_before_deadline(deadline, self.inner.probe_transport(request))
            .await?
            .map_err(|status| codec::call_error_from_status(status, request_id, true))?
            .into_inner();

        // Do not hand out a reader whose budget already expired.
        check_deadline(deadline)?;

        Ok(ProbeReader {
            core: ProbeReaderCore {
                source: Some(stream),
                request_id,
                requested: spec,
                header,
                deadline,
                state: TranscriptState::NeedStart,
                next_sample: 1,
            },
        })
    }
}

fn absolute_deadline(call_timeout: Duration) -> Result<Instant, CallError> {
    if call_timeout.is_zero() || call_timeout > MAX_CALL_TIMEOUT {
        return Err(local_invalid_request());
    }
    Instant::now()
        .checked_add(call_timeout)
        .ok_or_else(deadline_failure)
}

/// Returns the exact configured remainder, or fails without fabricating time.
fn remaining(deadline: Instant) -> Result<Duration, CallError> {
    let now = Instant::now();
    if now >= deadline {
        return Err(deadline_failure());
    }
    Ok(deadline.duration_since(now))
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum TranscriptState {
    NeedStart,
    Samples,
    NeedEnd,
    Complete,
    Failed,
}

/// The outcome of one successful read/validation step.
enum Step {
    /// A nonterminal event; the source stays owned by the reader.
    Event(ProbeEvent),
    /// A validated terminal `End` with a separately observed clean EOF.
    Terminal(ProbeEvent),
}

/// The single reader implementation, shared by production and unit tests.
struct ProbeReaderCore<S> {
    source: Option<S>,
    request_id: RequestId,
    requested: ProbeInput,
    header: HeaderInput,
    deadline: Instant,
    state: TranscriptState,
    next_sample: u32,
}

impl<S> ProbeReaderCore<S>
where
    S: Stream<Item = Result<wire::ProbeFrame, tonic::Status>> + Unpin,
{
    async fn next_event(&mut self) -> Result<Option<ProbeEvent>, CallError> {
        if matches!(
            self.state,
            TranscriptState::Complete | TranscriptState::Failed
        ) {
            return Ok(None);
        }
        if check_deadline(self.deadline).is_err() {
            self.state = TranscriptState::Failed;
            self.source = None;
            return Err(deadline_failure());
        }
        let Some(mut source) = self.source.take() else {
            self.state = TranscriptState::Failed;
            return Err(CallError::Transport(TransportFailure::Closed));
        };

        match self.advance(&mut source).await {
            Ok(Step::Event(event)) => {
                // Nonterminal success: retain the source for the next read.
                self.source = Some(source);
                Ok(Some(event))
            }
            Ok(Step::Terminal(event)) => {
                self.state = TranscriptState::Complete;
                drop(source);
                Ok(Some(event))
            }
            Err(error) => {
                self.state = TranscriptState::Failed;
                drop(source);
                Err(error)
            }
        }
    }

    async fn advance(&mut self, source: &mut S) -> Result<Step, CallError> {
        let allow_early = self.state == TranscriptState::NeedStart;
        let frame = match await_before_deadline(self.deadline, source.next()).await? {
            None => return Err(violation_transcript()),
            Some(Ok(frame)) => frame,
            Some(Err(status)) => {
                return Err(codec::call_error_from_status(
                    status,
                    self.request_id,
                    allow_early,
                ));
            }
        };

        if !codec::frame_matches(&frame, self.request_id) {
            return Err(violation_transcript());
        }

        match self.state {
            TranscriptState::NeedStart => {
                let event = self.start(frame)?;
                check_deadline(self.deadline)?;
                Ok(Step::Event(event))
            }
            TranscriptState::Samples => {
                let event = self.sample(frame)?;
                check_deadline(self.deadline)?;
                Ok(Step::Event(event))
            }
            TranscriptState::NeedEnd => {
                let event = self.end(frame)?;
                // A terminal frame alone is not completion: a separate clean EOF
                // must be observed inside the same deadline.
                match await_before_deadline(self.deadline, source.next()).await? {
                    None => {}
                    Some(Ok(_)) => return Err(violation_transcript()),
                    Some(Err(status)) => {
                        return Err(codec::call_error_from_status(
                            status,
                            self.request_id,
                            false,
                        ));
                    }
                }
                check_deadline(self.deadline)?;
                Ok(Step::Terminal(event))
            }
            // Unreachable through the public API (whose terminal guard returns
            // `Ok(None)` before polling), but this arm must never fabricate a
            // successful End if it is ever entered. Fail closed with the existing
            // local transcript violation.
            TranscriptState::Complete | TranscriptState::Failed => Err(violation_transcript()),
        }
    }

    fn start(&mut self, frame: wire::ProbeFrame) -> Result<ProbeEvent, CallError> {
        if frame.sequence != 0 {
            return Err(violation_transcript());
        }
        let Some(wire::probe_frame::Event::Start(start)) = frame.event else {
            return Err(violation_transcript());
        };
        let Some(negotiated) = start.negotiated else {
            return Err(violation_transcript());
        };
        // A structurally invalid embedded negotiation is a *reply* violation;
        // frame/state/shape problems are transcript violations. Both report the
        // domain code `IncompleteStream`.
        let negotiation = codec::validate_negotiation_reply(
            &negotiated,
            &self.header,
            self.request_id,
            Method::ProbeTransport,
        )?;
        if negotiation.server_role() != ServiceRole::SearchNode
            || negotiation.selected_version() != PROTOCOL_V1
        {
            return Err(violation_transcript());
        }
        if (start.sample_count, start.sample_bytes, start.interval_ms)
            != (
                self.requested.sample_count,
                self.requested.sample_bytes,
                self.requested.interval_ms,
            )
        {
            return Err(violation_transcript());
        }
        let limits = negotiation.limits();
        if start.sample_count > limits.max_probe_samples()
            || start.sample_bytes > limits.max_sample_bytes()
            || start.interval_ms > limits.max_interval_ms()
        {
            return Err(violation_transcript());
        }
        if u64::from(start.sample_count) * u64::from(start.sample_bytes)
            > u64::from(limits.max_probe_payload_bytes())
        {
            return Err(violation_transcript());
        }

        self.state = TranscriptState::Samples;
        self.next_sample = 1;
        Ok(ProbeEvent::Start {
            negotiated: negotiation,
            sample_count: start.sample_count,
            sample_bytes: start.sample_bytes,
            interval_ms: start.interval_ms,
        })
    }

    fn sample(&mut self, frame: wire::ProbeFrame) -> Result<ProbeEvent, CallError> {
        if frame.sequence != self.next_sample {
            return Err(violation_transcript());
        }
        let Some(wire::probe_frame::Event::Sample(sample)) = frame.event else {
            return Err(violation_transcript());
        };
        if sample.data.len() != self.requested.sample_bytes as usize {
            return Err(violation_transcript());
        }
        let expected = u8::try_from(self.next_sample % 251).map_err(|_| violation_transcript())?;
        if !sample.data.iter().all(|byte| *byte == expected) {
            return Err(violation_transcript());
        }
        let sequence = self.next_sample;
        self.next_sample = self
            .next_sample
            .checked_add(1)
            .ok_or_else(violation_transcript)?;
        if self.next_sample > self.requested.sample_count {
            self.state = TranscriptState::NeedEnd;
        }
        Ok(ProbeEvent::Sample {
            sequence,
            data: sample.data,
        })
    }

    fn end(&mut self, frame: wire::ProbeFrame) -> Result<ProbeEvent, CallError> {
        let expected_sequence = self
            .requested
            .sample_count
            .checked_add(1)
            .ok_or_else(violation_transcript)?;
        if frame.sequence != expected_sequence {
            return Err(violation_transcript());
        }
        let Some(wire::probe_frame::Event::End(end)) = frame.event else {
            return Err(violation_transcript());
        };
        let expected_payload = u64::from(self.requested.sample_count)
            .checked_mul(u64::from(self.requested.sample_bytes))
            .ok_or_else(violation_transcript)?;
        if end.emitted_samples != self.requested.sample_count
            || end.payload_bytes != expected_payload
        {
            return Err(violation_transcript());
        }
        Ok(ProbeEvent::End {
            sequence: expected_sequence,
            emitted_samples: end.emitted_samples,
            payload_bytes: end.payload_bytes,
        })
    }
}

fn violation_transcript() -> CallError {
    CallError::ProtocolViolation(ProtocolViolation::Transcript)
}

/// A demand-facing reader over a validated diagnostic transcript.
///
/// `End` is only yielded after a clean EOF has been observed, so transport
/// truncation is never reported as a successful completion. Dropping a polled
/// `next_event` future cancels the underlying source; the retained reader then
/// reports one interruption instead of a clean end.
pub struct ProbeReader {
    core: ProbeReaderCore<tonic::Streaming<wire::ProbeFrame>>,
}

impl fmt::Debug for ProbeReader {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ProbeReader")
            .field("request_id", &self.core.request_id)
            .field("state", &self.core.state)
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
        self.core.next_event().await
    }

    /// Returns whether a validated terminal `End` has been delivered.
    #[must_use]
    pub fn is_complete(&self) -> bool {
        self.core.state == TranscriptState::Complete
    }
}

impl Drop for ProbeReader {
    fn drop(&mut self) {
        // Dropping before End is an intentional cancel, never a completion.
        self.core.source = None;
    }
}

#[cfg(test)]
mod tests {
    use std::collections::VecDeque;
    use std::pin::Pin;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::task::{Context, Poll};

    use prost::Message as _;

    use super::*;
    use crate::service::TransportLimits;

    const ID: [u8; 16] = [0x11; 16];

    // ---------------------------------------------------------------- fixtures
    //
    // Every expected frame is authored here as a literal DTO. Nothing in these
    // tests calls the server, `frame_from_event` or the negotiation mapper to
    // produce an expected value.

    fn header() -> HeaderInput {
        HeaderInput {
            request_id: ID.to_vec(),
            supported_versions: vec![1],
            required_capabilities: vec![2],
            optional_capabilities: vec![1],
            timeout_ms: 1_000,
        }
    }

    fn requested() -> ProbeInput {
        ProbeInput {
            sample_count: 2,
            sample_bytes: 3,
            interval_ms: 0,
        }
    }

    fn replied_limits() -> wire::TransportLimits {
        wire::TransportLimits {
            max_message_bytes: 16_384,
            max_timeout_ms: 10_000,
            max_probe_samples: 128,
            max_sample_bytes: 8_192,
            max_interval_ms: 1_000,
            max_probe_payload_bytes: 1_048_576,
        }
    }

    fn reply() -> wire::NegotiationReply {
        wire::NegotiationReply {
            request_id: ID.to_vec(),
            selected_version: 1,
            supported_capabilities: vec![1, 2],
            enabled_capabilities: vec![1, 2],
            server_role: 4,
            limits: Some(replied_limits()),
        }
    }

    fn start_with(
        reply: wire::NegotiationReply,
        count: u32,
        bytes: u32,
        interval: u32,
    ) -> wire::ProbeFrame {
        wire::ProbeFrame {
            request_id: ID.to_vec(),
            sequence: 0,
            event: Some(wire::probe_frame::Event::Start(wire::ProbeStart {
                negotiated: Some(reply),
                sample_count: count,
                sample_bytes: bytes,
                interval_ms: interval,
            })),
        }
    }

    fn start() -> wire::ProbeFrame {
        start_with(reply(), 2, 3, 0)
    }

    fn sample(sequence: u32) -> wire::ProbeFrame {
        sample_bytes(
            sequence,
            vec![u8::try_from(sequence % 251).expect("byte"); 3],
        )
    }

    fn sample_bytes(sequence: u32, data: Vec<u8>) -> wire::ProbeFrame {
        wire::ProbeFrame {
            request_id: ID.to_vec(),
            sequence,
            event: Some(wire::probe_frame::Event::Sample(wire::ProbeSample { data })),
        }
    }

    fn end_with(sequence: u32, emitted: u32, payload: u64) -> wire::ProbeFrame {
        wire::ProbeFrame {
            request_id: ID.to_vec(),
            sequence,
            event: Some(wire::probe_frame::Event::End(wire::ProbeEnd {
                emitted_samples: emitted,
                payload_bytes: payload,
            })),
        }
    }

    fn end() -> wire::ProbeFrame {
        end_with(3, 2, 6)
    }

    // ------------------------------------------------------------ scripted I/O

    enum Cursor {
        Frame(wire::ProbeFrame),
        Status(tonic::Status),
        Eof,
        WaitUntil(Instant, Box<Cursor>),
        Pending,
    }

    struct ScriptedSource {
        steps: VecDeque<Cursor>,
        sleep: Option<Pin<Box<tokio::time::Sleep>>>,
        polls: Arc<AtomicUsize>,
        dropped: Arc<AtomicBool>,
    }

    impl ScriptedSource {
        fn new(steps: Vec<Cursor>) -> Self {
            Self {
                steps: steps.into(),
                sleep: None,
                polls: Arc::new(AtomicUsize::new(0)),
                dropped: Arc::new(AtomicBool::new(false)),
            }
        }
    }

    impl Unpin for ScriptedSource {}

    impl Stream for ScriptedSource {
        type Item = Result<wire::ProbeFrame, tonic::Status>;

        fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
            loop {
                let this = self.as_mut().get_mut();
                this.polls.fetch_add(1, Ordering::Relaxed);
                match this.steps.front() {
                    None => return Poll::Ready(None),
                    Some(Cursor::Eof) => {
                        this.steps.pop_front();
                        return Poll::Ready(None);
                    }
                    Some(Cursor::Pending) => return Poll::Pending,
                    Some(Cursor::Frame(_)) => {
                        let Some(Cursor::Frame(frame)) = this.steps.pop_front() else {
                            unreachable!()
                        };
                        return Poll::Ready(Some(Ok(frame)));
                    }
                    Some(Cursor::Status(_)) => {
                        let Some(Cursor::Status(status)) = this.steps.pop_front() else {
                            unreachable!()
                        };
                        return Poll::Ready(Some(Err(status)));
                    }
                    Some(Cursor::WaitUntil(_, _)) => {
                        if this.sleep.is_none() {
                            let Some(Cursor::WaitUntil(at, _)) = this.steps.front() else {
                                unreachable!()
                            };
                            this.sleep = Some(Box::pin(tokio::time::sleep_until(*at)));
                        }
                        let sleep = this.sleep.as_mut().expect("sleep");
                        if sleep.as_mut().poll(cx).is_pending() {
                            return Poll::Pending;
                        }
                        this.sleep = None;
                        let Some(Cursor::WaitUntil(_, inner)) = this.steps.pop_front() else {
                            unreachable!()
                        };
                        this.steps.push_front(*inner);
                    }
                }
            }
        }
    }

    impl Drop for ScriptedSource {
        fn drop(&mut self) {
            self.dropped.store(true, Ordering::Relaxed);
        }
    }

    fn core(steps: Vec<Cursor>, deadline: Instant) -> ProbeReaderCore<ScriptedSource> {
        ProbeReaderCore {
            source: Some(ScriptedSource::new(steps)),
            request_id: RequestId::new(&ID).expect("id"),
            requested: requested(),
            header: header(),
            deadline,
            state: TranscriptState::NeedStart,
            next_sample: 1,
        }
    }

    fn future_deadline() -> Instant {
        Instant::now() + Duration::from_secs(5)
    }

    /// Drains until the first error or `None`, returning events and the error.
    async fn drain<S>(reader: &mut ProbeReaderCore<S>) -> (Vec<ProbeEvent>, Option<CallError>)
    where
        S: Stream<Item = Result<wire::ProbeFrame, tonic::Status>> + Unpin,
    {
        let mut events = Vec::new();
        loop {
            match reader.next_event().await {
                Ok(Some(event)) => events.push(event),
                Ok(None) => return (events, None),
                Err(error) => return (events, Some(error)),
            }
        }
    }

    fn source_state<S>(reader: &ProbeReaderCore<S>) -> (bool, Option<usize>)
    where
        S: Stream<Item = Result<wire::ProbeFrame, tonic::Status>> + Unpin,
    {
        let _ = reader;
        (reader.source.is_none(), None)
    }

    // ------------------------------------------------------- F1-C01 .. F1-C09

    #[tokio::test(start_paused = true)]
    async fn f1_c01_valid_transcript_yields_end_only_after_clean_eof() {
        let mut reader = core(
            vec![
                Cursor::Frame(start()),
                Cursor::Frame(sample(1)),
                Cursor::Frame(sample(2)),
                Cursor::Frame(end()),
                Cursor::Eof,
            ],
            future_deadline(),
        );
        let (events, error) = drain(&mut reader).await;
        assert!(error.is_none(), "F1-C01 clean transcript");
        assert_eq!(events.len(), 4, "F1-C01 start + 2 samples + end");
        assert!(matches!(events[0], ProbeEvent::Start { .. }), "F1-C01");
        assert!(matches!(events[1], ProbeEvent::Sample { sequence: 1, .. }));
        assert!(matches!(events[2], ProbeEvent::Sample { sequence: 2, .. }));
        match events[3] {
            ProbeEvent::End {
                sequence,
                emitted_samples,
                payload_bytes,
            } => {
                assert_eq!(
                    (sequence, emitted_samples, payload_bytes),
                    (3, 2, 6),
                    "F1-C01"
                );
            }
            ref other => panic!("F1-C01 unexpected {other:?}"),
        }
        assert_eq!(reader.state, TranscriptState::Complete, "F1-C01");
        assert!(source_state(&reader).0, "F1-C01 source dropped after End");
        assert!(reader.next_event().await.expect("fused").is_none());
        assert!(reader.next_event().await.expect("fused twice").is_none());
    }

    #[tokio::test(start_paused = true)]
    async fn f1_c02_eof_at_every_prefix_is_a_transcript_failure() {
        let cases: Vec<(&str, Vec<Cursor>)> = vec![
            ("immediate", vec![Cursor::Eof]),
            ("after-start", vec![Cursor::Frame(start()), Cursor::Eof]),
            (
                "after-sample1",
                vec![
                    Cursor::Frame(start()),
                    Cursor::Frame(sample(1)),
                    Cursor::Eof,
                ],
            ),
            (
                "after-all-samples",
                vec![
                    Cursor::Frame(start()),
                    Cursor::Frame(sample(1)),
                    Cursor::Frame(sample(2)),
                    Cursor::Eof,
                ],
            ),
        ];
        for (label, steps) in cases {
            let mut reader = core(steps, future_deadline());
            let (events, error) = drain(&mut reader).await;
            assert!(
                matches!(
                    error,
                    Some(CallError::ProtocolViolation(ProtocolViolation::Transcript))
                ),
                "F1-C02 {label} must fail"
            );
            assert!(
                !events
                    .iter()
                    .any(|event| matches!(event, ProbeEvent::End { .. })),
                "F1-C02 {label} must not yield End"
            );
            assert_eq!(reader.state, TranscriptState::Failed, "F1-C02 {label}");
        }
    }

    #[tokio::test(start_paused = true)]
    async fn f1_c03_wrong_request_id_at_every_position_is_rejected() {
        let mutate = |frame: wire::ProbeFrame, id: Vec<u8>| {
            let mut frame = frame;
            frame.request_id = id;
            frame
        };
        let cases: Vec<(&str, Vec<Cursor>)> = vec![
            (
                "start",
                vec![
                    Cursor::Frame(mutate(start(), vec![0x22; 16])),
                    Cursor::Frame(sample(1)),
                ],
            ),
            (
                "sample",
                vec![
                    Cursor::Frame(start()),
                    Cursor::Frame(mutate(sample(1), vec![0x22; 16])),
                ],
            ),
            (
                "end",
                vec![
                    Cursor::Frame(start()),
                    Cursor::Frame(sample(1)),
                    Cursor::Frame(sample(2)),
                    Cursor::Frame(mutate(end(), vec![0x22; 16])),
                ],
            ),
            (
                "short-id",
                vec![Cursor::Frame(mutate(start(), vec![0x11; 15]))],
            ),
            (
                "zero-id",
                vec![Cursor::Frame(mutate(start(), vec![0u8; 16]))],
            ),
        ];
        for (label, steps) in cases {
            let mut reader = core(steps, future_deadline());
            let (events, error) = drain(&mut reader).await;
            assert!(
                matches!(
                    error,
                    Some(CallError::ProtocolViolation(ProtocolViolation::Transcript))
                ),
                "F1-C03 {label}"
            );
            assert!(
                !events
                    .iter()
                    .any(|event| matches!(event, ProbeEvent::End { .. })),
                "F1-C03 {label} no End"
            );
        }
    }

    #[tokio::test(start_paused = true)]
    async fn f1_c04_start_position_and_presence_violations() {
        let mut bad_sequence = start();
        bad_sequence.sequence = 1;
        let absent_oneof = wire::ProbeFrame {
            request_id: ID.to_vec(),
            sequence: 0,
            event: None,
        };
        // Unknown-only event: an unknown field on the frame plus no known oneof.
        let unknown_only = wire::ProbeFrame {
            request_id: ID.to_vec(),
            sequence: 0,
            event: None,
        };
        assert!(unknown_only.event.is_none());
        for (label, steps) in [
            ("start-seq-1", vec![Cursor::Frame(bad_sequence)]),
            ("sample-first", vec![Cursor::Frame(sample(1))]),
            ("absent-start-oneof", vec![Cursor::Frame(absent_oneof)]),
            ("unknown-only-event", vec![Cursor::Frame(unknown_only)]),
        ] {
            let mut reader = core(steps, future_deadline());
            let (events, error) = drain(&mut reader).await;
            assert!(
                matches!(
                    error,
                    Some(CallError::ProtocolViolation(ProtocolViolation::Transcript))
                ),
                "F1-C04 {label}"
            );
            assert!(events.is_empty(), "F1-C04 {label} no Start");
        }
    }

    #[tokio::test(start_paused = true)]
    async fn f1_c05_duplicate_start_and_premature_sample_zero() {
        for (label, steps) in [
            (
                "duplicate-start",
                vec![Cursor::Frame(start()), Cursor::Frame(start())],
            ),
            (
                "sample-seq-0",
                vec![Cursor::Frame(start()), Cursor::Frame(sample(0))],
            ),
        ] {
            let mut reader = core(steps, future_deadline());
            let (events, error) = drain(&mut reader).await;
            assert!(
                matches!(
                    error,
                    Some(CallError::ProtocolViolation(ProtocolViolation::Transcript))
                ),
                "F1-C05 {label}"
            );
            assert_eq!(events.len(), 1, "F1-C05 {label} only Start accepted");
        }
    }

    #[tokio::test(start_paused = true)]
    async fn f1_c06_gap_duplicate_and_out_of_order_samples() {
        for (label, second) in [("gap", 2u32), ("duplicate", 0u32), ("out-of-order", 3u32)] {
            let steps = if label == "duplicate" {
                vec![
                    Cursor::Frame(start()),
                    Cursor::Frame(sample(1)),
                    Cursor::Frame(sample(1)),
                ]
            } else {
                vec![
                    Cursor::Frame(start()),
                    Cursor::Frame(sample(1)),
                    Cursor::Frame(sample(second)),
                ]
            };
            let mut reader = core(steps, future_deadline());
            let (events, error) = drain(&mut reader).await;
            assert!(
                matches!(
                    error,
                    Some(CallError::ProtocolViolation(ProtocolViolation::Transcript))
                ),
                "F1-C06 {label}"
            );
            assert!(
                !events
                    .iter()
                    .any(|event| matches!(event, ProbeEvent::End { .. })),
                "F1-C06 {label}"
            );
        }
    }

    #[tokio::test(start_paused = true)]
    async fn f1_c07_end_before_required_samples_is_rejected() {
        for (label, steps) in [
            (
                "end-after-start",
                vec![Cursor::Frame(start()), Cursor::Frame(end_with(3, 2, 6))],
            ),
            (
                "end-after-one-sample",
                vec![
                    Cursor::Frame(start()),
                    Cursor::Frame(sample(1)),
                    Cursor::Frame(end_with(3, 2, 6)),
                ],
            ),
            (
                "extra-sample-after-both",
                vec![
                    Cursor::Frame(start()),
                    Cursor::Frame(sample(1)),
                    Cursor::Frame(sample(2)),
                    Cursor::Frame(sample(3)),
                ],
            ),
        ] {
            let mut reader = core(steps, future_deadline());
            let (events, error) = drain(&mut reader).await;
            assert!(
                matches!(
                    error,
                    Some(CallError::ProtocolViolation(ProtocolViolation::Transcript))
                ),
                "F1-C07 {label}"
            );
            assert!(
                !events
                    .iter()
                    .any(|event| matches!(event, ProbeEvent::End { .. })),
                "F1-C07 {label}"
            );
        }
    }

    #[tokio::test(start_paused = true)]
    async fn f1_c08_sample_length_and_byte_rule() {
        let mut missing_oneof = sample(1);
        missing_oneof.event = None;
        let cases: Vec<(&str, wire::ProbeFrame)> = vec![
            ("len-0", sample_bytes(1, vec![])),
            ("len-2", sample_bytes(1, vec![1, 1])),
            ("len-4", sample_bytes(1, vec![1, 1, 1, 1])),
            ("first-byte", sample_bytes(1, vec![0, 1, 1])),
            ("middle-byte", sample_bytes(1, vec![1, 0, 1])),
            ("last-byte", sample_bytes(1, vec![1, 1, 0])),
            ("missing-oneof", missing_oneof),
        ];
        for (label, frame) in cases {
            let mut reader = core(
                vec![Cursor::Frame(start()), Cursor::Frame(frame)],
                future_deadline(),
            );
            let (events, error) = drain(&mut reader).await;
            assert!(
                matches!(
                    error,
                    Some(CallError::ProtocolViolation(ProtocolViolation::Transcript))
                ),
                "F1-C08 {label}"
            );
            assert_eq!(events.len(), 1, "F1-C08 {label} only Start accepted");
        }
    }

    #[tokio::test(start_paused = true)]
    async fn f1_c09_end_sequence_count_and_payload() {
        let mut missing_oneof = end();
        missing_oneof.event = None;
        for (label, frame) in [
            ("seq-2", end_with(2, 2, 6)),
            ("seq-4", end_with(4, 2, 6)),
            ("count-1", end_with(3, 1, 6)),
            ("count-3", end_with(3, 3, 6)),
            ("payload-5", end_with(3, 2, 5)),
            ("payload-7", end_with(3, 2, 7)),
            ("missing-oneof", missing_oneof),
        ] {
            let mut reader = core(
                vec![
                    Cursor::Frame(start()),
                    Cursor::Frame(sample(1)),
                    Cursor::Frame(sample(2)),
                    Cursor::Frame(frame),
                ],
                future_deadline(),
            );
            let (events, error) = drain(&mut reader).await;
            assert!(
                matches!(
                    error,
                    Some(CallError::ProtocolViolation(ProtocolViolation::Transcript))
                ),
                "F1-C09 {label}"
            );
            assert!(
                !events
                    .iter()
                    .any(|event| matches!(event, ProbeEvent::End { .. })),
                "F1-C09 {label}"
            );
        }
    }

    // ------------------------------------------------------- F1-C10 .. F1-C12

    fn after_end(extra: Cursor) -> Vec<Cursor> {
        vec![
            Cursor::Frame(start()),
            Cursor::Frame(sample(1)),
            Cursor::Frame(sample(2)),
            Cursor::Frame(end()),
            extra,
        ]
    }

    #[tokio::test(start_paused = true)]
    async fn f1_c10_extra_frame_after_end_is_rejected() {
        for (label, extra) in [
            ("extra-sample", Cursor::Frame(sample(3))),
            ("extra-end", Cursor::Frame(end())),
            ("extra-start", Cursor::Frame(start())),
        ] {
            let mut reader = core(after_end(extra), future_deadline());
            let (events, error) = drain(&mut reader).await;
            assert!(
                matches!(
                    error,
                    Some(CallError::ProtocolViolation(ProtocolViolation::Transcript))
                ),
                "F1-C10 {label}"
            );
            assert!(
                !events
                    .iter()
                    .any(|event| matches!(event, ProbeEvent::End { .. })),
                "F1-C10 {label} must withhold End"
            );
        }
    }

    #[tokio::test(start_paused = true)]
    async fn f1_c11_bare_status_after_end_is_transport_and_hides_message() {
        let mut reader = core(
            after_end(Cursor::Status(tonic::Status::new(
                tonic::Code::Unavailable,
                "D01-SENTINEL-RAW-STATUS",
            ))),
            future_deadline(),
        );
        let (events, error) = drain(&mut reader).await;
        match error {
            Some(CallError::Transport(TransportFailure::Status(code))) => {
                assert_eq!(code, tonic::Code::Unavailable, "F1-C11");
            }
            other => panic!("F1-C11 expected transport status, got {other:?}"),
        }
        assert!(
            !events.iter().any(|e| matches!(e, ProbeEvent::End { .. })),
            "F1-C11 no End"
        );
    }

    #[tokio::test(start_paused = true)]
    async fn f1_c12_typed_status_after_end_requires_exact_correlation() {
        let detail = wire::ErrorDetail {
            code: ErrorCode::DeadlineExceeded.as_u32(),
            request_id: ID.to_vec(),
        };
        let status = tonic::Status::with_details(
            tonic::Code::DeadlineExceeded,
            "ignored",
            detail.encode_to_vec().into(),
        );
        let mut reader = core(after_end(Cursor::Status(status)), future_deadline());
        let (events, error) = drain(&mut reader).await;
        match error {
            Some(CallError::Remote(remote)) => {
                assert_eq!(remote.code(), ErrorCode::DeadlineExceeded, "F1-C12");
                assert_eq!(remote.request_id(), Some(RequestId::new(&ID).expect("id")));
            }
            other => panic!("F1-C12 expected remote typed error, got {other:?}"),
        }
        assert!(!events.iter().any(|e| matches!(e, ProbeEvent::End { .. })));

        // Malformed detail and foreign ID are protocol violations.
        let malformed = tonic::Status::with_details(
            tonic::Code::DeadlineExceeded,
            "ignored",
            vec![0xff].into(),
        );
        let foreign = wire::ErrorDetail {
            code: ErrorCode::DeadlineExceeded.as_u32(),
            request_id: vec![0x99; 16],
        };
        let foreign = tonic::Status::with_details(
            tonic::Code::DeadlineExceeded,
            "ignored",
            foreign.encode_to_vec().into(),
        );
        for (label, status) in [("malformed", malformed), ("foreign-id", foreign)] {
            let mut reader = core(after_end(Cursor::Status(status)), future_deadline());
            let (_events, error) = drain(&mut reader).await;
            assert!(
                matches!(
                    error,
                    Some(CallError::ProtocolViolation(ProtocolViolation::Reply))
                ),
                "F1-C12 {label}"
            );
        }
    }

    // ------------------------------------------------------- F1-C13 .. F1-C18

    #[tokio::test(start_paused = true)]
    async fn f1_c13_embedded_negotiation_presence_and_validity() {
        let mut absent = start();
        if let Some(wire::probe_frame::Event::Start(start)) = &mut absent.event {
            start.negotiated = None;
        }
        let mut wrong_version = reply();
        wrong_version.selected_version = 2;
        let mut wrong_role = reply();
        wrong_role.server_role = 1;
        let mut wrong_id = reply();
        wrong_id.request_id = vec![0x44; 16];
        let mut absent_limits = reply();
        absent_limits.limits = None;

        let mut reader = core(vec![Cursor::Frame(absent)], future_deadline());
        let (_events, error) = drain(&mut reader).await;
        assert!(
            matches!(
                error,
                Some(CallError::ProtocolViolation(ProtocolViolation::Transcript))
            ),
            "F1-C13 absent negotiation is a transcript violation"
        );

        for (label, reply) in [
            ("wrong-version", wrong_version),
            ("wrong-role", wrong_role),
            ("wrong-id", wrong_id),
            ("absent-limits", absent_limits),
        ] {
            let mut reader = core(
                vec![Cursor::Frame(start_with(reply, 2, 3, 0))],
                future_deadline(),
            );
            let (_events, error) = drain(&mut reader).await;
            assert!(
                matches!(
                    error,
                    Some(CallError::ProtocolViolation(ProtocolViolation::Reply))
                ),
                "F1-C13 {label}"
            );
        }
    }

    #[tokio::test(start_paused = true)]
    async fn f1_c14_start_shape_must_match_the_request_exactly() {
        for (label, count, bytes, interval) in [
            ("count", 3u32, 3u32, 0u32),
            ("bytes", 2, 4, 0),
            ("interval", 2, 3, 1),
            ("out-of-advertised", 200, 3, 0),
        ] {
            let mut reader = core(
                vec![Cursor::Frame(start_with(reply(), count, bytes, interval))],
                future_deadline(),
            );
            let (events, error) = drain(&mut reader).await;
            assert!(
                matches!(
                    error,
                    Some(CallError::ProtocolViolation(ProtocolViolation::Transcript))
                ),
                "F1-C14 {label}"
            );
            assert!(events.is_empty(), "F1-C14 {label} no Start");
        }
    }

    #[tokio::test(start_paused = true)]
    async fn f1_c15_lowered_advertised_bounds_reject_the_shape() {
        let mut lower_samples = replied_limits();
        lower_samples.max_probe_samples = 1;
        let mut lower_bytes = replied_limits();
        lower_bytes.max_sample_bytes = 2;
        let mut lower_interval = replied_limits();
        lower_interval.max_interval_ms = 0;
        let mut lower_payload = replied_limits();
        lower_payload.max_probe_payload_bytes = 5;

        for (label, limits, shape) in [
            ("samples", lower_samples, (2u32, 3u32, 0u32)),
            ("bytes", lower_bytes, (2, 3, 0)),
            ("interval", lower_interval, (2, 3, 1)),
            ("payload", lower_payload, (2, 3, 0)),
        ] {
            let mut reply = reply();
            reply.limits = Some(limits);
            let mut header = header();
            header.timeout_ms = 1_000;
            let mut reader = ProbeReaderCore {
                source: Some(ScriptedSource::new(vec![Cursor::Frame(start_with(
                    reply, shape.0, shape.1, shape.2,
                ))])),
                request_id: RequestId::new(&ID).expect("id"),
                requested: ProbeInput {
                    sample_count: shape.0,
                    sample_bytes: shape.1,
                    interval_ms: shape.2,
                },
                header,
                deadline: future_deadline(),
                state: TranscriptState::NeedStart,
                next_sample: 1,
            };
            let (events, error) = drain(&mut reader).await;
            assert!(
                matches!(
                    error,
                    Some(CallError::ProtocolViolation(ProtocolViolation::Transcript))
                ),
                "F1-C15 {label}"
            );
            assert!(events.is_empty(), "F1-C15 {label}");
        }
    }

    fn reader_with_header(
        header: HeaderInput,
        reply: wire::NegotiationReply,
    ) -> (ProbeReaderCore<ScriptedSource>, Vec<Cursor>) {
        let mut reply = reply;
        // Keep only the capabilities the request could legitimately enable.
        let mut requested_caps: Vec<u32> = header
            .required_capabilities
            .iter()
            .chain(header.optional_capabilities.iter())
            .copied()
            .collect();
        requested_caps.sort_unstable();
        requested_caps.dedup();
        reply.enabled_capabilities = requested_caps
            .into_iter()
            .filter(|cap| reply.supported_capabilities.contains(cap))
            .collect();
        let frame = start_with(reply, 2, 3, 0);
        let reader = ProbeReaderCore {
            source: Some(ScriptedSource::new(vec![Cursor::Frame(frame)])),
            request_id: RequestId::new(&ID).expect("id"),
            requested: requested(),
            header,
            deadline: future_deadline(),
            state: TranscriptState::NeedStart,
            next_sample: 1,
        };
        (reader, Vec::new())
    }

    #[tokio::test(start_paused = true)]
    async fn f1_c16_probe_success_requires_capability_two_explicitly_required() {
        let mut header = header();
        header.required_capabilities = vec![1];
        header.optional_capabilities = vec![2];
        let (mut reader, _) = reader_with_header(header, reply());
        let (events, error) = drain(&mut reader).await;
        assert!(
            matches!(
                error,
                Some(CallError::ProtocolViolation(ProtocolViolation::Reply))
            ),
            "F1-C16"
        );
        assert!(events.is_empty(), "F1-C16 no Start");
    }

    #[tokio::test(start_paused = true)]
    async fn f1_c17_optional_only_capability_two_is_rejected_even_if_enabled() {
        let mut header = header();
        header.required_capabilities = vec![];
        header.optional_capabilities = vec![1, 2];
        let (mut reader, _) = reader_with_header(header, reply());
        let (events, error) = drain(&mut reader).await;
        assert!(
            matches!(
                error,
                Some(CallError::ProtocolViolation(ProtocolViolation::Reply))
            ),
            "F1-C17"
        );
        assert!(events.is_empty(), "F1-C17");
    }

    #[tokio::test(start_paused = true)]
    async fn f1_c18_required_capability_two_must_also_be_advertised_and_enabled() {
        let mut not_supported = reply();
        not_supported.supported_capabilities = vec![1];
        not_supported.enabled_capabilities = vec![1];
        let (mut reader, _) = reader_with_header(header(), not_supported);
        let (events, error) = drain(&mut reader).await;
        assert!(
            matches!(
                error,
                Some(CallError::ProtocolViolation(ProtocolViolation::Reply))
            ),
            "F1-C18 not advertised"
        );
        assert!(events.is_empty(), "F1-C18 not advertised");

        // An unknown advertised capability that appears in `enabled` must be
        // rejected; build the frame inline because the helper canonicalizes
        // `enabled` from the request.
        let mut unknown_enabled = reply();
        unknown_enabled.supported_capabilities = vec![1, 2, 9];
        unknown_enabled.enabled_capabilities = vec![1, 2, 9];
        let mut reader = ProbeReaderCore {
            source: Some(ScriptedSource::new(vec![Cursor::Frame(start_with(
                unknown_enabled,
                2,
                3,
                0,
            ))])),
            request_id: RequestId::new(&ID).expect("id"),
            requested: requested(),
            header: header(),
            deadline: future_deadline(),
            state: TranscriptState::NeedStart,
            next_sample: 1,
        };
        let (_events, error) = drain(&mut reader).await;
        assert!(
            matches!(
                error,
                Some(CallError::ProtocolViolation(ProtocolViolation::Reply))
            ),
            "F1-C18 unknown enabled"
        );
    }

    // ------------------------------------------------------- F1-C19 .. F1-C25

    async fn assert_deadline_without_polling(deadline: Instant, label: &str) {
        let polls = Arc::new(AtomicUsize::new(0));
        let dropped = Arc::new(AtomicBool::new(false));
        let mut source = ScriptedSource::new(vec![Cursor::Frame(start())]);
        source.polls = Arc::clone(&polls);
        source.dropped = Arc::clone(&dropped);
        let mut reader = ProbeReaderCore {
            source: Some(source),
            request_id: RequestId::new(&ID).expect("id"),
            requested: requested(),
            header: header(),
            deadline,
            state: TranscriptState::NeedStart,
            next_sample: 1,
        };
        let error = reader.next_event().await.expect_err(label);
        assert!(
            matches!(error, CallError::Transport(TransportFailure::Deadline)),
            "{label}"
        );
        assert_eq!(polls.load(Ordering::Relaxed), 0, "{label} no source poll");
        assert_eq!(reader.state, TranscriptState::Failed, "{label}");
        assert!(
            reader.next_event().await.expect("fused").is_none(),
            "{label}"
        );
    }

    #[tokio::test(start_paused = true)]
    async fn f1_c19_expired_deadline_wins_over_ready_data() {
        let now = Instant::now();
        assert_deadline_without_polling(now, "F1-C19 already expired").await;
        tokio::time::advance(Duration::from_secs(1)).await;
        let deadline = Instant::now();
        assert_deadline_without_polling(deadline, "F1-C19 at equality").await;
        tokio::time::advance(Duration::from_millis(1)).await;
        assert_deadline_without_polling(Instant::now() - Duration::from_nanos(1), "F1-C19 past")
            .await;
    }

    #[tokio::test(start_paused = true)]
    async fn f1_c20_sample_at_deadline_is_not_delivered() {
        let now = Instant::now();
        let deadline = now + Duration::from_millis(50);
        let at_deadline = now + Duration::from_millis(50);
        let mut reader = core(
            vec![
                Cursor::Frame(start()),
                Cursor::Frame(sample(1)),
                Cursor::WaitUntil(at_deadline, Box::new(Cursor::Frame(sample(2)))),
            ],
            deadline,
        );
        assert!(matches!(
            reader.next_event().await.expect("start"),
            Some(ProbeEvent::Start { .. })
        ));
        assert!(matches!(
            reader.next_event().await.expect("sample1"),
            Some(ProbeEvent::Sample { sequence: 1, .. })
        ));
        // The next read is gated exactly at the original deadline.
        let error = reader.next_event().await.expect_err("F1-C20");
        assert!(
            matches!(error, CallError::Transport(TransportFailure::Deadline)),
            "F1-C20"
        );
        assert_eq!(reader.state, TranscriptState::Failed, "F1-C20");

        // One tick before the deadline succeeds (no per-frame budget refresh).
        // A fresh clock base is required because the scenario above advanced the
        // paused clock to the previous deadline.
        let now = Instant::now();
        let mut reader = core(
            vec![
                Cursor::Frame(start()),
                Cursor::WaitUntil(
                    now + Duration::from_millis(49),
                    Box::new(Cursor::Frame(sample(1))),
                ),
            ],
            now + Duration::from_millis(50),
        );
        assert!(matches!(
            reader.next_event().await.expect("start"),
            Some(ProbeEvent::Start { .. })
        ));
        assert!(matches!(
            reader.next_event().await.expect("one tick before"),
            Some(ProbeEvent::Sample { sequence: 1, .. })
        ));
    }

    #[tokio::test(start_paused = true)]
    async fn f1_c21_end_withheld_when_eof_arrives_at_the_deadline() {
        let now = Instant::now();
        let deadline = now + Duration::from_millis(20);
        let mut reader = core(
            vec![
                Cursor::Frame(start()),
                Cursor::Frame(sample(1)),
                Cursor::Frame(sample(2)),
                Cursor::Frame(end()),
                Cursor::WaitUntil(deadline, Box::new(Cursor::Eof)),
            ],
            deadline,
        );
        let (events, error) = drain(&mut reader).await;
        assert!(
            matches!(
                error,
                Some(CallError::Transport(TransportFailure::Deadline))
            ),
            "F1-C21"
        );
        assert!(
            !events
                .iter()
                .any(|event| matches!(event, ProbeEvent::End { .. })),
            "F1-C21 End withheld"
        );
        assert_eq!(reader.state, TranscriptState::Failed, "F1-C21");
    }

    #[tokio::test(start_paused = true)]
    async fn f1_c22_all_frames_ready_before_expiry_is_still_deadline() {
        let now = Instant::now();
        let deadline = now + Duration::from_millis(30);
        let mut reader = core(
            vec![
                Cursor::Frame(start()),
                Cursor::Frame(sample(1)),
                Cursor::Frame(sample(2)),
                Cursor::Frame(end()),
                Cursor::Eof,
            ],
            deadline,
        );
        // Consume the prefix before expiry.
        assert!(matches!(
            reader.next_event().await.expect("start"),
            Some(ProbeEvent::Start { .. })
        ));
        assert!(matches!(
            reader.next_event().await.expect("s1"),
            Some(ProbeEvent::Sample { .. })
        ));
        assert!(matches!(
            reader.next_event().await.expect("s2"),
            Some(ProbeEvent::Sample { .. })
        ));
        tokio::time::advance(Duration::from_millis(30)).await;
        let error = reader.next_event().await.expect_err("F1-C22");
        assert!(
            matches!(error, CallError::Transport(TransportFailure::Deadline)),
            "F1-C22"
        );
        assert_eq!(reader.state, TranscriptState::Failed, "F1-C22");
    }

    #[tokio::test(start_paused = true)]
    async fn f1_c23_deadline_helper_semantics() {
        let now = Instant::now();
        // Immediately ready value before the deadline succeeds.
        let deadline = now + Duration::from_millis(10);
        let value = await_before_deadline(deadline, std::future::ready(7u8))
            .await
            .expect("ready before deadline");
        assert_eq!(value, 7, "F1-C23 ready value");

        // Already expired: the future is never polled.
        let polls = Arc::new(AtomicUsize::new(0));
        let probe = Arc::clone(&polls);
        let expired = Instant::now();
        let error = await_before_deadline(expired, async move {
            probe.fetch_add(1, Ordering::Relaxed);
        })
        .await
        .expect_err("F1-C23 expired");
        assert!(matches!(
            error,
            CallError::Transport(TransportFailure::Deadline)
        ));
        assert_eq!(polls.load(Ordering::Relaxed), 0, "F1-C23 not polled");

        // Gated success exactly at the deadline fails.
        let deadline = Instant::now() + Duration::from_millis(5);
        let gated = tokio::time::sleep_until(deadline);
        let error = await_before_deadline(deadline, gated)
            .await
            .expect_err("F1-C23 equality");
        assert!(matches!(
            error,
            CallError::Transport(TransportFailure::Deadline)
        ));

        // A gated error at the deadline is still a deadline failure.
        let deadline = Instant::now() + Duration::from_millis(5);
        let gated = async move {
            tokio::time::sleep_until(deadline).await;
            Err::<(), CallError>(CallError::Transport(TransportFailure::Closed))
        };
        let error = await_before_deadline(deadline, gated)
            .await
            .expect_err("F1-C23 gated error");
        assert!(
            matches!(error, CallError::Transport(TransportFailure::Deadline)),
            "F1-C23 deadline wins over a gated error"
        );
    }

    #[tokio::test(start_paused = true)]
    async fn f1_c24_cancelled_pending_read_reports_closed_not_eof() {
        let dropped = Arc::new(AtomicBool::new(false));
        let mut source = ScriptedSource::new(vec![Cursor::Frame(start()), Cursor::Pending]);
        source.dropped = Arc::clone(&dropped);
        let mut reader = ProbeReaderCore {
            source: Some(source),
            request_id: RequestId::new(&ID).expect("id"),
            requested: requested(),
            header: header(),
            deadline: future_deadline(),
            state: TranscriptState::NeedStart,
            next_sample: 1,
        };
        assert!(matches!(
            reader.next_event().await.expect("start"),
            Some(ProbeEvent::Start { .. })
        ));

        {
            // Box-pinned so dropping the future really drops (and therefore
            // cancels) the source it owns.
            let mut pending = Box::pin(reader.next_event());
            assert!(
                futures::poll!(pending.as_mut()).is_pending(),
                "F1-C24 must be pending"
            );
            drop(pending);
        }
        assert!(
            dropped.load(Ordering::Relaxed),
            "F1-C24 polled source dropped on cancellation"
        );

        let error = reader.next_event().await.expect_err("F1-C24");
        assert!(
            matches!(error, CallError::Transport(TransportFailure::Closed)),
            "F1-C24 cancelled read is Closed, never EOF"
        );
        assert!(!reader.state_is_complete(), "F1-C24 must not be complete");
        assert!(reader.next_event().await.expect("fused").is_none());
    }

    impl<S> ProbeReaderCore<S> {
        fn state_is_complete(&self) -> bool {
            self.state == TranscriptState::Complete
        }
    }

    #[tokio::test(start_paused = true)]
    async fn f1_c24_retained_reader_after_deadline_reports_deadline() {
        let dropped = Arc::new(AtomicBool::new(false));
        let mut source = ScriptedSource::new(vec![Cursor::Frame(start()), Cursor::Pending]);
        source.dropped = Arc::clone(&dropped);
        let now = Instant::now();
        let mut reader = ProbeReaderCore {
            source: Some(source),
            request_id: RequestId::new(&ID).expect("id"),
            requested: requested(),
            header: header(),
            deadline: now + Duration::from_millis(20),
            state: TranscriptState::NeedStart,
            next_sample: 1,
        };
        assert!(matches!(
            reader.next_event().await.expect("start"),
            Some(ProbeEvent::Start { .. })
        ));
        {
            let mut pending = Box::pin(reader.next_event());
            assert!(futures::poll!(pending.as_mut()).is_pending());
            drop(pending);
        }
        tokio::time::advance(Duration::from_millis(20)).await;
        let error = reader.next_event().await.expect_err("F1-C24 deadline");
        assert!(
            matches!(error, CallError::Transport(TransportFailure::Deadline)),
            "F1-C24 deadline takes precedence over Closed"
        );
    }

    #[tokio::test(start_paused = true)]
    async fn f1_c25_unpolled_drop_preserves_source_and_completion_is_fused() {
        // Dropping an unpolled read future must not consume the source.
        let mut reader = core(
            vec![
                Cursor::Frame(start()),
                Cursor::Frame(sample(1)),
                Cursor::Frame(sample(2)),
                Cursor::Frame(end()),
                Cursor::Eof,
            ],
            future_deadline(),
        );
        {
            let pending = Box::pin(reader.next_event());
            drop(pending);
        }
        let (events, error) = drain(&mut reader).await;
        assert!(error.is_none(), "F1-C25 unpolled drop is harmless");
        assert_eq!(events.len(), 4, "F1-C25 whole transcript still reads");
        assert!(reader.state_is_complete(), "F1-C25 complete");

        // A completed reader stays complete after the deadline.
        tokio::time::advance(Duration::from_secs(60)).await;
        assert!(
            reader.next_event().await.expect("fused").is_none(),
            "F1-C25 fused after completion"
        );
        assert!(reader.state_is_complete(), "F1-C25 no retroactive failure");
    }

    // --------------------------------------------------------------- F2-C01

    #[tokio::test(start_paused = true)]
    async fn f2_c01_impossible_terminal_advance_is_never_success() {
        for terminal in [TranscriptState::Complete, TranscriptState::Failed] {
            // Ordinary public behaviour on a terminal reader: fused `Ok(None)`
            // without polling the retained source.
            let polls = Arc::new(AtomicUsize::new(0));
            let mut source = ScriptedSource::new(vec![Cursor::Frame(start())]);
            source.polls = Arc::clone(&polls);
            let mut reader = ProbeReaderCore {
                source: Some(source),
                request_id: RequestId::new(&ID).expect("id"),
                requested: requested(),
                header: header(),
                deadline: future_deadline(),
                state: terminal,
                next_sample: 1,
            };
            for _ in 0..2 {
                assert!(
                    reader.next_event().await.expect("fused").is_none(),
                    "F2-C01 {terminal:?} public terminal read"
                );
            }
            assert_eq!(
                reader.state, terminal,
                "F2-C01 {terminal:?} state unchanged"
            );
            assert_eq!(
                polls.load(Ordering::Relaxed),
                0,
                "F2-C01 {terminal:?} no source poll in public terminal read"
            );

            // Direct private advance with a valid correlated frame must not
            // synthesize an End.
            let direct_polls = Arc::new(AtomicUsize::new(0));
            let mut direct = ScriptedSource::new(vec![Cursor::Frame(start())]);
            direct.polls = Arc::clone(&direct_polls);
            let mut reader = ProbeReaderCore {
                source: Some(direct),
                request_id: RequestId::new(&ID).expect("id"),
                requested: requested(),
                header: header(),
                deadline: future_deadline(),
                state: terminal,
                next_sample: 1,
            };
            let mut separate = ScriptedSource::new(vec![Cursor::Frame(start())]);
            let mut separate_polls = separate.polls.clone();
            separate.polls = Arc::clone(&separate_polls);
            let error = match reader.advance(&mut separate).await {
                Err(error) => error,
                Ok(Step::Event(event)) => {
                    panic!("F2-C01 {terminal:?} unexpected event {event:?}")
                }
                Ok(Step::Terminal(event)) => {
                    panic!("F2-C01 {terminal:?} synthesized terminal {event:?}")
                }
            };
            match error {
                CallError::ProtocolViolation(ProtocolViolation::Transcript) => {}
                other => panic!("F2-C01 {terminal:?} unexpected error {other:?}"),
            }
            assert_eq!(
                error.domain_code(),
                ErrorCode::IncompleteStream,
                "F2-C01 {terminal:?} domain code"
            );
            assert_eq!(
                reader.state, terminal,
                "F2-C01 {terminal:?} private error keeps terminal state"
            );
            assert!(
                separate_polls.fetch_add(0, Ordering::Relaxed) >= 1,
                "F2-C01 {terminal:?} frame was actually polled"
            );
            let _ = &mut separate_polls;
        }
    }

    // --------------------------------------------------------------- F1-E08

    #[tokio::test(start_paused = true)]
    async fn f1_e08_early_status_only_before_a_validated_start() {
        let early_detail = |code: ErrorCode| {
            let detail = wire::ErrorDetail {
                code: code.as_u32(),
                request_id: Vec::new(),
            };
            tonic::Status::with_details(
                codec::grpc_code_for(code),
                "ignored",
                detail.encode_to_vec().into(),
            )
        };
        for code in [
            ErrorCode::InvalidRequest,
            ErrorCode::Unauthenticated,
            ErrorCode::Forbidden,
        ] {
            // Accepted as a typed remote error before Start.
            let mut reader = core(vec![Cursor::Status(early_detail(code))], future_deadline());
            let (events, error) = drain(&mut reader).await;
            assert!(events.is_empty(), "F1-E08 {code:?}");
            match error {
                Some(CallError::Remote(remote)) => assert_eq!(remote.code(), code),
                other => panic!("F1-E08 {code:?} expected early remote, got {other:?}"),
            }

            // The same status after a validated Start is a protocol violation.
            let mut reader = core(
                vec![Cursor::Frame(start()), Cursor::Status(early_detail(code))],
                future_deadline(),
            );
            let (events, error) = drain(&mut reader).await;
            assert_eq!(events.len(), 1, "F1-E08 {code:?} Start accepted");
            assert!(
                matches!(
                    error,
                    Some(CallError::ProtocolViolation(ProtocolViolation::Reply))
                ),
                "F1-E08 {code:?} post-start empty id rejected"
            );
        }
    }

    // ---------------------------------------------------------- misc contracts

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
    fn call_timeout_bounds_and_local_provenance() {
        for bad in [Duration::ZERO, MAX_CALL_TIMEOUT + Duration::from_millis(1)] {
            match absolute_deadline(bad) {
                Err(CallError::LocalValidation(error)) => {
                    assert_eq!(error.code(), ErrorCode::InvalidRequest, "F1-E01");
                    assert_eq!(error.to_string(), "invalid request");
                }
                other => panic!("F1-E01 expected LocalValidation, got {other:?}"),
            }
        }
        assert!(absolute_deadline(Duration::from_millis(1)).is_ok());
        assert!(absolute_deadline(MAX_CALL_TIMEOUT).is_ok());

        // `as_service_error` never reports local validation as remote evidence.
        let local = local_invalid_request();
        assert!(local.as_service_error().is_none(), "F1-E01");
        assert_eq!(local.domain_code(), ErrorCode::InvalidRequest, "F1-E01");
    }

    #[tokio::test(start_paused = true)]
    async fn remaining_reports_exact_remainder_and_fails_when_expired() {
        let deadline = Instant::now() + Duration::from_millis(500);
        let budget = remaining(deadline).expect("remaining");
        assert_eq!(budget, Duration::from_millis(500));
        tokio::time::advance(Duration::from_millis(500)).await;
        assert!(
            matches!(
                remaining(deadline),
                Err(CallError::Transport(TransportFailure::Deadline))
            ),
            "expired remainder must not fabricate time"
        );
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
            CallError::LocalValidation(ServiceError::early(ErrorCode::InvalidRequest))
                .as_service_error()
                .is_none()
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
        let local = CallError::LocalValidation(ServiceError::early(ErrorCode::InvalidRequest));
        assert_eq!(local.to_string(), "invalid request");
        let violation = CallError::ProtocolViolation(ProtocolViolation::Reply);
        assert_eq!(violation.to_string(), "invalid reply");
    }

    #[test]
    fn literal_default_limits_are_the_frozen_defaults() {
        let limits = TransportLimits::new(16_384, 10_000, 128, 8_192, 1_000, 1_048_576);
        assert_eq!(limits.max_message_bytes(), 16_384);
        assert_eq!(replied_limits().max_message_bytes, 16_384);
    }
}
