//! D04-G2 fenced generation publication acceptance (T1–T8).
//!
//! These tests drive the real Coordinator driver over the independent in-memory
//! MVCC control model and a forwarding, fault-injecting `FakeObjectStore` that
//! carries both the immutable publication metadata and a **real** core prepared
//! generation produced by [`ExternalPublicationWriter`]. Every expected pointer,
//! intent and history byte value is assembled from the documented field layout
//! or from the D04-G1/G2 public helpers; no production branching logic is
//! duplicated in a fake.
//!
//! The `CountingStore` wrapper only counts, pauses, corrupts or withholds an
//! acknowledgment around the real call. It never fakes metadata, codecs or
//! verification, and it never decides that a publication happened.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use quervant_core::analysis::AnalyzerRegistry;
use quervant_core::contract::document::{Document, DocumentKey, FieldValues};
use quervant_core::contract::value::FieldValue;
use quervant_core::index::IndexLimits;
use quervant_core::remote::{
    ExternalPublicationWriter, PreparationOutcome, PreparedGeneration, RemoteBaseGeneration,
    RemoteConfig, RemoteGeneration,
};
use quervant_objectstore::{
    ByteRange, ConditionalObjectStore, ConditionalWriteError, ContentDescriptor, FakeObjectStore,
    ObjectKey, ObjectMetadata, ObjectStore, ObjectStoreCapabilities, ObjectStoreError,
    ObjectVersion, PutOutcome, PutPrecondition, TransferLimits, VersionedObject,
};

use super::*;
use crate::catalog::{EntryVersion, OperationId, ProvisioningOperationId};
use crate::catalog::{LogicalShardId, RoutingTopology};
use crate::publication::{
    AdmissionFailure, CommittedGeneration, CommittedGenerationId, GrantId, InstalledOwner,
    MetadataError, NodeEnrollment, OwnerEpoch, PointerRevision, PointerState, PublicationCaller,
    PublicationError, PublicationHistory, PublicationId, PublicationIntent, PublicationPointer,
    PublicationVerifier, PublishAttempt, PublishError, ReconcileOutcome, RecoveryGeneration,
    RecoveryOperationId, Transition, canonical_data_prefix, history_key, intent_key, pointer_key,
};
use crate::service::{Principal, ServiceRole};

// ---------------------------------------------------------------------------
// Identities and pure helpers.
// ---------------------------------------------------------------------------

const PROVISION: u8 = 0x71;
const FINISH: u8 = 0x72;

fn shard() -> LogicalShardId {
    RoutingTopology::new(1)
        .unwrap()
        .shard(cid(), id1(), 0)
        .unwrap()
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

fn publication(byte: u8) -> PublicationId {
    PublicationId::from_bytes([byte; 16]).unwrap()
}

fn grant(owner_epoch: u64) -> GrantId {
    GrantId::from_parts(recovery(1), epoch(owner_epoch))
}

fn owner_at(node: u64, incarnation: u64, owner_epoch: u64) -> InstalledOwner {
    InstalledOwner::new(
        NodeId::new(node).unwrap(),
        Incarnation::new(incarnation).unwrap(),
        epoch(owner_epoch),
        grant(owner_epoch),
        recovery(1),
    )
    .unwrap()
}

fn remote_generation(value: u64, manifest: &[u8]) -> RemoteGeneration {
    RemoteGeneration::new(value, ContentDescriptor::of(manifest)).unwrap()
}

fn committed_at(generation_value: u64, publication_id: PublicationId) -> CommittedGeneration {
    CommittedGeneration::new(
        generation(generation_value),
        ContentDescriptor::of(format!("seeded-manifest-{generation_value}").as_bytes()),
        publication_id,
        ContentDescriptor::of(format!("seeded-intent-{generation_value}").as_bytes()),
    )
    .unwrap()
}

fn changed(result: Result<Transition, PublicationError>) -> PublicationPointer {
    match result.expect("expected a changed transition") {
        Transition::Changed(pointer) => pointer,
        Transition::Unchanged => panic!("expected a changed transition"),
    }
}

fn pointer_with_owner(owner: InstalledOwner) -> PublicationPointer {
    let shard = shard();
    let pointer = PublicationPointer::initial(shard);
    changed(pointer.install_owner(pointer.revision(), shard, recovery(1), owner))
}

fn node_caller(node: u64, incarnation: u64) -> PublicationCaller {
    let principal = Principal::new(format!("writer-{node}"), ServiceRole::SearchNode);
    let enrollment = NodeEnrollment::new(
        format!("writer-{node}"),
        NodeId::new(node).unwrap(),
        Incarnation::new(incarnation).unwrap(),
    )
    .unwrap();
    PublicationCaller::node(&principal, &enrollment).unwrap()
}

fn default_caller() -> PublicationCaller {
    node_caller(1, 1)
}

fn temp_workspace(name: &str) -> PathBuf {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    std::env::temp_dir().join(format!("quervant-g2-{}-{name}-{nanos}", std::process::id()))
}

fn document(key: &str, value: i64) -> Document {
    let mut document = Document::new(DocumentKey::new(key).unwrap());
    document
        .insert("n", FieldValues::Single(FieldValue::I64(value)))
        .unwrap();
    document
}

// ---------------------------------------------------------------------------
// A precise, counting and fault-injecting forwarding store.
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
enum CreateMode {
    #[default]
    Normal,
    /// The real create is applied, then the acknowledgment is replaced by an
    /// unknown outcome.
    UnknownAfterApply,
    /// No create is forwarded and the outcome is unknown.
    UnknownNoApply,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
enum CasMode {
    #[default]
    Normal,
    /// The real compare-and-swap is applied, then the acknowledgment is replaced
    /// by an unknown outcome.
    UnknownAfterApply,
    /// No compare-and-swap is forwarded and the outcome is unknown.
    UnknownNoApply,
    /// The provider reports a definite compare conflict without forwarding.
    Conflict,
    /// The provider definitively rejects the write before application.
    Rejected,
}

struct Pause {
    arrived: tokio::sync::oneshot::Sender<()>,
    release: tokio::sync::oneshot::Receiver<()>,
}

/// Counters and one-shot faults around a real `FakeObjectStore`.
struct CountingStore {
    inner: Arc<FakeObjectStore>,
    reads: AtomicU64,
    gets: AtomicU64,
    heads: AtomicU64,
    creates: AtomicU64,
    puts: AtomicU64,
    swaps: AtomicU64,
    deletes: AtomicU64,
    fail_next_read: AtomicBool,
    fail_read_after_cas: AtomicBool,
    fail_next_get: AtomicBool,
    get_keys: Mutex<Vec<String>>,
    create_mode: Mutex<CreateMode>,
    cas_mode: Mutex<CasMode>,
    pre_create: Mutex<Option<Pause>>,
    pre_cas: Mutex<Option<Pause>>,
    post_cas: Mutex<Option<Pause>>,
}

impl CountingStore {
    fn new(inner: Arc<FakeObjectStore>) -> Self {
        Self {
            inner,
            reads: AtomicU64::new(0),
            gets: AtomicU64::new(0),
            heads: AtomicU64::new(0),
            creates: AtomicU64::new(0),
            puts: AtomicU64::new(0),
            swaps: AtomicU64::new(0),
            deletes: AtomicU64::new(0),
            fail_next_read: AtomicBool::new(false),
            fail_read_after_cas: AtomicBool::new(false),
            fail_next_get: AtomicBool::new(false),
            get_keys: Mutex::new(Vec::new()),
            create_mode: Mutex::new(CreateMode::Normal),
            cas_mode: Mutex::new(CasMode::Normal),
            pre_create: Mutex::new(None),
            pre_cas: Mutex::new(None),
            post_cas: Mutex::new(None),
        }
    }

    fn counts(&self) -> (u64, u64, u64) {
        (
            self.creates.load(Ordering::SeqCst),
            self.swaps.load(Ordering::SeqCst),
            self.deletes.load(Ordering::SeqCst),
        )
    }

    fn mutations(&self) -> (u64, u64, u64) {
        (
            self.puts.load(Ordering::SeqCst),
            self.swaps.load(Ordering::SeqCst),
            self.deletes.load(Ordering::SeqCst),
        )
    }

    fn get_keys(&self) -> Vec<String> {
        self.get_keys.lock().unwrap().clone()
    }

    fn versioned_reads(&self) -> u64 {
        self.reads.load(Ordering::SeqCst)
    }

    fn gets(&self) -> u64 {
        self.gets.load(Ordering::SeqCst)
    }

    fn heads(&self) -> u64 {
        self.heads.load(Ordering::SeqCst)
    }

    fn reset(&self) {
        self.reads.store(0, Ordering::SeqCst);
        self.gets.store(0, Ordering::SeqCst);
        self.heads.store(0, Ordering::SeqCst);
        self.creates.store(0, Ordering::SeqCst);
        self.puts.store(0, Ordering::SeqCst);
        self.swaps.store(0, Ordering::SeqCst);
        self.deletes.store(0, Ordering::SeqCst);
        self.get_keys.lock().unwrap().clear();
    }

    fn arm_pre_create(
        &self,
    ) -> (
        tokio::sync::oneshot::Receiver<()>,
        tokio::sync::oneshot::Sender<()>,
    ) {
        armed(&self.pre_create)
    }

    fn arm_pre_cas(
        &self,
    ) -> (
        tokio::sync::oneshot::Receiver<()>,
        tokio::sync::oneshot::Sender<()>,
    ) {
        armed(&self.pre_cas)
    }

    fn arm_post_cas(
        &self,
    ) -> (
        tokio::sync::oneshot::Receiver<()>,
        tokio::sync::oneshot::Sender<()>,
    ) {
        armed(&self.post_cas)
    }

    fn set_create_mode(&self, mode: CreateMode) {
        *self.create_mode.lock().unwrap() = mode;
    }

    fn set_cas_mode(&self, mode: CasMode) {
        *self.cas_mode.lock().unwrap() = mode;
    }

    fn fail_read_after_next_cas(&self) {
        self.fail_read_after_cas.store(true, Ordering::SeqCst);
    }
}

fn armed(
    slot: &Mutex<Option<Pause>>,
) -> (
    tokio::sync::oneshot::Receiver<()>,
    tokio::sync::oneshot::Sender<()>,
) {
    let (arrived, arrived_rx) = tokio::sync::oneshot::channel();
    let (release_tx, release) = tokio::sync::oneshot::channel();
    let mut slot = slot.lock().unwrap();
    assert!(slot.is_none(), "only one stage pause may be armed");
    *slot = Some(Pause { arrived, release });
    (arrived_rx, release_tx)
}

async fn hold(slot: &Mutex<Option<Pause>>) -> Result<(), ConditionalWriteError> {
    let pause = slot.lock().unwrap().take();
    let Some(pause) = pause else {
        return Ok(());
    };
    crate::host::test_support::await_stage_release(
        pause.arrived,
        pause.release,
        Duration::from_secs(10),
    )
    .await
    .map_err(|failure| {
        let error = match failure {
            crate::host::test_support::StageGateError::SenderLost => ObjectStoreError::Cancelled,
            crate::host::test_support::StageGateError::Expired => ObjectStoreError::Timeout,
        };
        ConditionalWriteError::OutcomeUnknown(error)
    })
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
        if self.fail_next_get.swap(false, Ordering::SeqCst) {
            return Err(ObjectStoreError::Backend {
                detail: "injected metadata read failure".to_owned(),
            });
        }
        self.get_keys.lock().unwrap().push(key.as_str().to_owned());
        self.gets.fetch_add(1, Ordering::SeqCst);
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

impl ConditionalObjectStore for CountingStore {
    async fn read_versioned(
        &self,
        key: &ObjectKey,
        limits: &TransferLimits,
    ) -> Result<VersionedObject, ObjectStoreError> {
        if self.fail_next_read.swap(false, Ordering::SeqCst) {
            return Err(ObjectStoreError::Backend {
                detail: "injected authority read failure".to_owned(),
            });
        }
        self.reads.fetch_add(1, Ordering::SeqCst);
        self.inner.read_versioned(key, limits).await
    }

    async fn create_if_absent(
        &self,
        key: &ObjectKey,
        content: &ContentDescriptor,
        body: &[u8],
        limits: &TransferLimits,
    ) -> Result<(), ConditionalWriteError> {
        hold(&self.pre_create).await?;
        let mode = *self.create_mode.lock().unwrap();
        if mode == CreateMode::UnknownNoApply {
            return Err(ConditionalWriteError::OutcomeUnknown(
                ObjectStoreError::Timeout,
            ));
        }
        self.creates.fetch_add(1, Ordering::SeqCst);
        let result = self
            .inner
            .create_if_absent(key, content, body, limits)
            .await;
        if result.is_ok() && mode == CreateMode::UnknownAfterApply {
            return Err(ConditionalWriteError::OutcomeUnknown(
                ObjectStoreError::Timeout,
            ));
        }
        result
    }

    async fn compare_and_swap(
        &self,
        key: &ObjectKey,
        expected_version: &ObjectVersion,
        content: &ContentDescriptor,
        body: &[u8],
        limits: &TransferLimits,
    ) -> Result<(), ConditionalWriteError> {
        hold(&self.pre_cas).await?;
        let mode = *self.cas_mode.lock().unwrap();
        self.swaps.fetch_add(1, Ordering::SeqCst);
        if mode == CasMode::UnknownNoApply {
            return Err(ConditionalWriteError::OutcomeUnknown(
                ObjectStoreError::Timeout,
            ));
        }
        if mode == CasMode::Conflict {
            return Err(ConditionalWriteError::Conflict);
        }
        if mode == CasMode::Rejected {
            return Err(ConditionalWriteError::Rejected(ObjectStoreError::Backend {
                detail: "injected preapplication rejection".to_owned(),
            }));
        }
        let result = self
            .inner
            .compare_and_swap(key, expected_version, content, body, limits)
            .await;
        if result.is_ok() {
            hold(&self.post_cas).await?;
        }
        if self.fail_read_after_cas.swap(false, Ordering::SeqCst) {
            self.fail_next_read.store(true, Ordering::SeqCst);
        }
        if result.is_ok() && mode == CasMode::UnknownAfterApply {
            return Err(ConditionalWriteError::OutcomeUnknown(
                ObjectStoreError::Timeout,
            ));
        }
        result
    }
}

// ---------------------------------------------------------------------------
// Real service-free publication rig.
// ---------------------------------------------------------------------------

struct Rig {
    model: Arc<Mutex<Model>>,
    connector: FakeConnector,
    coord: CoordinatorDriver<FakeConnector>,
    node: NodeDriver<FakeConnector>,
    raw: Arc<FakeObjectStore>,
    objects: Arc<CountingStore>,
    seed: CatalogSeed,
    verifier: PublicationVerifier,
    workspaces: Vec<PathBuf>,
}

impl Rig {
    /// One fully provisioned shard with an allocated and installed owner.
    async fn ready(name: &str) -> Self {
        let (model, seed) = model_with_catalog(1);
        let connector = FakeConnector::new(model.clone());
        bootstrap(&connector).await;
        let mut coord = CoordinatorDriver::new(connector.clone(), CoordinatorId::new(1).unwrap());
        assert!(matches!(
            coord.tick().await.unwrap(),
            CoordinatorTick::Acquired { .. }
        ));
        assert_eq!(
            coord
                .configure_node(profile(1, 1, RoleMask::BOTH, 2, 2, 1))
                .await
                .unwrap(),
            ChangeOutcome::Changed
        );
        assert_eq!(
            coord.manage_index(id1(), policy_one()).await.unwrap(),
            ChangeOutcome::Changed
        );
        let mut node = NodeDriver::new(
            connector.clone(),
            NodeId::new(1).unwrap(),
            advert(RoleMask::BOTH),
        );
        node.tick().await.unwrap();
        for _ in 0..8 {
            if matches!(coord.tick().await.unwrap(), CoordinatorTick::Changed { .. }) {
                break;
            }
        }

        let shard = shard();
        let raw = Arc::new(FakeObjectStore::new(
            ObjectStoreCapabilities::IMMUTABLE_BASELINE.with_conditional_versioned_update(true),
        ));
        let key = pointer_key(shard).unwrap();
        raw.insert_raw(&key, &PublicationPointer::initial(shard).encode().unwrap());
        let objects = Arc::new(CountingStore::new(Arc::clone(&raw)));

        let operation = provisioning_op(PROVISION);
        assert_eq!(
            coord
                .begin_provisioning(id1(), entry(1), operation)
                .await
                .unwrap(),
            BeginOutcome::Admitted
        );
        assert_eq!(
            coord
                .confirm_provisioning_shard(id1(), operation, 0, objects.as_ref())
                .await
                .unwrap(),
            ConfirmOutcome::Confirmed
        );
        assert_eq!(
            coord
                .finish_provisioning(id1(), operation, op(FINISH), objects.as_ref())
                .await
                .unwrap(),
            FinishOutcome::Provisioned
        );
        let allocated = coord
            .allocate_writer_grant(shard, objects.as_ref())
            .await
            .unwrap();
        assert_eq!(allocated.grant_id(), grant(1));
        let installed = coord
            .install_owner(shard, allocated.grant_id(), objects.as_ref())
            .await
            .unwrap();
        assert_eq!(installed.owner(), owner_at(1, 1, 1));

        let rig = Self {
            model,
            connector,
            coord,
            node,
            raw,
            objects,
            seed,
            verifier: PublicationVerifier::new(temp_workspace(name)),
            workspaces: Vec::new(),
        };
        rig.objects.reset();
        let _ = rig.etcd_image();
        rig
    }

    fn etcd_image(
        &self,
    ) -> (
        i64,
        std::collections::BTreeMap<Vec<u8>, crate::catalog::kv::KvPair>,
    ) {
        model_image(&self.model.lock().unwrap())
    }

    fn pointer_bytes(&self) -> Vec<u8> {
        self.raw
            .object(&pointer_key(shard()).unwrap())
            .expect("canonical pointer")
    }

    fn pointer(&self) -> PublicationPointer {
        PublicationPointer::decode(&self.pointer_bytes(), shard()).unwrap()
    }

    fn seed_pointer(&self, pointer: &PublicationPointer) {
        let key = pointer_key(shard()).unwrap();
        self.raw.insert_raw(&key, &pointer.encode().unwrap());
    }

    fn object(&self, key: &ObjectKey) -> Option<Vec<u8>> {
        self.raw.object(key)
    }

    fn seed_object(&self, key: &ObjectKey, bytes: &[u8]) {
        self.raw.insert_raw(key, bytes);
    }

    async fn remove_object(&self, key: &ObjectKey) {
        self.raw.delete(key).await.unwrap();
    }

    fn seed_model(&self, key: &[u8], bytes: &[u8]) {
        let at = self.model.lock().unwrap().revision + 1;
        self.model
            .lock()
            .unwrap()
            .put_at(at, key.to_vec(), bytes.to_vec(), 0);
    }

    fn delete_model(&self, key: &[u8]) {
        let at = self.model.lock().unwrap().revision + 1;
        self.model.lock().unwrap().delete_at(at, key);
    }

    fn model_value(&self, key: &[u8]) -> Option<Vec<u8>> {
        self.model
            .lock()
            .unwrap()
            .current(key)
            .map(|version| version.value.clone())
    }

    fn attempt(
        &self,
        expected_revision: u64,
        base: RemoteBaseGeneration,
        candidate: &PreparedGeneration,
    ) -> PublishAttempt {
        self.attempt_with(
            grant(1),
            expected_revision,
            base,
            candidate,
            0xa1 + candidate.candidate().generation() as u8,
        )
    }

    fn attempt_with(
        &self,
        grant_id: GrantId,
        expected_revision: u64,
        base: RemoteBaseGeneration,
        candidate: &PreparedGeneration,
        publication_byte: u8,
    ) -> PublishAttempt {
        PublishAttempt::new(
            shard(),
            grant_id.recovery_generation(),
            grant_id,
            revision(expected_revision),
            base,
            candidate.candidate().clone(),
            publication(publication_byte),
        )
        .unwrap()
    }

    fn intent(&self, attempt: &PublishAttempt, owner: InstalledOwner) -> PublicationIntent {
        PublicationIntent::new(attempt.clone(), owner).unwrap()
    }

    fn intent_key_for(&self, intent: &PublicationIntent) -> ObjectKey {
        intent_key(
            shard(),
            generation(intent.generation()),
            intent.publication_id(),
        )
        .unwrap()
    }

    fn history_key_for(&self, value: u64) -> ObjectKey {
        history_key(shard(), generation(value)).unwrap()
    }

    /// Prepare one real core candidate on the rig's own store.
    async fn prepare(
        &mut self,
        base: RemoteBaseGeneration,
        key: &str,
        value: i64,
    ) -> PreparedGeneration {
        let workspace = temp_workspace(&format!("writer-{key}"));
        std::fs::create_dir_all(&workspace).unwrap();
        let config = RemoteConfig::new(canonical_data_prefix(shard()).unwrap(), &workspace);
        let mut writer = ExternalPublicationWriter::open_from_base(
            Arc::clone(&self.raw),
            config,
            simple_schema(),
            AnalyzerRegistry::builtin(),
            IndexLimits::default(),
            base,
        )
        .await
        .expect("open external writer");
        writer.insert(document(key, value)).expect("insert");
        let prepared = match writer.prepare_commit().await.expect("prepare commit") {
            PreparationOutcome::Prepared(prepared) => prepared,
            PreparationOutcome::NoChange => panic!("preparation must advance"),
        };
        writer.close().expect("close writer");
        self.workspaces.push(workspace);
        prepared
    }

    /// Publish one prepared candidate through the trusted path.
    async fn publish(
        &mut self,
        caller: &PublicationCaller,
        attempt: PublishAttempt,
    ) -> Result<ReconcileOutcome, PublishError> {
        let verifier = self.verifier.clone();
        self.coord
            .publish_generation(caller, attempt, &verifier, Arc::clone(&self.objects))
            .await
    }

    fn recovery_key(&self) -> Vec<u8> {
        crate::catalog::store::recovery_key(shard())
    }

    fn allocation_key(&self) -> Vec<u8> {
        crate::catalog::store::grant_key(shard())
    }

    fn gate(&self) -> Option<crate::catalog::codec::RecoveryControl> {
        self.model_value(&self.recovery_key())
            .map(|bytes| crate::catalog::codec::RecoveryControl::decode(&bytes).unwrap())
    }

    fn allocation(&self) -> Option<crate::catalog::codec::GrantAllocation> {
        self.model_value(&self.allocation_key())
            .map(|bytes| crate::catalog::codec::GrantAllocation::decode(&bytes).unwrap())
    }

    fn seed_model_replacement(&self, key: &[u8], bytes: &[u8]) {
        for _ in 0..2 {
            let at = self.model.lock().unwrap().revision + 1;
            self.model
                .lock()
                .unwrap()
                .put_at(at, key.to_vec(), bytes.to_vec(), 0);
        }
    }

    fn authority() -> crate::control::RecoveryAuthorization {
        let principal = Principal::new(
            "publication-authority".to_owned(),
            ServiceRole::PublicationAuthority,
        );
        crate::control::RecoveryAuthorization::issue(&principal).unwrap()
    }

    async fn recover(
        &mut self,
        operation: RecoveryOperationId,
    ) -> ControlResult<crate::control::RecoveryOutcome> {
        let authorization = Self::authority();
        let verifier = self.verifier.clone();
        self.coord
            .recover_generation(
                &authorization,
                shard(),
                operation,
                &verifier,
                Arc::clone(&self.objects),
            )
            .await
    }

    fn new_owner(
        &self,
        recovery_generation: u64,
        node: u64,
        incarnation: u64,
        owner_epoch: u64,
    ) -> InstalledOwner {
        InstalledOwner::new(
            NodeId::new(node).unwrap(),
            Incarnation::new(incarnation).unwrap(),
            OwnerEpoch::new(owner_epoch).unwrap(),
            GrantId::from_parts(
                RecoveryGeneration::new(recovery_generation).unwrap(),
                OwnerEpoch::new(owner_epoch).unwrap(),
            ),
            RecoveryGeneration::new(recovery_generation).unwrap(),
        )
        .unwrap()
    }

    /// Provision generation one through the checked path.
    /// Restart the writer incarnation and let the Coordinator reassign it.
    async fn restart_writer(&mut self) {
        reassign_writer(&mut self.node, &mut self.coord, &self.connector).await;
    }

    /// Abandon the local proof, expire only the leader lease and re-elect.
    async fn elect(&mut self, id: u64) {
        expire_leader(&self.model);
        let mut fresh =
            CoordinatorDriver::new(self.connector.clone(), CoordinatorId::new(id).unwrap());
        for _ in 0..20 {
            if matches!(fresh.tick().await, Ok(CoordinatorTick::Acquired { .. })) {
                self.coord = fresh;
                return;
            }
        }
        panic!("successor coordinator did not acquire leadership");
    }
}

fn expire_leader(model: &Mutex<Model>) {
    let lease = model
        .lock()
        .unwrap()
        .current(&leader_key())
        .map(|version| version.lease);
    if let Some(lease) = lease {
        model.lock().unwrap().expire(lease);
    }
}

async fn reassign_writer(
    node: &mut NodeDriver<FakeConnector>,
    coord: &mut CoordinatorDriver<FakeConnector>,
    connector: &FakeConnector,
) {
    node.leave().await.unwrap();
    node.tick().await.unwrap();
    for _ in 0..40 {
        let _ = coord.tick().await;
        let view = read_view(connector).await;
        if view.managed()[0].shards()[0]
            .writer()
            .is_some_and(|writer| writer.incarnation().get() == 2)
        {
            return;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("writer reassignment after restart");
}

impl Drop for Rig {
    fn drop(&mut self) {
        for workspace in &self.workspaces {
            let _ = std::fs::remove_dir_all(workspace);
        }
        let _ = std::fs::remove_dir_all(self.verifier.workspace_root());
    }
}

fn entry(version: u64) -> EntryVersion {
    EntryVersion::new(version).unwrap()
}

fn op(byte: u8) -> OperationId {
    OperationId::from_bytes([byte; 16]).unwrap()
}

fn provisioning_op(byte: u8) -> ProvisioningOperationId {
    ProvisioningOperationId::new(op(byte))
}

/// The exact bytes of the canonical initial `NORMAL` generation-1 gate.
fn grant_key_for() -> Vec<u8> {
    crate::catalog::store::grant_key(shard())
}

fn index_key_for() -> Vec<u8> {
    format!("/quervant/v1/catalog/indexes/{:016x}", id1().get()).into_bytes()
}

/// One byte of a seeded QCAT index record, located by the documented layout.
fn index_lifecycle_offset() -> usize {
    let bytes = index_key_for();
    let _ = bytes;
    // QCAT frame: magic(4) version(2) kind(1) flags(1) len(4) = 12, then
    // cluster(16), index(8), name length(1), name bytes, lifecycle(1).
    12 + 16 + 8 + 1 + "alpha".len()
}

fn reseal_qcat(mut frame: Vec<u8>) -> Vec<u8> {
    let body = frame.len() - 32;
    let mut hasher = sha2::Sha256::new();
    use sha2::Digest;
    hasher.update(b"quervant-catalog-record-v1\0");
    hasher.update(&frame[..body]);
    frame.truncate(body);
    frame.extend_from_slice(&hasher.finalize());
    frame
}

fn assert_not_admitted(result: Result<ReconcileOutcome, PublishError>, expected: AdmissionFailure) {
    match result {
        Err(PublishError::NotAdmitted(reason)) => assert_eq!(reason, expected),
        other => panic!("expected NotAdmitted({expected:?}), got {other:?}"),
    }
}

fn assert_not_authorized(
    result: Result<ReconcileOutcome, PublishError>,
    expected: crate::publication::CallerError,
) {
    match result {
        Err(PublishError::NotAuthorized(reason)) => assert_eq!(reason, expected),
        other => panic!("expected NotAuthorized({expected:?}), got {other:?}"),
    }
}

/// Assemble one populated kind-7 grant record field by field.
#[allow(clippy::too_many_arguments)]
fn populated_grant(
    generation_value: u64,
    highest_epoch: u64,
    grant_id: [u8; 16],
    node: u64,
    incarnation: u64,
    assignment_revision: u64,
    schema_version: u64,
    schema_sha: [u8; 32],
    shard_count: u32,
) -> Vec<u8> {
    let shard = shard();
    let mut body = shard.cluster().as_bytes().to_vec();
    body.extend_from_slice(&shard.index().get().to_be_bytes());
    body.extend_from_slice(&shard.shard().to_be_bytes());
    body.extend_from_slice(&generation_value.to_be_bytes());
    body.push(3);
    body.extend_from_slice(&highest_epoch.to_be_bytes());
    body.extend_from_slice(&grant_id);
    body.extend_from_slice(&node.to_be_bytes());
    body.extend_from_slice(&incarnation.to_be_bytes());
    body.extend_from_slice(&assignment_revision.to_be_bytes());
    body.extend_from_slice(&schema_version.to_be_bytes());
    body.extend_from_slice(&schema_sha);
    body.extend_from_slice(&shard_count.to_be_bytes());
    body.extend_from_slice(&1u16.to_be_bytes());
    body.extend_from_slice(&1u64.to_be_bytes());
    qcat(7, &body)
}

fn seed_index_lifecycle(rig: &Rig, tag: u8) {
    let key = index_key_for();
    let mut bytes = rig.model_value(&key).expect("seeded index record");
    bytes[index_lifecycle_offset()] = tag;
    let bytes = reseal_qcat(bytes);
    rig.seed_model(&key, &bytes);
}

/// The canonical manifest key of one prepared candidate.
fn candidate_manifest_key(candidate: &RemoteGeneration) -> ObjectKey {
    crate::publication::manifest_key(
        shard(),
        generation(candidate.generation()),
        candidate.manifest(),
    )
    .unwrap()
}

/// Reject one attempt before any create, mutation or etcd write.
async fn assert_rejected(rig: &mut Rig, attempt: PublishAttempt, expected: AdmissionFailure) {
    let etcd_before = rig.etcd_image();
    rig.objects.reset();
    let caller = default_caller();
    let result = rig.publish(&caller, attempt).await;
    assert_not_admitted(result, expected);
    assert_eq!(
        rig.objects.counts(),
        (0, 0, 0),
        "rejection submits no create and no CAS"
    );
    assert_eq!(
        rig.objects.mutations(),
        (0, 0, 0),
        "rejection creates, replaces and deletes nothing"
    );
    assert_eq!(rig.etcd_image(), etcd_before, "rejection writes no etcd");
}

// ---------------------------------------------------------------------------
// T1 — only a verified, enrolled node incarnation may publish.
// ---------------------------------------------------------------------------

#[tokio::test(start_paused = true)]
async fn publication_g2_t1_unverified_callers_are_rejected_before_any_write() {
    let mut rig = Rig::ready("t1").await;
    let prepared = rig.prepare(RemoteBaseGeneration::Empty, "a", 1).await;
    let attempt = rig.attempt(2, RemoteBaseGeneration::Empty, &prepared);
    let etcd_before = rig.etcd_image();

    // The trusted recovery form is a read-only historical context.
    rig.objects.reset();
    assert_not_authorized(
        rig.publish(&PublicationCaller::recovery(), attempt.clone())
            .await,
        crate::publication::CallerError::NotANode,
    );
    assert_eq!(rig.objects.counts(), (0, 0, 0));
    assert_eq!(rig.etcd_image(), etcd_before, "no control read or write");

    // A different node incarnation is not the admitted writer.
    assert_not_admitted(
        rig.publish(&node_caller(2, 1), attempt.clone()).await,
        AdmissionFailure::Incarnation,
    );
    assert_not_admitted(
        rig.publish(&node_caller(1, 9), attempt.clone()).await,
        AdmissionFailure::Incarnation,
    );
    assert_eq!(rig.objects.counts(), (0, 0, 0));
    assert_eq!(rig.etcd_image(), etcd_before, "no etcd write");

    // The exact admitted node incarnation is authorized and commits.
    let outcome = rig.publish(&default_caller(), attempt).await.unwrap();
    assert_eq!(outcome, ReconcileOutcome::CommittedCurrent);
}

#[tokio::test(start_paused = true)]
async fn publication_g2_expired_local_proof_refuses_before_authority_metadata() {
    // Preparation is identical in both rigs. Only the explicit test-clock
    // advance distinguishes the rejected attempt from the committed control.
    let mut valid = Rig::ready("proof-valid").await;
    let prepared = valid.prepare(RemoteBaseGeneration::Empty, "a", 1).await;
    let attempt = valid.attempt(2, RemoteBaseGeneration::Empty, &prepared);
    let expected = valid
        .intent(&attempt, owner_at(1, 1, 1))
        .committed()
        .unwrap();
    assert_eq!(
        valid.publish(&default_caller(), attempt).await.unwrap(),
        ReconcileOutcome::CommittedCurrent
    );
    assert_eq!(valid.pointer().committed(), Some(expected));
    assert_eq!(valid.objects.counts().1, 1, "the control submits one CAS");

    let mut expired = Rig::ready("proof-expired").await;
    let prepared = expired.prepare(RemoteBaseGeneration::Empty, "a", 1).await;
    let attempt = expired.attempt(2, RemoteBaseGeneration::Empty, &prepared);
    let pointer_before = expired.pointer_bytes();
    let etcd_before = expired.etcd_image();
    expired.objects.reset();

    // The captured 15-second lease proof is valid for only 12 seconds after
    // the safety margin. No fixture I/O or scheduler delay decides this case.
    tokio::time::advance(Duration::from_secs(13)).await;
    assert_not_admitted(
        expired.publish(&default_caller(), attempt).await,
        AdmissionFailure::NotLeader,
    );
    assert_eq!(expired.objects.versioned_reads(), 0);
    assert_eq!(expired.objects.gets(), 0);
    assert_eq!(expired.objects.heads(), 0);
    assert_eq!(expired.objects.counts(), (0, 0, 0));
    assert_eq!(expired.objects.mutations(), (0, 0, 0));
    assert_eq!(expired.pointer_bytes(), pointer_before);
    assert_eq!(expired.etcd_image(), etcd_before);
}

// ---------------------------------------------------------------------------
// T2 — admission, gate and pointer agreement precede any CAS.
// ---------------------------------------------------------------------------

#[tokio::test(start_paused = true)]
async fn publication_g2_t2_admission_rejects_every_counterexample_before_cas() {
    // Valid first generation through the full checked path.
    let mut valid = Rig::ready("t2-valid").await;
    let prepared = valid.prepare(RemoteBaseGeneration::Empty, "a", 1).await;
    let attempt = valid.attempt(2, RemoteBaseGeneration::Empty, &prepared);
    assert_eq!(
        valid.publish(&default_caller(), attempt).await.unwrap(),
        ReconcileOutcome::CommittedCurrent
    );

    // Missing durable allocation record.
    let mut rig = Rig::ready("t2-missing-grant").await;
    let prepared = rig.prepare(RemoteBaseGeneration::Empty, "a", 1).await;
    let attempt = rig.attempt(2, RemoteBaseGeneration::Empty, &prepared);
    rig.delete_model(&grant_key_for());
    assert_rejected(&mut rig, attempt, AdmissionFailure::Grant).await;

    // A mismatched allocation/normal-gate generation is a closed gate.
    let mut rig = Rig::ready("t2-gate").await;
    let prepared = rig.prepare(RemoteBaseGeneration::Empty, "a", 1).await;
    let schema_sha = rig.seed.sha;
    rig.seed_model(
        &grant_key_for(),
        &populated_grant(
            2,
            1,
            {
                let mut id = [0u8; 16];
                id[..8].copy_from_slice(&2u64.to_be_bytes());
                id[8..].copy_from_slice(&1u64.to_be_bytes());
                id
            },
            1,
            1,
            1,
            rig.seed.schema_version,
            schema_sha,
            1,
        ),
    );
    let gate_attempt = PublishAttempt::new(
        shard(),
        recovery(2),
        GrantId::from_parts(recovery(2), epoch(1)),
        revision(2),
        RemoteBaseGeneration::Empty,
        prepared.candidate().clone(),
        publication(0xb1),
    )
    .unwrap();
    assert_rejected(&mut rig, gate_attempt, AdmissionFailure::Gate).await;

    // Non-Provisioned catalog lifecycle.
    let mut rig = Rig::ready("t2-lifecycle").await;
    let prepared = rig.prepare(RemoteBaseGeneration::Empty, "a", 1).await;
    let attempt = rig.attempt(2, RemoteBaseGeneration::Empty, &prepared);
    seed_index_lifecycle(&rig, 4);
    assert_rejected(&mut rig, attempt.clone(), AdmissionFailure::NotProvisioned).await;
    // A semantic rejection is a decision: the local leader proof is retained.
    assert_not_admitted(
        rig.publish(&default_caller(), attempt).await,
        AdmissionFailure::NotProvisioned,
    );

    // An adapter that does not advertise conditional versioned updates is
    // rejected before any provider I/O or control read.
    let unqualified = Arc::new(CountingStore::new(Arc::new(FakeObjectStore::immutable())));
    let etcd_before = rig.etcd_image();
    let attempt = rig.attempt(2, RemoteBaseGeneration::Empty, &prepared);
    let result = rig
        .coord
        .publish_generation(
            &default_caller(),
            attempt,
            &rig.verifier.clone(),
            Arc::clone(&unqualified),
        )
        .await;
    assert!(matches!(result, Err(PublishError::Unavailable)));
    assert_eq!(unqualified.counts(), (0, 0, 0));
    assert_eq!(rig.etcd_image(), etcd_before);

    // Stale grant and stale incarnation after a real takeover.
    let mut rig = Rig::ready("t2-stale-grant").await;
    let prepared = rig.prepare(RemoteBaseGeneration::Empty, "a", 1).await;
    let attempt = rig.attempt(2, RemoteBaseGeneration::Empty, &prepared);
    rig.restart_writer().await;
    let successor = rig
        .coord
        .allocate_writer_grant(shard(), rig.objects.as_ref())
        .await
        .unwrap();
    assert_eq!(successor.epoch().get(), 2);
    assert_rejected(&mut rig, attempt.clone(), AdmissionFailure::Assignment).await;
    let stale_caller = node_caller(1, 1);
    rig.objects.reset();
    let etcd_before = rig.etcd_image();
    let fresh_attempt = rig.attempt_with(
        successor.grant_id(),
        2,
        RemoteBaseGeneration::Empty,
        &prepared,
        0xc1,
    );
    assert_not_admitted(
        rig.publish(&stale_caller, fresh_attempt).await,
        AdmissionFailure::Incarnation,
    );
    assert_eq!(rig.objects.counts(), (0, 0, 0));
    assert_eq!(rig.etcd_image(), etcd_before);

    // Owner mismatch with the observed pointer.
    let mut rig = Rig::ready("t2-owner").await;
    let prepared = rig.prepare(RemoteBaseGeneration::Empty, "a", 1).await;
    let attempt = rig.attempt(2, RemoteBaseGeneration::Empty, &prepared);
    rig.seed_pointer(&pointer_with_owner(owner_at(1, 1, 2)));
    assert_rejected(&mut rig, attempt, AdmissionFailure::Authority).await;

    // Request revision and complete committed base mismatch.
    let mut rig = Rig::ready("t2-revision").await;
    let prepared = rig.prepare(RemoteBaseGeneration::Empty, "a", 1).await;
    let attempt = rig.attempt(3, RemoteBaseGeneration::Empty, &prepared);
    assert_rejected(&mut rig, attempt, AdmissionFailure::Authority).await;
    let mut rig = Rig::ready("t2-base").await;
    let attempt = PublishAttempt::new(
        shard(),
        recovery(1),
        grant(1),
        revision(2),
        RemoteBaseGeneration::Committed(remote_generation(1, b"seeded base")),
        remote_generation(2, b"seeded candidate"),
        publication(0xe1),
    )
    .unwrap();
    assert_rejected(&mut rig, attempt, AdmissionFailure::Authority).await;

    // Stale leader: the durable lease is gone and no leader proof remains.
    let mut rig = Rig::ready("t2-leader").await;
    let prepared = rig.prepare(RemoteBaseGeneration::Empty, "a", 1).await;
    let attempt = rig.attempt(2, RemoteBaseGeneration::Empty, &prepared);
    let lease = rig
        .model
        .lock()
        .unwrap()
        .current(&leader_key())
        .map(|version| version.lease);
    if let Some(lease) = lease {
        rig.model.lock().unwrap().expire(lease);
    }
    assert_rejected(&mut rig, attempt.clone(), AdmissionFailure::NotLeader).await;
    // A lost local leader proof is abandoned, never silently reused.
    assert_not_admitted(
        rig.publish(&default_caller(), attempt).await,
        AdmissionFailure::NotLeader,
    );

    // Zero and overflow successors can never even be constructed.
    assert_eq!(
        RemoteGeneration::new(0, ContentDescriptor::of(b"m"))
            .unwrap_err()
            .to_string(),
        "invalid remote index configuration: remote generation must be >= 1"
    );
    let max_base = RemoteGeneration::new(u64::MAX, ContentDescriptor::of(b"m")).unwrap();
    assert!(
        PublishAttempt::new(
            shard(),
            recovery(1),
            grant(1),
            revision(2),
            RemoteBaseGeneration::Committed(max_base),
            RemoteGeneration::new(u64::MAX, ContentDescriptor::of(b"n")).unwrap(),
            publication(0xd1),
        )
        .is_err(),
        "a generation-u64::MAX successor overflows"
    );
    assert!(
        PublishAttempt::new(
            shard(),
            recovery(1),
            grant(1),
            revision(2),
            RemoteBaseGeneration::Empty,
            RemoteGeneration::new(2, ContentDescriptor::of(b"n")).unwrap(),
            publication(0xd2),
        )
        .is_err(),
        "an empty base admits only generation 1"
    );
}

// ---------------------------------------------------------------------------
// T2 — a caller outside the admitted incarnation reads no authority metadata.
// ---------------------------------------------------------------------------

/// Require one denied publication attempt to perform no scoped ObjectStore I/O
/// and leave both the pointer bytes and the complete etcd image unchanged.
async fn assert_denied_without_authority_read(
    rig: &mut Rig,
    caller: &PublicationCaller,
    attempt: PublishAttempt,
    pointer_before: &[u8],
    etcd_before: &(
        i64,
        std::collections::BTreeMap<Vec<u8>, crate::catalog::kv::KvPair>,
    ),
) {
    rig.objects.reset();
    let result = rig.publish(caller, attempt).await;
    assert_not_admitted(result, AdmissionFailure::Incarnation);
    assert_eq!(
        rig.objects.versioned_reads(),
        0,
        "a denied caller reads no CURRENT"
    );
    assert_eq!(
        rig.objects.gets(),
        0,
        "a denied caller reads no intent or history"
    );
    assert_eq!(rig.objects.heads(), 0, "a denied caller sends no HEAD");
    assert!(
        rig.objects.get_keys().is_empty(),
        "a denied caller forwards no GET"
    );
    assert_eq!(
        rig.objects.counts(),
        (0, 0, 0),
        "a denied caller writes nothing"
    );
    assert_eq!(
        rig.objects.mutations(),
        (0, 0, 0),
        "a denied caller creates, replaces and deletes nothing"
    );
    assert_eq!(rig.pointer_bytes(), pointer_before, "CURRENT is unchanged");
    assert_eq!(rig.etcd_image(), *etcd_before, "denial writes no etcd");
}

#[tokio::test(start_paused = true)]
async fn publication_g2_t2_denied_callers_read_no_authority_metadata() {
    let mut rig = Rig::ready("t2-denied-reads").await;
    let (_first, _first_intent, second, _second_intent) = publish_two(&mut rig).await;
    let history_key = rig.history_key_for(1);
    let history_bytes = rig.object(&history_key).expect("generation-one history");
    let successor = rig
        .prepare(
            RemoteBaseGeneration::Committed(second.candidate().clone()),
            "c",
            3,
        )
        .await;
    let current = rig.pointer().revision().get();
    assert_eq!(current, 4, "two publications advanced the pointer twice");
    let attempt = rig.attempt_with(
        grant(1),
        current,
        RemoteBaseGeneration::Committed(second.candidate().clone()),
        &successor,
        0xa4,
    );
    // This case qualifies caller denial, not leader-lease expiry. One real
    // active tick refreshes the local bounded leader proof so a slow or
    // contended instrumented run cannot turn the intended caller rejection
    // into a lease-expiry `NotLeader`. The independent baselines are taken
    // after the refresh, and every denial assertion below is unchanged.
    let renewed = rig.coord.tick().await.expect("the fixture leader renews");
    assert!(
        matches!(
            renewed,
            CoordinatorTick::Stable { .. } | CoordinatorTick::Changed { .. }
        ),
        "a live leader renewal is neither a standby nor a fresh election: {renewed:?}"
    );
    let pointer_before = rig.pointer_bytes();
    let etcd_before = rig.etcd_image();

    for caller in [node_caller(2, 1), node_caller(1, 9)] {
        assert_denied_without_authority_read(
            &mut rig,
            &caller,
            attempt.clone(),
            &pointer_before,
            &etcd_before,
        )
        .await;
    }

    // Malformed bound history must not surface before the caller is denied.
    let mut corrupt = history_bytes.clone();
    corrupt[24] ^= 0xff;
    rig.seed_object(&history_key, &corrupt);
    for caller in [node_caller(2, 1), node_caller(1, 9)] {
        assert_denied_without_authority_read(
            &mut rig,
            &caller,
            attempt.clone(),
            &pointer_before,
            &etcd_before,
        )
        .await;
    }

    // Adversarial control: the admitted caller does observe the corrupt history
    // as a typed metadata error, proving the fixture is genuinely malformed.
    rig.objects.reset();
    let result = rig.publish(&default_caller(), attempt).await;
    assert!(
        matches!(
            result,
            Err(PublishError::Metadata(MetadataError::CorruptRecord))
        ),
        "the admitted caller encounters the corrupt predecessor history, got {result:?}"
    );
    assert_eq!(rig.pointer_bytes(), pointer_before, "no CAS was submitted");
    assert_eq!(rig.etcd_image(), etcd_before, "no etcd write");
    assert_eq!(rig.objects.counts(), (0, 0, 0));
    rig.seed_object(&history_key, &history_bytes);
}

#[tokio::test(start_paused = true)]
async fn publication_g2_active_parity_and_refusals() {
    let mut results = Vec::new();
    for active in [false, true] {
        let mut rig = Rig::ready(if active { "active" } else { "provisioned" }).await;
        if active {
            seed_index_lifecycle(&rig, 6);
            let bytes = rig.model_value(&index_key_for()).unwrap();
            assert_eq!(bytes[index_lifecycle_offset()], 6);
        }
        let etcd_before = rig.etcd_image();
        let first = rig.prepare(RemoteBaseGeneration::Empty, "a", 1).await;
        let caller = default_caller();
        let first_attempt = rig.attempt(2, RemoteBaseGeneration::Empty, &first);
        let first_outcome = rig.publish(&caller, first_attempt.clone()).await.unwrap();
        assert_eq!(first_outcome, ReconcileOutcome::CommittedCurrent);
        let second = rig
            .prepare(
                RemoteBaseGeneration::Committed(first.candidate().clone()),
                "b",
                2,
            )
            .await;
        let second_attempt = rig.attempt(
            3,
            RemoteBaseGeneration::Committed(first.candidate().clone()),
            &second,
        );
        assert_eq!(
            rig.publish(&caller, second_attempt).await.unwrap(),
            ReconcileOutcome::CommittedCurrent
        );
        let before_historical = rig.pointer_bytes();
        let historical = rig.publish(&caller, first_attempt).await.unwrap();
        assert_eq!(historical, ReconcileOutcome::CommittedHistorical);
        assert_eq!(rig.pointer_bytes(), before_historical);
        assert_eq!(
            rig.etcd_image(),
            etcd_before,
            "publication on Active writes no etcd"
        );
        assert_eq!(rig.objects.counts().1, 2, "one token CAS per generation");
        assert_eq!(rig.objects.counts().2, 0, "publication never deletes");

        // Wrong caller is still refused before any provider mutation.
        let prepared = rig
            .prepare(
                RemoteBaseGeneration::Committed(second.candidate().clone()),
                "c",
                3,
            )
            .await;
        let wrong_attempt = rig.attempt(
            4,
            RemoteBaseGeneration::Committed(second.candidate().clone()),
            &prepared,
        );
        let pointer_before = rig.pointer_bytes();
        let objects_before = rig.objects.counts();
        let wrong = rig.publish(&node_caller(2, 1), wrong_attempt).await;
        assert!(wrong.is_err());
        assert_eq!(rig.pointer_bytes(), pointer_before);
        assert_eq!(rig.objects.counts(), objects_before);
        results.push((rig.pointer_bytes(), rig.objects.counts(), first_outcome));
    }
    assert_eq!(
        results[0], results[1],
        "Active matches Provisioned byte-for-byte"
    );
}

// ---------------------------------------------------------------------------
// T3 — a stale token never overwrites a takeover and never rebases.
// ---------------------------------------------------------------------------

#[tokio::test(start_paused = true)]
async fn publication_g2_t3_stale_token_never_overwrites_a_takeover() {
    let mut rig = Rig::ready("t3").await;
    let prepared = rig.prepare(RemoteBaseGeneration::Empty, "a", 1).await;
    let attempt = rig.attempt(2, RemoteBaseGeneration::Empty, &prepared);
    let caller = default_caller();
    let etcd_before = rig.etcd_image();
    let bytes_before = rig.pointer_bytes();

    let (arrived, release) = rig.objects.arm_pre_cas();
    let objects = Arc::clone(&rig.objects);
    let verifier = rig.verifier.clone();
    let mut parked = Box::pin(
        rig.coord
            .publish_generation(&caller, attempt, &verifier, objects),
    );
    tokio::select! {
        result = &mut parked => panic!("completed before its pre-CAS boundary: {result:?}"),
        arrived = arrived => arrived.expect("pre-CAS arrival"),
    }
    assert_eq!(rig.objects.counts().1, 0, "a parked call forwards no CAS");
    assert_eq!(
        rig.raw
            .object(&pointer_key(shard()).unwrap())
            .expect("pointer"),
        bytes_before,
        "no pointer write yet"
    );

    // A real takeover: successor leadership, a restarted writer incarnation and
    // a higher durable grant installed by an independent Coordinator handle.
    expire_leader(&rig.model);
    let mut successor =
        CoordinatorDriver::new(rig.connector.clone(), CoordinatorId::new(2).unwrap());
    let mut acquired = false;
    for _ in 0..20 {
        if matches!(successor.tick().await, Ok(CoordinatorTick::Acquired { .. })) {
            acquired = true;
            break;
        }
    }
    assert!(acquired, "successor leadership");
    reassign_writer(&mut rig.node, &mut successor, &rig.connector).await;
    let fresh = successor
        .allocate_writer_grant(shard(), rig.objects.as_ref())
        .await
        .unwrap();
    assert_eq!(fresh.epoch().get(), 2);
    assert_eq!(fresh.incarnation().get(), 2);
    let installed = successor
        .install_owner(shard(), fresh.grant_id(), rig.objects.as_ref())
        .await
        .unwrap();
    assert_eq!(installed.owner(), owner_at(1, 2, 2));
    let takeover_bytes = rig
        .raw
        .object(&pointer_key(shard()).unwrap())
        .expect("takeover pointer");
    assert_ne!(
        takeover_bytes, bytes_before,
        "the takeover replaced the pointer"
    );
    let etcd_before_release = model_image(&rig.model.lock().unwrap());

    // Releasing the parked exact-token CAS can only conflict with the takeover.
    rig.objects.reset();
    release.send(()).expect("release the parked CAS");
    let outcome = parked
        .await
        .expect("a fenced request is a definite rejection");
    assert_eq!(outcome, ReconcileOutcome::Rejected);
    assert_eq!(
        rig.objects.counts(),
        (0, 1, 0),
        "only the parked invocation's single exact-token CAS is forwarded"
    );
    assert_eq!(
        rig.pointer_bytes(),
        takeover_bytes,
        "the takeover is not overwritten"
    );
    assert_eq!(
        rig.pointer().owner(),
        Some(owner_at(1, 2, 2)),
        "no implicit rebase or owner rollback"
    );
    assert_eq!(rig.pointer().committed(), None);
    assert_eq!(
        rig.etcd_image(),
        etcd_before_release,
        "the fenced publication writes no etcd"
    );
    assert_eq!(
        rig.objects.counts().1,
        1,
        "the invocation never retried the CAS"
    );
    let _ = etcd_before;
}

// ---------------------------------------------------------------------------
// T4 — independent candidate verification precedes metadata and CAS.
// ---------------------------------------------------------------------------

fn full_object_key(relative: &str) -> ObjectKey {
    canonical_data_prefix(shard())
        .unwrap()
        .object_key(relative)
        .unwrap()
}

/// Assert the last publication failed candidate verification without any write.
async fn assert_candidate_rejected(rig: &mut Rig, attempt: PublishAttempt) {
    let etcd_before = rig.etcd_image();
    let bytes_before = rig.pointer_bytes();
    rig.objects.reset();
    let result = rig.publish(&default_caller(), attempt).await;
    assert!(
        matches!(result, Err(PublishError::Candidate(_))),
        "expected a candidate verification failure, got {result:?}"
    );
    assert_eq!(rig.objects.counts(), (0, 0, 0));
    assert_eq!(rig.pointer_bytes(), bytes_before);
    assert_eq!(rig.etcd_image(), etcd_before);
}

#[tokio::test(start_paused = true)]
async fn publication_g2_t4_candidate_verification_precedes_metadata_and_cas() {
    use quervant_core::segment::{Manifest, SegmentLimits};

    let mut rig = Rig::ready("t4").await;
    let prepared = rig.prepare(RemoteBaseGeneration::Empty, "a", 1).await;
    let attempt = rig.attempt(2, RemoteBaseGeneration::Empty, &prepared);
    let manifest_key = candidate_manifest_key(prepared.candidate());
    let manifest_bytes = rig.object(&manifest_key).expect("uploaded manifest");
    let manifest = Manifest::decode(&manifest_bytes, &SegmentLimits::default()).expect("manifest");
    assert_eq!(manifest.segments.len(), 1, "one real segment");

    // Missing segment dependency.
    let segment_key = full_object_key(&manifest.segments[0].object_key);
    let segment_bytes = rig.object(&segment_key).expect("uploaded segment");
    rig.remove_object(&segment_key).await;
    assert_candidate_rejected(&mut rig, attempt.clone()).await;
    rig.seed_object(&segment_key, &segment_bytes);

    // Corrupt manifest bytes under the exact canonical key.
    let mut corrupt = manifest_bytes.clone();
    let middle = corrupt.len() / 2;
    corrupt[middle] ^= 0xff;
    rig.seed_object(&manifest_key, &corrupt);
    assert_candidate_rejected(&mut rig, attempt.clone()).await;

    // Correct bytes stored under a non-canonical (generation-only) path.
    rig.remove_object(&manifest_key).await;
    let decoy = full_object_key(&format!(
        "index/manifests/g-{:016x}.manifest",
        prepared.candidate().generation()
    ));
    rig.seed_object(&decoy, &manifest_bytes);
    assert_candidate_rejected(&mut rig, attempt.clone()).await;

    // Restore the exact canonical object and prove the same request commits.
    rig.remove_object(&decoy).await;
    rig.seed_object(&manifest_key, &manifest_bytes);
    let outcome = rig.publish(&default_caller(), attempt).await.unwrap();
    assert_eq!(outcome, ReconcileOutcome::CommittedCurrent);
}

#[tokio::test(start_paused = true)]
async fn publication_g2_t4_verified_schema_and_bounds_are_trust_supplied() {
    // Wrong schema: the prepared candidate does not match the frozen catalog
    // descriptor, so it is rejected before any authority metadata is written.
    let mut rig = Rig::ready("t4-schema").await;
    let workspace = temp_workspace("t4-schema-writer");
    std::fs::create_dir_all(&workspace).unwrap();
    let config = RemoteConfig::new(canonical_data_prefix(shard()).unwrap(), &workspace);
    let other_schema = quervant_core::contract::schema::Schema::new(
        vec![quervant_core::contract::schema::FieldDefinition::new(
            "m",
            quervant_core::contract::value::FieldType::I64,
            quervant_core::contract::document::Cardinality::Single,
            quervant_core::contract::schema::FieldOptions::new(false, true, false),
        )],
        None,
    )
    .unwrap();
    let mut writer = ExternalPublicationWriter::open_from_base(
        Arc::clone(&rig.raw),
        config,
        other_schema,
        AnalyzerRegistry::builtin(),
        IndexLimits::default(),
        RemoteBaseGeneration::Empty,
    )
    .await
    .unwrap();
    let mut doc = Document::new(DocumentKey::new("m").unwrap());
    doc.insert("m", FieldValues::Single(FieldValue::I64(7)))
        .unwrap();
    writer.insert(doc).unwrap();
    let prepared = match writer.prepare_commit().await.unwrap() {
        PreparationOutcome::Prepared(prepared) => prepared,
        PreparationOutcome::NoChange => panic!("preparation must advance"),
    };
    writer.close().unwrap();
    let attempt = rig.attempt(2, RemoteBaseGeneration::Empty, &prepared);
    assert_candidate_rejected(&mut rig, attempt).await;
    let _ = std::fs::remove_dir_all(&workspace);

    // Exact-at-limit manifest bound verifies; one byte less is rejected before
    // any authority metadata or CAS.
    let mut rig = Rig::ready("t4-limit").await;
    let prepared = rig.prepare(RemoteBaseGeneration::Empty, "a", 1).await;
    let length = prepared.candidate().manifest().length;
    let exact = PublicationVerifier::new(temp_workspace("t4-limit-exact"))
        .with_limits(IndexLimits::default().with_max_manifest_bytes(length));
    let attempt = rig.attempt(2, RemoteBaseGeneration::Empty, &prepared);
    let exact_result = rig
        .coord
        .publish_generation(&default_caller(), attempt, &exact, Arc::clone(&rig.objects))
        .await;
    assert_eq!(exact_result.unwrap(), ReconcileOutcome::CommittedCurrent);
    let _ = std::fs::remove_dir_all(exact.workspace_root());

    let mut rig = Rig::ready("t4-over-limit").await;
    let prepared = rig.prepare(RemoteBaseGeneration::Empty, "a", 1).await;
    let length = prepared.candidate().manifest().length;
    assert!(length > 1);
    rig.verifier = PublicationVerifier::new(temp_workspace("t4-over-limit-verifier"))
        .with_limits(IndexLimits::default().with_max_manifest_bytes(length - 1));
    let attempt = rig.attempt(2, RemoteBaseGeneration::Empty, &prepared);
    assert_candidate_rejected(&mut rig, attempt).await;
}

// ---------------------------------------------------------------------------
// T5 — predecessor history and intent precede the single CAS.
// ---------------------------------------------------------------------------

#[tokio::test(start_paused = true)]
async fn publication_g2_t5_history_and_intent_precede_the_single_cas() {
    let mut rig = Rig::ready("t5").await;
    let first = rig.prepare(RemoteBaseGeneration::Empty, "a", 1).await;
    let first_attempt = rig.attempt(2, RemoteBaseGeneration::Empty, &first);
    let first_intent = rig.intent(&first_attempt, owner_at(1, 1, 1));
    rig.objects.reset();
    assert_eq!(
        rig.publish(&default_caller(), first_attempt.clone())
            .await
            .unwrap(),
        ReconcileOutcome::CommittedCurrent
    );
    let first_intent_key = rig.intent_key_for(&first_intent);
    assert_eq!(
        rig.object(&first_intent_key).as_deref(),
        Some(first_intent.encode().unwrap().as_slice()),
        "the immutable QINT record is exactly the admitted request"
    );
    assert!(
        rig.object(&rig.history_key_for(1)).is_none(),
        "generation one creates no predecessor history"
    );
    assert_eq!(
        rig.objects.counts(),
        (1, 1, 0),
        "one intent create, one CAS"
    );
    assert_eq!(
        rig.pointer().committed(),
        Some(first_intent.committed().unwrap())
    );

    // The successor confirms the exact predecessor history before its intent and
    // CAS: the immutable generation-one record is created first and never
    // replaced.
    let second = rig
        .prepare(
            RemoteBaseGeneration::Committed(first.candidate().clone()),
            "b",
            2,
        )
        .await;
    let second_attempt = rig.attempt(
        3,
        RemoteBaseGeneration::Committed(first.candidate().clone()),
        &second,
    );
    let second_intent = rig.intent(&second_attempt, owner_at(1, 1, 1));
    rig.objects.reset();
    assert_eq!(
        rig.publish(&default_caller(), second_attempt.clone())
            .await
            .unwrap(),
        ReconcileOutcome::CommittedCurrent
    );
    let history = PublicationHistory::new(shard(), first_intent.committed().unwrap()).unwrap();
    assert_eq!(
        rig.object(&rig.history_key_for(1)).as_deref(),
        Some(history.encode().unwrap().as_slice()),
        "the exact QHIS v1 predecessor record is preserved"
    );
    assert_eq!(
        rig.object(&rig.intent_key_for(&second_intent)).as_deref(),
        Some(second_intent.encode().unwrap().as_slice())
    );
    assert_eq!(
        rig.objects.counts(),
        (2, 1, 0),
        "one history create, one intent create, one CAS"
    );
    assert_eq!(
        rig.pointer().committed(),
        Some(second_intent.committed().unwrap())
    );

    // A conflicting predecessor record blocks the successor before any CAS.
    let mut rig = Rig::ready("t5-conflict").await;
    let first = rig.prepare(RemoteBaseGeneration::Empty, "a", 1).await;
    let first_attempt = rig.attempt(2, RemoteBaseGeneration::Empty, &first);
    let first_intent = rig.intent(&first_attempt, owner_at(1, 1, 1));
    rig.publish(&default_caller(), first_attempt).await.unwrap();
    let conflicting = PublicationHistory::new(shard(), committed_at(1, publication(0xfe))).unwrap();
    rig.seed_object(&rig.history_key_for(1), &conflicting.encode().unwrap());
    let second = rig
        .prepare(
            RemoteBaseGeneration::Committed(first.candidate().clone()),
            "b",
            2,
        )
        .await;
    let second_attempt = rig.attempt(
        3,
        RemoteBaseGeneration::Committed(first.candidate().clone()),
        &second,
    );
    let second_intent = rig.intent(&second_attempt, owner_at(1, 1, 1));
    let bytes_before = rig.pointer_bytes();
    rig.objects.reset();
    let result = rig.publish(&default_caller(), second_attempt).await;
    assert!(
        matches!(
            result,
            Err(PublishError::Metadata(MetadataError::IdentityConflict))
        ),
        "conflicting history blocks the successor, got {result:?}"
    );
    assert_eq!(
        rig.objects.counts(),
        (1, 0, 0),
        "the exact strict create conflicted and no CAS was submitted"
    );
    assert_eq!(rig.pointer_bytes(), bytes_before);
    assert!(rig.object(&rig.intent_key_for(&second_intent)).is_none());
    let _ = first_intent;

    // An uncertain history create that did not apply blocks the CAS.
    let mut rig = Rig::ready("t5-uncertain").await;
    let first = rig.prepare(RemoteBaseGeneration::Empty, "a", 1).await;
    let first_attempt = rig.attempt(2, RemoteBaseGeneration::Empty, &first);
    rig.publish(&default_caller(), first_attempt).await.unwrap();
    let second = rig
        .prepare(
            RemoteBaseGeneration::Committed(first.candidate().clone()),
            "b",
            2,
        )
        .await;
    let second_attempt = rig.attempt(
        3,
        RemoteBaseGeneration::Committed(first.candidate().clone()),
        &second,
    );
    rig.objects.reset();
    rig.objects.set_create_mode(CreateMode::UnknownNoApply);
    let result = rig.publish(&default_caller(), second_attempt).await;
    assert!(
        matches!(result, Err(PublishError::OutcomeUnknown)),
        "an unconfirmed history create is never a durable acknowledgment, got {result:?}"
    );
    assert_eq!(rig.objects.counts(), (0, 0, 0));
    assert_eq!(rig.objects.counts().1, 0, "no CAS is submitted");

    // A conflicting intent under the same key blocks the CAS.
    let mut rig = Rig::ready("t5-intent").await;
    let first = rig.prepare(RemoteBaseGeneration::Empty, "a", 1).await;
    let first_attempt = rig.attempt(2, RemoteBaseGeneration::Empty, &first);
    rig.publish(&default_caller(), first_attempt).await.unwrap();
    let second = rig
        .prepare(
            RemoteBaseGeneration::Committed(first.candidate().clone()),
            "b",
            2,
        )
        .await;
    let second_attempt = rig.attempt(
        3,
        RemoteBaseGeneration::Committed(first.candidate().clone()),
        &second,
    );
    // Same generation and publication identity, different complete bytes.
    let decoy_attempt = PublishAttempt::new(
        shard(),
        recovery(1),
        grant(1),
        revision(3),
        RemoteBaseGeneration::Committed(first.candidate().clone()),
        remote_generation(2, b"decoy candidate manifest"),
        publication(0xa3),
    )
    .unwrap();
    let decoy_intent = rig.intent(&decoy_attempt, owner_at(1, 1, 1));
    assert_eq!(
        decoy_intent.publication_id(),
        rig.intent(&second_attempt, owner_at(1, 1, 1))
            .publication_id()
    );
    rig.seed_object(
        &rig.intent_key_for(&decoy_intent),
        &decoy_intent.encode().unwrap(),
    );
    rig.objects.reset();
    let bytes_before = rig.pointer_bytes();
    let result = rig.publish(&default_caller(), second_attempt).await;
    assert!(
        matches!(
            result,
            Err(PublishError::Metadata(MetadataError::IdentityConflict))
        ),
        "a different valid intent under the same key blocks the CAS, got {result:?}"
    );
    assert_eq!(
        rig.objects.counts(),
        (2, 0, 0),
        "the predecessor history create succeeded, the intent create conflicted and no CAS was submitted"
    );
    assert_eq!(rig.pointer_bytes(), bytes_before);
}

#[tokio::test(start_paused = true)]
async fn publication_g2_t5_cancellation_never_yields_a_durable_acknowledgment() {
    // Cancelled before the immutable intent create: nothing is durable.
    let mut rig = Rig::ready("t5-cancel-create").await;
    let prepared = rig.prepare(RemoteBaseGeneration::Empty, "a", 1).await;
    let attempt = rig.attempt(2, RemoteBaseGeneration::Empty, &prepared);
    let bytes_before = rig.pointer_bytes();
    let (arrived, release) = rig.objects.arm_pre_create();
    let objects = Arc::clone(&rig.objects);
    let verifier = rig.verifier.clone();
    let caller = default_caller();
    let mut parked =
        Box::pin(
            rig.coord
                .publish_generation(&caller, attempt.clone(), &verifier, objects),
        );
    tokio::select! {
        result = &mut parked => panic!("completed before the create boundary: {result:?}"),
        arrived = arrived => arrived.expect("pre-create arrival"),
    }
    drop(parked);
    drop(release);
    assert_eq!(rig.objects.counts(), (0, 0, 0));
    assert_eq!(rig.pointer_bytes(), bytes_before);

    // Cancelled after the intent create but before the CAS: the pointer never
    // advances, so no durable acknowledgment exists.
    let mut rig = Rig::ready("t5-cancel-cas").await;
    let prepared = rig.prepare(RemoteBaseGeneration::Empty, "a", 1).await;
    let attempt = rig.attempt(2, RemoteBaseGeneration::Empty, &prepared);
    let bytes_before = rig.pointer_bytes();
    let (arrived, release) = rig.objects.arm_pre_cas();
    let objects = Arc::clone(&rig.objects);
    let verifier = rig.verifier.clone();
    let caller = default_caller();
    let mut parked = Box::pin(
        rig.coord
            .publish_generation(&caller, attempt, &verifier, objects),
    );
    tokio::select! {
        result = &mut parked => panic!("completed before the CAS boundary: {result:?}"),
        arrived = arrived => arrived.expect("pre-CAS arrival"),
    }
    drop(parked);
    drop(release);
    assert_eq!(rig.objects.counts().1, 0, "no CAS was submitted");
    assert_eq!(rig.pointer_bytes(), bytes_before);
    assert_eq!(rig.pointer().committed(), None);
}

// ---------------------------------------------------------------------------
// T6 — every submitted outcome is decided by the reconciliation oracle.
// ---------------------------------------------------------------------------

#[tokio::test(start_paused = true)]
async fn publication_g2_t6_submitted_outcomes_follow_the_reconciliation_oracle() {
    // Applied provider write with a lost acknowledgment.
    let mut rig = Rig::ready("t6-applied").await;
    let prepared = rig.prepare(RemoteBaseGeneration::Empty, "a", 1).await;
    let attempt = rig.attempt(2, RemoteBaseGeneration::Empty, &prepared);
    let intent = rig.intent(&attempt, owner_at(1, 1, 1));
    rig.objects.set_cas_mode(CasMode::UnknownAfterApply);
    assert_eq!(
        rig.publish(&default_caller(), attempt.clone())
            .await
            .unwrap(),
        ReconcileOutcome::CommittedCurrent,
        "an exact read-only proof turns a lost acknowledgment into a commit"
    );
    assert_eq!(
        rig.objects.counts(),
        (1, 1, 0),
        "exactly one intent and one CAS"
    );
    assert_eq!(rig.pointer().committed(), Some(intent.committed().unwrap()));

    // Unknown without application: the unchanged original revision stays unknown.
    let mut rig = Rig::ready("t6-unknown").await;
    let prepared = rig.prepare(RemoteBaseGeneration::Empty, "a", 1).await;
    let attempt = rig.attempt(2, RemoteBaseGeneration::Empty, &prepared);
    rig.objects.set_cas_mode(CasMode::UnknownNoApply);
    assert_eq!(
        rig.publish(&default_caller(), attempt).await.unwrap(),
        ReconcileOutcome::OutcomeUnknown
    );
    assert_eq!(rig.objects.counts().1, 1, "exactly one submission");
    assert_eq!(
        rig.pointer().revision().get(),
        2,
        "the pointer is unchanged"
    );
    assert_eq!(rig.pointer().committed(), None);

    // An unreadable post-submission reconciliation is never a rejection.
    let mut rig = Rig::ready("t6-unreadable").await;
    let prepared = rig.prepare(RemoteBaseGeneration::Empty, "a", 1).await;
    let attempt = rig.attempt(2, RemoteBaseGeneration::Empty, &prepared);
    let intent = rig.intent(&attempt, owner_at(1, 1, 1));
    rig.objects.fail_read_after_next_cas();
    let result = rig.publish(&default_caller(), attempt).await;
    assert!(
        matches!(result, Err(PublishError::OutcomeUnknown)),
        "an unreadable confirmation is unknown, got {result:?}"
    );
    assert_eq!(rig.objects.counts().1, 1);
    assert_eq!(
        rig.pointer().committed(),
        Some(intent.committed().unwrap()),
        "the applied CAS is observed independently"
    );

    // A definite semantic conflict follows the oracle: a different publication
    // won the target generation and no new CAS is submitted. The rival's exact
    // QINT is staged as a previously uncertain intent first, so the persisted
    // intent precondition admits the historical confirmation path.
    let mut rig = Rig::ready("t6-conflict").await;
    let prepared = rig.prepare(RemoteBaseGeneration::Empty, "a", 1).await;
    let first_attempt = rig.attempt(2, RemoteBaseGeneration::Empty, &prepared);
    let first_intent = rig.intent(&first_attempt, owner_at(1, 1, 1));
    rig.publish(&default_caller(), first_attempt).await.unwrap();
    let rival_attempt = rig.attempt_with(grant(1), 2, RemoteBaseGeneration::Empty, &prepared, 0xbf);
    let rival_intent = rig.intent(&rival_attempt, owner_at(1, 1, 1));
    rig.seed_object(
        &rig.intent_key_for(&rival_intent),
        &rival_intent.encode().unwrap(),
    );
    rig.objects.reset();
    let outcome = rig.publish(&default_caller(), rival_attempt).await.unwrap();
    assert_eq!(
        outcome,
        ReconcileOutcome::Conflict {
            winner: first_intent.committed().unwrap()
        }
    );
    assert_eq!(
        rig.objects.counts(),
        (0, 0, 0),
        "no metadata write and no CAS"
    );

    // An unpersisted rival attempt under an already committed generation is an
    // unknown outcome: absence of the exact persisted QINT never discloses a
    // winner or submits a CAS.
    let unpersisted_attempt =
        rig.attempt_with(grant(1), 2, RemoteBaseGeneration::Empty, &prepared, 0xc0);
    rig.objects.reset();
    let bytes_before = rig.pointer_bytes();
    let outcome = rig
        .publish(&default_caller(), unpersisted_attempt)
        .await
        .unwrap();
    assert_eq!(outcome, ReconcileOutcome::OutcomeUnknown);
    assert_eq!(
        rig.objects.counts(),
        (0, 0, 0),
        "no metadata write, no CAS and no delete"
    );
    assert_eq!(rig.pointer_bytes(), bytes_before);
}

// ---------------------------------------------------------------------------
// T7 — later generations prove the exact original through required history.
// ---------------------------------------------------------------------------

/// Publish generation one and then generation two through the checked path.
async fn publish_two(
    rig: &mut Rig,
) -> (
    PreparedGeneration,
    PublicationIntent,
    PreparedGeneration,
    PublicationIntent,
) {
    let first = rig.prepare(RemoteBaseGeneration::Empty, "a", 1).await;
    let first_attempt = rig.attempt(2, RemoteBaseGeneration::Empty, &first);
    let first_intent = rig.intent(&first_attempt, owner_at(1, 1, 1));
    assert_eq!(
        rig.publish(&default_caller(), first_attempt).await.unwrap(),
        ReconcileOutcome::CommittedCurrent
    );
    let second = rig
        .prepare(
            RemoteBaseGeneration::Committed(first.candidate().clone()),
            "b",
            2,
        )
        .await;
    let second_attempt = rig.attempt(
        3,
        RemoteBaseGeneration::Committed(first.candidate().clone()),
        &second,
    );
    let second_intent = rig.intent(&second_attempt, owner_at(1, 1, 1));
    assert_eq!(
        rig.publish(&default_caller(), second_attempt)
            .await
            .unwrap(),
        ReconcileOutcome::CommittedCurrent
    );
    (first, first_intent, second, second_intent)
}

#[tokio::test(start_paused = true)]
async fn publication_g2_t7_later_generations_prove_the_exact_original() {
    let mut rig = Rig::ready("t7").await;
    let (first, _first_intent, second, second_intent) = publish_two(&mut rig).await;
    assert_eq!(
        rig.pointer().committed(),
        Some(second_intent.committed().unwrap())
    );

    // Re-submitting the original generation-one attempt is proven historical
    // and performs no metadata write or CAS.
    let original = rig.attempt(2, RemoteBaseGeneration::Empty, &first);
    rig.objects.reset();
    assert_eq!(
        rig.publish(&default_caller(), original.clone())
            .await
            .unwrap(),
        ReconcileOutcome::CommittedHistorical
    );
    assert_eq!(
        rig.objects.counts(),
        (0, 0, 0),
        "history proof writes nothing"
    );

    // Missing history is an error, never a committed outcome.
    let history_key = rig.history_key_for(1);
    let history_bytes = rig.object(&history_key).expect("generation-one history");
    rig.remove_object(&history_key).await;
    let result = rig.publish(&default_caller(), original.clone()).await;
    assert!(
        matches!(
            result,
            Err(PublishError::Metadata(MetadataError::MissingMetadata))
        ),
        "missing history is an error, got {result:?}"
    );

    // Corrupt history is an error, never a committed outcome.
    let mut corrupt = history_bytes.clone();
    corrupt[24] ^= 0xff;
    rig.seed_object(&history_key, &corrupt);
    let result = rig.publish(&default_caller(), original.clone()).await;
    assert!(
        matches!(result, Err(PublishError::Metadata(_))),
        "corrupt history is an error, got {result:?}"
    );
    rig.seed_object(&history_key, &history_bytes);

    // A complete QPUB that merely claims a higher generation is insufficient:
    // its bound intent is absent, so no committed outcome is reported.
    let fabricated = committed_at(3, publication(0x99));
    let pointer = changed(rig.pointer().publish_generation(
        rig.pointer().revision(),
        shard(),
        recovery(1),
        owner_at(1, 1, 1),
        Some(second_intent.committed().unwrap()),
        fabricated,
    ));
    rig.seed_pointer(&pointer);
    let result = rig.publish(&default_caller(), original).await;
    assert!(
        matches!(result, Err(PublishError::Metadata(_))),
        "a higher generation descriptor alone never proves publication, got {result:?}"
    );
    assert_eq!(
        rig.pointer().committed(),
        Some(fabricated),
        "the fabricated image is only test state"
    );
    let _ = second;
}

// ---------------------------------------------------------------------------
// T8 — reconciliation is authorized, read-only and never regains admission.
// ---------------------------------------------------------------------------

#[tokio::test(start_paused = true)]
async fn publication_g2_t8_reconciliation_is_authorized_and_read_only() {
    let mut rig = Rig::ready("t8").await;
    let first = rig.prepare(RemoteBaseGeneration::Empty, "a", 1).await;
    let first_attempt = rig.attempt(2, RemoteBaseGeneration::Empty, &first);
    let first_intent = rig.intent(&first_attempt, owner_at(1, 1, 1));
    rig.publish(&default_caller(), first_attempt).await.unwrap();

    // Real takeover: a successor leader, a restarted writer incarnation and a
    // higher durable grant installed by the trusted path.
    rig.elect(2).await;
    rig.restart_writer().await;
    let successor = rig
        .coord
        .allocate_writer_grant(shard(), rig.objects.as_ref())
        .await
        .unwrap();
    assert_eq!(successor.incarnation().get(), 2);
    rig.coord
        .install_owner(shard(), successor.grant_id(), rig.objects.as_ref())
        .await
        .unwrap();

    // Generation two is published by the new incarnation, so generation one is
    // now historical.
    let second = rig
        .prepare(
            RemoteBaseGeneration::Committed(first.candidate().clone()),
            "b",
            2,
        )
        .await;
    let expected = rig.pointer().revision().get();
    let second_attempt = rig.attempt_with(
        successor.grant_id(),
        expected,
        RemoteBaseGeneration::Committed(first.candidate().clone()),
        &second,
        0xa3,
    );
    assert_eq!(
        rig.publish(&node_caller(1, 2), second_attempt)
            .await
            .unwrap(),
        ReconcileOutcome::CommittedCurrent
    );

    let pointer_before = rig.pointer_bytes();
    let etcd_before = rig.etcd_image();
    rig.objects.reset();

    // The stale original incarnation reconciles its own authenticated intent.
    let stale = node_caller(1, 1);
    assert_eq!(
        rig.coord
            .reconcile_publication(&stale, &first_intent, rig.objects.as_ref())
            .await
            .unwrap(),
        ReconcileOutcome::CommittedHistorical
    );

    // A different node can never read it.
    assert_not_authorized(
        rig.coord
            .reconcile_publication(&node_caller(2, 9), &first_intent, rig.objects.as_ref())
            .await,
        crate::publication::CallerError::NotEnrolled,
    );

    // The trusted Coordinator/Authority recovery form can.
    assert_eq!(
        rig.coord
            .recover_publication(&first_intent, rig.objects.as_ref())
            .await
            .unwrap(),
        ReconcileOutcome::CommittedHistorical
    );

    // Reconciliation and recovery are read-only and never regain admission.
    assert_eq!(rig.objects.counts(), (0, 0, 0));
    assert_eq!(rig.pointer_bytes(), pointer_before);
    assert_eq!(rig.etcd_image(), etcd_before);

    // An absent exact persisted QINT after a later generation is unknown, with
    // one scoped QINT GET and no CURRENT/history read, winner or write.
    let absent_attempt = rig.attempt_with(grant(1), 3, RemoteBaseGeneration::Empty, &first, 0xc1);
    let absent_intent = rig.intent(&absent_attempt, owner_at(1, 1, 1));
    let absent_key = rig.intent_key_for(&absent_intent);
    assert!(rig.object(&absent_key).is_none());
    rig.objects.reset();
    assert_eq!(
        rig.coord
            .reconcile_publication(&stale, &absent_intent, rig.objects.as_ref())
            .await
            .unwrap(),
        ReconcileOutcome::OutcomeUnknown
    );
    assert_eq!(
        rig.objects.get_keys(),
        vec![absent_key.as_str().to_owned()],
        "only the scoped QINT key is read"
    );
    assert_eq!(rig.objects.versioned_reads(), 0, "no CURRENT read");
    assert_eq!(rig.objects.counts(), (0, 0, 0));
    assert_eq!(rig.pointer_bytes(), pointer_before);
    assert_eq!(rig.etcd_image(), etcd_before);

    // A same-key persisted QINT owned by another node is unauthorized before
    // any other persisted field is compared, with no winner and no write.
    let foreign_attempt = rig.attempt_with(grant(1), 3, RemoteBaseGeneration::Empty, &first, 0xc2);
    let foreign_supplied = rig.intent(&foreign_attempt, owner_at(1, 1, 1));
    let foreign_persisted = rig.intent(&foreign_attempt, owner_at(2, 1, 1));
    let foreign_key = rig.intent_key_for(&foreign_supplied);
    assert_eq!(foreign_key, rig.intent_key_for(&foreign_persisted));
    rig.seed_object(&foreign_key, &foreign_persisted.encode().unwrap());
    rig.objects.reset();
    assert_not_authorized(
        rig.coord
            .reconcile_publication(&stale, &foreign_supplied, rig.objects.as_ref())
            .await,
        crate::publication::CallerError::NotEnrolled,
    );
    assert_eq!(
        rig.objects.get_keys(),
        vec![foreign_key.as_str().to_owned()],
        "only the scoped QINT key is read"
    );
    assert_eq!(rig.objects.versioned_reads(), 0, "no CURRENT read");
    assert_eq!(rig.objects.counts(), (0, 0, 0));
    assert_eq!(rig.pointer_bytes(), pointer_before);
    assert_eq!(rig.etcd_image(), etcd_before);

    // A same-key persisted QINT with the same owner but different complete
    // request bytes is an identity conflict, with no winner and no write.
    let different_supplied_attempt =
        rig.attempt_with(grant(1), 3, RemoteBaseGeneration::Empty, &first, 0xc3);
    let different_supplied = rig.intent(&different_supplied_attempt, owner_at(1, 1, 1));
    let different_persisted_attempt =
        rig.attempt_with(grant(1), 4, RemoteBaseGeneration::Empty, &first, 0xc3);
    let different_persisted = rig.intent(&different_persisted_attempt, owner_at(1, 1, 1));
    let different_key = rig.intent_key_for(&different_supplied);
    assert_eq!(different_key, rig.intent_key_for(&different_persisted));
    assert_ne!(different_supplied, different_persisted);
    rig.seed_object(&different_key, &different_persisted.encode().unwrap());
    rig.objects.reset();
    let result = rig
        .coord
        .reconcile_publication(&stale, &different_supplied, rig.objects.as_ref())
        .await;
    assert!(
        matches!(
            result,
            Err(PublishError::Metadata(MetadataError::IdentityConflict))
        ),
        "a different complete persisted intent is an identity conflict, got {result:?}"
    );
    assert_eq!(
        rig.objects.get_keys(),
        vec![different_key.as_str().to_owned()],
        "only the scoped QINT key is read"
    );
    assert_eq!(rig.objects.versioned_reads(), 0, "no CURRENT read");
    assert_eq!(rig.objects.counts(), (0, 0, 0));
    assert_eq!(rig.pointer_bytes(), pointer_before);
    assert_eq!(rig.etcd_image(), etcd_before);

    // A corrupt persisted QINT is a typed error, never a confirmation.
    let corrupt_attempt = rig.attempt_with(grant(1), 3, RemoteBaseGeneration::Empty, &first, 0xc4);
    let corrupt_intent = rig.intent(&corrupt_attempt, owner_at(1, 1, 1));
    let corrupt_key = rig.intent_key_for(&corrupt_intent);
    rig.seed_object(&corrupt_key, b"not-a-canonical-qint");
    rig.objects.reset();
    let result = rig
        .coord
        .reconcile_publication(&stale, &corrupt_intent, rig.objects.as_ref())
        .await;
    assert!(
        matches!(
            result,
            Err(PublishError::Metadata(MetadataError::CorruptRecord))
        ),
        "corrupt persisted QINT is a typed error, got {result:?}"
    );
    assert_eq!(
        rig.objects.get_keys(),
        vec![corrupt_key.as_str().to_owned()],
        "only the scoped QINT key is read"
    );
    assert_eq!(rig.objects.versioned_reads(), 0, "no CURRENT read");
    assert_eq!(rig.objects.counts(), (0, 0, 0));
    assert_eq!(rig.pointer_bytes(), pointer_before);
    assert_eq!(rig.etcd_image(), etcd_before);

    // An unavailable persisted QINT retains its typed provider error and never
    // reads CURRENT/history or writes anything.
    let unavailable_attempt =
        rig.attempt_with(grant(1), 3, RemoteBaseGeneration::Empty, &first, 0xc5);
    let unavailable_intent = rig.intent(&unavailable_attempt, owner_at(1, 1, 1));
    rig.objects.reset();
    rig.objects.fail_next_get.store(true, Ordering::SeqCst);
    let result = rig
        .coord
        .reconcile_publication(&stale, &unavailable_intent, rig.objects.as_ref())
        .await;
    assert!(
        matches!(result, Err(PublishError::Unavailable)),
        "an unavailable persisted QINT is a typed error, got {result:?}"
    );
    assert!(
        rig.objects.get_keys().is_empty(),
        "the injected failure returns before forwarding any GET"
    );
    assert_eq!(rig.objects.versioned_reads(), 0, "no CURRENT read");
    assert_eq!(rig.objects.counts(), (0, 0, 0));
    assert_eq!(rig.pointer_bytes(), pointer_before);
    assert_eq!(rig.etcd_image(), etcd_before);

    // Authorized reconciliation of inaccessible history is a typed error, not a
    // committed outcome and not a write.
    rig.remove_object(&rig.history_key_for(1)).await;
    let result = rig
        .coord
        .reconcile_publication(&stale, &first_intent, rig.objects.as_ref())
        .await;
    assert!(
        matches!(
            result,
            Err(PublishError::Metadata(MetadataError::MissingMetadata))
        ),
        "inaccessible history is a typed error, got {result:?}"
    );
    let result = rig
        .coord
        .recover_publication(&first_intent, rig.objects.as_ref())
        .await;
    assert!(matches!(result, Err(PublishError::Metadata(_))));
    assert_not_authorized(
        rig.coord
            .reconcile_publication(&node_caller(2, 9), &first_intent, rig.objects.as_ref())
            .await,
        crate::publication::CallerError::NotEnrolled,
    );
    assert_eq!(rig.pointer_bytes(), pointer_before);
}

// ---------------------------------------------------------------------------
// D04-H deterministic recovery-generation barriers.
// ---------------------------------------------------------------------------

fn recovery_pair_operation(source: u64) -> RecoveryOperationId {
    RecoveryOperationId::from_source(recovery(source)).unwrap()
}

#[tokio::test(start_paused = true)]
async fn recovery_h1_completes_generation_barrier_and_new_generation_controls() {
    let mut rig = Rig::ready("rec-h1").await;
    let shard = shard();
    let before = rig.pointer();
    assert_eq!(before.recovery_generation(), recovery(1));
    let before_committed = before.committed();
    let before_revision = before.revision();
    let operation = recovery_pair_operation(1);

    assert_eq!(
        rig.recover(operation).await.unwrap(),
        crate::control::RecoveryOutcome::Reopened
    );

    let pointer = rig.pointer();
    assert_eq!(pointer.recovery_generation(), recovery(2));
    assert_eq!(pointer.state(), PointerState::Normal);
    assert_eq!(pointer.recovery_operation(), Some(operation));
    assert_eq!(pointer.owner(), None);
    assert_eq!(pointer.committed(), before_committed);
    assert_eq!(pointer.revision().get(), before_revision.get() + 2);
    let gate = rig.gate().unwrap();
    assert_eq!(gate.phase, crate::catalog::codec::PHASE_NORMAL);
    assert_eq!(gate.effective_generation, 2);
    assert_eq!(gate.operation(), Some(*operation.as_bytes()));
    let allocation = rig.allocation().unwrap();
    assert_eq!(allocation.recovery_generation, 2);
    assert!(allocation.is_empty());

    // A new-generation grant starts at epoch one and installs normally.
    let fresh = rig
        .coord
        .allocate_writer_grant(shard, rig.objects.as_ref())
        .await
        .unwrap();
    assert_eq!(fresh.recovery_generation(), recovery(2));
    assert_eq!(fresh.epoch(), epoch(1));
    let installed = rig
        .coord
        .install_owner(shard, fresh.grant_id(), rig.objects.as_ref())
        .await
        .unwrap();
    assert_eq!(installed.owner(), rig.new_owner(2, 1, 1, 1));

    // An old-generation grant can never install again even with a numerically
    // higher epoch than the new generation's installed epoch.
    let old_grant = GrantId::from_parts(recovery(1), epoch(9));
    assert_eq!(
        rig.coord
            .install_owner(shard, old_grant, rig.objects.as_ref())
            .await
            .unwrap_err(),
        ControlError::StaleAssignment
    );

    // Publication under the reopened target generation succeeds.
    let prepared = rig.prepare(RemoteBaseGeneration::Empty, "h1", 1).await;
    let attempt = rig.attempt_with(
        fresh.grant_id(),
        rig.pointer().revision().get(),
        RemoteBaseGeneration::Empty,
        &prepared,
        0xd1,
    );
    assert_eq!(
        rig.publish(&default_caller(), attempt).await.unwrap(),
        ReconcileOutcome::CommittedCurrent
    );
    assert_eq!(rig.pointer().recovery_generation(), recovery(2));
    assert_eq!(rig.pointer().recovery_operation(), Some(operation));
}

#[tokio::test(start_paused = true)]
async fn recovery_h2_authorization_and_leader_loss_never_write() {
    let mut rig = Rig::ready("rec-h2").await;
    let operation = recovery_pair_operation(1);
    let gate_before = rig.gate().unwrap();
    let revision_before = rig.etcd_image().0;

    let node_principal = Principal::new("writer-node".to_owned(), ServiceRole::SearchNode);
    assert_eq!(
        crate::control::RecoveryAuthorization::issue(&node_principal).unwrap_err(),
        ControlError::PermissionDenied
    );

    expire_leader(&rig.model);
    let revision_after_expiry = rig.etcd_image().0;
    assert!(revision_after_expiry >= revision_before);
    assert_eq!(
        rig.recover(operation).await.unwrap_err(),
        ControlError::NotLeader
    );
    assert_eq!(rig.gate().unwrap(), gate_before);
    assert_eq!(rig.etcd_image().0, revision_after_expiry);
    assert_eq!(rig.pointer_bytes(), rig.pointer_bytes());

    // Failover and ordinary ticks never advance the recovery generation.
    rig.elect(2).await;
    let _ = rig.coord.tick().await;
    assert_eq!(rig.gate().unwrap(), gate_before);
    assert_eq!(rig.pointer().recovery_generation(), recovery(1));

    // The same exact operation resumes under the successor leader.
    assert_eq!(
        rig.recover(operation).await.unwrap(),
        crate::control::RecoveryOutcome::Reopened
    );
    assert_eq!(rig.pointer().recovery_generation(), recovery(2));
    assert_eq!(rig.gate().unwrap().effective_generation, 2);
}

#[tokio::test(start_paused = true)]
async fn recovery_h3_closed_phases_reject_all_ordinary_admissions() {
    let mut rig = Rig::ready("rec-h3").await;
    let shard_id = shard();
    let operation = recovery_pair_operation(1);
    let prepared = rig.prepare(RemoteBaseGeneration::Empty, "h3", 1).await;
    let old_attempt = rig.attempt(
        rig.pointer().revision().get(),
        RemoteBaseGeneration::Empty,
        &prepared,
    );

    // Stop after the durable FENCING close by withholding the Begin CAS.
    rig.objects.set_cas_mode(CasMode::UnknownNoApply);
    assert_eq!(
        rig.recover(operation).await.unwrap_err(),
        ControlError::AmbiguousWrite
    );
    rig.objects.set_cas_mode(CasMode::Normal);
    assert_eq!(
        rig.gate().unwrap().phase,
        crate::catalog::codec::PHASE_FENCING
    );
    assert_eq!(rig.pointer().state(), PointerState::Normal);

    rig.elect(2).await;
    rig.objects.reset();
    assert_eq!(
        rig.coord
            .allocate_writer_grant(shard_id, rig.objects.as_ref())
            .await
            .unwrap_err(),
        ControlError::InvalidAuthority
    );
    assert_eq!(
        rig.coord
            .install_owner(shard_id, grant(1), rig.objects.as_ref())
            .await
            .unwrap_err(),
        ControlError::InvalidAuthority
    );
    assert_not_admitted(
        rig.publish(&default_caller(), old_attempt.clone()).await,
        AdmissionFailure::Gate,
    );
    assert_eq!(rig.pointer().state(), PointerState::Normal);

    // Resume the same operation and then model the later closed phases.
    assert_eq!(
        rig.recover(operation).await.unwrap(),
        crate::control::RecoveryOutcome::Reopened
    );
    let mut rig = Rig::ready("rec-h3b").await;
    let shard_id = shard();
    let operation = recovery_pair_operation(1);
    let prepared = rig.prepare(RemoteBaseGeneration::Empty, "h3b", 1).await;
    let initial = rig.pointer();
    let recovering =
        changed(initial.begin_recovery(initial.revision(), shard_id, recovery(1), operation));
    rig.seed_pointer(&recovering);
    let allocation = crate::catalog::codec::GrantAllocation::empty(shard_id, 2);
    rig.seed_model_replacement(&rig.allocation_key(), &allocation.encode().unwrap());
    for phase in [
        crate::catalog::codec::PHASE_RECONCILING,
        crate::catalog::codec::PHASE_FINISHING,
    ] {
        let gate = crate::catalog::codec::RecoveryControl::operational(
            shard_id,
            phase,
            *operation.as_bytes(),
        )
        .unwrap();
        rig.seed_model_replacement(&rig.recovery_key(), &gate.encode().unwrap());
        rig.objects.reset();
        let attempt = rig.attempt(
            recovering.revision().get(),
            RemoteBaseGeneration::Empty,
            &prepared,
        );
        assert_eq!(
            rig.coord
                .allocate_writer_grant(shard_id, rig.objects.as_ref())
                .await
                .unwrap_err(),
            ControlError::InvalidAuthority
        );
        assert_eq!(
            rig.coord
                .install_owner(shard_id, grant(1), rig.objects.as_ref())
                .await
                .unwrap_err(),
            ControlError::InvalidAuthority
        );
        assert_not_admitted(
            rig.publish(&default_caller(), attempt).await,
            AdmissionFailure::Gate,
        );
    }

    // A matching FINISHING state can still finish and reopen normally.
    assert_eq!(
        rig.recover(operation).await.unwrap(),
        crate::control::RecoveryOutcome::Reopened
    );
    assert_eq!(rig.pointer().recovery_generation(), recovery(2));
    let fresh = rig
        .coord
        .allocate_writer_grant(shard_id, rig.objects.as_ref())
        .await
        .unwrap();
    assert_eq!(fresh.recovery_generation(), recovery(2));
    assert_eq!(fresh.epoch(), epoch(1));
}

#[tokio::test(start_paused = true)]
async fn recovery_h4_post_barrier_verification_precedes_the_only_reset() {
    let mut rig = Rig::ready("rec-h4").await;
    let shard = shard();
    let prepared = rig.prepare(RemoteBaseGeneration::Empty, "h4", 1).await;
    let attempt = rig.attempt(
        rig.pointer().revision().get(),
        RemoteBaseGeneration::Empty,
        &prepared,
    );
    assert_eq!(
        rig.publish(&default_caller(), attempt).await.unwrap(),
        ReconcileOutcome::CommittedCurrent
    );
    let committed = rig.pointer().committed().expect("committed generation");
    let manifest = crate::publication::manifest_key(
        shard,
        generation(committed.generation().get()),
        committed.manifest(),
    )
    .unwrap();
    let manifest_bytes = rig.object(&manifest).expect("manifest bytes");
    rig.remove_object(&manifest).await;
    let pointer_before = rig.pointer();
    let allocation_before = rig.allocation().unwrap();
    let operation = recovery_pair_operation(1);

    assert_eq!(
        rig.recover(operation).await.unwrap_err(),
        ControlError::InvalidAuthority
    );
    assert_eq!(
        rig.gate().unwrap().phase,
        crate::catalog::codec::PHASE_FENCING
    );
    assert_eq!(rig.pointer().state(), PointerState::Recovering);
    assert_eq!(rig.pointer().committed(), pointer_before.committed());
    assert_eq!(rig.pointer().recovery_generation(), recovery(2));
    assert_eq!(rig.allocation().unwrap(), allocation_before);
    assert_eq!(allocation_before.recovery_generation, 1);

    // Restoring the immutable dependency allows the same operation to resume,
    // preserve the descriptor and only then replace the allocation domain.
    rig.seed_object(&manifest, &manifest_bytes);
    assert_eq!(
        rig.recover(operation).await.unwrap(),
        crate::control::RecoveryOutcome::Reopened
    );
    assert_eq!(rig.pointer().committed(), Some(committed));
    assert_eq!(rig.pointer().recovery_generation(), recovery(2));
    let allocation = rig.allocation().unwrap();
    assert_eq!(allocation.recovery_generation, 2);
    assert!(allocation.is_empty());
}

#[tokio::test(start_paused = true)]
async fn recovery_h5_stale_operations_conflict_after_a_later_barrier() {
    let mut rig = Rig::ready("rec-h5").await;
    let first = recovery_pair_operation(1);
    let second = recovery_pair_operation(2);
    assert_eq!(
        rig.recover(first).await.unwrap(),
        crate::control::RecoveryOutcome::Reopened
    );
    rig.objects.reset();
    let txns = rig.connector.recovery_txn_calls();
    assert_eq!(
        rig.recover(first).await.unwrap(),
        crate::control::RecoveryOutcome::AlreadyComplete
    );
    assert_eq!(rig.connector.recovery_txn_calls(), txns);

    assert_eq!(
        rig.recover(second).await.unwrap(),
        crate::control::RecoveryOutcome::Reopened
    );
    let gate = rig.gate().unwrap();
    let pointer = rig.pointer();
    let revision = rig.etcd_image().0;
    rig.objects.reset();
    let txns = rig.connector.recovery_txn_calls();
    assert_eq!(
        rig.recover(first).await.unwrap_err(),
        ControlError::OperationConflict
    );
    assert_eq!(rig.gate().unwrap(), gate);
    assert_eq!(rig.pointer(), pointer);
    assert_eq!(rig.etcd_image().0, revision);
    assert_eq!(rig.connector.recovery_txn_calls(), txns);
}

#[tokio::test(start_paused = true)]
async fn recovery_h6_lost_barrier_acknowledgments_reconcile_from_fresh_reads() {
    let mut rig = Rig::ready("rec-h6").await;
    let operation = recovery_pair_operation(1);
    rig.objects.set_cas_mode(CasMode::UnknownAfterApply);
    assert_eq!(
        rig.recover(operation).await.unwrap(),
        crate::control::RecoveryOutcome::Reopened
    );
    assert_eq!(rig.objects.counts().1, 2, "begin and finish each one CAS");
    rig.objects.set_cas_mode(CasMode::Normal);
    assert_eq!(rig.pointer().recovery_generation(), recovery(2));
    assert_eq!(rig.pointer().state(), PointerState::Normal);
    assert_eq!(rig.pointer().owner(), None);
}

#[tokio::test(start_paused = true)]
async fn recovery_h7_lost_finish_acknowledgment_never_falsely_reopens() {
    let mut rig = Rig::ready("rec-h7").await;
    let shard = shard();
    let operation = recovery_pair_operation(1);
    let initial = rig.pointer();
    let recovering =
        changed(initial.begin_recovery(initial.revision(), shard, recovery(1), operation));
    rig.seed_pointer(&recovering);
    let allocation = crate::catalog::codec::GrantAllocation::empty(shard, 2);
    rig.seed_model_replacement(&rig.allocation_key(), &allocation.encode().unwrap());
    let finishing = crate::catalog::codec::RecoveryControl::operational(
        shard,
        crate::catalog::codec::PHASE_FINISHING,
        *operation.as_bytes(),
    )
    .unwrap();
    rig.seed_model_replacement(&rig.recovery_key(), &finishing.encode().unwrap());

    rig.objects.set_cas_mode(CasMode::UnknownNoApply);
    assert_eq!(
        rig.recover(operation).await.unwrap_err(),
        ControlError::AmbiguousWrite
    );
    rig.objects.set_cas_mode(CasMode::Normal);
    assert_eq!(rig.pointer(), recovering);
    assert_eq!(rig.gate().unwrap(), finishing);
    assert_eq!(rig.allocation().unwrap().recovery_generation, 2);

    // The uncertain invocation abandoned its local proof; a successor resumes
    // the same durable operation from the first incomplete phase.
    rig.elect(2).await;
    assert_eq!(
        rig.recover(operation).await.unwrap(),
        crate::control::RecoveryOutcome::Reopened
    );
    assert_eq!(rig.pointer().recovery_generation(), recovery(2));
    assert_eq!(rig.pointer().state(), PointerState::Normal);
    assert_eq!(
        rig.gate().unwrap().phase,
        crate::catalog::codec::PHASE_NORMAL
    );
}

#[tokio::test(start_paused = true)]
async fn recovery_h8_competing_pointer_cas_before_begin_conflicts_then_resumes() {
    let mut rig = Rig::ready("rec-h8").await;
    let shard = shard();
    let operation = recovery_pair_operation(1);
    let key = pointer_key(shard).unwrap();
    let limits = TransferLimits::new(512);
    let base = rig.pointer();
    let version = rig
        .objects
        .read_versioned(&key, &limits)
        .await
        .unwrap()
        .version;
    let competing_owner = rig.new_owner(1, 1, 1, 2);
    let competing =
        changed(base.install_owner(base.revision(), shard, recovery(1), competing_owner));
    let competing_bytes = competing.encode().unwrap();
    let competing_descriptor = ContentDescriptor::of(&competing_bytes);
    let committed = base.committed();
    let authorization = Rig::authority();
    let verifier = rig.verifier.clone();
    let objects = Arc::clone(&rig.objects);
    let model = Arc::clone(&rig.model);
    let raw = Arc::clone(&rig.raw);
    let recovery_key = rig.recovery_key();
    let (arrived, release) = rig.objects.arm_pre_cas();
    let mut parked = Box::pin(rig.coord.recover_generation(
        &authorization,
        shard,
        operation,
        &verifier,
        objects,
    ));
    tokio::select! {
        result = &mut parked => panic!("completed before the Begin CAS boundary: {result:?}"),
        arrived = arrived => arrived.expect("pre-Begin-CAS arrival"),
    }
    let closed = model
        .lock()
        .unwrap()
        .current(&recovery_key)
        .map(|version| crate::catalog::codec::RecoveryControl::decode(&version.value).unwrap())
        .expect("durable FENCING gate");
    assert_eq!(closed.phase, crate::catalog::codec::PHASE_FENCING);
    assert_eq!(closed.operation(), Some(*operation.as_bytes()));
    rig.objects
        .compare_and_swap(
            &key,
            &version,
            &competing_descriptor,
            &competing_bytes,
            &limits,
        )
        .await
        .expect("competing pointer CAS applies before Begin");
    release.send(()).expect("release Begin CAS");
    assert_eq!(parked.await.unwrap_err(), ControlError::Conflict);
    let observed = raw.object(&key).expect("competing pointer");
    assert_eq!(
        PublicationPointer::decode(&observed, shard).unwrap(),
        competing
    );

    // A new invocation observes the winning pointer and installs the exact
    // barrier from the same source generation.
    assert_eq!(
        rig.recover(operation).await.unwrap(),
        crate::control::RecoveryOutcome::Reopened
    );
    let pointer = rig.pointer();
    assert_eq!(pointer.recovery_generation(), recovery(2));
    assert_eq!(pointer.recovery_operation(), Some(operation));
    assert_eq!(pointer.owner(), None);
    assert_eq!(pointer.committed(), committed);
    assert_eq!(rig.allocation().unwrap().recovery_generation, 2);
    assert!(rig.allocation().unwrap().is_empty());
}

#[tokio::test(start_paused = true)]
async fn recovery_h9_wrong_shard_and_missing_pointer_fail_before_any_write() {
    let mut rig = Rig::ready("rec-h9").await;
    let shard = shard();
    let operation = recovery_pair_operation(1);
    let authorization = Rig::authority();
    let verifier = rig.verifier.clone();
    let foreign = RoutingTopology::new(2)
        .unwrap()
        .shard(cid(), id1(), 1)
        .unwrap();
    let gate = rig.gate().unwrap();
    let revision = rig.etcd_image().0;
    let txns = rig.connector.recovery_txn_calls();
    assert!(
        rig.coord
            .recover_generation(
                &authorization,
                foreign,
                operation,
                &verifier,
                Arc::clone(&rig.objects),
            )
            .await
            .is_err()
    );
    assert_eq!(rig.gate().unwrap(), gate);
    assert_eq!(rig.etcd_image().0, revision);
    assert_eq!(rig.connector.recovery_txn_calls(), txns);

    rig.remove_object(&pointer_key(shard).unwrap()).await;
    let revision = rig.etcd_image().0;
    assert_eq!(
        rig.recover(operation).await.unwrap_err(),
        ControlError::MissingAuthority
    );
    assert_eq!(rig.gate().unwrap(), gate);
    assert_eq!(rig.etcd_image().0, revision);
    assert_eq!(rig.connector.recovery_txn_calls(), txns);
}

#[tokio::test(start_paused = true)]
async fn recovery_h10_old_publisher_outcome_remains_readable_without_activation() {
    let mut rig = Rig::ready("rec-h10").await;
    let prepared = rig.prepare(RemoteBaseGeneration::Empty, "h10", 1).await;
    let attempt = rig.attempt(
        rig.pointer().revision().get(),
        RemoteBaseGeneration::Empty,
        &prepared,
    );
    let intent = rig.intent(&attempt, owner_at(1, 1, 1));
    assert_eq!(
        rig.publish(&default_caller(), attempt).await.unwrap(),
        ReconcileOutcome::CommittedCurrent
    );
    let committed = rig.pointer().committed();
    assert_eq!(
        rig.recover(recovery_pair_operation(1)).await.unwrap(),
        crate::control::RecoveryOutcome::Reopened
    );
    let pointer_before = rig.pointer();
    assert_eq!(pointer_before.owner(), None);
    assert_eq!(pointer_before.committed(), committed);
    rig.objects.reset();
    assert_eq!(
        rig.coord
            .reconcile_publication(&default_caller(), &intent, rig.objects.as_ref())
            .await
            .unwrap(),
        ReconcileOutcome::CommittedCurrent
    );
    assert_eq!(rig.pointer(), pointer_before);
}

#[tokio::test(start_paused = true)]
async fn recovery_h11_cancellation_before_begin_cas_keeps_the_gate_closed() {
    let mut rig = Rig::ready("rec-h11").await;
    let shard = shard();
    let operation = recovery_pair_operation(1);
    let authorization = Rig::authority();
    let verifier = rig.verifier.clone();
    let objects = Arc::clone(&rig.objects);
    let (arrived, release) = rig.objects.arm_pre_cas();
    let mut parked = Box::pin(rig.coord.recover_generation(
        &authorization,
        shard,
        operation,
        &verifier,
        objects,
    ));
    tokio::select! {
        result = &mut parked => panic!("completed before the Begin CAS boundary: {result:?}"),
        arrived = arrived => arrived.expect("pre-Begin-CAS arrival"),
    }
    // Drop the invocation before its only Begin submission. The admission gate
    // remains closed and no pointer CAS was forwarded.
    drop(parked);
    drop(release);
    assert_eq!(rig.objects.counts().1, 0);
    assert_eq!(
        rig.gate().unwrap().phase,
        crate::catalog::codec::PHASE_FENCING
    );
    assert_eq!(rig.pointer().state(), PointerState::Normal);

    rig.elect(2).await;
    assert_eq!(
        rig.recover(operation).await.unwrap(),
        crate::control::RecoveryOutcome::Reopened
    );
    assert_eq!(rig.pointer().recovery_generation(), recovery(2));
    assert_eq!(rig.pointer().state(), PointerState::Normal);
}

#[tokio::test(start_paused = true)]
async fn recovery_h12_matching_begin_barrier_replays_without_a_second_cas() {
    let mut rig = Rig::ready("rec-h12").await;
    let shard = shard();
    let operation = recovery_pair_operation(1);
    let initial = rig.pointer();
    let recovering =
        changed(initial.begin_recovery(initial.revision(), shard, recovery(1), operation));
    rig.seed_pointer(&recovering);
    let fencing = crate::catalog::codec::RecoveryControl::operational(
        shard,
        crate::catalog::codec::PHASE_FENCING,
        *operation.as_bytes(),
    )
    .unwrap();
    rig.seed_model_replacement(&rig.recovery_key(), &fencing.encode().unwrap());
    rig.objects.reset();
    assert_eq!(
        rig.recover(operation).await.unwrap(),
        crate::control::RecoveryOutcome::Reopened
    );
    assert_eq!(
        rig.objects.counts().1,
        1,
        "only the exact Finish CAS is submitted"
    );
    let pointer = rig.pointer();
    assert_eq!(pointer.recovery_generation(), recovery(2));
    assert_eq!(pointer.recovery_operation(), Some(operation));
    assert_eq!(pointer.state(), PointerState::Normal);
    assert_eq!(pointer.owner(), None);
    assert_eq!(pointer.revision().get(), recovering.revision().get() + 1);
    assert_eq!(rig.allocation().unwrap().recovery_generation, 2);
    assert!(rig.allocation().unwrap().is_empty());
}

// ---------------------------------------------------------------------------
// F1 — the shared transaction route rejects every semantic transition defect
// while retaining exactly the four authorized phase transactions.
// ---------------------------------------------------------------------------

/// The single compared value of one recovery-domain key.
fn recovery_compare_value(spec: &RecoveryTxn, key: &[u8]) -> Vec<u8> {
    spec.compares
        .iter()
        .find_map(|compare| match compare {
            ControlCompare::ValueEq(compare_key, value) if compare_key == key => {
                Some(value.clone())
            }
            _ => None,
        })
        .expect("recovery transaction compares the exact record value")
}

/// Replace the single compared value of one recovery-domain key.
fn set_recovery_compare(spec: &mut RecoveryTxn, key: &[u8], value: Vec<u8>) {
    let mut replaced = false;
    for compare in &mut spec.compares {
        if let ControlCompare::ValueEq(compare_key, current) = compare
            && compare_key == key
        {
            assert!(!replaced, "one compared value per key");
            *current = value.clone();
            replaced = true;
        }
    }
    assert!(replaced, "the recovery transaction compares the key");
}

/// Replace the single proposed write value of one recovery-domain key.
fn set_recovery_write(spec: &mut RecoveryTxn, key: &[u8], value: Vec<u8>) {
    let mut replaced = false;
    for write in &mut spec.writes {
        if let ControlWrite::Put {
            key: write_key,
            value: current,
            ..
        } = write
            && write_key == key
        {
            assert!(!replaced, "one write per key");
            *current = value.clone();
            replaced = true;
        }
    }
    assert!(replaced, "the recovery transaction writes the key");
}

fn decode_gate(bytes: &[u8]) -> crate::catalog::codec::RecoveryControl {
    crate::catalog::codec::RecoveryControl::decode(bytes).expect("canonical recovery gate")
}

/// Assert one structurally well-formed but semantically wrong transaction is
/// refused by both the shared validator and the submission route before the
/// fake backend records any recovery transaction.
async fn assert_recovery_txn_rejected(rig: &Rig, spec: RecoveryTxn) {
    assert_eq!(
        spec.validate(),
        Err(ControlError::CorruptMetadata),
        "the shared recovery validator rejects the semantic defect"
    );
    let before = rig.connector.recovery_txn_calls();
    let backend = rig.connector.connect(0, deadline()).await.unwrap();
    let mut store = Store::new(backend, cid(), NATIVE);
    assert_eq!(
        store.submit_recovery(deadline(), spec, 0).await,
        Err(ControlError::CorruptMetadata),
        "the submission route rejects before the backend"
    );
    assert_eq!(
        rig.connector.recovery_txn_calls(),
        before,
        "no recovery transaction reaches the backend"
    );
}

#[tokio::test(start_paused = true)]
async fn recovery_h13_shared_route_rejects_wrong_phase_pair_generation_and_reset() {
    let mut rig = Rig::ready("rec-h13").await;
    let shard = shard();
    let operation = recovery_pair_operation(1);
    let pair = *operation.as_bytes();
    let other_pair = *recovery_pair_operation(2).as_bytes();
    let initial_allocation = rig.allocation().expect("generation-one allocation");
    assert!(!initial_allocation.is_empty());
    assert_eq!(
        rig.recover(operation).await.unwrap(),
        crate::control::RecoveryOutcome::Reopened
    );
    let captured: Vec<RecoveryTxn> = rig
        .connector
        .calls()
        .into_iter()
        .filter_map(|call| match call {
            Call::RecoveryTxn(spec) => Some(spec),
            _ => None,
        })
        .collect();
    assert_eq!(captured.len(), 4, "one transaction per authorized phase");
    assert_eq!(
        captured.iter().map(|spec| spec.kind).collect::<Vec<_>>(),
        vec![
            crate::control::backend::RecoveryKind::Close,
            crate::control::backend::RecoveryKind::Reconcile,
            crate::control::backend::RecoveryKind::Finishing,
            crate::control::backend::RecoveryKind::Reopen,
        ]
    );
    for spec in &captured {
        spec.validate()
            .expect("the real phase transactions stay valid");
    }

    let gate_key = rig.recovery_key();
    let allocation_key = rig.allocation_key();
    let operational = |phase: u8, pair: [u8; 16]| {
        crate::catalog::codec::RecoveryControl::operational(shard, phase, pair)
            .unwrap()
            .encode()
            .unwrap()
    };
    let mut populated_target = initial_allocation.clone();
    populated_target.recovery_generation = 2;
    populated_target
        .grant
        .as_mut()
        .expect("populated allocation")
        .grant_id[..8]
        .copy_from_slice(&2u64.to_be_bytes());
    populated_target
        .encode()
        .expect("canonical populated reset");

    for spec in &captured {
        use crate::catalog::codec::{
            PHASE_FENCING, PHASE_FINISHING, PHASE_NORMAL, PHASE_RECONCILING,
        };
        use crate::control::backend::RecoveryKind;
        let (source_phase, written_phase, empty_generation) = match spec.kind {
            RecoveryKind::Close => (PHASE_NORMAL, PHASE_FENCING, 1),
            RecoveryKind::Reconcile => (PHASE_FENCING, PHASE_RECONCILING, 1),
            RecoveryKind::Finishing => (PHASE_RECONCILING, PHASE_FINISHING, 2),
            RecoveryKind::Reopen => (PHASE_FINISHING, PHASE_NORMAL, 2),
        };

        // One wrong-phase source gate, with the legal key/count shape intact.
        let wrong_source_phase = if source_phase == PHASE_FENCING {
            PHASE_RECONCILING
        } else {
            PHASE_FENCING
        };
        let mut bad = spec.clone();
        set_recovery_compare(&mut bad, &gate_key, operational(wrong_source_phase, pair));
        assert_recovery_txn_rejected(&rig, bad).await;

        // One wrong-phase proposed gate.
        let wrong_written_phase = if written_phase == PHASE_RECONCILING {
            PHASE_FINISHING
        } else {
            PHASE_RECONCILING
        };
        let mut bad = spec.clone();
        set_recovery_write(&mut bad, &gate_key, operational(wrong_written_phase, pair));
        assert_recovery_txn_rejected(&rig, bad).await;

        // One different operation pair in the proposed gate.
        let mut bad = spec.clone();
        set_recovery_write(&mut bad, &gate_key, operational(written_phase, other_pair));
        assert_recovery_txn_rejected(&rig, bad).await;

        // One source allocation generation disagreement with a legal empty
        // record shape.
        let mut bad = spec.clone();
        let wrong = crate::catalog::codec::GrantAllocation::empty(shard, empty_generation + 1);
        set_recovery_compare(&mut bad, &allocation_key, wrong.encode().unwrap());
        assert_recovery_txn_rejected(&rig, bad).await;

        // A populated target reset is only ever legal for neither phase: every
        // authorized transaction either keeps the source allocation or writes
        // the exact empty target record.
        if spec.kind == RecoveryKind::Reconcile {
            let mut bad = spec.clone();
            set_recovery_write(
                &mut bad,
                &allocation_key,
                populated_target.encode().unwrap(),
            );
            assert_recovery_txn_rejected(&rig, bad).await;
        }
    }

    // The real captured gates decode to the expected source/written phases.
    let close = decode_gate(&recovery_compare_value(&captured[0], &gate_key));
    assert_eq!(close.phase, crate::catalog::codec::PHASE_NORMAL);
    assert_eq!(close.operation(), None);
    let reconcile = decode_gate(&recovery_compare_value(&captured[1], &gate_key));
    assert_eq!(reconcile.phase, crate::catalog::codec::PHASE_FENCING);
    assert_eq!(reconcile.operation(), Some(pair));
    let finishing = decode_gate(&recovery_compare_value(&captured[2], &gate_key));
    assert_eq!(finishing.phase, crate::catalog::codec::PHASE_RECONCILING);
    let reopen = decode_gate(&recovery_compare_value(&captured[3], &gate_key));
    assert_eq!(reopen.phase, crate::catalog::codec::PHASE_FINISHING);
}

// ---------------------------------------------------------------------------
// F2 — the exact latest completed operation stays readable after ordinary
// target-generation activity.
// ---------------------------------------------------------------------------

#[tokio::test(start_paused = true)]
async fn recovery_h14_completed_operation_replays_read_only_after_target_activity() {
    let mut rig = Rig::ready("rec-h14").await;
    let shard = shard();
    let operation = recovery_pair_operation(1);
    assert_eq!(
        rig.recover(operation).await.unwrap(),
        crate::control::RecoveryOutcome::Reopened
    );

    // Immediate replay is read-only: no etcd revision change, no pointer write,
    // no recovery transaction.
    let replay = async |rig: &mut Rig| {
        let image = rig.etcd_image();
        let pointer = rig.pointer_bytes();
        let txns = rig.connector.recovery_txn_calls();
        rig.objects.reset();
        assert_eq!(
            rig.recover(operation).await.unwrap(),
            crate::control::RecoveryOutcome::AlreadyComplete
        );
        assert_eq!(rig.pointer_bytes(), pointer);
        assert_eq!(rig.etcd_image(), image);
        assert_eq!(rig.connector.recovery_txn_calls(), txns);
    };
    replay(&mut rig).await;

    // After the ordinary target-generation grant (empty allocation replaced by
    // a populated latest grant, no installed owner).
    let fresh = rig
        .coord
        .allocate_writer_grant(shard, rig.objects.as_ref())
        .await
        .unwrap();
    assert_eq!(fresh.recovery_generation(), recovery(2));
    assert_eq!(fresh.epoch(), epoch(1));
    replay(&mut rig).await;

    // After owner installation the pointer owner agrees with the high-water
    // mark and latest grant.
    let installed = rig
        .coord
        .install_owner(shard, fresh.grant_id(), rig.objects.as_ref())
        .await
        .unwrap();
    assert_eq!(installed.owner(), rig.new_owner(2, 1, 1, 1));
    replay(&mut rig).await;

    // After publication the committed descriptor is retained and replay still
    // returns AlreadyComplete read-only.
    let prepared = rig.prepare(RemoteBaseGeneration::Empty, "h14", 1).await;
    let attempt = rig.attempt_with(
        fresh.grant_id(),
        rig.pointer().revision().get(),
        RemoteBaseGeneration::Empty,
        &prepared,
        0xe1,
    );
    assert_eq!(
        rig.publish(&default_caller(), attempt).await.unwrap(),
        ReconcileOutcome::CommittedCurrent
    );
    let committed = rig.pointer().committed();
    assert!(committed.is_some());
    replay(&mut rig).await;
    assert_eq!(rig.pointer().committed(), committed);
    assert_eq!(rig.pointer().owner(), Some(rig.new_owner(2, 1, 1, 1)));

    // An empty target allocation with an installed owner is inconsistent.
    let mut rig = Rig::ready("rec-h14b").await;
    assert_eq!(
        rig.recover(operation).await.unwrap(),
        crate::control::RecoveryOutcome::Reopened
    );
    let pointer = rig.pointer();
    let inconsistent = changed(pointer.install_owner(
        pointer.revision(),
        shard,
        recovery(2),
        rig.new_owner(2, 2, 1, 1),
    ));
    rig.seed_pointer(&inconsistent);
    assert_eq!(
        rig.recover(operation).await.unwrap_err(),
        ControlError::InvalidAuthority,
        "an owner without an allocation is never a completed replay"
    );

    // A populated latest grant whose node disagrees with the owner at the exact
    // high-water epoch is inconsistent even though both records decode.
    let mut rig = Rig::ready("rec-h14c").await;
    assert_eq!(
        rig.recover(operation).await.unwrap(),
        crate::control::RecoveryOutcome::Reopened
    );
    let fresh = rig
        .coord
        .allocate_writer_grant(shard, rig.objects.as_ref())
        .await
        .unwrap();
    let installed = rig
        .coord
        .install_owner(shard, fresh.grant_id(), rig.objects.as_ref())
        .await
        .unwrap();
    assert_eq!(installed.owner(), rig.new_owner(2, 1, 1, 1));
    replay(&mut rig).await;

    // The same populated grant with a different owner node at the exact
    // high-water epoch is refused by a fresh completed observation.
    let mut rig = Rig::ready("rec-h14d").await;
    assert_eq!(
        rig.recover(operation).await.unwrap(),
        crate::control::RecoveryOutcome::Reopened
    );
    let fresh = rig
        .coord
        .allocate_writer_grant(shard, rig.objects.as_ref())
        .await
        .unwrap();
    let pointer = rig.pointer();
    let mismatched = changed(pointer.install_owner(
        pointer.revision(),
        shard,
        recovery(2),
        rig.new_owner(2, 2, 1, 1),
    ));
    rig.seed_pointer(&mismatched);
    assert_eq!(
        rig.recover(operation).await.unwrap_err(),
        ControlError::InvalidAuthority,
        "owner/node disagreement with the latest grant is refused"
    );
    let _ = (fresh, installed);

    // A target allocation generation disagreement is a definitive refusal.
    let mut rig = Rig::ready("rec-h14e").await;
    assert_eq!(
        rig.recover(operation).await.unwrap(),
        crate::control::RecoveryOutcome::Reopened
    );
    let pointer_before = rig.pointer();
    rig.seed_model_replacement(
        &rig.allocation_key(),
        &crate::catalog::codec::GrantAllocation::empty(shard, 3)
            .encode()
            .unwrap(),
    );
    rig.objects.reset();
    let txns = rig.connector.recovery_txn_calls();
    assert_eq!(
        rig.recover(operation).await.unwrap_err(),
        ControlError::InvalidAuthority,
        "the allocation generation must equal the completed target"
    );
    assert_eq!(rig.pointer(), pointer_before);
    assert_eq!(rig.connector.recovery_txn_calls(), txns);

    // A malformed populated grant record is corruption, never a completed
    // replay.
    rig.seed_model_replacement(&rig.allocation_key(), b"not-a-kind-7-record");
    rig.objects.reset();
    let result = rig.recover(operation).await;
    assert!(
        matches!(
            result,
            Err(ControlError::CorruptMetadata | ControlError::InvalidAuthority)
        ),
        "a malformed allocation is a typed refusal, got {result:?}"
    );
    assert_eq!(rig.pointer(), pointer_before);
    assert_eq!(rig.connector.recovery_txn_calls(), txns);
}

#[tokio::test(start_paused = true)]
async fn recovery_h15_next_pair_closes_a_populated_source_allocation() {
    let mut rig = Rig::ready("rec-h15").await;
    let shard = shard();
    let first = recovery_pair_operation(1);
    assert_eq!(
        rig.recover(first).await.unwrap(),
        crate::control::RecoveryOutcome::Reopened
    );
    let fresh = rig
        .coord
        .allocate_writer_grant(shard, rig.objects.as_ref())
        .await
        .unwrap();
    rig.coord
        .install_owner(shard, fresh.grant_id(), rig.objects.as_ref())
        .await
        .unwrap();
    let populated = rig.allocation().expect("populated source allocation");
    assert!(!populated.is_empty());
    assert_eq!(populated.recovery_generation, 2);

    let second = recovery_pair_operation(2);
    assert_eq!(
        rig.recover(second).await.unwrap(),
        crate::control::RecoveryOutcome::Reopened
    );
    assert_eq!(rig.pointer().recovery_generation(), recovery(3));
    assert_eq!(rig.pointer().recovery_operation(), Some(second));
    let allocation = rig.allocation().expect("target allocation");
    assert_eq!(allocation.recovery_generation, 3);
    assert!(allocation.is_empty());
}

// ---------------------------------------------------------------------------
// F3 — deterministic recovery failure boundaries.
// ---------------------------------------------------------------------------

fn reseal_pointer(mut bytes: Vec<u8>) -> Vec<u8> {
    use sha2::Digest;
    let body = bytes.len() - 32;
    let mut hasher = sha2::Sha256::new();
    hasher.update(b"quervant-publication-pointer-v1\0");
    hasher.update(&bytes[..body]);
    bytes.truncate(body);
    bytes.extend_from_slice(&hasher.finalize());
    bytes
}

/// Patch the checked pointer revision and re-seal the canonical record.
fn pointer_with_revision(source: &PublicationPointer, revision_value: u64) -> PublicationPointer {
    let mut bytes = source.encode().unwrap();
    // QPUB fixed prefix: magic(4) version(2) reserved(2) cluster(16) index(8)
    // shard(4), then revision(8) at offset 36.
    bytes[36..44].copy_from_slice(&revision_value.to_be_bytes());
    PublicationPointer::decode(&reseal_pointer(bytes), shard()).expect("patched pointer decodes")
}

/// Seed one recovering pointer at `target` with an empty target allocation and
/// the selected phase gate.
fn seed_recovery_phase(rig: &Rig, operation: RecoveryOperationId, phase: u8, state: PointerState) {
    let shard = shard();
    let initial = rig.pointer();
    let mut pointer =
        changed(initial.begin_recovery(initial.revision(), shard, recovery(1), operation));
    if state == PointerState::Normal {
        pointer = changed(pointer.finish_recovery(pointer.revision(), shard, operation));
    }
    rig.seed_pointer(&pointer);
    rig.seed_model_replacement(
        &rig.allocation_key(),
        &crate::catalog::codec::GrantAllocation::empty(shard, operation.target().get())
            .encode()
            .unwrap(),
    );
    rig.seed_model_replacement(
        &rig.recovery_key(),
        &crate::catalog::codec::RecoveryControl::operational(shard, phase, *operation.as_bytes())
            .unwrap()
            .encode()
            .unwrap(),
    );
}

#[tokio::test(start_paused = true)]
async fn recovery_h16_reconcile_transaction_acknowledgments_are_bounded_and_resumable() {
    let operation = recovery_pair_operation(1);

    // Applied, then the acknowledgment is lost: one fresh read confirms the
    // exact RECONCILING target and the same invocation resumes.
    let mut rig = Rig::ready("rec-h16a").await;
    rig.connector.script().push(
        ScriptInvocation::RecoveryTxnKind(RecoveryKind::Reconcile),
        ScriptAction::TxnApplyThenError,
    );
    assert_eq!(
        rig.recover(operation).await.unwrap(),
        crate::control::RecoveryOutcome::Reopened
    );
    assert_eq!(
        rig.gate().unwrap().phase,
        crate::catalog::codec::PHASE_NORMAL
    );
    assert_eq!(rig.allocation().unwrap().recovery_generation, 2);

    // Withheld before submission: a verified compare-false is never a reset.
    // The gate stays FENCING at the source generation and no Finish/Reopen
    // transaction is submitted.
    let mut rig = Rig::ready("rec-h16b").await;
    rig.connector.script().push(
        ScriptInvocation::RecoveryTxnKind(RecoveryKind::Reconcile),
        ScriptAction::KvFailure(crate::catalog::kv::KvFailure::Unavailable),
    );
    assert_eq!(
        rig.recover(operation).await.unwrap_err(),
        ControlError::AmbiguousWrite
    );
    let gate = rig.gate().unwrap();
    assert_eq!(gate.phase, crate::catalog::codec::PHASE_FENCING);
    assert_eq!(gate.effective_generation, 1);
    assert_eq!(gate.operation(), Some(*operation.as_bytes()));
    assert_eq!(rig.allocation().unwrap().recovery_generation, 1);
    assert_eq!(rig.pointer().state(), PointerState::Recovering);
    assert_eq!(rig.pointer().recovery_generation(), recovery(2));
    assert_eq!(
        rig.connector.recovery_txn_calls(),
        2,
        "only Close and Reconcile were submitted"
    );
    rig.elect(2).await;
    assert_eq!(
        rig.recover(operation).await.unwrap(),
        crate::control::RecoveryOutcome::Reopened
    );

    // A malformed reply is ambiguous, never a false reset.
    let mut rig = Rig::ready("rec-h16c").await;
    rig.connector.script().push(
        ScriptInvocation::RecoveryTxnKind(RecoveryKind::Reconcile),
        ScriptAction::TxnReply(crate::catalog::kv::TxnReply {
            native_cluster_id: 0,
            revision: 1,
            succeeded: true,
        }),
    );
    assert_eq!(
        rig.recover(operation).await.unwrap_err(),
        ControlError::AmbiguousWrite
    );
    assert_eq!(
        rig.gate().unwrap().phase,
        crate::catalog::codec::PHASE_FENCING
    );
    assert_eq!(rig.allocation().unwrap().recovery_generation, 1);
    rig.elect(2).await;
    assert_eq!(
        rig.recover(operation).await.unwrap(),
        crate::control::RecoveryOutcome::Reopened
    );

    // A late reply after application is still reconciled from fresh state; a
    // late reply that outlives the budget stays unknown and never resets.
    let mut rig = Rig::ready("rec-h16d").await;
    rig.connector.script().push(
        ScriptInvocation::RecoveryTxnKind(RecoveryKind::Reconcile),
        ScriptAction::TxnApplyThenPending,
    );
    assert_eq!(
        rig.recover(operation).await.unwrap_err(),
        ControlError::AmbiguousWrite
    );
    assert_eq!(
        rig.gate().unwrap().phase,
        crate::catalog::codec::PHASE_RECONCILING
    );
    assert_eq!(rig.allocation().unwrap().recovery_generation, 2);
    assert!(rig.allocation().unwrap().is_empty());
    rig.elect(2).await;
    assert_eq!(
        rig.recover(operation).await.unwrap(),
        crate::control::RecoveryOutcome::Reopened
    );
}

#[tokio::test(start_paused = true)]
async fn recovery_h17_finish_cas_acknowledgments() {
    let shard = shard();
    let operation = recovery_pair_operation(1);

    // Applied with a lost acknowledgment: the exact NORMAL pointer is
    // confirmed and admission reopens without a second CAS.
    let mut rig = Rig::ready("rec-h17a").await;
    seed_recovery_phase(
        &rig,
        operation,
        crate::catalog::codec::PHASE_FINISHING,
        PointerState::Recovering,
    );
    rig.objects.reset();
    rig.objects.set_cas_mode(CasMode::UnknownAfterApply);
    assert_eq!(
        rig.recover(operation).await.unwrap(),
        crate::control::RecoveryOutcome::Reopened
    );
    assert_eq!(rig.objects.counts().1, 1, "exactly the Finish CAS");
    assert_eq!(rig.pointer().state(), PointerState::Normal);
    assert_eq!(rig.pointer().recovery_generation(), recovery(2));

    // Withheld before application: ambiguous, the gate stays FINISHING and no
    // reopen is reported.
    let mut rig = Rig::ready("rec-h17b").await;
    seed_recovery_phase(
        &rig,
        operation,
        crate::catalog::codec::PHASE_FINISHING,
        PointerState::Recovering,
    );
    rig.objects.reset();
    rig.objects.set_cas_mode(CasMode::UnknownNoApply);
    assert_eq!(
        rig.recover(operation).await.unwrap_err(),
        ControlError::AmbiguousWrite
    );
    assert_eq!(
        rig.gate().unwrap().phase,
        crate::catalog::codec::PHASE_FINISHING
    );
    assert_eq!(rig.pointer().state(), PointerState::Recovering);
    assert_eq!(rig.allocation().unwrap().recovery_generation, 2);
    rig.objects.set_cas_mode(CasMode::Normal);
    rig.elect(2).await;
    assert_eq!(
        rig.recover(operation).await.unwrap(),
        crate::control::RecoveryOutcome::Reopened
    );
    let _ = shard;
}

#[tokio::test(start_paused = true)]
async fn recovery_h18_revision_and_generation_exhaustion_never_wrap_or_submit() {
    let shard = shard();
    let operation = recovery_pair_operation(1);

    // Begin pointer revision exhaustion: Close applies, then Begin fails with
    // the typed limit before a provider CAS. The gate stays closed.
    let mut rig = Rig::ready("rec-h18a").await;
    let exhausted = pointer_with_revision(&rig.pointer(), u64::MAX);
    rig.seed_pointer(&exhausted);
    rig.objects.reset();
    assert_eq!(
        rig.recover(operation).await.unwrap_err(),
        ControlError::LimitExceeded
    );
    assert_eq!(rig.objects.counts().1, 0, "no Begin CAS is submitted");
    assert_eq!(
        rig.gate().unwrap().phase,
        crate::catalog::codec::PHASE_FENCING
    );
    assert_eq!(rig.pointer().state(), PointerState::Normal);
    assert_eq!(rig.pointer().recovery_generation(), recovery(1));

    // Finish pointer revision exhaustion: the Finishing etcd transaction
    // applies, then Finish fails with the typed limit before its CAS and
    // without reopening admission.
    let mut rig = Rig::ready("rec-h18b").await;
    let initial = rig.pointer();
    let recovering =
        changed(initial.begin_recovery(initial.revision(), shard, recovery(1), operation));
    rig.seed_pointer(&pointer_with_revision(&recovering, u64::MAX));
    rig.seed_model_replacement(
        &rig.allocation_key(),
        &crate::catalog::codec::GrantAllocation::empty(shard, 2)
            .encode()
            .unwrap(),
    );
    rig.seed_model_replacement(
        &rig.recovery_key(),
        &crate::catalog::codec::RecoveryControl::operational(
            shard,
            crate::catalog::codec::PHASE_RECONCILING,
            *operation.as_bytes(),
        )
        .unwrap()
        .encode()
        .unwrap(),
    );
    rig.objects.reset();
    assert_eq!(
        rig.recover(operation).await.unwrap_err(),
        ControlError::LimitExceeded
    );
    assert_eq!(rig.objects.counts().1, 0, "no Finish CAS is submitted");
    assert_eq!(
        rig.gate().unwrap().phase,
        crate::catalog::codec::PHASE_FINISHING
    );
    assert_eq!(rig.pointer().state(), PointerState::Recovering);
    assert_eq!(rig.pointer().recovery_generation(), recovery(2));

    // The exact-at-limit generation pair is constructible; it cannot be
    // applied to a generation-one domain and must conflict before any
    // transaction rather than wrapping.
    let mut rig = Rig::ready("rec-h18c").await;
    let final_operation = recovery_pair_operation(u64::MAX - 1);
    assert_eq!(final_operation.target().get(), u64::MAX);
    let image = rig.etcd_image();
    let pointer = rig.pointer_bytes();
    rig.objects.reset();
    let txns = rig.connector.recovery_txn_calls();
    assert_eq!(
        rig.recover(final_operation).await.unwrap_err(),
        ControlError::OperationConflict
    );
    assert_eq!(rig.etcd_image(), image);
    assert_eq!(rig.pointer_bytes(), pointer);
    assert_eq!(rig.connector.recovery_txn_calls(), txns);

    // Exhausted successors are rejected before any Coordinator invocation.
    let txns = rig.connector.recovery_txn_calls();
    assert!(RecoveryOperationId::from_source(recovery(u64::MAX)).is_err());
    let mut wrapping = [0u8; 16];
    wrapping[..8].copy_from_slice(&u64::MAX.to_be_bytes());
    wrapping[8..].copy_from_slice(&1u64.to_be_bytes());
    assert!(RecoveryOperationId::from_bytes(wrapping).is_err());
    assert_eq!(rig.connector.recovery_txn_calls(), txns);
}

#[tokio::test(start_paused = true)]
async fn recovery_h19_publication_cas_before_begin_preserves_the_winning_descriptor() {
    let mut rig = Rig::ready("rec-h19").await;
    let shard = shard();
    let operation = recovery_pair_operation(1);
    let prepared = rig.prepare(RemoteBaseGeneration::Empty, "h19", 1).await;
    let base = rig.pointer();
    let owner = base.owner().expect("installed owner");
    let attempt = rig.attempt_with(
        grant(1),
        base.revision().get(),
        RemoteBaseGeneration::Empty,
        &prepared,
        0xf1,
    );
    let intent = rig.intent(&attempt, owner);
    let intent_bytes = intent.encode().unwrap();
    rig.seed_object(&rig.intent_key_for(&intent), &intent_bytes);
    let committed = intent.committed().unwrap();
    let winning = changed(base.publish_generation(
        base.revision(),
        shard,
        recovery(1),
        owner,
        None,
        committed,
    ));
    let key = pointer_key(shard).unwrap();
    let limits = TransferLimits::new(512);
    let version = rig
        .objects
        .read_versioned(&key, &limits)
        .await
        .unwrap()
        .version;

    let (arrived, release) = rig.objects.arm_pre_cas();
    let authorization = Rig::authority();
    let verifier = rig.verifier.clone();
    let objects = Arc::clone(&rig.objects);
    let model = Arc::clone(&rig.model);
    let recovery_key = rig.recovery_key();
    let mut parked = Box::pin(rig.coord.recover_generation(
        &authorization,
        shard,
        operation,
        &verifier,
        Arc::clone(&objects),
    ));
    tokio::select! {
        result = &mut parked => panic!("completed before the Begin CAS boundary: {result:?}"),
        arrived = arrived => arrived.expect("pre-Begin-CAS arrival"),
    }
    // Close has already closed ordinary admission, and the real publication
    // CAS now serializes before Begin.
    let closed = model
        .lock()
        .unwrap()
        .current(&recovery_key)
        .map(|record| crate::catalog::codec::RecoveryControl::decode(&record.value).unwrap())
        .expect("durable FENCING gate");
    assert_eq!(closed.phase, crate::catalog::codec::PHASE_FENCING);
    let winning_bytes = winning.encode().unwrap();
    objects
        .compare_and_swap(
            &key,
            &version,
            &ContentDescriptor::of(&winning_bytes),
            &winning_bytes,
            &limits,
        )
        .await
        .expect("publication CAS applies before Begin");
    release.send(()).expect("release Begin CAS");
    assert_eq!(parked.await.unwrap_err(), ControlError::Conflict);

    // A fresh invocation observes the winning commit, installs the exact
    // barrier and preserves the committed descriptor through reconciliation.
    assert_eq!(
        rig.recover(operation).await.unwrap(),
        crate::control::RecoveryOutcome::Reopened
    );
    let pointer = rig.pointer();
    assert_eq!(pointer.committed(), Some(committed));
    assert_eq!(pointer.recovery_generation(), recovery(2));
    assert_eq!(pointer.recovery_operation(), Some(operation));
    assert_eq!(pointer.owner(), None);
    assert_eq!(
        rig.objects.counts().1,
        4,
        "the winning publication CAS, the fenced stale Begin CAS, the resumed Begin CAS and the Finish CAS"
    );
}

#[derive(Clone, Copy, Debug)]
enum PostBarrierFault {
    MissingManifest,
    CorruptManifest,
    MissingIntent,
    CorruptIntent,
    MissingHistory,
    CorruptHistory,
}

async fn post_barrier_fault_case(name: &str, fault: PostBarrierFault) {
    let mut rig = Rig::ready(name).await;
    let shard = shard();
    let operation = recovery_pair_operation(1);
    let first = rig.prepare(RemoteBaseGeneration::Empty, "a", 1).await;
    let first_attempt = rig.attempt(2, RemoteBaseGeneration::Empty, &first);
    assert_eq!(
        rig.publish(&default_caller(), first_attempt).await.unwrap(),
        ReconcileOutcome::CommittedCurrent
    );
    let second = rig
        .prepare(
            RemoteBaseGeneration::Committed(first.candidate().clone()),
            "b",
            2,
        )
        .await;
    let second_attempt = rig.attempt_with(
        grant(1),
        rig.pointer().revision().get(),
        RemoteBaseGeneration::Committed(first.candidate().clone()),
        &second,
        0xb2,
    );
    assert_eq!(
        rig.publish(&default_caller(), second_attempt)
            .await
            .unwrap(),
        ReconcileOutcome::CommittedCurrent
    );
    let committed = rig.pointer().committed().expect("committed generation");
    assert_eq!(committed.generation().get(), 2);
    let (key, corrupt, expected) = match fault {
        PostBarrierFault::MissingManifest => (
            crate::publication::manifest_key(shard, committed.generation(), committed.manifest())
                .unwrap(),
            false,
            ControlError::InvalidAuthority,
        ),
        PostBarrierFault::CorruptManifest => (
            crate::publication::manifest_key(shard, committed.generation(), committed.manifest())
                .unwrap(),
            true,
            ControlError::InvalidAuthority,
        ),
        PostBarrierFault::MissingIntent => (
            intent_key(shard, committed.generation(), committed.publication_id()).unwrap(),
            false,
            ControlError::MissingAuthority,
        ),
        PostBarrierFault::CorruptIntent => (
            intent_key(shard, committed.generation(), committed.publication_id()).unwrap(),
            true,
            ControlError::InvalidAuthority,
        ),
        PostBarrierFault::MissingHistory => (
            history_key(shard, generation(1)).unwrap(),
            false,
            ControlError::MissingAuthority,
        ),
        PostBarrierFault::CorruptHistory => (
            history_key(shard, generation(1)).unwrap(),
            true,
            ControlError::InvalidAuthority,
        ),
    };
    let original = rig
        .object(&key)
        .expect("dependency exists before the barrier");

    // Phase one: apply exactly one Begin barrier against intact dependencies and
    // lose only its immediate confirmation. A failure before the barrier can no
    // longer masquerade as post-barrier acceptance because the raw pointer and
    // etcd state are observed independently afterwards.
    rig.objects.reset();
    rig.objects.fail_read_after_next_cas();
    assert_eq!(
        rig.recover(operation).await.unwrap_err(),
        ControlError::AmbiguousWrite,
        "{fault:?} first applies Begin and then loses its confirmation"
    );
    assert_eq!(
        rig.objects.counts().1,
        1,
        "{fault:?} forwards exactly one Begin CAS"
    );
    let recovering = rig.pointer();
    assert_eq!(recovering.state(), PointerState::Recovering);
    assert_eq!(recovering.recovery_generation(), recovery(2));
    assert_eq!(recovering.recovery_operation(), Some(operation));
    assert_eq!(recovering.owner(), None);
    assert_eq!(recovering.committed(), Some(committed));
    let recovering_bytes = rig.pointer_bytes();
    let closed = rig.gate().expect("durable FENCING gate");
    assert_eq!(closed.phase, crate::catalog::codec::PHASE_FENCING);
    assert_eq!(closed.operation(), Some(*operation.as_bytes()));
    let source_allocation = rig.allocation().expect("source allocation");
    assert_eq!(source_allocation.recovery_generation, 1);
    assert!(!source_allocation.is_empty());

    // A successor observes the closed gate. The raw etcd image and provider
    // counters are baselines for proving the fault path writes nothing.
    rig.elect(2).await;
    let image = rig.etcd_image();
    let txns = rig.connector.recovery_txn_calls();
    rig.objects.reset();

    if corrupt {
        rig.seed_object(&key, b"corrupted-dependency");
    } else {
        rig.remove_object(&key).await;
    }
    assert_eq!(
        rig.recover(operation).await.unwrap_err(),
        expected,
        "{fault:?} must fail at the post-barrier dependency read"
    );
    assert!(
        rig.objects
            .get_keys()
            .iter()
            .any(|read| read == key.as_str()),
        "{fault:?} must read the exact targeted dependency {}",
        key.as_str()
    );
    assert_eq!(
        rig.etcd_image(),
        image,
        "{fault:?} must not write the durable gate or allocation"
    );
    assert_eq!(
        rig.connector.recovery_txn_calls(),
        txns,
        "{fault:?} submits no Reconcile, Finishing or Reopen transaction"
    );
    assert_eq!(
        rig.objects.mutations(),
        (0, 0, 0),
        "{fault:?} mutates no provider object"
    );
    assert_eq!(
        rig.pointer_bytes(),
        recovering_bytes,
        "{fault:?} leaves the RECOVERING pointer byte-identical"
    );
    let gate = rig.gate().expect("FENCING gate");
    assert_eq!(gate.phase, crate::catalog::codec::PHASE_FENCING);
    assert_eq!(rig.allocation(), Some(source_allocation));

    // Restoring the exact dependency lets the same operation resume.
    rig.seed_object(&key, &original);
    assert_eq!(
        rig.recover(operation).await.unwrap(),
        crate::control::RecoveryOutcome::Reopened,
        "{fault:?} resumes after restoration"
    );
    assert_eq!(rig.pointer().committed(), Some(committed));
    assert_eq!(rig.pointer().recovery_generation(), recovery(2));
    assert_eq!(rig.allocation().unwrap().recovery_generation, 2);
    assert!(rig.allocation().unwrap().is_empty());
}

#[tokio::test(start_paused = true)]
async fn recovery_h20_post_barrier_dependency_faults_never_reset_and_resume() {
    for (name, fault) in [
        ("rec-h20a", PostBarrierFault::MissingManifest),
        ("rec-h20b", PostBarrierFault::CorruptManifest),
        ("rec-h20c", PostBarrierFault::MissingIntent),
        ("rec-h20d", PostBarrierFault::CorruptIntent),
        ("rec-h20e", PostBarrierFault::MissingHistory),
        ("rec-h20f", PostBarrierFault::CorruptHistory),
    ] {
        post_barrier_fault_case(name, fault).await;
    }
}

#[derive(Clone, Copy, Debug)]
enum ReconcilingPointerFault {
    Missing,
    Corrupt,
    Normal,
    WrongGeneration,
}

async fn reconciling_pointer_fault_case(name: &str, fault: ReconcilingPointerFault) {
    let shard = shard();
    let operation = recovery_pair_operation(1);
    let pointer_key = pointer_key(shard).expect("canonical pointer key");
    let mut rig = Rig::ready(name).await;
    seed_recovery_phase(
        &rig,
        operation,
        crate::catalog::codec::PHASE_RECONCILING,
        PointerState::Recovering,
    );
    let authority_bytes = rig.pointer_bytes();
    let target_allocation = rig.allocation().expect("empty target allocation");
    let image = rig.etcd_image();
    let txns = rig.connector.recovery_txn_calls();
    rig.objects.reset();

    let expected = match fault {
        ReconcilingPointerFault::Missing => ControlError::MissingAuthority,
        ReconcilingPointerFault::Corrupt
        | ReconcilingPointerFault::Normal
        | ReconcilingPointerFault::WrongGeneration => ControlError::InvalidAuthority,
    };
    let observed_pointer = match fault {
        ReconcilingPointerFault::Missing => {
            rig.remove_object(&pointer_key).await;
            None
        }
        ReconcilingPointerFault::Corrupt => {
            let bytes = b"corrupted-authority".to_vec();
            rig.seed_object(&pointer_key, &bytes);
            Some(bytes)
        }
        ReconcilingPointerFault::Normal => {
            let pointer = rig.pointer();
            rig.seed_pointer(&changed(pointer.finish_recovery(
                pointer.revision(),
                shard,
                operation,
            )));
            Some(rig.pointer_bytes())
        }
        ReconcilingPointerFault::WrongGeneration => {
            let pointer = rig.pointer();
            let finished = changed(pointer.finish_recovery(pointer.revision(), shard, operation));
            let other = recovery_pair_operation(2);
            let wrong =
                changed(finished.begin_recovery(finished.revision(), shard, recovery(2), other));
            rig.seed_pointer(&wrong);
            Some(rig.pointer_bytes())
        }
    };

    assert_eq!(
        rig.recover(operation).await.unwrap_err(),
        expected,
        "{fault:?} must refuse before the Finishing transaction"
    );
    assert_eq!(
        rig.object(&pointer_key),
        observed_pointer,
        "{fault:?} leaves the observed pointer byte-identical"
    );
    assert_eq!(
        rig.etcd_image(),
        image,
        "{fault:?} must not write the RECONCILING gate or target allocation"
    );
    assert_eq!(
        rig.connector.recovery_txn_calls(),
        txns,
        "{fault:?} submits no Finishing transaction"
    );
    assert_eq!(
        rig.objects.mutations(),
        (0, 0, 0),
        "{fault:?} mutates no provider object"
    );
    let gate = rig.gate().expect("durable RECONCILING gate");
    assert_eq!(gate.phase, crate::catalog::codec::PHASE_RECONCILING);
    assert_eq!(gate.operation(), Some(*operation.as_bytes()));
    assert_eq!(rig.allocation(), Some(target_allocation));

    // Restoring the exact authoritative RECOVERING QPUB lets a successor
    // resume the same operation from the untouched RECONCILING gate.
    rig.seed_object(&pointer_key, &authority_bytes);
    rig.elect(2).await;
    assert_eq!(
        rig.recover(operation).await.unwrap(),
        crate::control::RecoveryOutcome::Reopened,
        "{fault:?} resumes after restoring the exact pointer"
    );
    assert_eq!(
        rig.gate().unwrap().phase,
        crate::catalog::codec::PHASE_NORMAL
    );
    assert_eq!(rig.pointer().recovery_generation(), recovery(2));
    assert!(rig.allocation().unwrap().is_empty());
}

#[tokio::test(start_paused = true)]
async fn recovery_h22_reconciling_requires_exact_recovering_authority_before_finishing() {
    // Positive control: the matching RECOVERING QPUB advances.
    let operation = recovery_pair_operation(1);
    let mut rig = Rig::ready("rec-h22-control").await;
    seed_recovery_phase(
        &rig,
        operation,
        crate::catalog::codec::PHASE_RECONCILING,
        PointerState::Recovering,
    );
    assert_eq!(
        rig.recover(operation).await.unwrap(),
        crate::control::RecoveryOutcome::Reopened
    );
    assert_eq!(
        rig.gate().unwrap().phase,
        crate::catalog::codec::PHASE_NORMAL
    );

    for (name, fault) in [
        ("rec-h22a", ReconcilingPointerFault::Missing),
        ("rec-h22b", ReconcilingPointerFault::Corrupt),
        ("rec-h22c", ReconcilingPointerFault::Normal),
        ("rec-h22d", ReconcilingPointerFault::WrongGeneration),
    ] {
        reconciling_pointer_fault_case(name, fault).await;
    }
}

#[tokio::test(start_paused = true)]
async fn recovery_h21_successor_resume_and_competing_operations() {
    let shard = shard();
    let operation = recovery_pair_operation(1);

    // A successor resumes from a still-closed RECONCILING gate.
    let mut rig = Rig::ready("rec-h21a").await;
    seed_recovery_phase(
        &rig,
        operation,
        crate::catalog::codec::PHASE_RECONCILING,
        PointerState::Recovering,
    );
    rig.elect(2).await;
    assert_eq!(
        rig.recover(operation).await.unwrap(),
        crate::control::RecoveryOutcome::Reopened
    );
    assert_eq!(
        rig.gate().unwrap().phase,
        crate::catalog::codec::PHASE_NORMAL
    );
    assert_eq!(rig.pointer().recovery_generation(), recovery(2));

    // A different bound operation is a definitive conflict and writes nothing.
    let mut rig = Rig::ready("rec-h21b").await;
    rig.seed_model_replacement(
        &rig.recovery_key(),
        &crate::catalog::codec::RecoveryControl::operational(
            shard,
            crate::catalog::codec::PHASE_FENCING,
            *operation.as_bytes(),
        )
        .unwrap()
        .encode()
        .unwrap(),
    );
    let other = recovery_pair_operation(2);
    let image = rig.etcd_image();
    rig.objects.reset();
    let txns = rig.connector.recovery_txn_calls();
    assert_eq!(
        rig.recover(other).await.unwrap_err(),
        ControlError::OperationConflict
    );
    assert_eq!(rig.etcd_image(), image);
    assert_eq!(rig.connector.recovery_txn_calls(), txns);

    // The matching operation still resumes from the seeded closed gate.
    assert_eq!(
        rig.recover(operation).await.unwrap(),
        crate::control::RecoveryOutcome::Reopened
    );
    let _ = shard;
}

#[path = "authority_rpc_native.rs"]
mod authority_rpc_native;
#[path = "authority_rpc_real.rs"]
mod authority_rpc_real;
#[path = "publication_service_native.rs"]
mod publication_service_native;

fn poll_pending<F: std::future::Future>(mut future: std::pin::Pin<&mut F>, label: &str) {
    let waker = std::task::Waker::noop();
    let mut context = std::task::Context::from_waker(waker);
    assert!(
        matches!(
            std::future::Future::poll(future.as_mut(), &mut context),
            std::task::Poll::Pending
        ),
        "{label}: expected Pending while parked at its stage gate"
    );
}

#[tokio::test(start_paused = true)]
async fn publication_g2_stage_gates_create_and_pre_post_cas_never_fall_through() {
    let rig = Rig::ready("stage-gates").await;
    let key = pointer_key(shard()).unwrap();
    let limits = TransferLimits::new(512);
    let base = rig.raw.object(&key).expect("base pointer");
    rig.objects.reset();
    let version = rig
        .objects
        .read_versioned(&key, &limits)
        .await
        .expect("base version")
        .version;

    // Pre-create sender loss and expiry: exact arrival, zero creates, no effect.
    let proposed = {
        let mut bytes = base.clone();
        bytes.push(0x01);
        bytes
    };
    let descriptor = ContentDescriptor::of(&proposed);
    for (case, sender_loss) in [("sender-loss", true), ("expiry", false)] {
        let (arrived, release) = rig.objects.arm_pre_create();
        let mut future =
            Box::pin(
                rig.objects
                    .create_if_absent(&key, &descriptor, &proposed, &limits),
            );
        tokio::select! {
            result = &mut future => panic!(
                "stage=pre-create case={case} fell through before arrival: {result:?}"
            ),
            arrived = arrived => arrived.expect("pre-create arrival"),
        }
        assert_eq!(
            rig.objects.counts(),
            (0, 0, 0),
            "stage=pre-create case={case} parked counts"
        );
        assert_eq!(
            rig.raw.object(&key).unwrap(),
            base,
            "stage=pre-create case={case} parked raw bytes"
        );
        poll_pending(
            future.as_mut(),
            &format!(
                "stage=pre-create case={case} counts={:?} raw_unchanged={}",
                rig.objects.counts(),
                rig.raw.object(&key).as_deref() == Some(base.as_slice())
            ),
        );
        let expected_outcome = if sender_loss { "Cancelled" } else { "Timeout" };
        if sender_loss {
            drop(release);
        } else {
            assert!(
                !release.is_closed(),
                "stage=pre-create case={case} sender must remain live until completion"
            );
            tokio::time::advance(Duration::from_secs(10)).await;
        }
        let error = match future.await {
            Ok(()) => panic!(
                "stage=pre-create case={case} returned ordinary success; counts={:?}; raw_unchanged={}",
                rig.objects.counts(),
                rig.raw.object(&key).as_deref() == Some(base.as_slice())
            ),
            Err(error) => error,
        };
        let exact = matches!(
            (&error, sender_loss),
            (
                ConditionalWriteError::OutcomeUnknown(ObjectStoreError::Cancelled),
                true
            ) | (
                ConditionalWriteError::OutcomeUnknown(ObjectStoreError::Timeout),
                false
            )
        );
        assert!(
            exact,
            "stage=pre-create case={case} expected OutcomeUnknown({expected_outcome}), got {error:?}; counts={:?}; raw_unchanged={}",
            rig.objects.counts(),
            rig.raw.object(&key).as_deref() == Some(base.as_slice())
        );
        assert_eq!(
            rig.objects.counts(),
            (0, 0, 0),
            "stage=pre-create case={case} final counts"
        );
        assert_eq!(
            rig.raw.object(&key).unwrap(),
            base,
            "stage=pre-create case={case} final raw bytes"
        );
    }

    // Pre-CAS sender loss and expiry.
    let proposed = {
        let mut bytes = base.clone();
        bytes.push(0x02);
        bytes
    };
    let descriptor = ContentDescriptor::of(&proposed);
    for (case, sender_loss) in [("sender-loss", true), ("expiry", false)] {
        let (arrived, release) = rig.objects.arm_pre_cas();
        let mut future =
            Box::pin(
                rig.objects
                    .compare_and_swap(&key, &version, &descriptor, &proposed, &limits),
            );
        tokio::select! {
            result = &mut future => panic!(
                "stage=pre-cas case={case} fell through before arrival: {result:?}"
            ),
            arrived = arrived => arrived.expect("pre-CAS arrival"),
        }
        assert_eq!(
            rig.objects.counts(),
            (0, 0, 0),
            "stage=pre-cas case={case} parked counts"
        );
        assert_eq!(
            rig.raw.object(&key).unwrap(),
            base,
            "stage=pre-cas case={case} parked raw bytes"
        );
        poll_pending(
            future.as_mut(),
            &format!(
                "stage=pre-cas case={case} counts={:?} raw_unchanged={}",
                rig.objects.counts(),
                rig.raw.object(&key).as_deref() == Some(base.as_slice())
            ),
        );
        let expected_outcome = if sender_loss { "Cancelled" } else { "Timeout" };
        if sender_loss {
            drop(release);
        } else {
            assert!(
                !release.is_closed(),
                "stage=pre-cas case={case} sender must remain live until completion"
            );
            tokio::time::advance(Duration::from_secs(10)).await;
        }
        let error = match future.await {
            Ok(()) => panic!(
                "stage=pre-cas case={case} returned ordinary success; counts={:?}; raw_unchanged={}",
                rig.objects.counts(),
                rig.raw.object(&key).as_deref() == Some(base.as_slice())
            ),
            Err(error) => error,
        };
        let exact = matches!(
            (&error, sender_loss),
            (
                ConditionalWriteError::OutcomeUnknown(ObjectStoreError::Cancelled),
                true
            ) | (
                ConditionalWriteError::OutcomeUnknown(ObjectStoreError::Timeout),
                false
            )
        );
        assert!(
            exact,
            "stage=pre-cas case={case} expected OutcomeUnknown({expected_outcome}), got {error:?}; counts={:?}; raw_unchanged={}",
            rig.objects.counts(),
            rig.raw.object(&key).as_deref() == Some(base.as_slice())
        );
        assert_eq!(
            rig.objects.counts(),
            (0, 0, 0),
            "stage=pre-cas case={case} final counts"
        );
        assert_eq!(
            rig.raw.object(&key).unwrap(),
            base,
            "stage=pre-cas case={case} final raw bytes"
        );
    }

    // Post-CAS sender loss and expiry: one applied effect, uncertain failure.
    let applied = {
        let mut bytes = base.clone();
        bytes.push(0x03);
        bytes
    };
    let applied_descriptor = ContentDescriptor::of(&applied);
    let (arrived, release) = rig.objects.arm_post_cas();
    let mut future = Box::pin(rig.objects.compare_and_swap(
        &key,
        &version,
        &applied_descriptor,
        &applied,
        &limits,
    ));
    tokio::select! {
        result = &mut future => panic!(
            "stage=post-cas case=sender-loss fell through before arrival: {result:?}"
        ),
        arrived = arrived => arrived.expect("post-CAS arrival"),
    }
    assert_eq!(
        rig.objects.counts(),
        (0, 1, 0),
        "stage=post-cas case=sender-loss parked counts"
    );
    assert_eq!(
        rig.raw.object(&key).unwrap(),
        applied,
        "stage=post-cas case=sender-loss parked raw bytes"
    );
    poll_pending(
        future.as_mut(),
        &format!(
            "stage=post-cas case=sender-loss counts={:?} raw_applied={}",
            rig.objects.counts(),
            rig.raw.object(&key).as_deref() == Some(applied.as_slice())
        ),
    );
    drop(release);
    let error = match future.await {
        Ok(()) => panic!(
            "stage=post-cas case=sender-loss returned ordinary success; counts={:?}; raw_applied={}",
            rig.objects.counts(),
            rig.raw.object(&key).as_deref() == Some(applied.as_slice())
        ),
        Err(error) => error,
    };
    assert!(
        matches!(
            &error,
            ConditionalWriteError::OutcomeUnknown(ObjectStoreError::Cancelled)
        ),
        "stage=post-cas case=sender-loss expected OutcomeUnknown(Cancelled), got {error:?}; counts={:?}; raw_applied={}",
        rig.objects.counts(),
        rig.raw.object(&key).as_deref() == Some(applied.as_slice())
    );
    assert_eq!(
        rig.objects.counts(),
        (0, 1, 0),
        "stage=post-cas case=sender-loss no duplicate post-gate CAS"
    );
    assert_eq!(
        rig.raw.object(&key).unwrap(),
        applied,
        "stage=post-cas case=sender-loss final raw bytes"
    );

    let version = rig
        .objects
        .read_versioned(&key, &limits)
        .await
        .expect("applied version")
        .version;
    let expired = {
        let mut bytes = base.clone();
        bytes.push(0x04);
        bytes
    };
    let expired_descriptor = ContentDescriptor::of(&expired);
    let (arrived, release) = rig.objects.arm_post_cas();
    let mut future = Box::pin(rig.objects.compare_and_swap(
        &key,
        &version,
        &expired_descriptor,
        &expired,
        &limits,
    ));
    tokio::select! {
        result = &mut future => panic!(
            "stage=post-cas case=expiry fell through before arrival: {result:?}"
        ),
        arrived = arrived => arrived.expect("post-CAS arrival"),
    }
    assert_eq!(
        rig.objects.counts(),
        (0, 2, 0),
        "stage=post-cas case=expiry parked counts"
    );
    assert_eq!(
        rig.raw.object(&key).unwrap(),
        expired,
        "stage=post-cas case=expiry parked raw bytes"
    );
    poll_pending(
        future.as_mut(),
        &format!(
            "stage=post-cas case=expiry counts={:?} raw_applied={}",
            rig.objects.counts(),
            rig.raw.object(&key).as_deref() == Some(expired.as_slice())
        ),
    );
    assert!(
        !release.is_closed(),
        "stage=post-cas case=expiry sender must remain live until completion"
    );
    tokio::time::advance(Duration::from_secs(10)).await;
    let error = match future.await {
        Ok(()) => panic!(
            "stage=post-cas case=expiry returned ordinary success; counts={:?}; raw_applied={}",
            rig.objects.counts(),
            rig.raw.object(&key).as_deref() == Some(expired.as_slice())
        ),
        Err(error) => error,
    };
    assert!(
        matches!(
            &error,
            ConditionalWriteError::OutcomeUnknown(ObjectStoreError::Timeout)
        ),
        "stage=post-cas case=expiry expected OutcomeUnknown(Timeout), got {error:?}; counts={:?}; raw_applied={}",
        rig.objects.counts(),
        rig.raw.object(&key).as_deref() == Some(expired.as_slice())
    );
    assert_eq!(
        rig.objects.counts(),
        (0, 2, 0),
        "stage=post-cas case=expiry no duplicate post-gate CAS"
    );
    assert_eq!(
        rig.raw.object(&key).unwrap(),
        expired,
        "stage=post-cas case=expiry final raw bytes"
    );
    drop(release);
}

#[tokio::test(start_paused = true)]
async fn publication_g2_stage_gate_pre_create_release_completes_single_create() {
    let rig = Rig::ready("stage-gate-release-create").await;
    let key = ObjectKey::parse("stage-gate/pre-create-release").expect("valid disposable key");
    let limits = TransferLimits::new(512);
    assert!(
        rig.raw.object(&key).is_none(),
        "disposable key must start absent"
    );
    rig.objects.reset();
    let body: &[u8] = b"pre-create-release-body";
    let descriptor = ContentDescriptor::of(body);
    let (arrived, release) = rig.objects.arm_pre_create();
    let mut future = Box::pin(
        rig.objects
            .create_if_absent(&key, &descriptor, body, &limits),
    );
    tokio::select! {
        result = &mut future => panic!(
            "stage=pre-create-release case=normal completed before arrival: {result:?}"
        ),
        arrived = arrived => arrived.expect("pre-create-release arrival"),
    }
    assert_eq!(
        rig.objects.counts(),
        (0, 0, 0),
        "stage=pre-create-release case=normal parked counts"
    );
    assert!(
        rig.raw.object(&key).is_none(),
        "stage=pre-create-release case=normal parked key must remain absent"
    );
    poll_pending(
        future.as_mut(),
        &format!(
            "stage=pre-create-release case=normal counts={:?} absent={}",
            rig.objects.counts(),
            rig.raw.object(&key).is_none()
        ),
    );
    release
        .send(())
        .expect("stage=pre-create-release case=normal release send");
    match future.await {
        Ok(()) => {}
        Err(error) => panic!(
            "stage=pre-create-release case=normal expected Ok(()), got {error:?}; counts={:?}; absent={}",
            rig.objects.counts(),
            rig.raw.object(&key).is_none()
        ),
    }
    assert_eq!(
        rig.objects.counts(),
        (1, 0, 0),
        "stage=pre-create-release case=normal exactly one forwarded create"
    );
    assert_eq!(
        rig.raw.object(&key).as_deref(),
        Some(body),
        "stage=pre-create-release case=normal exact resulting bytes"
    );
}

#[tokio::test(start_paused = true)]
async fn publication_g2_stage_gate_pre_cas_release_completes_single_cas() {
    let rig = Rig::ready("stage-gate-release-pre-cas").await;
    let key = pointer_key(shard()).unwrap();
    let limits = TransferLimits::new(512);
    let base = rig.raw.object(&key).expect("base pointer");
    let version = rig
        .objects
        .read_versioned(&key, &limits)
        .await
        .expect("base version")
        .version;
    rig.objects.reset();
    let mut proposed = base.clone();
    proposed.push(0x11);
    let descriptor = ContentDescriptor::of(&proposed);
    let (arrived, release) = rig.objects.arm_pre_cas();
    let mut future =
        Box::pin(
            rig.objects
                .compare_and_swap(&key, &version, &descriptor, &proposed, &limits),
        );
    tokio::select! {
        result = &mut future => panic!(
            "stage=pre-cas-release case=normal completed before arrival: {result:?}"
        ),
        arrived = arrived => arrived.expect("pre-cas-release arrival"),
    }
    assert_eq!(
        rig.objects.counts(),
        (0, 0, 0),
        "stage=pre-cas-release case=normal parked counts"
    );
    assert_eq!(
        rig.raw.object(&key).unwrap(),
        base,
        "stage=pre-cas-release case=normal parked raw bytes"
    );
    poll_pending(
        future.as_mut(),
        &format!(
            "stage=pre-cas-release case=normal counts={:?} raw_unchanged={}",
            rig.objects.counts(),
            rig.raw.object(&key).as_deref() == Some(base.as_slice())
        ),
    );
    release
        .send(())
        .expect("stage=pre-cas-release case=normal release send");
    match future.await {
        Ok(()) => {}
        Err(error) => panic!(
            "stage=pre-cas-release case=normal expected Ok(()), got {error:?}; counts={:?}; raw_unchanged={}",
            rig.objects.counts(),
            rig.raw.object(&key).as_deref() == Some(base.as_slice())
        ),
    }
    assert_eq!(
        rig.objects.counts(),
        (0, 1, 0),
        "stage=pre-cas-release case=normal exactly one forwarded CAS"
    );
    assert_eq!(
        rig.raw.object(&key).unwrap(),
        proposed,
        "stage=pre-cas-release case=normal exact resulting bytes"
    );
}

#[tokio::test(start_paused = true)]
async fn publication_g2_stage_gate_post_cas_release_completes_single_cas() {
    let rig = Rig::ready("stage-gate-release-post-cas").await;
    let key = pointer_key(shard()).unwrap();
    let limits = TransferLimits::new(512);
    let base = rig.raw.object(&key).expect("base pointer");
    let version = rig
        .objects
        .read_versioned(&key, &limits)
        .await
        .expect("base version")
        .version;
    rig.objects.reset();
    let mut applied = base.clone();
    applied.push(0x12);
    let descriptor = ContentDescriptor::of(&applied);
    let (arrived, release) = rig.objects.arm_post_cas();
    let mut future =
        Box::pin(
            rig.objects
                .compare_and_swap(&key, &version, &descriptor, &applied, &limits),
        );
    tokio::select! {
        result = &mut future => panic!(
            "stage=post-cas-release case=normal completed before arrival: {result:?}"
        ),
        arrived = arrived => arrived.expect("post-cas-release arrival"),
    }
    assert_eq!(
        rig.objects.counts(),
        (0, 1, 0),
        "stage=post-cas-release case=normal parked counts show one forwarded CAS"
    );
    assert_eq!(
        rig.raw.object(&key).unwrap(),
        applied,
        "stage=post-cas-release case=normal parked raw bytes already applied"
    );
    poll_pending(
        future.as_mut(),
        &format!(
            "stage=post-cas-release case=normal counts={:?} raw_applied={}",
            rig.objects.counts(),
            rig.raw.object(&key).as_deref() == Some(applied.as_slice())
        ),
    );
    release
        .send(())
        .expect("stage=post-cas-release case=normal release send");
    match future.await {
        Ok(()) => {}
        Err(error) => panic!(
            "stage=post-cas-release case=normal expected Ok(()), got {error:?}; counts={:?}; raw_applied={}",
            rig.objects.counts(),
            rig.raw.object(&key).as_deref() == Some(applied.as_slice())
        ),
    }
    assert_eq!(
        rig.objects.counts(),
        (0, 1, 0),
        "stage=post-cas-release case=normal no duplicate post-gate CAS"
    );
    assert_eq!(
        rig.raw.object(&key).unwrap(),
        applied,
        "stage=post-cas-release case=normal exact resulting bytes"
    );
}
