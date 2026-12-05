//! Deterministic child-process control for the real cross-process tests.
//!
//! The parent spawns the very same test executable with the single ignored child
//! entry point, speaks a tiny line protocol over pipes, and always reaps the
//! child. No fixed ports, no startup sleeps and no ambient credentials.

use std::net::SocketAddr;
use std::process::Stdio;
use std::time::Duration;

use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader, BufWriter};
use tokio::process::{Child, ChildStdin, ChildStdout, Command};
use tokio::task::JoinHandle;

use super::fixtures::{ChildFixture, ChildLimits, ENV_CHILD_DIR, ENV_SERVER_VARIANT, VARIANT_OK};

/// Watchdog for child readiness.
pub const READY_TIMEOUT: Duration = Duration::from_secs(20);
/// Watchdog for a child's clean shutdown.
pub const STOP_TIMEOUT: Duration = Duration::from_secs(8);
/// Maximum bytes retained from either output stream.
pub const MAX_CAPTURED_BYTES: usize = 256 * 1024;
/// Maximum accepted length of a single protocol line.
const MAX_LINE_BYTES: usize = 65_536;

/// The parsed `D01_STATS` payload.
#[derive(Clone, Debug, Default)]
pub struct Snapshot {
    fields: Vec<(String, u64)>,
}

impl Snapshot {
    fn parse(line: &str) -> Self {
        let mut fields = Vec::new();
        for token in line.split_whitespace().skip(1) {
            if let Some((key, value)) = token.split_once('=')
                && let Ok(value) = value.parse::<u64>()
            {
                fields.push((key.to_owned(), value));
            }
        }
        Self { fields }
    }

    /// Returns one counter value, or zero when absent.
    pub fn get(&self, key: &str) -> u64 {
        self.fields
            .iter()
            .find(|(name, _)| name == key)
            .map_or(0, |(_, value)| *value)
    }

    /// Returns the raw keys, for diagnostics.
    pub fn keys(&self) -> Vec<&str> {
        self.fields.iter().map(|(name, _)| name.as_str()).collect()
    }
}

/// Extracts a sentinel payload, tolerating libtest's progress prefix.
fn sentinel<'a>(line: &'a str, tag: &str) -> Option<&'a str> {
    line.find(tag).map(|index| &line[index + tag.len()..])
}

struct LineReader {
    reader: BufReader<ChildStdout>,
    scratch: Vec<u8>,
}

impl LineReader {
    async fn next_line(&mut self) -> Option<String> {
        self.scratch.clear();
        loop {
            let read = self
                .reader
                .read_until(b'\n', &mut self.scratch)
                .await
                .ok()?;
            if read == 0 {
                return None;
            }
            if self.scratch.len() > MAX_LINE_BYTES {
                return None;
            }
            let line = String::from_utf8_lossy(&self.scratch)
                .trim_end_matches('\n')
                .trim_end_matches('\r')
                .to_owned();
            if !line.is_empty() {
                return Some(line);
            }
        }
    }
}

/// A reaped-on-drop child server process.
pub struct ChildServer {
    child: Child,
    stdin: BufWriter<ChildStdin>,
    stdout: LineReader,
    stderr_task: Option<JoinHandle<Vec<u8>>>,
    /// The actual OS-assigned port the child reported.
    pub port: u16,
    /// The child's real process id.
    pub pid: u32,
    /// Every protocol line observed so far (bounded).
    transcript: Vec<String>,
}

impl ChildServer {
    /// Spawns the child and waits for its validated readiness line.
    pub async fn spawn(fixture: &ChildFixture, limits: ChildLimits, variant: &str) -> Self {
        let exe = std::env::current_exe().expect("current test executable");
        let mut command = Command::new(exe);
        command
            .args([
                "--exact",
                "d01_child_server",
                "--ignored",
                "--nocapture",
                "--test-threads=1",
            ])
            .env(ENV_CHILD_DIR, fixture.path())
            .env(ENV_SERVER_VARIANT, variant)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        for (key, value) in limits.env_pairs() {
            command.env(key, value);
        }

        let mut child = command.spawn().expect("spawn child server");
        let pid = child.id().expect("child pid");
        let child_stdin = child.stdin.take().expect("child stdin");
        let child_stdout = child.stdout.take().expect("child stdout");
        let mut child_stderr = child.stderr.take().expect("child stderr");

        let stderr_task = tokio::spawn(async move {
            let mut captured = Vec::new();
            let mut chunk = vec![0u8; 8 * 1024];
            loop {
                use tokio::io::AsyncReadExt;
                match child_stderr.read(&mut chunk).await {
                    Ok(0) | Err(_) => break,
                    Ok(read) => {
                        if captured.len() < MAX_CAPTURED_BYTES {
                            let remaining = MAX_CAPTURED_BYTES - captured.len();
                            let take = remaining.min(read);
                            captured.extend_from_slice(&chunk[..take]);
                        }
                    }
                }
            }
            captured
        });

        let mut server = Self {
            child,
            stdin: BufWriter::new(child_stdin),
            stdout: LineReader {
                reader: BufReader::new(child_stdout),
                scratch: Vec::new(),
            },
            stderr_task: Some(stderr_task),
            port: 0,
            pid,
            transcript: Vec::new(),
        };

        let readiness = tokio::time::timeout(READY_TIMEOUT, server.await_ready()).await;
        match readiness {
            Ok(Ok(())) => server,
            Ok(Err(reason)) => {
                server
                    .diagnostics("child failed to become ready", reason)
                    .await
            }
            Err(_) => {
                server
                    .diagnostics("child did not report readiness", "timeout".to_owned())
                    .await
            }
        }
    }

    async fn diagnostics(&mut self, context: &str, reason: String) -> ! {
        let _ = self.child.start_kill();
        let _ = self.child.wait().await;
        let stderr = match self.stderr_task.take() {
            Some(task) => task.await.unwrap_or_default(),
            None => Vec::new(),
        };
        panic!(
            "{context}: {reason}\nstdout transcript:\n{}\nstderr:\n{}",
            self.transcript.join("\n"),
            String::from_utf8_lossy(&stderr)
        );
    }

    async fn await_ready(&mut self) -> Result<(), String> {
        for _ in 0..500 {
            let Some(line) = self.stdout.next_line().await else {
                return Err("stdout closed before readiness".to_owned());
            };
            self.transcript.push(line.clone());
            if let Some(rest) = sentinel(&line, "D01_READY ") {
                let mut pid = 0u32;
                let mut port = 0u16;
                for token in rest.split_whitespace() {
                    if let Some(value) = token.strip_prefix("pid=") {
                        pid = value.parse().map_err(|_| "bad pid")?;
                    }
                    if let Some(value) = token.strip_prefix("port=") {
                        port = value.parse().map_err(|_| "bad port")?;
                    }
                }
                if pid == 0 || pid == std::process::id() {
                    return Err("readiness pid must be a distinct live pid".to_owned());
                }
                if port == 0 {
                    return Err("readiness port must be non-zero".to_owned());
                }
                self.pid = pid;
                self.port = port;
                return Ok(());
            }
        }
        Err("readiness sentinel not observed".to_owned())
    }

    /// Returns the socket address to connect to.
    pub fn addr(&self) -> SocketAddr {
        SocketAddr::from(([127, 0, 0, 1], self.port))
    }

    /// Sends `SNAPSHOT` and returns the parsed counters.
    pub async fn snapshot(&mut self) -> Snapshot {
        self.stdin
            .write_all(b"SNAPSHOT\n")
            .await
            .expect("write snapshot");
        self.stdin.flush().await.expect("flush snapshot");
        for _ in 0..500 {
            let Some(line) = self.stdout.next_line().await else {
                panic!("stdout closed before stats");
            };
            self.transcript.push(line.clone());
            if line.contains("D01_STATS ") {
                return Snapshot::parse(&line);
            }
        }
        panic!("no stats sentinel observed");
    }

    /// Sends `STOP`, awaits the drain report and reaps the child.
    pub async fn stop(mut self) -> Snapshot {
        self.stop_inner().await.0
    }

    /// Sends `STOP`, reaps the child and returns the bounded stderr text.
    pub async fn stop_with_stderr(mut self) -> (Snapshot, String) {
        self.stop_inner().await
    }

    async fn stop_inner(&mut self) -> (Snapshot, String) {
        self.stdin.write_all(b"STOP\n").await.expect("write stop");
        self.stdin.flush().await.expect("flush stop");
        let mut stopped = None;
        for _ in 0..500 {
            let Some(line) = self.stdout.next_line().await else {
                break;
            };
            self.transcript.push(line.clone());
            if line.contains("D01_STOPPED ") {
                stopped = Some(Snapshot::parse(&line));
                break;
            }
        }
        let stopped = stopped.expect("D01_STOPPED sentinel");
        let status = tokio::time::timeout(STOP_TIMEOUT, self.child.wait())
            .await
            .expect("child must exit within the drain bound")
            .expect("child wait");
        assert!(status.success(), "child must exit successfully: {status:?}");
        let stderr = match self.stderr_task.take() {
            Some(task) => task.await.unwrap_or_default(),
            None => Vec::new(),
        };
        (stopped, String::from_utf8_lossy(&stderr).into_owned())
    }

    /// Kills the child immediately and reaps it.
    pub async fn kill(mut self) -> u32 {
        let pid = self.pid;
        let _ = self.child.start_kill();
        let status = tokio::time::timeout(STOP_TIMEOUT, self.child.wait())
            .await
            .expect("killed child must be reapable")
            .expect("child wait");
        assert!(
            !status.success(),
            "an intentionally killed child must not exit cleanly"
        );
        pid
    }

    /// Returns the bounded captured stderr text.
    pub async fn stderr(mut self) -> String {
        match self.stderr_task.take() {
            Some(task) => {
                let bytes = task.await.unwrap_or_default();
                String::from_utf8_lossy(&bytes).into_owned()
            }
            None => String::new(),
        }
    }

    /// Returns every protocol line observed so far.
    pub fn transcript(&self) -> &[String] {
        &self.transcript
    }
}

impl Drop for ChildServer {
    fn drop(&mut self) {
        // `kill_on_drop(true)` reaps the process even on panic/unwind.
        let _ = self.child.start_kill();
    }
}

/// Builds a raw generated-client channel with explicit trust roots.
///
/// Used for wire-conformance cases where the production wrapper would reject the
/// request locally. TLS is still fully verified.
pub async fn raw_channel(
    ca_pem: &[u8],
    cert_pem: &[u8],
    key_pem: &[u8],
    dns_name: &str,
    addr: SocketAddr,
    stream_window: u32,
    connection_window: u32,
) -> tonic::transport::Channel {
    use tonic::transport::{Certificate, ClientTlsConfig, Endpoint, Identity};
    let tls = ClientTlsConfig::new()
        .ca_certificate(Certificate::from_pem(ca_pem))
        .identity(Identity::from_pem(cert_pem, key_pem))
        .domain_name(dns_name);
    let endpoint = Endpoint::from_shared(format!("https://127.0.0.1:{}", addr.port()))
        .expect("endpoint")
        .tls_config(tls)
        .expect("tls config")
        .connect_timeout(Duration::from_secs(3))
        .timeout(Duration::from_secs(12))
        .buffer_size(8)
        .concurrency_limit(8)
        .initial_stream_window_size(stream_window)
        .initial_connection_window_size(connection_window)
        .http2_adaptive_window(false)
        .max_frame_size(16_384);
    tokio::time::timeout(Duration::from_secs(3), endpoint.connect())
        .await
        .expect("connect within the fixed bound")
        .expect("raw TLS connect")
}

/// Convenience: spawn the default fixture with the default variant.
pub async fn spawn_default(fixture: &ChildFixture) -> ChildServer {
    ChildServer::spawn(fixture, ChildLimits::default(), VARIANT_OK).await
}
