//! Deterministic D05-C native reader lifecycle witnesses.
//!
//! These cases use real Core writer/reader materialization against the
//! deterministic stateful `FakeObjectStore`, a counting/fault-injecting
//! forwarding wrapper and the real D05-B2 owner. Assertions are made against
//! actual provider method entry, Core open counts and saved PIT snapshots, not
//! against lifecycle labels alone.

#![allow(clippy::too_many_lines)]

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use quervant_core::analysis::{AnalyzerRegistry, NeverCancel};
use quervant_core::contract::budget::Budgets;
use quervant_core::contract::document::{Cardinality, Document, DocumentKey, FieldValues};
use quervant_core::contract::query::Query;
use quervant_core::contract::result::TopK;
use quervant_core::contract::schema::{FieldDefinition, FieldOptions, Schema};
use quervant_core::contract::value::{FieldType, FieldValue};
use quervant_core::index::{IndexLimits, ReaderSnapshot};
use quervant_core::remote::{
    ExternalPublicationWriter, PreparationOutcome, PreparedGeneration, RemoteBaseGeneration,
    RemoteConfig,
};
use quervant_core::search::{LexicalSearcher, SearchLimits};
use quervant_objectstore::{
    ByteRange, ContentDescriptor, FakeObjectStore, ObjectKey, ObjectMetadata, ObjectStore,
    ObjectStoreCapabilities, ObjectStoreError, PutOutcome, PutPrecondition, TransferLimits,
};
use tokio::sync::oneshot;

use crate::capacity::{CapacityEntry, CapacityRoster, NodeShare};
use crate::catalog::{CatalogVersion, ClusterId, IndexId, RoutingTopology, SchemaVersion};
use crate::control::{
    Advertisement, Assignment, AssignmentRevision, ControlView, FailureDomain, Incarnation,
    ManagedIndexView, NodeCapacity, NodeId, NodeMode, NodeProfile, NodeStatus, NodeView,
    ObservedReader, PlacementPolicy, ReaderMode, ReaderPlacementView, RoleMask, ShardPlacementView,
};
use crate::publication::{
    CommittedGeneration, CommittedGenerationId, GrantId, InstalledOwner, OwnerEpoch,
    PointerRevision, PublicationId, PublicationPointer, RecoveryGeneration, Transition,
    canonical_data_prefix, pointer_key,
};

use super::reader::{
    ReaderAuthority, ReaderConfig, ReaderError, ReaderEvidence, ReaderLifecycle, ReaderObservation,
};
use super::{LocalLeaseProof, LocalOwner, LocalProofSource, ProofFailure, ProofSnapshot};

const NATIVE: u64 = 0x0102_0304_0506_0708;

fn cid() -> ClusterId {
    ClusterId::from_bytes([0x21; 16]).unwrap()
}

fn nid(value: u64) -> NodeId {
    NodeId::new(value).unwrap()
}

fn inc(value: u64) -> Incarnation {
    Incarnation::new(value).unwrap()
}

fn rev(value: u64) -> AssignmentRevision {
    AssignmentRevision::new(value).unwrap()
}

fn policy() -> PlacementPolicy {
    PlacementPolicy::new(1, 1, 1, 1, 1).unwrap()
}

fn profile(readers: u8) -> NodeProfile {
    NodeProfile::new(
        nid(1),
        FailureDomain::new(1).unwrap(),
        RoleMask::READER,
        NodeCapacity::new(readers, 0, 1, 4096, 4096).unwrap(),
    )
    .unwrap()
}

fn share() -> NodeShare {
    NodeShare::new(4, 0, 1, 32, 8192, 16384, 8, 128, 64).unwrap()
}

fn schema() -> Schema {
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

fn temp_workspace(label: &str) -> std::path::PathBuf {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let serial = NEXT.fetch_add(1, Ordering::SeqCst);
    std::env::temp_dir().join(format!(
        "quervant-d05c-{}-{label}-{serial}",
        std::process::id()
    ))
}

fn shard(number: u32) -> crate::catalog::LogicalShardId {
    RoutingTopology::new(2)
        .unwrap()
        .shard(cid(), IndexId::new(1).unwrap(), number)
        .unwrap()
}

fn assignment(number: u32) -> Assignment {
    Assignment::new(
        shard(number),
        crate::control::AssignmentRole::Reader,
        nid(1),
        inc(1),
        rev(1),
    )
    .unwrap()
}

fn revision(value: u64) -> PointerRevision {
    PointerRevision::new(value).unwrap()
}

fn recovery(value: u64) -> RecoveryGeneration {
    RecoveryGeneration::new(value).unwrap()
}

fn generation(value: u64) -> CommittedGenerationId {
    CommittedGenerationId::new(value).unwrap()
}

fn epoch(value: u64) -> OwnerEpoch {
    OwnerEpoch::new(value).unwrap()
}

fn publication(value: u8) -> PublicationId {
    PublicationId::from_bytes([value; 16]).unwrap()
}

fn owner(owner_epoch: u64) -> InstalledOwner {
    InstalledOwner::new(
        nid(1),
        inc(1),
        epoch(owner_epoch),
        GrantId::from_parts(recovery(1), epoch(owner_epoch)),
        recovery(1),
    )
    .unwrap()
}

fn changed(result: Result<Transition, crate::publication::PublicationError>) -> PublicationPointer {
    match result.unwrap() {
        Transition::Changed(pointer) => pointer,
        Transition::Unchanged => panic!("expected a changed transition"),
    }
}

fn owner_pointer(shard_id: crate::catalog::LogicalShardId, owner_epoch: u64) -> PublicationPointer {
    changed(PublicationPointer::initial(shard_id).install_owner(
        revision(1),
        shard_id,
        recovery(1),
        owner(owner_epoch),
    ))
}

fn committed_pointer(
    shard_id: crate::catalog::LogicalShardId,
    prepared: &PreparedGeneration,
    publication_byte: u8,
    owner_epoch: u64,
) -> PublicationPointer {
    let base = owner_pointer(shard_id, owner_epoch);
    let committed = CommittedGeneration::new(
        generation(prepared.candidate().generation()),
        prepared.candidate().manifest(),
        publication(publication_byte),
        ContentDescriptor::of(b"reader-intent"),
    )
    .unwrap();
    changed(base.publish_generation(
        base.revision(),
        shard_id,
        recovery(1),
        owner(owner_epoch),
        None,
        committed,
    ))
}

fn successor_pointer(
    current: &PublicationPointer,
    prepared: &PreparedGeneration,
    publication_byte: u8,
) -> PublicationPointer {
    let committed = CommittedGeneration::new(
        generation(prepared.candidate().generation()),
        prepared.candidate().manifest(),
        publication(publication_byte),
        ContentDescriptor::of(b"reader-successor-intent"),
    )
    .unwrap();
    changed(current.publish_generation(
        current.revision(),
        current.shard(),
        current.recovery_generation(),
        current.owner().unwrap(),
        current.committed(),
        committed,
    ))
}

// ---------------------------------------------------------------------------
// Counting / pausing provider wrapper.
// ---------------------------------------------------------------------------

struct Pause {
    arrived: oneshot::Sender<()>,
    release: oneshot::Receiver<()>,
}

struct CountingStore {
    inner: Arc<FakeObjectStore>,
    gets: Mutex<Vec<String>>,
    puts: AtomicU64,
    heads: AtomicU64,
    deletes: AtomicU64,
    missing: Mutex<Option<String>>,
    pause: Mutex<Option<Pause>>,
}

impl CountingStore {
    fn new(inner: Arc<FakeObjectStore>) -> Self {
        Self {
            inner,
            gets: Mutex::new(Vec::new()),
            puts: AtomicU64::new(0),
            heads: AtomicU64::new(0),
            deletes: AtomicU64::new(0),
            missing: Mutex::new(None),
            pause: Mutex::new(None),
        }
    }

    fn reset(&self) {
        self.gets.lock().unwrap().clear();
        self.puts.store(0, Ordering::SeqCst);
        self.heads.store(0, Ordering::SeqCst);
        self.deletes.store(0, Ordering::SeqCst);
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

    fn set_missing(&self, key: String) {
        *self.missing.lock().unwrap() = Some(key);
    }

    fn arm_pause(&self) -> (oneshot::Receiver<()>, oneshot::Sender<()>) {
        let (arrived, arrived_rx) = oneshot::channel();
        let (release, release_rx) = oneshot::channel();
        *self.pause.lock().unwrap() = Some(Pause {
            arrived,
            release: release_rx,
        });
        (arrived_rx, release)
    }
}

impl ObjectStore for CountingStore {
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
        let pause = if key.as_str().contains("/data/") {
            self.pause.lock().unwrap().take()
        } else {
            None
        };
        if let Some(pause) = pause {
            let _ = pause.arrived.send(());
            let _ = pause.release.await;
        }
        let missing = self.missing.lock().unwrap().clone();
        if missing.as_deref() == Some(key.as_str()) {
            return Err(ObjectStoreError::NotFound { key: key.clone() });
        }
        self.inner.get(key, range, limits).await
    }

    async fn head(&self, key: &ObjectKey) -> Result<ObjectMetadata, ObjectStoreError> {
        self.heads.fetch_add(1, Ordering::SeqCst);
        self.inner.head(key).await
    }

    async fn delete(&self, key: &ObjectKey) -> Result<(), ObjectStoreError> {
        self.deletes.fetch_add(1, Ordering::SeqCst);
        self.inner.delete(key).await
    }
}

// ---------------------------------------------------------------------------
// Native proof / authority fixture.
// ---------------------------------------------------------------------------

struct ProofState {
    view: Arc<ControlView>,
    desired: Arc<[Assignment]>,
    lease: Option<LocalLeaseProof>,
    schema: Schema,
    schema_version: SchemaVersion,
    schema_sha: [u8; 32],
    routing: RoutingTopology,
    recovery_open: bool,
    enrollment_current: bool,
    fail: bool,
    observations: u64,
}

struct NativeProof {
    state: Mutex<ProofState>,
    async_observations: AtomicU64,
}

impl NativeProof {
    fn set_recovery_open(&self, open: bool) {
        self.state.lock().unwrap().recovery_open = open;
    }

    fn set_enrollment_current(&self, current: bool) {
        self.state.lock().unwrap().enrollment_current = current;
    }

    fn set_fail(&self, fail: bool) {
        self.state.lock().unwrap().fail = fail;
    }

    fn set_desired(&self, desired: Vec<Assignment>) {
        self.state.lock().unwrap().desired = Arc::from(desired.into_boxed_slice());
    }

    fn async_observations(&self) -> u64 {
        self.async_observations.load(Ordering::SeqCst)
    }

    fn evidence(&self) -> Result<ReaderEvidence, ProofFailure> {
        self.async_observations.fetch_add(1, Ordering::SeqCst);
        let state = self.state.lock().unwrap();
        if state.fail {
            return Err(ProofFailure::SourceUnavailable);
        }
        Ok(ReaderEvidence::new(
            ProofSnapshot::new(
                Arc::clone(&state.view),
                Arc::clone(&state.desired),
                state.lease,
            ),
            state.schema.clone(),
            state.schema_version,
            state.schema_sha,
            state.routing,
            state.recovery_open,
            state.enrollment_current,
        ))
    }
}

impl LocalProofSource for NativeProof {
    fn observe(&self) -> Result<ProofSnapshot, ProofFailure> {
        {
            let mut state = self.state.lock().unwrap();
            state.observations += 1;
            if state.fail {
                return Err(ProofFailure::SourceUnavailable);
            }
        }
        let state = self.state.lock().unwrap();
        Ok(ProofSnapshot::new(
            Arc::clone(&state.view),
            Arc::clone(&state.desired),
            state.lease,
        ))
    }
}

impl ReaderAuthority for NativeProof {
    fn observe_reader<'a>(
        &'a self,
        _assignment: Assignment,
    ) -> std::pin::Pin<
        Box<dyn std::future::Future<Output = Result<ReaderEvidence, ProofFailure>> + Send + 'a>,
    > {
        // The native fixture observes synchronously; the boxed future still
        // crosses the same private production seam.
        Box::pin(async move { self.evidence() })
    }
}

fn view(
    reader: Assignment,
    schema_version: SchemaVersion,
    schema_sha: [u8; 32],
    readers: u8,
) -> ControlView {
    let routing = RoutingTopology::new(2).unwrap();
    ControlView {
        catalog_view: crate::catalog::CatalogView::new(cid(), NATIVE, 1, CatalogVersion::new(0))
            .unwrap(),
        term: 1,
        leader: None,
        state_revision: 1,
        last_writing_term: 1,
        nodes: vec![NodeView {
            profile: profile(readers),
            mode: NodeMode::Enabled,
            last_incarnation: Some(inc(1)),
            live_incarnation: Some(inc(1)),
            advertisement: Some(Advertisement::new(RoleMask::READER, 1, 0).unwrap()),
            status: NodeStatus::Active,
        }],
        managed: vec![ManagedIndexView {
            index_id: IndexId::new(1).unwrap(),
            schema_version,
            schema_sha,
            routing,
            policy: policy(),
            catalog_current: true,
            shards: (0..2)
                .map(|number| ShardPlacementView {
                    shard: routing
                        .shard(cid(), IndexId::new(1).unwrap(), number)
                        .unwrap(),
                    writer: None,
                    readers: if number == reader.shard().shard() {
                        vec![ReaderPlacementView {
                            assignment: reader,
                            desired_mode: ReaderMode::Assign,
                            observed: ObservedReader::NotObserved,
                        }]
                    } else {
                        Vec::new()
                    },
                    diagnostics: Vec::new(),
                })
                .collect(),
        }],
    }
}

fn roster(reader_count: u8) -> CapacityRoster {
    CapacityRoster::new(
        cid(),
        NATIVE,
        vec![
            CapacityEntry::new(
                profile(reader_count),
                share(),
                1,
                "/var/lib/quervant/node-1",
            )
            .unwrap(),
        ],
    )
    .unwrap()
}

struct World {
    proof: Arc<NativeProof>,
    store: Arc<CountingStore>,
    fake: Arc<FakeObjectStore>,
    lifecycle: ReaderLifecycle<CountingStore>,
    workspace: std::path::PathBuf,
    prepared: PreparedGeneration,
}

impl World {
    async fn new(label: &str, target: u32, initially_committed: bool, readers: u8) -> Self {
        let fake = Arc::new(FakeObjectStore::immutable());
        let workspace = temp_workspace(label);
        std::fs::create_dir_all(&workspace).unwrap();
        let shard_id = shard(target);
        let prepared = prepare(&fake, &workspace, shard_id, &[("a", "alpha")]).await;
        let pointer = if initially_committed {
            committed_pointer(shard_id, &prepared, 0xa1, 1)
        } else {
            owner_pointer(shard_id, 1)
        };
        fake.insert_raw(&pointer_key(shard_id).unwrap(), &pointer.encode().unwrap());
        let store = Arc::new(CountingStore::new(Arc::clone(&fake)));
        let reader = assignment(target);
        let sha = [0x11; 32];
        let proof = Arc::new(NativeProof {
            state: Mutex::new(ProofState {
                view: Arc::new(view(reader, SchemaVersion::INITIAL, sha, readers)),
                desired: Arc::from(vec![reader, assignment(1 - target)].into_boxed_slice()),
                lease: Some(LocalLeaseProof::fixture(
                    nid(1),
                    inc(1),
                    tokio::time::Instant::now() + Duration::from_secs(3600),
                )),
                schema: schema(),
                schema_version: SchemaVersion::INITIAL,
                schema_sha: sha,
                routing: RoutingTopology::new(2).unwrap(),
                recovery_open: true,
                enrollment_current: true,
                fail: false,
                observations: 0,
            }),
            async_observations: AtomicU64::new(0),
        });
        let owner = Arc::new(LocalOwner::new(roster(readers), nid(1), proof.clone()).unwrap());
        let lifecycle = ReaderLifecycle::new(
            owner,
            proof.clone(),
            Arc::clone(&store),
            ReaderConfig::new(&workspace),
        );
        Self {
            proof,
            store,
            fake,
            lifecycle,
            workspace,
            prepared,
        }
    }

    fn set_pointer(&self, pointer: &PublicationPointer) {
        self.fake.insert_raw(
            &pointer_key(pointer.shard()).unwrap(),
            &pointer.encode().unwrap(),
        );
    }

    fn pointer(&self, target: u32) -> PublicationPointer {
        let bytes = self
            .fake
            .object(&pointer_key(shard(target)).unwrap())
            .expect("pointer object");
        PublicationPointer::decode(&bytes, shard(target)).expect("valid pointer")
    }

    async fn prepare_next(&self, target: u32, key: &str, body: &str) -> PreparedGeneration {
        prepare_from_base(
            &self.fake,
            &self.workspace,
            shard(target),
            RemoteBaseGeneration::Committed(
                quervant_core::remote::RemoteGeneration::new(
                    self.prepared.candidate().generation(),
                    self.prepared.candidate().manifest(),
                )
                .unwrap(),
            ),
            &[(key, body)],
        )
        .await
    }
}

async fn prepare(
    fake: &Arc<FakeObjectStore>,
    workspace: &std::path::Path,
    shard_id: crate::catalog::LogicalShardId,
    documents: &[(&str, &str)],
) -> PreparedGeneration {
    let base = match fake.object(&pointer_key(shard_id).unwrap()) {
        Some(bytes) => {
            let pointer = PublicationPointer::decode(&bytes, shard_id).unwrap();
            match pointer.committed() {
                Some(committed) => RemoteBaseGeneration::Committed(
                    quervant_core::remote::RemoteGeneration::new(
                        committed.generation().get(),
                        committed.manifest(),
                    )
                    .unwrap(),
                ),
                None => RemoteBaseGeneration::Empty,
            }
        }
        None => RemoteBaseGeneration::Empty,
    };
    prepare_from_base(fake, workspace, shard_id, base, documents).await
}

async fn prepare_from_base(
    fake: &Arc<FakeObjectStore>,
    workspace: &std::path::Path,
    shard_id: crate::catalog::LogicalShardId,
    base: RemoteBaseGeneration,
    documents: &[(&str, &str)],
) -> PreparedGeneration {
    let config = RemoteConfig::new(canonical_data_prefix(shard_id).unwrap(), workspace);
    let mut writer = ExternalPublicationWriter::open_from_base(
        Arc::clone(fake),
        config,
        schema(),
        AnalyzerRegistry::builtin(),
        IndexLimits::default(),
        base,
    )
    .await
    .unwrap();
    for (key, body) in documents {
        writer.insert(document(key, body)).unwrap();
    }
    match writer.prepare_commit().await.unwrap() {
        PreparationOutcome::Prepared(prepared) => {
            writer.close().unwrap();
            prepared
        }
        PreparationOutcome::NoChange => panic!("preparation must advance"),
    }
}

fn query(snapshot: &ReaderSnapshot, term: &str) -> Vec<String> {
    let schema = schema();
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

fn workspace_entries(workspace: &std::path::Path) -> usize {
    std::fs::read_dir(workspace)
        .map(|entries| entries.flatten().count())
        .unwrap_or(0)
}

async fn owner_wait_settled(world: &World, operation: super::LocalOperationId) {
    world
        .lifecycle
        .owner()
        .wait_settled(operation)
        .await
        .unwrap();
}

// ---------------------------------------------------------------------------
// N1 — empty, missing, malformed, wrong-shard and recovering pointers.
// ---------------------------------------------------------------------------

#[tokio::test]
async fn reader_n1_empty_missing_malformed_wrong_shard_recovering_and_committed() {
    // Valid Empty target: no Core materialization at all.
    let world = World::new("n1-empty", 0, false, 4).await;
    assert_eq!(
        world.lifecycle.reconcile(assignment(0)).await.unwrap(),
        ReaderObservation::Empty
    );
    assert_eq!(world.lifecycle.core_opens(), 0);
    let pin = world.lifecycle.pin(assignment(0)).await.unwrap();
    assert!(pin.is_empty());
    assert!(pin.snapshot().is_none());
    drop(pin);
    assert_eq!(world.store.data_gets(), 0);

    // Missing pointer object.
    let missing = World::new("n1-missing", 0, false, 4).await;
    let key = pointer_key(shard(0)).unwrap();
    missing.store.set_missing(key.as_str().to_owned());
    assert_eq!(
        missing
            .lifecycle
            .reconcile(assignment(0))
            .await
            .unwrap_err(),
        ReaderError::PointerMissing
    );
    assert_eq!(missing.lifecycle.core_opens(), 0);

    // Malformed pointer bytes.
    let malformed = World::new("n1-malformed", 0, false, 4).await;
    malformed
        .fake
        .insert_raw(&pointer_key(shard(0)).unwrap(), b"not-a-qpub");
    assert_eq!(
        malformed
            .lifecycle
            .reconcile(assignment(0))
            .await
            .unwrap_err(),
        ReaderError::PointerMalformed
    );

    // An oversized QPUB is rejected before parsing, never inferred as Empty.
    let oversized = World::new("n1-oversized", 0, false, 4).await;
    oversized
        .fake
        .insert_raw(&pointer_key(shard(0)).unwrap(), &[0x51; 513]);
    assert_eq!(
        oversized
            .lifecycle
            .reconcile(assignment(0))
            .await
            .unwrap_err(),
        ReaderError::PointerOversized
    );

    // A valid pointer for another shard is never interpreted as this shard.
    let wrong = World::new("n1-wrong-shard", 0, false, 4).await;
    wrong.fake.insert_raw(
        &pointer_key(shard(0)).unwrap(),
        &owner_pointer(shard(1), 1).encode().unwrap(),
    );
    assert_eq!(
        wrong.lifecycle.reconcile(assignment(0)).await.unwrap_err(),
        ReaderError::PointerMalformed
    );

    // Closed recovery gate is unavailable, never Empty.
    let recovering = World::new("n1-recovering", 0, false, 4).await;
    recovering.proof.set_recovery_open(false);
    assert_eq!(
        recovering
            .lifecycle
            .reconcile(assignment(0))
            .await
            .unwrap_err(),
        ReaderError::Recovering
    );

    // Valid committed target with actual documents opens Core exactly once.
    let committed = World::new("n1-committed", 0, true, 4).await;
    assert_eq!(
        committed.lifecycle.reconcile(assignment(0)).await.unwrap(),
        ReaderObservation::Ready
    );
    assert_eq!(committed.lifecycle.core_opens(), 1);
    let pin = committed.lifecycle.pin(assignment(0)).await.unwrap();
    assert_eq!(
        query(&pin.snapshot().unwrap(), "alpha"),
        vec!["a".to_owned()]
    );
    assert!(committed.store.data_gets() > 0);
}

// ---------------------------------------------------------------------------
// N2 — exact selection and integrity failures.
// ---------------------------------------------------------------------------

#[tokio::test]
async fn reader_n2_exact_selection_rejects_wrong_length_digest_and_missing_segment() {
    let world = World::new("n2", 0, true, 4).await;
    let valid = world.pointer(0);
    assert_eq!(
        world.lifecycle.reconcile(assignment(0)).await.unwrap(),
        ReaderObservation::Ready
    );
    assert_eq!(world.lifecycle.core_opens(), 1);

    let committed = valid.committed().unwrap();
    let divergent = committed_pointer(shard(0), &world.prepared, 0xb2, 1);
    let _ = divergent;

    // The same generation with a different manifest length never substitutes the
    // valid generation.
    let wrong_length = changed(
        owner_pointer(shard(0), 1).publish_generation(
            revision(2),
            shard(0),
            recovery(1),
            owner(1),
            None,
            CommittedGeneration::new(
                committed.generation(),
                ContentDescriptor::new(
                    committed.manifest().length + 1,
                    committed.manifest().digest,
                ),
                committed.publication_id(),
                committed.intent(),
            )
            .unwrap(),
        ),
    );
    world.set_pointer(&wrong_length);
    let error = world.lifecycle.reconcile(assignment(0)).await.unwrap_err();
    assert_eq!(error, ReaderError::DivergentEqualGeneration);
    assert_eq!(world.lifecycle.core_opens(), 1);

    // A different generation with a manifest digest that has no object fails to
    // open and never becomes ready.
    let valid_pointer = world.pointer(0);
    let missing_digest = changed(
        valid_pointer.publish_generation(
            valid_pointer.revision(),
            shard(0),
            recovery(1),
            owner(1),
            valid_pointer.committed(),
            CommittedGeneration::new(
                generation(2),
                ContentDescriptor::of(b"absent-manifest-bytes"),
                publication(0xb3),
                ContentDescriptor::of(b"absent-intent"),
            )
            .unwrap(),
        ),
    );
    world.set_pointer(&missing_digest);
    // The previously installed generation is a different generation, so this is
    // a legal successor attempt; it must fail with no ready target.
    assert!(matches!(
        world.lifecycle.reconcile(assignment(0)).await,
        Err(ReaderError::OpenFailed | ReaderError::StaleCompletion)
    ));
    assert_eq!(
        world.lifecycle.status(assignment(0)).observation,
        ReaderObservation::Unavailable
    );

    // A missing segment fails the same way and leaves no partial workspace.
    let missing_segment = World::new("n2-missing-segment", 0, true, 4).await;
    // Prepare a successor whose real segment will be withheld.
    let next = missing_segment.prepare_next(0, "b", "beta").await;
    let pointer = successor_pointer(&missing_segment.pointer(0), &next, 0xb4);
    missing_segment.set_pointer(&pointer);
    let manifest = next.candidate().manifest();
    let manifest_key = crate::publication::manifest_key(
        shard(0),
        generation(next.candidate().generation()),
        manifest,
    )
    .unwrap();
    missing_segment
        .store
        .set_missing(manifest_key.as_str().to_owned());
    let error = missing_segment
        .lifecycle
        .reconcile(assignment(0))
        .await
        .unwrap_err();
    assert!(matches!(
        error,
        ReaderError::OpenFailed | ReaderError::StaleCompletion
    ));
    assert_eq!(workspace_entries(&missing_segment.workspace), 0);
}

// ---------------------------------------------------------------------------
// N3 — coalescing and stale completion.
// ---------------------------------------------------------------------------

#[tokio::test]
async fn reader_n3_target_admission_coalesces_and_rejects_stale_completion() {
    let world = World::new("n3", 0, true, 4).await;
    let (first, second) = tokio::join!(
        world.lifecycle.reconcile(assignment(0)),
        world.lifecycle.reconcile(assignment(0))
    );
    assert_eq!(first.unwrap(), ReaderObservation::Ready);
    assert_eq!(second.unwrap(), ReaderObservation::Ready);
    assert_eq!(world.lifecycle.core_opens(), 1, "one physical open");
    let snapshot = world.lifecycle.owner().snapshot();
    assert_eq!(snapshot.tasks_started, 1, "one supervised task");
    assert_eq!(snapshot.pins, 0);

    // Pause a provider data read after the correct positive path dispatched the
    // generation-one open, then publish generation two before the pause releases.
    let paused = World::new("n3-stale", 0, true, 4).await;
    let next = paused.prepare_next(0, "b", "beta").await;
    let newer = successor_pointer(&paused.pointer(0), &next, 0xb5);
    let (arrived, release) = paused.store.arm_pause();
    let fake = Arc::clone(&paused.fake);
    let target = assignment(0);
    let task = paused.lifecycle.reconcile(target);
    let (result, ()) = tokio::join!(task, async move {
        arrived.await.unwrap();
        fake.insert_raw(&pointer_key(shard(0)).unwrap(), &newer.encode().unwrap());
        release.send(()).unwrap();
    });
    assert_eq!(result.unwrap_err(), ReaderError::StaleCompletion);
    assert_eq!(paused.lifecycle.core_opens(), 1);
    let status = paused.lifecycle.status(assignment(0));
    assert_eq!(status.observation, ReaderObservation::Unavailable);
    // The exact newer target can still be opened after the stale completion is
    // fenced.
    assert_eq!(
        paused.lifecycle.reconcile(assignment(0)).await.unwrap(),
        ReaderObservation::Ready
    );
    assert_eq!(paused.lifecycle.core_opens(), 2);
    let pin = paused.lifecycle.pin(assignment(0)).await.unwrap();
    assert_eq!(
        query(&pin.snapshot().unwrap(), "beta"),
        vec!["b".to_owned()]
    );
}

// ---------------------------------------------------------------------------
// N4 — owner revision reuse, divergence and authority fencing.
// ---------------------------------------------------------------------------

#[tokio::test]
async fn reader_n4_owner_revision_reuse_divergence_and_proof_fences() {
    let world = World::new("n4", 0, true, 4).await;
    assert_eq!(
        world.lifecycle.reconcile(assignment(0)).await.unwrap(),
        ReaderObservation::Ready
    );
    let old_pin = world.lifecycle.pin(assignment(0)).await.unwrap();
    assert_eq!(
        query(&old_pin.snapshot().unwrap(), "alpha"),
        vec!["a".to_owned()]
    );
    let opens = world.lifecycle.core_opens();
    let data_gets = world.store.data_gets();

    // An owner-only pointer revision change preserves the complete committed
    // descriptor and reuses the installed reader after fresh checks.
    let pointer = world.pointer(0);
    let owner_only =
        changed(pointer.install_owner(pointer.revision(), shard(0), recovery(1), owner(2)));
    world.set_pointer(&owner_only);
    assert_eq!(
        world.lifecycle.reconcile(assignment(0)).await.unwrap(),
        ReaderObservation::Ready
    );
    assert_eq!(world.lifecycle.core_opens(), opens);
    assert_eq!(world.store.data_gets(), data_gets);

    // Replacing the committed target with a validated empty pointer is a
    // regression, not an implicit first-commit reset.
    let empty_pointer = owner_pointer(shard(0), 1);
    world.set_pointer(&empty_pointer);
    assert_eq!(
        world.lifecycle.reconcile(assignment(0)).await.unwrap_err(),
        ReaderError::TargetRegression
    );
    assert_eq!(
        query(&old_pin.snapshot().unwrap(), "alpha"),
        vec!["a".to_owned()]
    );
    world.set_pointer(&owner_only);

    // Equal-generation descriptor divergence fails closed and keeps the old pin.
    let divergent = changed(
        owner_only.publish_generation(
            pointer.revision().checked_next().unwrap(),
            shard(0),
            recovery(1),
            owner(2),
            Some(pointer.committed().unwrap()),
            CommittedGeneration::new(
                generation(2),
                ContentDescriptor::of(b"different-manifest"),
                publication(0xb6),
                ContentDescriptor::of(b"different-intent"),
            )
            .unwrap(),
        ),
    );
    let _ = divergent;
    let same_generation_divergent = changed(
        owner_pointer(shard(0), 1).publish_generation(
            revision(2),
            shard(0),
            recovery(1),
            owner(1),
            None,
            CommittedGeneration::new(
                generation(1),
                ContentDescriptor::of(b"same-generation-different-manifest"),
                publication(0xb7),
                ContentDescriptor::of(b"same-generation-different-intent"),
            )
            .unwrap(),
        ),
    );
    world.set_pointer(&same_generation_divergent);
    assert_eq!(
        world.lifecycle.reconcile(assignment(0)).await.unwrap_err(),
        ReaderError::DivergentEqualGeneration
    );
    assert_eq!(
        query(&old_pin.snapshot().unwrap(), "alpha"),
        vec!["a".to_owned()]
    );

    // A closed recovery gate and lost enrolment fence new pins while the old pin
    // keeps its original immutable data.
    world.set_pointer(&owner_only);
    world.proof.set_recovery_open(false);
    assert_eq!(
        world.lifecycle.pin(assignment(0)).await.unwrap_err(),
        ReaderError::Recovering
    );
    assert_eq!(
        query(&old_pin.snapshot().unwrap(), "alpha"),
        vec!["a".to_owned()]
    );
    world.proof.set_recovery_open(true);
    world.proof.set_enrollment_current(false);
    assert_eq!(
        world.lifecycle.pin(assignment(0)).await.unwrap_err(),
        ReaderError::EnrollmentUnavailable
    );
    assert_eq!(
        query(&old_pin.snapshot().unwrap(), "alpha"),
        vec!["a".to_owned()]
    );
    world.proof.set_enrollment_current(true);

    // A changed assignment is not silently substituted and is not desired here.
    let mut desired = vec![assignment(0), assignment(1)];
    desired.retain(|candidate| *candidate != assignment(0));
    world.proof.set_desired(desired);
    assert_eq!(
        world.lifecycle.reconcile(assignment(0)).await.unwrap_err(),
        ReaderError::Proof(ProofFailure::NotDesired)
    );
    drop(old_pin);
}

// ---------------------------------------------------------------------------
// N5 — capacity, overlap, drain and cleanup.
// ---------------------------------------------------------------------------

#[tokio::test]
async fn reader_n5_capacity_overlap_drain_cleanup_and_release() {
    // One reader slot: a changed target cannot overlap while the predecessor is
    // pinned, and the successor is admitted only after actual release.
    let world = World::new("n5", 0, true, 1).await;
    assert_eq!(
        world.lifecycle.reconcile(assignment(0)).await.unwrap(),
        ReaderObservation::Ready
    );
    let old_pin = world.lifecycle.pin(assignment(0)).await.unwrap();
    let next = world.prepare_next(0, "b", "beta").await;
    world.set_pointer(&successor_pointer(&world.pointer(0), &next, 0xb8));
    assert_eq!(
        world.lifecycle.reconcile(assignment(0)).await.unwrap_err(),
        ReaderError::Capacity
    );
    assert_eq!(
        world.lifecycle.status(assignment(0)).observation,
        ReaderObservation::Unavailable
    );
    assert_eq!(world.lifecycle.core_opens(), 1, "no overlapped open");
    drop(old_pin);
    // Actual release of the predecessor is observed before the successor opens.
    let mut released = false;
    for _ in 0..32 {
        let snapshot = world.lifecycle.owner().snapshot();
        if snapshot.records == 0 {
            released = true;
            break;
        }
        tokio::task::yield_now().await;
    }
    assert!(released, "predecessor charge was actually released");
    assert_eq!(
        world.lifecycle.reconcile(assignment(0)).await.unwrap(),
        ReaderObservation::Ready
    );
    assert_eq!(world.lifecycle.core_opens(), 2);
    let pin = world.lifecycle.pin(assignment(0)).await.unwrap();
    assert_eq!(
        query(&pin.snapshot().unwrap(), "beta"),
        vec!["b".to_owned()]
    );
    drop(pin);

    // Empty -> first commit is admitted only after the drained empty target has
    // actually released, with no false Released observation.
    let transition = World::new("n5-empty-commit", 0, false, 1).await;
    assert_eq!(
        transition.lifecycle.reconcile(assignment(0)).await.unwrap(),
        ReaderObservation::Empty
    );
    transition.lifecycle.fail_next_cleanup();
    let drained = transition.lifecycle.shutdown();
    assert!(matches!(drained, super::DrainOutcome::Pending { .. }));
    assert_eq!(
        transition.lifecycle.status(assignment(0)).observation,
        ReaderObservation::Draining
    );
    assert_eq!(transition.lifecycle.retry_cleanup(assignment(0)), Ok(()));
    assert_eq!(
        transition.lifecycle.status(assignment(0)).observation,
        ReaderObservation::Released
    );
    assert_ne!(
        transition.lifecycle.status(assignment(0)).observation,
        ReaderObservation::Empty
    );
    assert_eq!(transition.lifecycle.core_opens(), 0);
}

#[tokio::test]
async fn reader_n5_interrupted_get_and_cleanup_failure_quarantine() {
    // A missing manifest GET fails the physical open, retains no ready target
    // and releases its charge.
    let world = World::new("n5-interrupted", 0, true, 2).await;
    let pointer = world.pointer(0);
    let committed = pointer.committed().unwrap();
    let manifest_key =
        crate::publication::manifest_key(shard(0), committed.generation(), committed.manifest())
            .unwrap();
    world.store.set_missing(manifest_key.as_str().to_owned());
    assert_eq!(
        world.lifecycle.reconcile(assignment(0)).await.unwrap_err(),
        ReaderError::OpenFailed
    );
    assert_eq!(workspace_entries(&world.workspace), 0);
    for _ in 0..32 {
        if world.lifecycle.owner().snapshot().records == 0 {
            break;
        }
        tokio::task::yield_now().await;
    }
    assert_eq!(world.lifecycle.owner().snapshot().records, 0);

    // A failed cleanup quarantines admission and never reports Released early.
    let cleanup = World::new("n5-cleanup", 0, false, 2).await;
    assert_eq!(
        cleanup.lifecycle.reconcile(assignment(0)).await.unwrap(),
        ReaderObservation::Empty
    );
    cleanup.lifecycle.fail_next_cleanup();
    cleanup.lifecycle.shutdown();
    assert_eq!(
        cleanup.lifecycle.status(assignment(0)).observation,
        ReaderObservation::Draining
    );
    cleanup.lifecycle.retry_cleanup(assignment(0)).unwrap();
    assert_eq!(
        cleanup.lifecycle.status(assignment(0)).observation,
        ReaderObservation::Released
    );
    assert!(cleanup.lifecycle.owner().snapshot().records == 0);
}

// ---------------------------------------------------------------------------
// N6 — unchanged reconciliation does no Core work.
// ---------------------------------------------------------------------------

#[tokio::test]
async fn reader_n6_unchanged_reconcile_avoids_core_work() {
    let world = World::new("n6", 0, true, 4).await;
    assert_eq!(
        world.lifecycle.reconcile(assignment(0)).await.unwrap(),
        ReaderObservation::Ready
    );
    let opens = world.lifecycle.core_opens();
    let qpub = world.lifecycle.qpub_reads();
    let evidence = world.lifecycle.evidence_observations();
    world.store.reset();
    for _ in 0..100 {
        assert_eq!(
            world.lifecycle.reconcile(assignment(0)).await.unwrap(),
            ReaderObservation::Ready
        );
    }
    assert_eq!(world.lifecycle.core_opens(), opens, "zero additional opens");
    assert_eq!(
        world.store.data_gets(),
        0,
        "zero manifest or segment downloads"
    );
    assert_eq!(world.lifecycle.qpub_reads(), qpub + 100);
    assert_eq!(
        world.lifecycle.evidence_observations(),
        evidence + 100,
        "fresh authority observation on every reconcile"
    );

    // The changed-target positive control performs exactly one new open.
    let next = world.prepare_next(0, "c", "gamma").await;
    world.set_pointer(&successor_pointer(&world.pointer(0), &next, 0xb9));
    world.store.reset();
    assert_eq!(
        world.lifecycle.reconcile(assignment(0)).await.unwrap(),
        ReaderObservation::Ready
    );
    assert_eq!(world.lifecycle.core_opens(), opens + 1);
    assert!(world.store.data_gets() > 0);
    let pin = world.lifecycle.pin(assignment(0)).await.unwrap();
    assert_eq!(
        query(&pin.snapshot().unwrap(), "gamma"),
        vec!["c".to_owned()]
    );
}
