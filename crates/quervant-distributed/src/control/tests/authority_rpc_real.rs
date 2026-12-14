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
use quervant_objectstore::{S3Config, S3ObjectStore, rustfs_reference_capabilities};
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
use crate::publication::{PublicationHistory, PublicationIntent};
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
        let objects = Arc::new(GuardedStore::new(
            S3ObjectStore::new(
                S3Config::new(
                    child_string(&config, "s3_endpoint"),
                    child_string(&config, "s3_region"),
                    child_string(&config, "s3_bucket"),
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

    // Publish generation one through the cross-process Authority endpoint.
    let prepared_one = rig.prepare(RemoteBaseGeneration::Empty, "a", 1).await;
    let attempt_one = rig.attempt(
        rig.pointer().revision().get(),
        RemoteBaseGeneration::Empty,
        &prepared_one,
        0xa1,
        1,
    );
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
    let stats_after_one = child.stats().await;
    assert_eq!(stats_after_one["publish"], 1);

    // Current exact reconcile is read-only and matches the raw oracle.
    let before = (
        root_object(&rig, &rig.pointer_path()),
        root_object(&rig, &rig.intent_path(&intent_one)),
        rig.etcd_image().await,
    );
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
    let stats_reconcile = child.stats().await;
    assert_eq!(stats_reconcile["publish"], 1);
    assert_eq!(stats_reconcile["reconcile"], 1);
    assert_eq!(root_object(&rig, &rig.pointer_path()), before.0);
    assert_eq!(root_object(&rig, &rig.intent_path(&intent_one)), before.1);
    assert_eq!(rig.etcd_image().await, before.2);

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
    let mut wrong_scope_wire = crate::rpc::authority_codec::attempt_to_wire(&attempt_one);
    wrong_scope_wire.shard.as_mut().unwrap().shard = 1;
    let wrong_scope =
        crate::rpc::authority_codec::attempt_from_wire(&wrong_scope_wire, None).unwrap();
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
    let stats_refused = child.stats().await;
    assert_eq!(stats_refused["publish"], 1);
    assert_eq!(stats_refused["reconcile"], 1);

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

    // Historical exact reconcile of generation one by original owner.
    let before_hist = (
        root_object(&rig, &rig.pointer_path()),
        root_object(&rig, &rig.intent_path(&intent_one)),
        rig.etcd_image().await,
    );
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
    assert!(matches!(
        historical.result(),
        PublicationCallResult::Completed(
            ReconcileOutcome::CommittedCurrent | ReconcileOutcome::CommittedHistorical
        )
    ));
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

    // Reconcile current generation two and historical generation one after
    // takeover with zero pointer writes or object uploads.
    let snapshot_before = (
        root_object(&rig, &rig.pointer_path()),
        root_object(&rig, &rig.intent_path(&intent_one)),
        root_object(&rig, &rig.intent_path(&intent_two)),
        root_object(&rig, &rig.history_path(1)),
        rig.etcd_image().await,
    );
    let stats_before_reconciles = child.stats().await;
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
    let stats_after_reconciles = child.stats().await;
    assert_eq!(
        stats_after_reconciles["publish"], stats_before_reconciles["publish"],
        "reconciles never publish"
    );
    assert_eq!(
        stats_after_reconciles["reconcile"],
        stats_before_reconciles["reconcile"] + 2
    );
    assert_eq!(
        root_object(&rig, &rig.pointer_path()),
        snapshot_before.0,
        "QPUB bytes and ETag unchanged"
    );
    assert_eq!(
        root_object(&rig, &rig.intent_path(&intent_one)),
        snapshot_before.1
    );
    assert_eq!(
        root_object(&rig, &rig.intent_path(&intent_two)),
        snapshot_before.2
    );
    assert_eq!(root_object(&rig, &rig.history_path(1)), snapshot_before.3);
    assert_eq!(rig.etcd_image().await, snapshot_before.4);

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
    assert!(matches!(
        wrong_grant_outcome.result(),
        PublicationCallResult::Failed(_)
    ));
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
    assert!(
        matches!(
            wrong_intent_outcome.result(),
            PublicationCallResult::Failed(_)
                | PublicationCallResult::Completed(ReconcileOutcome::OutcomeUnknown)
        ),
        "wrong intent must stay non-positive, got {wrong_intent_outcome:?}"
    );
    assert_eq!(
        root_object(&rig, &rig.pointer_path()),
        snapshot_before.0,
        "wrong grant/intent never mutates QPUB"
    );
    assert_eq!(rig.etcd_image().await, snapshot_before.4);

    let stopped = child.stop().await;
    assert_eq!(stopped["active_work"], 0);
    rig.finish().await;
}
