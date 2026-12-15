//! Separate authenticated publication-authority server and validating client
//! (D05-E2).
//!
//! The Authority surface binds D05-E's existing `PublicationService` to its
//! own mTLS Tonic service. Server identity comes only from the verified TLS
//! client leaf; the client pins the verified Authority server leaf in addition
//! to CA, DNS and validity checks delegated to rustls' WebPKI verifier.
//! Each call runs fresh E admission, and no result is inferred from status
//! text. After possible submission every absent, malformed or mismatched reply
//! is a typed unknown outcome bound to the original attempt or intent.

use std::convert::Infallible;
use std::fmt;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll};
use std::time::Duration;

use prost::Message;
use quervant_objectstore::ConditionalObjectStore;
use sha2::{Digest, Sha256};
use tokio::net::TcpListener;
use tokio::sync::{OwnedSemaphorePermit, Semaphore};
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;
use tonic::codegen::{BoxFuture, Service as TonicService};
use tonic::transport::server::{TcpConnectInfo, TlsConnectInfo};
use tonic::{Request, Response, Status};

use crate::control::Connector;
use crate::publication::{PublicationIntent, PublishAttempt};
use crate::service::admission::{AuthenticatedPeer, MAX_CHAIN_CERTS, MAX_LEAF_DER_BYTES};
use crate::service::application::{ApplicationOutcome, PublicationService};
use crate::service::{
    ApplicationMethod, ErrorCode, HARD_MAX_TIMEOUT_MS, HeaderInput, MAX_MESSAGE_BYTES, PROTOCOL_V1,
    RequestId, ServiceError,
};

use super::authority_codec;
use super::authority_wire as wire;
use super::client::{CallError, ClientConfig, TransportFailure};
use super::incoming::BoundedIncoming;
use super::server::{SHUTDOWN_WAIT, ServerError, StartupError, finish_drain, grpc_timeout};
use super::tls::ClientTlsMaterial;
use super::tls::ServerTlsMaterial;
use super::wire as control_wire;

/// Fixed client-side maximum outstanding unary calls on one Authority client.
pub(crate) const MAX_CLIENT_CALLS: usize = 8;
const CONNECT_TIMEOUT: Duration = Duration::from_secs(3);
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
const CLIENT_BUFFER_SIZE: usize = 8;

// ---------------------------------------------------------------------------
// Server.
// ---------------------------------------------------------------------------

/// A prepared Authority RPC server over one existing publication service.
pub(crate) struct AuthorityServer<C: Connector + 'static, S: ConditionalObjectStore + 'static> {
    service: Arc<PublicationService<C, S>>,
    builder: tonic::transport::Server,
    limits: crate::service::RpcLimits,
    stats: Arc<crate::service::ServiceStats>,
}

impl<C: Connector + 'static, S: ConditionalObjectStore + 'static> fmt::Debug
    for AuthorityServer<C, S>
{
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("AuthorityServer")
            .field("limits", &self.limits)
            .field("stats", &self.stats.snapshot())
            .finish_non_exhaustive()
    }
}

impl<C: Connector + 'static, S: ConditionalObjectStore + 'static> AuthorityServer<C, S> {
    /// Builds the TLS acceptor and bounded HTTP/2 transport preparation.
    ///
    /// # Errors
    ///
    /// Returns [`StartupError::Tls`] when the server TLS material cannot build a
    /// usable acceptor.
    pub(crate) fn new(
        tls: ServerTlsMaterial,
        service: Arc<PublicationService<C, S>>,
    ) -> Result<Self, StartupError> {
        let limits = service.limits();
        limits.validate().map_err(StartupError::Config)?;
        let stats = service.shared_stats();
        let builder = tonic::transport::Server::builder()
            .tls_config(tls.server_tls_config())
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
            limits,
            stats,
        })
    }

    /// Returns the configured limits.
    #[must_use]
    pub(crate) fn limits(&self) -> crate::service::RpcLimits {
        self.limits
    }

    /// Serves until the shutdown token is cancelled and work has drained.
    ///
    /// Shutdown closes application admission first, then cancels transport and
    /// waits under one absolute five-second budget for both the transport and
    /// all owned application permits to reach zero.
    ///
    /// # Errors
    ///
    /// Returns a typed [`ServerError`] for transport failure, unexpected exit,
    /// lifecycle failure or bounded drain timeout.
    pub(crate) async fn serve(
        self,
        listener: TcpListener,
        shutdown: CancellationToken,
    ) -> Result<(), ServerError> {
        let adapter = AuthorityAdapter {
            service: Arc::clone(&self.service),
        };
        self.serve_with(listener, shutdown, adapter).await
    }

    /// Serves with a supplied generated-service implementation. Production uses
    /// the concrete Authority adapter; tests use this seam to install a
    /// disposable fault wrapper around the same production adapter.
    pub(crate) async fn serve_with<A>(
        self,
        listener: TcpListener,
        shutdown: CancellationToken,
        adapter: A,
    ) -> Result<(), ServerError>
    where
        A: wire::publication_authority_server::PublicationAuthority + Clone + Send + Sync + 'static,
    {
        let internal_stop = CancellationToken::new();
        let _guard = AuthorityShutdownOnDrop {
            service: Arc::clone(&self.service),
            stop: internal_stop.clone(),
        };
        let incoming = BoundedIncoming::new(
            listener,
            self.limits.max_connections(),
            internal_stop.clone(),
            Arc::clone(&self.stats),
        );
        let authority =
            wire::publication_authority_server::PublicationAuthorityServer::new(adapter)
                .max_decoding_message_size(MAX_MESSAGE_BYTES)
                .max_encoding_message_size(MAX_MESSAGE_BYTES);
        let authority = AuthorityHttpService {
            inner: authority,
            service: Arc::clone(&self.service),
        };
        let mut builder = self.builder;
        let router = builder.add_service(authority);
        let drain_signal = {
            let stop = internal_stop.clone();
            async move { stop.cancelled().await }
        };
        let mut serving =
            std::pin::pin!(router.serve_with_incoming_shutdown(incoming, drain_signal));
        let initial = tokio::select! {
            biased;
            () = shutdown.cancelled() => AuthorityInitial::ShutdownRequested,
            result = serving.as_mut() => AuthorityInitial::UnexpectedExit(result),
        };
        let deadline = match Instant::now().checked_add(SHUTDOWN_WAIT) {
            Some(deadline) => deadline,
            None => {
                self.service.close();
                internal_stop.cancel();
                return Err(ServerError::DrainTimeout);
            }
        };
        self.service.close();
        internal_stop.cancel();
        let unexpected_exit = matches!(initial, AuthorityInitial::UnexpectedExit(_));
        let transport: Pin<
            Box<dyn Future<Output = Result<(), tonic::transport::Error>> + Send + '_>,
        > = match initial {
            AuthorityInitial::ShutdownRequested => Box::pin(serving.as_mut()),
            AuthorityInitial::UnexpectedExit(result) => Box::pin(std::future::ready(result)),
        };
        finish_drain(
            deadline,
            transport,
            wait_for_application_idle(Arc::clone(&self.service)),
            unexpected_exit,
            false,
        )
        .await
    }
}

enum AuthorityInitial {
    ShutdownRequested,
    UnexpectedExit(Result<(), tonic::transport::Error>),
}

/// The verified peer inserted by the HTTP admission guard for exactly one
/// decoded call. It is private to this transport module and cannot be supplied
/// by a request body, metadata or peer.
#[derive(Clone)]
struct GuardedAuthorityPeer(AuthenticatedPeer);

/// HTTP-entry admission guard around the generated Authority service.
///
/// It reads only Tonic's verified `TlsConnectInfo<TcpConnectInfo>` leaf
/// extension, enforces the existing chain/leaf bounds and the SearchNode role
/// policy, and refuses absent, unbound or wrong-role peers with the established
/// typed early status before the request body is polled or Prost decodes it.
/// Authorized calls carry the authenticated peer into the adapter without a
/// second digest or registry scan.
struct AuthorityHttpService<C, S, A>
where
    C: Connector + 'static,
    S: ConditionalObjectStore + 'static,
{
    inner: wire::publication_authority_server::PublicationAuthorityServer<A>,
    service: Arc<PublicationService<C, S>>,
}

impl<C, S, A> Clone for AuthorityHttpService<C, S, A>
where
    C: Connector + 'static,
    S: ConditionalObjectStore + 'static,
    A: wire::publication_authority_server::PublicationAuthority + Send + Sync + 'static,
{
    fn clone(&self) -> Self {
        Self {
            inner: self.inner.clone(),
            service: Arc::clone(&self.service),
        }
    }
}

impl<C, S, A> AuthorityHttpService<C, S, A>
where
    C: Connector + 'static,
    S: ConditionalObjectStore + 'static,
    A: wire::publication_authority_server::PublicationAuthority + Send + Sync + 'static,
{
    fn authenticate_request(
        &self,
        request: &mut tonic::codegen::http::Request<tonic::body::Body>,
    ) -> Result<(), Status> {
        let method = match request.uri().path() {
            "/quervant.internal.authority.v1.PublicationAuthority/ReconcilePublication" => {
                ApplicationMethod::ReconcilePublication
            }
            _ => ApplicationMethod::PublishGeneration,
        };
        let certs = request
            .extensions()
            .get::<TlsConnectInfo<TcpConnectInfo>>()
            .and_then(|info| info.peer_certs());
        let leaf_der = match certs.as_deref() {
            None => None,
            Some(chain) => {
                if chain.is_empty() || chain.len() > MAX_CHAIN_CERTS {
                    return Err(status(ServiceError::early(ErrorCode::Unauthenticated)));
                }
                let leaf = chain[0].as_ref();
                if leaf.is_empty() || leaf.len() > MAX_LEAF_DER_BYTES {
                    return Err(status(ServiceError::early(ErrorCode::Unauthenticated)));
                }
                Some(leaf)
            }
        };
        let peer = self
            .service
            .authenticate_caller(leaf_der, method)
            .map_err(status)?;
        request.extensions_mut().insert(GuardedAuthorityPeer(peer));
        Ok(())
    }
}

impl<C, S, A> TonicService<tonic::codegen::http::Request<tonic::body::Body>>
    for AuthorityHttpService<C, S, A>
where
    C: Connector + 'static,
    S: ConditionalObjectStore + 'static,
    A: wire::publication_authority_server::PublicationAuthority + Send + Sync + 'static,
{
    type Response = tonic::codegen::http::Response<tonic::body::Body>;
    type Error = Infallible;
    type Future = BoxFuture<Self::Response, Self::Error>;

    fn poll_ready(&mut self, cx: &mut Context<'_>) -> Poll<Result<(), Self::Error>> {
        <wire::publication_authority_server::PublicationAuthorityServer<A> as TonicService<
            tonic::codegen::http::Request<tonic::body::Body>,
        >>::poll_ready(&mut self.inner, cx)
    }

    fn call(
        &mut self,
        mut request: tonic::codegen::http::Request<tonic::body::Body>,
    ) -> Self::Future {
        if let Err(status) = self.authenticate_request(&mut request) {
            let response: tonic::codegen::http::Response<tonic::body::Body> = status.into_http();
            return Box::pin(std::future::ready(Ok(response)));
        }
        <wire::publication_authority_server::PublicationAuthorityServer<A> as TonicService<
            tonic::codegen::http::Request<tonic::body::Body>,
        >>::call(&mut self.inner, request)
    }
}

impl<C, S, A> tonic::server::NamedService for AuthorityHttpService<C, S, A>
where
    C: Connector + 'static,
    S: ConditionalObjectStore + 'static,
    A: wire::publication_authority_server::PublicationAuthority + Send + Sync + 'static,
{
    const NAME: &'static str = wire::publication_authority_server::SERVICE_NAME;
}

fn take_authenticated_peer<T>(request: &mut Request<T>) -> Result<AuthenticatedPeer, Status> {
    request
        .extensions_mut()
        .remove::<GuardedAuthorityPeer>()
        .map(|guarded| guarded.0)
        .ok_or_else(|| status(ServiceError::early(ErrorCode::Unauthenticated)))
}

struct AuthorityShutdownOnDrop<C: Connector + 'static, S: ConditionalObjectStore + 'static> {
    service: Arc<PublicationService<C, S>>,
    stop: CancellationToken,
}

impl<C: Connector + 'static, S: ConditionalObjectStore + 'static> Drop
    for AuthorityShutdownOnDrop<C, S>
{
    fn drop(&mut self) {
        self.service.close();
        self.stop.cancel();
    }
}

async fn wait_for_application_idle<C: Connector + 'static, S: ConditionalObjectStore + 'static>(
    service: Arc<PublicationService<C, S>>,
) -> crate::service::ServiceResult<()> {
    loop {
        if service.active_work() == 0 {
            return Ok(());
        }
        tokio::time::sleep(Duration::from_millis(1)).await;
    }
}

pub(crate) struct AuthorityAdapter<C: Connector + 'static, S: ConditionalObjectStore + 'static> {
    service: Arc<PublicationService<C, S>>,
}

impl<C: Connector + 'static, S: ConditionalObjectStore + 'static> Clone for AuthorityAdapter<C, S> {
    fn clone(&self) -> Self {
        Self {
            service: Arc::clone(&self.service),
        }
    }
}

impl<C: Connector + 'static, S: ConditionalObjectStore + 'static> AuthorityAdapter<C, S> {
    pub(crate) fn new(service: Arc<PublicationService<C, S>>) -> Self {
        Self { service }
    }
}

impl<C: Connector + 'static, S: ConditionalObjectStore + 'static> AuthorityAdapter<C, S> {
    async fn publish(
        &self,
        mut request: Request<wire::PublishGenerationRequest>,
    ) -> Result<Response<wire::PublicationReply>, Status> {
        let peer = take_authenticated_peer(&mut request)?;
        let timeout_header = grpc_timeout(request.metadata())?;
        let message = request.into_inner();
        let Some(header) = message.header else {
            return Err(status(ServiceError::invalid_request()));
        };
        let header_input = authority_codec::header_from_wire(header);
        let context = self
            .service
            .admit_authenticated_envelope(
                peer,
                ApplicationMethod::PublishGeneration,
                &header_input,
                timeout_header.as_deref(),
            )
            .map_err(status)?;
        let request_id = context.request_id();
        let attempt = match message.attempt.as_ref() {
            Some(attempt) => authority_codec::attempt_from_wire(attempt, Some(request_id)),
            None => Err(ServiceError::new(
                ErrorCode::InvalidRequest,
                Some(request_id),
            )),
        };
        let attempt = match attempt {
            Ok(attempt) => attempt,
            Err(error) => {
                self.service.record_pre_dispatch_rejection();
                return Err(status(error));
            }
        };
        self.service
            .check_publish_scope(&context, attempt.shard())
            .map_err(status)?;
        let outcome = self
            .service
            .dispatch_publish_admitted(context, attempt)
            .await
            .map_err(status)?;
        // A post-dispatch reply encoding failure is not a pre-dispatch typed
        // refusal: return a bare status so the client keeps the outcome unknown.
        let reply = match authority_codec::reply_from_outcome(&outcome, PROTOCOL_V1) {
            Ok(reply) if reply.encoded_len() <= MAX_MESSAGE_BYTES => reply,
            _ => {
                return Err(Status::new(
                    tonic::Code::Internal,
                    ErrorCode::Internal.message(),
                ));
            }
        };
        Ok(Response::new(reply))
    }

    async fn reconcile(
        &self,
        mut request: Request<wire::ReconcilePublicationRequest>,
    ) -> Result<Response<wire::PublicationReply>, Status> {
        let peer = take_authenticated_peer(&mut request)?;
        let timeout_header = grpc_timeout(request.metadata())?;
        let message = request.into_inner();
        let Some(header) = message.header else {
            return Err(status(ServiceError::invalid_request()));
        };
        let header_input = authority_codec::header_from_wire(header);
        let context = self
            .service
            .admit_authenticated_envelope(
                peer,
                ApplicationMethod::ReconcilePublication,
                &header_input,
                timeout_header.as_deref(),
            )
            .map_err(status)?;
        let request_id = context.request_id();
        let shard = match message.shard.as_ref() {
            Some(shard_wire) => {
                authority_codec::shard_from_reconcile_wire(shard_wire, Some(request_id))
            }
            None => Err(ServiceError::new(
                ErrorCode::InvalidRequest,
                Some(request_id),
            )),
        };
        let shard = match shard {
            Ok(shard) => shard,
            Err(error) => {
                self.service.record_pre_dispatch_rejection();
                return Err(status(error));
            }
        };
        self.service
            .check_reconcile_scope(&context, shard)
            .map_err(status)?;
        let intent = match authority_codec::decode_reconcile_intent(
            &message.canonical_intent,
            shard,
            request_id,
        ) {
            Ok(intent) => intent,
            Err(error) => {
                self.service.record_pre_dispatch_rejection();
                return Err(status(error));
            }
        };
        let outcome = self
            .service
            .dispatch_reconcile_admitted(context, intent)
            .await
            .map_err(status)?;
        let reply = match authority_codec::reply_from_outcome(&outcome, PROTOCOL_V1) {
            Ok(reply) if reply.encoded_len() <= MAX_MESSAGE_BYTES => reply,
            _ => {
                return Err(Status::new(
                    tonic::Code::Internal,
                    ErrorCode::Internal.message(),
                ));
            }
        };
        Ok(Response::new(reply))
    }
}

fn status(error: ServiceError) -> Status {
    super::codec::status_from_error(&error)
}

#[tonic::async_trait]
impl<C: Connector + 'static, S: ConditionalObjectStore + 'static>
    wire::publication_authority_server::PublicationAuthority for AuthorityAdapter<C, S>
{
    async fn publish_generation(
        &self,
        request: Request<wire::PublishGenerationRequest>,
    ) -> Result<Response<wire::PublicationReply>, Status> {
        self.publish(request).await
    }

    async fn reconcile_publication(
        &self,
        request: Request<wire::ReconcilePublicationRequest>,
    ) -> Result<Response<wire::PublicationReply>, Status> {
        self.reconcile(request).await
    }
}

// ---------------------------------------------------------------------------
// Client.
// ---------------------------------------------------------------------------

/// The unknown outcome of a possibly submitted Authority call.
///
/// It is bound to the exact original attempt or canonical intent and the
/// request correlation id; it never asserts either application or
/// nonapplication.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum UnknownPublication {
    /// A possibly submitted publication generation.
    Publish {
        /// The validated correlation identifier.
        request_id: RequestId,
        /// The method's required capability.
        capability: u32,
        /// The complete original attempt.
        attempt: PublishAttempt,
    },
    /// A possibly submitted read-only reconciliation.
    Reconcile {
        /// The validated correlation identifier.
        request_id: RequestId,
        /// The method's required capability.
        capability: u32,
        /// The complete original canonical intent.
        intent: PublicationIntent,
    },
}

/// The result of one Authority client call.
#[derive(Debug)]
pub(crate) enum AuthorityCallResult {
    /// A validated typed outcome built by E.
    Outcome(ApplicationOutcome),
    /// The request may have been submitted and no valid reply was received.
    Unknown(UnknownPublication),
}

/// Validated configuration for one Authority client channel.
pub(crate) struct AuthorityClientConfig {
    inner: ClientConfig,
    verifier: Arc<dyn rustls::client::danger::ServerCertVerifier>,
}

impl fmt::Debug for AuthorityClientConfig {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("AuthorityClientConfig")
            .field("endpoint", &self.inner.endpoint())
            .field("tls", self.inner.tls())
            .field("pinned_server_leaf", &"<configured>")
            .finish()
    }
}

impl AuthorityClientConfig {
    /// Validates the explicit `https://` endpoint, TLS material and nonzero
    /// pinned Authority server leaf SHA-256 fingerprint.
    ///
    /// # Errors
    ///
    /// Returns [`crate::service::ConfigError`] for invalid endpoint, DNS or TLS
    /// material, or a zero fingerprint.
    pub(crate) fn new(
        endpoint: impl Into<String>,
        tls: ClientTlsMaterial,
        pinned_server_leaf_sha256: [u8; 32],
    ) -> Result<Self, crate::service::ConfigError> {
        let verifier = tls.pinned_server_verifier(pinned_server_leaf_sha256)?;
        let inner = ClientConfig::new(endpoint, tls)?;
        Ok(Self { inner, verifier })
    }

    /// The configured endpoint.
    #[must_use]
    pub(crate) fn endpoint(&self) -> &str {
        self.inner.endpoint()
    }

    /// The configured TLS material.
    #[must_use]
    pub(crate) fn tls(&self) -> &ClientTlsMaterial {
        self.inner.tls()
    }
}

/// A connected Authority client owning one verified channel and a nonblocking
/// eight-call permit set.
pub(crate) struct AuthorityClient {
    inner:
        wire::publication_authority_client::PublicationAuthorityClient<tonic::transport::Channel>,
    permits: Arc<Semaphore>,
}

impl fmt::Debug for AuthorityClient {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("AuthorityClient")
            .field("available_calls", &self.permits.available_permits())
            .finish_non_exhaustive()
    }
}

impl AuthorityClient {
    /// Connects with mutual TLS and the pinned server leaf verifier.
    ///
    /// # Errors
    ///
    /// Returns a typed transport failure for an unusable endpoint, TLS
    /// configuration rejection, connection failure or bounded connect timeout.
    pub(crate) async fn connect(config: AuthorityClientConfig) -> Result<Self, CallError> {
        let endpoint = tonic::transport::Endpoint::from_shared(config.inner.endpoint().to_owned())
            .map_err(|_| CallError::Transport(TransportFailure::Connect))?;
        let tls = config.inner.tls().authority_client_tls_config();
        let endpoint = endpoint
            .tls_config_with_verifier(tls, config.verifier)
            .map_err(|_| CallError::Transport(TransportFailure::TlsOrConnect))?
            .connect_timeout(CONNECT_TIMEOUT)
            .timeout(HANDLER_TIMEOUT)
            .buffer_size(CLIENT_BUFFER_SIZE)
            .concurrency_limit(MAX_CLIENT_CALLS)
            .initial_stream_window_size(config.inner.stream_window())
            .initial_connection_window_size(config.inner.connection_window())
            .http2_adaptive_window(false)
            .max_frame_size(MAX_FRAME_SIZE);
        let connect_deadline = Instant::now()
            .checked_add(CONNECT_TIMEOUT)
            .ok_or(CallError::Transport(TransportFailure::Deadline))?;
        if Instant::now() >= connect_deadline {
            return Err(CallError::Transport(TransportFailure::Deadline));
        }
        let channel = tokio::time::timeout_at(connect_deadline, endpoint.connect())
            .await
            .map_err(|_| CallError::Transport(TransportFailure::Deadline))?
            .map_err(|_| CallError::Transport(TransportFailure::TlsOrConnect))?;
        if Instant::now() >= connect_deadline {
            return Err(CallError::Transport(TransportFailure::Deadline));
        }
        let inner = wire::publication_authority_client::PublicationAuthorityClient::new(channel)
            .max_decoding_message_size(MAX_MESSAGE_BYTES)
            .max_encoding_message_size(MAX_MESSAGE_BYTES);
        Ok(Self {
            inner,
            permits: Arc::new(Semaphore::new(MAX_CLIENT_CALLS)),
        })
    }

    /// Returns the number of currently available client call permits.
    #[must_use]
    pub(crate) fn available_calls(&self) -> usize {
        self.permits.available_permits()
    }

    /// Publishes one generation through the Authority endpoint.
    ///
    /// # Errors
    ///
    /// Returns a local validation error before any submission, or a verified
    /// remote pre-dispatch [`CallError::Remote`]. A possibly submitted call
    /// returns [`AuthorityCallResult::Unknown`] instead of an error.
    pub(crate) async fn publish_generation(
        &self,
        header: HeaderInput,
        attempt: PublishAttempt,
        call_timeout: Duration,
        cancel: &CancellationToken,
    ) -> Result<AuthorityCallResult, CallError> {
        let method = ApplicationMethod::PublishGeneration;
        let request_id = validate_request_header(&header, call_timeout)?;
        let deadline = authority_deadline(request_id, &header, call_timeout)?;
        let request = wire::PublishGenerationRequest {
            header: Some(authority_codec::header_to_wire(&header)),
            attempt: Some(authority_codec::attempt_to_wire(&attempt)),
        };
        if prost::Message::encoded_len(&request) > MAX_MESSAGE_BYTES {
            return Err(local_code(ErrorCode::InvalidRequest, Some(request_id)));
        }
        let permit = match acquire_permit(&self.permits, request_id) {
            Ok(permit) => permit,
            Err(error) => return Err(error),
        };
        if cancel.is_cancelled() {
            return Err(local_code(ErrorCode::Cancelled, Some(request_id)));
        }
        let remaining = remaining_before_deadline(deadline)?;
        let mut tonic_request = tonic::Request::new(request);
        tonic_request.set_timeout(remaining);
        let mut inner = self.inner.clone();
        let call = inner.publish_generation(tonic_request);
        let response = match race_call(deadline, cancel, call).await {
            CallRace::Completed(Ok(response)) => response,
            CallRace::Completed(Err(status)) => {
                return match verified_pre_dispatch_error(status, request_id) {
                    Some(error) => Err(error),
                    None => Ok(AuthorityCallResult::Unknown(UnknownPublication::Publish {
                        request_id,
                        capability: method.required_capability(),
                        attempt,
                    })),
                };
            }
            CallRace::Deadline | CallRace::Cancelled => {
                return Ok(AuthorityCallResult::Unknown(UnknownPublication::Publish {
                    request_id,
                    capability: method.required_capability(),
                    attempt,
                }));
            }
        };
        let reply = response.into_inner();
        match authority_codec::outcome_from_reply(
            reply,
            method,
            request_id,
            method.required_capability(),
            Some(&attempt),
            None,
        ) {
            Ok(outcome) => {
                drop(permit);
                Ok(AuthorityCallResult::Outcome(outcome))
            }
            Err(_) => Ok(AuthorityCallResult::Unknown(UnknownPublication::Publish {
                request_id,
                capability: method.required_capability(),
                attempt,
            })),
        }
    }

    /// Reconciles one exact original publication intent (read-only).
    ///
    /// # Errors
    ///
    /// Returns a local validation error before any submission, or a verified
    /// remote pre-dispatch [`CallError::Remote`]. A possibly submitted call
    /// returns [`AuthorityCallResult::Unknown`] instead of an error.
    pub(crate) async fn reconcile_publication(
        &self,
        header: HeaderInput,
        intent: PublicationIntent,
        call_timeout: Duration,
        cancel: &CancellationToken,
    ) -> Result<AuthorityCallResult, CallError> {
        let method = ApplicationMethod::ReconcilePublication;
        let request_id = validate_request_header(&header, call_timeout)?;
        let deadline = authority_deadline(request_id, &header, call_timeout)?;
        let canonical = match intent.encode() {
            Ok(bytes) => bytes,
            Err(_) => return Err(local_code(ErrorCode::InvalidRequest, Some(request_id))),
        };
        let request = wire::ReconcilePublicationRequest {
            header: Some(authority_codec::header_to_wire(&header)),
            shard: Some(authority_codec::shard_to_wire_public(intent.shard())),
            canonical_intent: canonical,
        };
        if prost::Message::encoded_len(&request) > MAX_MESSAGE_BYTES {
            return Err(local_code(ErrorCode::InvalidRequest, Some(request_id)));
        }
        let permit = match acquire_permit(&self.permits, request_id) {
            Ok(permit) => permit,
            Err(error) => return Err(error),
        };
        if cancel.is_cancelled() {
            return Err(local_code(ErrorCode::Cancelled, Some(request_id)));
        }
        let remaining = remaining_before_deadline(deadline)?;
        let mut tonic_request = tonic::Request::new(request);
        tonic_request.set_timeout(remaining);
        let mut inner = self.inner.clone();
        let call = inner.reconcile_publication(tonic_request);
        let response = match race_call(deadline, cancel, call).await {
            CallRace::Completed(Ok(response)) => response,
            CallRace::Completed(Err(status)) => {
                return match verified_pre_dispatch_error(status, request_id) {
                    Some(error) => Err(error),
                    None => Ok(AuthorityCallResult::Unknown(
                        UnknownPublication::Reconcile {
                            request_id,
                            capability: method.required_capability(),
                            intent,
                        },
                    )),
                };
            }
            CallRace::Deadline | CallRace::Cancelled => {
                return Ok(AuthorityCallResult::Unknown(
                    UnknownPublication::Reconcile {
                        request_id,
                        capability: method.required_capability(),
                        intent,
                    },
                ));
            }
        };
        let reply = response.into_inner();
        match authority_codec::outcome_from_reply(
            reply,
            method,
            request_id,
            method.required_capability(),
            None,
            Some(&intent),
        ) {
            Ok(outcome) => {
                drop(permit);
                Ok(AuthorityCallResult::Outcome(outcome))
            }
            Err(_) => Ok(AuthorityCallResult::Unknown(
                UnknownPublication::Reconcile {
                    request_id,
                    capability: method.required_capability(),
                    intent,
                },
            )),
        }
    }
}

enum CallRace<T> {
    Completed(T),
    Deadline,
    Cancelled,
}

async fn race_call<F, T>(deadline: Instant, cancel: &CancellationToken, future: F) -> CallRace<T>
where
    F: Future<Output = T>,
{
    if Instant::now() >= deadline {
        return CallRace::Deadline;
    }
    let mut future = std::pin::pin!(future);
    tokio::select! {
        biased;
        () = cancel.cancelled() => CallRace::Cancelled,
        result = tokio::time::timeout_at(deadline, &mut future) => match result {
            Err(_) => CallRace::Deadline,
            Ok(value) => {
                if Instant::now() >= deadline {
                    CallRace::Deadline
                } else {
                    CallRace::Completed(value)
                }
            }
        }
    }
}

fn acquire_permit(
    permits: &Arc<Semaphore>,
    request_id: RequestId,
) -> Result<OwnedSemaphorePermit, CallError> {
    Arc::clone(permits)
        .try_acquire_owned()
        .map_err(|_| local_code(ErrorCode::ResourceExhausted, Some(request_id)))
}

fn local_code(code: ErrorCode, request_id: Option<RequestId>) -> CallError {
    CallError::LocalValidation(ServiceError::new(code, request_id))
}

fn validate_request_header(
    header: &HeaderInput,
    call_timeout: Duration,
) -> Result<RequestId, CallError> {
    if call_timeout.is_zero() || call_timeout > Duration::from_secs(12) {
        return Err(local_code(ErrorCode::InvalidRequest, None));
    }
    let validated = crate::service::validate_header(header, HARD_MAX_TIMEOUT_MS)
        .map_err(CallError::LocalValidation)?;
    Ok(validated.request_id)
}

fn authority_deadline(
    request_id: RequestId,
    header: &HeaderInput,
    call_timeout: Duration,
) -> Result<Instant, CallError> {
    let now = Instant::now();
    let budget = call_timeout
        .min(Duration::from_millis(u64::from(header.timeout_ms)))
        .min(Duration::from_millis(u64::from(HARD_MAX_TIMEOUT_MS)));
    if budget.is_zero() {
        return Err(local_code(ErrorCode::InvalidRequest, Some(request_id)));
    }
    let deadline = now
        .checked_add(budget)
        .ok_or_else(|| local_code(ErrorCode::DeadlineExceeded, Some(request_id)))?;
    if now >= deadline {
        return Err(local_code(ErrorCode::DeadlineExceeded, Some(request_id)));
    }
    Ok(deadline)
}

fn remaining_before_deadline(deadline: Instant) -> Result<Duration, CallError> {
    let now = Instant::now();
    if now >= deadline {
        return Err(CallError::Transport(TransportFailure::Deadline));
    }
    Ok(deadline.duration_since(now))
}

/// Maps a status with a valid typed detail to a verified pre-dispatch error.
///
/// Any bare, malformed or mismatched status after possible submission is not a
/// confirmed rejection and returns `None`, becoming a typed unknown outcome.
fn verified_pre_dispatch_error(status: Status, request_id: RequestId) -> Option<CallError> {
    let details = status.details();
    if details.is_empty() || details.len() > super::codec::MAX_ERROR_DETAIL_BYTES {
        return None;
    }
    let detail = control_wire::ErrorDetail::decode(details).ok()?;
    let code = ErrorCode::from_u32(detail.code)?;
    if super::codec::grpc_code_for(code) != status.code() {
        return None;
    }
    if code == ErrorCode::IncompleteStream {
        return None;
    }
    let correlation = if detail.request_id.is_empty() {
        None
    } else {
        let id = RequestId::new(&detail.request_id).ok()?;
        if id != request_id {
            return None;
        }
        Some(id)
    };
    match (code, correlation) {
        (ErrorCode::InvalidRequest | ErrorCode::Unauthenticated | ErrorCode::Forbidden, None) => {
            Some(CallError::Remote(ServiceError::new(code, None)))
        }
        // The application authority returns post-envelope Forbidden (scope,
        // binding denial) with the validated correlation id.
        (ErrorCode::Forbidden, Some(id)) => {
            Some(CallError::Remote(ServiceError::new(code, Some(id))))
        }
        (_, Some(id)) => Some(CallError::Remote(ServiceError::new(code, Some(id)))),
        (_, None) => None,
    }
}

/// Computes the pinned server leaf digest used by the client configuration.
pub(crate) fn sha256_leaf(der: &[u8]) -> [u8; 32] {
    let digest = Sha256::digest(der);
    let mut out = [0u8; 32];
    out.copy_from_slice(digest.as_slice());
    out
}
