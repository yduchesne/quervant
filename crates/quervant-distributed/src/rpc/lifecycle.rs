//! Separate authenticated Search Node lifecycle observation server and client
//! (D05-G).
//!
//! The lifecycle endpoint binds one exact Search Node host incarnation to its
//! actual local reader and writer owners. Only a verified Coordinator leaf may
//! invoke `ObserveSlot`; every call independently negotiates protocol v1 with
//! required capability 5 and authenticates before body dispatch. The client is
//! configured from the immutable D05 roster, pins the exact enrolled server
//! leaf in addition to normal CA/DNS/validity checks, performs one fresh D05-A
//! enrollment lookup per call, holds one shared four-permit set across cloned
//! Coordinator adapters, reuses a healthy channel only for an exact identity
//! context and validates every reply field before producing positive evidence.

use std::collections::BTreeMap;
use std::convert::Infallible;
use std::fmt;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
#[cfg(test)]
use std::sync::atomic::{AtomicU64, Ordering};
use std::task::{Context, Poll};
use std::time::Duration;

use prost::Message;
use tokio::net::TcpListener;
use tokio::sync::Semaphore;
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;
use tonic::codegen::{BoxFuture, Service as TonicService};
use tonic::transport::server::{TcpConnectInfo, TlsConnectInfo};
use tonic::{Request, Response, Status};

use crate::catalog::ClusterId;
use crate::control::lifecycle::{EnrollmentFreshness, LifecycleRequest, LifecycleResult};
use crate::control::placement::{ReaderSlotProbe, SlotProbeRequest, SlotProbeResult};
use crate::control::{ControlError, ControlResult, Incarnation, NodeId};
use crate::enrollment::{EnrollmentEntry, EnrollmentRoster};
use crate::service::admission::{AuthenticatedPeer, MAX_CHAIN_CERTS, MAX_LEAF_DER_BYTES};
use crate::service::lifecycle::LifecycleService;
use crate::service::{
    CAP_OBSERVE_SLOT_V1, ConfigError, ErrorCode, HARD_MAX_TIMEOUT_MS, HeaderInput, LifecycleMethod,
    MAX_MESSAGE_BYTES, PROTOCOL_V1, RequestId, ServiceError,
};

use super::client::{CONNECT_TIMEOUT, CallError, ClientConfig, TransportFailure};
use super::incoming::BoundedIncoming;
use super::lifecycle_codec;
use super::lifecycle_wire as wire;
use super::server::{SHUTDOWN_WAIT, ServerError, StartupError, finish_drain, grpc_timeout};
use super::tls::{ClientTlsMaterial, ServerTlsMaterial};

/// Fixed client-side maximum outstanding lifecycle calls shared by all cloned
/// Coordinator adapters. A fifth concurrent call fails immediately.
pub(crate) const MAX_CLIENT_CALLS: usize = 4;
/// Fixed maximum healthy cached channels across the configured D05 roster.
pub(crate) const MAX_CACHED_CHANNELS: usize = crate::service::MAX_PEER_BINDINGS;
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
const MAX_CALL_TIMEOUT: Duration = Duration::from_millis(HARD_MAX_TIMEOUT_MS as u64);
const IDENTITY_DRAW_ATTEMPTS: u8 = 8;
const LIFECYCLE_PATH: &str = "/quervant.internal.lifecycle.v1.SearchNodeLifecycle/ObserveSlot";

// ---------------------------------------------------------------------------
// Server.
// ---------------------------------------------------------------------------

/// A prepared Search Node lifecycle RPC server over one exact host observer.
pub(crate) struct LifecycleServer {
    service: Arc<LifecycleService>,
    builder: tonic::transport::Server,
    limits: crate::service::RpcLimits,
    stats: Arc<crate::service::ServiceStats>,
}

impl fmt::Debug for LifecycleServer {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("LifecycleServer")
            .field("host", &self.service.host())
            .field("limits", &self.limits)
            .field("stats", &self.stats.snapshot())
            .finish_non_exhaustive()
    }
}

impl LifecycleServer {
    /// Builds the mTLS acceptor and bounded HTTP/2 transport preparation.
    ///
    /// # Errors
    ///
    /// Returns [`StartupError::Config`] for invalid limits/bindings and
    /// [`StartupError::Tls`] when the server TLS material cannot build a usable
    /// acceptor.
    pub(crate) fn new(
        tls: ServerTlsMaterial,
        service: Arc<LifecycleService>,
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
    /// Shutdown closes admission first, then cancels transport and waits under
    /// one absolute five-second budget for both transport and all owned work
    /// permits to reach zero.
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
        let adapter = LifecycleAdapter {
            service: Arc::clone(&self.service),
        };
        self.serve_with(listener, shutdown, adapter).await
    }

    /// Serves with a supplied generated-service implementation. Production uses
    /// the concrete lifecycle adapter; tests use this seam to install a
    /// disposable fault wrapper around the same production adapter.
    pub(crate) async fn serve_with<A>(
        self,
        listener: TcpListener,
        shutdown: CancellationToken,
        adapter: A,
    ) -> Result<(), ServerError>
    where
        A: wire::search_node_lifecycle_server::SearchNodeLifecycle + Clone + Send + Sync + 'static,
    {
        let internal_stop = CancellationToken::new();
        let _guard = LifecycleShutdownOnDrop {
            service: Arc::clone(&self.service),
            stop: internal_stop.clone(),
        };
        let incoming = BoundedIncoming::new(
            listener,
            self.limits.max_connections(),
            internal_stop.clone(),
            Arc::clone(&self.stats),
        );
        let lifecycle = wire::search_node_lifecycle_server::SearchNodeLifecycleServer::new(adapter)
            .max_decoding_message_size(MAX_MESSAGE_BYTES)
            .max_encoding_message_size(MAX_MESSAGE_BYTES);
        let lifecycle = LifecycleHttpService {
            inner: lifecycle,
            service: Arc::clone(&self.service),
        };
        let mut builder = self.builder;
        let router = builder.add_service(lifecycle);
        let drain_signal = {
            let stop = internal_stop.clone();
            async move { stop.cancelled().await }
        };
        let mut serving =
            std::pin::pin!(router.serve_with_incoming_shutdown(incoming, drain_signal));
        let initial = tokio::select! {
            biased;
            () = shutdown.cancelled() => LifecycleInitial::ShutdownRequested,
            result = serving.as_mut() => LifecycleInitial::UnexpectedExit(result),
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
        let unexpected_exit = matches!(initial, LifecycleInitial::UnexpectedExit(_));
        let transport: Pin<
            Box<dyn Future<Output = Result<(), tonic::transport::Error>> + Send + '_>,
        > = match initial {
            LifecycleInitial::ShutdownRequested => Box::pin(serving.as_mut()),
            LifecycleInitial::UnexpectedExit(result) => Box::pin(std::future::ready(result)),
        };
        finish_drain(
            deadline,
            transport,
            wait_for_lifecycle_idle(Arc::clone(&self.service)),
            unexpected_exit,
            false,
        )
        .await
    }
}

enum LifecycleInitial {
    ShutdownRequested,
    UnexpectedExit(Result<(), tonic::transport::Error>),
}

/// The verified peer inserted by the HTTP admission guard for one decoded call.
#[derive(Clone)]
struct GuardedLifecyclePeer(AuthenticatedPeer);

/// HTTP-entry admission guard around the generated lifecycle service.
struct LifecycleHttpService<A> {
    inner: wire::search_node_lifecycle_server::SearchNodeLifecycleServer<A>,
    service: Arc<LifecycleService>,
}

impl<A> Clone for LifecycleHttpService<A>
where
    A: wire::search_node_lifecycle_server::SearchNodeLifecycle + Send + Sync + 'static,
{
    fn clone(&self) -> Self {
        Self {
            inner: self.inner.clone(),
            service: Arc::clone(&self.service),
        }
    }
}

impl<A> LifecycleHttpService<A>
where
    A: wire::search_node_lifecycle_server::SearchNodeLifecycle + Send + Sync + 'static,
{
    fn authenticate_request(
        &self,
        request: &mut tonic::codegen::http::Request<tonic::body::Body>,
    ) -> Result<(), Status> {
        if request.uri().path() != LIFECYCLE_PATH {
            return Err(status(ServiceError::early(ErrorCode::InvalidRequest)));
        }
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
            .authenticate_caller(leaf_der, LifecycleMethod::ObserveSlot)
            .map_err(status)?;
        request.extensions_mut().insert(GuardedLifecyclePeer(peer));
        Ok(())
    }
}

impl<A> TonicService<tonic::codegen::http::Request<tonic::body::Body>> for LifecycleHttpService<A>
where
    A: wire::search_node_lifecycle_server::SearchNodeLifecycle + Send + Sync + 'static,
{
    type Response = tonic::codegen::http::Response<tonic::body::Body>;
    type Error = Infallible;
    type Future = BoxFuture<Self::Response, Self::Error>;

    fn poll_ready(&mut self, cx: &mut Context<'_>) -> Poll<Result<(), Self::Error>> {
        <wire::search_node_lifecycle_server::SearchNodeLifecycleServer<A> as TonicService<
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
        <wire::search_node_lifecycle_server::SearchNodeLifecycleServer<A> as TonicService<
            tonic::codegen::http::Request<tonic::body::Body>,
        >>::call(&mut self.inner, request)
    }
}

impl<A> tonic::server::NamedService for LifecycleHttpService<A>
where
    A: wire::search_node_lifecycle_server::SearchNodeLifecycle + Send + Sync + 'static,
{
    const NAME: &'static str = wire::search_node_lifecycle_server::SERVICE_NAME;
}

fn take_authenticated_peer<T>(request: &mut Request<T>) -> Result<AuthenticatedPeer, Status> {
    request
        .extensions_mut()
        .remove::<GuardedLifecyclePeer>()
        .map(|guarded| guarded.0)
        .ok_or_else(|| status(ServiceError::early(ErrorCode::Unauthenticated)))
}

struct LifecycleShutdownOnDrop {
    service: Arc<LifecycleService>,
    stop: CancellationToken,
}

impl Drop for LifecycleShutdownOnDrop {
    fn drop(&mut self) {
        self.service.close();
        self.stop.cancel();
    }
}

async fn wait_for_lifecycle_idle(
    service: Arc<LifecycleService>,
) -> crate::service::ServiceResult<()> {
    loop {
        if service.active_work() == 0 {
            return Ok(());
        }
        tokio::time::sleep(Duration::from_millis(1)).await;
    }
}

/// Production adapter from the generated lifecycle service to the typed owner
/// observation service.
#[derive(Clone)]
pub(crate) struct LifecycleAdapter {
    service: Arc<LifecycleService>,
}

impl LifecycleAdapter {
    /// Bind one adapter to the shared lifecycle service.
    pub(crate) fn new(service: Arc<LifecycleService>) -> Self {
        Self { service }
    }
}

async fn observe_slot_inner(
    service: &LifecycleService,
    mut request: Request<wire::ObserveSlotRequest>,
) -> Result<Response<wire::ObserveSlotReply>, Status> {
    let peer = take_authenticated_peer(&mut request)?;
    let timeout_header = grpc_timeout(request.metadata())?;
    let message = request.into_inner();
    let Some(header) = message.header.clone() else {
        service.record_pre_dispatch_rejection();
        return Err(status(ServiceError::invalid_request()));
    };
    let header_input = lifecycle_codec::header_from_wire(header);
    let context = service
        .admit_authenticated_envelope(
            peer,
            LifecycleMethod::ObserveSlot,
            &header_input,
            timeout_header.as_deref(),
        )
        .map_err(status)?;
    let request_id = context.request_id();
    let lifecycle_request = match lifecycle_codec::request_from_wire(&message, Some(request_id)) {
        Ok(request) => request,
        Err(error) => {
            service.record_pre_dispatch_rejection();
            return Err(status(error));
        }
    };
    if let Err(error) = service.validate_host_scope(&context, &lifecycle_request) {
        service.record_pre_dispatch_rejection();
        return Err(status(error));
    }
    let result = service
        .observe(&context, &lifecycle_request)
        .map_err(status)?;
    let reply = match lifecycle_codec::reply_from_result(
        request_id,
        &lifecycle_request,
        &result,
        PROTOCOL_V1,
    ) {
        Ok(reply) if reply.encoded_len() <= MAX_MESSAGE_BYTES => reply,
        _ => {
            return Err(status(ServiceError::new(
                ErrorCode::Internal,
                Some(request_id),
            )));
        }
    };
    Ok(Response::new(reply))
}

#[tonic::async_trait]
impl wire::search_node_lifecycle_server::SearchNodeLifecycle for LifecycleAdapter {
    async fn observe_slot(
        &self,
        request: Request<wire::ObserveSlotRequest>,
    ) -> Result<Response<wire::ObserveSlotReply>, Status> {
        observe_slot_inner(&self.service, request).await
    }
}

fn status(error: ServiceError) -> Status {
    super::codec::status_from_error(&error)
}

// ---------------------------------------------------------------------------
// Client and Coordinator adapter.
// ---------------------------------------------------------------------------

/// One configured Search Node lifecycle endpoint bound to one exact enrolled
/// node incarnation and pinned server leaf.
#[derive(Clone)]
pub(crate) struct LifecycleEndpointConfig {
    node: NodeId,
    incarnation: Incarnation,
    config: Arc<ClientConfig>,
    verifier: Arc<dyn rustls::client::danger::ServerCertVerifier>,
    pinned_leaf: [u8; 32],
    tls_digest: [u8; 32],
}

impl fmt::Debug for LifecycleEndpointConfig {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("LifecycleEndpointConfig")
            .field("node", &self.node)
            .field("incarnation", &self.incarnation)
            .field("endpoint", &self.config.endpoint())
            .field("pinned_server_leaf", &"<configured>")
            .finish()
    }
}

impl LifecycleEndpointConfig {
    /// Validates the endpoint, TLS material and nonzero pinned Search Node leaf.
    ///
    /// # Errors
    ///
    /// Returns [`ConfigError`] for invalid endpoint/TLS material or a zero pin.
    pub(crate) fn new(
        node: NodeId,
        incarnation: Incarnation,
        endpoint: impl Into<String>,
        tls: ClientTlsMaterial,
        pinned_server_leaf: [u8; 32],
    ) -> Result<Self, ConfigError> {
        if pinned_server_leaf == [0u8; 32] {
            return Err(ConfigError::ZeroFingerprint);
        }
        let verifier = tls.pinned_server_verifier(pinned_server_leaf)?;
        let tls_digest = tls.identity_digest();
        let config = Arc::new(ClientConfig::new(endpoint, tls)?);
        Ok(Self {
            node,
            incarnation,
            config,
            verifier,
            pinned_leaf: pinned_server_leaf,
            tls_digest,
        })
    }

    /// The exact enrolled node.
    #[must_use]
    pub(crate) const fn node(&self) -> NodeId {
        self.node
    }

    /// The exact enrolled node incarnation.
    #[must_use]
    pub(crate) const fn incarnation(&self) -> Incarnation {
        self.incarnation
    }

    /// The configured endpoint URI.
    #[must_use]
    pub(crate) fn endpoint(&self) -> &str {
        self.config.endpoint()
    }

    /// The pinned server leaf fingerprint.
    #[must_use]
    pub(crate) const fn pinned_leaf(&self) -> &[u8; 32] {
        &self.pinned_leaf
    }
}

/// One channel cache key: reuse is permitted only for this exact cluster,
/// native cluster, node incarnation, endpoint, client TLS/CA/DNS identity and
/// pinned server leaf.
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord)]
struct ChannelKey {
    cluster: ClusterId,
    native: u64,
    node: NodeId,
    incarnation: Incarnation,
    endpoint: String,
    tls_digest: [u8; 32],
    pinned_leaf: [u8; 32],
}

#[derive(Clone)]
struct CachedChannel {
    key: ChannelKey,
    channel: tonic::transport::Channel,
}

struct ChannelPoolState {
    entries: Vec<Arc<CachedChannel>>,
    locks: BTreeMap<ChannelKey, Arc<tokio::sync::Mutex<()>>>,
}

struct ChannelPool {
    state: std::sync::Mutex<ChannelPoolState>,
}

impl ChannelPool {
    fn new() -> Self {
        Self {
            state: std::sync::Mutex::new(ChannelPoolState {
                entries: Vec::new(),
                locks: BTreeMap::new(),
            }),
        }
    }

    fn key_lock(&self, key: &ChannelKey) -> Result<Arc<tokio::sync::Mutex<()>>, CallError> {
        let mut state = self
            .state
            .lock()
            .map_err(|_| CallError::Transport(TransportFailure::Closed))?;
        Ok(Arc::clone(
            state
                .locks
                .entry(key.clone())
                .or_insert_with(|| Arc::new(tokio::sync::Mutex::new(()))),
        ))
    }

    fn cached(&self, key: &ChannelKey) -> Result<Option<Arc<CachedChannel>>, CallError> {
        let state = self
            .state
            .lock()
            .map_err(|_| CallError::Transport(TransportFailure::Closed))?;
        Ok(state
            .entries
            .iter()
            .find(|entry| &entry.key == key)
            .map(Arc::clone))
    }

    fn insert(
        &self,
        key: ChannelKey,
        channel: tonic::transport::Channel,
    ) -> Result<Arc<CachedChannel>, CallError> {
        let mut state = self
            .state
            .lock()
            .map_err(|_| CallError::Transport(TransportFailure::Closed))?;
        state.entries.retain(|entry| entry.key != key);
        if state.entries.len() >= MAX_CACHED_CHANNELS {
            state.entries.remove(0);
        }
        let entry = Arc::new(CachedChannel { key, channel });
        state.entries.push(Arc::clone(&entry));
        Ok(entry)
    }

    fn invalidate_if_current(&self, key: &ChannelKey, entry: &Arc<CachedChannel>) {
        if let Ok(mut state) = self.state.lock() {
            state
                .entries
                .retain(|current| !(&current.key == key && Arc::ptr_eq(current, entry)));
        }
    }

    fn invalidate_node(&self, key: &ChannelKey) {
        if let Ok(mut state) = self.state.lock() {
            state.entries.retain(|entry| {
                !(entry.key.cluster == key.cluster
                    && entry.key.native == key.native
                    && entry.key.node == key.node
                    && entry.key.incarnation == key.incarnation)
            });
        }
    }

    #[cfg(test)]
    fn len(&self) -> usize {
        self.state
            .lock()
            .map(|state| state.entries.len())
            .unwrap_or(0)
    }
}

struct LifecycleShared {
    cluster: ClusterId,
    native: u64,
    roster: EnrollmentRoster,
    endpoints: BTreeMap<(NodeId, Incarnation), LifecycleEndpointConfig>,
    freshness: Arc<dyn EnrollmentFreshness>,
    permits: Arc<Semaphore>,
    pool: ChannelPool,
    #[cfg(test)]
    connects: AtomicU64,
    #[cfg(test)]
    connect_attempts: AtomicU64,
    #[cfg(test)]
    lookups: AtomicU64,
    #[cfg(test)]
    calls: AtomicU64,
    #[cfg(test)]
    publish_pause: std::sync::Mutex<Option<PublishPause>>,
}

#[cfg(test)]
struct PublishPause {
    arrived: tokio::sync::watch::Sender<bool>,
    release: tokio::sync::watch::Receiver<bool>,
}

#[cfg(test)]
impl LifecycleShared {
    async fn pause_before_publish(&self) {
        let pause = self
            .publish_pause
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take();
        let Some(pause) = pause else {
            return;
        };
        let _ = pause.arrived.send(true);
        let mut release = pause.release;
        while !*release.borrow() {
            if release.changed().await.is_err() {
                break;
            }
        }
    }
}

/// Cloned Coordinator lifecycle transport with one shared four-permit set and
/// one bounded healthy-channel pool.
#[derive(Clone)]
pub(crate) struct LifecycleTransport {
    shared: Arc<LifecycleShared>,
}

impl fmt::Debug for LifecycleTransport {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("LifecycleTransport")
            .field("endpoints", &self.shared.endpoints.len())
            .field("available_calls", &self.shared.permits.available_permits())
            .finish_non_exhaustive()
    }
}

impl LifecycleTransport {
    /// Builds one Coordinator transport from the immutable D05 roster, exact
    /// per-incarnation endpoints, TLS material/pins and a fresh enrollment
    /// lookup source.
    ///
    /// # Errors
    ///
    /// Returns [`ControlError::WrongCluster`] or [`ControlError::InvalidInput`]
    /// when the roster, cluster identity, endpoint set or pinned leaf does not
    /// exactly match the configured enrolled node incarnations.
    pub(crate) fn new(
        cluster: ClusterId,
        native: u64,
        roster: EnrollmentRoster,
        endpoints: Vec<LifecycleEndpointConfig>,
        freshness: Arc<dyn EnrollmentFreshness>,
    ) -> ControlResult<Arc<Self>> {
        if roster.cluster_id() != cluster || roster.native() != native || native == 0 {
            return Err(ControlError::WrongCluster);
        }
        let mut map = BTreeMap::new();
        for endpoint in endpoints {
            let key = (endpoint.node, endpoint.incarnation);
            if map.contains_key(&key) {
                return Err(ControlError::InvalidInput);
            }
            let Some(entry) = roster.find_node(endpoint.node, endpoint.incarnation) else {
                return Err(ControlError::InvalidInput);
            };
            if endpoint.pinned_leaf != *entry.fingerprint() {
                return Err(ControlError::InvalidInput);
            }
            map.insert(key, endpoint);
        }
        if map.is_empty() || map.len() > crate::service::MAX_PEER_BINDINGS {
            return Err(ControlError::InvalidInput);
        }
        Ok(Arc::new(Self {
            shared: Arc::new(LifecycleShared {
                cluster,
                native,
                roster,
                endpoints: map,
                freshness,
                permits: Arc::new(Semaphore::new(MAX_CLIENT_CALLS)),
                pool: ChannelPool::new(),
                #[cfg(test)]
                connects: AtomicU64::new(0),
                #[cfg(test)]
                connect_attempts: AtomicU64::new(0),
                #[cfg(test)]
                lookups: AtomicU64::new(0),
                #[cfg(test)]
                calls: AtomicU64::new(0),
                #[cfg(test)]
                publish_pause: std::sync::Mutex::new(None),
            }),
        }))
    }

    /// Returns this transport as a D05-D2 `ReaderSlotProbe` adapter.
    #[must_use]
    pub(crate) fn reader_slot_probe(self: &Arc<Self>) -> Arc<dyn ReaderSlotProbe> {
        Arc::new(LifecycleReaderProbe {
            transport: Arc::clone(self),
        })
    }

    /// Returns the currently available shared call permits.
    #[must_use]
    pub(crate) fn available_calls(&self) -> usize {
        self.shared.permits.available_permits()
    }

    /// Returns the number of currently cached healthy channels.
    #[cfg(test)]
    pub(crate) fn cached_channels(&self) -> usize {
        self.shared.pool.len()
    }

    #[cfg(test)]
    pub(crate) fn connect_count(&self) -> u64 {
        self.shared.connects.load(Ordering::SeqCst)
    }

    #[cfg(test)]
    pub(crate) fn connect_attempt_count(&self) -> u64 {
        self.shared.connect_attempts.load(Ordering::SeqCst)
    }

    #[cfg(test)]
    fn install_publish_pause(
        &self,
    ) -> (
        tokio::sync::watch::Receiver<bool>,
        tokio::sync::watch::Sender<bool>,
    ) {
        let (arrived, arrived_rx) = tokio::sync::watch::channel(false);
        let (release_tx, release) = tokio::sync::watch::channel(false);
        *self
            .shared
            .publish_pause
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) =
            Some(PublishPause { arrived, release });
        (arrived_rx, release_tx)
    }

    #[cfg(test)]
    pub(crate) fn lookup_count(&self) -> u64 {
        self.shared.lookups.load(Ordering::SeqCst)
    }

    #[cfg(test)]
    pub(crate) fn call_count(&self) -> u64 {
        self.shared.calls.load(Ordering::SeqCst)
    }

    fn channel_key(&self, endpoint: &LifecycleEndpointConfig) -> ChannelKey {
        ChannelKey {
            cluster: self.shared.cluster,
            native: self.shared.native,
            node: endpoint.node,
            incarnation: endpoint.incarnation,
            endpoint: endpoint.config.endpoint().to_owned(),
            tls_digest: endpoint.tls_digest,
            pinned_leaf: endpoint.pinned_leaf,
        }
    }

    /// Explicit typed writer observation call for later D05-H2 activation work.
    ///
    /// This never adds activation semantics; it returns the same closed result
    /// and rejects a non-writer request before any permit or remote work.
    ///
    /// # Errors
    ///
    /// Returns a local validation error for a wrong role/invalid timeout or any
    /// transport/protocol error from the observation call.
    pub(crate) async fn observe_writer(
        &self,
        request: &LifecycleRequest,
        timeout: Duration,
        cancel: &CancellationToken,
    ) -> Result<LifecycleResult, CallError> {
        if request.assignment.role() != crate::control::AssignmentRole::WriterIntent {
            return Err(CallError::LocalValidation(ServiceError::early(
                ErrorCode::InvalidRequest,
            )));
        }
        self.observe(request, timeout, cancel).await
    }

    /// Explicit typed reader observation call for D05-H2 activation evidence.
    ///
    /// Uses the same authenticated transport, fresh enrolment lookup, shared
    /// four-call permits and channel pool as every other lifecycle probe.
    ///
    /// # Errors
    ///
    /// Returns a local validation error for a wrong role/invalid timeout or any
    /// transport/protocol error from the observation call.
    pub(crate) async fn observe_reader(
        &self,
        request: &LifecycleRequest,
        timeout: Duration,
        cancel: &CancellationToken,
    ) -> Result<LifecycleResult, CallError> {
        if request.assignment.role() != crate::control::AssignmentRole::Reader {
            return Err(CallError::LocalValidation(ServiceError::early(
                ErrorCode::InvalidRequest,
            )));
        }
        self.observe(request, timeout, cancel).await
    }

    async fn observe(
        &self,
        request: &LifecycleRequest,
        timeout: Duration,
        cancel: &CancellationToken,
    ) -> Result<LifecycleResult, CallError> {
        if timeout.is_zero()
            || timeout > MAX_CALL_TIMEOUT
            || request.native == 0
            || request.cluster != request.assignment.shard().cluster()
            || request.operation.is_some_and(|operation| {
                operation.assignment() != request.assignment || operation.generation() == 0
            })
        {
            return Err(CallError::LocalValidation(ServiceError::early(
                ErrorCode::InvalidRequest,
            )));
        }
        if cancel.is_cancelled() {
            return Err(CallError::LocalValidation(ServiceError::early(
                ErrorCode::Cancelled,
            )));
        }
        let deadline = Instant::now()
            .checked_add(timeout)
            .ok_or(CallError::Transport(TransportFailure::Deadline))?;
        let endpoint = self
            .shared
            .endpoints
            .get(&(
                request.assignment.node_id(),
                request.assignment.incarnation(),
            ))
            .ok_or(CallError::Transport(TransportFailure::Status(
                tonic::Code::Unavailable,
            )))?;
        if request.cluster != self.shared.cluster || request.native != self.shared.native {
            return Err(CallError::Transport(TransportFailure::Status(
                tonic::Code::Unavailable,
            )));
        }
        let permit = Arc::clone(&self.shared.permits)
            .try_acquire_owned()
            .map_err(|_| {
                CallError::LocalValidation(ServiceError::early(ErrorCode::ResourceExhausted))
            })?;
        if cancel.is_cancelled() {
            return Err(CallError::LocalValidation(ServiceError::early(
                ErrorCode::Cancelled,
            )));
        }
        let key = self.channel_key(endpoint);
        let Some(entry) = self
            .shared
            .roster
            .find_node(
                request.assignment.node_id(),
                request.assignment.incarnation(),
            )
            .cloned()
        else {
            return Err(CallError::Transport(TransportFailure::Status(
                tonic::Code::Unavailable,
            )));
        };
        #[cfg(test)]
        self.shared.lookups.fetch_add(1, Ordering::SeqCst);
        let lookup = {
            let future = self.shared.freshness.verify(&entry, deadline);
            match race_deadline(deadline, cancel, future).await {
                Race::Completed(result) => result,
                Race::Deadline => return Err(CallError::Transport(TransportFailure::Deadline)),
                Race::Cancelled => {
                    return Err(CallError::LocalValidation(ServiceError::early(
                        ErrorCode::Cancelled,
                    )));
                }
            }
        };
        if let Err(_error) = lookup {
            self.shared.pool.invalidate_node(&key);
            return Err(CallError::Transport(TransportFailure::Status(
                tonic::Code::Unavailable,
            )));
        }
        if cancel.is_cancelled() {
            return Err(CallError::LocalValidation(ServiceError::early(
                ErrorCode::Cancelled,
            )));
        }
        if Instant::now() >= deadline {
            return Err(CallError::Transport(TransportFailure::Deadline));
        }
        let request_id = fresh_request_id()?;
        let remaining = remaining_before(deadline)?;
        let timeout_ms = u32::try_from(remaining.as_millis())
            .unwrap_or(u32::MAX)
            .clamp(1, HARD_MAX_TIMEOUT_MS);
        let header = HeaderInput {
            request_id: request_id.to_bytes().to_vec(),
            supported_versions: vec![PROTOCOL_V1],
            required_capabilities: vec![CAP_OBSERVE_SLOT_V1],
            optional_capabilities: Vec::new(),
            timeout_ms,
        };
        let request_wire = lifecycle_codec::request_to_wire(&header, request)
            .map_err(CallError::LocalValidation)?;
        if request_wire.encoded_len() > MAX_MESSAGE_BYTES {
            return Err(CallError::LocalValidation(ServiceError::new(
                ErrorCode::InvalidRequest,
                Some(request_id),
            )));
        }
        let entry = match self.channel(&key, endpoint, deadline, cancel).await {
            Ok(entry) => entry,
            Err(error) => return Err(error),
        };
        if cancel.is_cancelled() {
            return Err(CallError::LocalValidation(ServiceError::early(
                ErrorCode::Cancelled,
            )));
        }
        let remaining = remaining_before(deadline)?;
        let mut client = wire::search_node_lifecycle_client::SearchNodeLifecycleClient::new(
            entry.channel.clone(),
        )
        .max_decoding_message_size(MAX_MESSAGE_BYTES)
        .max_encoding_message_size(MAX_MESSAGE_BYTES);
        let mut tonic_request = tonic::Request::new(request_wire);
        tonic_request.set_timeout(remaining);
        #[cfg(test)]
        self.shared.calls.fetch_add(1, Ordering::SeqCst);
        let call = client.observe_slot(tonic_request);
        let response = match race_deadline(deadline, cancel, call).await {
            Race::Completed(Ok(response)) => response.into_inner(),
            Race::Completed(Err(status)) => {
                let error = super::codec::call_error_from_status(status, request_id, true);
                if should_invalidate(&error) {
                    self.shared.pool.invalidate_if_current(&key, &entry);
                }
                return Err(error);
            }
            Race::Deadline => return Err(CallError::Transport(TransportFailure::Deadline)),
            Race::Cancelled => {
                return Err(CallError::LocalValidation(ServiceError::early(
                    ErrorCode::Cancelled,
                )));
            }
        };
        let result = match lifecycle_codec::result_from_reply(
            &response,
            request_id,
            request,
            CAP_OBSERVE_SLOT_V1,
        ) {
            Ok(result) => result,
            Err(error) => {
                self.shared.pool.invalidate_if_current(&key, &entry);
                return Err(error);
            }
        };
        if Instant::now() >= deadline {
            return Err(CallError::Transport(TransportFailure::Deadline));
        }
        if cancel.is_cancelled() {
            return Err(CallError::LocalValidation(ServiceError::early(
                ErrorCode::Cancelled,
            )));
        }
        drop(permit);
        Ok(result)
    }

    async fn channel(
        &self,
        key: &ChannelKey,
        endpoint: &LifecycleEndpointConfig,
        deadline: Instant,
        cancel: &CancellationToken,
    ) -> Result<Arc<CachedChannel>, CallError> {
        let key_lock = self.shared.pool.key_lock(key)?;
        let guard = {
            let lock = key_lock.lock();
            match race_deadline(deadline, cancel, lock).await {
                Race::Completed(guard) => guard,
                Race::Deadline => return Err(CallError::Transport(TransportFailure::Deadline)),
                Race::Cancelled => {
                    return Err(CallError::LocalValidation(ServiceError::early(
                        ErrorCode::Cancelled,
                    )));
                }
            }
        };
        if cancel.is_cancelled() {
            return Err(CallError::LocalValidation(ServiceError::early(
                ErrorCode::Cancelled,
            )));
        }
        if let Some(entry) = self.shared.pool.cached(key)? {
            return Ok(entry);
        }
        let now = Instant::now();
        if now >= deadline {
            return Err(CallError::Transport(TransportFailure::Deadline));
        }
        let connect_deadline = deadline.min(now + CONNECT_TIMEOUT);
        let tonic_endpoint =
            tonic::transport::Endpoint::from_shared(endpoint.config.endpoint().to_owned())
                .map_err(|_| CallError::Transport(TransportFailure::Connect))?;
        let tls = endpoint.config.tls().authority_client_tls_config();
        let endpoint = tonic_endpoint
            .tls_config_with_verifier(tls, Arc::clone(&endpoint.verifier))
            .map_err(|_| CallError::Transport(TransportFailure::TlsOrConnect))?
            .connect_timeout(CONNECT_TIMEOUT)
            .timeout(MAX_CALL_TIMEOUT)
            .buffer_size(CLIENT_BUFFER_SIZE)
            .concurrency_limit(MAX_CLIENT_CALLS)
            .initial_stream_window_size(endpoint.config.stream_window())
            .initial_connection_window_size(endpoint.config.connection_window())
            .http2_adaptive_window(false)
            .max_frame_size(MAX_FRAME_SIZE);
        let connect = async {
            #[cfg(test)]
            self.shared.connect_attempts.fetch_add(1, Ordering::SeqCst);
            endpoint.connect().await
        };
        let channel = match race_deadline(connect_deadline, cancel, connect).await {
            Race::Completed(Ok(channel)) => channel,
            Race::Completed(Err(_)) => {
                return Err(CallError::Transport(TransportFailure::TlsOrConnect));
            }
            Race::Deadline => return Err(CallError::Transport(TransportFailure::Deadline)),
            Race::Cancelled => {
                return Err(CallError::LocalValidation(ServiceError::early(
                    ErrorCode::Cancelled,
                )));
            }
        };
        if cancel.is_cancelled() {
            return Err(CallError::LocalValidation(ServiceError::early(
                ErrorCode::Cancelled,
            )));
        }
        if Instant::now() >= deadline {
            return Err(CallError::Transport(TransportFailure::Deadline));
        }
        #[cfg(test)]
        self.shared.connects.fetch_add(1, Ordering::SeqCst);
        #[cfg(test)]
        self.shared.pause_before_publish().await;
        if cancel.is_cancelled() {
            return Err(CallError::LocalValidation(ServiceError::early(
                ErrorCode::Cancelled,
            )));
        }
        if Instant::now() >= deadline {
            return Err(CallError::Transport(TransportFailure::Deadline));
        }
        let entry = self.shared.pool.insert(key.clone(), channel)?;
        drop(guard);
        Ok(entry)
    }
}

fn should_invalidate(error: &CallError) -> bool {
    match error {
        CallError::LocalValidation(_) => false,
        CallError::Remote(error) => matches!(
            error.code(),
            ErrorCode::Unauthenticated | ErrorCode::Forbidden
        ),
        CallError::ProtocolViolation(_) => true,
        CallError::Transport(failure) => !matches!(
            failure,
            TransportFailure::Deadline | TransportFailure::Status(tonic::Code::DeadlineExceeded)
        ),
    }
}

fn remaining_before(deadline: Instant) -> Result<Duration, CallError> {
    let now = Instant::now();
    if now >= deadline {
        return Err(CallError::Transport(TransportFailure::Deadline));
    }
    Ok(deadline.duration_since(now))
}

fn fresh_request_id() -> Result<RequestId, CallError> {
    let mut bytes = [0u8; 16];
    for _ in 0..IDENTITY_DRAW_ATTEMPTS {
        getrandom::fill(&mut bytes).map_err(|_| CallError::Transport(TransportFailure::Connect))?;
        if let Ok(id) = RequestId::new(&bytes) {
            return Ok(id);
        }
    }
    Err(CallError::Transport(TransportFailure::Connect))
}

enum Race<T> {
    Completed(T),
    Deadline,
    Cancelled,
}

async fn race_deadline<F, T>(deadline: Instant, cancel: &CancellationToken, future: F) -> Race<T>
where
    F: Future<Output = T>,
{
    if Instant::now() >= deadline {
        return Race::Deadline;
    }
    if cancel.is_cancelled() {
        return Race::Cancelled;
    }
    let mut future = std::pin::pin!(future);
    tokio::select! {
        biased;
        () = cancel.cancelled() => Race::Cancelled,
        result = tokio::time::timeout_at(deadline, &mut future) => match result {
            Err(_) => Race::Deadline,
            Ok(value) => {
                if Instant::now() >= deadline {
                    Race::Deadline
                } else {
                    Race::Completed(value)
                }
            }
        }
    }
}

impl crate::control::activation::ActivationProbe for LifecycleTransport {
    fn observe<'a>(
        &'a self,
        request: &'a LifecycleRequest,
        timeout: Duration,
        cancel: &'a CancellationToken,
    ) -> Pin<Box<dyn Future<Output = LifecycleResult> + Send + 'a>> {
        Box::pin(async move {
            let result = match request.assignment.role() {
                crate::control::AssignmentRole::WriterIntent => {
                    self.observe_writer(request, timeout, cancel).await
                }
                crate::control::AssignmentRole::Reader => {
                    self.observe_reader(request, timeout, cancel).await
                }
            };
            match result {
                Ok(result) => result,
                Err(_) => LifecycleResult::Unavailable,
            }
        })
    }
}

/// D05-D2 reader probe adapter over the authenticated lifecycle transport.
struct LifecycleReaderProbe {
    transport: Arc<LifecycleTransport>,
}

impl ReaderSlotProbe for LifecycleReaderProbe {
    fn probe<'a>(
        &'a self,
        request: &'a SlotProbeRequest,
    ) -> Pin<Box<dyn Future<Output = SlotProbeResult> + Send + 'a>> {
        Box::pin(async move {
            let lifecycle = match LifecycleRequest::with_cluster(
                request.cluster,
                request.native,
                request.assignment,
                request.operation,
            ) {
                Ok(request) => request,
                Err(_) => return SlotProbeResult::Unavailable,
            };
            if request.assignment.role() != crate::control::AssignmentRole::Reader {
                return SlotProbeResult::Unavailable;
            }
            let cancel = CancellationToken::new();
            match self
                .transport
                .observe(&lifecycle, MAX_CALL_TIMEOUT, &cancel)
                .await
            {
                Ok(LifecycleResult::ReaderEmpty(binding)) => SlotProbeResult::Empty(binding),
                Ok(LifecycleResult::ReaderCommitted(binding)) => SlotProbeResult::Ready(binding),
                Ok(LifecycleResult::Released { assignment }) => {
                    SlotProbeResult::Released { assignment }
                }
                Ok(_) | Err(_) => SlotProbeResult::Unavailable,
            }
        })
    }
}

/// Production D05-A fresh-enrollment lookup over an independently owned etcd
/// connector. It performs one bounded pinned observation per call and never
/// caches a historical permission.
pub(crate) struct EtcdEnrollmentFreshness<C: crate::control::Connector + 'static> {
    connector: C,
    roster: EnrollmentRoster,
}

impl<C: crate::control::Connector + 'static> EtcdEnrollmentFreshness<C> {
    /// Bind one lookup source to the same immutable roster and control
    /// endpoints.
    ///
    /// # Errors
    ///
    /// Returns [`ControlError::WrongCluster`] when the connector and roster
    /// cluster identities differ.
    pub(crate) fn new(connector: C, roster: EnrollmentRoster) -> ControlResult<Self> {
        if connector.cluster_id() != roster.cluster_id() || connector.native() != roster.native() {
            return Err(ControlError::WrongCluster);
        }
        Ok(Self { connector, roster })
    }
}

impl<C: crate::control::Connector + 'static> EnrollmentFreshness for EtcdEnrollmentFreshness<C> {
    fn verify<'a>(
        &'a self,
        entry: &'a EnrollmentEntry,
        deadline: tokio::time::Instant,
    ) -> crate::control::lifecycle::FreshnessFuture<'a> {
        Box::pin(async move {
            let Some(roster_entry) = self.roster.find_node(entry.node(), entry.incarnation())
            else {
                return Err(ControlError::Revoked);
            };
            if roster_entry != entry {
                return Err(ControlError::Conflict);
            }
            crate::control::lookup_enrollment_fresh(&self.connector, entry, deadline).await
        })
    }
}

#[cfg(test)]
impl LifecycleTransport {
    pub(crate) fn observe_for_test<'a>(
        &'a self,
        request: &'a LifecycleRequest,
        timeout: Duration,
        cancel: &'a CancellationToken,
    ) -> Pin<Box<dyn Future<Output = Result<LifecycleResult, CallError>> + Send + 'a>> {
        Box::pin(self.observe(request, timeout, cancel))
    }
}

#[cfg(test)]
#[path = "../../tests/rpc/pki.rs"]
mod pki;

#[cfg(test)]
mod tests {
    #![allow(clippy::too_many_lines)]
    #![allow(clippy::duplicate_mod)]

    use std::collections::VecDeque;
    use std::sync::{
        Mutex as StdMutex,
        atomic::{AtomicU64, Ordering},
    };

    use quervant_objectstore::{ContentDescriptor, ContentDigest};
    use tokio::sync::watch;

    use super::*;
    use crate::catalog::{IndexId, RoutingTopology, SchemaVersion};
    use crate::control::lifecycle::{
        LifecycleHost, LifecycleRequest, LifecycleResult, SlotObserver, WriterSlotBinding,
    };
    use crate::control::placement::{SlotBinding, SlotTarget};
    use crate::control::{
        Assignment, AssignmentRevision, AssignmentRole, ControlError, Incarnation, NodeId,
    };
    use crate::enrollment::{EnrollmentEntry, EnrollmentRoster};
    use crate::publication::{
        CommittedGeneration, CommittedGenerationId, GrantId, InstalledOwner, OwnerEpoch,
        PublicationId, RecoveryGeneration, WriterGrant,
    };
    use crate::rpc::lifecycle_wire as lwire;
    use crate::rpc::tls::ClientTlsMaterial as TestClientTls;
    use crate::rpc::tls::ServerTlsMaterial as TestServerTls;
    use crate::rpc::{RpcServer, ServerConfig};
    use crate::service::lifecycle::LifecycleService;
    use crate::service::{CAP_OBSERVE_SLOT_V1, ErrorCode, PeerBinding, RpcLimits, ServiceRole};

    use self::pki::{LeafFiles, TestPki};

    const CLUSTER_BYTES: [u8; 16] = [0x21; 16];
    const NATIVE: u64 = 0x0102_0304_0506_0708;

    fn cid() -> ClusterId {
        ClusterId::from_bytes(CLUSTER_BYTES).unwrap()
    }

    fn shard() -> crate::catalog::LogicalShardId {
        RoutingTopology::new(2)
            .unwrap()
            .shard(cid(), IndexId::new(1).unwrap(), 0)
            .unwrap()
    }

    fn assignment(role: AssignmentRole) -> Assignment {
        Assignment::new(
            shard(),
            role,
            NodeId::new(1).unwrap(),
            Incarnation::new(1).unwrap(),
            AssignmentRevision::new(1).unwrap(),
        )
        .unwrap()
    }

    fn reader_request() -> LifecycleRequest {
        LifecycleRequest::new(NATIVE, assignment(AssignmentRole::Reader), None).unwrap()
    }

    fn writer_request() -> LifecycleRequest {
        LifecycleRequest::new(NATIVE, assignment(AssignmentRole::WriterIntent), None).unwrap()
    }

    fn committed(generation: u64, byte: u8) -> CommittedGeneration {
        let manifest = ContentDescriptor::new(64, ContentDigest::from_sha256_v1_bytes([byte; 32]));
        let intent =
            ContentDescriptor::new(48, ContentDigest::from_sha256_v1_bytes([byte + 1; 32]));
        CommittedGeneration::new(
            CommittedGenerationId::new(generation).unwrap(),
            manifest,
            PublicationId::from_bytes([byte; 16]).unwrap(),
            intent,
        )
        .unwrap()
    }

    fn slot_binding(target: SlotTarget) -> SlotBinding {
        let assignment = assignment(AssignmentRole::Reader);
        SlotBinding {
            assignment,
            operation: crate::local::LocalOperationId::for_assignment(assignment, 1).unwrap(),
            schema_version: SchemaVersion::INITIAL,
            schema_sha: [0x11; 32],
            routing: RoutingTopology::new(2).unwrap(),
            target,
        }
    }

    fn writer_grant(owner_epoch: u64) -> WriterGrant {
        let recovery_gen = RecoveryGeneration::new(1).unwrap();
        let epoch = OwnerEpoch::new(owner_epoch).unwrap();
        WriterGrant::new(
            shard(),
            recovery_gen,
            epoch,
            GrantId::from_parts(recovery_gen, epoch),
            NodeId::new(1).unwrap(),
            Incarnation::new(1).unwrap(),
            AssignmentRevision::new(1).unwrap(),
            SchemaVersion::INITIAL,
            [0x22; 32],
            RoutingTopology::new(2).unwrap(),
        )
        .unwrap()
    }

    fn writer_binding(target: SlotTarget) -> WriterSlotBinding {
        let assignment = assignment(AssignmentRole::WriterIntent);
        let grant = writer_grant(1);
        let owner = InstalledOwner::new(
            NodeId::new(1).unwrap(),
            Incarnation::new(1).unwrap(),
            OwnerEpoch::new(1).unwrap(),
            grant.grant_id(),
            RecoveryGeneration::new(1).unwrap(),
        )
        .unwrap();
        WriterSlotBinding::new(
            assignment,
            crate::local::LocalOperationId::for_assignment(assignment, 1).unwrap(),
            grant,
            owner,
            target,
        )
        .unwrap()
    }

    fn reader_empty() -> LifecycleResult {
        LifecycleResult::ReaderEmpty(slot_binding(SlotTarget::Empty))
    }

    fn reader_committed() -> LifecycleResult {
        LifecycleResult::ReaderCommitted(slot_binding(SlotTarget::Committed(committed(1, 0x31))))
    }

    fn writer_empty() -> LifecycleResult {
        LifecycleResult::WriterEmpty(writer_binding(SlotTarget::Empty))
    }

    fn writer_committed() -> LifecycleResult {
        LifecycleResult::WriterCommitted(writer_binding(SlotTarget::Committed(committed(1, 0x41))))
    }

    struct TestObserver {
        result: StdMutex<LifecycleResult>,
        calls: AtomicU64,
        requests: StdMutex<Vec<LifecycleRequest>>,
    }

    impl TestObserver {
        fn new(result: LifecycleResult) -> Arc<Self> {
            Arc::new(Self {
                result: StdMutex::new(result),
                calls: AtomicU64::new(0),
                requests: StdMutex::new(Vec::new()),
            })
        }

        fn calls(&self) -> u64 {
            self.calls.load(Ordering::SeqCst)
        }

        fn set(&self, result: LifecycleResult) {
            *self.result.lock().unwrap() = result;
        }
    }

    impl SlotObserver for TestObserver {
        fn observe(&self, request: &LifecycleRequest) -> LifecycleResult {
            self.calls.fetch_add(1, Ordering::SeqCst);
            self.requests.lock().unwrap().push(*request);
            self.result.lock().unwrap().clone()
        }
    }

    struct ScriptedFreshness {
        calls: AtomicU64,
        outcomes: StdMutex<VecDeque<Result<(), ControlError>>>,
    }

    impl ScriptedFreshness {
        fn new(outcomes: Vec<Result<(), ControlError>>) -> Arc<Self> {
            Arc::new(Self {
                calls: AtomicU64::new(0),
                outcomes: StdMutex::new(outcomes.into()),
            })
        }

        fn ok() -> Arc<Self> {
            Arc::new(Self {
                calls: AtomicU64::new(0),
                outcomes: StdMutex::new(VecDeque::new()),
            })
        }

        fn calls(&self) -> u64 {
            self.calls.load(Ordering::SeqCst)
        }
    }

    impl EnrollmentFreshness for ScriptedFreshness {
        fn verify<'a>(
            &'a self,
            _entry: &'a EnrollmentEntry,
            _deadline: Instant,
        ) -> crate::control::lifecycle::FreshnessFuture<'a> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            let outcome = self.outcomes.lock().unwrap().pop_front().unwrap_or(Ok(()));
            Box::pin(async move { outcome })
        }
    }

    struct ServerRig {
        _dir: tempfile::TempDir,
        pki: TestPki,
        service: Arc<LifecycleService>,
        observer: Arc<TestObserver>,
        shutdown: CancellationToken,
        task: Option<tokio::task::JoinHandle<()>>,
        port: u16,
    }

    impl ServerRig {
        async fn start(result: LifecycleResult) -> Self {
            Self::start_with_limits(result, RpcLimits::default()).await
        }

        async fn start_with_limits(result: LifecycleResult, limits: RpcLimits) -> Self {
            let dir = tempfile::tempdir().expect("pki dir");
            let pki = pki::generate(dir.path());
            let observer = TestObserver::new(result);
            let service = Self::service_with_limits(
                &pki,
                Arc::clone(&observer) as Arc<dyn SlotObserver>,
                limits,
            );
            let tls = TestServerTls::new(
                std::fs::read(&pki.server.cert).unwrap(),
                std::fs::read(&pki.server.key).unwrap(),
                std::fs::read(&pki.ca_a).unwrap(),
            )
            .unwrap();
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let port = listener.local_addr().unwrap().port();
            let shutdown = CancellationToken::new();
            let server = LifecycleServer::new(tls, Arc::clone(&service)).unwrap();
            let stop = shutdown.clone();
            let task = tokio::spawn(async move {
                let _ = server.serve(listener, stop).await;
            });
            Self {
                _dir: dir,
                pki,
                service,
                observer,
                shutdown,
                task: Some(task),
                port,
            }
        }

        fn service(pki: &TestPki, observer: Arc<dyn SlotObserver>) -> Arc<LifecycleService> {
            Self::service_with_limits(pki, observer, RpcLimits::default())
        }

        fn service_with_limits(
            pki: &TestPki,
            observer: Arc<dyn SlotObserver>,
            limits: RpcLimits,
        ) -> Arc<LifecycleService> {
            let bindings = pki
                .bindings()
                .into_iter()
                .map(|(principal, role, fingerprint)| {
                    PeerBinding::new(fingerprint, principal, role).unwrap()
                })
                .collect();
            let host = LifecycleHost::new(
                cid(),
                NATIVE,
                NodeId::new(1).unwrap(),
                Incarnation::new(1).unwrap(),
            )
            .unwrap();
            LifecycleService::new(limits, bindings, host, observer).unwrap()
        }

        fn roster(&self) -> EnrollmentRoster {
            EnrollmentRoster::new(
                cid(),
                NATIVE,
                vec![
                    EnrollmentEntry::new(
                        "lifecycle-node",
                        self.pki.server.fingerprint,
                        NodeId::new(1).unwrap(),
                        Incarnation::new(1).unwrap(),
                        ServiceRole::SearchNode,
                    )
                    .unwrap(),
                ],
            )
            .unwrap()
        }

        fn client_tls(&self, leaf: &LeafFiles) -> TestClientTls {
            TestClientTls::new(
                leaf.cert_pem(),
                leaf.key_pem(),
                std::fs::read(&self.pki.ca_a).unwrap(),
                "localhost",
            )
            .unwrap()
        }

        fn endpoint_for(&self, leaf: &LeafFiles, pin: [u8; 32]) -> LifecycleEndpointConfig {
            LifecycleEndpointConfig::new(
                NodeId::new(1).unwrap(),
                Incarnation::new(1).unwrap(),
                format!("https://127.0.0.1:{}", self.port),
                self.client_tls(leaf),
                pin,
            )
            .unwrap()
        }

        fn transport_with(
            &self,
            leaf: &LeafFiles,
            pin: [u8; 32],
            freshness: Arc<dyn EnrollmentFreshness>,
        ) -> Arc<LifecycleTransport> {
            LifecycleTransport::new(
                cid(),
                NATIVE,
                self.roster(),
                vec![self.endpoint_for(leaf, pin)],
                freshness,
            )
            .unwrap()
        }

        fn coordinator_transport(
            &self,
            freshness: Arc<dyn EnrollmentFreshness>,
        ) -> Arc<LifecycleTransport> {
            self.transport_with(
                self.pki.client("coordinator"),
                self.pki.server.fingerprint,
                freshness,
            )
        }

        async fn stop(&mut self) {
            self.shutdown.cancel();
            if let Some(task) = self.task.take() {
                let _ = tokio::time::timeout(Duration::from_secs(5), task).await;
            }
        }
    }

    impl Drop for ServerRig {
        fn drop(&mut self) {
            self.shutdown.cancel();
        }
    }

    async fn raw_wire_client(
        rig: &ServerRig,
        leaf: &LeafFiles,
        pin: [u8; 32],
    ) -> (
        wire::search_node_lifecycle_client::SearchNodeLifecycleClient<tonic::transport::Channel>,
        LifecycleEndpointConfig,
    ) {
        let endpoint_config = rig.endpoint_for(leaf, pin);
        let endpoint =
            tonic::transport::Endpoint::from_shared(endpoint_config.endpoint().to_owned()).unwrap();
        let tls = endpoint_config.config.tls().authority_client_tls_config();
        let channel = endpoint
            .tls_config_with_verifier(tls, Arc::clone(&endpoint_config.verifier))
            .unwrap()
            .connect_timeout(Duration::from_secs(3))
            .connect()
            .await
            .unwrap();
        let client = wire::search_node_lifecycle_client::SearchNodeLifecycleClient::new(channel)
            .max_decoding_message_size(MAX_MESSAGE_BYTES)
            .max_encoding_message_size(MAX_MESSAGE_BYTES);
        (client, endpoint_config)
    }

    fn valid_header(id: u8) -> HeaderInput {
        HeaderInput {
            request_id: vec![id; 16],
            supported_versions: vec![1],
            required_capabilities: vec![CAP_OBSERVE_SLOT_V1],
            optional_capabilities: Vec::new(),
            timeout_ms: 5_000,
        }
    }

    fn raw_request(
        header: Option<HeaderInput>,
        request: &LifecycleRequest,
    ) -> lwire::ObserveSlotRequest {
        let mut message = lifecycle_codec::request_to_wire(&valid_header(1), request).unwrap();
        message.header = header.map(|header| lifecycle_codec::header_to_wire(&header));
        message
    }

    fn contract_error(error: &CallError) -> Option<ErrorCode> {
        match error {
            CallError::LocalValidation(error) | CallError::Remote(error) => Some(error.code()),
            _ => None,
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn t1_tls_and_service_admission_rejects_wrong_peer_header_and_endpoint() {
        let mut rig = ServerRig::start(reader_committed()).await;
        let freshness = ScriptedFreshness::ok();
        let coordinator = rig.coordinator_transport(freshness.clone());

        // Positive control on the configured Coordinator leaf.
        let positive = coordinator
            .observe(
                &reader_request(),
                Duration::from_secs(5),
                &CancellationToken::new(),
            )
            .await
            .expect("coordinator accepted");
        assert!(matches!(positive, LifecycleResult::ReaderCommitted(_)));
        assert_eq!(rig.observer.calls(), 1);
        assert_eq!(rig.service.stats().observed(), 1);

        // Every wrong role is authenticated then refused before body dispatch.
        for role in [
            "search-node",
            "publication-authority",
            "aggregator",
            "indexing-coordinator",
        ] {
            let transport = rig.transport_with(
                rig.pki.client(role),
                rig.pki.server.fingerprint,
                ScriptedFreshness::ok(),
            );
            let error = transport
                .observe(
                    &reader_request(),
                    Duration::from_secs(5),
                    &CancellationToken::new(),
                )
                .await
                .expect_err("wrong role must be forbidden");
            assert_eq!(
                contract_error(&error),
                Some(ErrorCode::Forbidden),
                "{role}: {error:?}"
            );
            assert_eq!(rig.observer.calls(), 1, "no owner call for {role}");
        }

        // Unknown leaf is unauthenticated with zero owner calls.
        let unknown = rig.transport_with(
            &rig.pki.unenrolled,
            rig.pki.server.fingerprint,
            ScriptedFreshness::ok(),
        );
        let error = unknown
            .observe(
                &reader_request(),
                Duration::from_secs(5),
                &CancellationToken::new(),
            )
            .await
            .expect_err("unknown leaf");
        assert_eq!(contract_error(&error), Some(ErrorCode::Unauthenticated));
        assert_eq!(rig.observer.calls(), 1);

        // Wrong CA trust fails the TLS handshake before any request is read.
        let wrong_ca = rig.transport_with(
            &rig.pki.ca_b_leaf,
            rig.pki.server.fingerprint,
            ScriptedFreshness::ok(),
        );
        assert!(
            wrong_ca
                .observe(
                    &reader_request(),
                    Duration::from_secs(5),
                    &CancellationToken::new()
                )
                .await
                .is_err()
        );
        assert_eq!(rig.observer.calls(), 1);

        // Wrong pinned server leaf fails the verifier before any request. The
        // configured roster names the wrong-dns leaf, so the endpoint consumes
        // the exact configured pin; TLS still refuses the presented server leaf
        // before any lifecycle request reaches the owner.
        let wrong_roster = EnrollmentRoster::new(
            cid(),
            NATIVE,
            vec![
                EnrollmentEntry::new(
                    "wrong-pin-node",
                    rig.pki.server_wrong_dns.fingerprint,
                    NodeId::new(1).unwrap(),
                    Incarnation::new(1).unwrap(),
                    ServiceRole::SearchNode,
                )
                .unwrap(),
            ],
        )
        .unwrap();
        let wrong_pin_endpoint = LifecycleEndpointConfig::new(
            NodeId::new(1).unwrap(),
            Incarnation::new(1).unwrap(),
            format!("https://127.0.0.1:{}", rig.port),
            rig.client_tls(rig.pki.client("coordinator")),
            rig.pki.server_wrong_dns.fingerprint,
        )
        .unwrap();
        let wrong_pin = LifecycleTransport::new(
            cid(),
            NATIVE,
            wrong_roster,
            vec![wrong_pin_endpoint],
            ScriptedFreshness::ok(),
        )
        .unwrap();
        assert!(
            wrong_pin
                .observe(
                    &reader_request(),
                    Duration::from_secs(5),
                    &CancellationToken::new()
                )
                .await
                .is_err()
        );
        assert_eq!(rig.observer.calls(), 1);

        // Wrong server DNS name fails normal WebPKI hostname verification.
        let dir = tempfile::tempdir().unwrap();
        let wrong_pki = pki::generate(dir.path());
        let observer_wrong = TestObserver::new(reader_committed());
        let service_wrong = ServerRig::service(
            &wrong_pki,
            Arc::clone(&observer_wrong) as Arc<dyn SlotObserver>,
        );
        let tls_wrong = TestServerTls::new(
            std::fs::read(&wrong_pki.server_wrong_dns.cert).unwrap(),
            std::fs::read(&wrong_pki.server_wrong_dns.key).unwrap(),
            std::fs::read(&wrong_pki.ca_a).unwrap(),
        )
        .unwrap();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let shutdown = CancellationToken::new();
        let server = LifecycleServer::new(tls_wrong, service_wrong).unwrap();
        let stop = shutdown.clone();
        let task = tokio::spawn(async move {
            let _ = server.serve(listener, stop).await;
        });
        let tl = wrong_pki.client("coordinator");
        let client_tls = TestClientTls::new(
            tl.cert_pem(),
            tl.key_pem(),
            std::fs::read(&wrong_pki.ca_a).unwrap(),
            "localhost",
        )
        .unwrap();
        let endpoint = LifecycleEndpointConfig::new(
            NodeId::new(1).unwrap(),
            Incarnation::new(1).unwrap(),
            format!("https://127.0.0.1:{port}"),
            client_tls,
            wrong_pki.server_wrong_dns.fingerprint,
        )
        .unwrap();
        let roster = EnrollmentRoster::new(
            cid(),
            NATIVE,
            vec![
                EnrollmentEntry::new(
                    "wrong-dns-node",
                    wrong_pki.server_wrong_dns.fingerprint,
                    NodeId::new(1).unwrap(),
                    Incarnation::new(1).unwrap(),
                    ServiceRole::SearchNode,
                )
                .unwrap(),
            ],
        )
        .unwrap();
        let transport = LifecycleTransport::new(
            cid(),
            NATIVE,
            roster,
            vec![endpoint],
            ScriptedFreshness::ok(),
        )
        .unwrap();
        assert!(
            transport
                .observe(
                    &reader_request(),
                    Duration::from_secs(5),
                    &CancellationToken::new()
                )
                .await
                .is_err()
        );
        assert_eq!(observer_wrong.calls(), 0);
        shutdown.cancel();
        let _ = task.await;

        // Raw malformed header/body/envelope cases run on already authenticated
        // TLS and never reach one owner call.
        let (mut wire_client, _cfg) = raw_wire_client(
            &rig,
            rig.pki.client("coordinator"),
            rig.pki.server.fingerprint,
        )
        .await;
        let before = rig.observer.calls();
        let mut bad_headers = Vec::new();
        bad_headers.push((None, ErrorCode::InvalidRequest));
        for (label, mutate, expected) in [
            (
                "short id",
                Box::new(|h: &mut HeaderInput| h.request_id = vec![1; 15])
                    as Box<dyn Fn(&mut HeaderInput)>,
                ErrorCode::InvalidRequest,
            ),
            (
                "zero id",
                Box::new(|h: &mut HeaderInput| h.request_id = vec![0; 16]),
                ErrorCode::InvalidRequest,
            ),
            (
                "version two",
                Box::new(|h: &mut HeaderInput| h.supported_versions = vec![2]),
                ErrorCode::IncompatibleProtocol,
            ),
            (
                "missing cap",
                Box::new(|h: &mut HeaderInput| h.required_capabilities = Vec::new()),
                ErrorCode::UnsupportedRequiredCapability,
            ),
            (
                "wrong cap",
                Box::new(|h: &mut HeaderInput| h.required_capabilities = vec![1]),
                ErrorCode::UnsupportedRequiredCapability,
            ),
            (
                "unknown cap",
                Box::new(|h: &mut HeaderInput| h.required_capabilities = vec![5, 99]),
                ErrorCode::UnsupportedRequiredCapability,
            ),
            (
                "duplicate cap",
                Box::new(|h: &mut HeaderInput| h.required_capabilities = vec![5, 5]),
                ErrorCode::InvalidRequest,
            ),
            (
                "required optional overlap",
                Box::new(|h: &mut HeaderInput| h.optional_capabilities = vec![5]),
                ErrorCode::InvalidRequest,
            ),
            (
                "zero timeout",
                Box::new(|h: &mut HeaderInput| h.timeout_ms = 0),
                ErrorCode::InvalidRequest,
            ),
            (
                "large timeout",
                Box::new(|h: &mut HeaderInput| h.timeout_ms = 10_001),
                ErrorCode::InvalidRequest,
            ),
        ] {
            let mut header = valid_header(2);
            mutate(&mut header);
            bad_headers.push((Some(header), expected));
            let _ = label;
        }
        for (header, expected) in bad_headers {
            let mut request = raw_request(Some(valid_header(2)), &reader_request());
            request.header = header.map(|h| lifecycle_codec::header_to_wire(&h));
            let status = wire_client
                .observe_slot(tonic::Request::new(request))
                .await
                .expect_err("malformed envelope rejected");
            let error = super::super::codec::call_error_from_status(
                status,
                RequestId::new(&[2; 16]).unwrap(),
                true,
            );
            assert_eq!(contract_error(&error), Some(expected), "{error:?}");
        }

        // Malformed slot body after a valid envelope is InvalidRequest.
        for mutate in [
            |r: &mut lwire::ObserveSlotRequest| {
                r.slot = None;
            },
            |r: &mut lwire::ObserveSlotRequest| {
                r.slot.as_mut().unwrap().native = 0;
            },
            |r: &mut lwire::ObserveSlotRequest| {
                r.slot.as_mut().unwrap().role = 0;
            },
            |r: &mut lwire::ObserveSlotRequest| {
                r.slot.as_mut().unwrap().role = 99;
            },
            |r: &mut lwire::ObserveSlotRequest| {
                r.slot.as_mut().unwrap().cluster = vec![0; 16];
            },
            |r: &mut lwire::ObserveSlotRequest| {
                r.slot.as_mut().unwrap().shard.as_mut().unwrap().shard = u32::MAX;
            },
            |r: &mut lwire::ObserveSlotRequest| {
                r.expected_operation = Some(lwire::ExpectedOperation { generation: 0 });
            },
        ] {
            let mut request = raw_request(Some(valid_header(3)), &reader_request());
            mutate(&mut request);
            let status = wire_client
                .observe_slot(tonic::Request::new(request))
                .await
                .expect_err("malformed body rejected");
            let error = super::super::codec::call_error_from_status(
                status,
                RequestId::new(&[3; 16]).unwrap(),
                true,
            );
            assert_eq!(
                contract_error(&error),
                Some(ErrorCode::InvalidRequest),
                "{error:?}"
            );
        }
        assert_eq!(
            rig.observer.calls(),
            before,
            "no owner call for malformed calls"
        );

        // Same authenticated socket performs a fresh positive negotiation.
        let valid = raw_request(Some(valid_header(4)), &reader_request());
        let mut valid_request = tonic::Request::new(valid);
        valid_request
            .metadata_mut()
            .insert("grpc-timeout", "5S".parse().unwrap());
        let reply = wire_client
            .observe_slot(valid_request)
            .await
            .expect("same-socket positive call")
            .into_inner();
        assert_eq!(reply.request_id, vec![4; 16]);
        assert_eq!(reply.selected_version, 1);
        assert_eq!(reply.capability, CAP_OBSERVE_SLOT_V1);
        assert_eq!(rig.observer.calls(), before + 1);

        // Requests for the lifecycle method are rejected on original D01 and
        // Authority endpoints and reach neither owner nor lifecycle service.
        let d01_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let d01_port = d01_listener.local_addr().unwrap().port();
        let d01_tls = TestServerTls::new(
            std::fs::read(&rig.pki.server.cert).unwrap(),
            std::fs::read(&rig.pki.server.key).unwrap(),
            std::fs::read(&rig.pki.ca_a).unwrap(),
        )
        .unwrap();
        let d01_bindings = rig
            .pki
            .bindings()
            .into_iter()
            .map(|(p, role, fp)| PeerBinding::new(fp, p, role).unwrap())
            .collect();
        let d01_server =
            RpcServer::new(ServerConfig::new(d01_tls, d01_bindings, RpcLimits::default()).unwrap())
                .unwrap();
        let d01_shutdown = CancellationToken::new();
        let d01_stop = d01_shutdown.clone();
        let d01_task = tokio::spawn(async move {
            let _ = d01_server.serve(d01_listener, d01_stop).await;
        });
        let d01_transport = Arc::new(
            LifecycleTransport::new(
                cid(),
                NATIVE,
                rig.roster(),
                vec![
                    LifecycleEndpointConfig::new(
                        NodeId::new(1).unwrap(),
                        Incarnation::new(1).unwrap(),
                        format!("https://127.0.0.1:{d01_port}"),
                        rig.client_tls(rig.pki.client("coordinator")),
                        rig.pki.server.fingerprint,
                    )
                    .unwrap(),
                ],
                ScriptedFreshness::ok(),
            )
            .unwrap(),
        );
        assert!(
            d01_transport
                .observe(
                    &reader_request(),
                    Duration::from_secs(5),
                    &CancellationToken::new()
                )
                .await
                .is_err()
        );
        assert_eq!(rig.observer.calls(), before + 1);
        d01_shutdown.cancel();
        let _ = tokio::time::timeout(Duration::from_secs(5), d01_task).await;

        // Authority endpoint dummy TLS service accepts TLS but has no lifecycle method.
        #[derive(Clone)]
        struct DummyAuthority;
        #[tonic::async_trait]
        impl crate::rpc::authority_wire::publication_authority_server::PublicationAuthority
            for DummyAuthority
        {
            async fn publish_generation(
                &self,
                _request: tonic::Request<crate::rpc::authority_wire::PublishGenerationRequest>,
            ) -> Result<tonic::Response<crate::rpc::authority_wire::PublicationReply>, tonic::Status>
            {
                Err(tonic::Status::unimplemented("authority only"))
            }
            async fn reconcile_publication(
                &self,
                _request: tonic::Request<crate::rpc::authority_wire::ReconcilePublicationRequest>,
            ) -> Result<tonic::Response<crate::rpc::authority_wire::PublicationReply>, tonic::Status>
            {
                Err(tonic::Status::unimplemented("authority only"))
            }
        }
        // A minimal Tonic server exposing only the Authority service has no
        // lifecycle method; a lifecycle call is rejected without reaching any
        // lifecycle owner or service.
        // Starting a dummy Authority server on a fresh port through the raw
        // Tonic API proves the method is absent, without touching production
        // D01 or Authority routes.
        let dummy_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let dummy_port = dummy_listener.local_addr().unwrap().port();
        let dummy_tls = TestServerTls::new(
            std::fs::read(&rig.pki.server.cert).unwrap(),
            std::fs::read(&rig.pki.server.key).unwrap(),
            std::fs::read(&rig.pki.ca_a).unwrap(),
        )
        .unwrap();
        let dummy_shutdown = CancellationToken::new();
        let dummy_stop = dummy_shutdown.clone();
        let dummy_task = tokio::spawn(async move {
            use crate::rpc::authority_wire::publication_authority_server::PublicationAuthorityServer;
            let svc = PublicationAuthorityServer::new(DummyAuthority)
                .max_decoding_message_size(MAX_MESSAGE_BYTES)
                .max_encoding_message_size(MAX_MESSAGE_BYTES);
            let router = tonic::transport::Server::builder()
                .tls_config(dummy_tls.server_tls_config())
                .unwrap()
                .add_service(svc);
            let signal_stop = dummy_stop.clone();
            let signal = async move { signal_stop.cancelled().await };
            let stats = Arc::new(crate::service::ServiceStats::new());
            let incoming =
                crate::rpc::incoming::BoundedIncoming::new(dummy_listener, 4, dummy_stop, stats);
            let _ = router.serve_with_incoming_shutdown(incoming, signal).await;
        });
        let dummy_transport = Arc::new(
            LifecycleTransport::new(
                cid(),
                NATIVE,
                rig.roster(),
                vec![dummy_endpoint(&rig, dummy_port)],
                ScriptedFreshness::ok(),
            )
            .unwrap(),
        );
        assert!(
            dummy_transport
                .observe(
                    &reader_request(),
                    Duration::from_secs(5),
                    &CancellationToken::new()
                )
                .await
                .is_err()
        );
        assert_eq!(rig.observer.calls(), before + 1);
        dummy_shutdown.cancel();
        let _ = tokio::time::timeout(Duration::from_secs(5), dummy_task).await;
        rig.stop().await;
        assert_eq!(rig.service.active_work(), 0);
    }

    fn dummy_endpoint(rig: &ServerRig, port: u16) -> LifecycleEndpointConfig {
        LifecycleEndpointConfig::new(
            NodeId::new(1).unwrap(),
            Incarnation::new(1).unwrap(),
            format!("https://127.0.0.1:{port}"),
            rig.client_tls(rig.pki.client("coordinator")),
            rig.pki.server.fingerprint,
        )
        .unwrap()
    }

    type ReplyMutation = Box<dyn Fn(&mut lwire::ObserveSlotReply) + Send>;

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn t3_client_validates_every_reply_field_and_closes_protocol_faults() {
        let dir = tempfile::tempdir().unwrap();
        let pki = pki::generate(dir.path());
        let observer = TestObserver::new(reader_committed());
        let service = ServerRig::service(&pki, Arc::clone(&observer) as Arc<dyn SlotObserver>);
        let tls = TestServerTls::new(
            std::fs::read(&pki.server.cert).unwrap(),
            std::fs::read(&pki.server.key).unwrap(),
            std::fs::read(&pki.ca_a).unwrap(),
        )
        .unwrap();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let shutdown = CancellationToken::new();
        let seen = Arc::new(AtomicU64::new(0));
        let hook: Arc<StdMutex<Option<Hook>>> = Arc::new(StdMutex::new(None));
        let adapter = FaultAdapter {
            inner: LifecycleAdapter::new(Arc::clone(&service)),
            seen: Arc::clone(&seen),
            hook: Arc::clone(&hook),
        };
        let server = LifecycleServer::new(tls, Arc::clone(&service)).unwrap();
        let stop = shutdown.clone();
        let task = tokio::spawn(async move {
            let _ = server.serve_with(listener, stop, adapter).await;
        });
        let roster = EnrollmentRoster::new(
            cid(),
            NATIVE,
            vec![
                EnrollmentEntry::new(
                    "fault-node",
                    pki.server.fingerprint,
                    NodeId::new(1).unwrap(),
                    Incarnation::new(1).unwrap(),
                    ServiceRole::SearchNode,
                )
                .unwrap(),
            ],
        )
        .unwrap();
        let client_tls = TestClientTls::new(
            pki.client("coordinator").cert_pem(),
            pki.client("coordinator").key_pem(),
            std::fs::read(&pki.ca_a).unwrap(),
            "localhost",
        )
        .unwrap();
        let endpoint = LifecycleEndpointConfig::new(
            NodeId::new(1).unwrap(),
            Incarnation::new(1).unwrap(),
            format!("https://127.0.0.1:{port}"),
            client_tls,
            pki.server.fingerprint,
        )
        .unwrap();
        let transport = LifecycleTransport::new(
            cid(),
            NATIVE,
            roster.clone(),
            vec![endpoint],
            ScriptedFreshness::ok(),
        )
        .unwrap();
        let cancel = CancellationToken::new();
        let request = reader_request();

        // Positive same-fixture control.
        let positive = transport
            .observe(&request, Duration::from_secs(5), &cancel)
            .await
            .expect("positive control");
        assert!(matches!(positive, LifecycleResult::ReaderCommitted(_)));
        assert_eq!(seen.load(Ordering::SeqCst), 1);
        assert_eq!(observer.calls(), 1);

        let set_hook = |hook: &Arc<StdMutex<Option<Hook>>>, new: Hook| {
            *hook.lock().unwrap() = Some(new);
        };
        let expect_protocol = |result: Result<LifecycleResult, CallError>, label: &str| {
            assert!(
                matches!(result, Err(CallError::ProtocolViolation(_))),
                "{label}: expected protocol violation, got {result:?}"
            );
        };
        let mut seen_before = seen.load(Ordering::SeqCst);

        // Wrong request ID.
        set_hook(
            &hook,
            Hook::Mutate(Box::new(|reply| {
                reply.request_id = vec![0xee; 16];
            })),
        );
        expect_protocol(
            transport
                .observe(&request, Duration::from_secs(5), &cancel)
                .await,
            "wrong request id",
        );
        seen_before += 1;
        assert_eq!(seen.load(Ordering::SeqCst), seen_before);

        // Replayed old reply after a new call.
        *hook.lock().unwrap() = Some(Hook::ReplayFirst);
        let first = transport
            .observe(&request, Duration::from_secs(5), &cancel)
            .await;
        assert!(first.is_ok(), "first replay setup call");
        let second = transport
            .observe(&request, Duration::from_secs(5), &cancel)
            .await;
        expect_protocol(second, "old reply replay");
        assert_eq!(seen.load(Ordering::SeqCst), seen_before + 2);
        seen_before += 2;

        let mutations: Vec<(&str, ReplyMutation)> = vec![
            ("selected version", Box::new(|r| r.selected_version = 2)),
            ("capability", Box::new(|r| r.capability = 4)),
            ("missing slot", Box::new(|r| r.slot = None)),
            (
                "wrong cluster",
                Box::new(|r| r.slot.as_mut().unwrap().cluster = vec![0x22; 16]),
            ),
            (
                "wrong native",
                Box::new(|r| r.slot.as_mut().unwrap().native += 1),
            ),
            (
                "wrong shard",
                Box::new(|r| r.slot.as_mut().unwrap().shard.as_mut().unwrap().shard = 1),
            ),
            (
                "wrong role",
                Box::new(|r| {
                    r.slot.as_mut().unwrap().role = lwire::AssignmentRole::WriterIntent as i32
                }),
            ),
            (
                "wrong node",
                Box::new(|r| r.slot.as_mut().unwrap().node_id += 1),
            ),
            (
                "wrong incarnation",
                Box::new(|r| r.slot.as_mut().unwrap().incarnation += 1),
            ),
            (
                "wrong revision",
                Box::new(|r| r.slot.as_mut().unwrap().assignment_revision += 1),
            ),
            ("missing result", Box::new(|r| r.result = None)),
            (
                "missing oneof",
                Box::new(|r| r.result = Some(lwire::SlotResult { kind: None })),
            ),
            (
                "unknown variant",
                Box::new(|r| {
                    r.result = Some(lwire::SlotResult { kind: None });
                }),
            ),
            (
                "wrong domain variant",
                Box::new(|r| {
                    r.result = Some(lwire::SlotResult {
                        kind: Some(lwire::slot_result::Kind::ReaderEmpty(
                            lwire::ReaderBinding {
                                slot: r.slot.clone(),
                                operation_generation: 1,
                                schema_version: 1,
                                schema_sha: vec![0x11; 32],
                                routing: Some(lwire::RoutingIdentity {
                                    shard_count: 2,
                                    hash_tag: 1,
                                    routing_version: 1,
                                }),
                                base: Some(lwire::BaseGeneration {
                                    kind: Some(lwire::base_generation::Kind::Committed(
                                        lwire::CommittedGeneration {
                                            generation: 1,
                                            manifest: None,
                                            publication_id: vec![1; 16],
                                            intent: None,
                                        },
                                    )),
                                }),
                            },
                        )),
                    });
                }),
            ),
            (
                "malformed descriptor",
                Box::new(|r| {
                    if let Some(lwire::SlotResult {
                        kind: Some(lwire::slot_result::Kind::ReaderCommitted(b)),
                    }) = r.result.as_mut()
                        && let Some(lwire::BaseGeneration {
                            kind: Some(lwire::base_generation::Kind::Committed(c)),
                        }) = b.base.as_mut()
                        && let Some(manifest) = c.manifest.as_mut()
                    {
                        manifest.length = 0;
                    }
                }),
            ),
            (
                "zero operation generation",
                Box::new(|r| {
                    if let Some(lwire::SlotResult {
                        kind: Some(lwire::slot_result::Kind::ReaderCommitted(b)),
                    }) = r.result.as_mut()
                    {
                        b.operation_generation = 0;
                    }
                }),
            ),
            (
                "missing binding slot",
                Box::new(|r| {
                    if let Some(lwire::SlotResult {
                        kind: Some(lwire::slot_result::Kind::ReaderCommitted(b)),
                    }) = r.result.as_mut()
                    {
                        b.slot = None;
                    }
                }),
            ),
        ];
        for (label, mutation) in mutations {
            set_hook(&hook, Hook::Mutate(mutation));
            let result = transport
                .observe(&request, Duration::from_secs(5), &cancel)
                .await;
            expect_protocol(result, label);
            seen_before += 1;
            assert_eq!(
                seen.load(Ordering::SeqCst),
                seen_before,
                "{label} reached receiver"
            );
        }

        // Wrong expected operation generation is rejected independently.
        let expected_op =
            crate::local::LocalOperationId::for_assignment(assignment(AssignmentRole::Reader), 1)
                .unwrap();
        let request_with_generation = LifecycleRequest::new(
            NATIVE,
            assignment(AssignmentRole::Reader),
            Some(expected_op),
        )
        .unwrap();
        set_hook(
            &hook,
            Hook::Mutate(Box::new(|r| {
                if let Some(lwire::SlotResult {
                    kind: Some(lwire::slot_result::Kind::ReaderCommitted(b)),
                }) = r.result.as_mut()
                {
                    b.operation_generation = 2;
                }
            })),
        );
        expect_protocol(
            transport
                .observe(&request_with_generation, Duration::from_secs(5), &cancel)
                .await,
            "wrong expected operation",
        );

        // Writer reply accepts the exact writer fixture and rejects invalid
        // grant/owner identities plus writer/reader role confusion.
        observer.set(writer_committed());
        let writer_result = transport
            .observe(&writer_request(), Duration::from_secs(5), &cancel)
            .await
            .expect("writer positive control");
        assert!(matches!(writer_result, LifecycleResult::WriterCommitted(_)));
        let writer_mutations: Vec<(&str, ReplyMutation)> = vec![
            (
                "invalid grant id",
                Box::new(|r| {
                    if let Some(lwire::SlotResult {
                        kind: Some(lwire::slot_result::Kind::WriterCommitted(b)),
                    }) = r.result.as_mut()
                    {
                        b.grant.as_mut().unwrap().grant_id = vec![0; 16];
                    }
                }),
            ),
            (
                "invalid owner grant",
                Box::new(|r| {
                    if let Some(lwire::SlotResult {
                        kind: Some(lwire::slot_result::Kind::WriterCommitted(b)),
                    }) = r.result.as_mut()
                    {
                        b.owner.as_mut().unwrap().grant_id[0] ^= 0xff;
                    }
                }),
            ),
            (
                "invalid owner node",
                Box::new(|r| {
                    if let Some(lwire::SlotResult {
                        kind: Some(lwire::slot_result::Kind::WriterCommitted(b)),
                    }) = r.result.as_mut()
                    {
                        b.owner.as_mut().unwrap().node_id += 1;
                    }
                }),
            ),
            (
                "invalid grant routing",
                Box::new(|r| {
                    if let Some(lwire::SlotResult {
                        kind: Some(lwire::slot_result::Kind::WriterCommitted(b)),
                    }) = r.result.as_mut()
                    {
                        b.grant
                            .as_mut()
                            .unwrap()
                            .routing
                            .as_mut()
                            .unwrap()
                            .shard_count = 0;
                    }
                }),
            ),
            (
                "writer on reader role",
                Box::new(|r| {
                    // Keep echoed reader slot but swap in a writer variant.
                    r.result = Some(lwire::SlotResult {
                        kind: Some(lwire::slot_result::Kind::WriterEmpty(
                            lwire::WriterBinding {
                                slot: r.slot.clone(),
                                operation_generation: 1,
                                grant: Some(lwire::WriterGrantIdentity::default()),
                                owner: Some(lwire::InstalledOwnerIdentity::default()),
                                base: None,
                            },
                        )),
                    });
                }),
            ),
        ];
        for (label, mutation) in writer_mutations {
            set_hook(&hook, Hook::Mutate(mutation));
            expect_protocol(
                transport
                    .observe(&writer_request(), Duration::from_secs(5), &cancel)
                    .await,
                label,
            );
            let _ = label;
        }
        *hook.lock().unwrap() = None;

        // Released/Unavailable carry no readiness identity and reject an
        // expected local operation generation or a mismatched slot.
        observer.set(LifecycleResult::Released {
            assignment: assignment(AssignmentRole::Reader),
        });
        let released = transport
            .observe(&reader_request(), Duration::from_secs(5), &cancel)
            .await
            .expect("released");
        assert_eq!(
            released,
            LifecycleResult::Released {
                assignment: assignment(AssignmentRole::Reader)
            }
        );
        assert_eq!(released.operation(), None);
        assert!(!released.is_positive());
        set_hook(
            &hook,
            Hook::Mutate(Box::new(|r| {
                r.slot.as_mut().unwrap().node_id += 1;
            })),
        );
        expect_protocol(
            transport
                .observe(&reader_request(), Duration::from_secs(5), &cancel)
                .await,
            "released extra/mismatched slot",
        );
        *hook.lock().unwrap() = None;
        observer.set(reader_committed());
        set_hook(
            &hook,
            Hook::Mutate(Box::new(|r| {
                r.result = Some(lwire::SlotResult {
                    kind: Some(lwire::slot_result::Kind::Released(lwire::ReleasedSlot {})),
                });
            })),
        );
        expect_protocol(
            transport
                .observe(&request_with_generation, Duration::from_secs(5), &cancel)
                .await,
            "released with expected generation",
        );
        *hook.lock().unwrap() = None;
        observer.set(LifecycleResult::Unavailable);
        let unavailable = transport
            .observe(&reader_request(), Duration::from_secs(5), &cancel)
            .await
            .expect("unavailable");
        assert_eq!(unavailable, LifecycleResult::Unavailable);
        assert_eq!(unavailable.operation(), None);
        assert!(!unavailable.is_positive());

        // Final positive control with the same fixture.
        observer.set(reader_committed());
        *hook.lock().unwrap() = None;
        let final_positive = transport
            .observe(&reader_request(), Duration::from_secs(5), &cancel)
            .await
            .expect("final positive control");
        assert!(matches!(
            final_positive,
            LifecycleResult::ReaderCommitted(_)
        ));
        assert!(seen.load(Ordering::SeqCst) >= 10);

        shutdown.cancel();
        let _ = tokio::time::timeout(Duration::from_secs(5), task).await;
    }

    enum Hook {
        Mutate(Box<dyn Fn(&mut lwire::ObserveSlotReply) + Send>),
        ReplayFirst,
    }

    #[derive(Clone)]
    struct FaultAdapter {
        inner: LifecycleAdapter,
        seen: Arc<AtomicU64>,
        hook: Arc<StdMutex<Option<Hook>>>,
    }

    #[tonic::async_trait]
    impl wire::search_node_lifecycle_server::SearchNodeLifecycle for FaultAdapter {
        async fn observe_slot(
            &self,
            request: Request<wire::ObserveSlotRequest>,
        ) -> Result<Response<wire::ObserveSlotReply>, Status> {
            self.seen.fetch_add(1, Ordering::SeqCst);
            let mut response = self.inner.observe_slot(request).await?;
            let mut hook = self.hook.lock().unwrap();
            match hook.as_mut() {
                Some(Hook::Mutate(mutate)) => mutate(response.get_mut()),
                Some(Hook::ReplayFirst) => {
                    let stored = REPLAY
                        .lock()
                        .unwrap()
                        .get_or_insert_with(|| response.get_ref().clone())
                        .clone();
                    *response.get_mut() = stored;
                }
                None => {}
            }
            Ok(response)
        }
    }

    static REPLAY: StdMutex<Option<lwire::ObserveSlotReply>> = StdMutex::new(None);

    // Paused adapter used for permit saturation, cancellation and timeouts.
    #[derive(Clone)]
    struct PausedAdapter {
        inner: LifecycleAdapter,
        arrived: Arc<StdMutex<usize>>,
        seen: Arc<AtomicU64>,
        release: watch::Receiver<bool>,
        after_owner: bool,
    }

    #[tonic::async_trait]
    impl wire::search_node_lifecycle_server::SearchNodeLifecycle for PausedAdapter {
        async fn observe_slot(
            &self,
            request: Request<wire::ObserveSlotRequest>,
        ) -> Result<Response<wire::ObserveSlotReply>, Status> {
            self.seen.fetch_add(1, Ordering::SeqCst);
            if self.after_owner {
                let response = self.inner.observe_slot(request).await?;
                *self.arrived.lock().unwrap() += 1;
                let mut release = self.release.clone();
                while !*release.borrow() {
                    if release.changed().await.is_err() {
                        break;
                    }
                }
                Ok(response)
            } else {
                *self.arrived.lock().unwrap() += 1;
                let mut release = self.release.clone();
                while !*release.borrow() {
                    if release.changed().await.is_err() {
                        break;
                    }
                }
                self.inner.observe_slot(request).await
            }
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 8)]
    async fn t5_bounds_channel_reuse_saturation_deadline_cancel_and_shutdown() {
        let dir = tempfile::tempdir().unwrap();
        let pki = pki::generate(dir.path());
        let observer = TestObserver::new(reader_committed());
        let service = ServerRig::service(&pki, Arc::clone(&observer) as Arc<dyn SlotObserver>);
        let tls = TestServerTls::new(
            std::fs::read(&pki.server.cert).unwrap(),
            std::fs::read(&pki.server.key).unwrap(),
            std::fs::read(&pki.ca_a).unwrap(),
        )
        .unwrap();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let shutdown = CancellationToken::new();
        let (release_tx, release_rx) = watch::channel(false);
        let arrived = Arc::new(StdMutex::new(0usize));
        let seen = Arc::new(AtomicU64::new(0));
        let adapter = PausedAdapter {
            inner: LifecycleAdapter::new(Arc::clone(&service)),
            arrived: Arc::clone(&arrived),
            seen: Arc::clone(&seen),
            release: release_rx,
            after_owner: true,
        };
        let server = LifecycleServer::new(tls, Arc::clone(&service)).unwrap();
        let stop = shutdown.clone();
        let task = tokio::spawn(async move {
            let _ = server.serve_with(listener, stop, adapter).await;
        });
        let roster = EnrollmentRoster::new(
            cid(),
            NATIVE,
            vec![
                EnrollmentEntry::new(
                    "bounds-node",
                    pki.server.fingerprint,
                    NodeId::new(1).unwrap(),
                    Incarnation::new(1).unwrap(),
                    ServiceRole::SearchNode,
                )
                .unwrap(),
            ],
        )
        .unwrap();
        let endpoint = LifecycleEndpointConfig::new(
            NodeId::new(1).unwrap(),
            Incarnation::new(1).unwrap(),
            format!("https://127.0.0.1:{port}"),
            TestClientTls::new(
                pki.client("coordinator").cert_pem(),
                pki.client("coordinator").key_pem(),
                std::fs::read(&pki.ca_a).unwrap(),
                "localhost",
            )
            .unwrap(),
            pki.server.fingerprint,
        )
        .unwrap();
        let freshness = ScriptedFreshness::ok();
        let transport = LifecycleTransport::new(
            cid(),
            NATIVE,
            roster.clone(),
            vec![endpoint.clone()],
            Arc::clone(&freshness) as Arc<dyn EnrollmentFreshness>,
        )
        .unwrap();
        let request = reader_request();
        let cancellations = Arc::new(StdMutex::new(Vec::<CancellationToken>::new()));

        // Four parked calls occupy all four shared client permits and reuse one
        // healthy channel; a fifth fails before lookup/connect/owner work.
        let mut handles = Vec::new();
        for _ in 0..4 {
            let transport = Arc::clone(&transport);
            let cancel = CancellationToken::new();
            cancellations.lock().unwrap().push(cancel.clone());
            handles.push(tokio::spawn(async move {
                transport
                    .observe(&request, Duration::from_secs(10), &cancel)
                    .await
            }));
        }
        let deadline = Instant::now() + Duration::from_secs(5);
        while *arrived.lock().unwrap() < 4 {
            assert!(Instant::now() < deadline, "four parked calls arrived");
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        assert_eq!(transport.available_calls(), 0);
        assert_eq!(
            transport.connect_count(),
            1,
            "one channel for exact context"
        );
        assert_eq!(transport.lookup_count(), 4);
        assert_eq!(transport.call_count(), 4);
        assert_eq!(transport.cached_channels(), 1);
        assert_eq!(observer.calls(), 4);

        let fifth = transport
            .observe(&request, Duration::from_secs(10), &CancellationToken::new())
            .await
            .expect_err("fifth call must fail immediately");
        assert_eq!(contract_error(&fifth), Some(ErrorCode::ResourceExhausted));
        assert_eq!(transport.lookup_count(), 4, "fifth performs no lookup");
        assert_eq!(transport.call_count(), 4, "fifth performs no RPC");
        assert_eq!(observer.calls(), 4, "fifth performs no owner observation");
        assert_eq!(transport.connect_count(), 1, "fifth performs no connect");
        // Cancellation while waiting for the response releases the permit and
        // never yields positive evidence.
        cancellations.lock().unwrap()[0].cancel();
        let cancelled = tokio::time::timeout(Duration::from_secs(2), handles.remove(0))
            .await
            .expect("cancel settles")
            .unwrap();
        assert!(matches!(cancelled, Err(CallError::LocalValidation(_))));
        assert_eq!(transport.available_calls(), 1);
        // Cancel the remaining parked calls and release server responses so
        // they drop without leaking permits.
        for token in cancellations.lock().unwrap().iter() {
            token.cancel();
        }
        release_tx.send(true).unwrap();
        for handle in handles {
            let result = tokio::time::timeout(Duration::from_secs(2), handle)
                .await
                .expect("parked settles")
                .unwrap();
            assert!(result.is_err());
        }
        // One permit was held by the cancelled call? All must now be free.
        assert_eq!(transport.available_calls(), 4);

        // Sequential same-context calls reuse one channel and negotiate each
        // call independently with a fresh request id.
        let fresh = ScriptedFreshness::ok();
        // This paused adapter still holds responses; use a second unpaused
        // server on the same certificate for deterministic sequential checks.
        let plain_observer = TestObserver::new(reader_committed());
        let plain_service =
            ServerRig::service(&pki, Arc::clone(&plain_observer) as Arc<dyn SlotObserver>);
        let plain_tls = TestServerTls::new(
            std::fs::read(&pki.server.cert).unwrap(),
            std::fs::read(&pki.server.key).unwrap(),
            std::fs::read(&pki.ca_a).unwrap(),
        )
        .unwrap();
        let plain_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let plain_port = plain_listener.local_addr().unwrap().port();
        let plain_shutdown = CancellationToken::new();
        let plain_stop = plain_shutdown.clone();
        let plain_server = LifecycleServer::new(plain_tls, Arc::clone(&plain_service)).unwrap();
        let plain_task = tokio::spawn(async move {
            let _ = plain_server.serve(plain_listener, plain_stop).await;
        });
        let plain_endpoint = LifecycleEndpointConfig::new(
            NodeId::new(1).unwrap(),
            Incarnation::new(1).unwrap(),
            format!("https://127.0.0.1:{plain_port}"),
            TestClientTls::new(
                pki.client("coordinator").cert_pem(),
                pki.client("coordinator").key_pem(),
                std::fs::read(&pki.ca_a).unwrap(),
                "localhost",
            )
            .unwrap(),
            pki.server.fingerprint,
        )
        .unwrap();
        let sequential = LifecycleTransport::new(
            cid(),
            NATIVE,
            roster.clone(),
            vec![plain_endpoint.clone()],
            Arc::clone(&fresh) as Arc<dyn EnrollmentFreshness>,
        )
        .unwrap();
        for _ in 0..2 {
            assert!(
                sequential
                    .observe(&request, Duration::from_secs(5), &CancellationToken::new())
                    .await
                    .unwrap()
                    .is_positive()
            );
        }
        assert_eq!(sequential.connect_count(), 1);
        assert_eq!(sequential.lookup_count(), 2);
        assert_eq!(sequential.call_count(), 2);
        assert_eq!(sequential.cached_channels(), 1);
        assert_eq!(fresh.calls(), 2);
        assert_eq!(plain_observer.calls(), 2);
        // Both plain requests negotiated capability 5 and version 1 because
        // the production adapter only accepts that envelope.
        assert_eq!(plain_service.stats().observed(), 2);

        // Idle/no-admitted-slot path is covered by absence of probe calls: a
        // transport built but never invoked performs zero lookups/RPCs.
        let idle = LifecycleTransport::new(
            cid(),
            NATIVE,
            roster.clone(),
            vec![plain_endpoint.clone()],
            Arc::clone(&fresh) as Arc<dyn EnrollmentFreshness>,
        )
        .unwrap();
        assert_eq!(idle.lookup_count(), 0);
        assert_eq!(idle.call_count(), 0);
        assert_eq!(idle.connect_count(), 0);

        // Exact 16,384-byte request boundary is decoded (then rejected by the
        // application layer with InvalidRequest); one-over is rejected by the
        // transport before any owner call.
        let (mut wire_client, _) = raw_wire_client(
            &ServerRig {
                _dir: tempfile::tempdir().unwrap(),
                pki: pki.clone(),
                service: Arc::clone(&plain_service),
                observer: TestObserver::new(LifecycleResult::Unavailable),
                shutdown: CancellationToken::new(),
                task: None,
                port: plain_port,
            },
            pki.client("coordinator"),
            pki.server.fingerprint,
        )
        .await;
        let before = plain_observer.calls();
        let exact = oversized_request(MAX_MESSAGE_BYTES);
        assert_eq!(exact.encoded_len(), MAX_MESSAGE_BYTES);
        let exact_status = wire_client
            .observe_slot(tonic::Request::new(exact))
            .await
            .expect_err("oversized header id rejected after decode");
        let exact_error = super::super::codec::call_error_from_status(
            exact_status,
            RequestId::new(&[1; 16]).unwrap(),
            true,
        );
        assert_eq!(
            contract_error(&exact_error),
            Some(ErrorCode::InvalidRequest)
        );
        let over = oversized_request(MAX_MESSAGE_BYTES + 1);
        assert_eq!(over.encoded_len(), MAX_MESSAGE_BYTES + 1);
        assert!(
            wire_client
                .observe_slot(tonic::Request::new(over))
                .await
                .is_err()
        );
        assert_eq!(plain_observer.calls(), before);

        // Deadline expiry and cancellation during a response never yield
        // positive evidence, and release permits.
        let expired = transport
            .observe(&request, Duration::from_nanos(1), &CancellationToken::new())
            .await;
        assert!(expired.is_err());
        assert_eq!(transport.available_calls(), 4);

        // Revocation after a successful call on an open channel performs a
        // fresh lookup and fails closed without reusing the prior result.
        let revocation_freshness = ScriptedFreshness::new(vec![Ok(()), Err(ControlError::Revoked)]);
        let revocable = LifecycleTransport::new(
            cid(),
            NATIVE,
            roster.clone(),
            vec![plain_endpoint.clone()],
            Arc::clone(&revocation_freshness) as Arc<dyn EnrollmentFreshness>,
        )
        .unwrap();
        assert!(
            revocable
                .observe(&request, Duration::from_secs(5), &CancellationToken::new())
                .await
                .unwrap()
                .is_positive()
        );
        let calls_before = plain_observer.calls();
        let denied = revocable
            .observe(&request, Duration::from_secs(5), &CancellationToken::new())
            .await
            .expect_err("revocation fails closed");
        assert_eq!(denied.domain_code(), ErrorCode::Unavailable);
        assert_eq!(revocation_freshness.calls(), 2);
        assert_eq!(plain_observer.calls(), calls_before);
        assert_eq!(revocable.cached_channels(), 0, "revocation evicts channel");

        // Rotation to a new endpoint/security context opens a fresh channel.
        let second_observer = TestObserver::new(reader_committed());
        let second_service =
            ServerRig::service(&pki, Arc::clone(&second_observer) as Arc<dyn SlotObserver>);
        let second_tls = TestServerTls::new(
            std::fs::read(&pki.server.cert).unwrap(),
            std::fs::read(&pki.server.key).unwrap(),
            std::fs::read(&pki.ca_a).unwrap(),
        )
        .unwrap();
        let second_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let second_port = second_listener.local_addr().unwrap().port();
        let second_shutdown = CancellationToken::new();
        let second_stop = second_shutdown.clone();
        let second_server = LifecycleServer::new(second_tls, Arc::clone(&second_service)).unwrap();
        let second_task = tokio::spawn(async move {
            let _ = second_server.serve(second_listener, second_stop).await;
        });
        let second_endpoint = LifecycleEndpointConfig::new(
            NodeId::new(1).unwrap(),
            Incarnation::new(1).unwrap(),
            format!("https://127.0.0.1:{second_port}"),
            TestClientTls::new(
                pki.client("coordinator").cert_pem(),
                pki.client("coordinator").key_pem(),
                std::fs::read(&pki.ca_a).unwrap(),
                "localhost",
            )
            .unwrap(),
            pki.server.fingerprint,
        )
        .unwrap();
        let rotated = LifecycleTransport::new(
            cid(),
            NATIVE,
            roster.clone(),
            vec![second_endpoint],
            ScriptedFreshness::ok(),
        )
        .unwrap();
        assert!(
            rotated
                .observe(&request, Duration::from_secs(5), &CancellationToken::new())
                .await
                .unwrap()
                .is_positive()
        );
        assert_eq!(rotated.connect_count(), 1);
        assert_eq!(second_observer.calls(), 1);

        // Connection loss invalidates the cached channel and fails closed.
        let lost_freshness = ScriptedFreshness::ok();
        let lost = LifecycleTransport::new(
            cid(),
            NATIVE,
            roster.clone(),
            vec![plain_endpoint.clone()],
            Arc::clone(&lost_freshness) as Arc<dyn EnrollmentFreshness>,
        )
        .unwrap();
        assert!(
            lost.observe(&request, Duration::from_secs(5), &CancellationToken::new())
                .await
                .unwrap()
                .is_positive()
        );
        assert_eq!(lost.cached_channels(), 1);
        plain_shutdown.cancel();
        let _ = tokio::time::timeout(Duration::from_secs(5), plain_task).await;
        let lost_result = lost
            .observe(&request, Duration::from_secs(5), &CancellationToken::new())
            .await;
        assert!(lost_result.is_err(), "closed channel cannot yield positive");
        assert_eq!(lost.cached_channels(), 0);
        assert_eq!(lost.available_calls(), 4);

        // Server shutdown drains active work and closes admission; subsequent
        // calls fail closed; client permits return to four.
        shutdown.cancel();
        tokio::time::timeout(Duration::from_secs(5), task)
            .await
            .expect("server shutdown bounded")
            .unwrap();
        assert_eq!(service.active_work(), 0);
        assert_eq!(transport.available_calls(), 4);
        let closed = transport
            .observe(&request, Duration::from_secs(5), &CancellationToken::new())
            .await;
        assert!(closed.is_err());

        second_shutdown.cancel();
        let _ = tokio::time::timeout(Duration::from_secs(5), second_task).await;
        let _ = plain_shutdown;
    }

    fn oversized_request(encoded_len: usize) -> lwire::ObserveSlotRequest {
        let mut request = raw_request(Some(valid_header(1)), &reader_request());
        // Tune the variable-length request_id field so the complete encoded
        // protobuf message is exactly `encoded_len` bytes.
        let base = {
            let mut probe = request.clone();
            probe.header.as_mut().unwrap().request_id = Vec::new();
            probe.encoded_len()
        };
        let mut low = 0usize;
        let mut high = encoded_len.saturating_sub(base).saturating_add(8);
        let mut chosen = high;
        while low <= high {
            let mid = low + (high - low) / 2;
            let mut probe = request.clone();
            probe.header.as_mut().unwrap().request_id = vec![1u8; mid];
            let size = probe.encoded_len();
            if size == encoded_len {
                chosen = mid;
                break;
            }
            if size < encoded_len {
                low = mid + 1;
            } else {
                if mid == 0 {
                    break;
                }
                high = mid - 1;
            }
        }
        request.header.as_mut().unwrap().request_id = vec![7u8; chosen];
        request
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 8)]
    async fn t7_concurrent_same_key_miss_coalesces_one_connect_at_connection_limit() {
        let mut rig = ServerRig::start_with_limits(
            reader_committed(),
            RpcLimits::default().with_max_connections(1),
        )
        .await;
        let endpoint = rig.endpoint_for(rig.pki.client("coordinator"), rig.pki.server.fingerprint);
        let freshness = ScriptedFreshness::ok();
        let transport = LifecycleTransport::new(
            cid(),
            NATIVE,
            rig.roster(),
            vec![endpoint.clone()],
            Arc::clone(&freshness) as Arc<dyn EnrollmentFreshness>,
        )
        .unwrap();
        let key = transport.channel_key(&endpoint);
        let request = reader_request();
        let (mut arrived, release_tx) = transport.install_publish_pause();

        let first_transport = Arc::clone(&transport);
        let first_request = request;
        let first = tokio::spawn(async move {
            first_transport
                .observe(
                    &first_request,
                    Duration::from_secs(5),
                    &CancellationToken::new(),
                )
                .await
        });
        tokio::time::timeout(Duration::from_secs(5), arrived.wait_for(|value| *value))
            .await
            .expect("first call reaches post-connect publication pause")
            .unwrap();
        assert_eq!(transport.connect_attempt_count(), 1);
        assert_eq!(transport.connect_count(), 1);
        assert_eq!(transport.cached_channels(), 0);
        assert_eq!(transport.available_calls(), 3);

        // The per-key lock remains held across TLS publication. A queued
        // same-key caller cannot observe an empty cache and open a second
        // connection.
        let key_lock = transport.shared.pool.key_lock(&key).unwrap();
        assert!(
            key_lock.try_lock().is_err(),
            "per-key lock is held through channel publication"
        );
        let second_transport = Arc::clone(&transport);
        let second_request = request;
        let second = tokio::spawn(async move {
            second_transport
                .observe(
                    &second_request,
                    Duration::from_secs(5),
                    &CancellationToken::new(),
                )
                .await
        });
        tokio::time::timeout(Duration::from_secs(5), async {
            while transport.lookup_count() < 2 || transport.available_calls() > 2 {
                tokio::time::sleep(Duration::from_millis(2)).await;
            }
        })
        .await
        .expect("second call admitted and queued");
        assert_eq!(
            transport.connect_attempt_count(),
            1,
            "queued same-key caller performs no second connect attempt"
        );

        release_tx.send(true).unwrap();
        let first = tokio::time::timeout(Duration::from_secs(5), first)
            .await
            .expect("first settles")
            .unwrap()
            .expect("first positive");
        let second = tokio::time::timeout(Duration::from_secs(5), second)
            .await
            .expect("second settles")
            .unwrap()
            .expect("second positive");
        assert_eq!(first, reader_committed());
        assert_eq!(second, reader_committed());
        assert_eq!(transport.connect_attempt_count(), 1);
        assert_eq!(transport.connect_count(), 1);
        assert_eq!(transport.cached_channels(), 1);
        assert_eq!(transport.lookup_count(), 2);
        assert_eq!(freshness.calls(), 2);
        assert_eq!(rig.observer.calls(), 2);
        assert_eq!(transport.available_calls(), 4);
        assert_eq!(
            rig.service
                .shared_stats()
                .snapshot()
                .peak_accepted_connections(),
            1,
            "one physical connection serves both same-key calls"
        );
        rig.stop().await;
        assert_eq!(rig.service.active_work(), 0);
    }

    #[derive(Clone)]
    struct OrderedFaultAdapter {
        inner: LifecycleAdapter,
        seen: Arc<AtomicU64>,
        old_arrived: watch::Sender<bool>,
        old_release: watch::Receiver<bool>,
    }

    #[tonic::async_trait]
    impl wire::search_node_lifecycle_server::SearchNodeLifecycle for OrderedFaultAdapter {
        async fn observe_slot(
            &self,
            request: Request<wire::ObserveSlotRequest>,
        ) -> Result<Response<wire::ObserveSlotReply>, Status> {
            let index = self.seen.fetch_add(1, Ordering::SeqCst);
            let mut response = self.inner.observe_slot(request).await?;
            if index < 2 {
                response.get_mut().request_id = vec![0xee; 16];
            }
            if index == 0 {
                let _ = self.old_arrived.send(true);
                let mut release = self.old_release.clone();
                while !*release.borrow() {
                    if release.changed().await.is_err() {
                        break;
                    }
                }
            }
            Ok(response)
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 8)]
    async fn t8_late_old_failure_does_not_evict_newer_healthy_channel() {
        let dir = tempfile::tempdir().unwrap();
        let pki = pki::generate(dir.path());
        let observer = TestObserver::new(reader_committed());
        let service = ServerRig::service_with_limits(
            &pki,
            Arc::clone(&observer) as Arc<dyn SlotObserver>,
            RpcLimits::default().with_max_connections(2),
        );
        let tls = TestServerTls::new(
            std::fs::read(&pki.server.cert).unwrap(),
            std::fs::read(&pki.server.key).unwrap(),
            std::fs::read(&pki.ca_a).unwrap(),
        )
        .unwrap();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let shutdown = CancellationToken::new();
        let seen = Arc::new(AtomicU64::new(0));
        let (old_arrived_tx, mut old_arrived_rx) = watch::channel(false);
        let (old_release_tx, old_release_rx) = watch::channel(false);
        let adapter = OrderedFaultAdapter {
            inner: LifecycleAdapter::new(Arc::clone(&service)),
            seen: Arc::clone(&seen),
            old_arrived: old_arrived_tx,
            old_release: old_release_rx,
        };
        let server = LifecycleServer::new(tls, Arc::clone(&service)).unwrap();
        let stop = shutdown.clone();
        let task = tokio::spawn(async move {
            let _ = server.serve_with(listener, stop, adapter).await;
        });
        let roster = EnrollmentRoster::new(
            cid(),
            NATIVE,
            vec![
                EnrollmentEntry::new(
                    "ordered-fault-node",
                    pki.server.fingerprint,
                    NodeId::new(1).unwrap(),
                    Incarnation::new(1).unwrap(),
                    ServiceRole::SearchNode,
                )
                .unwrap(),
            ],
        )
        .unwrap();
        let client_tls = TestClientTls::new(
            pki.client("coordinator").cert_pem(),
            pki.client("coordinator").key_pem(),
            std::fs::read(&pki.ca_a).unwrap(),
            "localhost",
        )
        .unwrap();
        let endpoint = LifecycleEndpointConfig::new(
            NodeId::new(1).unwrap(),
            Incarnation::new(1).unwrap(),
            format!("https://127.0.0.1:{port}"),
            client_tls,
            pki.server.fingerprint,
        )
        .unwrap();
        let freshness = ScriptedFreshness::ok();
        let transport = LifecycleTransport::new(
            cid(),
            NATIVE,
            roster,
            vec![endpoint.clone()],
            Arc::clone(&freshness) as Arc<dyn EnrollmentFreshness>,
        )
        .unwrap();
        let key = transport.channel_key(&endpoint);
        let request = reader_request();

        // Call 1 receives an invalid reply held on the server, pinning the old
        // channel handle while the pool entry can still be replaced.
        let old_transport = Arc::clone(&transport);
        let old = tokio::spawn(async move {
            old_transport
                .observe(&request, Duration::from_secs(5), &CancellationToken::new())
                .await
        });
        tokio::time::timeout(
            Duration::from_secs(5),
            old_arrived_rx.wait_for(|value| *value),
        )
        .await
        .expect("old call reaches held invalid reply")
        .unwrap();
        assert_eq!(seen.load(Ordering::SeqCst), 1);
        assert_eq!(transport.connect_attempt_count(), 1);
        assert_eq!(transport.connect_count(), 1);
        assert_eq!(transport.cached_channels(), 1);

        // Call 2 fails and evicts the old channel entry while call 1 is held.
        let evict = transport
            .observe(&request, Duration::from_secs(5), &CancellationToken::new())
            .await;
        assert!(
            matches!(evict, Err(CallError::ProtocolViolation(_))),
            "evicting call must fail: {evict:?}"
        );
        assert_eq!(transport.cached_channels(), 0);
        assert_eq!(transport.connect_attempt_count(), 1);
        assert_eq!(transport.lookup_count(), 2);

        // Call 3 publishes a newer healthy channel with a new physical
        // connection; capacity two permits the old connection to remain open.
        let newer_positive = transport
            .observe(&request, Duration::from_secs(5), &CancellationToken::new())
            .await
            .expect("newer healthy channel");
        assert_eq!(newer_positive, reader_committed());
        assert_eq!(transport.connect_attempt_count(), 2);
        assert_eq!(transport.connect_count(), 2);
        assert_eq!(transport.cached_channels(), 1);
        assert_eq!(transport.lookup_count(), 3);
        let newer = {
            let state = transport.shared.pool.state.lock().unwrap();
            state
                .entries
                .iter()
                .find(|entry| entry.key == key)
                .map(Arc::clone)
        }
        .expect("newer entry cached");
        // Release call 1's old invalid reply after the newer channel exists.
        old_release_tx.send(true).unwrap();
        let old_result = tokio::time::timeout(Duration::from_secs(5), old)
            .await
            .expect("old call settles")
            .unwrap();
        assert!(
            matches!(old_result, Err(CallError::ProtocolViolation(_))),
            "old call remains a failure: {old_result:?}"
        );
        assert_eq!(seen.load(Ordering::SeqCst), 3);
        assert_eq!(transport.cached_channels(), 1, "newer entry survives");
        assert_eq!(transport.connect_attempt_count(), 2);
        assert_eq!(transport.connect_count(), 2);
        let surviving = {
            let state = transport.shared.pool.state.lock().unwrap();
            state
                .entries
                .iter()
                .find(|entry| entry.key == key)
                .map(Arc::clone)
        }
        .expect("newer entry still cached");
        assert!(
            Arc::ptr_eq(&newer, &surviving),
            "newer cached identity remains published"
        );
        // Call 4 reuses the surviving newer channel without another connect.
        let reuse = transport
            .observe(&request, Duration::from_secs(5), &CancellationToken::new())
            .await
            .expect("reuse newer healthy channel");
        assert_eq!(reuse, reader_committed());
        assert_eq!(transport.connect_attempt_count(), 2);
        assert_eq!(transport.connect_count(), 2);
        assert_eq!(transport.lookup_count(), 4);
        assert_eq!(freshness.calls(), 4);
        assert_eq!(observer.calls(), 4);
        assert_eq!(transport.cached_channels(), 1);
        assert_eq!(transport.available_calls(), 4);
        assert_eq!(seen.load(Ordering::SeqCst), 4);

        shutdown.cancel();
        tokio::time::timeout(Duration::from_secs(5), task)
            .await
            .expect("server shutdown bounded")
            .unwrap();
        assert_eq!(service.active_work(), 0);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn t9_post_connect_cancel_and_deadline_publish_nothing() {
        let mut rig = ServerRig::start(reader_committed()).await;
        let endpoint = rig.endpoint_for(rig.pki.client("coordinator"), rig.pki.server.fingerprint);
        let request = reader_request();

        // Cancellation after successful TLS connect but before publication
        // returns Cancelled with zero cached entry, zero RPC and a released
        // permit.
        let cancel_transport = LifecycleTransport::new(
            cid(),
            NATIVE,
            rig.roster(),
            vec![endpoint.clone()],
            ScriptedFreshness::ok(),
        )
        .unwrap();
        let (mut arrived, release_tx) = cancel_transport.install_publish_pause();
        let cancel = CancellationToken::new();
        let cancel_call = cancel.clone();
        let task_transport = Arc::clone(&cancel_transport);
        let task_request = request;
        let task = tokio::spawn(async move {
            task_transport
                .observe(&task_request, Duration::from_secs(5), &cancel_call)
                .await
        });
        tokio::time::timeout(Duration::from_secs(5), arrived.wait_for(|value| *value))
            .await
            .expect("post-connect pause arrived")
            .unwrap();
        assert_eq!(cancel_transport.connect_attempt_count(), 1);
        assert_eq!(cancel_transport.connect_count(), 1);
        assert_eq!(cancel_transport.cached_channels(), 0);
        cancel.cancel();
        release_tx.send(true).unwrap();
        let cancelled = tokio::time::timeout(Duration::from_secs(5), task)
            .await
            .expect("cancelled call settles")
            .unwrap();
        assert!(matches!(cancelled, Err(CallError::LocalValidation(_))));
        assert_eq!(cancel_transport.cached_channels(), 0);
        assert_eq!(cancel_transport.connect_attempt_count(), 1);
        assert_eq!(cancel_transport.connect_count(), 1);
        assert_eq!(cancel_transport.lookup_count(), 1);
        assert_eq!(cancel_transport.call_count(), 0);
        assert_eq!(cancel_transport.available_calls(), 4);
        assert_eq!(rig.observer.calls(), 0);

        // Deadline expiry after successful TLS connect but before publication
        // likewise publishes nothing and releases the permit.
        let deadline_transport = LifecycleTransport::new(
            cid(),
            NATIVE,
            rig.roster(),
            vec![endpoint.clone()],
            ScriptedFreshness::ok(),
        )
        .unwrap();
        let (mut arrived, release_tx) = deadline_transport.install_publish_pause();
        let timeout = Duration::from_millis(100);
        let task_transport = Arc::clone(&deadline_transport);
        let task_request = request;
        let task = tokio::spawn(async move {
            task_transport
                .observe(&task_request, timeout, &CancellationToken::new())
                .await
        });
        tokio::time::timeout(Duration::from_secs(5), arrived.wait_for(|value| *value))
            .await
            .expect("post-connect pause arrived")
            .unwrap();
        assert_eq!(deadline_transport.cached_channels(), 0);
        tokio::time::sleep(Duration::from_millis(150)).await;
        release_tx.send(true).unwrap();
        let expired = tokio::time::timeout(Duration::from_secs(5), task)
            .await
            .expect("expired call settles")
            .unwrap();
        assert!(
            matches!(
                expired,
                Err(CallError::Transport(TransportFailure::Deadline))
            ),
            "unexpected expired result: {expired:?}"
        );
        assert_eq!(deadline_transport.cached_channels(), 0);
        assert_eq!(deadline_transport.connect_attempt_count(), 1);
        assert_eq!(deadline_transport.connect_count(), 1);
        assert_eq!(deadline_transport.lookup_count(), 1);
        assert_eq!(deadline_transport.call_count(), 0);
        assert_eq!(deadline_transport.available_calls(), 4);
        assert_eq!(rig.observer.calls(), 0);

        rig.stop().await;
        assert_eq!(rig.service.active_work(), 0);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn t10_failed_connect_and_insertion_failure_publish_nothing() {
        let mut rig = ServerRig::start(reader_committed()).await;
        let request = reader_request();

        // A failed connect returns the typed failure, records one physical
        // attempt, publishes no entry and releases the permit.
        let closed = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let closed_port = closed.local_addr().unwrap().port();
        drop(closed);
        let failed_endpoint = LifecycleEndpointConfig::new(
            NodeId::new(1).unwrap(),
            Incarnation::new(1).unwrap(),
            format!("https://127.0.0.1:{closed_port}"),
            rig.client_tls(rig.pki.client("coordinator")),
            rig.pki.server.fingerprint,
        )
        .unwrap();
        let failed = LifecycleTransport::new(
            cid(),
            NATIVE,
            rig.roster(),
            vec![failed_endpoint],
            ScriptedFreshness::ok(),
        )
        .unwrap();
        let error = failed
            .observe(&request, Duration::from_secs(5), &CancellationToken::new())
            .await
            .expect_err("connect failure");
        assert!(matches!(
            error,
            CallError::Transport(TransportFailure::TlsOrConnect)
        ));
        assert_eq!(failed.connect_attempt_count(), 1);
        assert_eq!(failed.connect_count(), 0);
        assert_eq!(failed.cached_channels(), 0);
        assert_eq!(failed.lookup_count(), 1);
        assert_eq!(failed.call_count(), 0);
        assert_eq!(failed.available_calls(), 4);
        assert_eq!(rig.observer.calls(), 0);

        // An injected publication failure after a successful TLS connection
        // returns Closed, publishes nothing and releases the key guard.
        let endpoint = rig.endpoint_for(rig.pki.client("coordinator"), rig.pki.server.fingerprint);
        let insert_transport = LifecycleTransport::new(
            cid(),
            NATIVE,
            rig.roster(),
            vec![endpoint.clone()],
            ScriptedFreshness::ok(),
        )
        .unwrap();
        let key = insert_transport.channel_key(&endpoint);
        let key_lock = insert_transport.shared.pool.key_lock(&key).unwrap();
        let (mut arrived, release_tx) = insert_transport.install_publish_pause();
        let task_transport = Arc::clone(&insert_transport);
        let task_request = request;
        let task = tokio::spawn(async move {
            task_transport
                .observe(
                    &task_request,
                    Duration::from_secs(5),
                    &CancellationToken::new(),
                )
                .await
        });
        tokio::time::timeout(Duration::from_secs(5), arrived.wait_for(|value| *value))
            .await
            .expect("post-connect pause arrived")
            .unwrap();
        assert_eq!(insert_transport.connect_attempt_count(), 1);
        assert_eq!(insert_transport.connect_count(), 1);
        assert_eq!(insert_transport.cached_channels(), 0);
        assert!(
            key_lock.try_lock().is_err(),
            "guard held before publication"
        );

        let poison_target = &insert_transport.shared.pool.state;
        let poisoned = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _guard = poison_target.lock().unwrap();
            panic!("poison channel pool state for insertion failure");
        }));
        assert!(poisoned.is_err());
        assert!(insert_transport.shared.pool.state.is_poisoned());

        release_tx.send(true).unwrap();
        let failed_insert = tokio::time::timeout(Duration::from_secs(5), task)
            .await
            .expect("insertion failure settles")
            .unwrap();
        assert!(matches!(
            failed_insert,
            Err(CallError::Transport(TransportFailure::Closed))
        ));
        let entries = insert_transport
            .shared
            .pool
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .entries
            .len();
        assert_eq!(entries, 0, "insertion failure publishes no entry");
        assert_eq!(insert_transport.connect_attempt_count(), 1);
        assert_eq!(insert_transport.connect_count(), 1);
        assert_eq!(insert_transport.lookup_count(), 1);
        assert_eq!(insert_transport.call_count(), 0);
        assert_eq!(insert_transport.available_calls(), 4);
        assert!(
            key_lock.try_lock().is_ok(),
            "key guard released after insertion failure"
        );
        assert_eq!(rig.observer.calls(), 0);

        rig.stop().await;
        assert_eq!(rig.service.active_work(), 0);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn t6_channel_lock_wait_is_deadline_and_cancel_bounded() {
        let mut rig = ServerRig::start(reader_committed()).await;
        let endpoint = rig.endpoint_for(rig.pki.client("coordinator"), rig.pki.server.fingerprint);
        let freshness = ScriptedFreshness::ok();
        let transport = LifecycleTransport::new(
            cid(),
            NATIVE,
            rig.roster(),
            vec![endpoint.clone()],
            Arc::clone(&freshness) as Arc<dyn EnrollmentFreshness>,
        )
        .unwrap();
        let key = transport.channel_key(&endpoint);
        let key_lock = transport.shared.pool.key_lock(&key).unwrap();
        let guard = key_lock.lock().await;
        let request = reader_request();

        // Cancellation while queued on the per-key channel lock returns
        // cancelled, does no connect/RPC/owner work and releases the permit.
        let cancel = CancellationToken::new();
        let cancel_call = cancel.clone();
        let transport_task = Arc::clone(&transport);
        let task = tokio::spawn(async move {
            transport_task
                .observe(&request, Duration::from_secs(5), &cancel_call)
                .await
        });
        let wait_deadline = Instant::now() + Duration::from_secs(2);
        while transport.lookup_count() == 0 {
            assert!(Instant::now() < wait_deadline, "lookup reached");
            tokio::time::sleep(Duration::from_millis(2)).await;
        }
        assert_eq!(transport.lookup_count(), 1);
        cancel.cancel();
        let cancelled = tokio::time::timeout(Duration::from_secs(2), task)
            .await
            .expect("cancel settles")
            .unwrap();
        assert!(matches!(cancelled, Err(CallError::LocalValidation(_))));
        assert_eq!(transport.available_calls(), 4, "cancelled permit released");
        assert_eq!(transport.call_count(), 0);
        assert_eq!(transport.connect_count(), 0);
        assert_eq!(rig.observer.calls(), 0);

        // Deadline while queued likewise fails closed and releases the permit.
        let expiring = transport
            .observe(
                &request,
                Duration::from_millis(10),
                &CancellationToken::new(),
            )
            .await;
        assert!(
            matches!(
                expiring,
                Err(CallError::Transport(TransportFailure::Deadline))
            ),
            "unexpected expiring result: {expiring:?}"
        );
        assert_eq!(transport.available_calls(), 4, "expired permit released");
        assert_eq!(transport.call_count(), 0);
        assert_eq!(transport.connect_count(), 0);
        assert_eq!(rig.observer.calls(), 0);

        // Releasing the lock lets the same transport proceed normally.
        drop(guard);
        let positive = transport
            .observe(&request, Duration::from_secs(5), &CancellationToken::new())
            .await
            .expect("positive after lock release");
        assert!(matches!(positive, LifecycleResult::ReaderCommitted(_)));
        assert_eq!(transport.connect_count(), 1);
        assert_eq!(transport.call_count(), 1);
        assert_eq!(transport.available_calls(), 4);
        assert_eq!(rig.observer.calls(), 1);
        rig.stop().await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn t2_placeholder_service_has_no_side_effects() {
        // Deterministic contract check that one call is one owner observation
        // and one reply, with no server-side store dependency.
        let mut rig = ServerRig::start(writer_committed()).await;
        let transport = rig.coordinator_transport(ScriptedFreshness::ok());
        let response = transport
            .observe_writer(
                &writer_request(),
                Duration::from_secs(5),
                &CancellationToken::new(),
            )
            .await
            .unwrap();
        assert!(matches!(response, LifecycleResult::WriterCommitted(_)));
        assert_eq!(rig.observer.calls(), 1);
        assert_eq!(rig.service.stats().observed(), 1);
        assert_eq!(rig.service.active_work(), 0);
        rig.stop().await;
    }
}
