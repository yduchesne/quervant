//! Owned, isolated three-member etcd v3.6.17 fixture for D03 (R01–R06).
//!
//! Every case owns a genuine three-member cluster with real peer mTLS and real
//! client RBAC. Each member child is signalled, waited/reaped and its bounded
//! drain joined before a test can succeed. A separate raw client is the
//! independent MVCC oracle and is never used by product operations.

use std::collections::BTreeMap;
use std::io;
use std::path::PathBuf;
use std::process::Stdio;
use std::time::Duration;

use etcd_client::{Client, Compare, ConnectOptions, GetOptions, Txn, TxnOp};
use sha2::{Digest, Sha256};
use tempfile::TempDir;
use tokio::process::{Child, Command};
use tokio::task::JoinHandle;
use tonic::transport::{Certificate, ClientTlsConfig, Endpoint, Identity};

use quervant_distributed::catalog::{ClusterId, EtcdCatalogConfig};
use quervant_distributed::control::ControlEndpoints;
use quervant_distributed::rpc::ClientTlsMaterial;

use super::pki::{ControlPki, Leaf};

pub const ETCD_VERSION: &str = "3.6.17";
const STARTUP_BUDGET: Duration = Duration::from_secs(30);
const SUBPROCESS_BUDGET: Duration = Duration::from_secs(8);
const RAW_BUDGET: Duration = Duration::from_secs(8);
const SHUTDOWN_BUDGET: Duration = Duration::from_secs(8);
const MAX_CAPTURED_BYTES: usize = 128 * 1024;
pub const META_KEY: &[u8] = b"/quervant/v1/catalog/meta";

pub fn cluster_id() -> ClusterId {
    ClusterId::from_bytes([0x21; 16]).expect("nonzero cluster id")
}

fn approved_binary(var: &str) -> PathBuf {
    let raw = std::env::var(var).unwrap_or_else(|_| panic!("{var} must be set"));
    let path = PathBuf::from(&raw);
    assert!(path.is_absolute(), "{var} must be absolute");
    let meta = std::fs::symlink_metadata(&path)
        .unwrap_or_else(|_| panic!("{var} must exist: {}", path.display()));
    assert!(meta.file_type().is_file(), "{var} must be a regular file");
    assert!(
        !meta.file_type().is_symlink(),
        "{var} must not be a symlink"
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert!(
            meta.permissions().mode() & 0o111 != 0,
            "{var} must be executable"
        );
    }
    path
}

fn etcd_bin() -> PathBuf {
    approved_binary("QUERVANT_D02_ETCD_BIN")
}

fn etcdctl_bin() -> PathBuf {
    approved_binary("QUERVANT_D02_ETCDCTL_BIN")
}

pub fn require_real() {
    assert_eq!(
        std::env::var("QUERVANT_D03_REAL_ETCD").as_deref(),
        Ok("1"),
        "real D03 suite must be selected explicitly (QUERVANT_D03_REAL_ETCD=1)"
    );
}

fn strip_inherited_env(command: &mut Command) {
    let keys: Vec<std::ffi::OsString> = std::env::vars_os()
        .map(|(key, _)| key)
        .filter(|key| {
            let text = key.to_string_lossy();
            text.starts_with("ETCD_") || text.starts_with("ETCDCTL_")
        })
        .collect();
    for key in keys {
        command.env_remove(key);
    }
}

// ---------------------------------------------------------------------------
// Independent raw oracle.
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RawRecord {
    pub key: Vec<u8>,
    pub value: Vec<u8>,
    pub create_revision: i64,
    pub mod_revision: i64,
    pub version: i64,
    pub lease: i64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RawSnapshot {
    pub revision: i64,
    pub native_id: u64,
    pub records: BTreeMap<Vec<u8>, RawRecord>,
}

fn build_endpoint(
    ca: &std::path::Path,
    identity: Option<(&std::path::Path, &std::path::Path)>,
    dns: &str,
    port: u16,
) -> Result<Endpoint, String> {
    let ca_pem = std::fs::read(ca).map_err(|_| "read ca".to_owned())?;
    let mut tls = ClientTlsConfig::new()
        .ca_certificate(Certificate::from_pem(ca_pem))
        .domain_name(dns);
    if let Some((cert, key)) = identity {
        let cert_pem = std::fs::read(cert).map_err(|_| "read cert".to_owned())?;
        let key_pem = std::fs::read(key).map_err(|_| "read key".to_owned())?;
        tls = tls.identity(Identity::from_pem(cert_pem, key_pem));
    }
    Ok(Endpoint::from_shared(format!("https://127.0.0.1:{port}"))
        .map_err(|_| "endpoint".to_owned())?
        .tls_config(tls)
        .map_err(|_| "tls config".to_owned())?
        .connect_timeout(Duration::from_secs(3))
        .timeout(Duration::from_secs(5)))
}

fn checked_header(
    header: Option<&etcd_client::ResponseHeader>,
    expected_native: Option<u64>,
    expected_member: Option<u64>,
) -> Result<(u64, u64, i64), tonic::Code> {
    let header = header.ok_or(tonic::Code::DataLoss)?;
    let native = header.cluster_id();
    let member = header.member_id();
    let revision = header.revision();
    if native == 0 || member == 0 || revision <= 0 {
        return Err(tonic::Code::DataLoss);
    }
    if let Some(expected) = expected_native
        && native != expected
    {
        return Err(tonic::Code::DataLoss);
    }
    if let Some(expected) = expected_member
        && member != expected
    {
        return Err(tonic::Code::DataLoss);
    }
    Ok((native, member, revision))
}

fn map_error(error: etcd_client::Error) -> tonic::Code {
    match error {
        etcd_client::Error::GRpcStatus(status) => status.code(),
        _ => tonic::Code::Unavailable,
    }
}

/// Strict absolute-deadline await for one fixture probe attempt.
async fn before_deadline<F, T>(deadline: tokio::time::Instant, future: F) -> Result<T, tonic::Code>
where
    F: std::future::Future<Output = T>,
{
    if tokio::time::Instant::now() >= deadline {
        return Err(tonic::Code::DeadlineExceeded);
    }
    match tokio::time::timeout_at(deadline, future).await {
        Err(_) => Err(tonic::Code::DeadlineExceeded),
        Ok(value) => {
            if tokio::time::Instant::now() >= deadline {
                Err(tonic::Code::DeadlineExceeded)
            } else {
                Ok(value)
            }
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProbeError {
    Transient,
    Fatal,
}

fn transient_connect(label: &str) -> bool {
    matches!(label, "connect" | "connect timeout" | "from_channel")
}

fn structural_connect(label: &str) -> bool {
    matches!(
        label,
        "read ca"
            | "read cert"
            | "read key"
            | "endpoint"
            | "tls config"
            | "auth denied"
            | "invalid response"
    )
}

pub struct RawClient {
    client: Client,
    expected_native: Option<u64>,
    expected_member: Option<u64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TlsProbeStage {
    Connect,
    Range,
}

pub enum TlsFirstReadError {
    Config(String),
    Connect(tonic::transport::Error),
    FromChannel(etcd_client::Error),
    Range(etcd_client::Error),
    BadResponse(tonic::Code),
    Budget { stage: TlsProbeStage, outer: bool },
}

async fn tls_probe_budget<F, T>(
    deadline: tokio::time::Instant,
    stage: TlsProbeStage,
    future: F,
) -> Result<T, TlsFirstReadError>
where
    F: std::future::Future<Output = T>,
{
    let now = tokio::time::Instant::now();
    if now >= deadline {
        return Err(TlsFirstReadError::Budget { stage, outer: true });
    }
    let end = deadline.min(now + RAW_BUDGET);
    let result = tokio::time::timeout_at(end, future).await;
    let now = tokio::time::Instant::now();
    if now >= end || result.is_err() {
        return Err(TlsFirstReadError::Budget {
            stage,
            outer: end == deadline || now >= deadline,
        });
    }
    match result {
        Ok(value) => Ok(value),
        Err(_) => unreachable!("timeout classified above"),
    }
}

impl RawClient {
    pub async fn connect(
        ca: &std::path::Path,
        identity: Option<(&std::path::Path, &std::path::Path)>,
        dns: &str,
        port: u16,
    ) -> Result<Self, String> {
        let endpoint = build_endpoint(ca, identity, dns, port)?;
        let work = async {
            let channel = endpoint.connect().await.map_err(|_| "connect".to_owned())?;
            Client::from_channel(
                etcd_client::Channel::Tonic(channel),
                Some(
                    ConnectOptions::new()
                        .with_require_leader(true)
                        .with_auto_token_refresh(false),
                ),
            )
            .await
            .map_err(|error| match error {
                etcd_client::Error::GRpcStatus(status) => match status.code() {
                    tonic::Code::PermissionDenied | tonic::Code::Unauthenticated => {
                        "auth denied".to_owned()
                    }
                    tonic::Code::DataLoss | tonic::Code::InvalidArgument => {
                        "invalid response".to_owned()
                    }
                    tonic::Code::Unavailable
                    | tonic::Code::DeadlineExceeded
                    | tonic::Code::Cancelled
                    | tonic::Code::Unknown => "from_channel".to_owned(),
                    _ => "invalid response".to_owned(),
                },
                etcd_client::Error::TransportError(_) | etcd_client::Error::IoError(_) => {
                    "from_channel".to_owned()
                }
                _ => "invalid response".to_owned(),
            })
        };
        let client = tokio::time::timeout(RAW_BUDGET, work)
            .await
            .map_err(|_| "connect timeout".to_owned())??;
        Ok(Self {
            client,
            expected_native: None,
            expected_member: None,
        })
    }

    pub fn bind_member(&mut self, member: u64) {
        assert!(member != 0);
        match self.expected_member {
            None => self.expected_member = Some(member),
            Some(existing) => assert_eq!(existing, member),
        }
    }

    pub fn bind_native(&mut self, native: u64) {
        assert!(native != 0);
        match self.expected_native {
            None => self.expected_native = Some(native),
            Some(existing) => assert_eq!(existing, native),
        }
    }

    pub async fn status_full(&mut self) -> Result<(u64, String, i64, u64, u64), ProbeError> {
        let expected = self.expected_native;
        let work = async {
            let response = match self.client.status().await {
                Ok(response) => response,
                Err(status) => {
                    return Err(match map_error(status) {
                        tonic::Code::Unavailable
                        | tonic::Code::DeadlineExceeded
                        | tonic::Code::Cancelled
                        | tonic::Code::Unknown => ProbeError::Transient,
                        _ => ProbeError::Fatal,
                    });
                }
            };
            let (native, member, revision) =
                checked_header(response.header(), expected, self.expected_member)
                    .unwrap_or_else(|_| panic!("status identity is fatal"));
            Ok::<(u64, String, i64, u64, u64), ProbeError>((
                native,
                response.version().to_owned(),
                revision,
                member,
                response.leader(),
            ))
        };
        tokio::time::timeout(RAW_BUDGET, work)
            .await
            .map_err(|_| ProbeError::Transient)?
    }

    pub async fn exact_with_header(
        &mut self,
        key: &[u8],
    ) -> Result<(u64, u64, i64, Option<RawRecord>), tonic::Code> {
        let expected = self.expected_native;
        let expected_member = self.expected_member;
        let options = GetOptions::new().with_limit(1);
        let work = async {
            let response = self
                .client
                .kv_client()
                .get(key.to_vec(), Some(options))
                .await
                .map_err(map_error)?;
            let (native, member, revision) =
                checked_header(response.header(), expected, expected_member)?;
            let kvs = response.kvs();
            if kvs.len() > 1 || response.more() {
                return Err(tonic::Code::DataLoss);
            }
            match kvs.first() {
                None => Ok((native, member, revision, None)),
                Some(pair) => {
                    if pair.key() != key {
                        return Err(tonic::Code::DataLoss);
                    }
                    Ok((native, member, revision, Some(to_raw(pair, revision)?)))
                }
            }
        };
        tokio::time::timeout(RAW_BUDGET, work)
            .await
            .map_err(|_| tonic::Code::DeadlineExceeded)?
    }

    pub async fn tls_first_read(
        ca: &std::path::Path,
        identity: Option<(&std::path::Path, &std::path::Path)>,
        dns: &str,
        port: u16,
        deadline: tokio::time::Instant,
        expected_native: u64,
        expected_member: u64,
    ) -> Result<(u64, u64, i64, Option<RawRecord>), TlsFirstReadError> {
        if tokio::time::Instant::now() >= deadline {
            return Err(TlsFirstReadError::Budget {
                stage: TlsProbeStage::Connect,
                outer: true,
            });
        }
        let endpoint =
            build_endpoint(ca, identity, dns, port).map_err(TlsFirstReadError::Config)?;
        let client = tls_probe_budget(deadline, TlsProbeStage::Connect, async {
            let channel = endpoint
                .connect()
                .await
                .map_err(TlsFirstReadError::Connect)?;
            Client::from_channel(
                etcd_client::Channel::Tonic(channel),
                Some(
                    ConnectOptions::new()
                        .with_require_leader(true)
                        .with_auto_token_refresh(false),
                ),
            )
            .await
            .map_err(TlsFirstReadError::FromChannel)
        })
        .await??;
        let response = tls_probe_budget(deadline, TlsProbeStage::Range, async {
            client
                .kv_client()
                .get(META_KEY.to_vec(), Some(GetOptions::new().with_limit(1)))
                .await
        })
        .await?
        .map_err(TlsFirstReadError::Range)?;
        let (native, member, revision) = checked_header(
            response.header(),
            Some(expected_native),
            Some(expected_member),
        )
        .map_err(TlsFirstReadError::BadResponse)?;
        let kvs = response.kvs();
        if kvs.len() > 1 || response.more() {
            return Err(TlsFirstReadError::BadResponse(tonic::Code::DataLoss));
        }
        let record = match kvs.first() {
            None => None,
            Some(pair) => {
                if pair.key() != META_KEY {
                    return Err(TlsFirstReadError::BadResponse(tonic::Code::DataLoss));
                }
                Some(to_raw(pair, revision).map_err(TlsFirstReadError::BadResponse)?)
            }
        };
        if tokio::time::Instant::now() >= deadline {
            return Err(TlsFirstReadError::Budget {
                stage: TlsProbeStage::Range,
                outer: true,
            });
        }
        Ok((native, member, revision, record))
    }

    pub async fn try_exact(&mut self, key: &[u8]) -> Result<Option<RawRecord>, tonic::Code> {
        Ok(self.exact_with_header(key).await?.3)
    }

    pub async fn exact(&mut self, key: &[u8]) -> Option<RawRecord> {
        self.try_exact(key).await.expect("raw exact")
    }

    pub async fn try_snapshot(&mut self, prefix: &[u8]) -> Result<RawSnapshot, tonic::Code> {
        let expected = self.expected_native;
        let expected_member = self.expected_member;
        let options = GetOptions::new().with_prefix().with_limit(256);
        let work = async {
            let response = self
                .client
                .kv_client()
                .get(prefix.to_vec(), Some(options))
                .await
                .map_err(map_error)?;
            let (native, _, revision) =
                checked_header(response.header(), expected, expected_member)?;
            if response.more() || response.kvs().len() > 256 {
                return Err(tonic::Code::DataLoss);
            }
            let mut records = BTreeMap::new();
            let mut previous: Option<Vec<u8>> = None;
            for pair in response.kvs() {
                let record = to_raw(pair, revision)?;
                if !record.key.starts_with(prefix) {
                    return Err(tonic::Code::DataLoss);
                }
                if let Some(prev) = previous.as_deref()
                    && record.key.as_slice() <= prev
                {
                    return Err(tonic::Code::DataLoss);
                }
                previous = Some(record.key.clone());
                if records.insert(record.key.clone(), record).is_some() {
                    return Err(tonic::Code::DataLoss);
                }
            }
            Ok(RawSnapshot {
                revision,
                native_id: native,
                records,
            })
        };
        tokio::time::timeout(RAW_BUDGET, work)
            .await
            .map_err(|_| tonic::Code::DeadlineExceeded)?
    }

    pub async fn snapshot(&mut self, prefix: &[u8]) -> RawSnapshot {
        self.try_snapshot(prefix).await.expect("raw snapshot")
    }

    pub async fn try_put(&mut self, key: &[u8], value: &[u8]) -> Result<(), tonic::Code> {
        let expected = self.expected_native;
        let expected_member = self.expected_member;
        let work = async {
            let response = self
                .client
                .kv_client()
                .put(key.to_vec(), value.to_vec(), None)
                .await
                .map_err(map_error)?;
            checked_header(response.header(), expected, expected_member)?;
            Ok(())
        };
        tokio::time::timeout(RAW_BUDGET, work)
            .await
            .map_err(|_| tonic::Code::DeadlineExceeded)?
    }

    pub async fn try_delete(&mut self, key: &[u8]) -> Result<(), tonic::Code> {
        let expected = self.expected_native;
        let expected_member = self.expected_member;
        let work = async {
            let response = self
                .client
                .kv_client()
                .delete(key.to_vec(), None)
                .await
                .map_err(map_error)?;
            checked_header(response.header(), expected, expected_member)?;
            if response.deleted() != 1 {
                return Err(tonic::Code::DataLoss);
            }
            Ok(())
        };
        tokio::time::timeout(RAW_BUDGET, work)
            .await
            .map_err(|_| tonic::Code::DeadlineExceeded)?
    }

    /// Grant an empty lease (no key attachment) for permission probes.
    pub async fn try_grant_empty_lease(&mut self) -> Result<(i64, i64), tonic::Code> {
        let expected_native = self.expected_native;
        let expected_member = self.expected_member;
        let work = async {
            let response = self
                .client
                .lease_client()
                .grant(15, None)
                .await
                .map_err(map_error)?;
            if !response.error().is_empty() {
                return Err(tonic::Code::Unknown);
            }
            checked_header(response.header(), expected_native, expected_member)?;
            if response.id() <= 0 || !(15..=30).contains(&response.ttl()) {
                return Err(tonic::Code::DataLoss);
            }
            Ok((response.id(), response.ttl()))
        };
        tokio::time::timeout(RAW_BUDGET, work)
            .await
            .map_err(|_| tonic::Code::DeadlineExceeded)?
    }

    /// Renew an attached lease through the actual upstream keep-alive path.
    pub async fn try_renew_lease(&mut self, id: i64) -> Result<(), tonic::Code> {
        let expected_native = self.expected_native;
        let expected_member = self.expected_member;
        let work = async {
            let (mut keeper, mut stream) = self
                .client
                .lease_client()
                .keep_alive(id)
                .await
                .map_err(map_error)?;
            if keeper.id() != id {
                return Err(tonic::Code::DataLoss);
            }
            keeper.keep_alive().await.map_err(map_error)?;
            let response = stream
                .message()
                .await
                .map_err(map_error)?
                .ok_or(tonic::Code::DataLoss)?;
            drop(keeper);
            drop(stream);
            checked_header(response.header(), expected_native, expected_member)?;
            if response.id() != id || response.ttl() <= 0 {
                return Err(tonic::Code::DataLoss);
            }
            Ok(())
        };
        tokio::time::timeout(RAW_BUDGET, work)
            .await
            .map_err(|_| tonic::Code::DeadlineExceeded)?
    }

    /// Submit an exact raw transaction; returns `(succeeded, revision)`.
    pub async fn try_txn(&mut self, txn: Txn) -> Result<(bool, i64), tonic::Code> {
        let expected = self.expected_native;
        let expected_member = self.expected_member;
        let work = async {
            let response = self.client.kv_client().txn(txn).await.map_err(map_error)?;
            let (_, _, revision) = checked_header(response.header(), expected, expected_member)?;
            Ok((response.succeeded(), revision))
        };
        tokio::time::timeout(RAW_BUDGET, work)
            .await
            .map_err(|_| tonic::Code::DeadlineExceeded)?
    }

    /// Revoke one exact lease through the real etcd lease API. This is used
    /// only by failover fixtures to remove the keys the lease owns.
    #[allow(dead_code)]
    pub async fn try_revoke_lease(&mut self, id: i64) -> Result<(), tonic::Code> {
        let expected_native = self.expected_native;
        let expected_member = self.expected_member;
        let work = async {
            let response = self
                .client
                .lease_client()
                .revoke(id)
                .await
                .map_err(map_error)?;
            checked_header(response.header(), expected_native, expected_member)?;
            Ok(())
        };
        tokio::time::timeout(RAW_BUDGET, work)
            .await
            .map_err(|_| tonic::Code::DeadlineExceeded)?
    }

    /// Exact lease TTL observation (authority remains the leased key + txn).
    pub async fn lease_time_to_live(&mut self, id: i64) -> Result<i64, tonic::Code> {
        let work = async {
            let response = self
                .client
                .lease_client()
                .time_to_live(id, None)
                .await
                .map_err(map_error)?;
            checked_header(
                response.header(),
                self.expected_native,
                self.expected_member,
            )?;
            if response.id() != id {
                return Err(tonic::Code::DataLoss);
            }
            Ok(response.ttl())
        };
        tokio::time::timeout(RAW_BUDGET, work)
            .await
            .map_err(|_| tonic::Code::DeadlineExceeded)?
    }
}

fn to_raw(pair: &etcd_client::KeyValue, header_revision: i64) -> Result<RawRecord, tonic::Code> {
    let record = RawRecord {
        key: pair.key().to_vec(),
        value: pair.value().to_vec(),
        create_revision: pair.create_revision(),
        mod_revision: pair.mod_revision(),
        version: pair.version(),
        lease: pair.lease(),
    };
    if record.key.is_empty()
        || record.create_revision <= 0
        || record.create_revision > record.mod_revision
        || record.mod_revision > header_revision
        || record.version <= 0
        || record.lease < 0
    {
        return Err(tonic::Code::DataLoss);
    }
    Ok(record)
}

/// Independently mutate a valid QCTL state body: bump seq and change profile 1's
/// mode, then recompute the outer checksum. Never uses product codecs.
pub fn qctl_state_with_mode(value: &[u8], mode: u8) -> Vec<u8> {
    assert!(value.len() > 44);
    assert_eq!(&value[..4], b"QCTL");
    assert_eq!(u16::from_be_bytes([value[4], value[5]]), 1);
    assert_eq!(value[6], 2);
    let body_len = u32::from_be_bytes([value[8], value[9], value[10], value[11]]) as usize;
    assert_eq!(body_len, value.len() - 44);
    let mut hasher = Sha256::new();
    hasher.update(b"quervant-control-record-v1\0");
    hasher.update(&value[..value.len() - 32]);
    assert_eq!(hasher.finalize().as_slice(), &value[value.len() - 32..]);
    let mut body = value[12..value.len() - 32].to_vec();
    let sequence = u64::from_be_bytes(body[24..32].try_into().unwrap());
    body[24..32].copy_from_slice(&(sequence + 1).to_be_bytes());
    assert_eq!(body[40], 1, "fixture expects exactly one profile");
    body[54] = mode;
    let mut frame = value[..12].to_vec();
    frame[8..12].copy_from_slice(&(body.len() as u32).to_be_bytes());
    frame.extend_from_slice(&body);
    let mut hasher = Sha256::new();
    hasher.update(b"quervant-control-record-v1\0");
    hasher.update(&frame);
    frame.extend_from_slice(&hasher.finalize());
    frame
}

/// Build a stale raw CAS with the exact captured guards and an S write.
pub fn stale_desired_cas(
    meta: &RawRecord,
    term: &RawRecord,
    state: &RawRecord,
    leader: &RawRecord,
    new_state: Vec<u8>,
) -> Txn {
    let mut compares = Vec::new();
    compares.push(Compare::mod_revision(
        meta.key.clone(),
        etcd_client::CompareOp::Equal,
        meta.mod_revision,
    ));
    compares.push(Compare::value(
        meta.key.clone(),
        etcd_client::CompareOp::Equal,
        meta.value.clone(),
    ));
    for pair in [term, state] {
        compares.push(Compare::mod_revision(
            pair.key.clone(),
            etcd_client::CompareOp::Equal,
            pair.mod_revision,
        ));
        compares.push(Compare::value(
            pair.key.clone(),
            etcd_client::CompareOp::Equal,
            pair.value.clone(),
        ));
    }
    compares.push(Compare::mod_revision(
        leader.key.clone(),
        etcd_client::CompareOp::Equal,
        leader.mod_revision,
    ));
    compares.push(Compare::value(
        leader.key.clone(),
        etcd_client::CompareOp::Equal,
        leader.value.clone(),
    ));
    compares.push(Compare::lease(
        leader.key.clone(),
        etcd_client::CompareOp::Equal,
        leader.lease,
    ));
    for key in [
        b"/quervant/v1/control/nodes/0000000000000001/epoch".to_vec(),
        b"/quervant/v1/control/nodes/0000000000000001/live".to_vec(),
    ] {
        compares.push(Compare::version(key, etcd_client::CompareOp::Equal, 0));
    }
    let writes = vec![TxnOp::put(
        b"/quervant/v1/control/state".to_vec(),
        new_state,
        None,
    )];
    Txn::new()
        .when(compares)
        .and_then(writes)
        .or_else(Vec::new())
}

// ---------------------------------------------------------------------------
// Owned multi-member fixture.
// ---------------------------------------------------------------------------

struct Member {
    index: usize,
    client_port: u16,
    peer_port: u16,
    data_dir: PathBuf,
    child: Option<Child>,
    pid: Option<u32>,
    stderr_task: Option<JoinHandle<io::Result<(usize, bool)>>>,
    member_id: Option<u64>,
    last_reaped_pid: Option<u32>,
    run: u32,
}

pub struct ClusterFixture {
    pub pki: ControlPki,
    members: Vec<Member>,
    native: u64,
    token: String,
    root: Option<RawClient>,
    _dir: TempDir,
}

impl Drop for ClusterFixture {
    fn drop(&mut self) {
        for member in &mut self.members {
            if let Some(mut child) = member.child.take() {
                let _ = child.start_kill();
            }
            if let Some(task) = member.stderr_task.take() {
                task.abort();
            }
        }
    }
}

impl ClusterFixture {
    pub async fn start() -> Self {
        require_real();
        let _ = etcd_bin();
        let _ = etcdctl_bin();
        let dir = tempfile::tempdir().expect("fixture dir");
        let pki = super::pki::generate(dir.path());
        let token = format!("d03-{}", dir.path().file_name().unwrap().to_string_lossy());

        // Reserve six distinct loopback ports simultaneously.
        let listeners: Vec<std::net::TcpListener> = (0..6)
            .map(|_| std::net::TcpListener::bind("127.0.0.1:0").expect("bind"))
            .collect();
        let ports: Vec<u16> = listeners
            .iter()
            .map(|listener| listener.local_addr().unwrap().port())
            .collect();
        assert!(ports.iter().all(|port| *port != 0));
        let mut unique = ports.clone();
        unique.sort_unstable();
        unique.dedup();
        assert_eq!(unique.len(), 6, "distinct loopback ports");
        drop(listeners);

        let mut members = Vec::new();
        for index in 0..3 {
            let data_dir = dir.path().join(format!("member{}", index + 1));
            std::fs::create_dir(&data_dir).expect("data dir");
            members.push(Member {
                index,
                client_port: ports[index],
                peer_port: ports[index + 3],
                data_dir,
                child: None,
                pid: None,
                stderr_task: None,
                member_id: None,
                last_reaped_pid: None,
                run: 1,
            });
        }
        let mut fixture = Self {
            pki,
            members,
            native: 0,
            token,
            root: None,
            _dir: dir,
        };
        let startup_deadline = tokio::time::Instant::now() + STARTUP_BUDGET;
        for index in 0..3 {
            fixture.spawn_member(index).await;
        }
        let native = fixture.wait_cluster_ready(startup_deadline).await;
        fixture.native = native;
        fixture.provision_rbac().await;
        fixture.verify_members().await;
        fixture.root = Some(fixture.connect_root().await);
        for index in 0..3 {
            fixture.assert_ready(index);
        }
        fixture
    }

    fn spawning_args(&self, index: usize) -> Vec<String> {
        let member = &self.members[index];
        let leaf = &self.pki.members[index];
        let peers: Vec<String> = self
            .members
            .iter()
            .map(|member| {
                format!(
                    "m{}=https://127.0.0.1:{}",
                    member.index + 1,
                    member.peer_port
                )
            })
            .collect();
        vec![
            format!("--name=m{}", index + 1),
            format!("--data-dir={}", member.data_dir.display()),
            format!(
                "--listen-client-urls=https://127.0.0.1:{}",
                member.client_port
            ),
            format!(
                "--advertise-client-urls=https://127.0.0.1:{}",
                member.client_port
            ),
            format!("--listen-peer-urls=https://127.0.0.1:{}", member.peer_port),
            format!(
                "--initial-advertise-peer-urls=https://127.0.0.1:{}",
                member.peer_port
            ),
            format!("--initial-cluster={}", peers.join(",")),
            "--initial-cluster-state=new".to_owned(),
            format!("--initial-cluster-token={}", self.token),
            format!("--cert-file={}", leaf.cert.display()),
            format!("--key-file={}", leaf.key.display()),
            format!("--trusted-ca-file={}", self.pki.ca.display()),
            "--client-cert-auth=true".to_owned(),
            format!("--peer-cert-file={}", leaf.cert.display()),
            format!("--peer-key-file={}", leaf.key.display()),
            format!("--peer-trusted-ca-file={}", self.pki.ca.display()),
            "--peer-client-cert-auth=true".to_owned(),
            "--heartbeat-interval=100".to_owned(),
            "--election-timeout=1000".to_owned(),
            "--auto-compaction-retention=0".to_owned(),
            "--max-request-bytes=1572864".to_owned(),
            "--max-txn-ops=128".to_owned(),
            "--log-level=warn".to_owned(),
        ]
    }

    async fn spawn_member(&mut self, index: usize) {
        let args = self.spawning_args(index);
        let member = &mut self.members[index];
        assert!(member.child.is_none(), "no prior child before spawn");
        let mut command = Command::new(etcd_bin());
        command
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        strip_inherited_env(&mut command);
        let mut child = command.spawn().expect("spawn etcd");
        let pid = child.id().expect("child pid");
        assert!(pid > 0 && pid != std::process::id());
        member.pid = Some(pid);
        if let Some(stderr) = child.stderr.take() {
            member.stderr_task = Some(tokio::spawn(drain_bounded(stderr)));
        }
        member.child = Some(child);
    }

    fn client_port(&self, index: usize) -> u16 {
        self.members[index].client_port
    }

    fn member_alive(&mut self, index: usize) -> bool {
        match self.members[index].child.as_mut() {
            Some(child) => matches!(child.try_wait(), Ok(None)),
            None => false,
        }
    }

    async fn probe_member(
        &self,
        index: usize,
        deadline: tokio::time::Instant,
    ) -> Option<(u64, u64, u64, i64)> {
        let connect = match before_deadline(
            deadline,
            RawClient::connect(
                &self.pki.ca,
                Some((&self.pki.root.cert, &self.pki.root.key)),
                "localhost",
                self.client_port(index),
            ),
        )
        .await
        {
            Ok(Ok(client)) => client,
            Ok(Err(label)) if transient_connect(&label) => return None,
            Ok(Err(label)) if structural_connect(&label) => {
                panic!("fatal probe connect: {label}");
            }
            Ok(Err(label)) => panic!("unknown probe connect: {label}"),
            Err(_) => return None,
        };
        let mut client = connect;
        let status = match before_deadline(deadline, client.status_full()).await {
            Ok(Ok(status)) => status,
            Ok(Err(ProbeError::Transient)) | Err(_) => return None,
            Ok(Err(ProbeError::Fatal)) => panic!("fatal probe status"),
        };
        let (native, version, revision, member, leader) = status;
        if version != ETCD_VERSION {
            panic!("probe version mismatch at member {}", index + 1);
        }
        if revision <= 0 {
            panic!("probe revision is not positive at member {}", index + 1);
        }
        if self.native != 0 && native != self.native {
            panic!("probe native mismatch at member {}", index + 1);
        }
        if let Some(expected) = self.members[index].member_id
            && expected != member
        {
            panic!(
                "member {} identity changed: {expected} -> {member}",
                index + 1
            );
        }
        client.bind_native(native);
        client.bind_member(member);
        let (range_native, range_member, range_revision, _) =
            match before_deadline(deadline, client.exact_with_header(META_KEY)).await {
                Ok(Ok(range)) => range,
                Ok(Err(tonic::Code::Unavailable | tonic::Code::DeadlineExceeded)) | Err(_) => {
                    return None;
                }
                Ok(Err(tonic::Code::Cancelled | tonic::Code::Unknown)) => return None,
                Ok(Err(other)) => panic!("fatal probe range: {other:?}"),
            };
        if range_native != native || range_member != member || range_revision < revision {
            panic!(
                "probe range header/relation mismatch at member {}",
                index + 1
            );
        }
        Some((native, member, leader, revision))
    }

    async fn wait_cluster_ready(&mut self, deadline: tokio::time::Instant) -> u64 {
        loop {
            if tokio::time::Instant::now() >= deadline {
                panic!("three-member cluster did not stabilize within budget");
            }
            let mut results = Vec::new();
            for index in 0..3 {
                if !self.member_alive(index) {
                    continue;
                }
                if let Some(result) = self.probe_member(index, deadline).await {
                    results.push((index, result));
                }
            }
            if results.len() == 3 {
                let native = results[0].1.0;
                let leader = results[0].1.2;
                let mut members: Vec<u64> = results.iter().map(|(_, r)| r.1).collect();
                members.sort_unstable();
                members.dedup();
                if native != 0
                    && results.iter().all(|(_, r)| r.0 == native && r.2 == leader)
                    && members.len() == 3
                    && leader != 0
                    && members.contains(&leader)
                    && (0..3).all(|index| self.member_alive(index))
                    && tokio::time::Instant::now() < deadline
                {
                    for (index, (_, member, _, _)) in &results {
                        if let Some(expected) = self.members[*index].member_id {
                            assert_eq!(expected, *member);
                        }
                        self.members[*index].member_id = Some(*member);
                    }
                    return native;
                }
            }
            let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
            tokio::time::sleep(remaining.min(Duration::from_millis(100))).await;
        }
    }

    async fn wait_member_ready(&mut self, index: usize, deadline: tokio::time::Instant) {
        loop {
            if tokio::time::Instant::now() >= deadline {
                panic!("member {} did not become ready", index + 1);
            }
            if self.member_alive(index)
                && let Some((native, member, leader, _)) = self.probe_member(index, deadline).await
                && (self.native == 0 || native == self.native)
                && native != 0
                && leader != 0
                && self.member_alive(index)
                && tokio::time::Instant::now() < deadline
            {
                if let Some(expected) = self.members[index].member_id {
                    assert_eq!(expected, member, "restart member identity changed");
                }
                self.members[index].member_id = Some(member);
                return;
            }
            let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
            tokio::time::sleep(remaining.min(Duration::from_millis(100))).await;
        }
    }

    async fn verify_members(&mut self) {
        let deadline = tokio::time::Instant::now() + STARTUP_BUDGET;
        for index in 0..3 {
            let proof = self
                .probe_member(index, deadline)
                .await
                .unwrap_or_else(|| panic!("member {} post-auth probe failed", index + 1));
            assert_eq!(proof.0, self.native);
            assert_eq!(self.members[index].member_id, Some(proof.1));
            self.verify_auth_at(index, deadline).await;
            assert!(self.member_alive(index));
        }
        assert!(tokio::time::Instant::now() < deadline);
    }

    async fn connect_root(&self) -> RawClient {
        let mut client = RawClient::connect(
            &self.pki.ca,
            Some((&self.pki.root.cert, &self.pki.root.key)),
            "localhost",
            self.client_port(0),
        )
        .await
        .expect("root client");
        client.bind_native(self.native);
        if let Some(member) = self.members[0].member_id {
            client.bind_member(member);
        }
        client
    }

    pub fn root(&mut self) -> &mut RawClient {
        self.root.as_mut().expect("root client")
    }

    /// Read one exact key after a topology change, retrying across live members.
    pub async fn exact_retry(&mut self, key: &[u8], budget: Duration) -> RawRecord {
        let deadline = tokio::time::Instant::now() + budget;
        loop {
            for index in self.live_ordinals() {
                let mut client = match before_deadline(
                    deadline,
                    RawClient::connect(
                        &self.pki.ca,
                        Some((&self.pki.root.cert, &self.pki.root.key)),
                        "localhost",
                        self.client_port(index),
                    ),
                )
                .await
                {
                    Ok(Ok(client)) => client,
                    Ok(Err(label)) if transient_connect(&label) => continue,
                    Ok(Err(label)) if structural_connect(&label) => {
                        panic!("fatal exact connect: {label}");
                    }
                    Ok(Err(label)) => panic!("unknown exact connect: {label}"),
                    Err(_) => continue,
                };
                client.bind_native(self.native);
                if let Some(member) = self.members[index].member_id {
                    client.bind_member(member);
                }
                match before_deadline(deadline, client.try_exact(key)).await {
                    Ok(Ok(Some(record))) => {
                        self.root = Some(client);
                        return record;
                    }
                    Ok(Ok(None)) => panic!("required raw record absent"),
                    Ok(Err(
                        tonic::Code::Unavailable
                        | tonic::Code::DeadlineExceeded
                        | tonic::Code::Cancelled
                        | tonic::Code::Unknown,
                    ))
                    | Err(_) => {}
                    Ok(Err(other)) => panic!("unexpected raw exact error: {other:?}"),
                }
            }
            if tokio::time::Instant::now() >= deadline {
                panic!("raw exact read did not succeed within budget");
            }
            let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
            tokio::time::sleep(remaining.min(Duration::from_millis(100))).await;
        }
    }

    /// Take a bounded full-prefix snapshot after a topology change.
    pub async fn snapshot_retry(&mut self, prefix: &[u8], budget: Duration) -> RawSnapshot {
        let deadline = tokio::time::Instant::now() + budget;
        loop {
            for index in self.live_ordinals() {
                let mut client = match before_deadline(
                    deadline,
                    RawClient::connect(
                        &self.pki.ca,
                        Some((&self.pki.root.cert, &self.pki.root.key)),
                        "localhost",
                        self.client_port(index),
                    ),
                )
                .await
                {
                    Ok(Ok(client)) => client,
                    Ok(Err(label)) if transient_connect(&label) => continue,
                    Ok(Err(label)) if structural_connect(&label) => {
                        panic!("fatal snapshot connect: {label}");
                    }
                    Ok(Err(label)) => panic!("unknown snapshot connect: {label}"),
                    Err(_) => continue,
                };
                client.bind_native(self.native);
                if let Some(member) = self.members[index].member_id {
                    client.bind_member(member);
                }
                match before_deadline(deadline, client.try_snapshot(prefix)).await {
                    Ok(Ok(snapshot)) => {
                        self.root = Some(client);
                        return snapshot;
                    }
                    Ok(Err(
                        tonic::Code::Unavailable
                        | tonic::Code::DeadlineExceeded
                        | tonic::Code::Cancelled
                        | tonic::Code::Unknown,
                    ))
                    | Err(_) => {}
                    Ok(Err(other)) => panic!("unexpected raw snapshot error: {other:?}"),
                }
            }
            if tokio::time::Instant::now() >= deadline {
                panic!("raw snapshot did not succeed within budget");
            }
            let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
            tokio::time::sleep(remaining.min(Duration::from_millis(100))).await;
        }
    }

    pub fn native(&self) -> u64 {
        self.native
    }

    pub fn member_pid(&self, index: usize) -> Option<u32> {
        self.members[index].pid
    }

    pub fn member_id(&self, index: usize) -> Option<u64> {
        self.members[index].member_id
    }

    pub fn client_port_at(&self, index: usize) -> u16 {
        self.client_port(index)
    }

    /// The agreed Raft leader id among all currently live members.
    pub async fn raft_leader(&mut self) -> u64 {
        self.wait_agreed_leader(Duration::from_secs(5)).await
    }

    /// Map a Raft member id to a fixture member ordinal.
    pub fn ordinal_of(&self, member_id: u64) -> usize {
        self.members
            .iter()
            .position(|member| member.member_id == Some(member_id))
            .expect("known member id")
    }

    /// Wait until the live members agree on a nonzero leader, returning it.
    pub async fn wait_agreed_leader(&mut self, budget: Duration) -> u64 {
        let deadline = tokio::time::Instant::now() + budget;
        loop {
            if tokio::time::Instant::now() >= deadline {
                panic!("no agreed leader within budget");
            }
            let live = self.live_ordinals();
            let mut results = Vec::new();
            for index in &live {
                if let Some(result) = self.probe_member(*index, deadline).await {
                    results.push((*index, result));
                }
            }
            if results.len() == live.len() && live.len() >= 2 {
                let leader = results[0].1.2;
                let mut members: Vec<u64> = results.iter().map(|(_, r)| r.1).collect();
                members.sort_unstable();
                members.dedup();
                if leader != 0
                    && members.len() == results.len()
                    && members.contains(&leader)
                    && results
                        .iter()
                        .all(|(_, r)| r.2 == leader && r.0 == self.native)
                    && live.iter().all(|index| self.member_alive(*index))
                    && tokio::time::Instant::now() < deadline
                {
                    return leader;
                }
            }
            let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
            tokio::time::sleep(remaining.min(Duration::from_millis(100))).await;
        }
    }

    /// Wait for a linearizable range to fail on the still-live survivor.
    pub async fn wait_no_quorum(&mut self, index: usize, budget: Duration) {
        let deadline = tokio::time::Instant::now() + budget;
        loop {
            assert!(
                self.member_alive(index),
                "no-quorum proof requires the survivor to be alive"
            );
            let connect = before_deadline(
                deadline,
                RawClient::connect(
                    &self.pki.ca,
                    Some((&self.pki.root.cert, &self.pki.root.key)),
                    "localhost",
                    self.client_port(index),
                ),
            )
            .await;
            let mut client = match connect {
                Ok(Ok(client)) => client,
                Ok(Err(label)) if transient_connect(&label) => {
                    if tokio::time::Instant::now() >= deadline {
                        panic!("linearizable range did not fail without quorum");
                    }
                    let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
                    tokio::time::sleep(remaining.min(Duration::from_millis(100))).await;
                    continue;
                }
                Ok(Err(label)) if structural_connect(&label) => {
                    panic!("fatal no-quorum connect: {label}");
                }
                Ok(Err(label)) => panic!("unknown no-quorum connect: {label}"),
                Err(_) => {
                    if tokio::time::Instant::now() >= deadline {
                        panic!("linearizable range did not fail without quorum");
                    }
                    let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
                    tokio::time::sleep(remaining.min(Duration::from_millis(100))).await;
                    continue;
                }
            };
            {
                client.bind_native(self.native);
                if let Some(member) = self.members[index].member_id {
                    client.bind_member(member);
                }
                match before_deadline(deadline, client.try_exact(META_KEY)).await {
                    Ok(Err(tonic::Code::Unavailable | tonic::Code::DeadlineExceeded)) => {
                        assert!(self.member_alive(index));
                        return;
                    }
                    Ok(Ok(_)) | Err(_) => {}
                    // A leader-change cancellation is a transient transport
                    // failure, not quorum-loss proof; retry within the bound.
                    Ok(Err(tonic::Code::Cancelled | tonic::Code::Unknown)) => {}
                    Ok(Err(other)) => panic!("unexpected no-quorum error: {other:?}"),
                }
            }
            if tokio::time::Instant::now() >= deadline {
                panic!("linearizable range did not fail without quorum");
            }
            let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
            tokio::time::sleep(remaining.min(Duration::from_millis(100))).await;
        }
    }

    pub fn live_ordinals(&self) -> Vec<usize> {
        (0..3)
            .filter(|index| self.members[*index].child.is_some())
            .collect()
    }

    pub async fn raw_client(&self, leaf: &Leaf) -> RawClient {
        let mut client = RawClient::connect(
            &self.pki.ca,
            Some((&leaf.cert, &leaf.key)),
            "localhost",
            self.client_port(0),
        )
        .await
        .expect("scoped raw client");
        client.bind_native(self.native);
        if let Some(member) = self.members[0].member_id {
            client.bind_member(member);
        }
        client
    }

    pub async fn raw_client_at(&self, leaf: &Leaf, index: usize) -> RawClient {
        let mut client = RawClient::connect(
            &self.pki.ca,
            Some((&leaf.cert, &leaf.key)),
            "localhost",
            self.client_port(index),
        )
        .await
        .expect("scoped raw client");
        client.bind_native(self.native);
        if let Some(member) = self.members[index].member_id {
            client.bind_member(member);
        }
        client
    }

    pub fn tls(&self, leaf: &Leaf) -> ClientTlsMaterial {
        let ca = std::fs::read(&self.pki.ca).expect("read ca");
        ClientTlsMaterial::new(leaf.cert_pem(), leaf.key_pem(), ca, "localhost")
            .expect("client tls")
    }

    pub fn config_at(&self, leaf: &Leaf, port: u16) -> EtcdCatalogConfig {
        EtcdCatalogConfig::new(
            format!("https://127.0.0.1:{port}"),
            self.tls(leaf),
            cluster_id(),
            self.native,
        )
        .expect("catalog config")
    }

    pub fn config(&self, leaf: &Leaf) -> EtcdCatalogConfig {
        self.config_at(leaf, self.client_port(0))
    }

    /// Three explicit endpoints in member order.
    pub fn endpoints(&self, leaf: &Leaf) -> ControlEndpoints {
        self.endpoints_ordered(leaf, &[0, 1, 2])
    }

    pub fn endpoints_ordered(&self, leaf: &Leaf, order: &[usize; 3]) -> ControlEndpoints {
        let configs = order
            .iter()
            .map(|index| self.config_at(leaf, self.client_port(*index)))
            .collect();
        ControlEndpoints::new(configs).expect("control endpoints")
    }

    pub fn endpoint_for_proxy(&self, leaf: &Leaf, proxy_port: u16) -> ControlEndpoints {
        ControlEndpoints::new(vec![self.config_at(leaf, proxy_port)]).expect("proxy endpoints")
    }

    /// Stop and reap one owned member, checking the child and its bounded drain.
    pub async fn stop_member(&mut self, index: usize) {
        let member = &mut self.members[index];
        let mut child = match member.child.take() {
            Some(child) => child,
            None => panic!("member {} has no live child", index + 1),
        };
        let mut drain = OwnedDrain::new(member.stderr_task.take().expect("drain task"));
        let saved_pid = member.pid.expect("member pid");
        let pid = child.id().expect("child id");
        assert_eq!(pid, saved_pid);
        match child.try_wait() {
            Ok(None) => {}
            _ => panic!("member {} exited before shutdown", index + 1),
        }
        member.pid = None;
        let deadline = tokio::time::Instant::now() + SHUTDOWN_BUDGET;
        if child.start_kill().is_err() {
            let _ = child.start_kill();
            if !matches!(child.try_wait(), Ok(Some(_))) {
                let _ = tokio::time::timeout_at(deadline, child.wait()).await;
            }
            let cleanup = if tokio::time::Instant::now() < deadline {
                deadline
            } else {
                tokio::time::Instant::now() + Duration::from_secs(1)
            };
            if !matches!(child.try_wait(), Ok(Some(_))) {
                let _ = child.start_kill();
                let _ = tokio::time::timeout_at(cleanup, child.wait()).await;
            }
            drain.abort_and_join_before(cleanup).await;
            panic!("member {} start_kill failed", index + 1);
        }
        let status = match tokio::time::timeout_at(deadline, child.wait()).await {
            Ok(Ok(status)) => status,
            _ => {
                let cleanup = if tokio::time::Instant::now() < deadline {
                    deadline
                } else {
                    tokio::time::Instant::now() + Duration::from_secs(1)
                };
                if !matches!(child.try_wait(), Ok(Some(_))) {
                    let _ = child.start_kill();
                    let _ = tokio::time::timeout_at(cleanup, child.wait()).await;
                }
                drain.abort_and_join_before(cleanup).await;
                panic!("member {} wait failed", index + 1);
            }
        };
        assert!(!status.success(), "killed child must not exit cleanly");
        assert!(matches!(child.try_wait(), Ok(Some(_))));
        let drained = match drain.join_before(deadline).await {
            Ok(drained) => drained,
            Err(_) => {
                let cleanup = tokio::time::Instant::now() + Duration::from_secs(1);
                drain.abort_and_join_before(cleanup).await;
                panic!("member {} drain failed", index + 1);
            }
        };
        assert!(!drained.1 && drained.0 <= MAX_CAPTURED_BYTES);
        assert!(tokio::time::Instant::now() < deadline);
        member.last_reaped_pid = Some(pid);
    }

    pub async fn restart_member(&mut self, index: usize) {
        assert!(self.members[index].child.is_none());
        assert!(self.members[index].pid.is_none());
        assert!(self.members[index].stderr_task.is_none());
        assert!(self.members[index].member_id.is_some());
        self.members[index].run += 1;
        let deadline = tokio::time::Instant::now() + STARTUP_BUDGET;
        self.spawn_member(index).await;
        self.wait_member_ready(index, deadline).await;
        self.verify_auth_at(index, deadline).await;
        assert!(self.member_alive(index));
        assert!(tokio::time::Instant::now() < deadline);
        self.assert_ready(index);
    }

    pub async fn finish(self) {
        self.finish_after_restarts(0).await;
    }

    pub async fn finish_after_restarts(mut self, expected_restarts: u32) {
        assert_eq!(
            self.members
                .iter()
                .map(|member| member.run - 1)
                .sum::<u32>(),
            expected_restarts
        );
        for index in 0..3 {
            if self.members[index].child.is_some() {
                self.stop_member(index).await;
            }
            assert!(self.members[index].child.is_none());
            assert!(self.members[index].pid.is_none());
            assert!(self.members[index].stderr_task.is_none());
            assert!(
                self.members[index].last_reaped_pid.is_some(),
                "member was not reaped"
            );
        }
    }

    /// Validate the live member directly; restart identity is also checked by the native probe.
    fn assert_ready(&self, index: usize) {
        let member = &self.members[index];
        let pid = member.pid.expect("ready member pid");
        let id = member.member_id.expect("ready native member id");
        assert!(pid > 0 && id > 0 && self.native > 0 && member.client_port > 0);
        assert_eq!(
            member.child.as_ref().and_then(|child| child.id()),
            Some(pid)
        );
        assert!(member.stderr_task.is_some());
        if member.run > 1 {
            assert_ne!(
                Some(pid),
                member.last_reaped_pid,
                "restart must use a different pid"
            );
            assert!(
                member.last_reaped_pid.is_some(),
                "restart requires prior reap"
            );
        } else {
            assert!(member.last_reaped_pid.is_none());
        }
        for (other_index, other) in self.members.iter().enumerate() {
            if other_index != index {
                assert_ne!(other.member_id, Some(id), "duplicate native member");
                assert_ne!(
                    other.client_port, member.client_port,
                    "duplicate client port"
                );
                assert_ne!(other.pid, Some(pid), "duplicate live pid");
            }
        }
    }

    async fn etcdctl(&self, args: &[&str]) {
        let mut command = Command::new(etcdctl_bin());
        command
            .arg(format!(
                "--endpoints=https://127.0.0.1:{}",
                self.client_port(0)
            ))
            .arg(format!("--cacert={}", self.pki.ca.display()))
            .arg(format!("--cert={}", self.pki.root.cert.display()))
            .arg(format!("--key={}", self.pki.root.key.display()))
            .arg("--dial-timeout=3s")
            .arg("--command-timeout=5s")
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        strip_inherited_env(&mut command);
        let deadline = tokio::time::Instant::now() + SUBPROCESS_BUDGET;
        let mut child = command.spawn().expect("spawn etcdctl");
        let stdout = child.stdout.take().expect("stdout");
        let stderr = child.stderr.take().expect("stderr");
        let mut stdout_drain = OwnedDrain::new(tokio::spawn(drain_bounded(stdout)));
        let mut stderr_drain = OwnedDrain::new(tokio::spawn(drain_bounded(stderr)));
        let work = async {
            let status = match tokio::time::timeout_at(deadline, child.wait()).await {
                Ok(Ok(status)) => status,
                _ => return Err("etcdctl wait"),
            };
            let out = stdout_drain.join_before(deadline).await?;
            let err = stderr_drain.join_before(deadline).await?;
            if out.1 || err.1 || out.0 > MAX_CAPTURED_BYTES || err.0 > MAX_CAPTURED_BYTES {
                return Err("bounded output overflow");
            }
            if !status.success() {
                return Err("etcdctl command failed");
            }
            Ok(())
        };
        if let Err(reason) = work.await {
            let cleanup = tokio::time::Instant::now() + Duration::from_secs(1);
            if !matches!(child.try_wait(), Ok(Some(_))) {
                let _ = child.start_kill();
                let _ = tokio::time::timeout_at(cleanup, child.wait()).await;
            }
            stdout_drain.abort_and_join_before(cleanup).await;
            stderr_drain.abort_and_join_before(cleanup).await;
            panic!("{reason}");
        }
        assert!(tokio::time::Instant::now() < deadline);
    }

    async fn provision_rbac(&self) {
        let mut commands: Vec<Vec<String>> = Vec::new();
        fn arg(commands: &mut Vec<Vec<String>>, args: &[&str]) {
            commands.push(args.iter().map(|value| value.to_string()).collect());
        }
        arg(&mut commands, &["user", "add", "root", "--no-password"]);
        arg(&mut commands, &["user", "grant-role", "root", "root"]);

        let mut roles = vec![
            "d03-catalog-bootstrap-role".to_owned(),
            "d03-catalog-writer-role".to_owned(),
            "d03-bootstrap-role".to_owned(),
            "d03-coord-a-role".to_owned(),
            "d03-coord-b-role".to_owned(),
            "d03-observer-role".to_owned(),
        ];
        for node in 1..=4u64 {
            roles.push(format!("d03-node-{node:016x}-role"));
        }
        for role in &roles {
            arg(&mut commands, &["role", "add", role]);
        }

        // Prefix permissions.
        for (role, perm, key) in [
            ("d03-catalog-bootstrap-role", "readwrite", "/quervant/v1/"),
            (
                "d03-catalog-writer-role",
                "readwrite",
                "/quervant/v1/catalog/",
            ),
            ("d03-bootstrap-role", "read", "/quervant/v1/catalog/"),
            ("d03-bootstrap-role", "readwrite", "/quervant/v1/control/"),
            ("d03-coord-a-role", "read", "/quervant/v1/catalog/"),
            ("d03-coord-a-role", "read", "/quervant/v1/control/"),
            // D04-P1: the Coordinator owns the fenced provisioning route.
            ("d03-coord-a-role", "readwrite", "/quervant/v1/catalog/meta"),
            (
                "d03-coord-a-role",
                "readwrite",
                "/quervant/v1/catalog/indexes/",
            ),
            ("d03-coord-a-role", "readwrite", "/quervant/v1/catalog/ops/"),
            (
                "d03-coord-a-role",
                "readwrite",
                "/quervant/v1/catalog/provisioning/",
            ),
            (
                "d03-coord-a-role",
                "readwrite",
                "/quervant/v1/publication/grants/",
            ),
            (
                "d03-coord-a-role",
                "readwrite",
                "/quervant/v1/publication/recovery/",
            ),
            ("d03-coord-b-role", "read", "/quervant/v1/catalog/"),
            ("d03-coord-b-role", "read", "/quervant/v1/control/"),
            ("d03-coord-b-role", "readwrite", "/quervant/v1/catalog/meta"),
            (
                "d03-coord-b-role",
                "readwrite",
                "/quervant/v1/catalog/indexes/",
            ),
            ("d03-coord-b-role", "readwrite", "/quervant/v1/catalog/ops/"),
            (
                "d03-coord-b-role",
                "readwrite",
                "/quervant/v1/catalog/provisioning/",
            ),
            (
                "d03-coord-b-role",
                "readwrite",
                "/quervant/v1/publication/grants/",
            ),
            (
                "d03-coord-b-role",
                "readwrite",
                "/quervant/v1/publication/recovery/",
            ),
            ("d03-observer-role", "read", "/quervant/v1/catalog/"),
            ("d03-observer-role", "read", "/quervant/v1/control/"),
        ] {
            arg(
                &mut commands,
                &["role", "grant-permission", role, "--prefix=true", perm, key],
            );
        }
        for (role, key) in [
            ("d03-coord-a-role", "/quervant/v1/control/term"),
            ("d03-coord-a-role", "/quervant/v1/control/state"),
            ("d03-coord-a-role", "/quervant/v1/control/leader"),
            ("d03-coord-b-role", "/quervant/v1/control/term"),
            ("d03-coord-b-role", "/quervant/v1/control/state"),
            ("d03-coord-b-role", "/quervant/v1/control/leader"),
        ] {
            arg(
                &mut commands,
                &["role", "grant-permission", role, "readwrite", key],
            );
        }
        for node in 1..=4u64 {
            let hex = format!("{node:016x}");
            let role = format!("d03-node-{hex}-role");
            let epoch = format!("/quervant/v1/control/nodes/{hex}/epoch");
            let live = format!("/quervant/v1/control/nodes/{hex}/live");
            arg(
                &mut commands,
                &[
                    "role",
                    "grant-permission",
                    &role,
                    "--prefix=true",
                    "read",
                    "/quervant/v1/catalog/",
                ],
            );
            arg(
                &mut commands,
                &[
                    "role",
                    "grant-permission",
                    &role,
                    "--prefix=true",
                    "read",
                    "/quervant/v1/control/",
                ],
            );
            arg(
                &mut commands,
                &["role", "grant-permission", &role, "readwrite", &epoch],
            );
            arg(
                &mut commands,
                &["role", "grant-permission", &role, "readwrite", &live],
            );
        }

        for (user, role) in [
            ("d03-catalog-bootstrap", "d03-catalog-bootstrap-role"),
            ("d03-catalog-writer", "d03-catalog-writer-role"),
            ("d03-bootstrap", "d03-bootstrap-role"),
            ("d03-coord-a", "d03-coord-a-role"),
            ("d03-coord-b", "d03-coord-b-role"),
            ("d03-observer", "d03-observer-role"),
        ] {
            arg(&mut commands, &["user", "add", user, "--no-password"]);
            arg(&mut commands, &["user", "grant-role", user, role]);
        }
        for node in 1..=4u64 {
            let hex = format!("{node:016x}");
            let role = format!("d03-node-{hex}-role");
            arg(
                &mut commands,
                &["user", "add", &format!("d03-node-{hex}"), "--no-password"],
            );
            arg(
                &mut commands,
                &["user", "grant-role", &format!("d03-node-{hex}"), &role],
            );
        }

        arg(
            &mut commands,
            &["user", "add", "d03-outsider", "--no-password"],
        );
        arg(&mut commands, &["auth", "enable"]);

        for command in commands {
            let refs: Vec<&str> = command.iter().map(String::as_str).collect();
            self.etcdctl(&refs).await;
        }
    }

    async fn verify_auth_at(&self, index: usize, deadline: tokio::time::Instant) {
        async fn bounded_client(
            fixture: &ClusterFixture,
            leaf: &Leaf,
            index: usize,
            deadline: tokio::time::Instant,
        ) -> RawClient {
            match before_deadline(
                deadline,
                RawClient::connect(
                    &fixture.pki.ca,
                    Some((&leaf.cert, &leaf.key)),
                    "localhost",
                    fixture.client_port(index),
                ),
            )
            .await
            {
                Ok(Ok(mut client)) => {
                    client.bind_native(fixture.native);
                    if let Some(member) = fixture.members[index].member_id {
                        client.bind_member(member);
                    }
                    client
                }
                Ok(Err(label)) => panic!("auth connect fatal: {label}"),
                Err(_) => panic!("auth connect crossed deadline"),
            }
        }
        let mut observer = bounded_client(self, &self.pki.observer, index, deadline).await;
        match before_deadline(deadline, observer.try_exact(META_KEY)).await {
            Ok(Ok(_)) => {}
            Ok(Err(other)) => panic!("observer auth failed: {other:?}"),
            Err(_) => panic!("observer auth crossed deadline"),
        }
        let mut outsider = bounded_client(self, &self.pki.outsider, index, deadline).await;
        match before_deadline(deadline, outsider.try_exact(META_KEY)).await {
            Ok(Err(tonic::Code::PermissionDenied)) => {}
            Ok(Err(other)) => panic!("outsider auth wrong error: {other:?}"),
            Ok(Ok(_)) => panic!("outsider read must be denied"),
            Err(_) => panic!("outsider auth crossed deadline"),
        }
    }
}

struct OwnedDrain(Option<tokio::task::JoinHandle<io::Result<(usize, bool)>>>);

impl OwnedDrain {
    fn new(handle: tokio::task::JoinHandle<io::Result<(usize, bool)>>) -> Self {
        Self(Some(handle))
    }

    async fn join_before(
        &mut self,
        deadline: tokio::time::Instant,
    ) -> Result<(usize, bool), &'static str> {
        if tokio::time::Instant::now() >= deadline {
            return Err("drain deadline");
        }
        let handle = self.0.as_mut().ok_or("drain missing")?;
        let joined = tokio::time::timeout_at(deadline, handle).await;
        let data = match joined {
            Ok(result) => {
                let _completed = self.0.take();
                match result {
                    Ok(Ok(value)) => value,
                    _ => return Err("drain join"),
                }
            }
            Err(_) => return Err("drain timeout"),
        };
        if tokio::time::Instant::now() >= deadline {
            return Err("drain crossed deadline");
        }
        if data.1 || data.0 > MAX_CAPTURED_BYTES {
            return Err("bounded output overflow");
        }
        Ok(data)
    }

    async fn abort_and_join_before(&mut self, deadline: tokio::time::Instant) {
        if let Some(handle) = self.0.as_mut() {
            handle.abort();
            if tokio::time::timeout_at(deadline, &mut *handle)
                .await
                .is_ok()
            {
                let _completed = self.0.take();
            }
        }
    }
}

impl Drop for OwnedDrain {
    fn drop(&mut self) {
        if let Some(handle) = self.0.take() {
            handle.abort();
        }
    }
}

async fn drain_bounded<R>(mut reader: R) -> io::Result<(usize, bool)>
where
    R: tokio::io::AsyncRead + Unpin,
{
    use tokio::io::AsyncReadExt;
    let mut retained = 0usize;
    let mut overflow = false;
    let mut buffer = [0u8; 8192];
    loop {
        let read = reader.read(&mut buffer).await?;
        if read == 0 {
            return Ok((retained, overflow));
        }
        if retained + read > MAX_CAPTURED_BYTES {
            overflow = true;
        } else {
            retained += read;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test(start_paused = true)]
    async fn probe_uses_one_strict_absolute_deadline() {
        let start = tokio::time::Instant::now();
        let deadline = start + Duration::from_secs(3);
        assert_eq!(before_deadline(deadline, async { 7 }).await, Ok(7));
        assert_eq!(
            before_deadline(deadline, async {
                tokio::time::sleep_until(deadline).await;
                9
            })
            .await,
            Err(tonic::Code::DeadlineExceeded)
        );
        let polled = std::cell::Cell::new(false);
        assert_eq!(
            before_deadline(deadline, async { polled.set(true) }).await,
            Err(tonic::Code::DeadlineExceeded)
        );
        assert!(!polled.get(), "expired probe must not be polled");
    }

    #[test]
    fn probe_connect_distinguishes_retryable_and_structural_failures() {
        for label in ["connect", "connect timeout", "from_channel"] {
            assert!(transient_connect(label));
            assert!(!structural_connect(label));
        }
        for label in [
            "read ca",
            "read cert",
            "read key",
            "endpoint",
            "tls config",
            "auth denied",
            "invalid response",
        ] {
            assert!(structural_connect(label));
            assert!(!transient_connect(label));
        }
        assert!(!transient_connect("unexpected"));
        assert!(!structural_connect("unexpected"));
    }

    #[tokio::test(start_paused = true)]
    async fn completed_drain_is_joined_and_consumed() {
        let mut drain = OwnedDrain::new(tokio::spawn(async { Ok((5, false)) }));
        let deadline = tokio::time::Instant::now() + Duration::from_secs(1);
        assert_eq!(drain.join_before(deadline).await, Ok((5, false)));
        assert!(drain.0.is_none());
    }

    #[tokio::test(start_paused = true)]
    async fn timed_out_drain_remains_owned_until_aborted_and_joined() {
        let mut drain = OwnedDrain::new(tokio::spawn(std::future::pending::<
            io::Result<(usize, bool)>,
        >()));
        let deadline = tokio::time::Instant::now() + Duration::from_secs(1);
        assert_eq!(drain.join_before(deadline).await, Err("drain timeout"));
        assert!(drain.0.is_some());
        drain
            .abort_and_join_before(tokio::time::Instant::now() + Duration::from_secs(1))
            .await;
        assert!(drain.0.is_none());
    }

    #[tokio::test(start_paused = true)]
    async fn dropping_owned_drain_cancels_pending_task() {
        let (started_tx, started_rx) = tokio::sync::oneshot::channel();
        let (drop_tx, drop_rx) = tokio::sync::oneshot::channel::<()>();
        let drain = OwnedDrain::new(tokio::spawn(async move {
            let _witness = drop_tx;
            started_tx.send(()).expect("test receiver");
            std::future::pending::<io::Result<(usize, bool)>>().await
        }));
        started_rx.await.expect("drain started");
        drop(drain);
        let result = tokio::time::timeout(Duration::from_secs(1), drop_rx)
            .await
            .expect("aborted drain must terminate");
        assert!(result.is_err(), "task must drop its owned witness");
    }
}
