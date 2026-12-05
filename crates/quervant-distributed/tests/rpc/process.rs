//! Deterministic child-process control for the real cross-process tests.
//!
//! The parent spawns the very same test executable with the single ignored child
//! entry point, speaks a tiny line protocol over pipes, and always reaps the
//! child. No fixed ports, no startup sleeps and no ambient credentials.
//!
//! Every STOP exchange is bounded end to end: one watchdog covers writing the
//! command, reading the typed sentinel, and reaping the exact spawned process.
//! A separate bounded watchdog only cleans up after a failed exchange.

use std::net::SocketAddr;
use std::process::Stdio;
use std::time::Duration;

use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader, BufWriter};
use tokio::process::{Child, ChildStdin, ChildStdout, Command};
use tokio::task::JoinHandle;

use super::fixtures::{ChildFixture, ChildLimits, ENV_CHILD_DIR, ENV_SERVER_VARIANT, VARIANT_OK};

/// Watchdog for child readiness.
pub const READY_TIMEOUT: Duration = Duration::from_secs(20);
/// Watchdog for a complete parent STOP exchange (write + sentinel + reap).
pub const STOP_TIMEOUT: Duration = Duration::from_secs(8);
/// Maximum bytes retained from either output stream.
pub const MAX_CAPTURED_BYTES: usize = 256 * 1024;
/// Maximum accepted length of a single protocol line.
const MAX_LINE_BYTES: usize = 65_536;

/// The typed outcome a child reported for its `serve` call.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum StopOutcome {
    /// The server served and drained cleanly.
    Ok,
    /// The bounded drain budget expired.
    DrainTimeout,
    /// The transport failed or exited unexpectedly.
    Transport,
    /// TLS configuration was rejected.
    Tls,
    /// The service lifecycle could not prove a checked drain.
    Lifecycle,
}

impl StopOutcome {
    fn parse(raw: &str) -> Option<Self> {
        Some(match raw {
            "ok" => Self::Ok,
            "drain_timeout" => Self::DrainTimeout,
            "transport" => Self::Transport,
            "tls" => Self::Tls,
            "lifecycle" => Self::Lifecycle,
            _ => return None,
        })
    }
}

/// The parsed `D01_STATS` / `D01_STOPPED` payload.
#[derive(Clone, Debug, Default)]
pub struct Snapshot {
    fields: Vec<(String, String)>,
}

impl Snapshot {
    fn parse(line: &str) -> Self {
        let mut fields = Vec::new();
        for token in line.split_whitespace().skip(1) {
            if let Some((key, value)) = token.split_once('=') {
                fields.push((key.to_owned(), value.to_owned()));
            }
        }
        Self { fields }
    }

    /// Returns one numeric counter, or zero when absent/unparsable.
    pub fn get(&self, key: &str) -> u64 {
        self.raw(key)
            .and_then(|value| value.parse::<u64>().ok())
            .unwrap_or(0)
    }

    /// Returns the raw string value, when present.
    pub fn raw(&self, key: &str) -> Option<&str> {
        self.fields
            .iter()
            .find(|(name, _)| name == key)
            .map(|(_, value)| value.as_str())
    }

    /// Returns a required value, failing loudly when the sentinel is incomplete.
    pub fn require(&self, key: &str) -> &str {
        self.raw(key)
            .unwrap_or_else(|| panic!("D01 sentinel is missing required field {key:?}"))
    }

    /// Returns the raw keys, for diagnostics.
    pub fn keys(&self) -> Vec<&str> {
        self.fields.iter().map(|(name, _)| name.as_str()).collect()
    }
}

/// A complete, typed STOP receipt.
#[derive(Clone, Debug)]
pub struct StopReceipt {
    /// The typed outcome the child reported for `serve`.
    pub outcome: StopOutcome,
    /// Whether the child observed the shutdown request.
    pub stop_seen: bool,
    /// Child-reported monotonic milliseconds from observing STOP to `serve` return.
    pub elapsed_ms: u64,
    /// Counters from the final snapshot.
    pub snapshot: Snapshot,
    /// Whether the child process exited successfully.
    pub exit_success: bool,
    /// The reaped child pid.
    pub pid: u32,
    /// Bounded captured stderr text.
    pub stderr: String,
    /// Whether stderr capture hit the retention cap.
    pub stderr_overflow: bool,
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

/// Extracts a sentinel payload, tolerating libtest's progress prefix.
fn sentinel<'a>(line: &'a str, tag: &str) -> Option<&'a str> {
    line.find(tag).map(|index| &line[index + tag.len()..])
}

/// A reaped-on-drop child server process.
pub struct ChildServer {
    child: Child,
    stdin: BufWriter<ChildStdin>,
    stdout: LineReader,
    stderr_task: Option<JoinHandle<(Vec<u8>, bool)>>,
    /// The actual OS-assigned port the child reported.
    pub port: u16,
    /// The exact pid returned by `spawn`, verified against the child's report.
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
        let spawned_pid = child.id().expect("child pid");
        let child_stdin = child.stdin.take().expect("child stdin");
        let child_stdout = child.stdout.take().expect("child stdout");
        let mut child_stderr = child.stderr.take().expect("child stderr");

        let stderr_task = tokio::spawn(async move {
            let mut captured = Vec::new();
            let mut overflowed = false;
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
                        } else {
                            // Keep draining so the child never blocks, but record
                            // that the retained prefix is incomplete.
                            overflowed = true;
                        }
                    }
                }
            }
            (captured, overflowed)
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
            pid: spawned_pid,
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
            Some(task) => task.await.unwrap_or_default().0,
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
                let mut reported_pid = 0u32;
                let mut port = 0u16;
                for token in rest.split_whitespace() {
                    if let Some(value) = token.strip_prefix("pid=") {
                        reported_pid = value.parse().map_err(|_| "bad pid")?;
                    }
                    if let Some(value) = token.strip_prefix("port=") {
                        port = value.parse().map_err(|_| "bad port")?;
                    }
                }
                if reported_pid != self.pid {
                    return Err(format!(
                        "readiness pid {reported_pid} does not match the spawned pid {}",
                        self.pid
                    ));
                }
                if reported_pid == std::process::id() {
                    return Err("readiness pid must differ from the parent pid".to_owned());
                }
                if port == 0 {
                    return Err("readiness port must be non-zero".to_owned());
                }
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
    ///
    /// This is the normal path: a clean `result=ok` with a successful exit is
    /// required. Use [`ChildServer::stop_with_receipt`] for the one scenario that
    /// deliberately observes a bounded `DrainTimeout`.
    pub async fn stop(mut self) -> Snapshot {
        let receipt = self.stop_inner().await;
        assert_eq!(
            receipt.outcome,
            StopOutcome::Ok,
            "normal STOP must report a clean drain: {:?}",
            receipt.outcome
        );
        assert!(receipt.stop_seen, "normal STOP must record stop_seen=1");
        assert!(
            receipt.exit_success,
            "normal STOP must exit successfully, pid {}",
            receipt.pid
        );
        assert!(!receipt.stderr_overflow, "stderr capture must not overflow");
        assert_eq!(receipt.snapshot.get("active_work"), 0, "no leaked work");
        assert_eq!(
            receipt.snapshot.get("active_producers"),
            0,
            "no leaked producers"
        );
        assert_eq!(
            receipt.pid, self.pid,
            "the reaped pid must be the spawned pid"
        );
        receipt.snapshot
    }

    /// Sends `STOP`, reaps the child and returns the full typed receipt.
    pub async fn stop_with_receipt(mut self) -> StopReceipt {
        let spawned = self.pid;
        let receipt = self.stop_inner().await;
        assert_eq!(
            receipt.pid, spawned,
            "the reaped pid must be the spawned pid"
        );
        receipt
    }

    /// Sends `STOP`, reaps the child and returns the bounded stderr text.
    pub async fn stop_with_stderr(mut self) -> (Snapshot, String) {
        let receipt = self.stop_inner().await;
        assert_eq!(receipt.outcome, StopOutcome::Ok, "clean STOP required");
        assert!(
            receipt.exit_success,
            "clean STOP requires a successful exit"
        );
        assert!(!receipt.stderr_overflow, "stderr capture must not overflow");
        (receipt.snapshot, receipt.stderr)
    }

    async fn stop_inner(&mut self) -> StopReceipt {
        let exchange = async {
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
            let status = self.child.wait().await.expect("child wait");
            (stopped, status.success())
        };

        let bounded = tokio::time::timeout(STOP_TIMEOUT, exchange).await;
        let (snapshot, exit_success) = match bounded {
            Ok(pair) => pair,
            Err(_) => {
                // Bounded cleanup: this watchdog is not an extension of the
                // acceptance bound, it only guarantees the owned child is reaped.
                let _ = self.child.start_kill();
                let _ = tokio::time::timeout(STOP_TIMEOUT, self.child.wait()).await;
                let transcript = self.transcript.join("\n");
                panic!(
                    "STOP exchange exceeded {STOP_TIMEOUT:?} for pid {}; reaped.\nstdout transcript:\n{transcript}",
                    self.pid
                );
            }
        };

        let outcome = StopOutcome::parse(snapshot.require("result"))
            .unwrap_or_else(|| panic!("unknown D01_STOPPED result field: {:?}", snapshot.keys()));
        let stop_seen = match snapshot.require("stop_seen") {
            "1" => true,
            "0" => false,
            other => panic!("malformed stop_seen={other:?}"),
        };
        let elapsed_ms = snapshot
            .require("elapsed_ms")
            .parse::<u64>()
            .expect("elapsed_ms must be an integer");
        // Required counters must be present, not defaulted to zero.
        for key in [
            "active_work",
            "active_producers",
            "completed",
            "cancelled_stops",
            "samples_enqueued",
            "samples_received",
        ] {
            snapshot.require(key);
        }

        let (stderr, stderr_overflow) = match self.stderr_task.take() {
            Some(task) => task.await.unwrap_or_default(),
            None => (Vec::new(), false),
        };

        StopReceipt {
            outcome,
            stop_seen,
            elapsed_ms,
            snapshot,
            exit_success,
            pid: self.pid,
            stderr: String::from_utf8_lossy(&stderr).into_owned(),
            stderr_overflow,
        }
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
