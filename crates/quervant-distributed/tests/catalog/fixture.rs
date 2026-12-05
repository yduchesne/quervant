//! Owned, isolated real etcd v3.6.17 process fixture for D02 (R01–R10).
//!
//! Every fixture owns a `TempDir`, its PKI, its data directory and two loopback
//! ports. It spawns the pinned release binary (path from
//! `QUERVANT_D02_ETCD_BIN`) with real mTLS, enables real etcd RBAC, and exposes
//! a production `EtcdCatalogConfig` per role. Raw `etcdctl` access is
//! root-authorized and used only for setup, inspection and deliberate fault
//! insertion — never by product operations.

#![allow(dead_code)]

use std::path::PathBuf;
use std::process::Stdio;
use std::time::Duration;

use tempfile::TempDir;
use tokio::process::{Child, Command};

use quervant_distributed::catalog::{ClusterId, EtcdCatalogConfig};
use quervant_distributed::rpc::ClientTlsMaterial;

use super::pki::{CatalogPki, Leaf};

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

/// One isolated single-member etcd fixture.
pub struct EtcdFixture {
    dir: TempDir,
    pki: CatalogPki,
    data_dir: PathBuf,
    client_port: u16,
    peer_port: u16,
    token: String,
    child: Option<Child>,
    native_id: u64,
    /// Committed revision at the most recent inspection.
    pub last_revision: i64,
}

fn strip_etcd_env(command: &mut Command) {
    // Remove inherited etcd/etcdctl configuration so nothing ambient leaks in.
    let keys: Vec<String> = std::env::vars()
        .map(|(key, _)| key)
        .filter(|key| key.starts_with("ETCD_") || key.starts_with("ETCDCTL_"))
        .collect();
    for key in keys {
        command.env_remove(key);
    }
}

impl EtcdFixture {
    /// Start an empty fixture and provision its RBAC.
    pub async fn start() -> Self {
        require_real();
        let dir = tempfile::tempdir().expect("fixture temp dir");
        let pki = super::pki::generate(dir.path());
        let data_dir = dir.path().join("data");
        std::fs::create_dir(&data_dir).expect("data dir");
        let token = format!("d02-{}", dir.path().file_name().unwrap().to_string_lossy());
        let mut fixture = Self {
            dir,
            pki,
            data_dir,
            client_port: free_port(),
            peer_port: free_port(),
            token,
            child: None,
            native_id: 0,
            last_revision: 0,
        };
        fixture.spawn().await;
        fixture.provision_rbac().await;
        fixture.native_id = fixture.read_native_id().await;
        assert!(
            fixture.native_id != 0,
            "native etcd cluster id must be nonzero"
        );
        fixture
    }

    async fn spawn(&mut self) {
        let mut command = Command::new(etcd_bin());
        command
            .arg("--name=d02")
            .arg(format!("--data-dir={}", self.data_dir.display()))
            .arg(format!(
                "--listen-client-urls=https://127.0.0.1:{}",
                self.client_port
            ))
            .arg(format!(
                "--advertise-client-urls=https://127.0.0.1:{}",
                self.client_port
            ))
            .arg(format!(
                "--listen-peer-urls=http://127.0.0.1:{}",
                self.peer_port
            ))
            .arg(format!(
                "--initial-advertise-peer-urls=http://127.0.0.1:{}",
                self.peer_port
            ))
            .arg(format!(
                "--initial-cluster=d02=http://127.0.0.1:{}",
                self.peer_port
            ))
            .arg("--initial-cluster-state=new")
            .arg(format!("--initial-cluster-token={}", self.token))
            .arg(format!("--cert-file={}", self.pki.server.cert.display()))
            .arg(format!("--key-file={}", self.pki.server.key.display()))
            .arg(format!("--trusted-ca-file={}", self.pki.ca.display()))
            .arg("--client-cert-auth=true")
            .arg("--auto-compaction-retention=0")
            .arg("--max-request-bytes=1572864")
            .arg("--max-txn-ops=128")
            .arg("--log-level=warn")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .kill_on_drop(true);
        strip_etcd_env(&mut command);
        let child = command.spawn().expect("spawn etcd");
        self.child = Some(child);
    }

    fn endpoint(&self) -> String {
        format!("https://127.0.0.1:{}", self.client_port)
    }

    /// The fixture's explicit `https://ip:port` endpoint.
    pub fn endpoint_public(&self) -> String {
        self.endpoint()
    }

    /// Run one root-authorized `etcdctl` command and return stdout.
    pub fn etcdctl_root(&self, args: &[&str]) -> String {
        self.etcdctl(&self.pki.root, args)
    }

    /// Run one `etcdctl` command as `leaf`; panics on nonzero exit.
    pub fn etcdctl(&self, leaf: &Leaf, args: &[&str]) -> String {
        let output = self.try_etcdctl(leaf, args).expect("etcdctl ran");
        assert!(
            output.status.success(),
            "etcdctl {:?} failed: {}",
            args,
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8_lossy(&output.stdout).into_owned()
    }

    /// Run one `etcdctl` command as `leaf`, returning its raw result.
    pub fn try_etcdctl(&self, leaf: &Leaf, args: &[&str]) -> std::io::Result<std::process::Output> {
        let mut command = std::process::Command::new(etcdctl_bin());
        command
            .arg(format!("--endpoints={}", self.endpoint()))
            .arg(format!("--cacert={}", self.pki.ca.display()))
            .arg(format!("--cert={}", leaf.cert.display()))
            .arg(format!("--key={}", leaf.key.display()))
            .arg("--dial-timeout=3s")
            .arg("--command-timeout=5s");
        command.args(args);
        strip_etcd_env_std(&mut command);
        command.output()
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
            self.etcdctl_root(&command);
        }
    }

    async fn wait_healthy(&self) {
        let started = std::time::Instant::now();
        loop {
            if self
                .try_etcdctl(&self.pki.root, &["endpoint", "health"])
                .is_ok_and(|output| output.status.success())
            {
                return;
            }
            assert!(
                started.elapsed() < Duration::from_secs(20),
                "etcd did not become healthy within 20s"
            );
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }

    async fn read_native_id(&self) -> u64 {
        self.wait_healthy().await;
        let output = self.etcdctl_root(&["endpoint", "status", "--write-out=json"]);
        let needle = "\"cluster_id\":";
        let start = output.find(needle).expect("cluster_id in status") + needle.len();
        let digits: String = output[start..]
            .chars()
            .take_while(char::is_ascii_digit)
            .collect();
        digits.parse().expect("numeric cluster id")
    }

    /// The validated native etcd cluster id observed from root status.
    pub fn native_id(&self) -> u64 {
        self.native_id
    }

    /// The fixture PKI.
    pub fn pki(&self) -> &CatalogPki {
        &self.pki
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

    /// Abruptly kill the owned child and reap it.
    pub async fn crash(&mut self) {
        if let Some(mut child) = self.child.take() {
            let _ = child.start_kill();
            let _ = tokio::time::timeout(Duration::from_secs(8), child.wait()).await;
        }
    }

    /// Restart on the same data directory, ports, identity and PKI.
    pub async fn restart(&mut self) {
        self.spawn().await;
        let native_id = self.read_native_id().await;
        assert_eq!(native_id, self.native_id, "native identity must persist");
    }

    /// The exact value bytes of one key (base64-decoded from JSON), if present.
    pub fn raw_value(&mut self, key: &str) -> Option<Vec<u8>> {
        let output = self.etcdctl_root(&["get", key, "--write-out=json"]);
        let needle = "\"value\":\"";
        let start = output.find(needle)? + needle.len();
        let end = start + output[start..].find('"')?;
        base64_decode(&output[start..end])
    }

    /// All live keys under `prefix`, ascending.
    pub fn raw_keys(&mut self, prefix: &str) -> Vec<String> {
        let output = self.etcdctl_root(&["get", prefix, "--prefix", "--keys-only"]);
        output
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty())
            .map(str::to_owned)
            .collect()
    }

    /// Root-authorized out-of-band write (setup / fault insertion only).
    pub fn raw_put(&mut self, key: &str, value: &str) {
        self.etcdctl_root(&["put", key, value]);
    }

    /// Root-authorized out-of-band delete (fault insertion only).
    pub fn raw_delete(&mut self, key: &str) {
        self.etcdctl_root(&["del", key]);
    }

    /// Root-authorized compaction to `revision`.
    pub fn compact(&mut self, revision: i64) {
        self.etcdctl_root(&["compact", &revision.to_string()]);
    }

    /// The current committed revision.
    pub fn current_revision(&mut self) -> i64 {
        let output = self.etcdctl_root(&["endpoint", "status", "--write-out=json"]);
        let needle = "\"revision\":";
        let start = output.find(needle).expect("revision in status") + needle.len();
        let digits: String = output[start..]
            .chars()
            .take_while(char::is_ascii_digit)
            .collect();
        let revision = digits.parse().expect("numeric revision");
        self.last_revision = revision;
        revision
    }

    /// Path of the fixture root (for evidence only).
    pub fn dir(&self) -> &std::path::Path {
        self.dir.path()
    }
}

fn strip_etcd_env_std(command: &mut std::process::Command) {
    let keys: Vec<String> = std::env::vars()
        .map(|(key, _)| key)
        .filter(|key| key.starts_with("ETCD_") || key.starts_with("ETCDCTL_"))
        .collect();
    for key in keys {
        command.env_remove(key);
    }
}

/// Minimal standard base64 decoder (encoding only; not cryptography).
fn base64_decode(text: &str) -> Option<Vec<u8>> {
    fn value(byte: u8) -> Option<u8> {
        match byte {
            b'A'..=b'Z' => Some(byte - b'A'),
            b'a'..=b'z' => Some(byte - b'a' + 26),
            b'0'..=b'9' => Some(byte - b'0' + 52),
            b'+' => Some(62),
            b'/' => Some(63),
            _ => None,
        }
    }
    let mut out = Vec::new();
    let mut buffer = 0u32;
    let mut bits = 0u32;
    for byte in text.bytes() {
        if byte == b'=' {
            break;
        }
        let value = value(byte)?;
        buffer = (buffer << 6) | u32::from(value);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push(u8::try_from((buffer >> bits) & 0xff).ok()?);
        }
    }
    Some(out)
}
