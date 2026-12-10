//! D04-G1 real-boundary acceptance: durable publication metadata on RustFS.
//!
//! These tests are `#[ignore]`d by default and selected only by
//! `bash tests/rustfs/run-d04.sh` (`--metadata-smoke` for the focused positive
//! case). Each case provisions a fresh owned bucket and a scoped Authority
//! principal, creates the exact immutable QINT/QHIS records through the
//! production helpers and observes the results with independent root
//! credentials. Root credentials are test-only for provisioning, deliberate
//! pointer/history seeding and corruption, independent bytes/ETag reads and
//! owned cleanup; the production helpers receive only the scoped Authority
//! `S3ObjectStore`.
//!
//! Seeded `CURRENT` values are test state setup built with the existing public
//! pure transitions. They are **not** G1 production publication: no G1 path
//! writes, replaces or deletes `CURRENT`.

#![allow(dead_code)]

mod support;

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Duration;

use quervant_core::remote::{RemoteBaseGeneration, RemoteGeneration};
use quervant_distributed::catalog::{ClusterId, IndexId, LogicalShardId, RoutingTopology};
use quervant_distributed::control::{Incarnation, NodeId};
use quervant_distributed::publication::{
    CommittedGeneration, CommittedGenerationId, GrantId, InstalledOwner, OwnerEpoch,
    PointerRevision, PublicationHistory, PublicationId, PublicationIntent, PublicationPointer,
    PublishAttempt, ReconcileOutcome, RecoveryGeneration, Transition, create_or_confirm_intent,
    history_key, intent_key, pointer_key, preserve_current_history, read_authority_observation,
    reconcile_attempt,
};
use quervant_objectstore::{
    ByteRange, ConditionalObjectStore, ConditionalWriteError, ContentDescriptor, ObjectKey,
    ObjectMetadata, ObjectStore, ObjectStoreError, PutOutcome, PutPrecondition, S3ObjectStore,
    TransferLimits, VersionedObject,
};
use tokio::time::Instant;

use support::publication::PublicationFixture;

const CID_BYTES: [u8; 16] = [0x21; 16];
const INDEX_ID: u64 = 1;

fn cid() -> ClusterId {
    ClusterId::from_bytes(CID_BYTES).unwrap()
}

fn index() -> IndexId {
    IndexId::new(INDEX_ID).unwrap()
}

fn shard(ordinal: u32) -> LogicalShardId {
    RoutingTopology::new(2)
        .unwrap()
        .shard(cid(), index(), ordinal)
        .unwrap()
}

fn deadline() -> Instant {
    Instant::now() + Duration::from_secs(60)
}

fn recovery(value: u64) -> RecoveryGeneration {
    RecoveryGeneration::new(value).unwrap()
}

fn epoch(value: u64) -> OwnerEpoch {
    OwnerEpoch::new(value).unwrap()
}

fn revision(value: u64) -> PointerRevision {
    PointerRevision::new(value).unwrap()
}

fn publication(byte: u8) -> PublicationId {
    PublicationId::from_bytes([byte; 16]).unwrap()
}

fn owner() -> InstalledOwner {
    InstalledOwner::new(
        NodeId::new(1).unwrap(),
        Incarnation::new(1).unwrap(),
        epoch(1),
        GrantId::from_parts(recovery(1), epoch(1)),
        recovery(1),
    )
    .unwrap()
}

fn owner_at(node: u64, incarnation: u64, owner_epoch: u64) -> InstalledOwner {
    InstalledOwner::new(
        NodeId::new(node).unwrap(),
        Incarnation::new(incarnation).unwrap(),
        epoch(owner_epoch),
        GrantId::from_parts(recovery(1), epoch(owner_epoch)),
        recovery(1),
    )
    .unwrap()
}

fn intent_for(
    shard: LogicalShardId,
    base: RemoteBaseGeneration,
    generation: u64,
    expected_revision: u64,
    manifest: &[u8],
    publication_byte: u8,
    owner: InstalledOwner,
) -> PublicationIntent {
    let attempt = PublishAttempt::new(
        shard,
        owner.grant_id().recovery_generation(),
        owner.grant_id(),
        revision(expected_revision),
        base,
        RemoteGeneration::new(generation, ContentDescriptor::of(manifest)).unwrap(),
        publication(publication_byte),
    )
    .unwrap();
    PublicationIntent::new(attempt, owner).unwrap()
}

fn first_intent(shard: LogicalShardId) -> PublicationIntent {
    intent_for(
        shard,
        RemoteBaseGeneration::Empty,
        1,
        2,
        b"real manifest 1",
        0xa1,
        owner(),
    )
}

fn second_intent(shard: LogicalShardId, first: CommittedGeneration) -> PublicationIntent {
    intent_for(
        shard,
        RemoteBaseGeneration::Committed(RemoteGeneration::new(1, first.manifest()).unwrap()),
        2,
        3,
        b"real manifest 2",
        0xa2,
        owner(),
    )
}

fn changed(
    result: Result<Transition, quervant_distributed::publication::PublicationError>,
) -> PublicationPointer {
    match result.expect("expected a changed transition") {
        Transition::Changed(pointer) => pointer,
        Transition::Unchanged => panic!("expected a changed transition"),
    }
}

fn pointer_with_commit(
    shard: LogicalShardId,
    committed: CommittedGeneration,
) -> PublicationPointer {
    pointer_with_commit_under(shard, committed, owner())
}

fn pointer_with_commit_under(
    shard: LogicalShardId,
    committed: CommittedGeneration,
    published_owner: InstalledOwner,
) -> PublicationPointer {
    let pointer = changed(PublicationPointer::initial(shard).install_owner(
        revision(1),
        shard,
        recovery(1),
        published_owner,
    ));
    changed(pointer.publish_generation(
        pointer.revision(),
        shard,
        recovery(1),
        published_owner,
        None,
        committed,
    ))
}

fn pointer_with_second(
    shard: LogicalShardId,
    first: CommittedGeneration,
    second: CommittedGeneration,
) -> PublicationPointer {
    let first_pointer = pointer_with_commit(shard, first);
    changed(first_pointer.publish_generation(
        first_pointer.revision(),
        shard,
        recovery(1),
        owner(),
        Some(first),
        second,
    ))
}

fn pointer_with_third(
    shard: LogicalShardId,
    first: CommittedGeneration,
    second: CommittedGeneration,
    third: CommittedGeneration,
) -> PublicationPointer {
    let second_pointer = pointer_with_second(shard, first, second);
    changed(second_pointer.publish_generation(
        second_pointer.revision(),
        shard,
        recovery(1),
        owner(),
        Some(second),
        third,
    ))
}

fn pointer_with_higher_owner(
    shard: LogicalShardId,
    committed: CommittedGeneration,
) -> PublicationPointer {
    let pointer = pointer_with_commit(shard, committed);
    changed(pointer.install_owner(pointer.revision(), shard, recovery(1), owner_at(2, 2, 2)))
}

// Production authority keys are already absolute (bucket-root) keys, so root
// observations use them directly rather than joining the shard-relative helper.
fn root_put_pointer(fixture: &PublicationFixture, pointer: &PublicationPointer) {
    let key = pointer_key(pointer.shard()).unwrap();
    let response = fixture.root_put(key.as_str(), &pointer.encode().unwrap());
    assert_eq!(response.status, 200, "root pointer seed");
}

fn root_exact(fixture: &PublicationFixture, key: &ObjectKey) -> (Vec<u8>, String) {
    let path = key.as_str();
    let response = fixture.root_get(path);
    assert_eq!(response.status, 200, "root read of {path}");
    let etag = fixture.root_etag(path).expect("root ETag");
    (response.body, etag)
}

/// Independent root check that a G1 call left the exact `CURRENT` bytes and
/// ETag unchanged.
fn assert_current_unchanged(fixture: &PublicationFixture, path: &str, bytes: &[u8], etag: &str) {
    assert_eq!(
        (fixture.root_get(path).body, fixture.root_etag(path)),
        (bytes.to_vec(), Some(etag.to_owned())),
        "G1 never writes CURRENT"
    );
}

// ---------------------------------------------------------------------------
// A real-store forwarding wrapper that counts mutations, loses one
// acknowledgment, or claims an unknown outcome without forwarding.
// ---------------------------------------------------------------------------

struct GuardedRealStore {
    inner: S3ObjectStore,
    lose_next_ack: AtomicBool,
    phantom_create: AtomicBool,
    gets: AtomicU64,
    versioned_reads: AtomicU64,
    creates: AtomicU64,
    puts: AtomicU64,
    swaps: AtomicU64,
    deletes: AtomicU64,
}

impl GuardedRealStore {
    fn new(inner: S3ObjectStore) -> Self {
        Self {
            inner,
            lose_next_ack: AtomicBool::new(false),
            phantom_create: AtomicBool::new(false),
            gets: AtomicU64::new(0),
            versioned_reads: AtomicU64::new(0),
            creates: AtomicU64::new(0),
            puts: AtomicU64::new(0),
            swaps: AtomicU64::new(0),
            deletes: AtomicU64::new(0),
        }
    }

    fn lose_next_ack(&self) {
        self.lose_next_ack.store(true, Ordering::SeqCst);
    }

    fn phantom_create(&self) {
        self.phantom_create.store(true, Ordering::SeqCst);
    }

    fn counts(&self) -> (u64, u64, u64) {
        (
            self.puts.load(Ordering::SeqCst),
            self.swaps.load(Ordering::SeqCst),
            self.deletes.load(Ordering::SeqCst),
        )
    }

    fn creates(&self) -> u64 {
        self.creates.load(Ordering::SeqCst)
    }

    fn forward_counts(&self) -> (u64, u64) {
        (
            self.gets.load(Ordering::SeqCst),
            self.versioned_reads.load(Ordering::SeqCst),
        )
    }
}

impl ObjectStore for GuardedRealStore {
    fn capabilities(&self) -> quervant_objectstore::ObjectStoreCapabilities {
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
        self.gets.fetch_add(1, Ordering::SeqCst);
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

impl ConditionalObjectStore for GuardedRealStore {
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
        if self.phantom_create.swap(false, Ordering::SeqCst) {
            return Err(ConditionalWriteError::OutcomeUnknown(
                ObjectStoreError::Timeout,
            ));
        }
        self.creates.fetch_add(1, Ordering::SeqCst);
        let result = self
            .inner
            .create_if_absent(key, content, body, limits)
            .await;
        if result.is_ok() && self.lose_next_ack.swap(false, Ordering::SeqCst) {
            return Err(ConditionalWriteError::OutcomeUnknown(
                ObjectStoreError::Timeout,
            ));
        }
        result
    }

    async fn compare_and_swap(
        &self,
        key: &ObjectKey,
        expected_version: &quervant_objectstore::ObjectVersion,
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
// R1 — scoped Authority creates exact records; root verifies; identical
// confirmation preserves the ETag; different content conflicts.
// ---------------------------------------------------------------------------

#[tokio::test]
#[ignore = "requires a running pinned RustFS instance; run tests/rustfs/run-d04.sh"]
async fn metadata_real_r01_creates_exact_intent_and_history_on_real_services() {
    let shard = shard(0);
    let fixture = PublicationFixture::provision("g1-r1", cid(), index(), 1).await;
    let store = fixture.authority_store(0);
    let intent = first_intent(shard);
    let intent_bytes = intent.encode().unwrap();
    let key = intent_key(
        shard,
        CommittedGenerationId::new(1).unwrap(),
        intent.publication_id(),
    )
    .unwrap();

    // CURRENT remains untouched and absent throughout G1 metadata creation.
    let current_path = fixture.layouts[0].full("authority/CURRENT");
    assert_eq!(fixture.root_get(&current_path).status, 404);

    let created = create_or_confirm_intent(&store, &intent, deadline())
        .await
        .expect("scoped authority creates the exact intent");
    assert_eq!(created, ContentDescriptor::of(&intent_bytes));
    let (stored, etag) = root_exact(&fixture, &key);
    assert_eq!(stored, intent_bytes);
    assert!(!etag.is_empty());

    // Identical confirmation reads but never rewrites the record.
    let confirmed = create_or_confirm_intent(&store, &intent, deadline())
        .await
        .expect("identical confirmation");
    assert_eq!(confirmed, created);
    assert_eq!(
        root_exact(&fixture, &key),
        (intent_bytes.clone(), etag.clone())
    );

    // A different complete record under the same scoped identity conflicts and
    // never overwrites the stored bytes.
    let conflicting = intent_for(
        shard,
        RemoteBaseGeneration::Empty,
        1,
        2,
        b"real manifest 1",
        0xa1,
        owner_at(9, 9, 1),
    );
    assert!(matches!(
        create_or_confirm_intent(&store, &conflicting, deadline()).await,
        Err(quervant_distributed::publication::MetadataError::IdentityConflict)
    ));
    assert_eq!(
        root_exact(&fixture, &key),
        (intent_bytes.clone(), etag.clone())
    );

    // Test state setup (not G1 production publication): root seeds the exact
    // canonical first-generation CURRENT for the committed intent.
    root_put_pointer(
        &fixture,
        &pointer_with_commit(shard, intent.committed().unwrap()),
    );
    let current_path = fixture.layouts[0].full("authority/CURRENT");
    let pointer_bytes = fixture.root_get(&current_path).body;
    let seeded_etag = fixture.root_etag(&current_path).expect("pointer ETag");

    // The exact history record for the committed descriptor is preserved once
    // from a validated observation of this store's CURRENT.
    let history = PublicationHistory::new(shard, intent.committed().unwrap()).unwrap();
    let history_bytes = history.encode().unwrap();
    let history_key = history_key(shard, history.generation()).unwrap();
    let observation = read_authority_observation(&store, shard, deadline())
        .await
        .expect("observe seeded CURRENT");
    assert_eq!(
        observation.pointer().committed(),
        Some(intent.committed().unwrap())
    );
    let preserved = preserve_current_history(&store, &observation, deadline())
        .await
        .expect("preserve history")
        .expect("committed generation");
    assert_eq!(preserved, ContentDescriptor::of(&history_bytes));
    let (stored_history, history_etag) = root_exact(&fixture, &history_key);
    assert_eq!(stored_history, history_bytes);
    assert_current_unchanged(&fixture, &current_path, &pointer_bytes, &seeded_etag);

    // Identical confirmation reads but never rewrites the record.
    let observation = read_authority_observation(&store, shard, deadline())
        .await
        .expect("re-observe");
    preserve_current_history(&store, &observation, deadline())
        .await
        .expect("confirm history");
    assert_eq!(
        root_exact(&fixture, &history_key),
        (history_bytes.clone(), history_etag.clone())
    );
    assert_current_unchanged(&fixture, &current_path, &pointer_bytes, &seeded_etag);

    // A different valid QHIS for the same shard and generation conflicts at the
    // occupied generation key. The conflicting commit is created under its own
    // distinct PublicationId, and fixture-only root writes switch CURRENT to it
    // so preservation validates it and then conflicts at the occupied key.
    let conflicting_history_intent = intent_for(
        shard,
        RemoteBaseGeneration::Empty,
        1,
        2,
        b"real manifest 1",
        0xa9,
        owner(),
    );
    create_or_confirm_intent(&store, &conflicting_history_intent, deadline())
        .await
        .expect("create the distinct history intent");
    let conflicting_committed = conflicting_history_intent.committed().unwrap();
    let conflicting_history = PublicationHistory::new(shard, conflicting_committed).unwrap();
    assert_ne!(conflicting_history, history);
    assert_eq!(conflicting_history.generation(), history.generation());
    root_put_pointer(&fixture, &pointer_with_commit(shard, conflicting_committed));
    let switched_bytes = fixture.root_get(&current_path).body;
    let switched_etag = fixture
        .root_etag(&current_path)
        .expect("switched pointer ETag");
    let observation = read_authority_observation(&store, shard, deadline())
        .await
        .expect("observe the switched CURRENT");
    assert_eq!(
        observation.pointer().committed(),
        Some(conflicting_committed)
    );
    assert!(matches!(
        preserve_current_history(&store, &observation, deadline()).await,
        Err(quervant_distributed::publication::MetadataError::IdentityConflict)
    ));
    assert_eq!(
        root_exact(&fixture, &history_key),
        (history_bytes.clone(), history_etag.clone()),
        "the first committed history record is never replaced"
    );
    assert_current_unchanged(&fixture, &current_path, &switched_bytes, &switched_etag);
}

// ---------------------------------------------------------------------------
// R2 — a real strict create with a lost acknowledgment is confirmed from the
// exact stored bytes; an unknown outcome without an object never confirms.
// ---------------------------------------------------------------------------

#[tokio::test]
#[ignore = "requires a running pinned RustFS instance; run tests/rustfs/run-d04.sh"]
async fn metadata_real_r02_lost_create_acknowledgment_is_confirmed_on_real_services() {
    let shard = shard(0);
    let fixture = PublicationFixture::provision("g1-r2", cid(), index(), 1).await;
    let intent = first_intent(shard);
    let intent_bytes = intent.encode().unwrap();
    let key = intent_key(
        shard,
        CommittedGenerationId::new(1).unwrap(),
        intent.publication_id(),
    )
    .unwrap();

    // The wrapper forwards the real strict create and suppresses the ack.
    let lost_ack = GuardedRealStore::new(fixture.authority_store(0));
    lost_ack.lose_next_ack();
    let confirmed = create_or_confirm_intent(&lost_ack, &intent, deadline())
        .await
        .expect("the exact stored bytes confirm the lost acknowledgment");
    assert_eq!(confirmed, ContentDescriptor::of(&intent_bytes));
    assert_eq!(lost_ack.creates(), 1);
    assert_eq!(lost_ack.counts(), (0, 0, 0));
    let (stored, etag) = root_exact(&fixture, &key);
    assert_eq!(stored, intent_bytes);

    // A later invocation observes the same bytes and ETag (no overwrite).
    let confirm = GuardedRealStore::new(fixture.authority_store(0));
    create_or_confirm_intent(&confirm, &intent, deadline())
        .await
        .expect("identical confirmation");
    assert_eq!(
        root_exact(&fixture, &key),
        (intent_bytes.clone(), etag.clone())
    );

    // A phantom unknown outcome without a provider submission never confirms a
    // missing object.
    let second = intent_for(
        shard,
        RemoteBaseGeneration::Empty,
        1,
        2,
        b"real manifest 1",
        0xa3,
        owner(),
    );
    let phantom = GuardedRealStore::new(fixture.authority_store(0));
    phantom.phantom_create();
    assert!(matches!(
        create_or_confirm_intent(&phantom, &second, deadline()).await,
        Err(quervant_distributed::publication::MetadataError::OutcomeUnknown(_))
    ));
    assert_eq!(phantom.creates(), 0);
    let phantom_key = intent_key(
        shard,
        CommittedGenerationId::new(1).unwrap(),
        second.publication_id(),
    )
    .unwrap();
    assert_eq!(fixture.root_get(phantom_key.as_str()).status, 404);
    assert_eq!(root_exact(&fixture, &key), (intent_bytes, etag));
}

// ---------------------------------------------------------------------------
// R3 — fixture-seeded CURRENT states: preservation and exact current/historical
// reconciliation with independently unchanged CURRENT bytes/ETag.
// ---------------------------------------------------------------------------

#[tokio::test]
#[ignore = "requires a running pinned RustFS instance; run tests/rustfs/run-d04.sh"]
async fn metadata_real_r03_preserves_and_reconciles_seeded_states_on_real_services() {
    let shard = shard(0);
    let fixture = PublicationFixture::provision("g1-r3", cid(), index(), 1).await;
    let store = GuardedRealStore::new(fixture.authority_store(0));

    let first = first_intent(shard);
    let first_committed = first.committed().unwrap();
    create_or_confirm_intent(&store, &first, deadline())
        .await
        .expect("scoped authority creates the first intent");
    let first_key = intent_key(
        shard,
        CommittedGenerationId::new(1).unwrap(),
        first.publication_id(),
    )
    .unwrap();
    let first_bytes = first.encode().unwrap();
    let (stored_first, first_etag) = root_exact(&fixture, &first_key);
    assert_eq!(stored_first, first_bytes);

    // Test state setup (not G1 production publication): root seeds the exact
    // canonical CURRENT successor.
    root_put_pointer(&fixture, &pointer_with_commit(shard, first_committed));
    let current_path = fixture.layouts[0].full("authority/CURRENT");
    let pointer_bytes = fixture.root_get(&current_path).body;
    let seeded_etag = fixture.root_etag(&current_path).expect("pointer ETag");

    let observation = read_authority_observation(&store, shard, deadline())
        .await
        .expect("observe seeded CURRENT");
    assert_eq!(observation.pointer().committed(), Some(first_committed));
    let history = PublicationHistory::new(shard, first_committed).unwrap();
    let history_bytes = history.encode().unwrap();
    let history_key = history_key(shard, history.generation()).unwrap();
    let preserved = preserve_current_history(&store, &observation, deadline())
        .await
        .expect("preserve predecessor")
        .expect("committed predecessor");
    assert_eq!(preserved, ContentDescriptor::of(&history_bytes));
    let (stored, history_etag) = root_exact(&fixture, &history_key);
    assert_eq!(stored, history_bytes);
    // A repeated preservation confirms the identical record and ETag.
    let observation = read_authority_observation(&store, shard, deadline())
        .await
        .expect("re-observe");
    preserve_current_history(&store, &observation, deadline())
        .await
        .expect("confirm preservation");
    assert_eq!(
        root_exact(&fixture, &history_key),
        (history_bytes.clone(), history_etag.clone())
    );

    // An owner transition that preserves the committed descriptor preserves
    // the identical history record.
    root_put_pointer(&fixture, &pointer_with_higher_owner(shard, first_committed));
    let owner_pointer_bytes = fixture.root_get(&current_path).body;
    let owner_pointer_etag = fixture
        .root_etag(&current_path)
        .expect("owner pointer ETag");
    let observation = read_authority_observation(&store, shard, deadline())
        .await
        .expect("observe owner transition");
    preserve_current_history(&store, &observation, deadline())
        .await
        .expect("preserve after owner transition");
    assert_eq!(
        root_exact(&fixture, &history_key),
        (history_bytes.clone(), history_etag.clone())
    );

    // Restore the exact first-generation pointer and confirm the current
    // attempt from validated authoritative bytes.
    let restored = fixture.root_put(&current_path, &pointer_bytes);
    assert_eq!(restored.status, 200, "root restore of the seeded pointer");
    let restored_etag = fixture
        .root_etag(&current_path)
        .expect("restored pointer ETag");
    assert_eq!(
        reconcile_attempt(&store, &first, deadline()).await.unwrap(),
        ReconcileOutcome::CommittedCurrent
    );
    assert_eq!(
        (
            fixture.root_get(&current_path).body,
            fixture.root_etag(&current_path)
        ),
        (pointer_bytes.clone(), Some(restored_etag.clone()))
    );

    // A current-generation challenger with the same shard, empty base, expected
    // revision, owner, generation and manifest bytes but a distinct publication
    // identity has no stored intent record and loses to the exact winner.
    let challenger = intent_for(
        shard,
        RemoteBaseGeneration::Empty,
        1,
        2,
        b"real manifest 1",
        0xb1,
        owner(),
    );
    assert_eq!(challenger.shard(), first.shard());
    assert_eq!(challenger.base(), first.base());
    assert_eq!(challenger.expected_revision(), first.expected_revision());
    assert_eq!(challenger.owner(), first.owner());
    assert_eq!(challenger.generation(), first.generation());
    assert_eq!(
        challenger.candidate().manifest(),
        first.candidate().manifest()
    );
    assert_ne!(challenger.publication_id(), first.publication_id());
    assert_ne!(challenger.committed().unwrap(), first_committed);
    let challenger_key = intent_key(
        shard,
        CommittedGenerationId::new(1).unwrap(),
        challenger.publication_id(),
    )
    .unwrap();
    assert_eq!(fixture.root_get(challenger_key.as_str()).status, 404);
    assert_eq!(
        reconcile_attempt(&store, &challenger, deadline())
            .await
            .unwrap(),
        ReconcileOutcome::Conflict {
            winner: first_committed
        }
    );
    assert_current_unchanged(&fixture, &current_path, &pointer_bytes, &restored_etag);
    assert_eq!(
        root_exact(&fixture, &first_key),
        (first_bytes.clone(), first_etag.clone())
    );

    // A competing current-generation attempt under the same scoped identity but
    // a different valid installed owner (different node/incarnation, epoch 1)
    // collides with the immutable original intent bytes.
    let changed_owner = intent_for(
        shard,
        RemoteBaseGeneration::Empty,
        1,
        2,
        b"real manifest 1",
        0xa1,
        owner_at(3, 3, 1),
    );
    assert_ne!(changed_owner.owner(), first.owner());
    let changed_owner_key = intent_key(
        shard,
        CommittedGenerationId::new(1).unwrap(),
        changed_owner.publication_id(),
    )
    .unwrap();
    assert_eq!(changed_owner_key, first_key, "same scoped identity");
    assert_ne!(
        changed_owner.encode().unwrap(),
        first_bytes,
        "changed owner changes the complete canonical bytes"
    );
    assert!(matches!(
        reconcile_attempt(&store, &changed_owner, deadline()).await,
        Err(quervant_distributed::publication::MetadataError::IdentityConflict)
    ));
    assert_current_unchanged(&fixture, &current_path, &pointer_bytes, &restored_etag);
    assert_eq!(
        root_exact(&fixture, &first_key),
        (first_bytes.clone(), first_etag.clone())
    );

    // I1 counterexample: a later same-recovery owner installation cannot restore
    // exactly the intent's owner epoch. The bound epoch-2 QINT is published at
    // revision 3 under epoch 1 and then epoch 2 is installed at revision 4, so
    // the later owner equals the intent owner but could not have owned the
    // publication. Both G1 calls must fail closed and leave CURRENT and the
    // new QINT byte/ETag identical.
    let restored_owner_intent = intent_for(
        shard,
        RemoteBaseGeneration::Empty,
        1,
        2,
        b"real manifest 1",
        0xa6,
        owner_at(1, 1, 2),
    );
    let restored_owner_committed = restored_owner_intent.committed().unwrap();
    create_or_confirm_intent(&store, &restored_owner_intent, deadline())
        .await
        .expect("scoped authority creates the bound epoch-2 intent");
    let restored_owner_key = intent_key(
        shard,
        CommittedGenerationId::new(1).unwrap(),
        restored_owner_intent.publication_id(),
    )
    .unwrap();
    let restored_owner_bytes = restored_owner_intent.encode().unwrap();
    let (stored_bound, bound_etag) = root_exact(&fixture, &restored_owner_key);
    assert_eq!(stored_bound, restored_owner_bytes);
    let counterexample = {
        let pointer = pointer_with_commit_under(shard, restored_owner_committed, owner());
        changed(pointer.install_owner(pointer.revision(), shard, recovery(1), owner_at(1, 1, 2)))
    };
    assert_eq!(counterexample.revision().get(), 4);
    assert_eq!(counterexample.recovery_generation(), recovery(1));
    assert_eq!(counterexample.owner(), Some(restored_owner_intent.owner()));
    assert_eq!(counterexample.committed(), Some(restored_owner_committed));
    assert_eq!(
        restored_owner_intent
            .expected_revision()
            .checked_next()
            .unwrap()
            .get(),
        3,
        "the checked publication revision is earlier than CURRENT"
    );
    root_put_pointer(&fixture, &counterexample);
    let counterexample_bytes = fixture.root_get(&current_path).body;
    let counterexample_etag = fixture
        .root_etag(&current_path)
        .expect("counterexample ETag");
    assert_ne!(counterexample_bytes, pointer_bytes);

    let creates_before = store.creates();
    let counts_before = store.counts();
    assert!(matches!(
        read_authority_observation(&store, shard, deadline()).await,
        Err(quervant_distributed::publication::MetadataError::InconsistentAuthority)
    ));
    assert_current_unchanged(
        &fixture,
        &current_path,
        &counterexample_bytes,
        &counterexample_etag,
    );
    assert_eq!(
        root_exact(&fixture, &restored_owner_key),
        (restored_owner_bytes.clone(), bound_etag.clone())
    );
    assert!(matches!(
        reconcile_attempt(&store, &restored_owner_intent, deadline()).await,
        Err(quervant_distributed::publication::MetadataError::InconsistentAuthority)
    ));
    assert_eq!(store.creates(), creates_before, "no G1 strict create");
    assert_eq!(store.counts(), counts_before, "no G1 put, CAS or delete");
    assert_current_unchanged(
        &fixture,
        &current_path,
        &counterexample_bytes,
        &counterexample_etag,
    );
    assert_eq!(
        root_exact(&fixture, &restored_owner_key),
        (restored_owner_bytes, bound_etag)
    );

    // Root-restore the exact first-generation pointer before the successor
    // phase. The restore is fixture-only state setup.
    let restored = fixture.root_put(&current_path, &pointer_bytes);
    assert_eq!(restored.status, 200, "root restore after I1 counterexample");
    assert_eq!(fixture.root_get(&current_path).body, pointer_bytes);

    // Test state setup: root seeds the exact successor generation.
    let second = second_intent(shard, first_committed);
    create_or_confirm_intent(&store, &second, deadline())
        .await
        .expect("scoped authority creates the second intent");
    root_put_pointer(
        &fixture,
        &pointer_with_second(shard, first_committed, second.committed().unwrap()),
    );
    let successor_bytes = fixture.root_get(&current_path).body;
    let successor_etag = fixture.root_etag(&current_path).expect("successor ETag");

    assert_eq!(
        reconcile_attempt(&store, &first, deadline()).await.unwrap(),
        ReconcileOutcome::CommittedHistorical
    );
    assert_eq!(
        reconcile_attempt(&store, &second, deadline())
            .await
            .unwrap(),
        ReconcileOutcome::CommittedCurrent
    );
    // Every G1 call left the exact successor CURRENT bytes and ETag unchanged.
    assert_eq!(
        (
            fixture.root_get(&current_path).body,
            fixture.root_etag(&current_path)
        ),
        (successor_bytes, Some(successor_etag))
    );
    assert_eq!(
        root_exact(&fixture, &history_key),
        (history_bytes, history_etag)
    );
    assert_eq!(store.counts(), (0, 0, 0), "no G1 put, CAS or delete");
    let (_, versioned_reads) = store.forward_counts();
    assert!(versioned_reads >= 5, "each observation read CURRENT once");
    // The owner-transition test setup really changed CURRENT bytes and ETag.
    assert_ne!(owner_pointer_bytes, pointer_bytes);
    assert_ne!(owner_pointer_etag, seeded_etag);
}

// ---------------------------------------------------------------------------
// R4 — missing/corrupt required metadata and changed identity fail closed.
// ---------------------------------------------------------------------------

#[allow(clippy::too_many_arguments)]
async fn r4_generation_two_intact(
    fixture: &PublicationFixture,
    store: &GuardedRealStore,
    shard: LogicalShardId,
    current_path: &str,
    pointer_bytes: &[u8],
    pointer_etag: &str,
    first: &PublicationIntent,
    second: &PublicationIntent,
    first_challenger: &PublicationIntent,
    first_committed: CommittedGeneration,
) {
    let observation = read_authority_observation(store, shard, deadline())
        .await
        .expect("the intact second generation observes");
    assert_eq!(
        observation.pointer().committed(),
        Some(second.committed().unwrap())
    );
    assert_eq!(
        reconcile_attempt(store, first, deadline()).await.unwrap(),
        ReconcileOutcome::CommittedHistorical
    );
    assert_eq!(
        reconcile_attempt(store, first_challenger, deadline())
            .await
            .unwrap(),
        ReconcileOutcome::Conflict {
            winner: first_committed
        }
    );
    assert_eq!(
        reconcile_attempt(store, second, deadline()).await.unwrap(),
        ReconcileOutcome::CommittedCurrent
    );
    assert_current_unchanged(fixture, current_path, pointer_bytes, pointer_etag);
}

#[allow(clippy::too_many_arguments)]
async fn r4_generation_three_intact(
    fixture: &PublicationFixture,
    store: &GuardedRealStore,
    shard: LogicalShardId,
    current_path: &str,
    pointer_bytes: &[u8],
    pointer_etag: &str,
    first: &PublicationIntent,
    second: &PublicationIntent,
    third: &PublicationIntent,
    first_challenger: &PublicationIntent,
    second_challenger: &PublicationIntent,
    first_committed: CommittedGeneration,
    second_committed: CommittedGeneration,
) {
    let observation = read_authority_observation(store, shard, deadline())
        .await
        .expect("the intact third generation observes");
    assert_eq!(
        observation.pointer().committed(),
        Some(third.committed().unwrap())
    );
    assert_eq!(
        reconcile_attempt(store, first, deadline()).await.unwrap(),
        ReconcileOutcome::CommittedHistorical
    );
    assert_eq!(
        reconcile_attempt(store, first_challenger, deadline())
            .await
            .unwrap(),
        ReconcileOutcome::Conflict {
            winner: first_committed
        }
    );
    assert_eq!(
        reconcile_attempt(store, second, deadline()).await.unwrap(),
        ReconcileOutcome::CommittedHistorical
    );
    assert_eq!(
        reconcile_attempt(store, second_challenger, deadline())
            .await
            .unwrap(),
        ReconcileOutcome::Conflict {
            winner: second_committed
        }
    );
    assert_eq!(
        reconcile_attempt(store, third, deadline()).await.unwrap(),
        ReconcileOutcome::CommittedCurrent
    );
    assert_current_unchanged(fixture, current_path, pointer_bytes, pointer_etag);
}

async fn r4_assert_reconcile_error(
    store: &GuardedRealStore,
    attempts: &[&PublicationIntent],
    missing: bool,
) {
    for attempt in attempts {
        let result = reconcile_attempt(store, attempt, deadline()).await;
        if missing {
            assert!(
                matches!(
                    result,
                    Err(quervant_distributed::publication::MetadataError::MissingMetadata)
                ),
                "generation {} must fail MissingMetadata, got {result:?}",
                attempt.generation()
            );
        } else {
            assert!(
                matches!(
                    result,
                    Err(quervant_distributed::publication::MetadataError::CorruptRecord)
                ),
                "generation {} must fail CorruptRecord, got {result:?}",
                attempt.generation()
            );
        }
    }
}

async fn r4_assert_observation_error(
    store: &GuardedRealStore,
    shard: LogicalShardId,
    missing: bool,
) {
    let result = read_authority_observation(store, shard, deadline()).await;
    if missing {
        assert!(
            matches!(
                result,
                Err(quervant_distributed::publication::MetadataError::MissingMetadata)
            ),
            "observation must fail MissingMetadata, got {result:?}"
        );
    } else {
        assert!(
            matches!(
                result,
                Err(quervant_distributed::publication::MetadataError::CorruptRecord)
            ),
            "observation must fail CorruptRecord, got {result:?}"
        );
    }
}

#[tokio::test]
#[ignore = "requires a running pinned RustFS instance; run tests/rustfs/run-d04.sh"]
async fn metadata_real_r04_required_metadata_fails_closed_on_real_services() {
    let shard = shard(0);
    let fixture = PublicationFixture::provision("g1-r4", cid(), index(), 1).await;
    let store = GuardedRealStore::new(fixture.authority_store(0));

    let first = first_intent(shard);
    let first_committed = first.committed().unwrap();
    let second = second_intent(shard, first_committed);
    let second_committed = second.committed().unwrap();
    create_or_confirm_intent(&store, &first, deadline())
        .await
        .expect("create first intent");
    // Fixture root seeds the legal first-generation CURRENT; preservation then
    // creates the first-generation QHIS from a validated observation.
    root_put_pointer(&fixture, &pointer_with_commit(shard, first_committed));
    let current_path = fixture.layouts[0].full("authority/CURRENT");
    let observation = read_authority_observation(&store, shard, deadline())
        .await
        .expect("observe the seeded first generation");
    assert_eq!(observation.pointer().committed(), Some(first_committed));
    preserve_current_history(&store, &observation, deadline())
        .await
        .expect("preserve the first-generation QHIS")
        .expect("committed first generation");
    // Only then create the second intent and root-seed the generation-two
    // pointer.
    create_or_confirm_intent(&store, &second, deadline())
        .await
        .expect("create second intent");
    root_put_pointer(
        &fixture,
        &pointer_with_second(shard, first_committed, second_committed),
    );
    let mut pointer_bytes = fixture.root_get(&current_path).body;
    let mut seeded_etag = fixture.root_etag(&current_path).expect("pointer ETag");

    let first_history_key = history_key(shard, first_committed.generation()).unwrap();
    let history_path = first_history_key.as_str();
    let history_bytes = PublicationHistory::new(shard, first_committed)
        .unwrap()
        .encode()
        .unwrap();
    let first_key = intent_key(
        shard,
        CommittedGenerationId::new(first.generation()).unwrap(),
        first.publication_id(),
    )
    .unwrap();
    let first_path = first_key.as_str();
    let first_bytes = first.encode().unwrap();
    let second_key = intent_key(
        shard,
        CommittedGenerationId::new(second.generation()).unwrap(),
        second.publication_id(),
    )
    .unwrap();
    let second_path = second_key.as_str();
    let second_bytes = second.encode().unwrap();

    // A first-generation challenger with a different publication identity has
    // no stored intent record, so a failure below can only come from the
    // mandatory historical winner-intent read, never from the original-intent
    // read that a corrupt first intent would trip first.
    let challenger = intent_for(
        shard,
        RemoteBaseGeneration::Empty,
        1,
        2,
        b"real manifest 1",
        0xa4,
        owner(),
    );
    assert_eq!(challenger.generation(), first.generation());
    assert_ne!(challenger.publication_id(), first.publication_id());
    assert_ne!(challenger.committed().unwrap(), first_committed);
    let challenger_key = intent_key(
        shard,
        CommittedGenerationId::new(challenger.generation()).unwrap(),
        challenger.publication_id(),
    )
    .unwrap();
    assert_eq!(fixture.root_get(challenger_key.as_str()).status, 404);

    // Intact generation-two state: the exact first attempt is historical, the
    // absent-intent challenger reports the exact first-generation winner and
    // the exact second attempt is current.
    r4_generation_two_intact(
        &fixture,
        &store,
        shard,
        &current_path,
        &pointer_bytes,
        &seeded_etag,
        &first,
        &second,
        &challenger,
        first_committed,
    )
    .await;

    // I3 zero-gap owner-change counterexample: a distinct generation-two QINT is
    // bound to owner epoch 2 but expects revision 3, while the generation-one
    // predecessor QINT publishes at revision 3 under owner epoch 1. There is no
    // revision left for the owner installation, so both G1 calls fail closed.
    let zero_gap_second = intent_for(
        shard,
        RemoteBaseGeneration::Committed(
            RemoteGeneration::new(1, first_committed.manifest()).unwrap(),
        ),
        2,
        3,
        b"real manifest 2",
        0xaa,
        owner_at(1, 1, 2),
    );
    let zero_gap_committed = zero_gap_second.committed().unwrap();
    create_or_confirm_intent(&store, &zero_gap_second, deadline())
        .await
        .expect("create the zero-gap second intent");
    let zero_gap_key = intent_key(
        shard,
        CommittedGenerationId::new(zero_gap_second.generation()).unwrap(),
        zero_gap_second.publication_id(),
    )
    .unwrap();
    let zero_gap_bytes = zero_gap_second.encode().unwrap();
    let (stored_zero_gap, zero_gap_etag) = root_exact(&fixture, &zero_gap_key);
    assert_eq!(stored_zero_gap, zero_gap_bytes);
    // Fixture-only pure transitions: install owner epoch 2 at revision 2,
    // publish the first descriptor under it at revision 3 and the zero-gap
    // second descriptor at revision 4.
    let epoch_two = owner_at(1, 1, 2);
    let zero_gap_pointer = {
        let pointer = changed(PublicationPointer::initial(shard).install_owner(
            revision(1),
            shard,
            recovery(1),
            epoch_two,
        ));
        let pointer = changed(pointer.publish_generation(
            pointer.revision(),
            shard,
            recovery(1),
            epoch_two,
            None,
            first_committed,
        ));
        changed(pointer.publish_generation(
            pointer.revision(),
            shard,
            recovery(1),
            epoch_two,
            Some(first_committed),
            zero_gap_committed,
        ))
    };
    assert_eq!(zero_gap_pointer.revision().get(), 4);
    assert_eq!(zero_gap_pointer.owner(), Some(epoch_two));
    root_put_pointer(&fixture, &zero_gap_pointer);
    let zero_gap_current_bytes = fixture.root_get(&current_path).body;
    let zero_gap_current_etag = fixture
        .root_etag(&current_path)
        .expect("zero-gap CURRENT ETag");
    assert_ne!(zero_gap_current_bytes, pointer_bytes);
    let creates_before = store.creates();
    let counts_before = store.counts();
    assert!(matches!(
        read_authority_observation(&store, shard, deadline()).await,
        Err(quervant_distributed::publication::MetadataError::InconsistentAuthority)
    ));
    assert_current_unchanged(
        &fixture,
        &current_path,
        &zero_gap_current_bytes,
        &zero_gap_current_etag,
    );
    assert_eq!(
        root_exact(&fixture, &zero_gap_key),
        (zero_gap_bytes.clone(), zero_gap_etag.clone())
    );
    assert!(matches!(
        reconcile_attempt(&store, &zero_gap_second, deadline()).await,
        Err(quervant_distributed::publication::MetadataError::InconsistentAuthority)
    ));
    assert_eq!(store.creates(), creates_before, "no G1 strict create");
    assert_eq!(store.counts(), counts_before, "no G1 put, CAS or delete");
    assert_current_unchanged(
        &fixture,
        &current_path,
        &zero_gap_current_bytes,
        &zero_gap_current_etag,
    );
    assert_eq!(
        root_exact(&fixture, &zero_gap_key),
        (zero_gap_bytes, zero_gap_etag)
    );
    // Root-restore the original generation-two pointer (fixture setup) and
    // recheck the intact current/historical results.
    root_put_pointer(
        &fixture,
        &pointer_with_second(shard, first_committed, second_committed),
    );
    pointer_bytes = fixture.root_get(&current_path).body;
    seeded_etag = fixture
        .root_etag(&current_path)
        .expect("restored generation-two pointer ETag");
    r4_generation_two_intact(
        &fixture,
        &store,
        shard,
        &current_path,
        &pointer_bytes,
        &seeded_etag,
        &first,
        &second,
        &challenger,
        first_committed,
    )
    .await;

    // A corrupted generation-one QHIS fails both the generation-two observation
    // and its reconciliation before any proof.
    assert_eq!(
        fixture.root_put(history_path, b"corrupt history").status,
        200
    );
    r4_assert_observation_error(&store, shard, false).await;
    r4_assert_reconcile_error(&store, &[&second], false).await;
    assert_current_unchanged(&fixture, &current_path, &pointer_bytes, &seeded_etag);
    assert_eq!(fixture.root_put(history_path, &history_bytes).status, 200);
    r4_generation_two_intact(
        &fixture,
        &store,
        shard,
        &current_path,
        &pointer_bytes,
        &seeded_etag,
        &first,
        &second,
        &challenger,
        first_committed,
    )
    .await;

    // A missing generation-one QHIS fails the same two paths.
    assert!(matches!(
        fixture.root_delete(history_path).status,
        200 | 204
    ));
    r4_assert_observation_error(&store, shard, true).await;
    r4_assert_reconcile_error(&store, &[&second], true).await;
    assert_current_unchanged(&fixture, &current_path, &pointer_bytes, &seeded_etag);
    assert_eq!(fixture.root_put(history_path, &history_bytes).status, 200);
    assert_eq!(fixture.root_get(history_path).body, history_bytes);
    r4_generation_two_intact(
        &fixture,
        &store,
        shard,
        &current_path,
        &pointer_bytes,
        &seeded_etag,
        &first,
        &second,
        &challenger,
        first_committed,
    )
    .await;

    // A missing bound generation-one QINT fails the generation-two observation
    // and reconciliation.
    assert!(matches!(fixture.root_delete(first_path).status, 200 | 204));
    r4_assert_observation_error(&store, shard, true).await;
    r4_assert_reconcile_error(&store, &[&second], true).await;
    assert_current_unchanged(&fixture, &current_path, &pointer_bytes, &seeded_etag);
    assert_eq!(fixture.root_put(first_path, &first_bytes).status, 200);
    assert_eq!(fixture.root_get(first_path).body, first_bytes);
    r4_generation_two_intact(
        &fixture,
        &store,
        shard,
        &current_path,
        &pointer_bytes,
        &seeded_etag,
        &first,
        &second,
        &challenger,
        first_committed,
    )
    .await;

    // A corrupt bound generation-one QINT fails the same two paths.
    assert_eq!(fixture.root_put(first_path, b"corrupt intent").status, 200);
    r4_assert_observation_error(&store, shard, false).await;
    r4_assert_reconcile_error(&store, &[&second], false).await;
    assert_current_unchanged(&fixture, &current_path, &pointer_bytes, &seeded_etag);
    assert_eq!(fixture.root_put(first_path, &first_bytes).status, 200);
    assert_eq!(fixture.root_get(first_path).body, first_bytes);
    r4_generation_two_intact(
        &fixture,
        &store,
        shard,
        &current_path,
        &pointer_bytes,
        &seeded_etag,
        &first,
        &second,
        &challenger,
        first_committed,
    )
    .await;

    // A different valid generation-one QHIS/QINT pair whose manifest does not
    // name the exact generation-two base is inconsistent, not missing.
    let alternative = intent_for(
        shard,
        RemoteBaseGeneration::Empty,
        1,
        2,
        b"alternate manifest",
        0xa5,
        owner(),
    );
    create_or_confirm_intent(&store, &alternative, deadline())
        .await
        .expect("scoped authority creates the alternative first intent");
    let alternative_history =
        PublicationHistory::new(shard, alternative.committed().unwrap()).unwrap();
    assert_eq!(
        fixture
            .root_put(history_path, &alternative_history.encode().unwrap())
            .status,
        200
    );
    assert!(matches!(
        read_authority_observation(&store, shard, deadline()).await,
        Err(quervant_distributed::publication::MetadataError::InconsistentAuthority)
    ));
    assert!(matches!(
        reconcile_attempt(&store, &second, deadline()).await,
        Err(quervant_distributed::publication::MetadataError::InconsistentAuthority)
    ));
    assert_current_unchanged(&fixture, &current_path, &pointer_bytes, &seeded_etag);
    assert_eq!(fixture.root_put(history_path, &history_bytes).status, 200);
    assert_eq!(fixture.root_get(history_path).body, history_bytes);
    r4_generation_two_intact(
        &fixture,
        &store,
        shard,
        &current_path,
        &pointer_bytes,
        &seeded_etag,
        &first,
        &second,
        &challenger,
        first_committed,
    )
    .await;

    // A corrupt current committed intent fails both the coherent observation
    // and reconciliation before any proof.
    assert_eq!(fixture.root_put(second_path, b"corrupt intent").status, 200);
    assert!(matches!(
        read_authority_observation(&store, shard, deadline()).await,
        Err(quervant_distributed::publication::MetadataError::CorruptRecord)
    ));
    assert!(matches!(
        reconcile_attempt(&store, &second, deadline()).await,
        Err(quervant_distributed::publication::MetadataError::CorruptRecord)
    ));
    assert_current_unchanged(&fixture, &current_path, &pointer_bytes, &seeded_etag);

    // Root restores the exact current intent bytes; the first historical and
    // second current attempts confirm again.
    assert_eq!(fixture.root_put(second_path, &second_bytes).status, 200);
    assert_eq!(fixture.root_get(second_path).body, second_bytes.clone());
    r4_generation_two_intact(
        &fixture,
        &store,
        shard,
        &current_path,
        &pointer_bytes,
        &seeded_etag,
        &first,
        &second,
        &challenger,
        first_committed,
    )
    .await;

    // A missing current committed intent fails closed before any proof.
    assert!(matches!(fixture.root_delete(second_path).status, 200 | 204));
    assert!(matches!(
        reconcile_attempt(&store, &second, deadline()).await,
        Err(quervant_distributed::publication::MetadataError::MissingMetadata)
    ));
    assert_current_unchanged(&fixture, &current_path, &pointer_bytes, &seeded_etag);
    assert_eq!(fixture.root_put(second_path, &second_bytes).status, 200);
    assert_eq!(fixture.root_get(second_path).body, second_bytes);
    r4_generation_two_intact(
        &fixture,
        &store,
        shard,
        &current_path,
        &pointer_bytes,
        &seeded_etag,
        &first,
        &second,
        &challenger,
        first_committed,
    )
    .await;

    // The same scoped identity with different complete content conflicts and
    // never rewrites the stored exact record.
    let conflicting = intent_for(
        shard,
        RemoteBaseGeneration::Empty,
        1,
        2,
        b"real manifest 1",
        0xa1,
        owner_at(5, 5, 1),
    );
    assert!(matches!(
        create_or_confirm_intent(&store, &conflicting, deadline()).await,
        Err(quervant_distributed::publication::MetadataError::IdentityConflict)
    ));
    assert_eq!(fixture.root_get(first_path).body, first_bytes);
    assert_current_unchanged(&fixture, &current_path, &pointer_bytes, &seeded_etag);

    // Phase B: after an intact second-generation observation, preserve its QHIS,
    // create the legal third-generation intent and root-seed the third-generation
    // CURRENT. Generation-two historical proof now additionally requires the
    // generation-one predecessor QHIS/QINT.
    let observation = read_authority_observation(&store, shard, deadline())
        .await
        .expect("the intact second generation observes before preservation");
    assert_eq!(observation.pointer().committed(), Some(second_committed));
    let second_history = PublicationHistory::new(shard, second_committed).unwrap();
    let second_history_bytes = second_history.encode().unwrap();
    let second_history_key = history_key(shard, second_committed.generation()).unwrap();
    assert_eq!(
        preserve_current_history(&store, &observation, deadline())
            .await
            .expect("preserve the second-generation QHIS")
            .expect("committed second generation"),
        ContentDescriptor::of(&second_history_bytes)
    );
    let (stored_second_history, second_history_etag) = root_exact(&fixture, &second_history_key);
    assert_eq!(stored_second_history, second_history_bytes);

    let third = intent_for(
        shard,
        RemoteBaseGeneration::Committed(
            RemoteGeneration::new(2, second_committed.manifest()).unwrap(),
        ),
        3,
        4,
        b"real manifest 3",
        0xa7,
        owner(),
    );
    let third_committed = third.committed().unwrap();
    create_or_confirm_intent(&store, &third, deadline())
        .await
        .expect("create third intent");
    root_put_pointer(
        &fixture,
        &pointer_with_third(shard, first_committed, second_committed, third_committed),
    );
    let third_pointer_bytes = fixture.root_get(&current_path).body;
    let third_pointer_etag = fixture
        .root_etag(&current_path)
        .expect("third pointer ETag");
    assert_ne!(third_pointer_bytes, pointer_bytes);

    // An absent-intent second-generation challenger exercises the historical
    // generation-two winner path instead of the original-intent read.
    let second_challenger = intent_for(
        shard,
        RemoteBaseGeneration::Committed(
            RemoteGeneration::new(1, first_committed.manifest()).unwrap(),
        ),
        2,
        3,
        b"real manifest 2",
        0xa8,
        owner(),
    );
    assert_eq!(second_challenger.generation(), second.generation());
    assert_ne!(second_challenger.publication_id(), second.publication_id());
    assert_ne!(second_challenger.committed().unwrap(), second_committed);
    let second_challenger_key = intent_key(
        shard,
        CommittedGenerationId::new(second_challenger.generation()).unwrap(),
        second_challenger.publication_id(),
    )
    .unwrap();
    assert_eq!(fixture.root_get(second_challenger_key.as_str()).status, 404);

    // Intact three-generation state: both historical branches and the current
    // attempt confirm.
    r4_generation_three_intact(
        &fixture,
        &store,
        shard,
        &current_path,
        &third_pointer_bytes,
        &third_pointer_etag,
        &first,
        &second,
        &third,
        &challenger,
        &second_challenger,
        first_committed,
        second_committed,
    )
    .await;

    // Missing generation-one QHIS fails the generation-one absent-intent
    // challenger and the generation-two historical proof, while the
    // generation-three observation and current attempt stay valid.
    assert!(matches!(
        fixture.root_delete(history_path).status,
        200 | 204
    ));
    r4_assert_reconcile_error(&store, &[&challenger, &second_challenger], true).await;
    r4_assert_reconcile_error(&store, &[&second], true).await;
    assert_current_unchanged(
        &fixture,
        &current_path,
        &third_pointer_bytes,
        &third_pointer_etag,
    );
    assert_eq!(
        read_authority_observation(&store, shard, deadline())
            .await
            .expect("the third generation still observes")
            .pointer()
            .committed(),
        Some(third_committed)
    );
    assert_eq!(
        reconcile_attempt(&store, &third, deadline()).await.unwrap(),
        ReconcileOutcome::CommittedCurrent
    );
    assert_eq!(fixture.root_put(history_path, &history_bytes).status, 200);
    r4_generation_three_intact(
        &fixture,
        &store,
        shard,
        &current_path,
        &third_pointer_bytes,
        &third_pointer_etag,
        &first,
        &second,
        &third,
        &challenger,
        &second_challenger,
        first_committed,
        second_committed,
    )
    .await;

    // Corrupt generation-one QHIS has the same closed outcome.
    assert_eq!(
        fixture.root_put(history_path, b"corrupt history").status,
        200
    );
    r4_assert_reconcile_error(&store, &[&challenger, &second_challenger, &second], false).await;
    assert_current_unchanged(
        &fixture,
        &current_path,
        &third_pointer_bytes,
        &third_pointer_etag,
    );
    assert_eq!(
        read_authority_observation(&store, shard, deadline())
            .await
            .expect("the third generation still observes")
            .pointer()
            .committed(),
        Some(third_committed)
    );
    assert_eq!(fixture.root_put(history_path, &history_bytes).status, 200);
    r4_generation_three_intact(
        &fixture,
        &store,
        shard,
        &current_path,
        &third_pointer_bytes,
        &third_pointer_etag,
        &first,
        &second,
        &third,
        &challenger,
        &second_challenger,
        first_committed,
        second_committed,
    )
    .await;

    // Missing generation-one bound QINT fails the same historical branches and
    // leaves the generation-three observation valid.
    assert!(matches!(fixture.root_delete(first_path).status, 200 | 204));
    r4_assert_reconcile_error(&store, &[&challenger, &second_challenger, &second], true).await;
    assert_current_unchanged(
        &fixture,
        &current_path,
        &third_pointer_bytes,
        &third_pointer_etag,
    );
    assert_eq!(
        read_authority_observation(&store, shard, deadline())
            .await
            .expect("the third generation still observes")
            .pointer()
            .committed(),
        Some(third_committed)
    );
    assert_eq!(fixture.root_put(first_path, &first_bytes).status, 200);
    r4_generation_three_intact(
        &fixture,
        &store,
        shard,
        &current_path,
        &third_pointer_bytes,
        &third_pointer_etag,
        &first,
        &second,
        &third,
        &challenger,
        &second_challenger,
        first_committed,
        second_committed,
    )
    .await;

    // Corrupt generation-one bound QINT has the same closed outcome.
    assert_eq!(fixture.root_put(first_path, b"corrupt intent").status, 200);
    r4_assert_reconcile_error(&store, &[&challenger, &second_challenger, &second], false).await;
    assert_current_unchanged(
        &fixture,
        &current_path,
        &third_pointer_bytes,
        &third_pointer_etag,
    );
    assert_eq!(
        read_authority_observation(&store, shard, deadline())
            .await
            .expect("the third generation still observes")
            .pointer()
            .committed(),
        Some(third_committed)
    );
    assert_eq!(fixture.root_put(first_path, &first_bytes).status, 200);
    r4_generation_three_intact(
        &fixture,
        &store,
        shard,
        &current_path,
        &third_pointer_bytes,
        &third_pointer_etag,
        &first,
        &second,
        &third,
        &challenger,
        &second_challenger,
        first_committed,
        second_committed,
    )
    .await;

    // No G1 path performed an ordinary put, a CAS or a delete on CURRENT.
    assert_eq!(store.counts(), (0, 0, 0));
    assert_current_unchanged(
        &fixture,
        &current_path,
        &third_pointer_bytes,
        &third_pointer_etag,
    );
    // The preserved second-generation QHIS was never rewritten.
    assert_eq!(
        root_exact(&fixture, &second_history_key),
        (second_history_bytes, second_history_etag)
    );
}
