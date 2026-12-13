//! D05-C real-boundary reader acceptance: owned three-member etcd + RustFS.
//!
//! These cases are `#[ignore]`d and selected only by the combined publication
//! runner. The D05 reader receives only the scoped Reader credential and starts
//! with an empty private workspace. D04 writers create and publish actual
//! documents through the existing production path; root credentials are used
//! only for fixture provisioning, deliberate pointer corruption and independent
//! raw byte/QPUB/recovery observations.
//!
//! A missing etcd or RustFS prerequisite is a failure, never a SKIP-success.

#![allow(dead_code)]
#![allow(clippy::duplicate_mod)]
#![allow(clippy::too_many_lines)]

#[path = "../../tests/control/fixture.rs"]
mod cluster_fixture;
#[path = "../../../quervant-objectstore/tests/support/credentials.rs"]
mod credentials;
#[path = "../../tests/control/pki.rs"]
mod pki;
#[path = "../../../quervant-objectstore/tests/support/rustfs_fixture.rs"]
mod rustfs_fixture;
#[path = "../../tests/support/publication.rs"]
mod support_publication;

use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use quervant_core::analysis::{AnalyzerRegistry, NeverCancel};
use quervant_core::contract::budget::Budgets;
use quervant_core::contract::document::{Cardinality, Document, DocumentKey, FieldValues};
use quervant_core::contract::query::Query;
use quervant_core::contract::result::TopK;
use quervant_core::contract::schema::{FieldDefinition, FieldOptions, Schema};
use quervant_core::contract::value::{FieldType, FieldValue};
use quervant_core::index::IndexLimits;
use quervant_core::remote::{
    ExternalPublicationWriter, PreparationOutcome, PreparedGeneration, RemoteBaseGeneration,
    RemoteConfig, RemoteGeneration, RemoteTransferConfig,
};
use quervant_core::search::{LexicalSearcher, SearchLimits};

use quervant_distributed::catalog::{
    EtcdCatalog, IndexId, IndexName, LogicalShardId, OperationId, ProvisioningOperationId,
    RoutingTopology, SchemaVersion,
};
use quervant_distributed::control::{
    Advertisement, Assignment, AssignmentRevision, AssignmentRole, BeginOutcome,
    CONTROL_READ_CATEGORIES, ConfirmOutcome, ControlError, ControlReadCategory, ControlReadProbe,
    ControlReader, Coordinator, CoordinatorId, CoordinatorTick, FailureDomain, FinishOutcome,
    Incarnation, NodeAgent, NodeCapacity, NodeId, NodeProfile, NodeTick, PlacementPolicy, RoleMask,
    bootstrap_control,
};
use quervant_distributed::enrollment::{EnrollmentEntry, EnrollmentRoster};
use quervant_distributed::publication::{
    CommittedGeneration, CommittedGenerationId, GrantId, InstalledOwner, NodeEnrollment,
    OwnerEpoch, PointerRevision, PublicationCaller, PublicationPointer, PublicationVerifier,
    PublishAttempt, ReconcileOutcome, RecoveryGeneration, Transition, canonical_data_prefix,
    pointer_key,
};
use quervant_distributed::service::{Principal, ServiceRole};
use quervant_objectstore::{
    ByteRange, ContentDescriptor, ObjectKey, ObjectMetadata, ObjectStore, ObjectStoreCapabilities,
    ObjectStoreError, PutOutcome, PutPrecondition, S3ObjectStore, TransferLimits,
};

use cluster_fixture::ClusterFixture;
use support_publication::PublicationFixture;

use super::reader::{
    GuardedReaderAuthority, ReaderConfig, ReaderError, ReaderLifecycle, ReaderObservation,
};
use super::{LocalOwner, LocalProofSource, ProofFailure};

const CID_BYTES: [u8; 16] = [0x21; 16];
fn principal_name() -> String {
    format!("d03-node-{:016x}", node().get())
}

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

fn generation(value: u64) -> CommittedGenerationId {
    CommittedGenerationId::new(value).unwrap()
}

fn publication(byte: u8) -> quervant_distributed::publication::PublicationId {
    quervant_distributed::publication::PublicationId::from_bytes([byte; 16]).unwrap()
}

fn owner(owner_epoch: u64) -> InstalledOwner {
    InstalledOwner::new(
        node(),
        incarnation(),
        epoch(owner_epoch),
        GrantId::from_parts(recovery(1), epoch(owner_epoch)),
        recovery(1),
    )
    .unwrap()
}

fn changed(
    result: Result<Transition, quervant_distributed::publication::PublicationError>,
) -> PublicationPointer {
    match result.unwrap() {
        Transition::Changed(pointer) => pointer,
        Transition::Unchanged => panic!("expected a changed pointer"),
    }
}

fn logical_shard(shard: u32) -> LogicalShardId {
    RoutingTopology::new(2)
        .unwrap()
        .shard(cid(), index_id(), shard)
        .unwrap()
}

fn assignment(shard: u32) -> Assignment {
    Assignment::new(
        logical_shard(shard),
        AssignmentRole::Reader,
        node(),
        incarnation(),
        AssignmentRevision::new(1).unwrap(),
    )
    .unwrap()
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

fn profile(readers: u8) -> NodeProfile {
    profile_with(readers, 1)
}

fn profile_with(readers: u8, bootstrap_slots: u8) -> NodeProfile {
    NodeProfile::new(
        node(),
        FailureDomain::new(1).unwrap(),
        RoleMask::BOTH,
        NodeCapacity::new(readers, 2, bootstrap_slots, 12, 16).unwrap(),
    )
    .unwrap()
}

fn temp_workspace(label: &str) -> PathBuf {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let serial = NEXT.fetch_add(1, Ordering::SeqCst);
    std::env::temp_dir().join(format!(
        "quervant-d05c-real-{}-{label}-{serial}",
        std::process::id()
    ))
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

/// The exact eight production control keys observed by the test probe.
fn control_read_keys(rig: &RealReaderRig) -> [Option<Vec<u8>>; CONTROL_READ_CATEGORIES] {
    let cluster = cid();
    let cluster = cluster.as_bytes();
    let entry = &rig.enrollment;
    [
        Some(quervant_distributed::control::state_key()),
        Some(quervant_distributed::enrollment::count_key(cluster)),
        Some(
            quervant_distributed::enrollment::principal_key(cluster, entry.principal_bytes())
                .expect("principal key"),
        ),
        Some(quervant_distributed::enrollment::leaf_key(
            cluster,
            entry.fingerprint(),
        )),
        Some(quervant_distributed::enrollment::node_key(
            cluster,
            entry.node(),
            entry.incarnation(),
        )),
        Some(quervant_distributed::enrollment::denial_key(
            cluster,
            entry.node(),
            entry.incarnation(),
        )),
        Some(quervant_distributed::catalog::store::recovery_key(
            rig.shard(),
        )),
        Some(quervant_distributed::catalog::store::schema_key(
            index_id(),
            SchemaVersion::INITIAL,
        )),
    ]
}

// ---------------------------------------------------------------------------
// A forwarding, pausing reader store over the real scoped S3 adapter.
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq, Eq)]
enum PauseMode {
    /// Signal before the inner provider call, so the stale-completion control
    /// can replace the pointer while the request is still only wrapper-local.
    BeforeProvider,
    /// Forward the exact provider GET, record its successful bounded result,
    /// then signal so cancellation is exercised after real dispatch.
    AfterProvider,
}

struct Pause {
    mode: PauseMode,
    arrived: tokio::sync::oneshot::Sender<()>,
    release: tokio::sync::oneshot::Receiver<()>,
}

struct PauseStore {
    inner: S3ObjectStore,
    gets: Mutex<Vec<String>>,
    deletes: AtomicU64,
    pause: Mutex<Option<Pause>>,
    completed: Mutex<Option<(String, usize)>>,
}

impl PauseStore {
    fn new(inner: S3ObjectStore) -> Self {
        Self {
            inner,
            gets: Mutex::new(Vec::new()),
            deletes: AtomicU64::new(0),
            pause: Mutex::new(None),
            completed: Mutex::new(None),
        }
    }

    fn reset(&self) {
        self.gets.lock().unwrap().clear();
        self.deletes.store(0, Ordering::SeqCst);
        *self.completed.lock().unwrap() = None;
    }

    fn completed_provider_read(&self) -> Option<(String, usize)> {
        self.completed.lock().unwrap().clone()
    }

    fn data_gets(&self) -> u64 {
        self.gets
            .lock()
            .unwrap()
            .iter()
            .filter(|key| key.contains("/data/"))
            .count() as u64
    }

    fn get_keys(&self) -> Vec<String> {
        self.gets.lock().unwrap().clone()
    }

    fn arm_pause(
        &self,
    ) -> (
        tokio::sync::oneshot::Receiver<()>,
        tokio::sync::oneshot::Sender<()>,
    ) {
        self.arm_pause_with(PauseMode::BeforeProvider)
    }

    fn arm_post_provider_pause(
        &self,
    ) -> (
        tokio::sync::oneshot::Receiver<()>,
        tokio::sync::oneshot::Sender<()>,
    ) {
        self.arm_pause_with(PauseMode::AfterProvider)
    }

    fn arm_pause_with(
        &self,
        mode: PauseMode,
    ) -> (
        tokio::sync::oneshot::Receiver<()>,
        tokio::sync::oneshot::Sender<()>,
    ) {
        let (arrived, arrived_rx) = tokio::sync::oneshot::channel();
        let (release, release_rx) = tokio::sync::oneshot::channel();
        *self.pause.lock().unwrap() = Some(Pause {
            mode,
            arrived,
            release: release_rx,
        });
        (arrived_rx, release)
    }
}

impl ObjectStore for PauseStore {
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
        let pause = if key.as_str().contains("/data/") {
            self.pause.lock().unwrap().take()
        } else {
            None
        };
        match pause {
            Some(pause) if pause.mode == PauseMode::AfterProvider => {
                let bytes = self.inner.get(key, range, limits).await?;
                assert!(
                    bytes.len() as u64 <= limits.max_bytes,
                    "the provider response stayed within its transfer bound"
                );
                *self.completed.lock().unwrap() = Some((key.as_str().to_owned(), bytes.len()));
                let _ = pause.arrived.send(());
                let _ = pause.release.await;
                Ok(bytes)
            }
            Some(pause) => {
                let _ = pause.arrived.send(());
                let _ = pause.release.await;
                self.inner.get(key, range, limits).await
            }
            None => self.inner.get(key, range, limits).await,
        }
    }

    async fn head(&self, key: &ObjectKey) -> Result<ObjectMetadata, ObjectStoreError> {
        self.inner.head(key).await
    }

    async fn delete(&self, key: &ObjectKey) -> Result<(), ObjectStoreError> {
        self.deletes.fetch_add(1, Ordering::SeqCst);
        self.inner.delete(key).await
    }
}

// ---------------------------------------------------------------------------
// Real fixture.
// ---------------------------------------------------------------------------

struct RealReaderRig {
    cluster: ClusterFixture,
    fixture: PublicationFixture,
    coord: Coordinator,
    root: Arc<S3ObjectStore>,
    writer: Arc<S3ObjectStore>,
    reader: Arc<PauseStore>,
    lifecycle: ReaderLifecycle<PauseStore>,
    authority: Arc<GuardedReaderAuthority>,
    workspace: PathBuf,
    verifier: PublicationVerifier,
    schema: Schema,
    enrollment: EnrollmentEntry,
    roster: EnrollmentRoster,
    reader_assignment: Assignment,
    published: Option<PreparedGeneration>,
}

impl RealReaderRig {
    async fn start(label: &str, reader_capacity: u8) -> Self {
        Self::start_with(label, reader_capacity, 1, 1).await
    }

    /// Start one rig with explicit profile bootstrap slots and materializations,
    /// so an approved two-slot reader overlap is actually admissible.
    async fn start_with(
        label: &str,
        reader_capacity: u8,
        bootstrap_slots: u8,
        materializations: u64,
    ) -> Self {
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
        bootstrap_control(cluster.endpoints(&cluster.pki.bootstrap))
            .await
            .expect("control bootstrap");

        let fixture = PublicationFixture::provision(label, cid(), index_id(), 2).await;
        let root = Arc::new(
            S3ObjectStore::new(quervant_objectstore::S3Config::rustfs(
                fixture.http.endpoint().to_owned(),
                fixture.http.region().to_owned(),
                fixture.bucket.clone(),
                fixture.root.access.clone(),
                fixture.root.secret.clone(),
            ))
            .expect("root store"),
        );
        let writer = Arc::new(fixture.writer_store(0));
        let reader = Arc::new(PauseStore::new(fixture.reader_store(0)));
        let workspace = temp_workspace(label);
        std::fs::create_dir_all(&workspace).unwrap();
        let verifier = PublicationVerifier::new(temp_workspace(&format!("{label}-verify")));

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
        let mut enrollment_coord = Coordinator::with_enrollment(
            cluster.endpoints(&cluster.pki.coord_a),
            CoordinatorId::new(1).unwrap(),
            roster.clone(),
        )
        .unwrap();
        acquire(&mut enrollment_coord).await;
        enrollment_coord
            .configure_node(profile_with(reader_capacity, bootstrap_slots))
            .await
            .expect("configure node");
        enrollment_coord
            .manage_index(index_id(), PlacementPolicy::new(2, 2, 3, 3, 4).unwrap())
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
        // The enrollment coordinator has no further role. Relinquish leadership
        // so the ordinary D04 control coordinator can acquire it immediately.
        let _ = enrollment_coord.resign().await;
        let mut coord = Coordinator::new(
            cluster.endpoints(&cluster.pki.coord_b),
            CoordinatorId::new(2).unwrap(),
        );
        acquire(&mut coord).await;
        let reader_assignment = ensure_assignments(&mut coord, &cluster, &mut agent).await;
        // Provision both shards through the existing D04 transaction route.
        let operation = provisioning(0x91);
        assert_eq!(
            coord
                .begin_provisioning(index_id(), expected_entry, operation)
                .await
                .expect("begin provisioning"),
            BeginOutcome::Admitted
        );
        for shard in 0..2u32 {
            let store = fixture.authority_store(0);
            assert_eq!(
                coord
                    .initialize_provisioning_shard(index_id(), operation, shard, &store)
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
        let grant = coord
            .allocate_writer_grant(logical_shard(0), &fixture.authority_store(0))
            .await
            .expect("writer grant");
        coord
            .install_owner(
                logical_shard(0),
                grant.grant_id(),
                &fixture.authority_store(0),
            )
            .await
            .expect("install owner");

        let capacity = quervant_distributed::capacity::CapacityRoster::new(
            cid(),
            cluster.native(),
            vec![
                quervant_distributed::capacity::CapacityEntry::new(
                    profile_with(reader_capacity, bootstrap_slots),
                    quervant_distributed::capacity::NodeShare::new(
                        u64::from(reader_capacity),
                        2,
                        materializations,
                        32,
                        4096,
                        8192,
                        8,
                        128,
                        64,
                    )
                    .unwrap(),
                    1,
                    "/var/lib/quervant/node-1",
                )
                .unwrap(),
            ],
        )
        .unwrap();
        let authority = Arc::new(GuardedReaderAuthority::new(agent, enrollment.clone()));
        let owner = Arc::new(
            LocalOwner::new(
                capacity,
                node(),
                authority.clone() as Arc<dyn LocalProofSource>,
            )
            .expect("reader owner"),
        );
        let mut config = ReaderConfig::new(&workspace);
        config.transfer = RemoteTransferConfig::default()
            .with_max_total_http_requests(4)
            .with_max_concurrent_ranges(2)
            .with_max_concurrent_segment_fills(2);
        let authority_dyn: Arc<dyn super::reader::ReaderAuthority> = authority.clone();
        let lifecycle = ReaderLifecycle::new(owner, authority_dyn, Arc::clone(&reader), config);

        Self {
            cluster,
            fixture,
            coord,
            root,
            writer,
            reader,
            lifecycle,
            authority,
            workspace,
            verifier,
            schema,
            enrollment,
            roster,
            reader_assignment,
            published: None,
        }
    }

    fn shard(&self) -> LogicalShardId {
        logical_shard(0)
    }

    fn assignment(&self) -> Assignment {
        self.reader_assignment
    }

    async fn keepalive(&self) {
        self.authority.refresh().await;
    }

    async fn reconcile(&self, assignment: Assignment) -> Result<ReaderObservation, ReaderError> {
        self.keepalive().await;
        self.lifecycle.reconcile(assignment).await
    }

    async fn pin(
        &self,
        assignment: Assignment,
    ) -> Result<super::reader::ReaderPin<super::ScopedObjectStore<PauseStore>>, ReaderError> {
        self.keepalive().await;
        self.lifecycle.pin(assignment).await
    }

    fn pointer_path(&self) -> String {
        self.fixture.layouts[0].full("authority/CURRENT")
    }

    fn pointer(&self) -> PublicationPointer {
        let bytes = self.fixture.root_get(&self.pointer_path()).body;
        PublicationPointer::decode(&bytes, self.shard()).expect("canonical pointer")
    }

    fn put_pointer(&self, pointer: &PublicationPointer) {
        let response = self
            .fixture
            .root_put(&self.pointer_path(), &pointer.encode().unwrap());
        assert_eq!(response.status, 200, "pointer replacement");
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
    ) -> PreparedGeneration {
        let workspace = temp_workspace(&format!("writer-{key}"));
        std::fs::create_dir_all(&workspace).unwrap();
        let config = RemoteConfig::new(canonical_data_prefix(self.shard()).unwrap(), &workspace);
        let mut writer = ExternalPublicationWriter::open_from_base(
            Arc::clone(&self.writer),
            config,
            self.schema.clone(),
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
        let _ = std::fs::remove_dir_all(&workspace);
        prepared
    }

    async fn publish(&mut self, prepared: &PreparedGeneration, publication_byte: u8) -> u64 {
        let pointer = self.pointer();
        let base = match pointer.committed() {
            Some(committed) => RemoteBaseGeneration::Committed(
                RemoteGeneration::new(committed.generation().get(), committed.manifest()).unwrap(),
            ),
            None => RemoteBaseGeneration::Empty,
        };
        let attempt = PublishAttempt::new(
            self.shard(),
            recovery(1),
            GrantId::from_parts(recovery(1), epoch(1)),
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
        self.published = Some(prepared.clone());
        self.keepalive().await;
        self.pointer().revision().get()
    }

    async fn open_committed(&mut self, key: &str, body: &str) -> PreparedGeneration {
        let prepared = self.prepare(RemoteBaseGeneration::Empty, key, body).await;
        self.publish(&prepared, 0xa1).await;
        prepared
    }

    async fn open_next(&mut self, key: &str, body: &str, byte: u8) -> PreparedGeneration {
        let base = self
            .published
            .as_ref()
            .map(|prepared| {
                RemoteBaseGeneration::Committed(
                    RemoteGeneration::new(
                        prepared.candidate().generation(),
                        prepared.candidate().manifest(),
                    )
                    .unwrap(),
                )
            })
            .unwrap_or(RemoteBaseGeneration::Empty);
        let prepared = self.prepare(base, key, body).await;
        self.publish(&prepared, byte).await;
        prepared
    }

    async fn revoke_enrollment(&mut self) {
        let _ = self.coord.resign().await;
        let mut enrollment_coord = Coordinator::with_enrollment(
            self.cluster.endpoints(&self.cluster.pki.coord_b),
            CoordinatorId::new(3).unwrap(),
            self.roster.clone(),
        )
        .expect("enrollment coordinator");
        acquire(&mut enrollment_coord).await;
        enrollment_coord
            .revoke_node(node(), incarnation())
            .await
            .expect("revoke enrolment");
    }

    async fn finish(self) {
        let _ = std::fs::remove_dir_all(&self.workspace);
        let _ = std::fs::remove_dir_all(self.verifier.workspace_root());
        self.cluster.finish().await;
    }
}

async fn ensure_assignments(
    coord: &mut Coordinator,
    cluster: &ClusterFixture,
    agent: &mut NodeAgent,
) -> Assignment {
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(90);
    loop {
        let node_note = match agent.tick().await {
            Ok(_) => "node renewed".to_owned(),
            Err(error) => format!("node tick {error:?}"),
        };
        let tick_note = match coord.tick().await {
            Ok(tick) => format!("coordinator {tick:?}"),
            Err(
                ControlError::Conflict
                | ControlError::Unavailable
                | ControlError::Deadline
                | ControlError::AmbiguousWrite,
            ) => "coordinator transient failure".to_owned(),
            Err(error) => panic!("unexpected coordinator tick: {error:?}"),
        };
        let mut reader = ControlReader::new(cluster.endpoints(&cluster.pki.observer));
        let detail = match reader.view().await {
            Ok(view) => {
                if let Some(index) = view
                    .managed()
                    .iter()
                    .find(|index| index.index_id() == index_id())
                    && let Some(shard) = index
                        .shards()
                        .iter()
                        .find(|shard| shard.shard() == logical_shard(0))
                {
                    if shard.writer().is_some()
                        && let Some(reader) = shard
                            .readers()
                            .iter()
                            .find(|reader| reader.assignment().node_id() == node())
                    {
                        return *reader.assignment();
                    }
                    format!(
                        "writer={} readers={} managed={}",
                        shard.writer().is_some(),
                        shard.readers().len(),
                        view.managed().len()
                    )
                } else {
                    "no managed shard".to_owned()
                }
            }
            Err(error) => format!("view error {error:?}"),
        };
        assert!(
            tokio::time::Instant::now() < deadline,
            "reader and writer assignments: {node_note}; {tick_note}; {detail}"
        );
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
}

async fn acquire(coord: &mut Coordinator) {
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(60);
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
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
}

fn workspace_entries(root: &std::path::Path) -> usize {
    std::fs::read_dir(root)
        .map(|entries| entries.flatten().count())
        .unwrap_or(0)
}

async fn wait_held_readers(rig: &RealReaderRig, expected: u64) {
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(30);
    while tokio::time::Instant::now() < deadline {
        if rig.lifecycle.owner().snapshot().held.reader_slots() == expected {
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    panic!("reader charges did not reach the expected count");
}

async fn wait_records_gone(rig: &RealReaderRig) {
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(30);
    while tokio::time::Instant::now() < deadline {
        if rig.lifecycle.owner().snapshot().records == 0 {
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    panic!("reader resources did not actually release");
}

async fn assert_reader_cannot_write(rig: &RealReaderRig) {
    let key = pointer_key(rig.shard()).unwrap();
    let body = b"reader must never replace the authority pointer";
    let result = rig
        .reader
        .put(
            &key,
            &ContentDescriptor::of(body),
            body,
            PutPrecondition::IfAbsent,
            &TransferLimits::new(512),
        )
        .await;
    assert!(
        result.is_err(),
        "scoped Reader credentials must deny writes"
    );
}

// ---------------------------------------------------------------------------
// R01 — Empty, first commit and actual documents.
// ---------------------------------------------------------------------------

#[tokio::test]
#[ignore = "requires owned three-member etcd and pinned RustFS; run tests/distributed/run-publication.sh"]
async fn reader_real_r01_empty_first_commit_actual_docs() {
    let mut rig = RealReaderRig::start("d05c-r01", 2).await;
    let assignment = rig.assignment();
    assert_eq!(
        rig.reconcile(assignment).await.expect("valid empty"),
        ReaderObservation::Empty
    );
    assert_eq!(
        rig.lifecycle.core_opens(),
        0,
        "Empty skips Core materialization"
    );
    let empty_pin = rig.pin(assignment).await.expect("empty pin");
    assert!(empty_pin.snapshot().is_none());
    drop(empty_pin);

    // D04's real writer publishes actual documents for generation one.
    let prepared = rig.prepare(RemoteBaseGeneration::Empty, "a", "alpha").await;
    rig.publish(&prepared, 0xa1).await;

    // Independently read the raw QPUB and assert the exact committed descriptor.
    let raw = rig.fixture.root_get(&rig.pointer_path()).body;
    assert!(raw.len() <= 512, "QPUB is bounded");
    let decoded = PublicationPointer::decode(&raw, rig.shard()).expect("canonical QPUB");
    let committed = decoded.committed().expect("committed generation");
    assert_eq!(committed.generation(), generation(1));
    assert_eq!(committed.manifest(), prepared.candidate().manifest());
    assert_eq!(decoded.encode().unwrap(), raw, "raw QPUB is canonical");

    assert_eq!(
        rig.reconcile(assignment).await.expect("first commit"),
        ReaderObservation::Ready
    );
    assert_eq!(rig.lifecycle.core_opens(), 1);
    let pin = rig.pin(assignment).await.expect("committed pin");
    assert_eq!(
        query(pin.snapshot().unwrap(), "alpha"),
        vec!["a".to_owned()]
    );
    drop(pin);

    // The Reader credential is read-only and the reader never deletes remotely.
    assert_reader_cannot_write(&rig).await;
    assert_eq!(rig.reader.deletes.load(Ordering::SeqCst), 0);
    let response = rig.fixture.root_get(&rig.pointer_path());
    assert_eq!(response.status, 200, "authority pointer remains present");

    rig.finish().await;
}

// ---------------------------------------------------------------------------
// R02 — valid exact generations and corrupted selection.
// ---------------------------------------------------------------------------

#[tokio::test]
#[ignore = "requires owned three-member etcd and pinned RustFS; run tests/distributed/run-publication.sh"]
async fn reader_real_r02_exact_cold_wrong_manifest_generation() {
    let mut rig = RealReaderRig::start("d05c-r02", 3).await;
    let assignment = rig.assignment();
    rig.open_committed("a", "alpha").await;
    assert_eq!(
        rig.reconcile(assignment).await.expect("generation one"),
        ReaderObservation::Ready
    );
    let first_pin = rig.pin(assignment).await.expect("first pin");
    assert_eq!(
        query(first_pin.snapshot().unwrap(), "alpha"),
        vec!["a".to_owned()]
    );

    // A valid successor generation is the positive control.
    rig.open_next("b", "beta", 0xa2).await;
    assert_eq!(
        rig.reconcile(assignment).await.expect("generation two"),
        ReaderObservation::Ready
    );
    assert_eq!(rig.lifecycle.core_opens(), 2);
    let second_pin = rig.pin(assignment).await.expect("second pin");
    assert_eq!(
        query(second_pin.snapshot().unwrap(), "beta"),
        vec!["b".to_owned()]
    );

    // Capture the exact valid generation-two selection so every later negative
    // is a single-condition mutation of an independently proven fixture.
    let valid = rig.pointer();
    let gen2 = valid.committed().expect("generation two committed");
    let gen2_manifest_key =
        crate::publication::manifest_key(rig.shard(), gen2.generation(), gen2.manifest()).unwrap();
    // Independent proof: the generation-two manifest bytes exist at their
    // original key before any mutation.
    let available = rig.fixture.root_get(gen2_manifest_key.as_str());
    assert_eq!(
        available.status, 200,
        "generation-two manifest is available"
    );
    assert!(!available.body.is_empty());

    // Perturb only the selected descriptor: generation three names a manifest
    // object that does not exist. There is no fallback to generation two.
    let pointer = rig.pointer();
    let fabricated = changed(
        pointer.publish_generation(
            pointer.revision(),
            rig.shard(),
            recovery(1),
            owner(1),
            pointer.committed(),
            CommittedGeneration::new(
                generation(3),
                ContentDescriptor::of(b"absent-real-manifest"),
                publication(0xf3),
                ContentDescriptor::of(b"absent-real-intent"),
            )
            .unwrap(),
        ),
    );
    rig.put_pointer(&fabricated);
    let opens = rig.lifecycle.core_opens();
    let result = rig.reconcile(assignment).await;
    assert!(
        matches!(
            result,
            Err(ReaderError::OpenFailed | ReaderError::StaleCompletion)
        ),
        "unexpected corrupted-selection result: {result:?}"
    );
    assert_eq!(
        rig.lifecycle.core_opens(),
        opens + 1,
        "one exact open attempt"
    );
    assert_eq!(
        rig.lifecycle.status(assignment).observation,
        ReaderObservation::Unavailable
    );
    // The older explicit pins keep their exact old snapshots.
    assert_eq!(
        query(first_pin.snapshot().unwrap(), "alpha"),
        vec!["a".to_owned()]
    );
    assert_eq!(
        query(second_pin.snapshot().unwrap(), "beta"),
        vec!["b".to_owned()]
    );

    // Restore the exact valid fixture and re-open it before each single-condition
    // mutation.
    rig.put_pointer(&valid);
    assert_eq!(
        rig.reconcile(assignment)
            .await
            .expect("restored generation two"),
        ReaderObservation::Ready
    );
    assert_eq!(rig.lifecycle.core_opens(), opens + 2);

    // Wrong generation only: the selected generation advances while the
    // already-published generation-two manifest descriptor is retained.
    let wrong_generation = changed(
        valid.publish_generation(
            valid.revision(),
            rig.shard(),
            recovery(1),
            owner(1),
            valid.committed(),
            CommittedGeneration::new(
                generation(3),
                gen2.manifest(),
                publication(0xf4),
                ContentDescriptor::of(b"other-generation-intent"),
            )
            .unwrap(),
        ),
    );
    let selected_key =
        crate::publication::manifest_key(rig.shard(), generation(3), gen2.manifest()).unwrap();
    rig.put_pointer(&wrong_generation);
    rig.reader.reset();
    let error = rig.reconcile(assignment).await.unwrap_err();
    assert!(
        matches!(
            error,
            ReaderError::OpenFailed | ReaderError::StaleCompletion
        ),
        "unexpected wrong-generation result: {error:?}"
    );
    let requested = rig.reader.get_keys();
    assert!(
        requested.iter().any(|key| key == selected_key.as_str()),
        "the exact selected generation key was requested"
    );
    assert!(
        !requested
            .iter()
            .any(|key| key == gen2_manifest_key.as_str()),
        "no fallback to the older generation key"
    );
    // The retained descriptor's bytes are still present at their original key:
    // the refusal came from the exact selected key, not from absent fixtures.
    assert_eq!(rig.fixture.root_get(gen2_manifest_key.as_str()).status, 200);
    assert_eq!(
        rig.lifecycle.status(assignment).observation,
        ReaderObservation::Unavailable
    );
    assert_eq!(
        query(second_pin.snapshot().unwrap(), "beta"),
        vec!["b".to_owned()]
    );
    assert_eq!(rig.reader.deletes.load(Ordering::SeqCst), 0);

    // Wrong digest only: the exact selected key carries available bytes whose
    // content does not match the selected descriptor.
    rig.put_pointer(&valid);
    assert_eq!(
        rig.reconcile(assignment)
            .await
            .expect("valid fixture again"),
        ReaderObservation::Ready
    );
    let bytes = rig.fixture.root_get(gen2_manifest_key.as_str()).body;
    assert!(!bytes.is_empty());
    let wrong_descriptor = ContentDescriptor::of(vec![0u8; bytes.len()].as_slice());
    assert_ne!(wrong_descriptor.digest, gen2.manifest().digest);
    let wrong_digest_key =
        crate::publication::manifest_key(rig.shard(), generation(3), wrong_descriptor).unwrap();
    let placed = rig.fixture.root_put(wrong_digest_key.as_str(), &bytes);
    assert_eq!(placed.status, 200, "bytes placed at the selected key");
    let wrong_digest = changed(
        valid.publish_generation(
            valid.revision(),
            rig.shard(),
            recovery(1),
            owner(1),
            valid.committed(),
            CommittedGeneration::new(
                generation(3),
                wrong_descriptor,
                publication(0xf5),
                ContentDescriptor::of(b"wrong-digest-intent"),
            )
            .unwrap(),
        ),
    );
    rig.put_pointer(&wrong_digest);
    rig.reader.reset();
    let error = rig.reconcile(assignment).await.unwrap_err();
    assert!(
        matches!(
            error,
            ReaderError::OpenFailed | ReaderError::StaleCompletion
        ),
        "unexpected wrong-digest result: {error:?}"
    );
    assert!(
        rig.reader
            .get_keys()
            .iter()
            .any(|key| key == wrong_digest_key.as_str()),
        "the GET reached the available bytes at the exact selected key"
    );
    assert_eq!(
        rig.lifecycle.status(assignment).observation,
        ReaderObservation::Unavailable
    );
    assert_eq!(
        query(second_pin.snapshot().unwrap(), "beta"),
        vec!["b".to_owned()]
    );
    assert_eq!(rig.reader.deletes.load(Ordering::SeqCst), 0);

    rig.finish().await;
}

// ---------------------------------------------------------------------------
// R03 — owner-only revision reuse and equal-generation divergence.
// ---------------------------------------------------------------------------

#[tokio::test]
#[ignore = "requires owned three-member etcd and pinned RustFS; run tests/distributed/run-publication.sh"]
async fn reader_real_r03_owner_only_and_divergent_equal_generation() {
    let mut rig = RealReaderRig::start("d05c-r03", 2).await;
    let assignment = rig.assignment();
    rig.open_committed("a", "alpha").await;
    assert_eq!(
        rig.reconcile(assignment).await.expect("first open"),
        ReaderObservation::Ready
    );
    let pin = rig.pin(assignment).await.expect("pin");
    assert_eq!(
        query(pin.snapshot().unwrap(), "alpha"),
        vec!["a".to_owned()]
    );
    let opens = rig.lifecycle.core_opens();
    let data_gets = rig.reader.data_gets();

    // Only the owner epoch/revision changes; the complete committed descriptor
    // is unchanged, so the installed reader is reused without a Core open.
    let pointer = rig.pointer();
    let owner_only =
        changed(pointer.install_owner(pointer.revision(), rig.shard(), recovery(1), owner(2)));
    rig.put_pointer(&owner_only);
    assert_eq!(
        rig.reconcile(assignment).await.expect("owner revision"),
        ReaderObservation::Ready
    );
    assert_eq!(rig.lifecycle.core_opens(), opens, "no reopen");
    assert_eq!(rig.reader.data_gets(), data_gets, "no segment transfer");

    // F5: one hundred unchanged reconciles each complete every production
    // control read exactly once while performing one scoped QPUB GET and no
    // additional Core open or data download.
    let probe = Arc::new(ControlReadProbe::new(control_read_keys(&rig)));
    rig.authority
        .install_control_read_probe(Arc::clone(&probe))
        .await;
    rig.reader.reset();
    probe.reset();
    let data_gets = rig.reader.data_gets();
    let pointer_key_text = pointer_key(rig.shard()).unwrap().as_str().to_owned();
    let qpub = rig.lifecycle.qpub_reads();
    for _ in 0..100 {
        assert_eq!(
            rig.reconcile(assignment)
                .await
                .expect("unchanged reconcile"),
            ReaderObservation::Ready
        );
    }
    for category in ControlReadCategory::ALL {
        assert_eq!(
            probe.completed(category),
            100,
            "the {category:?} production read was skipped"
        );
        assert!(
            probe.revision(category) > 0,
            "the {category:?} read recorded no pinned revision"
        );
    }
    assert_eq!(rig.lifecycle.qpub_reads(), qpub + 100);
    assert_eq!(
        rig.reader
            .get_keys()
            .iter()
            .filter(|key| **key == pointer_key_text)
            .count(),
        100,
        "one scoped QPUB GET per unchanged reconcile"
    );
    assert_eq!(rig.lifecycle.core_opens(), opens, "zero additional opens");
    assert_eq!(rig.reader.data_gets(), data_gets, "zero data downloads");
    assert_eq!(
        query(pin.snapshot().unwrap(), "alpha"),
        vec!["a".to_owned()]
    );

    // Each exact control-read boundary independently refuses a one-shot fault
    // after request validation: the intended read is attempted, later stages
    // and the QPUB are absent, no Core work or Ready appears, and the old pin
    // keeps its exact data. A following clean read recovers completely.
    for (index, category) in ControlReadCategory::ALL.into_iter().enumerate() {
        let before: Vec<u64> = ControlReadCategory::ALL
            .iter()
            .map(|candidate| probe.completed(*candidate))
            .collect();
        let faulted = probe.faulted(category);
        let qpub = rig.lifecycle.qpub_reads();
        let opens = rig.lifecycle.core_opens();
        let data_gets = rig.reader.data_gets();
        probe.arm_fault(category);
        assert_eq!(
            rig.reconcile(assignment).await.unwrap_err(),
            ReaderError::Proof(ProofFailure::SourceUnavailable),
            "fault at {category:?}"
        );
        assert_eq!(
            probe.faulted(category),
            faulted + 1,
            "the {category:?} read was never attempted"
        );
        for (position, other) in ControlReadCategory::ALL.iter().enumerate() {
            let expected = if position < index {
                before[position] + 1
            } else {
                before[position]
            };
            assert_eq!(
                probe.completed(*other),
                expected,
                "stage ordering after the {category:?} fault at {other:?}"
            );
        }
        assert_eq!(rig.lifecycle.qpub_reads(), qpub, "no QPUB after the fault");
        assert_eq!(
            rig.lifecycle.core_opens(),
            opens,
            "no Core open after the fault"
        );
        assert_eq!(
            rig.reader.data_gets(),
            data_gets,
            "no data GET after the fault"
        );
        assert_ne!(
            rig.lifecycle.status(assignment).observation,
            ReaderObservation::Ready
        );
        assert_eq!(
            query(pin.snapshot().unwrap(), "alpha"),
            vec!["a".to_owned()]
        );
        probe.clear_fault();
        assert_eq!(
            rig.reconcile(assignment).await.expect("clean recovery"),
            ReaderObservation::Ready
        );
        assert_eq!(
            probe.completed(category),
            before[index] + 1,
            "the clean read completed {category:?}"
        );
        assert_eq!(rig.lifecycle.qpub_reads(), qpub + 1);
        assert_eq!(
            query(pin.snapshot().unwrap(), "alpha"),
            vec!["a".to_owned()]
        );
    }

    // The same generation with a divergent descriptor fails closed.
    let divergent = changed(PublicationPointer::initial(rig.shard()).install_owner(
        revision(1),
        rig.shard(),
        recovery(1),
        owner(1),
    ));
    let divergent = changed(
        divergent.publish_generation(
            divergent.revision(),
            rig.shard(),
            recovery(1),
            owner(1),
            None,
            CommittedGeneration::new(
                generation(1),
                ContentDescriptor::of(b"divergent-manifest"),
                publication(0xd1),
                ContentDescriptor::of(b"divergent-intent"),
            )
            .unwrap(),
        ),
    );
    rig.put_pointer(&divergent);
    assert_eq!(
        rig.lifecycle
            .reconcile(assignment)
            .await
            .expect_err("equal-generation divergence"),
        ReaderError::DivergentEqualGeneration
    );
    assert_eq!(
        query(pin.snapshot().unwrap(), "alpha"),
        vec!["a".to_owned()]
    );

    // Restore the exact owner-only pointer and verify the raw recovery gate is
    // open NORMAL independently of the lifecycle label.
    rig.put_pointer(&owner_only);
    let raw = rig.fixture.root_get(&rig.pointer_path()).body;
    let decoded = PublicationPointer::decode(&raw, rig.shard()).unwrap();
    assert_eq!(
        decoded.state(),
        quervant_distributed::publication::PointerState::Normal
    );
    assert_eq!(decoded.committed().unwrap().generation(), generation(1));

    rig.finish().await;
}

// ---------------------------------------------------------------------------
// R04 — interrupted bootstrap and stale completion.
// ---------------------------------------------------------------------------

#[tokio::test]
#[ignore = "requires owned three-member etcd and pinned RustFS; run tests/distributed/run-publication.sh"]
async fn reader_real_r04_interrupted_bootstrap_and_stale_completion() {
    let mut rig = RealReaderRig::start("d05c-r04", 2).await;
    let assignment = rig.assignment();
    rig.open_committed("a", "alpha").await;
    let pointer = rig.pointer();
    let next = rig
        .prepare(
            RemoteBaseGeneration::Committed(
                RemoteGeneration::new(
                    pointer.committed().unwrap().generation().get(),
                    pointer.committed().unwrap().manifest(),
                )
                .unwrap(),
            ),
            "b",
            "beta",
        )
        .await;
    let next_pointer = changed(
        pointer.publish_generation(
            pointer.revision(),
            rig.shard(),
            recovery(1),
            owner(1),
            pointer.committed(),
            CommittedGeneration::new(
                generation(2),
                next.candidate().manifest(),
                publication(0xa4),
                ContentDescriptor::of(b"reader-successor-intent"),
            )
            .unwrap(),
        ),
    );
    let (arrived, release) = rig.reader.arm_pause();
    let pointer_path = rig.pointer_path();
    let fixture = &rig.fixture;
    let task = rig.reconcile(assignment);
    let (result, ()) = tokio::join!(task, async move {
        arrived.await.expect("real data GET pause");
        let response = fixture.root_put(&pointer_path, &next_pointer.encode().unwrap());
        assert_eq!(response.status, 200);
        release.send(()).expect("release paused read");
    });
    assert_eq!(
        result.expect_err("stale completion"),
        ReaderError::StaleCompletion
    );
    assert_eq!(
        rig.lifecycle.status(assignment).observation,
        ReaderObservation::Unavailable
    );

    // F7: cancel a dispatched bootstrap only after its private workspace is
    // physically observable, then require verified cleanup and no readiness.
    let gen2 = rig.pointer().committed().expect("generation two committed");
    let third = rig
        .prepare(
            RemoteBaseGeneration::Committed(
                RemoteGeneration::new(gen2.generation().get(), gen2.manifest()).unwrap(),
            ),
            "c",
            "gamma",
        )
        .await;
    let third_pointer = changed(
        rig.pointer().publish_generation(
            rig.pointer().revision(),
            rig.shard(),
            recovery(1),
            owner(1),
            rig.pointer().committed(),
            CommittedGeneration::new(
                generation(3),
                third.candidate().manifest(),
                publication(0xa7),
                ContentDescriptor::of(b"cancelled-reader-intent"),
            )
            .unwrap(),
        ),
    );
    rig.put_pointer(&third_pointer);
    rig.reader.reset();
    let opens = rig.lifecycle.core_opens();
    let (arrived, release) = rig.reader.arm_post_provider_pause();
    let task = rig.reconcile(assignment);
    let (cancelled, ()) = tokio::join!(task, async {
        arrived.await.expect("completed provider data GET");
        let (key, length) = rig
            .reader
            .completed_provider_read()
            .expect("RustFS returned before the cancellation pause");
        assert!(key.contains("/data/"), "the exact data key was forwarded");
        assert!(length > 0, "the provider returned real bounded bytes");
        assert_eq!(rig.lifecycle.core_opens(), opens + 1);
        assert_eq!(
            rig.lifecycle.owner().snapshot().held.reader_slots(),
            1,
            "B2 keeps the dispatched call charged while unsettled"
        );
        assert!(
            workspace_entries(&rig.workspace) >= 1,
            "the private parent is observable after provider completion"
        );
        rig.lifecycle.shutdown();
        assert_ne!(
            rig.lifecycle.status(assignment).observation,
            ReaderObservation::Ready
        );
        release.send(()).expect("settle the completed data GET");
    });
    assert_eq!(cancelled.unwrap_err(), ReaderError::Cancelled);
    wait_records_gone(&rig).await;
    assert_eq!(
        workspace_entries(&rig.workspace),
        0,
        "the cancelled open cleaned its exact private parent"
    );
    assert!(!rig.lifecycle.owner().snapshot().cleanup_pending);
    // The drain was explicit and every operation of the exact assignment is
    // physically gone, so the released observation is now legal.
    assert_eq!(
        rig.lifecycle.status(assignment).observation,
        ReaderObservation::Released
    );
    assert_eq!(rig.reader.deletes.load(Ordering::SeqCst), 0);

    rig.finish().await;
}

// ---------------------------------------------------------------------------
// R05 — pins, overlap and full-capacity rollover.
// ---------------------------------------------------------------------------

#[tokio::test]
#[ignore = "requires owned three-member etcd and pinned RustFS; run tests/distributed/run-publication.sh"]
async fn reader_real_r05_pins_overlap_and_full_capacity_rollover() {
    let mut rig = RealReaderRig::start("d05c-r05", 1).await;
    let assignment = rig.assignment();
    rig.open_committed("a", "alpha").await;
    assert_eq!(
        rig.reconcile(assignment).await.expect("first open"),
        ReaderObservation::Ready
    );
    let old_pin = rig.pin(assignment).await.expect("old pin");
    assert_eq!(
        query(old_pin.snapshot().unwrap(), "alpha"),
        vec!["a".to_owned()]
    );

    rig.open_next("b", "beta", 0xa5).await;
    assert_eq!(
        rig.reconcile(assignment).await.expect_err("full capacity"),
        ReaderError::Capacity
    );
    assert_eq!(
        rig.lifecycle.status(assignment).observation,
        ReaderObservation::Unavailable
    );
    assert_eq!(rig.lifecycle.core_opens(), 1, "no overlapped Core open");
    assert_eq!(
        query(old_pin.snapshot().unwrap(), "alpha"),
        vec!["a".to_owned()]
    );

    drop(old_pin);
    wait_records_gone(&rig).await;
    assert_eq!(
        rig.reconcile(assignment).await.expect("successor"),
        ReaderObservation::Ready
    );
    assert_eq!(rig.lifecycle.core_opens(), 2);
    let new_pin = rig.pin(assignment).await.expect("new pin");
    assert_eq!(
        query(new_pin.snapshot().unwrap(), "beta"),
        vec!["b".to_owned()]
    );

    rig.finish().await;
}

// ---------------------------------------------------------------------------
// R06 — closed gate, lost enrolment and drain.
// ---------------------------------------------------------------------------

#[tokio::test]
#[ignore = "requires owned three-member etcd and pinned RustFS; run tests/distributed/run-publication.sh"]
async fn reader_real_r06_closed_gate_lost_enrollment_and_drain() {
    let mut rig = RealReaderRig::start("d05c-r06", 2).await;
    let assignment = rig.assignment();
    rig.open_committed("a", "alpha").await;
    assert_eq!(
        rig.reconcile(assignment).await.expect("first open"),
        ReaderObservation::Ready
    );
    let pin = rig.pin(assignment).await.expect("pin");
    assert_eq!(
        query(pin.snapshot().unwrap(), "alpha"),
        vec!["a".to_owned()]
    );

    // A structurally valid Recovering pointer closes ordinary reader admission.
    let pointer = rig.pointer();
    let operation =
        quervant_distributed::publication::RecoveryOperationId::from_source(recovery(1)).unwrap();
    let recovering =
        changed(pointer.begin_recovery(pointer.revision(), rig.shard(), recovery(1), operation));
    rig.put_pointer(&recovering);
    assert_eq!(
        rig.reconcile(assignment).await.expect_err("recovering"),
        ReaderError::Recovering
    );
    assert_eq!(
        query(pin.snapshot().unwrap(), "alpha"),
        vec!["a".to_owned()]
    );

    // A real persisted FENCING recovery record closes new reader admission
    // before any QPUB or Core work, while the old exact pin remains usable.
    let recovery_path = quervant_distributed::catalog::store::recovery_key(rig.shard());
    let original_recovery = rig
        .cluster
        .root()
        .try_exact(&recovery_path)
        .await
        .expect("raw recovery read")
        .expect("fixture recovery record")
        .value;
    let fencing_operation =
        quervant_distributed::publication::RecoveryOperationId::from_source(recovery(1)).unwrap();
    let fencing = crate::catalog::codec::RecoveryControl::operational(
        rig.shard(),
        crate::catalog::codec::PHASE_FENCING,
        *fencing_operation.as_bytes(),
    )
    .expect("fencing recovery record")
    .encode()
    .expect("encoded fencing record");
    rig.cluster
        .root()
        .try_put(&recovery_path, &fencing)
        .await
        .expect("raw recovery replacement");
    let observed = rig
        .cluster
        .root()
        .try_exact(&recovery_path)
        .await
        .expect("raw recovery reread")
        .expect("replaced recovery record");
    assert_eq!(observed.value, fencing, "the exact FENCING bytes persist");
    rig.reader.reset();
    let opens = rig.lifecycle.core_opens();
    assert_eq!(
        rig.reconcile(assignment)
            .await
            .expect_err("closed recovery domain"),
        ReaderError::Recovering
    );
    assert_eq!(
        rig.reader.get_keys().len(),
        0,
        "the closed gate performed no QPUB GET"
    );
    assert_eq!(
        rig.lifecycle.core_opens(),
        opens,
        "the closed gate performed no Core open"
    );
    assert_ne!(
        rig.lifecycle.status(assignment).observation,
        ReaderObservation::Ready
    );
    assert_eq!(
        query(pin.snapshot().unwrap(), "alpha"),
        vec!["a".to_owned()]
    );
    // Restore the exact original gate for the rest of the case.
    rig.cluster
        .root()
        .try_put(&recovery_path, &original_recovery)
        .await
        .expect("raw recovery restore");
    assert_eq!(
        rig.cluster
            .root()
            .try_exact(&recovery_path)
            .await
            .expect("raw recovery verify")
            .expect("restored recovery record")
            .value,
        original_recovery
    );

    // Restore, then revoke the durable incarnation enrolment: new pins are
    // refused while the existing exact pin still exposes its old data.
    rig.put_pointer(&pointer);
    rig.revoke_enrollment().await;
    assert_eq!(
        rig.pin(assignment).await.expect_err("lost enrolment"),
        ReaderError::EnrollmentUnavailable
    );
    assert_eq!(
        query(pin.snapshot().unwrap(), "alpha"),
        vec!["a".to_owned()]
    );

    // Drain cannot report Released before the exact assignment is released.
    let drain = rig.lifecycle.begin_drain();
    assert!(matches!(drain, super::DrainOutcome::Pending { .. }));
    assert_ne!(
        rig.lifecycle.status(assignment).observation,
        ReaderObservation::Released
    );
    drop(pin);
    let _ = rig.lifecycle.retry_cleanup(assignment);
    rig.lifecycle.shutdown();
    wait_records_gone(&rig).await;
    assert_eq!(
        rig.lifecycle.status(assignment).observation,
        ReaderObservation::Released
    );

    rig.finish().await;
}

// ---------------------------------------------------------------------------
// R05b — approved two-slot overlap with two physical private workspaces.
// ---------------------------------------------------------------------------

#[tokio::test]
#[ignore = "requires owned three-member etcd and pinned RustFS; run tests/distributed/run-publication.sh"]
async fn reader_real_r05b_two_slot_overlap_and_private_parents() {
    let mut rig = RealReaderRig::start_with("d05c-r05b", 2, 2, 2).await;
    let assignment = rig.assignment();
    rig.open_committed("a", "alpha").await;
    assert_eq!(
        rig.reconcile(assignment).await.expect("first open"),
        ReaderObservation::Ready
    );
    let old_pin = rig.pin(assignment).await.expect("old pin");
    assert_eq!(
        query(old_pin.snapshot().unwrap(), "alpha"),
        vec!["a".to_owned()]
    );
    assert_eq!(workspace_entries(&rig.workspace), 1);

    rig.open_next("b", "beta", 0xa6).await;
    assert_eq!(
        rig.reconcile(assignment)
            .await
            .expect("overlapped successor"),
        ReaderObservation::Ready
    );
    assert_eq!(rig.lifecycle.core_opens(), 2, "one overlapped Core open");

    // Both physical readers, both independent charges and both private parents
    // coexist while the predecessor PIT is still pinned.
    let snapshot = rig.lifecycle.owner().snapshot();
    assert_eq!(snapshot.held.reader_slots(), 2);
    assert!(snapshot.peak.reader_slots() >= 2);
    assert!(snapshot.held.workspace_mib() >= 2 * 3 * 512);
    assert!(snapshot.peak.workspace_mib() >= 2 * 3 * 512);
    assert_eq!(workspace_entries(&rig.workspace), 2);
    assert_eq!(
        query(old_pin.snapshot().unwrap(), "alpha"),
        vec!["a".to_owned()]
    );

    // Releasing the predecessor returns exactly its own charge and parent.
    drop(old_pin);
    wait_held_readers(&rig, 1).await;
    assert_eq!(workspace_entries(&rig.workspace), 1);
    let new_pin = rig.pin(assignment).await.expect("successor pin");
    assert_eq!(
        query(new_pin.snapshot().unwrap(), "beta"),
        vec!["b".to_owned()]
    );
    assert_eq!(workspace_entries(&rig.workspace), 1);
    drop(new_pin);

    rig.lifecycle.shutdown();
    wait_records_gone(&rig).await;
    assert_eq!(
        workspace_entries(&rig.workspace),
        0,
        "every exact private parent was verified removed"
    );
    assert!(!rig.lifecycle.owner().snapshot().cleanup_pending);
    assert_eq!(rig.reader.deletes.load(Ordering::SeqCst), 0);

    rig.finish().await;
}
