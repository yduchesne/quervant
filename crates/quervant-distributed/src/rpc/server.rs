//! The real Tonic mTLS server transport and its composition root.
//!
//! Only the generated `InternalNodeControlServer` is registered. There is no
//! plaintext variant, no reflection or health service and no public endpoint.

use std::fmt;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll};
use std::time::Duration;

use futures::Stream;
use prost::Message;
use tokio::net::TcpListener;
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;
use tonic::{Request, Response, Status};

use crate::service::admission::{AuthenticatedPeer, MAX_CHAIN_CERTS, MAX_LEAF_DER_BYTES};
use crate::service::{
    ConfigError, ErrorCode, FoundationService, HeaderInput, InternalControlService,
    MAX_MESSAGE_BYTES, Method, PeerBinding, ProbeEvent, ResultStream, RpcLimits, ServiceError,
    ServiceResult, ServiceRole, ServiceStats, ServiceStatsSnapshot,
};

use super::codec;
use super::incoming::BoundedIncoming;
use super::tls::ServerTlsMaterial;
use super::wire;

/// Bounded wait for cooperative producer drain during shutdown.
pub(crate) const SHUTDOWN_WAIT: Duration = Duration::from_secs(5);
const HANDLER_TIMEOUT: Duration = Duration::from_secs(12);
const MAX_CONCURRENT_STREAMS: u32 = 8;
const STREAM_WINDOW: u32 = 65_536;
const CONNECTION_WINDOW: u32 = 262_144;
const HEADER_LIST_SIZE: u32 = 8_192;
const MAX_FRAME_SIZE: u32 = 16_384;
const KEEPALIVE_INTERVAL: Duration = Duration::from_secs(20);
const KEEPALIVE_TIMEOUT: Duration = Duration::from_secs(5);
const MAX_CONNECTION_AGE: Duration = Duration::from_secs(60);
const MAX_CONNECTION_AGE_GRACE: Duration = Duration::from_secs(2);

/// A server configuration error detected before any listener is served.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum StartupError {
    /// The limits or peer bindings violate the configuration contract.
    Config(ConfigError),
    /// The TLS material could not be turned into a usable TLS configuration.
    Tls,
}

impl fmt::Display for StartupError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::Config(error) => {
                return write!(formatter, "invalid server configuration: {error}");
            }
            Self::Tls => "invalid TLS configuration",
        })
    }
}

impl std::error::Error for StartupError {}

impl From<ConfigError> for StartupError {
    fn from(value: ConfigError) -> Self {
        Self::Config(value)
    }
}

/// A server runtime failure. No message text is retained.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ServerError {
    /// The TLS configuration was rejected when the transport was built.
    Tls,
    /// The transport failed or exited unexpectedly.
    Transport,
    /// Admitted diagnostic producers or connections did not drain within the
    /// bounded wait.
    DrainTimeout,
    /// The service lifecycle could not prove a checked close/tracker drain.
    Lifecycle,
}

impl fmt::Display for ServerError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::Tls => "invalid TLS configuration",
            Self::Transport => "transport failure",
            Self::DrainTimeout => "shutdown drain timeout",
            Self::Lifecycle => "service lifecycle failure",
        })
    }
}

impl std::error::Error for ServerError {}

/// Validated server configuration.
pub struct ServerConfig {
    tls: ServerTlsMaterial,
    bindings: Vec<PeerBinding>,
    limits: RpcLimits,
}

impl ServerConfig {
    /// Validates and freezes the server configuration.
    ///
    /// # Errors
    ///
    /// Returns [`ConfigError`] when the limits or bindings are invalid.
    pub fn new(
        tls: ServerTlsMaterial,
        bindings: Vec<PeerBinding>,
        limits: RpcLimits,
    ) -> Result<Self, ConfigError> {
        limits.validate()?;
        if bindings.is_empty() {
            return Err(ConfigError::NoPeerBindings);
        }
        Ok(Self {
            tls,
            bindings,
            limits,
        })
    }

    /// Returns the configured limits.
    #[must_use]
    pub fn limits(&self) -> RpcLimits {
        self.limits
    }
}

impl fmt::Debug for ServerConfig {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ServerConfig")
            .field("tls", &self.tls)
            .field("bindings", &self.bindings.len())
            .field("limits", &self.limits)
            .finish()
    }
}

/// A clonable, read-only diagnostic handle.
#[derive(Clone)]
pub struct ServiceStatsHandle(Arc<ServiceStats>);

impl ServiceStatsHandle {
    /// Returns a snapshot of the bounded diagnostic counters.
    #[must_use]
    pub fn snapshot(&self) -> ServiceStatsSnapshot {
        self.0.snapshot()
    }
}

impl fmt::Debug for ServiceStatsHandle {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_tuple("ServiceStatsHandle")
            .field(&self.0.snapshot())
            .finish()
    }
}

/// A prepared server. No network binding happens here.
pub struct RpcServer {
    service: Arc<FoundationService>,
    /// Fully configured Tonic server whose TLS acceptor was built eagerly.
    builder: tonic::transport::Server,
    limits: RpcLimits,
    stats: Arc<ServiceStats>,
}

impl fmt::Debug for RpcServer {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("RpcServer")
            .field("limits", &self.limits)
            .field("stats", &self.stats.snapshot())
            .finish_non_exhaustive()
    }
}

impl RpcServer {
    /// Validates configuration and prepares the transport.
    ///
    /// This is the definitive prepared boundary: the Tonic TLS acceptor is built
    /// here, so malformed certificate/key/root material fails before the caller
    /// binds a listener. Peer chain/validity/usages/SAN are still verified by the
    /// TLS library during the real handshake.
    ///
    /// # Errors
    ///
    /// Returns [`StartupError::Tls`] when the operator TLS material cannot build
    /// a usable acceptor, or [`StartupError::Config`] for invalid limits/bindings.
    pub fn new(config: ServerConfig) -> Result<Self, StartupError> {
        let service = FoundationService::new(config.limits, config.bindings)?;
        let stats = service.stats_handle();
        let builder = tonic::transport::Server::builder()
            .tls_config(config.tls.server_tls_config())
            .map_err(|_| StartupError::Tls)?
            .accept_http1(false)
            .max_concurrent_streams(Some(MAX_CONCURRENT_STREAMS))
            .concurrency_limit_per_connection(MAX_CONCURRENT_STREAMS as usize)
            .load_shed(true)
            .http2_adaptive_window(Some(false))
            .initial_stream_window_size(Some(STREAM_WINDOW))
            .initial_connection_window_size(Some(CONNECTION_WINDOW))
            .http2_max_header_list_size(Some(HEADER_LIST_SIZE))
            .max_frame_size(Some(MAX_FRAME_SIZE))
            .http2_keepalive_interval(Some(KEEPALIVE_INTERVAL))
            .http2_keepalive_timeout(Some(KEEPALIVE_TIMEOUT))
            .max_connection_age(MAX_CONNECTION_AGE)
            .max_connection_age_grace(MAX_CONNECTION_AGE_GRACE)
            .timeout(HANDLER_TIMEOUT);
        Ok(Self {
            service,
            builder,
            limits: config.limits,
            stats,
        })
    }

    /// Returns a clonable read-only diagnostic handle.
    #[must_use]
    pub fn stats_handle(&self) -> ServiceStatsHandle {
        ServiceStatsHandle(Arc::clone(&self.stats))
    }

    /// Returns the configured limits.
    #[must_use]
    pub fn limits(&self) -> RpcLimits {
        self.limits
    }

    /// Serves until the shutdown token is cancelled and work has drained.
    ///
    /// Shutdown is cooperative and bounded: service admission/registration is
    /// closed first, then one absolute five-second budget covers both the Tonic
    /// transport drain and the tracked-producer drain. `Ok` is returned only when
    /// the transport succeeded, the service close was checked and the tracker was
    /// observed idle before the deadline. A timeout is a typed failure because it
    /// does not prove that Tonic's internal connection tasks ended; the caller
    /// must then tear down the owning runtime/process.
    ///
    /// # Errors
    ///
    /// Returns a typed [`ServerError`] for a transport failure, an unexpected
    /// transport exit, a lifecycle failure or a bounded drain timeout.
    pub async fn serve(
        self,
        listener: TcpListener,
        shutdown: CancellationToken,
    ) -> Result<(), ServerError> {
        // The transport token is internal: only this orchestration (and its drop
        // guard) may cancel it, and only after the service close attempt. Handing
        // the caller's token straight to Tonic would make the ordering between
        // incoming termination and closing the registration lock ambiguous.
        let internal_stop = CancellationToken::new();
        let _guard = ShutdownOnDrop {
            service: Arc::clone(&self.service),
            stop: internal_stop.clone(),
        };

        let incoming = BoundedIncoming::new(
            listener,
            self.limits.max_connections(),
            internal_stop.clone(),
            Arc::clone(&self.stats),
        );

        let adapter = ControlAdapter {
            service: Arc::clone(&self.service),
        };
        let control = wire::internal_node_control_server::InternalNodeControlServer::new(adapter)
            .max_decoding_message_size(MAX_MESSAGE_BYTES)
            .max_encoding_message_size(MAX_MESSAGE_BYTES);

        let mut builder = self.builder;
        let router = builder.add_service(control);
        let drain_signal = {
            let stop = internal_stop.clone();
            async move { stop.cancelled().await }
        };
        let mut serving =
            std::pin::pin!(router.serve_with_incoming_shutdown(incoming, drain_signal));

        let initial = tokio::select! {
            biased;
            () = shutdown.cancelled() => Initial::ShutdownRequested,
            result = serving.as_mut() => Initial::UnexpectedExit(result),
        };

        // The budget starts when shutdown (or an unexpected exit) is observed.
        let deadline = match Instant::now().checked_add(SHUTDOWN_WAIT) {
            Some(deadline) => deadline,
            None => {
                let _ = self.service.close_checked();
                internal_stop.cancel();
                return Err(ServerError::DrainTimeout);
            }
        };

        let close_failed = self.service.close_checked().is_err();
        // Only after the close attempt may the transport be told to drain.
        internal_stop.cancel();

        let unexpected_exit = matches!(initial, Initial::UnexpectedExit(_));
        let transport: Pin<
            Box<dyn Future<Output = Result<(), tonic::transport::Error>> + Send + '_>,
        > = match initial {
            Initial::ShutdownRequested => Box::pin(serving.as_mut()),
            Initial::UnexpectedExit(result) => Box::pin(std::future::ready(result)),
        };

        finish_drain(
            deadline,
            transport,
            self.service.wait_for_producers(),
            unexpected_exit,
            close_failed,
        )
        .await
    }
}

/// How the serving future first completed.
enum Initial {
    /// The caller's shutdown token fired.
    ShutdownRequested,
    /// The transport future returned on its own.
    UnexpectedExit(Result<(), tonic::transport::Error>),
}

/// Awaits `future` under one absolute deadline with strict success semantics.
///
/// The deadline is checked before polling and after polling, so an already-ready
/// inner future cannot win at or past expiry.
async fn await_drain_before<F: Future>(
    deadline: Instant,
    future: F,
) -> Result<F::Output, ServerError> {
    if Instant::now() >= deadline {
        return Err(ServerError::DrainTimeout);
    }
    let output = tokio::time::timeout_at(deadline, future)
        .await
        .map_err(|_| ServerError::DrainTimeout)?;
    if Instant::now() >= deadline {
        return Err(ServerError::DrainTimeout);
    }
    Ok(output)
}

/// The single bounded drain decision used by the real server and its unit tests.
///
/// Both stages share one absolute deadline. Error precedence: expired budget ->
/// `DrainTimeout`; unprovable lifecycle before expiry -> `Lifecycle`; otherwise an
/// unexpected exit or failed transport -> `Transport`; only a requested shutdown
/// with both proven drains before the deadline is `Ok`.
async fn finish_drain<T, Tr>(
    deadline: Instant,
    transport: T,
    tracker: Tr,
    unexpected_exit: bool,
    close_failed: bool,
) -> Result<(), ServerError>
where
    T: Future<Output = Result<(), tonic::transport::Error>>,
    Tr: Future<Output = ServiceResult<()>>,
{
    let transport_result = await_drain_before(deadline, transport).await?;
    let tracker_result = await_drain_before(deadline, tracker).await?;
    if close_failed || tracker_result.is_err() {
        return Err(ServerError::Lifecycle);
    }
    if unexpected_exit || transport_result.is_err() {
        return Err(ServerError::Transport);
    }
    if Instant::now() >= deadline {
        return Err(ServerError::DrainTimeout);
    }
    Ok(())
}

/// Closes application admission and signals transport cancellation on any exit.
///
/// This is a best-effort RAII backstop for an aborted/dropped `serve` future. It
/// spawns nothing and awaits nothing, so it cannot claim cooperative transport or
/// tracker drain; only the checked `serve` path proves that.
struct ShutdownOnDrop {
    service: Arc<FoundationService>,
    stop: CancellationToken,
}

impl Drop for ShutdownOnDrop {
    fn drop(&mut self) {
        let _ = self.service.close_checked();
        self.stop.cancel();
    }
}

fn record(
    method: Method,
    role: Option<ServiceRole>,
    outcome: &'static str,
    request_id: Option<crate::service::RequestId>,
) {
    let correlation = request_id
        .map(crate::service::RequestId::to_hex)
        .unwrap_or_default();
    tracing::debug!(
        method = method.as_str(),
        role = role.map_or(0, ServiceRole::as_u32),
        outcome,
        request_id = %correlation,
        "internal control call"
    );
}

fn status(error: ServiceError) -> Status {
    codec::status_from_error(&error)
}

fn invalid_request_status() -> Status {
    status(ServiceError::invalid_request())
}

fn unauthenticated_status() -> Status {
    status(ServiceError::early(ErrorCode::Unauthenticated))
}

/// Extracts the first peer certificate from the verified TLS session.
///
/// The certificate chain comes from the TLS session itself; no request metadata
/// or body field can influence it.
fn peer_leaf(request: &Request<impl Sized>) -> Result<Option<Vec<u8>>, Status> {
    let Some(chain) = request.peer_certs() else {
        return Ok(None);
    };
    if chain.is_empty() || chain.len() > MAX_CHAIN_CERTS {
        return Err(unauthenticated_status());
    }
    let leaf = chain[0].as_ref();
    if leaf.is_empty() || leaf.len() > MAX_LEAF_DER_BYTES {
        return Err(unauthenticated_status());
    }
    Ok(Some(leaf.to_vec()))
}

fn grpc_timeout(metadata: &tonic::metadata::MetadataMap) -> Result<Option<String>, Status> {
    let mut values = metadata.get_all("grpc-timeout").iter();
    let Some(value) = values.next() else {
        return Ok(None);
    };
    if values.next().is_some() {
        return Err(invalid_request_status());
    }
    value
        .to_str()
        .map(|text| Some(text.to_owned()))
        .map_err(|_| invalid_request_status())
}

#[derive(Clone)]
struct ControlAdapter {
    service: Arc<FoundationService>,
}

impl ControlAdapter {
    fn authenticate(
        &self,
        request: &Request<impl Sized>,
        method: Method,
    ) -> Result<AuthenticatedPeer, Status> {
        let leaf = peer_leaf(request)?;
        let admission = self.service.admission();
        let peer = admission.authenticate(leaf.as_deref()).map_err(status)?;
        admission.authorize(&peer, method).map_err(status)?;
        Ok(peer)
    }

    fn validate(
        &self,
        header: Option<wire::CallHeader>,
    ) -> Result<(HeaderInput, crate::service::ValidatedHeader), Status> {
        let Some(header) = header else {
            return Err(invalid_request_status());
        };
        let input = codec::header_from_wire(header);
        let validated = crate::service::validate_header(
            &input,
            self.service.admission().limits().max_timeout_ms(),
        )
        .map_err(status)?;
        Ok((input, validated))
    }
}

/// Maps domain frames to wire frames and owns the terminal source lifetime.
///
/// On a mapping error, a source error or a clean EOF the source is taken and
/// dropped immediately, so a finished stream never retains the producer. Exactly
/// one terminal trace is emitted per stream (including an early outer drop).
struct FrameStream {
    inner: Option<ResultStream<ProbeEvent>>,
    request_id: crate::service::RequestId,
    role: ServiceRole,
    done: bool,
    samples: u32,
    payload: u64,
}

impl FrameStream {
    fn new(
        inner: ResultStream<ProbeEvent>,
        request_id: crate::service::RequestId,
        role: ServiceRole,
    ) -> Self {
        Self {
            inner: Some(inner),
            request_id,
            role,
            done: false,
            samples: 0,
            payload: 0,
        }
    }

    /// Finalizes once: drops the source and emits the single terminal trace.
    fn terminal(&mut self, outcome: &'static str) {
        if self.done {
            return;
        }
        self.done = true;
        self.inner = None;
        trace_terminal(
            self.request_id,
            self.role,
            outcome,
            self.samples,
            self.payload,
        );
    }
}

impl Stream for FrameStream {
    type Item = Result<wire::ProbeFrame, Status>;

    fn poll_next(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        let this = self.get_mut();
        if this.done {
            return Poll::Ready(None);
        }
        let Some(inner) = this.inner.as_mut() else {
            this.terminal("eof");
            return Poll::Ready(None);
        };
        match inner.as_mut().poll_next(cx) {
            Poll::Ready(Some(Ok(event))) => {
                let frame = codec::frame_from_event(this.request_id, event);
                if frame.encoded_len() > MAX_MESSAGE_BYTES {
                    this.terminal("frame_too_large");
                    return Poll::Ready(Some(Err(status(ServiceError::new(
                        ErrorCode::Internal,
                        Some(this.request_id),
                    )))));
                }
                // Count only frames that actually left the adapter.
                match &frame.event {
                    Some(wire::probe_frame::Event::Sample(_)) => {
                        match this.samples.checked_add(1) {
                            Some(samples) => this.samples = samples,
                            None => {
                                this.terminal("error");
                                return Poll::Ready(Some(Err(status(ServiceError::new(
                                    ErrorCode::Internal,
                                    Some(this.request_id),
                                )))));
                            }
                        }
                    }
                    Some(wire::probe_frame::Event::End(end)) => this.payload = end.payload_bytes,
                    _ => {}
                }
                Poll::Ready(Some(Ok(frame)))
            }
            Poll::Ready(Some(Err(error))) => {
                this.terminal("error");
                Poll::Ready(Some(Err(status(error))))
            }
            Poll::Ready(None) => {
                this.terminal("eof");
                Poll::Ready(None)
            }
            Poll::Pending => Poll::Pending,
        }
    }
}

impl Drop for FrameStream {
    fn drop(&mut self) {
        self.terminal("dropped");
    }
}

fn trace_terminal(
    request_id: crate::service::RequestId,
    role: ServiceRole,
    outcome: &'static str,
    samples: u32,
    payload: u64,
) {
    tracing::debug!(
        method = Method::ProbeTransport.as_str(),
        role = role.as_u32(),
        outcome,
        request_id = %request_id,
        samples,
        payload_bytes = payload,
        "probe stream terminated"
    );
}

#[tonic::async_trait]
impl wire::internal_node_control_server::InternalNodeControl for ControlAdapter {
    type ProbeTransportStream =
        Pin<Box<dyn Stream<Item = Result<wire::ProbeFrame, Status>> + Send + 'static>>;

    async fn negotiate(
        &self,
        request: Request<wire::NegotiateRequest>,
    ) -> Result<Response<wire::NegotiationReply>, Status> {
        // Authentication/authorization precede application metadata extraction so
        // an unauthenticated or forbidden caller cannot reach app-level parsing.
        let peer = self.authenticate(&request, Method::Negotiate)?;
        let role = peer.principal().role();
        let timeout_header = grpc_timeout(request.metadata())?;
        let message = request.into_inner();
        let (input, validated) = self.validate(message.header)?;
        let _ = &input;

        let context = self
            .service
            .admission()
            .admit_negotiate(peer, &validated, timeout_header.as_deref())
            .map_err(status)?;
        let request_id = context.request_id();

        match self.service.negotiate(context) {
            Ok(result) => {
                let reply = codec::negotiation_to_wire(&result);
                if reply.encoded_len() > MAX_MESSAGE_BYTES {
                    record(Method::Negotiate, Some(role), "too_large", Some(request_id));
                    return Err(status(ServiceError::new(
                        ErrorCode::Internal,
                        Some(request_id),
                    )));
                }
                record(Method::Negotiate, Some(role), "ok", Some(request_id));
                Ok(Response::new(reply))
            }
            Err(error) => {
                record(Method::Negotiate, Some(role), "error", Some(request_id));
                Err(status(error))
            }
        }
    }

    async fn probe_transport(
        &self,
        request: Request<wire::ProbeRequest>,
    ) -> Result<Response<Self::ProbeTransportStream>, Status> {
        let peer = self.authenticate(&request, Method::ProbeTransport)?;
        let role = peer.principal().role();
        let timeout_header = grpc_timeout(request.metadata())?;
        let message = request.into_inner();
        let probe = codec::probe_input_from_wire(&message);
        let (_input, validated) = self.validate(message.header)?;
        let request_id = validated.request_id;

        let admission = self.service.admission();
        let admitted = admission
            .admit_probe(peer, &validated, &probe, timeout_header.as_deref())
            .map_err(status);
        let (context, spec) = match admitted {
            Ok(admitted) => admitted,
            Err(status) => {
                record(
                    Method::ProbeTransport,
                    Some(role),
                    "rejected",
                    Some(request_id),
                );
                return Err(status);
            }
        };

        match self.service.probe_transport(context, spec) {
            Ok(stream) => {
                record(
                    Method::ProbeTransport,
                    Some(role),
                    "streaming",
                    Some(request_id),
                );
                Ok(Response::new(Box::pin(FrameStream::new(
                    stream, request_id, role,
                ))))
            }
            Err(error) => {
                record(
                    Method::ProbeTransport,
                    Some(role),
                    "error",
                    Some(request_id),
                );
                Err(codec::status_from_error(&error))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::service::admission::RpcLimits as _RpcLimitsReexport;
    use crate::service::types::ProbeInput;
    use crate::service::{
        FoundationService, PeerBinding, ProbeInput as ProbeInputAlias, RequestId, RpcLimits,
    };
    use futures::StreamExt;
    use sha2::{Digest, Sha256};

    const ID: [u8; 16] = [0x33; 16];

    fn id() -> RequestId {
        RequestId::new(&ID).expect("id")
    }

    fn sha_of(data: &[u8]) -> [u8; 32] {
        let digest = Sha256::digest(data);
        let mut out = [0u8; 32];
        out.copy_from_slice(digest.as_slice());
        out
    }

    /// A real Tonic transport error, produced by rejected TLS material.
    fn transport_error() -> tonic::transport::Error {
        use tonic::transport::{Identity, ServerTlsConfig};
        match tonic::transport::Server::builder().tls_config(
            ServerTlsConfig::new().identity(Identity::from_pem(b"not-a-pem", b"not-a-pem")),
        ) {
            Err(error) => error,
            Ok(_) => panic!("invalid identity must be rejected"),
        }
    }

    // ------------------------------------------------------- F1-S01 .. F1-S05

    #[tokio::test(start_paused = true)]
    async fn f1_s01_both_drains_before_the_deadline_succeed() {
        let deadline = Instant::now() + SHUTDOWN_WAIT;
        let result = finish_drain(
            deadline,
            std::future::ready(Ok(())),
            std::future::ready(Ok(())),
            false,
            false,
        )
        .await;
        assert!(result.is_ok(), "F1-S01 expected Ok, got {result:?}");
    }

    #[tokio::test(start_paused = true)]
    async fn f1_s02_transport_that_never_drains_hits_the_drain_timeout() {
        let deadline = Instant::now() + SHUTDOWN_WAIT;
        let result = finish_drain(
            deadline,
            std::future::pending::<Result<(), tonic::transport::Error>>(),
            std::future::ready(Ok(())),
            false,
            false,
        )
        .await;
        assert!(
            matches!(result, Err(ServerError::DrainTimeout)),
            "F1-S02 expected DrainTimeout, got {result:?}"
        );
    }

    #[tokio::test(start_paused = true)]
    async fn f1_s03_one_budget_covers_transport_and_tracker() {
        // Transport drains at 4s, tracker would take until 6s: the original 5s
        // deadline still applies, so no fresh budget is granted.
        let deadline = Instant::now() + SHUTDOWN_WAIT;
        let transport = async {
            tokio::time::sleep(Duration::from_secs(4)).await;
            Ok(())
        };
        let tracker = async {
            tokio::time::sleep(Duration::from_secs(6)).await;
            Ok(())
        };
        let result = finish_drain(deadline, transport, tracker, false, false).await;
        assert!(
            matches!(result, Err(ServerError::DrainTimeout)),
            "F1-S03 expected DrainTimeout, got {result:?}"
        );

        // Companion: transport at 2s and tracker 2s later (4s total) both fit.
        let deadline = Instant::now() + SHUTDOWN_WAIT;
        let transport = async {
            tokio::time::sleep(Duration::from_secs(2)).await;
            Ok(())
        };
        let tracker = async {
            tokio::time::sleep(Duration::from_secs(2)).await;
            Ok(())
        };
        let result = finish_drain(deadline, transport, tracker, false, false).await;
        assert!(
            result.is_ok(),
            "F1-S03 companion expected Ok, got {result:?}"
        );
    }

    #[tokio::test(start_paused = true)]
    async fn f1_s04_ready_at_exactly_the_deadline_is_still_a_timeout() {
        let deadline = Instant::now() + SHUTDOWN_WAIT;
        let transport = async move {
            tokio::time::sleep_until(deadline).await;
            Ok(())
        };
        let result = finish_drain(
            deadline,
            transport,
            std::future::ready(Ok(())),
            false,
            false,
        )
        .await;
        assert!(
            matches!(result, Err(ServerError::DrainTimeout)),
            "F1-S04 transport at deadline, got {result:?}"
        );

        let deadline = Instant::now() + SHUTDOWN_WAIT;
        let tracker = async move {
            tokio::time::sleep_until(deadline).await;
            Ok(())
        };
        let result =
            finish_drain(deadline, std::future::ready(Ok(())), tracker, false, false).await;
        assert!(
            matches!(result, Err(ServerError::DrainTimeout)),
            "F1-S04 tracker at deadline, got {result:?}"
        );
    }

    #[tokio::test(start_paused = true)]
    async fn f1_s05_transport_failure_and_unexpected_exit_are_not_success() {
        let deadline = Instant::now() + SHUTDOWN_WAIT;
        let result = finish_drain(
            deadline,
            std::future::ready(Err(transport_error())),
            std::future::ready(Ok(())),
            false,
            false,
        )
        .await;
        assert!(
            matches!(result, Err(ServerError::Transport)),
            "F1-S05 transport error, got {result:?}"
        );

        let deadline = Instant::now() + SHUTDOWN_WAIT;
        let result = finish_drain(
            deadline,
            std::future::ready(Ok(())),
            std::future::ready(Ok(())),
            true,
            false,
        )
        .await;
        assert!(
            matches!(result, Err(ServerError::Transport)),
            "F1-S05 unexpected clean exit, got {result:?}"
        );

        // Transport error plus a tracker that misses the deadline is DrainTimeout.
        let deadline = Instant::now() + SHUTDOWN_WAIT;
        let result = finish_drain(
            deadline,
            std::future::ready(Err(transport_error())),
            std::future::pending::<ServiceResult<()>>(),
            false,
            false,
        )
        .await;
        assert!(
            matches!(result, Err(ServerError::DrainTimeout)),
            "F1-S05 timeout precedence, got {result:?}"
        );
    }

    #[tokio::test(start_paused = true)]
    async fn f1_s06_unprovable_lifecycle_is_a_lifecycle_failure() {
        let deadline = Instant::now() + SHUTDOWN_WAIT;
        // Checked close failed, drains otherwise fine.
        let result = finish_drain(
            deadline,
            std::future::ready(Ok(())),
            std::future::ready(Ok(())),
            false,
            true,
        )
        .await;
        assert!(
            matches!(result, Err(ServerError::Lifecycle)),
            "F1-S06 close failure, got {result:?}"
        );

        // Tracker wait itself failed.
        let deadline = Instant::now() + SHUTDOWN_WAIT;
        let result = finish_drain(
            deadline,
            std::future::ready(Ok(())),
            std::future::ready(Err(ServiceError::early(ErrorCode::Internal))),
            false,
            false,
        )
        .await;
        assert!(
            matches!(result, Err(ServerError::Lifecycle)),
            "F1-S06 tracker failure, got {result:?}"
        );
    }

    // ------------------------------------------------------------- F1-S08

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

    fn probe_request() -> (crate::service::ValidatedHeader, ProbeInput) {
        (
            crate::service::ValidatedHeader {
                request_id: id(),
                supported_versions: vec![1],
                required_capabilities: vec![2],
                optional_capabilities: vec![],
                timeout_ms: 9_000,
            },
            ProbeInput {
                sample_count: 64,
                sample_bytes: 2,
                interval_ms: 1_000,
            },
        )
    }

    #[tokio::test]
    async fn f1_s08_guard_drop_closes_admission_and_drains_active_work() {
        let service = probe_service();
        let peer = service
            .admission()
            .registry()
            .authenticate_leaf(b"leaf")
            .expect("enrolled");
        let (header, spec) = probe_request();
        let (context, probe_spec) = service
            .admission()
            .admit_probe(peer, &header, &spec, None)
            .expect("admitted");
        let stream = <FoundationService as InternalControlService>::probe_transport(
            service.as_ref(),
            context,
            probe_spec,
        )
        .expect("stream");
        // The producer runs as a tracked task; let it start before observing.
        tokio::task::yield_now().await;
        assert_eq!(
            service.stats().active_producers(),
            1,
            "F1-S08 producer live"
        );

        // RAII backstop drop: closes admission and cancels its own token.
        drop(ShutdownOnDrop {
            service: Arc::clone(&service),
            stop: CancellationToken::new(),
        });

        // New registration is refused.
        let peer = service
            .admission()
            .registry()
            .authenticate_leaf(b"leaf")
            .expect("enrolled");
        let refused = service.admission().admit_probe(peer, &header, &spec, None);
        assert_eq!(
            refused.err().map(|error| error.code()),
            Some(ErrorCode::Unavailable),
            "F1-S08 no new registration"
        );

        // Bounded tracker wait proves the producer released its permits.
        tokio::time::timeout(SHUTDOWN_WAIT, service.wait_for_producers())
            .await
            .expect("F1-S08 tracker drain within the bound")
            .expect("F1-S08 checked tracker");
        assert_eq!(service.stats().active_producers(), 0, "F1-S08");
        assert_eq!(service.stats().active_work(), 0, "F1-S08");
        drop(stream);
    }

    // ------------------------------------------------------------- F1-S10

    fn domain_stream(events: Vec<ServiceResult<ProbeEvent>>) -> ResultStream<ProbeEvent> {
        Box::pin(futures::stream::iter(events))
    }

    fn probe_start() -> ProbeEvent {
        ProbeEvent::Start {
            negotiated: crate::service::NegotiationResult::new(
                id(),
                1,
                vec![1, 2],
                vec![1, 2],
                ServiceRole::SearchNode,
                crate::service::TransportLimits::new(16_384, 10_000, 128, 8_192, 1_000, 1_048_576),
            ),
            sample_count: 1,
            sample_bytes: 3,
            interval_ms: 0,
        }
    }

    #[tokio::test]
    async fn f1_s10_frame_stream_fuses_and_drops_the_source_on_terminal() {
        // Clean transcript: one sample then End.
        let mut frames = FrameStream::new(
            domain_stream(vec![
                Ok(probe_start()),
                Ok(ProbeEvent::Sample {
                    sequence: 1,
                    data: vec![1, 1, 1],
                }),
                Ok(ProbeEvent::End {
                    sequence: 2,
                    emitted_samples: 1,
                    payload_bytes: 3,
                }),
            ]),
            id(),
            ServiceRole::Coordinator,
        );
        assert!(matches!(
            frames.next().await.expect("item").expect("start"),
            wire::ProbeFrame {
                event: Some(wire::probe_frame::Event::Start(_)),
                ..
            }
        ));
        assert!(matches!(
            frames.next().await.expect("item").expect("sample"),
            wire::ProbeFrame {
                event: Some(wire::probe_frame::Event::Sample(_)),
                ..
            }
        ));
        assert!(matches!(
            frames.next().await.expect("item").expect("end"),
            wire::ProbeFrame {
                event: Some(wire::probe_frame::Event::End(_)),
                ..
            }
        ));
        assert!(frames.next().await.is_none(), "F1-S10 clean EOF");
        assert_eq!(frames.samples, 1, "F1-S10 aggregate samples");
        assert_eq!(frames.payload, 3, "F1-S10 aggregate payload");
        assert!(frames.inner.is_none(), "F1-S10 source released");
        assert!(frames.next().await.is_none(), "F1-S10 fused");

        // Source error: one error, source released, then None.
        let mut frames = FrameStream::new(
            domain_stream(vec![
                Ok(probe_start()),
                Err(ServiceError::new(ErrorCode::Internal, Some(id()))),
            ]),
            id(),
            ServiceRole::Coordinator,
        );
        assert!(frames.next().await.expect("item").is_ok());
        let error = frames.next().await.expect("item").expect_err("error");
        assert_eq!(error.code(), tonic::Code::Internal, "F1-S10 error status");
        assert!(frames.inner.is_none(), "F1-S10 source released on error");
        assert!(frames.next().await.is_none(), "F1-S10 fused after error");

        // Oversized frame at the isolated mapper seam: fixed Internal, dropped.
        let mut frames = FrameStream::new(
            domain_stream(vec![Ok(ProbeEvent::Sample {
                sequence: 1,
                data: vec![7u8; 16_390],
            })]),
            id(),
            ServiceRole::Coordinator,
        );
        let error = frames.next().await.expect("item").expect_err("too large");
        assert_eq!(error.code(), tonic::Code::Internal, "F1-S10 oversized");
        assert!(frames.inner.is_none(), "F1-S10 source released");
        assert!(
            frames.next().await.is_none(),
            "F1-S10 fused after oversized"
        );

        // Early outer drop emits one terminal outcome and releases the source.
        let mut frames = FrameStream::new(
            domain_stream(vec![Ok(probe_start())]),
            id(),
            ServiceRole::Coordinator,
        );
        assert!(frames.next().await.expect("item").is_ok());
        drop(frames);
    }

    #[test]
    fn probe_input_alias_matches_the_domain_type() {
        let input: ProbeInputAlias = ProbeInput {
            sample_count: 1,
            sample_bytes: 1,
            interval_ms: 0,
        };
        assert_eq!(input.sample_count, 1);
        let _ = _RpcLimitsReexport::default();
    }
}
