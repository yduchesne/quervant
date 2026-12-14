//! D05-E2 real-boundary Authority transport acceptance (T7).
//!
//! The child process owns the production Authority adapter and publication
//! service over the owned three-member authenticated etcd cluster and pinned
//! RustFS fixture. Parent observations are independent raw etcd snapshots and
//! root-observed ObjectStore bytes/ETags. The test is `#[ignore]`d by default
//! and selected only by `tests/distributed/run-publication.sh`.

#![allow(dead_code)]

use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;

use quervant_core::remote::{RemoteBaseGeneration, RemoteGeneration};
use quervant_objectstore::{
    ContentDescriptor, ObjectKey, ObjectStore, PutPrecondition, S3Config, S3ObjectStore,
    TransferLimits, rustfs_reference_capabilities,
};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader, BufWriter};
use tokio::process::{Child, ChildStdin, ChildStdout, Command};

use super::publication_g2_real::assert_match_all;
use super::publication_g2_real::{GuardedStore, RealRig, committed_owner_qpub, real_rig};
use super::*;
use crate::control::{
    ChangeOutcome, ControlEndpoints, ControlError, ControlReader, Coordinator, CoordinatorDriver,
    CoordinatorId, CoordinatorTick, EtcdFactory, NodeTick,
};
use crate::enrollment::{EnrollmentEntry, EnrollmentRoster};
use crate::publication::metadata_tests::{oracle_history_bytes, oracle_intent_bytes};
use crate::publication::{
    AdmissionFailure, MetadataError, PublicationHistory, PublicationIntent, PublishError,
};
use crate::rpc::authority::{
    AuthorityCallResult, AuthorityClient, AuthorityClientConfig, AuthorityServer,
};
use crate::rpc::client::CallError;
use crate::rpc::tls::{ClientTlsMaterial, ServerTlsMaterial};
use crate::service::application::AuthorityScope;
use crate::service::application::{PublicationCallResult, PublicationService};
use crate::service::{
    CAP_PUBLISH_GENERATION_V1, CAP_RECONCILE_PUBLICATION_V1, HeaderInput, PeerBinding, ServiceRole,
};

const CHILD_TEST: &str =
    "control::tests::publication_g2::authority_rpc_real::authority_rpc_real_child_server";
const CONFIG_ENV: &str = "QUERVANT_E2_REAL_CONFIG";
const READY_MARKER: &str = "E2R_READY ";
const OK_MARKER: &str = "E2R_OK";
const STOPPED_MARKER: &str = "E2R_STOPPED ";
const STATS_MARKER: &str = "E2R_STATS ";
const DISPOSABLE_KEY: &str = "e2-disposable-extra-write";
const INJECTED_PUT_BODY: &[u8] = b"e2-disposable-put-control";

fn header(capability: u32, id: u8) -> HeaderInput {
    HeaderInput {
        request_id: vec![id; 16],
        supported_versions: vec![1],
        required_capabilities: vec![capability],
        optional_capabilities: Vec::new(),
        timeout_ms: 10_000,
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn unhex(text: &str) -> Vec<u8> {
    (0..text.len())
        .step_by(2)
        .map(|index| u8::from_str_radix(&text[index..index + 2], 16).unwrap())
        .collect()
}

fn fingerprint(text: &str) -> [u8; 32] {
    unhex(text).try_into().expect("32-byte fingerprint")
}

fn parse_stats(line: &str) -> std::collections::BTreeMap<String, u64> {
    let mut out = std::collections::BTreeMap::new();
    for token in line.split_whitespace().skip(1) {
        if let Some((key, value)) = token.split_once('=') {
            out.insert(key.to_owned(), value.parse().unwrap_or(0));
        }
    }
    out
}

fn root_object(rig: &RealRig, path: &str) -> (u16, Vec<u8>, Option<String>) {
    let response = rig.fixture.root_get(path);
    let etag = response.etag();
    (response.status, response.body, etag)
}

type ObjectSnapshot = (u16, Vec<u8>, Option<String>);

fn observed_object(rig: &RealRig, path: &str) -> ObjectSnapshot {
    let snapshot = root_object(rig, path);
    if snapshot.0 == 200 {
        snapshot
    } else {
        (snapshot.0, Vec::new(), None)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct AuthorityObjects {
    pointer: ObjectSnapshot,
    qint_one: ObjectSnapshot,
    qint_two: ObjectSnapshot,
    qhis_one: ObjectSnapshot,
}

fn authority_objects(
    rig: &RealRig,
    intent_one: &PublicationIntent,
    intent_two: &PublicationIntent,
) -> AuthorityObjects {
    AuthorityObjects {
        pointer: observed_object(rig, &rig.pointer_path()),
        qint_one: observed_object(rig, &rig.intent_path(intent_one)),
        qint_two: observed_object(rig, &rig.intent_path(intent_two)),
        qhis_one: observed_object(rig, &rig.history_path(1)),
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
struct MutationDelta {
    creates: i64,
    puts: i64,
    swaps: i64,
    deletes: i64,
}

fn mutation_delta(
    before: &std::collections::BTreeMap<String, u64>,
    after: &std::collections::BTreeMap<String, u64>,
) -> MutationDelta {
    let delta = |key: &str| -> i64 {
        let before_value = before
            .get(key)
            .copied()
            .unwrap_or_else(|| panic!("missing child stats {key}"));
        let after_value = after
            .get(key)
            .copied()
            .unwrap_or_else(|| panic!("missing child stats {key}"));
        i64::try_from(after_value).expect("counter fits i64")
            - i64::try_from(before_value).expect("counter fits i64")
    };
    MutationDelta {
        creates: delta("creates"),
        puts: delta("puts"),
        swaps: delta("swaps"),
        deletes: delta("deletes"),
    }
}

fn assert_child_nonmutation(
    before: &std::collections::BTreeMap<String, u64>,
    after: &std::collections::BTreeMap<String, u64>,
    label: &str,
) {
    let delta = mutation_delta(before, after);
    assert_eq!(
        delta,
        MutationDelta::default(),
        "{label}: child mutating-store counters changed: {delta:?} (before={before:?}, after={after:?})"
    );
}

#[derive(Clone, Copy, Debug)]
enum ProofFault {
    MissingHistory,
    CorruptHistory,
    MissingIntent,
    CorruptIntent,
}

impl ProofFault {
    const fn label(self) -> &'static str {
        match self {
            Self::MissingHistory => "missing QHIS",
            Self::CorruptHistory => "corrupt QHIS",
            Self::MissingIntent => "missing QINT",
            Self::CorruptIntent => "corrupt QINT",
        }
    }

    fn target_path(self, rig: &RealRig, intent_one: &PublicationIntent) -> String {
        match self {
            Self::MissingHistory | Self::CorruptHistory => rig.history_path(1),
            Self::MissingIntent | Self::CorruptIntent => rig.intent_path(intent_one),
        }
    }
}

#[allow(clippy::too_many_arguments)]
async fn run_durable_proof_fault(
    rig: &mut RealRig,
    child: &mut RealChild,
    client_one: &AuthorityClient,
    intent_one: &PublicationIntent,
    intent_two: &PublicationIntent,
    cancel: &tokio_util::sync::CancellationToken,
    fault: ProofFault,
    request_id: u8,
    restore_request_id: u8,
) {
    let label = fault.label();
    let target = fault.target_path(rig, intent_one);
    let original = root_object(rig, &target);
    assert_eq!(original.0, 200, "{label}: original target present");
    assert!(!original.1.is_empty(), "{label}: original target nonempty");
    assert!(original.2.is_some(), "{label}: original target ETag");
    let original_bytes = original.1.clone();

    let corrupt = match fault {
        ProofFault::MissingHistory | ProofFault::MissingIntent => None,
        ProofFault::CorruptHistory | ProofFault::CorruptIntent => {
            let mut bytes = original_bytes.clone();
            bytes[0] ^= 0xff;
            let put = rig.fixture.root_put(&target, &bytes);
            assert!(
                matches!(put.status, 200 | 201),
                "{label}: root corrupt put status {}",
                put.status
            );
            let induced = root_object(rig, &target);
            assert_eq!(induced.0, 200, "{label}: corrupt target present");
            assert_eq!(induced.1, bytes, "{label}: root reads exact corrupt bytes");
            assert!(induced.2.is_some(), "{label}: corrupt target ETag");
            Some(bytes)
        }
    };
    if corrupt.is_none() {
        let deleted = rig.fixture.root_delete(&target);
        assert!(
            matches!(deleted.status, 200 | 204),
            "{label}: root delete status {}",
            deleted.status
        );
        assert_eq!(
            root_object(rig, &target).0,
            404,
            "{label}: root observes absence"
        );
    }
    let induced_target = root_object(rig, &target);
    match (&corrupt, &induced_target) {
        (Some(bytes), (status, body, etag)) => {
            assert_eq!(*status, 200, "{label}: corrupt target status");
            assert_eq!(body, bytes, "{label}: corrupt target body");
            assert!(etag.is_some(), "{label}: corrupt target ETag");
        }
        (None, (status, _, _)) => {
            assert_eq!(*status, 404, "{label}: missing target status");
        }
    }

    let faulted_objects = authority_objects(rig, intent_one, intent_two);
    let faulted_etcd = rig.etcd_image().await;
    let stats_before = child.stats().await;
    let outcome = completed(
        client_one
            .reconcile_publication(
                header(CAP_RECONCILE_PUBLICATION_V1, request_id),
                intent_one.clone(),
                Duration::from_secs(10),
                cancel,
            )
            .await,
    );
    match fault {
        ProofFault::MissingHistory => assert!(
            matches!(
                outcome.result(),
                PublicationCallResult::Failed(PublishError::Metadata(
                    MetadataError::MissingMetadata
                ))
            ),
            "{label}: expected MissingMetadata, got {:?}",
            outcome.result()
        ),
        ProofFault::CorruptHistory | ProofFault::CorruptIntent => assert!(
            matches!(
                outcome.result(),
                PublicationCallResult::Failed(PublishError::Metadata(MetadataError::CorruptRecord))
            ),
            "{label}: expected CorruptRecord, got {:?}",
            outcome.result()
        ),
        ProofFault::MissingIntent => assert!(
            matches!(
                outcome.result(),
                PublicationCallResult::Completed(ReconcileOutcome::OutcomeUnknown)
            ),
            "{label}: expected Completed(OutcomeUnknown), got {:?}",
            outcome.result()
        ),
    }

    let stats_after = child.stats().await;
    assert_eq!(
        stats_after["reconcile"],
        stats_before["reconcile"] + 1,
        "{label}: exactly one reconcile dispatch"
    );
    assert_eq!(
        stats_after["publish"], stats_before["publish"],
        "{label}: no publish dispatch"
    );
    assert_child_nonmutation(&stats_before, &stats_after, label);
    assert_eq!(
        stats_after["active_work"], 0,
        "{label}: admission permit released"
    );
    assert_eq!(
        authority_objects(rig, intent_one, intent_two),
        faulted_objects,
        "{label}: CURRENT, faulted proof and unrelated QINT/QHIS unchanged"
    );
    assert_eq!(
        rig.etcd_image().await,
        faulted_etcd,
        "{label}: etcd unchanged"
    );
    let post_fault_target = root_object(rig, &target);
    match (&corrupt, &post_fault_target) {
        (Some(bytes), (status, body, etag)) => {
            assert_eq!(*status, 200, "{label}: corrupt proof remains present");
            assert_eq!(body, bytes, "{label}: corrupt proof bytes remain induced");
            assert!(etag.is_some(), "{label}: corrupt proof ETag remains");
        }
        (None, (status, _, _)) => {
            assert_eq!(*status, 404, "{label}: missing proof remains absent");
        }
    }

    // Restore the exact original object with root and re-snapshot because the
    // restoration PUT can change the object ETag.
    let restored = rig.fixture.root_put(&target, &original_bytes);
    assert!(
        matches!(restored.status, 200 | 201),
        "{label}: root restore status {}",
        restored.status
    );
    let restored_target = root_object(rig, &target);
    assert_eq!(restored_target.0, 200, "{label}: restored target present");
    assert_eq!(
        restored_target.1, original_bytes,
        "{label}: restored exact bytes"
    );
    assert!(restored_target.2.is_some(), "{label}: restored target ETag");

    let restored_objects = authority_objects(rig, intent_one, intent_two);
    let restored_etcd = rig.etcd_image().await;
    let stats_before_restore_call = child.stats().await;
    let restored_outcome = completed(
        client_one
            .reconcile_publication(
                header(CAP_RECONCILE_PUBLICATION_V1, restore_request_id),
                intent_one.clone(),
                Duration::from_secs(10),
                cancel,
            )
            .await,
    );
    assert!(
        matches!(
            restored_outcome.result(),
            PublicationCallResult::Completed(ReconcileOutcome::CommittedHistorical)
        ),
        "{label}: restored positive historical control got {:?}",
        restored_outcome.result()
    );
    let stats_after_restore_call = child.stats().await;
    assert_eq!(
        stats_after_restore_call["reconcile"],
        stats_before_restore_call["reconcile"] + 1,
        "{label}: restored historical control dispatches once"
    );
    assert_eq!(
        stats_after_restore_call["publish"], stats_before_restore_call["publish"],
        "{label}: restored historical control publishes nothing"
    );
    assert_child_nonmutation(
        &stats_before_restore_call,
        &stats_after_restore_call,
        &format!("{label} restored control"),
    );
    assert_eq!(
        authority_objects(rig, intent_one, intent_two),
        restored_objects,
        "{label}: restored historical control leaves images unchanged"
    );
    assert_eq!(
        rig.etcd_image().await,
        restored_etcd,
        "{label}: restored historical control leaves etcd unchanged"
    );
}

fn completed(
    result: Result<AuthorityCallResult, CallError>,
) -> crate::service::application::ApplicationOutcome {
    match result.expect("call completed") {
        AuthorityCallResult::Outcome(outcome) => outcome,
        other => panic!("expected typed outcome, got {other:?}"),
    }
}

async fn connect_node(
    rig: &RealRig,
    port: u16,
    leaf_index: usize,
    expected_dns: &str,
) -> AuthorityClient {
    let leaf = &rig.cluster.pki.members[leaf_index];
    let ca = std::fs::read(&rig.cluster.pki.ca).expect("read CA");
    let tls = ClientTlsMaterial::new(leaf.cert_pem(), leaf.key_pem(), ca, expected_dns)
        .expect("client tls");
    let config = AuthorityClientConfig::new(
        format!("https://127.0.0.1:{port}"),
        tls,
        rig.cluster.pki.members[0].fingerprint,
    )
    .expect("authority config");
    AuthorityClient::connect(config)
        .await
        .expect("authority connect")
}

struct RealChild {
    child: Child,
    stdin: BufWriter<ChildStdin>,
    stdout: BufReader<ChildStdout>,
    stderr_task: Option<tokio::task::JoinHandle<Vec<u8>>>,
    port: u16,
    pid: u32,
    transcript: Vec<String>,
}

impl RealChild {
    async fn spawn(config_path: &std::path::Path) -> Self {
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
            .env(CONFIG_ENV, config_path)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        let mut child = command.spawn().expect("spawn real authority child");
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
        let ready = tokio::time::timeout(Duration::from_secs(120), harness.await_ready()).await;
        match ready {
            Ok(Ok(())) => harness,
            Ok(Err(reason)) => harness.diag(&reason).await,
            Err(_) => harness.diag("real child readiness timeout").await,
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
            "real authority child failed: {reason}\nstdout:\n{}\nstderr:\n{}",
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
        for _ in 0..2000 {
            let Some(line) = self.next_line().await else {
                return Err("stdout closed before readiness".to_owned());
            };
            if let Some(index) = line.find(READY_MARKER) {
                let rest = &line[index + READY_MARKER.len()..];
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
        let deadline = tokio::time::Instant::now() + Duration::from_secs(120);
        let mut lines = Vec::new();
        loop {
            let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
            if remaining.is_zero() {
                panic!(
                    "command {command:?} timed out; transcript {:?}",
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

    async fn stats(&mut self) -> std::collections::BTreeMap<String, u64> {
        let lines = self.command("STATS").await;
        for line in lines {
            if let Some(index) = line.find(STATS_MARKER) {
                return parse_stats(&line[index..]);
            }
        }
        panic!("no stats line");
    }

    async fn stop(mut self) -> std::collections::BTreeMap<String, u64> {
        self.stdin.write_all(b"STOP\n").await.expect("write stop");
        self.stdin.flush().await.expect("flush stop");
        let exchange = async {
            let mut final_stats = std::collections::BTreeMap::new();
            while let Some(line) = self.next_line().await {
                if let Some(index) = line.find(STOPPED_MARKER) {
                    final_stats = parse_stats(&line[index..]);
                    break;
                }
            }
            let status = self.child.wait().await.expect("wait child");
            assert!(status.success(), "real child exit status {status:?}");
            final_stats
        };
        let stats = tokio::time::timeout(Duration::from_secs(30), exchange)
            .await
            .expect("bounded stop");
        let _ = match self.stderr_task.take() {
            Some(task) => task.await,
            None => Ok(Vec::new()),
        };
        stats
    }
}

impl Drop for RealChild {
    fn drop(&mut self) {
        let _ = self.child.start_kill();
    }
}

// ---------------------------------------------------------------------------
// Child process server.
// ---------------------------------------------------------------------------

fn child_value<'a>(value: &'a serde_json::Value, key: &str) -> &'a serde_json::Value {
    value
        .get(key)
        .unwrap_or_else(|| panic!("missing config key {key}"))
}

fn child_string(value: &serde_json::Value, key: &str) -> String {
    child_value(value, key)
        .as_str()
        .unwrap_or_else(|| panic!("config key {key} must be string"))
        .to_owned()
}

fn child_endpoints(
    value: &serde_json::Value,
    cluster: [u8; 16],
    native: u64,
    cert_key: &str,
    key_key: &str,
) -> ControlEndpoints {
    let ca = std::fs::read(child_string(value, "etcd_ca")).expect("etcd ca");
    let cert = std::fs::read(child_string(value, cert_key)).expect("etcd cert");
    let key = std::fs::read(child_string(value, key_key)).expect("etcd key");
    let ports = child_value(value, "etcd_ports")
        .as_array()
        .expect("etcd ports");
    let cluster_id = crate::catalog::ClusterId::from_bytes(cluster).expect("cluster id");
    let mut configs = Vec::new();
    for port in ports {
        let port = port.as_u64().expect("port") as u16;
        let tls =
            crate::rpc::ClientTlsMaterial::new(cert.clone(), key.clone(), ca.clone(), "localhost")
                .expect("etcd tls");
        configs.push(
            crate::catalog::EtcdCatalogConfig::new(
                format!("https://127.0.0.1:{port}"),
                tls,
                cluster_id,
                native,
            )
            .expect("etcd config"),
        );
    }
    ControlEndpoints::new(configs).expect("control endpoints")
}

#[test]
#[ignore = "child process entry point launched by the authority_rpc_real parent test"]
fn authority_rpc_real_child_server() {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .expect("runtime");
    runtime.block_on(async {
        let path = std::env::var(CONFIG_ENV).expect(CONFIG_ENV);
        let raw = std::fs::read_to_string(path).expect("read config");
        let config: serde_json::Value = serde_json::from_str(&raw).expect("config JSON");
        let cluster_hex = child_string(&config, "cluster");
        let cluster_array: [u8; 16] = unhex(&cluster_hex).try_into().expect("cluster bytes");
        let native = child_value(&config, "native").as_u64().expect("native");
        let index = IndexId::new(
            child_value(&config, "index").as_u64().expect("index"),
        )
        .expect("index id");
        let shard_ordinal = child_value(&config, "shard").as_u64().expect("shard") as u32;
        let shard = RoutingTopology::new(shard_ordinal + 1)
            .unwrap()
            .shard(
                crate::catalog::ClusterId::from_bytes(cluster_array).unwrap(),
                index,
                shard_ordinal,
            )
            .unwrap();

        let endpoints_etcd = child_endpoints(&config, cluster_array, native, "etcd_cert", "etcd_key");

        let entries = child_value(&config, "entries").as_array().expect("entries");
        let mut roster_entries = Vec::new();
        let mut bindings = Vec::new();
        for entry in entries {
            let principal = child_string(entry, "principal");
            let fingerprint = fingerprint(&child_string(entry, "fingerprint"));
            let role = ServiceRole::from_u32(entry.get("role").unwrap().as_u64().unwrap() as u32)
                .expect("role");
            bindings.push(PeerBinding::new(fingerprint, principal.clone(), role).unwrap());
            if role == ServiceRole::SearchNode {
                let node_id = NodeId::new(entry.get("node").unwrap().as_u64().unwrap()).unwrap();
                let incarnation =
                    Incarnation::new(entry.get("incarnation").unwrap().as_u64().unwrap()).unwrap();
                roster_entries.push(
                    EnrollmentEntry::new(
                        principal,
                        fingerprint,
                        node_id,
                        incarnation,
                        ServiceRole::SearchNode,
                    )
                    .unwrap(),
                );
            }
        }
        let roster = EnrollmentRoster::new(
            crate::catalog::ClusterId::from_bytes(cluster_array).unwrap(),
            native,
            roster_entries,
        )
        .unwrap();
        let driver = CoordinatorDriver::with_enrollment(
            EtcdFactory::new(endpoints_etcd),
            CoordinatorId::new(9).unwrap(),
            roster,
        )
        .unwrap();
        let s3_endpoint = child_string(&config, "s3_endpoint");
        let s3_region = child_string(&config, "s3_region");
        let s3_bucket = child_string(&config, "s3_bucket");
        let s3_root_access = child_string(&config, "s3_root_access");
        let s3_root_secret = child_string(&config, "s3_root_secret");
        let objects = Arc::new(GuardedStore::new(
            S3ObjectStore::new(
                S3Config::new(
                    s3_endpoint.clone(),
                    s3_region.clone(),
                    s3_bucket.clone(),
                    child_string(&config, "s3_access"),
                    child_string(&config, "s3_secret"),
                )
                .with_capabilities(
                    rustfs_reference_capabilities().with_conditional_versioned_update(true),
                )
                .with_timeouts(Duration::from_secs(3), Duration::from_secs(20)),
            )
            .expect("scoped S3 store"),
        ));
        let service = Arc::new(
            PublicationService::new(
                bindings,
                driver,
                AuthorityScope::new(
                    crate::catalog::ClusterId::from_bytes(cluster_array).unwrap(),
                    native,
                    shard,
                )
                .unwrap(),
                Arc::clone(&objects),
                crate::publication::PublicationVerifier::new(child_string(
                    &config,
                    "workspace",
                )),
            )
            .unwrap(),
        );
        std::fs::create_dir_all(child_string(&config, "workspace")).expect("workspace");

        // Acquire the service leadership before accepting calls.
        {
            let mut coordinator = service.coordinator_for_test().lock().await;
            let deadline = tokio::time::Instant::now() + Duration::from_secs(60);
            loop {
                assert!(
                    tokio::time::Instant::now() < deadline,
                    "service coordinator election"
                );
                match coordinator.tick().await {
                    Ok(CoordinatorTick::Acquired { .. }) => break,
                    Ok(_)
                        | Err(
                            ControlError::Conflict
                            | ControlError::Unavailable
                            | ControlError::Deadline,
                        ) => {}
                    Err(error) => panic!("unexpected service election failure: {error:?}"),
                }
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
        }

        let server_cert = std::fs::read(child_string(&config, "server_cert")).expect("cert");
        let server_key = std::fs::read(child_string(&config, "server_key")).expect("key");
        let ca = std::fs::read(child_string(&config, "etcd_ca")).expect("ca");
        let tls = ServerTlsMaterial::new(server_cert, server_key, ca).expect("server tls");
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind real child");
        let port = listener.local_addr().unwrap().port();
        let pid = std::process::id();
        println!("{READY_MARKER}pid={pid} port={port}");
        use std::io::Write;
        std::io::stdout().flush().unwrap();
        let server = AuthorityServer::new(tls, Arc::clone(&service)).expect("server");
        let shutdown = tokio_util::sync::CancellationToken::new();
        let child_shutdown = shutdown.clone();
        let server_task = tokio::spawn(async move {
            server
                .serve(listener, child_shutdown)
                .await
                .expect("real child server drain");
        });
        let stdin = tokio::io::BufReader::new(tokio::io::stdin());
        let mut lines = stdin.lines();
        loop {
            let Ok(Some(line)) = lines.next_line().await else {
                break;
            };
            let command = line.split_whitespace().next().unwrap_or("");
            match command {
                "STATS" => {
                    let stats = service.stats();
                    let counts = objects.counts();
                    println!(
                        "{STATS_MARKER}publish={} reconcile={} active_work={} creates={} swaps={} deletes={} puts={} {OK_MARKER}",
                        stats.publish_dispatched(),
                        stats.reconcile_dispatched(),
                        service.active_work(),
                        counts.0,
                        counts.1,
                        counts.2,
                        objects.puts(),
                    );
                    use std::io::Write;
                    std::io::stdout().flush().unwrap();
                }
                "TAKEOVER" => {
                    {
                        let mut coordinator = service.coordinator_for_test().lock().await;
                        assert_eq!(
                            coordinator
                                .enrol_node(NodeId::new(1).unwrap(), Incarnation::new(2).unwrap())
                                .await
                                .expect("enrol incarnation two"),
                            ChangeOutcome::Changed
                        );
                        assert_eq!(
                            coordinator.resign().await.expect("service resign"),
                            ChangeOutcome::Changed
                        );
                    }
                    let mut legacy = Coordinator::new(
                        child_endpoints(&config, cluster_array, native, "etcd_cert", "etcd_key"),
                        CoordinatorId::new(11).unwrap(),
                    );
                    let deadline = tokio::time::Instant::now() + Duration::from_secs(60);
                    loop {
                        assert!(
                            tokio::time::Instant::now() < deadline,
                            "legacy coordinator writer reassignment"
                        );
                        match legacy.tick().await {
                            Ok(_)
                            | Err(
                                ControlError::Conflict
                                | ControlError::Unavailable
                                | ControlError::Deadline,
                            ) => {}
                            Err(error) => panic!("legacy tick failure: {error:?}"),
                        }
                        let view = ControlReader::new(child_endpoints(
                            &config,
                            cluster_array,
                            native,
                            "observer_cert",
                            "observer_key",
                        ))
                        .view()
                        .await
                        .expect("control view");
                        if view.managed()[0].shards()[0]
                            .writer()
                            .is_some_and(|writer| writer.incarnation().get() == 2)
                        {
                            break;
                        }
                        tokio::time::sleep(Duration::from_millis(100)).await;
                    }
                    legacy.resign().await.expect("legacy resign");
                    let mut coordinator = service.coordinator_for_test().lock().await;
                    let deadline = tokio::time::Instant::now() + Duration::from_secs(60);
                    loop {
                        assert!(
                            tokio::time::Instant::now() < deadline,
                            "service reacquire"
                        );
                        match coordinator.tick().await {
                            Ok(CoordinatorTick::Acquired { .. }) => break,
                            Ok(_)
                            | Err(
                                ControlError::Conflict
                                | ControlError::Unavailable
                                | ControlError::Deadline,
                            ) => {}
                            Err(error) => panic!("service tick failure: {error:?}"),
                        }
                        tokio::time::sleep(Duration::from_millis(100)).await;
                    }
                    let allocated = coordinator
                        .allocate_writer_grant(shard, objects.as_ref())
                        .await
                        .expect("epoch two grant");
                    assert_eq!(allocated.epoch().get(), 2);
                    let installed = coordinator
                        .install_owner(shard, allocated.grant_id(), objects.as_ref())
                        .await
                        .expect("epoch two owner");
                    assert_eq!(installed.owner().incarnation(), Incarnation::new(2).unwrap());
                    println!("{OK_MARKER}");
                    use std::io::Write;
                    std::io::stdout().flush().unwrap();
                }
                "INJECT_PUT" => {
                    let key = ObjectKey::parse(DISPOSABLE_KEY).expect("disposable key");
                    let descriptor = ContentDescriptor::of(INJECTED_PUT_BODY);
                    let root_store = S3ObjectStore::new(
                        S3Config::new(
                            s3_endpoint.clone(),
                            s3_region.clone(),
                            s3_bucket.clone(),
                            s3_root_access.clone(),
                            s3_root_secret.clone(),
                        )
                        .with_capabilities(
                            rustfs_reference_capabilities()
                                .with_conditional_versioned_update(true),
                        )
                        .with_timeouts(Duration::from_secs(3), Duration::from_secs(20)),
                    )
                    .expect("root-backed disposable store");
                    objects.use_store_for_next_put(root_store);
                    objects
                        .put(
                            &key,
                            &descriptor,
                            INJECTED_PUT_BODY,
                            PutPrecondition::IfAbsent,
                            &TransferLimits::new(1024),
                        )
                        .await
                        .expect("injected disposable put");
                    println!("{OK_MARKER}");
                    use std::io::Write;
                    std::io::stdout().flush().unwrap();
                }
                "STOP" => {
                    shutdown.cancel();
                    server_task.await.expect("server join");
                    println!("{STOPPED_MARKER}active_work=0");
                    use std::io::Write;
                    std::io::stdout().flush().unwrap();
                    break;
                }
                _ => {
                    println!("{OK_MARKER}");
                    use std::io::Write;
                    std::io::stdout().flush().unwrap();
                }
            }
        }
    });
}

// ---------------------------------------------------------------------------
// Parent test.
// ---------------------------------------------------------------------------

fn config_json(rig: &RealRig, workspace: &std::path::Path) -> serde_json::Value {
    let pki = &rig.cluster.pki;
    let ports: Vec<u16> = (0..3)
        .map(|index| rig.cluster.client_port_at(index))
        .collect();
    let leaf_one = pki.members[0].fingerprint;
    let leaf_two = pki.members[1].fingerprint;
    let coord_role = pki.coord_a.fingerprint;
    serde_json::json!({
        "cluster": hex(cid().as_bytes()),
        "native": rig.cluster.native(),
        "index": rig.index.get(),
        "shard": rig.shard().shard(),
        "etcd_ports": ports,
        "etcd_ca": pki.ca,
        "etcd_cert": pki.coord_a.cert,
        "etcd_key": pki.coord_a.key,
        "node_cert": pki.nodes[0].cert,
        "node_key": pki.nodes[0].key,
        "observer_cert": pki.observer.cert,
        "observer_key": pki.observer.key,
        "server_cert": pki.members[0].cert,
        "server_key": pki.members[0].key,
        "entries": [
            {
                "principal": format!("e2-node-{:016x}", 1),
                "fingerprint": hex(&leaf_one),
                "role": ServiceRole::SearchNode.as_u32(),
                "node": 1,
                "incarnation": 1,
            },
            {
                "principal": format!("e2-node-{:016x}", 2),
                "fingerprint": hex(&leaf_two),
                "role": ServiceRole::SearchNode.as_u32(),
                "node": 1,
                "incarnation": 2,
            },
            {
                "principal": "e2-coord-role",
                "fingerprint": hex(&coord_role),
                "role": ServiceRole::Coordinator.as_u32(),
                "node": 0,
                "incarnation": 0,
            },
        ],
        "s3_endpoint": rig.fixture.http.endpoint(),
        "s3_region": rig.fixture.http.region(),
        "s3_bucket": rig.fixture.bucket,
        "s3_access": rig.fixture.authority.access,
        "s3_secret": rig.fixture.authority.secret,
        "s3_root_access": rig.fixture.root.access,
        "s3_root_secret": rig.fixture.root.secret,
        "workspace": workspace.to_string_lossy(),
    })
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires owned three-member etcd and pinned RustFS; run tests/distributed/run-publication.sh"]
async fn authority_rpc_real_t7_cross_process_publish_takeover_and_reconcile() {
    let shared = tempfile::tempdir().expect("shared dir");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(shared.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    }
    let mut rig = real_rig("e2-real-t7").await;
    let shard = rig.shard();
    let pki = &rig.cluster.pki;
    let principal_one = format!("e2-node-{:016x}", 1);
    let principal_two = format!("e2-node-{:016x}", 2);
    let roster = EnrollmentRoster::new(
        cid(),
        rig.cluster.native(),
        vec![
            EnrollmentEntry::new(
                principal_one.clone(),
                pki.members[0].fingerprint,
                NodeId::new(1).unwrap(),
                Incarnation::new(1).unwrap(),
                ServiceRole::SearchNode,
            )
            .unwrap(),
            EnrollmentEntry::new(
                principal_two.clone(),
                pki.members[1].fingerprint,
                NodeId::new(1).unwrap(),
                Incarnation::new(2).unwrap(),
                ServiceRole::SearchNode,
            )
            .unwrap(),
        ],
    )
    .unwrap();
    assert_eq!(
        rig.coord.resign().await.expect("resign setup coordinator"),
        ChangeOutcome::Changed
    );
    // Bootstrap durable enrollment and enrol incarnation one through a real
    // coordinator, then resign so the child process can own leadership.
    {
        let endpoints = rig.cluster.endpoints(&pki.coord_a);
        let mut driver = CoordinatorDriver::with_enrollment(
            EtcdFactory::new(endpoints),
            CoordinatorId::new(8).unwrap(),
            roster.clone(),
        )
        .unwrap();
        let deadline = tokio::time::Instant::now() + Duration::from_secs(60);
        loop {
            assert!(
                tokio::time::Instant::now() < deadline,
                "parent enrollment election"
            );
            match driver.tick().await {
                Ok(CoordinatorTick::Acquired { .. }) => break,
                Ok(_)
                | Err(
                    ControlError::Conflict | ControlError::Unavailable | ControlError::Deadline,
                ) => {}
                Err(error) => panic!("unexpected parent election failure: {error:?}"),
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        assert_eq!(
            driver.bootstrap_enrollment().await.expect("bootstrap"),
            ChangeOutcome::Changed
        );
        assert_eq!(
            driver
                .enrol_node(NodeId::new(1).unwrap(), Incarnation::new(1).unwrap())
                .await
                .expect("enrol incarnation one"),
            ChangeOutcome::Changed
        );
        driver
            .resign()
            .await
            .expect("resign enrollment coordinator");
    }

    let config = config_json(&rig, &shared.path().join("child-workspace"));
    let config_path = shared.path().join("real-config.json");
    std::fs::write(&config_path, config.to_string()).expect("write real config");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&config_path, std::fs::Permissions::from_mode(0o600)).unwrap();
    }
    let mut child = RealChild::spawn(&config_path).await;
    let client_one = connect_node(&rig, child.port, 0, "localhost").await;
    let cancel = tokio_util::sync::CancellationToken::new();

    // Publish generation one through the cross-process Authority endpoint and
    // assert exactly its expected immutable QINT create and single QPUB swap.
    let prepared_one = rig.prepare(RemoteBaseGeneration::Empty, "a", 1).await;
    let attempt_one = rig.attempt(
        rig.pointer().revision().get(),
        RemoteBaseGeneration::Empty,
        &prepared_one,
        0xa1,
        1,
    );
    let stats_before_publish_one = child.stats().await;
    let outcome_one = completed(
        client_one
            .publish_generation(
                header(CAP_PUBLISH_GENERATION_V1, 0x01),
                attempt_one.clone(),
                Duration::from_secs(10),
                &cancel,
            )
            .await,
    );
    assert!(matches!(
        outcome_one.result(),
        PublicationCallResult::Completed(ReconcileOutcome::CommittedCurrent)
    ));
    let stats_after_publish_one = child.stats().await;
    assert_eq!(
        stats_after_publish_one["publish"],
        stats_before_publish_one["publish"] + 1,
        "generation-one publish dispatches once"
    );
    assert_eq!(
        stats_after_publish_one["reconcile"], stats_before_publish_one["reconcile"],
        "generation-one publish does not reconcile-dispatch"
    );
    assert_eq!(
        mutation_delta(&stats_before_publish_one, &stats_after_publish_one),
        MutationDelta {
            creates: 1,
            puts: 0,
            swaps: 1,
            deletes: 0,
        },
        "generation-one publication creates QINT and performs exactly one pointer swap"
    );
    assert_eq!(stats_after_publish_one["publish"], 1);
    let intent_one = PublicationIntent::new(attempt_one.clone(), super::owner_at(1, 1, 1)).unwrap();
    let qint_one = oracle_intent_bytes(&intent_one);
    let (status, qint_one_body, qint_one_etag) = root_object(&rig, &rig.intent_path(&intent_one));
    assert_eq!(status, 200);
    assert_eq!(qint_one_body, qint_one);
    assert!(qint_one_etag.is_some());
    let manifest_one = rig.manifest_bytes(prepared_one.candidate());
    let expected_one = committed_owner_qpub(
        shard,
        3,
        1,
        1,
        1,
        1,
        &manifest_one,
        *intent_one.publication_id().as_bytes(),
        &qint_one,
    );
    let (status, pointer_one, pointer_one_etag) = root_object(&rig, &rig.pointer_path());
    assert_eq!(status, 200);
    assert_eq!(pointer_one, expected_one, "exact independent QPUB");
    assert!(pointer_one_etag.is_some());
    let reader_one = rig.open_reader(prepared_one.candidate()).await;
    assert_match_all(&rig, &reader_one, &["a"]);

    // Current exact reconcile is read-only and matches the raw oracle.
    let before_current_one = (
        root_object(&rig, &rig.pointer_path()),
        root_object(&rig, &rig.intent_path(&intent_one)),
        rig.etcd_image().await,
    );
    let stats_before_current_one = child.stats().await;
    let reconciled_current = completed(
        client_one
            .reconcile_publication(
                header(CAP_RECONCILE_PUBLICATION_V1, 0x02),
                intent_one.clone(),
                Duration::from_secs(10),
                &cancel,
            )
            .await,
    );
    assert!(matches!(
        reconciled_current.result(),
        PublicationCallResult::Completed(ReconcileOutcome::CommittedCurrent)
    ));
    let stats_after_current_one = child.stats().await;
    assert_eq!(
        stats_after_current_one["publish"],
        stats_before_current_one["publish"]
    );
    assert_eq!(
        stats_after_current_one["reconcile"],
        stats_before_current_one["reconcile"] + 1
    );
    assert_child_nonmutation(
        &stats_before_current_one,
        &stats_after_current_one,
        "generation-one current reconcile",
    );
    assert_eq!(root_object(&rig, &rig.pointer_path()), before_current_one.0);
    assert_eq!(
        root_object(&rig, &rig.intent_path(&intent_one)),
        before_current_one.1
    );
    assert_eq!(rig.etcd_image().await, before_current_one.2);

    // Wrong intent owner and wrong scope cannot mutate or dispatch.
    let wrong_owner = PublicationIntent::new(
        attempt_one.clone(),
        crate::publication::InstalledOwner::new(
            NodeId::new(1).unwrap(),
            Incarnation::new(2).unwrap(),
            epoch(1),
            grant(1),
            recovery(1),
        )
        .unwrap(),
    )
    .unwrap();
    let before_wrong_owner = (
        root_object(&rig, &rig.pointer_path()),
        root_object(&rig, &rig.intent_path(&intent_one)),
        rig.etcd_image().await,
    );
    let stats_before_wrong_owner = child.stats().await;
    let error = client_one
        .reconcile_publication(
            header(CAP_RECONCILE_PUBLICATION_V1, 0x03),
            wrong_owner,
            Duration::from_secs(10),
            &cancel,
        )
        .await
        .unwrap_err();
    assert!(
        matches!(error, CallError::Remote(ref e) if e.code() == crate::service::ErrorCode::Forbidden)
    );
    let stats_after_wrong_owner = child.stats().await;
    assert_eq!(
        stats_after_wrong_owner["publish"],
        stats_before_wrong_owner["publish"]
    );
    assert_eq!(
        stats_after_wrong_owner["reconcile"], stats_before_wrong_owner["reconcile"],
        "wrong owner is refused before D04 reconciliation dispatch"
    );
    assert_child_nonmutation(
        &stats_before_wrong_owner,
        &stats_after_wrong_owner,
        "wrong-owner reconcile refusal",
    );
    assert_eq!(root_object(&rig, &rig.pointer_path()), before_wrong_owner.0);
    assert_eq!(
        root_object(&rig, &rig.intent_path(&intent_one)),
        before_wrong_owner.1
    );
    assert_eq!(rig.etcd_image().await, before_wrong_owner.2);

    let mut wrong_scope_wire = crate::rpc::authority_codec::attempt_to_wire(&attempt_one);
    wrong_scope_wire.shard.as_mut().unwrap().shard = 1;
    let wrong_scope =
        crate::rpc::authority_codec::attempt_from_wire(&wrong_scope_wire, None).unwrap();
    let before_wrong_scope = (
        root_object(&rig, &rig.pointer_path()),
        root_object(&rig, &rig.intent_path(&intent_one)),
        rig.etcd_image().await,
    );
    let stats_before_wrong_scope = child.stats().await;
    let error = client_one
        .publish_generation(
            header(CAP_PUBLISH_GENERATION_V1, 0x04),
            wrong_scope,
            Duration::from_secs(10),
            &cancel,
        )
        .await
        .unwrap_err();
    assert!(
        matches!(error, CallError::Remote(ref e) if e.code() == crate::service::ErrorCode::Forbidden)
    );
    let stats_after_wrong_scope = child.stats().await;
    assert_eq!(
        stats_after_wrong_scope["publish"], stats_before_wrong_scope["publish"],
        "wrong scope is refused before publish dispatch"
    );
    assert_eq!(
        stats_after_wrong_scope["reconcile"],
        stats_before_wrong_scope["reconcile"]
    );
    assert_child_nonmutation(
        &stats_before_wrong_scope,
        &stats_after_wrong_scope,
        "wrong-scope publish refusal",
    );
    assert_eq!(root_object(&rig, &rig.pointer_path()), before_wrong_scope.0);
    assert_eq!(
        root_object(&rig, &rig.intent_path(&intent_one)),
        before_wrong_scope.1
    );
    assert_eq!(rig.etcd_image().await, before_wrong_scope.2);

    // Takeover to incarnation two and publish generation two under new creds.
    assert_eq!(
        rig.node.leave().await.expect("node leave"),
        ChangeOutcome::Changed
    );
    assert!(matches!(
        rig.node.tick().await.expect("node re-register"),
        NodeTick::Registered { incarnation } if incarnation == Incarnation::new(2).unwrap()
    ));
    child.command("TAKEOVER").await;
    let pointer_after_takeover = rig.pointer();
    assert_eq!(
        pointer_after_takeover.owner(),
        Some(super::owner_at(1, 2, 2))
    );
    assert_eq!(pointer_after_takeover.revision().get(), 4);

    // Post-takeover current reconcile of generation one by original owner.
    let before_hist = (
        root_object(&rig, &rig.pointer_path()),
        root_object(&rig, &rig.intent_path(&intent_one)),
        rig.etcd_image().await,
    );
    let stats_before_hist = child.stats().await;
    let historical = completed(
        client_one
            .reconcile_publication(
                header(CAP_RECONCILE_PUBLICATION_V1, 0x05),
                intent_one.clone(),
                Duration::from_secs(10),
                &cancel,
            )
            .await,
    );
    assert!(
        matches!(
            historical.result(),
            PublicationCallResult::Completed(ReconcileOutcome::CommittedCurrent)
        ),
        "post-takeover generation one must remain CURRENT, got {historical:?}"
    );
    let stats_after_hist = child.stats().await;
    assert_eq!(stats_after_hist["publish"], stats_before_hist["publish"]);
    assert_eq!(
        stats_after_hist["reconcile"],
        stats_before_hist["reconcile"] + 1
    );
    assert_child_nonmutation(
        &stats_before_hist,
        &stats_after_hist,
        "post-takeover historical reconcile",
    );
    assert_eq!(root_object(&rig, &rig.pointer_path()), before_hist.0);
    assert_eq!(
        root_object(&rig, &rig.intent_path(&intent_one)),
        before_hist.1
    );
    assert_eq!(rig.etcd_image().await, before_hist.2);

    let client_two = connect_node(&rig, child.port, 1, "localhost").await;
    let base = RemoteBaseGeneration::Committed(
        RemoteGeneration::new(1, prepared_one.candidate().manifest()).unwrap(),
    );
    let prepared_two = rig.prepare(base, "b", 2).await;
    let attempt_two = rig.attempt(
        rig.pointer().revision().get(),
        RemoteBaseGeneration::Committed(
            RemoteGeneration::new(1, prepared_one.candidate().manifest()).unwrap(),
        ),
        &prepared_two,
        0xb2,
        2,
    );
    let stats_before_publish_two = child.stats().await;
    let outcome_two = completed(
        client_two
            .publish_generation(
                header(CAP_PUBLISH_GENERATION_V1, 0x06),
                attempt_two.clone(),
                Duration::from_secs(10),
                &cancel,
            )
            .await,
    );
    assert!(matches!(
        outcome_two.result(),
        PublicationCallResult::Completed(ReconcileOutcome::CommittedCurrent)
    ));
    let stats_after_publish_two = child.stats().await;
    assert_eq!(
        stats_after_publish_two["publish"],
        stats_before_publish_two["publish"] + 1,
        "generation-two publish dispatches once"
    );
    assert_eq!(
        stats_after_publish_two["reconcile"],
        stats_before_publish_two["reconcile"]
    );
    assert_eq!(
        mutation_delta(&stats_before_publish_two, &stats_after_publish_two),
        MutationDelta {
            creates: 2,
            puts: 0,
            swaps: 1,
            deletes: 0,
        },
        "generation-two publication creates QINT and predecessor QHIS with exactly one pointer swap"
    );
    let intent_two = PublicationIntent::new(attempt_two.clone(), super::owner_at(1, 2, 2)).unwrap();
    let qint_two = oracle_intent_bytes(&intent_two);
    let history_one = PublicationHistory::new(shard, intent_one.committed().unwrap()).unwrap();
    let qhis_one = oracle_history_bytes(&history_one);
    let manifest_two = rig.manifest_bytes(prepared_two.candidate());
    let expected_two = committed_owner_qpub(
        shard,
        5,
        2,
        1,
        2,
        2,
        &manifest_two,
        *intent_two.publication_id().as_bytes(),
        &qint_two,
    );
    let pointer_two_snapshot = root_object(&rig, &rig.pointer_path());
    assert_eq!(pointer_two_snapshot.0, 200);
    assert_eq!(pointer_two_snapshot.1, expected_two);
    assert!(pointer_two_snapshot.2.is_some());
    let (status, qint_two_body) = {
        let snapshot = root_object(&rig, &rig.intent_path(&intent_two));
        (snapshot.0, snapshot.1)
    };
    assert_eq!(status, 200);
    assert_eq!(qint_two_body, qint_two);
    let (status, qhis_body) = {
        let snapshot = root_object(&rig, &rig.history_path(1));
        (snapshot.0, snapshot.1)
    };
    assert_eq!(status, 200);
    assert_eq!(qhis_body, qhis_one);
    let reader_two = rig.open_reader(prepared_two.candidate()).await;
    assert_match_all(&rig, &reader_two, &["a", "b"]);

    // Reconcile current generation two: per-call child nonmutation and root
    // bytes/ETags, etcd image and dispatch counts are exact.
    let snapshot_current_two = authority_objects(&rig, &intent_one, &intent_two);
    let etcd_current_two = rig.etcd_image().await;
    let stats_before_current_two = child.stats().await;
    let current_two = completed(
        client_two
            .reconcile_publication(
                header(CAP_RECONCILE_PUBLICATION_V1, 0x07),
                intent_two.clone(),
                Duration::from_secs(10),
                &cancel,
            )
            .await,
    );
    assert!(matches!(
        current_two.result(),
        PublicationCallResult::Completed(ReconcileOutcome::CommittedCurrent)
    ));
    let stats_after_current_two = child.stats().await;
    assert_eq!(
        stats_after_current_two["publish"],
        stats_before_current_two["publish"]
    );
    assert_eq!(
        stats_after_current_two["reconcile"],
        stats_before_current_two["reconcile"] + 1
    );
    assert_child_nonmutation(
        &stats_before_current_two,
        &stats_after_current_two,
        "generation-two current reconcile",
    );
    assert_eq!(
        authority_objects(&rig, &intent_one, &intent_two),
        snapshot_current_two,
        "current generation-two reconcile leaves every authority image unchanged"
    );
    assert_eq!(rig.etcd_image().await, etcd_current_two);

    // Historical generation one reconcile after takeover with per-call
    // nonmutation and immutable image checks.
    let snapshot_historical_one = authority_objects(&rig, &intent_one, &intent_two);
    let etcd_historical_one = rig.etcd_image().await;
    let stats_before_historical_one = child.stats().await;
    let historical_one = completed(
        client_one
            .reconcile_publication(
                header(CAP_RECONCILE_PUBLICATION_V1, 0x08),
                intent_one.clone(),
                Duration::from_secs(10),
                &cancel,
            )
            .await,
    );
    assert!(matches!(
        historical_one.result(),
        PublicationCallResult::Completed(ReconcileOutcome::CommittedHistorical)
    ));
    let stats_after_historical_one = child.stats().await;
    assert_eq!(
        stats_after_historical_one["publish"],
        stats_before_historical_one["publish"]
    );
    assert_eq!(
        stats_after_historical_one["reconcile"],
        stats_before_historical_one["reconcile"] + 1
    );
    assert_child_nonmutation(
        &stats_before_historical_one,
        &stats_after_historical_one,
        "generation-one historical reconcile",
    );
    assert_eq!(
        authority_objects(&rig, &intent_one, &intent_two),
        snapshot_historical_one,
        "historical reconcile leaves every authority image unchanged"
    );
    assert_eq!(rig.etcd_image().await, etcd_historical_one);

    // Comparator negative control: after a valid reconciliation and passing
    // comparison, one extra GuardedStore PUT to a disposable non-authority key
    // must be detected as exactly puts + 1 while known images stay unchanged.
    let injection_objects = authority_objects(&rig, &intent_one, &intent_two);
    let injection_etcd = rig.etcd_image().await;
    let stats_before_injection = child.stats().await;
    child.command("INJECT_PUT").await;
    let stats_after_injection = child.stats().await;
    let injection_delta = mutation_delta(&stats_before_injection, &stats_after_injection);
    assert_eq!(
        injection_delta,
        MutationDelta {
            creates: 0,
            puts: 1,
            swaps: 0,
            deletes: 0,
        },
        "the nonmutation comparator detects only puts + 1 from the injected extra write"
    );
    assert_ne!(
        injection_delta,
        MutationDelta::default(),
        "the same comparator rejects the injected extra write"
    );
    assert_eq!(
        stats_after_injection["publish"],
        stats_before_injection["publish"]
    );
    assert_eq!(
        stats_after_injection["reconcile"],
        stats_before_injection["reconcile"]
    );
    assert_eq!(
        authority_objects(&rig, &intent_one, &intent_two),
        injection_objects,
        "disposable extra write leaves known authority images unchanged"
    );
    assert_eq!(rig.etcd_image().await, injection_etcd);
    let disposable = root_object(&rig, DISPOSABLE_KEY);
    assert_eq!(disposable.0, 200, "disposable object exists");
    assert_eq!(disposable.1, INJECTED_PUT_BODY);
    assert!(disposable.2.is_some());

    // F3 — single-fault durable proof loss through the historical RPC. Every
    // fault has exact typed outcome, one reconcile dispatch, no publish and no
    // store mutation; each restoration re-proves historical success.
    run_durable_proof_fault(
        &mut rig,
        &mut child,
        &client_one,
        &intent_one,
        &intent_two,
        &cancel,
        ProofFault::MissingHistory,
        0x20,
        0x21,
    )
    .await;
    run_durable_proof_fault(
        &mut rig,
        &mut child,
        &client_one,
        &intent_one,
        &intent_two,
        &cancel,
        ProofFault::CorruptHistory,
        0x22,
        0x23,
    )
    .await;
    run_durable_proof_fault(
        &mut rig,
        &mut child,
        &client_one,
        &intent_one,
        &intent_two,
        &cancel,
        ProofFault::MissingIntent,
        0x24,
        0x25,
    )
    .await;
    run_durable_proof_fault(
        &mut rig,
        &mut child,
        &client_one,
        &intent_one,
        &intent_two,
        &cancel,
        ProofFault::CorruptIntent,
        0x26,
        0x27,
    )
    .await;

    // Wrong grant/owner/intent cannot mutate after takeover either.
    let wrong_grant = PublishAttempt::new(
        shard,
        recovery(1),
        GrantId::from_parts(recovery(1), epoch(99)),
        revision(rig.pointer().revision().get()),
        RemoteBaseGeneration::Empty,
        prepared_one.candidate().clone(),
        publication(0xc1),
    )
    .unwrap();
    let wrong_grant_objects = authority_objects(&rig, &intent_one, &intent_two);
    let wrong_grant_etcd = rig.etcd_image().await;
    let stats_before_wrong_grant = child.stats().await;
    let wrong_grant_outcome = completed(
        client_two
            .publish_generation(
                header(CAP_PUBLISH_GENERATION_V1, 0x09),
                wrong_grant,
                Duration::from_secs(10),
                &cancel,
            )
            .await,
    );
    let stats_after_wrong_grant = child.stats().await;
    assert_eq!(
        stats_after_wrong_grant["publish"],
        stats_before_wrong_grant["publish"] + 1
    );
    assert_eq!(
        stats_after_wrong_grant["reconcile"],
        stats_before_wrong_grant["reconcile"]
    );
    assert_eq!(
        stats_after_wrong_grant["active_work"], 0,
        "wrong-grant publish releases its admission permit"
    );
    assert_child_nonmutation(
        &stats_before_wrong_grant,
        &stats_after_wrong_grant,
        "wrong-grant publish",
    );
    assert_eq!(
        authority_objects(&rig, &intent_one, &intent_two),
        wrong_grant_objects,
        "wrong-grant publish leaves authority images unchanged"
    );
    assert_eq!(rig.etcd_image().await, wrong_grant_etcd);
    assert!(
        matches!(
            wrong_grant_outcome.result(),
            PublicationCallResult::Failed(PublishError::NotAdmitted(AdmissionFailure::Assignment))
        ),
        "wrong-grant publish must be Failed(NotAdmitted(Assignment)), got {wrong_grant_outcome:?}"
    );

    let wrong_intent = PublicationIntent::new(
        PublishAttempt::new(
            shard,
            recovery(1),
            GrantId::from_parts(recovery(1), epoch(2)),
            revision(rig.pointer().revision().get()),
            RemoteBaseGeneration::Empty,
            prepared_one.candidate().clone(),
            publication(0xc2),
        )
        .unwrap(),
        super::owner_at(1, 2, 2),
    )
    .unwrap();
    let wrong_intent_path = rig.intent_path(&wrong_intent);
    let wrong_intent_objects = authority_objects(&rig, &intent_one, &intent_two);
    let wrong_intent_etcd = rig.etcd_image().await;
    let stats_before_wrong_intent = child.stats().await;
    assert_eq!(
        root_object(&rig, &wrong_intent_path).0,
        404,
        "absent QINT is root-observed 404 before the reconcile call"
    );
    let wrong_intent_outcome = completed(
        client_two
            .reconcile_publication(
                header(CAP_RECONCILE_PUBLICATION_V1, 0x0a),
                wrong_intent,
                Duration::from_secs(10),
                &cancel,
            )
            .await,
    );
    assert_eq!(
        root_object(&rig, &wrong_intent_path).0,
        404,
        "absent QINT is root-observed 404 after the reconcile call"
    );
    let stats_after_wrong_intent = child.stats().await;
    assert_eq!(
        stats_after_wrong_intent["publish"],
        stats_before_wrong_intent["publish"]
    );
    assert_eq!(
        stats_after_wrong_intent["reconcile"],
        stats_before_wrong_intent["reconcile"] + 1
    );
    assert_eq!(
        stats_after_wrong_intent["active_work"], 0,
        "absent-intent reconcile releases its admission permit"
    );
    assert_child_nonmutation(
        &stats_before_wrong_intent,
        &stats_after_wrong_intent,
        "wrong-intent reconcile",
    );
    assert_eq!(
        authority_objects(&rig, &intent_one, &intent_two),
        wrong_intent_objects,
        "wrong-intent reconcile leaves authority images unchanged"
    );
    assert_eq!(rig.etcd_image().await, wrong_intent_etcd);
    assert!(
        matches!(
            wrong_intent_outcome.result(),
            PublicationCallResult::Completed(ReconcileOutcome::OutcomeUnknown)
        ),
        "absent-intent reconcile must be Completed(OutcomeUnknown), got {wrong_intent_outcome:?}"
    );

    let stopped = child.stop().await;
    assert_eq!(stopped["active_work"], 0);
    rig.finish().await;
}
