//! D04-P2 real-boundary acceptance: etcd catalog/control + RustFS authority.
//!
//! These tests are `#[ignore]`d by default and selected only by
//! `bash tests/distributed/run-publication.sh` through the pinned RustFS runner.
//! Each case starts an owned authenticated three-member etcd cluster and a fresh
//! owned RustFS bucket/IAM fixture. The production Coordinator receives only an
//! explicitly qualified scoped Authority `S3ObjectStore`; root credentials are
//! fixture-only for provisioning, independent bytes/ETag reads, deliberate
//! corruption and owned cleanup.

#![allow(dead_code)]

mod control;
mod support;

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Duration;

use sha2::{Digest, Sha256};

use quervant_core::contract::document::Cardinality;
use quervant_core::contract::schema::{FieldDefinition, FieldOptions, Schema};
use quervant_core::contract::value::FieldType;

use quervant_distributed::catalog::{
    ClusterId, EntryVersion, EtcdCatalog, IndexId, IndexName, LogicalShardId, OperationId,
    ProvisioningOperationId, RoutingTopology,
};
use quervant_distributed::control::{
    BeginOutcome, ConfirmOutcome, ControlError, Coordinator, CoordinatorId, CoordinatorTick,
    FinishOutcome, bootstrap_control,
};
use quervant_objectstore::{
    ConditionalObjectStore, ConditionalWriteError, ContentDescriptor, ObjectKey, ObjectMetadata,
    ObjectStore, ObjectStoreCapabilities, ObjectStoreError, PutOutcome, PutPrecondition, S3Config,
    S3ObjectStore, TransferLimits, VersionedObject, rustfs_reference_capabilities,
};

use control::fixture::{ClusterFixture, RawRecord, RawSnapshot};
use control::pki::Leaf;
use support::publication::PublicationFixture;

const CID_BYTES: [u8; 16] = [0x21; 16];
const LEADER_KEY: &[u8] = b"/quervant/v1/control/leader";

fn cid() -> ClusterId {
    ClusterId::from_bytes(CID_BYTES).unwrap()
}

fn simple_schema() -> Schema {
    let n = FieldDefinition::new(
        "n",
        FieldType::U64,
        Cardinality::Single,
        FieldOptions::new(false, true, false),
    );
    Schema::new(vec![n], None).unwrap()
}

fn name(text: &str) -> IndexName {
    IndexName::new(text).unwrap()
}

fn op(byte: u8) -> OperationId {
    OperationId::from_bytes([byte; 16]).unwrap()
}

fn provisioning_op(byte: u8) -> ProvisioningOperationId {
    ProvisioningOperationId::new(op(byte))
}

fn logical_shard(index: IndexId, shard: u32) -> LogicalShardId {
    RoutingTopology::new(2)
        .unwrap()
        .shard(cid(), index, shard)
        .unwrap()
}

// ---------------------------------------------------------------------------
// Independent durable-record oracles.
// ---------------------------------------------------------------------------

fn qcat(kind: u8, body: &[u8]) -> Vec<u8> {
    let mut frame = b"QCAT".to_vec();
    frame.extend_from_slice(&1u16.to_be_bytes());
    frame.push(kind);
    frame.push(0);
    frame.extend_from_slice(&u32::try_from(body.len()).unwrap().to_be_bytes());
    frame.extend_from_slice(body);
    let mut hasher = Sha256::new();
    hasher.update(b"quervant-catalog-record-v1\0");
    hasher.update(&frame);
    frame.extend_from_slice(&hasher.finalize());
    frame
}

fn initial_grant(index: IndexId, shard: u32) -> Vec<u8> {
    let mut body = CID_BYTES.to_vec();
    body.extend_from_slice(&index.get().to_be_bytes());
    body.extend_from_slice(&shard.to_be_bytes());
    body.extend_from_slice(&1u64.to_be_bytes());
    body.push(0);
    qcat(7, &body)
}

fn initial_recovery(index: IndexId, shard: u32) -> Vec<u8> {
    let mut body = CID_BYTES.to_vec();
    body.extend_from_slice(&index.get().to_be_bytes());
    body.extend_from_slice(&shard.to_be_bytes());
    body.extend_from_slice(&1u64.to_be_bytes());
    body.push(1);
    body.push(0);
    qcat(8, &body)
}

/// Independently assemble the exact canonical initial QPUB v1 bytes.
fn initial_qpub(shard: LogicalShardId) -> Vec<u8> {
    let mut frame = b"QPUB".to_vec();
    frame.extend_from_slice(&1u16.to_be_bytes());
    frame.extend_from_slice(&[0, 0]);
    frame.extend_from_slice(shard.cluster().as_bytes());
    frame.extend_from_slice(&shard.index().get().to_be_bytes());
    frame.extend_from_slice(&shard.shard().to_be_bytes());
    frame.extend_from_slice(&1u64.to_be_bytes()); // pointer revision
    frame.extend_from_slice(&1u64.to_be_bytes()); // recovery generation
    frame.push(1); // NORMAL
    frame.push(0); // no recovery operation
    frame.push(0); // no installed owner
    frame.push(0); // no committed generation
    let mut hasher = Sha256::new();
    hasher.update(b"quervant-publication-pointer-v1\0");
    hasher.update(&frame);
    frame.extend_from_slice(&hasher.finalize());
    frame
}

/// Re-seal a structurally valid QPUB body after a deliberate revision change.
fn reseal_qpub(mut frame: Vec<u8>) -> Vec<u8> {
    let body = frame.len() - 32;
    let mut hasher = Sha256::new();
    hasher.update(b"quervant-publication-pointer-v1\0");
    hasher.update(&frame[..body]);
    frame.truncate(body);
    frame.extend_from_slice(&hasher.finalize());
    frame
}

fn progress_key(index: IndexId) -> Vec<u8> {
    format!("/quervant/v1/catalog/provisioning/{index}").into_bytes()
}

fn index_key(index: IndexId) -> Vec<u8> {
    format!("/quervant/v1/catalog/indexes/{index}").into_bytes()
}

fn grant_key(index: IndexId, shard: u32) -> Vec<u8> {
    format!("/quervant/v1/publication/grants/{index}/{shard:08x}").into_bytes()
}

fn recovery_key(index: IndexId, shard: u32) -> Vec<u8> {
    format!("/quervant/v1/publication/recovery/{index}/{shard:08x}").into_bytes()
}

fn index_lifecycle_offset(value: &[u8]) -> usize {
    // QCAT frame 12, cluster 16, index 8, one-byte name length, name bytes.
    let name_len = usize::from(value[36]);
    12 + 16 + 8 + 1 + name_len
}

fn lifecycle_tag(value: &[u8]) -> u8 {
    value[index_lifecycle_offset(value)]
}

const PROVISIONING_BITMAP_LEN: usize = 12 + 16 + 8 + 16 + 8 + 32 + 4 + 2 + 8;

fn bitmap(value: &[u8]) -> Vec<u8> {
    let len = u16::from_be_bytes(
        value[PROVISIONING_BITMAP_LEN..PROVISIONING_BITMAP_LEN + 2]
            .try_into()
            .unwrap(),
    );
    value[PROVISIONING_BITMAP_LEN + 2..PROVISIONING_BITMAP_LEN + 2 + usize::from(len)].to_vec()
}

fn record<'a>(snapshot: &'a RawSnapshot, key: &[u8]) -> &'a RawRecord {
    snapshot
        .records
        .get(key)
        .unwrap_or_else(|| panic!("missing raw record {key:?}"))
}

fn pointer_path(fixture: &PublicationFixture, shard: usize) -> String {
    fixture.layouts[shard].full("authority/CURRENT")
}

// ---------------------------------------------------------------------------
// Fixture helpers.
// ---------------------------------------------------------------------------

async fn bootstrap_d02(fixture: &ClusterFixture) -> (IndexId, EntryVersion) {
    let _ = EtcdCatalog::bootstrap_new(fixture.config(&fixture.pki.catalog_bootstrap))
        .await
        .expect("D02 bootstrap");
    let mut catalog = EtcdCatalog::open(fixture.config(&fixture.pki.catalog_writer))
        .await
        .expect("D02 open");
    let receipt = catalog
        .create(op(1), name("alpha"), &simple_schema(), 2)
        .await
        .expect("create alpha");
    (receipt.index_id(), receipt.entry_version())
}

async fn bootstrap_control_or_panic(fixture: &ClusterFixture) {
    bootstrap_control(fixture.endpoints(&fixture.pki.bootstrap))
        .await
        .expect("control bootstrap");
}

fn coordinator(fixture: &ClusterFixture, leaf: &Leaf, id: u64) -> Coordinator {
    Coordinator::new(fixture.endpoints(leaf), CoordinatorId::new(id).unwrap())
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
            Ok(CoordinatorTick::Standby | CoordinatorTick::Stable { .. }) => {}
            Ok(CoordinatorTick::Changed { .. }) => {}
            Err(ControlError::Conflict | ControlError::Unavailable | ControlError::Deadline) => {}
            Err(error) => panic!("unexpected election failure: {error:?}"),
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

/// A forwarding production-store wrapper that counts provider mutations and can
/// hold or alter an acknowledgment after the real call.
struct GuardedStore<S> {
    inner: S,
    creates: AtomicU64,
    swaps: AtomicU64,
    deletes: AtomicU64,
    hold_after_create: AtomicBool,
    uncertain_after_create: AtomicBool,
}

impl<S> GuardedStore<S> {
    fn new(inner: S) -> Self {
        Self {
            inner,
            creates: AtomicU64::new(0),
            swaps: AtomicU64::new(0),
            deletes: AtomicU64::new(0),
            hold_after_create: AtomicBool::new(false),
            uncertain_after_create: AtomicBool::new(false),
        }
    }

    fn hold_next_create(&self) {
        self.hold_after_create.store(true, Ordering::SeqCst);
    }

    fn make_next_create_uncertain(&self) {
        self.uncertain_after_create.store(true, Ordering::SeqCst);
    }

    fn counts(&self) -> (u64, u64, u64) {
        (
            self.creates.load(Ordering::SeqCst),
            self.swaps.load(Ordering::SeqCst),
            self.deletes.load(Ordering::SeqCst),
        )
    }
}

impl<S: ObjectStore> ObjectStore for GuardedStore<S> {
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
        range: Option<quervant_objectstore::ByteRange>,
        limits: &TransferLimits,
    ) -> Result<Vec<u8>, ObjectStoreError> {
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

impl<S: ConditionalObjectStore> ConditionalObjectStore for GuardedStore<S> {
    async fn read_versioned(
        &self,
        key: &ObjectKey,
        limits: &TransferLimits,
    ) -> Result<VersionedObject, ObjectStoreError> {
        self.inner.read_versioned(key, limits).await
    }

    async fn create_if_absent(
        &self,
        key: &ObjectKey,
        content: &ContentDescriptor,
        body: &[u8],
        limits: &TransferLimits,
    ) -> Result<(), ConditionalWriteError> {
        let result = self
            .inner
            .create_if_absent(key, content, body, limits)
            .await;
        self.creates.fetch_add(1, Ordering::SeqCst);
        if result.is_ok() && self.hold_after_create.swap(false, Ordering::SeqCst) {
            std::future::pending::<()>().await;
        }
        if result.is_ok() && self.uncertain_after_create.swap(false, Ordering::SeqCst) {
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
// Positive initialization, exact bytes/ETags and confirmed-state protection.
// ---------------------------------------------------------------------------

#[tokio::test]
#[ignore = "requires owned three-member etcd and pinned RustFS; run tests/distributed/run-publication.sh"]
async fn publication_initialization_creates_exact_authority_on_real_services() {
    let mut cluster = ClusterFixture::start().await;
    let (index, expected) = bootstrap_d02(&cluster).await;
    bootstrap_control_or_panic(&cluster).await;
    let mut coord = coordinator(&cluster, &cluster.pki.coord_a, 1);
    acquire(&mut coord).await;

    let fixture = PublicationFixture::provision("positive", cid(), index, 2).await;
    let operation = provisioning_op(0x41);
    assert_eq!(
        coord
            .begin_provisioning(index, expected, operation)
            .await
            .expect("begin"),
        BeginOutcome::Admitted
    );

    let path0 = pointer_path(&fixture, 0);
    assert_eq!(
        fixture.root_get(&path0).status,
        404,
        "the pointer is absent before initialization"
    );

    let before_init = cluster.root().snapshot(b"/quervant/v1/").await;
    let store0 = GuardedStore::new(fixture.authority_store(0));
    assert_eq!(
        coord
            .initialize_provisioning_shard(index, operation, 0, &store0)
            .await
            .expect("initialize 0"),
        ConfirmOutcome::Confirmed
    );
    assert_eq!(store0.counts(), (1, 0, 0));

    // Independent root bytes and ETag observation.
    let root = fixture.root_get(&path0);
    assert_eq!(root.status, 200);
    let expected_qpub = initial_qpub(logical_shard(index, 0));
    assert_eq!(root.body, expected_qpub);
    let etag = fixture.root_etag(&path0).expect("pointer ETag");
    assert!(!etag.is_empty());

    // Independent raw etcd observations: one bit and both exact generation-1
    // domains in the same guarded progress transaction.
    let after_first = cluster.root().snapshot(b"/quervant/v1/").await;
    assert_eq!(
        after_first.revision,
        before_init.revision + 1,
        "pointer initialization commits exactly one guarded etcd transaction"
    );
    let mut expected_changed = vec![
        progress_key(index),
        grant_key(index, 0),
        recovery_key(index, 0),
    ];
    expected_changed.sort();
    let changed: Vec<Vec<u8>> = after_first
        .records
        .iter()
        .filter(|(key, value)| before_init.records.get(*key) != Some(value))
        .map(|(key, _)| key.clone())
        .collect();
    assert_eq!(
        changed, expected_changed,
        "only the progress bit and both exact generation-1 domains may change"
    );
    let progress_before = record(&before_init, &progress_key(index));
    let progress_after = record(&after_first, &progress_key(index));
    assert_eq!(progress_after.mod_revision, after_first.revision);
    assert_eq!(
        progress_after.create_revision, progress_before.create_revision,
        "Begin created the progress record and progress updates it in place"
    );
    assert_eq!(progress_after.version, progress_before.version + 1);
    assert_eq!(progress_after.lease, 0);
    for key in [grant_key(index, 0), recovery_key(index, 0)] {
        let current = record(&after_first, &key);
        assert_eq!(current.mod_revision, after_first.revision);
        assert_eq!(current.create_revision, after_first.revision);
        assert_eq!(current.version, 1);
        assert_eq!(current.lease, 0, "provisioning records are unleased");
        assert!(
            !before_init.records.contains_key(&key),
            "{key:?} must be newly created, never rewritten"
        );
    }
    assert!(
        before_init
            .records
            .keys()
            .all(|key| after_first.records.contains_key(key)),
        "pointer initialization must not delete a durable record"
    );
    assert_eq!(
        bitmap(&record(&after_first, &progress_key(index)).value),
        vec![1]
    );
    assert_eq!(
        record(&after_first, &grant_key(index, 0)).value,
        initial_grant(index, 0)
    );
    assert_eq!(
        record(&after_first, &recovery_key(index, 0)).value,
        initial_recovery(index, 0)
    );

    // Confirmed replay is read-only: no create, no ETag change.
    assert_eq!(
        coord
            .initialize_provisioning_shard(index, operation, 0, &store0)
            .await
            .expect("initialize replay"),
        ConfirmOutcome::AlreadyConfirmed
    );
    assert_eq!(store0.counts(), (1, 0, 0));
    assert_eq!(fixture.root_get(&path0).body, expected_qpub);
    assert_eq!(fixture.root_etag(&path0).as_deref(), Some(etag.as_str()));

    // Incomplete topology blocks Finish before the second shard is confirmed.
    let before_incomplete_finish = cluster.root().snapshot(b"/quervant/v1/").await;
    assert_eq!(
        coord
            .finish_provisioning(index, operation, op(0x43), &store0)
            .await
            .unwrap_err(),
        ControlError::InvalidTransition
    );
    assert_eq!(
        cluster.root().snapshot(b"/quervant/v1/").await.records,
        before_incomplete_finish.records,
        "an incomplete Finish must not write"
    );

    // A confirmed bit with a missing pointer is fail-closed: no recreation.
    assert_eq!(fixture.root_delete(&path0).status, 204);
    assert_eq!(
        coord
            .initialize_provisioning_shard(index, operation, 0, &store0)
            .await
            .unwrap_err(),
        ControlError::MissingAuthority
    );
    assert_eq!(store0.counts(), (1, 0, 0));
    assert_eq!(fixture.root_get(&path0).status, 404);
    assert_eq!(fixture.root_put(&path0, &expected_qpub).status, 200);

    // A confirmed bit with a missing raw etcd domain is corruption, never a
    // pointer create or domain reset.
    let raw_grant = record(
        &cluster.root().snapshot(b"/quervant/v1/").await,
        &grant_key(index, 0),
    )
    .value
    .clone();
    assert!(
        cluster
            .root()
            .try_delete(&grant_key(index, 0))
            .await
            .is_ok()
    );
    assert_eq!(
        coord
            .initialize_provisioning_shard(index, operation, 0, &store0)
            .await
            .unwrap_err(),
        ControlError::CorruptMetadata
    );
    assert_eq!(store0.counts(), (1, 0, 0));
    assert_eq!(fixture.root_get(&path0).body, expected_qpub);
    assert!(
        cluster
            .root()
            .try_put(&grant_key(index, 0), &raw_grant)
            .await
            .is_ok()
    );
    acquire(&mut coord).await;

    // Two expected shards: only after the second exact pointer does Finish
    // provision; the first pointer was never rewritten.
    let store1 = GuardedStore::new(fixture.authority_store(1));
    assert_eq!(
        coord
            .initialize_provisioning_shard(index, operation, 1, &store1)
            .await
            .expect("initialize 1"),
        ConfirmOutcome::Confirmed
    );
    assert_eq!(store1.counts(), (1, 0, 0));
    let after_second = cluster.root().snapshot(b"/quervant/v1/").await;
    assert_eq!(
        bitmap(&record(&after_second, &progress_key(index)).value),
        vec![0b11]
    );
    assert_eq!(
        fixture.root_get(&pointer_path(&fixture, 1)).body,
        initial_qpub(logical_shard(index, 1))
    );

    assert_eq!(
        coord
            .finish_provisioning(index, operation, op(0x42), &store1)
            .await
            .expect("finish"),
        FinishOutcome::Provisioned
    );
    let after_finish = cluster.root().snapshot(b"/quervant/v1/").await;
    assert_eq!(
        lifecycle_tag(&record(&after_finish, &index_key(index)).value),
        5
    );
    assert_eq!(fixture.root_get(&path0).body, expected_qpub);
    assert_eq!(store0.counts(), (1, 0, 0));
    assert_eq!(store1.counts(), (1, 0, 0));

    cluster.finish().await;
}

// ---------------------------------------------------------------------------
// Negative authority images and unqualified adapters.
// ---------------------------------------------------------------------------

#[tokio::test]
#[ignore = "requires owned three-member etcd and pinned RustFS; run tests/distributed/run-publication.sh"]
async fn publication_initialization_never_overwrites_invalid_authority() {
    let mut cluster = ClusterFixture::start().await;
    let (index, expected) = bootstrap_d02(&cluster).await;
    bootstrap_control_or_panic(&cluster).await;
    let mut coord = coordinator(&cluster, &cluster.pki.coord_a, 1);
    acquire(&mut coord).await;

    let fixture = PublicationFixture::provision("negative", cid(), index, 2).await;
    let operation = provisioning_op(0x43);
    coord
        .begin_provisioning(index, expected, operation)
        .await
        .expect("begin");
    let path0 = pointer_path(&fixture, 0);
    let store0 = GuardedStore::new(fixture.authority_store(0));

    let mut noninitial = initial_qpub(logical_shard(index, 0));
    noninitial[36..44].copy_from_slice(&2u64.to_be_bytes());
    let noninitial = reseal_qpub(noninitial);
    let foreign = initial_qpub(logical_shard(index, 1));
    let malformed = vec![0u8; 12];
    let oversized = vec![0u8; 513];
    for (label, bytes) in [
        ("noninitial", noninitial),
        ("foreign shard", foreign),
        ("malformed", malformed),
        ("oversized", oversized),
    ] {
        assert_eq!(
            fixture.root_put(&path0, &bytes).status,
            200,
            "{label} setup"
        );
        let etag = fixture.root_etag(&path0).expect("existing ETag");
        assert_eq!(
            coord
                .initialize_provisioning_shard(index, operation, 0, &store0)
                .await
                .unwrap_err(),
            ControlError::InvalidAuthority,
            "{label}"
        );
        assert_eq!(store0.counts(), (0, 0, 0), "{label}");
        assert_eq!(fixture.root_get(&path0).body, bytes, "{label}");
        assert_eq!(
            fixture.root_etag(&path0).as_deref(),
            Some(etag.as_str()),
            "{label} ETag must not change"
        );
        let raw = cluster.root().snapshot(b"/quervant/v1/").await;
        assert_eq!(
            bitmap(&record(&raw, &progress_key(index)).value),
            vec![0],
            "{label} must not advance progress"
        );
    }

    // An unqualified adapter is rejected before any provider mutation.
    let unqualified = S3ObjectStore::new(
        S3Config::new(
            fixture.http.endpoint().to_owned(),
            fixture.http.region().to_owned(),
            fixture.bucket.clone(),
            fixture.authority.access.clone(),
            fixture.authority.secret.clone(),
        )
        .with_capabilities(rustfs_reference_capabilities()),
    )
    .expect("valid unqualified configuration");
    assert_eq!(
        coord
            .initialize_provisioning_shard(index, operation, 1, &unqualified)
            .await
            .unwrap_err(),
        ControlError::Unavailable
    );
    assert_eq!(fixture.root_get(&pointer_path(&fixture, 1)).status, 404);

    cluster.finish().await;
}

// ---------------------------------------------------------------------------
// Crash window, stale leadership, and successor convergence.
// ---------------------------------------------------------------------------

#[tokio::test]
#[ignore = "requires owned three-member etcd and pinned RustFS; run tests/distributed/run-publication.sh"]
async fn publication_initialization_resumes_after_crash_between_create_and_progress() {
    let mut cluster = ClusterFixture::start().await;
    let (index, expected) = bootstrap_d02(&cluster).await;
    bootstrap_control_or_panic(&cluster).await;
    let mut first = coordinator(&cluster, &cluster.pki.coord_a, 1);
    acquire(&mut first).await;

    let fixture = PublicationFixture::provision("crash", cid(), index, 2).await;
    let operation = provisioning_op(0x44);
    first
        .begin_provisioning(index, expected, operation)
        .await
        .expect("begin");

    // A stale (revoked) leader lease fences initialization before any create.
    let leader = record(&cluster.root().snapshot(b"/quervant/v1/").await, LEADER_KEY).clone();
    assert!(leader.lease > 0);
    assert!(cluster.root().try_revoke_lease(leader.lease).await.is_ok());
    let store = GuardedStore::new(fixture.authority_store(0));
    assert_eq!(
        first
            .initialize_provisioning_shard(index, operation, 0, &store)
            .await
            .unwrap_err(),
        ControlError::NotLeader
    );
    assert_eq!(store.counts(), (0, 0, 0));
    assert_eq!(fixture.root_get(&pointer_path(&fixture, 0)).status, 404);

    // Re-acquire, then crash the first Coordinator after the real RustFS create
    // and before any etcd progress.
    acquire(&mut first).await;
    store.hold_next_create();
    let interrupted = tokio::time::timeout(
        Duration::from_secs(3),
        first.initialize_provisioning_shard(index, operation, 0, &store),
    )
    .await;
    assert!(interrupted.is_err(), "the held create must be dropped");
    assert_eq!(store.counts(), (1, 0, 0));

    let expected_qpub = initial_qpub(logical_shard(index, 0));
    assert_eq!(
        fixture.root_get(&pointer_path(&fixture, 0)).body,
        expected_qpub
    );
    let after_crash = cluster.root().snapshot(b"/quervant/v1/").await;
    assert_eq!(
        bitmap(&record(&after_crash, &progress_key(index)).value),
        vec![0],
        "crash between stores must leave the bit unset"
    );
    assert!(!after_crash.records.contains_key(&grant_key(index, 0)));
    assert!(!after_crash.records.contains_key(&recovery_key(index, 0)));

    // Drop the first handle and remove its still-live lease so a new
    // Coordinator is elected. The QPUB and catalog records are untouched.
    drop(first);
    let leader = record(&cluster.root().snapshot(b"/quervant/v1/").await, LEADER_KEY).clone();
    if leader.lease > 0 {
        assert!(cluster.root().try_revoke_lease(leader.lease).await.is_ok());
    }
    let mut successor = coordinator(&cluster, &cluster.pki.coord_b, 2);
    acquire(&mut successor).await;

    // The successor converges from fresh observations and does not create a
    // second pointer.
    let successor_store = GuardedStore::new(fixture.authority_store(0));
    assert_eq!(
        successor
            .initialize_provisioning_shard(index, operation, 0, &successor_store)
            .await
            .expect("successor initialize 0"),
        ConfirmOutcome::Confirmed
    );
    assert_eq!(successor_store.counts(), (0, 0, 0));
    assert_eq!(
        fixture.root_get(&pointer_path(&fixture, 0)).body,
        expected_qpub
    );
    let resumed = cluster.root().snapshot(b"/quervant/v1/").await;
    assert_eq!(
        bitmap(&record(&resumed, &progress_key(index)).value),
        vec![1]
    );
    assert_eq!(
        record(&resumed, &grant_key(index, 0)).value,
        initial_grant(index, 0)
    );
    assert_eq!(
        record(&resumed, &recovery_key(index, 0)).value,
        initial_recovery(index, 0)
    );

    let store1 = GuardedStore::new(fixture.authority_store(1));
    assert_eq!(
        successor
            .initialize_provisioning_shard(index, operation, 1, &store1)
            .await
            .expect("successor initialize 1"),
        ConfirmOutcome::Confirmed
    );
    assert_eq!(
        successor
            .finish_provisioning(index, operation, op(0x45), &store1)
            .await
            .expect("successor finish"),
        FinishOutcome::Provisioned
    );
    let finished = cluster.root().snapshot(b"/quervant/v1/").await;
    assert_eq!(
        lifecycle_tag(&record(&finished, &index_key(index)).value),
        5
    );
    assert_eq!(
        fixture.root_get(&pointer_path(&fixture, 1)).body,
        initial_qpub(logical_shard(index, 1))
    );
    assert_eq!(store.counts(), (1, 0, 0));
    assert_eq!(successor_store.counts(), (0, 0, 0));
    assert_eq!(store1.counts(), (1, 0, 0));

    cluster.finish().await;
}

// ---------------------------------------------------------------------------
// Lost create acknowledgment is reconciled from the real provider image.
// ---------------------------------------------------------------------------

#[tokio::test]
#[ignore = "requires owned three-member etcd and pinned RustFS; run tests/distributed/run-publication.sh"]
async fn publication_initialization_reconciles_a_lost_create_acknowledgment() {
    let mut cluster = ClusterFixture::start().await;
    let (index, expected) = bootstrap_d02(&cluster).await;
    bootstrap_control_or_panic(&cluster).await;
    let mut coord = coordinator(&cluster, &cluster.pki.coord_a, 1);
    acquire(&mut coord).await;

    let fixture = PublicationFixture::provision("lost-ack", cid(), index, 1).await;
    let operation = provisioning_op(0x46);
    coord
        .begin_provisioning(index, expected, operation)
        .await
        .expect("begin");
    let store = GuardedStore::new(fixture.authority_store(0));
    store.make_next_create_uncertain();
    assert_eq!(
        coord
            .initialize_provisioning_shard(index, operation, 0, &store)
            .await
            .expect("lost acknowledgment reconciles"),
        ConfirmOutcome::Confirmed
    );
    assert_eq!(store.counts(), (1, 0, 0));
    assert_eq!(
        fixture.root_get(&pointer_path(&fixture, 0)).body,
        initial_qpub(logical_shard(index, 0))
    );
    let raw = cluster.root().snapshot(b"/quervant/v1/").await;
    assert_eq!(bitmap(&record(&raw, &progress_key(index)).value), vec![1]);

    cluster.finish().await;
}
