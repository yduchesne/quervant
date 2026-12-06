//! Owned, isolated real etcd v3.6.17 process fixture for D02 (R01–R10).
//!
//! Every fixture owns a `TempDir`, its PKI, its data directory and two distinct
//! loopback ports. It spawns the pinned release binary (path from
//! `QUERVANT_D02_ETCD_BIN`) with real mTLS, enables real etcd RBAC, and exposes
//! a production `EtcdCatalogConfig` per role.
//!
//! A direct `etcd-client` raw client is the **independent** MVCC oracle: it is
//! used only for setup, inspection and deliberate fault insertion, never by
//! product operations. Every owned child is signalled, waited/reaped and its
//! bounded drain joined before a REAP receipt is emitted; a failure in any step
//! fails the test instead of producing a receipt.

use std::collections::BTreeMap;
use std::io;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use etcd_client::{Client, ConnectOptions, GetOptions};
use tempfile::TempDir;
use tokio::process::{Child, Command};
use tokio::task::JoinHandle;
use tonic::transport::{Certificate, ClientTlsConfig, Endpoint, Identity};

use quervant_distributed::catalog::{ClusterId, EtcdCatalogConfig};
use quervant_distributed::rpc::ClientTlsMaterial;

use super::pki::{CatalogPki, Leaf};

/// The pinned etcd release version this fixture requires.
pub const ETCD_VERSION: &str = "3.6.17";
/// Absolute startup watchdog.
const STARTUP_BUDGET: Duration = Duration::from_secs(20);
/// Per-subprocess watchdog.
const SUBPROCESS_BUDGET: Duration = Duration::from_secs(8);
/// Per raw client operation watchdog.
const RAW_BUDGET: Duration = Duration::from_secs(8);
/// Shutdown (kill + wait + drain) watchdog.
const SHUTDOWN_BUDGET: Duration = Duration::from_secs(8);
/// Bounded retained stderr per owned child.
const MAX_CAPTURED_BYTES: usize = 128 * 1024;

/// The fixed logical cluster identity used by the R cases.
pub fn cluster_id() -> ClusterId {
    ClusterId::from_bytes([0x21; 16]).expect("nonzero cluster id")
}

fn approved_binary(var: &str) -> PathBuf {
    let raw =
        std::env::var(var).unwrap_or_else(|_| panic!("{var} must point at the pinned binary"));
    let path = PathBuf::from(&raw);
    assert!(path.is_absolute(), "{var} must be an absolute path");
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

/// Assert the caller explicitly opted into running the real suite.
pub fn require_real() {
    assert_eq!(
        std::env::var("QUERVANT_D02_REAL_ETCD").as_deref(),
        Ok("1"),
        "real etcd suite must be selected explicitly (QUERVANT_D02_REAL_ETCD=1)"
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
// Independent raw MVCC oracle (test-only).
// ---------------------------------------------------------------------------

/// One observable MVCC record with exact bytes and metadata.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RawRecord {
    pub key: Vec<u8>,
    pub value: Vec<u8>,
    pub create_revision: i64,
    pub mod_revision: i64,
    pub version: i64,
    pub lease: i64,
}

/// A bounded, sorted snapshot of one key prefix taken from ONE Range response.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RawSnapshot {
    pub revision: i64,
    pub native_id: u64,
    pub records: BTreeMap<Vec<u8>, RawRecord>,
}

fn build_endpoint(
    ca: &Path,
    identity: Option<(&Path, &Path)>,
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

/// Validate an actual etcd response header against the expected identity.
fn checked_header(
    header: Option<&etcd_client::ResponseHeader>,
    expected_native: Option<u64>,
) -> Result<(u64, i64), tonic::Code> {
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
    Ok((native, revision))
}

fn map_error(error: etcd_client::Error) -> tonic::Code {
    match error {
        etcd_client::Error::GRpcStatus(status) => status.code(),
        _ => tonic::Code::Unavailable,
    }
}

fn timed_out() -> tonic::Code {
    tonic::Code::DeadlineExceeded
}

/// A raw, role-authorized etcd client used only by the fixture oracle.
pub struct RawClient {
    client: Client,
    expected_native: Option<u64>,
}

impl RawClient {
    async fn from_endpoint(endpoint: Endpoint) -> Result<Self, String> {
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
            .map_err(|_| "from_channel".to_owned())
        };
        let client = tokio::time::timeout(RAW_BUDGET, work)
            .await
            .map_err(|_| "connect timeout".to_owned())??;
        Ok(Self {
            client,
            expected_native: None,
        })
    }

    /// Connect with a specific client identity (or none).
    pub async fn connect(
        ca: &Path,
        identity: Option<(&Path, &Path)>,
        dns: &str,
        port: u16,
    ) -> Result<Self, String> {
        Self::from_endpoint(build_endpoint(ca, identity, dns, port)?).await
    }

    /// Bind the expected native cluster identity (cannot be changed once set).
    pub fn bind_native(&mut self, native: u64) {
        assert!(native != 0, "native id must be nonzero");
        match self.expected_native {
            None => self.expected_native = Some(native),
            Some(existing) => assert_eq!(existing, native, "native id cannot change"),
        }
    }

    /// Cluster status: `(native_id, version, revision)` with a valid header.
    pub async fn status(&mut self) -> Result<(u64, String, i64), String> {
        let expected = self.expected_native;
        let client = &mut self.client;
        let work = async {
            let response = client.status().await.map_err(|_| "status rpc".to_owned())?;
            let (native, revision) = checked_header(response.header(), expected)
                .map_err(|_| "status header".to_owned())?;
            let version = response.version().to_owned();
            Ok::<(u64, String, i64), String>((native, version, revision))
        };
        tokio::time::timeout(RAW_BUDGET, work)
            .await
            .map_err(|_| "status timeout".to_owned())?
    }

    /// One exact read; returns the response header and the (optional) record.
    pub async fn exact_with_header(
        &mut self,
        key: &[u8],
    ) -> Result<(u64, i64, Option<RawRecord>), tonic::Code> {
        let expected = self.expected_native;
        let options = GetOptions::new().with_limit(1);
        let work = async {
            let response = self
                .client
                .kv_client()
                .get(key.to_vec(), Some(options))
                .await
                .map_err(map_error)?;
            let (native, revision) = checked_header(response.header(), expected)?;
            let kvs = response.kvs();
            if kvs.len() > 1 || response.more() {
                return Err(tonic::Code::DataLoss);
            }
            match kvs.first() {
                None => Ok((native, revision, None)),
                Some(pair) => {
                    if pair.key() != key {
                        return Err(tonic::Code::DataLoss);
                    }
                    Ok((native, revision, Some(to_raw(pair, revision)?)))
                }
            }
        };
        tokio::time::timeout(RAW_BUDGET, work)
            .await
            .map_err(|_| timed_out())?
    }

    /// Exact read that surfaces authorization/transport failure as a code.
    pub async fn try_exact(&mut self, key: &[u8]) -> Result<Option<RawRecord>, tonic::Code> {
        Ok(self.exact_with_header(key).await?.2)
    }

    /// Exact read (panics on transport error).
    pub async fn exact(&mut self, key: &[u8]) -> Option<RawRecord> {
        self.try_exact(key).await.expect("raw exact read")
    }

    /// Bounded prefix snapshot taken from ONE actual Range response.
    pub async fn snapshot(&mut self, prefix: &[u8]) -> RawSnapshot {
        let expected = self.expected_native;
        let options = GetOptions::new().with_prefix().with_limit(256);
        let work = async {
            let response = self
                .client
                .kv_client()
                .get(prefix.to_vec(), Some(options))
                .await
                .map_err(map_error)?;
            let (native, revision) = checked_header(response.header(), expected)?;
            if response.more() {
                return Err(tonic::Code::DataLoss);
            }
            let kvs = response.kvs();
            if kvs.len() > 256 {
                return Err(tonic::Code::DataLoss);
            }
            let mut records = BTreeMap::new();
            let mut previous: Option<Vec<u8>> = None;
            for pair in kvs {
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
            .expect("raw snapshot watchdog")
            .expect("raw snapshot")
    }

    /// Put that surfaces authorization/transport failure as a typed code.
    pub async fn try_put(&mut self, key: &[u8], value: &[u8]) -> Result<(), tonic::Code> {
        let expected = self.expected_native;
        let work = async {
            let response = self
                .client
                .kv_client()
                .put(key.to_vec(), value.to_vec(), None)
                .await
                .map_err(map_error)?;
            checked_header(response.header(), expected)?;
            Ok(())
        };
        tokio::time::timeout(RAW_BUDGET, work)
            .await
            .map_err(|_| timed_out())?
    }

    /// Root-authorized raw put (setup / fault insertion only).
    pub async fn put(&mut self, key: &[u8], value: &[u8]) {
        self.try_put(key, value).await.expect("raw put");
    }

    /// Exact delete that requires exactly one deleted key and a valid header.
    pub async fn try_delete(&mut self, key: &[u8]) -> Result<(), tonic::Code> {
        let expected = self.expected_native;
        let work = async {
            let response = self
                .client
                .kv_client()
                .delete(key.to_vec(), None)
                .await
                .map_err(map_error)?;
            checked_header(response.header(), expected)?;
            if response.deleted() != 1 {
                return Err(tonic::Code::DataLoss);
            }
            Ok(())
        };
        tokio::time::timeout(RAW_BUDGET, work)
            .await
            .map_err(|_| timed_out())?
    }

    /// Root-authorized raw delete (fault insertion only).
    pub async fn delete(&mut self, key: &[u8]) {
        self.try_delete(key).await.expect("raw delete");
    }

    /// Root-authorized compaction with a valid header.
    pub async fn compact(&mut self, revision: i64) {
        let expected = self.expected_native;
        let work = async {
            let response = self
                .client
                .kv_client()
                .compact(revision, None)
                .await
                .map_err(map_error)?;
            checked_header(response.header(), expected)?;
            Ok::<(), tonic::Code>(())
        };
        tokio::time::timeout(RAW_BUDGET, work)
            .await
            .expect("raw compact watchdog")
            .expect("raw compact");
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
    {
        return Err(tonic::Code::DataLoss);
    }
    Ok(record)
}

// ---------------------------------------------------------------------------
// The owned etcd process fixture.
// ---------------------------------------------------------------------------

/// One isolated single-member etcd fixture.
pub struct EtcdFixture {
    pki: CatalogPki,
    data_dir: PathBuf,
    client_port: u16,
    peer_port: u16,
    token: String,
    child: Option<Child>,
    child_pid: Option<u32>,
    last_reaped_pid: Option<u32>,
    stderr_task: Option<JoinHandle<io::Result<(usize, bool)>>>,
    root: Option<RawClient>,
    native_id: u64,
    case: &'static str,
    fixture_ordinal: u32,
    run_ordinal: u32,
    /// Declared last so it is dropped after the child is killed.
    _dir: TempDir,
}

impl Drop for EtcdFixture {
    fn drop(&mut self) {
        // Best-effort cleanup only; a PASS requires explicit checked reaping.
        if let Some(mut child) = self.child.take() {
            let _ = child.start_kill();
        }
        if let Some(task) = self.stderr_task.take() {
            task.abort();
        }
    }
}

/// Best-effort cleanup of an owned child; never a success receipt.
async fn cleanup_owned_child(child: &mut Child) {
    if matches!(child.try_wait(), Ok(None)) {
        let _ = child.start_kill();
        let deadline = tokio::time::Instant::now() + SHUTDOWN_BUDGET;
        let _ = tokio::time::timeout_at(deadline, child.wait()).await;
    }
}

impl EtcdFixture {
    /// Start an empty fixture and provision its RBAC.
    pub async fn start(case: &'static str, ordinal: u32) -> Self {
        require_real();
        let _ = etcd_bin();
        let _ = etcdctl_bin();
        let dir = tempfile::tempdir().expect("fixture temp dir");
        let pki = super::pki::generate(dir.path());
        let data_dir = dir.path().join("data");
        std::fs::create_dir(&data_dir).expect("data dir");
        let token = format!("d02-{}", dir.path().file_name().unwrap().to_string_lossy());

        // Reserve BOTH ports simultaneously, then release immediately before spawn.
        let client_listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind client");
        let peer_listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind peer");
        let client_port = client_listener.local_addr().expect("client addr").port();
        let peer_port = peer_listener.local_addr().expect("peer addr").port();
        assert!(
            client_port != 0 && peer_port != 0 && client_port != peer_port,
            "distinct nonzero loopback ports"
        );

        let mut fixture = Self {
            pki,
            data_dir,
            client_port,
            peer_port,
            token,
            child: None,
            child_pid: None,
            last_reaped_pid: None,
            stderr_task: None,
            root: None,
            native_id: 0,
            case,
            fixture_ordinal: ordinal,
            run_ordinal: 1,
            _dir: dir,
        };
        drop(client_listener);
        drop(peer_listener);
        fixture.spawn().await;
        let (native_id, version) = fixture.probe_status().await;
        assert_eq!(version, ETCD_VERSION, "pinned etcd version");
        fixture.native_id = native_id;
        fixture.provision_rbac().await;
        fixture.verify_auth().await;
        fixture.root = Some(fixture.connect_root().await);
        fixture.assert_child_alive("before READY");
        fixture.assert_ready();
        fixture
    }

    fn spawning_args(&self) -> Vec<String> {
        vec![
            "--name=d02".to_owned(),
            format!("--data-dir={}", self.data_dir.display()),
            format!(
                "--listen-client-urls=https://127.0.0.1:{}",
                self.client_port
            ),
            format!(
                "--advertise-client-urls=https://127.0.0.1:{}",
                self.client_port
            ),
            format!("--listen-peer-urls=http://127.0.0.1:{}", self.peer_port),
            format!(
                "--initial-advertise-peer-urls=http://127.0.0.1:{}",
                self.peer_port
            ),
            format!("--initial-cluster=d02=http://127.0.0.1:{}", self.peer_port),
            "--initial-cluster-state=new".to_owned(),
            format!("--initial-cluster-token={}", self.token),
            format!("--cert-file={}", self.pki.server.cert.display()),
            format!("--key-file={}", self.pki.server.key.display()),
            format!("--trusted-ca-file={}", self.pki.ca.display()),
            "--client-cert-auth=true".to_owned(),
            "--auto-compaction-retention=0".to_owned(),
            "--max-request-bytes=1572864".to_owned(),
            "--max-txn-ops=128".to_owned(),
            "--log-level=warn".to_owned(),
        ]
    }

    async fn spawn(&mut self) {
        assert!(self.child.is_none(), "no prior owned child before spawn");
        assert!(self.child_pid.is_none(), "no prior child pid before spawn");
        assert!(
            self.stderr_task.is_none(),
            "no prior drain task before spawn"
        );
        let mut command = Command::new(etcd_bin());
        command
            .args(self.spawning_args())
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        strip_inherited_env(&mut command);
        let mut child = command.spawn().expect("spawn etcd");
        let pid = child.id().expect("child pid");
        assert!(pid > 0 && pid != std::process::id(), "owned distinct pid");
        self.child_pid = Some(pid);
        if let Some(stderr) = child.stderr.take() {
            self.stderr_task = Some(tokio::spawn(drain_bounded(stderr)));
        }
        self.child = Some(child);
    }

    /// Checked owned-child shutdown: signal, wait/reap under an absolute deadline,
    /// join the bounded drain, and require successful cleanup.
    async fn stop_owned(&mut self) {
        let mut child = match self.child.take() {
            Some(child) => child,
            None => panic!("owned live child missing at shutdown"),
        };
        let saved_pid = match self.child_pid {
            Some(pid) => pid,
            None => {
                cleanup_owned_child(&mut child).await;
                panic!("owned child pid missing at shutdown");
            }
        };
        let pid = match child.id() {
            Some(pid) => pid,
            None => {
                cleanup_owned_child(&mut child).await;
                panic!("owned child has no pid at shutdown");
            }
        };
        if pid != saved_pid || pid == 0 || pid == std::process::id() {
            cleanup_owned_child(&mut child).await;
            panic!("owned child pid mismatch at shutdown");
        }
        match child.try_wait() {
            Ok(None) => {}
            _ => {
                cleanup_owned_child(&mut child).await;
                panic!("owned child exited unexpectedly before shutdown");
            }
        }
        self.root = None;

        let deadline = tokio::time::Instant::now() + SHUTDOWN_BUDGET;
        if child.start_kill().is_err() {
            cleanup_owned_child(&mut child).await;
            panic!("owned child kill failed");
        }
        let status = match tokio::time::timeout_at(deadline, child.wait()).await {
            Ok(Ok(status)) => status,
            _ => {
                cleanup_owned_child(&mut child).await;
                panic!("owned child wait/reap failed");
            }
        };
        if status.success() {
            panic!("intentionally killed child reported natural success");
        }
        match child.try_wait() {
            Ok(Some(_)) => {}
            _ => panic!("owned child was not reaped after wait"),
        }

        let mut task = match self.stderr_task.take() {
            Some(task) => task,
            None => panic!("owned stderr drain task missing at shutdown"),
        };
        let drained = match tokio::time::timeout_at(deadline, &mut task).await {
            Ok(Ok(Ok(result))) => Ok(result),
            Ok(Ok(Err(_))) => Err("stderr drain io error"),
            Ok(Err(_)) => Err("stderr drain join error"),
            Err(_) => {
                task.abort();
                Err("stderr drain timeout")
            }
        };
        let (bytes, overflow) = match drained {
            Ok(result) => result,
            Err(reason) => panic!("{reason}"),
        };
        if overflow || bytes > MAX_CAPTURED_BYTES {
            panic!("bounded stderr overflow");
        }

        self.child_pid = None;
        self.last_reaped_pid = Some(pid);
    }

    fn endpoint(&self) -> String {
        format!("https://127.0.0.1:{}", self.client_port)
    }

    /// The fixture's explicit `https://ip:port` endpoint.
    pub fn endpoint_public(&self) -> String {
        self.endpoint()
    }

    /// The loopback client port (for raw negative-TLS matrix cases).
    pub fn native_port(&self) -> u16 {
        self.client_port
    }

    /// The fixture PKI.
    pub fn pki(&self) -> &CatalogPki {
        &self.pki
    }

    /// The validated native etcd cluster id.
    pub fn native_id(&self) -> u64 {
        self.native_id
    }

    /// The owned child pid (if live).
    pub fn child_pid(&self) -> Option<u32> {
        self.child_pid
    }

    fn child_alive(&mut self) -> bool {
        match self.child.as_mut() {
            Some(child) => matches!(child.try_wait(), Ok(None)),
            None => false,
        }
    }

    fn assert_child_alive(&mut self, phase: &str) {
        assert!(self.child_alive(), "owned child not alive {phase}");
    }

    async fn connect_root(&self) -> RawClient {
        let mut client = RawClient::connect(
            &self.pki.ca,
            Some((&self.pki.root.cert, &self.pki.root.key)),
            "localhost",
            self.client_port,
        )
        .await
        .expect("root raw client");
        client.bind_native(self.native_id);
        client
    }

    /// One absolute startup budget; each attempt validates Status AND an actual
    /// linearizable Range, and the child must be alive before and after.
    async fn probe_status(&mut self) -> (u64, String) {
        let deadline = tokio::time::Instant::now() + STARTUP_BUDGET;
        loop {
            self.assert_child_alive("before readiness attempt");
            let attempt = async {
                let mut client = RawClient::connect(
                    &self.pki.ca,
                    Some((&self.pki.root.cert, &self.pki.root.key)),
                    "localhost",
                    self.client_port,
                )
                .await
                .map_err(|_| "connect".to_owned())?;
                let (native, version, status_revision) = client.status().await?;
                client.bind_native(native);
                let (range_native, range_revision, _) = client
                    .exact_with_header(META_KEY)
                    .await
                    .map_err(|_| "readiness range".to_owned())?;
                if range_native != native || range_revision < status_revision {
                    return Err("readiness identity mismatch".to_owned());
                }
                Ok::<(u64, String), String>((native, version))
            };
            match tokio::time::timeout_at(deadline, attempt).await {
                Ok(Ok(result)) => {
                    self.assert_child_alive("after readiness response");
                    if tokio::time::Instant::now() < deadline {
                        return result;
                    }
                    panic!("etcd readiness exceeded the startup budget");
                }
                Ok(Err(_)) | Err(_) => {
                    if tokio::time::Instant::now() >= deadline {
                        panic!("etcd did not become healthy within the startup budget");
                    }
                    tokio::time::sleep(Duration::from_millis(100)).await;
                }
            }
        }
    }

    async fn etcdctl(&self, args: &[&str]) {
        let mut command = Command::new(etcdctl_bin());
        command
            .arg(format!("--endpoints={}", self.endpoint()))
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
        let mut out_task = tokio::spawn(drain_bounded(stdout));
        let mut err_task = tokio::spawn(drain_bounded(stderr));

        let work = async {
            let status = match tokio::time::timeout_at(deadline, child.wait()).await {
                Ok(Ok(status)) => status,
                _ => {
                    cleanup_owned_child(&mut child).await;
                    return Err("etcdctl wait failed");
                }
            };
            let out = match tokio::time::timeout_at(deadline, &mut out_task).await {
                Ok(Ok(Ok(result))) => result,
                _ => {
                    out_task.abort();
                    err_task.abort();
                    return Err("etcdctl stdout drain failed");
                }
            };
            let err = match tokio::time::timeout_at(deadline, &mut err_task).await {
                Ok(Ok(Ok(result))) => result,
                _ => {
                    err_task.abort();
                    return Err("etcdctl stderr drain failed");
                }
            };
            if out.1 || err.1 || out.0 > MAX_CAPTURED_BYTES || err.0 > MAX_CAPTURED_BYTES {
                return Err("bounded setup output overflow");
            }
            if !status.success() {
                return Err("etcdctl setup command failed");
            }
            Ok(())
        };
        if let Err(reason) = work.await {
            panic!("{reason}");
        }
    }

    async fn provision_rbac(&self) {
        for command in [
            vec!["user", "add", "root", "--no-password"],
            vec!["user", "grant-role", "root", "root"],
            vec!["role", "add", "d02-bootstrap-role"],
            vec![
                "role",
                "grant-permission",
                "d02-bootstrap-role",
                "--prefix=true",
                "readwrite",
                "/quervant/v1/",
            ],
            vec!["user", "add", "d02-bootstrap", "--no-password"],
            vec!["user", "grant-role", "d02-bootstrap", "d02-bootstrap-role"],
            vec!["role", "add", "d02-writer-role"],
            vec![
                "role",
                "grant-permission",
                "d02-writer-role",
                "--prefix=true",
                "readwrite",
                "/quervant/v1/catalog/",
            ],
            vec!["user", "add", "d02-writer", "--no-password"],
            vec!["user", "grant-role", "d02-writer", "d02-writer-role"],
            vec!["role", "add", "d02-reader-role"],
            vec![
                "role",
                "grant-permission",
                "d02-reader-role",
                "--prefix=true",
                "read",
                "/quervant/v1/catalog/",
            ],
            vec!["user", "add", "d02-reader", "--no-password"],
            vec!["user", "grant-role", "d02-reader", "d02-reader-role"],
            vec!["user", "add", "d02-outsider", "--no-password"],
            vec!["auth", "enable"],
        ] {
            self.etcdctl(&command).await;
        }
    }

    async fn verify_auth(&self) {
        let mut reader = self.raw_client(&self.pki.reader).await;
        assert!(
            reader.try_exact(META_KEY).await.is_ok(),
            "reader must be able to read the catalog prefix"
        );
        let mut outsider = self.raw_client(&self.pki.outsider).await;
        assert_eq!(
            outsider.try_exact(META_KEY).await,
            Err(tonic::Code::PermissionDenied),
            "outsider must be denied by real RBAC"
        );
    }

    fn assert_ready(&self) {
        let pid = self.child_pid.expect("ready child pid");
        assert!(
            pid > 0 && self.native_id > 0 && self.client_port > 0,
            "{} fixture {} invalid ready identity",
            self.case,
            self.fixture_ordinal
        );
        assert_eq!(self.child.as_ref().and_then(|child| child.id()), Some(pid));
        assert!(self.stderr_task.is_some());
        if self.run_ordinal > 1 {
            assert!(
                self.last_reaped_pid.is_some(),
                "restart requires prior reap"
            );
            assert_ne!(
                Some(pid),
                self.last_reaped_pid,
                "restart must use a new pid"
            );
        } else {
            assert!(self.last_reaped_pid.is_none());
        }
    }

    /// Root raw oracle accessor.
    pub fn root(&mut self) -> &mut RawClient {
        self.root.as_mut().expect("root raw client present")
    }

    /// A production client TLS material for `leaf`.
    pub fn tls(&self, leaf: &Leaf) -> ClientTlsMaterial {
        let ca = std::fs::read(&self.pki.ca).expect("read ca");
        ClientTlsMaterial::new(leaf.cert_pem(), leaf.key_pem(), ca, "localhost")
            .expect("client tls material")
    }

    /// A validated catalog configuration for `leaf`.
    pub fn config(&self, leaf: &Leaf) -> EtcdCatalogConfig {
        EtcdCatalogConfig::new(
            self.endpoint(),
            self.tls(leaf),
            cluster_id(),
            self.native_id,
        )
        .expect("catalog config")
    }

    /// A raw client authenticated as `leaf`, bound to this fixture's identity.
    pub async fn raw_client(&self, leaf: &Leaf) -> RawClient {
        let mut client = RawClient::connect(
            &self.pki.ca,
            Some((&leaf.cert, &leaf.key)),
            "localhost",
            self.client_port,
        )
        .await
        .expect("scoped raw client");
        client.bind_native(self.native_id);
        client
    }

    /// Abruptly kill the owned child and reap it (checked).
    pub async fn crash(&mut self) {
        self.stop_owned().await;
    }

    /// Restart on the same data directory, ports, identity and PKI.
    pub async fn restart(&mut self) {
        assert!(self.child.is_none(), "restart requires a reaped child");
        assert!(
            self.child_pid.is_none(),
            "restart requires a cleared child pid"
        );
        assert!(
            self.stderr_task.is_none(),
            "restart requires a joined drain task"
        );
        self.run_ordinal += 1;
        self.spawn().await;
        let (native_id, version) = self.probe_status().await;
        assert_eq!(version, ETCD_VERSION);
        assert_eq!(native_id, self.native_id, "native identity must persist");
        self.verify_auth().await;
        self.root = Some(self.connect_root().await);
        self.assert_child_alive("after restart READY");
        self.assert_ready();
    }

    /// Explicitly stop and reap the owned child (checked), before returning.
    pub async fn finish(self) {
        self.finish_after_runs(1).await;
    }

    pub async fn finish_after_restart(self) {
        self.finish_after_runs(2).await;
    }

    async fn finish_after_runs(mut self, expected_runs: u32) {
        assert_eq!(self.run_ordinal, expected_runs);
        self.stop_owned().await;
        assert!(self.child.is_none(), "finish requires no live child");
        assert!(self.child_pid.is_none(), "finish requires a cleared pid");
        assert!(
            self.last_reaped_pid.is_some(),
            "finish requires checked reaping"
        );
        assert!(
            self.stderr_task.is_none(),
            "finish requires a joined drain task"
        );
    }
}

const META_KEY: &[u8] = b"/quervant/v1/catalog/meta";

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
        // Keep draining to avoid pipe deadlock; content is discarded.
    }
}
