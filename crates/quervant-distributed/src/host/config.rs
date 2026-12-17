//! Strict typed host configuration decoding and pre-bind validation.
//!
//! Both production binaries accept one absolute, operator-owned private JSON
//! configuration file. Decoding rejects unknown fields, unsupported versions
//! and malformed identities before any listener, registration or provider
//! work. Secrets are retained only in private configuration/material files and
//! are never formatted into errors or tracing fields.

use std::fmt;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::str::FromStr;

use rustls::pki_types::CertificateDer;
use rustls::pki_types::pem::PemObject;
use serde::Deserialize;
use sha2::{Digest, Sha256};

use crate::capacity::{CapacityEntry, CapacityRoster, NodeShare};
use crate::catalog::{
    ClusterId, EtcdCatalogConfig, IndexId, LogicalShardId, OperationId, ProvisioningOperationId,
    RoutingTopology,
};
use crate::control::{
    ControlEndpoints, FailureDomain, Incarnation, NodeCapacity, NodeId, NodeProfile, RoleMask,
};
use crate::enrollment::{EnrollmentEntry, EnrollmentRoster};
use crate::rpc::tls::{ClientTlsMaterial, ServerTlsMaterial};
use crate::service::{PeerBinding, ServiceRole};

pub(crate) const HOST_CONFIG_VERSION: u32 = 1;
pub(crate) const MAX_HOST_CONFIG_BYTES: u64 = 1024 * 1024;
pub(crate) const MAX_TLS_FILE_BYTES: u64 = 128 * 1024;
pub(crate) const MAX_PEM_PATH_BYTES: usize = 4096;
pub(crate) const RUNTIME_THREADS_ENV: &str = "QUERVANT_HOST_RUNTIME_THREADS";
const COVERAGE_RUNTIME_ENV: &str = "__LLVM_PROFILE_RT_INIT_ONCE";
const MAX_RUNTIME_THREADS: usize = 64;

/// Sanitized host failure codes. No variant carries a credential, path,
/// endpoint or provider payload.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HostError {
    EnvironmentRejected,
    InvalidArguments,
    ConfigUnavailable,
    InvalidConfig,
    UnsafeFile,
    LockBusy,
    LockFailed,
    TlsConfig,
    StoreConfig,
    ListenerBind,
    ControlFatal,
    ServerFailed,
    TaskFailed,
}

impl HostError {
    /// A fixed sanitized uppercase code safe for operator logs and tests.
    #[must_use]
    pub const fn code(self) -> &'static str {
        match self {
            Self::EnvironmentRejected => "HOST_ENVIRONMENT_REJECTED",
            Self::InvalidArguments => "HOST_INVALID_ARGUMENTS",
            Self::ConfigUnavailable => "HOST_CONFIG_UNAVAILABLE",
            Self::InvalidConfig => "HOST_INVALID_CONFIG",
            Self::UnsafeFile => "HOST_UNSAFE_FILE",
            Self::LockBusy => "HOST_ROOT_LOCK_BUSY",
            Self::LockFailed => "HOST_ROOT_LOCK_FAILED",
            Self::TlsConfig => "HOST_TLS_CONFIG",
            Self::StoreConfig => "HOST_STORE_CONFIG",
            Self::ListenerBind => "HOST_LISTENER_BIND",
            Self::ControlFatal => "HOST_CONTROL_FATAL",
            Self::ServerFailed => "HOST_SERVER_FAILED",
            Self::TaskFailed => "HOST_TASK_FAILED",
        }
    }
}

impl fmt::Display for HostError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.code())
    }
}

impl std::error::Error for HostError {}

/// Reject any inherited environment name outside the explicit non-secret
/// runtime allowlist before reading configuration or printing values.
pub fn validate_process_environment() -> Result<(), HostError> {
    validate_environment_entries(
        std::env::vars_os().map(|(name, _)| name),
        std::env::var_os(RUNTIME_THREADS_ENV),
    )
}

pub(super) fn validate_environment_entries<I>(
    names: I,
    runtime_threads: Option<std::ffi::OsString>,
) -> Result<(), HostError>
where
    I: IntoIterator<Item = std::ffi::OsString>,
{
    for name in names {
        let Some(name) = name.to_str() else {
            return Err(HostError::EnvironmentRejected);
        };
        if name != RUNTIME_THREADS_ENV && name != COVERAGE_RUNTIME_ENV {
            return Err(HostError::EnvironmentRejected);
        }
    }
    if let Some(raw) = runtime_threads {
        let Some(raw) = raw.to_str() else {
            return Err(HostError::EnvironmentRejected);
        };
        let Ok(threads) = raw.parse::<usize>() else {
            return Err(HostError::EnvironmentRejected);
        };
        if !(1..=MAX_RUNTIME_THREADS).contains(&threads) {
            return Err(HostError::EnvironmentRejected);
        }
    }
    Ok(())
}

/// Read the validated non-secret runtime thread count.
#[must_use]
pub fn process_runtime_threads() -> usize {
    std::env::var(RUNTIME_THREADS_ENV)
        .ok()
        .and_then(|value| value.parse::<usize>().ok())
        .filter(|threads| (1..=MAX_RUNTIME_THREADS).contains(threads))
        .unwrap_or_else(|| {
            std::thread::available_parallelism()
                .map(std::num::NonZeroUsize::get)
                .unwrap_or(2)
                .clamp(1, 8)
        })
}

fn valid_absolute_path(path: &Path) -> bool {
    path.is_absolute() && path.as_os_str().len() <= MAX_PEM_PATH_BYTES
}

fn read_private_json(path: &str) -> Result<String, HostError> {
    let path = Path::new(path);
    if !valid_absolute_path(path) {
        return Err(HostError::InvalidConfig);
    }
    let metadata = std::fs::symlink_metadata(path).map_err(|_| HostError::ConfigUnavailable)?;
    if metadata.file_type().is_symlink() || !metadata.file_type().is_file() {
        return Err(HostError::UnsafeFile);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};
        if metadata.uid() != rustix::process::geteuid().as_raw()
            || metadata.permissions().mode() & 0o077 != 0
            || metadata.nlink() != 1
        {
            return Err(HostError::UnsafeFile);
        }
    }
    if metadata.len() == 0 || metadata.len() > MAX_HOST_CONFIG_BYTES {
        return Err(HostError::InvalidConfig);
    }
    let mut file = std::fs::File::open(path).map_err(|_| HostError::ConfigUnavailable)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let opened = file.metadata().map_err(|_| HostError::ConfigUnavailable)?;
        if opened.dev() != metadata.dev()
            || opened.ino() != metadata.ino()
            || opened.len() != metadata.len()
        {
            return Err(HostError::UnsafeFile);
        }
    }
    let mut bytes = Vec::with_capacity(usize::try_from(metadata.len()).unwrap_or(0));
    file.by_ref()
        .take(MAX_HOST_CONFIG_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| HostError::ConfigUnavailable)?;
    if bytes.is_empty() || u64::try_from(bytes.len()).unwrap_or(u64::MAX) > MAX_HOST_CONFIG_BYTES {
        return Err(HostError::InvalidConfig);
    }
    String::from_utf8(bytes).map_err(|_| HostError::InvalidConfig)
}

pub(crate) fn read_tls_file(path: &str, private_key: bool) -> Result<Vec<u8>, HostError> {
    let path = Path::new(path);
    if !valid_absolute_path(path) {
        return Err(HostError::InvalidConfig);
    }
    let metadata = std::fs::symlink_metadata(path).map_err(|_| HostError::TlsConfig)?;
    if metadata.file_type().is_symlink() || !metadata.file_type().is_file() {
        return Err(HostError::UnsafeFile);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};
        if metadata.uid() != rustix::process::geteuid().as_raw() {
            return Err(HostError::UnsafeFile);
        }
        if private_key && metadata.permissions().mode() & 0o077 != 0 {
            return Err(HostError::UnsafeFile);
        }
    }
    if metadata.len() == 0 || metadata.len() > MAX_TLS_FILE_BYTES {
        return Err(HostError::TlsConfig);
    }
    let mut file = std::fs::File::open(path).map_err(|_| HostError::TlsConfig)?;
    let mut bytes = Vec::with_capacity(usize::try_from(metadata.len()).unwrap_or(0));
    file.by_ref()
        .take(MAX_TLS_FILE_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| HostError::TlsConfig)?;
    if bytes.is_empty() || u64::try_from(bytes.len()).unwrap_or(u64::MAX) > MAX_TLS_FILE_BYTES {
        return Err(HostError::TlsConfig);
    }
    Ok(bytes)
}

/// Parse the first actual end-entity certificate from one bounded PEM chain
/// and compute its SHA-256 with the vetted `sha2` dependency.
///
/// Empty, malformed or ambiguously large chain material is refused with the
/// fixed [`HostError::TlsConfig`] code; no certificate bytes are logged.
fn first_leaf_fingerprint(pem: &[u8]) -> Result<[u8; 32], HostError> {
    if pem.is_empty() {
        return Err(HostError::TlsConfig);
    }
    let mut iter = CertificateDer::pem_slice_iter(pem);
    let first = iter
        .next()
        .ok_or(HostError::TlsConfig)
        .and_then(|cert| cert.map_err(|_| HostError::TlsConfig))?;
    if first.as_ref().is_empty() {
        return Err(HostError::TlsConfig);
    }
    let mut chain_len = 1usize;
    for cert in iter {
        let cert = cert.map_err(|_| HostError::TlsConfig)?;
        if cert.as_ref().is_empty() {
            return Err(HostError::TlsConfig);
        }
        chain_len += 1;
        if chain_len > 16 {
            return Err(HostError::TlsConfig);
        }
    }
    let digest = Sha256::digest(first.as_ref());
    let mut out = [0u8; 32];
    out.copy_from_slice(digest.as_slice());
    Ok(out)
}

pub(crate) fn decode_hex_exact<const N: usize>(text: &str) -> Result<[u8; N], HostError> {
    if text.len() != N * 2 || !text.is_ascii() {
        return Err(HostError::InvalidConfig);
    }
    let mut out = [0u8; N];
    for (index, chunk) in text.as_bytes().as_chunks::<2>().0.iter().enumerate() {
        let high = decode_hex_nibble(chunk[0]).ok_or(HostError::InvalidConfig)?;
        let low = decode_hex_nibble(chunk[1]).ok_or(HostError::InvalidConfig)?;
        out[index] = (high << 4) | low;
    }
    Ok(out)
}

fn decode_hex_nibble(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

fn parse_role(text: &str) -> Result<ServiceRole, HostError> {
    match text {
        "coordinator" => Ok(ServiceRole::Coordinator),
        "query_aggregator" => Ok(ServiceRole::QueryAggregator),
        "indexing_coordinator" => Ok(ServiceRole::IndexingCoordinator),
        "search_node" => Ok(ServiceRole::SearchNode),
        "publication_authority" => Ok(ServiceRole::PublicationAuthority),
        _ => Err(HostError::InvalidConfig),
    }
}

fn parse_roles(text: &str) -> Result<RoleMask, HostError> {
    match text {
        "reader" => Ok(RoleMask::READER),
        "writer" => Ok(RoleMask::WRITER),
        "both" => Ok(RoleMask::BOTH),
        _ => Err(HostError::InvalidConfig),
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct EtcdEndpointJson {
    endpoint: String,
    dns_name: String,
    ca_file: String,
    cert_file: String,
    key_file: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ShareJson {
    readers: u64,
    writers: u64,
    materializations: u64,
    queue_items: u64,
    memory_mib: u64,
    workspace_mib: u64,
    in_flight_calls: u64,
    get_rate_mib_s: u64,
    get_burst_mib: u64,
}

impl ShareJson {
    fn build(&self) -> Result<NodeShare, HostError> {
        NodeShare::new(
            self.readers,
            self.writers,
            self.materializations,
            self.queue_items,
            self.memory_mib,
            self.workspace_mib,
            self.in_flight_calls,
            self.get_rate_mib_s,
            self.get_burst_mib,
        )
        .map_err(|_| HostError::InvalidConfig)
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CapacityEntryJson {
    node_id: u64,
    failure_domain: u32,
    roles: String,
    reader_slots: u8,
    writer_slots: u8,
    bootstrap_slots: u8,
    memory_units: u16,
    disk_units: u16,
    host_id: u64,
    workspace_root: String,
    share: ShareJson,
}

impl CapacityEntryJson {
    fn build(&self) -> Result<CapacityEntry, HostError> {
        let node_id = NodeId::new(self.node_id).map_err(|_| HostError::InvalidConfig)?;
        let domain =
            FailureDomain::new(self.failure_domain).map_err(|_| HostError::InvalidConfig)?;
        let roles = parse_roles(&self.roles)?;
        let capacity = NodeCapacity::new(
            self.reader_slots,
            self.writer_slots,
            self.bootstrap_slots,
            self.memory_units,
            self.disk_units,
        )
        .map_err(|_| HostError::InvalidConfig)?;
        let profile = NodeProfile::new(node_id, domain, roles, capacity)
            .map_err(|_| HostError::InvalidConfig)?;
        let share = self.share.build()?;
        CapacityEntry::new(profile, share, self.host_id, self.workspace_root.clone())
            .map_err(|_| HostError::InvalidConfig)
    }
}

fn build_capacity_roster(
    cluster: ClusterId,
    native: u64,
    entries: &[CapacityEntryJson],
) -> Result<CapacityRoster, HostError> {
    let mut built = Vec::with_capacity(entries.len());
    for entry in entries {
        built.push(entry.build()?);
    }
    CapacityRoster::new(cluster, native, built).map_err(|_| HostError::InvalidConfig)
}

fn build_endpoints(
    cluster: ClusterId,
    native: u64,
    endpoints: &[EtcdEndpointJson],
    expected_leaf: Option<[u8; 32]>,
) -> Result<ControlEndpoints, HostError> {
    let mut configs = Vec::with_capacity(endpoints.len());
    for endpoint in endpoints {
        let ca = read_tls_file(&endpoint.ca_file, false)?;
        let cert = read_tls_file(&endpoint.cert_file, false)?;
        if let Some(expected) = expected_leaf
            && first_leaf_fingerprint(&cert)? != expected
        {
            return Err(HostError::TlsConfig);
        }
        let key = read_tls_file(&endpoint.key_file, true)?;
        let tls = ClientTlsMaterial::new(cert, key, ca, endpoint.dns_name.clone())
            .map_err(|_| HostError::TlsConfig)?;
        configs.push(
            EtcdCatalogConfig::new(endpoint.endpoint.clone(), tls, cluster, native)
                .map_err(|_| HostError::InvalidConfig)?,
        );
    }
    ControlEndpoints::new(configs).map_err(|_| HostError::InvalidConfig)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CredentialsJson {
    access_key: String,
    secret_key: String,
}

impl CredentialsJson {
    fn validate(&self) -> Result<(), HostError> {
        if self.access_key.is_empty()
            || self.secret_key.is_empty()
            || self.access_key.len() > 256
            || self.secret_key.len() > 256
            || self.access_key.bytes().any(|b| b.is_ascii_control())
            || self.secret_key.bytes().any(|b| b.is_ascii_control())
        {
            return Err(HostError::InvalidConfig);
        }
        Ok(())
    }
}

#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct PeerBindingJson {
    principal_id: String,
    fingerprint: String,
    role: String,
}

impl PeerBindingJson {
    pub(crate) fn build(&self) -> Result<PeerBinding, HostError> {
        let fingerprint = decode_hex_exact::<32>(&self.fingerprint)?;
        let role = parse_role(&self.role)?;
        PeerBinding::new(fingerprint, self.principal_id.clone(), role)
            .map_err(|_| HostError::InvalidConfig)
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PemFilesJson {
    cert_file: String,
    key_file: String,
    ca_file: String,
}

impl PemFilesJson {
    fn server(&self, expected_leaf: Option<[u8; 32]>) -> Result<ServerTlsMaterial, HostError> {
        let cert = read_tls_file(&self.cert_file, false)?;
        if let Some(expected) = expected_leaf
            && first_leaf_fingerprint(&cert)? != expected
        {
            return Err(HostError::TlsConfig);
        }
        let key = read_tls_file(&self.key_file, true)?;
        let ca = read_tls_file(&self.ca_file, false)?;
        ServerTlsMaterial::new(cert, key, ca).map_err(|_| HostError::TlsConfig)
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct NodeConfigFile {
    version: u32,
    kind: String,
    cluster_id: String,
    native_cluster_id: u64,
    node_id: u64,
    incarnation: u64,
    principal_id: String,
    enrollment_fingerprint: String,
    workspace_root: String,
    etcd_endpoints: Vec<EtcdEndpointJson>,
    capacity_roster: Vec<CapacityEntryJson>,
    s3_endpoint: String,
    s3_region: String,
    s3_bucket: String,
    #[serde(default)]
    s3_prefix: String,
    reader_credentials: CredentialsJson,
    writer_credentials: CredentialsJson,
    lifecycle_bind: String,
    lifecycle_server: PemFilesJson,
    peer_bindings: Vec<PeerBindingJson>,
    authority_endpoint: String,
    authority_pinned_leaf: String,
    authority_dns_name: String,
    authority_ca_file: String,
    authority_cert_file: String,
    authority_key_file: String,
}

/// Validated Search Node host configuration.
pub(crate) struct NodeConfig {
    pub(crate) cluster: ClusterId,
    pub(crate) native: u64,
    pub(crate) node: NodeId,
    pub(crate) incarnation: Incarnation,
    pub(crate) enrollment: EnrollmentEntry,
    pub(crate) workspace_root: PathBuf,
    pub(crate) endpoints: ControlEndpoints,
    pub(crate) capacity_roster: CapacityRoster,
    pub(crate) s3_endpoint: String,
    pub(crate) s3_region: String,
    pub(crate) s3_bucket: String,
    pub(crate) s3_prefix: String,
    pub(crate) reader_access: String,
    pub(crate) reader_secret: String,
    pub(crate) writer_access: String,
    pub(crate) writer_secret: String,
    pub(crate) lifecycle_bind: std::net::SocketAddr,
    pub(crate) lifecycle_tls: Option<ServerTlsMaterial>,
    pub(crate) peer_bindings: Vec<PeerBinding>,
    pub(crate) authority_endpoint: String,
    pub(crate) authority_pinned_leaf: [u8; 32],
    pub(crate) authority_dns_name: String,
    pub(crate) authority_ca: Vec<u8>,
    pub(crate) authority_cert: Vec<u8>,
    pub(crate) authority_key: Vec<u8>,
}

impl fmt::Debug for NodeConfig {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("NodeConfig")
            .field("cluster", &self.cluster)
            .field("node", &self.node)
            .field("incarnation", &self.incarnation)
            .finish_non_exhaustive()
    }
}

impl NodeConfig {
    /// Take the validated server TLS material for one-time server construction.
    pub(crate) fn take_lifecycle_tls(&mut self) -> Result<ServerTlsMaterial, HostError> {
        self.lifecycle_tls.take().ok_or(HostError::TlsConfig)
    }

    /// Decode and validate one Search Node host configuration.
    pub(crate) fn load(path: &str) -> Result<Self, HostError> {
        let raw = read_private_json(path)?;
        let file: NodeConfigFile =
            serde_json::from_str(&raw).map_err(|_| HostError::InvalidConfig)?;
        if file.version != HOST_CONFIG_VERSION || file.kind != "search_node" {
            return Err(HostError::InvalidConfig);
        }
        let cluster = ClusterId::from_bytes(decode_hex_exact::<16>(&file.cluster_id)?)
            .map_err(|_| HostError::InvalidConfig)?;
        let native = file.native_cluster_id;
        if native == 0 {
            return Err(HostError::InvalidConfig);
        }
        let node = NodeId::new(file.node_id).map_err(|_| HostError::InvalidConfig)?;
        let incarnation =
            Incarnation::new(file.incarnation).map_err(|_| HostError::InvalidConfig)?;
        let fingerprint = decode_hex_exact::<32>(&file.enrollment_fingerprint)?;
        let enrollment = EnrollmentEntry::new(
            file.principal_id.clone(),
            fingerprint,
            node,
            incarnation,
            ServiceRole::SearchNode,
        )
        .map_err(|_| HostError::InvalidConfig)?;
        let workspace_root = PathBuf::from(&file.workspace_root);
        if !valid_absolute_path(&workspace_root) {
            return Err(HostError::InvalidConfig);
        }
        let endpoints = build_endpoints(cluster, native, &file.etcd_endpoints, Some(fingerprint))?;
        let capacity_roster = build_capacity_roster(cluster, native, &file.capacity_roster)?;
        let own_entry = capacity_roster
            .entry(node)
            .ok_or(HostError::InvalidConfig)?;
        if own_entry.workspace_root() != file.workspace_root {
            return Err(HostError::InvalidConfig);
        }
        file.reader_credentials.validate()?;
        file.writer_credentials.validate()?;
        if file.reader_credentials.access_key == file.writer_credentials.access_key {
            return Err(HostError::InvalidConfig);
        }
        if file.s3_endpoint.trim().is_empty()
            || file.s3_region.trim().is_empty()
            || file.s3_bucket.trim().is_empty()
        {
            return Err(HostError::InvalidConfig);
        }
        if file.lifecycle_bind.len() > 256 {
            return Err(HostError::InvalidConfig);
        }
        let lifecycle_bind = std::net::SocketAddr::from_str(&file.lifecycle_bind)
            .map_err(|_| HostError::InvalidConfig)?;
        let lifecycle_tls = file.lifecycle_server.server(Some(fingerprint))?;
        let mut peer_bindings = Vec::with_capacity(file.peer_bindings.len());
        for binding in &file.peer_bindings {
            peer_bindings.push(binding.build()?);
        }
        if peer_bindings.is_empty()
            || !peer_bindings
                .iter()
                .any(|binding| binding.role() == ServiceRole::Coordinator)
        {
            return Err(HostError::InvalidConfig);
        }
        let authority_pinned_leaf = decode_hex_exact::<32>(&file.authority_pinned_leaf)?;
        if authority_pinned_leaf == [0u8; 32]
            || file.authority_endpoint.len() > 1024
            || !file.authority_endpoint.starts_with("https://")
        {
            return Err(HostError::InvalidConfig);
        }
        let authority_ca = read_tls_file(&file.authority_ca_file, false)?;
        let authority_cert = read_tls_file(&file.authority_cert_file, false)?;
        if first_leaf_fingerprint(&authority_cert)? != fingerprint {
            return Err(HostError::TlsConfig);
        }
        let authority_key = read_tls_file(&file.authority_key_file, true)?;
        // Validate the client TLS material and endpoint configuration before
        // any listener or registration.
        let material = ClientTlsMaterial::new(
            authority_cert.clone(),
            authority_key.clone(),
            authority_ca.clone(),
            file.authority_dns_name.clone(),
        )
        .map_err(|_| HostError::TlsConfig)?;
        let _ = crate::rpc::authority::AuthorityClientConfig::new(
            file.authority_endpoint.clone(),
            material,
            authority_pinned_leaf,
        )
        .map_err(|_| HostError::TlsConfig)?;
        Ok(Self {
            cluster,
            native,
            node,
            incarnation,
            enrollment,
            workspace_root,
            endpoints,
            capacity_roster,
            s3_endpoint: file.s3_endpoint,
            s3_region: file.s3_region,
            s3_bucket: file.s3_bucket,
            s3_prefix: file.s3_prefix,
            reader_access: file.reader_credentials.access_key,
            reader_secret: file.reader_credentials.secret_key,
            writer_access: file.writer_credentials.access_key,
            writer_secret: file.writer_credentials.secret_key,
            lifecycle_bind,
            lifecycle_tls: Some(lifecycle_tls),
            peer_bindings,
            authority_endpoint: file.authority_endpoint,
            authority_pinned_leaf,
            authority_dns_name: file.authority_dns_name,
            authority_ca,
            authority_cert,
            authority_key,
        })
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct EnrollmentEntryJson {
    principal_id: String,
    fingerprint: String,
    node_id: u64,
    incarnation: u64,
    role: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct LifecycleEndpointJson {
    node_id: u64,
    incarnation: u64,
    endpoint: String,
    pinned_leaf: String,
    dns_name: String,
    ca_file: String,
    cert_file: String,
    key_file: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AuthorityScopeJson {
    index_id: u64,
    shard: u32,
    shard_count: u32,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub(crate) enum InstructionJson {
    BootstrapEnrollment,
    EnrolNode {
        node_id: u64,
        incarnation: u64,
    },
    RevokeNode {
        node_id: u64,
        incarnation: u64,
    },
    AllocateGrant {
        index_id: u64,
        shard: u32,
    },
    InstallOwner {
        index_id: u64,
        shard: u32,
    },
    ActivateIndex {
        index_id: u64,
        provisioning_operation: String,
        activation_operation: String,
    },
}

/// One validated trusted local Coordinator instruction.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum LocalInstruction {
    BootstrapEnrollment,
    EnrolNode(NodeId, Incarnation),
    RevokeNode(NodeId, Incarnation),
    AllocateGrant(LogicalShardId),
    InstallOwner(LogicalShardId),
    ActivateIndex {
        index: IndexId,
        provisioning_operation: ProvisioningOperationId,
        activation_operation: OperationId,
    },
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct CoordinatorConfigFile {
    version: u32,
    kind: String,
    cluster_id: String,
    native_cluster_id: u64,
    coordinator_id: u64,
    etcd_endpoints: Vec<EtcdEndpointJson>,
    enrollment_roster: Vec<EnrollmentEntryJson>,
    capacity_roster: Vec<CapacityEntryJson>,
    s3_endpoint: String,
    s3_region: String,
    s3_bucket: String,
    #[serde(default)]
    s3_prefix: String,
    authority_credentials: CredentialsJson,
    authority_bind: String,
    authority_server: PemFilesJson,
    lifecycle_endpoints: Vec<LifecycleEndpointJson>,
    verification_workspace: String,
    authority_scope: AuthorityScopeJson,
    local_instructions: Vec<InstructionJson>,
}

/// Validated Coordinator/Authority host configuration.
pub(crate) struct CoordinatorConfig {
    pub(crate) cluster: ClusterId,
    pub(crate) native: u64,
    pub(crate) coordinator_id: crate::control::CoordinatorId,
    pub(crate) endpoints: ControlEndpoints,
    pub(crate) enrollment_roster: EnrollmentRoster,
    pub(crate) capacity_roster: CapacityRoster,
    pub(crate) s3_endpoint: String,
    pub(crate) s3_region: String,
    pub(crate) s3_bucket: String,
    pub(crate) s3_prefix: String,
    pub(crate) authority_access: String,
    pub(crate) authority_secret: String,
    pub(crate) authority_bind: std::net::SocketAddr,
    pub(crate) authority_tls: Option<ServerTlsMaterial>,
    pub(crate) lifecycle_endpoints: Vec<(NodeId, Incarnation, String, [u8; 32], ClientTlsMaterial)>,
    pub(crate) verification_workspace: PathBuf,
    pub(crate) scope_shard: LogicalShardId,
    pub(crate) instructions: Vec<LocalInstruction>,
}

impl fmt::Debug for CoordinatorConfig {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("CoordinatorConfig")
            .field("cluster", &self.cluster)
            .field("coordinator_id", &self.coordinator_id)
            .finish_non_exhaustive()
    }
}

impl CoordinatorConfig {
    /// Take the validated Authority server TLS material.
    pub(crate) fn take_authority_tls(&mut self) -> Result<ServerTlsMaterial, HostError> {
        self.authority_tls.take().ok_or(HostError::TlsConfig)
    }

    /// Decode and validate one Coordinator/Authority configuration.
    pub(crate) fn load(path: &str) -> Result<Self, HostError> {
        let raw = read_private_json(path)?;
        let file: CoordinatorConfigFile =
            serde_json::from_str(&raw).map_err(|_| HostError::InvalidConfig)?;
        if file.version != HOST_CONFIG_VERSION || file.kind != "coordinator" {
            return Err(HostError::InvalidConfig);
        }
        let cluster = ClusterId::from_bytes(decode_hex_exact::<16>(&file.cluster_id)?)
            .map_err(|_| HostError::InvalidConfig)?;
        let native = file.native_cluster_id;
        if native == 0 {
            return Err(HostError::InvalidConfig);
        }
        let coordinator_id = crate::control::CoordinatorId::new(file.coordinator_id)
            .map_err(|_| HostError::InvalidConfig)?;
        let endpoints = build_endpoints(cluster, native, &file.etcd_endpoints, None)?;
        let mut entries = Vec::with_capacity(file.enrollment_roster.len());
        for entry in &file.enrollment_roster {
            let role = parse_role(&entry.role)?;
            if role != ServiceRole::SearchNode {
                return Err(HostError::InvalidConfig);
            }
            let node = NodeId::new(entry.node_id).map_err(|_| HostError::InvalidConfig)?;
            let incarnation =
                Incarnation::new(entry.incarnation).map_err(|_| HostError::InvalidConfig)?;
            let fingerprint = decode_hex_exact::<32>(&entry.fingerprint)?;
            entries.push(
                EnrollmentEntry::new(
                    entry.principal_id.clone(),
                    fingerprint,
                    node,
                    incarnation,
                    role,
                )
                .map_err(|_| HostError::InvalidConfig)?,
            );
        }
        let enrollment_roster = EnrollmentRoster::new(cluster, native, entries)
            .map_err(|_| HostError::InvalidConfig)?;
        let capacity_roster = build_capacity_roster(cluster, native, &file.capacity_roster)?;
        for entry in enrollment_roster.entries() {
            let capacity_entry = capacity_roster
                .entry(entry.node())
                .ok_or(HostError::InvalidConfig)?;
            if capacity_entry.profile().node_id() != entry.node() {
                return Err(HostError::InvalidConfig);
            }
        }
        file.authority_credentials.validate()?;
        if file.s3_endpoint.trim().is_empty()
            || file.s3_region.trim().is_empty()
            || file.s3_bucket.trim().is_empty()
        {
            return Err(HostError::InvalidConfig);
        }
        let authority_bind = std::net::SocketAddr::from_str(&file.authority_bind)
            .map_err(|_| HostError::InvalidConfig)?;
        let authority_tls = file.authority_server.server(None)?;
        let verification_workspace = PathBuf::from(&file.verification_workspace);
        validate_private_directory(&verification_workspace)?;
        let shard_count = file.authority_scope.shard_count;
        let topology = RoutingTopology::new(shard_count).map_err(|_| HostError::InvalidConfig)?;
        let index_id =
            IndexId::new(file.authority_scope.index_id).map_err(|_| HostError::InvalidConfig)?;
        let scope_shard = topology
            .shard(cluster, index_id, file.authority_scope.shard)
            .map_err(|_| HostError::InvalidConfig)?;
        let mut lifecycle_endpoints = Vec::with_capacity(file.lifecycle_endpoints.len());
        for endpoint in &file.lifecycle_endpoints {
            let node = NodeId::new(endpoint.node_id).map_err(|_| HostError::InvalidConfig)?;
            let incarnation =
                Incarnation::new(endpoint.incarnation).map_err(|_| HostError::InvalidConfig)?;
            let roster_entry = enrollment_roster
                .find_node(node, incarnation)
                .ok_or(HostError::InvalidConfig)?;
            let pinned_leaf = decode_hex_exact::<32>(&endpoint.pinned_leaf)?;
            if pinned_leaf != *roster_entry.fingerprint()
                || pinned_leaf == [0u8; 32]
                || !endpoint.endpoint.starts_with("https://")
                || endpoint.endpoint.len() > 1024
            {
                return Err(HostError::InvalidConfig);
            }
            let ca = read_tls_file(&endpoint.ca_file, false)?;
            let cert = read_tls_file(&endpoint.cert_file, false)?;
            let key = read_tls_file(&endpoint.key_file, true)?;
            let material = ClientTlsMaterial::new(cert, key, ca, endpoint.dns_name.clone())
                .map_err(|_| HostError::TlsConfig)?;
            lifecycle_endpoints.push((
                node,
                incarnation,
                endpoint.endpoint.clone(),
                pinned_leaf,
                material,
            ));
        }
        let mut instructions = Vec::with_capacity(file.local_instructions.len());
        for instruction in &file.local_instructions {
            let parsed = match instruction {
                InstructionJson::BootstrapEnrollment => LocalInstruction::BootstrapEnrollment,
                InstructionJson::EnrolNode {
                    node_id,
                    incarnation,
                } => {
                    let node = NodeId::new(*node_id).map_err(|_| HostError::InvalidConfig)?;
                    let incarnation =
                        Incarnation::new(*incarnation).map_err(|_| HostError::InvalidConfig)?;
                    if enrollment_roster.find_node(node, incarnation).is_none() {
                        return Err(HostError::InvalidConfig);
                    }
                    LocalInstruction::EnrolNode(node, incarnation)
                }
                InstructionJson::RevokeNode {
                    node_id,
                    incarnation,
                } => {
                    let node = NodeId::new(*node_id).map_err(|_| HostError::InvalidConfig)?;
                    let incarnation =
                        Incarnation::new(*incarnation).map_err(|_| HostError::InvalidConfig)?;
                    if enrollment_roster.find_node(node, incarnation).is_none() {
                        return Err(HostError::InvalidConfig);
                    }
                    LocalInstruction::RevokeNode(node, incarnation)
                }
                InstructionJson::AllocateGrant { index_id, shard } => {
                    if *index_id != scope_shard.index().get() || *shard != scope_shard.shard() {
                        return Err(HostError::InvalidConfig);
                    }
                    LocalInstruction::AllocateGrant(scope_shard)
                }
                InstructionJson::InstallOwner { index_id, shard } => {
                    if *index_id != scope_shard.index().get() || *shard != scope_shard.shard() {
                        return Err(HostError::InvalidConfig);
                    }
                    LocalInstruction::InstallOwner(scope_shard)
                }
                InstructionJson::ActivateIndex {
                    index_id,
                    provisioning_operation,
                    activation_operation,
                } => {
                    if *index_id != scope_shard.index().get() || lifecycle_endpoints.is_empty() {
                        return Err(HostError::InvalidConfig);
                    }
                    let provisioning_operation =
                        ProvisioningOperationId::parse(provisioning_operation)
                            .map_err(|_| HostError::InvalidConfig)?;
                    let activation_operation = OperationId::parse(activation_operation)
                        .map_err(|_| HostError::InvalidConfig)?;
                    LocalInstruction::ActivateIndex {
                        index: scope_shard.index(),
                        provisioning_operation,
                        activation_operation,
                    }
                }
            };
            instructions.push(parsed);
        }
        Ok(Self {
            cluster,
            native,
            coordinator_id,
            endpoints,
            enrollment_roster,
            capacity_roster,
            s3_endpoint: file.s3_endpoint,
            s3_region: file.s3_region,
            s3_bucket: file.s3_bucket,
            s3_prefix: file.s3_prefix,
            authority_access: file.authority_credentials.access_key,
            authority_secret: file.authority_credentials.secret_key,
            authority_bind,
            authority_tls: Some(authority_tls),
            lifecycle_endpoints,
            verification_workspace,
            scope_shard,
            instructions,
        })
    }
}

/// Validate one existing private directory (used for the locked node root and
/// the Coordinator verification workspace).
pub(crate) fn validate_private_directory(path: &Path) -> Result<(), HostError> {
    if !valid_absolute_path(path) {
        return Err(HostError::InvalidConfig);
    }
    let metadata = std::fs::symlink_metadata(path).map_err(|_| HostError::UnsafeFile)?;
    if metadata.file_type().is_symlink() || !metadata.file_type().is_dir() {
        return Err(HostError::UnsafeFile);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};
        if metadata.uid() != rustix::process::geteuid().as_raw()
            || metadata.permissions().mode() & 0o077 != 0
        {
            return Err(HostError::UnsafeFile);
        }
    }
    Ok(())
}
