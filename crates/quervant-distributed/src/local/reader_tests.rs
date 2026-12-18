//! Deterministic D05-C native reader lifecycle witnesses.
//!
//! These cases use real Core writer/reader materialization against the
//! deterministic stateful `FakeObjectStore`, a counting/fault-injecting
//! forwarding wrapper and the real D05-B2 owner. Assertions are made against
//! actual provider method entry, Core open counts and saved PIT snapshots, not
//! against lifecycle labels alone.

#![allow(clippy::too_many_arguments)]
#![allow(clippy::too_many_lines)]

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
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
    Advertisement, Assignment, AssignmentRevision, ControlError, ControlView, FailureDomain,
    GuardedReportOutcome, Incarnation, ManagedIndexView, NodeCapacity, NodeId, NodeMode,
    NodeProfile, NodeStatus, NodeView, ObservedReader, PlacementPolicy, ReaderMode,
    ReaderPlacementView, ReaderReport, ReportRequest, RoleMask, ShardPlacementView,
};
use crate::enrollment::EnrollmentEntry;
use crate::publication::{
    CommittedGeneration, CommittedGenerationId, GrantId, InstalledOwner, OwnerEpoch,
    PointerRevision, PublicationId, PublicationPointer, RecoveryGeneration, RecoveryOperationId,
    Transition, canonical_data_prefix, pointer_key,
};

use super::reader::{
    GuardedReportAgent, InProcessReaderProbe, ReaderAuthority, ReaderConfig, ReaderError,
    ReaderEvidence, ReaderLifecycle, ReaderObservation, ReaderStatus, RecoveryDomain,
    TransitionProbes, reader_report_from_status, report_reader_status,
};
use super::{LocalLeaseProof, LocalOwner, LocalProofSource, ProofFailure, ProofSnapshot};
use crate::control::placement::{ReaderSlotProbe, SlotProbeRequest, SlotProbeResult, SlotTarget};
use crate::service::ServiceRole;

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
    profile_with(readers, 1)
}

fn profile_with(readers: u8, bootstrap_slots: u8) -> NodeProfile {
    NodeProfile::new(
        nid(1),
        FailureDomain::new(1).unwrap(),
        RoleMask::READER,
        NodeCapacity::new(readers, 0, bootstrap_slots, 4096, 4096).unwrap(),
    )
    .unwrap()
}

fn share() -> NodeShare {
    share_with(1)
}

fn share_with(materializations: u64) -> NodeShare {
    NodeShare::new(4, 0, materializations, 32, 8192, 16384, 8, 128, 64).unwrap()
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
    tempfile::Builder::new()
        .prefix(&format!("quervant-d05c-{label}-"))
        .tempdir()
        .expect("unique reader test workspace")
        .keep()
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

fn reader_revision(number: u32, value: u64) -> Assignment {
    Assignment::new(
        shard(number),
        crate::control::AssignmentRole::Reader,
        nid(1),
        inc(1),
        rev(value),
    )
    .unwrap()
}

fn revision(value: u64) -> PointerRevision {
    PointerRevision::new(value).unwrap()
}

fn recovery(value: u64) -> RecoveryGeneration {
    RecoveryGeneration::new(value).unwrap()
}

fn recovery_operation(source: u64) -> RecoveryOperationId {
    RecoveryOperationId::from_source(recovery(source)).unwrap()
}

/// Decode the same canonical bytes the production control read returns, then
/// convert them with the production domain constructor.
fn decoded_recovery(
    shard_id: crate::catalog::LogicalShardId,
    control: crate::catalog::codec::RecoveryControl,
) -> Option<RecoveryDomain> {
    let bytes = control.encode().expect("canonical recovery encoding");
    let decoded = crate::catalog::codec::RecoveryControl::decode(&bytes)
        .expect("canonical recovery decoding");
    RecoveryDomain::from_control(shard_id, &decoded)
}

fn initial_recovery(shard_id: crate::catalog::LogicalShardId) -> Option<RecoveryDomain> {
    decoded_recovery(
        shard_id,
        crate::catalog::codec::RecoveryControl::initial(shard_id),
    )
}

fn completed_recovery(
    shard_id: crate::catalog::LogicalShardId,
    source: u64,
) -> Option<RecoveryDomain> {
    let operation = recovery_operation(source);
    decoded_recovery(
        shard_id,
        crate::catalog::codec::RecoveryControl::operational(
            shard_id,
            crate::catalog::codec::PHASE_NORMAL,
            *operation.as_bytes(),
        )
        .expect("completed recovery record"),
    )
}

fn closed_recovery(shard_id: crate::catalog::LogicalShardId) -> Option<RecoveryDomain> {
    let operation = recovery_operation(1);
    decoded_recovery(
        shard_id,
        crate::catalog::codec::RecoveryControl::operational(
            shard_id,
            crate::catalog::codec::PHASE_FENCING,
            *operation.as_bytes(),
        )
        .expect("fencing recovery record"),
    )
}

/// A structurally valid completed recovery pointer retaining `current`'s
/// committed descriptor, exactly as D04 publishes after recovery.
fn recovered_pointer(current: &PublicationPointer, source: u64) -> PublicationPointer {
    let operation = recovery_operation(source);
    let recovering = changed(current.begin_recovery(
        current.revision(),
        current.shard(),
        recovery(source),
        operation,
    ));
    changed(recovering.finish_recovery(recovering.revision(), current.shard(), operation))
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
    /// Every GET with the byte bound its caller admitted.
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

    fn set_missing(&self, key: String) {
        *self.missing.lock().unwrap() = Some(key);
    }

    fn arm_pause(&self) -> (oneshot::Receiver<()>, oneshot::Sender<()>) {
        self.arm_pause_on("/data/")
    }

    /// Park the next GET whose key contains `needle`.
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

    /// The byte bound admitted for every observed GET of one exact key.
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
    recovery: Option<RecoveryDomain>,
    enrollment_current: bool,
    fail: bool,
    observations: u64,
}

struct NativeProof {
    state: Mutex<ProofState>,
    async_observations: AtomicU64,
    observation_pause: Mutex<Option<ObservationPause>>,
}

struct ObservationPause {
    assignment: Assignment,
    arrived: oneshot::Sender<()>,
    release: oneshot::Receiver<()>,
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

    fn async_observations(&self) -> u64 {
        self.async_observations.load(Ordering::SeqCst)
    }

    /// Park one exact assignment's authority observation before B2 admission.
    ///
    /// The caller acquires the per-assignment selection lane first, so this
    /// barrier reproduces a pre-admission selection caller without creating any
    /// B2 operation or provider call.
    fn arm_observation_pause(
        &self,
        assignment: Assignment,
    ) -> (oneshot::Receiver<()>, oneshot::Sender<()>) {
        let (arrived, arrived_rx) = oneshot::channel();
        let (release, release_rx) = oneshot::channel();
        *self.observation_pause.lock().unwrap() = Some(ObservationPause {
            assignment,
            arrived,
            release: release_rx,
        });
        (arrived_rx, release)
    }

    fn take_observation_pause(&self, assignment: Assignment) -> Option<ObservationPause> {
        let mut pause = self.observation_pause.lock().unwrap();
        if pause
            .as_ref()
            .is_some_and(|pause| pause.assignment == assignment)
        {
            pause.take()
        } else {
            None
        }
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
            state.recovery,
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
        assignment: Assignment,
    ) -> std::pin::Pin<
        Box<dyn std::future::Future<Output = Result<ReaderEvidence, ProofFailure>> + Send + 'a>,
    > {
        // The native fixture observes synchronously; the boxed future still
        // crosses the same private production seam. An armed pause holds the
        // exact pre-admission caller after its lane acquisition until released.
        Box::pin(async move {
            let evidence = self.evidence()?;
            if let Some(pause) = self.take_observation_pause(assignment) {
                let _ = pause.arrived.send(());
                let _ = pause.release.await;
            }
            Ok(evidence)
        })
    }
}

fn view(
    reader: Assignment,
    schema_version: SchemaVersion,
    schema_sha: [u8; 32],
    readers: u8,
    bootstrap_slots: u8,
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
            profile: profile_with(readers, bootstrap_slots),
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
                        // The native fixture also places a reader on the sibling
                        // shard so an independent assignment is a real desired
                        // reader rather than an unplaced one.
                        vec![ReaderPlacementView {
                            assignment: assignment(number),
                            desired_mode: ReaderMode::Assign,
                            observed: ObservedReader::NotObserved,
                        }]
                    },
                    diagnostics: Vec::new(),
                })
                .collect(),
        }],
    }
}

fn roster(reader_count: u8) -> CapacityRoster {
    roster_with(profile(reader_count), share())
}

fn roster_with(profile: NodeProfile, share: NodeShare) -> CapacityRoster {
    CapacityRoster::new(
        cid(),
        NATIVE,
        vec![CapacityEntry::new(profile, share, 1, "/var/lib/quervant/node-1").unwrap()],
    )
    .unwrap()
}

struct World {
    proof: Arc<NativeProof>,
    store: Arc<CountingStore>,
    fake: Arc<FakeObjectStore>,
    lifecycle: Arc<ReaderLifecycle<CountingStore>>,
    workspace: std::path::PathBuf,
    prepared: PreparedGeneration,
}

/// The shared-root state one native fixture builds its lifecycle over.
///
/// It exercises the checked startup scan with a real filesystem root and with a
/// scripted fallible entry source, without inventing production behaviour.
enum WorkspaceRoot {
    /// The prepared root is used directly.
    Ready,
    /// The root is genuinely absent at construction.
    Missing,
    /// The root is a regular file rather than a directory.
    NonDirectory,
    /// The root is a present symlink whose target is absent.
    BrokenSymlink,
    /// The root is real but scanned through scripted fallible entries.
    Scripted(Vec<std::io::Result<std::ffi::OsString>>),
}

/// One scripted fallible entry source for the startup scanner.
struct ScriptedWorkspaceSource {
    entries: std::vec::IntoIter<std::io::Result<std::ffi::OsString>>,
}

impl ScriptedWorkspaceSource {
    fn new(entries: Vec<std::io::Result<std::ffi::OsString>>) -> Self {
        Self {
            entries: entries.into_iter(),
        }
    }
}

impl super::reader::WorkspaceScanSource for ScriptedWorkspaceSource {
    fn next_name(&mut self) -> Option<std::io::Result<std::ffi::OsString>> {
        self.entries.next()
    }
}

impl World {
    async fn new(label: &str, target: u32, initially_committed: bool, readers: u8) -> Self {
        Self::build(label, target, initially_committed, readers, 1, 1, false).await
    }

    /// Build one fixture with an explicit bootstrap/materialization bound and an
    /// optional unattributable reader parent in the shared workspace root.
    async fn build(
        label: &str,
        target: u32,
        initially_committed: bool,
        readers: u8,
        bootstrap_slots: u8,
        materializations: u64,
        residue: bool,
    ) -> Self {
        Self::build_with_root(
            label,
            target,
            initially_committed,
            readers,
            bootstrap_slots,
            materializations,
            residue,
            WorkspaceRoot::Ready,
        )
        .await
    }

    /// Build one fixture whose shared root is in the supplied startup state.
    async fn build_with_root(
        label: &str,
        target: u32,
        initially_committed: bool,
        readers: u8,
        bootstrap_slots: u8,
        materializations: u64,
        residue: bool,
        root: WorkspaceRoot,
    ) -> Self {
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
        if residue {
            let stale = workspace.join("reader-op-999-1-0");
            std::fs::create_dir(&stale).unwrap();
            std::fs::write(stale.join("leftover"), b"unattributable").unwrap();
        }
        let store = Arc::new(CountingStore::new(Arc::clone(&fake)));
        let reader = assignment(target);
        let sha = [0x11; 32];
        let proof = Arc::new(NativeProof {
            observation_pause: Mutex::new(None),
            state: Mutex::new(ProofState {
                view: Arc::new(view(
                    reader,
                    SchemaVersion::INITIAL,
                    sha,
                    readers,
                    bootstrap_slots,
                )),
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
                recovery: initial_recovery(shard_id),
                enrollment_current: true,
                fail: false,
                observations: 0,
            }),
            async_observations: AtomicU64::new(0),
        });
        let owner = Arc::new(
            LocalOwner::new(
                roster_with(
                    profile_with(readers, bootstrap_slots),
                    share_with(materializations),
                ),
                nid(1),
                proof.clone(),
            )
            .unwrap(),
        );
        let lifecycle = match root {
            WorkspaceRoot::Scripted(entries) => {
                let mut source = ScriptedWorkspaceSource::new(entries);
                ReaderLifecycle::new_with_scan_source(
                    owner,
                    proof.clone(),
                    Arc::clone(&store),
                    ReaderConfig::new(&workspace),
                    &mut source,
                )
            }
            WorkspaceRoot::Missing => {
                std::fs::remove_dir_all(&workspace).unwrap();
                ReaderLifecycle::new(
                    owner,
                    proof.clone(),
                    Arc::clone(&store),
                    ReaderConfig::new(&workspace),
                )
            }
            WorkspaceRoot::NonDirectory => {
                std::fs::remove_dir_all(&workspace).unwrap();
                std::fs::write(&workspace, b"not a directory").unwrap();
                ReaderLifecycle::new(
                    owner,
                    proof.clone(),
                    Arc::clone(&store),
                    ReaderConfig::new(&workspace),
                )
            }
            WorkspaceRoot::BrokenSymlink => {
                std::fs::remove_dir_all(&workspace).unwrap();
                let absent = workspace.with_extension("absent-target");
                std::os::unix::fs::symlink(&absent, &workspace).unwrap();
                ReaderLifecycle::new(
                    owner,
                    proof.clone(),
                    Arc::clone(&store),
                    ReaderConfig::new(&workspace),
                )
            }
            WorkspaceRoot::Ready => ReaderLifecycle::new(
                owner,
                proof.clone(),
                Arc::clone(&store),
                ReaderConfig::new(&workspace),
            ),
        };
        Self {
            proof,
            store,
            fake,
            lifecycle: Arc::new(lifecycle),
            workspace,
            prepared,
        }
    }

    /// Construct an independent lifecycle over the same shared root and owner.
    ///
    /// Recovery from unattributable residue requires a newly constructed
    /// lifecycle whose own startup scan proves the root clean.
    fn rebuild_lifecycle(&self) -> Arc<ReaderLifecycle<CountingStore>> {
        Arc::new(ReaderLifecycle::new(
            Arc::clone(self.lifecycle.owner()),
            self.proof.clone(),
            Arc::clone(&self.store),
            ReaderConfig::new(&self.workspace),
        ))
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

async fn wait_records(world: &World, expected: usize) {
    super::test_wait::wait_records(
        world.lifecycle.owner(),
        expected,
        super::test_wait::LOCAL_WAIT_BOUND,
    )
    .await
    .unwrap_or_else(|error| panic!("{error}"));
}

async fn owner_wait_settled(world: &World, operation: super::LocalOperationId) {
    super::test_wait::wait_settled(
        world.lifecycle.owner(),
        operation,
        super::test_wait::LOCAL_WAIT_BOUND,
    )
    .await
    .unwrap_or_else(|error| panic!("{error}"));
}

async fn owner_wait_released(world: &World, operation: super::LocalOperationId) {
    super::test_wait::wait_released(
        world.lifecycle.owner(),
        operation,
        super::test_wait::LOCAL_WAIT_BOUND,
    )
    .await
    .unwrap_or_else(|error| panic!("{error}"));
}

/// One deterministic witness of the admission/drain transition boundary.
#[derive(Default)]
struct TransitionWitness {
    queued_records: AtomicU64,
    charged_reader_slots: AtomicU64,
    drain_entry_contended: AtomicBool,
}

/// Run one reconcile on a dedicated current-thread runtime inside a scope, so a
/// racing synchronous drain can block on the production transition boundary
/// without deadlocking the async test task.
fn reconcile_on_thread<'scope, 'env>(
    scope: &'scope std::thread::Scope<'scope, 'env>,
    lifecycle: &'env ReaderLifecycle<CountingStore>,
) -> std::thread::ScopedJoinHandle<'scope, Result<ReaderObservation, ReaderError>> {
    scope.spawn(|| {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("reader runtime")
            .block_on(lifecycle.reconcile(assignment(0)))
    })
}

fn scripted(names: &[&str]) -> WorkspaceRoot {
    WorkspaceRoot::Scripted(
        names
            .iter()
            .map(|name| Ok(std::ffi::OsString::from(*name)))
            .collect(),
    )
}

fn scripted_with_failure(clean: &str) -> WorkspaceRoot {
    WorkspaceRoot::Scripted(vec![
        Ok(std::ffi::OsString::from(clean)),
        Err(std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            "unreadable entry",
        )),
    ])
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
    recovering.proof.set_recovery(None);
    assert_eq!(
        recovering
            .lifecycle
            .reconcile(assignment(0))
            .await
            .unwrap_err(),
        ReaderError::Recovering
    );
    assert_eq!(
        recovering.store.get_keys().len(),
        0,
        "a closed recovery domain refuses before the cold QPUB read"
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
        query(pin.snapshot().unwrap(), "alpha"),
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
    let recovered = paused.lifecycle.status(assignment(0));
    assert_eq!(
        recovered.observation,
        ReaderObservation::Ready,
        "the valid recovery publishes readiness"
    );
    assert_eq!(
        recovered.target.and_then(|target| target.generation()),
        Some(generation(next.candidate().generation())),
        "the recovered operation names the installed successor generation"
    );
    assert_eq!(paused.lifecycle.core_opens(), 2);
    let pin = paused.lifecycle.pin(assignment(0)).await.unwrap();
    assert_eq!(query(pin.snapshot().unwrap(), "beta"), vec!["b".to_owned()]);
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
        query(old_pin.snapshot().unwrap(), "alpha"),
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
        query(old_pin.snapshot().unwrap(), "alpha"),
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
        query(old_pin.snapshot().unwrap(), "alpha"),
        vec!["a".to_owned()]
    );

    // A closed recovery gate and lost enrolment fence new pins while the old pin
    // keeps its original immutable data.
    world.set_pointer(&owner_only);
    world.proof.set_recovery(closed_recovery(shard(0)));
    assert_eq!(
        world.lifecycle.pin(assignment(0)).await.unwrap_err(),
        ReaderError::Recovering
    );
    assert_eq!(
        query(old_pin.snapshot().unwrap(), "alpha"),
        vec!["a".to_owned()]
    );
    world.proof.set_recovery(initial_recovery(shard(0)));
    world.proof.set_enrollment_current(false);
    assert_eq!(
        world.lifecycle.pin(assignment(0)).await.unwrap_err(),
        ReaderError::EnrollmentUnavailable
    );
    assert_eq!(
        query(old_pin.snapshot().unwrap(), "alpha"),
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
// N4b — typed recovery generation/operation agreement.
// ---------------------------------------------------------------------------

#[tokio::test]
async fn reader_n4b_typed_recovery_domain_generation_and_operation_agreement() {
    let world = World::new("n4b", 0, true, 4).await;
    assert_eq!(
        world.lifecycle.reconcile(assignment(0)).await.unwrap(),
        ReaderObservation::Ready
    );
    let old_pin = world.lifecycle.pin(assignment(0)).await.unwrap();
    let opens = world.lifecycle.core_opens();
    let data_gets = world.store.data_gets();

    let initial = world.pointer(0);
    let generation_two = recovered_pointer(&initial, 1);
    assert_eq!(
        generation_two.state(),
        crate::publication::PointerState::Normal
    );
    assert_eq!(generation_two.recovery_generation(), recovery(2));
    assert_eq!(
        generation_two.recovery_operation(),
        Some(recovery_operation(1))
    );
    assert_eq!(generation_two.committed(), initial.committed());

    // A legitimately reopened generation-two gate and QPUB match: the retained
    // committed descriptor is reused without a Core open or data download.
    world.set_pointer(&generation_two);
    world.proof.set_recovery(completed_recovery(shard(0), 1));
    assert_eq!(
        world.lifecycle.reconcile(assignment(0)).await.unwrap(),
        ReaderObservation::Ready
    );
    assert_eq!(
        world.lifecycle.core_opens(),
        opens,
        "no additional Core open"
    );
    assert_eq!(world.store.data_gets(), data_gets, "no data download");
    let reopened_pin = world.lifecycle.pin(assignment(0)).await.unwrap();
    assert_eq!(
        query(reopened_pin.snapshot().unwrap(), "alpha"),
        vec!["a".to_owned()]
    );

    // Only the gate changes: the initial generation-one NORMAL record is valid
    // but disagrees with the generation-two QPUB. Both existing-reader reuse and
    // a fresh pin refuse without a false Ready/Empty or extra physical work.
    world.proof.set_recovery(initial_recovery(shard(0)));
    assert_eq!(
        world.lifecycle.reconcile(assignment(0)).await.unwrap_err(),
        ReaderError::Recovering
    );
    assert_eq!(
        world.lifecycle.pin(assignment(0)).await.unwrap_err(),
        ReaderError::Recovering
    );
    assert_eq!(world.lifecycle.core_opens(), opens);
    assert_eq!(world.store.data_gets(), data_gets);
    assert_ne!(
        world.lifecycle.status(assignment(0)).observation,
        ReaderObservation::Ready
    );
    assert_ne!(
        world.lifecycle.status(assignment(0)).observation,
        ReaderObservation::Empty
    );
    assert_eq!(
        query(old_pin.snapshot().unwrap(), "alpha"),
        vec!["a".to_owned()]
    );
    assert_eq!(
        query(reopened_pin.snapshot().unwrap(), "alpha"),
        vec!["a".to_owned()]
    );

    // Restoring exact agreement restores readiness without new physical work.
    world.proof.set_recovery(completed_recovery(shard(0), 1));
    assert_eq!(
        world.lifecycle.reconcile(assignment(0)).await.unwrap(),
        ReaderObservation::Ready
    );
    assert_eq!(world.lifecycle.core_opens(), opens);
    assert_eq!(world.store.data_gets(), data_gets);

    // The reverse disagreement is also refused: a completed later gate cannot
    // approve an earlier generation-one QPUB.
    world.set_pointer(&initial);
    assert_eq!(
        world.lifecycle.reconcile(assignment(0)).await.unwrap_err(),
        ReaderError::Recovering
    );
    assert_eq!(world.lifecycle.core_opens(), opens);

    // A later completed generation with the same descriptor is likewise reused.
    world.set_pointer(&generation_two);
    let generation_three = recovered_pointer(&generation_two, 2);
    world.set_pointer(&generation_three);
    world.proof.set_recovery(completed_recovery(shard(0), 2));
    assert_eq!(
        world.lifecycle.reconcile(assignment(0)).await.unwrap(),
        ReaderObservation::Ready
    );
    assert_eq!(world.lifecycle.core_opens(), opens);
    assert_eq!(world.store.data_gets(), data_gets);
    let later_pin = world.lifecycle.pin(assignment(0)).await.unwrap();
    assert_eq!(
        query(later_pin.snapshot().unwrap(), "alpha"),
        vec!["a".to_owned()]
    );

    // A generation-two pointer still disagrees with the generation-three gate.
    world.set_pointer(&generation_two);
    assert_eq!(
        world.lifecycle.reconcile(assignment(0)).await.unwrap_err(),
        ReaderError::Recovering
    );
    assert_eq!(world.lifecycle.core_opens(), opens);

    drop(later_pin);
    drop(reopened_pin);
    drop(old_pin);
}

#[test]
fn reader_n4b_recovery_domain_rejects_invalid_control_values() {
    let shard_id = shard(0);
    let initial = crate::catalog::codec::RecoveryControl::initial(shard_id);
    assert!(RecoveryDomain::from_control(shard_id, &initial).is_some());
    assert!(
        RecoveryDomain::from_control(shard(1), &initial).is_none(),
        "a gate for another shard never opens this shard's domain"
    );

    let mut later_without_operation = initial.clone();
    later_without_operation.effective_generation = 2;
    assert!(RecoveryDomain::from_control(shard_id, &later_without_operation).is_none());

    let mut closed = initial.clone();
    closed.phase = crate::catalog::codec::PHASE_FENCING;
    assert!(RecoveryDomain::from_control(shard_id, &closed).is_none());

    let mut invalid_operation = initial.clone();
    invalid_operation.effective_generation = 2;
    invalid_operation.operation = Some([0; 16]);
    assert!(RecoveryDomain::from_control(shard_id, &invalid_operation).is_none());

    let mut wrong_target = initial;
    wrong_target.effective_generation = 2;
    wrong_target.operation = Some(*recovery_operation(2).as_bytes());
    assert!(RecoveryDomain::from_control(shard_id, &wrong_target).is_none());

    // The canonical codec rejects the same malformed operation pair before a
    // decoded control can ever reach the reader.
    assert!(
        crate::catalog::codec::RecoveryControl::operational(
            shard_id,
            crate::catalog::codec::PHASE_NORMAL,
            [0; 16],
        )
        .is_err()
    );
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
    let old_operation = old_pin.operation();
    drop(old_pin);
    // Actual release of the exact predecessor is observed before the successor
    // opens, including its charge and private workspace.
    owner_wait_released(&world, old_operation).await;
    assert!(world.lifecycle.owner().operation(old_operation).is_none());
    assert_eq!(world.lifecycle.owner().snapshot().records, 0);
    assert_eq!(world.lifecycle.owner().snapshot().held.reader_slots(), 0);
    assert_eq!(workspace_entries(&world.workspace), 0);
    assert!(!world.lifecycle.owner().snapshot().cleanup_pending);
    assert_eq!(
        world.lifecycle.reconcile(assignment(0)).await.unwrap(),
        ReaderObservation::Ready
    );
    assert_eq!(world.lifecycle.core_opens(), 2);
    let pin = world.lifecycle.pin(assignment(0)).await.unwrap();
    assert_eq!(query(pin.snapshot().unwrap(), "beta"), vec!["b".to_owned()]);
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
async fn reader_n5_pinned_empty_blocks_first_commit_until_release() {
    let world = World::new("n5-empty-first-commit", 0, false, 1).await;
    assert_eq!(
        world.lifecycle.reconcile(assignment(0)).await.unwrap(),
        ReaderObservation::Empty
    );
    let empty_pin = world.lifecycle.pin(assignment(0)).await.unwrap();
    assert!(empty_pin.is_empty());
    assert_eq!(
        world.lifecycle.owner().snapshot().held.reader_slots(),
        1,
        "the one-slot Empty capability is charged while pinned"
    );
    assert_eq!(world.lifecycle.core_opens(), 0);

    // The first committed QPUB appears while the Empty pin still owns the only
    // slot, so the successor cannot overlap and is refused before Core work.
    world.set_pointer(&committed_pointer(shard(0), &world.prepared, 0xa1, 1));
    assert_eq!(
        world.lifecycle.reconcile(assignment(0)).await.unwrap_err(),
        ReaderError::Capacity
    );
    assert!(empty_pin.is_empty(), "the Empty pin keeps its exact target");
    assert_eq!(
        world.lifecycle.owner().snapshot().held.reader_slots(),
        1,
        "no false release happens at capacity"
    );
    assert_eq!(world.lifecycle.core_opens(), 0);
    let observation = world.lifecycle.status(assignment(0)).observation;
    assert_eq!(observation, ReaderObservation::Unavailable);
    assert_ne!(observation, ReaderObservation::Released);

    // Actual release of the Empty pin is observed before the exact first commit
    // is selected and opened from fresh proof and QPUB.
    let empty_operation = empty_pin.operation();
    drop(empty_pin);
    owner_wait_released(&world, empty_operation).await;
    assert_eq!(world.lifecycle.owner().snapshot().records, 0);
    assert_eq!(
        world.lifecycle.reconcile(assignment(0)).await.unwrap(),
        ReaderObservation::Ready
    );
    assert_eq!(world.lifecycle.core_opens(), 1);
    let pin = world.lifecycle.pin(assignment(0)).await.unwrap();
    assert_eq!(
        query(pin.snapshot().unwrap(), "alpha"),
        vec!["a".to_owned()]
    );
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
    let admitted_id = Arc::new(Mutex::new(None));
    let owner = Arc::clone(world.lifecycle.owner());
    let witness = Arc::clone(&admitted_id);
    world.lifecycle.set_transition_probes(TransitionProbes {
        after_admission: Some(Box::new(move || {
            let operations = owner.assignment_operations(assignment(0));
            assert_eq!(operations.len(), 1, "one admitted failed-open identity");
            let id = operations[0];
            assert!(
                owner.operation(id).is_some(),
                "the failed-open identity is observed while retained"
            );
            *witness.lock().expect("failed-open witness lock") = Some(id);
        })),
        ..TransitionProbes::default()
    });
    assert_eq!(
        world.lifecycle.reconcile(assignment(0)).await.unwrap_err(),
        ReaderError::OpenFailed
    );
    let failed_operation = admitted_id
        .lock()
        .expect("failed-open witness lock")
        .take()
        .expect("after-admission witness captured the exact failed-open identity");
    assert_eq!(workspace_entries(&world.workspace), 0);
    owner_wait_released(&world, failed_operation).await;
    assert!(
        world
            .lifecycle
            .owner()
            .operation(failed_operation)
            .is_none()
    );
    assert_eq!(world.lifecycle.owner().snapshot().records, 0);
    assert!(!world.lifecycle.owner().snapshot().cleanup_pending);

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

#[tokio::test]
async fn reader_n5_delayed_cleanup_and_retained_pin_require_exact_release() {
    // A controlled cleanup refusal retains the exact predecessor record, its
    // charge and its private parent until an explicit verified retry.
    let world = World::new("n5-delayed-cleanup", 0, true, 1).await;
    assert_eq!(
        world.lifecycle.reconcile(assignment(0)).await.unwrap(),
        ReaderObservation::Ready
    );
    let pin = world.lifecycle.pin(assignment(0)).await.unwrap();
    let predecessor = pin.operation();
    assert_eq!(world.lifecycle.owner().snapshot().held.reader_slots(), 1);
    assert_eq!(workspace_entries(&world.workspace), 1);
    let next = world.prepare_next(0, "b", "beta").await;
    world.set_pointer(&successor_pointer(&world.pointer(0), &next, 0xb8));
    assert_eq!(
        world.lifecycle.reconcile(assignment(0)).await.unwrap_err(),
        ReaderError::Capacity,
        "the pinned predecessor blocks the successor before cleanup"
    );
    assert_eq!(world.lifecycle.core_opens(), 1);
    world.lifecycle.fail_next_cleanup();
    drop(pin);
    assert_eq!(
        world.lifecycle.owner().pending_cleanup(assignment(0)),
        Some(predecessor),
        "the exact predecessor remains quarantined"
    );
    assert!(world.lifecycle.owner().operation(predecessor).is_some());
    assert_eq!(world.lifecycle.owner().snapshot().held.reader_slots(), 1);
    assert_eq!(workspace_entries(&world.workspace), 1);
    assert!(world.lifecycle.owner().snapshot().cleanup_pending);

    // The successor cannot consume the retained charge or parent while the
    // refused cleanup remains unresolved.
    assert_eq!(
        world.lifecycle.reconcile(assignment(0)).await.unwrap_err(),
        ReaderError::CleanupPending
    );
    assert_eq!(world.lifecycle.core_opens(), 1);

    let error = super::test_wait::wait_released(
        world.lifecycle.owner(),
        predecessor,
        Duration::from_millis(50),
    )
    .await
    .unwrap_err();
    assert!(
        error.contains("wait_released")
            && error.contains(&format!("operation={predecessor:?}"))
            && error.contains("expected=released")
            && error.contains("last_record=Some")
            && error.contains("CleanupPending")
            && error.contains("last_owner_snapshot"),
        "{error}"
    );
    assert!(world.lifecycle.owner().operation(predecessor).is_some());
    assert_eq!(workspace_entries(&world.workspace), 1);

    world.lifecycle.retry_cleanup(assignment(0)).unwrap();
    owner_wait_released(&world, predecessor).await;
    assert!(world.lifecycle.owner().operation(predecessor).is_none());
    assert_eq!(world.lifecycle.owner().snapshot().records, 0);
    assert_eq!(world.lifecycle.owner().snapshot().held.reader_slots(), 0);
    assert_eq!(workspace_entries(&world.workspace), 0);
    assert!(!world.lifecycle.owner().snapshot().cleanup_pending);
    assert_eq!(
        world.lifecycle.reconcile(assignment(0)).await.unwrap(),
        ReaderObservation::Ready
    );
    assert_eq!(world.lifecycle.core_opens(), 2);
    let successor = world.lifecycle.pin(assignment(0)).await.unwrap();
    assert_eq!(
        query(successor.snapshot().unwrap(), "beta"),
        vec!["b".to_owned()]
    );
    drop(successor);

    // A retained pin separately prevents release, names the same exact record
    // in the bounded wait diagnostic and releases only after it is dropped.
    let held = World::new("n5-retained-pin-release", 0, true, 1).await;
    assert_eq!(
        held.lifecycle.reconcile(assignment(0)).await.unwrap(),
        ReaderObservation::Ready
    );
    let retained = held.lifecycle.pin(assignment(0)).await.unwrap();
    let retained_id = retained.operation();
    held.lifecycle.cancel(assignment(0)).unwrap();
    let record = held
        .lifecycle
        .owner()
        .operation(retained_id)
        .expect("retained pin keeps the exact record");
    assert_eq!(record.phase, super::Phase::Retiring);
    assert_eq!(record.pins, 1);
    let error = super::test_wait::wait_released(
        held.lifecycle.owner(),
        retained_id,
        Duration::from_millis(50),
    )
    .await
    .unwrap_err();
    assert!(
        error.contains("wait_released")
            && error.contains(&format!("operation={retained_id:?}"))
            && error.contains("expected=released")
            && error.contains("pins: 1")
            && error.contains("last_owner_snapshot"),
        "{error}"
    );
    assert_eq!(held.lifecycle.owner().snapshot().held.reader_slots(), 1);
    assert_eq!(workspace_entries(&held.workspace), 1);
    drop(retained);
    owner_wait_released(&held, retained_id).await;
    assert!(held.lifecycle.owner().operation(retained_id).is_none());
    assert_eq!(held.lifecycle.owner().snapshot().records, 0);
    assert_eq!(held.lifecycle.owner().snapshot().held.reader_slots(), 0);
    assert_eq!(workspace_entries(&held.workspace), 0);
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
    let enrollment = world.lifecycle.enrollment_checks();
    let assignments = world.lifecycle.assignment_checks();
    let recovery = world.lifecycle.recovery_checks();
    // Independent boundary observations: the forwarding provider counts the
    // exact pointer GETs and the authority fixture counts its own observations.
    let authority = world.proof.async_observations();
    let pointer = pointer_key(shard(0)).unwrap().as_str().to_owned();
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
    // Each required component is counted separately instead of one synthetic
    // aggregate increment.
    assert_eq!(world.lifecycle.qpub_reads(), qpub + 100);
    assert_eq!(
        world.store.admitted_bytes(&pointer).len(),
        100,
        "one admitted 512-byte pointer GET per reconcile"
    );
    assert!(
        world
            .store
            .admitted_bytes(&pointer)
            .iter()
            .all(|bytes| *bytes == 512)
    );
    assert_eq!(world.proof.async_observations(), authority + 100);
    assert_eq!(
        world.lifecycle.evidence_observations(),
        evidence + 100,
        "fresh authority observation on every reconcile"
    );
    assert_eq!(world.lifecycle.enrollment_checks(), enrollment + 100);
    assert_eq!(world.lifecycle.assignment_checks(), assignments + 100);
    assert_eq!(world.lifecycle.recovery_checks(), recovery + 100);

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
        query(pin.snapshot().unwrap(), "gamma"),
        vec!["c".to_owned()]
    );
}

// ---------------------------------------------------------------------------
// N7 — pin ownership: charge and workspace live exactly as long as the pin.
// ---------------------------------------------------------------------------

#[tokio::test]
async fn reader_n7_pin_owns_charge_and_workspace_for_its_lifetime() {
    let world = World::new("n7", 0, true, 2).await;
    assert_eq!(
        world.lifecycle.reconcile(assignment(0)).await.unwrap(),
        ReaderObservation::Ready
    );
    assert_eq!(world.lifecycle.core_opens(), 1);
    assert_eq!(
        workspace_entries(&world.workspace),
        1,
        "one operation-owned private parent"
    );

    let pin = world.lifecycle.pin(assignment(0)).await.unwrap();
    assert_eq!(pin.operation().assignment(), assignment(0));
    assert!(!pin.is_empty());
    assert!(pin.target().generation().is_some());
    assert!(format!("{pin:?}").contains("ReaderPin"));
    // The snapshot is borrowed from the pin: it cannot be retained past it.
    let snapshot: &ReaderSnapshot = pin.snapshot().expect("committed snapshot");
    assert_eq!(query(snapshot, "alpha"), vec!["a".to_owned()]);
    assert_eq!(
        world.lifecycle.owner().snapshot().held.reader_slots(),
        1,
        "the pin retains its reader charge"
    );
    assert_eq!(workspace_entries(&world.workspace), 1);

    // Cancelling while pinned closes new acquisition but keeps the exact
    // physical reader, its charge and its workspace for the retained pin.
    world.lifecycle.cancel(assignment(0)).unwrap();
    assert_eq!(
        world.lifecycle.owner().snapshot().held.reader_slots(),
        1,
        "a retained pin keeps the charge"
    );
    assert_eq!(workspace_entries(&world.workspace), 1);
    assert_eq!(
        query(pin.snapshot().unwrap(), "alpha"),
        vec!["a".to_owned()]
    );
    assert_ne!(
        world.lifecycle.status(assignment(0)).observation,
        ReaderObservation::Ready
    );

    // Physical release follows the pin, never precedes its reader use.
    let pin_operation = pin.operation();
    drop(pin);
    owner_wait_released(&world, pin_operation).await;
    assert_eq!(world.lifecycle.owner().snapshot().records, 0);
    assert_eq!(world.lifecycle.owner().snapshot().held.reader_slots(), 0);
    assert_eq!(
        workspace_entries(&world.workspace),
        0,
        "the private parent is removed only after the pin ends"
    );
    assert!(!world.lifecycle.owner().snapshot().cleanup_pending);
}

// ---------------------------------------------------------------------------
// N8 — verified cleanup, exact quarantined retry and shared-root safety.
// ---------------------------------------------------------------------------

#[tokio::test]
async fn reader_n5_workspace_cleanup_is_verified_and_retried_exactly() {
    let world = World::new("n5-cleanup-exact", 0, true, 2).await;
    // A pre-existing sibling in the shared root is never removed by D05.
    let sibling = world.workspace.join("operator-notes");
    std::fs::create_dir(&sibling).unwrap();
    std::fs::write(sibling.join("keep"), b"keep").unwrap();

    assert_eq!(
        world.lifecycle.reconcile(assignment(0)).await.unwrap(),
        ReaderObservation::Ready
    );
    let old_pin = world.lifecycle.pin(assignment(0)).await.unwrap();
    let next = world.prepare_next(0, "b", "beta").await;
    world.set_pointer(&successor_pointer(&world.pointer(0), &next, 0xb8));
    // The predecessor's exact workspace removal is refused once.
    world.lifecycle.fail_next_workspace_removal();
    assert_eq!(
        world.lifecycle.reconcile(assignment(0)).await.unwrap(),
        ReaderObservation::Ready,
        "the successor overlaps the pinned predecessor"
    );
    assert_eq!(
        workspace_entries(&world.workspace),
        3,
        "two parents + sibling"
    );
    assert_eq!(
        query(old_pin.snapshot().unwrap(), "alpha"),
        vec!["a".to_owned()]
    );

    // Releasing the predecessor attempts the verified removal and retains its
    // quarantine, charge and physical parent when the boundary refuses.
    let old_operation = old_pin.operation();
    drop(old_pin);
    let pending = world.lifecycle.owner().pending_cleanup(assignment(0));
    assert_eq!(
        pending,
        Some(old_operation),
        "the exact predecessor is quarantined"
    );
    assert!(world.lifecycle.owner().snapshot().cleanup_pending);
    assert_eq!(
        workspace_entries(&world.workspace),
        3,
        "the refused parent is still physically present"
    );
    assert_ne!(
        world.lifecycle.status(assignment(0)).observation,
        ReaderObservation::Released
    );

    // A new target cannot consume the quarantined predecessor's charge or
    // erase its exact identity while workspace removal is unverified.
    let third = prepare(&world.fake, &world.workspace, shard(0), &[("c", "gamma")]).await;
    world.set_pointer(&successor_pointer(&world.pointer(0), &third, 0xb9));
    let opens_before_refusal = world.lifecycle.core_opens();
    assert_eq!(
        world.lifecycle.reconcile(assignment(0)).await.unwrap_err(),
        ReaderError::CleanupPending
    );
    assert_eq!(world.lifecycle.core_opens(), opens_before_refusal);
    assert_eq!(
        world.lifecycle.owner().pending_cleanup(assignment(0)),
        pending
    );
    assert_eq!(world.lifecycle.owner().snapshot().held.reader_slots(), 2);

    // A refused retry keeps the same quarantine and reports it instead of
    // converting the failure into a release.
    world.lifecycle.fail_next_workspace_removal();
    assert_eq!(
        world.lifecycle.retry_cleanup(assignment(0)).unwrap_err(),
        ReaderError::CleanupPending
    );
    assert_eq!(workspace_entries(&world.workspace), 3);
    // The retry addresses that exact retiring operation and verifies absence
    // without disturbing the active successor.
    world.lifecycle.retry_cleanup(assignment(0)).unwrap();
    owner_wait_released(&world, old_operation).await;
    assert_eq!(
        workspace_entries(&world.workspace),
        2,
        "only the quarantined parent was removed"
    );
    assert!(!world.lifecycle.owner().snapshot().cleanup_pending);
    assert_eq!(world.lifecycle.owner().snapshot().records, 1);
    assert!(sibling.join("keep").exists(), "the sibling survives");
    assert_eq!(
        world.lifecycle.reconcile(assignment(0)).await.unwrap(),
        ReaderObservation::Ready,
        "verified retry permits the next exact target"
    );
    assert_eq!(world.lifecycle.core_opens(), opens_before_refusal + 1);
    let pin = world.lifecycle.pin(assignment(0)).await.unwrap();
    assert_eq!(query(pin.snapshot().unwrap(), "beta"), vec!["b".to_owned()]);
    let successor_operation = pin.operation();
    drop(pin);

    // The drained successor removes only its own parent.
    world.lifecycle.shutdown();
    owner_wait_released(&world, successor_operation).await;
    assert_eq!(world.lifecycle.owner().snapshot().records, 0);
    assert_eq!(workspace_names(&world.workspace), vec!["operator-notes"]);
    assert!(sibling.join("keep").exists());
}

#[tokio::test]
async fn reader_n5_partial_open_failure_leaves_no_private_parent() {
    // A failed committed open removes its exact parent and releases its charge.
    let world = World::new("n5-partial", 0, true, 2).await;
    let pointer = world.pointer(0);
    let committed = pointer.committed().unwrap();
    let manifest_key =
        crate::publication::manifest_key(shard(0), committed.generation(), committed.manifest())
            .unwrap();
    world.store.set_missing(manifest_key.as_str().to_owned());
    let sibling = world.workspace.join("keep-me");
    std::fs::create_dir(&sibling).unwrap();
    assert_eq!(
        world.lifecycle.reconcile(assignment(0)).await.unwrap_err(),
        ReaderError::OpenFailed
    );
    wait_records(&world, 0).await;
    assert_eq!(workspace_names(&world.workspace), vec!["keep-me"]);
    assert!(!world.lifecycle.owner().snapshot().cleanup_pending);
}

// ---------------------------------------------------------------------------
// N9 — cancellation during a dispatched request after a partial workspace.
// ---------------------------------------------------------------------------

#[tokio::test]
async fn reader_n5_cancelled_open_cleans_verified_without_ready() {
    let world = World::new("n5-cancel", 0, true, 2).await;
    let (arrived, release) = world.store.arm_pause();
    let target = assignment(0);
    let task = world.lifecycle.reconcile(target);
    let (result, ()) = tokio::join!(task, async {
        arrived.await.expect("dispatched data GET");
        // The private parent is physically observable while the request is in
        // flight, and the request has actually reached the provider.
        assert_eq!(workspace_entries(&world.workspace), 1);
        assert!(world.store.data_gets() >= 1);
        let drain = world.lifecycle.shutdown();
        assert!(matches!(drain, super::DrainOutcome::Pending { .. }));
        assert_ne!(
            world.lifecycle.status(target).observation,
            ReaderObservation::Ready
        );
        release.send(()).expect("release the paused data GET");
    });
    assert_eq!(result.unwrap_err(), ReaderError::Cancelled);
    assert_eq!(world.lifecycle.core_opens(), 1);
    wait_records(&world, 0).await;
    assert_eq!(
        workspace_entries(&world.workspace),
        0,
        "the cancelled open cleaned its exact parent"
    );
    assert!(!world.lifecycle.owner().snapshot().cleanup_pending);
    assert_ne!(
        world.lifecycle.status(assignment(0)).observation,
        ReaderObservation::Ready
    );
}

// ---------------------------------------------------------------------------
// N10 — two-slot overlap charges and parents are physically simultaneous.
// ---------------------------------------------------------------------------

#[tokio::test]
async fn reader_n5_two_slot_overlap_charges_both_physical_readers() {
    let world = World::build("n5-overlap", 0, true, 2, 2, 2, false).await;
    assert_eq!(
        world.lifecycle.reconcile(assignment(0)).await.unwrap(),
        ReaderObservation::Ready
    );
    let old_pin = world.lifecycle.pin(assignment(0)).await.unwrap();
    let next = world.prepare_next(0, "b", "beta").await;
    world.set_pointer(&successor_pointer(&world.pointer(0), &next, 0xb8));
    assert_eq!(
        world.lifecycle.reconcile(assignment(0)).await.unwrap(),
        ReaderObservation::Ready,
        "the successor overlaps the pinned predecessor"
    );
    assert_eq!(world.lifecycle.core_opens(), 2);

    // Both physical readers, both charges and both private parents coexist.
    let snapshot = world.lifecycle.owner().snapshot();
    assert_eq!(snapshot.held.reader_slots(), 2);
    assert_eq!(snapshot.held.memory_mib(), 2 * 2 * 512);
    assert_eq!(snapshot.held.workspace_mib(), 2 * 3 * 512);
    assert!(snapshot.peak.reader_slots() >= 2);
    assert!(snapshot.peak.workspace_mib() >= 2 * 3 * 512);
    assert_eq!(workspace_entries(&world.workspace), 2);
    assert_eq!(
        query(old_pin.snapshot().unwrap(), "alpha"),
        vec!["a".to_owned()]
    );

    // Releasing the predecessor returns exactly its own charge and parent.
    let old_operation = old_pin.operation();
    drop(old_pin);
    owner_wait_released(&world, old_operation).await;
    assert_eq!(world.lifecycle.owner().snapshot().held.reader_slots(), 1);
    assert_eq!(workspace_entries(&world.workspace), 1);
    let pin = world.lifecycle.pin(assignment(0)).await.unwrap();
    assert_eq!(query(pin.snapshot().unwrap(), "beta"), vec!["b".to_owned()]);
    assert_eq!(world.lifecycle.owner().snapshot().held.reader_slots(), 1);
}

// ---------------------------------------------------------------------------
// N11 — observations require active B2 state and complete physical release.
// ---------------------------------------------------------------------------

#[tokio::test]
async fn reader_n11_status_requires_active_state_and_complete_release() {
    // A failed freshness observation closes Ready but keeps the old pin exact.
    let world = World::new("n11-freshness", 0, true, 2).await;
    assert_eq!(
        world.lifecycle.reconcile(assignment(0)).await.unwrap(),
        ReaderObservation::Ready
    );
    let pin = world.lifecycle.pin(assignment(0)).await.unwrap();
    let valid = world.pointer(0);
    world.set_pointer(&owner_pointer(shard(0), 1));
    assert_eq!(
        world.lifecycle.reconcile(assignment(0)).await.unwrap_err(),
        ReaderError::TargetRegression
    );
    assert_eq!(
        world.lifecycle.status(assignment(0)).observation,
        ReaderObservation::Unavailable,
        "a failed freshness observation is never Ready"
    );
    assert_eq!(
        query(pin.snapshot().unwrap(), "alpha"),
        vec!["a".to_owned()]
    );
    // A matching fresh observation clears the fence and reuses the reader.
    world.set_pointer(&valid);
    let opens = world.lifecycle.core_opens();
    assert_eq!(
        world.lifecycle.reconcile(assignment(0)).await.unwrap(),
        ReaderObservation::Ready
    );
    assert_eq!(world.lifecycle.core_opens(), opens, "no reopen");
    drop(pin);

    // A rollover is never a release: the successor keeps the assignment owned.
    let roll = World::new("n11-rollover", 0, true, 2).await;
    assert_eq!(
        roll.lifecycle.reconcile(assignment(0)).await.unwrap(),
        ReaderObservation::Ready
    );
    let old_pin = roll.lifecycle.pin(assignment(0)).await.unwrap();
    let next = roll.prepare_next(0, "b", "beta").await;
    roll.set_pointer(&successor_pointer(&roll.pointer(0), &next, 0xb9));
    assert_eq!(
        roll.lifecycle.reconcile(assignment(0)).await.unwrap(),
        ReaderObservation::Ready
    );
    let new_pin = roll.lifecycle.pin(assignment(0)).await.unwrap();
    roll.lifecycle.begin_drain();
    assert_eq!(
        roll.lifecycle.status(assignment(0)).observation,
        ReaderObservation::Draining,
        "an owned successor is never Released"
    );
    let old_operation = old_pin.operation();
    let new_operation = new_pin.operation();
    drop(old_pin);
    owner_wait_released(&roll, old_operation).await;
    assert_eq!(
        roll.lifecycle.status(assignment(0)).observation,
        ReaderObservation::Draining
    );
    drop(new_pin);
    roll.lifecycle.shutdown();
    owner_wait_released(&roll, new_operation).await;
    assert_eq!(roll.lifecycle.owner().snapshot().records, 0);
    assert_eq!(
        roll.lifecycle.status(assignment(0)).observation,
        ReaderObservation::Released,
        "only an explicit local drain with every release is Released"
    );
}

/// N11b — a successful replacement installation clears the exact fence left by
/// a failed freshness observation before any new pin can observe readiness.
///
/// The predecessor stays pinned across the failure and the successor open, so a
/// cleared fence must name the same exact assignment while both physical readers
/// and both private parents remain live. Readiness is asserted through the
/// installed B2 operation and generation before the successor pin.
#[tokio::test]
async fn reader_n11_recovered_replacement_is_ready_before_pin() {
    let world = World::build("n11-recovered-replacement", 0, true, 2, 2, 2, false).await;
    assert_eq!(
        world.lifecycle.reconcile(assignment(0)).await.unwrap(),
        ReaderObservation::Ready
    );
    let first_operation = world
        .lifecycle
        .status(assignment(0))
        .operation
        .expect("first installed operation");
    let old_pin = world.lifecycle.pin(assignment(0)).await.unwrap();
    assert_eq!(
        query(old_pin.snapshot().unwrap(), "alpha"),
        vec!["a".to_owned()]
    );
    let opens = world.lifecycle.core_opens();

    // A genuine failed freshness observation closes new readiness while the
    // exact predecessor pin, charge and private parent stay live.
    world.proof.set_fail(true);
    assert_eq!(
        world.lifecycle.reconcile(assignment(0)).await.unwrap_err(),
        ReaderError::Proof(ProofFailure::SourceUnavailable)
    );
    assert_eq!(
        world.lifecycle.status(assignment(0)).observation,
        ReaderObservation::Unavailable,
        "a failed freshness observation is never Ready"
    );
    assert_eq!(world.lifecycle.owner().snapshot().held.reader_slots(), 1);
    world.proof.set_fail(false);

    // A valid prepared successor is installed while the predecessor is pinned,
    // so the successful installation must clear its own exact fence.
    let next = world.prepare_next(0, "b", "beta").await;
    let expected = generation(next.candidate().generation());
    world.set_pointer(&successor_pointer(&world.pointer(0), &next, 0xba));
    assert_eq!(
        world.lifecycle.reconcile(assignment(0)).await.unwrap(),
        ReaderObservation::Ready,
        "the successor installation succeeds"
    );

    let status = world.lifecycle.status(assignment(0));
    assert_eq!(
        status.observation,
        ReaderObservation::Ready,
        "a successful replacement clears the exact failed-freshness fence"
    );
    assert_ne!(
        status.operation,
        Some(first_operation),
        "the successor is a new B2 operation"
    );
    assert_eq!(
        status.target.and_then(|target| target.generation()),
        Some(expected),
        "status names the installed successor generation"
    );
    assert_eq!(
        world.lifecycle.core_opens(),
        opens + 1,
        "one overlapped Core open"
    );

    // Readiness precedes the new pin, and both physical readers coexist.
    let snapshot = world.lifecycle.owner().snapshot();
    assert_eq!(snapshot.held.reader_slots(), 2);
    assert!(snapshot.peak.reader_slots() >= 2);
    assert_eq!(workspace_entries(&world.workspace), 2);
    let new_pin = world.lifecycle.pin(assignment(0)).await.unwrap();
    assert_eq!(
        query(new_pin.snapshot().unwrap(), "beta"),
        vec!["b".to_owned()]
    );
    assert_eq!(
        world.lifecycle.status(assignment(0)).observation,
        ReaderObservation::Ready,
        "the pinned successor is still Ready, never Released"
    );
    assert_eq!(
        query(old_pin.snapshot().unwrap(), "alpha"),
        vec!["a".to_owned()],
        "the retained predecessor keeps its exact snapshot"
    );

    // Releasing the predecessor returns exactly its own charge and parent.
    let old_operation = old_pin.operation();
    drop(old_pin);
    owner_wait_released(&world, old_operation).await;
    assert_eq!(world.lifecycle.owner().snapshot().held.reader_slots(), 1);
    assert_eq!(workspace_entries(&world.workspace), 1);
    drop(new_pin);
}

// ---------------------------------------------------------------------------
// N12 — bounded history, residue refusal and independent progress.
// ---------------------------------------------------------------------------

#[tokio::test]
async fn reader_n12_lifecycle_history_stays_within_the_reader_bound() {
    let world = World::build("n12", 0, true, 2, 2, 2, false).await;
    // A sibling shard reader stays pinned for the whole rollover sequence, so it
    // is an exact live identity that history pruning must never discard.
    let sibling = prepare(&world.fake, &world.workspace, shard(1), &[("z", "zeta")]).await;
    world.fake.insert_raw(
        &pointer_key(shard(1)).unwrap(),
        &committed_pointer(shard(1), &sibling, 0xc1, 1)
            .encode()
            .unwrap(),
    );
    assert_eq!(
        world.lifecycle.reconcile(assignment(1)).await.unwrap(),
        ReaderObservation::Ready
    );
    let live_pin = world.lifecycle.pin(assignment(1)).await.unwrap();
    let live_operations = world.lifecycle.owner().assignment_operations(assignment(1));
    assert!(!live_operations.is_empty());
    assert_live_history(&world, &[assignment(0), assignment(1)]);
    assert_eq!(
        query(live_pin.snapshot().unwrap(), "zeta"),
        vec!["z".to_owned()]
    );

    let mut base = quervant_core::remote::RemoteBaseGeneration::Committed(
        quervant_core::remote::RemoteGeneration::new(
            world.prepared.candidate().generation(),
            world.prepared.candidate().manifest(),
        )
        .unwrap(),
    );
    // Twenty rollovers exceed the sixteen-record history bound with no status or
    // cleanup call in between, while the pinned sibling identity stays live.
    for round in 0..20u8 {
        let key = format!("k{round}");
        let body = format!("v{round}");
        let next = prepare_from_base(
            &world.fake,
            &world.workspace,
            shard(0),
            base,
            &[(key.as_str(), body.as_str())],
        )
        .await;
        world.set_pointer(&successor_pointer(&world.pointer(0), &next, 0x40 + round));
        assert_eq!(
            world.lifecycle.reconcile(assignment(0)).await.unwrap(),
            ReaderObservation::Ready
        );
        base = quervant_core::remote::RemoteBaseGeneration::Committed(
            quervant_core::remote::RemoteGeneration::new(
                next.candidate().generation(),
                next.candidate().manifest(),
            )
            .unwrap(),
        );
        assert!(
            world.lifecycle.known_records() <= super::MAX_READER_RECORDS,
            "history exceeded the configured reader bound in round {round}"
        );
        assert_live_history(&world, &[assignment(0), assignment(1)]);
        assert_eq!(
            query(live_pin.snapshot().unwrap(), "zeta"),
            vec!["z".to_owned()]
        );
    }
    drop(live_pin);

    // The Empty control keeps the same bounds and a live identity without a
    // private parent or Core open.
    let empty = World::new("n12-empty", 0, false, 2).await;
    assert_eq!(
        empty.lifecycle.reconcile(assignment(0)).await.unwrap(),
        ReaderObservation::Empty
    );
    for _ in 0..20 {
        assert_eq!(
            empty.lifecycle.reconcile(assignment(0)).await.unwrap(),
            ReaderObservation::Empty
        );
        assert!(empty.lifecycle.known_records() <= super::MAX_READER_RECORDS);
        assert_live_history(&empty, &[assignment(0)]);
    }
    assert_eq!(workspace_entries(&empty.workspace), 0);
    assert_eq!(empty.lifecycle.core_opens(), 0);

    // Repeated failed opens cannot grow the history or hide a live identity.
    let failed = World::new("n12-failed", 0, true, 2).await;
    let pointer = failed.pointer(0);
    let committed = pointer.committed().unwrap();
    let manifest_key =
        crate::publication::manifest_key(shard(0), committed.generation(), committed.manifest())
            .unwrap();
    failed.store.set_missing(manifest_key.as_str().to_owned());
    for _ in 0..20 {
        assert_eq!(
            failed.lifecycle.reconcile(assignment(0)).await.unwrap_err(),
            ReaderError::OpenFailed
        );
        assert!(failed.lifecycle.known_records() <= super::MAX_READER_RECORDS);
        assert_live_history(&failed, &[assignment(0)]);
    }
    wait_records(&failed, 0).await;
}

fn assert_live_history(world: &World, assignments: &[Assignment]) {
    let known = world.lifecycle.known_operations();
    assert!(known.len() <= super::MAX_READER_RECORDS);
    for assignment in assignments {
        for operation in world.lifecycle.owner().assignment_operations(*assignment) {
            if world.lifecycle.owner().operation(operation).is_some() {
                assert!(
                    known.contains(&operation),
                    "live identity {operation:?} for {assignment:?} was pruned"
                );
            }
        }
    }
}

#[tokio::test]
async fn reader_f1_new_admission_displaces_full_settled_history() {
    let world = World::new("f1-full-settled-history", 0, false, 2).await;
    for cycle in 0..super::MAX_READER_RECORDS {
        assert_eq!(
            world.lifecycle.reconcile(assignment(0)).await.unwrap(),
            ReaderObservation::Empty,
            "validated Empty cycle {cycle}"
        );
        let id = world.lifecycle.owner().assignment_operations(assignment(0))[0];
        assert!(world.lifecycle.known_operations().contains(&id));
        world.lifecycle.cancel(assignment(0)).unwrap();
        assert!(
            world
                .lifecycle
                .owner()
                .assignment_operations(assignment(0))
                .is_empty()
        );
        assert!(world.lifecycle.known_records() <= super::MAX_READER_RECORDS);
    }
    assert_eq!(world.lifecycle.known_records(), super::MAX_READER_RECORDS);
    let (at_dispatch, at_dispatch_rx) = std::sync::mpsc::channel();
    let (resume, resume_rx) = std::sync::mpsc::channel();
    world.lifecycle.set_transition_probes(TransitionProbes {
        before_dispatch: Some(Box::new(move || {
            at_dispatch.send(()).expect("announce registered admission");
            resume_rx.recv().expect("release registered admission");
        })),
        ..TransitionProbes::default()
    });
    std::thread::scope(|scope| {
        let reconcile = reconcile_on_thread(scope, &world.lifecycle);
        at_dispatch_rx
            .recv_timeout(Duration::from_secs(10))
            .expect("registration boundary");
        let newest = world.lifecycle.owner().assignment_operations(assignment(0))[0];
        assert!(world.lifecycle.known_operations().contains(&newest));
        assert_eq!(
            world.lifecycle.status(assignment(0)).observation,
            ReaderObservation::Opening
        );
        resume.send(()).expect("release registered admission");
        assert_eq!(reconcile.join().unwrap().unwrap(), ReaderObservation::Empty);
    });
    assert_eq!(world.lifecycle.known_records(), super::MAX_READER_RECORDS);
    assert_eq!(
        world.lifecycle.status(assignment(0)).observation,
        ReaderObservation::Empty
    );
    assert_eq!(world.lifecycle.core_opens(), 0);
    assert_eq!(workspace_entries(&world.workspace), 0);
}

#[tokio::test]
async fn reader_f1_settled_history_displacement_preserves_pinned_predecessor() {
    let world = World::new("f1-full-history-pinned", 0, false, 2).await;
    let sibling = prepare(&world.fake, &world.workspace, shard(1), &[("z", "zeta")]).await;
    world.fake.insert_raw(
        &pointer_key(shard(1)).unwrap(),
        &committed_pointer(shard(1), &sibling, 0xc1, 1)
            .encode()
            .unwrap(),
    );
    assert_eq!(
        world.lifecycle.reconcile(assignment(1)).await.unwrap(),
        ReaderObservation::Ready
    );
    let pin = world.lifecycle.pin(assignment(1)).await.unwrap();
    let pinned_id = world.lifecycle.owner().assignment_operations(assignment(1))[0];
    for _ in 0..super::MAX_READER_RECORDS {
        assert_eq!(
            world.lifecycle.reconcile(assignment(0)).await.unwrap(),
            ReaderObservation::Empty
        );
        world.lifecycle.cancel(assignment(0)).unwrap();
        assert!(world.lifecycle.known_records() <= super::MAX_READER_RECORDS);
    }
    assert_eq!(world.lifecycle.known_records(), super::MAX_READER_RECORDS);
    assert_eq!(
        world.lifecycle.reconcile(assignment(0)).await.unwrap(),
        ReaderObservation::Empty
    );
    assert_live_history(&world, &[assignment(0), assignment(1)]);
    assert!(world.lifecycle.known_operations().contains(&pinned_id));
    assert_eq!(world.lifecycle.owner().snapshot().held.reader_slots(), 2);
    assert_eq!(query(pin.snapshot().unwrap(), "zeta"), vec!["z".to_owned()]);
    assert_eq!(world.lifecycle.known_records(), super::MAX_READER_RECORDS);
    assert_eq!(
        world.lifecycle.core_opens(),
        1,
        "only the pinned reader opened Core"
    );
    drop(pin);
}

#[tokio::test]
async fn reader_f1_busy_pre_admission_lanes_are_not_evicted() {
    let world = World::new("f1-lanes", 0, true, 2).await;
    // Park one reconcile after lane acquisition and before B2 admission.
    let (arrived, release) = world.proof.arm_observation_pause(assignment(0));
    let parked = world.lifecycle.reconcile(assignment(0));
    let (parked_result, ()) = tokio::join!(parked, async {
        arrived.await.expect("pre-admission authority barrier");
        let mut held = Vec::new();
        for value in 1..16u64 {
            held.push(
                world
                    .lifecycle
                    .hold_selection_lane(reader_revision(0, 100 + value))
                    .expect("pre-admission lane"),
            );
        }
        assert_eq!(
            world.lifecycle.selection_lanes(),
            super::MAX_READER_RECORDS,
            "sixteen real pre-admission callers own the table"
        );

        // A seventeenth distinct request is refused before any proof or QPUB
        // work; it must not evict the parked or held lanes.
        let evidence = world.lifecycle.evidence_observations();
        let gets = world.store.get_keys().len();
        assert_eq!(
            world
                .lifecycle
                .reconcile(reader_revision(0, 999))
                .await
                .unwrap_err(),
            ReaderError::Capacity
        );
        assert_eq!(
            world.lifecycle.evidence_observations(),
            evidence,
            "capacity refusal precedes the fresh authority observation"
        );
        assert_eq!(
            world.store.get_keys().len(),
            gets,
            "capacity refusal precedes any QPUB GET"
        );
        assert_eq!(world.lifecycle.selection_lanes(), super::MAX_READER_RECORDS);

        // The exact duplicate shares the parked lane and is still waiting while
        // the first selection holds it; it cannot start a second Core open.
        let mut duplicate = Box::pin(world.lifecycle.reconcile(assignment(0)));
        tokio::select! {
            biased;
            result = &mut duplicate => {
                panic!("the duplicate bypassed the parked lane: {result:?}");
            }
            _ = tokio::task::yield_now() => {}
        }
        assert_eq!(world.lifecycle.core_opens(), 0);
        release.send(()).expect("release the parked observation");
        assert_eq!(
            duplicate.await.expect("duplicate after release"),
            ReaderObservation::Ready
        );
        drop(held);
    });
    assert_eq!(
        parked_result.expect("parked reconcile"),
        ReaderObservation::Ready
    );
    assert_eq!(
        world.lifecycle.core_opens(),
        1,
        "the raced duplicate shared one physical open"
    );
    assert_eq!(world.lifecycle.selection_lanes(), super::MAX_READER_RECORDS);

    // Once every external holder is gone, an idle entry can be replaced by a
    // new distinct assignment without growing the table.
    world
        .lifecycle
        .hold_selection_lane(reader_revision(0, 500))
        .expect("an idle lane is reusable after release");
    assert!(
        world.lifecycle.selection_lanes() <= super::MAX_READER_RECORDS,
        "replacing idle lanes never grows the bounded table"
    );
}

#[tokio::test]
async fn reader_f1_busy_pre_admission_pins_share_one_reader() {
    let world = World::new("f1-pin-lanes", 0, true, 2).await;
    assert_eq!(
        world.lifecycle.reconcile(assignment(0)).await.unwrap(),
        ReaderObservation::Ready
    );
    let (arrived, release) = world.proof.arm_observation_pause(assignment(0));
    let parked = world.lifecycle.pin(assignment(0));
    let (first, _second) = tokio::join!(parked, async {
        arrived.await.expect("pre-admission pin barrier");
        let mut held = Vec::new();
        for value in 1..16u64 {
            held.push(
                world
                    .lifecycle
                    .hold_selection_lane(reader_revision(0, 200 + value))
                    .expect("pre-admission lane"),
            );
        }
        assert_eq!(world.lifecycle.selection_lanes(), super::MAX_READER_RECORDS);
        let evidence = world.lifecycle.evidence_observations();
        assert_eq!(
            world
                .lifecycle
                .pin(reader_revision(0, 999))
                .await
                .unwrap_err(),
            ReaderError::Capacity
        );
        assert_eq!(world.lifecycle.evidence_observations(), evidence);
        let mut duplicate = Box::pin(world.lifecycle.pin(assignment(0)));
        tokio::select! {
            biased;
            result = &mut duplicate => {
                panic!("the duplicate pin bypassed the parked lane: {result:?}");
            }
            _ = tokio::task::yield_now() => {}
        }
        release.send(()).expect("release the parked pin");
        let second = duplicate.await.expect("duplicate pin after release");
        assert_eq!(
            query(second.snapshot().unwrap(), "alpha"),
            vec!["a".to_owned()]
        );
        drop(held);
        second
    });
    let first = first.expect("parked pin");
    assert_eq!(
        query(first.snapshot().unwrap(), "alpha"),
        vec!["a".to_owned()]
    );
    assert_eq!(world.lifecycle.core_opens(), 1);
    assert_eq!(world.lifecycle.selection_lanes(), super::MAX_READER_RECORDS);
}

#[tokio::test]
async fn reader_n8_residue_refuses_admission_and_never_guesses_ownership() {
    let world = World::build("n8-residue", 0, true, 2, 1, 1, true).await;
    let stale = world.workspace.join("reader-op-999-1-0");
    assert_eq!(
        world.lifecycle.reconcile(assignment(0)).await.unwrap_err(),
        ReaderError::WorkspaceResidue
    );
    assert_eq!(
        world.lifecycle.pin(assignment(0)).await.unwrap_err(),
        ReaderError::WorkspaceResidue
    );
    assert_eq!(world.lifecycle.core_opens(), 0);
    assert_eq!(world.store.get_keys().len(), 0, "no pointer read either");
    assert!(
        stale.join("leftover").exists(),
        "residue is never reclaimed"
    );
    assert_eq!(workspace_names(&world.workspace), vec!["reader-op-999-1-0"]);
}

#[tokio::test]
async fn reader_n8_independent_assignment_progresses_while_one_read_is_parked() {
    // Two simultaneous opens need the approved two materializations and two
    // profile bootstrap slots.
    let world = World::build("n8-progress", 0, true, 4, 2, 2, false).await;
    // A second desired reader assignment over the other shard.
    let other = prepare(&world.fake, &world.workspace, shard(1), &[("z", "zeta")]).await;
    let other_pointer = committed_pointer(shard(1), &other, 0xc1, 1);
    world.fake.insert_raw(
        &pointer_key(shard(1)).unwrap(),
        &other_pointer.encode().unwrap(),
    );

    let (arrived, release) = world
        .store
        .arm_pause_on(pointer_key(shard(0)).unwrap().as_str());
    let parked = world.lifecycle.reconcile(assignment(0));
    let (first, second) = tokio::join!(parked, async {
        arrived.await.expect("parked pointer GET");
        // The other assignment selects, opens and becomes ready while the first
        // assignment's pointer read is still parked.
        let ready = world.lifecycle.reconcile(assignment(1)).await;
        assert_eq!(world.lifecycle.selection_lanes(), 2);
        release.send(()).expect("release the parked pointer GET");
        ready
    });
    assert_eq!(first.unwrap(), ReaderObservation::Ready);
    assert_eq!(second.unwrap(), ReaderObservation::Ready);
    assert_eq!(world.lifecycle.core_opens(), 2);
    let target = assignment(0);
    let pin = world.lifecycle.pin(target).await.unwrap();
    assert!(pin.snapshot().is_some());

    // The closed-gate control refuses without dispatch and leaves no readiness.
    let (before_tx, before_rx) = oneshot::channel();
    let (resume_tx, resume_rx) = oneshot::channel();
    let (after_tx, after_rx) = oneshot::channel();
    world
        .lifecycle
        .owner()
        .gate()
        .set_credit_wait_hook(super::store::CreditWaitHook {
            before_lock: before_tx,
            resume: resume_rx,
            after_wait: after_tx,
        });
    world.store.reset();
    let target = assignment(1);
    let task = world.lifecycle.pin(target);
    let (closed, ()) = tokio::join!(task, async {
        before_rx.await.expect("predispatch credit wait");
        world.lifecycle.shutdown();
        resume_tx.send(()).expect("resume the credit wait");
        let _ = after_rx.await;
    });
    assert_eq!(closed.unwrap_err(), ReaderError::Cancelled);
    assert_eq!(
        world.store.get_keys().len(),
        0,
        "the closed gate dispatched no provider call"
    );
}

#[tokio::test]
async fn reader_n6_qpub_reads_are_admitted_by_the_node_wide_gate() {
    let pointer = pointer_key(shard(0)).unwrap().as_str().to_owned();
    let world = World::new("n6-gate", 0, true, 2).await;
    let permits = world.lifecycle.owner().available_provider_calls();

    // The private preselection read of a cold activation is charged to the
    // provisional reader and holds one node-wide provider permit while it is in
    // flight.
    let (arrived, release) = world.store.arm_pause_on(&pointer);
    let target = assignment(0);
    let task = world.lifecycle.reconcile(target);
    let (cold, ()) = tokio::join!(task, async {
        arrived.await.expect("preselection QPUB GET");
        assert_eq!(
            world.lifecycle.owner().available_provider_calls(),
            permits - 1,
            "the pointer GET held a node-wide permit"
        );
        assert_eq!(world.lifecycle.qpub_reads(), 1);
        release.send(()).expect("release the preselection GET");
    });
    assert_eq!(cold.unwrap(), ReaderObservation::Ready);
    assert_eq!(
        world.lifecycle.qpub_reads(),
        2,
        "preselection plus post-open revalidation"
    );
    assert_eq!(world.store.admitted_bytes(&pointer), vec![512, 512]);
    assert_eq!(world.lifecycle.owner().available_provider_calls(), permits);

    // A pin's QPUB check is likewise issued through the same operation's bounded
    // scope.
    world.store.reset();
    let (arrived, release) = world.store.arm_pause_on(&pointer);
    let task = world.lifecycle.pin(target);
    let (pinned, ()) = tokio::join!(task, async {
        arrived.await.expect("pin QPUB GET");
        assert_eq!(
            world.lifecycle.owner().available_provider_calls(),
            permits - 1
        );
        release.send(()).expect("release the pin GET");
    });
    let pin = pinned.unwrap();
    assert_eq!(
        query(pin.snapshot().unwrap(), "alpha"),
        vec!["a".to_owned()]
    );
    assert_eq!(world.store.admitted_bytes(&pointer), vec![512]);
    drop(pin);

    // A dispatched pointer read that is cancelled before settlement never
    // produces readiness.
    world.store.reset();
    let (arrived, release) = world.store.arm_pause_on(&pointer);
    let task = world.lifecycle.reconcile(target);
    let (cancelled, ()) = tokio::join!(task, async {
        arrived.await.expect("dispatched reuse QPUB GET");
        world.lifecycle.shutdown();
        assert_ne!(
            world.lifecycle.status(target).observation,
            ReaderObservation::Ready
        );
        release.send(()).expect("settle the dispatched GET");
    });
    assert_eq!(cancelled.unwrap_err(), ReaderError::Cancelled);
    assert_eq!(world.store.admitted_bytes(&pointer), vec![512]);
    wait_records(&world, 0).await;
    assert_eq!(
        world.lifecycle.owner().available_provider_calls(),
        permits,
        "the settled call donated its provider permit"
    );
}

#[tokio::test]
async fn reader_n6_closed_gate_performs_no_pointer_read_or_recovery_check() {
    let world = World::new("n6-closed", 0, true, 2).await;
    assert_eq!(
        world.lifecycle.reconcile(assignment(0)).await.unwrap(),
        ReaderObservation::Ready
    );
    let qpub = world.lifecycle.qpub_reads();
    let recovery = world.lifecycle.recovery_checks();
    let assignments = world.lifecycle.assignment_checks();
    world.lifecycle.shutdown();
    assert_eq!(
        world.lifecycle.reconcile(assignment(0)).await.unwrap_err(),
        ReaderError::Unavailable
    );
    assert_eq!(
        world.lifecycle.qpub_reads(),
        qpub,
        "a closed gate reads no pointer"
    );
    assert_eq!(world.lifecycle.recovery_checks(), recovery);
    assert_eq!(
        world.lifecycle.assignment_checks(),
        assignments + 1,
        "the desired check still happens before the refusal"
    );
}

#[tokio::test]
async fn reader_n13_typed_refusals_and_workspace_boundaries() {
    // Every closed failure variant has a bounded, payload-free description.
    let variants = [
        ReaderError::NotReader,
        ReaderError::Proof(ProofFailure::NotDesired),
        ReaderError::AuthorityUnavailable,
        ReaderError::PointerMissing,
        ReaderError::PointerMalformed,
        ReaderError::PointerOversized,
        ReaderError::Recovering,
        ReaderError::EnrollmentUnavailable,
        ReaderError::BindingMismatch,
        ReaderError::DivergentEqualGeneration,
        ReaderError::TargetRegression,
        ReaderError::NotReady,
        ReaderError::OpenFailed,
        ReaderError::Unavailable,
        ReaderError::Cancelled,
        ReaderError::Deadline,
        ReaderError::Capacity,
        ReaderError::CleanupPending,
        ReaderError::InvalidConfiguration,
        ReaderError::StaleCompletion,
        ReaderError::WorkspaceResidue,
    ];
    for error in variants {
        let text = error.to_string();
        assert!(!text.is_empty(), "{error:?} has no description");
        assert!(text.len() <= 96, "{error:?} description is unbounded");
        assert!(!text.contains("secret"), "{error:?} leaks a payload");
    }

    // A non-reader assignment is never admitted into the reader lifecycle.
    let world = World::new("n13", 0, true, 2).await;
    let writer = Assignment::new(
        shard(0),
        crate::control::AssignmentRole::WriterIntent,
        nid(1),
        inc(1),
        rev(1),
    )
    .unwrap();
    assert_eq!(
        world.lifecycle.reconcile(writer).await.unwrap_err(),
        ReaderError::NotReader
    );
    assert_eq!(
        world.lifecycle.pin(writer).await.unwrap_err(),
        ReaderError::NotReader
    );

    // A parked preselection read is observable as Opening and never Ready.
    let key = pointer_key(shard(0)).unwrap().as_str().to_owned();
    let (arrived, release) = world.store.arm_pause_on(&key);
    let task = world.lifecycle.reconcile(assignment(0));
    let (opening, ()) = tokio::join!(task, async {
        arrived.await.expect("parked preselection GET");
        assert_eq!(
            world.lifecycle.status(assignment(0)).observation,
            ReaderObservation::Opening
        );
        release.send(()).expect("release the preselection GET");
    });
    assert_eq!(opening.unwrap(), ReaderObservation::Ready);

    // A shared root that cannot host an exclusive parent fails the exact open
    // without inventing ownership of anything.
    let blocked = World::new("n13-blocked", 0, true, 2).await;
    std::fs::remove_dir_all(&blocked.workspace).unwrap();
    std::fs::write(&blocked.workspace, b"not a directory").unwrap();
    assert_eq!(
        blocked
            .lifecycle
            .reconcile(assignment(0))
            .await
            .unwrap_err(),
        ReaderError::OpenFailed
    );
    assert_eq!(
        blocked.lifecycle.status(assignment(0)).observation,
        ReaderObservation::Unavailable
    );
    wait_records(&blocked, 0).await;
    assert!(!blocked.lifecycle.owner().snapshot().cleanup_pending);

    // Explicit local drain observations stay within the reader-record bound.
    let bounded = World::new("n13-drained", 0, false, 2).await;
    for revision in 1..=18u64 {
        let candidate = Assignment::new(
            shard(0),
            crate::control::AssignmentRole::Reader,
            nid(1),
            inc(1),
            rev(revision),
        )
        .unwrap();
        bounded.lifecycle.cancel(candidate).unwrap();
    }
    assert!(bounded.lifecycle.drained_records() <= super::MAX_READER_RECORDS);
}

#[tokio::test]
async fn reader_f3_foreign_entries_leave_local_owner_and_work_untouched() {
    let world = World::new("foreign-entry", 0, true, 2).await;
    let local = assignment(0);
    assert_eq!(
        world.lifecycle.reconcile(local).await.unwrap(),
        ReaderObservation::Ready
    );
    let pin = world.lifecycle.pin(local).await.unwrap();
    let foreign = Assignment::new(
        local.shard(),
        local.role(),
        nid(2),
        local.incarnation(),
        local.assignment_revision(),
    )
    .unwrap();
    world.proof.set_desired(vec![local, foreign]);
    assert!(
        LocalProofSource::observe(&*world.proof)
            .unwrap()
            .desired()
            .contains(&foreign),
        "foreign refusal must not rely on absent desire"
    );
    let owner = world.lifecycle.owner();
    let held = owner.snapshot().held;
    let records = owner.snapshot().records;
    let work = (
        world.lifecycle.evidence_observations(),
        world.lifecycle.qpub_reads(),
        world.lifecycle.core_opens(),
        world.store.gets.lock().unwrap().len(),
    );
    assert_eq!(
        world.lifecycle.reconcile(foreign).await.unwrap_err(),
        ReaderError::Proof(ProofFailure::WrongNode)
    );
    assert_eq!(
        world.lifecycle.pin(foreign).await.err(),
        Some(ReaderError::Proof(ProofFailure::WrongNode))
    );
    assert_eq!(
        (
            world.lifecycle.evidence_observations(),
            world.lifecycle.qpub_reads(),
            world.lifecycle.core_opens(),
            world.store.gets.lock().unwrap().len()
        ),
        work
    );
    assert_eq!(owner.snapshot().held, held);
    assert_eq!(owner.snapshot().records, records);
    assert!(!owner.snapshot().admission_closed);
    assert_eq!(
        query(pin.snapshot().unwrap(), "alpha"),
        vec!["a".to_owned()]
    );
    assert_eq!(
        world.lifecycle.reconcile(local).await.unwrap(),
        ReaderObservation::Ready
    );
    drop(pin);
}

// ---------------------------------------------------------------------------
// F1 — admission/registration and drain closure share one transition boundary.
// ---------------------------------------------------------------------------

/// Park a real reconcile after B2 admission, race a drain that must not observe
/// the unregistered gap, and require a typed refusal with no post-close work.
async fn drain_race_case(label: &str, immediate: bool) {
    let world = World::new(label, 0, true, 2).await;
    let witness = Arc::new(TransitionWitness::default());
    let owner = Arc::clone(world.lifecycle.owner());
    let (admitted_tx, admitted_rx) = std::sync::mpsc::channel();
    let (entry_tx, entry_rx) = std::sync::mpsc::channel();
    let (drain_done_tx, drain_done_rx) = std::sync::mpsc::channel();
    let after_admission = {
        let witness = Arc::clone(&witness);
        move || {
            // A real queued B2 identity exists here and owns no physical charge
            // until its dispatched open is admitted.
            let snapshot = owner.snapshot();
            witness
                .queued_records
                .store(snapshot.records as u64, Ordering::SeqCst);
            witness
                .charged_reader_slots
                .store(snapshot.held.reader_slots(), Ordering::SeqCst);
            admitted_tx.send(()).expect("announce admitted B2 identity");
            // Require the drain method itself to reach the transition boundary
            // while this admitted operation has no local registration.
            entry_rx
                .recv_timeout(Duration::from_secs(10))
                .expect("drain transition entry");
        }
    };
    let before_dispatch = move || {
        drain_done_rx
            .recv_timeout(Duration::from_secs(10))
            .expect("racing drain completion");
    };
    let drain_entry = {
        let witness = Arc::clone(&witness);
        move |contended| {
            witness
                .drain_entry_contended
                .store(contended, Ordering::SeqCst);
            entry_tx.send(()).expect("announce drain transition entry");
        }
    };
    world.lifecycle.set_transition_probes(TransitionProbes {
        after_admission: Some(Box::new(after_admission)),
        before_dispatch: Some(Box::new(before_dispatch)),
        drain_entry: Some(Box::new(drain_entry)),
        ..TransitionProbes::default()
    });

    let (result, outcome) = std::thread::scope(|scope| {
        let reconcile = reconcile_on_thread(scope, &world.lifecycle);
        admitted_rx
            .recv_timeout(Duration::from_secs(10))
            .expect("admitted B2 identity");
        let outcome = if immediate {
            world.lifecycle.shutdown()
        } else {
            world.lifecycle.begin_drain()
        };
        drain_done_tx.send(()).expect("announce drain completion");
        let result = reconcile.join().expect("reconcile thread");
        (result, outcome)
    });

    assert!(
        witness.drain_entry_contended.load(Ordering::SeqCst),
        "the drain method must observe the held transition guard at entry"
    );
    assert_eq!(
        witness.queued_records.load(Ordering::SeqCst),
        1,
        "the exact queued B2 identity was observed at the gap"
    );
    assert_eq!(
        witness.charged_reader_slots.load(Ordering::SeqCst),
        0,
        "a queued identity must not hold a physical reader charge"
    );
    assert_eq!(result.unwrap_err(), ReaderError::Unavailable);
    assert_eq!(outcome, super::DrainOutcome::Complete);
    assert_eq!(
        world.lifecycle.core_opens(),
        0,
        "no Core open after closure"
    );
    assert_eq!(
        world.lifecycle.qpub_reads(),
        0,
        "no QPUB dispatch after closure"
    );
    assert_eq!(workspace_entries(&world.workspace), 0);
    assert_eq!(
        world.lifecycle.owner().snapshot().records,
        0,
        "the queued B2 identity was removed by the closure"
    );
    assert_eq!(
        world.lifecycle.status(assignment(0)).observation,
        ReaderObservation::Released,
        "an admitted and drained assignment is Released only after B2 absence"
    );
    assert!(world.lifecycle.drained_records() <= super::MAX_READER_RECORDS);
}

#[tokio::test]
async fn reader_f1_graceful_drain_cannot_observe_an_unregistered_admission() {
    drain_race_case("f1-race-graceful", false).await;
}

#[tokio::test]
async fn reader_f1_immediate_shutdown_cannot_observe_an_unregistered_admission() {
    drain_race_case("f1-race-immediate", true).await;
}

#[tokio::test]
async fn reader_f1_drain_before_admission_refuses_without_a_reservation() {
    let world = World::new("f1-drain-before-admission", 0, true, 2).await;
    let (at_admission_tx, at_admission_rx) = std::sync::mpsc::channel();
    let (drain_done_tx, drain_done_rx) = std::sync::mpsc::channel();
    let before_admission = move || {
        at_admission_tx
            .send(())
            .expect("announce the pre-admission boundary");
        drain_done_rx.recv().expect("drain completion");
    };
    world.lifecycle.set_transition_probes(TransitionProbes {
        before_admission: Some(Box::new(before_admission)),
        ..TransitionProbes::default()
    });

    let (result, outcome) = std::thread::scope(|scope| {
        let reconcile = reconcile_on_thread(scope, &world.lifecycle);
        at_admission_rx.recv().expect("pre-admission boundary");
        // Closure wins before any B2 reservation exists.
        let outcome = world.lifecycle.begin_drain();
        drain_done_tx
            .send(())
            .expect("release the pre-admission probe");
        let result = reconcile.join().expect("reconcile thread");
        (result, outcome)
    });

    assert_eq!(result.unwrap_err(), ReaderError::Unavailable);
    assert_eq!(outcome, super::DrainOutcome::Complete);
    assert_eq!(
        world.lifecycle.owner().snapshot().records,
        0,
        "no B2 reservation was created after closure"
    );
    assert_eq!(
        world.lifecycle.qpub_reads(),
        0,
        "the refused admission dispatched no QPUB read"
    );
    assert_eq!(world.lifecycle.core_opens(), 0);
    assert_eq!(workspace_entries(&world.workspace), 0);
    assert_ne!(
        world.lifecycle.status(assignment(0)).observation,
        ReaderObservation::Ready
    );
}

#[tokio::test]
async fn reader_f1_drain_prevents_post_close_publication() {
    let world = World::new("f1-publication", 0, true, 2).await;
    let (at_publication_tx, at_publication_rx) = std::sync::mpsc::channel();
    let (drain_done_tx, drain_done_rx) = std::sync::mpsc::channel();
    let before_publication = move || {
        at_publication_tx
            .send(())
            .expect("announce the publication boundary");
        drain_done_rx.recv().expect("drain completion");
    };
    world.lifecycle.set_transition_probes(TransitionProbes {
        before_publication: Some(Box::new(before_publication)),
        ..TransitionProbes::default()
    });

    let (result, outcome) = std::thread::scope(|scope| {
        let reconcile = reconcile_on_thread(scope, &world.lifecycle);
        at_publication_rx.recv().expect("publication boundary");
        // The drain closes local admission and B2 installation while the
        // completion is already revalidated but not yet published.
        let outcome = world.lifecycle.begin_drain();
        drain_done_tx
            .send(())
            .expect("release the publication probe");
        let result = reconcile.join().expect("reconcile thread");
        (result, outcome)
    });

    assert_eq!(
        outcome,
        super::DrainOutcome::Pending {
            outstanding: 1,
            cleanup_pending: false,
        }
    );
    assert_eq!(
        result.unwrap_err(),
        ReaderError::Unavailable,
        "a completion revalidated before closure never publishes readiness"
    );
    assert_eq!(
        world.lifecycle.core_opens(),
        1,
        "the physical open happened"
    );
    wait_records(&world, 0).await;
    assert_eq!(
        world.lifecycle.owner().snapshot().pins,
        0,
        "no pin was committed after closure"
    );
    assert_eq!(
        workspace_entries(&world.workspace),
        0,
        "the exact private parent was removed by verified cleanup"
    );
    assert!(!world.lifecycle.owner().snapshot().cleanup_pending);
    assert_ne!(
        world.lifecycle.status(assignment(0)).observation,
        ReaderObservation::Ready
    );
    assert_eq!(
        world.lifecycle.status(assignment(0)).observation,
        ReaderObservation::Released
    );
    // A post-closure pin is refused and no reader becomes observable again.
    assert!(matches!(
        world.lifecycle.pin(assignment(0)).await,
        Err(ReaderError::NotReady | ReaderError::Unavailable)
    ));
}

#[tokio::test]
async fn reader_f1_graceful_drain_holds_charge_until_verified_cleanup() {
    let world = World::new("f1-graceful-open", 0, true, 2).await;
    let (arrived, release) = world.store.arm_pause();
    let target = assignment(0);
    let task = world.lifecycle.reconcile(target);
    let (result, outcome) = tokio::join!(task, async {
        arrived.await.expect("dispatched data GET");
        // The dispatched open owns one physical charge and its exact private
        // parent while the provider request is still in flight.
        assert_eq!(world.lifecycle.owner().snapshot().held.reader_slots(), 1);
        assert_eq!(workspace_entries(&world.workspace), 1);
        let outcome = world.lifecycle.begin_drain();
        assert!(matches!(outcome, super::DrainOutcome::Pending { .. }));
        assert_eq!(
            world.lifecycle.status(target).observation,
            ReaderObservation::Draining
        );
        assert_eq!(
            world.lifecycle.owner().snapshot().held.reader_slots(),
            1,
            "graceful drain retains the in-flight charge"
        );
        assert_eq!(workspace_entries(&world.workspace), 1);
        release.send(()).expect("release the paused data GET");
        outcome
    });
    assert_eq!(result.unwrap_err(), ReaderError::Unavailable);
    wait_records(&world, 0).await;
    assert_eq!(
        outcome,
        super::DrainOutcome::Pending {
            outstanding: 1,
            cleanup_pending: false,
        }
    );
    assert_eq!(world.lifecycle.owner().snapshot().held.reader_slots(), 0);
    assert_eq!(
        workspace_entries(&world.workspace),
        0,
        "the drained open removed only its own verified parent"
    );
    assert!(!world.lifecycle.owner().snapshot().cleanup_pending);
    assert_eq!(
        world.lifecycle.status(target).observation,
        ReaderObservation::Released
    );
}

// ---------------------------------------------------------------------------
// F1 — bounded live-first drain and fence metadata.
// ---------------------------------------------------------------------------

#[tokio::test]
async fn reader_f1_live_drain_marker_survives_never_owned_churn() {
    let world = World::new("f1-live-drained", 0, true, 2).await;
    let (arrived, release) = world.store.arm_pause();
    let task = world.lifecycle.reconcile(assignment(0));
    let (result, ()) = tokio::join!(task, async {
        arrived.await.expect("dispatched data GET");
        // The in-flight opening is a real retained B2 reader identity with a
        // physical charge and its exact private parent.
        assert_eq!(world.lifecycle.owner().snapshot().held.reader_slots(), 1);
        assert_eq!(workspace_entries(&world.workspace), 1);
        assert!(matches!(
            world.lifecycle.begin_drain(),
            super::DrainOutcome::Pending { .. }
        ));
        // More never-owned drain observations than the metadata bound must not
        // evict the live assignment's drained marker.
        for revision in 100..=116u64 {
            world
                .lifecycle
                .cancel(reader_revision(0, revision))
                .expect("never-owned drain observation");
        }
        assert!(world.lifecycle.drained_records() <= super::MAX_READER_RECORDS);
        assert_eq!(
            world.lifecycle.status(assignment(0)).observation,
            ReaderObservation::Draining
        );
        assert_eq!(world.lifecycle.owner().snapshot().held.reader_slots(), 1);
        release.send(()).expect("settle the drained opening");
    });
    assert_eq!(result.unwrap_err(), ReaderError::Unavailable);
    // The opening settles and releases itself because drain closed installation;
    // no later call re-records the drained marker.
    wait_records(&world, 0).await;
    assert_eq!(
        world.lifecycle.status(assignment(0)).observation,
        ReaderObservation::Released,
        "the live drained marker survived bounded diagnostic churn"
    );
    assert!(world.lifecycle.drained_records() <= super::MAX_READER_RECORDS);
}

#[tokio::test]
async fn reader_f1_live_fence_survives_never_owned_churn() {
    let world = World::new("f1-live-fenced", 0, true, 2).await;
    assert_eq!(
        world.lifecycle.reconcile(assignment(0)).await.unwrap(),
        ReaderObservation::Ready
    );
    let pin = world.lifecycle.pin(assignment(0)).await.unwrap();
    let opens = world.lifecycle.core_opens();

    // Seed bounded settled diagnostics that survive ordinary pruning.
    for revision in 100..=115u64 {
        world
            .lifecycle
            .cancel(reader_revision(0, revision))
            .expect("settled drain diagnostic");
    }
    world.proof.set_fail(true);
    assert!(matches!(
        world.lifecycle.reconcile(assignment(0)).await,
        Err(ReaderError::Proof(_))
    ));
    for revision in 100..=115u64 {
        assert!(matches!(
            world
                .lifecycle
                .reconcile(reader_revision(0, revision))
                .await,
            Err(ReaderError::Proof(_))
        ));
    }
    assert!(world.lifecycle.fenced_records() <= super::MAX_READER_RECORDS);
    assert!(world.lifecycle.drained_records() <= super::MAX_READER_RECORDS);
    assert_eq!(
        world.lifecycle.status(assignment(0)).observation,
        ReaderObservation::Unavailable,
        "the live freshness fence survived unrelated refusals"
    );
    assert_eq!(
        query(pin.snapshot().unwrap(), "alpha"),
        vec!["a".to_owned()],
        "the retained exact pin is unchanged"
    );

    // One fresh successful observation of the same binding reopens readiness
    // without reopening the physical reader.
    world.proof.set_fail(false);
    assert_eq!(
        world.lifecycle.reconcile(assignment(0)).await.unwrap(),
        ReaderObservation::Ready
    );
    assert_eq!(world.lifecycle.core_opens(), opens, "no reopen");
    assert!(world.lifecycle.fenced_records() <= super::MAX_READER_RECORDS);
}

// ---------------------------------------------------------------------------
// F2 — the startup workspace scan is checked and fails closed.
// ---------------------------------------------------------------------------

async fn assert_workspace_refused(world: &World) {
    assert_eq!(
        world.lifecycle.reconcile(assignment(0)).await.unwrap_err(),
        ReaderError::WorkspaceResidue
    );
    assert_eq!(
        world.lifecycle.pin(assignment(0)).await.unwrap_err(),
        ReaderError::WorkspaceResidue
    );
    assert_eq!(
        world.lifecycle.evidence_observations(),
        0,
        "refused before the fresh authority observation"
    );
    assert_eq!(
        world.lifecycle.qpub_reads(),
        0,
        "refused before any QPUB read"
    );
    assert_eq!(world.lifecycle.core_opens(), 0);
    assert_eq!(
        world.lifecycle.owner().snapshot().records,
        0,
        "refused before a B2 reservation"
    );
    assert_eq!(world.store.get_keys().len(), 0, "no provider call");
}

#[tokio::test]
async fn reader_n8_startup_workspace_scan_is_checked_and_fails_closed() {
    // A genuinely absent root is clean: there is nothing to attribute, and the
    // first dispatched committed open creates its own private parent.
    let missing = World::build_with_root(
        "n8-missing-root",
        0,
        true,
        2,
        1,
        1,
        false,
        WorkspaceRoot::Missing,
    )
    .await;
    assert!(!missing.workspace.exists());
    assert_eq!(
        missing.lifecycle.reconcile(assignment(0)).await.unwrap(),
        ReaderObservation::Ready
    );
    assert_eq!(missing.lifecycle.core_opens(), 1);

    // A clean stream of unrelated entries admits and leaves them untouched.
    let clean = World::build_with_root(
        "n8-clean-root",
        0,
        true,
        2,
        1,
        1,
        false,
        scripted(&["operator-notes"]),
    )
    .await;
    assert_eq!(
        clean.lifecycle.reconcile(assignment(0)).await.unwrap(),
        ReaderObservation::Ready
    );
    assert!(clean.workspace.is_dir());

    // A real non-directory root cannot be proven clean: both entry points refuse
    // before proof, QPUB, reservation or Core work, and nothing is deleted.
    let non_directory = World::build_with_root(
        "n8-non-directory",
        0,
        true,
        2,
        1,
        1,
        false,
        WorkspaceRoot::NonDirectory,
    )
    .await;
    assert!(non_directory.workspace.is_file());
    assert_workspace_refused(&non_directory).await;
    assert!(
        non_directory.workspace.is_file(),
        "the shared root is untouched"
    );

    // A present symlink whose target is absent is uncertain, never Empty.
    let broken = World::build_with_root(
        "n8-broken-symlink",
        0,
        true,
        2,
        1,
        1,
        false,
        WorkspaceRoot::BrokenSymlink,
    )
    .await;
    assert_workspace_refused(&broken).await;
    assert!(
        std::fs::symlink_metadata(&broken.workspace).is_ok(),
        "the broken symlink is never removed"
    );

    // An iterator failure after one clean entry is uncertain, not residue-free.
    let unreadable_entry = World::build_with_root(
        "n8-entry-failure",
        0,
        true,
        2,
        1,
        1,
        false,
        scripted_with_failure("operator-notes"),
    )
    .await;
    assert_workspace_refused(&unreadable_entry).await;
    assert_eq!(workspace_entries(&unreadable_entry.workspace), 0);

    // A discovered D05-owned parent is residue and is never reclaimed.
    let residue = World::build_with_root(
        "n8-scan-residue",
        0,
        true,
        2,
        1,
        1,
        false,
        scripted(&["reader-op-1-1-0"]),
    )
    .await;
    assert_workspace_refused(&residue).await;

    // Recovery requires a newly constructed lifecycle after an independently
    // verified clean scan of the existing root.
    let stale = World::build("n8-fresh-lifecycle", 0, true, 2, 1, 1, true).await;
    assert_workspace_refused(&stale).await;
    std::fs::remove_dir_all(stale.workspace.join("reader-op-999-1-0")).unwrap();
    let fresh = stale.rebuild_lifecycle();
    assert_eq!(
        fresh.reconcile(assignment(0)).await.unwrap(),
        ReaderObservation::Ready
    );
    assert_eq!(fresh.core_opens(), 1);
}

// ---------------------------------------------------------------------------
// D05-D — guarded reporting bridge.
// ---------------------------------------------------------------------------

/// One scripted guarded report agent.
///
/// It records every request and returns the scripted outcome, counting only
/// outcomes that represent an actual write. It never performs I/O, so bridge
/// transitions and write counts are asserted deterministically.
struct ScriptedReportAgent {
    cluster: ClusterId,
    requests: Mutex<Vec<ReportRequest>>,
    outcomes: Mutex<std::collections::VecDeque<Result<GuardedReportOutcome, ControlError>>>,
    writes: AtomicU64,
}

impl ScriptedReportAgent {
    fn new(
        cluster: ClusterId,
        outcomes: impl IntoIterator<Item = Result<GuardedReportOutcome, ControlError>>,
    ) -> Self {
        Self {
            cluster,
            requests: Mutex::new(Vec::new()),
            outcomes: Mutex::new(outcomes.into_iter().collect()),
            writes: AtomicU64::new(0),
        }
    }

    fn requests(&self) -> Vec<ReportRequest> {
        self.requests.lock().unwrap().clone()
    }

    fn writes(&self) -> u64 {
        self.writes.load(Ordering::SeqCst)
    }
}

impl GuardedReportAgent for ScriptedReportAgent {
    fn cluster_id(&self) -> ClusterId {
        self.cluster
    }

    fn report<'a>(
        &'a mut self,
        request: ReportRequest,
    ) -> std::pin::Pin<
        Box<
            dyn std::future::Future<Output = Result<GuardedReportOutcome, ControlError>>
                + Send
                + 'a,
        >,
    > {
        Box::pin(async move {
            self.requests.lock().unwrap().push(request);
            let outcome = self
                .outcomes
                .lock()
                .unwrap()
                .pop_front()
                .unwrap_or(Ok(GuardedReportOutcome::Unchanged));
            if matches!(
                outcome,
                Ok(GuardedReportOutcome::Changed | GuardedReportOutcome::Bootstrapped)
            ) {
                self.writes.fetch_add(1, Ordering::SeqCst);
            }
            outcome
        })
    }
}

fn report_enrollment() -> EnrollmentEntry {
    EnrollmentEntry::new(
        "d05-report-node",
        [0x44; 32],
        nid(1),
        inc(1),
        ServiceRole::SearchNode,
    )
    .unwrap()
}

#[test]
fn reader_report_status_identity_and_target_refusals() {
    let enrollment = report_enrollment();
    let exact = assignment(0);
    let empty = ReaderStatus {
        observation: ReaderObservation::Empty,
        operation: None,
        target: Some(super::reader::LocalReaderTarget::Empty),
    };
    // The exact empty target maps to the payload-free tag.
    assert_eq!(
        reader_report_from_status(exact, nid(1), &enrollment, cid(), empty).unwrap(),
        ReaderReport::ReportedEmpty
    );
    // Wrong role.
    let writer = Assignment::new(
        exact.shard(),
        crate::control::AssignmentRole::WriterIntent,
        nid(1),
        inc(1),
        rev(1),
    )
    .unwrap();
    assert_eq!(
        reader_report_from_status(writer, nid(1), &enrollment, cid(), empty).unwrap_err(),
        ReaderError::NotReader
    );
    // Wrong node, both in the assignment and in the immutable enrolment.
    let other_node = Assignment::new(
        exact.shard(),
        crate::control::AssignmentRole::Reader,
        nid(2),
        inc(1),
        rev(1),
    )
    .unwrap();
    assert_eq!(
        reader_report_from_status(other_node, nid(1), &enrollment, cid(), empty).unwrap_err(),
        ReaderError::Proof(ProofFailure::WrongNode)
    );
    assert_eq!(
        reader_report_from_status(exact, nid(2), &enrollment, cid(), empty).unwrap_err(),
        ReaderError::Proof(ProofFailure::WrongNode)
    );
    // Wrong incarnation and cluster.
    let other_inc = Assignment::new(
        exact.shard(),
        crate::control::AssignmentRole::Reader,
        nid(1),
        inc(2),
        rev(1),
    )
    .unwrap();
    assert_eq!(
        reader_report_from_status(other_inc, nid(1), &enrollment, cid(), empty).unwrap_err(),
        ReaderError::EnrollmentUnavailable
    );
    assert_eq!(
        reader_report_from_status(
            exact,
            nid(1),
            &enrollment,
            ClusterId::from_bytes([0x22; 16]).unwrap(),
            empty
        )
        .unwrap_err(),
        ReaderError::Proof(ProofFailure::WrongCluster)
    );
    // Absent or mismatched targets never become Empty/Ready.
    let missing = ReaderStatus {
        observation: ReaderObservation::Empty,
        operation: None,
        target: None,
    };
    assert_eq!(
        reader_report_from_status(exact, nid(1), &enrollment, cid(), missing).unwrap_err(),
        ReaderError::NotReady
    );
    let committed = ReaderStatus {
        observation: ReaderObservation::Ready,
        operation: None,
        target: Some(super::reader::LocalReaderTarget::Empty),
    };
    assert_eq!(
        reader_report_from_status(exact, nid(1), &enrollment, cid(), committed).unwrap_err(),
        ReaderError::NotReady
    );
    // Draining/Unavailable emit nothing and return the existing refusal.
    for observation in [ReaderObservation::Draining, ReaderObservation::Unavailable] {
        assert_eq!(
            reader_report_from_status(
                exact,
                nid(1),
                &enrollment,
                cid(),
                ReaderStatus {
                    observation,
                    operation: None,
                    target: None,
                }
            )
            .unwrap_err(),
            ReaderError::Unavailable
        );
    }
    // A retained opening operation maps to the Bootstrapping opener.
    assert_eq!(
        reader_report_from_status(
            exact,
            nid(1),
            &enrollment,
            cid(),
            ReaderStatus {
                observation: ReaderObservation::Opening,
                operation: None,
                target: None,
            }
        )
        .unwrap_err(),
        ReaderError::Unavailable,
        "Opening without a retained operation is not a claim"
    );
}

#[tokio::test]
async fn reader_report_bridge_empty_ready_identity_and_no_side_effects() {
    let world = World::new("d05d-bridge-empty", 0, false, 1).await;
    let assignment = assignment(0);
    let enrollment = report_enrollment();
    assert_eq!(
        world.lifecycle.reconcile(assignment).await.unwrap(),
        ReaderObservation::Empty
    );
    let records = world.lifecycle.owner().snapshot().records;
    let opens = world.lifecycle.core_opens();

    // First report: the bridge must submit Bootstrapping, then the exact Empty.
    let agent = tokio::sync::Mutex::new(ScriptedReportAgent::new(
        cid(),
        [
            Ok(GuardedReportOutcome::Bootstrapped),
            Ok(GuardedReportOutcome::Changed),
        ],
    ));
    assert_eq!(
        report_reader_status(&agent, &enrollment, &world.lifecycle, assignment)
            .await
            .unwrap(),
        GuardedReportOutcome::Changed
    );
    let requests = agent.lock().await.requests();
    // The scripted agent models the driver: its first `Bootstrapped` outcome
    // is a conversion of the first actual request into the required opener, so
    // the bridge resubmits the same actual Empty status after re-observing.
    assert_eq!(
        requests
            .iter()
            .map(|request| request.report())
            .collect::<Vec<_>>(),
        vec![ReaderReport::ReportedEmpty, ReaderReport::ReportedEmpty]
    );
    assert!(requests.iter().all(|request| {
        request.assignment_revision() == assignment.assignment_revision()
            && request.incarnation() == assignment.incarnation()
            && request.index_id() == assignment.shard().index()
            && request.shard() == assignment.shard().shard()
    }));
    assert_eq!(agent.lock().await.writes(), 2);
    assert_eq!(
        (
            world.lifecycle.owner().snapshot().records,
            world.lifecycle.core_opens()
        ),
        (records, opens),
        "reporting changes no owner operation or Core open"
    );

    // Stable replay: one guarded read, zero writes.
    let agent = tokio::sync::Mutex::new(ScriptedReportAgent::new(
        cid(),
        [Ok(GuardedReportOutcome::Unchanged)],
    ));
    assert_eq!(
        report_reader_status(&agent, &enrollment, &world.lifecycle, assignment)
            .await
            .unwrap(),
        GuardedReportOutcome::Unchanged
    );
    assert_eq!(agent.lock().await.writes(), 0);
    assert_eq!(agent.lock().await.requests().len(), 1);

    // A wrong revision has no exact local status, so no request is submitted.
    let stale = reader_revision(0, 2);
    let agent = tokio::sync::Mutex::new(ScriptedReportAgent::new(
        cid(),
        [Ok(GuardedReportOutcome::Changed)],
    ));
    assert_eq!(
        report_reader_status(&agent, &enrollment, &world.lifecycle, stale)
            .await
            .unwrap_err(),
        ReaderError::Unavailable
    );
    assert!(agent.lock().await.requests().is_empty());

    // A closed recovery domain refuses the local Ready/Empty status before any
    // control request and leaves the previous exact operation untouched.
    world.proof.set_recovery(closed_recovery(shard(0)));
    assert_eq!(
        world.lifecycle.reconcile(assignment).await.unwrap_err(),
        ReaderError::Recovering
    );
    let agent = tokio::sync::Mutex::new(ScriptedReportAgent::new(
        cid(),
        [Ok(GuardedReportOutcome::Changed)],
    ));
    assert_eq!(
        report_reader_status(&agent, &enrollment, &world.lifecycle, assignment)
            .await
            .unwrap_err(),
        ReaderError::Unavailable
    );
    assert!(agent.lock().await.requests().is_empty());
}

#[tokio::test]
async fn reader_report_bridge_ready_binds_actual_manifest_and_documents() {
    let world = World::new("d05d-bridge-ready", 0, true, 1).await;
    let assignment = assignment(0);
    let enrollment = report_enrollment();
    assert_eq!(
        world.lifecycle.reconcile(assignment).await.unwrap(),
        ReaderObservation::Ready
    );
    let committed = world.pointer(0).committed().unwrap();
    let expected = ReaderReport::ReportedReady {
        generation: committed.generation().get(),
        manifest_digest: *committed.manifest().digest.as_bytes(),
    };
    let report = reader_report_from_status(
        assignment,
        nid(1),
        &enrollment,
        cid(),
        world.lifecycle.status(assignment),
    )
    .unwrap();
    assert_eq!(report, expected);

    let agent = tokio::sync::Mutex::new(ScriptedReportAgent::new(
        cid(),
        [
            Ok(GuardedReportOutcome::Bootstrapped),
            Ok(GuardedReportOutcome::Changed),
        ],
    ));
    assert_eq!(
        report_reader_status(&agent, &enrollment, &world.lifecycle, assignment)
            .await
            .unwrap(),
        GuardedReportOutcome::Changed
    );
    let requests = agent.lock().await.requests();
    // The driver converts the first actual Ready request into the opener; the
    // bridge re-observes and resubmits the same exact committed claim.
    assert_eq!(requests.len(), 2);
    assert_eq!(requests[0].report(), expected);
    assert_eq!(requests[1].report(), expected);
    let pin = world.lifecycle.pin(assignment).await.unwrap();
    assert_eq!(
        query(pin.snapshot().unwrap(), "alpha"),
        vec!["a".to_owned()]
    );
}

#[tokio::test]
async fn reader_report_bridge_drain_requires_actual_release() {
    let world = World::new("d05d-bridge-drain", 0, true, 1).await;
    let assignment = assignment(0);
    let enrollment = report_enrollment();
    assert_eq!(
        world.lifecycle.reconcile(assignment).await.unwrap(),
        ReaderObservation::Ready
    );
    let pin = world.lifecycle.pin(assignment).await.unwrap();
    let _ = world.lifecycle.begin_drain();
    let _ = world.lifecycle.cancel(assignment);
    assert_eq!(
        world.lifecycle.status(assignment).observation,
        ReaderObservation::Draining
    );
    let agent = tokio::sync::Mutex::new(ScriptedReportAgent::new(
        cid(),
        [Ok(GuardedReportOutcome::Changed)],
    ));
    assert_eq!(
        report_reader_status(&agent, &enrollment, &world.lifecycle, assignment)
            .await
            .unwrap_err(),
        ReaderError::Unavailable
    );
    assert!(agent.lock().await.requests().is_empty());
    assert!(
        world.lifecycle.owner().snapshot().held.reader_slots() == 1,
        "the pin still holds the exact reservation"
    );

    // A refused cleanup is retained and still is not a release proof.
    let pin_operation = pin.operation();
    world.lifecycle.fail_next_cleanup();
    drop(pin);
    let pending = world.lifecycle.owner().pending_cleanup(assignment);
    assert_eq!(
        pending,
        Some(pin_operation),
        "the injected cleanup refusal retains the exact pending record"
    );
    assert!(world.lifecycle.owner().snapshot().cleanup_pending);
    assert_ne!(
        world.lifecycle.status(assignment).observation,
        ReaderObservation::Released
    );
    let agent = tokio::sync::Mutex::new(ScriptedReportAgent::new(
        cid(),
        [Ok(GuardedReportOutcome::Changed)],
    ));
    assert_eq!(
        report_reader_status(&agent, &enrollment, &world.lifecycle, assignment)
            .await
            .unwrap_err(),
        ReaderError::Unavailable
    );
    assert!(agent.lock().await.requests().is_empty());

    // Only the exact verified cleanup yields one Released report.
    world.lifecycle.retry_cleanup(assignment).unwrap();
    owner_wait_released(&world, pin_operation).await;
    assert_eq!(world.lifecycle.owner().pending_cleanup(assignment), None);
    assert_eq!(world.lifecycle.owner().snapshot().records, 0);
    assert_eq!(
        world.lifecycle.status(assignment).observation,
        ReaderObservation::Released
    );
    let agent = tokio::sync::Mutex::new(ScriptedReportAgent::new(
        cid(),
        [Ok(GuardedReportOutcome::Changed)],
    ));
    assert_eq!(
        report_reader_status(&agent, &enrollment, &world.lifecycle, assignment)
            .await
            .unwrap(),
        GuardedReportOutcome::Changed
    );
    let requests = agent.lock().await.requests();
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0].report(), ReaderReport::Released);
    assert_eq!(agent.lock().await.writes(), 1);

    // Unchanged replay submits no write.
    let agent = tokio::sync::Mutex::new(ScriptedReportAgent::new(
        cid(),
        [Ok(GuardedReportOutcome::Unchanged)],
    ));
    assert_eq!(
        report_reader_status(&agent, &enrollment, &world.lifecycle, assignment)
            .await
            .unwrap(),
        GuardedReportOutcome::Unchanged
    );
    assert_eq!(agent.lock().await.writes(), 0);

    // A lost lease is refused as a typed report failure, never a release proof.
    let agent = tokio::sync::Mutex::new(ScriptedReportAgent::new(
        cid(),
        [Err(ControlError::LeaseLost)],
    ));
    assert_eq!(
        report_reader_status(&agent, &enrollment, &world.lifecycle, assignment)
            .await
            .unwrap_err(),
        ReaderError::Report(ControlError::LeaseLost)
    );
    assert_eq!(agent.lock().await.writes(), 0);
}

#[tokio::test]
async fn reader_report_bridge_failed_open_emits_no_ready_claim() {
    let world = World::new("d05d-bridge-open-fail", 0, true, 1).await;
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
    assert_ne!(
        world.lifecycle.status(assignment(0)).observation,
        ReaderObservation::Ready
    );
    let agent = tokio::sync::Mutex::new(ScriptedReportAgent::new(
        cid(),
        [Ok(GuardedReportOutcome::Changed)],
    ));
    assert_eq!(
        report_reader_status(
            &agent,
            &report_enrollment(),
            &world.lifecycle,
            assignment(0)
        )
        .await
        .unwrap_err(),
        ReaderError::Unavailable
    );
    assert!(agent.lock().await.requests().is_empty());
    assert_eq!(agent.lock().await.writes(), 0);
}

#[tokio::test]
async fn reader_probe_slot_reads_the_installed_owner_binding() {
    let world = World::new("probe-slot", 0, false, 1).await;
    let reader = assignment(0);
    assert_eq!(
        world.lifecycle.reconcile(reader).await.unwrap(),
        ReaderObservation::Empty
    );
    let request = SlotProbeRequest::new(NATIVE, reader, None).unwrap();
    match world.lifecycle.probe_slot(&request) {
        SlotProbeResult::Empty(binding) => {
            assert_eq!(binding.assignment, reader);
            assert_eq!(binding.target, SlotTarget::Empty);
            assert_eq!(binding.schema_version, SchemaVersion::INITIAL);
        }
        other => panic!("expected an installed Empty binding, got {other:?}"),
    }

    // The production in-process adapter binds the exact logical/native cluster.
    let probe = InProcessReaderProbe::new(Arc::clone(&world.lifecycle), cid(), NATIVE);
    assert!(matches!(
        probe.probe(&request).await,
        SlotProbeResult::Empty(binding) if binding.assignment == reader
    ));
    let wrong_native = SlotProbeRequest {
        native: NATIVE + 1,
        ..request
    };
    assert_eq!(
        probe.probe(&wrong_native).await,
        SlotProbeResult::Unavailable
    );
    let wrong_cluster = SlotProbeRequest {
        cluster: ClusterId::from_bytes([0x22; 16]).unwrap(),
        ..request
    };
    assert_eq!(
        probe.probe(&wrong_cluster).await,
        SlotProbeResult::Unavailable
    );

    // A never-reconciled assignment has no positive observation.
    let idle = World::new("probe-slot-idle", 0, false, 1).await;
    let idle_request = SlotProbeRequest::new(NATIVE, assignment(0), None).unwrap();
    assert_eq!(
        idle.lifecycle.probe_slot(&idle_request),
        SlotProbeResult::Unavailable
    );
    // A non-reader role is refused before any status lookup.
    let writer = Assignment::new(
        reader.shard(),
        crate::control::AssignmentRole::WriterIntent,
        reader.node_id(),
        reader.incarnation(),
        reader.assignment_revision(),
    )
    .unwrap();
    let writer_request = SlotProbeRequest::new(NATIVE, reader, None).unwrap();
    assert_eq!(
        world.lifecycle.probe_slot(&SlotProbeRequest {
            assignment: writer,
            ..writer_request
        }),
        SlotProbeResult::Unavailable
    );

    // Settled physical release is the only source of a Released probe.
    world.lifecycle.shutdown();
    if world.lifecycle.status(reader).observation != ReaderObservation::Released {
        let _ = world.lifecycle.retry_cleanup(reader);
    }
    assert_eq!(
        world.lifecycle.status(reader).observation,
        ReaderObservation::Released
    );
    assert_eq!(
        world.lifecycle.probe_slot(&request),
        SlotProbeResult::Released { assignment: reader }
    );
    let expected_operation = SlotProbeRequest::new(
        NATIVE,
        reader,
        Some(super::LocalOperationId::test_operation(reader, 1).unwrap()),
    )
    .unwrap();
    assert_eq!(
        world.lifecycle.probe_slot(&expected_operation),
        SlotProbeResult::Unavailable
    );
}

#[tokio::test]
async fn reader_two_phase_fence_closes_admission_before_exact_retire() {
    let world = World::new("two-phase-fence", 0, false, 1).await;
    let reader = assignment(0);
    assert_eq!(
        world.lifecycle.reconcile(reader).await.unwrap(),
        ReaderObservation::Empty
    );
    let pin = world.lifecycle.pin(reader).await.unwrap();
    let before = world.lifecycle.owner().snapshot();
    assert_eq!(before.records, 1);
    assert_eq!(before.pins, 1);
    assert!(before.held.workspace_mib() > 0 || before.held.memory_mib() > 0);

    // Synchronous fence: positive observation and all new pin/reconcile
    // admission close while the installed operation, pin and charge remain.
    world.lifecycle.fence_assignment(reader);
    assert_eq!(
        world
            .lifecycle
            .probe_slot(&SlotProbeRequest::new(NATIVE, reader, None).unwrap()),
        SlotProbeResult::Unavailable
    );
    assert_ne!(
        world.lifecycle.status(reader).observation,
        ReaderObservation::Empty
    );
    assert!(matches!(
        world.lifecycle.pin(reader).await,
        Err(ReaderError::Unavailable)
    ));
    assert!(matches!(
        world.lifecycle.reconcile(reader).await,
        Err(ReaderError::Unavailable)
    ));
    let fenced = world.lifecycle.owner().snapshot();
    assert_eq!(fenced.records, 1);
    assert_eq!(fenced.pins, 1);
    assert_eq!(fenced.held.workspace_mib(), before.held.workspace_mib());
    assert_eq!(fenced.held.memory_mib(), before.held.memory_mib());

    // Physical retirement while the pin is held neither reports Released nor
    // discards the charge/workspace.
    assert!(world.lifecycle.retire_assignment(reader).is_ok());
    assert_eq!(world.lifecycle.owner().snapshot().records, 1);
    assert_ne!(
        world.lifecycle.status(reader).observation,
        ReaderObservation::Released
    );

    let pin_operation = pin.operation();
    assert!(world.lifecycle.owner().operation(pin_operation).is_some());
    drop(pin);
    owner_wait_released(&world, pin_operation).await;
    assert_eq!(world.lifecycle.owner().snapshot().records, 0);
    assert_eq!(
        world.lifecycle.status(reader).observation,
        ReaderObservation::Released
    );
    assert_eq!(
        world
            .lifecycle
            .probe_slot(&SlotProbeRequest::new(NATIVE, reader, None).unwrap()),
        SlotProbeResult::Released { assignment: reader }
    );
    assert!(world.lifecycle.verified_workspace_clean());
}

#[tokio::test]
async fn reader_100_completed_stable_cycles_reuse_one_open_and_workspace() {
    let world = World::new("stable-100-reader", 0, false, 1).await;
    let reader = assignment(0);
    assert_eq!(
        world.lifecycle.reconcile(reader).await.unwrap(),
        ReaderObservation::Empty
    );
    let entries_before = std::fs::read_dir(&world.workspace)
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .collect::<Vec<_>>();
    let before = world.lifecycle.owner().snapshot();
    let opens_before = world.lifecycle.core_opens();
    let qpub_before = world.lifecycle.qpub_reads();
    for cycle in 0..100 {
        assert_eq!(
            world.lifecycle.reconcile(reader).await.unwrap(),
            ReaderObservation::Empty,
            "cycle {cycle}"
        );
    }
    let after = world.lifecycle.owner().snapshot();
    assert_eq!(world.lifecycle.core_opens(), opens_before);
    assert_eq!(
        world.lifecycle.qpub_reads(),
        qpub_before + 100,
        "one fresh QPUB observation per completed stable cycle"
    );
    assert_eq!(
        after.tasks_started, before.tasks_started,
        "zero extra opens"
    );
    assert_eq!(after.records, 1);
    assert_eq!(after.queued, 0);
    assert_eq!(after.unsettled_tasks, 0);
    assert_eq!(after.pins, 0);
    assert_eq!(
        after.peak.reader_slots(),
        before.peak.reader_slots(),
        "one-slot peak"
    );
    let entries_after = std::fs::read_dir(&world.workspace)
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .collect::<Vec<_>>();
    assert_eq!(entries_after, entries_before);
}
