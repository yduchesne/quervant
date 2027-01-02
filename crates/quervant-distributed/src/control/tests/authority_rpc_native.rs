//! D05-E2 native Authority transport acceptance (T1–T6).
//!
//! Each parent case launches the real mTLS Tonic Authority server in a separate
//! OS process over the crate-private publication service. The parent speaks only
//! the production Authority RPC for application calls; the child pipe controls
//! are test-only orchestration outside the production RPC.

#![allow(dead_code)]
#![allow(clippy::duplicate_mod)]

#[path = "../../../tests/rpc/pki.rs"]
mod pki;

use std::collections::BTreeMap;
use std::process::Stdio;
use std::sync::atomic::{AtomicU8, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use prost::Message;
use quervant_core::remote::{RemoteBaseGeneration, RemoteGeneration};
use quervant_objectstore::{ConditionalObjectStore, ContentDescriptor};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader, BufWriter};
use tokio::process::{Child, ChildStdin, ChildStdout, Command};

use super::publication_service_native::NativeRig;
use super::*;
use crate::control::Connector;
use crate::publication::{
    CommittedGenerationId, MetadataError, PublicationId, PublicationIntent, PublishAttempt,
    PublishError, ReconcileOutcome,
};
use crate::rpc::authority::{
    AuthorityAdapter, AuthorityCallResult, AuthorityClient, AuthorityClientConfig, AuthorityServer,
    UnknownPublication,
};
use crate::rpc::authority_codec;
use crate::rpc::authority_wire as awire;
use crate::rpc::client::CallError;
use crate::rpc::tls::{ClientTlsMaterial, ServerTlsMaterial};
use crate::service::application::{ApplicationOutcome, PublicationCallResult, RenewalOutcome};
use crate::service::{
    CAP_PUBLISH_GENERATION_V1, CAP_RECONCILE_PUBLICATION_V1, ErrorCode, HeaderInput, RequestId,
};

const CHILD_TEST: &str =
    "control::tests::publication_g2::authority_rpc_native::authority_rpc_native_child_server";
const READY_MARKER: &str = "E2_READY ";
const OK_MARKER: &str = "E2_OK";
const STOPPED_MARKER: &str = "E2_STOPPED ";
const ATTEMPT_MARKER: &str = "E2_ATTEMPT ";
const STATS_MARKER: &str = "E2_STATS ";
const RENEWAL_MARKER: &str = "E2_RENEWAL ";
const POINTER_MARKER: &str = "E2_POINTER ";
const ENV_DIR: &str = "QUERVANT_E2_CHILD_DIR";
const ENV_SERVER_CERT: &str = "QUERVANT_E2_SERVER_CERT";
const ENV_SERVER_KEY: &str = "QUERVANT_E2_SERVER_KEY";
const ENV_CA: &str = "QUERVANT_E2_CA";
const ENV_LEAF_ONE: &str = "QUERVANT_E2_LEAF_ONE";
const ENV_LEAF_TWO: &str = "QUERVANT_E2_LEAF_TWO";
const ENV_LEAF_THREE: &str = "QUERVANT_E2_LEAF_THREE";
const ENV_FAULT: &str = "QUERVANT_E2_FAULT";
const ARRIVAL_WATCHDOG: Duration = Duration::from_secs(5);
const JOIN_WATCHDOG: Duration = Duration::from_secs(5);
const SATURATION_CANCELLATION_CUTOFF: Duration = Duration::from_secs(8);
const DEADLINE_CLEANUP_CUTOFF: Duration = Duration::from_secs(11);

fn header(capability: u32, id: u8) -> HeaderInput {
    header_with_timeout(capability, id, 5_000)
}

fn header_with_timeout(capability: u32, id: u8, timeout_ms: u32) -> HeaderInput {
    HeaderInput {
        request_id: vec![id; 16],
        supported_versions: vec![1],
        required_capabilities: if capability == 0 {
            Vec::new()
        } else {
            vec![capability]
        },
        optional_capabilities: Vec::new(),
        timeout_ms,
    }
}

fn hex_encode(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        out.push_str(&format!("{byte:02x}"));
    }
    out
}

fn hex_decode(text: &str) -> Vec<u8> {
    assert!(text.len().is_multiple_of(2), "hex length");
    (0..text.len())
        .step_by(2)
        .map(|index| u8::from_str_radix(&text[index..index + 2], 16).unwrap())
        .collect()
}

fn parse_stats(line: &str) -> BTreeMap<String, u64> {
    let mut out = BTreeMap::new();
    for token in line.split_whitespace().skip(1) {
        if let Some((key, value)) = token.split_once('=') {
            out.insert(key.to_owned(), value.parse().unwrap_or(0));
        }
    }
    out
}

#[derive(Debug)]
struct RenewObservation {
    renewed: bool,
    live: bool,
    outcome: String,
    pre_live: u64,
    post_live: u64,
    leader_present: u64,
    leader_lease: u64,
    leader_record_lease: u64,
    leader_term: u64,
}

fn local_live_code(rig: &NativeRig) -> u64 {
    match rig.service.coordinator_for_test().try_lock() {
        Ok(coordinator) => u64::from(coordinator.has_live_session()),
        Err(_) => 2,
    }
}

fn parse_renew_observation(lines: &[String]) -> RenewObservation {
    let mut observation = RenewObservation {
        renewed: false,
        live: false,
        outcome: "MissingRenewalMarker".to_owned(),
        pre_live: 0,
        post_live: 0,
        leader_present: 0,
        leader_lease: 0,
        leader_record_lease: 0,
        leader_term: 0,
    };
    for line in lines {
        if let Some(index) = line.find(RENEWAL_MARKER) {
            observation.outcome.clear();
            for token in line[index + RENEWAL_MARKER.len()..].split_whitespace() {
                if let Some(value) = token.strip_prefix("renewed=") {
                    observation.renewed = value == "1";
                }
                if let Some(value) = token.strip_prefix("live=") {
                    observation.live = value == "1";
                }
                if let Some(value) = token.strip_prefix("outcome=") {
                    observation.outcome = value.to_owned();
                }
                if let Some(value) = token.strip_prefix("pre_live=") {
                    observation.pre_live = value.parse().unwrap_or(0);
                }
                if let Some(value) = token.strip_prefix("post_live=") {
                    observation.post_live = value.parse().unwrap_or(0);
                }
                if let Some(value) = token.strip_prefix("leader_present=") {
                    observation.leader_present = value.parse().unwrap_or(0);
                }
                if let Some(value) = token.strip_prefix("leader_lease=") {
                    observation.leader_lease = value.parse().unwrap_or(0);
                }
                if let Some(value) = token.strip_prefix("leader_record_lease=") {
                    observation.leader_record_lease = value.parse().unwrap_or(0);
                }
                if let Some(value) = token.strip_prefix("leader_term=") {
                    observation.leader_term = value.parse().unwrap_or(0);
                }
            }
        }
    }
    observation
}

fn write_child_env(command: &mut Command, dir: &std::path::Path, fixture: &pki::TestPki) {
    command
        .env(ENV_DIR, dir)
        .env(ENV_SERVER_CERT, &fixture.server.cert)
        .env(ENV_SERVER_KEY, &fixture.server.key)
        .env(ENV_CA, &fixture.ca_a)
        .env(ENV_LEAF_ONE, &fixture.client("search-node").cert)
        .env(ENV_LEAF_TWO, &fixture.client("aggregator").cert)
        .env(ENV_LEAF_THREE, &fixture.client("coordinator").cert)
        .env_remove(ENV_FAULT);
}

struct AuthorityChild {
    child: Child,
    stdin: BufWriter<ChildStdin>,
    stdout: BufReader<ChildStdout>,
    stderr_task: Option<tokio::task::JoinHandle<Vec<u8>>>,
    port: u16,
    pid: u32,
    transcript: Vec<String>,
}

impl AuthorityChild {
    async fn spawn(dir: &std::path::Path, fixture: &pki::TestPki) -> Self {
        let exe = std::env::current_exe().expect("test exe");
        let mut command = Command::new(exe);
        command
            .args([
                "--exact",
                CHILD_TEST,
                "--ignored",
                "--nocapture",
                "--test-threads=1",
            ])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        write_child_env(&mut command, dir, fixture);
        let mut child = command.spawn().expect("spawn authority child");
        let pid = child.id().expect("pid");
        let stdin = child.stdin.take().expect("stdin");
        let stdout = child.stdout.take().expect("stdout");
        let mut stderr = child.stderr.take().expect("stderr");
        let stderr_task = tokio::spawn(async move {
            use tokio::io::AsyncReadExt;
            let mut captured = Vec::new();
            let mut chunk = [0u8; 4096];
            loop {
                match stderr.read(&mut chunk).await {
                    Ok(0) | Err(_) => break,
                    Ok(read) => captured.extend_from_slice(&chunk[..read]),
                }
            }
            captured
        });
        let mut harness = Self {
            child,
            stdin: BufWriter::new(stdin),
            stdout: BufReader::new(stdout),
            stderr_task: Some(stderr_task),
            port: 0,
            pid,
            transcript: Vec::new(),
        };
        let ready = tokio::time::timeout(Duration::from_secs(30), harness.await_ready()).await;
        match ready {
            Ok(Ok(())) => harness,
            Ok(Err(reason)) => harness.diag(&reason).await,
            Err(_) => harness.diag("readiness timeout").await,
        }
    }

    async fn diag(&mut self, reason: &str) -> ! {
        let _ = self.child.start_kill();
        let _ = self.child.wait().await;
        let stderr = match self.stderr_task.take() {
            Some(task) => task.await.unwrap_or_default(),
            None => Vec::new(),
        };
        panic!(
            "authority child failed: {reason}\nstdout:\n{}\nstderr:\n{}",
            self.transcript.join("\n"),
            String::from_utf8_lossy(&stderr)
        );
    }

    async fn next_line(&mut self) -> Option<String> {
        let mut line = String::new();
        match self.stdout.read_line(&mut line).await {
            Ok(0) | Err(_) => None,
            Ok(_) => {
                let line = line.trim_end().to_owned();
                if !line.is_empty() {
                    self.transcript.push(line.clone());
                }
                Some(line)
            }
        }
    }

    async fn await_ready(&mut self) -> Result<(), String> {
        for _ in 0..500 {
            let Some(line) = self.next_line().await else {
                return Err("stdout closed before readiness".to_owned());
            };
            if let Some(rest) = line
                .find(READY_MARKER)
                .map(|i| &line[i + READY_MARKER.len()..])
            {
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
                if reported_pid != self.pid || reported_pid == 0 || port == 0 {
                    return Err("readiness identity mismatch".to_owned());
                }
                self.port = port;
                return Ok(());
            }
        }
        Err("readiness marker missing".to_owned())
    }

    async fn command(&mut self, command: &str) -> Vec<String> {
        self.stdin
            .write_all(format!("{command}\n").as_bytes())
            .await
            .expect("write command");
        self.stdin.flush().await.expect("flush command");
        let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
        let mut lines = Vec::new();
        loop {
            let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
            if remaining.is_zero() {
                panic!(
                    "command {command:?} timed out; transcript: {:?}",
                    self.transcript
                );
            }
            let line = tokio::time::timeout(remaining, self.next_line())
                .await
                .unwrap_or_else(|_| panic!("command {command:?} timed out"))
                .unwrap_or_else(|| panic!("child stdout closed during {command:?}"));
            lines.push(line.clone());
            if line.contains(OK_MARKER) {
                return lines;
            }
        }
    }

    async fn command_until(
        &mut self,
        command: &str,
        cutoff: tokio::time::Instant,
    ) -> Result<Vec<String>, String> {
        self.stdin
            .write_all(format!("{command}\n").as_bytes())
            .await
            .map_err(|error| format!("write command {command:?}: {error}"))?;
        self.stdin
            .flush()
            .await
            .map_err(|error| format!("flush command {command:?}: {error}"))?;
        let mut lines = Vec::new();
        loop {
            let remaining = cutoff.saturating_duration_since(tokio::time::Instant::now());
            if remaining.is_zero() {
                return Err(format!(
                    "command {command:?} cutoff exhausted; transcript: {:?}",
                    self.transcript
                ));
            }
            match tokio::time::timeout(remaining, self.next_line()).await {
                Ok(Some(line)) => {
                    lines.push(line.clone());
                    if line.contains(OK_MARKER) {
                        return Ok(lines);
                    }
                }
                Ok(None) => {
                    return Err(format!(
                        "child stdout closed during {command:?}; transcript: {:?}",
                        self.transcript
                    ));
                }
                Err(_) => {
                    return Err(format!(
                        "command {command:?} timed out; transcript: {:?}",
                        self.transcript
                    ));
                }
            }
        }
    }

    async fn stats(&mut self) -> BTreeMap<String, u64> {
        let lines = self.command("STATS").await;
        for line in lines {
            if let Some(index) = line.find(STATS_MARKER) {
                return parse_stats(&line[index..]);
            }
        }
        panic!("no stats line");
    }

    async fn wait_stats<F>(
        &mut self,
        label: &str,
        timeout: Duration,
        predicate: F,
    ) -> BTreeMap<String, u64>
    where
        F: FnMut(&BTreeMap<String, u64>) -> bool,
    {
        let cutoff = tokio::time::Instant::now() + timeout;
        self.wait_stats_until(label, cutoff, predicate).await
    }

    async fn wait_stats_until<F>(
        &mut self,
        label: &str,
        cutoff: tokio::time::Instant,
        mut predicate: F,
    ) -> BTreeMap<String, u64>
    where
        F: FnMut(&BTreeMap<String, u64>) -> bool,
    {
        let mut last = BTreeMap::new();
        loop {
            let remaining = cutoff.saturating_duration_since(tokio::time::Instant::now());
            if remaining.is_zero() {
                panic!(
                    "{label} cutoff exhausted; last stats: {last:?}; transcript: {:?}",
                    self.transcript
                );
            }
            match tokio::time::timeout(remaining, self.stats()).await {
                Ok(stats) => {
                    if predicate(&stats) {
                        return stats;
                    }
                    last = stats;
                }
                Err(_) => panic!(
                    "{label} timed out; last stats: {last:?}; transcript: {:?}",
                    self.transcript
                ),
            }
            let remaining = cutoff.saturating_duration_since(tokio::time::Instant::now());
            if remaining.is_zero() {
                panic!(
                    "{label} cutoff exhausted; last stats: {last:?}; transcript: {:?}",
                    self.transcript
                );
            }
            tokio::time::sleep(remaining.min(Duration::from_millis(25))).await;
        }
    }

    async fn renew_typed_observation(&mut self) -> RenewObservation {
        let lines = self.command("RENEW").await;
        parse_renew_observation(&lines)
    }

    async fn renew_typed_observation_until(
        &mut self,
        cutoff: tokio::time::Instant,
    ) -> Result<RenewObservation, String> {
        let lines = self.command_until("RENEW", cutoff).await?;
        Ok(parse_renew_observation(&lines))
    }

    async fn renew_typed(&mut self) -> (bool, bool, String) {
        let observation = self.renew_typed_observation().await;
        (observation.renewed, observation.live, observation.outcome)
    }

    async fn renew(&mut self) -> bool {
        let (renewed, live, _) = self.renew_typed().await;
        renewed && live
    }

    async fn pointer_bytes(&mut self) -> Vec<u8> {
        let lines = self.command("POINTER").await;
        let hex = lines
            .iter()
            .find_map(|line| {
                line.find(POINTER_MARKER)
                    .map(|i| &line[i + POINTER_MARKER.len()..])
            })
            .expect("pointer line");
        hex_decode(hex.trim())
    }

    async fn prepare(&mut self, tag: &str, value: i64, publication_byte: u8) -> PublishAttempt {
        let lines = self
            .command(&format!("PREPARE {tag} {value} {publication_byte}"))
            .await;
        let hex = lines
            .iter()
            .find_map(|line| {
                line.find(ATTEMPT_MARKER)
                    .map(|i| &line[i + ATTEMPT_MARKER.len()..])
            })
            .expect("attempt line");
        let bytes = hex_decode(hex.trim());
        let wire = awire::PublishAttempt::decode(bytes.as_slice()).expect("attempt decodes");
        authority_codec::attempt_from_wire(&wire, None).expect("attempt validates")
    }

    async fn prepare_gen2(
        &mut self,
        tag: &str,
        value: i64,
        publication_byte: u8,
        owner_epoch: u64,
    ) -> PublishAttempt {
        let lines = self
            .command(&format!(
                "PREPARE_GEN2 {tag} {value} {publication_byte} {owner_epoch}"
            ))
            .await;
        let hex = lines
            .iter()
            .find_map(|line| {
                line.find(ATTEMPT_MARKER)
                    .map(|i| &line[i + ATTEMPT_MARKER.len()..])
            })
            .expect("attempt line");
        let bytes = hex_decode(hex.trim());
        let wire = awire::PublishAttempt::decode(bytes.as_slice()).expect("attempt decodes");
        authority_codec::attempt_from_wire(&wire, None).expect("attempt validates")
    }

    async fn stop(mut self) -> BTreeMap<String, u64> {
        self.stdin.write_all(b"STOP\n").await.expect("write stop");
        self.stdin.flush().await.expect("flush stop");
        let exchange = async {
            let mut final_stats = BTreeMap::new();
            while let Some(line) = self.next_line().await {
                if line.contains(STOPPED_MARKER) {
                    let index = line.find(STOPPED_MARKER).unwrap();
                    final_stats = parse_stats(&line[index..]);
                    break;
                }
            }
            let status = self.child.wait().await.expect("wait child");
            assert!(status.success(), "authority child exit status {status:?}");
            final_stats
        };
        let stats = tokio::time::timeout(Duration::from_secs(15), exchange)
            .await
            .expect("bounded stop exchange");
        let _ = match self.stderr_task.take() {
            Some(task) => task.await,
            None => Ok(Vec::new()),
        };
        stats
    }
}

impl Drop for AuthorityChild {
    fn drop(&mut self) {
        let _ = self.child.start_kill();
    }
}

async fn connect_with(
    fixture: &pki::TestPki,
    port: u16,
    leaf_name: &str,
    pinned: [u8; 32],
    ca_pem: Vec<u8>,
    dns: &str,
) -> Result<AuthorityClient, CallError> {
    let leaf = fixture.client(leaf_name);
    let tls = ClientTlsMaterial::new(leaf.cert_pem(), leaf.key_pem(), ca_pem, dns)
        .expect("client tls material");
    let config = AuthorityClientConfig::new(format!("https://127.0.0.1:{port}"), tls, pinned)
        .expect("authority config");
    AuthorityClient::connect(config).await
}

async fn connect_default(fixture: &pki::TestPki, port: u16, leaf_name: &str) -> AuthorityClient {
    connect_with(
        fixture,
        port,
        leaf_name,
        fixture.server.fingerprint,
        fixture.ca_a_pem(),
        "localhost",
    )
    .await
    .expect("connect authority client")
}

fn assert_remote(error: CallError, expected: ErrorCode) {
    match error {
        CallError::Remote(service) => assert_eq!(service.code(), expected, "remote code"),
        other => panic!("expected Remote({expected:?}), got {other:?}"),
    }
}

fn completed_result(result: AuthorityCallResult) -> ApplicationOutcome {
    match result {
        AuthorityCallResult::Outcome(outcome) => outcome,
        other => panic!("expected typed outcome, got {other:?}"),
    }
}

fn require_committed_publication_result(result: &PublicationCallResult, phase: &'static str) {
    let category = crate::test_diagnostics::publication_call_category(result);
    if category != "committed_current" {
        crate::test_diagnostics::case_probe(phase, category);
        panic!("{phase} expected committed_current outcome={category}");
    }
}

fn require_committed_current(
    result: Result<AuthorityCallResult, CallError>,
    phase: &'static str,
) -> ApplicationOutcome {
    match result {
        Ok(AuthorityCallResult::Outcome(outcome)) => {
            require_committed_publication_result(outcome.result(), phase);
            outcome
        }
        Ok(AuthorityCallResult::Unknown(_)) => {
            crate::test_diagnostics::case_probe(phase, "unknown_result");
            panic!("{phase} expected committed_current outcome=unknown_result");
        }
        Err(error) => {
            let category = crate::test_diagnostics::call_error_category(&error);
            crate::test_diagnostics::case_probe(phase, category);
            panic!("{phase} expected committed_current outcome={category}");
        }
    }
}

#[test]
fn committed_current_diagnostics_report_closed_categories() {
    use crate::rpc::client::{CallError, TransportFailure};
    use std::panic::{AssertUnwindSafe, catch_unwind};

    let positive = PublicationCallResult::Completed(ReconcileOutcome::CommittedCurrent);
    assert_eq!(
        crate::test_diagnostics::publication_call_category(&positive),
        "committed_current"
    );
    require_committed_publication_result(&positive, "authority_t1_second_publish");

    let failed = PublicationCallResult::Failed(PublishError::Deadline);
    let panic = catch_unwind(AssertUnwindSafe(|| {
        require_committed_publication_result(&failed, "authority_t1_second_publish");
    }))
    .expect_err("failed publication must reach the assertion path");
    let message = panic
        .downcast_ref::<String>()
        .map(String::as_str)
        .or_else(|| panic.downcast_ref::<&str>().copied())
        .expect("string panic");
    assert!(
        message.contains("authority_t1_second_publish")
            && message.contains("outcome=failed_deadline"),
        "{message}"
    );

    for (outcome, expected) in [
        (
            PublicationCallResult::Completed(ReconcileOutcome::CommittedHistorical),
            "committed_historical",
        ),
        (
            PublicationCallResult::Completed(ReconcileOutcome::Rejected),
            "rejected",
        ),
        (
            PublicationCallResult::Completed(ReconcileOutcome::OutcomeUnknown),
            "outcome_unknown",
        ),
        (PublicationCallResult::Cancelled, "cancelled"),
    ] {
        assert_eq!(
            crate::test_diagnostics::publication_call_category(&outcome),
            expected
        );
    }

    let panic = catch_unwind(AssertUnwindSafe(|| {
        let _ = require_committed_current(
            Err(CallError::Transport(TransportFailure::Deadline)),
            "authority_t3_second_publish",
        );
    }))
    .expect_err("transport failure must reach the assertion path");
    let message = panic
        .downcast_ref::<String>()
        .map(String::as_str)
        .or_else(|| panic.downcast_ref::<&str>().copied())
        .expect("string panic");
    assert!(
        message.contains("authority_t3_second_publish")
            && message.contains("outcome=call_error_transport_deadline"),
        "{message}"
    );
}

async fn wait_available_calls(
    client: &AuthorityClient,
    expected: usize,
    cutoff: tokio::time::Instant,
    label: &str,
) {
    loop {
        let available = client.available_calls();
        if available == expected {
            return;
        }
        if tokio::time::Instant::now() >= cutoff {
            panic!(
                "{label} cutoff exhausted: expected {expected} available client permits, found {available}"
            );
        }
        tokio::time::sleep(Duration::from_millis(2)).await;
    }
}

// ---------------------------------------------------------------------------
// Child server entry.
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum FaultMode {
    None = 0,
    RequestId = 1,
    Version = 2,
    Method = 3,
    Capability = 4,
    AttemptEcho = 5,
    IntentEcho = 6,
    MissingResult = 7,
    MissingOutcome = 8,
    InvalidMethod = 9,
    ConflictZeroGeneration = 10,
    FailureCategoryZero = 11,
    FailureMissingOneof = 12,
    WrongEchoKind = 13,
    BareStatusAfterSubmit = 14,
    MalformedStatusAfterSubmit = 15,
    CancelledOnPublish = 16,
    MissingEcho = 17,
    AdmissionCategoryUnknown = 18,
    HoldBeforeInner = 20,
    HoldAfterInner = 21,
}

impl FaultMode {
    fn from_u8(value: u8) -> Self {
        match value {
            1 => Self::RequestId,
            2 => Self::Version,
            3 => Self::Method,
            4 => Self::Capability,
            5 => Self::AttemptEcho,
            6 => Self::IntentEcho,
            7 => Self::MissingResult,
            8 => Self::MissingOutcome,
            9 => Self::InvalidMethod,
            10 => Self::ConflictZeroGeneration,
            11 => Self::FailureCategoryZero,
            12 => Self::FailureMissingOneof,
            13 => Self::WrongEchoKind,
            14 => Self::BareStatusAfterSubmit,
            15 => Self::MalformedStatusAfterSubmit,
            16 => Self::CancelledOnPublish,
            17 => Self::MissingEcho,
            18 => Self::AdmissionCategoryUnknown,
            20 => Self::HoldBeforeInner,
            21 => Self::HoldAfterInner,
            _ => Self::None,
        }
    }
}

struct HoldGate {
    release: tokio::sync::watch::Receiver<bool>,
    entered: AtomicU64,
    live: AtomicU64,
}

struct HoldGuard(Arc<HoldGate>);

impl Drop for HoldGuard {
    fn drop(&mut self) {
        self.0.live.fetch_sub(1, Ordering::SeqCst);
    }
}

struct FaultState {
    mode: AtomicU8,
    hold: Mutex<Option<Arc<HoldGate>>>,
    inner_current: AtomicU64,
    inner_other: AtomicU64,
    inner_error: AtomicU64,
}

impl FaultState {
    fn new() -> Self {
        Self {
            mode: AtomicU8::new(0),
            hold: Mutex::new(None),
            inner_current: AtomicU64::new(0),
            inner_other: AtomicU64::new(0),
            inner_error: AtomicU64::new(0),
        }
    }

    fn record_inner_response(
        &self,
        response: &Result<tonic::Response<awire::PublicationReply>, tonic::Status>,
    ) {
        match response {
            Err(_) => {
                self.inner_error.fetch_add(1, Ordering::SeqCst);
            }
            Ok(response) => {
                let current = matches!(
                    response
                        .get_ref()
                        .result
                        .as_ref()
                        .and_then(|result| result.kind.as_ref()),
                    Some(awire::publication_result::Kind::Completed(outcome))
                        if matches!(
                            outcome.outcome.as_ref(),
                            Some(awire::reconcile_outcome::Outcome::CommittedCurrent(_))
                        )
                );
                if current {
                    self.inner_current.fetch_add(1, Ordering::SeqCst);
                } else {
                    self.inner_other.fetch_add(1, Ordering::SeqCst);
                }
            }
        }
    }

    fn inner_stats(&self) -> (u64, u64, u64) {
        (
            self.inner_current.load(Ordering::SeqCst),
            self.inner_other.load(Ordering::SeqCst),
            self.inner_error.load(Ordering::SeqCst),
        )
    }

    fn set(&self, value: u8) {
        self.mode.store(value, Ordering::SeqCst);
    }

    fn mode(&self) -> FaultMode {
        FaultMode::from_u8(self.mode.load(Ordering::SeqCst))
    }

    fn arm_hold(&self) -> tokio::sync::watch::Sender<bool> {
        let mut slot = self.hold.lock().unwrap();
        if let Some(previous) = slot.as_ref() {
            assert_eq!(
                previous.live.load(Ordering::SeqCst),
                0,
                "cannot re-arm a hold while the previous gate is live"
            );
        }
        let (tx, rx) = tokio::sync::watch::channel(false);
        *slot = Some(Arc::new(HoldGate {
            release: rx,
            entered: AtomicU64::new(0),
            live: AtomicU64::new(0),
        }));
        tx
    }

    fn hold_gate(&self) -> Option<Arc<HoldGate>> {
        self.hold.lock().unwrap().clone()
    }

    fn hold_stats(&self) -> (u64, u64) {
        match self.hold.lock().unwrap().as_ref() {
            Some(gate) => (
                gate.entered.load(Ordering::SeqCst),
                gate.live.load(Ordering::SeqCst),
            ),
            None => (0, 0),
        }
    }

    async fn wait_hold(&self, gate: Option<Arc<HoldGate>>) {
        let Some(gate) = gate else {
            return;
        };
        if *gate.release.borrow() {
            return;
        }
        gate.entered.fetch_add(1, Ordering::SeqCst);
        gate.live.fetch_add(1, Ordering::SeqCst);
        let _guard = HoldGuard(Arc::clone(&gate));
        let mut rx = gate.release.clone();
        while !*rx.borrow() {
            if rx.changed().await.is_err() {
                break;
            }
        }
    }
}

struct FaultAdapter<C: Connector + 'static, S: ConditionalObjectStore + 'static> {
    inner: AuthorityAdapter<C, S>,
    state: Arc<FaultState>,
}

impl<C: Connector + 'static, S: ConditionalObjectStore + 'static> Clone for FaultAdapter<C, S> {
    fn clone(&self) -> Self {
        Self {
            inner: self.inner.clone(),
            state: Arc::clone(&self.state),
        }
    }
}

impl<C: Connector + 'static, S: ConditionalObjectStore + 'static> FaultAdapter<C, S> {
    fn new(inner: AuthorityAdapter<C, S>, state: Arc<FaultState>) -> Self {
        Self { inner, state }
    }

    async fn apply_fault(
        &self,
        is_publish: bool,
        response: Result<tonic::Response<awire::PublicationReply>, tonic::Status>,
    ) -> Result<tonic::Response<awire::PublicationReply>, tonic::Status> {
        let mode = self.state.mode();
        if response.is_ok() && mode == FaultMode::BareStatusAfterSubmit {
            return Err(tonic::Status::new(
                tonic::Code::Unavailable,
                "fault bare status",
            ));
        }
        if response.is_ok() && mode == FaultMode::MalformedStatusAfterSubmit {
            return Err(tonic::Status::with_details(
                tonic::Code::Unavailable,
                "fault malformed status",
                vec![0xff].into(),
            ));
        }
        let mut response = response?;
        let reply = response.get_mut();
        match mode {
            FaultMode::RequestId => reply.request_id[0] ^= 0xff,
            FaultMode::Version => reply.selected_version = 2,
            FaultMode::Method => reply.method = 99,
            FaultMode::Capability => reply.capability = 0,
            FaultMode::InvalidMethod => {
                reply.method = awire::AuthorityMethod::Unspecified as i32;
            }
            FaultMode::AttemptEcho => {
                if let Some(awire::publication_reply::Echo::Attempt(attempt)) = reply.echo.as_mut()
                {
                    attempt.publication_id[0] ^= 0xff;
                }
            }
            FaultMode::IntentEcho => {
                if let Some(awire::publication_reply::Echo::CanonicalIntent(bytes)) =
                    reply.echo.as_mut()
                {
                    let last = bytes.len() - 1;
                    bytes[last] ^= 0xff;
                }
            }
            FaultMode::MissingResult => reply.result = None,
            FaultMode::MissingOutcome => {
                if let Some(result) = reply.result.as_mut()
                    && let Some(awire::publication_result::Kind::Completed(outcome)) =
                        result.kind.as_mut()
                {
                    outcome.outcome = None;
                }
            }
            FaultMode::ConflictZeroGeneration => {
                let zero = awire::CommittedGeneration {
                    generation: 0,
                    manifest: None,
                    publication_id: vec![1; 16],
                    intent: None,
                };
                reply.result = Some(awire::PublicationResult {
                    kind: Some(awire::publication_result::Kind::Completed(
                        awire::ReconcileOutcome {
                            outcome: Some(awire::reconcile_outcome::Outcome::Conflict(
                                awire::OutcomeConflict { winner: Some(zero) },
                            )),
                        },
                    )),
                });
            }
            FaultMode::FailureCategoryZero => {
                reply.result = Some(awire::PublicationResult {
                    kind: Some(awire::publication_result::Kind::Failed(
                        awire::PublishFailure {
                            failure: Some(awire::publish_failure::Failure::NotAuthorized(
                                awire::CallerFailure { category: 0 },
                            )),
                        },
                    )),
                });
            }
            FaultMode::FailureMissingOneof => {
                reply.result = Some(awire::PublicationResult {
                    kind: Some(awire::publication_result::Kind::Failed(
                        awire::PublishFailure { failure: None },
                    )),
                });
            }
            FaultMode::AdmissionCategoryUnknown => {
                reply.result = Some(awire::PublicationResult {
                    kind: Some(awire::publication_result::Kind::Failed(
                        awire::PublishFailure {
                            failure: Some(awire::publish_failure::Failure::NotAdmitted(
                                awire::AdmissionFailure { category: 99 },
                            )),
                        },
                    )),
                });
            }
            FaultMode::WrongEchoKind | FaultMode::MissingEcho => {
                if is_publish {
                    reply.echo = if mode == FaultMode::MissingEcho {
                        None
                    } else {
                        Some(awire::publication_reply::Echo::CanonicalIntent(vec![1]))
                    };
                } else {
                    reply.echo = if mode == FaultMode::MissingEcho {
                        None
                    } else {
                        Some(awire::publication_reply::Echo::Attempt(
                            awire::PublishAttempt::default(),
                        ))
                    };
                }
            }
            FaultMode::CancelledOnPublish if is_publish => {
                reply.result = Some(awire::PublicationResult {
                    kind: Some(awire::publication_result::Kind::Cancelled(
                        awire::OutcomeCancelled {},
                    )),
                });
            }
            FaultMode::HoldBeforeInner
            | FaultMode::HoldAfterInner
            | FaultMode::CancelledOnPublish
            | FaultMode::BareStatusAfterSubmit
            | FaultMode::MalformedStatusAfterSubmit
            | FaultMode::None => {}
        }
        Ok(response)
    }
}

#[tonic::async_trait]
impl<C: Connector + 'static, S: ConditionalObjectStore + 'static>
    awire::publication_authority_server::PublicationAuthority for FaultAdapter<C, S>
{
    async fn publish_generation(
        &self,
        request: tonic::Request<awire::PublishGenerationRequest>,
    ) -> Result<tonic::Response<awire::PublicationReply>, tonic::Status> {
        let mode = self.state.mode();
        let gate = self.state.hold_gate();
        if mode == FaultMode::HoldBeforeInner {
            self.state.wait_hold(gate.clone()).await;
        }
        let response = self.inner.publish_generation(request).await;
        self.state.record_inner_response(&response);
        if mode == FaultMode::HoldAfterInner {
            self.state.wait_hold(gate).await;
        }
        self.apply_fault(true, response).await
    }

    async fn reconcile_publication(
        &self,
        request: tonic::Request<awire::ReconcilePublicationRequest>,
    ) -> Result<tonic::Response<awire::PublicationReply>, tonic::Status> {
        let mode = self.state.mode();
        let gate = self.state.hold_gate();
        if mode == FaultMode::HoldBeforeInner {
            self.state.wait_hold(gate.clone()).await;
        }
        let response = self.inner.reconcile_publication(request).await;
        self.state.record_inner_response(&response);
        if mode == FaultMode::HoldAfterInner {
            self.state.wait_hold(gate).await;
        }
        self.apply_fault(false, response).await
    }
}

fn read_der(path: &std::path::Path) -> Vec<u8> {
    use rustls::pki_types::CertificateDer;
    use rustls::pki_types::pem::PemObject;
    let cert = CertificateDer::pem_file_iter(path)
        .expect("pem iterator")
        .next()
        .expect("one certificate")
        .expect("valid pem cert");
    cert.to_vec()
}

#[test]
#[ignore = "child process entry point launched by the authority_rpc_native parent tests"]
fn authority_rpc_native_child_server() {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .expect("runtime");
    runtime.block_on(async {
        let env = |name: &str| std::env::var(name).expect(name);
        let leaves = [
            read_der(std::path::Path::new(&env(ENV_LEAF_ONE))),
            read_der(std::path::Path::new(&env(ENV_LEAF_TWO))),
            read_der(std::path::Path::new(&env(ENV_LEAF_THREE))),
        ];
        let mut rig = NativeRig::ready_with_leaves("authority-child", leaves).await;
        let server_cert = std::fs::read(env(ENV_SERVER_CERT)).expect("server cert");
        let server_key = std::fs::read(env(ENV_SERVER_KEY)).expect("server key");
        let ca = std::fs::read(env(ENV_CA)).expect("ca");
        let tls = ServerTlsMaterial::new(server_cert, server_key, ca).expect("server tls");
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind child server");
        let port = listener.local_addr().expect("addr").port();
        let pid = std::process::id();
        println!("{READY_MARKER}pid={pid} port={port}");
        use std::io::Write;
        std::io::stdout().flush().expect("flush ready");

        let service = Arc::clone(&rig.service);
        let fault_state = Arc::new(FaultState::new());
        let adapter = FaultAdapter::new(AuthorityAdapter::new(service), Arc::clone(&fault_state));
        let server = AuthorityServer::new(tls, Arc::clone(&rig.service)).expect("authority server");
        let shutdown = tokio_util::sync::CancellationToken::new();
        let child_shutdown = shutdown.clone();
        let server_task = tokio::spawn(async move {
            server
                .serve_with(listener, child_shutdown, adapter)
                .await
                .expect("child server drain");
        });

        let mut last_attempt: Option<PublishAttempt> = None;
        let mut entry_rx: Option<tokio::sync::mpsc::UnboundedReceiver<()>> = None;
        let mut entry_release: Option<tokio::sync::watch::Sender<bool>> = None;
        let mut entry_arrivals = 0u64;
        let mut pre_arrived: Option<tokio::sync::oneshot::Receiver<()>> = None;
        let mut pre_arrived_seen = 0u64;
        let mut pre_release: Option<tokio::sync::oneshot::Sender<()>> = None;
        let mut hold_tx: Option<tokio::sync::watch::Sender<bool>> = None;

        let stdin = tokio::io::BufReader::new(tokio::io::stdin());
        let mut lines = stdin.lines();
        loop {
            let Ok(Some(line)) = lines.next_line().await else {
                break;
            };
            let mut parts = line.split_whitespace();
            let command = parts.next().unwrap_or("");
            match command {
                "PREPARE" => {
                    let tag = parts.next().expect("tag");
                    let value: i64 = parts.next().expect("value").parse().expect("value");
                    let pub_byte: u8 = parts.next().expect("pub").parse().expect("pub");
                    let prepared = rig
                        .prepare(RemoteBaseGeneration::Empty, tag, value)
                        .await;
                    let attempt = rig.attempt(
                        rig.pointer().revision().get(),
                        RemoteBaseGeneration::Empty,
                        &prepared,
                        pub_byte,
                    );
                    let wire = authority_codec::attempt_to_wire(&attempt);
                    println!("{ATTEMPT_MARKER}{}", hex_encode(&wire.encode_to_vec()));
                    last_attempt = Some(attempt);
                    println!("{OK_MARKER}");
                }
                "PREPARE_GEN2" => {
                    let tag = parts.next().expect("tag");
                    let value: i64 = parts.next().expect("value").parse().expect("value");
                    let pub_byte: u8 = parts.next().expect("pub").parse().expect("pub");
                    let epoch_value: u64 = parts.next().expect("epoch").parse().expect("epoch");
                    let committed = rig.current_committed();
                    let base_generation =
                        RemoteGeneration::new(committed.generation().get(), committed.manifest())
                            .unwrap();
                    let base =
                        RemoteBaseGeneration::Committed(base_generation.clone());
                    let prepared = rig.prepare(base.clone(), tag, value).await;
                    let attempt = PublishAttempt::new(
                        super::shard(),
                        recovery(1),
                        grant(epoch_value),
                        revision(rig.pointer().revision().get()),
                        base,
                        prepared.candidate().clone(),
                        publication(pub_byte),
                    )
                    .unwrap();
                    let wire = authority_codec::attempt_to_wire(&attempt);
                    println!("{ATTEMPT_MARKER}{}", hex_encode(&wire.encode_to_vec()));
                    last_attempt = Some(attempt);
                    println!("{OK_MARKER}");
                }
                "STATS" => {
                    if let Some(rx) = entry_rx.as_mut() {
                        while rx.try_recv().is_ok() {
                            entry_arrivals += 1;
                        }
                    }
                    if let Some(rx) = pre_arrived.as_mut()
                        && rx.try_recv().is_ok()
                    {
                        pre_arrived_seen = 1;
                    }
                    let (hold_arrived, hold_active) = fault_state.hold_stats();
                    let (inner_current, inner_other, inner_error) = fault_state.inner_stats();
                    let stats = rig.stats();
                    let counts = rig.object_counts();
                    let mutations = rig.object_mutations();
                    let shared = rig.service.shared_stats().snapshot();
                    let pointer_len = rig.pointer_bytes().len();
                    let pointer_rev = rig.pointer().revision().get();
                    let local_live = local_live_code(&rig);
                    let (
                        leader_present,
                        leader_lease,
                        leader_record_lease,
                        leader_term,
                    ) = rig.leader_key_observation();
                    let _ = last_attempt.as_ref();
                    println!(
                        "{STATS_MARKER}publish={} reconcile={} active_work={} gate_busy={} renewal_refusals={} rejections={} renewals={} creates={} swaps={} deletes={} puts={} pointer_len={} pointer_rev={} entry_arrivals={} pre_arrived={} hold_arrived={} hold_active={} inner_current={} inner_other={} inner_error={} connections={} peak_connections={} local_live={} leader_present={} leader_lease={} leader_record_lease={} leader_term={} {OK_MARKER}",
                        stats.publish_dispatched(),
                        stats.reconcile_dispatched(),
                        rig.active_work(),
                        stats.gate_busy(),
                        stats.renewal_refusals(),
                        stats.pre_dispatch_rejections(),
                        stats.renewals(),
                        counts.0,
                        counts.1,
                        counts.2,
                        mutations.0,
                        pointer_len,
                        pointer_rev,
                        entry_arrivals,
                        pre_arrived_seen,
                        hold_arrived,
                        hold_active,
                        inner_current,
                        inner_other,
                        inner_error,
                        shared.active_connections(),
                        shared.peak_accepted_connections(),
                        local_live,
                        leader_present,
                        leader_lease,
                        leader_record_lease,
                        leader_term,
                    );
                }
                "RENEW" => {
                    let pre_live = local_live_code(&rig);
                    let (
                        leader_present,
                        leader_lease,
                        leader_record_lease,
                        leader_term,
                    ) = rig.leader_key_observation();
                    let outcome = rig.service.renew().await;
                    let post_live = local_live_code(&rig);
                    let (renewed, live, kind) = match outcome {
                        RenewalOutcome::Renewed(_) => {
                            (true, post_live == 1, "Renewed".to_owned())
                        }
                        RenewalOutcome::Deferred => (false, false, "Deferred".to_owned()),
                        RenewalOutcome::Failed(error) => {
                            (false, false, format!("Failed({error:?})"))
                        }
                    };
                    println!(
                        "{RENEWAL_MARKER}renewed={} live={} outcome={kind} pre_live={pre_live} post_live={post_live} leader_present={leader_present} leader_lease={leader_lease} leader_record_lease={leader_record_lease} leader_term={leader_term}",
                        u8::from(renewed),
                        u8::from(live)
                    );
                    println!("{OK_MARKER}");
                }
                "EXPIRE_LEADER" => {
                    {
                        let mut coordinator = rig
                            .service
                            .coordinator_for_test()
                            .lock()
                            .await;
                        coordinator.tick().await.expect("refresh bounded local proof");
                    }
                    rig.expire_leader_lease();
                    println!("{OK_MARKER}");
                }
                "POINTER" => {
                    println!("{POINTER_MARKER}{}", hex_encode(&rig.pointer_bytes()));
                    println!("{OK_MARKER}");
                }
                "REVOKE1" => {
                    rig.revoke_incarnation_one().await;
                    println!("{OK_MARKER}");
                }
                "TAKEOVER" => {
                    rig.takeover_to_incarnation_two().await;
                    println!("{OK_MARKER}");
                }
                "ARM_ENTRY" => {
                    let (rx, tx) = rig.service.arm_service_entry();
                    entry_rx = Some(rx);
                    entry_release = Some(tx);
                    entry_arrivals = 0;
                    println!("{OK_MARKER}");
                }
                "RELEASE_ENTRY" => {
                    if let Some(tx) = entry_release.take() {
                        let _ = tx.send(true);
                    }
                    rig.service.disarm_service_entry();
                    println!("{OK_MARKER}");
                }
                "ARM_PRE_DISPATCH" => {
                    let (rx, tx) = rig.service.arm_pre_dispatch();
                    pre_arrived = Some(rx);
                    pre_arrived_seen = 0;
                    pre_release = Some(tx);
                    println!("{OK_MARKER}");
                }
                "ARM_PRE_DISPATCH_RELEASING_TURN" => {
                    let (rx, tx) = rig.service.arm_pre_dispatch_releasing_turn();
                    pre_arrived = Some(rx);
                    pre_arrived_seen = 0;
                    pre_release = Some(tx);
                    println!("{OK_MARKER}");
                }
                "RELEASE_PRE_DISPATCH" => {
                    if let Some(tx) = pre_release.take() {
                        let _ = tx.send(());
                    }
                    println!("{OK_MARKER}");
                }
                "FAULT" => {
                    let value: u8 = parts.next().unwrap_or("0").parse().expect("fault");
                    fault_state.set(value);
                    println!("{OK_MARKER}");
                }
                "HOLD_ARM" => {
                    hold_tx = Some(fault_state.arm_hold());
                    println!("{OK_MARKER}");
                }
                "HOLD_RELEASE" => {
                    if let Some(tx) = hold_tx.take() {
                        let _ = tx.send(true);
                    }
                    println!("{OK_MARKER}");
                }
                "CORRUPT_INTENT" => {
                    let pub_byte: u8 = parts.next().expect("pub").parse().expect("pub");
                    let committed = rig.current_committed();
                    let key = crate::publication::intent_key(
                        super::shard(),
                        CommittedGenerationId::new(committed.generation().get()).unwrap(),
                        PublicationId::from_bytes([pub_byte; 16]).unwrap(),
                    )
                    .unwrap();
                    rig.seed_raw_bytes(&key, &[0xff, 0x00, 0x01]);
                    println!("{OK_MARKER}");
                }
                "STOP" => {
                    shutdown.cancel();
                    server_task.await.expect("server task join");
                    let stats = rig.stats();
                    let shared = rig.service.shared_stats().snapshot();
                    println!(
                        "{STOPPED_MARKER}active_work={} publish={} reconcile={} connections={}",
                        rig.active_work(),
                        stats.publish_dispatched(),
                        stats.reconcile_dispatched(),
                        shared.active_connections(),
                    );
                    use std::io::Write;
                    std::io::stdout().flush().expect("flush stop");
                    break;
                }
                _ => println!("{OK_MARKER}"),
            }
        }
    });
}

// ---------------------------------------------------------------------------
// T1 — real mTLS identity, role, revocation and fresh channel boundary.
// ---------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn authority_rpc_native_t1_mtls_authentication_revocation_and_fresh_channel() {
    let dir = tempfile::tempdir().expect("tempdir");
    let fixture = pki::generate(dir.path());
    let mut child = AuthorityChild::spawn(dir.path(), &fixture).await;
    let attempt = child.prepare("m1", 1, 0xa1).await;
    let client = connect_default(&fixture, child.port, "search-node").await;

    let outcome = completed_result(
        client
            .publish_generation(
                header(CAP_PUBLISH_GENERATION_V1, 0x01),
                attempt.clone(),
                Duration::from_secs(5),
                &tokio_util::sync::CancellationToken::new(),
            )
            .await
            .expect("positive publish"),
    );
    assert!(matches!(
        outcome.result(),
        PublicationCallResult::Completed(ReconcileOutcome::CommittedCurrent)
    ));
    let stats = child.stats().await;
    assert_eq!(stats["publish"], 1);
    assert_eq!(stats["swaps"], 1);

    // Wrong CA, DNS, pinned server leaf, expired leaf, untrusted client CA and
    // mismatched key all fail the real TLS handshake at the client/transport.
    assert!(
        connect_with(
            &fixture,
            child.port,
            "search-node",
            fixture.server.fingerprint,
            fixture.ca_b_pem(),
            "localhost",
        )
        .await
        .is_err(),
        "wrong CA must fail"
    );
    assert!(
        connect_with(
            &fixture,
            child.port,
            "search-node",
            fixture.server.fingerprint,
            fixture.ca_a_pem(),
            "other.invalid",
        )
        .await
        .is_err(),
        "wrong DNS must fail"
    );
    assert!(
        connect_with(
            &fixture,
            child.port,
            "search-node",
            [0x5a; 32],
            fixture.ca_a_pem(),
            "localhost",
        )
        .await
        .is_err(),
        "wrong pin must fail"
    );
    let expired = &fixture.expired;
    let expired_tls = ClientTlsMaterial::new(
        expired.cert_pem(),
        expired.key_pem(),
        fixture.ca_a_pem(),
        "localhost",
    )
    .unwrap();
    let expired_cfg = AuthorityClientConfig::new(
        format!("https://127.0.0.1:{}", child.port),
        expired_tls,
        fixture.server.fingerprint,
    )
    .unwrap();
    if let Ok(expired_client) = AuthorityClient::connect(expired_cfg).await {
        let expired_result = expired_client
            .publish_generation(
                header(CAP_PUBLISH_GENERATION_V1, 0x07),
                attempt.clone(),
                Duration::from_secs(5),
                &tokio_util::sync::CancellationToken::new(),
            )
            .await;
        assert!(
            !matches!(expired_result, Ok(AuthorityCallResult::Outcome(_))),
            "expired client leaf must never dispatch"
        );
    }

    // Unenrolled CA-A leaf completes TLS then is refused by E before dispatch.
    let unenrolled = &fixture.unenrolled;
    let unenrolled_tls = ClientTlsMaterial::new(
        unenrolled.cert_pem(),
        unenrolled.key_pem(),
        fixture.ca_a_pem(),
        "localhost",
    )
    .unwrap();
    let unenrolled_cfg = AuthorityClientConfig::new(
        format!("https://127.0.0.1:{}", child.port),
        unenrolled_tls,
        fixture.server.fingerprint,
    )
    .unwrap();
    let unenrolled_client = AuthorityClient::connect(unenrolled_cfg)
        .await
        .expect("valid CA-A handshake");
    let error = unenrolled_client
        .publish_generation(
            header(CAP_PUBLISH_GENERATION_V1, 0x02),
            attempt.clone(),
            Duration::from_secs(5),
            &tokio_util::sync::CancellationToken::new(),
        )
        .await
        .expect_err("unenrolled leaf");
    assert_remote(error, ErrorCode::Unauthenticated);

    // Enrolled wrong-role principal is forbidden before any body dispatch.
    let wrong_role = connect_default(&fixture, child.port, "coordinator").await;
    let error = wrong_role
        .publish_generation(
            header(CAP_PUBLISH_GENERATION_V1, 0x03),
            attempt.clone(),
            Duration::from_secs(5),
            &tokio_util::sync::CancellationToken::new(),
        )
        .await
        .expect_err("wrong role");
    assert_remote(error, ErrorCode::Forbidden);

    // A valid attempt for a different shard is refused by exact scope.
    let mut wire = authority_codec::attempt_to_wire(&attempt);
    wire.shard.as_mut().unwrap().shard = 1;
    let wrong_shard = authority_codec::attempt_from_wire(&wire, None).unwrap();
    let error = client
        .publish_generation(
            header(CAP_PUBLISH_GENERATION_V1, 0x04),
            wrong_shard,
            Duration::from_secs(5),
            &tokio_util::sync::CancellationToken::new(),
        )
        .await
        .expect_err("wrong scope");
    assert_remote(error, ErrorCode::Forbidden);

    let before_revoke = child.stats().await;
    assert_eq!(before_revoke["publish"], 1, "refusals did not dispatch");
    assert_eq!(before_revoke["swaps"], 1);

    // Same live channel: durable revocation is observed freshly on the next
    // call and no new D04 dispatch occurs.
    child.command("REVOKE1").await;
    let error = client
        .publish_generation(
            header(CAP_PUBLISH_GENERATION_V1, 0x05),
            attempt.clone(),
            Duration::from_secs(5),
            &tokio_util::sync::CancellationToken::new(),
        )
        .await
        .expect_err("revoked on live channel");
    assert_remote(error, ErrorCode::Forbidden);
    let after_revoke = child.stats().await;
    assert_eq!(after_revoke["publish"], 1);
    assert_eq!(after_revoke["swaps"], 1);

    // Rotated credentials require a newly verified channel and fresh admission.
    child.command("TAKEOVER").await;
    let attempt2 = child.prepare_gen2("m2", 2, 0xb2, 2).await;
    let next_client = connect_default(&fixture, child.port, "aggregator").await;
    let _ = require_committed_current(
        next_client
            .publish_generation(
                header(CAP_PUBLISH_GENERATION_V1, 0x06),
                attempt2,
                Duration::from_secs(5),
                &tokio_util::sync::CancellationToken::new(),
            )
            .await,
        "authority_t1_second_publish",
    );
    let final_stats = child.stats().await;
    assert_eq!(final_stats["publish"], 2);
    assert_eq!(
        final_stats["swaps"], 3,
        "takeover owner installation plus two publishes"
    );
    let stopped = child.stop().await;
    assert_eq!(stopped["active_work"], 0);
    assert_eq!(stopped["connections"], 0);
}

// ---------------------------------------------------------------------------
// T2 — version, capability, header validation and D01 isolation.
// ---------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn authority_rpc_native_t2_version_capability_and_header_validation() {
    let dir = tempfile::tempdir().expect("tempdir");
    let fixture = pki::generate(dir.path());
    let mut child = AuthorityChild::spawn(dir.path(), &fixture).await;
    let attempt = child.prepare("c1", 1, 0xa1).await;
    let client = connect_default(&fixture, child.port, "search-node").await;
    let cancel = tokio_util::sync::CancellationToken::new();

    // Missing, optional-only, wrong and unknown required capabilities.
    let mut missing = header(0, 0x11);
    missing.required_capabilities.clear();
    for (label, input) in [
        ("missing", missing),
        (
            "optional-only",
            HeaderInput {
                optional_capabilities: vec![CAP_PUBLISH_GENERATION_V1],
                ..header(0, 0x12)
            },
        ),
        ("wrong", header(CAP_RECONCILE_PUBLICATION_V1, 0x13)),
        (
            "unknown",
            HeaderInput {
                required_capabilities: vec![CAP_PUBLISH_GENERATION_V1, 99],
                ..header(0, 0x14)
            },
        ),
    ] {
        let error = client
            .publish_generation(input, attempt.clone(), Duration::from_secs(5), &cancel)
            .await
            .unwrap_err();
        assert_remote(error, ErrorCode::UnsupportedRequiredCapability);
        let _ = label;
    }

    let mut version_two = header(CAP_PUBLISH_GENERATION_V1, 0x15);
    version_two.supported_versions = vec![2];
    let error = client
        .publish_generation(
            version_two,
            attempt.clone(),
            Duration::from_secs(5),
            &cancel,
        )
        .await
        .unwrap_err();
    assert_remote(error, ErrorCode::IncompatibleProtocol);

    // Malformed headers fail locally before any RPC dispatch.
    let mut malformed = Vec::new();
    let mut zero_id = header(CAP_PUBLISH_GENERATION_V1, 0x16);
    zero_id.request_id = vec![0u8; 16];
    malformed.push(zero_id);
    let mut duplicate_version = header(CAP_PUBLISH_GENERATION_V1, 0x17);
    duplicate_version.supported_versions = vec![1, 1];
    malformed.push(duplicate_version);
    let mut zero_cap = header(CAP_PUBLISH_GENERATION_V1, 0x18);
    zero_cap.required_capabilities = vec![0];
    malformed.push(zero_cap);
    let mut duplicate_cap = header(CAP_PUBLISH_GENERATION_V1, 0x19);
    duplicate_cap.required_capabilities = vec![3, 3];
    malformed.push(duplicate_cap);
    let mut overlap = header(CAP_PUBLISH_GENERATION_V1, 0x1a);
    overlap.optional_capabilities = vec![CAP_PUBLISH_GENERATION_V1];
    malformed.push(overlap);
    let mut zero_timeout = header(CAP_PUBLISH_GENERATION_V1, 0x1b);
    zero_timeout.timeout_ms = 0;
    malformed.push(zero_timeout);
    for input in malformed {
        let error = client
            .publish_generation(input, attempt.clone(), Duration::from_secs(5), &cancel)
            .await
            .unwrap_err();
        assert!(
            matches!(error, CallError::LocalValidation(_)),
            "expected local validation, got {error:?}"
        );
    }
    let before = child.stats().await;
    assert_eq!(before["publish"], 0, "all refusals had zero dispatch");

    // Exactly version 1 with capability 3 dispatches once.
    let outcome = completed_result(
        client
            .publish_generation(
                header(CAP_PUBLISH_GENERATION_V1, 0x21),
                attempt.clone(),
                Duration::from_secs(5),
                &cancel,
            )
            .await
            .expect("valid publish"),
    );
    assert!(matches!(
        outcome.result(),
        PublicationCallResult::Completed(ReconcileOutcome::CommittedCurrent)
    ));

    // Capability 4 succeeds for its own ReconcilePublication method.
    let intent = PublicationIntent::new(attempt, super::owner_at(1, 1, 1)).unwrap();
    let reconcile = completed_result(
        client
            .reconcile_publication(
                header(CAP_RECONCILE_PUBLICATION_V1, 0x22),
                intent,
                Duration::from_secs(5),
                &cancel,
            )
            .await
            .expect("valid reconcile"),
    );
    assert!(
        matches!(
            reconcile.result(),
            PublicationCallResult::Completed(ReconcileOutcome::CommittedCurrent)
        ),
        "reconcile immediately after the sole publish must be CURRENT, got {reconcile:?}"
    );
    let after = child.stats().await;
    assert_eq!(after["publish"], 1);
    assert_eq!(after["reconcile"], 1);
    let stopped = child.stop().await;
    assert_eq!(stopped["active_work"], 0);
}

// ---------------------------------------------------------------------------
// T3 — round trips, independent reply checks and exact message ceiling.
// ---------------------------------------------------------------------------

struct RawRequest {
    bytes: Vec<u8>,
}

impl prost::Message for RawRequest {
    fn encode_raw(&self, buf: &mut impl bytes::BufMut) {
        buf.put_slice(&self.bytes);
    }

    #[allow(deprecated)]
    fn merge_field(
        &mut self,
        _tag: u32,
        _wire_type: prost::encoding::WireType,
        _buf: &mut impl bytes::Buf,
        _ctx: prost::encoding::DecodeContext,
    ) -> Result<(), prost::DecodeError> {
        Err(prost::DecodeError::new("raw test request is encode-only"))
    }

    fn encoded_len(&self) -> usize {
        self.bytes.len()
    }

    fn clear(&mut self) {
        self.bytes.clear();
    }
}

fn pad_to(mut bytes: Vec<u8>, target: usize) -> Vec<u8> {
    assert!(target > bytes.len() + 3);
    let base = bytes.len();
    let tag = 0x7a_u8; // field 15, length-delimited
    let mut payload = target - base - 2;
    loop {
        let varint_len = if payload < 0x80 {
            1
        } else if payload < 0x4000 {
            2
        } else {
            3
        };
        if 1 + varint_len + payload == target - base {
            break;
        }
        payload = target - base - 1 - varint_len;
    }
    bytes.push(tag);
    let mut value = payload as u64;
    while value >= 0x80 {
        bytes.push((value as u8) | 0x80);
        value >>= 7;
    }
    bytes.push(value as u8);
    bytes.resize(target, 0);
    bytes
}

async fn raw_authority_channel(
    fixture: &pki::TestPki,
    port: u16,
    leaf_name: &str,
) -> tonic::transport::Channel {
    use tonic::transport::{Certificate, ClientTlsConfig, Endpoint, Identity};
    let leaf = fixture.client(leaf_name);
    let tls = ClientTlsConfig::new()
        .ca_certificate(Certificate::from_pem(fixture.ca_a_pem()))
        .identity(Identity::from_pem(leaf.cert_pem(), leaf.key_pem()))
        .domain_name("localhost");
    Endpoint::from_shared(format!("https://127.0.0.1:{port}"))
        .unwrap()
        .tls_config(tls)
        .unwrap()
        .connect_timeout(Duration::from_secs(3))
        .timeout(Duration::from_secs(5))
        .connect()
        .await
        .expect("raw verified channel")
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn authority_rpc_native_t3_roundtrip_reply_validation_and_message_limit() {
    let dir = tempfile::tempdir().expect("tempdir");
    let fixture = pki::generate(dir.path());
    let mut child = AuthorityChild::spawn(dir.path(), &fixture).await;
    let attempt1 = child.prepare("r1", 1, 0xa1).await;
    let client = connect_default(&fixture, child.port, "search-node").await;
    let cancel = tokio_util::sync::CancellationToken::new();

    let outcome1 = completed_result(
        client
            .publish_generation(
                header(CAP_PUBLISH_GENERATION_V1, 0x31),
                attempt1.clone(),
                Duration::from_secs(5),
                &cancel,
            )
            .await
            .expect("empty-base publish"),
    );
    assert!(matches!(
        outcome1.result(),
        PublicationCallResult::Completed(ReconcileOutcome::CommittedCurrent)
    ));

    // Committed-base round trip.
    let attempt2 = child.prepare_gen2("r2", 2, 0xb2, 1).await;
    let _ = require_committed_current(
        client
            .publish_generation(
                header(CAP_PUBLISH_GENERATION_V1, 0x32),
                attempt2.clone(),
                Duration::from_secs(5),
                &cancel,
            )
            .await,
        "authority_t3_second_publish",
    );

    let intent2 = PublicationIntent::new(attempt2.clone(), super::owner_at(1, 1, 1)).unwrap();
    let canonical = intent2.encode().unwrap();
    let positive = completed_result(
        client
            .reconcile_publication(
                header(CAP_RECONCILE_PUBLICATION_V1, 0x33),
                intent2.clone(),
                Duration::from_secs(5),
                &cancel,
            )
            .await
            .expect("canonical QINT reconcile"),
    );
    assert!(matches!(
        positive.result(),
        PublicationCallResult::Completed(ReconcileOutcome::CommittedCurrent)
    ));

    // Every altered reply field remains a typed unknown, never success or a
    // confirmed rejection, while the production operation still ran.
    let faults = [
        (1u8, "request id"),
        (2, "version"),
        (3, "method"),
        (4, "capability"),
        (6, "intent echo"),
        (7, "missing result"),
        (8, "missing outcome"),
        (9, "unspecified method"),
        (10, "zero conflict generation"),
        (11, "zero failure category"),
        (12, "missing failure oneof"),
        (13, "wrong echo kind"),
        (14, "bare status after submit"),
        (15, "malformed status after submit"),
        (17, "missing echo"),
        (18, "unknown admission enum"),
    ];
    for (fault, label) in faults {
        child.command(&format!("FAULT {fault}")).await;
        let before = child.stats().await;
        let result = client
            .reconcile_publication(
                header(CAP_RECONCILE_PUBLICATION_V1, 0x40 + fault),
                intent2.clone(),
                Duration::from_secs(5),
                &cancel,
            )
            .await
            .unwrap_or_else(|error| panic!("{label} returned pre-dispatch error {error:?}"));
        match result {
            AuthorityCallResult::Unknown(UnknownPublication::Reconcile {
                request_id,
                capability,
                intent,
            }) => {
                assert_eq!(request_id.as_bytes(), &[0x40 + fault; 16]);
                assert_eq!(capability, CAP_RECONCILE_PUBLICATION_V1);
                assert_eq!(intent, intent2);
            }
            other => panic!("{label} must be unknown, got {other:?}"),
        }
        let after = child.stats().await;
        assert_eq!(after["reconcile"], before["reconcile"] + 1, "{label} ran");
        assert_eq!(after["swaps"], before["swaps"], "{label} read-only");
    }

    // Attempt echo alteration on a publish reply.
    child.command("FAULT 5").await;
    let result = client
        .publish_generation(
            header(CAP_PUBLISH_GENERATION_V1, 0x61),
            attempt2.clone(),
            Duration::from_secs(5),
            &cancel,
        )
        .await
        .expect("altered publish reply is not transport error");
    assert!(matches!(
        result,
        AuthorityCallResult::Unknown(UnknownPublication::Publish { .. })
    ));
    // Impossible Cancelled result on a publish reply.
    child.command("FAULT 16").await;
    let result = client
        .publish_generation(
            header(CAP_PUBLISH_GENERATION_V1, 0x62),
            attempt2.clone(),
            Duration::from_secs(5),
            &cancel,
        )
        .await
        .expect("cancelled publish reply");
    assert!(matches!(
        result,
        AuthorityCallResult::Unknown(UnknownPublication::Publish { .. })
    ));
    child.command("FAULT 0").await;

    // Exact 16,384-byte wire requests reach the semantic handlers; one-over is
    // rejected by the transport ceiling before any dispatch. Independently
    // decode both padded bodies to prove the unknown field is semantically
    // ignored, so malformed Protobuf cannot satisfy the size refusal.
    let reconcile_request = awire::ReconcilePublicationRequest {
        header: Some(authority_codec::header_to_wire(&header(
            CAP_RECONCILE_PUBLICATION_V1,
            0x71,
        ))),
        shard: Some(authority_codec::shard_to_wire_public(intent2.shard())),
        canonical_intent: canonical,
    };
    let encoded = reconcile_request.encode_to_vec();
    let exact = pad_to(encoded.clone(), 16_384);
    let one_over = pad_to(encoded, 16_385);
    assert_eq!(exact.len(), 16_384);
    assert_eq!(one_over.len(), 16_385);
    assert_eq!(
        awire::ReconcilePublicationRequest::decode(exact.as_slice()).expect("exact decodes"),
        reconcile_request,
        "exact padded reconcile decodes to the original semantic request"
    );
    assert_eq!(
        awire::ReconcilePublicationRequest::decode(one_over.as_slice()).expect("one-over decodes"),
        reconcile_request,
        "one-over padded reconcile decodes to the original semantic request"
    );
    let channel = raw_authority_channel(&fixture, child.port, "search-node").await;
    let reconcile_path =
        "/quervant.internal.authority.v1.PublicationAuthority/ReconcilePublication";
    let publish_path = "/quervant.internal.authority.v1.PublicationAuthority/PublishGeneration";

    let before_exact = child.stats().await;
    let response = raw_authority_unary(&channel, reconcile_path, exact, &[])
        .await
        .expect("exact 16384 reconcile accepted");
    let outcome = authority_codec::outcome_from_reply(
        response.into_inner(),
        crate::service::ApplicationMethod::ReconcilePublication,
        RequestId::new(&[0x71; 16]).unwrap(),
        CAP_RECONCILE_PUBLICATION_V1,
        None,
        Some(&intent2),
    )
    .expect("exact limit semantic reply validates");
    assert!(matches!(
        outcome.result(),
        PublicationCallResult::Completed(ReconcileOutcome::CommittedCurrent)
    ));
    let after_exact = child.stats().await;
    assert_eq!(after_exact["reconcile"], before_exact["reconcile"] + 1);
    assert_eq!(after_exact["publish"], before_exact["publish"]);
    assert_eq!(after_exact["swaps"], before_exact["swaps"]);
    assert_eq!(after_exact["active_work"], 0);

    let before_over = child.stats().await;
    let one_over_result = raw_authority_unary(&channel, reconcile_path, one_over, &[]).await;
    let after_over = child.stats().await;
    assert_eq!(
        after_over["reconcile"], before_over["reconcile"],
        "one-over reconcile must never dispatch"
    );
    assert_eq!(
        after_over["publish"], before_over["publish"],
        "one-over reconcile must not dispatch publish"
    );
    assert_eq!(after_over["swaps"], before_over["swaps"]);
    assert_eq!(after_over["active_work"], 0);
    let error = one_over_result.expect_err("one-over reconcile rejected");
    assert_eq!(
        error.code(),
        tonic::Code::OutOfRange,
        "one-over reconcile status: {}",
        error.message()
    );
    assert!(
        error.details().is_empty(),
        "one-over reconcile must be a bare transport status, got {:?}",
        error.details()
    );

    // The same healthy channel still serves a canonical valid Reconcile after
    // the transport refusal, with one new dispatch and no pointer write.
    let valid_reconcile_request = awire::ReconcilePublicationRequest {
        header: Some(authority_codec::header_to_wire(&header(
            CAP_RECONCILE_PUBLICATION_V1,
            0x73,
        ))),
        shard: Some(authority_codec::shard_to_wire_public(intent2.shard())),
        canonical_intent: intent2.encode().unwrap(),
    };
    let before_valid_reconcile = child.stats().await;
    let response = raw_authority_unary(
        &channel,
        reconcile_path,
        valid_reconcile_request.encode_to_vec(),
        &[],
    )
    .await
    .expect("valid reconcile after refusal");
    let valid_reconcile = authority_codec::outcome_from_reply(
        response.into_inner(),
        crate::service::ApplicationMethod::ReconcilePublication,
        RequestId::new(&[0x73; 16]).unwrap(),
        CAP_RECONCILE_PUBLICATION_V1,
        None,
        Some(&intent2),
    )
    .expect("valid reconcile reply validates");
    assert!(matches!(
        valid_reconcile.result(),
        PublicationCallResult::Completed(ReconcileOutcome::CommittedCurrent)
    ));
    let after_valid_reconcile = child.stats().await;
    assert_eq!(
        after_valid_reconcile["reconcile"],
        before_valid_reconcile["reconcile"] + 1
    );
    assert_eq!(
        after_valid_reconcile["publish"],
        before_valid_reconcile["publish"]
    );
    assert_eq!(
        after_valid_reconcile["swaps"], before_valid_reconcile["swaps"],
        "valid reconcile writes no pointer"
    );
    assert_eq!(after_valid_reconcile["active_work"], 0);

    // The sibling PublishGeneration method enforces the same ceiling over an
    // already committed valid attempt.
    let publish_request = awire::PublishGenerationRequest {
        header: Some(authority_codec::header_to_wire(&header(
            CAP_PUBLISH_GENERATION_V1,
            0x72,
        ))),
        attempt: Some(authority_codec::attempt_to_wire(&attempt2)),
    };
    let publish_encoded = publish_request.encode_to_vec();
    let publish_exact = pad_to(publish_encoded.clone(), 16_384);
    let publish_one_over = pad_to(publish_encoded, 16_385);
    assert_eq!(publish_exact.len(), 16_384);
    assert_eq!(publish_one_over.len(), 16_385);
    assert_eq!(
        awire::PublishGenerationRequest::decode(publish_exact.as_slice())
            .expect("padded publish decodes"),
        publish_request,
        "exact padded publish decodes to the original semantic request"
    );
    assert_eq!(
        awire::PublishGenerationRequest::decode(publish_one_over.as_slice())
            .expect("one-over publish decodes"),
        publish_request,
        "one-over padded publish decodes to the original semantic request"
    );

    let before_publish_exact = child.stats().await;
    let response = raw_authority_unary(&channel, publish_path, publish_exact, &[])
        .await
        .expect("exact 16384 publish accepted");
    let publish_outcome = authority_codec::outcome_from_reply(
        response.into_inner(),
        crate::service::ApplicationMethod::PublishGeneration,
        RequestId::new(&[0x72; 16]).unwrap(),
        CAP_PUBLISH_GENERATION_V1,
        Some(&attempt2),
        None,
    )
    .expect("exact limit publish reply validates");
    assert!(matches!(
        publish_outcome.result(),
        PublicationCallResult::Completed(ReconcileOutcome::CommittedCurrent)
    ));
    let after_publish_exact = child.stats().await;
    assert_eq!(
        after_publish_exact["publish"],
        before_publish_exact["publish"] + 1,
        "exact-limit publish reaches D04 once"
    );
    assert_eq!(
        after_publish_exact["reconcile"],
        before_publish_exact["reconcile"]
    );
    assert_eq!(
        after_publish_exact["swaps"], before_publish_exact["swaps"],
        "already committed publish writes no second pointer swap"
    );
    assert_eq!(after_publish_exact["active_work"], 0);

    let before_publish_over = child.stats().await;
    let publish_one_over_result =
        raw_authority_unary(&channel, publish_path, publish_one_over, &[]).await;
    let after_publish_over = child.stats().await;
    assert_eq!(
        after_publish_over["publish"], before_publish_over["publish"],
        "one-over publish must never dispatch"
    );
    assert_eq!(
        after_publish_over["reconcile"],
        before_publish_over["reconcile"]
    );
    assert_eq!(after_publish_over["swaps"], before_publish_over["swaps"]);
    assert_eq!(after_publish_over["active_work"], 0);
    let error = publish_one_over_result.expect_err("one-over publish rejected");
    assert_eq!(
        error.code(),
        tonic::Code::OutOfRange,
        "one-over publish status: {}",
        error.message()
    );
    assert!(
        error.details().is_empty(),
        "one-over publish must be a bare transport status, got {:?}",
        error.details()
    );

    let valid_publish_request = awire::PublishGenerationRequest {
        header: Some(authority_codec::header_to_wire(&header(
            CAP_PUBLISH_GENERATION_V1,
            0x74,
        ))),
        attempt: Some(authority_codec::attempt_to_wire(&attempt2)),
    };
    let before_valid_publish = child.stats().await;
    let response = raw_authority_unary(
        &channel,
        publish_path,
        valid_publish_request.encode_to_vec(),
        &[],
    )
    .await
    .expect("valid publish after refusal");
    let valid_publish = authority_codec::outcome_from_reply(
        response.into_inner(),
        crate::service::ApplicationMethod::PublishGeneration,
        RequestId::new(&[0x74; 16]).unwrap(),
        CAP_PUBLISH_GENERATION_V1,
        Some(&attempt2),
        None,
    )
    .expect("valid publish reply validates");
    assert!(matches!(
        valid_publish.result(),
        PublicationCallResult::Completed(ReconcileOutcome::CommittedCurrent)
    ));
    let after_valid_publish = child.stats().await;
    assert_eq!(
        after_valid_publish["publish"],
        before_valid_publish["publish"] + 1
    );
    assert_eq!(
        after_valid_publish["reconcile"],
        before_valid_publish["reconcile"]
    );
    assert_eq!(
        after_valid_publish["swaps"], before_valid_publish["swaps"],
        "valid committed publish writes no pointer"
    );
    assert_eq!(after_valid_publish["active_work"], 0);

    let stopped = child.stop().await;
    assert_eq!(stopped["active_work"], 0);
}

// ---------------------------------------------------------------------------
// T4 — bounded admission, exclusive turn, client permits and channel reuse.
// ---------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn authority_rpc_native_t4_bounds_cancellation_and_channel_reuse() {
    let dir = tempfile::tempdir().expect("tempdir");
    let fixture = pki::generate(dir.path());
    let mut child = AuthorityChild::spawn(dir.path(), &fixture).await;
    let attempt = child.prepare("b1", 1, 0xa1).await;
    let client = Arc::new(connect_default(&fixture, child.port, "search-node").await);
    let cancel = tokio_util::sync::CancellationToken::new();

    // Server per-principal admission bound: hold four calls at the deterministic
    // service-entry barrier and require the fifth to be refused immediately.
    child.command("ARM_ENTRY").await;
    let phase_start = tokio::time::Instant::now();
    let cancellation_cutoff = phase_start + SATURATION_CANCELLATION_CUTOFF;
    let mut held = Vec::new();
    let mut held_tokens = Vec::new();
    for index in 0..4u8 {
        let client = Arc::clone(&client);
        let attempt = attempt.clone();
        let token = tokio_util::sync::CancellationToken::new();
        held_tokens.push(token.clone());
        held.push(tokio::spawn(async move {
            client
                .publish_generation(
                    header_with_timeout(CAP_PUBLISH_GENERATION_V1, 0x80 + index, 10_000),
                    attempt,
                    Duration::from_secs(10),
                    &token,
                )
                .await
        }));
    }
    let held_entry = child
        .wait_stats_until("T4 service-entry arrivals", cancellation_cutoff, |stats| {
            stats["entry_arrivals"] == 4 && stats["active_work"] == 4
        })
        .await;
    assert_eq!(held_entry["entry_arrivals"], 4);
    assert_eq!(held_entry["active_work"], 4);
    wait_available_calls(
        &client,
        4,
        cancellation_cutoff,
        "T4 service-entry saturation client permits",
    )
    .await;
    assert_eq!(client.available_calls(), 4, "four permits held");
    let overloaded = client
        .publish_generation(
            header(CAP_PUBLISH_GENERATION_V1, 0x85),
            attempt.clone(),
            Duration::from_secs(5),
            &cancel,
        )
        .await
        .expect_err("fifth principal call overloaded");
    assert_remote(overloaded, ErrorCode::ResourceExhausted);
    assert_eq!(client.available_calls(), 4, "overload consumed no permit");
    let before_cancel = child.stats().await;
    assert_eq!(before_cancel["entry_arrivals"], 4);
    assert_eq!(before_cancel["active_work"], 4);
    assert_eq!(before_cancel["publish"], 0, "no held call dispatched");
    for key in [
        "publish",
        "reconcile",
        "creates",
        "puts",
        "swaps",
        "deletes",
        "pointer_len",
        "pointer_rev",
    ] {
        assert_eq!(
            before_cancel[key], held_entry[key],
            "saturated entry state changed {key}"
        );
    }
    held_tokens[0].cancel();
    let entry_cancelled = child
        .wait_stats_until(
            "T4 service-entry cancellation capacity",
            cancellation_cutoff,
            |stats| stats["active_work"] == 3 && stats["entry_arrivals"] == 4,
        )
        .await;
    wait_available_calls(
        &client,
        5,
        cancellation_cutoff,
        "T4 service-entry cancellation client permit",
    )
    .await;
    assert_eq!(entry_cancelled["entry_arrivals"], 4);
    assert_eq!(entry_cancelled["active_work"], 3);
    assert_eq!(client.available_calls(), 5, "canceled permit recovered");
    for key in [
        "publish",
        "reconcile",
        "creates",
        "puts",
        "swaps",
        "deletes",
        "pointer_len",
        "pointer_rev",
    ] {
        assert_eq!(
            entry_cancelled[key], before_cancel[key],
            "service-entry cancellation changed {key}"
        );
    }
    let cancelled_entry = tokio::time::timeout(JOIN_WATCHDOG, held.remove(0))
        .await
        .expect("T4 canceled service-entry task joined")
        .expect("T4 canceled service-entry task");
    match cancelled_entry {
        Ok(AuthorityCallResult::Unknown(UnknownPublication::Publish {
            request_id,
            capability,
            attempt: returned,
        })) => {
            assert_eq!(request_id, RequestId::new(&[0x80; 16]).unwrap());
            assert_eq!(capability, CAP_PUBLISH_GENERATION_V1);
            assert_eq!(returned, attempt);
        }
        other => panic!("service-entry cancellation must be typed unknown, got {other:?}"),
    }
    let replacement = {
        let client = Arc::clone(&client);
        let attempt = attempt.clone();
        let token = tokio_util::sync::CancellationToken::new();
        held_tokens.push(token.clone());
        tokio::spawn(async move {
            client
                .publish_generation(
                    header_with_timeout(CAP_PUBLISH_GENERATION_V1, 0x86, 10_000),
                    attempt,
                    Duration::from_secs(10),
                    &token,
                )
                .await
        })
    };
    let refilled = child
        .wait_stats_until(
            "T4 service-entry refilled capacity",
            cancellation_cutoff,
            |stats| stats["entry_arrivals"] == 5 && stats["active_work"] == 4,
        )
        .await;
    wait_available_calls(
        &client,
        4,
        cancellation_cutoff,
        "T4 service-entry refill client permits",
    )
    .await;
    assert_eq!(refilled["entry_arrivals"], 5);
    assert_eq!(refilled["active_work"], 4);
    assert_eq!(client.available_calls(), 4, "replacement holds one permit");
    for key in [
        "publish",
        "reconcile",
        "creates",
        "puts",
        "swaps",
        "deletes",
        "pointer_len",
        "pointer_rev",
    ] {
        assert_eq!(
            refilled[key], before_cancel[key],
            "service-entry refill changed {key}"
        );
    }
    let refilled_overload = client
        .publish_generation(
            header(CAP_PUBLISH_GENERATION_V1, 0x87),
            attempt.clone(),
            Duration::from_secs(5),
            &cancel,
        )
        .await
        .expect_err("refilled principal call overloaded");
    assert_remote(refilled_overload, ErrorCode::ResourceExhausted);
    let refused_stats = child.stats().await;
    assert_eq!(
        refused_stats["entry_arrivals"], 5,
        "refusal stayed pre-entry"
    );
    assert_eq!(refused_stats["active_work"], 4);
    assert_eq!(client.available_calls(), 4);
    for key in [
        "publish",
        "reconcile",
        "creates",
        "puts",
        "swaps",
        "deletes",
        "pointer_len",
        "pointer_rev",
    ] {
        assert_eq!(
            refused_stats[key], before_cancel[key],
            "refilled refusal changed {key}"
        );
    }
    child.command("RELEASE_ENTRY").await;
    let mut outcomes = 0u64;
    let mut busy = 0u64;
    held.push(replacement);
    for task in held {
        let joined = tokio::time::timeout(JOIN_WATCHDOG, task)
            .await
            .expect("T4 held entry call joined under finite bound")
            .expect("T4 held entry task");
        match joined {
            Ok(AuthorityCallResult::Outcome(_)) => outcomes += 1,
            Ok(other) => panic!("held call returned unknown: {other:?}"),
            Err(error) => {
                assert_remote(error, ErrorCode::ResourceExhausted);
                busy += 1;
            }
        }
    }
    assert!(outcomes >= 1, "at least one admitted call dispatched");
    assert_eq!(outcomes + busy, 4);
    let after_held = child.stats().await;
    assert_eq!(after_held["entry_arrivals"], 5);
    assert_eq!(after_held["active_work"], 0);
    assert_eq!(after_held["reconcile"], before_cancel["reconcile"]);
    assert_eq!(after_held["swaps"], 1, "at most one D04 CAS");
    assert_eq!(
        after_held["pointer_rev"],
        before_cancel["pointer_rev"] + 1,
        "one pointer revision from the single CAS"
    );
    assert!(after_held["publish"] >= 1 && after_held["publish"] <= 4);
    assert_eq!(
        client.available_calls(),
        8,
        "all client permits released after entry phase"
    );
    assert_eq!(
        after_held["peak_connections"], 1,
        "one healthy channel reused"
    );

    // Exclusive Coordinator turn: hold one call after issuance but before D04
    // dispatch; a concurrent second call is promptly ResourceExhausted with no
    // extra dispatch, then the first completes exactly once.
    let attempt2 = child.prepare_gen2("b2", 2, 0xb2, 1).await;
    child.command("ARM_PRE_DISPATCH").await;
    let paused_baseline = child.stats().await;
    let client_a = Arc::clone(&client);
    let attempt_a = attempt2.clone();
    let cancel_a = cancel.clone();
    let first = tokio::spawn(async move {
        client_a
            .publish_generation(
                header(CAP_PUBLISH_GENERATION_V1, 0x90),
                attempt_a,
                Duration::from_secs(10),
                &cancel_a,
            )
            .await
    });
    let witness = child
        .wait_stats(
            "T4 pre-dispatch arrival witness",
            ARRIVAL_WATCHDOG,
            |stats| {
                stats["pre_arrived"] == 1
                    && stats["active_work"] == 1
                    && stats["publish"] == paused_baseline["publish"]
                    && stats["reconcile"] == paused_baseline["reconcile"]
                    && stats["creates"] == paused_baseline["creates"]
                    && stats["puts"] == paused_baseline["puts"]
                    && stats["swaps"] == paused_baseline["swaps"]
                    && stats["deletes"] == paused_baseline["deletes"]
            },
        )
        .await;
    assert_eq!(witness["pre_arrived"], 1, "paused call reached the gate");
    assert_eq!(
        witness["active_work"], 1,
        "only the paused call is admitted"
    );
    for key in [
        "publish",
        "reconcile",
        "creates",
        "puts",
        "swaps",
        "deletes",
    ] {
        assert_eq!(
            witness[key], paused_baseline[key],
            "pre-dispatch witness changed {key}"
        );
    }
    let second = client
        .publish_generation(
            header(CAP_PUBLISH_GENERATION_V1, 0x91),
            attempt2.clone(),
            Duration::from_secs(5),
            &cancel,
        )
        .await
        .expect_err("gate busy");
    assert_remote(second, ErrorCode::ResourceExhausted);
    let during = child.stats().await;
    assert_eq!(
        during["publish"], after_held["publish"],
        "paused call has not dispatched"
    );
    assert_eq!(during["swaps"], 1);
    assert_eq!(during["pre_arrived"], 1, "arrival witness remains latched");
    assert_eq!(during["creates"], paused_baseline["creates"]);
    assert_eq!(during["puts"], paused_baseline["puts"]);
    assert_eq!(during["deletes"], paused_baseline["deletes"]);
    assert!(during["gate_busy"] >= 1);
    child.command("RELEASE_PRE_DISPATCH").await;
    let first_joined = tokio::time::timeout(JOIN_WATCHDOG, first)
        .await
        .expect("T4 pre-dispatch publish joined under finite bound")
        .expect("T4 pre-dispatch task");
    let first_outcome = completed_result(first_joined.expect("first call"));
    assert!(matches!(
        first_outcome.result(),
        PublicationCallResult::Completed(ReconcileOutcome::CommittedCurrent)
    ));
    let after_first = child
        .wait_stats("T4 pre-dispatch call drained", ARRIVAL_WATCHDOG, |stats| {
            stats["active_work"] == 0
        })
        .await;
    assert_eq!(after_first["publish"], after_held["publish"] + 1);
    assert_eq!(after_first["swaps"], 2);
    assert_eq!(after_first["active_work"], 0);

    // Client call-permit bound: hold eight requests before they reach E, assert
    // the ninth is a prompt local ResourceExhausted with no retry or submission.
    let intent = PublicationIntent::new(attempt2, super::owner_at(1, 1, 1)).unwrap();
    child.command("HOLD_ARM").await;
    child.command("FAULT 20").await;
    let before_hold = child.stats().await;
    let phase_start = tokio::time::Instant::now();
    let cancellation_cutoff = phase_start + SATURATION_CANCELLATION_CUTOFF;
    let mut pending = Vec::new();
    let mut pending_tokens = Vec::new();
    for index in 0..8u8 {
        let client = Arc::clone(&client);
        let intent = intent.clone();
        let token = tokio_util::sync::CancellationToken::new();
        pending_tokens.push(token.clone());
        pending.push(tokio::spawn(async move {
            client
                .reconcile_publication(
                    header_with_timeout(CAP_RECONCILE_PUBLICATION_V1, 0xa0 + index, 10_000),
                    intent,
                    Duration::from_secs(10),
                    &token,
                )
                .await
        }));
    }
    let hold_witness = child
        .wait_stats_until("T4 fault-hold arrivals", cancellation_cutoff, |stats| {
            stats["hold_arrived"] == 8 && stats["hold_active"] == 8
        })
        .await;
    assert_eq!(hold_witness["hold_arrived"], 8);
    assert_eq!(hold_witness["hold_active"], 8);
    assert_eq!(hold_witness["active_work"], 0, "holds precede E admission");
    wait_available_calls(
        &client,
        0,
        cancellation_cutoff,
        "T4 fault-hold saturation client permits",
    )
    .await;
    assert_eq!(client.available_calls(), 0, "all eight permits held");
    let before_refusal = child.stats().await;
    assert_eq!(before_refusal["hold_arrived"], 8);
    assert_eq!(before_refusal["hold_active"], 8);
    assert_eq!(before_refusal["active_work"], 0);
    assert_eq!(before_refusal["reconcile"], before_hold["reconcile"]);
    assert_eq!(before_refusal["publish"], before_hold["publish"]);
    let ninth = client
        .reconcile_publication(
            header(CAP_RECONCILE_PUBLICATION_V1, 0xaa),
            intent.clone(),
            Duration::from_secs(5),
            &cancel,
        )
        .await
        .expect_err("ninth caller overloaded");
    assert!(
        matches!(ninth, CallError::LocalValidation(ref error) if error.code() == ErrorCode::ResourceExhausted),
        "expected local overload, got {ninth:?}"
    );
    let before_cancel = child.stats().await;
    assert_eq!(before_cancel["hold_arrived"], 8);
    assert_eq!(before_cancel["hold_active"], 8);
    assert_eq!(before_cancel["active_work"], 0);
    for key in [
        "publish",
        "reconcile",
        "creates",
        "puts",
        "swaps",
        "deletes",
        "pointer_len",
        "pointer_rev",
    ] {
        assert_eq!(
            before_cancel[key], before_refusal[key],
            "ninth local refusal changed {key}"
        );
    }
    pending_tokens[0].cancel();
    let hold_cancelled = child
        .wait_stats_until(
            "T4 fault-hold cancellation capacity",
            cancellation_cutoff,
            |stats| stats["hold_arrived"] == 8 && stats["hold_active"] == 7,
        )
        .await;
    wait_available_calls(
        &client,
        1,
        cancellation_cutoff,
        "T4 fault-hold cancellation client permit",
    )
    .await;
    assert_eq!(hold_cancelled["hold_arrived"], 8);
    assert_eq!(hold_cancelled["hold_active"], 7);
    assert_eq!(
        hold_cancelled["active_work"], 0,
        "hold remains pre-admission"
    );
    assert_eq!(client.available_calls(), 1, "canceled permit recovered");
    for key in [
        "publish",
        "reconcile",
        "creates",
        "puts",
        "swaps",
        "deletes",
        "pointer_len",
        "pointer_rev",
    ] {
        assert_eq!(
            hold_cancelled[key], before_cancel[key],
            "fault-hold cancellation changed {key}"
        );
    }
    let cancelled_hold = tokio::time::timeout(JOIN_WATCHDOG, pending.remove(0))
        .await
        .expect("T4 canceled fault-hold task joined")
        .expect("T4 canceled fault-hold task");
    match cancelled_hold {
        Ok(AuthorityCallResult::Unknown(UnknownPublication::Reconcile {
            request_id,
            capability,
            intent: returned,
        })) => {
            assert_eq!(request_id, RequestId::new(&[0xa0; 16]).unwrap());
            assert_eq!(capability, CAP_RECONCILE_PUBLICATION_V1);
            assert_eq!(returned, intent);
        }
        other => panic!("fault-hold cancellation must be typed unknown, got {other:?}"),
    }
    let replacement = {
        let client = Arc::clone(&client);
        let intent = intent.clone();
        let token = tokio_util::sync::CancellationToken::new();
        pending_tokens.push(token.clone());
        tokio::spawn(async move {
            client
                .reconcile_publication(
                    header_with_timeout(CAP_RECONCILE_PUBLICATION_V1, 0xab, 10_000),
                    intent,
                    Duration::from_secs(10),
                    &token,
                )
                .await
        })
    };
    let hold_refilled = child
        .wait_stats_until(
            "T4 fault-hold refilled capacity",
            cancellation_cutoff,
            |stats| stats["hold_arrived"] == 9 && stats["hold_active"] == 8,
        )
        .await;
    wait_available_calls(
        &client,
        0,
        cancellation_cutoff,
        "T4 fault-hold refill client permits",
    )
    .await;
    assert_eq!(hold_refilled["hold_arrived"], 9);
    assert_eq!(hold_refilled["hold_active"], 8);
    assert_eq!(hold_refilled["active_work"], 0);
    assert_eq!(client.available_calls(), 0, "replacement holds one permit");
    for key in [
        "publish",
        "reconcile",
        "creates",
        "puts",
        "swaps",
        "deletes",
        "pointer_len",
        "pointer_rev",
    ] {
        assert_eq!(
            hold_refilled[key], before_cancel[key],
            "fault-hold refill changed {key}"
        );
    }
    let tenth = client
        .reconcile_publication(
            header(CAP_RECONCILE_PUBLICATION_V1, 0xac),
            intent.clone(),
            Duration::from_secs(5),
            &cancel,
        )
        .await
        .expect_err("tenth caller overloaded");
    assert!(
        matches!(tenth, CallError::LocalValidation(ref error) if error.code() == ErrorCode::ResourceExhausted),
        "expected local overload, got {tenth:?}"
    );
    let refused_hold = child.stats().await;
    assert_eq!(refused_hold["hold_arrived"], 9, "refusal reached no hold");
    assert_eq!(refused_hold["hold_active"], 8);
    assert_eq!(refused_hold["active_work"], 0);
    assert_eq!(client.available_calls(), 0);
    for key in [
        "publish",
        "reconcile",
        "creates",
        "puts",
        "swaps",
        "deletes",
        "pointer_len",
        "pointer_rev",
    ] {
        assert_eq!(
            refused_hold[key], before_cancel[key],
            "refilled fault-hold refusal changed {key}"
        );
    }
    child.command("HOLD_RELEASE").await;
    pending.push(replacement);
    let mut reconcile_outcomes = 0u64;
    let mut reconcile_busy = 0u64;
    for task in pending {
        let joined = tokio::time::timeout(JOIN_WATCHDOG, task)
            .await
            .expect("T4 released reconcile call joined under finite bound")
            .expect("T4 pending reconcile task");
        match joined {
            Ok(AuthorityCallResult::Outcome(_)) => reconcile_outcomes += 1,
            Ok(other) => panic!("released call unknown: {other:?}"),
            Err(error) => {
                assert_remote(error, ErrorCode::ResourceExhausted);
                reconcile_busy += 1;
            }
        }
    }
    assert!(reconcile_outcomes >= 1);
    assert_eq!(reconcile_outcomes + reconcile_busy, 8);
    let after_hold = child
        .wait_stats("T4 fault holds drained", ARRIVAL_WATCHDOG, |stats| {
            stats["hold_active"] == 0 && stats["active_work"] == 0
        })
        .await;
    assert_eq!(after_hold["hold_arrived"], 9);
    assert_eq!(after_hold["hold_active"], 0, "live holds released");
    assert_eq!(after_hold["active_work"], 0);
    wait_available_calls(
        &client,
        8,
        tokio::time::Instant::now() + ARRIVAL_WATCHDOG,
        "T4 fault-hold drain client permits",
    )
    .await;
    assert_eq!(
        client.available_calls(),
        8,
        "permits released after completion"
    );
    child.command("FAULT 0").await;
    let final_stats = child.stats().await;
    assert_eq!(final_stats["hold_active"], 0);
    assert_eq!(
        final_stats["reconcile"],
        before_hold["reconcile"] + reconcile_outcomes,
        "only admitted calls dispatched and refusals did no work"
    );
    assert_eq!(final_stats["publish"], before_hold["publish"]);
    assert_eq!(final_stats["creates"], before_hold["creates"]);
    assert_eq!(final_stats["puts"], before_hold["puts"]);
    assert_eq!(final_stats["swaps"], before_hold["swaps"]);
    assert_eq!(final_stats["deletes"], before_hold["deletes"]);
    assert_eq!(final_stats["pointer_len"], before_hold["pointer_len"]);
    assert_eq!(final_stats["pointer_rev"], before_hold["pointer_rev"]);
    assert_eq!(
        final_stats["peak_connections"], 1,
        "no extra handshake across repeated calls"
    );

    // Each call above was admitted freshly: a revoked principal on the same
    // channel is refused even though the channel previously succeeded.
    child.command("REVOKE1").await;
    let error = client
        .reconcile_publication(
            header(CAP_RECONCILE_PUBLICATION_V1, 0xab),
            intent,
            Duration::from_secs(5),
            &cancel,
        )
        .await
        .expect_err("revoked after reuse");
    assert_remote(error, ErrorCode::Forbidden);
    let stopped = child.stop().await;
    assert_eq!(stopped["active_work"], 0);
}

// ---------------------------------------------------------------------------
// T5 — stale binding, takeover, historical reconciliation and rotated creds.
// ---------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn authority_rpc_native_t5_revocation_takeover_and_historical_boundary() {
    let dir = tempfile::tempdir().expect("tempdir");
    let fixture = pki::generate(dir.path());
    let mut child = AuthorityChild::spawn(dir.path(), &fixture).await;
    let attempt = child.prepare("h1", 1, 0xa1).await;
    let intent = PublicationIntent::new(attempt.clone(), super::owner_at(1, 1, 1)).unwrap();
    let old_client = connect_default(&fixture, child.port, "search-node").await;
    let cancel = tokio_util::sync::CancellationToken::new();
    let outcome = completed_result(
        old_client
            .publish_generation(
                header(CAP_PUBLISH_GENERATION_V1, 0xb1),
                attempt.clone(),
                Duration::from_secs(5),
                &cancel,
            )
            .await
            .expect("initial publish"),
    );
    assert!(matches!(
        outcome.result(),
        PublicationCallResult::Completed(ReconcileOutcome::CommittedCurrent)
    ));

    // Takeover to incarnation two: the old connection cannot publish or
    // reconcile after membership loss/binding rotation, even without a new
    // handshake; the replacement credentials use a new verified channel.
    child.command("TAKEOVER").await;
    let error = old_client
        .publish_generation(
            header(CAP_PUBLISH_GENERATION_V1, 0xb2),
            attempt.clone(),
            Duration::from_secs(5),
            &cancel,
        )
        .await
        .expect_err("old incarnation publish refused");
    assert_remote(error, ErrorCode::Forbidden);
    let before = child.stats().await;
    assert_eq!(before["publish"], 1);
    assert_eq!(
        before["swaps"], 2,
        "publish plus takeover owner installation"
    );

    // Post-takeover reconciliation of the still-current generation remains
    // allowed for the exact still authenticated, unrevoked original owner.
    let historical = completed_result(
        old_client
            .reconcile_publication(
                header(CAP_RECONCILE_PUBLICATION_V1, 0xb3),
                intent.clone(),
                Duration::from_secs(5),
                &cancel,
            )
            .await
            .expect("current owner reconcile after takeover"),
    );
    assert!(
        matches!(
            historical.result(),
            PublicationCallResult::Completed(ReconcileOutcome::CommittedCurrent)
        ),
        "takeover leaves generation one CURRENT, got {historical:?}"
    );
    let after_hist = child.stats().await;
    assert_eq!(after_hist["swaps"], 2, "reconcile writes no pointer");
    assert_eq!(after_hist["reconcile"], 1);

    // Expire the owned leader lease and expose the exact typed renewal result.
    // The completed failure must keep new RPC publication refused before D04
    // while exact-intent RPC reconciliation still reaches D04 read-only.
    let refresh = child.stats().await;
    child.command("EXPIRE_LEADER").await;
    let (renewed, live, renewal_outcome) = child.renew_typed().await;
    assert!(!renewed && !live);
    assert_eq!(
        renewal_outcome, "Failed(NotLeader)",
        "expired native leader lease must expose exact typed failure"
    );
    let refused_after_failure = old_client
        .publish_generation(
            header(CAP_PUBLISH_GENERATION_V1, 0xb7),
            attempt.clone(),
            Duration::from_secs(5),
            &cancel,
        )
        .await
        .expect_err("failed renewal refuses RPC publication before D04");
    assert_remote(refused_after_failure, ErrorCode::Unavailable);
    let after_failure = child.stats().await;
    assert_eq!(
        after_failure["publish"], refresh["publish"],
        "failed-renewal publication refusal reaches no D04 dispatch"
    );
    assert_eq!(
        after_failure["swaps"], refresh["swaps"],
        "failed-renewal publication refusal writes no pointer"
    );
    assert_eq!(
        after_failure["renewals"], refresh["renewals"],
        "failed renewal is not counted as established"
    );
    let reconciled_after_failure = completed_result(
        old_client
            .reconcile_publication(
                header(CAP_RECONCILE_PUBLICATION_V1, 0xb8),
                intent.clone(),
                Duration::from_secs(5),
                &cancel,
            )
            .await
            .expect("RPC reconcile after failed renewal"),
    );
    assert!(matches!(
        reconciled_after_failure.result(),
        PublicationCallResult::Completed(ReconcileOutcome::CommittedCurrent)
    ));
    let after_failed_reconcile = child.stats().await;
    assert_eq!(
        after_failed_reconcile["reconcile"],
        after_failure["reconcile"] + 1,
        "RPC reconcile after failed renewal reaches D04 exactly once"
    );
    assert_eq!(
        after_failed_reconcile["swaps"], after_failure["swaps"],
        "RPC reconcile writes no pointer"
    );
    assert_eq!(after_failed_reconcile["creates"], after_failure["creates"]);
    assert_eq!(after_failed_reconcile["puts"], after_failure["puts"]);
    assert_eq!(after_failed_reconcile["deletes"], after_failure["deletes"]);

    // Reacquire a fresh bounded proof before the successor publication control.
    assert!(
        child.renew().await,
        "fresh owned-lease reacquisition after failure must establish proof"
    );

    // Revocation of the original owner denies even historical reconciliation.
    child.command("REVOKE1").await;
    let error = old_client
        .reconcile_publication(
            header(CAP_RECONCILE_PUBLICATION_V1, 0xb4),
            intent.clone(),
            Duration::from_secs(5),
            &cancel,
        )
        .await
        .expect_err("revoked historical owner");
    assert_remote(error, ErrorCode::Forbidden);
    let after_revoke = child.stats().await;
    assert_eq!(after_revoke["reconcile"], 2);

    // Replacement credentials on a newly verified channel succeed for the new
    // generation, proving the refusal was about fresh E admission not transport.
    let attempt2 = child.prepare_gen2("h2", 2, 0xb5, 2).await;
    let new_client = connect_default(&fixture, child.port, "aggregator").await;
    let _ = require_committed_current(
        new_client
            .publish_generation(
                header(CAP_PUBLISH_GENERATION_V1, 0xb6),
                attempt2,
                Duration::from_secs(5),
                &cancel,
            )
            .await,
        "authority_t5_second_publish",
    );
    let final_stats = child.stats().await;
    assert_eq!(final_stats["publish"], 2);
    assert_eq!(
        final_stats["swaps"], 3,
        "takeover owner installation plus two publishes"
    );
    let stopped = child.stop().await;
    assert_eq!(stopped["active_work"], 0);
}

// ---------------------------------------------------------------------------
// T6 — deadline, cancellation, lost acknowledgment and reconciliation cleanup.
// ---------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn authority_rpc_native_t6_deadline_cancellation_uncertainty_and_cleanup() {
    let dir = tempfile::tempdir().expect("tempdir");
    let fixture = pki::generate(dir.path());
    let mut child = AuthorityChild::spawn(dir.path(), &fixture).await;
    let attempt = child.prepare("u1", 1, 0xa1).await;
    let intent = PublicationIntent::new(attempt.clone(), super::owner_at(1, 1, 1)).unwrap();
    let client = Arc::new(connect_default(&fixture, child.port, "search-node").await);

    // Pre-cancelled client call is definite local refusal with zero submission.
    let cancelled = tokio_util::sync::CancellationToken::new();
    cancelled.cancel();
    let error = client
        .publish_generation(
            header(CAP_PUBLISH_GENERATION_V1, 0xc1),
            attempt.clone(),
            Duration::from_secs(5),
            &cancelled,
        )
        .await
        .unwrap_err();
    assert!(
        matches!(error, CallError::LocalValidation(ref e) if e.code() == ErrorCode::Cancelled),
        "pre-cancel local: {error:?}"
    );

    // Deadline before dispatch: pause after issuance but before D04 dispatch;
    // require the explicit arrival witness, then allow the 8-second deadline to
    // expire with zero provider work. Observe child cleanup before releasing the
    // barrier under a cutoff that precedes the independent 12-second handler timeout.
    child.command("ARM_PRE_DISPATCH_RELEASING_TURN").await;
    let deadline_baseline = child.stats().await;
    let mut short = header(CAP_PUBLISH_GENERATION_V1, 0xc2);
    short.timeout_ms = 8_000;
    // Refresh the same owned leader proof immediately before the deliberate
    // eight-second pre-dispatch phase. The original proof is valid for at most
    // 12 local seconds, so setup plus the phase can otherwise age it out before
    // the post-phase renewal even though no D04 publication was dispatched.
    let pre_phase_renewal = child.renew_typed_observation().await;
    let pre_phase_stats = child.stats().await;
    assert!(
        pre_phase_renewal.renewed
            && pre_phase_renewal.live
            && pre_phase_renewal.outcome == "Renewed"
            && pre_phase_renewal.post_live == 1
            && pre_phase_renewal.leader_present == 1
            && pre_phase_renewal.leader_lease > 0
            && pre_phase_renewal.leader_record_lease == pre_phase_renewal.leader_lease,
        "T6 pre-phase renewal must establish a fresh live leader proof: renewal={pre_phase_renewal:?} stats={pre_phase_stats:?}"
    );
    for key in [
        "publish",
        "reconcile",
        "creates",
        "puts",
        "swaps",
        "deletes",
        "pointer_len",
        "pointer_rev",
    ] {
        assert_eq!(
            pre_phase_stats[key], deadline_baseline[key],
            "T6 pre-phase renewal changed {key}"
        );
    }
    assert_eq!(
        pre_phase_stats["renewals"],
        deadline_baseline["renewals"] + 1,
        "T6 pre-phase renewal established exactly one fresh proof"
    );
    assert_eq!(
        pre_phase_stats["renewal_refusals"], deadline_baseline["renewal_refusals"],
        "T6 pre-phase renewal was not refused"
    );
    let deadline_started = tokio::time::Instant::now();
    let deadline_cutoff = deadline_started + DEADLINE_CLEANUP_CUTOFF;
    let deadline_client = Arc::clone(&client);
    let deadline_attempt = attempt.clone();
    let deadline_task = tokio::spawn(async move {
        deadline_client
            .publish_generation(
                short,
                deadline_attempt,
                Duration::from_secs(8),
                &tokio_util::sync::CancellationToken::new(),
            )
            .await
    });
    let deadline_witness = child
        .wait_stats(
            "T6 pre-dispatch deadline arrival witness",
            ARRIVAL_WATCHDOG,
            |stats| {
                stats["pre_arrived"] == 1
                    && stats["active_work"] == 1
                    && stats["publish"] == deadline_baseline["publish"]
                    && stats["reconcile"] == deadline_baseline["reconcile"]
                    && stats["creates"] == deadline_baseline["creates"]
                    && stats["puts"] == deadline_baseline["puts"]
                    && stats["swaps"] == deadline_baseline["swaps"]
                    && stats["deletes"] == deadline_baseline["deletes"]
            },
        )
        .await;
    assert_eq!(deadline_witness["pre_arrived"], 1);
    assert_eq!(deadline_witness["active_work"], 1);
    for key in [
        "publish",
        "reconcile",
        "creates",
        "puts",
        "swaps",
        "deletes",
        "pointer_len",
        "pointer_rev",
    ] {
        assert_eq!(
            deadline_witness[key], deadline_baseline[key],
            "deadline witness changed {key}"
        );
    }
    // Pace one production renewal toward the middle of the held eight-second
    // phase using the real clock. Timing only schedules the command; the
    // request must still be held before, during and after that single renewal.
    let renewal_at = deadline_started + Duration::from_secs(4);
    tokio::time::sleep_until(renewal_at).await;
    let renewal_cutoff = deadline_started + Duration::from_secs(7);
    let before_in_phase = child.stats().await;
    for key in [
        "publish",
        "reconcile",
        "creates",
        "puts",
        "swaps",
        "deletes",
        "pointer_len",
        "pointer_rev",
    ] {
        assert_eq!(
            before_in_phase[key], deadline_baseline[key],
            "T6 in-phase renewal precondition changed {key}: stats={before_in_phase:?}"
        );
    }
    assert_eq!(
        before_in_phase["pre_arrived"], 1,
        "in-phase renewal requires the latched arrival witness: {before_in_phase:?}"
    );
    assert_eq!(
        before_in_phase["active_work"], 1,
        "in-phase renewal requires the exact request still held: {before_in_phase:?}"
    );
    assert_eq!(
        before_in_phase["local_live"], 1,
        "in-phase renewal requires a live local proof before the command: {before_in_phase:?}"
    );
    assert!(
        before_in_phase["leader_present"] == 1
            && before_in_phase["leader_lease"] > 0
            && before_in_phase["leader_record_lease"] == before_in_phase["leader_lease"],
        "in-phase renewal requires the original positive leader identity: {before_in_phase:?}"
    );
    assert!(
        tokio::time::Instant::now() < renewal_cutoff,
        "T6 in-phase renewal window was exhausted before the command: before_stats={before_in_phase:?} phase_started={deadline_started:?}"
    );
    let in_phase_renewal = child
        .renew_typed_observation_until(renewal_cutoff)
        .await
        .unwrap_or_else(|error| {
            panic!(
                "T6 in-phase renewal did not complete inside the held phase: {error} before_stats={before_in_phase:?} phase_started={deadline_started:?}"
            )
        });
    let after_in_phase = child.stats().await;
    assert!(
        in_phase_renewal.renewed
            && in_phase_renewal.live
            && in_phase_renewal.outcome == "Renewed"
            && in_phase_renewal.post_live == 1
            && in_phase_renewal.leader_present == 1
            && in_phase_renewal.leader_lease > 0
            && in_phase_renewal.leader_record_lease == in_phase_renewal.leader_lease,
        "T6 in-phase renewal must establish a live typed Renewed proof: renewal={in_phase_renewal:?} before_stats={before_in_phase:?} after_stats={after_in_phase:?} phase_started={deadline_started:?}"
    );
    assert_eq!(
        after_in_phase["pre_arrived"], 1,
        "in-phase renewal must preserve the latched arrival witness: renewal={in_phase_renewal:?} after_stats={after_in_phase:?}"
    );
    assert_eq!(
        after_in_phase["active_work"], 1,
        "in-phase renewal must leave the same request held (a command completing after drain is not in phase): renewal={in_phase_renewal:?} after_stats={after_in_phase:?}"
    );
    assert_eq!(
        after_in_phase["local_live"], 1,
        "in-phase renewal must leave the live local proof: after_stats={after_in_phase:?}"
    );
    assert!(
        after_in_phase["leader_present"] == 1
            && after_in_phase["leader_lease"] > 0
            && after_in_phase["leader_record_lease"] == after_in_phase["leader_lease"]
            && after_in_phase["leader_lease"] == before_in_phase["leader_lease"]
            && after_in_phase["leader_record_lease"] == before_in_phase["leader_record_lease"]
            && after_in_phase["leader_term"] == before_in_phase["leader_term"],
        "in-phase renewal must preserve the original positive leader identity: before_stats={before_in_phase:?} after_stats={after_in_phase:?}"
    );
    for key in [
        "publish",
        "reconcile",
        "creates",
        "puts",
        "swaps",
        "deletes",
        "pointer_len",
        "pointer_rev",
    ] {
        assert_eq!(
            after_in_phase[key], deadline_baseline[key],
            "T6 in-phase renewal changed {key}: renewal={in_phase_renewal:?} after_stats={after_in_phase:?}"
        );
    }
    assert_eq!(
        after_in_phase["renewals"],
        before_in_phase["renewals"] + 1,
        "T6 in-phase renewal established exactly one fresh proof: renewal={in_phase_renewal:?} after_stats={after_in_phase:?}"
    );
    assert_eq!(
        after_in_phase["renewal_refusals"], before_in_phase["renewal_refusals"],
        "T6 in-phase renewal was not refused: renewal={in_phase_renewal:?} after_stats={after_in_phase:?}"
    );
    let deadline_drained = child
        .wait_stats_until(
            "T6 deadline cleanup before barrier release",
            deadline_cutoff,
            |stats| stats["active_work"] == 0,
        )
        .await;
    assert_eq!(
        deadline_drained["pre_arrived"], 1,
        "arrival remains latched"
    );
    assert_eq!(deadline_drained["active_work"], 0);
    for key in [
        "publish",
        "reconcile",
        "creates",
        "puts",
        "swaps",
        "deletes",
        "pointer_len",
        "pointer_rev",
    ] {
        assert_eq!(
            deadline_drained[key], deadline_baseline[key],
            "deadline cleanup changed {key}"
        );
    }
    wait_available_calls(
        &client,
        8,
        deadline_cutoff,
        "T6 deadline client permit release",
    )
    .await;
    let remaining = deadline_cutoff.saturating_duration_since(tokio::time::Instant::now());
    assert!(
        !remaining.is_zero(),
        "T6 deadline cleanup cutoff exhausted before task join"
    );
    let deadline_result = tokio::time::timeout(remaining, deadline_task)
        .await
        .expect("T6 deadline task joined before cleanup cutoff")
        .expect("T6 deadline task");
    match deadline_result {
        Ok(AuthorityCallResult::Unknown(UnknownPublication::Publish {
            request_id,
            capability,
            attempt: returned,
        })) => {
            assert_eq!(request_id, RequestId::new(&[0xc2; 16]).unwrap());
            assert_eq!(capability, CAP_PUBLISH_GENERATION_V1);
            assert_eq!(returned, attempt);
        }
        Ok(other) => panic!("deadline must be typed unknown, got {other:?}"),
        Err(error) => panic!("deadline returned error instead of unknown: {error:?}"),
    }
    child.command("RELEASE_PRE_DISPATCH").await;
    let after_deadline = child
        .wait_stats(
            "T6 deadline cleanup after release",
            ARRIVAL_WATCHDOG,
            |stats| stats["active_work"] == 0,
        )
        .await;
    let deadline_phase_finished = tokio::time::Instant::now();
    for key in [
        "publish",
        "reconcile",
        "creates",
        "puts",
        "swaps",
        "deletes",
        "pointer_len",
        "pointer_rev",
    ] {
        assert_eq!(
            after_deadline[key], deadline_baseline[key],
            "deadline refusal changed {key}"
        );
    }
    assert_eq!(after_deadline["publish"], 0, "no D04 dispatch");
    assert_eq!(after_deadline["swaps"], 0);
    assert_eq!(after_deadline["creates"], 0);
    assert_eq!(after_deadline["active_work"], 0);

    // Renew through the production service after the first phase has drained
    // and the barrier is released so the next publication is authorized by a
    // typed fresh live proof observed at the exact failing boundary.
    let before_renew = child.stats().await;
    let post_phase_renewal = child.renew_typed_observation().await;
    let after_renew = child.stats().await;
    assert!(
        post_phase_renewal.renewed
            && post_phase_renewal.live
            && post_phase_renewal.outcome == "Renewed"
            && post_phase_renewal.post_live == 1
            && post_phase_renewal.leader_present == 1
            && post_phase_renewal.leader_lease > 0
            && post_phase_renewal.leader_record_lease == post_phase_renewal.leader_lease,
        "T6 renewal must establish a live leader proof: renewal={post_phase_renewal:?} before_stats={before_renew:?} after_stats={after_renew:?} phase_started={deadline_started:?} phase_finished={deadline_phase_finished:?}"
    );
    assert_eq!(
        after_renew["renewals"],
        before_renew["renewals"] + 1,
        "renewal establishes a new proof"
    );
    assert_eq!(
        after_renew["renewal_refusals"], before_renew["renewal_refusals"],
        "renewal itself was not refused"
    );
    assert_eq!(after_renew["publish"], before_renew["publish"]);
    assert_eq!(after_renew["swaps"], before_renew["swaps"]);
    assert_eq!(after_renew["pointer_rev"], before_renew["pointer_rev"]);

    // Lost acknowledgment after possible submission: hold the reply after the
    // real D04 commit, require the explicit hold witness, the exact inner
    // CommittedCurrent classification and one provider CAS, then cancel the
    // client call and reconcile the exact durable proof. The live hold must
    // drain before the hold release.
    child.command("HOLD_ARM").await;
    child.command("FAULT 21").await;
    let lost_baseline = child.stats().await;
    let cancel_lost = tokio_util::sync::CancellationToken::new();
    let cancel_lost_clone = cancel_lost.clone();
    let client_lost_task = Arc::clone(&client);
    let attempt_lost = attempt.clone();
    let lost_task = tokio::spawn(async move {
        client_lost_task
            .publish_generation(
                header_with_timeout(CAP_PUBLISH_GENERATION_V1, 0xc3, 10_000),
                attempt_lost,
                Duration::from_secs(10),
                &cancel_lost_clone,
            )
            .await
    });
    let lost_witness = child
        .wait_stats(
            "T6 post-inner hold arrival witness",
            ARRIVAL_WATCHDOG,
            |stats| {
                stats["hold_arrived"] == 1
                    && stats["hold_active"] == 1
                    && stats["publish"] == lost_baseline["publish"] + 1
            },
        )
        .await;
    assert_eq!(lost_witness["hold_arrived"], 1);
    assert_eq!(lost_witness["hold_active"], 1);
    assert_eq!(
        lost_witness["publish"],
        lost_baseline["publish"] + 1,
        "production operation forwarded"
    );
    assert_eq!(
        lost_witness["inner_current"],
        lost_baseline["inner_current"] + 1,
        "inner reply is exactly CommittedCurrent before cancellation"
    );
    assert_eq!(
        lost_witness["inner_other"], lost_baseline["inner_other"],
        "no non-current inner result in the lost-ack phase"
    );
    assert_eq!(
        lost_witness["inner_error"], lost_baseline["inner_error"],
        "no transport error in the lost-ack phase"
    );
    assert_eq!(
        lost_witness["swaps"],
        lost_baseline["swaps"] + 1,
        "exactly one pointer CAS"
    );
    assert_eq!(
        lost_witness["pointer_rev"],
        lost_baseline["pointer_rev"] + 1,
        "authoritative pointer revision advanced exactly once"
    );
    cancel_lost.cancel();
    let lost = tokio::time::timeout(JOIN_WATCHDOG, lost_task)
        .await
        .expect("T6 lost acknowledgment task joined")
        .expect("T6 lost acknowledgment task")
        .expect("lost acknowledgment is unknown");
    match lost {
        AuthorityCallResult::Unknown(UnknownPublication::Publish {
            request_id,
            capability,
            attempt: returned,
        }) => {
            assert_eq!(request_id, RequestId::new(&[0xc3; 16]).unwrap());
            assert_eq!(capability, CAP_PUBLISH_GENERATION_V1);
            assert_eq!(returned, attempt);
        }
        other => panic!("lost acknowledgment must be typed unknown, got {other:?}"),
    }
    let lost_drained = child
        .wait_stats("T6 lost-ack hold drained", ARRIVAL_WATCHDOG, |stats| {
            stats["hold_active"] == 0
        })
        .await;
    assert_eq!(
        lost_drained["hold_active"], 0,
        "live hold drained before release"
    );
    child.command("HOLD_RELEASE").await;
    child.command("FAULT 0").await;
    let after_lost = child
        .wait_stats("T6 lost-ack cleanup", ARRIVAL_WATCHDOG, |stats| {
            stats["active_work"] == 0
        })
        .await;
    assert_eq!(after_lost["publish"], 1, "production operation forwarded");
    assert_eq!(after_lost["swaps"], 1, "exactly one pointer CAS");
    assert_eq!(after_lost["pointer_rev"], 3);

    let reconciled = completed_result(
        client
            .reconcile_publication(
                header(CAP_RECONCILE_PUBLICATION_V1, 0xc4),
                intent.clone(),
                Duration::from_secs(5),
                &tokio_util::sync::CancellationToken::new(),
            )
            .await
            .expect("reconcile after lost ack"),
    );
    assert!(matches!(
        reconciled.result(),
        PublicationCallResult::Completed(ReconcileOutcome::CommittedCurrent)
    ));
    let after_reconcile = child.stats().await;
    assert_eq!(after_reconcile["reconcile"], after_lost["reconcile"] + 1);
    assert_eq!(after_reconcile["publish"], after_lost["publish"]);
    assert_eq!(after_reconcile["swaps"], 1);
    assert_eq!(after_reconcile["creates"], after_lost["creates"]);
    assert_eq!(after_reconcile["puts"], after_lost["puts"]);
    assert_eq!(after_reconcile["deletes"], after_lost["deletes"]);
    assert_eq!(after_reconcile["pointer_rev"], 3);
    assert_eq!(after_reconcile["active_work"], 0);

    // Cancellation of a pre-inner Reconcile hold requires an observed server
    // arrival and live hold, then drains the hold and releases the permit
    // before the hold release.
    child.command("HOLD_ARM").await;
    child.command("FAULT 20").await;
    let pre_inner_baseline = child.stats().await;
    let cancel_after = tokio_util::sync::CancellationToken::new();
    let cancel_clone = cancel_after.clone();
    let client_clone = Arc::clone(&client);
    let intent_clone = intent.clone();
    let pre_inner_task = tokio::spawn(async move {
        client_clone
            .reconcile_publication(
                header(CAP_RECONCILE_PUBLICATION_V1, 0xc6),
                intent_clone,
                Duration::from_secs(10),
                &cancel_clone,
            )
            .await
    });
    let pre_inner_witness = child
        .wait_stats(
            "T6 pre-inner Reconcile hold arrival witness",
            ARRIVAL_WATCHDOG,
            |stats| stats["hold_arrived"] == 1 && stats["hold_active"] == 1,
        )
        .await;
    assert_eq!(pre_inner_witness["hold_arrived"], 1);
    assert_eq!(pre_inner_witness["hold_active"], 1);
    assert_eq!(
        pre_inner_witness["reconcile"],
        pre_inner_baseline["reconcile"]
    );
    let permit_deadline = tokio::time::Instant::now() + ARRIVAL_WATCHDOG;
    while client.available_calls() != 7 && tokio::time::Instant::now() < permit_deadline {
        tokio::time::sleep(Duration::from_millis(2)).await;
    }
    assert_eq!(client.available_calls(), 7);
    cancel_after.cancel();
    let cancelled_result = tokio::time::timeout(JOIN_WATCHDOG, pre_inner_task)
        .await
        .expect("T6 pre-inner cancelled task joined")
        .expect("T6 pre-inner task")
        .expect("cancel returns unknown");
    match cancelled_result {
        AuthorityCallResult::Unknown(UnknownPublication::Reconcile {
            request_id,
            capability,
            intent: returned,
        }) => {
            assert_eq!(request_id, RequestId::new(&[0xc6; 16]).unwrap());
            assert_eq!(capability, CAP_RECONCILE_PUBLICATION_V1);
            assert_eq!(returned, intent);
        }
        other => panic!("pre-inner cancellation must be typed unknown, got {other:?}"),
    }
    let pre_inner_drained = child
        .wait_stats(
            "T6 pre-inner Reconcile hold drained",
            ARRIVAL_WATCHDOG,
            |stats| stats["hold_active"] == 0 && stats["active_work"] == 0,
        )
        .await;
    assert_eq!(pre_inner_drained["hold_arrived"], 1);
    assert_eq!(pre_inner_drained["hold_active"], 0);
    for key in [
        "publish",
        "reconcile",
        "creates",
        "puts",
        "swaps",
        "deletes",
    ] {
        assert_eq!(
            pre_inner_drained[key], pre_inner_baseline[key],
            "pre-inner cancellation changed {key}"
        );
    }
    assert_eq!(
        client.available_calls(),
        8,
        "permit released on cancellation"
    );
    child.command("HOLD_RELEASE").await;
    child.command("FAULT 0").await;

    // Cancellation of an E-paused publish call requires the same explicit
    // pre-dispatch witness, releases its client permit and drops the held E
    // work without any D04 dispatch.
    child.command("ARM_PRE_DISPATCH").await;
    let paused_baseline = child.stats().await;
    let cancel_paused = tokio_util::sync::CancellationToken::new();
    let cancel_paused_clone = cancel_paused.clone();
    let client_paused = Arc::clone(&client);
    let attempt_paused = attempt.clone();
    let paused_task = tokio::spawn(async move {
        client_paused
            .publish_generation(
                header(CAP_PUBLISH_GENERATION_V1, 0xc7),
                attempt_paused,
                Duration::from_secs(10),
                &cancel_paused_clone,
            )
            .await
    });
    let paused_witness = child
        .wait_stats(
            "T6 E-paused cancellation arrival witness",
            ARRIVAL_WATCHDOG,
            |stats| {
                stats["pre_arrived"] == 1
                    && stats["active_work"] == 1
                    && stats["publish"] == paused_baseline["publish"]
                    && stats["reconcile"] == paused_baseline["reconcile"]
                    && stats["creates"] == paused_baseline["creates"]
                    && stats["puts"] == paused_baseline["puts"]
                    && stats["swaps"] == paused_baseline["swaps"]
                    && stats["deletes"] == paused_baseline["deletes"]
            },
        )
        .await;
    assert_eq!(paused_witness["pre_arrived"], 1);
    assert_eq!(paused_witness["active_work"], 1);
    for key in [
        "publish",
        "reconcile",
        "creates",
        "puts",
        "swaps",
        "deletes",
    ] {
        assert_eq!(
            paused_witness[key], paused_baseline[key],
            "paused witness changed {key}"
        );
    }
    cancel_paused.cancel();
    let paused_result = tokio::time::timeout(JOIN_WATCHDOG, paused_task)
        .await
        .expect("T6 paused task joined")
        .expect("T6 paused task")
        .expect("paused cancel returns unknown");
    match paused_result {
        AuthorityCallResult::Unknown(UnknownPublication::Publish {
            request_id,
            capability,
            attempt: returned,
        }) => {
            assert_eq!(request_id, RequestId::new(&[0xc7; 16]).unwrap());
            assert_eq!(capability, CAP_PUBLISH_GENERATION_V1);
            assert_eq!(returned, attempt);
        }
        other => panic!("paused cancellation must be typed unknown, got {other:?}"),
    }
    let cancelled_stats = child
        .wait_stats("T6 cancelled handler drained", ARRIVAL_WATCHDOG, |stats| {
            stats["active_work"] == 0
        })
        .await;
    assert_eq!(
        cancelled_stats["active_work"], 0,
        "cancelled handler dropped"
    );
    for key in [
        "publish",
        "reconcile",
        "creates",
        "puts",
        "swaps",
        "deletes",
    ] {
        assert_eq!(
            cancelled_stats[key], paused_baseline[key],
            "cancel before dispatch changed {key}"
        );
    }
    assert_eq!(
        client.available_calls(),
        8,
        "permit released on cancellation"
    );
    child.command("RELEASE_PRE_DISPATCH").await;
    let after_release = child.stats().await;
    for key in [
        "publish",
        "reconcile",
        "creates",
        "puts",
        "swaps",
        "deletes",
    ] {
        assert_eq!(
            after_release[key], paused_baseline[key],
            "release after cancel changed {key}"
        );
    }
    assert_eq!(after_release["active_work"], 0);

    // The same channel remains healthy after the final paused cancellation.
    let healthy = completed_result(
        client
            .reconcile_publication(
                header(CAP_RECONCILE_PUBLICATION_V1, 0xc8),
                intent.clone(),
                Duration::from_secs(5),
                &tokio_util::sync::CancellationToken::new(),
            )
            .await
            .expect("healthy reconcile after paused cancellation"),
    );
    assert!(matches!(
        healthy.result(),
        PublicationCallResult::Completed(ReconcileOutcome::CommittedCurrent)
    ));
    let after_healthy = child.stats().await;
    assert_eq!(after_healthy["reconcile"], paused_baseline["reconcile"] + 1);
    assert_eq!(after_healthy["publish"], paused_baseline["publish"]);
    assert_eq!(after_healthy["swaps"], paused_baseline["swaps"]);
    assert_eq!(after_healthy["creates"], paused_baseline["creates"]);
    assert_eq!(after_healthy["puts"], paused_baseline["puts"]);
    assert_eq!(after_healthy["deletes"], paused_baseline["deletes"]);
    assert_eq!(after_healthy["active_work"], 0);

    // Corrupt persisted QINT can never become a confirmed abort/success.
    child.command("CORRUPT_INTENT 161").await;
    let corrupt = completed_result(
        client
            .reconcile_publication(
                header(CAP_RECONCILE_PUBLICATION_V1, 0xc9),
                intent.clone(),
                Duration::from_secs(5),
                &tokio_util::sync::CancellationToken::new(),
            )
            .await
            .expect("corrupt intent typed failure"),
    );
    assert!(
        matches!(
            corrupt.result(),
            PublicationCallResult::Failed(PublishError::Metadata(MetadataError::CorruptRecord))
        ),
        "corrupt QINT must be Failed(Metadata(CorruptRecord)), got {corrupt:?}"
    );
    let final_stats = child.stats().await;
    assert_eq!(
        final_stats["swaps"], paused_baseline["swaps"],
        "reconcile never writes pointer"
    );
    assert_eq!(final_stats["creates"], paused_baseline["creates"]);
    assert_eq!(final_stats["puts"], paused_baseline["puts"]);
    assert_eq!(final_stats["deletes"], paused_baseline["deletes"]);
    assert_eq!(final_stats["active_work"], 0);

    let stopped = child.stop().await;
    assert_eq!(stopped["active_work"], 0);
}

// ---------------------------------------------------------------------------
// T6 negative/positive controls for the post-inner classification oracle.
// ---------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn authority_rpc_native_t6_post_inner_verification_failure_negative_and_positive_controls() {
    // Negative control: reach the real D04 invocation and the post-inner hold
    // with a structurally valid attempt whose candidate manifest is absent.
    // Verification fails before any intent create or pointer CAS; the hold
    // still arrives, so only the classified inner reply and independent store
    // observation distinguish this false witness from a committed reply.
    let dir = tempfile::tempdir().expect("tempdir");
    let fixture = pki::generate(dir.path());
    let mut child = AuthorityChild::spawn(dir.path(), &fixture).await;
    let valid_attempt = child.prepare("n1", 1, 0xa1).await;
    let missing_candidate = RemoteGeneration::new(
        valid_attempt.generation(),
        ContentDescriptor::of(b"missing-candidate-manifest-for-negative-control"),
    )
    .expect("valid missing candidate identity");
    let bad_attempt = PublishAttempt::new(
        valid_attempt.shard(),
        valid_attempt.recovery_generation(),
        valid_attempt.grant_id(),
        valid_attempt.expected_revision(),
        valid_attempt.base().clone(),
        missing_candidate,
        valid_attempt.publication_id(),
    )
    .expect("structurally valid attempt with absent candidate");
    let client = Arc::new(connect_default(&fixture, child.port, "search-node").await);
    let pointer_before = child.pointer_bytes().await;
    child.command("HOLD_ARM").await;
    child.command("FAULT 21").await;
    let baseline = child.stats().await;
    let neg_client = Arc::clone(&client);
    let neg_task = tokio::spawn(async move {
        neg_client
            .publish_generation(
                header_with_timeout(CAP_PUBLISH_GENERATION_V1, 0xc5, 10_000),
                bad_attempt,
                Duration::from_secs(10),
                &tokio_util::sync::CancellationToken::new(),
            )
            .await
    });
    let held = child
        .wait_stats(
            "T6 negative control post-inner hold arrival",
            ARRIVAL_WATCHDOG,
            |stats| {
                stats["hold_arrived"] == 1
                    && stats["hold_active"] == 1
                    && stats["publish"] == baseline["publish"] + 1
            },
        )
        .await;
    assert_eq!(held["hold_arrived"], 1);
    assert_eq!(held["hold_active"], 1);
    assert_eq!(
        held["publish"],
        baseline["publish"] + 1,
        "negative control reached the inner D04 invocation"
    );
    assert_eq!(
        held["inner_current"], baseline["inner_current"],
        "failed verification is never classified as CommittedCurrent"
    );
    assert_eq!(
        held["inner_other"],
        baseline["inner_other"] + 1,
        "failed verification is a non-current application result"
    );
    assert_eq!(held["inner_error"], baseline["inner_error"]);
    assert_eq!(held["swaps"], baseline["swaps"], "zero pointer CAS");
    assert_eq!(held["creates"], baseline["creates"], "zero intent create");
    assert_eq!(held["puts"], baseline["puts"]);
    assert_eq!(held["deletes"], baseline["deletes"]);
    assert_eq!(held["pointer_len"], baseline["pointer_len"]);
    assert_eq!(held["pointer_rev"], baseline["pointer_rev"]);
    assert_eq!(
        child.pointer_bytes().await,
        pointer_before,
        "authoritative pointer unchanged while the failed reply is held"
    );
    child.command("HOLD_RELEASE").await;
    child.command("FAULT 0").await;
    let neg_result = tokio::time::timeout(JOIN_WATCHDOG, neg_task)
        .await
        .expect("negative control task joined")
        .expect("negative control task")
        .expect("negative control completes with a typed failure");
    let neg_outcome = completed_result(neg_result);
    assert!(
        matches!(
            neg_outcome.result(),
            PublicationCallResult::Failed(PublishError::Candidate(_))
        ),
        "negative control reply must be a non-current candidate failure, got {neg_outcome:?}"
    );
    let after_neg = child
        .wait_stats("T6 negative control drained", ARRIVAL_WATCHDOG, |stats| {
            stats["hold_active"] == 0 && stats["active_work"] == 0
        })
        .await;
    assert_eq!(after_neg["inner_current"], baseline["inner_current"]);
    assert_eq!(after_neg["inner_other"], baseline["inner_other"] + 1);
    assert_eq!(after_neg["inner_error"], baseline["inner_error"]);
    assert_eq!(after_neg["swaps"], baseline["swaps"]);
    assert_eq!(after_neg["creates"], baseline["creates"]);
    assert_eq!(after_neg["puts"], baseline["puts"]);
    assert_eq!(after_neg["deletes"], baseline["deletes"]);
    assert_eq!(child.pointer_bytes().await, pointer_before);
    let stopped = child.stop().await;
    assert_eq!(stopped["active_work"], 0);

    // Positive control on a fresh disposable child: a valid candidate reaches
    // the same post-inner boundary and is classified CommittedCurrent with one
    // exact pointer CAS and revision advancement.
    let dir_ok = tempfile::tempdir().expect("tempdir");
    let fixture_ok = pki::generate(dir_ok.path());
    let mut child_ok = AuthorityChild::spawn(dir_ok.path(), &fixture_ok).await;
    let attempt = child_ok.prepare("p1", 1, 0xa1).await;
    let intent = PublicationIntent::new(attempt.clone(), super::owner_at(1, 1, 1)).unwrap();
    let client_ok = Arc::new(connect_default(&fixture_ok, child_ok.port, "search-node").await);
    let pointer_before_ok = child_ok.pointer_bytes().await;
    child_ok.command("HOLD_ARM").await;
    child_ok.command("FAULT 21").await;
    let baseline_ok = child_ok.stats().await;
    let ok_client = Arc::clone(&client_ok);
    let ok_attempt = attempt.clone();
    let ok_task = tokio::spawn(async move {
        ok_client
            .publish_generation(
                header_with_timeout(CAP_PUBLISH_GENERATION_V1, 0xc7, 10_000),
                ok_attempt,
                Duration::from_secs(10),
                &tokio_util::sync::CancellationToken::new(),
            )
            .await
    });
    let held_ok = child_ok
        .wait_stats(
            "T6 positive control post-inner hold arrival",
            ARRIVAL_WATCHDOG,
            |stats| {
                stats["hold_arrived"] == 1
                    && stats["hold_active"] == 1
                    && stats["publish"] == baseline_ok["publish"] + 1
            },
        )
        .await;
    assert_eq!(held_ok["hold_arrived"], 1);
    assert_eq!(held_ok["hold_active"], 1);
    assert_eq!(held_ok["publish"], baseline_ok["publish"] + 1);
    assert_eq!(
        held_ok["inner_current"],
        baseline_ok["inner_current"] + 1,
        "valid candidate is classified CommittedCurrent before hold release"
    );
    assert_eq!(held_ok["inner_other"], baseline_ok["inner_other"]);
    assert_eq!(held_ok["inner_error"], baseline_ok["inner_error"]);
    assert_eq!(held_ok["swaps"], baseline_ok["swaps"] + 1);
    assert_eq!(held_ok["pointer_rev"], baseline_ok["pointer_rev"] + 1);
    assert_eq!(held_ok["pointer_rev"], 3);
    let pointer_held_ok = child_ok.pointer_bytes().await;
    assert_ne!(
        pointer_held_ok, pointer_before_ok,
        "authoritative pointer advanced exactly once"
    );
    child_ok.command("HOLD_RELEASE").await;
    child_ok.command("FAULT 0").await;
    let ok_result = tokio::time::timeout(JOIN_WATCHDOG, ok_task)
        .await
        .expect("positive control task joined")
        .expect("positive control task")
        .expect("positive control completes with a typed outcome");
    let ok_outcome = completed_result(ok_result);
    assert!(matches!(
        ok_outcome.result(),
        PublicationCallResult::Completed(ReconcileOutcome::CommittedCurrent)
    ));
    let after_ok = child_ok
        .wait_stats("T6 positive control drained", ARRIVAL_WATCHDOG, |stats| {
            stats["hold_active"] == 0 && stats["active_work"] == 0
        })
        .await;
    assert_eq!(after_ok["swaps"], baseline_ok["swaps"] + 1);
    assert_eq!(after_ok["pointer_rev"], 3);
    assert_eq!(child_ok.pointer_bytes().await, pointer_held_ok);
    let reconciled = completed_result(
        client_ok
            .reconcile_publication(
                header(CAP_RECONCILE_PUBLICATION_V1, 0xc8),
                intent,
                Duration::from_secs(5),
                &tokio_util::sync::CancellationToken::new(),
            )
            .await
            .expect("positive control reconcile"),
    );
    assert!(matches!(
        reconciled.result(),
        PublicationCallResult::Completed(ReconcileOutcome::CommittedCurrent)
    ));
    let after_reconcile = child_ok.stats().await;
    assert_eq!(after_reconcile["swaps"], baseline_ok["swaps"] + 1);
    assert_eq!(after_reconcile["pointer_rev"], 3);
    let stopped_ok = child_ok.stop().await;
    assert_eq!(stopped_ok["active_work"], 0);
}

// ---------------------------------------------------------------------------
// F1 — Authority admission precedes Prost decode and metadata parsing.
// ---------------------------------------------------------------------------

fn typed_status_detail(status: &tonic::Status) -> crate::rpc::wire::ErrorDetail {
    assert!(
        !status.details().is_empty(),
        "expected a typed early status, got bare {:?}: {}",
        status.code(),
        status.message()
    );
    crate::rpc::wire::ErrorDetail::decode(status.details()).expect("typed error detail")
}

fn assert_typed_status(
    status: &tonic::Status,
    grpc_code: tonic::Code,
    error: ErrorCode,
    request_id: Option<RequestId>,
) {
    assert_eq!(
        status.code(),
        grpc_code,
        "gRPC code for {error:?}: {}",
        status.message()
    );
    let detail = typed_status_detail(status);
    assert_eq!(detail.code, error.as_u32(), "typed error code");
    assert_eq!(
        detail.request_id,
        request_id
            .map(|id| id.to_bytes().to_vec())
            .unwrap_or_default(),
        "typed error correlation"
    );
}

async fn raw_authority_unary(
    channel: &tonic::transport::Channel,
    path: &'static str,
    bytes: Vec<u8>,
    timeouts: &[&str],
) -> Result<tonic::Response<awire::PublicationReply>, tonic::Status> {
    let mut grpc = tonic::client::Grpc::new(channel.clone());
    grpc.ready().await.expect("raw grpc ready");
    let mut request = tonic::Request::new(RawRequest { bytes });
    for value in timeouts {
        request.metadata_mut().append(
            "grpc-timeout",
            tonic::metadata::MetadataValue::try_from(*value).expect("ascii metadata value"),
        );
    }
    grpc.unary(
        request,
        tonic::codegen::http::uri::PathAndQuery::from_static(path),
        tonic_prost::ProstCodec::<RawRequest, awire::PublicationReply>::new(),
    )
    .await
}

async fn raw_rejected_unchanged(
    child: &mut AuthorityChild,
    channel: &tonic::transport::Channel,
    path: &'static str,
    label: &str,
    bytes: Vec<u8>,
    expected: (tonic::Code, ErrorCode, Option<RequestId>),
) {
    let before = child.stats().await;
    let result = raw_authority_unary(channel, path, bytes, &[]).await;
    let after = child.stats().await;
    for key in [
        "publish",
        "reconcile",
        "creates",
        "puts",
        "swaps",
        "deletes",
        "pointer_len",
        "pointer_rev",
        "active_work",
    ] {
        assert_eq!(
            after[key], before[key],
            "{label}: pre-dispatch refusal changed {key} (before={before:?}, after={after:?})"
        );
    }
    let status = match result {
        Err(status) => status,
        Ok(_) => panic!("{label}: expected a typed rejection, call succeeded"),
    };
    assert_typed_status(&status, expected.0, expected.1, expected.2);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn authority_rpc_native_t9_raw_server_envelope_and_capability_matrix() {
    let dir = tempfile::tempdir().expect("tempdir");
    let fixture = pki::generate(dir.path());
    let mut child = AuthorityChild::spawn(dir.path(), &fixture).await;
    let attempt = child.prepare("w1", 1, 0xa1).await;
    let intent = PublicationIntent::new(attempt.clone(), super::owner_at(1, 1, 1)).unwrap();
    let canonical_intent = intent.encode().unwrap();
    let channel = raw_authority_channel(&fixture, child.port, "search-node").await;
    let publish_path = "/quervant.internal.authority.v1.PublicationAuthority/PublishGeneration";
    let reconcile_path =
        "/quervant.internal.authority.v1.PublicationAuthority/ReconcilePublication";

    let make_body = |is_publish: bool, header: Option<awire::CallHeader>| -> Vec<u8> {
        if is_publish {
            awire::PublishGenerationRequest {
                header,
                attempt: Some(authority_codec::attempt_to_wire(&attempt)),
            }
            .encode_to_vec()
        } else {
            awire::ReconcilePublicationRequest {
                header,
                shard: Some(authority_codec::shard_to_wire_public(intent.shard())),
                canonical_intent: canonical_intent.clone(),
            }
            .encode_to_vec()
        }
    };
    let rid = |id: u8| RequestId::new(&[id; 16]).expect("valid test request id");

    for (method_name, path, is_publish) in [
        ("PublishGeneration", publish_path, true),
        ("ReconcilePublication", reconcile_path, false),
    ] {
        let own = if is_publish {
            CAP_PUBLISH_GENERATION_V1
        } else {
            CAP_RECONCILE_PUBLICATION_V1
        };
        let sibling = if is_publish {
            CAP_RECONCILE_PUBLICATION_V1
        } else {
            CAP_PUBLISH_GENERATION_V1
        };
        let mut next_id: u8 = if is_publish { 0x10 } else { 0x20 };
        let mut fresh = || {
            let id = next_id;
            next_id += 1;
            (id, rid(id))
        };
        let mut cases: Vec<(String, Option<HeaderInput>, ErrorCode, Option<RequestId>)> =
            Vec::new();

        cases.push((
            format!("{method_name} absent header"),
            None,
            ErrorCode::InvalidRequest,
            None,
        ));
        let mut zero_id = header(own, 0x01);
        zero_id.request_id = vec![0u8; 16];
        cases.push((
            format!("{method_name} zero request id"),
            Some(zero_id),
            ErrorCode::InvalidRequest,
            None,
        ));
        let mut short_id = header(own, 0x02);
        short_id.request_id = vec![0x02; 15];
        cases.push((
            format!("{method_name} short request id"),
            Some(short_id),
            ErrorCode::InvalidRequest,
            None,
        ));

        let (id, request_id) = fresh();
        let mut h = header(own, id);
        h.supported_versions.clear();
        cases.push((
            format!("{method_name} empty supported versions"),
            Some(h),
            ErrorCode::InvalidRequest,
            Some(request_id),
        ));

        let (id, request_id) = fresh();
        let mut h = header(own, id);
        h.supported_versions = vec![1, 1];
        cases.push((
            format!("{method_name} duplicate supported versions"),
            Some(h),
            ErrorCode::InvalidRequest,
            Some(request_id),
        ));

        let (id, request_id) = fresh();
        let mut h = header(own, id);
        h.required_capabilities.push(0);
        cases.push((
            format!("{method_name} zero required capability"),
            Some(h),
            ErrorCode::InvalidRequest,
            Some(request_id),
        ));

        let (id, request_id) = fresh();
        let mut h = header(own, id);
        h.required_capabilities.push(own);
        cases.push((
            format!("{method_name} duplicate required capability"),
            Some(h),
            ErrorCode::InvalidRequest,
            Some(request_id),
        ));

        let (id, request_id) = fresh();
        let mut h = header(own, id);
        h.optional_capabilities = vec![own];
        cases.push((
            format!("{method_name} required optional overlap"),
            Some(h),
            ErrorCode::InvalidRequest,
            Some(request_id),
        ));

        let (id, request_id) = fresh();
        let mut h = header(own, id);
        h.timeout_ms = 0;
        cases.push((
            format!("{method_name} zero timeout"),
            Some(h),
            ErrorCode::InvalidRequest,
            Some(request_id),
        ));

        let (id, request_id) = fresh();
        let mut h = header(own, id);
        h.timeout_ms = 10_001;
        cases.push((
            format!("{method_name} over-limit timeout"),
            Some(h),
            ErrorCode::InvalidRequest,
            Some(request_id),
        ));

        let (id, request_id) = fresh();
        let mut h = header(own, id);
        h.supported_versions = (1u32..=9).collect();
        cases.push((
            format!("{method_name} over-bound version list"),
            Some(h),
            ErrorCode::InvalidRequest,
            Some(request_id),
        ));

        let (id, request_id) = fresh();
        let mut h = header(own, id);
        h.required_capabilities = (1u32..=17).collect();
        cases.push((
            format!("{method_name} over-bound required capabilities"),
            Some(h),
            ErrorCode::InvalidRequest,
            Some(request_id),
        ));

        let (id, request_id) = fresh();
        let mut h = header(own, id);
        h.optional_capabilities = (1u32..=17).collect();
        cases.push((
            format!("{method_name} over-bound optional capabilities"),
            Some(h),
            ErrorCode::InvalidRequest,
            Some(request_id),
        ));

        let (id, request_id) = fresh();
        let mut h = header(own, id);
        h.optional_capabilities = (1u32..=16).collect();
        cases.push((
            format!("{method_name} over-bound capability entries"),
            Some(h),
            ErrorCode::InvalidRequest,
            Some(request_id),
        ));

        let (id, request_id) = fresh();
        let mut h = header(own, id);
        h.supported_versions = vec![2];
        cases.push((
            format!("{method_name} unsupported version"),
            Some(h),
            ErrorCode::IncompatibleProtocol,
            Some(request_id),
        ));

        let (id, request_id) = fresh();
        let mut h = header(0, id);
        h.required_capabilities.clear();
        cases.push((
            format!("{method_name} empty required capabilities"),
            Some(h),
            ErrorCode::UnsupportedRequiredCapability,
            Some(request_id),
        ));

        let (id, request_id) = fresh();
        let mut h = header(0, id);
        h.optional_capabilities = vec![own];
        cases.push((
            format!("{method_name} method capability optional only"),
            Some(h),
            ErrorCode::UnsupportedRequiredCapability,
            Some(request_id),
        ));

        let (id, request_id) = fresh();
        let h = header(sibling, id);
        cases.push((
            format!("{method_name} sibling capability required"),
            Some(h),
            ErrorCode::UnsupportedRequiredCapability,
            Some(request_id),
        ));

        let (id, request_id) = fresh();
        let mut h = header(own, id);
        h.required_capabilities.push(99);
        cases.push((
            format!("{method_name} own plus unknown required capability"),
            Some(h),
            ErrorCode::UnsupportedRequiredCapability,
            Some(request_id),
        ));

        let (id, request_id) = fresh();
        let mut h = header(0, id);
        h.required_capabilities = vec![1];
        cases.push((
            format!("{method_name} D01 negotiation capability required"),
            Some(h),
            ErrorCode::UnsupportedRequiredCapability,
            Some(request_id),
        ));

        let (id, request_id) = fresh();
        let mut h = header(0, id);
        h.required_capabilities = vec![2];
        cases.push((
            format!("{method_name} D01 probe capability required"),
            Some(h),
            ErrorCode::UnsupportedRequiredCapability,
            Some(request_id),
        ));

        for (label, header_input, expected_error, expected_id) in cases {
            let bytes = make_body(
                is_publish,
                header_input.as_ref().map(authority_codec::header_to_wire),
            );
            let grpc_code = match expected_error {
                ErrorCode::InvalidRequest => tonic::Code::InvalidArgument,
                ErrorCode::IncompatibleProtocol | ErrorCode::UnsupportedRequiredCapability => {
                    tonic::Code::FailedPrecondition
                }
                other => panic!("unexpected expected error {other:?}"),
            };
            raw_rejected_unchanged(
                &mut child,
                &channel,
                path,
                &label,
                bytes,
                (grpc_code, expected_error, expected_id),
            )
            .await;
        }
    }

    let before_positive = child.stats().await;
    let publish_header = header(CAP_PUBLISH_GENERATION_V1, 0xf1);
    let publish_request_id = rid(0xf1);
    let response = raw_authority_unary(
        &channel,
        publish_path,
        make_body(true, Some(authority_codec::header_to_wire(&publish_header))),
        &[],
    )
    .await
    .expect("valid raw capability-3 publish");
    let publish_outcome = authority_codec::outcome_from_reply(
        response.into_inner(),
        crate::service::ApplicationMethod::PublishGeneration,
        publish_request_id,
        CAP_PUBLISH_GENERATION_V1,
        Some(&attempt),
        None,
    )
    .expect("raw publish reply validates");
    assert!(matches!(
        publish_outcome.result(),
        PublicationCallResult::Completed(ReconcileOutcome::CommittedCurrent)
    ));
    let after_publish = child.stats().await;
    assert_eq!(
        after_publish["publish"],
        before_positive["publish"] + 1,
        "raw publish dispatches once"
    );
    assert_eq!(after_publish["reconcile"], before_positive["reconcile"]);
    assert_eq!(
        after_publish["swaps"],
        before_positive["swaps"] + 1,
        "one publication pointer swap"
    );
    assert_eq!(
        after_publish["pointer_rev"],
        before_positive["pointer_rev"] + 1,
        "pointer revision advances exactly once"
    );
    assert_eq!(after_publish["active_work"], 0);

    let reconcile_header = header(CAP_RECONCILE_PUBLICATION_V1, 0xf2);
    let reconcile_request_id = rid(0xf2);
    let response = raw_authority_unary(
        &channel,
        reconcile_path,
        make_body(
            false,
            Some(authority_codec::header_to_wire(&reconcile_header)),
        ),
        &[],
    )
    .await
    .expect("valid raw capability-4 reconcile");
    let reconcile_outcome = authority_codec::outcome_from_reply(
        response.into_inner(),
        crate::service::ApplicationMethod::ReconcilePublication,
        reconcile_request_id,
        CAP_RECONCILE_PUBLICATION_V1,
        None,
        Some(&intent),
    )
    .expect("raw reconcile reply validates");
    assert!(matches!(
        reconcile_outcome.result(),
        PublicationCallResult::Completed(ReconcileOutcome::CommittedCurrent)
    ));
    let after_reconcile = child.stats().await;
    assert_eq!(
        after_reconcile["reconcile"],
        after_publish["reconcile"] + 1,
        "raw reconcile dispatches once"
    );
    for key in [
        "publish",
        "creates",
        "puts",
        "swaps",
        "deletes",
        "pointer_len",
        "pointer_rev",
    ] {
        assert_eq!(
            after_reconcile[key], after_publish[key],
            "read-only raw reconcile changed {key}"
        );
    }
    assert_eq!(after_reconcile["active_work"], 0);

    let stopped = child.stop().await;
    assert_eq!(stopped["active_work"], 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn authority_rpc_native_t8_admission_precedes_decode_and_metadata_parsing() {
    let dir = tempfile::tempdir().expect("tempdir");
    let fixture = pki::generate(dir.path());
    let mut child = AuthorityChild::spawn(dir.path(), &fixture).await;
    let attempt = child.prepare("f1", 1, 0xa1).await;
    let intent = PublicationIntent::new(attempt.clone(), super::owner_at(1, 1, 1)).unwrap();
    let client = connect_default(&fixture, child.port, "search-node").await;
    let cancel = tokio_util::sync::CancellationToken::new();

    // Positive controls: authorized well-formed calls for both methods dispatch.
    let outcome = completed_result(
        client
            .publish_generation(
                header(CAP_PUBLISH_GENERATION_V1, 0x41),
                attempt.clone(),
                Duration::from_secs(5),
                &cancel,
            )
            .await
            .expect("authorized publish control"),
    );
    assert!(matches!(
        outcome.result(),
        PublicationCallResult::Completed(ReconcileOutcome::CommittedCurrent)
    ));
    let reconciled = completed_result(
        client
            .reconcile_publication(
                header(CAP_RECONCILE_PUBLICATION_V1, 0x42),
                intent.clone(),
                Duration::from_secs(5),
                &cancel,
            )
            .await
            .expect("authorized reconcile control"),
    );
    assert!(matches!(
        reconciled.result(),
        PublicationCallResult::Completed(ReconcileOutcome::CommittedCurrent)
    ));
    let control_stats = child.stats().await;
    assert_eq!(control_stats["publish"], 1);
    assert_eq!(control_stats["reconcile"], 1);

    let authorized = raw_authority_channel(&fixture, child.port, "search-node").await;
    let wrong_role = raw_authority_channel(&fixture, child.port, "coordinator").await;
    let publish_path = "/quervant.internal.authority.v1.PublicationAuthority/PublishGeneration";
    let reconcile_path =
        "/quervant.internal.authority.v1.PublicationAuthority/ReconcilePublication";

    let publish_header = header(CAP_PUBLISH_GENERATION_V1, 0x51);
    let publish_wire = awire::PublishGenerationRequest {
        header: Some(authority_codec::header_to_wire(&publish_header)),
        attempt: Some(authority_codec::attempt_to_wire(&attempt)),
    };
    let publish_body = publish_wire.encode_to_vec();
    let publish_request_id = RequestId::new(&[0x51; 16]).unwrap();

    let reconcile_header = header(CAP_RECONCILE_PUBLICATION_V1, 0x52);
    let reconcile_wire = awire::ReconcilePublicationRequest {
        header: Some(authority_codec::header_to_wire(&reconcile_header)),
        shard: Some(authority_codec::shard_to_wire_public(intent.shard())),
        canonical_intent: intent.encode().unwrap(),
    };
    let reconcile_body = reconcile_wire.encode_to_vec();
    let reconcile_request_id = RequestId::new(&[0x52; 16]).unwrap();

    let malformed = vec![0xff];
    for (label, path, valid_body, request_id) in [
        (
            "PublishGeneration",
            publish_path,
            publish_body,
            publish_request_id,
        ),
        (
            "ReconcilePublication",
            reconcile_path,
            reconcile_body,
            reconcile_request_id,
        ),
    ] {
        // A wrong-role peer cannot use a malformed Protobuf body to reach the
        // decoder ahead of authorization: the guard refuses before polling.
        let error = raw_authority_unary(&wrong_role, path, malformed.clone(), &[])
            .await
            .expect_err("wrong-role malformed body must be refused");
        assert_typed_status(
            &error,
            tonic::Code::PermissionDenied,
            ErrorCode::Forbidden,
            None,
        );

        // The same malformed bytes from an authorized leaf pass the guard and
        // fail in Tonic's codec as a bare Internal status.
        let error = raw_authority_unary(&authorized, path, malformed.clone(), &[])
            .await
            .expect_err("authorized malformed body reaches decoder");
        assert_eq!(
            error.code(),
            tonic::Code::Internal,
            "{label} decoder status"
        );
        assert!(
            error.details().is_empty(),
            "{label} malformed body must not be a typed application refusal: {}",
            error.message()
        );

        // An ASCII but syntactically invalid grpc-timeout is never interpreted
        // before the wrong-role refusal.
        let error = raw_authority_unary(&wrong_role, path, valid_body.clone(), &["bogus"])
            .await
            .expect_err("wrong-role malformed timeout must be refused");
        assert_typed_status(
            &error,
            tonic::Code::PermissionDenied,
            ErrorCode::Forbidden,
            None,
        );

        // The authorized peer reaches Authority timeout validation and receives
        // its exact typed InvalidRequest correlated to the envelope.
        let error = raw_authority_unary(&authorized, path, valid_body.clone(), &["bogus"])
            .await
            .expect_err("authorized malformed timeout");
        assert_typed_status(
            &error,
            tonic::Code::InvalidArgument,
            ErrorCode::InvalidRequest,
            Some(request_id),
        );

        // Duplicate timeout metadata fails Authority metadata extraction. A
        // wrong-role peer must still be refused before that parsing; an
        // authorized peer reaches the early InvalidRequest.
        let error = raw_authority_unary(&wrong_role, path, valid_body.clone(), &["1S", "2S"])
            .await
            .expect_err("wrong-role duplicate timeout must be refused");
        assert_typed_status(
            &error,
            tonic::Code::PermissionDenied,
            ErrorCode::Forbidden,
            None,
        );
        let error = raw_authority_unary(&authorized, path, valid_body, &["1S", "2S"])
            .await
            .expect_err("authorized duplicate timeout");
        assert_typed_status(
            &error,
            tonic::Code::InvalidArgument,
            ErrorCode::InvalidRequest,
            None,
        );
    }

    let final_stats = child.stats().await;
    assert_eq!(
        final_stats["publish"], 1,
        "only the positive publish dispatched"
    );
    assert_eq!(
        final_stats["reconcile"], 1,
        "only the positive reconcile dispatched"
    );
    assert_eq!(final_stats["swaps"], control_stats["swaps"]);
    let stopped = child.stop().await;
    assert_eq!(stopped["active_work"], 0);
}
