//! Owned, isolated real etcd v3.6.17 process fixture for D02 (R01–R10).
//!
//! Every fixture owns a `TempDir`, its PKI, its data directory and two distinct
//! loopback ports. It spawns the pinned release binary (path from
//! `QUERVANT_D02_ETCD_BIN`) with real mTLS, enables real etcd RBAC, and exposes
//! a production `EtcdCatalogConfig` per role.
//!
//! A direct `etcd-client` raw client is the **independent** MVCC oracle: it is
//! used only for setup, inspection and deliberate fault insertion, never by
//! product operations, and it reuses the same pinned transport. All process and
//! subprocess work is async and bounded; every owned child is reaped.

use std::collections::BTreeMap;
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
/// Bounded retained stderr per owned child.
const MAX_CAPTURED_BYTES: usize = 128 * 1024;

/// The fixed logical cluster identity used by the R cases.
pub fn cluster_id() -> ClusterId {
    ClusterId::from_bytes([0x21; 16]).expect("nonzero cluster id")
}

fn etcd_bin() -> PathBuf {
    PathBuf::from(
        std::env::var("QUERVANT_D02_ETCD_BIN")
            .expect("QUERVANT_D02_ETCD_BIN must point at the pinned etcd binary"),
    )
}

fn etcdctl_bin() -> PathBuf {
    PathBuf::from(
        std::env::var("QUERVANT_D02_ETCDCTL_BIN")
            .expect("QUERVANT_D02_ETCDCTL_BIN must point at the pinned etcdctl binary"),
    )
}

/// Assert the caller explicitly opted into running the real suite.
pub fn require_real() {
    assert_eq!(
        std::env::var("QUERVANT_D02_REAL_ETCD").as_deref(),
        Ok("1"),
        "real etcd suite must be selected explicitly (QUERVANT_D02_REAL_ETCD=1)"
    );
}

fn free_port() -> u16 {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind ephemeral");
    listener.local_addr().expect("local addr").port()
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

/// A bounded, sorted snapshot of one key prefix.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RawSnapshot {
    pub revision: i64,
    pub native_id: u64,
    pub records: BTreeMap<Vec<u8>, RawRecord>,
}

fn build_channel(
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
    Endpoint::from_shared(format!("https://127.0.0.1:{port}"))
        .map_err(|_| "endpoint".to_owned())?
        .tls_config(tls)
        .map_err(|_| "tls config".to_owned())
        .map(|endpoint| {
            endpoint
                .connect_timeout(Duration::from_secs(3))
                .timeout(Duration::from_secs(5))
        })
}

/// A raw, role-authorized etcd client used only by the fixture oracle.
pub struct RawClient {
    client: Client,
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
        Ok(Self { client })
    }

    /// Connect with a specific client identity (or none).
    pub async fn connect(
        ca: &Path,
        identity: Option<(&Path, &Path)>,
        dns: &str,
        port: u16,
    ) -> Result<Self, String> {
        Self::from_endpoint(build_channel(ca, identity, dns, port)?).await
    }

    /// Cluster status: `(native_id, version, revision)`.
    pub async fn status(&mut self) -> Result<(u64, String, i64), String> {
        let work = self.client.status();
        let response = tokio::time::timeout(RAW_BUDGET, work)
            .await
            .map_err(|_| "status timeout".to_owned())?
            .map_err(|_| "status".to_owned())?;
        let header = response.header().ok_or("status header")?;
        Ok((
            header.cluster_id(),
            response.version().to_owned(),
            header.revision(),
        ))
    }

    async fn header(&mut self) -> Result<(u64, i64), String> {
        let (native, _version, revision) = self.status().await?;
        Ok((native, revision))
    }

    /// Exact read; distinct transport/authorization failures surface as a code.
    pub async fn try_exact(&mut self, key: &[u8]) -> Result<Option<RawRecord>, tonic::Code> {
        let options = GetOptions::new().with_limit(1);
        let response = self
            .client
            .kv_client()
            .get(key.to_vec(), Some(options))
            .await
            .map_err(|error| match error {
                etcd_client::Error::GRpcStatus(status) => status.code(),
                _ => tonic::Code::Unavailable,
            })?;
        Ok(response.kvs().first().map(to_raw))
    }

    /// Exact read (panics on transport error).
    pub async fn exact(&mut self, key: &[u8]) -> Option<RawRecord> {
        self.try_exact(key).await.expect("raw exact read")
    }

    /// Bounded prefix snapshot (requires the whole prefix to fit the limit).
    pub async fn snapshot(&mut self, prefix: &[u8]) -> RawSnapshot {
        let (native_id, revision) = self.header().await.expect("raw status");
        let options = GetOptions::new().with_prefix().with_limit(256);
        let response = self
            .client
            .kv_client()
            .get(prefix.to_vec(), Some(options))
            .await
            .expect("raw prefix read");
        assert!(
            !response.more(),
            "prefix snapshot exceeded the bounded limit"
        );
        let mut records = BTreeMap::new();
        let mut previous: Option<Vec<u8>> = None;
        for pair in response.kvs() {
            let record = to_raw(pair);
            assert!(record.create_revision > 0 && record.version > 0);
            assert!(
                previous
                    .as_deref()
                    .is_none_or(|prev| prev < record.key.as_slice())
            );
            previous = Some(record.key.clone());
            records.insert(record.key.clone(), record);
        }
        RawSnapshot {
            revision,
            native_id,
            records,
        }
    }

    /// Put that surfaces authorization/transport failure as a typed code.
    pub async fn try_put(&mut self, key: &[u8], value: &[u8]) -> Result<(), tonic::Code> {
        self.client
            .kv_client()
            .put(key.to_vec(), value.to_vec(), None)
            .await
            .map(|_| ())
            .map_err(|error| match error {
                etcd_client::Error::GRpcStatus(status) => status.code(),
                _ => tonic::Code::Unavailable,
            })
    }

    /// Root-authorized raw put (setup / fault insertion only).
    pub async fn put(&mut self, key: &[u8], value: &[u8]) {
        self.client
            .kv_client()
            .put(key.to_vec(), value.to_vec(), None)
            .await
            .expect("raw put");
    }

    /// Root-authorized raw delete (fault insertion only).
    pub async fn delete(&mut self, key: &[u8]) {
        self.client
            .kv_client()
            .delete(key.to_vec(), None)
            .await
            .expect("raw delete");
    }

    /// Root-authorized compaction.
    pub async fn compact(&mut self, revision: i64) {
        self.client
            .kv_client()
            .compact(revision, None)
            .await
            .expect("raw compact");
    }
}

fn to_raw(pair: &etcd_client::KeyValue) -> RawRecord {
    RawRecord {
        key: pair.key().to_vec(),
        value: pair.value().to_vec(),
        create_revision: pair.create_revision(),
        mod_revision: pair.mod_revision(),
        version: pair.version(),
        lease: pair.lease(),
    }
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
    stderr_task: Option<JoinHandle<(usize, bool)>>,
    root: Option<RawClient>,
    native_id: u64,
    case: &'static str,
    fixture_ordinal: u32,
    run_ordinal: u32,
    /// Owned temporary directory; declared last so it is dropped after the
    /// child is killed.
    _dir: TempDir,
}

impl Drop for EtcdFixture {
    fn drop(&mut self) {
        // Best-effort cleanup only; a PASS requires explicit `finish`.
        if let Some(mut child) = self.child.take() {
            let _ = child.start_kill();
        }
        if let Some(task) = self.stderr_task.take() {
            task.abort();
        }
    }
}

impl EtcdFixture {
    /// Start an empty fixture and provision its RBAC.
    pub async fn start(case: &'static str, ordinal: u32) -> Self {
        require_real();
        let dir = tempfile::tempdir().expect("fixture temp dir");
        let pki = super::pki::generate(dir.path());
        let data_dir = dir.path().join("data");
        std::fs::create_dir(&data_dir).expect("data dir");
        let token = format!("d02-{}", dir.path().file_name().unwrap().to_string_lossy());
        let mut fixture = Self {
            pki,
            data_dir,
            client_port: free_port(),
            peer_port: free_port(),
            token,
            child: None,
            child_pid: None,
            stderr_task: None,
            root: None,
            native_id: 0,
            case,
            fixture_ordinal: ordinal,
            run_ordinal: 1,
            _dir: dir,
        };
        fixture.spawn().await;
        let (native_id, version) = fixture.probe_status().await;
        assert_eq!(version, ETCD_VERSION, "pinned etcd version");
        fixture.native_id = native_id;
        fixture.provision_rbac().await;
        fixture.verify_auth().await;
        fixture.root = Some(fixture.connect_root().await);
        fixture.emit_ready();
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

    async fn connect_root(&self) -> RawClient {
        RawClient::connect(
            &self.pki.ca,
            Some((&self.pki.root.cert, &self.pki.root.key)),
            "localhost",
            self.client_port,
        )
        .await
        .expect("root raw client")
    }

    async fn probe_status(&mut self) -> (u64, String) {
        let started = std::time::Instant::now();
        loop {
            assert!(
                self.child_alive(),
                "owned etcd exited before becoming ready"
            );
            let attempt = RawClient::connect(
                &self.pki.ca,
                Some((&self.pki.root.cert, &self.pki.root.key)),
                "localhost",
                self.client_port,
            )
            .await;
            if let Ok(mut client) = attempt
                && let Ok((native, version, revision)) = client.status().await
            {
                assert!(native != 0 && revision > 0, "valid status identity");
                return (native, version);
            }
            assert!(
                started.elapsed() < STARTUP_BUDGET,
                "etcd did not become healthy within the bounded startup budget"
            );
            tokio::time::sleep(Duration::from_millis(100)).await;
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
        let mut child = command.spawn().expect("spawn etcdctl");
        let stdout = child.stdout.take().expect("stdout");
        let stderr = child.stderr.take().expect("stderr");
        let out_task = tokio::spawn(drain_bounded(stdout));
        let err_task = tokio::spawn(drain_bounded(stderr));
        let work = async {
            let status = child.wait().await.expect("etcdctl wait");
            let (out_bytes, out_overflow) = out_task.await.expect("stdout drain");
            let (err_bytes, err_overflow) = err_task.await.expect("stderr drain");
            (status, out_bytes, out_overflow, err_bytes, err_overflow)
        };
        let (status, _out, out_overflow, _err, err_overflow) =
            tokio::time::timeout(SUBPROCESS_BUDGET, work)
                .await
                .expect("etcdctl bounded watchdog");
        assert!(!out_overflow && !err_overflow, "bounded setup output");
        assert!(status.success(), "etcdctl {args:?} failed");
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
        // Reader may read the catalog prefix; the outsider is denied.
        let mut reader = RawClient::connect(
            &self.pki.ca,
            Some((&self.pki.reader.cert, &self.pki.reader.key)),
            "localhost",
            self.client_port,
        )
        .await
        .expect("reader raw client");
        assert!(
            reader.try_exact(b"/quervant/v1/catalog/meta").await.is_ok(),
            "reader must be able to read the catalog prefix"
        );
        let mut outsider = RawClient::connect(
            &self.pki.ca,
            Some((&self.pki.outsider.cert, &self.pki.outsider.key)),
            "localhost",
            self.client_port,
        )
        .await
        .expect("outsider TLS connects");
        assert_eq!(
            outsider.try_exact(b"/quervant/v1/catalog/meta").await,
            Err(tonic::Code::PermissionDenied),
            "outsider must be denied by real RBAC"
        );
    }

    fn emit_ready(&self) {
        println!(
            "\nD02_CHILD_READY case={} fixture={} run={} pid={} native={} port={} version={}",
            self.case,
            self.fixture_ordinal,
            self.run_ordinal,
            self.child_pid.unwrap_or(0),
            self.native_id,
            self.client_port,
            ETCD_VERSION
        );
    }

    fn emit_reap(&self, pid: u32) {
        println!(
            "\nD02_CHILD_REAP case={} fixture={} run={} pid={} native={}",
            self.case, self.fixture_ordinal, self.run_ordinal, pid, self.native_id
        );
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

    /// A raw client authenticated as `leaf`.
    pub async fn raw_client(&self, leaf: &Leaf) -> RawClient {
        RawClient::connect(
            &self.pki.ca,
            Some((&leaf.cert, &leaf.key)),
            "localhost",
            self.client_port,
        )
        .await
        .expect("scoped raw client")
    }

    /// Abruptly kill the owned child and reap it.
    pub async fn crash(&mut self) {
        let mut child = self.child.take().expect("owned live child");
        let pid = child.id().expect("owned pid");
        assert_eq!(Some(pid), self.child_pid);
        child.start_kill().expect("signal owned child");
        let status = tokio::time::timeout(Duration::from_secs(8), child.wait())
            .await
            .expect("reap watchdog")
            .expect("wait child");
        assert!(
            !status.success(),
            "an intentionally killed child must not report natural success"
        );
        if let Some(task) = self.stderr_task.take() {
            let (bytes, overflow) = tokio::time::timeout(Duration::from_secs(8), task)
                .await
                .expect("stderr drain watchdog")
                .expect("stderr drain");
            assert!(!overflow, "bounded stderr overflow");
            assert!(bytes <= MAX_CAPTURED_BYTES);
        }
        self.root = None;
        self.emit_reap(pid);
    }

    /// Restart on the same data directory, ports, identity and PKI.
    pub async fn restart(&mut self) {
        self.run_ordinal += 1;
        self.spawn().await;
        let (native_id, version) = self.probe_status().await;
        assert_eq!(version, ETCD_VERSION);
        assert_eq!(native_id, self.native_id, "native identity must persist");
        // Auth survives a restart; verify before handing the fixture back.
        self.verify_auth().await;
        self.root = Some(self.connect_root().await);
        self.emit_ready();
    }

    /// Explicitly stop and reap the owned child, then report success.
    pub async fn finish(mut self) {
        if let Some(mut child) = self.child.take() {
            let pid = child.id().expect("owned pid");
            let _ = child.start_kill();
            let _ = tokio::time::timeout(Duration::from_secs(8), child.wait()).await;
            if let Some(task) = self.stderr_task.take() {
                let _ = tokio::time::timeout(Duration::from_secs(8), task).await;
            }
            self.emit_reap(pid);
        }
    }

    /// The literal parent case identifier for this fixture.
    pub fn case_name(&self) -> &'static str {
        self.case
    }
}

/// Emit the per-parent acceptance marker (only after every subfixture reaped).
pub fn emit_parent_pass(case: &str) {
    println!("\nD02_REAL_PASS case={case}");
}

async fn drain_bounded<R>(mut reader: R) -> (usize, bool)
where
    R: tokio::io::AsyncRead + Unpin,
{
    use tokio::io::AsyncReadExt;
    let mut retained = 0usize;
    let mut overflow = false;
    let mut buffer = [0u8; 8192];
    loop {
        match reader.read(&mut buffer).await {
            Ok(0) => break,
            Ok(read) => {
                if retained + read > MAX_CAPTURED_BYTES {
                    overflow = true;
                } else {
                    retained += read;
                }
                // Keep draining to avoid pipe deadlock; content is discarded.
            }
            Err(_) => break,
        }
    }
    (retained, overflow)
}
