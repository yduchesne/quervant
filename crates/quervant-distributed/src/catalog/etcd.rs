//! The production etcd v3 adapter and trusted operator configuration (D02 §6.2).
//!
//! This module is intentionally thin: it maps the catalog's narrow `Kv` seam
//! onto the pinned upstream `etcd-client` API and reduces every backend failure
//! to a sanitized typed failure. All catalog semantics live in the private
//! `store` module.

use std::fmt;
use std::future::Future;
use std::pin::Pin;
use std::time::Duration;

use etcd_client::{
    Client, Compare, CompareOp, ConnectOptions, Error as EtcdError, GetOptions, KvClient, Txn,
    TxnOp,
};
use tonic::Code;

use crate::rpc::tls::ClientTlsMaterial;

use super::kv::{
    CompareSpec, Kv, KvFailure, KvPair, RangeReply, RangeSpec, TxnReply, TxnSpec, WriteSpec,
};
use super::store::Catalog;
use super::types::{
    CatalogError, CatalogPage, CatalogResult, CatalogView, ClusterId, EntryVersion, IndexId,
    IndexName, MutationReceipt, OperationId, SchemaVersion,
};

/// Maximum endpoint byte length.
pub(crate) const MAX_ENDPOINT_BYTES: usize = 1024;
/// Connect budget (separate from the per-operation budget).
const CONNECT_TIMEOUT: Duration = Duration::from_secs(3);
const REQUEST_TIMEOUT: Duration = Duration::from_secs(10);
/// Max decoded gRPC message size (33 records of <=64 KiB plus headers).
const MAX_DECODING_BYTES: usize = 4 * 1024 * 1024;
/// Max encoded gRPC message size for a bounded catalog transaction.
const MAX_ENCODING_BYTES: usize = 512 * 1024;
/// The exact pinned etcd compaction status message.
const COMPACTED_MESSAGE: &str = "etcdserver: mvcc: required revision has been compacted";

/// Trusted operator configuration for one logical catalog cluster.
#[derive(Clone)]
pub struct EtcdCatalogConfig {
    endpoint: String,
    tls: ClientTlsMaterial,
    cluster_id: ClusterId,
    expected_native_etcd_id: u64,
}

impl EtcdCatalogConfig {
    /// Build a validated configuration.
    ///
    /// `endpoint` must be an explicit `https://host:port` authority with an
    /// explicit numeric port and no userinfo, query, fragment or non-root path.
    /// `expected_native_etcd_id` is obtained out of band from a trusted
    /// provisioning record, never learned from whatever endpoint answers.
    pub fn new(
        endpoint: impl Into<String>,
        tls: ClientTlsMaterial,
        cluster_id: ClusterId,
        expected_native_etcd_id: u64,
    ) -> CatalogResult<Self> {
        let mut endpoint = endpoint.into();
        // Validate the ORIGINAL input before any normalization, so `//` and
        // other non-root paths are rejected rather than normalized away.
        validate_endpoint(&endpoint)?;
        if endpoint.ends_with('/') {
            endpoint.pop();
        }
        // Authentic Tonic URI parse on the normalized endpoint (structural
        // checks above are stricter than Tonic's own acceptance).
        tonic::transport::Endpoint::from_shared(endpoint.clone())
            .map_err(|_| CatalogError::InvalidInput)?;
        if expected_native_etcd_id == 0 || tls.expected_dns_name().contains('*') {
            return Err(CatalogError::InvalidInput);
        }
        Ok(Self {
            endpoint,
            tls,
            cluster_id,
            expected_native_etcd_id,
        })
    }

    /// The expected logical cluster id.
    #[must_use]
    pub const fn cluster_id(&self) -> ClusterId {
        self.cluster_id
    }

    /// The expected physical etcd cluster id.
    #[must_use]
    pub const fn expected_native_etcd_id(&self) -> u64 {
        self.expected_native_etcd_id
    }

    /// The normalized `https://host:port` endpoint key used for uniqueness.
    #[must_use]
    pub(crate) fn endpoint_key(&self) -> &str {
        &self.endpoint
    }
}

impl fmt::Debug for EtcdCatalogConfig {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("EtcdCatalogConfig")
            .field("endpoint", &"<redacted>")
            .field("tls", &"<redacted>")
            .field("cluster_id", &self.cluster_id)
            .field("expected_native_etcd_id", &self.expected_native_etcd_id)
            .finish()
    }
}

/// Validate `https://host:port` structurally (before the real Tonic parse).
pub(crate) fn validate_endpoint(endpoint: &str) -> CatalogResult<()> {
    if endpoint.is_empty() || endpoint.len() > MAX_ENDPOINT_BYTES {
        return Err(CatalogError::InvalidInput);
    }
    if !endpoint.is_ascii()
        || endpoint
            .bytes()
            .any(|byte| byte.is_ascii_whitespace() || byte.is_ascii_control())
        || endpoint.contains('\\')
    {
        return Err(CatalogError::InvalidInput);
    }
    let rest = endpoint
        .strip_prefix("https://")
        .ok_or(CatalogError::InvalidInput)?;
    if rest.contains(['@', '?', '#']) {
        return Err(CatalogError::InvalidInput);
    }
    let (authority, path) = match rest.find('/') {
        Some(index) => (&rest[..index], &rest[index..]),
        None => (rest, ""),
    };
    if !(path.is_empty() || path == "/") || authority.is_empty() {
        return Err(CatalogError::InvalidInput);
    }
    let (host, port) = split_host_port(authority)?;
    validate_host(host)?;
    if port.is_empty() || !port.bytes().all(|byte| byte.is_ascii_digit()) {
        return Err(CatalogError::InvalidInput);
    }
    let port: u16 = port.parse().map_err(|_| CatalogError::InvalidInput)?;
    if port == 0 {
        return Err(CatalogError::InvalidInput);
    }
    Ok(())
}

fn split_host_port(authority: &str) -> CatalogResult<(&str, &str)> {
    if let Some(stripped) = authority.strip_prefix('[') {
        let close = stripped.find(']').ok_or(CatalogError::InvalidInput)?;
        let host = &stripped[..close];
        let after = &stripped[close + 1..];
        let port = after.strip_prefix(':').ok_or(CatalogError::InvalidInput)?;
        // A bracketed host must be an actual IPv6 literal (no zone, no IPv4/DNS).
        host.parse::<std::net::Ipv6Addr>()
            .map_err(|_| CatalogError::InvalidInput)?;
        Ok((host, port))
    } else {
        if authority.contains(['[', ']']) {
            return Err(CatalogError::InvalidInput);
        }
        let index = authority.rfind(':').ok_or(CatalogError::InvalidInput)?;
        let host = &authority[..index];
        if host.contains(':') {
            return Err(CatalogError::InvalidInput);
        }
        Ok((host, &authority[index + 1..]))
    }
}

fn validate_host(host: &str) -> CatalogResult<()> {
    if host.is_empty() || host.contains('*') {
        return Err(CatalogError::InvalidInput);
    }
    // Bracketed IPv6 literal (colons only appear unbracketed inside `[...]`).
    if host.contains(':') {
        return host
            .parse::<std::net::Ipv6Addr>()
            .map(|_| ())
            .map_err(|_| CatalogError::InvalidInput);
    }
    if host.parse::<std::net::Ipv4Addr>().is_ok() {
        return Ok(());
    }
    let mut name = host;
    if let Some(stripped) = name.strip_suffix('.') {
        name = stripped;
    }
    if name.is_empty() || name.len() > 253 {
        return Err(CatalogError::InvalidInput);
    }
    for label in name.split('.') {
        if label.is_empty()
            || label.len() > 63
            || label.starts_with('-')
            || label.ends_with('-')
            || !label
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
        {
            return Err(CatalogError::InvalidInput);
        }
    }
    Ok(())
}

fn map_connect_failure(failure: KvFailure) -> CatalogError {
    match failure {
        KvFailure::Deadline => CatalogError::Deadline,
        KvFailure::PermissionDenied => CatalogError::PermissionDenied,
        _ => CatalogError::Unavailable,
    }
}

// ---------------------------------------------------------------------------
// The thin etcd-backed KV implementation.
// ---------------------------------------------------------------------------

/// The etcd-backed [`Kv`] implementation.
pub(crate) struct EtcdKv {
    kv: KvClient,
}

impl EtcdKv {
    /// Connect with the explicit mTLS material and expected native identity.
    pub(crate) async fn connect(config: &EtcdCatalogConfig) -> CatalogResult<Self> {
        let deadline = tokio::time::Instant::now()
            .checked_add(CONNECT_TIMEOUT)
            .ok_or(CatalogError::Deadline)?;
        let client = connect_etcd_client(config, deadline).await?;
        let kv = client
            .kv_client()
            .max_decoding_message_size(MAX_DECODING_BYTES)
            .max_encoding_message_size(MAX_ENCODING_BYTES);
        // Publish only after the final deadline check on the owned handle.
        super::store::check_deadline(deadline).map_err(map_connect_failure)?;
        Ok(Self { kv })
    }
}

/// Build the exact bounded mTLS channel/client shared by catalog and control.
///
/// The caller owns the absolute `deadline`; this helper performs the single
/// `connect` attempt and the `Client::from_channel` construction under it and
/// does not publish a handle once the budget has elapsed.
pub(crate) async fn connect_etcd_client(
    config: &EtcdCatalogConfig,
    deadline: tokio::time::Instant,
) -> CatalogResult<Client> {
    let endpoint = tonic::transport::Endpoint::from_shared(config.endpoint.clone())
        .map_err(|_| CatalogError::InvalidInput)?
        .tls_config(config.tls.client_tls_config())
        .map_err(|_| CatalogError::InvalidInput)?
        .connect_timeout(CONNECT_TIMEOUT)
        .timeout(REQUEST_TIMEOUT)
        .buffer_size(8)
        .concurrency_limit(8)
        .initial_stream_window_size(65_536)
        .initial_connection_window_size(262_144)
        .http2_adaptive_window(false);
    let channel = super::store::with_deadline(deadline, async {
        #[cfg(test)]
        crate::host::test_support::record_control_physical_dial();
        endpoint.connect().await.map_err(|_| KvFailure::Unavailable)
    })
    .await
    .map_err(map_connect_failure)?;
    let client = super::store::with_deadline(deadline, async {
        Client::from_channel(
            etcd_client::Channel::Tonic(channel),
            Some(
                ConnectOptions::new()
                    .with_require_leader(true)
                    .with_auto_token_refresh(false),
            ),
        )
        .await
        .map_err(|error| map_error(&error))
    })
    .await
    .map_err(map_connect_failure)?;
    super::store::check_deadline(deadline).map_err(map_connect_failure)?;
    Ok(client)
}

pub(crate) fn build_get_options(spec: &RangeSpec) -> GetOptions {
    let mut options = GetOptions::new().with_limit(spec.limit);
    if let Some(end) = &spec.end {
        options = options.with_range(end.clone());
    }
    if let Some(revision) = spec.revision {
        options = options.with_revision(revision);
    }
    options
}

fn build_txn(spec: &TxnSpec) -> Txn {
    let compares: Vec<Compare> = spec
        .compares
        .iter()
        .map(|compare| match compare {
            CompareSpec::VersionEq(key, value) => {
                Compare::version(key.clone(), CompareOp::Equal, *value)
            }
            CompareSpec::ModRevisionEq(key, value) => {
                Compare::mod_revision(key.clone(), CompareOp::Equal, *value)
            }
            CompareSpec::ValueEq(key, value) => {
                Compare::value(key.clone(), CompareOp::Equal, value.clone())
            }
            CompareSpec::PrefixVersionZero(prefix) => {
                Compare::version(prefix.clone(), CompareOp::Equal, 0).with_prefix()
            }
        })
        .collect();
    let writes: Vec<TxnOp> = spec
        .success
        .iter()
        .map(|write| match write {
            WriteSpec::Put(key, value) => TxnOp::put(key.clone(), value.clone(), None),
            WriteSpec::DeleteExact(key) => TxnOp::delete(key.clone(), None),
        })
        .collect();
    Txn::new()
        .when(compares)
        .and_then(writes)
        .or_else(Vec::new())
}

/// Sanitize a gRPC status into a typed failure (no message retained).
pub(crate) fn map_status(status: &tonic::Status) -> KvFailure {
    match status.code() {
        Code::DeadlineExceeded => KvFailure::Deadline,
        Code::PermissionDenied | Code::Unauthenticated => KvFailure::PermissionDenied,
        Code::OutOfRange => {
            if status.message() == COMPACTED_MESSAGE {
                KvFailure::Compacted
            } else {
                KvFailure::InvalidResponse
            }
        }
        _ => KvFailure::Unavailable,
    }
}

/// Sanitize an upstream etcd-client error into a typed failure.
pub(crate) fn map_error(error: &EtcdError) -> KvFailure {
    match error {
        EtcdError::GRpcStatus(status) => map_status(status),
        EtcdError::InvalidArgs(_) | EtcdError::InvalidUri(_) => KvFailure::InvalidResponse,
        EtcdError::Utf8Error(_) => KvFailure::InvalidResponse,
        EtcdError::IoError(_)
        | EtcdError::TransportError(_)
        | EtcdError::EndpointError(_)
        | EtcdError::Internal(_)
        | EtcdError::WatchError(_)
        | EtcdError::LeaseKeepAliveError(_)
        | EtcdError::ElectError(_)
        | EtcdError::InvalidMetadataValue(_)
        | EtcdError::EndpointsNotManaged => KvFailure::Unavailable,
    }
}

/// Pure header/pairs → [`RangeReply`] transformation (test oracle).
#[cfg(test)]
pub(crate) fn range_reply_from(
    header: Option<(u64, i64)>,
    pairs: Vec<KvPair>,
    more: bool,
) -> Result<RangeReply, KvFailure> {
    let (native_cluster_id, revision) = header.ok_or(KvFailure::InvalidResponse)?;
    if native_cluster_id == 0 || revision <= 0 {
        return Err(KvFailure::InvalidResponse);
    }
    Ok(RangeReply {
        native_cluster_id,
        revision,
        pairs,
        more,
    })
}

/// Pure header → [`TxnReply`] transformation.
pub(crate) fn txn_reply_from(
    header: Option<(u64, i64)>,
    succeeded: bool,
) -> Result<TxnReply, KvFailure> {
    let (native_cluster_id, revision) = header.ok_or(KvFailure::InvalidResponse)?;
    if revision <= 0 {
        return Err(KvFailure::InvalidResponse);
    }
    Ok(TxnReply {
        native_cluster_id,
        revision,
        succeeded,
    })
}

pub(crate) fn header_tuple(header: Option<&etcd_client::ResponseHeader>) -> Option<(u64, i64)> {
    header.map(|header| (header.cluster_id(), header.revision()))
}

pub(crate) fn map_get_response(
    response: &etcd_client::GetResponse,
    spec: &RangeSpec,
) -> Result<RangeReply, KvFailure> {
    let (native, revision) = response
        .header()
        .map(|header| (header.cluster_id(), header.revision()))
        .ok_or(KvFailure::InvalidResponse)?;
    if native == 0 || revision <= 0 {
        return Err(KvFailure::InvalidResponse);
    }
    let limit = usize::try_from(spec.limit).map_err(|_| KvFailure::InvalidResponse)?;
    let kvs = response.kvs();
    let more = response.more();
    if kvs.len() > limit {
        return Err(KvFailure::InvalidResponse);
    }
    if more && kvs.len() != limit {
        return Err(KvFailure::InvalidResponse);
    }
    if spec.end.is_none() && kvs.len() > 1 {
        return Err(KvFailure::InvalidResponse);
    }
    let mut pairs = Vec::with_capacity(kvs.len());
    for pair in kvs {
        if pair.key().is_empty() || pair.key().len() > super::kv::MAX_KEY_BYTES {
            return Err(KvFailure::InvalidResponse);
        }
        if pair.value().len() > super::kv::MAX_VALUE_BYTES {
            return Err(KvFailure::InvalidResponse);
        }
        pairs.push(KvPair {
            key: pair.key().to_vec(),
            value: pair.value().to_vec(),
            create_revision: pair.create_revision(),
            mod_revision: pair.mod_revision(),
            version: pair.version(),
            lease: pair.lease(),
        });
    }
    Ok(RangeReply {
        native_cluster_id: native,
        revision,
        pairs,
        more,
    })
}

fn map_txn_response(response: &etcd_client::TxnResponse) -> Result<TxnReply, KvFailure> {
    txn_reply_from(header_tuple(response.header()), response.succeeded())
}

impl Kv for EtcdKv {
    fn range<'a>(
        &'a mut self,
        spec: RangeSpec,
    ) -> Pin<Box<dyn Future<Output = Result<RangeReply, KvFailure>> + Send + 'a>> {
        Box::pin(async move {
            spec.validate()?;
            let options = build_get_options(&spec);
            let response = self
                .kv
                .get(spec.start.clone(), Some(options))
                .await
                .map_err(|error| map_error(&error))?;
            map_get_response(&response, &spec)
        })
    }

    fn txn<'a>(
        &'a mut self,
        spec: TxnSpec,
    ) -> Pin<Box<dyn Future<Output = Result<TxnReply, KvFailure>> + Send + 'a>> {
        Box::pin(async move {
            spec.validate()?;
            let txn = build_txn(&spec);
            let response = self.kv.txn(txn).await.map_err(|error| map_error(&error))?;
            map_txn_response(&response)
        })
    }
}

// ---------------------------------------------------------------------------
// Public trusted handle.
// ---------------------------------------------------------------------------

/// The trusted embedded catalog handle backed by real etcd.
pub struct EtcdCatalog {
    catalog: Catalog<EtcdKv>,
}

impl EtcdCatalog {
    /// Connect and validate existing catalog meta. Never bootstraps.
    pub async fn open(config: EtcdCatalogConfig) -> CatalogResult<Self> {
        let kv = EtcdKv::connect(&config).await?;
        let catalog =
            Catalog::open(kv, config.cluster_id(), config.expected_native_etcd_id()).await?;
        Ok(Self { catalog })
    }

    /// Explicit one-time bootstrap of a genuinely empty namespace.
    pub async fn bootstrap_new(config: EtcdCatalogConfig) -> CatalogResult<Self> {
        let kv = EtcdKv::connect(&config).await?;
        let catalog =
            Catalog::bootstrap_new(kv, config.cluster_id(), config.expected_native_etcd_id())
                .await?;
        Ok(Self { catalog })
    }

    /// Admit a fresh validated view.
    pub async fn view(&mut self) -> CatalogResult<CatalogView> {
        self.catalog.view().await
    }

    /// Look up one entry by allocated id at the pinned view.
    pub async fn get_by_id(
        &mut self,
        view: &CatalogView,
        id: IndexId,
    ) -> CatalogResult<Option<super::types::CatalogEntry>> {
        self.catalog.get_by_id(view, id).await
    }

    /// Look up one entry by exact name at the pinned view.
    pub async fn get_by_name(
        &mut self,
        view: &CatalogView,
        name: &IndexName,
    ) -> CatalogResult<Option<super::types::CatalogEntry>> {
        self.catalog.get_by_name(view, name).await
    }

    /// Read one bounded ascending page at the pinned view.
    pub async fn list_page(
        &mut self,
        view: &CatalogView,
        after: Option<IndexId>,
        limit: u32,
    ) -> CatalogResult<CatalogPage> {
        self.catalog.list_page(view, after, limit).await
    }

    /// Read one exact schema version at the pinned view.
    pub async fn get_schema(
        &mut self,
        view: &CatalogView,
        id: IndexId,
        version: SchemaVersion,
    ) -> CatalogResult<Option<super::schema::SchemaDescriptor>> {
        self.catalog.get_schema(view, id, version).await
    }

    /// Read one immutable operation receipt at the pinned view.
    pub async fn get_receipt(
        &mut self,
        view: &CatalogView,
        op: OperationId,
    ) -> CatalogResult<Option<MutationReceipt>> {
        self.catalog.get_receipt(view, op).await
    }

    /// Create a new metadata-only index.
    pub async fn create(
        &mut self,
        op: OperationId,
        name: IndexName,
        schema: &quervant_core::contract::schema::Schema,
        shard_count: u32,
    ) -> CatalogResult<MutationReceipt> {
        self.catalog.create(op, name, schema, shard_count).await
    }

    /// Rename a `Creating` index.
    pub async fn rename(
        &mut self,
        op: OperationId,
        id: IndexId,
        expected: EntryVersion,
        new_name: IndexName,
    ) -> CatalogResult<MutationReceipt> {
        self.catalog.rename(op, id, expected, new_name).await
    }

    /// Replace the schema of a `Creating` index.
    pub async fn replace_schema(
        &mut self,
        op: OperationId,
        id: IndexId,
        expected: EntryVersion,
        schema: &quervant_core::contract::schema::Schema,
    ) -> CatalogResult<MutationReceipt> {
        self.catalog.replace_schema(op, id, expected, schema).await
    }

    /// Begin the metadata-only unprovisioned tombstone.
    pub async fn begin_delete_unprovisioned(
        &mut self,
        op: OperationId,
        id: IndexId,
        expected: EntryVersion,
    ) -> CatalogResult<MutationReceipt> {
        self.catalog
            .begin_delete_unprovisioned(op, id, expected)
            .await
    }

    /// Finish the metadata-only tombstone and release the name.
    pub async fn finish_delete_unprovisioned(
        &mut self,
        op: OperationId,
        id: IndexId,
        expected: EntryVersion,
    ) -> CatalogResult<MutationReceipt> {
        self.catalog
            .finish_delete_unprovisioned(op, id, expected)
            .await
    }
}

impl fmt::Debug for EtcdCatalog {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (cluster_id, native_id) = self.catalog.identity();
        formatter
            .debug_struct("EtcdCatalog")
            .field("cluster_id", &cluster_id)
            .field("native_id", &native_id)
            .finish()
    }
}
