//! Real cross-process host entry-point acceptance for the production binaries.
//!
//! Launches the actual `quervant-search-node` and `quervant-coordinator`
//! binaries as separate OS processes over the owned authenticated etcd fixture,
//! the digest-pinned RustFS fixture and generated mTLS PKI. Secret values and
//! inherited privileged environment names never enter child diagnostics.

#![allow(dead_code)]
#![allow(clippy::too_many_lines)]

mod control;
mod support;

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use tokio::io::AsyncReadExt;
use tokio::process::Child;

use quervant_distributed::catalog::ClusterId;
use quervant_distributed::control::{
    ControlReader, Coordinator, CoordinatorId, CoordinatorTick, FailureDomain, Incarnation,
    NodeCapacity, NodeId, NodeProfile, RoleMask, bootstrap_control,
};
use quervant_distributed::enrollment::{EnrollmentEntry, EnrollmentRoster};
use quervant_distributed::service::ServiceRole;

use control::fixture::ClusterFixture;
use support::publication::PublicationFixture;

const CID_BYTES: [u8; 16] = [0x21; 16];

fn cid() -> ClusterId {
    ClusterId::from_bytes(CID_BYTES).unwrap()
}

fn node() -> NodeId {
    NodeId::new(1).unwrap()
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn temp_dir(label: &str) -> tempfile::TempDir {
    let dir = tempfile::Builder::new()
        .prefix(&format!("quervant-host-process-{label}-"))
        .tempdir()
        .unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    }
    dir
}

fn write_private(path: &Path, bytes: &[u8]) -> PathBuf {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, bytes).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600)).unwrap();
    }
    path.to_path_buf()
}

fn free_port() -> u16 {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    listener.local_addr().unwrap().port()
}

fn binary(name: &str, env_name: &str) -> PathBuf {
    if let Ok(raw) = std::env::var(env_name) {
        let path = PathBuf::from(raw);
        assert!(path.is_file());
        return path;
    }
    let exe = std::env::current_exe().unwrap();
    let target = exe.parent().and_then(Path::parent).unwrap();
    let path = target.join(name);
    assert!(path.is_file(), "missing host binary {name}");
    path
}

struct HostChild {
    child: Child,
    stderr: Option<tokio::process::ChildStderr>,
}

impl HostChild {
    fn spawn(binary: &Path, config: &Path, extra_env: Option<(&str, &str)>) -> Self {
        let mut command = tokio::process::Command::new(binary);
        command
            .env_clear()
            .env("QUERVANT_HOST_RUNTIME_THREADS", "4")
            .arg(config)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        if let Some((name, value)) = extra_env {
            command.env(name, value);
        }
        let mut child = command.spawn().expect("spawn host");
        let stderr = child.stderr.take();
        Self { child, stderr }
    }

    fn pid(&self) -> u32 {
        self.child.id().unwrap()
    }

    async fn read_stderr(&mut self) -> String {
        let Some(mut stderr) = self.stderr.take() else {
            return String::new();
        };
        let mut out = String::new();
        let _ = stderr.read_to_string(&mut out).await;
        out
    }

    async fn wait_timeout(&mut self, limit: Duration) -> Option<std::process::ExitStatus> {
        tokio::time::timeout(limit, self.child.wait())
            .await
            .ok()
            .and_then(Result::ok)
    }

    async fn stop_graceful(mut self) -> std::process::ExitStatus {
        let _ = rustix::process::kill_process(
            rustix::process::Pid::from_raw(self.pid() as i32).expect("pid"),
            rustix::process::Signal::TERM,
        );
        if let Some(status) = self.wait_timeout(Duration::from_secs(20)).await {
            return status;
        }
        let _ = self.child.start_kill();
        self.child.wait().await.unwrap()
    }
}

async fn acquire(coord: &mut Coordinator) {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(60);
    loop {
        match coord.tick().await {
            Ok(CoordinatorTick::Acquired { .. }) => return,
            Ok(_)
            | Err(
                quervant_distributed::control::ControlError::Conflict
                | quervant_distributed::control::ControlError::Unavailable
                | quervant_distributed::control::ControlError::Deadline
                | quervant_distributed::control::ControlError::AmbiguousWrite,
            ) => {}
            Err(error) => panic!("election failure: {error:?}"),
        }
        assert!(tokio::time::Instant::now() < deadline, "election timeout");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

fn node_profile() -> NodeProfile {
    NodeProfile::new(
        node(),
        FailureDomain::new(1).unwrap(),
        RoleMask::BOTH,
        NodeCapacity::new(2, 2, 2, 12, 16).unwrap(),
    )
    .unwrap()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires owned three-member etcd and pinned RustFS; run tests/distributed/run-publication.sh"]
async fn host_process_r01_binaries_env_credentials_and_root_contention() {
    let cluster = ClusterFixture::start().await;
    let _ = quervant_distributed::catalog::EtcdCatalog::bootstrap_new(
        cluster.config(&cluster.pki.catalog_bootstrap),
    )
    .await
    .unwrap();
    bootstrap_control(cluster.endpoints(&cluster.pki.bootstrap))
        .await
        .unwrap();
    let fixture = PublicationFixture::provision(
        "hostproc",
        cid(),
        quervant_distributed::catalog::IndexId::new(1).unwrap(),
        2,
    )
    .await;
    let pki = cluster.pki.clone();
    let principal = format!("d03-node-{:016x}", node().get());
    let roster = EnrollmentRoster::new(
        cid(),
        cluster.native(),
        vec![
            EnrollmentEntry::new(
                principal.clone(),
                pki.nodes[0].fingerprint,
                node(),
                Incarnation::new(1).unwrap(),
                ServiceRole::SearchNode,
            )
            .unwrap(),
        ],
    )
    .unwrap();
    let mut setup = Coordinator::new(
        cluster.endpoints(&pki.coord_a),
        CoordinatorId::new(1).unwrap(),
    );
    acquire(&mut setup).await;
    setup.configure_node(node_profile()).await.unwrap();
    setup.resign().await.unwrap();
    let mut enrollment = Coordinator::with_enrollment(
        cluster.endpoints(&pki.coord_a),
        CoordinatorId::new(8).unwrap(),
        roster.clone(),
    )
    .unwrap();
    acquire(&mut enrollment).await;
    match enrollment.bootstrap_enrollment().await {
        Ok(_) | Err(quervant_distributed::control::ControlError::AlreadyInitialized) => {}
        Err(error) => panic!("bootstrap: {error:?}"),
    }
    enrollment.resign().await.unwrap();

    let workspace = temp_dir("workspace");
    let config_dir = temp_dir("config");
    let verification = temp_dir("verify");
    let node_port = free_port();
    let authority_port = free_port();
    let ports: Vec<u16> = (0..3).map(|index| cluster.client_port_at(index)).collect();
    let etcd_endpoints: Vec<serde_json::Value> = ports
        .iter()
        .map(|port| {
            serde_json::json!({
                "endpoint": format!("https://127.0.0.1:{port}"),
                "dns_name": "localhost",
                "ca_file": pki.ca.display().to_string(),
                "cert_file": pki.nodes[0].cert.display().to_string(),
                "key_file": pki.nodes[0].key.display().to_string(),
            })
        })
        .collect();
    let capacity = serde_json::json!({
        "node_id": 1,
        "failure_domain": 1,
        "roles": "both",
        "reader_slots": 2,
        "writer_slots": 2,
        "bootstrap_slots": 2,
        "memory_units": 12,
        "disk_units": 16,
        "host_id": 1,
        "workspace_root": workspace.path().display().to_string(),
        "share": {
            "readers": 2, "writers": 2, "materializations": 2,
            "queue_items": 32, "memory_mib": 4096, "workspace_mib": 8192,
            "in_flight_calls": 8, "get_rate_mib_s": 128, "get_burst_mib": 64
        }
    });
    let node_config_value = serde_json::json!({
        "version": 1,
        "kind": "search_node",
        "cluster_id": hex(cid().as_bytes()),
        "native_cluster_id": cluster.native(),
        "node_id": 1,
        "incarnation": 1,
        "principal_id": principal,
        "enrollment_fingerprint": hex(&pki.nodes[0].fingerprint),
        "workspace_root": workspace.path().display().to_string(),
        "etcd_endpoints": etcd_endpoints,
        "capacity_roster": [capacity],
        "s3_endpoint": fixture.http.endpoint(),
        "s3_region": fixture.http.region(),
        "s3_bucket": fixture.bucket,
        "s3_prefix": "",
        "reader_credentials": {
            "access_key": fixture.reader.access,
            "secret_key": fixture.reader.secret,
        },
        "writer_credentials": {
            "access_key": fixture.writer.access,
            "secret_key": fixture.writer.secret,
        },
        "lifecycle_bind": format!("127.0.0.1:{node_port}"),
        "lifecycle_server": {
            "cert_file": pki.nodes[0].cert.display().to_string(),
            "key_file": pki.nodes[0].key.display().to_string(),
            "ca_file": pki.ca.display().to_string(),
        },
        "peer_bindings": [{
            "principal_id": "coord-a",
            "fingerprint": hex(&pki.coord_a.fingerprint),
            "role": "coordinator",
        }],
        "authority_endpoint": format!("https://127.0.0.1:{authority_port}"),
        "authority_pinned_leaf": hex(&pki.coord_b.fingerprint),
        "authority_dns_name": "localhost",
        "authority_ca_file": pki.ca.display().to_string(),
        "authority_cert_file": pki.nodes[0].cert.display().to_string(),
        "authority_key_file": pki.nodes[0].key.display().to_string(),
    });
    let node_config = write_private(
        &config_dir.path().join("node.json"),
        serde_json::to_vec(&node_config_value).unwrap().as_slice(),
    );
    let coord_config_value = serde_json::json!({
        "version": 1,
        "kind": "coordinator",
        "cluster_id": hex(cid().as_bytes()),
        "native_cluster_id": cluster.native(),
        "coordinator_id": 1,
        "etcd_endpoints": ports.iter().map(|port| serde_json::json!({
            "endpoint": format!("https://127.0.0.1:{port}"),
            "dns_name": "localhost",
            "ca_file": pki.ca.display().to_string(),
            "cert_file": pki.coord_a.cert.display().to_string(),
            "key_file": pki.coord_a.key.display().to_string(),
        })).collect::<Vec<_>>(),
        "enrollment_roster": [{
            "principal_id": principal,
            "fingerprint": hex(&pki.nodes[0].fingerprint),
            "node_id": 1,
            "incarnation": 1,
            "role": "search_node",
        }],
        "capacity_roster": [serde_json::json!({
            "node_id": 1,
            "failure_domain": 1,
            "roles": "both",
            "reader_slots": 2,
            "writer_slots": 2,
            "bootstrap_slots": 2,
            "memory_units": 12,
            "disk_units": 16,
            "host_id": 1,
            "workspace_root": workspace.path().display().to_string(),
            "share": {
                "readers": 2, "writers": 2, "materializations": 2,
                "queue_items": 32, "memory_mib": 4096, "workspace_mib": 8192,
                "in_flight_calls": 8, "get_rate_mib_s": 128, "get_burst_mib": 64
            }
        })],
        "s3_endpoint": fixture.http.endpoint(),
        "s3_region": fixture.http.region(),
        "s3_bucket": fixture.bucket,
        "s3_prefix": "",
        "authority_credentials": {
            "access_key": fixture.authority.access,
            "secret_key": fixture.authority.secret,
        },
        "authority_bind": format!("127.0.0.1:{authority_port}"),
        "authority_server": {
            "cert_file": pki.coord_b.cert.display().to_string(),
            "key_file": pki.coord_b.key.display().to_string(),
            "ca_file": pki.ca.display().to_string(),
        },
        "lifecycle_endpoints": [{
            "node_id": 1,
            "incarnation": 1,
            "endpoint": format!("https://127.0.0.1:{node_port}"),
            "pinned_leaf": hex(&pki.nodes[0].fingerprint),
            "dns_name": "localhost",
            "ca_file": pki.ca.display().to_string(),
            "cert_file": pki.coord_a.cert.display().to_string(),
            "key_file": pki.coord_a.key.display().to_string(),
        }],
        "verification_workspace": verification.path().display().to_string(),
        "authority_scope": {"index_id": 1, "shard": 0, "shard_count": 2},
        "local_instructions": [],
    });
    let coord_config = write_private(
        &config_dir.path().join("coord.json"),
        serde_json::to_vec(&coord_config_value).unwrap().as_slice(),
    );

    let node_bin = binary("quervant-search-node", "QUERVANT_HOST_NODE_BIN");
    let coord_bin = binary("quervant-coordinator", "QUERVANT_HOST_COORDINATOR_BIN");
    let marker = "synthetic-privileged-host-secret-6f2a";

    // Inherited privileged environment name is rejected before config read or
    // any registration transaction, without echoing the value.
    let mut contaminated =
        HostChild::spawn(&node_bin, &node_config, Some(("RUSTFS_SECRET_KEY", marker)));
    let status = contaminated
        .wait_timeout(Duration::from_secs(10))
        .await
        .unwrap();
    assert_eq!(status.code(), Some(97));
    let stderr = contaminated.read_stderr().await;
    assert_eq!(stderr.trim(), "HOST_ENVIRONMENT_REJECTED");
    assert!(!stderr.contains(marker));
    let view = ControlReader::new(cluster.endpoints(&pki.observer))
        .view()
        .await
        .unwrap();
    assert!(
        view.nodes()
            .iter()
            .all(|entry| entry.live_incarnation().is_none())
    );

    let node_host = HostChild::spawn(&node_bin, &node_config, None);
    let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
    loop {
        let view = ControlReader::new(cluster.endpoints(&pki.observer))
            .view()
            .await
            .unwrap();
        if view
            .nodes()
            .iter()
            .any(|entry| entry.live_incarnation() == Some(Incarnation::new(1).unwrap()))
        {
            break;
        }
        assert!(tokio::time::Instant::now() < deadline, "node live timeout");
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let mut enroll_live = Coordinator::with_enrollment(
        cluster.endpoints(&pki.coord_a),
        CoordinatorId::new(9).unwrap(),
        roster.clone(),
    )
    .unwrap();
    acquire(&mut enroll_live).await;
    match enroll_live.bootstrap_enrollment().await {
        Ok(_) | Err(quervant_distributed::control::ControlError::AlreadyInitialized) => {}
        Err(error) => panic!("bootstrap: {error:?}"),
    }
    enroll_live
        .enrol_node(node(), Incarnation::new(1).unwrap())
        .await
        .unwrap();
    enroll_live.resign().await.unwrap();
    let epoch_key = format!("/quervant/v1/control/nodes/{:016x}/epoch", node().get()).into_bytes();
    let live_key = format!("/quervant/v1/control/nodes/{:016x}/live", node().get()).into_bytes();
    let mut root = cluster.raw_client(&pki.root).await;
    let epoch_before = root.exact(&epoch_key).await.expect("epoch");
    let live_before = root.exact(&live_key).await.expect("live");

    let mut contender = HostChild::spawn(&node_bin, &node_config, None);
    let status = contender
        .wait_timeout(Duration::from_secs(10))
        .await
        .unwrap();
    assert!(!status.success());
    let stderr = contender.read_stderr().await;
    assert!(stderr.contains("HOST_ROOT_LOCK_BUSY"), "{stderr}");
    let epoch_after = root.exact(&epoch_key).await.expect("epoch");
    let live_after = root.exact(&live_key).await.expect("live");
    assert_eq!(epoch_after, epoch_before);
    assert_eq!(live_after.value, live_before.value);

    let coord_host = HostChild::spawn(&coord_bin, &coord_config, None);
    let deadline = tokio::time::Instant::now() + Duration::from_secs(25);
    loop {
        let view = ControlReader::new(cluster.endpoints(&pki.observer))
            .view()
            .await
            .unwrap();
        if view
            .leader()
            .is_some_and(|leader| leader.coordinator_id() == CoordinatorId::new(1).unwrap())
        {
            break;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "coordinator leader timeout"
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let status = coord_host.stop_graceful().await;
    assert!(status.success());
    let status = node_host.stop_graceful().await;
    assert!(status.success());

    // F3 process oracle: an otherwise valid node identity configured with a
    // wrong-role leaf at any node TLS use is rejected with a fixed sanitized
    // code before binding its listener or performing any etcd/provider work.
    let raw_before = {
        let mut root = cluster.raw_client(&pki.root).await;
        root.snapshot(b"/quervant/v1/").await.records
    };
    let wrong_leaf = pki.coord_a.cert.display().to_string();
    let mut wrong_leaf_configs = Vec::new();
    for (label, mutate) in [
        ("etcd-leaf", 0u8),
        ("lifecycle-leaf", 1u8),
        ("authority-leaf", 2u8),
    ] {
        let mut value = node_config_value.clone();
        match mutate {
            0 => {
                for endpoint in value["etcd_endpoints"].as_array_mut().unwrap() {
                    endpoint["cert_file"] = serde_json::json!(wrong_leaf);
                }
            }
            1 => value["lifecycle_server"]["cert_file"] = serde_json::json!(wrong_leaf),
            _ => value["authority_cert_file"] = serde_json::json!(wrong_leaf),
        }
        let path = write_private(
            &config_dir.path().join(format!("{label}.json")),
            serde_json::to_vec(&value).unwrap().as_slice(),
        );
        let mut child = HostChild::spawn(&node_bin, &path, None);
        let status = child
            .wait_timeout(Duration::from_secs(10))
            .await
            .expect("wrong-leaf child exits before network work");
        assert_eq!(status.code(), Some(1), "{label}");
        let stderr = child.read_stderr().await;
        assert!(stderr.contains("HOST_TLS_CONFIG"), "{label}: {stderr}");
        let _listener = std::net::TcpListener::bind(("127.0.0.1", node_port))
            .expect("wrong leaf must fail before listener bind");
        wrong_leaf_configs.push(path);
    }
    assert_eq!(wrong_leaf_configs.len(), 3);

    // F6 resource-limit process oracle: one-over configured slots fail typed
    // configuration validation before any listener/registration side effect.
    let mut invalid_limit = node_config_value.clone();
    invalid_limit["capacity_roster"][0]["reader_slots"] = serde_json::json!(33);
    let limit_path = write_private(
        &config_dir.path().join("invalid-limit.json"),
        serde_json::to_vec(&invalid_limit).unwrap().as_slice(),
    );
    let mut child = HostChild::spawn(&node_bin, &limit_path, None);
    let status = child
        .wait_timeout(Duration::from_secs(10))
        .await
        .expect("invalid-limit child exits");
    assert_eq!(status.code(), Some(1));
    let stderr = child.read_stderr().await;
    assert!(stderr.contains("HOST_INVALID_CONFIG"), "{stderr}");
    let _listener = std::net::TcpListener::bind(("127.0.0.1", node_port))
        .expect("invalid limit must fail before listener bind");
    let raw_after = {
        let mut root = cluster.raw_client(&pki.root).await;
        root.snapshot(b"/quervant/v1/").await.records
    };
    assert_eq!(
        raw_after.keys().collect::<Vec<_>>(),
        raw_before.keys().collect::<Vec<_>>(),
        "rejected configs perform no etcd registration or rewrites"
    );
    for (key, record) in &raw_before {
        assert_eq!(raw_after.get(key).map(|r| &r.value), Some(&record.value));
    }
    cluster.finish().await;
}
