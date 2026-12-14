//! Deterministic D05-F native writer lifecycle witnesses.
//!
//! These cases drive the real B2 `LocalOwner` and Core
//! `ExternalPublicationWriter` over the deterministic stateful
//! `FakeObjectStore`, a counting/fault-injecting forwarding wrapper and a
//! controlled NodeAgent evidence fixture. Assertions observe actual provider
//! entry, Core open/upload counts, retained charges, physical workspace parents
//! and independent reader materialization.

#![allow(clippy::too_many_arguments)]
#![allow(clippy::too_many_lines)]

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
use quervant_core::index::{IndexLimits, ReaderSnapshot};
use quervant_core::remote::{
    ExternalGenerationReader, ExternalPublicationWriter, PreparationOutcome, PreparedGeneration,
    RemoteBaseGeneration, RemoteConfig, RemoteGeneration, RemoteTransferConfig,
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
    Advertisement, Assignment, AssignmentRevision, AssignmentRole, ControlView, FailureDomain,
    Incarnation, ManagedIndexView, NodeCapacity, NodeId, NodeMode, NodeProfile, NodeStatus,
    NodeView, PlacementPolicy, RoleMask, ShardPlacementView,
};
use crate::publication::{
    CommittedGeneration, CommittedGenerationId, GrantId, InstalledOwner, OwnerEpoch,
    PointerRevision, PublicationId, PublicationPointer, RecoveryGeneration, Transition,
    WriterGrant, canonical_data_prefix, pointer_key,
};

use super::reader::RecoveryDomain;
use super::writer::{
    GuardedWriterAuthority, LocalWriterTarget, WriterAuthority, WriterConfig, WriterError,
    WriterEvidence, WriterLifecycle, WriterObservation,
};
use super::{
    LocalError, LocalLeaseProof, LocalOwner, LocalProofSource, OpenOutcome, OpenWork, ProofFailure,
    ProofSnapshot,
};

const NATIVE: u64 = 0x0102_0304_0506_0708;
const SCHEMA_SHA: [u8; 32] = [0x11; 32];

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

fn publication(value: u8) -> PublicationId {
    PublicationId::from_bytes([value; 16]).unwrap()
}

fn policy() -> PlacementPolicy {
    PlacementPolicy::new(1, 1, 1, 1, 1).unwrap()
}

fn profile(writer_slots: u8) -> NodeProfile {
    NodeProfile::new(
        nid(1),
        FailureDomain::new(1).unwrap(),
        RoleMask::WRITER,
        NodeCapacity::new(0, writer_slots, 0, 4096, 4096).unwrap(),
    )
    .unwrap()
}

fn share(writer_slots: u64, materializations: u64) -> NodeShare {
    NodeShare::new(
        0,
        writer_slots,
        materializations,
        32,
        4096,
        4096,
        8,
        128,
        64,
    )
    .unwrap()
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

fn temp_workspace(label: &str) -> tempfile::TempDir {
    tempfile::Builder::new()
        .prefix(&format!("quervant-d05f-{label}-"))
        .tempdir()
        .expect("unique writer test workspace")
}

fn shard(number: u32) -> crate::catalog::LogicalShardId {
    RoutingTopology::new(2)
        .unwrap()
        .shard(cid(), IndexId::new(1).unwrap(), number)
        .unwrap()
}

fn assignment_at(number: u32, assignment_rev: u64) -> Assignment {
    Assignment::new(
        shard(number),
        AssignmentRole::WriterIntent,
        nid(1),
        inc(1),
        rev(assignment_rev),
    )
    .unwrap()
}

fn assignment(number: u32) -> Assignment {
    assignment_at(number, 1)
}

fn owner_at(owner_epoch: u64) -> InstalledOwner {
    InstalledOwner::new(
        nid(1),
        inc(1),
        epoch(owner_epoch),
        GrantId::from_parts(recovery(1), epoch(owner_epoch)),
        recovery(1),
    )
    .unwrap()
}

fn grant_at(assignment_rev: u64) -> WriterGrant {
    WriterGrant::new(
        shard(0),
        recovery(1),
        epoch(1),
        GrantId::from_parts(recovery(1), epoch(1)),
        nid(1),
        inc(1),
        rev(assignment_rev),
        SchemaVersion::INITIAL,
        SCHEMA_SHA,
        RoutingTopology::new(2).unwrap(),
    )
    .unwrap()
}

fn changed(result: Result<Transition, crate::publication::PublicationError>) -> PublicationPointer {
    match result.unwrap() {
        Transition::Changed(pointer) => pointer,
        Transition::Unchanged => panic!("expected a changed transition"),
    }
}

fn owner_pointer(
    shard_id: crate::catalog::LogicalShardId,
    owner: InstalledOwner,
) -> PublicationPointer {
    changed(PublicationPointer::initial(shard_id).install_owner(
        revision(1),
        shard_id,
        recovery(1),
        owner,
    ))
}

fn committed_pointer(
    shard_id: crate::catalog::LogicalShardId,
    prepared: &PreparedGeneration,
    publication_byte: u8,
    owner: InstalledOwner,
) -> PublicationPointer {
    let base = owner_pointer(shard_id, owner);
    let committed = CommittedGeneration::new(
        generation(prepared.candidate().generation()),
        prepared.candidate().manifest(),
        publication(publication_byte),
        ContentDescriptor::of(b"writer-intent"),
    )
    .unwrap();
    changed(base.publish_generation(
        base.revision(),
        shard_id,
        recovery(1),
        owner,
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
        ContentDescriptor::of(b"writer-successor-intent"),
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

struct Pause {
    arrived: oneshot::Sender<()>,
    release: oneshot::Receiver<()>,
}

struct CountingStore {
    inner: Arc<FakeObjectStore>,
    gets: Mutex<Vec<String>>,
    admitted: Mutex<Vec<(String, u64)>>,
    puts: AtomicU64,
    heads: AtomicU64,
    deletes: AtomicU64,
    missing: Mutex<Option<String>>,
    pause: Mutex<Option<(String, Pause)>>,
}

impl CountingStore {
    fn new(inner: Arc<FakeObjectStore>) -> Self {
        Self {
            inner,
            gets: Mutex::new(Vec::new()),
            admitted: Mutex::new(Vec::new()),
            puts: AtomicU64::new(0),
            heads: AtomicU64::new(0),
            deletes: AtomicU64::new(0),
            missing: Mutex::new(None),
            pause: Mutex::new(None),
        }
    }

    fn reset(&self) {
        self.gets.lock().unwrap().clear();
        self.admitted.lock().unwrap().clear();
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

    fn qpub_gets(&self) -> u64 {
        self.get_keys()
            .iter()
            .filter(|key| key.contains("/authority/CURRENT"))
            .count() as u64
    }

    fn puts(&self) -> u64 {
        self.puts.load(Ordering::SeqCst)
    }

    fn set_missing(&self, key: String) {
        *self.missing.lock().unwrap() = Some(key);
    }

    fn clear_missing(&self) {
        *self.missing.lock().unwrap() = None;
    }

    fn arm_pause(&self) -> (oneshot::Receiver<()>, oneshot::Sender<()>) {
        self.arm_pause_on("/data/")
    }

    fn arm_pause_on(&self, needle: &str) -> (oneshot::Receiver<()>, oneshot::Sender<()>) {
        let (arrived, arrived_rx) = oneshot::channel();
        let (release, release_rx) = oneshot::channel();
        *self.pause.lock().unwrap() = Some((
            needle.to_owned(),
            Pause {
                arrived,
                release: release_rx,
            },
        ));
        (arrived_rx, release)
    }

    fn admitted_bytes(&self, key: &str) -> Vec<u64> {
        self.admitted
            .lock()
            .unwrap()
            .iter()
            .filter(|(observed, _)| observed == key)
            .map(|(_, bytes)| *bytes)
            .collect()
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
        self.admitted
            .lock()
            .unwrap()
            .push((key.as_str().to_owned(), limits.max_bytes));
        let pause = {
            let mut guard = self.pause.lock().unwrap();
            match guard.as_ref() {
                Some((needle, _)) if key.as_str().contains(needle.as_str()) => {
                    guard.take().map(|(_, pause)| pause)
                }
                _ => None,
            }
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

struct ProofState {
    view: Arc<ControlView>,
    desired: Arc<[Assignment]>,
    lease: Option<LocalLeaseProof>,
    schema: Schema,
    schema_version: SchemaVersion,
    schema_sha: [u8; 32],
    routing: RoutingTopology,
    recovery: Option<RecoveryDomain>,
    enrollment_current: bool,
    grant: Option<WriterGrant>,
    assignment: Assignment,
    fail: bool,
}

struct NativeProof {
    state: Mutex<ProofState>,
    async_observations: AtomicU64,
}

impl NativeProof {
    fn set_recovery(&self, recovery: Option<RecoveryDomain>) {
        self.state.lock().unwrap().recovery = recovery;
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

    fn set_grant(&self, grant: Option<WriterGrant>) {
        self.state.lock().unwrap().grant = grant;
    }

    fn add_writer_assignment(&self, value: Assignment) {
        let mut state = self.state.lock().unwrap();
        let mut view = (*state.view).clone();
        view.managed[0].shards.push(ShardPlacementView {
            shard: value.shard(),
            writer: Some(value),
            readers: Vec::new(),
            diagnostics: Vec::new(),
        });
        state.view = Arc::new(view);
        let mut desired = state.desired.to_vec();
        desired.push(value);
        state.desired = Arc::from(desired.into_boxed_slice());
    }

    fn set_lease(&self, lease: Option<LocalLeaseProof>) {
        self.state.lock().unwrap().lease = lease;
    }

    fn set_binding(
        &self,
        schema_version: SchemaVersion,
        schema_sha: [u8; 32],
        routing: RoutingTopology,
    ) {
        let mut state = self.state.lock().unwrap();
        state.schema_version = schema_version;
        state.schema_sha = schema_sha;
        state.routing = routing;
        let mut view = (*state.view).clone();
        let managed = &mut view.managed[0];
        managed.schema_version = schema_version;
        managed.schema_sha = schema_sha;
        managed.routing = routing;
        state.view = Arc::new(view);
    }

    fn set_assignment_in_view(&self, value: Assignment) {
        let mut state = self.state.lock().unwrap();
        let mut view = (*state.view).clone();
        view.managed[0].shards[0].writer = Some(value);
        state.view = Arc::new(view);
        state.assignment = value;
    }

    fn set_live_incarnation(&self, value: Incarnation) {
        let mut state = self.state.lock().unwrap();
        let mut view = (*state.view).clone();
        view.nodes[0].last_incarnation = Some(value);
        view.nodes[0].live_incarnation = Some(value);
        state.view = Arc::new(view);
    }

    fn async_observations(&self) -> u64 {
        self.async_observations.load(Ordering::SeqCst)
    }

    fn evidence(&self) -> Result<WriterEvidence, ProofFailure> {
        self.async_observations.fetch_add(1, Ordering::SeqCst);
        let state = self.state.lock().unwrap();
        if state.fail {
            return Err(ProofFailure::SourceUnavailable);
        }
        Ok(WriterEvidence::new(
            ProofSnapshot::new(
                Arc::clone(&state.view),
                Arc::clone(&state.desired),
                state.lease,
            ),
            state.schema.clone(),
            state.schema_version,
            state.schema_sha,
            state.routing,
            state.recovery,
            state.enrollment_current,
            state.grant,
            state.assignment,
        ))
    }
}

impl LocalProofSource for NativeProof {
    fn observe(&self) -> Result<ProofSnapshot, ProofFailure> {
        let state = self.state.lock().unwrap();
        if state.fail {
            return Err(ProofFailure::SourceUnavailable);
        }
        Ok(ProofSnapshot::new(
            Arc::clone(&state.view),
            Arc::clone(&state.desired),
            state.lease,
        ))
    }
}

impl WriterAuthority for NativeProof {
    fn observe_writer<'a>(
        &'a self,
        _assignment: Assignment,
    ) -> std::pin::Pin<
        Box<dyn std::future::Future<Output = Result<WriterEvidence, ProofFailure>> + Send + 'a>,
    > {
        Box::pin(async move { self.evidence() })
    }
}

fn view_for(
    assignment: Assignment,
    schema_version: SchemaVersion,
    schema_sha: [u8; 32],
    routing: RoutingTopology,
    writer_slots: u8,
) -> ControlView {
    ControlView {
        catalog_view: crate::catalog::CatalogView::new(cid(), NATIVE, 1, CatalogVersion::new(0))
            .unwrap(),
        term: 1,
        leader: None,
        state_revision: 1,
        last_writing_term: 1,
        nodes: vec![NodeView {
            profile: profile(writer_slots),
            mode: NodeMode::Enabled,
            last_incarnation: Some(inc(1)),
            live_incarnation: Some(inc(1)),
            advertisement: Some(Advertisement::new(RoleMask::WRITER, 1, 0).unwrap()),
            status: NodeStatus::Active,
        }],
        managed: vec![ManagedIndexView {
            index_id: IndexId::new(1).unwrap(),
            schema_version,
            schema_sha,
            routing,
            policy: policy(),
            catalog_current: true,
            shards: vec![ShardPlacementView {
                shard: assignment.shard(),
                writer: Some(assignment),
                readers: Vec::new(),
                diagnostics: Vec::new(),
            }],
        }],
    }
}

fn roster(writer_slots: u8, materializations: u64) -> CapacityRoster {
    CapacityRoster::new(
        cid(),
        NATIVE,
        vec![
            CapacityEntry::new(
                profile(writer_slots),
                share(u64::from(writer_slots), materializations),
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
    lifecycle: Arc<WriterLifecycle<CountingStore>>,
    workspace: std::path::PathBuf,
    _temp: tempfile::TempDir,
    prepared: PreparedGeneration,
}

impl World {
    async fn new(
        label: &str,
        initially_committed: bool,
        writer_slots: u8,
        materializations: u64,
    ) -> Self {
        Self::build(
            label,
            initially_committed,
            writer_slots,
            materializations,
            false,
            None,
        )
        .await
    }

    async fn build(
        label: &str,
        initially_committed: bool,
        writer_slots: u8,
        materializations: u64,
        residue: bool,
        prepared: Option<PreparedGeneration>,
    ) -> Self {
        let temp = temp_workspace(label);
        let workspace = temp.path().to_path_buf();
        let (fake, prepared) = match prepared {
            Some(prepared) => {
                let fake = Arc::new(FakeObjectStore::immutable());
                // Caller-supplied prepared objects live in the caller's store;
                // this constructor is only used with a matching fixture below.
                (fake, prepared)
            }
            None => {
                let fake = Arc::new(FakeObjectStore::immutable());
                let prepared = prepare_generation(&fake, &workspace, &[("a", "alpha")], None).await;
                (fake, prepared)
            }
        };
        Self::from_parts(
            temp,
            fake,
            prepared,
            initially_committed,
            writer_slots,
            materializations,
            residue,
        )
    }

    fn from_parts(
        temp: tempfile::TempDir,
        fake: Arc<FakeObjectStore>,
        prepared: PreparedGeneration,
        initially_committed: bool,
        writer_slots: u8,
        materializations: u64,
        residue: bool,
    ) -> Self {
        let workspace = temp.path().to_path_buf();
        let pointer = if initially_committed {
            committed_pointer(shard(0), &prepared, 0xa1, owner_at(1))
        } else {
            owner_pointer(shard(0), owner_at(1))
        };
        fake.insert_raw(&pointer_key(shard(0)).unwrap(), &pointer.encode().unwrap());
        if residue {
            let stale = workspace.join("writer-op-999-1-0");
            std::fs::create_dir(&stale).unwrap();
            std::fs::write(stale.join("leftover"), b"unattributable").unwrap();
        }
        let store = Arc::new(CountingStore::new(Arc::clone(&fake)));
        let writer = assignment(0);
        let routing = RoutingTopology::new(2).unwrap();
        let proof = Arc::new(NativeProof {
            state: Mutex::new(ProofState {
                view: Arc::new(view_for(
                    writer,
                    SchemaVersion::INITIAL,
                    SCHEMA_SHA,
                    routing,
                    writer_slots,
                )),
                desired: Arc::from(vec![writer].into_boxed_slice()),
                lease: Some(LocalLeaseProof::fixture(
                    nid(1),
                    inc(1),
                    tokio::time::Instant::now() + Duration::from_secs(3600),
                )),
                schema: schema(),
                schema_version: SchemaVersion::INITIAL,
                schema_sha: SCHEMA_SHA,
                routing,
                recovery: initial_recovery(shard(0)),
                enrollment_current: true,
                grant: Some(grant_at(1)),
                assignment: writer,
                fail: false,
            }),
            async_observations: AtomicU64::new(0),
        });
        let owner = Arc::new(
            LocalOwner::new(
                roster(writer_slots, materializations),
                nid(1),
                proof.clone(),
            )
            .unwrap(),
        );
        let lifecycle = Arc::new(WriterLifecycle::new(
            owner,
            proof.clone(),
            Arc::clone(&store),
            WriterConfig::new(&workspace),
        ));
        Self {
            proof,
            store,
            fake,
            lifecycle,
            workspace,
            _temp: temp,
            prepared,
        }
    }

    fn set_pointer(&self, pointer: &PublicationPointer) {
        self.fake.insert_raw(
            &pointer_key(pointer.shard()).unwrap(),
            &pointer.encode().unwrap(),
        );
    }

    fn pointer(&self) -> PublicationPointer {
        let bytes = self
            .fake
            .object(&pointer_key(shard(0)).unwrap())
            .expect("pointer object");
        PublicationPointer::decode(&bytes, shard(0)).expect("valid pointer")
    }

    async fn prepare_next(&self, key: &str, body: &str) -> PreparedGeneration {
        let pointer = self.pointer();
        let base = match pointer.committed() {
            Some(committed) => RemoteBaseGeneration::Committed(
                RemoteGeneration::new(committed.generation().get(), committed.manifest()).unwrap(),
            ),
            None => RemoteBaseGeneration::Empty,
        };
        prepare_from_base(&self.fake, &self.workspace, &[(key, body)], base).await
    }
}

fn initial_recovery(shard_id: crate::catalog::LogicalShardId) -> Option<RecoveryDomain> {
    let control = crate::catalog::codec::RecoveryControl::initial(shard_id);
    RecoveryDomain::from_control(shard_id, &control)
}

async fn prepare_generation(
    fake: &Arc<FakeObjectStore>,
    workspace: &std::path::Path,
    documents: &[(&str, &str)],
    mutation: Option<&str>,
) -> PreparedGeneration {
    prepare_from_base_with_mutation(
        fake,
        workspace,
        documents,
        RemoteBaseGeneration::Empty,
        mutation,
    )
    .await
}

async fn prepare_from_base(
    fake: &Arc<FakeObjectStore>,
    workspace: &std::path::Path,
    documents: &[(&str, &str)],
    base: RemoteBaseGeneration,
) -> PreparedGeneration {
    prepare_from_base_with_mutation(fake, workspace, documents, base, None).await
}

async fn prepare_from_base_with_mutation(
    fake: &Arc<FakeObjectStore>,
    workspace: &std::path::Path,
    documents: &[(&str, &str)],
    base: RemoteBaseGeneration,
    mutation: Option<&str>,
) -> PreparedGeneration {
    let config = RemoteConfig::new(canonical_data_prefix(shard(0)).unwrap(), workspace);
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
    if let Some(token) = mutation {
        let request = MutationRequest::insert(document("r", "replay"))
            .with_idempotency_key(IdempotencyKey::new(token).unwrap());
        let response = writer.apply(request).unwrap();
        assert!(!response.replayed);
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

fn workspace_names(workspace: &std::path::Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(workspace)
        .map(|entries| {
            entries
                .flatten()
                .map(|entry| entry.file_name().to_string_lossy().into_owned())
                .collect()
        })
        .unwrap_or_default();
    names.sort();
    names
}

async fn wait_for(label: &str, mut predicate: impl FnMut() -> bool) {
    for _ in 0..4096 {
        if predicate() {
            return;
        }
        tokio::task::yield_now().await;
    }
    panic!("{label} was not observed");
}

async fn wait_records(world: &World, expected: usize) {
    wait_for("retained writer records", || {
        world.lifecycle.owner().snapshot().records == expected
    })
    .await;
}

// ---------------------------------------------------------------------------
// N4 — invalid variants refuse before Core open or provider PUT.
// ---------------------------------------------------------------------------

#[tokio::test]
async fn writer_n4_invalid_variants_refuse_before_core_open_or_put() {
    // Paired exact Empty control: real Core writer, exact Empty base, no PUT.
    let valid = World::new("n4-positive", false, 2, 2).await;
    valid.store.reset();
    assert_eq!(
        valid.lifecycle.reconcile(assignment(0)).await.unwrap(),
        WriterObservation::Empty
    );
    assert_eq!(valid.lifecycle.core_opens(), 1);
    assert_eq!(valid.store.puts(), 0);
    let guard = valid.lifecycle.begin_new_work(assignment(0)).await.unwrap();
    assert!(guard.is_empty());
    assert_eq!(guard.target(), LocalWriterTarget::Empty);
    assert_eq!(guard.target().generation(), None);
    assert_eq!(guard.binding().assignment(), assignment(0));
    assert_eq!(guard.binding().grant(), grant_at(1));
    assert_eq!(guard.binding().owner(), owner_at(1));
    assert_eq!(guard.operation().assignment(), assignment(0));
    assert!(format!("{guard:?}").contains("WriterWorkGuard"));
    guard
        .with_writer(|writer| {
            assert_eq!(writer.confirmed_base(), &RemoteBaseGeneration::Empty);
        })
        .unwrap();
    drop(guard);

    // Missing grant.
    let missing_grant = World::new("n4-no-grant", false, 2, 2).await;
    missing_grant.proof.set_grant(None);
    assert_eq!(
        missing_grant
            .lifecycle
            .reconcile(assignment(0))
            .await
            .unwrap_err(),
        WriterError::GrantUnavailable
    );
    assert_eq!(missing_grant.lifecycle.core_opens(), 0);
    assert_eq!(missing_grant.store.puts(), 0);

    // Mismatched grant assignment revision.
    let bad_grant = World::new("n4-bad-grant", false, 2, 2).await;
    bad_grant.proof.set_grant(Some(grant_at(2)));
    assert_eq!(
        bad_grant
            .lifecycle
            .reconcile(assignment(0))
            .await
            .unwrap_err(),
        WriterError::GrantMismatch
    );
    assert_eq!(bad_grant.lifecycle.core_opens(), 0);
    assert_eq!(bad_grant.store.puts(), 0);

    // Installed QPUB owner differs from the exact grant.
    let bad_owner = World::new("n4-bad-owner", false, 2, 2).await;
    bad_owner.set_pointer(&owner_pointer(shard(0), owner_at(2)));
    assert_eq!(
        bad_owner
            .lifecycle
            .reconcile(assignment(0))
            .await
            .unwrap_err(),
        WriterError::OwnerMismatch
    );
    assert_eq!(bad_owner.lifecycle.core_opens(), 0);
    assert_eq!(bad_owner.store.puts(), 0);

    // Desired assignment revision differs from the requested/granted one.
    let bad_desired = World::new("n4-bad-desired", false, 2, 2).await;
    bad_desired
        .proof
        .set_assignment_in_view(assignment_at(0, 2));
    assert_eq!(
        bad_desired
            .lifecycle
            .reconcile(assignment(0))
            .await
            .unwrap_err(),
        WriterError::AssignmentMismatch
    );
    assert_eq!(bad_desired.lifecycle.core_opens(), 0);
    assert_eq!(bad_desired.store.puts(), 0);

    // Live incarnation differs from the held assignment incarnation.
    let bad_live = World::new("n4-bad-live", false, 2, 2).await;
    bad_live.proof.set_live_incarnation(inc(2));
    assert!(matches!(
        bad_live.lifecycle.reconcile(assignment(0)).await,
        Err(WriterError::Proof(_) | WriterError::AssignmentMismatch)
    ));
    assert_eq!(bad_live.lifecycle.core_opens(), 0);
    assert_eq!(bad_live.store.puts(), 0);

    // Frozen schema mismatch.
    let bad_schema = World::new("n4-bad-schema", false, 2, 2).await;
    bad_schema.proof.set_binding(
        SchemaVersion::new(2).unwrap(),
        [0x99; 32],
        RoutingTopology::new(2).unwrap(),
    );
    assert_eq!(
        bad_schema
            .lifecycle
            .reconcile(assignment(0))
            .await
            .unwrap_err(),
        WriterError::BindingMismatch
    );
    assert_eq!(bad_schema.lifecycle.core_opens(), 0);
    assert_eq!(bad_schema.store.puts(), 0);

    // Frozen routing mismatch.
    let bad_routing = World::new("n4-bad-routing", false, 2, 2).await;
    bad_routing.proof.set_binding(
        SchemaVersion::INITIAL,
        SCHEMA_SHA,
        RoutingTopology::new(3).unwrap(),
    );
    assert_eq!(
        bad_routing
            .lifecycle
            .reconcile(assignment(0))
            .await
            .unwrap_err(),
        WriterError::BindingMismatch
    );
    assert_eq!(bad_routing.lifecycle.core_opens(), 0);
    assert_eq!(bad_routing.store.puts(), 0);

    // Closed recovery gate: never Empty, no QPUB read and no Core open.
    let closed_gate = World::new("n4-closed-gate", false, 2, 2).await;
    closed_gate.proof.set_recovery(None);
    assert_eq!(
        closed_gate
            .lifecycle
            .reconcile(assignment(0))
            .await
            .unwrap_err(),
        WriterError::Recovering
    );
    assert_eq!(closed_gate.lifecycle.core_opens(), 0);
    assert_eq!(closed_gate.lifecycle.qpub_reads(), 0);
    assert_eq!(closed_gate.store.get_keys().len(), 0);
    assert_eq!(closed_gate.store.puts(), 0);

    // Missing pointer is never inferred as Empty; malformed pointer fails closed.
    let missing_pointer = World::new("n4-missing-pointer", false, 2, 2).await;
    let key = pointer_key(shard(0)).unwrap();
    missing_pointer.store.set_missing(key.as_str().to_owned());
    assert_eq!(
        missing_pointer
            .lifecycle
            .reconcile(assignment(0))
            .await
            .unwrap_err(),
        WriterError::PointerMissing
    );
    assert_eq!(missing_pointer.lifecycle.core_opens(), 0);
    assert_eq!(missing_pointer.store.puts(), 0);

    let malformed = World::new("n4-malformed-pointer", false, 2, 2).await;
    malformed.fake.insert_raw(&key, b"not-a-qpub");
    assert_eq!(
        malformed
            .lifecycle
            .reconcile(assignment(0))
            .await
            .unwrap_err(),
        WriterError::PointerMalformed
    );
    assert_eq!(malformed.lifecycle.core_opens(), 0);
    assert_eq!(malformed.store.puts(), 0);
}

// ---------------------------------------------------------------------------
// N5 — Empty and committed opens restore exact state; no publication occurs.
// ---------------------------------------------------------------------------

#[tokio::test]
async fn writer_n5_empty_and_committed_open_restore_documents_and_mutation_state() {
    // Empty target has a real Core writer, exact Empty confirmed base and no
    // candidate or remote PUT.
    let empty = World::new("n5-empty", false, 2, 2).await;
    empty.store.reset();
    assert_eq!(
        empty.lifecycle.reconcile(assignment(0)).await.unwrap(),
        WriterObservation::Empty
    );
    let guard = empty.lifecycle.begin_new_work(assignment(0)).await.unwrap();
    guard
        .with_writer(|writer| {
            assert_eq!(writer.confirmed_base(), &RemoteBaseGeneration::Empty);
            assert!(query(&writer.reader().unwrap(), "alpha").is_empty());
        })
        .unwrap();
    drop(guard);
    empty.lifecycle.cancel(assignment(0)).unwrap();
    wait_records(&empty, 0).await;
    assert_eq!(empty.store.puts(), 0, "empty open never uploads");

    // Committed target prepared with real documents and mutation state.
    let fake = Arc::new(FakeObjectStore::immutable());
    let temp = temp_workspace("n5-committed");
    let workspace = temp.path().to_path_buf();
    let prepared = prepare_generation(
        &fake,
        &workspace,
        &[("a", "alpha")],
        Some("idem-d05f-committed"),
    )
    .await;
    let world = World::from_parts(
        temp_workspace("n5-committed-world"),
        Arc::clone(&fake),
        prepared.clone(),
        true,
        2,
        2,
        false,
    );
    world.store.reset();
    assert_eq!(
        world.lifecycle.reconcile(assignment(0)).await.unwrap(),
        WriterObservation::Ready
    );
    assert_eq!(world.lifecycle.core_opens(), 1);
    assert_eq!(world.store.puts(), 0, "cold open never uploads");
    assert!(world.store.data_gets() > 0, "committed base hydrated");
    let guard = world.lifecycle.begin_new_work(assignment(0)).await.unwrap();
    assert!(!guard.is_empty());
    let expected_remote = RemoteGeneration::new(
        prepared.candidate().generation(),
        prepared.candidate().manifest(),
    )
    .unwrap();
    guard
        .with_writer(|writer| {
            assert_eq!(
                writer.confirmed_base(),
                &RemoteBaseGeneration::Committed(expected_remote.clone())
            );
            assert_eq!(
                query(&writer.reader().unwrap(), "alpha"),
                vec!["a".to_owned()]
            );
            // Test-only idempotent replay against the restored mutation state.
            let request = MutationRequest::insert(document("r", "replay"))
                .with_idempotency_key(IdempotencyKey::new("idem-d05f-committed").unwrap());
            let replay = writer.apply(request).unwrap();
            assert!(replay.replayed, "mutation state was restored by Core");
            assert_eq!(
                query(&writer.reader().unwrap(), "alpha"),
                vec!["a".to_owned()]
            );
        })
        .unwrap();
    drop(guard);

    // Independent fresh reader materializes the same exact generation.
    let reader_ws = temp_workspace("n5-reader");
    let reader = ExternalGenerationReader::open_exact(
        Arc::clone(&fake),
        RemoteConfig::new(canonical_data_prefix(shard(0)).unwrap(), reader_ws.path())
            .with_transfer(
                RemoteTransferConfig::default()
                    .with_max_total_http_requests(4)
                    .with_max_concurrent_ranges(2),
            ),
        schema(),
        AnalyzerRegistry::builtin(),
        IndexLimits::default(),
        RemoteGeneration::new(
            prepared.candidate().generation(),
            prepared.candidate().manifest(),
        )
        .unwrap(),
    )
    .await
    .unwrap();
    assert_eq!(query(&reader.snapshot(), "alpha"), vec!["a".to_owned()]);
    drop(reader);
    assert_eq!(world.store.puts(), 0, "D05-F performed no publication");
}

// ---------------------------------------------------------------------------
// N6 — parked materialization GET is discarded on changed authority.
// ---------------------------------------------------------------------------

#[tokio::test]
async fn writer_n6_parked_get_completion_is_discarded_before_ready() {
    // Paired unchanged control becomes Ready.
    let control = World::new("n6-control", true, 2, 2).await;
    assert_eq!(
        control.lifecycle.reconcile(assignment(0)).await.unwrap(),
        WriterObservation::Ready
    );

    // Changed committed base while the materialization GET is parked.
    let changed_base = World::new("n6-base", true, 2, 2).await;
    let next = changed_base.prepare_next("b", "beta").await;
    let newer = successor_pointer(&changed_base.pointer(), &next, 0xb2);
    let (arrived, release) = changed_base.store.arm_pause();
    let target = assignment(0);
    let lifecycle = Arc::clone(&changed_base.lifecycle);
    let fake = Arc::clone(&changed_base.fake);
    let reconcile = lifecycle.reconcile(target);
    let (result, ()) = tokio::join!(reconcile, async move {
        arrived.await.expect("parked materialization GET");
        fake.insert_raw(&pointer_key(shard(0)).unwrap(), &newer.encode().unwrap());
        release.send(()).unwrap();
    });
    assert_eq!(result.unwrap_err(), WriterError::StaleCompletion);
    assert_eq!(changed_base.lifecycle.core_opens(), 1);
    assert_eq!(
        changed_base.lifecycle.status(target).observation,
        WriterObservation::Unavailable
    );
    assert!(changed_base.lifecycle.begin_new_work(target).await.is_err());
    wait_records(&changed_base, 0).await;
    assert_eq!(workspace_entries(&changed_base.workspace), 0);
    assert_eq!(changed_base.store.puts(), 0);
    // A fresh reconcile opens exactly the newer target.
    assert_eq!(
        changed_base.lifecycle.reconcile(target).await.unwrap(),
        WriterObservation::Ready
    );
    assert_eq!(changed_base.lifecycle.core_opens(), 2);
    let guard = changed_base.lifecycle.begin_new_work(target).await.unwrap();
    assert_eq!(
        guard.target().generation(),
        Some(generation(next.candidate().generation()))
    );
    drop(guard);
    assert_eq!(changed_base.store.puts(), 0);

    // Revoked enrolment observed after the parked GET discards the completion.
    let revoked = World::new("n6-revoked", true, 2, 2).await;
    let (arrived, release) = revoked.store.arm_pause();
    let proof = Arc::clone(&revoked.proof);
    let lifecycle = Arc::clone(&revoked.lifecycle);
    let reconcile = lifecycle.reconcile(target);
    let (result, ()) = tokio::join!(reconcile, async move {
        arrived.await.expect("parked materialization GET");
        proof.set_enrollment_current(false);
        release.send(()).unwrap();
    });
    assert_eq!(result.unwrap_err(), WriterError::EnrollmentUnavailable);
    assert_eq!(
        revoked.lifecycle.status(target).observation,
        WriterObservation::Unavailable
    );
    assert!(revoked.lifecycle.begin_new_work(target).await.is_err());
    wait_records(&revoked, 0).await;
    assert_eq!(workspace_entries(&revoked.workspace), 0);
    revoked.proof.set_enrollment_current(true);
    assert_eq!(
        revoked.lifecycle.reconcile(target).await.unwrap(),
        WriterObservation::Ready
    );

    // Closed recovery gate observed after the parked GET discards completion.
    let gate = World::new("n6-gate", true, 2, 2).await;
    let (arrived, release) = gate.store.arm_pause();
    let proof = Arc::clone(&gate.proof);
    let lifecycle = Arc::clone(&gate.lifecycle);
    let reconcile = lifecycle.reconcile(target);
    let (result, ()) = tokio::join!(reconcile, async move {
        arrived.await.expect("parked materialization GET");
        proof.set_recovery(None);
        release.send(()).unwrap();
    });
    assert_eq!(result.unwrap_err(), WriterError::Recovering);
    assert_eq!(
        gate.lifecycle.status(target).observation,
        WriterObservation::Unavailable
    );
    assert!(gate.lifecycle.begin_new_work(target).await.is_err());
    wait_records(&gate, 0).await;
    assert_eq!(workspace_entries(&gate.workspace), 0);
    gate.proof.set_recovery(initial_recovery(shard(0)));
    assert_eq!(
        gate.lifecycle.reconcile(target).await.unwrap(),
        WriterObservation::Ready
    );
}

// ---------------------------------------------------------------------------
// N7 — fresh new-work gate refuses every stale/closed evidence class.
// ---------------------------------------------------------------------------

#[tokio::test]
async fn writer_n7_begin_new_work_revalidates_and_closes_immediately() {
    let world = World::new("n7", false, 2, 2).await;
    assert_eq!(
        world.lifecycle.reconcile(assignment(0)).await.unwrap(),
        WriterObservation::Empty
    );
    let opens = world.lifecycle.core_opens();
    let puts = world.store.puts();
    let target = assignment(0);

    // Healthy unchanged observation is admitted.
    let guard = world.lifecycle.begin_new_work(target).await.unwrap();
    assert_eq!(guard.binding().assignment(), target);
    drop(guard);

    // Revoked/absent enrolment.
    world.proof.set_enrollment_current(false);
    assert_eq!(
        world.lifecycle.begin_new_work(target).await.unwrap_err(),
        WriterError::EnrollmentUnavailable
    );
    world.proof.set_enrollment_current(true);

    // Stale desired assignment.
    world.proof.set_assignment_in_view(assignment_at(0, 2));
    assert_eq!(
        world.lifecycle.begin_new_work(target).await.unwrap_err(),
        WriterError::AssignmentMismatch
    );
    world.proof.set_assignment_in_view(assignment_at(0, 1));

    // FENCING/recovering pointer state.
    world.proof.set_recovery(None);
    assert_eq!(
        world.lifecycle.begin_new_work(target).await.unwrap_err(),
        WriterError::Recovering
    );
    world.proof.set_recovery(initial_recovery(shard(0)));

    // Corrupt authority observation.
    world.proof.set_fail(true);
    assert_eq!(
        world.lifecycle.begin_new_work(target).await.unwrap_err(),
        WriterError::Proof(ProofFailure::SourceUnavailable)
    );
    world.proof.set_fail(false);

    // Unreadable QPUB then corrupt QPUB.
    let key = pointer_key(shard(0)).unwrap();
    world.store.set_missing(key.as_str().to_owned());
    assert_eq!(
        world.lifecycle.begin_new_work(target).await.unwrap_err(),
        WriterError::PointerMissing
    );
    world.store.clear_missing();
    world.fake.insert_raw(&key, b"corrupt");
    assert_eq!(
        world.lifecycle.begin_new_work(target).await.unwrap_err(),
        WriterError::PointerMalformed
    );
    world.set_pointer(&owner_pointer(shard(0), owner_at(1)));

    // Every refusal above occurred with zero Core mutation/upload and no new
    // open; the exact operation stayed valid and a healthy observation reopens
    // the gate.
    assert_eq!(world.lifecycle.core_opens(), opens);
    assert_eq!(world.store.puts(), puts);
    let guard = world.lifecycle.begin_new_work(target).await.unwrap();
    assert_eq!(guard.target(), LocalWriterTarget::Empty);
    drop(guard);

    // Lease loss closes the B2 owner and can never reopen admission.
    let lease_lost = World::new("n7-lease-lost", false, 2, 2).await;
    assert_eq!(
        lease_lost.lifecycle.reconcile(target).await.unwrap(),
        WriterObservation::Empty
    );
    lease_lost.proof.set_lease(None);
    assert!(lease_lost.lifecycle.begin_new_work(target).await.is_err());
    assert!(lease_lost.lifecycle.owner().snapshot().admission_closed);

    // Drain closes the gate while retaining the existing pin's charge.
    let drained = World::new("n7-drain", false, 2, 2).await;
    assert_eq!(
        drained.lifecycle.reconcile(target).await.unwrap(),
        WriterObservation::Empty
    );
    let pin = drained.lifecycle.begin_new_work(target).await.unwrap();
    drained.lifecycle.begin_drain();
    assert_eq!(
        drained.lifecycle.begin_new_work(target).await.unwrap_err(),
        WriterError::Unavailable
    );
    assert_eq!(drained.lifecycle.owner().snapshot().held.writer_slots(), 1);
    drop(pin);
    // Graceful drain retains active work until the bounded grace expiry;
    // explicit shutdown closes it immediately after the pin has ended.
    drained.lifecycle.shutdown();
    wait_records(&drained, 0).await;
    assert_eq!(
        drained.lifecycle.status(target).observation,
        WriterObservation::Released
    );
    assert_eq!(workspace_entries(&drained.workspace), 0);
}

// ---------------------------------------------------------------------------
// N8 — capacity, cancellation, pin-held drain, cleanup quarantine and foreign.
// ---------------------------------------------------------------------------

#[tokio::test]
async fn writer_n8_capacity_cancel_pin_and_quarantine_hold_charges_until_release() {
    let target = assignment(0);

    // One writer slot: a changed base cannot overlap while the predecessor pin
    // retains its charge; only actual release permits the successor open.
    let limited = World::new("n8-capacity", false, 1, 1).await;
    assert_eq!(
        limited.lifecycle.reconcile(target).await.unwrap(),
        WriterObservation::Empty
    );
    let old_pin = limited.lifecycle.begin_new_work(target).await.unwrap();
    assert_eq!(limited.lifecycle.owner().snapshot().held.writer_slots(), 1);
    let next = limited.prepare_next("b", "beta").await;
    limited.set_pointer(&successor_pointer(&limited.pointer(), &next, 0xb8));
    assert_eq!(
        limited.lifecycle.reconcile(target).await.unwrap_err(),
        WriterError::Capacity
    );
    assert_eq!(limited.lifecycle.core_opens(), 1, "no overlapped open");
    assert!(limited.lifecycle.owner().snapshot().peak.writer_slots() <= 1);
    assert_eq!(limited.lifecycle.owner().snapshot().held.writer_slots(), 1);
    assert_ne!(
        limited.lifecycle.status(target).observation,
        WriterObservation::Ready
    );
    drop(old_pin);
    wait_records(&limited, 0).await;
    assert_eq!(
        limited.lifecycle.reconcile(target).await.unwrap(),
        WriterObservation::Ready
    );
    assert_eq!(limited.lifecycle.core_opens(), 2);
    let new_pin = limited.lifecycle.begin_new_work(target).await.unwrap();
    assert_eq!(
        new_pin.target().generation(),
        Some(generation(next.candidate().generation()))
    );
    drop(new_pin);

    // Cancellation while a committed materialization GET is parked never
    // publishes Ready and cleans the exact private parent after settlement.
    let paused = World::new("n8-cancel", true, 2, 2).await;
    let (arrived, release) = paused.store.arm_pause();
    let reconcile_lifecycle = Arc::clone(&paused.lifecycle);
    let race_lifecycle = Arc::clone(&paused.lifecycle);
    let race_workspace = paused.workspace.clone();
    let reconcile = reconcile_lifecycle.reconcile(target);
    let (result, ()) = tokio::join!(reconcile, async move {
        arrived.await.expect("parked GET");
        assert_eq!(workspace_entries(&race_workspace), 1);
        race_lifecycle.shutdown();
        assert_ne!(
            race_lifecycle.status(target).observation,
            WriterObservation::Ready
        );
        release.send(()).unwrap();
    });
    assert!(matches!(
        result,
        Err(WriterError::Cancelled | WriterError::Unavailable | WriterError::OpenFailed)
    ));
    assert_eq!(paused.lifecycle.core_opens(), 1);
    wait_records(&paused, 0).await;
    assert_eq!(workspace_entries(&paused.workspace), 0);
    assert_eq!(paused.store.puts(), 0);
    assert_eq!(
        paused.lifecycle.status(target).observation,
        WriterObservation::Released
    );

    // Held pin across drain keeps its charge and workspace until released.
    let held = World::new("n8-held", false, 2, 2).await;
    assert_eq!(
        held.lifecycle.reconcile(target).await.unwrap(),
        WriterObservation::Empty
    );
    let pin = held.lifecycle.begin_new_work(target).await.unwrap();
    held.lifecycle.begin_drain();
    assert_eq!(
        held.lifecycle.status(target).observation,
        WriterObservation::Draining
    );
    assert_eq!(held.lifecycle.owner().snapshot().held.writer_slots(), 1);
    assert_eq!(workspace_entries(&held.workspace), 1);
    pin.with_writer(|writer| {
        assert_eq!(writer.confirmed_base(), &RemoteBaseGeneration::Empty);
    })
    .unwrap();
    drop(pin);
    held.lifecycle.shutdown();
    wait_records(&held, 0).await;
    assert_eq!(held.lifecycle.owner().snapshot().held.writer_slots(), 0);
    assert_eq!(workspace_entries(&held.workspace), 0);
    assert_eq!(
        held.lifecycle.status(target).observation,
        WriterObservation::Released
    );

    // Failed workspace removal quarantines admission until verified retry and
    // never removes a foreign sibling.
    let cleanup = World::new("n8-cleanup", false, 2, 2).await;
    let sibling = cleanup.workspace.join("operator-notes");
    std::fs::create_dir(&sibling).unwrap();
    std::fs::write(sibling.join("keep"), b"keep").unwrap();
    assert_eq!(
        cleanup.lifecycle.reconcile(target).await.unwrap(),
        WriterObservation::Empty
    );
    cleanup.lifecycle.fail_next_workspace_removal();
    assert_eq!(
        cleanup.lifecycle.cancel(target).unwrap_err(),
        WriterError::CleanupPending
    );
    assert!(cleanup.lifecycle.owner().snapshot().cleanup_pending);
    assert_ne!(
        cleanup.lifecycle.status(target).observation,
        WriterObservation::Released
    );
    assert_eq!(workspace_entries(&cleanup.workspace), 2);
    let opens = cleanup.lifecycle.core_opens();
    assert_eq!(
        cleanup.lifecycle.reconcile(target).await.unwrap_err(),
        WriterError::CleanupPending
    );
    assert_eq!(cleanup.lifecycle.core_opens(), opens);
    assert_eq!(
        cleanup.lifecycle.begin_new_work(target).await.unwrap_err(),
        WriterError::CleanupPending
    );
    assert_eq!(workspace_entries(&cleanup.workspace), 2);
    cleanup.lifecycle.fail_next_workspace_removal();
    assert_eq!(
        cleanup.lifecycle.retry_cleanup(target).unwrap_err(),
        WriterError::CleanupPending
    );
    assert_eq!(workspace_entries(&cleanup.workspace), 2);
    cleanup.lifecycle.retry_cleanup(target).unwrap();
    assert_eq!(workspace_names(&cleanup.workspace), vec!["operator-notes"]);
    assert!(sibling.join("keep").exists());
    assert!(!cleanup.lifecycle.owner().snapshot().cleanup_pending);
    assert_eq!(
        cleanup.lifecycle.status(target).observation,
        WriterObservation::Released
    );

    // Startup residue refuses admission without guessing ownership.
    let residue = World::build("n8-residue", false, 2, 2, true, None).await;
    assert_eq!(
        residue.lifecycle.reconcile(target).await.unwrap_err(),
        WriterError::WorkspaceResidue
    );
    assert_eq!(residue.lifecycle.core_opens(), 0);

    // A foreign assignment is not desired here and leaves local work intact.
    let foreign = World::new("n8-foreign", false, 2, 2).await;
    assert_eq!(
        foreign.lifecycle.reconcile(target).await.unwrap(),
        WriterObservation::Empty
    );
    let foreign_assignment = assignment(1);
    assert_eq!(
        foreign
            .lifecycle
            .reconcile(foreign_assignment)
            .await
            .unwrap_err(),
        WriterError::AssignmentMismatch
    );
    assert_eq!(
        foreign.lifecycle.status(target).observation,
        WriterObservation::Empty
    );
    assert_eq!(foreign.lifecycle.owner().snapshot().held.writer_slots(), 1);
}

// ---------------------------------------------------------------------------
// N9 — unchanged reconciliation performs only fresh evidence and one QPUB GET.
// ---------------------------------------------------------------------------

#[tokio::test]
async fn writer_n9_unchanged_reconcile_does_no_core_or_upload_work() {
    for committed in [false, true] {
        let world = World::new(
            if committed {
                "n9-committed"
            } else {
                "n9-empty"
            },
            committed,
            2,
            2,
        )
        .await;
        let expected = if committed {
            WriterObservation::Ready
        } else {
            WriterObservation::Empty
        };
        assert_eq!(
            world.lifecycle.reconcile(assignment(0)).await.unwrap(),
            expected
        );
        let opens = world.lifecycle.core_opens();
        let qpub = world.lifecycle.qpub_reads();
        let evidence = world.lifecycle.evidence_observations();
        let enrollment = world.lifecycle.enrollment_checks();
        let assignments = world.lifecycle.assignment_checks();
        let recovery = world.lifecycle.recovery_checks();
        let authority = world.proof.async_observations();
        let tasks = world.lifecycle.owner().snapshot().tasks_started;
        let records = world.lifecycle.owner().snapshot().records;
        let parents = workspace_entries(&world.workspace);
        let key = pointer_key(shard(0)).unwrap().as_str().to_owned();
        world.store.reset();
        for _ in 0..40 {
            assert_eq!(
                world.lifecycle.reconcile(assignment(0)).await.unwrap(),
                expected
            );
        }
        assert_eq!(world.lifecycle.core_opens(), opens, "no Core open");
        assert_eq!(world.store.data_gets(), 0, "no data transfer");
        assert_eq!(world.store.puts(), 0, "no upload");
        assert_eq!(world.store.qpub_gets(), 40, "one QPUB GET per call");
        assert_eq!(
            world.store.admitted_bytes(&key).len(),
            40,
            "each QPUB GET is the bounded pointer read"
        );
        assert!(
            world
                .store
                .admitted_bytes(&key)
                .iter()
                .all(|bytes| *bytes == 512)
        );
        assert_eq!(world.lifecycle.qpub_reads(), qpub + 40);
        assert_eq!(world.lifecycle.evidence_observations(), evidence + 40);
        assert_eq!(world.proof.async_observations(), authority + 40);
        assert_eq!(world.lifecycle.enrollment_checks(), enrollment + 40);
        assert_eq!(world.lifecycle.assignment_checks(), assignments + 40);
        assert_eq!(world.lifecycle.recovery_checks(), recovery + 40);
        assert_eq!(
            world.lifecycle.owner().snapshot().tasks_started,
            tasks,
            "no extra reservation/task"
        );
        assert_eq!(world.lifecycle.owner().snapshot().records, records);
        assert_eq!(workspace_entries(&world.workspace), parents);
    }

    // Changed base performs exactly one new physical open and no upload.
    let changed = World::new("n9-changed", true, 2, 2).await;
    assert_eq!(
        changed.lifecycle.reconcile(assignment(0)).await.unwrap(),
        WriterObservation::Ready
    );
    let opens = changed.lifecycle.core_opens();
    let next = changed.prepare_next("b", "beta").await;
    changed.set_pointer(&successor_pointer(&changed.pointer(), &next, 0xb9));
    changed.store.reset();
    assert_eq!(
        changed.lifecycle.reconcile(assignment(0)).await.unwrap(),
        WriterObservation::Ready
    );
    assert_eq!(changed.lifecycle.core_opens(), opens + 1);
    assert!(changed.store.data_gets() > 0);
    assert_eq!(changed.store.puts(), 0);
    let guard = changed
        .lifecycle
        .begin_new_work(assignment(0))
        .await
        .unwrap();
    assert_eq!(
        guard.target().generation(),
        Some(generation(next.candidate().generation()))
    );
    drop(guard);
}

#[tokio::test]
async fn writer_n8_materialization_and_queue_shares_bound_concurrency() {
    // Materialization share of one: an opening operation on another desired
    // assignment denies the next physical writer open before any Core work.
    let world = World::new("n8-materialization", false, 2, 1).await;
    let second = assignment(1);
    world.proof.add_writer_assignment(second);
    let admitted = world
        .lifecycle
        .owner()
        .admit_provisional_operation(second)
        .expect("second provisional reservation");
    let second_id = match admitted {
        super::AdmitOutcome::Admitted(id) | super::AdmitOutcome::Coalesced(id) => id,
    };
    let body: Box<dyn FnOnce(super::OperationScope) -> super::OpenFuture + Send + 'static> =
        Box::new(|scope| {
            Box::pin(async move {
                scope.cancellation().cancelled().await;
                OpenOutcome::Failed
            })
        });
    world
        .lifecycle
        .owner()
        .dispatch(second_id, OpenWork::new(body, Box::new(|| Ok(()))))
        .expect("dispatch opening holder");
    assert_eq!(
        world.lifecycle.owner().operation(second_id).unwrap().phase,
        super::Phase::Opening
    );
    world.store.reset();
    assert_eq!(
        world.lifecycle.reconcile(assignment(0)).await.unwrap_err(),
        WriterError::Capacity
    );
    assert_eq!(world.lifecycle.core_opens(), 0);
    assert_eq!(world.store.puts(), 0);
    assert_eq!(workspace_entries(&world.workspace), 0);
    assert!(
        world
            .lifecycle
            .owner()
            .snapshot()
            .peak
            .materialization_slots()
            <= 1
    );
    world.lifecycle.owner().cancel(second_id).unwrap();
    wait_records(&world, 0).await;
    assert_eq!(
        world.lifecycle.reconcile(assignment(0)).await.unwrap(),
        WriterObservation::Empty
    );
    assert_eq!(world.lifecycle.core_opens(), 1);
    world.lifecycle.cancel(assignment(0)).unwrap();
    wait_records(&world, 0).await;

    // Queue share of one: a second queued reservation is refused with typed
    // queue capacity before any task or provider work is created.
    let queued_world = World::new("n8-queue", false, 2, 2).await;
    let second = assignment(1);
    queued_world.proof.add_writer_assignment(second);
    let queue_share = NodeShare::new(0, 2, 2, 1, 4096, 4096, 8, 128, 64).unwrap();
    let queue_owner = Arc::new(
        LocalOwner::new(
            CapacityRoster::new(
                cid(),
                NATIVE,
                vec![
                    CapacityEntry::new(profile(2), queue_share, 1, "/var/lib/quervant/node-1")
                        .unwrap(),
                ],
            )
            .unwrap(),
            nid(1),
            queued_world.proof.clone(),
        )
        .unwrap(),
    );
    let first = queue_owner
        .admit_provisional_operation(assignment(0))
        .expect("first queued reservation");
    let first_id = match first {
        super::AdmitOutcome::Admitted(id) | super::AdmitOutcome::Coalesced(id) => id,
    };
    assert_eq!(
        queue_owner.admit_provisional_operation(second).unwrap_err(),
        LocalError::QueueFull
    );
    assert_eq!(queued_world.lifecycle.core_opens(), 0);
    assert_eq!(queued_world.store.puts(), 0);
    queue_owner.cancel(first_id).unwrap();
    assert_eq!(queue_owner.snapshot().records, 0);
}

#[tokio::test]
async fn writer_n8_cleanup_failure_quarantine_and_retry() {
    let target = assignment(0);
    let world = World::new("n8-cleanup-hook", false, 2, 2).await;
    assert_eq!(
        world.lifecycle.reconcile(target).await.unwrap(),
        WriterObservation::Empty
    );
    let workspace_before = workspace_entries(&world.workspace);
    assert_eq!(workspace_before, 1);
    world.lifecycle.fail_next_cleanup();
    assert_eq!(
        world.lifecycle.cancel(target).unwrap_err(),
        WriterError::CleanupPending
    );
    assert!(world.lifecycle.owner().snapshot().cleanup_pending);
    assert_eq!(workspace_entries(&world.workspace), workspace_before);
    assert_ne!(
        world.lifecycle.status(target).observation,
        WriterObservation::Released
    );
    // The exact owned cleanup is retried and only then releases the charge.
    world.lifecycle.retry_cleanup(target).unwrap();
    wait_records(&world, 0).await;
    assert!(!world.lifecycle.owner().snapshot().cleanup_pending);
    assert_eq!(workspace_entries(&world.workspace), 0);
    assert_eq!(
        world.lifecycle.status(target).observation,
        WriterObservation::Released
    );
}

#[tokio::test]
async fn writer_error_boundaries_and_workspace_scan_fail_closed() {
    // Every typed failure has a stable nonempty, secret-free description.
    let errors = [
        WriterError::NotWriter,
        WriterError::Proof(ProofFailure::NotDesired),
        WriterError::AuthorityUnavailable,
        WriterError::PointerMissing,
        WriterError::PointerMalformed,
        WriterError::PointerOversized,
        WriterError::Recovering,
        WriterError::EnrollmentUnavailable,
        WriterError::GrantUnavailable,
        WriterError::GrantMismatch,
        WriterError::AssignmentMismatch,
        WriterError::BindingMismatch,
        WriterError::OwnerMismatch,
        WriterError::DivergentEqualGeneration,
        WriterError::TargetRegression,
        WriterError::NotReady,
        WriterError::OpenFailed,
        WriterError::Unavailable,
        WriterError::Cancelled,
        WriterError::Deadline,
        WriterError::Capacity,
        WriterError::CleanupPending,
        WriterError::InvalidConfiguration,
        WriterError::StaleCompletion,
        WriterError::WorkspaceResidue,
    ];
    for error in errors {
        let text = error.to_string();
        assert!(!text.is_empty());
        assert!(format!("{error:?}").len() > 4);
    }

    let world = World::new("boundaries", false, 2, 2).await;
    let reader_role =
        Assignment::new(shard(0), AssignmentRole::Reader, nid(1), inc(1), rev(1)).unwrap();
    assert_eq!(
        world.lifecycle.reconcile(reader_role).await.unwrap_err(),
        WriterError::NotWriter
    );
    assert_eq!(
        world
            .lifecycle
            .begin_new_work(reader_role)
            .await
            .unwrap_err(),
        WriterError::NotWriter
    );
    let foreign = Assignment::new(
        shard(0),
        AssignmentRole::WriterIntent,
        nid(2),
        inc(1),
        rev(1),
    )
    .unwrap();
    assert_eq!(
        world.lifecycle.reconcile(foreign).await.unwrap_err(),
        WriterError::Proof(ProofFailure::WrongNode)
    );
    assert_eq!(
        world.lifecycle.begin_new_work(foreign).await.unwrap_err(),
        WriterError::Proof(ProofFailure::WrongNode)
    );
    // Cancel and retry on an unowned assignment are safe no-ops/report release.
    world.lifecycle.cancel(foreign).unwrap();
    world.lifecycle.retry_cleanup(foreign).unwrap();
    assert_eq!(
        world.lifecycle.status(foreign).observation,
        WriterObservation::Released
    );

    // A present regular file at the workspace root is unreadable residue.
    let blocked = World::new("workspace-file", false, 2, 2).await;
    std::fs::remove_dir_all(&blocked.workspace).unwrap();
    std::fs::write(&blocked.workspace, b"not a directory").unwrap();
    let lifecycle = WriterLifecycle::new(
        Arc::clone(blocked.lifecycle.owner()),
        blocked.proof.clone(),
        Arc::clone(&blocked.store),
        WriterConfig::new(&blocked.workspace),
    );
    assert_eq!(
        lifecycle.reconcile(assignment(0)).await.unwrap_err(),
        WriterError::WorkspaceResidue
    );
}

#[test]
fn writer_guarded_authority_exposes_no_public_constructor_and_bound_helpers() {
    // Compile-time/read-only type checks for the crate-private seam.
    fn assert_authority<T: WriterAuthority>() {}
    assert_authority::<GuardedWriterAuthority>();
    assert_eq!(super::writer::WRITER_POINTER_LIMIT, 512);
}
