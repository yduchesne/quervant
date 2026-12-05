//! The real Tonic mTLS server transport and its composition root.
//!
//! Only the generated `InternalNodeControlServer` is registered. There is no
//! plaintext variant, no reflection or health service and no public endpoint.

use std::fmt;
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll};
use std::time::Duration;

use futures::Stream;
use prost::Message;
use tokio::net::TcpListener;
use tokio_util::sync::CancellationToken;
use tonic::transport::ServerTlsConfig;
use tonic::{Request, Response, Status};

use crate::service::admission::{AuthenticatedPeer, MAX_CHAIN_CERTS, MAX_LEAF_DER_BYTES};
use crate::service::{
    ConfigError, ErrorCode, FoundationService, HeaderInput, InternalControlService,
    MAX_MESSAGE_BYTES, Method, PeerBinding, ProbeEvent, ResultStream, RpcLimits, ServiceError,
    ServiceRole, ServiceStats, ServiceStatsSnapshot,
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
    /// The transport failed.
    Transport,
    /// Admitted diagnostic producers did not drain within the bounded wait.
    DrainTimeout,
}

impl fmt::Display for ServerError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::Tls => "invalid TLS configuration",
            Self::Transport => "transport failure",
            Self::DrainTimeout => "shutdown drain timeout",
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
    tls: ServerTlsConfig,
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
    /// # Errors
    ///
    /// Returns [`StartupError`] for invalid limits, bindings or TLS material.
    pub fn new(config: ServerConfig) -> Result<Self, StartupError> {
        let service = FoundationService::new(config.limits, config.bindings)?;
        let stats = service.stats_handle();
        Ok(Self {
            service,
            tls: config.tls.server_tls_config(),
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
    /// No new diagnostic producer may register once shutdown begins. The server
    /// future is polled through the transport drain, then admitted producers are
    /// awaited within the bounded five-second drain window.
    ///
    /// # Errors
    ///
    /// Returns a typed [`ServerError`] when the transport fails, the TLS
    /// configuration is rejected, or the bounded drain does not complete.
    pub async fn serve(
        self,
        listener: TcpListener,
        shutdown: CancellationToken,
    ) -> Result<(), ServerError> {
        let incoming = BoundedIncoming::new(
            listener,
            self.limits.max_connections(),
            shutdown.clone(),
            Arc::clone(&self.stats),
        );

        let adapter = ControlAdapter {
            service: Arc::clone(&self.service),
        };
        let control = wire::internal_node_control_server::InternalNodeControlServer::new(adapter)
            .max_decoding_message_size(MAX_MESSAGE_BYTES)
            .max_encoding_message_size(MAX_MESSAGE_BYTES);

        let router = tonic::transport::Server::builder()
            .tls_config(self.tls)
            .map_err(|_| ServerError::Tls)?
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
            .timeout(HANDLER_TIMEOUT)
            .add_service(control);

        // Close admission before the transport drains, so an admitted call
        // cannot register a producer while connections are being torn down.
        let close_service = Arc::clone(&self.service);
        let signal = async move {
            shutdown.cancelled().await;
            close_service.close();
        };

        let served = router.serve_with_incoming_shutdown(incoming, signal).await;

        self.service.close();
        let drained = tokio::time::timeout(SHUTDOWN_WAIT, self.service.wait_for_producers())
            .await
            .is_ok();

        match served {
            Ok(()) if drained => Ok(()),
            Ok(()) => Err(ServerError::DrainTimeout),
            Err(_) => Err(ServerError::Transport),
        }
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

/// Maps domain frames to wire frames and fuses the terminal state.
struct FrameStream {
    inner: ResultStream<ProbeEvent>,
    request_id: crate::service::RequestId,
    done: bool,
    samples: u32,
    payload: u64,
}

impl Stream for FrameStream {
    type Item = Result<wire::ProbeFrame, Status>;

    fn poll_next(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        let this = self.get_mut();
        if this.done {
            return Poll::Ready(None);
        }
        match this.inner.as_mut().poll_next(cx) {
            Poll::Ready(Some(Ok(event))) => {
                match &event {
                    ProbeEvent::Sample { .. } => this.samples += 1,
                    ProbeEvent::End { payload_bytes, .. } => this.payload = *payload_bytes,
                    ProbeEvent::Start { .. } => {}
                }
                let frame = codec::frame_from_event(this.request_id, event);
                if frame.encoded_len() > MAX_MESSAGE_BYTES {
                    this.done = true;
                    record(
                        Method::ProbeTransport,
                        None,
                        "frame_too_large",
                        Some(this.request_id),
                    );
                    return Poll::Ready(Some(Err(status(ServiceError::new(
                        ErrorCode::Internal,
                        Some(this.request_id),
                    )))));
                }
                Poll::Ready(Some(Ok(frame)))
            }
            Poll::Ready(Some(Err(error))) => {
                this.done = true;
                trace_terminal(this.request_id, "error", this.samples, this.payload);
                Poll::Ready(Some(Err(status(error))))
            }
            Poll::Ready(None) => {
                this.done = true;
                trace_terminal(this.request_id, "eof", this.samples, this.payload);
                Poll::Ready(None)
            }
            Poll::Pending => Poll::Pending,
        }
    }
}

fn trace_terminal(
    request_id: crate::service::RequestId,
    outcome: &'static str,
    samples: u32,
    payload: u64,
) {
    tracing::debug!(
        method = Method::ProbeTransport.as_str(),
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
        let timeout_header = grpc_timeout(request.metadata())?;
        let peer = self.authenticate(&request, Method::Negotiate)?;
        let role = peer.principal().role();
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
        let timeout_header = grpc_timeout(request.metadata())?;
        let peer = self.authenticate(&request, Method::ProbeTransport)?;
        let role = peer.principal().role();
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
                Ok(Response::new(Box::pin(FrameStream {
                    inner: stream,
                    request_id,
                    done: false,
                    samples: 0,
                    payload: 0,
                })))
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
