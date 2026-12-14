//! D05-F real-boundary writer acceptance: owned three-member etcd + RustFS.
//!
//! These cases are `#[ignore]`d and selected only by the combined publication
//! runner. The D05-F writer uses the enrolled node's guarded etcd session, its
//! exact scoped grant/recovery control reads and the scoped Writer ObjectStore.
//! Root credentials are used only for fixture provisioning, deliberate negative
//! control changes and independent byte/ETag/etcd/listing observations.

#![allow(dead_code)]
#![allow(clippy::duplicate_mod)]
#![allow(clippy::too_many_lines)]

#[path = "../control/fixture.rs"]
mod cluster_fixture;
#[path = "../../../quervant-objectstore/tests/support/credentials.rs"]
mod credentials;
#[path = "../control/pki.rs"]
mod pki;
#[path = "../../../quervant-objectstore/tests/support/rustfs_fixture.rs"]
mod rustfs_fixture;
#[path = "../support/publication.rs"]
mod support_publication;

use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use quervant_core::analysis::{AnalyzerRegistry, NeverCancel};
use quervant_core::contract::budget::Budgets;
use quervant_core::contract::document::{
    Cardinality, Document, DocumentKey, FieldValues, IdempotencyKey, MutationRequest,
};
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

use quervant_distributed::catalog::{
    EtcdCatalog, IndexId, IndexName, LogicalShardId, OperationId, ProvisioningOperationId,
    RoutingTopology,
};
use quervant_distributed::control::{
    Advertisement, Assignment, BeginOutcome, ChangeOutcome, ConfirmOutcome, ControlError,
    ControlReader, ControlView, Coordinator, CoordinatorId, CoordinatorTick, FailureDomain,
    FinishOutcome, Incarnation, NodeAgent, NodeCapacity, NodeId, NodeProfile, NodeTick,
    PlacementPolicy, RecoveryAuthorization, RecoveryOutcome, RoleMask,
};
use quervant_distributed::enrollment::{EnrollmentEntry, EnrollmentRoster};
use quervant_distributed::publication::{
    GrantId, InstalledOwner, NodeEnrollment, OwnerEpoch, PointerRevision, PointerState,
    PublicationCaller, PublicationId, PublicationPointer, PublicationVerifier, PublishAttempt,
    ReconcileOutcome, RecoveryGeneration, RecoveryOperationId, Transition, WriterGrant,
    canonical_data_prefix,
};
use quervant_distributed::service::{Principal, ServiceRole};
use quervant_objectstore::{
    ByteRange, ContentDescriptor, ObjectKey, ObjectMetadata, ObjectStore, ObjectStoreCapabilities,
    ObjectStoreError, PutOutcome, PutPrecondition, S3ObjectStore, TransferLimits,
};

use crate::catalog::codec::{PHASE_FENCING, PHASE_NORMAL, RecoveryControl};
use crate::catalog::store::{grant_key, recovery_key};
use cluster_fixture::{ClusterFixture, RawRecord};
use support_publication::PublicationFixture;

use super::writer::{
    GuardedWriterAuthority, WriterAuthority, WriterConfig, WriterError, WriterLifecycle,
    WriterObservation,
};
use super::{LocalOwner, LocalProofSource};

const CID_BYTES: [u8; 16] = [0x21; 16];

fn cid() -> quervant_distributed::catalog::ClusterId {
    quervant_distributed::catalog::ClusterId::from_bytes(CID_BYTES).unwrap()
}

fn node() -> NodeId {
    NodeId::new(1).unwrap()
}

fn incarnation() -> Incarnation {
    Incarnation::new(1).unwrap()
}

fn index_id() -> IndexId {
    IndexId::new(1).unwrap()
}

fn index_name() -> IndexName {
    IndexName::new("alpha").unwrap()
}

fn op(byte: u8) -> OperationId {
    OperationId::from_bytes([byte; 16]).unwrap()
}

fn provisioning(byte: u8) -> ProvisioningOperationId {
    ProvisioningOperationId::new(op(byte))
}

fn revision(value: u64) -> PointerRevision {
    PointerRevision::new(value).unwrap()
}

fn recovery(value: u64) -> RecoveryGeneration {
    RecoveryGeneration::new(value).unwrap()
}

fn epoch(value: u64) -> OwnerEpoch {
    OwnerEpoch::new(value).unwrap()
}

fn publication(value: u8) -> PublicationId {
    PublicationId::from_bytes([value; 16]).unwrap()
}

fn logical_shard(shard: u32) -> LogicalShardId {
    RoutingTopology::new(2)
        .unwrap()
        .shard(cid(), index_id(), shard)
        .unwrap()
}

fn principal_name() -> String {
    format!("d03-node-{:016x}", node().get())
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

fn temp_workspace(label: &str) -> PathBuf {
    tempfile::Builder::new()
        .prefix(&format!("quervant-d05f-real-{label}-"))
        .tempdir()
        .expect("unique real writer workspace")
        .keep()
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

fn query(snapshot: &quervant_core::index::ReaderSnapshot, term: &str) -> Vec<String> {
    let schema = text_schema();
    let registry = AnalyzerRegistry::builtin();
    let mut keys: Vec<String> =
        LexicalSearcher::new(snapshot, &schema, &registry, SearchLimits::default())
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

async fn acquire(coord: &mut Coordinator) {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(60);
    loop {
        assert!(
            tokio::time::Instant::now() < deadline,
            "coordinator election"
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
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

fn workspace_entries(root: &std::path::Path) -> usize {
    std::fs::read_dir(root)
        .map(|entries| entries.flatten().count())
        .unwrap_or(0)
}

/// Forwarding scoped writer store with deterministic provider GET pause and
/// exact physical operation counters.
struct Pause {
    arrived: tokio::sync::oneshot::Sender<()>,
    release: tokio::sync::oneshot::Receiver<()>,
}

struct WriterStore {
    inner: S3ObjectStore,
    gets: Mutex<Vec<String>>,
    successful_provider_gets: AtomicU64,
    puts: AtomicU64,
    deletes: AtomicU64,
    pause: Mutex<Option<Pause>>,
}

impl WriterStore {
    fn new(inner: S3ObjectStore) -> Self {
        Self {
            inner,
            gets: Mutex::new(Vec::new()),
            successful_provider_gets: AtomicU64::new(0),
            puts: AtomicU64::new(0),
            deletes: AtomicU64::new(0),
            pause: Mutex::new(None),
        }
    }

    fn reset(&self) {
        self.gets.lock().unwrap().clear();
        self.successful_provider_gets.store(0, Ordering::SeqCst);
        self.puts.store(0, Ordering::SeqCst);
        self.deletes.store(0, Ordering::SeqCst);
    }

    fn successful_provider_gets(&self) -> u64 {
        self.successful_provider_gets.load(Ordering::SeqCst)
    }

    fn get_keys(&self) -> Vec<String> {
        self.gets.lock().unwrap().clone()
    }

    fn data_gets(&self) -> u64 {
        self.get_keys()
            .iter()
            .filter(|key| key.contains("/data/"))
            .count() as u64
    }

    fn qpub_gets(&self) -> u64 {
        self.get_keys()
            .iter()
            .filter(|key| key.contains("/authority/CURRENT"))
            .count() as u64
    }

    fn puts(&self) -> u64 {
        self.puts.load(Ordering::SeqCst)
    }

    fn deletes(&self) -> u64 {
        self.deletes.load(Ordering::SeqCst)
    }

    fn arm_pause(
        &self,
    ) -> (
        tokio::sync::oneshot::Receiver<()>,
        tokio::sync::oneshot::Sender<()>,
    ) {
        let (arrived, arrived_rx) = tokio::sync::oneshot::channel();
        let (release, release_rx) = tokio::sync::oneshot::channel();
        *self.pause.lock().unwrap() = Some(Pause {
            arrived,
            release: release_rx,
        });
        (arrived_rx, release)
    }
}

impl ObjectStore for WriterStore {
    fn capabilities(&self) -> ObjectStoreCapabilities {
        self.inner.capabilities()
    }

    async fn put(
        &self,
        key: &ObjectKey,
        expected: &ContentDescriptor,
        body: &[u8],
        precondition: PutPrecondition,
        limits: &TransferLimits,
    ) -> Result<PutOutcome, ObjectStoreError> {
        self.puts.fetch_add(1, Ordering::SeqCst);
        self.inner
            .put(key, expected, body, precondition, limits)
            .await
    }

    async fn get(
        &self,
        key: &ObjectKey,
        range: Option<ByteRange>,
        limits: &TransferLimits,
    ) -> Result<Vec<u8>, ObjectStoreError> {
        self.gets.lock().unwrap().push(key.as_str().to_owned());
        // Pause only after a successful provider response and before its bytes
        // are forwarded to Core, so the race witness proves provider work.
        let bytes = self.inner.get(key, range, limits).await?;
        self.successful_provider_gets.fetch_add(1, Ordering::SeqCst);
        let pause = if key.as_str().contains("/data/") {
            self.pause.lock().unwrap().take()
        } else {
            None
        };
        if let Some(pause) = pause {
            let _ = pause.arrived.send(());
            let _ = pause.release.await;
        }
        Ok(bytes)
    }

    async fn head(&self, key: &ObjectKey) -> Result<ObjectMetadata, ObjectStoreError> {
        self.inner.head(key).await
    }

    async fn delete(&self, key: &ObjectKey) -> Result<(), ObjectStoreError> {
        self.deletes.fetch_add(1, Ordering::SeqCst);
        self.inner.delete(key).await
    }
}

struct RealWriterRig {
    cluster: ClusterFixture,
    fixture: PublicationFixture,
    coord: Coordinator,
    data_store: Arc<S3ObjectStore>,
    store: Arc<WriterStore>,
    lifecycle: Arc<WriterLifecycle<WriterStore>>,
    authority: Arc<GuardedWriterAuthority>,
    workspace: PathBuf,
    verifier: PublicationVerifier,
    verifier_workspace: PathBuf,
    schema: Schema,
    enrollment: EnrollmentEntry,
    roster: EnrollmentRoster,
    assignment: Assignment,
    shard: LogicalShardId,
    grant: Option<WriterGrant>,
}

impl RealWriterRig {
    async fn start(label: &str) -> Self {
        Self::start_inner(label, true).await
    }

    async fn start_uninstalled(label: &str) -> Self {
        Self::start_inner(label, false).await
    }

    async fn start_inner(label: &str, install: bool) -> Self {
        let schema = text_schema();
        let cluster = ClusterFixture::start().await;
        let expected_entry = {
            let _ = EtcdCatalog::bootstrap_new(cluster.config(&cluster.pki.catalog_bootstrap))
                .await
                .expect("D02 bootstrap");
            let mut catalog = EtcdCatalog::open(cluster.config(&cluster.pki.catalog_writer))
                .await
                .expect("D02 open");
            catalog
                .create(op(1), index_name(), &schema, 2)
                .await
                .expect("create alpha")
                .entry_version()
        };
        quervant_distributed::control::bootstrap_control(cluster.endpoints(&cluster.pki.bootstrap))
            .await
            .expect("control bootstrap");
        let fixture = PublicationFixture::provision(label, cid(), index_id(), 2).await;
        let data_store = Arc::new(fixture.writer_store(0));
        let enrollment = EnrollmentEntry::new(
            principal_name(),
            cluster.pki.nodes[0].fingerprint,
            node(),
            incarnation(),
            ServiceRole::SearchNode,
        )
        .unwrap();
        let roster =
            EnrollmentRoster::new(cid(), cluster.native(), vec![enrollment.clone()]).unwrap();
        let node_profile = profile();
        let shard = logical_shard(0);

        let mut enrollment_coord = Coordinator::with_enrollment(
            cluster.endpoints(&cluster.pki.coord_a),
            CoordinatorId::new(1).unwrap(),
            roster.clone(),
        )
        .unwrap();
        acquire(&mut enrollment_coord).await;
        enrollment_coord
            .configure_node(node_profile)
            .await
            .expect("configure node");
        enrollment_coord
            .manage_index(index_id(), PlacementPolicy::new(1, 2, 3, 3, 4).unwrap())
            .await
            .expect("manage index");
        let mut agent = NodeAgent::new_guarded(
            cluster.endpoints(&cluster.pki.nodes[0]),
            node(),
            Advertisement::new(RoleMask::BOTH, 1, 0).unwrap(),
            incarnation(),
        );
        assert!(matches!(
            agent.tick().await.expect("guarded registration"),
            NodeTick::Registered { .. }
        ));
        enrollment_coord
            .bootstrap_enrollment()
            .await
            .expect("enrollment bootstrap");
        enrollment_coord
            .enrol_node(node(), incarnation())
            .await
            .expect("node enrolment");
        let _ = enrollment_coord.resign().await;

        let mut coord = Coordinator::new(
            cluster.endpoints(&cluster.pki.coord_b),
            CoordinatorId::new(2).unwrap(),
        );
        acquire(&mut coord).await;
        let assignment = wait_writer_assignment(&mut coord, &cluster, &mut agent, shard).await;

        let operation = provisioning(0x91);
        assert_eq!(
            coord
                .begin_provisioning(index_id(), expected_entry, operation)
                .await
                .expect("begin provisioning"),
            BeginOutcome::Admitted
        );
        for ordinal in 0..2u32 {
            let store = fixture.authority_store(ordinal as usize);
            assert_eq!(
                coord
                    .initialize_provisioning_shard(index_id(), operation, ordinal, &store)
                    .await
                    .expect("initialize shard"),
                ConfirmOutcome::Confirmed
            );
        }
        let finish_store = fixture.authority_store(0);
        assert_eq!(
            coord
                .finish_provisioning(index_id(), operation, op(0x92), &finish_store)
                .await
                .expect("finish provisioning"),
            FinishOutcome::Provisioned
        );
        let _ = coord.resign().await;

        let mut writer_coord = Coordinator::with_enrollment(
            cluster.endpoints(&cluster.pki.coord_b),
            CoordinatorId::new(3).unwrap(),
            roster.clone(),
        )
        .unwrap();
        acquire(&mut writer_coord).await;
        cluster
            .grant_exact_writer_control_read(node(), &grant_key(shard), &recovery_key(shard))
            .await;
        let mut grant = None;
        if install {
            let allocated = writer_coord
                .allocate_writer_grant(shard, &fixture.authority_store(0))
                .await
                .expect("allocate grant");
            writer_coord
                .install_owner(shard, allocated.grant_id(), &fixture.authority_store(0))
                .await
                .expect("install owner");
            grant = Some(allocated);
        }

        let workspace = temp_workspace(label);
        std::fs::create_dir_all(&workspace).unwrap();
        let verifier_workspace = temp_workspace(&format!("{label}-verify"));
        std::fs::create_dir_all(&verifier_workspace).unwrap();
        let verifier = PublicationVerifier::new(&verifier_workspace);
        let store = Arc::new(WriterStore::new(fixture.writer_store(0)));
        let authority = Arc::new(GuardedWriterAuthority::new(agent, enrollment.clone()));
        authority.refresh().await;
        let share =
            quervant_distributed::capacity::NodeShare::new(2, 2, 2, 32, 4096, 8192, 8, 128, 64)
                .unwrap();
        let capacity = quervant_distributed::capacity::CapacityRoster::new(
            cid(),
            cluster.native(),
            vec![
                quervant_distributed::capacity::CapacityEntry::new(
                    node_profile,
                    share,
                    1,
                    "/var/lib/quervant/node-1",
                )
                .unwrap(),
            ],
        )
        .unwrap();
        let owner = Arc::new(
            LocalOwner::new(
                capacity,
                node(),
                authority.clone() as Arc<dyn LocalProofSource>,
            )
            .unwrap(),
        );
        let lifecycle = Arc::new(WriterLifecycle::new(
            owner,
            authority.clone() as Arc<dyn WriterAuthority>,
            Arc::clone(&store),
            WriterConfig::new(&workspace),
        ));
        Self {
            cluster,
            fixture,
            coord: writer_coord,
            data_store,
            store,
            lifecycle,
            authority,
            workspace,
            verifier,
            verifier_workspace,
            schema,
            enrollment,
            roster,
            assignment,
            shard,
            grant,
        }
    }

    fn assignment(&self) -> Assignment {
        self.assignment
    }

    fn shard(&self) -> LogicalShardId {
        self.shard
    }

    fn pointer_path(&self) -> String {
        self.fixture.layouts[0].full("authority/CURRENT")
    }

    fn pointer(&self) -> PublicationPointer {
        let bytes = self.fixture.root_get(&self.pointer_path()).body;
        PublicationPointer::decode(&bytes, self.shard).expect("canonical pointer")
    }

    fn put_pointer(&self, pointer: &PublicationPointer) {
        let response = self
            .fixture
            .root_put(&self.pointer_path(), &pointer.encode().unwrap());
        assert_eq!(response.status, 200, "pointer replacement");
    }

    async fn renew(&mut self) {
        self.authority.refresh().await;
        match self.coord.tick().await {
            Ok(_) => {}
            Err(
                ControlError::Conflict
                | ControlError::Unavailable
                | ControlError::Deadline
                | ControlError::AmbiguousWrite
                | ControlError::NotLeader,
            ) => acquire(&mut self.coord).await,
            Err(error) => panic!("coordinator keepalive: {error:?}"),
        }
    }

    async fn allocate(&mut self) -> Result<WriterGrant, ControlError> {
        self.renew().await;
        let grant = self
            .coord
            .allocate_writer_grant(self.shard, &self.fixture.authority_store(0))
            .await?;
        self.grant = Some(grant);
        Ok(grant)
    }

    async fn install(&mut self, grant_id: GrantId) -> Result<(), ControlError> {
        self.renew().await;
        self.coord
            .install_owner(self.shard, grant_id, &self.fixture.authority_store(0))
            .await
            .map(|_| ())
    }

    async fn reconcile(&self, assignment: Assignment) -> Result<WriterObservation, WriterError> {
        self.lifecycle.reconcile(assignment).await
    }

    fn caller(&self) -> PublicationCaller {
        let principal = Principal::new(principal_name(), ServiceRole::SearchNode);
        let enrollment = NodeEnrollment::new(principal_name(), node(), incarnation()).unwrap();
        PublicationCaller::node(&principal, &enrollment).unwrap()
    }

    async fn prepare(
        &self,
        base: RemoteBaseGeneration,
        key: &str,
        body: &str,
        mutation: Option<&str>,
    ) -> PreparedGeneration {
        let workspace = temp_workspace(&format!("writer-{key}"));
        std::fs::create_dir_all(&workspace).unwrap();
        let config = RemoteConfig::new(canonical_data_prefix(self.shard).unwrap(), &workspace);
        let mut writer = ExternalPublicationWriter::open_from_base(
            Arc::clone(&self.data_store),
            config,
            self.schema.clone(),
            AnalyzerRegistry::builtin(),
            IndexLimits::default(),
            base,
        )
        .await
        .expect("open publication writer");
        writer.insert(document(key, body)).expect("insert");
        if let Some(token) = mutation {
            let request = MutationRequest::insert(document("r", "replay"))
                .with_idempotency_key(IdempotencyKey::new(token).unwrap());
            let response = writer.apply(request).expect("apply mutation");
            assert!(!response.replayed);
        }
        let prepared = match writer.prepare_commit().await.expect("prepare commit") {
            PreparationOutcome::Prepared(prepared) => prepared,
            PreparationOutcome::NoChange => panic!("preparation must advance"),
        };
        writer.close().expect("close writer");
        let _ = std::fs::remove_dir_all(&workspace);
        prepared
    }

    async fn publish(&mut self, prepared: &PreparedGeneration, publication_byte: u8) -> u64 {
        self.renew().await;
        let pointer = self.pointer();
        let base = match pointer.committed() {
            Some(committed) => RemoteBaseGeneration::Committed(
                RemoteGeneration::new(committed.generation().get(), committed.manifest()).unwrap(),
            ),
            None => RemoteBaseGeneration::Empty,
        };
        let grant = self.grant.expect("installed grant");
        let attempt = PublishAttempt::new(
            self.shard,
            recovery(1),
            grant.grant_id(),
            pointer.revision(),
            base,
            prepared.candidate().clone(),
            publication(publication_byte),
        )
        .expect("publish attempt");
        let verifier = self.verifier.clone();
        let outcome = self
            .coord
            .publish_generation(
                &self.caller(),
                attempt,
                &verifier,
                Arc::new(self.fixture.authority_store(0)),
            )
            .await
            .expect("publish generation");
        assert_eq!(outcome, ReconcileOutcome::CommittedCurrent);
        self.renew().await;
        self.pointer().revision().get()
    }

    /// Execute the real privileged D04 recovery to the next generation, then
    /// allocate and install the exact successor grant/owner.
    async fn recover_generation_and_install(&mut self, source: u64) -> WriterGrant {
        self.renew().await;
        let operation = RecoveryOperationId::from_source(recovery(source)).expect("operation");
        let principal = Principal::new(
            "publication-authority".to_owned(),
            ServiceRole::PublicationAuthority,
        );
        let authorization = RecoveryAuthorization::issue(&principal).expect("recovery authority");
        let verifier = self.verifier.clone();
        let objects = Arc::new(self.fixture.authority_store(0));
        assert_eq!(
            self.coord
                .recover_generation(&authorization, self.shard, operation, &verifier, objects)
                .await
                .expect("real D04 recovery"),
            RecoveryOutcome::Reopened
        );
        self.renew().await;
        let grant = self
            .coord
            .allocate_writer_grant(self.shard, &self.fixture.authority_store(0))
            .await
            .expect("allocate successor grant");
        self.coord
            .install_owner(
                self.shard,
                grant.grant_id(),
                &self.fixture.authority_store(0),
            )
            .await
            .expect("install successor owner");
        self.grant = Some(grant);
        grant
    }

    async fn etcd_record(&self, key: &[u8]) -> RawRecord {
        let mut raw = self.cluster.raw_client(&self.cluster.pki.root).await;
        raw.try_exact(key)
            .await
            .expect("root exact read")
            .expect("record exists")
    }

    async fn root_put_etcd(&self, key: &[u8], value: &[u8]) {
        let mut raw = self.cluster.raw_client(&self.cluster.pki.root).await;
        raw.try_put(key, value).await.expect("root put");
    }

    async fn wait_records_gone(&self) {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
        while tokio::time::Instant::now() < deadline {
            let snapshot = self.lifecycle.owner().snapshot();
            if snapshot.records == 0 {
                return;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        panic!("writer resources did not actually release");
    }

    async fn finish(self) {
        let _ = std::fs::remove_dir_all(&self.workspace);
        let _ = std::fs::remove_dir_all(&self.verifier_workspace);
        self.cluster.finish().await;
    }
}

async fn wait_writer_assignment(
    coord: &mut Coordinator,
    cluster: &ClusterFixture,
    agent: &mut NodeAgent,
    shard: LogicalShardId,
) -> Assignment {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(90);
    loop {
        agent.tick().await.expect("node renewal");
        let _ = coord.tick().await;
        let mut reader = ControlReader::new(cluster.endpoints(&cluster.pki.observer));
        if let Ok(view) = reader.view().await
            && let Some(writer) = writer_assignment(&view, shard)
        {
            return writer;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "writer assignment was not observed"
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

fn writer_assignment(view: &ControlView, shard: LogicalShardId) -> Option<Assignment> {
    view.managed()
        .iter()
        .find(|index| index.index_id() == shard.index())?
        .shards()
        .iter()
        .find(|entry| entry.shard() == shard)?
        .writer()
}

fn assert_no_remote_mutation(rig: &RealWriterRig, keys_before: &[String], pointer_bytes: &[u8]) {
    assert_eq!(rig.store.puts(), 0, "no candidate or data PUT");
    assert_eq!(rig.store.deletes(), 0, "no remote delete");
    assert_eq!(
        rig.fixture.list_keys(),
        keys_before,
        "object listing is byte-identical (no upload or deletion)"
    );
    assert_eq!(
        rig.fixture.root_get(&rig.pointer_path()).body,
        pointer_bytes,
        "authority pointer bytes are unchanged"
    );
}

// ---------------------------------------------------------------------------
// R1 — enrolled Empty allocation/install, cold open and healthy reconcile.
// ---------------------------------------------------------------------------

#[tokio::test]
#[ignore = "requires owned three-member etcd and pinned RustFS; run tests/distributed/run-publication.sh"]
async fn writer_real_r01_empty_install_cold_open_and_healthy_reconcile() {
    let rig = RealWriterRig::start("d05f-r01").await;
    let assignment = rig.assignment();
    let pointer_path = rig.pointer_path();
    let pointer = rig.fixture.root_get(&pointer_path);
    assert_eq!(pointer.status, 200, "installed QPUB exists");
    let pointer_bytes = pointer.body.clone();
    let pointer_etag = rig.fixture.root_etag(&pointer_path).expect("QPUB ETag");
    let grant_before = rig.etcd_record(&grant_key(rig.shard())).await;
    let gate_before = rig.etcd_record(&recovery_key(rig.shard())).await;
    let keys_before = rig.fixture.list_keys();
    assert_eq!(
        rig.pointer().owner(),
        Some(
            InstalledOwner::new(
                node(),
                incarnation(),
                epoch(1),
                GrantId::from_parts(recovery(1), epoch(1)),
                recovery(1),
            )
            .unwrap()
        )
    );

    rig.store.reset();
    assert_eq!(
        rig.reconcile(assignment).await.expect("cold Empty open"),
        WriterObservation::Empty
    );
    assert_eq!(rig.lifecycle.core_opens(), 1);
    assert_eq!(rig.store.puts(), 0);
    assert_eq!(rig.store.deletes(), 0);
    assert_eq!(workspace_entries(&rig.workspace), 1);

    // Remember the cold open's two QPUB reads, then prove each healthy
    // reconcile performs exactly one bounded QPUB GET and no Core work.
    let qpub_after_open = rig.lifecycle.qpub_reads();
    let opens = rig.lifecycle.core_opens();
    let records = rig.lifecycle.owner().snapshot().records;
    rig.store.reset();
    for _ in 0..5 {
        assert_eq!(
            rig.reconcile(assignment).await.expect("healthy reconcile"),
            WriterObservation::Empty
        );
    }
    assert_eq!(rig.lifecycle.core_opens(), opens, "no Core reopen");
    assert_eq!(rig.lifecycle.qpub_reads(), qpub_after_open + 5);
    assert_eq!(rig.store.qpub_gets(), 5, "one QPUB GET per reconcile");
    assert_eq!(rig.store.data_gets(), 0, "no data transfer");
    assert_eq!(rig.store.puts(), 0);
    assert_eq!(rig.lifecycle.owner().snapshot().records, records);
    assert_eq!(workspace_entries(&rig.workspace), 1);

    let guard = rig
        .lifecycle
        .begin_new_work(assignment)
        .await
        .expect("new-work gate");
    assert!(guard.is_empty());
    guard
        .with_writer(|writer| {
            assert_eq!(writer.confirmed_base(), &RemoteBaseGeneration::Empty);
        })
        .expect("Core writer access");
    drop(guard);

    assert_eq!(
        rig.fixture.root_get(&pointer_path).body,
        pointer_bytes,
        "installed pointer bytes unchanged"
    );
    assert_eq!(
        rig.fixture.root_etag(&pointer_path),
        Some(pointer_etag),
        "installed pointer ETag unchanged"
    );
    assert_eq!(rig.etcd_record(&grant_key(rig.shard())).await, grant_before);
    assert_eq!(
        rig.etcd_record(&recovery_key(rig.shard())).await,
        gate_before
    );
    assert_no_remote_mutation(&rig, &keys_before, &pointer_bytes);

    rig.lifecycle.cancel(assignment).unwrap();
    rig.wait_records_gone().await;
    assert_eq!(workspace_entries(&rig.workspace), 0);
    assert_eq!(
        rig.lifecycle.status(assignment).observation,
        WriterObservation::Released
    );
    assert_no_remote_mutation(&rig, &keys_before, &pointer_bytes);
    rig.finish().await;
}

// ---------------------------------------------------------------------------
// R2 — committed cold open restores documents and mutation state.
// ---------------------------------------------------------------------------

#[tokio::test]
#[ignore = "requires owned three-member etcd and pinned RustFS; run tests/distributed/run-publication.sh"]
async fn writer_real_r02_committed_open_restores_documents_and_mutation_state() {
    let mut rig = RealWriterRig::start("d05f-r02").await;
    let assignment = rig.assignment();
    let prepared = rig
        .prepare(
            RemoteBaseGeneration::Empty,
            "a",
            "alpha",
            Some("idem-d05f-real-r02"),
        )
        .await;
    rig.publish(&prepared, 0xa1).await;
    let pointer = rig.pointer();
    assert_eq!(pointer.committed().unwrap().generation().get(), 1);
    assert_eq!(
        pointer.committed().unwrap().manifest(),
        prepared.candidate().manifest()
    );
    let pointer_path = rig.pointer_path();
    let pointer_bytes = rig.fixture.root_get(&pointer_path).body;
    let pointer_etag = rig.fixture.root_etag(&pointer_path);
    let grant_before = rig.etcd_record(&grant_key(rig.shard())).await;
    let gate_before = rig.etcd_record(&recovery_key(rig.shard())).await;
    let keys_before = rig.fixture.list_keys();

    rig.store.reset();
    assert_eq!(
        rig.reconcile(assignment)
            .await
            .expect("cold committed open"),
        WriterObservation::Ready
    );
    assert_eq!(rig.lifecycle.core_opens(), 1);
    assert!(rig.store.data_gets() > 0, "committed base hydrated");
    assert_eq!(rig.store.puts(), 0, "no D05-F publication");
    assert_eq!(rig.store.deletes(), 0);
    let guard = rig
        .lifecycle
        .begin_new_work(assignment)
        .await
        .expect("new-work gate");
    assert_eq!(
        guard.target().generation().map(|value| value.get()),
        Some(1)
    );
    let expected_remote = RemoteGeneration::new(
        prepared.candidate().generation(),
        prepared.candidate().manifest(),
    )
    .unwrap();
    guard
        .with_writer(|writer| {
            assert_eq!(
                writer.confirmed_base(),
                &RemoteBaseGeneration::Committed(expected_remote)
            );
            assert_eq!(
                query(&writer.reader().unwrap(), "alpha"),
                vec!["a".to_owned()]
            );
            let request = MutationRequest::insert(document("r", "replay"))
                .with_idempotency_key(IdempotencyKey::new("idem-d05f-real-r02").unwrap());
            let replay = writer.apply(request).expect("idempotent replay");
            assert!(replay.replayed, "restored mutation state recognized replay");
            assert_eq!(
                query(&writer.reader().unwrap(), "alpha"),
                vec!["a".to_owned()]
            );
        })
        .expect("writer state inspection");
    drop(guard);

    // Independent fresh reader over the read-only scoped credentials.
    let reader_workspace = temp_workspace("r02-reader");
    std::fs::create_dir_all(&reader_workspace).unwrap();
    let reader_store = Arc::new(rig.fixture.reader_store(0));
    let reader = ExternalGenerationReader::open_exact(
        reader_store,
        RemoteConfig::new(
            canonical_data_prefix(rig.shard()).unwrap(),
            &reader_workspace,
        )
        .with_transfer(
            RemoteTransferConfig::default()
                .with_max_total_http_requests(4)
                .with_max_concurrent_ranges(2),
        ),
        rig.schema.clone(),
        AnalyzerRegistry::builtin(),
        IndexLimits::default(),
        RemoteGeneration::new(
            prepared.candidate().generation(),
            prepared.candidate().manifest(),
        )
        .unwrap(),
    )
    .await
    .expect("independent fresh reader");
    assert_eq!(query(&reader.snapshot(), "alpha"), vec!["a".to_owned()]);
    drop(reader);
    let _ = std::fs::remove_dir_all(&reader_workspace);

    assert_eq!(rig.fixture.root_get(&pointer_path).body, pointer_bytes);
    assert_eq!(rig.fixture.root_etag(&pointer_path), pointer_etag);
    assert_eq!(rig.etcd_record(&grant_key(rig.shard())).await, grant_before);
    assert_eq!(
        rig.etcd_record(&recovery_key(rig.shard())).await,
        gate_before
    );
    assert_no_remote_mutation(&rig, &keys_before, &pointer_bytes);

    rig.lifecycle.cancel(assignment).unwrap();
    rig.wait_records_gone().await;
    assert_eq!(workspace_entries(&rig.workspace), 0);
    rig.finish().await;
}

// ---------------------------------------------------------------------------
// R3 — denied allocation/install and grant-only/installation-only refusals.
// ---------------------------------------------------------------------------

#[tokio::test]
#[ignore = "requires owned three-member etcd and pinned RustFS; run tests/distributed/run-publication.sh"]
async fn writer_real_r03_denied_allocation_install_and_single_evidence_refusals() {
    // Rig A: grant-only refusal, paired valid install, exact replay control,
    // then revoked allocation replay and revoked installation.
    let mut rig = RealWriterRig::start_uninstalled("d05f-r03a").await;
    let assignment = rig.assignment();
    let pointer_path = rig.pointer_path();
    let keys_before = rig.fixture.list_keys();
    let grant = rig.allocate().await.expect("valid allocation");
    let grant_record = rig.etcd_record(&grant_key(rig.shard())).await;
    let gate_record = rig.etcd_record(&recovery_key(rig.shard())).await;
    let pointer_bytes = rig.fixture.root_get(&pointer_path).body;
    let pointer_etag = rig.fixture.root_etag(&pointer_path);

    // Grant-only: latest grant exists but no owner is installed on QPUB.
    rig.store.reset();
    assert_eq!(
        rig.reconcile(assignment).await.unwrap_err(),
        WriterError::OwnerMismatch
    );
    assert_eq!(rig.lifecycle.core_opens(), 0);
    assert_eq!(workspace_entries(&rig.workspace), 0);
    assert_no_remote_mutation(&rig, &keys_before, &pointer_bytes);
    assert_eq!(rig.fixture.root_etag(&pointer_path), pointer_etag);
    assert_eq!(rig.etcd_record(&grant_key(rig.shard())).await, grant_record);
    assert_eq!(
        rig.etcd_record(&recovery_key(rig.shard())).await,
        gate_record
    );

    // Paired valid install control.
    rig.install(grant.grant_id()).await.expect("valid install");
    rig.store.reset();
    assert_eq!(
        rig.reconcile(assignment).await.expect("installed valid"),
        WriterObservation::Empty
    );
    assert_eq!(rig.lifecycle.core_opens(), 1);

    // Exact grant replay with unchanged bytes/version and no pointer CAS.
    let replay_pointer_bytes = rig.fixture.root_get(&pointer_path).body;
    let replay_pointer_etag = rig.fixture.root_etag(&pointer_path);
    let replay_grant_record = rig.etcd_record(&grant_key(rig.shard())).await;
    let replay_gate_record = rig.etcd_record(&recovery_key(rig.shard())).await;
    let replay_keys = rig.fixture.list_keys();
    let replayed = rig.allocate().await.expect("exact grant replay");
    assert_eq!(replayed, grant);
    assert_eq!(
        rig.etcd_record(&grant_key(rig.shard())).await,
        replay_grant_record,
        "grant bytes/version unchanged on replay"
    );
    assert_eq!(
        rig.fixture.root_get(&pointer_path).body,
        replay_pointer_bytes
    );
    assert_eq!(rig.fixture.root_etag(&pointer_path), replay_pointer_etag);
    assert_eq!(
        rig.etcd_record(&recovery_key(rig.shard())).await,
        replay_gate_record
    );
    assert_eq!(rig.fixture.list_keys(), replay_keys);

    // Revoke enrolment: denied allocation replay and denied installation each
    // refuse with no QPUB, grant, gate, object-listing or Core-open effect.
    rig.renew().await;
    assert_eq!(
        rig.coord
            .revoke_node(node(), incarnation())
            .await
            .expect("revoke"),
        ChangeOutcome::Changed
    );
    let denied_pointer_bytes = rig.fixture.root_get(&pointer_path).body;
    let denied_pointer_etag = rig.fixture.root_etag(&pointer_path);
    let denied_grant = rig.etcd_record(&grant_key(rig.shard())).await;
    let denied_gate = rig.etcd_record(&recovery_key(rig.shard())).await;
    let denied_keys = rig.fixture.list_keys();
    let denied_opens = rig.lifecycle.core_opens();
    rig.store.reset();
    assert_eq!(
        rig.coord
            .allocate_writer_grant(rig.shard(), &rig.fixture.authority_store(0))
            .await
            .unwrap_err(),
        ControlError::Revoked,
        "allocated grant cannot replay after revocation"
    );
    assert_eq!(
        rig.install(grant.grant_id()).await.unwrap_err(),
        ControlError::Revoked,
        "installation cannot confirm after revocation"
    );
    assert_eq!(rig.lifecycle.core_opens(), denied_opens);
    assert_eq!(rig.store.puts(), 0);
    assert_eq!(rig.store.deletes(), 0);
    assert_eq!(
        rig.fixture.root_get(&pointer_path).body,
        denied_pointer_bytes
    );
    assert_eq!(rig.fixture.root_etag(&pointer_path), denied_pointer_etag);
    assert_eq!(rig.etcd_record(&grant_key(rig.shard())).await, denied_grant);
    assert_eq!(
        rig.etcd_record(&recovery_key(rig.shard())).await,
        denied_gate
    );
    assert_eq!(rig.fixture.list_keys(), denied_keys);

    // Node reconciliation observes the canonical pinned denial as terminal
    // enrolment loss and retires the active exact writer before any explicit
    // fixture cleanup.
    let retirement_opens = rig.lifecycle.core_opens();
    rig.store.reset();
    assert_eq!(
        rig.reconcile(assignment).await.unwrap_err(),
        WriterError::EnrollmentUnavailable
    );
    assert_eq!(rig.lifecycle.core_opens(), retirement_opens);
    assert_eq!(rig.store.puts(), 0);
    assert_eq!(rig.store.deletes(), 0);
    rig.wait_records_gone().await;
    assert_eq!(rig.lifecycle.owner().snapshot().held.writer_slots(), 0);
    assert!(!rig.lifecycle.owner().snapshot().cleanup_pending);
    assert_eq!(workspace_entries(&rig.workspace), 0);
    assert_eq!(
        rig.lifecycle.status(assignment).observation,
        WriterObservation::Released
    );
    assert_eq!(
        rig.fixture.root_get(&pointer_path).body,
        denied_pointer_bytes
    );
    assert_eq!(rig.fixture.root_etag(&pointer_path), denied_pointer_etag);
    assert_eq!(rig.etcd_record(&grant_key(rig.shard())).await, denied_grant);
    assert_eq!(
        rig.etcd_record(&recovery_key(rig.shard())).await,
        denied_gate
    );
    assert_eq!(rig.fixture.list_keys(), denied_keys);
    rig.finish().await;

    // Rig B: installation-only refusal (QPUB owner present, no durable grant),
    // then paired valid allocation/unchanged installation and healthy open.
    let mut rig = RealWriterRig::start_uninstalled("d05f-r03b").await;
    let assignment = rig.assignment();
    let pointer_path = rig.pointer_path();
    let installed_owner = InstalledOwner::new(
        node(),
        incarnation(),
        epoch(1),
        GrantId::from_parts(recovery(1), epoch(1)),
        recovery(1),
    )
    .unwrap();
    let pointer = match PublicationPointer::initial(rig.shard())
        .install_owner(revision(1), rig.shard(), recovery(1), installed_owner)
        .unwrap()
    {
        Transition::Changed(pointer) => pointer,
        Transition::Unchanged => panic!("owner install must change initial pointer"),
    };
    rig.put_pointer(&pointer);
    let pointer_bytes = rig.fixture.root_get(&pointer_path).body;
    let pointer_etag = rig.fixture.root_etag(&pointer_path);
    let keys_before = rig.fixture.list_keys();
    let empty_grant = rig.etcd_record(&grant_key(rig.shard())).await;
    let gate_before = rig.etcd_record(&recovery_key(rig.shard())).await;
    rig.store.reset();
    assert!(matches!(
        rig.reconcile(assignment).await.unwrap_err(),
        WriterError::GrantUnavailable | WriterError::Proof(_)
    ));
    assert_eq!(rig.lifecycle.core_opens(), 0);
    assert_eq!(workspace_entries(&rig.workspace), 0);
    assert_no_remote_mutation(&rig, &keys_before, &pointer_bytes);
    assert_eq!(rig.fixture.root_etag(&pointer_path), pointer_etag);
    assert_eq!(rig.etcd_record(&grant_key(rig.shard())).await, empty_grant);
    assert_eq!(
        rig.etcd_record(&recovery_key(rig.shard())).await,
        gate_before
    );

    // A paired valid control supplies the exact canonical allocation record
    // matching the installed owner (fixture setup through root etcd, since the
    // authority cannot allocate an epoch behind an already installed owner).
    let read_view = ControlReader::new(rig.cluster.endpoints(&rig.cluster.pki.observer))
        .view()
        .await
        .expect("independent control view");
    let managed = read_view
        .managed()
        .iter()
        .find(|managed| managed.index_id() == index_id())
        .expect("managed index");
    let allocation = crate::catalog::codec::GrantAllocation::allocated(
        rig.shard(),
        1,
        1,
        crate::catalog::codec::GrantRecord {
            grant_id: *installed_owner.grant_id().as_bytes(),
            node: node().get(),
            incarnation: incarnation().get(),
            assignment_revision: assignment.assignment_revision().get(),
            schema_version: managed.schema_version().get(),
            schema_sha: *managed.schema_sha(),
            routing_shard_count: managed.routing().shard_count(),
            routing_hash_tag: managed.routing().hash_tag(),
            routing_version: managed.routing().routing_version(),
        },
    )
    .encode()
    .unwrap();
    rig.root_put_etcd(&grant_key(rig.shard()), &allocation)
        .await;
    rig.store.reset();
    assert_eq!(
        rig.reconcile(assignment)
            .await
            .expect("valid paired control"),
        WriterObservation::Empty
    );
    assert_eq!(rig.lifecycle.core_opens(), 1);
    rig.install(installed_owner.grant_id())
        .await
        .expect("unchanged install replay");
    assert_eq!(
        rig.fixture.root_get(&pointer_path).body,
        pointer_bytes,
        "unchanged install replay submits no second CAS"
    );
    rig.lifecycle.cancel(assignment).unwrap();
    rig.wait_records_gone().await;

    // Denied install after revocation, on this still-live leader session.
    rig.renew().await;
    assert_eq!(
        rig.coord
            .revoke_node(node(), incarnation())
            .await
            .expect("revoke"),
        ChangeOutcome::Changed
    );
    rig.store.reset();
    let denied_pointer = rig.fixture.root_get(&pointer_path).body;
    let denied_etag = rig.fixture.root_etag(&pointer_path);
    let denied_grant = rig.etcd_record(&grant_key(rig.shard())).await;
    let denied_gate = rig.etcd_record(&recovery_key(rig.shard())).await;
    let denied_keys = rig.fixture.list_keys();
    assert_eq!(
        rig.coord
            .install_owner(
                rig.shard(),
                installed_owner.grant_id(),
                &rig.fixture.authority_store(0)
            )
            .await
            .unwrap_err(),
        ControlError::Revoked,
        "installation cannot confirm after revocation"
    );
    assert_eq!(rig.store.puts(), 0);
    assert_eq!(rig.store.deletes(), 0);
    assert_eq!(rig.fixture.root_get(&pointer_path).body, denied_pointer);
    assert_eq!(rig.fixture.root_etag(&pointer_path), denied_etag);
    assert_eq!(rig.etcd_record(&grant_key(rig.shard())).await, denied_grant);
    assert_eq!(
        rig.etcd_record(&recovery_key(rig.shard())).await,
        denied_gate
    );
    assert_eq!(rig.fixture.list_keys(), denied_keys);
    rig.finish().await;
}

// ---------------------------------------------------------------------------
// R4 — parked real GET with changed recovery gate cleans without ready.
// ---------------------------------------------------------------------------

#[tokio::test]
#[ignore = "requires owned three-member etcd and pinned RustFS; run tests/distributed/run-publication.sh"]
async fn writer_real_r04_parked_get_gate_change_discards_and_cleans() {
    let mut rig = RealWriterRig::start("d05f-r04").await;
    let assignment = rig.assignment();
    let prepared = rig
        .prepare(RemoteBaseGeneration::Empty, "a", "alpha", None)
        .await;
    rig.publish(&prepared, 0xa1).await;
    let pointer_path = rig.pointer_path();
    let pointer_bytes = rig.fixture.root_get(&pointer_path).body;
    let pointer_etag = rig.fixture.root_etag(&pointer_path);
    let grant_before = rig.etcd_record(&grant_key(rig.shard())).await;
    let keys_before = rig.fixture.list_keys();
    rig.store.reset();
    let (arrived, release) = rig.store.arm_pause();
    let lifecycle = Arc::clone(&rig.lifecycle);
    let reconcile = lifecycle.reconcile(assignment);
    let store = Arc::clone(&rig.store);
    let shard = rig.shard();
    let mut raw = rig.cluster.raw_client(&rig.cluster.pki.root).await;
    let (result, ()) = tokio::join!(reconcile, async move {
        arrived
            .await
            .expect("completed real scoped data GET response parked");
        assert!(
            store.successful_provider_gets() >= 1,
            "provider GET completed before the race barrier"
        );
        assert!(store.data_gets() >= 1);
        // Change the recovery gate in real etcd while the completed response is
        // parked before Core receives it. A canonical FENCING barrier closes
        // ordinary admission.
        let operation = RecoveryOperationId::from_source(recovery(1)).unwrap();
        let fencing = RecoveryControl::operational(shard, PHASE_FENCING, *operation.as_bytes())
            .unwrap()
            .encode()
            .unwrap();
        raw.try_put(&recovery_key(shard), &fencing)
            .await
            .expect("root FENCING gate write");
        release.send(()).expect("release parked real GET");
    });
    assert_eq!(result.unwrap_err(), WriterError::Recovering);
    assert_eq!(rig.lifecycle.core_opens(), 1);
    assert!(rig.store.successful_provider_gets() >= 1);
    assert!(rig.store.data_gets() >= 1);
    assert_eq!(rig.store.puts(), 0);
    assert_eq!(rig.store.deletes(), 0);
    assert_ne!(
        rig.lifecycle.status(assignment).observation,
        WriterObservation::Ready
    );
    assert_ne!(
        rig.lifecycle.status(assignment).observation,
        WriterObservation::Empty
    );
    assert!(rig.lifecycle.begin_new_work(assignment).await.is_err());
    rig.wait_records_gone().await;
    assert_eq!(rig.lifecycle.owner().snapshot().held.writer_slots(), 0);
    assert!(!rig.lifecycle.owner().snapshot().cleanup_pending);
    assert_eq!(workspace_entries(&rig.workspace), 0);
    assert_no_remote_mutation(&rig, &keys_before, &pointer_bytes);
    assert_eq!(rig.fixture.root_etag(&pointer_path), pointer_etag);
    assert_eq!(rig.etcd_record(&grant_key(rig.shard())).await, grant_before);
    rig.finish().await;
}

// ---------------------------------------------------------------------------
// R5 — response-boundary cancellation retains charge until verified cleanup.
// ---------------------------------------------------------------------------

#[tokio::test]
#[ignore = "requires owned three-member etcd and pinned RustFS; run tests/distributed/run-publication.sh"]
async fn writer_real_r05_response_boundary_cancel_retains_charge_until_cleanup() {
    let mut rig = RealWriterRig::start("d05f-r05").await;
    let assignment = rig.assignment();
    let prepared = rig
        .prepare(RemoteBaseGeneration::Empty, "a", "alpha", None)
        .await;
    rig.publish(&prepared, 0xa1).await;
    let pointer_path = rig.pointer_path();
    let pointer_bytes = rig.fixture.root_get(&pointer_path).body;
    let pointer_etag = rig.fixture.root_etag(&pointer_path);
    let grant_before = rig.etcd_record(&grant_key(rig.shard())).await;
    let gate_before = rig.etcd_record(&recovery_key(rig.shard())).await;
    let keys_before = rig.fixture.list_keys();
    rig.store.reset();
    let (arrived, release) = rig.store.arm_pause();
    let worker_lifecycle = Arc::clone(&rig.lifecycle);
    let reconcile = async move { worker_lifecycle.reconcile(assignment).await };
    let lifecycle = Arc::clone(&rig.lifecycle);
    let store = Arc::clone(&rig.store);
    let owner = Arc::clone(rig.lifecycle.owner());
    let workspace = rig.workspace.clone();
    let (result, ()) = tokio::join!(reconcile, async move {
        arrived
            .await
            .expect("completed provider response parked before forwarding");
        assert!(store.successful_provider_gets() >= 1);
        assert!(store.data_gets() >= 1);
        let operations = owner.assignment_operations(assignment);
        assert_eq!(operations.len(), 1, "exact opening record retained");
        let operation = operations[0];
        let opening = owner.operation(operation).expect("opening B2 record");
        assert_eq!(opening.phase, super::Phase::Opening);
        assert!(opening.charged());
        assert_eq!(owner.snapshot().held.writer_slots(), 1);
        assert_eq!(workspace_entries(&workspace), 1);
        assert_ne!(
            lifecycle.status(assignment).observation,
            WriterObservation::Ready
        );
        assert_ne!(
            lifecycle.status(assignment).observation,
            WriterObservation::Empty
        );
        lifecycle.cancel(assignment).unwrap();
        let retiring = owner
            .operation(operation)
            .expect("retiring B2 record retains charge");
        assert_eq!(retiring.phase, super::Phase::Retiring);
        assert_eq!(owner.snapshot().held.writer_slots(), 1);
        assert_eq!(workspace_entries(&workspace), 1);
        release
            .send(())
            .expect("release completed provider response");
    });
    assert!(matches!(
        result,
        Err(WriterError::Cancelled | WriterError::Unavailable | WriterError::OpenFailed)
    ));
    assert_eq!(rig.lifecycle.core_opens(), 1);
    assert_eq!(rig.store.puts(), 0);
    assert_eq!(rig.store.deletes(), 0);
    assert_ne!(
        rig.lifecycle.status(assignment).observation,
        WriterObservation::Ready
    );
    assert_ne!(
        rig.lifecycle.status(assignment).observation,
        WriterObservation::Empty
    );
    assert!(rig.lifecycle.begin_new_work(assignment).await.is_err());
    rig.wait_records_gone().await;
    assert_eq!(rig.lifecycle.owner().snapshot().held.writer_slots(), 0);
    assert!(!rig.lifecycle.owner().snapshot().cleanup_pending);
    assert_eq!(workspace_entries(&rig.workspace), 0);
    assert_eq!(
        rig.lifecycle.status(assignment).observation,
        WriterObservation::Released
    );
    assert_no_remote_mutation(&rig, &keys_before, &pointer_bytes);
    assert_eq!(rig.fixture.root_etag(&pointer_path), pointer_etag);
    assert_eq!(rig.etcd_record(&grant_key(rig.shard())).await, grant_before);
    assert_eq!(
        rig.etcd_record(&recovery_key(rig.shard())).await,
        gate_before
    );
    rig.finish().await;
}

// ---------------------------------------------------------------------------
// R6 — post-open stale grant after real D04 recovery rejects and cleans.
// ---------------------------------------------------------------------------

#[tokio::test]
#[ignore = "requires owned three-member etcd and pinned RustFS; run tests/distributed/run-publication.sh"]
async fn writer_real_r06_post_open_stale_grant_recovery_rejects_and_cleans() {
    let mut rig = RealWriterRig::start("d05f-r06").await;
    let assignment = rig.assignment();
    let prepared = rig
        .prepare(
            RemoteBaseGeneration::Empty,
            "a",
            "alpha",
            Some("idem-d05f-real-r06"),
        )
        .await;
    rig.publish(&prepared, 0xa1).await;
    let pointer_path = rig.pointer_path();
    let old_committed = rig.pointer().committed();
    assert!(old_committed.is_some());
    rig.store.reset();
    let (arrived, release) = rig.lifecycle.arm_post_open_pause();
    let worker_lifecycle = Arc::clone(&rig.lifecycle);
    let reconcile = async move { worker_lifecycle.reconcile(assignment).await };
    let store = Arc::clone(&rig.store);
    let owner = Arc::clone(rig.lifecycle.owner());
    let workspace = rig.workspace.clone();
    let (result, recovery_state) = tokio::join!(reconcile, async {
        arrived.await.expect("post-open barrier after hydration");
        assert!(store.successful_provider_gets() >= 1);
        assert!(store.data_gets() >= 1);
        assert_eq!(owner.snapshot().held.writer_slots(), 1);
        assert_eq!(workspace_entries(&workspace), 1);
        let grant = rig.recover_generation_and_install(1).await;
        let operation = RecoveryOperationId::from_source(recovery(1)).unwrap();
        let pointer = rig.pointer();
        assert_eq!(pointer.state(), PointerState::Normal);
        assert_eq!(pointer.recovery_generation(), recovery(2));
        assert_eq!(pointer.recovery_operation(), Some(operation));
        assert_eq!(
            pointer.owner().map(|owner| owner.grant_id()),
            Some(grant.grant_id())
        );
        assert_eq!(pointer.committed(), old_committed);
        let pointer_bytes = rig.fixture.root_get(&pointer_path).body;
        let pointer_etag = rig.fixture.root_etag(&pointer_path);
        let grant_record = rig.etcd_record(&grant_key(rig.shard())).await;
        let gate_record = rig.etcd_record(&recovery_key(rig.shard())).await;
        let gate = RecoveryControl::decode(&gate_record.value).expect("canonical gate");
        assert_eq!(gate.phase, PHASE_NORMAL);
        assert_eq!(gate.effective_generation, 2);
        assert_eq!(gate.operation(), Some(*operation.as_bytes()));
        let keys = rig.fixture.list_keys();
        release.send(()).expect("release post-open barrier");
        (
            grant,
            pointer_bytes,
            pointer_etag,
            grant_record,
            gate_record,
            keys,
        )
    });
    assert_eq!(result.unwrap_err(), WriterError::StaleCompletion);
    let (new_grant, pointer_bytes, pointer_etag, grant_record, gate_record, keys) = recovery_state;
    assert_eq!(rig.lifecycle.core_opens(), 1);
    assert_eq!(rig.store.puts(), 0);
    assert_eq!(rig.store.deletes(), 0);
    assert_ne!(
        rig.lifecycle.status(assignment).observation,
        WriterObservation::Ready
    );
    assert_ne!(
        rig.lifecycle.status(assignment).observation,
        WriterObservation::Empty
    );
    assert!(rig.lifecycle.begin_new_work(assignment).await.is_err());
    rig.wait_records_gone().await;
    assert_eq!(rig.lifecycle.owner().snapshot().held.writer_slots(), 0);
    assert!(!rig.lifecycle.owner().snapshot().cleanup_pending);
    assert_eq!(workspace_entries(&rig.workspace), 0);
    assert_eq!(rig.fixture.root_get(&pointer_path).body, pointer_bytes);
    assert_eq!(rig.fixture.root_etag(&pointer_path), pointer_etag);
    assert_eq!(rig.etcd_record(&grant_key(rig.shard())).await, grant_record);
    assert_eq!(
        rig.etcd_record(&recovery_key(rig.shard())).await,
        gate_record
    );
    assert_eq!(rig.fixture.list_keys(), keys);
    assert_no_remote_mutation(&rig, &keys, &pointer_bytes);

    // A subsequent reconcile opens exactly one new operation on the preserved
    // committed base under the new authority, with no publication upload.
    let opens = rig.lifecycle.core_opens();
    assert_eq!(
        rig.reconcile(assignment).await.unwrap(),
        WriterObservation::Ready
    );
    assert_eq!(rig.lifecycle.core_opens(), opens + 1);
    let guard = rig.lifecycle.begin_new_work(assignment).await.unwrap();
    assert_eq!(guard.binding().grant(), new_grant);
    assert_eq!(guard.binding().owner().grant_id(), new_grant.grant_id());
    let expected_remote = RemoteGeneration::new(
        prepared.candidate().generation(),
        prepared.candidate().manifest(),
    )
    .unwrap();
    guard
        .with_writer(|writer| {
            assert_eq!(
                writer.confirmed_base(),
                &RemoteBaseGeneration::Committed(expected_remote)
            );
            assert_eq!(
                query(&writer.reader().unwrap(), "alpha"),
                vec!["a".to_owned()]
            );
            let request = MutationRequest::insert(document("r", "replay"))
                .with_idempotency_key(IdempotencyKey::new("idem-d05f-real-r06").unwrap());
            let replay = writer.apply(request).expect("idempotent replay");
            assert!(replay.replayed, "mutation state preserved after recovery");
        })
        .unwrap();
    drop(guard);
    assert_eq!(rig.store.puts(), 0);
    assert_eq!(rig.store.deletes(), 0);
    assert_no_remote_mutation(&rig, &keys, &pointer_bytes);
    rig.lifecycle.cancel(assignment).unwrap();
    rig.wait_records_gone().await;
    assert_eq!(workspace_entries(&rig.workspace), 0);
    rig.finish().await;
}

// ---------------------------------------------------------------------------
// R7 — valid recovery rollover preserves Empty and committed bases.
// ---------------------------------------------------------------------------

#[tokio::test]
#[ignore = "requires owned three-member etcd and pinned RustFS; run tests/distributed/run-publication.sh"]
async fn writer_real_r07_valid_recovery_rollover_preserves_empty_and_committed_base() {
    for committed in [false, true] {
        let label = if committed {
            "d05f-r07-committed"
        } else {
            "d05f-r07-empty"
        };
        let mut rig = RealWriterRig::start(label).await;
        let assignment = rig.assignment();
        let pointer_path = rig.pointer_path();
        let mutation_token = format!("idem-d05f-real-r07-{committed}");
        let prepared = if committed {
            let prepared = rig
                .prepare(
                    RemoteBaseGeneration::Empty,
                    "a",
                    "alpha",
                    Some(&mutation_token),
                )
                .await;
            rig.publish(&prepared, 0xa1).await;
            Some(prepared)
        } else {
            None
        };
        let old_pointer = rig.pointer();
        let old_committed = old_pointer.committed();
        assert_eq!(old_committed.is_some(), committed);
        let expected = if committed {
            WriterObservation::Ready
        } else {
            WriterObservation::Empty
        };
        rig.store.reset();
        assert_eq!(
            rig.reconcile(assignment)
                .await
                .expect("initial writer open"),
            expected
        );
        let opens = rig.lifecycle.core_opens();
        let old_operation = rig.lifecycle.owner().assignment_operations(assignment)[0];
        let old_guard = rig.lifecycle.begin_new_work(assignment).await.unwrap();
        let old_target = old_guard.target();
        drop(old_guard);

        let new_grant = rig.recover_generation_and_install(1).await;
        let operation = RecoveryOperationId::from_source(recovery(1)).unwrap();
        let new_pointer = rig.pointer();
        assert_eq!(new_pointer.state(), PointerState::Normal);
        assert_eq!(new_pointer.recovery_generation(), recovery(2));
        assert_eq!(new_pointer.recovery_operation(), Some(operation));
        assert_eq!(
            new_pointer.owner().map(|owner| owner.grant_id()),
            Some(new_grant.grant_id())
        );
        assert_eq!(new_pointer.committed(), old_committed);
        let new_pointer_bytes = rig.fixture.root_get(&pointer_path).body;
        let new_pointer_etag = rig.fixture.root_etag(&pointer_path);
        let new_grant_record = rig.etcd_record(&grant_key(rig.shard())).await;
        let new_gate_record = rig.etcd_record(&recovery_key(rig.shard())).await;
        let gate = RecoveryControl::decode(&new_gate_record.value).expect("canonical gate");
        assert_eq!(gate.phase, PHASE_NORMAL);
        assert_eq!(gate.effective_generation, 2);
        assert_eq!(gate.operation(), Some(*operation.as_bytes()));
        let new_keys = rig.fixture.list_keys();
        rig.store.reset();

        // Old admission refuses and retires the old operation without opening.
        assert_eq!(
            rig.lifecycle.begin_new_work(assignment).await.unwrap_err(),
            WriterError::NotReady
        );
        assert!(rig.lifecycle.owner().operation(old_operation).is_none());
        assert_eq!(rig.lifecycle.core_opens(), opens);
        assert_eq!(
            rig.lifecycle.status(assignment).observation,
            WriterObservation::Released
        );
        rig.wait_records_gone().await;
        assert_eq!(workspace_entries(&rig.workspace), 0);
        assert_eq!(rig.lifecycle.owner().snapshot().held.writer_slots(), 0);

        // A subsequent reconcile opens exactly one preserved-base successor.
        assert_eq!(
            rig.reconcile(assignment).await.expect("rollover successor"),
            expected
        );
        assert_eq!(rig.lifecycle.core_opens(), opens + 1);
        if committed {
            assert!(rig.store.data_gets() > 0, "committed base hydrated");
        } else {
            assert_eq!(rig.store.data_gets(), 0, "empty base has no data GET");
        }
        assert_eq!(rig.store.puts(), 0);
        assert_eq!(rig.store.deletes(), 0);
        let new_operation = rig.lifecycle.owner().assignment_operations(assignment)[0];
        assert_ne!(new_operation, old_operation);
        let guard = rig.lifecycle.begin_new_work(assignment).await.unwrap();
        assert_eq!(guard.operation(), new_operation);
        assert_eq!(guard.binding().grant(), new_grant);
        assert_eq!(guard.binding().owner().grant_id(), new_grant.grant_id());
        assert_eq!(
            guard.target(),
            old_target,
            "complete base descriptor preserved"
        );
        if let Some(prepared) = &prepared {
            let expected_remote = RemoteGeneration::new(
                prepared.candidate().generation(),
                prepared.candidate().manifest(),
            )
            .unwrap();
            guard
                .with_writer(|writer| {
                    assert_eq!(
                        writer.confirmed_base(),
                        &RemoteBaseGeneration::Committed(expected_remote)
                    );
                    assert_eq!(
                        query(&writer.reader().unwrap(), "alpha"),
                        vec!["a".to_owned()]
                    );
                    let request = MutationRequest::insert(document("r", "replay"))
                        .with_idempotency_key(IdempotencyKey::new(&mutation_token).unwrap());
                    let replay = writer.apply(request).expect("idempotent replay");
                    assert!(replay.replayed, "mutation state preserved across recovery");
                    assert_eq!(
                        query(&writer.reader().unwrap(), "alpha"),
                        vec!["a".to_owned()]
                    );
                })
                .unwrap();
        } else {
            assert!(guard.is_empty());
            guard
                .with_writer(|writer| {
                    assert_eq!(writer.confirmed_base(), &RemoteBaseGeneration::Empty);
                })
                .unwrap();
        }
        drop(guard);

        if let Some(prepared) = &prepared {
            let reader_workspace = temp_workspace("r07-reader");
            std::fs::create_dir_all(&reader_workspace).unwrap();
            let reader_store = Arc::new(rig.fixture.reader_store(0));
            let reader = ExternalGenerationReader::open_exact(
                reader_store,
                RemoteConfig::new(
                    canonical_data_prefix(rig.shard()).unwrap(),
                    &reader_workspace,
                )
                .with_transfer(
                    RemoteTransferConfig::default()
                        .with_max_total_http_requests(4)
                        .with_max_concurrent_ranges(2),
                ),
                rig.schema.clone(),
                AnalyzerRegistry::builtin(),
                IndexLimits::default(),
                RemoteGeneration::new(
                    prepared.candidate().generation(),
                    prepared.candidate().manifest(),
                )
                .unwrap(),
            )
            .await
            .expect("independent fresh reader after recovery rollover");
            assert_eq!(query(&reader.snapshot(), "alpha"), vec!["a".to_owned()]);
            drop(reader);
            let _ = std::fs::remove_dir_all(&reader_workspace);
        }

        assert_eq!(rig.fixture.root_get(&pointer_path).body, new_pointer_bytes);
        assert_eq!(rig.fixture.root_etag(&pointer_path), new_pointer_etag);
        assert_eq!(
            rig.etcd_record(&grant_key(rig.shard())).await,
            new_grant_record
        );
        assert_eq!(
            rig.etcd_record(&recovery_key(rig.shard())).await,
            new_gate_record
        );
        assert_no_remote_mutation(&rig, &new_keys, &new_pointer_bytes);
        rig.lifecycle.cancel(assignment).unwrap();
        rig.wait_records_gone().await;
        assert_eq!(workspace_entries(&rig.workspace), 0);
        rig.finish().await;
    }
}
