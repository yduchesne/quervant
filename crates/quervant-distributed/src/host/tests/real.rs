//! D05-G2 real-process host acceptance cases (R1–R5).
//!
//! Each case starts an owned three-member etcd cluster and the pinned RustFS
//! fixture, launches the actual production Search Node and Coordinator binaries
//! as separate OS processes with only their private config files and clean
//! environments, and verifies raw etcd/QPUB/storage and independent Core
//! reader observations.

#![allow(clippy::duplicate_mod)]
#![allow(clippy::too_many_arguments)]
#![allow(clippy::too_many_lines)]
#![allow(dead_code)]

#[path = "../../../tests/control/fixture.rs"]
mod cluster_fixture;
#[path = "../../../../quervant-objectstore/tests/support/credentials.rs"]
mod credentials;
#[path = "../../../tests/control/pki.rs"]
mod pki;
#[path = "../../../../quervant-objectstore/tests/support/rustfs_fixture.rs"]
mod rustfs_fixture;
#[path = "../../../tests/support/publication.rs"]
mod support_publication;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;

use quervant_core::analysis::{AnalyzerRegistry, NeverCancel};
use quervant_core::contract::budget::Budgets;
use quervant_core::contract::document::{Cardinality, Document, DocumentKey, FieldValues};
use quervant_core::contract::query::Query;
use quervant_core::contract::result::TopK;
use quervant_core::contract::schema::{FieldDefinition, FieldOptions, Schema};
use quervant_core::contract::value::{FieldType, FieldValue};
use quervant_core::index::IndexLimits;
use quervant_core::remote::{
    ExternalGenerationReader, ExternalPublicationWriter, PreparationOutcome, PreparedGeneration,
    RemoteBaseGeneration, RemoteConfig, RemoteGeneration, RemoteTransferConfig,
};
use quervant_core::search::{LexicalSearcher, SearchLimits};
use quervant_objectstore::S3ObjectStore;
use tokio::io::AsyncReadExt;
use tokio::process::{Child, ChildStderr};

use cluster_fixture::{ClusterFixture, RawRecord};
use support_publication::PublicationFixture;

use crate::catalog::{
    EntryVersion, EtcdCatalog, IndexId, IndexName, LogicalShardId, OperationId,
    ProvisioningOperationId, RoutingTopology,
};
use crate::control::lifecycle::EnrollmentFreshness;
use crate::control::placement::SlotProbeRequest;
use crate::control::{
    Assignment, BeginOutcome, ChangeOutcome, ConfirmOutcome, ControlError, ControlReader,
    Coordinator, CoordinatorId, CoordinatorTick, FailureDomain, FinishOutcome, Incarnation,
    NodeCapacity, NodeId, NodeProfile, ObservedReader, PlacementPolicy, RoleMask,
    bootstrap_control,
};
use crate::enrollment::{EnrollmentEntry, EnrollmentRoster};
use crate::publication::{
    NodeEnrollment, PublicationCaller, PublicationPointer, PublicationVerifier, PublishAttempt,
    ReconcileOutcome, RecoveryGeneration, WriterGrant, canonical_data_prefix,
};
use crate::rpc::lifecycle::{EtcdEnrollmentFreshness, LifecycleEndpointConfig, LifecycleTransport};
use crate::rpc::tls::ClientTlsMaterial;
use crate::service::{Principal, ServiceRole};

const CID_BYTES: [u8; 16] = [0x21; 16];

fn cid() -> crate::catalog::ClusterId {
    crate::catalog::ClusterId::from_bytes(CID_BYTES).unwrap()
}

fn index_id() -> IndexId {
    IndexId::new(1).unwrap()
}

fn index_name() -> IndexName {
    IndexName::new("alpha").unwrap()
}

fn node() -> NodeId {
    NodeId::new(1).unwrap()
}

fn shard_id(number: u32) -> LogicalShardId {
    RoutingTopology::new(2)
        .unwrap()
        .shard(cid(), index_id(), number)
        .unwrap()
}

fn op(byte: u8) -> OperationId {
    OperationId::from_bytes([byte; 16]).unwrap()
}

fn provisioning(byte: u8) -> ProvisioningOperationId {
    ProvisioningOperationId::new(op(byte))
}

fn profile() -> NodeProfile {
    NodeProfile::new(
        node(),
        FailureDomain::new(1).unwrap(),
        RoleMask::BOTH,
        NodeCapacity::new(2, 2, 2, 12, 16).unwrap(),
    )
    .unwrap()
}

fn grant_key(shard: LogicalShardId) -> Vec<u8> {
    format!(
        "/quervant/v1/publication/grants/{}/{:08x}",
        shard.index(),
        shard.shard()
    )
    .into_bytes()
}

fn recovery_key(shard: LogicalShardId) -> Vec<u8> {
    format!(
        "/quervant/v1/publication/recovery/{}/{:08x}",
        shard.index(),
        shard.shard()
    )
    .into_bytes()
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn text_schema() -> Schema {
    Schema::new(
        vec![
            FieldDefinition::new(
                "body",
                FieldType::Text,
                Cardinality::Single,
                FieldOptions::indexed_stored(),
            )
            .with_analyzer("standard_folded"),
        ],
        None,
    )
    .unwrap()
}

fn document(key: &str, body: &str) -> Document {
    let mut document = Document::new(DocumentKey::new(key).unwrap());
    document
        .insert(
            "body",
            FieldValues::Single(FieldValue::Text(body.to_owned())),
        )
        .unwrap();
    document
}

fn node_principal(incarnation: u64) -> String {
    if incarnation == 1 {
        format!("d03-node-{:016x}", node().get())
    } else {
        format!("d03-node-{:016x}-inc{incarnation}", node().get())
    }
}

fn roster_for(cluster: &ClusterFixture, second: bool) -> EnrollmentRoster {
    let pki = &cluster.pki;
    let mut entries = vec![
        EnrollmentEntry::new(
            node_principal(1),
            pki.nodes[0].fingerprint,
            node(),
            Incarnation::new(1).unwrap(),
            ServiceRole::SearchNode,
        )
        .unwrap(),
    ];
    if second {
        entries.push(
            EnrollmentEntry::new(
                node_principal(2),
                pki.nodes[1].fingerprint,
                node(),
                Incarnation::new(2).unwrap(),
                ServiceRole::SearchNode,
            )
            .unwrap(),
        );
    }
    EnrollmentRoster::new(cid(), cluster.native(), entries).unwrap()
}

fn temp_dir(label: &str) -> tempfile::TempDir {
    let dir = tempfile::Builder::new()
        .prefix(&format!("quervant-host-real-{label}-"))
        .tempdir()
        .expect("temp dir");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    }
    dir
}

fn write_private(path: &Path, bytes: &[u8]) -> PathBuf {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, bytes).expect("write config");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600)).unwrap();
    }
    path.to_path_buf()
}

fn free_port() -> u16 {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind free port");
    listener.local_addr().unwrap().port()
}

fn host_binary(name: &str, env_name: &str) -> PathBuf {
    if let Ok(raw) = std::env::var(env_name) {
        let path = PathBuf::from(raw);
        assert!(path.is_file(), "configured {env_name} is missing");
        return path;
    }
    let exe = std::env::current_exe().expect("current exe");
    let target = exe
        .parent()
        .and_then(Path::parent)
        .expect("target/debug from deps");
    let path = target.join(name);
    assert!(
        path.is_file(),
        "production host binary {name} is missing; build bins before the host target"
    );
    path
}

struct HostChild {
    child: Child,
    stderr: Option<ChildStderr>,
}

impl HostChild {
    fn spawn(binary: &Path, config: &Path) -> Self {
        let mut command = tokio::process::Command::new(binary);
        command
            .env_clear()
            .env("QUERVANT_HOST_RUNTIME_THREADS", "4")
            .arg(config)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        let mut child = command.spawn().expect("spawn host process");
        let stderr = child.stderr.take();
        Self { child, stderr }
    }

    fn pid(&self) -> u32 {
        self.child.id().expect("child pid")
    }

    async fn read_stderr(&mut self) -> String {
        let Some(mut stderr) = self.stderr.take() else {
            return String::new();
        };
        let mut text = String::new();
        let _ = stderr.read_to_string(&mut text).await;
        text
    }

    async fn wait_timeout(&mut self, limit: Duration) -> Option<std::process::ExitStatus> {
        tokio::time::timeout(limit, self.child.wait())
            .await
            .ok()
            .and_then(Result::ok)
    }

    async fn kill_abrupt(mut self) -> std::process::ExitStatus {
        let _ = self.child.start_kill();
        self.child.wait().await.expect("kill host")
    }

    async fn stop_graceful(mut self) -> std::process::ExitStatus {
        let pid = self.pid();
        let _ = rustix::process::kill_process(
            rustix::process::Pid::from_raw(pid as i32).expect("valid pid"),
            rustix::process::Signal::TERM,
        );
        if let Some(status) = self.wait_timeout(Duration::from_secs(20)).await {
            return status;
        }
        let _ = self.child.start_kill();
        self.child.wait().await.expect("kill host")
    }

    async fn stop_graceful_with_stderr(mut self) -> (std::process::ExitStatus, String) {
        let pid = self.pid();
        let _ = rustix::process::kill_process(
            rustix::process::Pid::from_raw(pid as i32).expect("valid pid"),
            rustix::process::Signal::TERM,
        );
        let status = if let Some(status) = self.wait_timeout(Duration::from_secs(20)).await {
            status
        } else {
            let _ = self.child.start_kill();
            self.child.wait().await.expect("kill host")
        };
        let stderr = self.read_stderr().await;
        (status, stderr)
    }
}

struct ParentRig {
    cluster: Option<ClusterFixture>,
    fixture: PublicationFixture,
    roster: EnrollmentRoster,
    verifier: PublicationVerifier,
    temps: Vec<tempfile::TempDir>,
}

impl ParentRig {
    fn cluster(&self) -> &ClusterFixture {
        self.cluster.as_ref().expect("cluster")
    }
    fn cluster_mut(&mut self) -> &mut ClusterFixture {
        self.cluster.as_mut().expect("cluster")
    }
    fn fresh_workspace(&mut self, label: &str) -> PathBuf {
        let dir = temp_dir(label);
        let path = dir.path().to_path_buf();
        self.temps.push(dir);
        path
    }
    fn fresh_dir(&mut self, label: &str) -> PathBuf {
        let dir = temp_dir(label);
        let path = dir.path().to_path_buf();
        self.temps.push(dir);
        path
    }
    async fn raw(&mut self, prefix: &[u8]) -> BTreeMap<Vec<u8>, RawRecord> {
        self.cluster_mut().root().snapshot(prefix).await.records
    }
    async fn finish(mut self) {
        self.temps.clear();
        if let Some(cluster) = self.cluster.take() {
            cluster.finish().await;
        }
    }
}

async fn acquire(coord: &mut Coordinator) {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(60);
    loop {
        assert!(
            tokio::time::Instant::now() < deadline,
            "coordinator election timeout"
        );
        match coord.tick().await {
            Ok(CoordinatorTick::Acquired { .. }) => return,
            Ok(_)
            | Err(
                ControlError::Conflict
                | ControlError::Unavailable
                | ControlError::Deadline
                | ControlError::AmbiguousWrite,
            ) => {}
            Err(error) => panic!("unexpected election failure: {error:?}"),
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

async fn prepare_rig(label: &str, second: bool) -> (ParentRig, Coordinator, EntryVersion) {
    let cluster = ClusterFixture::start().await;
    let expected = {
        let _ = EtcdCatalog::bootstrap_new(cluster.config(&cluster.pki.catalog_bootstrap))
            .await
            .expect("catalog bootstrap");
        let mut catalog = EtcdCatalog::open(cluster.config(&cluster.pki.catalog_writer))
            .await
            .expect("catalog open");
        catalog
            .create(op(1), index_name(), &text_schema(), 2)
            .await
            .expect("create index")
            .entry_version()
    };
    bootstrap_control(cluster.endpoints(&cluster.pki.bootstrap))
        .await
        .expect("control bootstrap");
    let fixture = PublicationFixture::provision(label, cid(), index_id(), 2).await;
    if second {
        cluster
            .grant_exact_enrollment_read(
                node(),
                &node_principal(2),
                cluster.pki.nodes[1].fingerprint,
            )
            .await;
    }
    let roster = roster_for(&cluster, second);
    let verifier_dir = temp_dir("verify");
    let verifier = PublicationVerifier::new(verifier_dir.path());
    let mut enrollment = Coordinator::with_enrollment(
        cluster.endpoints(&cluster.pki.coord_a),
        CoordinatorId::new(8).unwrap(),
        roster.clone(),
    )
    .unwrap();
    acquire(&mut enrollment).await;
    match enrollment.bootstrap_enrollment().await {
        Ok(_) | Err(ControlError::AlreadyInitialized) => {}
        Err(error) => panic!("enrollment bootstrap: {error:?}"),
    }
    enrollment
        .resign()
        .await
        .expect("resign enrollment bootstrap");

    let mut coord = Coordinator::new(
        cluster.endpoints(&cluster.pki.coord_a),
        CoordinatorId::new(1).unwrap(),
    );
    acquire(&mut coord).await;
    coord
        .configure_node(profile())
        .await
        .expect("configure node");
    coord
        .manage_index(index_id(), PlacementPolicy::new(1, 2, 3, 3, 4).unwrap())
        .await
        .expect("manage index");
    assert_eq!(
        coord
            .begin_provisioning(index_id(), expected, provisioning(0x91))
            .await
            .expect("begin provisioning"),
        BeginOutcome::Admitted
    );
    for ordinal in 0..2u32 {
        let store = fixture.authority_store(ordinal as usize);
        assert_eq!(
            coord
                .initialize_provisioning_shard(index_id(), provisioning(0x91), ordinal, &store)
                .await
                .expect("initialize shard"),
            ConfirmOutcome::Confirmed
        );
    }
    let finish_store = fixture.authority_store(0);
    assert_eq!(
        coord
            .finish_provisioning(index_id(), provisioning(0x91), op(0x92), &finish_store)
            .await
            .expect("finish provisioning"),
        FinishOutcome::Provisioned
    );
    for ordinal in 0..2u32 {
        let shard = shard_id(ordinal);
        cluster
            .grant_exact_recovery_read(node(), &recovery_key(shard))
            .await;
        cluster
            .grant_exact_writer_control_read(node(), &grant_key(shard), &recovery_key(shard))
            .await;
    }
    (
        ParentRig {
            cluster: Some(cluster),
            fixture,
            roster,
            verifier,
            temps: vec![verifier_dir],
        },
        coord,
        expected,
    )
}

async fn wait_node_live(rig: &ParentRig, incarnation: Incarnation) {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
    loop {
        let view = ControlReader::new(rig.cluster().endpoints(&rig.cluster().pki.observer))
            .view()
            .await
            .expect("control view");
        if view.nodes().iter().any(|entry| {
            entry.profile().node_id() == node() && entry.live_incarnation() == Some(incarnation)
        }) {
            return;
        }
        assert!(tokio::time::Instant::now() < deadline, "node live timeout");
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

async fn wait_assignments(
    rig: &ParentRig,
    coord: &mut Coordinator,
    incarnation: Incarnation,
) -> (Assignment, Assignment) {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
    loop {
        let _ = coord.tick().await;
        let view = ControlReader::new(rig.cluster().endpoints(&rig.cluster().pki.observer))
            .view()
            .await
            .expect("control view");
        let managed = view
            .managed()
            .iter()
            .find(|managed| managed.index_id() == index_id())
            .expect("managed index");
        let shard = managed
            .shards()
            .iter()
            .find(|entry| entry.shard() == shard_id(0))
            .expect("shard 0");
        let writer = shard
            .writer()
            .filter(|a| a.node_id() == node() && a.incarnation() == incarnation);
        let reader = shard
            .readers()
            .iter()
            .map(|entry| *entry.assignment())
            .find(|a| a.node_id() == node() && a.incarnation() == incarnation);
        if let (Some(writer), Some(reader)) = (writer, reader) {
            return (writer, reader);
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "desired assignments timeout"
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

async fn enrol_live_node(rig: &ParentRig, coord: &mut Coordinator, incarnation: Incarnation) {
    coord.resign().await.expect("resign for enrollment");
    let mut enrollment = Coordinator::with_enrollment(
        rig.cluster().endpoints(&rig.cluster().pki.coord_a),
        CoordinatorId::new(8).unwrap(),
        rig.roster.clone(),
    )
    .unwrap();
    acquire(&mut enrollment).await;
    match enrollment.bootstrap_enrollment().await {
        Ok(_) | Err(ControlError::AlreadyInitialized) => {}
        Err(error) => panic!("enrollment bootstrap: {error:?}"),
    }
    let outcome = enrollment
        .enrol_node(node(), incarnation)
        .await
        .expect("enrol live node");
    assert!(
        outcome == ChangeOutcome::Changed || outcome == ChangeOutcome::Unchanged,
        "unexpected enrollment outcome {outcome:?}"
    );
    enrollment.resign().await.expect("resign enrollment");
    acquire(coord).await;
}

async fn wait_reader_report(
    rig: &ParentRig,
    incarnation: Incarnation,
    predicate: impl Fn(ObservedReader) -> bool,
    label: &str,
) -> ObservedReader {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(25);
    loop {
        let view = ControlReader::new(rig.cluster().endpoints(&rig.cluster().pki.observer))
            .view()
            .await
            .expect("control view");
        let observed = view
            .managed()
            .iter()
            .find(|managed| managed.index_id() == index_id())
            .and_then(|managed| {
                managed
                    .shards()
                    .iter()
                    .find(|shard| shard.shard() == shard_id(0))
                    .and_then(|shard| {
                        shard.readers().iter().find_map(|reader| {
                            let assignment = *reader.assignment();
                            if assignment.node_id() == node()
                                && assignment.incarnation() == incarnation
                            {
                                Some(reader.observed())
                            } else {
                                None
                            }
                        })
                    })
            })
            .unwrap_or(ObservedReader::NotObserved);
        if predicate(observed) {
            return observed;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "{label}: last observed {observed:?}"
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

async fn wait_leader(rig: &ParentRig, coordinator: CoordinatorId) {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(25);
    loop {
        let view = ControlReader::new(rig.cluster().endpoints(&rig.cluster().pki.observer))
            .view()
            .await
            .expect("control view");
        if view
            .leader()
            .is_some_and(|leader| leader.coordinator_id() == coordinator)
        {
            return;
        }
        assert!(tokio::time::Instant::now() < deadline, "leader timeout");
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

fn read_qpub(rig: &ParentRig) -> (Vec<u8>, Option<String>, PublicationPointer) {
    let path = rig.fixture.layouts[0].full("authority/CURRENT");
    let response = rig.fixture.root_get(&path);
    assert_eq!(response.status, 200, "root QPUB exists");
    let etag = response.etag();
    let pointer = PublicationPointer::decode(&response.body, shard_id(0)).expect("QPUB");
    (response.body, etag, pointer)
}

async fn wait_pointer_owner(rig: &ParentRig) {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(25);
    loop {
        let (_, _, pointer) = read_qpub(rig);
        if pointer.owner().is_some() {
            return;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "installed owner timeout"
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

fn write_node_config(
    rig: &ParentRig,
    config_dir: &Path,
    name: &str,
    incarnation: Incarnation,
    workspace_root: &Path,
    lifecycle_port: u16,
    authority_port: u16,
) -> PathBuf {
    let cluster = rig.cluster();
    let pki = &cluster.pki;
    let leaf = &pki.nodes[usize::try_from(incarnation.get() - 1).unwrap()];
    let ports: Vec<u16> = (0..3).map(|index| cluster.client_port_at(index)).collect();
    let endpoints: Vec<serde_json::Value> = ports
        .iter()
        .map(|port| {
            serde_json::json!({
                "endpoint": format!("https://127.0.0.1:{port}"),
                "dns_name": "localhost",
                "ca_file": pki.ca.display().to_string(),
                "cert_file": leaf.cert.display().to_string(),
                "key_file": leaf.key.display().to_string(),
            })
        })
        .collect();
    let capacity_entry = serde_json::json!({
        "node_id": 1,
        "failure_domain": 1,
        "roles": "both",
        "reader_slots": 2,
        "writer_slots": 2,
        "bootstrap_slots": 2,
        "memory_units": 12,
        "disk_units": 16,
        "host_id": 1,
        "workspace_root": workspace_root.display().to_string(),
        "share": {
            "readers": 2, "writers": 2, "materializations": 2,
            "queue_items": 32, "memory_mib": 4096, "workspace_mib": 8192,
            "in_flight_calls": 8, "get_rate_mib_s": 128, "get_burst_mib": 64
        }
    });
    let value = serde_json::json!({
        "version": 1,
        "kind": "search_node",
        "cluster_id": hex(cid().as_bytes()),
        "native_cluster_id": cluster.native(),
        "node_id": 1,
        "incarnation": incarnation.get(),
        "principal_id": node_principal(incarnation.get()),
        "enrollment_fingerprint": hex(&leaf.fingerprint),
        "workspace_root": workspace_root.display().to_string(),
        "etcd_endpoints": endpoints,
        "capacity_roster": [capacity_entry],
        "s3_endpoint": rig.fixture.http.endpoint(),
        "s3_region": rig.fixture.http.region(),
        "s3_bucket": rig.fixture.bucket,
        "s3_prefix": "",
        "reader_credentials": {
            "access_key": rig.fixture.reader.access,
            "secret_key": rig.fixture.reader.secret,
        },
        "writer_credentials": {
            "access_key": rig.fixture.writer.access,
            "secret_key": rig.fixture.writer.secret,
        },
        "lifecycle_bind": format!("127.0.0.1:{lifecycle_port}"),
        "lifecycle_server": {
            "cert_file": leaf.cert.display().to_string(),
            "key_file": leaf.key.display().to_string(),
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
        "authority_cert_file": leaf.cert.display().to_string(),
        "authority_key_file": leaf.key.display().to_string(),
    });
    write_private(
        &config_dir.join(format!("{name}.json")),
        serde_json::to_vec(&value).unwrap().as_slice(),
    )
}

fn write_coordinator_config(
    rig: &ParentRig,
    config_dir: &Path,
    name: &str,
    node_workspace: &Path,
    node_port: u16,
    authority_port: u16,
    verification: &Path,
    instructions: serde_json::Value,
) -> PathBuf {
    let cluster = rig.cluster();
    let pki = &cluster.pki;
    let ports: Vec<u16> = (0..3).map(|index| cluster.client_port_at(index)).collect();
    let endpoints: Vec<serde_json::Value> = ports
        .iter()
        .map(|port| {
            serde_json::json!({
                "endpoint": format!("https://127.0.0.1:{port}"),
                "dns_name": "localhost",
                "ca_file": pki.ca.display().to_string(),
                "cert_file": pki.coord_a.cert.display().to_string(),
                "key_file": pki.coord_a.key.display().to_string(),
            })
        })
        .collect();
    let capacity_entry = serde_json::json!({
        "node_id": 1,
        "failure_domain": 1,
        "roles": "both",
        "reader_slots": 2,
        "writer_slots": 2,
        "bootstrap_slots": 2,
        "memory_units": 12,
        "disk_units": 16,
        "host_id": 1,
        "workspace_root": node_workspace.display().to_string(),
        "share": {
            "readers": 2, "writers": 2, "materializations": 2,
            "queue_items": 32, "memory_mib": 4096, "workspace_mib": 8192,
            "in_flight_calls": 8, "get_rate_mib_s": 128, "get_burst_mib": 64
        }
    });
    let value = serde_json::json!({
        "version": 1,
        "kind": "coordinator",
        "cluster_id": hex(cid().as_bytes()),
        "native_cluster_id": cluster.native(),
        "coordinator_id": 1,
        "etcd_endpoints": endpoints,
        "enrollment_roster": [{
            "principal_id": node_principal(1),
            "fingerprint": hex(&pki.nodes[0].fingerprint),
            "node_id": 1,
            "incarnation": 1,
            "role": "search_node",
        }],
        "capacity_roster": [capacity_entry],
        "s3_endpoint": rig.fixture.http.endpoint(),
        "s3_region": rig.fixture.http.region(),
        "s3_bucket": rig.fixture.bucket,
        "s3_prefix": "",
        "authority_credentials": {
            "access_key": rig.fixture.authority.access,
            "secret_key": rig.fixture.authority.secret,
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
        "verification_workspace": verification.display().to_string(),
        "authority_scope": {"index_id": 1, "shard": 0, "shard_count": 2},
        "local_instructions": instructions,
    });
    write_private(
        &config_dir.join(format!("{name}.json")),
        serde_json::to_vec(&value).unwrap().as_slice(),
    )
}

fn lifecycle_transport(
    rig: &ParentRig,
    client_leaf: &pki::Leaf,
    incarnation: Incarnation,
    pin: [u8; 32],
    port: u16,
) -> Arc<LifecycleTransport> {
    let client_tls = ClientTlsMaterial::new(
        client_leaf.cert_pem(),
        client_leaf.key_pem(),
        std::fs::read(&rig.cluster().pki.ca).unwrap(),
        "localhost",
    )
    .unwrap();
    let endpoint = LifecycleEndpointConfig::new(
        node(),
        incarnation,
        format!("https://127.0.0.1:{port}"),
        client_tls,
        pin,
    )
    .unwrap();
    let freshness: Arc<dyn EnrollmentFreshness> = Arc::new(
        EtcdEnrollmentFreshness::new(
            crate::control::EtcdFactory::new(rig.cluster().endpoints(&rig.cluster().pki.coord_a)),
            rig.roster.clone(),
        )
        .unwrap(),
    );
    LifecycleTransport::new(
        cid(),
        rig.cluster().native(),
        rig.roster.clone(),
        vec![endpoint],
        freshness,
    )
    .unwrap()
}

async fn prepare_text_generation(
    rig: &ParentRig,
    base: RemoteBaseGeneration,
    key: &str,
    body: &str,
) -> PreparedGeneration {
    let workspace = temp_dir(&format!("prepare-{key}"));
    let config = RemoteConfig::new(
        canonical_data_prefix(shard_id(0)).unwrap(),
        workspace.path(),
    );
    let mut writer = ExternalPublicationWriter::open_from_base(
        Arc::new(rig.fixture.writer_store(0)),
        config,
        text_schema(),
        AnalyzerRegistry::builtin(),
        IndexLimits::default(),
        base,
    )
    .await
    .expect("open publication writer");
    writer.insert(document(key, body)).expect("insert");
    let prepared = match writer.prepare_commit().await.expect("prepare commit") {
        PreparationOutcome::Prepared(prepared) => prepared,
        PreparationOutcome::NoChange => panic!("preparation must advance"),
    };
    writer.close().expect("close writer");
    prepared
}

async fn publish_document(
    rig: &ParentRig,
    coord: &mut Coordinator,
    grant: WriterGrant,
    incarnation: Incarnation,
    key: &str,
    body: &str,
    publication_byte: u8,
) -> PublicationPointer {
    let (_, _, pointer) = read_qpub(rig);
    let base = match pointer.committed() {
        Some(committed) => RemoteBaseGeneration::Committed(
            RemoteGeneration::new(committed.generation().get(), committed.manifest()).unwrap(),
        ),
        None => RemoteBaseGeneration::Empty,
    };
    let prepared = prepare_text_generation(rig, base, key, body).await;
    let principal = Principal::new(node_principal(incarnation.get()), ServiceRole::SearchNode);
    let enrollment =
        NodeEnrollment::new(node_principal(incarnation.get()), node(), incarnation).unwrap();
    let caller = PublicationCaller::node(&principal, &enrollment).unwrap();
    let attempt = PublishAttempt::new(
        shard_id(0),
        RecoveryGeneration::new(1).unwrap(),
        grant.grant_id(),
        pointer.revision(),
        match pointer.committed() {
            Some(committed) => RemoteBaseGeneration::Committed(
                RemoteGeneration::new(committed.generation().get(), committed.manifest()).unwrap(),
            ),
            None => RemoteBaseGeneration::Empty,
        },
        prepared.candidate().clone(),
        crate::publication::PublicationId::from_bytes([publication_byte; 16]).unwrap(),
    )
    .unwrap();
    let verifier = rig.verifier.clone();
    let outcome = coord
        .publish_generation(
            &caller,
            attempt,
            &verifier,
            Arc::new(rig.fixture.authority_store(0)),
        )
        .await
        .expect("publish generation");
    assert_eq!(outcome, ReconcileOutcome::CommittedCurrent);
    read_qpub(rig).2
}

struct FreshReader {
    reader: ExternalGenerationReader<S3ObjectStore>,
    workspace: tempfile::TempDir,
}

async fn open_fresh_reader(rig: &ParentRig, pointer: &PublicationPointer) -> FreshReader {
    let committed = pointer.committed().expect("committed descriptor");
    let workspace = temp_dir("fresh-reader");
    let config = RemoteConfig::new(
        canonical_data_prefix(shard_id(0)).unwrap(),
        workspace.path(),
    )
    .with_transfer(
        RemoteTransferConfig::default()
            .with_max_total_http_requests(4)
            .with_max_concurrent_ranges(2),
    );
    let reader = ExternalGenerationReader::open_exact(
        Arc::new(rig.fixture.reader_store(0)),
        config,
        text_schema(),
        AnalyzerRegistry::builtin(),
        IndexLimits::default(),
        RemoteGeneration::new(committed.generation().get(), committed.manifest()).unwrap(),
    )
    .await
    .expect("fresh Core reader");
    FreshReader { reader, workspace }
}

fn search_keys(snapshot: &quervant_core::index::ReaderSnapshot, term: &str) -> Vec<String> {
    let registry = AnalyzerRegistry::builtin();
    let mut keys: Vec<String> =
        LexicalSearcher::new(snapshot, &text_schema(), &registry, SearchLimits::default())
            .search(
                &Query::Term {
                    field: "body".to_owned(),
                    value: FieldValue::Text(term.to_owned()),
                },
                TopK::new(16).unwrap(),
                &Budgets::new(),
                &NeverCancel,
            )
            .unwrap()
            .hits
            .into_iter()
            .map(|hit| hit.key.as_str().to_owned())
            .collect();
    keys.sort();
    keys
}

fn directory_entry_count(path: &Path) -> usize {
    match std::fs::read_dir(path) {
        Ok(entries) => entries.count(),
        Err(_) => 0,
    }
}

fn enrollment_records(records: &BTreeMap<Vec<u8>, RawRecord>) -> BTreeMap<Vec<u8>, RawRecord> {
    records
        .iter()
        .filter(|(key, _)| {
            key.starts_with(b"/quervant/v1/enrollment/") && !key.ends_with(b"/count")
        })
        .map(|(key, record)| (key.clone(), record.clone()))
        .collect()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires owned three-member etcd and pinned RustFS; run tests/distributed/run-publication.sh"]
async fn host_real_r01_node_reader_empty_commit_and_probe() {
    let (mut rig, mut coord, _) = prepare_rig("hostr01", false).await;
    let workspace = rig.fresh_workspace("r01-node");
    let config_dir = rig.fresh_dir("r01-config");
    let verification = rig.fresh_dir("r01-verify");
    let node_port = free_port();
    let authority_port = free_port();
    let node_config = write_node_config(
        &rig,
        &config_dir,
        "node",
        Incarnation::new(1).unwrap(),
        &workspace,
        node_port,
        authority_port,
    );
    let coord_config = write_coordinator_config(
        &rig,
        &config_dir,
        "coord",
        &workspace,
        node_port,
        authority_port,
        &verification,
        serde_json::json!([
            {"kind": "bootstrap_enrollment"},
            {"kind": "enrol_node", "node_id": 1, "incarnation": 1},
            {"kind": "allocate_grant", "index_id": 1, "shard": 0},
            {"kind": "install_owner", "index_id": 1, "shard": 0}
        ]),
    );

    // Before any host activation no reader observation exists.
    let view = ControlReader::new(rig.cluster().endpoints(&rig.cluster().pki.observer))
        .view()
        .await
        .unwrap();
    let early = view
        .managed()
        .iter()
        .flat_map(|managed| managed.shards())
        .flat_map(|shard| shard.readers())
        .all(|reader| reader.observed() == ObservedReader::NotObserved);
    assert!(early);

    let node_bin = host_binary("quervant-search-node", "QUERVANT_HOST_NODE_BIN");
    let coord_bin = host_binary("quervant-coordinator", "QUERVANT_HOST_COORDINATOR_BIN");
    let node_child = HostChild::spawn(&node_bin, &node_config);
    wait_node_live(&rig, Incarnation::new(1).unwrap()).await;
    enrol_live_node(&rig, &mut coord, Incarnation::new(1).unwrap()).await;
    let (writer_assignment, reader_assignment) =
        wait_assignments(&rig, &mut coord, Incarnation::new(1).unwrap()).await;
    wait_reader_report(
        &rig,
        Incarnation::new(1).unwrap(),
        |o| o == ObservedReader::ReportedEmpty,
        "reader empty report",
    )
    .await;

    coord.resign().await.expect("resign parent coordinator");
    let coord_child = HostChild::spawn(&coord_bin, &coord_config);
    wait_leader(&rig, CoordinatorId::new(1).unwrap()).await;
    wait_pointer_owner(&rig).await;

    let pki = rig.cluster().pki.clone();
    let transport = lifecycle_transport(
        &rig,
        &pki.coord_a,
        Incarnation::new(1).unwrap(),
        pki.nodes[0].fingerprint,
        node_port,
    );
    let cancel = tokio_util::sync::CancellationToken::new();
    let reader_probe = transport
        .reader_slot_probe()
        .probe(&SlotProbeRequest::new(rig.cluster().native(), reader_assignment, None).unwrap())
        .await;
    assert!(matches!(
        reader_probe,
        crate::control::placement::SlotProbeResult::Empty(_)
    ));
    let writer_request = crate::control::lifecycle::LifecycleRequest::new(
        rig.cluster().native(),
        writer_assignment,
        None,
    )
    .unwrap();
    let writer_deadline = tokio::time::Instant::now() + Duration::from_secs(15);
    loop {
        let writer_probe = transport
            .observe_writer(&writer_request, Duration::from_secs(5), &cancel)
            .await
            .expect("writer probe");
        if matches!(
            writer_probe,
            crate::control::lifecycle::LifecycleResult::WriterEmpty(_)
        ) {
            break;
        }
        assert!(
            tokio::time::Instant::now() < writer_deadline,
            "unexpected writer observation: {writer_probe:?}"
        );
        tokio::time::sleep(Duration::from_millis(200)).await;
    }

    // Stop the Coordinator host gracefully, publish a real first commit through
    // the parent Coordinator, then restart the Coordinator host.
    let status = coord_child.stop_graceful().await;
    assert!(
        status.success(),
        "coordinator host graceful shutdown failed"
    );
    acquire(&mut coord).await;
    let grant = coord
        .allocate_writer_grant(shard_id(0), &rig.fixture.authority_store(0))
        .await
        .expect("grant replay");
    let pointer_one = publish_document(
        &rig,
        &mut coord,
        grant,
        Incarnation::new(1).unwrap(),
        "doc-alpha",
        "alpha",
        0xa1,
    )
    .await;
    let (qpub_one, etag_one, _) = read_qpub(&rig);
    assert!(qpub_one.len() <= 512 && etag_one.is_some());
    coord.resign().await.expect("resign after publish");

    let coord_child = HostChild::spawn(&coord_bin, &coord_config);
    wait_leader(&rig, CoordinatorId::new(1).unwrap()).await;
    let ready = wait_reader_report(
        &rig,
        Incarnation::new(1).unwrap(),
        |o| matches!(o, ObservedReader::ReportedReady { generation: 1, .. }),
        "reader committed report",
    )
    .await;
    match ready {
        ObservedReader::ReportedReady {
            generation,
            manifest_digest,
        } => {
            assert_eq!(generation, 1);
            assert_eq!(
                manifest_digest,
                *pointer_one
                    .committed()
                    .unwrap()
                    .manifest()
                    .digest
                    .as_bytes()
            );
        }
        _ => unreachable!(),
    }
    let reader_ready = transport
        .reader_slot_probe()
        .probe(&SlotProbeRequest::new(rig.cluster().native(), reader_assignment, None).unwrap())
        .await;
    match reader_ready {
        crate::control::placement::SlotProbeResult::Ready(binding) => {
            assert_eq!(
                binding.target,
                crate::control::placement::SlotTarget::Committed(pointer_one.committed().unwrap())
            );
        }
        other => panic!("expected committed reader probe, got {other:?}"),
    }
    let fresh = open_fresh_reader(&rig, &pointer_one).await;
    assert_eq!(
        search_keys(fresh.reader.snapshot().as_ref(), "alpha"),
        vec!["doc-alpha"]
    );
    drop(fresh.reader);
    fresh.workspace.close().unwrap();
    let (qpub_after, etag_after, _) = read_qpub(&rig);
    assert_eq!(qpub_after, qpub_one);
    assert_eq!(etag_after, etag_one);

    let status = coord_child.stop_graceful().await;
    assert!(status.success());
    let status = node_child.stop_graceful().await;
    assert!(status.success());
    rig.finish().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires owned three-member etcd and pinned RustFS; run tests/distributed/run-publication.sh"]
async fn host_real_r02_root_contention_proof_loss_and_successor() {
    let (mut rig, mut coord, _) = prepare_rig("hostr02", true).await;
    let workspace = rig.fresh_workspace("r02-node");
    let config_dir = rig.fresh_dir("r02-config");
    let node_port = free_port();
    let authority_port = free_port();
    let node_config = write_node_config(
        &rig,
        &config_dir,
        "node-inc1",
        Incarnation::new(1).unwrap(),
        &workspace,
        node_port,
        authority_port,
    );
    let node_bin = host_binary("quervant-search-node", "QUERVANT_HOST_NODE_BIN");
    let mut first = HostChild::spawn(&node_bin, &node_config);
    wait_node_live(&rig, Incarnation::new(1).unwrap()).await;
    enrol_live_node(&rig, &mut coord, Incarnation::new(1).unwrap()).await;
    let _ = wait_assignments(&rig, &mut coord, Incarnation::new(1).unwrap()).await;

    let epoch_key = format!("/quervant/v1/control/nodes/{:016x}/epoch", node().get()).into_bytes();
    let live_key = format!("/quervant/v1/control/nodes/{:016x}/live", node().get()).into_bytes();
    let before = rig.raw(b"/quervant/v1/").await;
    let enrollment_before = enrollment_records(&before);
    let epoch_before = before.get(&epoch_key).cloned().expect("epoch record");

    // Second process on the same root fails at lock acquisition before any
    // registration transaction or etcd side effect.
    let mut contender = HostChild::spawn(&node_bin, &node_config);
    let status = contender
        .wait_timeout(Duration::from_secs(10))
        .await
        .expect("contender exit");
    assert!(!status.success());
    let stderr = contender.read_stderr().await;
    assert!(stderr.contains("HOST_ROOT_LOCK_BUSY"), "{stderr}");
    let after_contend = rig.raw(b"/quervant/v1/").await;
    assert_eq!(after_contend.get(&epoch_key), Some(&epoch_before));
    assert_eq!(enrollment_records(&after_contend), enrollment_before);
    assert_eq!(
        after_contend.get(&live_key).expect("live record").value,
        before.get(&live_key).expect("live record").value
    );

    // Remove the live proof; the host must terminate and repeated ticks must
    // never create a new epoch or resurrect a live record.
    rig.cluster_mut()
        .root()
        .try_delete(&live_key)
        .await
        .expect("delete live proof");
    let status = first
        .wait_timeout(Duration::from_secs(15))
        .await
        .expect("host did not terminate after proof loss");
    assert!(!status.success());
    let _ = first.read_stderr().await;
    tokio::time::sleep(Duration::from_secs(2)).await;
    let after_loss = rig.raw(b"/quervant/v1/").await;
    assert_eq!(after_loss.get(&epoch_key), Some(&epoch_before));
    assert!(!after_loss.contains_key(&live_key));
    assert_eq!(enrollment_records(&after_loss), enrollment_before);

    // Fresh successor requires a new principal, certificate and incarnation.
    for _ in 0..2 {
        rig.cluster()
            .grant_exact_enrollment_read(
                node(),
                &node_principal(2),
                rig.cluster().pki.nodes[1].fingerprint,
            )
            .await;
    }
    let workspace2 = rig.fresh_workspace("r02-node2");
    let node2_port = free_port();
    let config2 = write_node_config(
        &rig,
        &config_dir,
        "node-inc2",
        Incarnation::new(2).unwrap(),
        &workspace2,
        node2_port,
        authority_port,
    );
    let second = HostChild::spawn(&node_bin, &config2);
    wait_node_live(&rig, Incarnation::new(2).unwrap()).await;
    coord.resign().await.expect("resign for successor enroll");
    let mut enrollment = Coordinator::with_enrollment(
        rig.cluster().endpoints(&rig.cluster().pki.coord_a),
        CoordinatorId::new(8).unwrap(),
        rig.roster.clone(),
    )
    .unwrap();
    acquire(&mut enrollment).await;
    assert_eq!(
        enrollment
            .enrol_node(node(), Incarnation::new(2).unwrap())
            .await
            .expect("enrol successor"),
        ChangeOutcome::Changed
    );
    enrollment
        .resign()
        .await
        .expect("resign successor enrollment");
    let after_successor = rig.raw(b"/quervant/v1/").await;
    assert_ne!(after_successor.get(&epoch_key), Some(&epoch_before));
    assert!(after_successor.contains_key(&live_key));
    let enrollment_after = enrollment_records(&after_successor);
    for (key, record) in &enrollment_before {
        assert_eq!(enrollment_after.get(key), Some(record));
    }
    assert!(enrollment_after.len() > enrollment_before.len());
    let status = second.stop_graceful().await;
    assert!(status.success());
    rig.finish().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires owned three-member etcd and pinned RustFS; run tests/distributed/run-publication.sh"]
async fn host_real_r03_revocation_closes_admission_and_releases_owned_cleanup() {
    let (mut rig, mut coord, _) = prepare_rig("hostr03", false).await;
    let workspace = rig.fresh_workspace("r03-node");
    let config_dir = rig.fresh_dir("r03-config");
    let node_port = free_port();
    let authority_port = free_port();
    let node_config = write_node_config(
        &rig,
        &config_dir,
        "node",
        Incarnation::new(1).unwrap(),
        &workspace,
        node_port,
        authority_port,
    );
    let node_bin = host_binary("quervant-search-node", "QUERVANT_HOST_NODE_BIN");
    let mut node_host = HostChild::spawn(&node_bin, &node_config);
    wait_node_live(&rig, Incarnation::new(1).unwrap()).await;
    enrol_live_node(&rig, &mut coord, Incarnation::new(1).unwrap()).await;
    let _ = wait_assignments(&rig, &mut coord, Incarnation::new(1).unwrap()).await;
    wait_reader_report(
        &rig,
        Incarnation::new(1).unwrap(),
        |o| o == ObservedReader::ReportedEmpty,
        "reader empty before revocation",
    )
    .await;
    let (qpub_before, etag_before, _) = read_qpub(&rig);
    let objects_before = rig.fixture.list_keys();

    coord.resign().await.expect("resign parent coordinator");
    let mut enrollment = Coordinator::with_enrollment(
        rig.cluster().endpoints(&rig.cluster().pki.coord_a),
        CoordinatorId::new(9).unwrap(),
        rig.roster.clone(),
    )
    .unwrap();
    acquire(&mut enrollment).await;
    assert_eq!(
        enrollment
            .revoke_node(node(), Incarnation::new(1).unwrap())
            .await
            .expect("revoke node"),
        ChangeOutcome::Changed
    );
    enrollment.resign().await.expect("resign revocation");

    let status = node_host
        .wait_timeout(Duration::from_secs(15))
        .await
        .expect("node host did not terminate on revocation");
    assert!(!status.success());
    let stderr = node_host.read_stderr().await;
    assert!(stderr.contains("HOST_CONTROL_FATAL"), "{stderr}");

    // Owned temporary workspaces were cleaned; remote data and QPUB unchanged.
    assert_eq!(directory_entry_count(&workspace.join("reader")), 0);
    assert_eq!(directory_entry_count(&workspace.join("writer")), 0);
    let (qpub_after, etag_after, _) = read_qpub(&rig);
    assert_eq!(qpub_after, qpub_before);
    assert_eq!(etag_after, etag_before);
    assert_eq!(rig.fixture.list_keys(), objects_before);
    let records = rig.raw(b"/quervant/v1/enrollment/").await;
    assert!(
        records
            .keys()
            .any(|key| key.windows(7).any(|w| w == b"revoked"))
    );
    rig.finish().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires owned three-member etcd and pinned RustFS; run tests/distributed/run-publication.sh"]
async fn host_real_r04_coordinator_restart_requires_fresh_probes() {
    let (mut rig, mut coord, _) = prepare_rig("hostr04", false).await;
    let workspace = rig.fresh_workspace("r04-node");
    let config_dir = rig.fresh_dir("r04-config");
    let verification = rig.fresh_dir("r04-verify");
    let node_port = free_port();
    let authority_port = free_port();
    let node_config = write_node_config(
        &rig,
        &config_dir,
        "node",
        Incarnation::new(1).unwrap(),
        &workspace,
        node_port,
        authority_port,
    );
    let coord_config = write_coordinator_config(
        &rig,
        &config_dir,
        "coord",
        &workspace,
        node_port,
        authority_port,
        &verification,
        serde_json::json!([
            {"kind": "bootstrap_enrollment"},
            {"kind": "enrol_node", "node_id": 1, "incarnation": 1}
        ]),
    );
    let node_bin = host_binary("quervant-search-node", "QUERVANT_HOST_NODE_BIN");
    let coord_bin = host_binary("quervant-coordinator", "QUERVANT_HOST_COORDINATOR_BIN");
    let node_host = HostChild::spawn(&node_bin, &node_config);
    wait_node_live(&rig, Incarnation::new(1).unwrap()).await;
    enrol_live_node(&rig, &mut coord, Incarnation::new(1).unwrap()).await;
    let _ = wait_assignments(&rig, &mut coord, Incarnation::new(1).unwrap()).await;
    wait_reader_report(
        &rig,
        Incarnation::new(1).unwrap(),
        |o| o == ObservedReader::ReportedEmpty,
        "reader empty r04",
    )
    .await;
    coord.resign().await.expect("resign parent");
    let coord_child = HostChild::spawn(&coord_bin, &coord_config);
    wait_leader(&rig, CoordinatorId::new(1).unwrap()).await;
    let status = coord_child.stop_graceful().await;
    assert!(status.success());

    // Interrupt the node without a graceful leave so its live lease remains
    // briefly observable while its lifecycle listener is gone. A restarted
    // Coordinator must not reuse prior observations to electively mutate
    // placement without fresh probes.
    let status = node_host.kill_abrupt().await;
    assert!(!status.success());
    let before = ControlReader::new(rig.cluster().endpoints(&rig.cluster().pki.observer))
        .view()
        .await
        .unwrap();
    assert!(
        before
            .nodes()
            .iter()
            .any(|entry| entry.live_incarnation() == Some(Incarnation::new(1).unwrap()))
    );
    let before_revision = before.state_revision();
    let coord_child = HostChild::spawn(&coord_bin, &coord_config);
    wait_leader(&rig, CoordinatorId::new(1).unwrap()).await;
    tokio::time::sleep(Duration::from_secs(2)).await;
    let after = ControlReader::new(rig.cluster().endpoints(&rig.cluster().pki.observer))
        .view()
        .await
        .unwrap();
    assert_eq!(after.state_revision(), before_revision);
    let placement_signature = |view: &crate::control::ControlView| {
        view.managed()
            .iter()
            .flat_map(|managed| managed.shards())
            .map(|shard| {
                (
                    shard.shard(),
                    shard.writer(),
                    shard
                        .readers()
                        .iter()
                        .map(|reader| (*reader.assignment(), reader.desired_mode()))
                        .collect::<Vec<_>>(),
                )
            })
            .collect::<Vec<_>>()
    };
    assert_eq!(placement_signature(&after), placement_signature(&before));
    // Fresh leader session exists and is renewing.
    assert!(after.leader().is_some());
    let status = coord_child.stop_graceful().await;
    assert!(status.success());
    rig.finish().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires owned three-member etcd and pinned RustFS; run tests/distributed/run-publication.sh"]
async fn host_real_r05_stable_cycles_and_coordinator_disconnection() {
    let (mut rig, mut coord, _) = prepare_rig("hostr05", false).await;
    let workspace = rig.fresh_workspace("r05-node");
    let config_dir = rig.fresh_dir("r05-config");
    let verification = rig.fresh_dir("r05-verify");
    let node_port = free_port();
    let authority_port = free_port();
    let node_config = write_node_config(
        &rig,
        &config_dir,
        "node",
        Incarnation::new(1).unwrap(),
        &workspace,
        node_port,
        authority_port,
    );
    let coord_config = write_coordinator_config(
        &rig,
        &config_dir,
        "coord",
        &workspace,
        node_port,
        authority_port,
        &verification,
        serde_json::json!([
            {"kind": "bootstrap_enrollment"},
            {"kind": "enrol_node", "node_id": 1, "incarnation": 1},
            {"kind": "allocate_grant", "index_id": 1, "shard": 0},
            {"kind": "install_owner", "index_id": 1, "shard": 0}
        ]),
    );
    let node_bin = host_binary("quervant-search-node", "QUERVANT_HOST_NODE_BIN");
    let coord_bin = host_binary("quervant-coordinator", "QUERVANT_HOST_COORDINATOR_BIN");
    let mut node_host = HostChild::spawn(&node_bin, &node_config);
    wait_node_live(&rig, Incarnation::new(1).unwrap()).await;
    enrol_live_node(&rig, &mut coord, Incarnation::new(1).unwrap()).await;
    let _ = wait_assignments(&rig, &mut coord, Incarnation::new(1).unwrap()).await;
    wait_reader_report(
        &rig,
        Incarnation::new(1).unwrap(),
        |o| o == ObservedReader::ReportedEmpty,
        "reader empty r05",
    )
    .await;
    coord.resign().await.expect("resign parent");
    let coord_child = HostChild::spawn(&coord_bin, &coord_config);
    wait_leader(&rig, CoordinatorId::new(1).unwrap()).await;
    wait_pointer_owner(&rig).await;
    let install_deadline = tokio::time::Instant::now() + Duration::from_secs(15);
    while (
        directory_entry_count(&workspace.join("reader")),
        directory_entry_count(&workspace.join("writer")),
    ) != (0, 1)
    {
        assert!(
            tokio::time::Instant::now() < install_deadline,
            "initial host handles did not install"
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }

    let live_key = format!("/quervant/v1/control/nodes/{:016x}/live", node().get()).into_bytes();
    let epoch_key = format!("/quervant/v1/control/nodes/{:016x}/epoch", node().get()).into_bytes();
    let records = rig.raw(b"/quervant/v1/").await;
    let live_before = records.get(&live_key).cloned().expect("live record");
    let epoch_before = records.get(&epoch_key).cloned().expect("epoch record");
    let (qpub_before, etag_before, _) = read_qpub(&rig);
    let workspace_entries_before = (
        directory_entry_count(&workspace.join("reader")),
        directory_entry_count(&workspace.join("writer")),
    );

    // Stable completed cycles: a >100-cycle observation (250 ms cadence)
    // must preserve live report, QPUB, workspace and the independent node
    // lease without process death or physical churn.
    tokio::time::sleep(Duration::from_secs(26)).await;
    assert!(
        node_host.child.try_wait().unwrap().is_none(),
        "node host must remain live across >100 completed stable cycles"
    );
    let records_stable = rig.raw(b"/quervant/v1/").await;
    let live_stable = records_stable.get(&live_key).cloned().expect("live stable");
    assert_eq!(
        live_stable.value, live_before.value,
        "no live report rewrite"
    );
    assert_eq!(
        records_stable.get(&epoch_key).map(|r| &r.value),
        Some(&epoch_before.value)
    );
    assert_eq!(
        (
            directory_entry_count(&workspace.join("reader")),
            directory_entry_count(&workspace.join("writer")),
        ),
        workspace_entries_before
    );
    let (qpub_stable, etag_stable, _) = read_qpub(&rig);
    assert_eq!(qpub_stable, qpub_before);
    assert_eq!(etag_stable, etag_before);

    // Disconnect the Coordinator host for longer than one renewal interval;
    // node membership continues under its original identity and no new
    // registration/epoch/report sequence appears. A restarted Coordinator
    // re-elects and serves the same cluster.
    let status = coord_child.stop_graceful().await;
    assert!(status.success());
    tokio::time::sleep(Duration::from_secs(2)).await;
    let after_drop = rig.raw(b"/quervant/v1/").await;
    assert_eq!(
        after_drop.get(&epoch_key).map(|r| &r.value),
        Some(&epoch_before.value)
    );
    assert_eq!(
        after_drop.get(&live_key).expect("live after drop").value,
        live_before.value
    );
    let coord_child = HostChild::spawn(&coord_bin, &coord_config);
    wait_leader(&rig, CoordinatorId::new(1).unwrap()).await;
    let status = coord_child.stop_graceful().await;
    assert!(status.success());
    let status = node_host.stop_graceful().await;
    assert!(status.success());
    rig.finish().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires owned three-member etcd and pinned RustFS; run tests/distributed/run-publication.sh"]
async fn host_real_r06_slow_bootstrap_interrupted_residue_and_clean_quarantine() {
    let (mut rig, mut coord, _) = prepare_rig("hostr06", false).await;
    let workspace = rig.fresh_workspace("r06-node");
    let config_dir = rig.fresh_dir("r06-config");
    let node_port = free_port();
    let authority_port = free_port();
    // Seed residue representing an interrupted prior process: it is inside the
    // owned reader workspace and must never be guessed, adopted or deleted.
    let residue_dir = workspace.join("reader").join("reader-op-dead-1-0");
    std::fs::create_dir_all(&residue_dir).unwrap();
    let residue_file = residue_dir.join("leftover");
    write_private(&residue_file, b"interrupted-owned-residue");
    let node_config = write_node_config(
        &rig,
        &config_dir,
        "node",
        Incarnation::new(1).unwrap(),
        &workspace,
        node_port,
        authority_port,
    );
    let node_bin = host_binary("quervant-search-node", "QUERVANT_HOST_NODE_BIN");
    let node_host = HostChild::spawn(&node_bin, &node_config);
    wait_node_live(&rig, Incarnation::new(1).unwrap()).await;
    let epoch_key = format!("/quervant/v1/control/nodes/{:016x}/epoch", node().get()).into_bytes();
    let live_key = format!("/quervant/v1/control/nodes/{:016x}/live", node().get()).into_bytes();
    let records_before = rig.raw(b"/quervant/v1/").await;
    let epoch_before = records_before.get(&epoch_key).cloned().expect("epoch");
    let live_before = records_before.get(&live_key).cloned().expect("live");
    let (qpub_before, etag_before, _) = read_qpub(&rig);
    let objects_before = rig.fixture.list_keys();

    // Slow bootstrap: the node maintains its original independent membership
    // lease while awaiting enrolment; no successor epoch, report rewrite,
    // provider object or owned workspace mutation occurs.
    tokio::time::sleep(Duration::from_secs(3)).await;
    let records_slow = rig.raw(b"/quervant/v1/").await;
    assert_eq!(
        records_slow.get(&epoch_key).map(|record| &record.value),
        Some(&epoch_before.value),
        "slow bootstrap never creates a successor epoch"
    );
    let live_slow = records_slow
        .get(&live_key)
        .expect("live during slow bootstrap");
    assert_eq!(live_slow.value, live_before.value);
    assert_eq!(live_slow.lease, live_before.lease);
    assert_eq!(
        std::fs::read(&residue_file).unwrap(),
        b"interrupted-owned-residue"
    );
    let (qpub_slow, etag_slow, _) = read_qpub(&rig);
    assert_eq!(qpub_slow, qpub_before);
    assert_eq!(etag_slow, etag_before);
    assert_eq!(rig.fixture.list_keys(), objects_before);

    // Enrolment and placement proceed, but the dirty reader workspace remains
    // quarantined and no positive reader report is fabricated.
    enrol_live_node(&rig, &mut coord, Incarnation::new(1).unwrap()).await;
    let _ = wait_assignments(&rig, &mut coord, Incarnation::new(1).unwrap()).await;
    tokio::time::sleep(Duration::from_secs(2)).await;
    let view = ControlReader::new(rig.cluster().endpoints(&rig.cluster().pki.observer))
        .view()
        .await
        .unwrap();
    let observed = view
        .managed()
        .iter()
        .flat_map(|managed| managed.shards())
        .flat_map(|shard| shard.readers())
        .find(|reader| reader.assignment().node_id() == node())
        .map(|reader| reader.observed())
        .unwrap_or(ObservedReader::NotObserved);
    assert!(
        !matches!(
            observed,
            ObservedReader::ReportedEmpty | ObservedReader::ReportedReady { .. }
        ),
        "dirty workspace must not report positive readiness: {observed:?}"
    );
    assert_eq!(
        std::fs::read(&residue_file).unwrap(),
        b"interrupted-owned-residue"
    );

    // Shutdown with dirty/unsettled owned workspace is non-success and does
    // not remove foreign/owned residue or fabricate a release/leave.
    let (status, stderr) = node_host.stop_graceful_with_stderr().await;
    assert!(
        !status.success(),
        "dirty workspace shutdown must fail closed, never claim release"
    );
    assert!(
        stderr.contains("HOST_TASK_FAILED") || stderr.contains("HOST_CONTROL_FATAL"),
        "{stderr}"
    );
    assert_eq!(
        std::fs::read(&residue_file).unwrap(),
        b"interrupted-owned-residue"
    );
    let (qpub_after, etag_after, _) = read_qpub(&rig);
    assert_eq!(qpub_after, qpub_before);
    assert_eq!(etag_after, etag_before);
    assert_eq!(rig.fixture.list_keys(), objects_before);
    let records_after = rig.raw(b"/quervant/v1/").await;
    assert_eq!(
        records_after.get(&epoch_key).map(|record| &record.value),
        Some(&epoch_before.value)
    );
    rig.finish().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires owned three-member etcd and pinned RustFS; run tests/distributed/run-publication.sh"]
async fn host_real_r07_wrong_scoped_credentials_fail_activation_and_matching_control_succeeds() {
    let (mut rig, mut coord, _) = prepare_rig("hostr07", true).await;
    let config_dir = rig.fresh_dir("r07-config");
    let workspace_bad = rig.fresh_workspace("r07-node-bad");
    let node_bad_port = free_port();
    let authority_port = free_port();
    let valid_bad_config = write_node_config(
        &rig,
        &config_dir,
        "node-bad",
        Incarnation::new(1).unwrap(),
        &workspace_bad,
        node_bad_port,
        authority_port,
    );
    let mut bad_value: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&valid_bad_config).unwrap()).unwrap();
    bad_value["writer_credentials"]["secret_key"] = serde_json::json!("wrong-scoped-secret");
    let bad_config = write_private(
        &config_dir.join("node-bad-creds.json"),
        serde_json::to_vec(&bad_value).unwrap().as_slice(),
    );
    let node_bin = host_binary("quervant-search-node", "QUERVANT_HOST_NODE_BIN");
    let bad_host = HostChild::spawn(&node_bin, &bad_config);
    wait_node_live(&rig, Incarnation::new(1).unwrap()).await;
    enrol_live_node(&rig, &mut coord, Incarnation::new(1).unwrap()).await;
    let _ = wait_assignments(&rig, &mut coord, Incarnation::new(1).unwrap()).await;
    let grant_one = coord
        .allocate_writer_grant(shard_id(0), &rig.fixture.authority_store(0))
        .await
        .expect("grant inc1");
    coord
        .install_owner(
            shard_id(0),
            grant_one.grant_id(),
            &rig.fixture.authority_store(0),
        )
        .await
        .expect("install owner inc1");
    let objects_before_bad = rig.fixture.list_keys();
    let (qpub_before_bad, etag_before_bad, _) = read_qpub(&rig);
    // Give the wrong-credential child multiple reconcile cycles: its provider
    // authorization failure must not install a writer handle or mutate QPUB.
    tokio::time::sleep(Duration::from_secs(3)).await;
    assert_eq!(
        directory_entry_count(&workspace_bad.join("writer")),
        0,
        "wrong scoped writer credentials must fail activation"
    );
    let (qpub_during_bad, etag_during_bad, _) = read_qpub(&rig);
    assert_eq!(qpub_during_bad, qpub_before_bad);
    assert_eq!(etag_during_bad, etag_before_bad);
    assert_eq!(rig.fixture.list_keys(), objects_before_bad);
    let status = bad_host.stop_graceful().await;
    assert!(
        status.success(),
        "wrong-credential child should stop cleanly"
    );

    // Matching scoped credentials activate a fresh enrolled incarnation.
    let workspace_good = rig.fresh_workspace("r07-node-good");
    let node_good_port = free_port();
    let good_config = write_node_config(
        &rig,
        &config_dir,
        "node-good",
        Incarnation::new(2).unwrap(),
        &workspace_good,
        node_good_port,
        authority_port,
    );
    let good_host = HostChild::spawn(&node_bin, &good_config);
    wait_node_live(&rig, Incarnation::new(2).unwrap()).await;
    enrol_live_node(&rig, &mut coord, Incarnation::new(2).unwrap()).await;
    let _ = wait_assignments(&rig, &mut coord, Incarnation::new(2).unwrap()).await;
    // The successor incarnation presents the next fixture node leaf as its
    // exact enrolled identity; grant that etcd role the same exact control
    // reads held by the primary node role for this shard.
    let cert_role = NodeId::new(2).unwrap();
    rig.cluster()
        .grant_exact_recovery_read(cert_role, &recovery_key(shard_id(0)))
        .await;
    rig.cluster()
        .grant_exact_writer_control_read(
            cert_role,
            &grant_key(shard_id(0)),
            &recovery_key(shard_id(0)),
        )
        .await;
    let grant_two = coord
        .allocate_writer_grant(shard_id(0), &rig.fixture.authority_store(0))
        .await
        .expect("grant inc2");
    coord
        .install_owner(
            shard_id(0),
            grant_two.grant_id(),
            &rig.fixture.authority_store(0),
        )
        .await
        .expect("install owner inc2");
    let deadline = tokio::time::Instant::now() + Duration::from_secs(15);
    while directory_entry_count(&workspace_good.join("writer")) == 0 {
        assert!(
            tokio::time::Instant::now() < deadline,
            "matching scoped credentials did not activate writer"
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let pointer = read_qpub(&rig).2;
    assert_eq!(
        pointer.owner().map(|owner| owner.incarnation()),
        Some(Incarnation::new(2).unwrap())
    );
    let status = good_host.stop_graceful().await;
    assert!(
        status.success(),
        "matching scoped control should shut down cleanly"
    );
    rig.finish().await;
}
