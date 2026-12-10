//! Behavior-oriented D04-G1 metadata tests (T1–T9) and API preservation tests.
//!
//! These tests exercise the canonical QINT/QHIS codecs, the bounded single
//! create/confirm helpers, the coherent authority observation, generation
//! preservation and the read-only reconciliation engine against deterministic
//! fake stores with explicit fault injection. They assert stored bytes,
//! provider call counts and no-`CURRENT`-write behavior independently of the
//! production branching code. They never contact a real provider; the real
//! RustFS evidence lives in `tests/publication_metadata_rustfs.rs`.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use quervant_core::remote::{RemoteBaseGeneration, RemoteGeneration};
use quervant_objectstore::{
    ByteRange, ConditionalObjectStore, ConditionalWriteError, ContentDescriptor, ContentDigest,
    FakeObjectStore, FaultKind, ObjectKey, ObjectMetadata, ObjectStore, ObjectStoreCapabilities,
    ObjectStoreError, ObjectVersion, PutOutcome, PutPrecondition, TransferLimits, VersionedObject,
};
use sha2::{Digest, Sha256};
use tokio::time::Instant;

use crate::catalog::{ClusterId, IndexId, LogicalShardId, RoutingTopology};
use crate::control::{Incarnation, NodeId};

use super::keys::{history_key, intent_key, pointer_key};
use super::metadata::{
    AuthorityObservation, MetadataError, PublicationHistory, PublicationIntent, PublishAttempt,
    ReconcileOutcome, create_or_confirm_history, create_or_confirm_intent,
    preserve_current_history, read_authority_observation, reconcile_attempt,
};
use super::transition::Transition;
use super::types::{
    CommittedGeneration, CommittedGenerationId, GrantId, InstalledOwner, OwnerEpoch,
    PointerRevision, PointerState, PublicationId, PublicationPointer, RecoveryGeneration,
    RecoveryOperationId,
};

const INTENT_DOMAIN: &[u8] = b"quervant-publication-intent-v1\0";
const HISTORY_DOMAIN: &[u8] = b"quervant-publication-history-v1\0";
const INTENT_EMPTY_BYTES: usize = 206;
const INTENT_COMMITTED_BYTES: usize = 255;
const HISTORY_BYTES: usize = 174;
const RECORD_LIMIT: u64 = 512;

// ---------------------------------------------------------------------------
// Structural helpers.
// ---------------------------------------------------------------------------

fn cluster(byte: u8) -> ClusterId {
    ClusterId::from_bytes([byte; 16]).expect("nonzero cluster")
}

fn shard_with(cluster_byte: u8, index: u64, ordinal: u32) -> LogicalShardId {
    RoutingTopology::new(1024)
        .expect("valid topology")
        .shard(
            cluster(cluster_byte),
            IndexId::new(index).expect("nonzero index"),
            ordinal,
        )
        .expect("valid ordinal")
}

fn shard() -> LogicalShardId {
    shard_with(0x21, 1, 0)
}

fn other_shard() -> LogicalShardId {
    shard_with(0x22, 2, 3)
}

fn revision(value: u64) -> PointerRevision {
    PointerRevision::new(value).expect("nonzero revision")
}

fn recovery(value: u64) -> RecoveryGeneration {
    RecoveryGeneration::new(value).expect("nonzero recovery")
}

fn epoch(value: u64) -> OwnerEpoch {
    OwnerEpoch::new(value).expect("nonzero epoch")
}

fn generation(value: u64) -> CommittedGenerationId {
    CommittedGenerationId::new(value).expect("nonzero generation")
}

fn publication(byte: u8) -> PublicationId {
    PublicationId::from_bytes([byte; 16]).expect("nonzero publication id")
}

fn grant(recovery_generation: u64, owner_epoch: u64) -> GrantId {
    GrantId::from_parts(recovery(recovery_generation), epoch(owner_epoch))
}

fn owner_at(
    node: u64,
    incarnation: u64,
    owner_epoch: u64,
    recovery_generation: u64,
) -> InstalledOwner {
    InstalledOwner::new(
        NodeId::new(node).expect("nonzero node"),
        Incarnation::new(incarnation).expect("nonzero incarnation"),
        epoch(owner_epoch),
        grant(recovery_generation, owner_epoch),
        recovery(recovery_generation),
    )
    .expect("consistent owner")
}

fn owner() -> InstalledOwner {
    owner_at(1, 1, 1, 1)
}

fn remote_generation(value: u64, manifest: &[u8]) -> RemoteGeneration {
    RemoteGeneration::new(value, ContentDescriptor::of(manifest)).expect("valid remote generation")
}

fn descriptor(bytes: &[u8]) -> ContentDescriptor {
    ContentDescriptor::of(bytes)
}

fn changed(result: Transition) -> PublicationPointer {
    match result {
        Transition::Changed(pointer) => pointer,
        Transition::Unchanged => panic!("expected a changed transition"),
    }
}

fn deadline() -> Instant {
    Instant::now() + Duration::from_secs(10)
}

fn expired() -> Instant {
    Instant::now() - Duration::from_millis(1)
}

fn intent_key_for(intent: &PublicationIntent) -> ObjectKey {
    intent_key(
        intent.shard(),
        generation(intent.generation()),
        intent.publication_id(),
    )
    .expect("intent key")
}

fn history_key_for(shard: LogicalShardId, committed: CommittedGeneration) -> ObjectKey {
    history_key(shard, committed.generation()).expect("history key")
}

fn pointer_key_for(shard: LogicalShardId) -> ObjectKey {
    pointer_key(shard).expect("pointer key")
}

/// Independently assemble the canonical QINT v1 bytes from the documented
/// field table. This is the test oracle for the production encoder.
fn oracle_intent_bytes(intent: &PublicationIntent) -> Vec<u8> {
    let attempt = intent.attempt();
    let mut body = b"QINT".to_vec();
    body.extend_from_slice(&1u16.to_be_bytes());
    body.extend_from_slice(&0u16.to_be_bytes());
    body.extend_from_slice(attempt.shard().cluster().as_bytes());
    body.extend_from_slice(&attempt.shard().index().get().to_be_bytes());
    body.extend_from_slice(&attempt.shard().shard().to_be_bytes());
    body.extend_from_slice(&attempt.recovery_generation().get().to_be_bytes());
    body.extend_from_slice(attempt.grant_id().as_bytes());
    body.extend_from_slice(&attempt.expected_revision().get().to_be_bytes());
    match attempt.base() {
        RemoteBaseGeneration::Empty => body.push(0),
        RemoteBaseGeneration::Committed(committed) => {
            body.push(1);
            body.extend_from_slice(&committed.generation().to_be_bytes());
            push_oracle_descriptor(&mut body, committed.manifest());
        }
    }
    let owner = intent.owner();
    body.extend_from_slice(&owner.node_id().get().to_be_bytes());
    body.extend_from_slice(&owner.incarnation().get().to_be_bytes());
    body.extend_from_slice(&owner.epoch().get().to_be_bytes());
    body.extend_from_slice(owner.grant_id().as_bytes());
    body.extend_from_slice(&attempt.candidate().generation().to_be_bytes());
    push_oracle_descriptor(&mut body, attempt.candidate().manifest());
    body.extend_from_slice(attempt.publication_id().as_bytes());
    let mut hasher = Sha256::new();
    hasher.update(INTENT_DOMAIN);
    hasher.update(&body);
    body.extend_from_slice(&hasher.finalize());
    body
}

/// Independently assemble the canonical QHIS v1 bytes from the documented
/// field table.
fn oracle_history_bytes(history: &PublicationHistory) -> Vec<u8> {
    let mut body = b"QHIS".to_vec();
    body.extend_from_slice(&1u16.to_be_bytes());
    body.extend_from_slice(&0u16.to_be_bytes());
    body.extend_from_slice(history.shard().cluster().as_bytes());
    body.extend_from_slice(&history.shard().index().get().to_be_bytes());
    body.extend_from_slice(&history.shard().shard().to_be_bytes());
    body.extend_from_slice(&history.generation().get().to_be_bytes());
    push_oracle_descriptor(&mut body, history.manifest());
    body.extend_from_slice(history.publication_id().as_bytes());
    push_oracle_descriptor(&mut body, history.intent());
    let mut hasher = Sha256::new();
    hasher.update(HISTORY_DOMAIN);
    hasher.update(&body);
    body.extend_from_slice(&hasher.finalize());
    body
}

fn push_oracle_descriptor(out: &mut Vec<u8>, descriptor: ContentDescriptor) {
    out.push(1);
    out.extend_from_slice(&descriptor.length.to_be_bytes());
    out.extend_from_slice(descriptor.digest.as_bytes());
}

fn reseal_intent(bytes: &mut [u8]) {
    let body_len = bytes.len() - 32;
    let mut hasher = Sha256::new();
    hasher.update(INTENT_DOMAIN);
    hasher.update(&bytes[..body_len]);
    let digest = hasher.finalize();
    bytes[body_len..].copy_from_slice(&digest);
}

fn reseal_history(bytes: &mut [u8]) {
    let body_len = bytes.len() - 32;
    let mut hasher = Sha256::new();
    hasher.update(HISTORY_DOMAIN);
    hasher.update(&bytes[..body_len]);
    let digest = hasher.finalize();
    bytes[body_len..].copy_from_slice(&digest);
}

fn set_u64(bytes: &mut [u8], offset: usize, value: u64) {
    bytes[offset..offset + 8].copy_from_slice(&value.to_be_bytes());
}

fn set_byte(bytes: &mut [u8], offset: usize, value: u8) {
    bytes[offset] = value;
}

/// A validated request builder for the test fixtures.
#[derive(Clone)]
struct Request {
    shard: LogicalShardId,
    recovery: u64,
    epoch: u64,
    node: u64,
    incarnation: u64,
    expected: u64,
    base: RemoteBaseGeneration,
    generation: u64,
    manifest: Vec<u8>,
    publication: PublicationId,
}

impl Request {
    fn new(shard: LogicalShardId, generation_value: u64, publication_byte: u8) -> Self {
        Self {
            shard,
            recovery: 1,
            epoch: 1,
            node: 1,
            incarnation: 1,
            expected: generation_value + 1,
            base: RemoteBaseGeneration::Empty,
            generation: generation_value,
            manifest: format!("manifest-{generation_value}").into_bytes(),
            publication: publication(publication_byte),
        }
    }

    fn base(mut self, base: RemoteBaseGeneration) -> Self {
        self.base = base;
        self
    }

    fn manifest(mut self, manifest: &[u8]) -> Self {
        self.manifest = manifest.to_vec();
        self
    }

    fn expected(mut self, expected: u64) -> Self {
        self.expected = expected;
        self
    }

    fn owner(mut self, node: u64, incarnation: u64) -> Self {
        self.node = node;
        self.incarnation = incarnation;
        self
    }

    fn epoch(mut self, owner_epoch: u64) -> Self {
        self.epoch = owner_epoch;
        self
    }

    fn recovery(mut self, recovery_generation: u64) -> Self {
        self.recovery = recovery_generation;
        self
    }

    fn owner_value(&self) -> InstalledOwner {
        owner_at(self.node, self.incarnation, self.epoch, self.recovery)
    }

    fn intent(&self) -> PublicationIntent {
        let attempt = PublishAttempt::new(
            self.shard,
            recovery(self.recovery),
            grant(self.recovery, self.epoch),
            revision(self.expected),
            self.base.clone(),
            remote_generation(self.generation, &self.manifest),
            self.publication,
        )
        .expect("valid attempt");
        PublicationIntent::new(attempt, self.owner_value()).expect("valid intent")
    }
}

fn pointer_for(shard: LogicalShardId, commits: &[CommittedGeneration]) -> PublicationPointer {
    pointer_for_owner(shard, owner(), commits)
}

/// Install `owner` at revision 2 and publish each supplied commit in order.
fn pointer_for_owner(
    shard: LogicalShardId,
    owner: InstalledOwner,
    commits: &[CommittedGeneration],
) -> PublicationPointer {
    let mut pointer = PublicationPointer::initial(shard);
    pointer = changed(
        pointer
            .install_owner(pointer.revision(), shard, recovery(1), owner)
            .unwrap(),
    );
    for (index, committed) in commits.iter().enumerate() {
        let base = if index == 0 {
            None
        } else {
            Some(commits[index - 1])
        };
        pointer = changed(
            pointer
                .publish_generation(
                    pointer.revision(),
                    shard,
                    recovery(1),
                    owner,
                    base,
                    *committed,
                )
                .unwrap(),
        );
    }
    pointer
}

fn pointer_with_owner_only(shard: LogicalShardId) -> PublicationPointer {
    changed(
        PublicationPointer::initial(shard)
            .install_owner(revision(1), shard, recovery(1), owner())
            .unwrap(),
    )
}

fn pointer_with_higher_owner(
    shard: LogicalShardId,
    commits: &[CommittedGeneration],
) -> PublicationPointer {
    let pointer = pointer_for(shard, commits);
    let higher = owner_at(2, 2, 2, 1);
    changed(
        pointer
            .install_owner(pointer.revision(), shard, recovery(1), higher)
            .unwrap(),
    )
}

fn pointer_after_recovery(
    shard: LogicalShardId,
    commits: &[CommittedGeneration],
) -> PublicationPointer {
    let pointer = pointer_for(shard, commits);
    let operation = RecoveryOperationId::from_source(recovery(1)).unwrap();
    let pointer = changed(
        pointer
            .begin_recovery(pointer.revision(), shard, recovery(1), operation)
            .unwrap(),
    );
    let pointer = changed(
        pointer
            .finish_recovery(pointer.revision(), shard, operation)
            .unwrap(),
    );
    let owner = owner_at(1, 1, 1, 2);
    changed(
        pointer
            .install_owner(pointer.revision(), shard, recovery(2), owner)
            .unwrap(),
    )
}

/// A revision-3 owner-installed, published `CURRENT` whose installed owner is a
/// higher epoch than the generation-1 intent's owner. Built only through the
/// existing pure install/publish transitions, so it is a structurally
/// reachable image whose commit is nevertheless not the last transition of the
/// bound intent.
fn pointer_with_committed_higher_owner(
    shard: LogicalShardId,
    committed: CommittedGeneration,
) -> PublicationPointer {
    let higher = owner_at(2, 2, 2, 1);
    let pointer = changed(
        PublicationPointer::initial(shard)
            .install_owner(revision(1), shard, recovery(1), higher)
            .unwrap(),
    );
    changed(
        pointer
            .publish_generation(
                pointer.revision(),
                shard,
                recovery(1),
                higher,
                None,
                committed,
            )
            .unwrap(),
    )
}

/// Publish `committed` under `published_owner` at revision 3 and then install
/// `later_owner` at revision 4, preserving the committed descriptor. The
/// resulting later same-recovery revision is structurally reachable; whether it
/// is historically consistent depends only on the owner relationship to the
/// bound intent.
fn pointer_with_published_and_later_owner(
    shard: LogicalShardId,
    committed: CommittedGeneration,
    published_owner: InstalledOwner,
    later_owner: InstalledOwner,
) -> PublicationPointer {
    let pointer = changed(
        PublicationPointer::initial(shard)
            .install_owner(revision(1), shard, recovery(1), published_owner)
            .unwrap(),
    );
    let pointer = changed(
        pointer
            .publish_generation(
                pointer.revision(),
                shard,
                recovery(1),
                published_owner,
                None,
                committed,
            )
            .unwrap(),
    );
    changed(
        pointer
            .install_owner(pointer.revision(), shard, recovery(1), later_owner)
            .unwrap(),
    )
}

/// Build a legal chain of `generations` publication intents, each publishing the
/// exact successor of the previous generation under one normal owner.
fn legal_chain(
    shard: LogicalShardId,
    generations: u64,
    first_publication_byte: u8,
) -> Vec<PublicationIntent> {
    let mut intents: Vec<PublicationIntent> = Vec::new();
    for generation_value in 1..=generations {
        let base = match intents.last() {
            None => RemoteBaseGeneration::Empty,
            Some(previous) => {
                let committed = previous.committed().expect("previous commit");
                RemoteBaseGeneration::Committed(
                    RemoteGeneration::new(committed.generation().get(), committed.manifest())
                        .expect("successor base"),
                )
            }
        };
        intents.push(
            Request::new(
                shard,
                generation_value,
                first_publication_byte.wrapping_add((generation_value - 1) as u8),
            )
            .base(base)
            .expected(generation_value + 1)
            .intent(),
        );
    }
    intents
}

fn chain_commits(intents: &[PublicationIntent]) -> Vec<CommittedGeneration> {
    intents
        .iter()
        .map(|intent| intent.committed().expect("valid commit"))
        .collect()
}

/// Build the legal successor intent for `generation_value` whose exact base is
/// the supplied committed predecessor.
fn next_generation_intent(
    shard: LogicalShardId,
    generation_value: u64,
    base: CommittedGeneration,
    publication_byte: u8,
) -> PublicationIntent {
    Request::new(shard, generation_value, publication_byte)
        .base(RemoteBaseGeneration::Committed(
            RemoteGeneration::new(base.generation().get(), base.manifest())
                .expect("successor base"),
        ))
        .expected(generation_value + 1)
        .intent()
}

fn seed_intents(store: &FakeObjectStore, intents: &[PublicationIntent]) {
    for intent in intents {
        seed_object(store, &intent_key_for(intent), &intent.encode().unwrap());
    }
}

fn seed_histories(store: &FakeObjectStore, shard: LogicalShardId, intents: &[PublicationIntent]) {
    for intent in intents {
        let committed = intent.committed().expect("valid commit");
        seed_object(
            store,
            &history_key_for(shard, committed),
            &history_for(shard, committed).encode().unwrap(),
        );
    }
}

/// A structurally valid revision-3 `Normal` recovery-generation-2 image with
/// no installed owner and the bound recovery operation. The pure transitions
/// cannot reach this shape for a preserved commit, so it is an intentionally
/// contradictory historical image built through the validated constructor.
fn pointer_recovery_two_normal_without_owner(
    shard: LogicalShardId,
    committed: CommittedGeneration,
) -> PublicationPointer {
    PublicationPointer::from_parts(
        shard,
        revision(3),
        recovery(2),
        PointerState::Normal,
        Some(RecoveryOperationId::from_source(recovery(1)).unwrap()),
        None,
        Some(committed),
    )
    .expect("structurally valid recovery-2 Normal image")
}

/// A structurally valid revision-3 `Recovering` recovery-generation-2 image
/// bound to the matching recovery operation with no installed owner.
fn pointer_recovery_two_recovering(
    shard: LogicalShardId,
    committed: CommittedGeneration,
) -> PublicationPointer {
    PublicationPointer::from_parts(
        shard,
        revision(3),
        recovery(2),
        PointerState::Recovering,
        Some(RecoveryOperationId::from_source(recovery(1)).unwrap()),
        None,
        Some(committed),
    )
    .expect("structurally valid recovery-2 Recovering image")
}

fn seed_pointer(store: &FakeObjectStore, shard: LogicalShardId, pointer: &PublicationPointer) {
    store.insert_raw(&pointer_key_for(shard), &pointer.encode().unwrap());
}

fn seed_object(store: &FakeObjectStore, key: &ObjectKey, bytes: &[u8]) {
    store.insert_raw(key, bytes);
}

fn seed(intent: &PublicationIntent) -> (CommittedGeneration, Vec<u8>) {
    let bytes = intent.encode().expect("encode intent");
    (intent.committed().expect("committed descriptor"), bytes)
}

fn history_for(shard: LogicalShardId, committed: CommittedGeneration) -> PublicationHistory {
    PublicationHistory::new(shard, committed).expect("valid history")
}

fn conditional_store() -> FakeObjectStore {
    FakeObjectStore::new(
        ObjectStoreCapabilities::IMMUTABLE_BASELINE
            .with_conditional_versioned_update(true)
            .with_atomic_create_if_absent(true),
    )
}

fn unqualified_store() -> FakeObjectStore {
    FakeObjectStore::immutable()
}

// ---------------------------------------------------------------------------
// Guarded fake store: call counting, pauses, and simulated broken acks.
// ---------------------------------------------------------------------------

struct Pause {
    arrived: tokio::sync::oneshot::Sender<()>,
    release: tokio::sync::oneshot::Receiver<()>,
}

/// Simulated create acknowledgments that never touched the provider.
#[derive(Clone, Copy, PartialEq, Eq)]
enum FakeCreate {
    Normal,
    OkWithoutStore,
    ConflictWithoutStore,
}

/// A targeted read failure injected at the Nth forwarded `get`.
#[derive(Clone, Copy)]
enum FakeGet {
    Interrupt,
    Unsupported,
}

impl FakeGet {
    fn error(self) -> ObjectStoreError {
        match self {
            Self::Interrupt => ObjectStoreError::Backend {
                detail: "injected read interrupt".to_owned(),
            },
            Self::Unsupported => ObjectStoreError::UnsupportedCapability { capability: "get" },
        }
    }
}

struct GuardedStore {
    inner: Arc<FakeObjectStore>,
    gets: AtomicU64,
    versioned_reads: AtomicU64,
    creates: AtomicU64,
    puts: AtomicU64,
    swaps: AtomicU64,
    deletes: AtomicU64,
    fake_create: Mutex<FakeCreate>,
    fail_get_at: Mutex<Option<(u64, FakeGet)>>,
    pre_create: Mutex<Option<Pause>>,
    post_create: Mutex<Option<Pause>>,
}

impl GuardedStore {
    fn new(inner: Arc<FakeObjectStore>) -> Self {
        Self {
            inner,
            gets: AtomicU64::new(0),
            versioned_reads: AtomicU64::new(0),
            creates: AtomicU64::new(0),
            puts: AtomicU64::new(0),
            swaps: AtomicU64::new(0),
            deletes: AtomicU64::new(0),
            fake_create: Mutex::new(FakeCreate::Normal),
            fail_get_at: Mutex::new(None),
            pre_create: Mutex::new(None),
            post_create: Mutex::new(None),
        }
    }

    fn arm_pre_create(
        &self,
    ) -> (
        tokio::sync::oneshot::Receiver<()>,
        tokio::sync::oneshot::Sender<()>,
    ) {
        Self::arm(&self.pre_create, "pre-create")
    }

    fn arm_post_create(
        &self,
    ) -> (
        tokio::sync::oneshot::Receiver<()>,
        tokio::sync::oneshot::Sender<()>,
    ) {
        Self::arm(&self.post_create, "post-create")
    }

    fn arm(
        slot: &Mutex<Option<Pause>>,
        label: &str,
    ) -> (
        tokio::sync::oneshot::Receiver<()>,
        tokio::sync::oneshot::Sender<()>,
    ) {
        let (arrived, arrived_rx) = tokio::sync::oneshot::channel();
        let (release_tx, release) = tokio::sync::oneshot::channel();
        let mut slot = slot.lock().unwrap();
        assert!(slot.is_none(), "only one {label} pause may be armed");
        *slot = Some(Pause { arrived, release });
        (arrived_rx, release_tx)
    }

    fn set_fake_create(&self, fake: FakeCreate) {
        *self.fake_create.lock().unwrap() = fake;
    }

    fn fail_get_at(&self, call: u64, failure: FakeGet) {
        *self.fail_get_at.lock().unwrap() = Some((call, failure));
    }

    fn counts(&self) -> Counts {
        Counts {
            gets: self.gets.load(Ordering::SeqCst),
            versioned_reads: self.versioned_reads.load(Ordering::SeqCst),
            creates: self.creates.load(Ordering::SeqCst),
            puts: self.puts.load(Ordering::SeqCst),
            swaps: self.swaps.load(Ordering::SeqCst),
            deletes: self.deletes.load(Ordering::SeqCst),
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
struct Counts {
    gets: u64,
    versioned_reads: u64,
    creates: u64,
    puts: u64,
    swaps: u64,
    deletes: u64,
}

impl ObjectStore for GuardedStore {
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
        let call = self.gets.fetch_add(1, Ordering::SeqCst) + 1;
        if let Some((target, failure)) = *self.fail_get_at.lock().unwrap()
            && target == call
        {
            return Err(failure.error());
        }
        self.inner.get(key, range, limits).await
    }

    async fn head(&self, key: &ObjectKey) -> Result<ObjectMetadata, ObjectStoreError> {
        self.inner.head(key).await
    }

    async fn delete(&self, key: &ObjectKey) -> Result<(), ObjectStoreError> {
        self.deletes.fetch_add(1, Ordering::SeqCst);
        self.inner.delete(key).await
    }
}

impl ConditionalObjectStore for GuardedStore {
    async fn read_versioned(
        &self,
        key: &ObjectKey,
        limits: &TransferLimits,
    ) -> Result<VersionedObject, ObjectStoreError> {
        self.versioned_reads.fetch_add(1, Ordering::SeqCst);
        self.inner.read_versioned(key, limits).await
    }

    async fn create_if_absent(
        &self,
        key: &ObjectKey,
        content: &ContentDescriptor,
        body: &[u8],
        limits: &TransferLimits,
    ) -> Result<(), ConditionalWriteError> {
        let pause = self.pre_create.lock().unwrap().take();
        if let Some(pause) = pause {
            let _ = pause.arrived.send(());
            let _ = tokio::time::timeout(Duration::from_secs(10), pause.release).await;
        }
        let simulated = *self.fake_create.lock().unwrap();
        match simulated {
            FakeCreate::OkWithoutStore => return Ok(()),
            FakeCreate::ConflictWithoutStore => return Err(ConditionalWriteError::Conflict),
            FakeCreate::Normal => {}
        }
        self.creates.fetch_add(1, Ordering::SeqCst);
        let result = self
            .inner
            .create_if_absent(key, content, body, limits)
            .await;
        let pause = self.post_create.lock().unwrap().take();
        if let Some(pause) = pause {
            let _ = pause.arrived.send(());
            let _ = tokio::time::timeout(Duration::from_secs(10), pause.release).await;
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
        self.swaps.fetch_add(1, Ordering::SeqCst);
        self.inner
            .compare_and_swap(key, expected_version, content, body, limits)
            .await
    }
}

// ---------------------------------------------------------------------------
// T1 — canonical round-trip and golden field assembly.
// ---------------------------------------------------------------------------

#[test]
fn metadata_t1_intent_round_trips_empty_and_committed_base() {
    let shard = shard();
    let empty = Request::new(shard, 1, 0xab).intent();
    let encoded = empty.encode().expect("encode empty-base intent");
    assert_eq!(encoded.len(), INTENT_EMPTY_BYTES);
    assert_eq!(encoded, oracle_intent_bytes(&empty));
    assert_eq!(
        PublicationIntent::decode(&encoded, shard).expect("decode"),
        empty
    );

    let base = remote_generation(7, b"base manifest");
    let committed = Request::new(shard, 8, 0xcd)
        .base(RemoteBaseGeneration::Committed(base))
        .intent();
    let encoded = committed.encode().expect("encode committed-base intent");
    assert_eq!(encoded.len(), INTENT_COMMITTED_BYTES);
    assert_eq!(encoded, oracle_intent_bytes(&committed));
    assert_eq!(
        PublicationIntent::decode(&encoded, shard).expect("decode"),
        committed
    );

    // Canonical keys bind exact generation/publication widths and scope.
    assert_eq!(
        intent_key_for(&empty).as_str(),
        format!(
            "quervant/v1/clusters/{}/indexes/0000000000000001/shards/00000000/authority/intents/g-0000000000000001-abababababababababababababababab.intent",
            "21212121212121212121212121212121"
        )
    );
    let history = history_for(shard, empty.committed().unwrap());
    assert_eq!(
        history_key_for(shard, history.committed()).as_str(),
        format!(
            "quervant/v1/clusters/{}/indexes/0000000000000001/shards/00000000/authority/history/g-0000000000000001.commit",
            "21212121212121212121212121212121"
        )
    );
}

#[test]
fn metadata_t1_history_round_trips_exactly() {
    let shard = shard();
    let intent = Request::new(shard, 1, 0x01).intent();
    let committed = intent.committed().unwrap();
    let history = history_for(shard, committed);
    let encoded = history.encode().expect("encode history");
    assert_eq!(encoded.len(), HISTORY_BYTES);
    assert_eq!(encoded, oracle_history_bytes(&history));
    assert_eq!(
        PublicationHistory::decode(&encoded, shard).expect("decode history"),
        history
    );
    assert_eq!(history.manifest(), committed.manifest());
    assert_eq!(history.publication_id(), committed.publication_id());
    assert_eq!(history.intent(), committed.intent());
}

#[test]
fn metadata_t1_maximum_legal_fields_round_trip() {
    let shard = shard_with(0xff, u64::MAX, 1023);
    let intent = Request {
        shard,
        recovery: u64::MAX,
        epoch: u64::MAX,
        node: u64::MAX,
        incarnation: i64::MAX as u64 - 1,
        expected: u64::MAX,
        base: RemoteBaseGeneration::Committed(remote_generation(u64::MAX - 1, b"base")),
        generation: u64::MAX,
        manifest: b"candidate".to_vec(),
        publication: PublicationId::from_bytes([0xff; 16]).unwrap(),
    }
    .intent();
    let encoded = intent.encode().expect("encode maximum intent");
    assert_eq!(encoded.len(), INTENT_COMMITTED_BYTES);
    assert_eq!(encoded, oracle_intent_bytes(&intent));
    assert_eq!(
        PublicationIntent::decode(&encoded, shard).expect("decode maximum"),
        intent
    );

    let history = history_for(shard, intent.committed().unwrap());
    let encoded = history.encode().expect("encode maximum history");
    assert_eq!(encoded, oracle_history_bytes(&history));
    assert_eq!(
        PublicationHistory::decode(&encoded, shard).expect("decode maximum history"),
        history
    );
}

// ---------------------------------------------------------------------------
// T2 — rejected inputs and malformed records.
// ---------------------------------------------------------------------------

#[test]
fn metadata_t2_constructors_reject_invalid_requests_without_storage_io() {
    let shard = shard();
    let store = conditional_store();
    let calls = store.conditional_write_calls();

    // Wrong successor for an empty base.
    assert!(matches!(
        PublishAttempt::new(
            shard,
            recovery(1),
            grant(1, 1),
            revision(2),
            RemoteBaseGeneration::Empty,
            remote_generation(2, b"m"),
            publication(1),
        ),
        Err(MetadataError::InvalidInput)
    ));
    // Skipped successor for a committed base.
    assert!(matches!(
        PublishAttempt::new(
            shard,
            recovery(1),
            grant(1, 1),
            revision(3),
            RemoteBaseGeneration::Committed(remote_generation(1, b"m1")),
            remote_generation(3, b"m3"),
            publication(1),
        ),
        Err(MetadataError::InvalidInput)
    ));
    // Overflowing successor.
    assert!(matches!(
        PublishAttempt::new(
            shard,
            recovery(1),
            grant(1, 1),
            revision(3),
            RemoteBaseGeneration::Committed(remote_generation(u64::MAX, b"m")),
            remote_generation(1, b"m"),
            publication(1),
        ),
        Err(MetadataError::InvalidInput)
    ));
    // Request grant/recovery mismatch.
    assert!(matches!(
        PublishAttempt::new(
            shard,
            recovery(1),
            grant(2, 1),
            revision(2),
            RemoteBaseGeneration::Empty,
            remote_generation(1, b"m"),
            publication(1),
        ),
        Err(MetadataError::InvalidInput)
    ));
    // Owner grant mismatch.
    let attempt = PublishAttempt::new(
        shard,
        recovery(1),
        grant(1, 1),
        revision(2),
        RemoteBaseGeneration::Empty,
        remote_generation(1, b"m"),
        publication(1),
    )
    .expect("valid attempt");
    assert!(matches!(
        PublicationIntent::new(attempt.clone(), owner_at(1, 1, 2, 1)),
        Err(MetadataError::InvalidInput)
    ));
    // A zero-length manifest cannot be constructed through the core type.
    assert!(
        RemoteGeneration::new(1, ContentDescriptor::new(0, ContentDigest::sha256_v1(b""))).is_err()
    );
    // The invalid inputs performed no storage I/O.
    assert_eq!(store.conditional_write_calls(), calls);
    assert_eq!(store.get_calls(), 0);
    assert_eq!(store.put_calls(), 0);
}

#[test]
fn metadata_t2_intent_decode_rejects_every_malformed_shape() {
    let shard = shard();
    let intent = Request::new(shard, 1, 0x11).intent();
    let good = intent.encode().expect("encode");

    // Wrong magic, version and reserved bytes.
    let mut bytes = good.clone();
    set_byte(&mut bytes, 0, b'X');
    assert!(matches!(
        PublicationIntent::decode(&bytes, shard),
        Err(MetadataError::CorruptRecord)
    ));
    let mut bytes = good.clone();
    set_byte(&mut bytes, 5, 2);
    assert!(matches!(
        PublicationIntent::decode(&bytes, shard),
        Err(MetadataError::UnsupportedFormat)
    ));
    let mut bytes = good.clone();
    set_byte(&mut bytes, 6, 1);
    assert!(matches!(
        PublicationIntent::decode(&bytes, shard),
        Err(MetadataError::CorruptRecord)
    ));

    // Every prefix truncation and a trailing byte.
    for length in 0..good.len() {
        assert!(
            PublicationIntent::decode(&good[..length], shard).is_err(),
            "prefix {length} must not decode"
        );
    }
    let mut trailing = good.clone();
    trailing.push(0);
    assert!(matches!(
        PublicationIntent::decode(&trailing, shard),
        Err(MetadataError::CorruptRecord)
    ));
    // A 513-byte input is rejected before parsing.
    let mut oversized = good.clone();
    oversized.resize(RECORD_LIMIT as usize + 1, 0);
    assert!(matches!(
        PublicationIntent::decode(&oversized, shard),
        Err(MetadataError::RecordTooLarge)
    ));

    // Checksum corruption.
    let mut bytes = good.clone();
    let last = bytes.len() - 1;
    bytes[last] ^= 0xff;
    assert!(matches!(
        PublicationIntent::decode(&bytes, shard),
        Err(MetadataError::CorruptRecord)
    ));

    // Foreign shard identity.
    assert!(matches!(
        PublicationIntent::decode(&good, other_shard()),
        Err(MetadataError::WrongShard)
    ));

    // Unknown base presence tag.
    let mut bytes = good.clone();
    set_byte(&mut bytes, 68, 2);
    reseal_intent(&mut bytes);
    assert!(matches!(
        PublicationIntent::decode(&bytes, shard),
        Err(MetadataError::CorruptRecord)
    ));

    // Unsupported descriptor algorithm tag and a zero-length descriptor.
    let mut bytes = good.clone();
    set_byte(&mut bytes, 117, 2);
    reseal_intent(&mut bytes);
    assert!(matches!(
        PublicationIntent::decode(&bytes, shard),
        Err(MetadataError::UnsupportedFormat)
    ));
    let mut bytes = good.clone();
    set_u64(&mut bytes, 118, 0);
    reseal_intent(&mut bytes);
    assert!(matches!(
        PublicationIntent::decode(&bytes, shard),
        Err(MetadataError::CorruptRecord)
    ));

    // Zero recovery generation, zero grant component and zero expected
    // revision are structurally impossible.
    let mut bytes = good.clone();
    set_u64(&mut bytes, 36, 0);
    reseal_intent(&mut bytes);
    assert!(matches!(
        PublicationIntent::decode(&bytes, shard),
        Err(MetadataError::CorruptRecord)
    ));
    let mut bytes = good.clone();
    set_u64(&mut bytes, 60, 0);
    reseal_intent(&mut bytes);
    assert!(matches!(
        PublicationIntent::decode(&bytes, shard),
        Err(MetadataError::CorruptRecord)
    ));
    let mut bytes = good.clone();
    set_u64(&mut bytes, 109, 0);
    reseal_intent(&mut bytes);
    assert!(matches!(
        PublicationIntent::decode(&bytes, shard),
        Err(MetadataError::CorruptRecord)
    ));

    // Owner/request grant disagreement is rejected by construction.
    let mut bytes = good.clone();
    set_u64(&mut bytes, 85, 2);
    reseal_intent(&mut bytes);
    assert!(matches!(
        PublicationIntent::decode(&bytes, shard),
        Err(MetadataError::CorruptRecord)
    ));

    // A noncanonical extra byte after a valid checksum-protected body.
    let mut bytes = good.clone();
    bytes.insert(100, 0);
    reseal_intent(&mut bytes);
    assert!(matches!(
        PublicationIntent::decode(&bytes, shard),
        Err(MetadataError::CorruptRecord)
    ));
}

#[test]
fn metadata_t2_history_decode_rejects_every_malformed_shape() {
    let shard = shard();
    let history = history_for(
        shard,
        Request::new(shard, 1, 0x21).intent().committed().unwrap(),
    );
    let good = history.encode().expect("encode");

    for length in 0..good.len() {
        assert!(PublicationHistory::decode(&good[..length], shard).is_err());
    }
    let mut trailing = good.clone();
    trailing.push(0);
    assert!(matches!(
        PublicationHistory::decode(&trailing, shard),
        Err(MetadataError::CorruptRecord)
    ));
    let mut oversized = good.clone();
    oversized.resize(RECORD_LIMIT as usize + 1, 0);
    assert!(matches!(
        PublicationHistory::decode(&oversized, shard),
        Err(MetadataError::RecordTooLarge)
    ));
    let mut bytes = good.clone();
    set_byte(&mut bytes, 5, 9);
    assert!(matches!(
        PublicationHistory::decode(&bytes, shard),
        Err(MetadataError::UnsupportedFormat)
    ));
    let mut bytes = good.clone();
    bytes[0] = b'Z';
    assert!(matches!(
        PublicationHistory::decode(&bytes, shard),
        Err(MetadataError::CorruptRecord)
    ));
    let mut bytes = good.clone();
    bytes[7] = 1;
    assert!(matches!(
        PublicationHistory::decode(&bytes, shard),
        Err(MetadataError::CorruptRecord)
    ));
    let mut bytes = good.clone();
    let last = bytes.len() - 1;
    bytes[last] ^= 1;
    assert!(matches!(
        PublicationHistory::decode(&bytes, shard),
        Err(MetadataError::CorruptRecord)
    ));
    assert!(matches!(
        PublicationHistory::decode(&good, other_shard()),
        Err(MetadataError::WrongShard)
    ));
    let mut bytes = good.clone();
    set_byte(&mut bytes, 44, 2);
    reseal_history(&mut bytes);
    assert!(matches!(
        PublicationHistory::decode(&bytes, shard),
        Err(MetadataError::UnsupportedFormat)
    ));
    let mut bytes = good.clone();
    set_u64(&mut bytes, 36, 0);
    reseal_history(&mut bytes);
    assert!(matches!(
        PublicationHistory::decode(&bytes, shard),
        Err(MetadataError::CorruptRecord)
    ));
    let mut bytes = good.clone();
    set_u64(&mut bytes, 45, 0);
    reseal_history(&mut bytes);
    assert!(matches!(
        PublicationHistory::decode(&bytes, shard),
        Err(MetadataError::CorruptRecord)
    ));
}

// ---------------------------------------------------------------------------
// T3 — strict create and confirmation.
// ---------------------------------------------------------------------------

#[tokio::test]
async fn metadata_t3_absent_intent_is_created_once_and_confirmed() {
    let shard = shard();
    let intent = Request::new(shard, 1, 0x31).intent();
    let expected_bytes = intent.encode().unwrap();
    let store = Arc::new(FakeObjectStore::new(
        ObjectStoreCapabilities::IMMUTABLE_BASELINE.with_conditional_versioned_update(true),
    ));
    let guarded = GuardedStore::new(store.clone());
    let returned = create_or_confirm_intent(&guarded, &intent, deadline())
        .await
        .expect("create");
    assert_eq!(returned, descriptor(&expected_bytes));
    assert_eq!(
        store
            .object(&intent_key_for(&intent))
            .expect("stored intent"),
        expected_bytes
    );
    assert_eq!(
        guarded.counts(),
        Counts {
            gets: 1,
            versioned_reads: 0,
            creates: 1,
            puts: 0,
            swaps: 0,
            deletes: 0,
        }
    );
}

#[tokio::test]
async fn metadata_t3_identical_existing_intent_confirms_without_rewrite() {
    let shard = shard();
    let intent = Request::new(shard, 1, 0x32).intent();
    let expected_bytes = intent.encode().unwrap();
    let store = Arc::new(conditional_store());
    seed_object(&store, &intent_key_for(&intent), &expected_bytes);
    let guarded = GuardedStore::new(store.clone());
    let returned = create_or_confirm_intent(&guarded, &intent, deadline())
        .await
        .expect("confirm identical");
    assert_eq!(returned, descriptor(&expected_bytes));
    assert_eq!(
        store.object(&intent_key_for(&intent)).unwrap(),
        expected_bytes
    );
    assert_eq!(guarded.counts().creates, 1);
    assert_eq!(guarded.counts().gets, 1);
    assert_eq!(guarded.counts().puts, 0);
    assert_eq!(guarded.counts().swaps, 0);
    assert_eq!(guarded.counts().deletes, 0);
}

#[tokio::test]
async fn metadata_t3_different_valid_intent_under_same_scope_is_identity_conflict() {
    let shard = shard();
    let requested = Request::new(shard, 1, 0x33).intent();
    let different = Request::new(shard, 1, 0x33).owner(9, 9).intent();
    assert_ne!(requested, different);
    let stored_bytes = different.encode().unwrap();
    let store = Arc::new(conditional_store());
    seed_object(&store, &intent_key_for(&requested), &stored_bytes);
    let guarded = GuardedStore::new(store.clone());
    assert!(matches!(
        create_or_confirm_intent(&guarded, &requested, deadline()).await,
        Err(MetadataError::IdentityConflict)
    ));
    assert_eq!(
        store.object(&intent_key_for(&requested)).unwrap(),
        stored_bytes,
        "a conflicting record is never overwritten"
    );
    assert_eq!(guarded.counts().creates, 1);
    assert_eq!(guarded.counts().gets, 1);
    assert_eq!(guarded.counts().puts, 0);
    assert_eq!(guarded.counts().swaps, 0);
    assert_eq!(guarded.counts().deletes, 0);
}

#[tokio::test]
async fn metadata_t3_corrupt_stored_intent_fails_closed() {
    let shard = shard();
    let intent = Request::new(shard, 1, 0x34).intent();
    let store = Arc::new(conditional_store());
    seed_object(&store, &intent_key_for(&intent), b"not a qint record");
    let guarded = GuardedStore::new(store);
    assert!(matches!(
        create_or_confirm_intent(&guarded, &intent, deadline()).await,
        Err(MetadataError::CorruptRecord)
    ));
    assert_eq!(guarded.counts().creates, 1);
    assert_eq!(guarded.counts().gets, 1);
}

#[tokio::test]
async fn metadata_t3_history_create_confirm_and_conflict() {
    let shard = shard();
    let intent = Request::new(shard, 1, 0x35).intent();
    let committed = intent.committed().unwrap();
    let history = history_for(shard, committed);
    let expected_bytes = history.encode().unwrap();
    let store = Arc::new(conditional_store());
    let guarded = GuardedStore::new(store.clone());
    let returned = create_or_confirm_history(&guarded, &history, deadline())
        .await
        .expect("create history");
    assert_eq!(returned, descriptor(&expected_bytes));
    assert_eq!(
        store.object(&history_key_for(shard, committed)).unwrap(),
        expected_bytes
    );
    // Idempotent confirmation of the exact same generation record.
    let again = create_or_confirm_history(&guarded, &history, deadline())
        .await
        .expect("confirm history");
    assert_eq!(again, descriptor(&expected_bytes));
    assert_eq!(guarded.counts().creates, 2);
    assert_eq!(guarded.counts().gets, 2);

    // A different valid record for the same generation is a conflict.
    let other_intent = Request::new(shard, 1, 0x36).intent();
    let other = history_for(shard, other_intent.committed().unwrap());
    assert!(matches!(
        create_or_confirm_history(&guarded, &other, deadline()).await,
        Err(MetadataError::IdentityConflict)
    ));
    assert_eq!(
        store.object(&history_key_for(shard, committed)).unwrap(),
        expected_bytes,
        "the first committed history record is never replaced"
    );
}

#[tokio::test]
async fn metadata_t3_unqualified_store_is_rejected_before_io() {
    let shard = shard();
    let intent = Request::new(shard, 1, 0x37).intent();
    let store = unqualified_store();
    assert!(matches!(
        create_or_confirm_intent(&store, &intent, deadline()).await,
        Err(MetadataError::UnsupportedStore)
    ));
    assert_eq!(store.conditional_write_calls(), 0);
    assert_eq!(store.get_calls(), 0);
    assert_eq!(store.put_calls(), 0);
    assert_eq!(store.delete_calls(), 0);
    assert!(matches!(
        read_authority_observation(&store, shard, deadline()).await,
        Err(MetadataError::UnsupportedStore)
    ));
    assert!(matches!(
        reconcile_attempt(&store, &intent, deadline()).await,
        Err(MetadataError::UnsupportedStore)
    ));
    assert_eq!(store.versioned_read_calls(), 0);
}

// ---------------------------------------------------------------------------
// T4 — provider outcomes, lost acknowledgments and cancellation.
// ---------------------------------------------------------------------------

#[tokio::test]
async fn metadata_t4_before_write_rejection_is_definitive() {
    let shard = shard();
    let intent = Request::new(shard, 1, 0x41).intent();
    let store = Arc::new(conditional_store());
    store.set_conditional_write_fault(FaultKind::BeforeWrite);
    let guarded = GuardedStore::new(store.clone());
    assert!(matches!(
        create_or_confirm_intent(&guarded, &intent, deadline()).await,
        Err(MetadataError::Rejected(_))
    ));
    assert_eq!(store.object(&intent_key_for(&intent)), None);
    assert_eq!(guarded.counts().creates, 1);
    assert_eq!(
        guarded.counts().gets,
        0,
        "no confirmation read after rejection"
    );
}

#[tokio::test]
async fn metadata_t4_lost_acknowledgment_is_confirmed_from_exact_bytes() {
    let shard = shard();
    let intent = Request::new(shard, 1, 0x42).intent();
    let expected_bytes = intent.encode().unwrap();
    let store = Arc::new(conditional_store());
    store.set_conditional_write_fault(FaultKind::AfterCommitBeforeAck);
    let guarded = GuardedStore::new(store.clone());
    let returned = create_or_confirm_intent(&guarded, &intent, deadline())
        .await
        .expect("lost ack confirms from the exact stored record");
    assert_eq!(returned, descriptor(&expected_bytes));
    assert_eq!(
        store.object(&intent_key_for(&intent)).unwrap(),
        expected_bytes
    );
    assert_eq!(guarded.counts().creates, 1);
    assert_eq!(guarded.counts().gets, 1);
}

#[tokio::test]
async fn metadata_t4_unknown_without_an_object_remains_unknown() {
    let shard = shard();
    let intent = Request::new(shard, 1, 0x43).intent();
    let store = Arc::new(conditional_store());
    store.set_conditional_write_fault(FaultKind::Timeout);
    let guarded = GuardedStore::new(store.clone());
    assert!(matches!(
        create_or_confirm_intent(&guarded, &intent, deadline()).await,
        Err(MetadataError::OutcomeUnknown(_))
    ));
    assert_eq!(store.object(&intent_key_for(&intent)), None);
    assert_eq!(guarded.counts().creates, 1);
    assert_eq!(guarded.counts().gets, 1);
}

#[tokio::test]
async fn metadata_t4_unknown_with_unreadable_object_remains_unknown() {
    let shard = shard();
    let intent = Request::new(shard, 1, 0x44).intent();
    let store = Arc::new(conditional_store());
    store.set_conditional_write_fault(FaultKind::AfterCommitBeforeAck);
    store.set_get_fault(FaultKind::ReadInterrupt);
    let guarded = GuardedStore::new(store.clone());
    assert!(matches!(
        create_or_confirm_intent(&guarded, &intent, deadline()).await,
        Err(MetadataError::OutcomeUnknown(_))
    ));
    assert!(store.object(&intent_key_for(&intent)).is_some());
    assert_eq!(guarded.counts().creates, 1);
    assert_eq!(guarded.counts().gets, 1);
}

#[tokio::test]
async fn metadata_t4_applied_but_absent_and_conflict_but_absent_are_inconsistent() {
    let shard = shard();
    let intent = Request::new(shard, 1, 0x45).intent();
    let store = Arc::new(conditional_store());
    let guarded = GuardedStore::new(store.clone());
    guarded.set_fake_create(FakeCreate::OkWithoutStore);
    assert!(matches!(
        create_or_confirm_intent(&guarded, &intent, deadline()).await,
        Err(MetadataError::InconsistentAuthority)
    ));
    assert_eq!(store.object(&intent_key_for(&intent)), None);

    let guarded = GuardedStore::new(store.clone());
    guarded.set_fake_create(FakeCreate::ConflictWithoutStore);
    assert!(matches!(
        create_or_confirm_intent(&guarded, &intent, deadline()).await,
        Err(MetadataError::InconsistentAuthority)
    ));
}

#[tokio::test]
async fn metadata_t4_expired_deadline_before_submission_performs_no_io() {
    let shard = shard();
    let intent = Request::new(shard, 1, 0x46).intent();
    let store = Arc::new(conditional_store());
    let guarded = GuardedStore::new(store.clone());
    assert!(matches!(
        create_or_confirm_intent(&guarded, &intent, expired()).await,
        Err(MetadataError::Deadline)
    ));
    assert_eq!(
        guarded.counts(),
        Counts {
            gets: 0,
            versioned_reads: 0,
            creates: 0,
            puts: 0,
            swaps: 0,
            deletes: 0,
        }
    );
}

#[tokio::test]
async fn metadata_t4_cancellation_before_and_after_possible_submission() {
    // Cancellation before the provider call forwards nothing.
    let shard = shard();
    let intent = Request::new(shard, 1, 0x47).intent();
    let store = Arc::new(conditional_store());
    let guarded = Arc::new(GuardedStore::new(store.clone()));
    let (arrived, release) = guarded.arm_pre_create();
    let mut future = Box::pin(create_or_confirm_intent(&*guarded, &intent, deadline()));
    tokio::select! {
        result = &mut future => panic!("completed before its pre-create boundary: {result:?}"),
        arrived = arrived => arrived.expect("pre-create arrival"),
    }
    drop(future);
    let _ = release.send(());
    assert_eq!(guarded.counts().creates, 0);
    assert_eq!(store.object(&intent_key_for(&intent)), None);

    // Cancellation after the provider applied the create leaves the exact
    // record but never claims confirmation.
    let (arrived, release) = guarded.arm_post_create();
    let mut future = Box::pin(create_or_confirm_intent(&*guarded, &intent, deadline()));
    tokio::select! {
        result = &mut future => panic!("completed before its post-create boundary: {result:?}"),
        arrived = arrived => arrived.expect("post-create arrival"),
    }
    drop(future);
    let _ = release.send(());
    assert_eq!(guarded.counts().creates, 1);
    assert_eq!(
        store.object(&intent_key_for(&intent)).unwrap(),
        intent.encode().unwrap()
    );
    // A later explicit invocation confirms the already stored exact record.
    let retry = GuardedStore::new(store.clone());
    let confirmed = create_or_confirm_intent(&retry, &intent, deadline())
        .await
        .expect("a later invocation confirms");
    assert_eq!(confirmed, descriptor(&intent.encode().unwrap()));
    assert_eq!(retry.counts().creates, 1);
    assert_eq!(retry.counts().gets, 1);
}

// ---------------------------------------------------------------------------
// T5/T6 — authority observation and generation preservation.
// ---------------------------------------------------------------------------

#[tokio::test]
async fn metadata_t5_initial_current_preserves_nothing() {
    let shard = shard();
    let store = Arc::new(conditional_store());
    seed_pointer(&store, shard, &PublicationPointer::initial(shard));
    let guarded = GuardedStore::new(store.clone());
    let observation = read_authority_observation(&guarded, shard, deadline())
        .await
        .expect("initial observation");
    assert_eq!(observation.shard(), shard);
    assert!(observation.pointer().committed().is_none());
    assert!(matches!(
        preserve_current_history(&guarded, &observation, deadline()).await,
        Ok(None)
    ));
    assert_eq!(guarded.counts().creates, 0);
    assert_eq!(guarded.counts().gets, 0);
    assert_eq!(guarded.counts().puts, 0);
    assert_eq!(guarded.counts().swaps, 0);
    assert_eq!(guarded.counts().deletes, 0);
    assert_eq!(guarded.counts().versioned_reads, 1);
    assert_eq!(
        store.object(&pointer_key_for(shard)).unwrap(),
        PublicationPointer::initial(shard).encode().unwrap()
    );
}

#[tokio::test]
async fn metadata_t5_confirmed_commit_preserves_one_identical_history_record() {
    let shard = shard();
    let intent = Request::new(shard, 1, 0x51).intent();
    let (committed, intent_bytes) = seed(&intent);
    let store = Arc::new(conditional_store());
    let pointer = pointer_for(shard, &[committed]);
    seed_pointer(&store, shard, &pointer);
    seed_object(&store, &intent_key_for(&intent), &intent_bytes);

    let guarded = GuardedStore::new(store.clone());
    let observation = read_authority_observation(&guarded, shard, deadline())
        .await
        .expect("observation");
    let history = history_for(shard, committed);
    let expected_bytes = history.encode().unwrap();
    let preserved = preserve_current_history(&guarded, &observation, deadline())
        .await
        .expect("preserve");
    assert_eq!(preserved, Some(descriptor(&expected_bytes)));
    assert_eq!(
        store.object(&history_key_for(shard, committed)).unwrap(),
        expected_bytes
    );
    assert_eq!(guarded.counts().creates, 1);
    assert_eq!(guarded.counts().puts, 0);
    assert_eq!(guarded.counts().swaps, 0);
    assert_eq!(guarded.counts().deletes, 0);

    // An owner transition that preserves the committed descriptor preserves
    // exactly the same QHIS bytes.
    let higher = pointer_with_higher_owner(shard, &[committed]);
    seed_pointer(&store, shard, &higher);
    let guarded = GuardedStore::new(store.clone());
    let observation = read_authority_observation(&guarded, shard, deadline())
        .await
        .expect("owner-transition observation");
    let preserved = preserve_current_history(&guarded, &observation, deadline())
        .await
        .expect("preserve after owner transition");
    assert_eq!(preserved, Some(descriptor(&expected_bytes)));
    assert_eq!(
        store.object(&history_key_for(shard, committed)).unwrap(),
        expected_bytes
    );
    assert_eq!(guarded.counts().creates, 1);

    // A recovery barrier that preserves the committed descriptor also
    // preserves the identical record.
    let recovered = pointer_after_recovery(shard, &[committed]);
    seed_pointer(&store, shard, &recovered);
    let guarded = GuardedStore::new(store.clone());
    let observation = read_authority_observation(&guarded, shard, deadline())
        .await
        .expect("recovery observation");
    let preserved = preserve_current_history(&guarded, &observation, deadline())
        .await
        .expect("preserve after recovery");
    assert_eq!(preserved, Some(descriptor(&expected_bytes)));
    assert_eq!(
        store.object(&history_key_for(shard, committed)).unwrap(),
        expected_bytes
    );
    assert_eq!(guarded.counts().creates, 1);
}

#[tokio::test]
async fn metadata_t5_staged_candidate_cannot_be_preserved() {
    // A staged intent (a prepared candidate) is not preservation input: the
    // observation of an uncommitted CURRENT preserves nothing and writes
    // nothing, even though the intent record exists.
    let shard = shard();
    let intent = Request::new(shard, 1, 0x52).intent();
    let store = Arc::new(conditional_store());
    seed_pointer(&store, shard, &pointer_with_owner_only(shard));
    seed_object(&store, &intent_key_for(&intent), &intent.encode().unwrap());
    let guarded = GuardedStore::new(store.clone());
    let observation = read_authority_observation(&guarded, shard, deadline())
        .await
        .expect("owner-only observation");
    assert!(observation.pointer().committed().is_none());
    assert_eq!(
        preserve_current_history(&guarded, &observation, deadline())
            .await
            .unwrap(),
        None
    );
    assert_eq!(guarded.counts().creates, 0);
    assert_eq!(guarded.counts().gets, 0);
    assert_eq!(
        store.object(&history_key_for(shard, intent.committed().unwrap())),
        None
    );
}

async fn observation_error(
    intent: &PublicationIntent,
    seed: impl FnOnce(&FakeObjectStore),
) -> MetadataError {
    let store = Arc::new(conditional_store());
    seed(&store);
    let observation = read_authority_observation(&store, intent.shard(), deadline()).await;
    assert!(
        store
            .object(&history_key_for(
                intent.shard(),
                intent.committed().unwrap()
            ))
            .is_none()
    );
    assert_eq!(store.conditional_write_calls(), 0);
    observation.expect_err("observation must fail closed")
}

#[tokio::test]
async fn metadata_t6_observation_fails_closed_on_missing_or_corrupt_intent() {
    let shard = shard();
    let intent = Request::new(shard, 1, 0x61).intent();
    let committed = intent.committed().unwrap();
    let pointer = pointer_for(shard, &[committed]);

    let error = observation_error(&intent, |store| {
        seed_pointer(store, shard, &pointer);
    })
    .await;
    assert!(matches!(error, MetadataError::MissingMetadata));

    let error = observation_error(&intent, |store| {
        seed_pointer(store, shard, &pointer);
        seed_object(store, &intent_key_for(&intent), b"corrupt intent");
    })
    .await;
    assert!(matches!(error, MetadataError::CorruptRecord));
}

#[tokio::test]
async fn metadata_t6_observation_rejects_foreign_shard_and_changed_pointer_bytes() {
    let shard = shard();
    let intent = Request::new(shard, 1, 0x62).intent();
    let committed = intent.committed().unwrap();
    let pointer = pointer_for(shard, &[committed]);
    let foreign = pointer_for(other_shard(), &[committed_for(other_shard(), 1, 0x62)]);

    let error = observation_error(&intent, |store| {
        seed_object(store, &pointer_key_for(shard), &foreign.encode().unwrap());
    })
    .await;
    assert!(matches!(error, MetadataError::WrongShard));

    let error = observation_error(&intent, |store| {
        let mut bytes = pointer.encode().unwrap();
        bytes.push(0);
        seed_object(store, &pointer_key_for(shard), &bytes);
    })
    .await;
    assert!(matches!(error, MetadataError::CorruptRecord));
}

fn committed_for(
    shard: LogicalShardId,
    generation_value: u64,
    publication_byte: u8,
) -> CommittedGeneration {
    Request::new(shard, generation_value, publication_byte)
        .intent()
        .committed()
        .unwrap()
}

#[tokio::test]
async fn metadata_t6_observation_rejects_intent_binding_mismatches() {
    let shard = shard();

    // The pointer's intent descriptor does not match the stored intent bytes.
    let intent = Request::new(shard, 1, 0x63).intent();
    let committed = intent.committed().unwrap();
    let pointer = pointer_for(shard, &[committed]);
    let other = Request::new(shard, 1, 0x64).intent();
    let error = observation_error(&intent, |store| {
        seed_pointer(store, shard, &pointer);
        seed_object(store, &intent_key_for(&intent), &other.encode().unwrap());
    })
    .await;
    assert!(matches!(error, MetadataError::InconsistentAuthority));

    // The intent's candidate manifest differs from the pointer's committed
    // manifest, so the derived descriptor cannot equal the committed value.
    let pointer_commit = intent.committed().unwrap();
    let pointer_commit = CommittedGeneration::new(
        generation(1),
        ContentDescriptor::of(b"pointer manifest"),
        pointer_commit.publication_id(),
        pointer_commit.intent(),
    )
    .unwrap();
    let pointer = pointer_for(shard, &[pointer_commit]);
    let error = observation_error(&intent, |store| {
        seed_pointer(store, shard, &pointer);
        seed_object(store, &intent_key_for(&intent), &intent.encode().unwrap());
    })
    .await;
    assert!(matches!(error, MetadataError::InconsistentAuthority));

    // The intent expected revision is not before the observed pointer revision.
    let late = Request::new(shard, 1, 0x66).expected(50).intent();
    let late_committed = late.committed().unwrap();
    let pointer = pointer_for(shard, &[late_committed]);
    let error = observation_error(&late, |store| {
        seed_pointer(store, shard, &pointer);
        seed_object(store, &intent_key_for(&late), &late.encode().unwrap());
    })
    .await;
    assert!(matches!(error, MetadataError::InconsistentAuthority));

    // The intent belongs to a later recovery generation than the pointer.
    let future_recovery = Request::new(shard, 1, 0x67).recovery(2).intent();
    let future_committed = future_recovery.committed().unwrap();
    let pointer = pointer_for(shard, &[future_committed]);
    let error = observation_error(&future_recovery, |store| {
        seed_pointer(store, shard, &pointer);
        seed_object(
            store,
            &intent_key_for(&future_recovery),
            &future_recovery.encode().unwrap(),
        );
    })
    .await;
    assert!(matches!(error, MetadataError::InconsistentAuthority));
}

/// Assert that one structurally valid but historically contradictory `CURRENT`
/// neither confirms the bound commit nor yields a preservation input. Both the
/// observation and the reconciliation engine must fail closed with
/// `InconsistentAuthority`, no QHIS record may exist afterwards and no guarded
/// create/put/CAS/delete may be submitted.
async fn assert_contradictory_current_rejected(
    intent: &PublicationIntent,
    pointer: &PublicationPointer,
) {
    let shard = intent.shard();
    let committed = intent.committed().unwrap();
    let pointer_bytes = pointer.encode().unwrap();
    // The seeded image is itself a structurally valid canonical QPUB: it
    // encodes and decodes back to the identical validated pointer.
    assert_eq!(
        PublicationPointer::decode(&pointer_bytes, shard).unwrap(),
        *pointer
    );
    let history_key = history_key_for(shard, committed);
    let store = Arc::new(conditional_store());
    seed_pointer(store.as_ref(), shard, pointer);
    seed_object(
        store.as_ref(),
        &intent_key_for(intent),
        &intent.encode().unwrap(),
    );

    // A failed observation produces no `AuthorityObservation` at all, so it
    // can never be supplied to `preserve_current_history`.
    let guarded = GuardedStore::new(store.clone());
    let error = read_authority_observation(&guarded, shard, deadline())
        .await
        .expect_err("a contradictory same-revision CURRENT cannot confirm");
    assert!(
        matches!(error, MetadataError::InconsistentAuthority),
        "unexpected observation outcome: {error:?}"
    );
    let counts = guarded.counts();
    assert_eq!(counts.creates, 0);
    assert_eq!(counts.puts, 0);
    assert_eq!(counts.swaps, 0);
    assert_eq!(counts.deletes, 0);
    assert_eq!(store.object(&history_key), None, "no history is preserved");

    let guarded = GuardedStore::new(store.clone());
    let error = reconcile_attempt(&guarded, intent, deadline())
        .await
        .expect_err("reconciliation cannot confirm a contradictory CURRENT");
    assert!(
        matches!(error, MetadataError::InconsistentAuthority),
        "unexpected reconciliation outcome: {error:?}"
    );
    let counts = guarded.counts();
    assert_eq!(counts.creates, 0);
    assert_eq!(counts.puts, 0);
    assert_eq!(counts.swaps, 0);
    assert_eq!(counts.deletes, 0);
    assert_eq!(store.object(&history_key), None, "no history is preserved");
    assert_eq!(
        store.object(&pointer_key_for(shard)).unwrap(),
        pointer_bytes,
        "no path writes CURRENT"
    );
}

#[tokio::test]
async fn metadata_t6_same_revision_current_must_match_the_bound_owner() {
    let shard = shard();
    // A generation-one intent admitted at revision 2 and committed at revision
    // 3: its checked publication revision is exactly the observed revision.
    let intent = Request::new(shard, 1, 0x68).intent();
    let committed = intent.committed().unwrap();
    assert_eq!(intent.expected_revision().get(), 2);
    assert_eq!(intent.expected_revision().checked_next().unwrap().get(), 3);
    let pointer = pointer_with_committed_higher_owner(shard, committed);
    assert_eq!(pointer.revision().get(), 3);
    assert_eq!(pointer.state(), PointerState::Normal);
    assert_eq!(pointer.recovery_generation(), recovery(1));
    assert_eq!(pointer.committed(), Some(committed));
    assert_ne!(
        pointer.owner(),
        Some(intent.owner()),
        "the same committed descriptor carries a different installed owner"
    );
    assert_contradictory_current_rejected(&intent, &pointer).await;
}

#[tokio::test]
async fn metadata_t6_same_revision_current_must_match_the_bound_recovery_generation() {
    let shard = shard();
    let intent = Request::new(shard, 1, 0x69).intent();
    let committed = intent.committed().unwrap();
    let pointer = pointer_recovery_two_normal_without_owner(shard, committed);
    assert_eq!(pointer.revision().get(), 3);
    assert_eq!(pointer.state(), PointerState::Normal);
    assert_eq!(pointer.recovery_generation(), recovery(2));
    assert_eq!(pointer.owner(), None);
    assert_eq!(pointer.committed(), Some(committed));
    assert_eq!(intent.recovery_generation(), recovery(1));
    assert_contradictory_current_rejected(&intent, &pointer).await;
}

#[tokio::test]
async fn metadata_t6_same_revision_current_must_be_normal() {
    let shard = shard();
    // The recovery generation and the checked publication revision both match a
    // structurally valid `Recovering` image, isolating the state check.
    let intent = Request::new(shard, 1, 0x6a)
        .expected(2)
        .recovery(2)
        .intent();
    let committed = intent.committed().unwrap();
    assert_eq!(intent.recovery_generation(), recovery(2));
    assert_eq!(intent.expected_revision().checked_next().unwrap().get(), 3);
    let pointer = pointer_recovery_two_recovering(shard, committed);
    assert_eq!(pointer.revision().get(), 3);
    assert_eq!(pointer.state(), PointerState::Recovering);
    assert_eq!(pointer.recovery_generation(), recovery(2));
    assert_eq!(pointer.owner(), None);
    assert_contradictory_current_rejected(&intent, &pointer).await;
}

#[tokio::test]
async fn metadata_t6_same_revision_legal_recovery_publication_confirms() {
    // Positive control: a legal recovery-generation-2 `Normal` publication built
    // through pure transitions confirms at the equal revision and preserves
    // exactly one history record.
    let shard = shard();
    let intent = Request::new(shard, 1, 0x6b)
        .expected(5)
        .recovery(2)
        .intent();
    let committed = intent.committed().unwrap();
    let pointer = pointer_after_recovery(shard, &[committed]);
    assert_eq!(pointer.state(), PointerState::Normal);
    assert_eq!(pointer.recovery_generation(), recovery(2));
    assert_eq!(pointer.revision().get(), 6);
    assert_eq!(intent.recovery_generation(), recovery(2));
    assert_eq!(intent.expected_revision().checked_next().unwrap().get(), 6);
    assert_eq!(pointer.owner(), Some(intent.owner()));

    let store = Arc::new(conditional_store());
    seed_pointer(store.as_ref(), shard, &pointer);
    seed_object(
        store.as_ref(),
        &intent_key_for(&intent),
        &intent.encode().unwrap(),
    );
    let guarded = GuardedStore::new(store.clone());
    let observation = read_authority_observation(&guarded, shard, deadline())
        .await
        .expect("the legal equal-revision recovery publication observes");
    assert_eq!(observation.pointer(), &pointer);
    let expected_bytes = history_for(shard, committed).encode().unwrap();
    assert_eq!(
        preserve_current_history(&guarded, &observation, deadline())
            .await
            .expect("preserve the legal recovery publication"),
        Some(descriptor(&expected_bytes))
    );
    assert_eq!(
        store.object(&history_key_for(shard, committed)),
        Some(expected_bytes)
    );
    assert_eq!(guarded.counts().creates, 1);
    assert_eq!(guarded.counts().puts, 0);
    assert_eq!(guarded.counts().swaps, 0);
    assert_eq!(guarded.counts().deletes, 0);
    assert_eq!(
        reconcile_attempt(&store, &intent, deadline())
            .await
            .unwrap(),
        ReconcileOutcome::CommittedCurrent
    );
}

// ---------------------------------------------------------------------------
// T6/I1 — a later same-recovery revision must install a strictly higher owner.
// ---------------------------------------------------------------------------

#[tokio::test]
async fn metadata_t6_later_same_recovery_revision_requires_a_strictly_higher_owner() {
    let shard = shard();

    // The publication is bound to owner epoch 2 but was published under epoch 1,
    // and a later same-recovery installation restored exactly the bound epoch-2
    // owner. The pointer revision is later than the checked publication
    // revision, the recovery generation is unchanged and the owner is present,
    // so only the strict epoch increase rejects this image.
    let unchanged = Request::new(shard, 1, 0x6c).epoch(2).intent();
    let committed = unchanged.committed().unwrap();
    let pointer =
        pointer_with_published_and_later_owner(shard, committed, owner(), owner_at(1, 1, 2, 1));
    assert_eq!(pointer.revision().get(), 4);
    assert_eq!(pointer.committed(), Some(committed));
    assert_eq!(
        pointer.recovery_generation(),
        unchanged.recovery_generation()
    );
    assert_eq!(pointer.owner(), Some(unchanged.owner()));
    assert_eq!(
        unchanged.expected_revision().checked_next().unwrap().get(),
        3
    );
    assert_contradictory_current_rejected(&unchanged, &pointer).await;

    // A later same-recovery owner with a lower epoch than the bound intent.
    let lower = Request::new(shard, 1, 0x6d).epoch(3).intent();
    let pointer = pointer_with_published_and_later_owner(
        shard,
        lower.committed().unwrap(),
        owner(),
        owner_at(2, 2, 2, 1),
    );
    assert_eq!(pointer.revision().get(), 4);
    assert!(pointer.owner().unwrap().epoch().get() < lower.owner().epoch().get());
    assert_contradictory_current_rejected(&lower, &pointer).await;

    // A later same-recovery owner at the same epoch but a different complete
    // node/incarnation identity.
    let different = Request::new(shard, 1, 0x6e).epoch(2).intent();
    let pointer = pointer_with_published_and_later_owner(
        shard,
        different.committed().unwrap(),
        owner(),
        owner_at(2, 2, 2, 1),
    );
    assert_eq!(pointer.revision().get(), 4);
    assert_eq!(pointer.owner().unwrap().epoch(), different.owner().epoch());
    assert_ne!(pointer.owner(), Some(different.owner()));
    assert_contradictory_current_rejected(&different, &pointer).await;

    // An absent owner at a later revision in the same recovery generation. The
    // pure transitions cannot reach a generation-one committed/ownerless
    // `Normal` image, so the structurally validated constructor supplies it.
    let ownerless = Request::new(shard, 1, 0x6f).recovery(2).intent();
    let committed = ownerless.committed().unwrap();
    let pointer = PublicationPointer::from_parts(
        shard,
        revision(4),
        recovery(2),
        PointerState::Normal,
        Some(RecoveryOperationId::from_source(recovery(1)).unwrap()),
        None,
        Some(committed),
    )
    .expect("structurally valid ownerless recovery-2 image");
    assert_eq!(pointer.revision().get(), 4);
    assert_eq!(
        pointer.recovery_generation(),
        ownerless.recovery_generation()
    );
    assert_eq!(pointer.owner(), None);
    assert_contradictory_current_rejected(&ownerless, &pointer).await;

    // Positive control: a strictly higher later same-recovery owner confirms.
    let legal = Request::new(shard, 1, 0x70).intent();
    let legal_committed = legal.committed().unwrap();
    let pointer = pointer_with_published_and_later_owner(
        shard,
        legal_committed,
        owner(),
        owner_at(2, 2, 2, 1),
    );
    assert_eq!(pointer.revision().get(), 4);
    assert!(pointer.owner().unwrap().epoch().get() > legal.owner().epoch().get());
    let store = Arc::new(conditional_store());
    seed_pointer(store.as_ref(), shard, &pointer);
    seed_object(
        store.as_ref(),
        &intent_key_for(&legal),
        &legal.encode().unwrap(),
    );
    let guarded = GuardedStore::new(store.clone());
    let observation = read_authority_observation(&guarded, shard, deadline())
        .await
        .expect("a strictly higher later owner confirms");
    assert_eq!(observation.pointer(), &pointer);
    let expected_bytes = history_for(shard, legal_committed).encode().unwrap();
    assert_eq!(
        preserve_current_history(&guarded, &observation, deadline())
            .await
            .expect("preserve the legal higher-owner publication"),
        Some(descriptor(&expected_bytes))
    );
    assert_eq!(guarded.counts().creates, 1);
    assert_eq!(guarded.counts().puts, 0);
    assert_eq!(guarded.counts().swaps, 0);
    assert_eq!(guarded.counts().deletes, 0);
}

// ---------------------------------------------------------------------------
// T7/T8/T9 — read-only reconciliation.
// ---------------------------------------------------------------------------

fn seeded_current(intent: &PublicationIntent) -> (Arc<FakeObjectStore>, CommittedGeneration) {
    let shard = intent.shard();
    let (committed, intent_bytes) = seed(intent);
    let store = Arc::new(conditional_store());
    let pointer = pointer_for(shard, &[committed]);
    seed_pointer(&store, shard, &pointer);
    seed_object(&store, &intent_key_for(intent), &intent_bytes);
    (store, committed)
}

fn assert_read_only(store: &FakeObjectStore) {
    assert_eq!(store.put_calls(), 0);
    assert_eq!(store.delete_calls(), 0);
}

#[tokio::test]
async fn metadata_t7_exact_current_commit_is_committed_current() {
    let shard = shard();
    let intent = Request::new(shard, 1, 0x71).intent();
    let (store, committed) = seeded_current(&intent);
    let pointer_bytes = store.object(&pointer_key_for(shard)).unwrap();
    let guarded = GuardedStore::new(store.clone());
    let outcome = reconcile_attempt(&guarded, &intent, deadline())
        .await
        .expect("reconcile");
    assert_eq!(outcome, ReconcileOutcome::CommittedCurrent);
    assert_eq!(intent.committed().unwrap(), committed);
    assert_eq!(
        store.object(&pointer_key_for(shard)).unwrap(),
        pointer_bytes,
        "reconciliation never writes CURRENT"
    );
    assert_read_only(&store);
    assert_eq!(guarded.counts().puts, 0);
    assert_eq!(guarded.counts().swaps, 0);
    assert_eq!(guarded.counts().deletes, 0);
    assert_eq!(guarded.counts().creates, 0);
}

#[tokio::test]
async fn metadata_t7_identical_manifest_under_another_publication_id_conflicts() {
    let shard = shard();
    let winner = Request::new(shard, 1, 0x72).intent();
    let loser = Request::new(shard, 1, 0x73)
        .manifest(b"manifest-1")
        .intent();
    // Same generation and manifest bytes, different publication identity.
    assert_eq!(winner.candidate().manifest(), loser.candidate().manifest());
    assert_ne!(winner.publication_id(), loser.publication_id());
    let (store, committed) = seeded_current(&winner);
    let outcome = reconcile_attempt(&store, &loser, deadline())
        .await
        .expect("reconcile");
    assert_eq!(outcome, ReconcileOutcome::Conflict { winner: committed });
}

#[tokio::test]
async fn metadata_t7_same_scoped_identity_with_changed_owner_is_identity_conflict() {
    let shard = shard();
    let requested = Request::new(shard, 1, 0x74).intent();
    let conflicting = Request::new(shard, 1, 0x74).owner(2, 2).intent();
    let (committed, conflicting_bytes) = seed(&conflicting);
    // CURRENT is the consistent same-revision image committed by the stored
    // record, so the observation confirms and the conflict is decided by the
    // immutable record under the shared scoped key.
    let pointer = pointer_for_owner(shard, conflicting.owner(), &[committed]);
    assert_eq!(pointer.revision().get(), 3);
    assert_eq!(pointer.owner(), Some(conflicting.owner()));
    assert_eq!(pointer.committed(), Some(committed));
    let store = Arc::new(conditional_store());
    seed_pointer(&store, shard, &pointer);
    seed_object(&store, &intent_key_for(&requested), &conflicting_bytes);
    let guarded = GuardedStore::new(store.clone());
    assert!(matches!(
        reconcile_attempt(&guarded, &requested, deadline()).await,
        Err(MetadataError::IdentityConflict)
    ));
    assert_eq!(guarded.counts().creates, 0);
    assert_eq!(guarded.counts().swaps, 0);
    assert_eq!(guarded.counts().puts, 0);
    assert_eq!(guarded.counts().deletes, 0);
}

#[tokio::test]
async fn metadata_t7_later_generation_confirms_only_through_its_history_record() {
    let shard = shard();
    let first = Request::new(shard, 1, 0x75).intent();
    let first_committed = first.committed().unwrap();
    let second = Request::new(shard, 2, 0x76)
        .base(RemoteBaseGeneration::Committed(remote_generation(
            1,
            b"manifest-1",
        )))
        .expected(3)
        .intent();
    let second_committed = second.committed().unwrap();
    let pointer = pointer_for(shard, &[first_committed, second_committed]);
    let store = Arc::new(conditional_store());
    seed_pointer(&store, shard, &pointer);
    seed_object(&store, &intent_key_for(&second), &second.encode().unwrap());
    seed_object(&store, &intent_key_for(&first), &first.encode().unwrap());
    seed_object(
        &store,
        &history_key_for(shard, first_committed),
        &history_for(shard, first_committed).encode().unwrap(),
    );

    let guarded = GuardedStore::new(store.clone());
    let pointer_bytes = store.object(&pointer_key_for(shard)).unwrap();
    let outcome = reconcile_attempt(&guarded, &first, deadline())
        .await
        .expect("historical reconcile");
    assert_eq!(outcome, ReconcileOutcome::CommittedHistorical);
    let outcome = reconcile_attempt(&guarded, &second, deadline())
        .await
        .expect("current reconcile");
    assert_eq!(outcome, ReconcileOutcome::CommittedCurrent);
    assert_eq!(
        store.object(&pointer_key_for(shard)).unwrap(),
        pointer_bytes
    );
    assert_eq!(guarded.counts().creates, 0);
    assert_eq!(guarded.counts().swaps, 0);
    assert_eq!(guarded.counts().puts, 0);
    assert_eq!(guarded.counts().deletes, 0);
}

// ---------------------------------------------------------------------------
// I3 — current and historical commits above generation one prove their exact
// immediate predecessor QHIS, bound QINT, base and chronology.
// ---------------------------------------------------------------------------

fn seed_generation_two_state(
    shard: LogicalShardId,
    predecessor_committed: CommittedGeneration,
    predecessor: &PublicationIntent,
    second: &PublicationIntent,
) -> Arc<FakeObjectStore> {
    let pointer = pointer_for(shard, &[predecessor_committed, second.committed().unwrap()]);
    let store = Arc::new(conditional_store());
    seed_pointer(store.as_ref(), shard, &pointer);
    seed_object(
        store.as_ref(),
        &intent_key_for(predecessor),
        &predecessor.encode().unwrap(),
    );
    seed_object(
        store.as_ref(),
        &intent_key_for(second),
        &second.encode().unwrap(),
    );
    seed_object(
        store.as_ref(),
        &history_key_for(shard, predecessor_committed),
        &history_for(shard, predecessor_committed).encode().unwrap(),
    );
    store
}

fn seed_legal_chain(shard: LogicalShardId, intents: &[PublicationIntent]) -> Arc<FakeObjectStore> {
    let pointer = pointer_for(shard, &chain_commits(intents));
    let store = Arc::new(conditional_store());
    seed_pointer(store.as_ref(), shard, &pointer);
    seed_intents(store.as_ref(), intents);
    seed_histories(store.as_ref(), shard, intents);
    store
}

#[derive(Clone, Copy, Debug)]
enum RequiredMetadataError {
    Missing,
    Corrupt,
    Inconsistent,
}

impl RequiredMetadataError {
    fn matches(self, error: &MetadataError) -> bool {
        match self {
            Self::Missing => matches!(error, MetadataError::MissingMetadata),
            Self::Corrupt => matches!(error, MetadataError::CorruptRecord),
            Self::Inconsistent => matches!(error, MetadataError::InconsistentAuthority),
        }
    }
}

/// Assert one generation-two current commit with contradictory predecessor
/// proof yields no confirmed observation, no committed/conflict reconciliation
/// outcome, no new QHIS record, zero guarded writes and byte-identical
/// `CURRENT`.
async fn assert_current_commit_predecessor_rejected(
    store: &Arc<FakeObjectStore>,
    shard: LogicalShardId,
    second: &PublicationIntent,
    expected: RequiredMetadataError,
) {
    let pointer_bytes = store
        .object(&pointer_key_for(shard))
        .expect("seeded CURRENT");
    let second_history = history_key_for(shard, second.committed().unwrap());
    assert_eq!(store.object(&second_history), None, "no QHIS is created");

    let guarded = GuardedStore::new(store.clone());
    let error = read_authority_observation(&guarded, shard, deadline())
        .await
        .expect_err("a contradictory predecessor cannot confirm CURRENT");
    assert!(
        expected.matches(&error),
        "unexpected observation outcome: {error:?}"
    );
    let counts = guarded.counts();
    assert_eq!(counts.creates, 0);
    assert_eq!(counts.puts, 0);
    assert_eq!(counts.swaps, 0);
    assert_eq!(counts.deletes, 0);
    assert_eq!(store.object(&second_history), None);
    assert_eq!(
        store.object(&pointer_key_for(shard)).unwrap(),
        pointer_bytes,
        "no path writes CURRENT"
    );

    let guarded = GuardedStore::new(store.clone());
    let error = reconcile_attempt(&guarded, second, deadline())
        .await
        .expect_err("reconciliation cannot confirm through a contradictory predecessor");
    assert!(
        expected.matches(&error),
        "unexpected reconciliation outcome: {error:?}"
    );
    let counts = guarded.counts();
    assert_eq!(counts.creates, 0);
    assert_eq!(counts.puts, 0);
    assert_eq!(counts.swaps, 0);
    assert_eq!(counts.deletes, 0);
    assert_eq!(store.object(&second_history), None);
    assert_eq!(
        store.object(&pointer_key_for(shard)).unwrap(),
        pointer_bytes
    );
}

#[tokio::test]
async fn metadata_t8_current_generation_two_requires_an_intact_predecessor() {
    let shard = shard();
    let first = Request::new(shard, 1, 0xb0).intent();
    let first_committed = first.committed().unwrap();
    let second = next_generation_intent(shard, 2, first_committed, 0xb1);
    let second_committed = second.committed().unwrap();

    // Positive control: the intact exact base confirms current and historical.
    let store = seed_generation_two_state(shard, first_committed, &first, &second);
    let observation = read_authority_observation(&store, shard, deadline())
        .await
        .expect("an intact predecessor confirms");
    assert_eq!(observation.pointer().committed(), Some(second_committed));
    assert_eq!(
        reconcile_attempt(&store, &second, deadline())
            .await
            .unwrap(),
        ReconcileOutcome::CommittedCurrent
    );
    assert_eq!(
        reconcile_attempt(&store, &first, deadline()).await.unwrap(),
        ReconcileOutcome::CommittedHistorical
    );
    assert_eq!(store.put_calls(), 0);
    assert_eq!(store.delete_calls(), 0);

    // Missing predecessor QHIS.
    let store = seed_generation_two_state(shard, first_committed, &first, &second);
    store
        .delete(&history_key_for(shard, first_committed))
        .await
        .unwrap();
    assert_current_commit_predecessor_rejected(
        &store,
        shard,
        &second,
        RequiredMetadataError::Missing,
    )
    .await;

    // Corrupt predecessor QHIS.
    let store = seed_generation_two_state(shard, first_committed, &first, &second);
    seed_object(
        store.as_ref(),
        &history_key_for(shard, first_committed),
        b"bad history",
    );
    assert_current_commit_predecessor_rejected(
        &store,
        shard,
        &second,
        RequiredMetadataError::Corrupt,
    )
    .await;

    // Missing bound predecessor QINT.
    let store = seed_generation_two_state(shard, first_committed, &first, &second);
    store.delete(&intent_key_for(&first)).await.unwrap();
    assert_current_commit_predecessor_rejected(
        &store,
        shard,
        &second,
        RequiredMetadataError::Missing,
    )
    .await;

    // Corrupt bound predecessor QINT.
    let store = seed_generation_two_state(shard, first_committed, &first, &second);
    seed_object(store.as_ref(), &intent_key_for(&first), b"bad intent");
    assert_current_commit_predecessor_rejected(
        &store,
        shard,
        &second,
        RequiredMetadataError::Corrupt,
    )
    .await;

    // A valid alternative QHIS/QINT pair whose manifest does not match the
    // successor's exact committed base.
    let alternative = Request::new(shard, 1, 0xb2)
        .manifest(b"alternate manifest")
        .intent();
    let alternative_committed = alternative.committed().unwrap();
    let store = seed_generation_two_state(shard, alternative_committed, &alternative, &second);
    assert_current_commit_predecessor_rejected(
        &store,
        shard,
        &second,
        RequiredMetadataError::Inconsistent,
    )
    .await;

    // A predecessor whose checked publication revision is after the successor's
    // expected revision.
    let late = Request::new(shard, 1, 0xb3).expected(5).intent();
    let late_committed = late.committed().unwrap();
    let second_late = next_generation_intent(shard, 2, late_committed, 0xb4);
    let store = seed_generation_two_state(shard, late_committed, &late, &second_late);
    assert_current_commit_predecessor_rejected(
        &store,
        shard,
        &second_late,
        RequiredMetadataError::Inconsistent,
    )
    .await;

    // A predecessor from a later recovery generation than the successor.
    let recovered = Request::new(shard, 1, 0xb5).recovery(2).intent();
    let recovered_committed = recovered.committed().unwrap();
    let second_recovered = next_generation_intent(shard, 2, recovered_committed, 0xb6);
    let store =
        seed_generation_two_state(shard, recovered_committed, &recovered, &second_recovered);
    assert_current_commit_predecessor_rejected(
        &store,
        shard,
        &second_recovered,
        RequiredMetadataError::Inconsistent,
    )
    .await;

    // A same-recovery predecessor owner with a higher epoch than the successor.
    let higher = Request::new(shard, 1, 0xb7).epoch(2).intent();
    let higher_committed = higher.committed().unwrap();
    let second_higher = next_generation_intent(shard, 2, higher_committed, 0xb8);
    let store = seed_generation_two_state(shard, higher_committed, &higher, &second_higher);
    assert_current_commit_predecessor_rejected(
        &store,
        shard,
        &second_higher,
        RequiredMetadataError::Inconsistent,
    )
    .await;

    // A same-recovery predecessor owner at the successor's epoch but a
    // different complete identity.
    let conflicting = Request::new(shard, 1, 0xb9).owner(2, 2).intent();
    let conflicting_committed = conflicting.committed().unwrap();
    let second_conflicting = next_generation_intent(shard, 2, conflicting_committed, 0xba);
    let store = seed_generation_two_state(
        shard,
        conflicting_committed,
        &conflicting,
        &second_conflicting,
    );
    assert_current_commit_predecessor_rejected(
        &store,
        shard,
        &second_conflicting,
        RequiredMetadataError::Inconsistent,
    )
    .await;
}

#[tokio::test]
async fn metadata_t8_historical_generation_two_requires_generation_one_proof() {
    let shard = shard();
    let intents = legal_chain(shard, 3, 0xc0);
    let first = intents[0].clone();
    let second = intents[1].clone();
    let third = intents[2].clone();
    let first_committed = first.committed().unwrap();
    let second_committed = second.committed().unwrap();
    let third_committed = third.committed().unwrap();
    let challenger = Request::new(shard, 2, 0xc5)
        .base(RemoteBaseGeneration::Committed(
            RemoteGeneration::new(1, first_committed.manifest()).unwrap(),
        ))
        .expected(3)
        .intent();
    assert_eq!(challenger.generation(), second.generation());
    assert_ne!(challenger.publication_id(), second.publication_id());
    assert_ne!(challenger.committed().unwrap(), second_committed);

    // Positive control: the legal three-generation chain observes and confirms
    // both the current third and the historical second generation.
    let store = seed_legal_chain(shard, &intents);
    let observation = read_authority_observation(&store, shard, deadline())
        .await
        .expect("the legal third generation observes");
    assert_eq!(observation.pointer().committed(), Some(third_committed));
    assert_eq!(
        reconcile_attempt(&store, &second, deadline())
            .await
            .unwrap(),
        ReconcileOutcome::CommittedHistorical
    );
    assert_eq!(
        reconcile_attempt(&store, &challenger, deadline())
            .await
            .unwrap(),
        ReconcileOutcome::Conflict {
            winner: second_committed
        }
    );
    assert_eq!(
        reconcile_attempt(&store, &third, deadline()).await.unwrap(),
        ReconcileOutcome::CommittedCurrent
    );

    // Break the generation-one QHIS: both generation-two historical branches
    // fail closed, while the generation-three current observation remains valid
    // because its own immediate predecessor is the intact second generation.
    let store = seed_legal_chain(shard, &intents);
    let pointer_bytes = store.object(&pointer_key_for(shard)).unwrap();
    store
        .delete(&history_key_for(shard, first_committed))
        .await
        .unwrap();
    for attempt in [&second, &challenger] {
        let guarded = GuardedStore::new(store.clone());
        let error = reconcile_attempt(&guarded, attempt, deadline())
            .await
            .expect_err("a missing generation-one QHIS cannot confirm generation two");
        assert!(
            matches!(error, MetadataError::MissingMetadata),
            "unexpected outcome: {error:?}"
        );
        let counts = guarded.counts();
        assert_eq!(counts.creates, 0);
        assert_eq!(counts.puts, 0);
        assert_eq!(counts.swaps, 0);
        assert_eq!(counts.deletes, 0);
        assert_eq!(
            store.object(&pointer_key_for(shard)).unwrap(),
            pointer_bytes
        );
    }
    assert_eq!(
        read_authority_observation(&store, shard, deadline())
            .await
            .expect("the legal third generation still observes")
            .pointer()
            .committed(),
        Some(third_committed)
    );
    assert_eq!(
        reconcile_attempt(&store, &third, deadline()).await.unwrap(),
        ReconcileOutcome::CommittedCurrent
    );

    // Break the generation-one bound QINT instead: the same historical branches
    // fail closed and the generation-three current proof is unaffected.
    let store = seed_legal_chain(shard, &intents);
    let pointer_bytes = store.object(&pointer_key_for(shard)).unwrap();
    store.delete(&intent_key_for(&first)).await.unwrap();
    for attempt in [&second, &challenger] {
        let guarded = GuardedStore::new(store.clone());
        let error = reconcile_attempt(&guarded, attempt, deadline())
            .await
            .expect_err("a missing generation-one QINT cannot confirm generation two");
        assert!(
            matches!(error, MetadataError::MissingMetadata),
            "unexpected outcome: {error:?}"
        );
        let counts = guarded.counts();
        assert_eq!(counts.creates, 0);
        assert_eq!(counts.puts, 0);
        assert_eq!(counts.swaps, 0);
        assert_eq!(counts.deletes, 0);
        assert_eq!(
            store.object(&pointer_key_for(shard)).unwrap(),
            pointer_bytes
        );
    }
    assert_eq!(
        reconcile_attempt(&store, &third, deadline()).await.unwrap(),
        ReconcileOutcome::CommittedCurrent
    );

    // A corrupt generation-one QHIS and a corrupt generation-one QINT are
    // respectively `CorruptRecord` for both historical branches.
    let store = seed_legal_chain(shard, &intents);
    store
        .delete(&history_key_for(shard, first_committed))
        .await
        .unwrap();
    seed_object(
        store.as_ref(),
        &history_key_for(shard, first_committed),
        b"bad history",
    );
    for attempt in [&second, &challenger] {
        assert!(matches!(
            reconcile_attempt(&store, attempt, deadline()).await,
            Err(MetadataError::CorruptRecord)
        ));
    }
    let store = seed_legal_chain(shard, &intents);
    seed_object(store.as_ref(), &intent_key_for(&first), b"bad intent");
    for attempt in [&second, &challenger] {
        assert!(matches!(
            reconcile_attempt(&store, attempt, deadline()).await,
            Err(MetadataError::CorruptRecord)
        ));
    }
    assert_eq!(store.put_calls(), 0);
    assert_eq!(store.delete_calls(), 0);
    // The original chain still has byte-identical CURRENT after the corruption
    // cases; only fixture setup wrote it.
    assert_eq!(
        store.object(&pointer_key_for(shard)).unwrap(),
        pointer_bytes
    );
}

#[tokio::test]
async fn metadata_t8_different_history_winner_conflicts() {
    let shard = shard();
    let winner = Request::new(shard, 1, 0x77).intent();
    let winner_committed = winner.committed().unwrap();
    let attempt = Request::new(shard, 1, 0x78).intent();
    let second = Request::new(shard, 2, 0x79)
        .base(RemoteBaseGeneration::Committed(remote_generation(
            1,
            b"manifest-1",
        )))
        .expected(3)
        .intent();
    let pointer = pointer_for(shard, &[winner_committed, second.committed().unwrap()]);
    let store = Arc::new(conditional_store());
    seed_pointer(&store, shard, &pointer);
    seed_object(&store, &intent_key_for(&second), &second.encode().unwrap());
    seed_object(&store, &intent_key_for(&winner), &winner.encode().unwrap());
    seed_object(
        &store,
        &history_key_for(shard, winner_committed),
        &history_for(shard, winner_committed).encode().unwrap(),
    );
    let outcome = reconcile_attempt(&store, &attempt, deadline())
        .await
        .expect("reconcile");
    assert_eq!(
        outcome,
        ReconcileOutcome::Conflict {
            winner: winner_committed
        }
    );
}

/// Build the legal three-generation fixture used by the historical chronology
/// regressions: `CURRENT` revision 5 under recovery generation 1, an exact
/// first-generation QHIS whose winner is the supplied impossible intent, its
/// canonical QINT, and legal second- and third-generation intents/history. The
/// intact second generation is the immediate predecessor of the current third,
/// so the current observation stays valid and the impossible first generation
/// is exercised only through the historical winner verifier.
fn impossible_chronology_state(
    winner: &PublicationIntent,
) -> (Arc<FakeObjectStore>, CommittedGeneration) {
    let shard = winner.shard();
    let winner_committed = winner.committed().unwrap();
    let second = next_generation_intent(shard, 2, winner_committed, 0x8a);
    let second_committed = second.committed().unwrap();
    let third = next_generation_intent(shard, 3, second_committed, 0x8f);
    let third_committed = third.committed().unwrap();
    let pointer = pointer_for(
        shard,
        &[winner_committed, second_committed, third_committed],
    );
    assert_eq!(pointer.revision().get(), 5, "CURRENT revision 5 fixture");
    assert_eq!(
        pointer.recovery_generation().get(),
        1,
        "CURRENT recovery generation 1 fixture"
    );
    let winner_bytes = winner.encode().unwrap();
    assert_eq!(winner_bytes, oracle_intent_bytes(winner));
    let history = history_for(shard, winner_committed);
    let history_bytes = history.encode().unwrap();
    assert_eq!(history_bytes, oracle_history_bytes(&history));
    let store = Arc::new(conditional_store());
    seed_pointer(store.as_ref(), shard, &pointer);
    seed_object(
        store.as_ref(),
        &intent_key_for(&second),
        &second.encode().unwrap(),
    );
    seed_object(
        store.as_ref(),
        &intent_key_for(&third),
        &third.encode().unwrap(),
    );
    seed_object(store.as_ref(), &intent_key_for(winner), &winner_bytes);
    seed_object(
        store.as_ref(),
        &history_key_for(shard, winner_committed),
        &history_bytes,
    );
    seed_object(
        store.as_ref(),
        &history_key_for(shard, second_committed),
        &history_for(shard, second_committed).encode().unwrap(),
    );
    (store, winner_committed)
}

/// Reconcile both the exact winning attempt and an absent-intent challenger
/// with a different publication identity for the same target generation. The
/// impossible chronology must fail closed before either historical outcome and
/// without any production mutation, while the legal current third generation is
/// independently observable. This ensures the new current-generation
/// predecessor read is not mistaken for execution of the historical winner
/// verifier.
async fn assert_impossible_winner_chronology(
    winner: &PublicationIntent,
    challenger: &PublicationIntent,
) {
    let shard = winner.shard();
    assert_eq!(challenger.shard(), shard);
    assert_eq!(challenger.generation(), winner.generation());
    assert_ne!(challenger.publication_id(), winner.publication_id());
    let (store, winner_committed) = impossible_chronology_state(winner);
    let pointer_bytes = store.object(&pointer_key_for(shard)).unwrap();
    let pointer = PublicationPointer::decode(&pointer_bytes, shard).unwrap();
    assert_eq!(
        pointer
            .committed()
            .map(|current| current.generation().get()),
        Some(3),
        "CURRENT selects the legal third generation"
    );
    assert_eq!(pointer.revision().get(), 5);
    assert_eq!(
        PublicationHistory::decode(
            &store
                .object(&history_key_for(shard, winner_committed))
                .unwrap(),
            shard,
        )
        .unwrap()
        .committed(),
        winner_committed
    );
    // The current third generation has an intact second-generation predecessor,
    // so an observation failure cannot explain the errors below.
    let observation = read_authority_observation(&store, shard, deadline())
        .await
        .expect("the legal third generation observes");
    assert_eq!(
        observation
            .pointer()
            .committed()
            .map(|current| current.generation().get()),
        Some(3)
    );
    // The challenger has no stored intent record, so its reconciliation can
    // only fail through the historical winner-intent read.
    assert_eq!(store.object(&intent_key_for(challenger)), None);
    for attempt in [winner, challenger] {
        let guarded = GuardedStore::new(store.clone());
        let error = reconcile_attempt(&guarded, attempt, deadline())
            .await
            .expect_err("an impossible historical chronology cannot confirm");
        assert!(
            matches!(error, MetadataError::InconsistentAuthority),
            "unexpected outcome: {error:?}"
        );
        let counts = guarded.counts();
        assert_eq!(counts.creates, 0);
        assert_eq!(counts.puts, 0);
        assert_eq!(counts.swaps, 0);
        assert_eq!(counts.deletes, 0);
        assert_eq!(
            store.object(&pointer_key_for(shard)).unwrap(),
            pointer_bytes,
            "reconciliation never writes CURRENT"
        );
    }
}

#[tokio::test]
async fn metadata_t8_impossible_historical_chronology_fails_closed() {
    let shard = shard();
    let challenger = Request::new(shard, 1, 0x8b).intent();

    // A canonical QINT/QHIS pair whose checked publication revision equals the
    // observed CURRENT revision. A third generation exists, so this first
    // generation winner cannot have been committed strictly before CURRENT.
    let equal_revision = Request::new(shard, 1, 0x8c).expected(4).intent();
    assert_eq!(
        equal_revision
            .expected_revision()
            .checked_next()
            .unwrap()
            .get(),
        5,
        "the winner's checked publication revision equals CURRENT"
    );
    assert_impossible_winner_chronology(&equal_revision, &challenger).await;

    // A canonical winner whose recovery generation is later than CURRENT's.
    let later_recovery = Request::new(shard, 1, 0x8d).recovery(2).intent();
    assert_eq!(later_recovery.recovery_generation().get(), 2);
    assert_impossible_winner_chronology(&later_recovery, &challenger).await;

    // A checked revision overflow is not a legal publication revision.
    let overflow = Request::new(shard, 1, 0x8e).expected(u64::MAX).intent();
    assert_impossible_winner_chronology(&overflow, &challenger).await;
}

enum HistoryMutation {
    DeleteHistory,
    CorruptHistory,
    DeleteIntent,
    CorruptIntent,
    ForeignIntent,
}

async fn historical_state_error(
    attempt: &PublicationIntent,
    target: &PublicationIntent,
    mutation: HistoryMutation,
) -> MetadataError {
    let shard = attempt.shard();
    let target_committed = target.committed().unwrap();
    let second = next_generation_intent(shard, 2, target_committed, 0x7a);
    let second_committed = second.committed().unwrap();
    let third = next_generation_intent(shard, 3, second_committed, 0x8f);
    let third_committed = third.committed().unwrap();
    let pointer = pointer_for(
        shard,
        &[target_committed, second_committed, third_committed],
    );
    let store = Arc::new(conditional_store());
    seed_pointer(store.as_ref(), shard, &pointer);
    seed_object(
        store.as_ref(),
        &intent_key_for(&second),
        &second.encode().unwrap(),
    );
    seed_object(
        store.as_ref(),
        &intent_key_for(&third),
        &third.encode().unwrap(),
    );
    seed_object(
        store.as_ref(),
        &intent_key_for(target),
        &target.encode().unwrap(),
    );
    seed_object(
        store.as_ref(),
        &history_key_for(shard, target_committed),
        &history_for(shard, target_committed).encode().unwrap(),
    );
    seed_object(
        store.as_ref(),
        &history_key_for(shard, second_committed),
        &history_for(shard, second_committed).encode().unwrap(),
    );
    match mutation {
        HistoryMutation::DeleteHistory => {
            store
                .delete(&history_key_for(shard, target_committed))
                .await
                .unwrap();
        }
        HistoryMutation::CorruptHistory => {
            seed_object(
                store.as_ref(),
                &history_key_for(shard, target_committed),
                b"bad history",
            );
        }
        HistoryMutation::DeleteIntent => {
            store.delete(&intent_key_for(target)).await.unwrap();
        }
        HistoryMutation::CorruptIntent => {
            seed_object(store.as_ref(), &intent_key_for(target), b"bad intent");
        }
        HistoryMutation::ForeignIntent => {
            let other = Request::new(shard, 1, 0x7c).intent();
            seed_object(
                store.as_ref(),
                &intent_key_for(target),
                &other.encode().unwrap(),
            );
        }
    }
    let guarded = GuardedStore::new(store.clone());
    let result = reconcile_attempt(&guarded, attempt, deadline()).await;
    assert_eq!(guarded.counts().creates, 0);
    assert_eq!(guarded.counts().swaps, 0);
    assert_eq!(guarded.counts().puts, 0);
    assert_eq!(guarded.counts().deletes, 0);
    result.expect_err("required history metadata must fail closed")
}

#[tokio::test]
async fn metadata_t8_missing_or_corrupt_history_and_winner_intent_fail_closed() {
    let shard = shard();
    let target = Request::new(shard, 1, 0x7b).intent();
    let attempt = target.clone();

    let error = historical_state_error(&attempt, &target, HistoryMutation::DeleteHistory).await;
    assert!(matches!(error, MetadataError::MissingMetadata));

    let error = historical_state_error(&attempt, &target, HistoryMutation::CorruptHistory).await;
    assert!(matches!(error, MetadataError::CorruptRecord));

    let error = historical_state_error(&attempt, &target, HistoryMutation::DeleteIntent).await;
    assert!(matches!(error, MetadataError::MissingMetadata));

    let error = historical_state_error(&attempt, &target, HistoryMutation::CorruptIntent).await;
    assert!(matches!(error, MetadataError::CorruptRecord));

    // A different valid record under the original scoped key is detected
    // before any history read as an identity conflict.
    let error = historical_state_error(&attempt, &target, HistoryMutation::ForeignIntent).await;
    assert!(matches!(error, MetadataError::IdentityConflict));
}

#[tokio::test]
async fn metadata_t8_history_winner_intent_must_bind_the_winner_descriptor() {
    let shard = shard();
    let winner = Request::new(shard, 1, 0x7d).intent();
    let winner_committed = winner.committed().unwrap();
    let attempt = Request::new(shard, 1, 0x7e).intent();
    let second = next_generation_intent(shard, 2, winner_committed, 0x7f);
    let second_committed = second.committed().unwrap();
    let third = next_generation_intent(shard, 3, second_committed, 0x80);
    let third_committed = third.committed().unwrap();
    let pointer = pointer_for(
        shard,
        &[winner_committed, second_committed, third_committed],
    );
    let pointer_bytes = pointer.encode().unwrap();
    let store = Arc::new(conditional_store());
    seed_pointer(store.as_ref(), shard, &pointer);
    seed_object(
        store.as_ref(),
        &intent_key_for(&second),
        &second.encode().unwrap(),
    );
    seed_object(
        store.as_ref(),
        &intent_key_for(&third),
        &third.encode().unwrap(),
    );
    seed_object(
        store.as_ref(),
        &history_key_for(shard, winner_committed),
        &history_for(shard, winner_committed).encode().unwrap(),
    );
    seed_object(
        store.as_ref(),
        &history_key_for(shard, second_committed),
        &history_for(shard, second_committed).encode().unwrap(),
    );
    // The current third generation observes because its immediate predecessor is
    // the intact second generation; the foreign record only corrupts the
    // historical winner-intent binding for the first generation.
    read_authority_observation(&store, shard, deadline())
        .await
        .expect("the legal third generation observes");
    let foreign = Request::new(shard, 1, 0x81).intent();
    seed_object(
        store.as_ref(),
        &intent_key_for(&winner),
        &foreign.encode().unwrap(),
    );
    let guarded = GuardedStore::new(store.clone());
    assert!(matches!(
        reconcile_attempt(&guarded, &attempt, deadline()).await,
        Err(MetadataError::InconsistentAuthority)
    ));
    let counts = guarded.counts();
    assert_eq!(counts.creates, 0);
    assert_eq!(counts.puts, 0);
    assert_eq!(counts.swaps, 0);
    assert_eq!(counts.deletes, 0);
    assert_eq!(
        store.object(&pointer_key_for(shard)).unwrap(),
        pointer_bytes
    );
}

#[tokio::test]
async fn metadata_t9_below_target_requires_fencing_revision() {
    let shard = shard();
    let first = Request::new(shard, 1, 0x81).intent();
    let first_committed = first.committed().unwrap();

    // Each attempt sees only its own exact staged intent: a staged candidate is
    // never publication evidence in any revision regime.
    let staged_state = |attempt: &PublicationIntent| {
        let store = Arc::new(conditional_store());
        let pointer = pointer_for(shard, &[first_committed]);
        seed_pointer(&store, shard, &pointer);
        seed_object(&store, &intent_key_for(&first), &first.encode().unwrap());
        seed_object(&store, &intent_key_for(attempt), &attempt.encode().unwrap());
        store
    };

    // Equal revision: the original submission may still be in flight.
    let equal = Request::new(shard, 2, 0x82)
        .base(RemoteBaseGeneration::Committed(remote_generation(
            1,
            b"manifest-1",
        )))
        .expected(3)
        .intent();
    assert_eq!(
        reconcile_attempt(&staged_state(&equal), &equal, deadline())
            .await
            .unwrap(),
        ReconcileOutcome::OutcomeUnknown
    );

    // A strictly greater authoritative revision fences the original token.
    let fenced = Request::new(shard, 2, 0x82)
        .base(RemoteBaseGeneration::Committed(remote_generation(
            1,
            b"manifest-1",
        )))
        .expected(2)
        .intent();
    assert_eq!(
        reconcile_attempt(&staged_state(&fenced), &fenced, deadline())
            .await
            .unwrap(),
        ReconcileOutcome::Rejected
    );

    // A lower observed revision than the original expected revision is not a
    // possible outcome of a well-formed attempt.
    let impossible = Request::new(shard, 2, 0x82)
        .base(RemoteBaseGeneration::Committed(remote_generation(
            1,
            b"manifest-1",
        )))
        .expected(4)
        .intent();
    assert!(matches!(
        reconcile_attempt(&staged_state(&impossible), &impossible, deadline()).await,
        Err(MetadataError::InconsistentAuthority)
    ));
}

#[tokio::test]
async fn metadata_t9_later_owner_or_recovery_revision_proves_rejection() {
    let shard = shard();
    let first = Request::new(shard, 1, 0x83).intent();
    let first_committed = first.committed().unwrap();
    let target = Request::new(shard, 2, 0x84)
        .base(RemoteBaseGeneration::Committed(remote_generation(
            1,
            b"manifest-1",
        )))
        .expected(3)
        .intent();

    // A higher owner epoch for the same generation is a later authoritative
    // revision, so the fenced original token proves nonapplication.
    let store = Arc::new(conditional_store());
    let pointer = pointer_with_higher_owner(shard, &[first_committed]);
    seed_pointer(&store, shard, &pointer);
    seed_object(&store, &intent_key_for(&first), &first.encode().unwrap());
    assert_eq!(
        reconcile_attempt(&store, &target, deadline())
            .await
            .unwrap(),
        ReconcileOutcome::Rejected
    );

    // A recovery barrier and its successor owner also advance the revision
    // while the committed generation stays below the target.
    let store = Arc::new(conditional_store());
    let pointer = pointer_after_recovery(shard, &[first_committed]);
    seed_pointer(&store, shard, &pointer);
    seed_object(&store, &intent_key_for(&first), &first.encode().unwrap());
    let recovery_target = Request::new(shard, 2, 0x84)
        .base(RemoteBaseGeneration::Committed(remote_generation(
            1,
            b"manifest-1",
        )))
        .expected(4)
        .recovery(2)
        .intent();
    assert_eq!(
        reconcile_attempt(&store, &recovery_target, deadline())
            .await
            .unwrap(),
        ReconcileOutcome::Rejected
    );

    // A state whose recovery generation or owner epoch moved backwards is
    // inconsistent, not rejected.
    let store = Arc::new(conditional_store());
    let pointer = pointer_for(shard, &[first_committed]);
    seed_pointer(&store, shard, &pointer);
    seed_object(&store, &intent_key_for(&first), &first.encode().unwrap());
    let future_recovery = Request::new(shard, 2, 0x84)
        .base(RemoteBaseGeneration::Committed(remote_generation(
            1,
            b"manifest-1",
        )))
        .expected(2)
        .recovery(2)
        .intent();
    assert!(matches!(
        reconcile_attempt(&store, &future_recovery, deadline()).await,
        Err(MetadataError::InconsistentAuthority)
    ));
    let higher_epoch = Request::new(shard, 2, 0x84)
        .base(RemoteBaseGeneration::Committed(remote_generation(
            1,
            b"manifest-1",
        )))
        .expected(2)
        .epoch(2)
        .intent();
    assert!(matches!(
        reconcile_attempt(&store, &higher_epoch, deadline()).await,
        Err(MetadataError::InconsistentAuthority)
    ));
}

#[tokio::test]
async fn metadata_t9_empty_committed_generation_states() {
    let shard = shard();

    // Initial pointer and equal revision: unknown, not rejected.
    let store = Arc::new(conditional_store());
    seed_pointer(&store, shard, &PublicationPointer::initial(shard));
    let attempt = Request::new(shard, 1, 0x85).expected(1).intent();
    assert_eq!(
        reconcile_attempt(&store, &attempt, deadline())
            .await
            .unwrap(),
        ReconcileOutcome::OutcomeUnknown
    );

    // An owner-installed but uncommitted pointer with a greater revision
    // definitively fences the original first-publication token.
    let store = Arc::new(conditional_store());
    seed_pointer(&store, shard, &pointer_with_owner_only(shard));
    let attempt = Request::new(shard, 1, 0x85).expected(1).intent();
    assert_eq!(
        reconcile_attempt(&store, &attempt, deadline())
            .await
            .unwrap(),
        ReconcileOutcome::Rejected
    );

    // Missing CURRENT is an authority failure, never a state.
    let store = Arc::new(conditional_store());
    assert!(matches!(
        reconcile_attempt(&store, &attempt, deadline()).await,
        Err(MetadataError::MissingAuthority)
    ));
}

#[tokio::test]
async fn metadata_t9_later_conflict_signal_does_not_change_a_prior_unknown() {
    // The earlier attempt was unknown at an unchanged revision. A later
    // competing winner at the same generation is evaluated independently; it
    // never retroactively confirms the original attempt.
    let shard = shard();
    let attempt = Request::new(shard, 1, 0x86).intent();
    let store = Arc::new(conditional_store());
    seed_pointer(&store, shard, &pointer_with_owner_only(shard));
    let unknown = Request::new(shard, 1, 0x86).expected(2).intent();
    assert_eq!(
        reconcile_attempt(&store, &unknown, deadline())
            .await
            .unwrap(),
        ReconcileOutcome::OutcomeUnknown
    );

    let winner = Request::new(shard, 1, 0x87).intent();
    let winner_committed = winner.committed().unwrap();
    let pointer = pointer_for(shard, &[winner_committed]);
    seed_pointer(&store, shard, &pointer);
    seed_object(&store, &intent_key_for(&winner), &winner.encode().unwrap());
    assert_eq!(
        reconcile_attempt(&store, &attempt, deadline())
            .await
            .unwrap(),
        ReconcileOutcome::Conflict {
            winner: winner_committed
        }
    );
}

// ---------------------------------------------------------------------------
// Provider-failure mapping and public field/error surface.
// ---------------------------------------------------------------------------

#[test]
fn metadata_errors_display_and_source_are_safe() {
    let plain = [
        MetadataError::InvalidInput,
        MetadataError::UnsupportedFormat,
        MetadataError::RecordTooLarge,
        MetadataError::CorruptRecord,
        MetadataError::WrongShard,
        MetadataError::IdentityConflict,
        MetadataError::MissingAuthority,
        MetadataError::MissingMetadata,
        MetadataError::InconsistentAuthority,
        MetadataError::UnsupportedStore,
        MetadataError::Deadline,
        MetadataError::OutcomeUnknown(None),
    ];
    for error in plain {
        assert!(!error.to_string().is_empty());
        assert!(std::error::Error::source(&error).is_none());
    }
    let rejected = MetadataError::Rejected(ObjectStoreError::Timeout);
    assert!(rejected.to_string().contains("rejected"));
    assert!(std::error::Error::source(&rejected).is_some());
    let unavailable = MetadataError::Unavailable(ObjectStoreError::Transient {
        detail: "network".to_owned(),
    });
    assert!(unavailable.to_string().contains("unavailable"));
    assert!(std::error::Error::source(&unavailable).is_some());
    let unknown = MetadataError::OutcomeUnknown(Some(ObjectStoreError::Timeout));
    assert!(unknown.to_string().contains("unknown"));
    assert!(std::error::Error::source(&unknown).is_some());
}

#[test]
fn metadata_public_accessors_are_complete() {
    let shard = shard();
    let request = Request::new(shard, 1, 0x92);
    let intent = request.intent();
    let attempt = intent.attempt();
    assert_eq!(attempt.shard(), shard);
    assert_eq!(attempt.recovery_generation(), recovery(1));
    assert_eq!(attempt.grant_id(), grant(1, 1));
    assert_eq!(attempt.expected_revision(), revision(2));
    assert_eq!(attempt.base(), &RemoteBaseGeneration::Empty);
    assert_eq!(attempt.candidate().generation(), 1);
    assert_eq!(attempt.generation(), 1);
    assert_eq!(attempt.publication_id(), publication(0x92));
    assert_eq!(intent.attempt(), attempt);
    assert_eq!(intent.owner(), owner());
    assert_eq!(intent.shard(), shard);
    assert_eq!(intent.grant_id(), grant(1, 1));
    assert_eq!(intent.recovery_generation(), recovery(1));
    assert_eq!(intent.expected_revision(), revision(2));
    assert_eq!(intent.base(), &RemoteBaseGeneration::Empty);
    assert_eq!(intent.candidate().generation(), 1);
    assert_eq!(intent.generation(), 1);
    assert_eq!(intent.publication_id(), publication(0x92));
    assert_eq!(
        intent.intent_descriptor().unwrap(),
        ContentDescriptor::of(&intent.encode().unwrap())
    );
    let committed = intent.committed().unwrap();
    let history = history_for(shard, committed);
    assert_eq!(history.shard(), shard);
    assert_eq!(history.committed(), committed);
    assert_eq!(history.generation(), committed.generation());
    assert_eq!(history.manifest(), committed.manifest());
    assert_eq!(history.publication_id(), committed.publication_id());
    assert_eq!(history.intent(), committed.intent());
}

async fn observation_failure(
    seed: impl FnOnce(&FakeObjectStore),
    fault: impl FnOnce(&Arc<FakeObjectStore>, &GuardedStore),
) -> MetadataError {
    let store = Arc::new(conditional_store());
    seed(&store);
    let guarded = GuardedStore::new(store.clone());
    fault(&store, &guarded);
    read_authority_observation(&guarded, shard(), deadline())
        .await
        .expect_err("observation must fail")
}

#[tokio::test]
async fn metadata_observation_maps_provider_failures() {
    let shard = shard();
    let intent = Request::new(shard, 1, 0x93).intent();
    let committed = intent.committed().unwrap();
    let pointer = pointer_for(shard, &[committed]);

    // Missing CURRENT is an authority failure.
    assert!(matches!(
        read_authority_observation(&conditional_store(), shard, deadline()).await,
        Err(MetadataError::MissingAuthority)
    ));

    let error = observation_failure(
        |_| {},
        |store, _| {
            store.set_conditional_read_fault(FaultKind::Timeout);
        },
    )
    .await;
    assert!(matches!(error, MetadataError::Deadline));

    let error = observation_failure(
        |_| {},
        |store, _| {
            store.set_conditional_read_fault(FaultKind::UnsupportedConditional);
        },
    )
    .await;
    assert!(matches!(error, MetadataError::UnsupportedStore));

    let error = observation_failure(
        |store| seed_pointer(store, shard, &PublicationPointer::initial(shard)),
        |store, _| {
            store.set_conditional_read_fault(FaultKind::CorruptRead);
        },
    )
    .await;
    assert!(matches!(error, MetadataError::CorruptRecord));

    // An oversized CURRENT is rejected by the bounded read.
    let error = observation_failure(
        |store| {
            seed_object(
                store,
                &pointer_key_for(shard),
                &vec![0u8; RECORD_LIMIT as usize + 1],
            );
        },
        |_, _| {},
    )
    .await;
    assert!(matches!(error, MetadataError::RecordTooLarge));

    // Committed-intent read failures stay typed and never confirm.
    let error = observation_failure(
        |store| seed_pointer(store, shard, &pointer),
        |store, _| store.set_get_fault(FaultKind::Timeout),
    )
    .await;
    assert!(matches!(error, MetadataError::Deadline));
    let error = observation_failure(
        |store| seed_pointer(store, shard, &pointer),
        |store, _| store.set_get_fault(FaultKind::ReadInterrupt),
    )
    .await;
    assert!(matches!(error, MetadataError::Unavailable(_)));
    let error = observation_failure(
        |store| {
            seed_pointer(store, shard, &pointer);
            seed_object(
                store,
                &intent_key_for(&intent),
                &vec![0u8; RECORD_LIMIT as usize + 1],
            );
        },
        |_, _| {},
    )
    .await;
    assert!(matches!(error, MetadataError::RecordTooLarge));
    let error = observation_failure(
        |store| {
            seed_pointer(store, shard, &pointer);
            seed_object(store, &intent_key_for(&intent), &intent.encode().unwrap());
        },
        |_, guarded| guarded.fail_get_at(1, FakeGet::Unsupported),
    )
    .await;
    assert!(matches!(error, MetadataError::UnsupportedStore));
}

#[tokio::test]
async fn metadata_confirmation_maps_provider_read_failures() {
    let shard = shard();
    let intent = Request::new(shard, 1, 0x94).intent();

    // A timed-out confirmation read after a possible submission stays unknown.
    let store = Arc::new(conditional_store());
    store.set_conditional_write_fault(FaultKind::AfterCommitBeforeAck);
    store.set_get_fault(FaultKind::Timeout);
    let guarded = GuardedStore::new(store.clone());
    assert!(matches!(
        create_or_confirm_intent(&guarded, &intent, deadline()).await,
        Err(MetadataError::OutcomeUnknown(_))
    ));

    // A stored object above the approved record cap fails closed.
    let store = Arc::new(conditional_store());
    seed_object(
        &store,
        &intent_key_for(&intent),
        &vec![7u8; RECORD_LIMIT as usize + 1],
    );
    let guarded = GuardedStore::new(store);
    assert!(matches!(
        create_or_confirm_intent(&guarded, &intent, deadline()).await,
        Err(MetadataError::RecordTooLarge)
    ));

    // An adapter that cannot serve the confirmation read is unsupported.
    let store = Arc::new(conditional_store());
    let guarded = GuardedStore::new(store);
    guarded.fail_get_at(1, FakeGet::Unsupported);
    assert!(matches!(
        create_or_confirm_intent(&guarded, &intent, deadline()).await,
        Err(MetadataError::UnsupportedStore)
    ));
}

#[tokio::test]
async fn metadata_reconcile_maps_optional_and_required_read_failures() {
    let shard = shard();
    let first = Request::new(shard, 1, 0x95).intent();
    let first_committed = first.committed().unwrap();
    let second = Request::new(shard, 2, 0x96)
        .base(RemoteBaseGeneration::Committed(remote_generation(
            1,
            b"manifest-1",
        )))
        .expected(3)
        .intent();

    // An oversized staged intent at the original scoped key fails closed.
    let store = Arc::new(conditional_store());
    seed_pointer(&store, shard, &pointer_with_owner_only(shard));
    seed_object(
        &store,
        &intent_key_for(&first),
        &vec![0u8; RECORD_LIMIT as usize + 1],
    );
    assert!(matches!(
        reconcile_attempt(&store, &first, deadline()).await,
        Err(MetadataError::RecordTooLarge)
    ));

    // A timed-out original intent read is a deadline, not an unknown outcome.
    let store = Arc::new(conditional_store());
    seed_pointer(&store, shard, &pointer_with_owner_only(shard));
    store.set_get_fault(FaultKind::Timeout);
    assert!(matches!(
        reconcile_attempt(&store, &first, deadline()).await,
        Err(MetadataError::Deadline)
    ));

    // A required history read interrupt in the historical path is an
    // unavailable authority failure. Read order: current intent (1), the
    // current commit's predecessor history (2) and bound QINT (3), the original
    // intent (4), the target history in the historical branch (5), and the
    // winning intent (6).
    let pointer = pointer_for(shard, &[first_committed, second.committed().unwrap()]);
    let store = Arc::new(conditional_store());
    seed_pointer(&store, shard, &pointer);
    seed_object(&store, &intent_key_for(&second), &second.encode().unwrap());
    seed_object(&store, &intent_key_for(&first), &first.encode().unwrap());
    seed_object(
        &store,
        &history_key_for(shard, first_committed),
        &history_for(shard, first_committed).encode().unwrap(),
    );
    let guarded = GuardedStore::new(store.clone());
    guarded.fail_get_at(5, FakeGet::Interrupt);
    assert!(matches!(
        reconcile_attempt(&guarded, &first, deadline()).await,
        Err(MetadataError::Unavailable(_))
    ));
    assert_eq!(
        store.object(&pointer_key_for(shard)).unwrap(),
        pointer.encode().unwrap()
    );
    assert_eq!(guarded.counts().creates, 0);
    assert_eq!(guarded.counts().puts, 0);
    assert_eq!(guarded.counts().swaps, 0);
    assert_eq!(guarded.counts().deletes, 0);

    // The new current-commit predecessor history read maps an interrupt to the
    // same unavailable authority failure.
    let guarded = GuardedStore::new(store.clone());
    guarded.fail_get_at(2, FakeGet::Interrupt);
    assert!(matches!(
        read_authority_observation(&guarded, shard, deadline()).await,
        Err(MetadataError::Unavailable(_))
    ));
}

// ---------------------------------------------------------------------------
// API preservation: no node-facing durable acknowledgment surface.
// ---------------------------------------------------------------------------

#[test]
fn metadata_api_observation_has_read_only_accessors() {
    // The type exists, exposes only read-only pointer/version accessors and has
    // no public constructor: the only production construction path is the
    // bounded observation function.
    fn assert_accessors(observation: &AuthorityObservation) {
        let _: LogicalShardId = observation.shard();
        let _: &PublicationPointer = observation.pointer();
        let _: &ObjectVersion = observation.version();
    }
    let _ = assert_accessors;
    let keys = [
        intent_key(shard(), generation(1), publication(1)).unwrap(),
        history_key(shard(), generation(1)).unwrap(),
    ];
    for key in keys {
        assert!(key.as_str().starts_with("quervant/v1/clusters/"));
    }
}
