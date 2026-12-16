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

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Duration;

use sha2::{Digest, Sha256};

use quervant_core::contract::document::Cardinality;
use quervant_core::contract::schema::{FieldDefinition, FieldOptions, Schema};
use quervant_core::contract::value::FieldType;

use quervant_distributed::catalog::{
    ClusterId, EntryVersion, EtcdCatalog, IndexId, IndexLifecycle, IndexName, LogicalShardId,
    OperationId, ProvisioningOperationId, RoutingTopology,
};
use quervant_distributed::control::{
    Advertisement, BeginOutcome, ConfirmOutcome, ControlError, ControlReader, Coordinator,
    CoordinatorId, CoordinatorTick, FailureDomain, FinishOutcome, NodeAgent, NodeCapacity, NodeId,
    NodeProfile, NodeTick, PlacementPolicy, RoleMask, bootstrap_control,
};
use quervant_distributed::publication::{GrantId, OwnerEpoch, RecoveryGeneration, WriterGrant};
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

/// Every key whose raw record differs between two independent observations.
fn changed_keys(before: &RawSnapshot, after: &RawSnapshot) -> Vec<Vec<u8>> {
    let mut keys: Vec<Vec<u8>> = after
        .records
        .iter()
        .filter(|(key, value)| before.records.get(*key) != Some(*value))
        .map(|(key, _)| key.clone())
        .collect();
    keys.extend(
        before
            .records
            .keys()
            .filter(|key| !after.records.contains_key(*key))
            .cloned(),
    );
    keys.sort();
    keys
}

/// Independently assemble a canonical kind-8 recovery record with explicit
/// fields so a test can seed a noninitial or otherwise invalid value.
fn recovery_record(
    index: IndexId,
    shard: u32,
    effective_generation: u64,
    phase: u8,
    operation_present: u8,
) -> Vec<u8> {
    let mut body = CID_BYTES.to_vec();
    body.extend_from_slice(&index.get().to_be_bytes());
    body.extend_from_slice(&shard.to_be_bytes());
    body.extend_from_slice(&effective_generation.to_be_bytes());
    body.push(phase);
    body.push(operation_present);
    qcat(8, &body)
}

/// Independently assemble a canonical kind-7 grant record with explicit fields.
fn grant_record(
    index: IndexId,
    shard: u32,
    recovery_generation: u64,
    presence_flags: u8,
) -> Vec<u8> {
    let mut body = CID_BYTES.to_vec();
    body.extend_from_slice(&index.get().to_be_bytes());
    body.extend_from_slice(&shard.to_be_bytes());
    body.extend_from_slice(&recovery_generation.to_be_bytes());
    body.push(presence_flags);
    qcat(7, &body)
}

fn receipt_key(operation: OperationId) -> Vec<u8> {
    format!("/quervant/v1/catalog/ops/{operation}").into_bytes()
}

fn pointer_path(fixture: &PublicationFixture, shard: u32) -> String {
    fixture.layouts[shard as usize].full("authority/CURRENT")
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
    acquire_within(coord, Duration::from_secs(60)).await;
}

/// Acquire leadership under a caller-provided bound for race-specific cases.
async fn acquire_within(coord: &mut Coordinator, budget: Duration) {
    let deadline = tokio::time::Instant::now() + budget;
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

/// One test-only pause immediately before forwarding a strict create.
///
/// The store signals `arrived` and then waits for `release` under a bounded
/// timeout. The test keeps the far ends of both channels, so a missing release
/// cannot strand fixture cleanup.
struct PreCreatePause {
    arrived: tokio::sync::oneshot::Sender<()>,
    release: tokio::sync::oneshot::Receiver<()>,
}

/// One test-only pause around a forwarded compare-and-swap.
struct CasPause {
    arrived: tokio::sync::oneshot::Sender<()>,
    release: tokio::sync::oneshot::Receiver<()>,
}

/// A forwarding production-store wrapper that counts provider operations and
/// can hold, park or alter an acknowledgment around the real call.
struct GuardedStore<S> {
    inner: S,
    reads: AtomicU64,
    gets: AtomicU64,
    puts: AtomicU64,
    creates: AtomicU64,
    create_successes: AtomicU64,
    create_conflicts: AtomicU64,
    swaps: AtomicU64,
    deletes: AtomicU64,
    hold_after_create: AtomicBool,
    uncertain_after_create: AtomicBool,
    pre_create_pause: Mutex<Option<PreCreatePause>>,
    pre_cas_pause: Mutex<Option<CasPause>>,
    post_cas_pause: Mutex<Option<CasPause>>,
    uncertain_after_cas: AtomicBool,
    fail_next_read: AtomicBool,
}

impl<S> GuardedStore<S> {
    fn new(inner: S) -> Self {
        Self {
            inner,
            reads: AtomicU64::new(0),
            gets: AtomicU64::new(0),
            puts: AtomicU64::new(0),
            creates: AtomicU64::new(0),
            create_successes: AtomicU64::new(0),
            create_conflicts: AtomicU64::new(0),
            swaps: AtomicU64::new(0),
            deletes: AtomicU64::new(0),
            hold_after_create: AtomicBool::new(false),
            uncertain_after_create: AtomicBool::new(false),
            pre_create_pause: Mutex::new(None),
            pre_cas_pause: Mutex::new(None),
            post_cas_pause: Mutex::new(None),
            uncertain_after_cas: AtomicBool::new(false),
            fail_next_read: AtomicBool::new(false),
        }
    }

    fn hold_next_create(&self) {
        self.hold_after_create.store(true, Ordering::SeqCst);
    }

    fn make_next_create_uncertain(&self) {
        self.uncertain_after_create.store(true, Ordering::SeqCst);
    }

    /// Arm a one-shot pause before the next forwarded strict create.
    ///
    /// Returns the arrival receiver and the release sender. Only one pause may
    /// be armed at a time.
    fn arm_pre_create_pause(
        &self,
    ) -> (
        tokio::sync::oneshot::Receiver<()>,
        tokio::sync::oneshot::Sender<()>,
    ) {
        let (arrived, arrived_rx) = tokio::sync::oneshot::channel();
        let (release_tx, release) = tokio::sync::oneshot::channel();
        let mut slot = self.pre_create_pause.lock().expect("pre-create pause lock");
        assert!(slot.is_none(), "only one pre-create pause may be armed");
        *slot = Some(PreCreatePause { arrived, release });
        (arrived_rx, release_tx)
    }

    /// Arm a one-shot pause before the next forwarded compare-and-swap.
    fn arm_pre_cas_pause(
        &self,
    ) -> (
        tokio::sync::oneshot::Receiver<()>,
        tokio::sync::oneshot::Sender<()>,
    ) {
        Self::arm_cas_pause(&self.pre_cas_pause, "pre-CAS")
    }

    /// Arm a one-shot pause after the real compare-and-swap, before its
    /// acknowledgment is returned to the caller.
    fn arm_post_cas_pause(
        &self,
    ) -> (
        tokio::sync::oneshot::Receiver<()>,
        tokio::sync::oneshot::Sender<()>,
    ) {
        Self::arm_cas_pause(&self.post_cas_pause, "post-CAS")
    }

    fn arm_cas_pause(
        slot: &Mutex<Option<CasPause>>,
        label: &str,
    ) -> (
        tokio::sync::oneshot::Receiver<()>,
        tokio::sync::oneshot::Sender<()>,
    ) {
        let (arrived, arrived_rx) = tokio::sync::oneshot::channel();
        let (release_tx, release) = tokio::sync::oneshot::channel();
        let mut slot = slot.lock().expect("CAS pause lock");
        assert!(slot.is_none(), "only one {label} pause may be armed");
        *slot = Some(CasPause { arrived, release });
        (arrived_rx, release_tx)
    }

    /// Suppress the acknowledgment of the next applied CAS as an unknown
    /// provider outcome (the real CAS is still forwarded exactly once).
    fn make_next_cas_uncertain(&self) {
        self.uncertain_after_cas.store(true, Ordering::SeqCst);
    }

    /// Make the next versioned-read attempt fail before it is forwarded.
    ///
    /// The injected fault returns `Backend` before the production adapter is
    /// called and before the forwarded-read counter increases, so that attempt
    /// is not provider evidence.
    fn fail_next_versioned_read(&self) {
        self.fail_next_read.store(true, Ordering::SeqCst);
    }

    fn counts(&self) -> (u64, u64, u64) {
        (
            self.creates.load(Ordering::SeqCst),
            self.swaps.load(Ordering::SeqCst),
            self.deletes.load(Ordering::SeqCst),
        )
    }

    fn read_counts(&self) -> (u64, u64) {
        (
            self.reads.load(Ordering::SeqCst),
            self.gets.load(Ordering::SeqCst),
        )
    }

    fn mutation_counts(&self) -> (u64, u64, u64) {
        (
            self.puts.load(Ordering::SeqCst),
            self.swaps.load(Ordering::SeqCst),
            self.deletes.load(Ordering::SeqCst),
        )
    }

    fn create_outcomes(&self) -> (u64, u64) {
        (
            self.create_successes.load(Ordering::SeqCst),
            self.create_conflicts.load(Ordering::SeqCst),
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
        self.puts.fetch_add(1, Ordering::SeqCst);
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

impl<S: ConditionalObjectStore> ConditionalObjectStore for GuardedStore<S> {
    async fn read_versioned(
        &self,
        key: &ObjectKey,
        limits: &TransferLimits,
    ) -> Result<VersionedObject, ObjectStoreError> {
        if self.fail_next_read.swap(false, Ordering::SeqCst) {
            return Err(ObjectStoreError::Backend {
                detail: "injected reconciliation read failure".to_owned(),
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
        // Take any channel or lock state before awaiting so a parked call never
        // holds the mutex. The arrival signal and release wait are bounded.
        let pause = self
            .pre_create_pause
            .lock()
            .expect("pre-create pause lock")
            .take();
        if let Some(pause) = pause {
            let _ = pause.arrived.send(());
            let _ = tokio::time::timeout(Duration::from_secs(10), pause.release).await;
        }
        // Count only forwarded provider submissions, never a parked call.
        self.creates.fetch_add(1, Ordering::SeqCst);
        let result = self
            .inner
            .create_if_absent(key, content, body, limits)
            .await;
        match &result {
            Ok(()) => {
                self.create_successes.fetch_add(1, Ordering::SeqCst);
            }
            Err(ConditionalWriteError::Conflict) => {
                self.create_conflicts.fetch_add(1, Ordering::SeqCst);
            }
            Err(_) => {}
        }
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
        // Take any pause out of the lock before awaiting so a parked call never
        // holds the mutex, and signal arrival before the real provider call.
        let pause = self
            .pre_cas_pause
            .lock()
            .expect("pre-CAS pause lock")
            .take();
        if let Some(pause) = pause {
            let _ = pause.arrived.send(());
            let _ = tokio::time::timeout(Duration::from_secs(10), pause.release).await;
        }
        // Count only forwarded provider submissions, never a parked call.
        self.swaps.fetch_add(1, Ordering::SeqCst);
        let result = self
            .inner
            .compare_and_swap(key, expected_version, content, body, limits)
            .await;
        let pause = self
            .post_cas_pause
            .lock()
            .expect("post-CAS pause lock")
            .take();
        if let Some(pause) = pause {
            let _ = pause.arrived.send(());
            let _ = tokio::time::timeout(Duration::from_secs(10), pause.release).await;
        }
        if result.is_ok() && self.uncertain_after_cas.swap(false, Ordering::SeqCst) {
            return Err(ConditionalWriteError::OutcomeUnknown(
                ObjectStoreError::Timeout,
            ));
        }
        result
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

// ---------------------------------------------------------------------------
// Pre-admission rejection, overlapping initializers, partial domains and a
// complete-bitmap Finish gate.
// ---------------------------------------------------------------------------

#[tokio::test]
#[ignore = "requires owned three-member etcd and pinned RustFS; run tests/distributed/run-publication.sh"]
async fn publication_initialization_rejects_unadmitted_real_services() {
    let mut cluster = ClusterFixture::start().await;
    let (index, expected) = bootstrap_d02(&cluster).await;
    bootstrap_control_or_panic(&cluster).await;
    let mut coord = coordinator(&cluster, &cluster.pki.coord_a, 1);
    acquire(&mut coord).await;

    let fixture = PublicationFixture::provision("unadmitted", cid(), index, 2).await;
    let operation = provisioning_op(0x47);
    let path0 = pointer_path(&fixture, 0);
    let store0 = GuardedStore::new(fixture.authority_store(0));

    // No durable bound admission yet: the initialization must fail before any
    // provider read or mutation and must leave the catalog untouched.
    let before_rejection = cluster.root().snapshot(b"/quervant/v1/").await;
    assert_eq!(fixture.root_get(&path0).status, 404);
    assert_eq!(
        coord
            .initialize_provisioning_shard(index, operation, 0, &store0)
            .await
            .unwrap_err(),
        ControlError::InvalidLifecycle
    );
    assert_eq!(store0.read_counts(), (0, 0));
    assert_eq!(store0.mutation_counts(), (0, 0, 0));
    assert_eq!(fixture.root_get(&path0).status, 404);
    assert_eq!(
        cluster.root().snapshot(b"/quervant/v1/").await.records,
        before_rejection.records,
        "a rejected unadmitted call must not write metadata"
    );

    // Bind one exact operation durably, then reject a different operation
    // without observing or creating authority.
    assert_eq!(
        coord
            .begin_provisioning(index, expected, operation)
            .await
            .expect("begin"),
        BeginOutcome::Admitted
    );
    let after_begin = cluster.root().snapshot(b"/quervant/v1/").await;
    assert_eq!(
        bitmap(&record(&after_begin, &progress_key(index)).value),
        vec![0]
    );
    let reads_after_begin = store0.read_counts();
    let mutations_after_begin = store0.mutation_counts();
    assert_eq!(
        coord
            .initialize_provisioning_shard(index, provisioning_op(0x48), 0, &store0)
            .await
            .unwrap_err(),
        ControlError::OperationConflict
    );
    assert_eq!(
        store0.read_counts(),
        reads_after_begin,
        "a wrong bound operation is rejected before any provider read"
    );
    assert_eq!(store0.mutation_counts(), mutations_after_begin);
    assert_eq!(fixture.root_get(&path0).status, 404);
    let after_conflict = cluster.root().snapshot(b"/quervant/v1/").await;
    assert_eq!(
        after_conflict.records, after_begin.records,
        "a wrong bound operation must not write metadata"
    );
    assert_eq!(
        bitmap(&record(&after_conflict, &progress_key(index)).value),
        vec![0]
    );

    // Only the durable bound operation authorizes the exact initial pointer and
    // the guarded progress transaction.
    assert_eq!(
        coord
            .initialize_provisioning_shard(index, operation, 0, &store0)
            .await
            .expect("bound initialize"),
        ConfirmOutcome::Confirmed
    );
    assert_eq!(store0.counts(), (1, 0, 0));
    assert_eq!(
        fixture.root_get(&path0).body,
        initial_qpub(logical_shard(index, 0))
    );
    let after_bound = cluster.root().snapshot(b"/quervant/v1/").await;
    assert_eq!(after_bound.revision, after_conflict.revision + 1);
    assert_eq!(
        bitmap(&record(&after_bound, &progress_key(index)).value),
        vec![1]
    );
    assert_eq!(
        record(&after_bound, &grant_key(index, 0)).value,
        initial_grant(index, 0)
    );
    assert_eq!(
        record(&after_bound, &recovery_key(index, 0)).value,
        initial_recovery(index, 0)
    );

    cluster.finish().await;
}

#[tokio::test]
#[ignore = "requires owned three-member etcd and pinned RustFS; run tests/distributed/run-publication.sh"]
async fn publication_initialization_overlaps_on_real_services() {
    let mut cluster = ClusterFixture::start().await;
    let (index, expected) = bootstrap_d02(&cluster).await;
    bootstrap_control_or_panic(&cluster).await;
    let mut first = coordinator(&cluster, &cluster.pki.coord_a, 1);
    acquire(&mut first).await;

    let fixture = PublicationFixture::provision("overlap", cid(), index, 1).await;
    let operation = provisioning_op(0x49);
    assert_eq!(
        first
            .begin_provisioning(index, expected, operation)
            .await
            .expect("begin"),
        BeginOutcome::Admitted
    );
    let path0 = pointer_path(&fixture, 0);
    assert_eq!(fixture.root_get(&path0).status, 404);
    let before = cluster.root().snapshot(b"/quervant/v1/").await;
    let progress_before = record(&before, &progress_key(index)).clone();
    let first_leader = record(&before, LEADER_KEY).clone();

    // Park A after its fresh etcd plan and absent-pointer read, before the real
    // provider create is forwarded.
    let first_store = GuardedStore::new(fixture.authority_store(0));
    let (first_arrived, first_release) = first_store.arm_pre_create_pause();
    let first_future = first.initialize_provisioning_shard(index, operation, 0, &first_store);
    tokio::pin!(first_future);
    tokio::select! {
        result = &mut first_future => {
            panic!("A completed before its pre-create boundary: {result:?}")
        }
        arrived = first_arrived => arrived.expect("A pre-create arrival"),
    }

    // Revoke A's leader lease while it is parked, then elect B.
    let leader = record(&cluster.root().snapshot(b"/quervant/v1/").await, LEADER_KEY).clone();
    assert!(leader.lease > 0);
    assert!(cluster.root().try_revoke_lease(leader.lease).await.is_ok());
    let mut second = coordinator(&cluster, &cluster.pki.coord_b, 2);
    acquire_within(&mut second, Duration::from_secs(20)).await;
    let after_election = cluster.root().snapshot(b"/quervant/v1/").await;
    let elected_leader = record(&after_election, LEADER_KEY).clone();
    assert_ne!(elected_leader.value, first_leader.value);
    assert!(elected_leader.mod_revision > first_leader.mod_revision);

    // Park B at its own pre-create boundary after the fresh absent-pointer read.
    let second_store = GuardedStore::new(fixture.authority_store(0));
    let (second_arrived, second_release) = second_store.arm_pre_create_pause();
    let second_future = second.initialize_provisioning_shard(index, operation, 0, &second_store);
    tokio::pin!(second_future);
    tokio::select! {
        result = &mut second_future => {
            panic!("B completed before its pre-create boundary: {result:?}")
        }
        arrived = second_arrived => arrived.expect("B pre-create arrival"),
    }

    // Release both overlapping strict creates inside the invocation budget.
    assert!(first_release.send(()).is_ok());
    assert!(second_release.send(()).is_ok());
    let (first_result, second_result) = tokio::join!(&mut first_future, &mut second_future);

    let first_error =
        first_result.expect_err("a revoked leader must never report initialization success");
    assert!(
        matches!(
            first_error,
            ControlError::NotLeader
                | ControlError::LeaseLost
                | ControlError::LeaseUncertain
                | ControlError::Deadline
                | ControlError::AmbiguousWrite
        ),
        "unexpected stale-leader result: {first_error:?}"
    );
    let second_outcome = second_result.expect("B initializer");
    assert!(
        matches!(
            second_outcome,
            ConfirmOutcome::Confirmed | ConfirmOutcome::AlreadyConfirmed
        ),
        "unexpected B outcome: {second_outcome:?}"
    );

    // Exactly one strict create wins across the two forwarded provider calls.
    assert_eq!(
        first_store.counts().0,
        1,
        "A must forward its strict create"
    );
    assert_eq!(
        second_store.counts().0,
        1,
        "B must forward its strict create"
    );
    let (first_successes, first_conflicts) = first_store.create_outcomes();
    let (second_successes, second_conflicts) = second_store.create_outcomes();
    assert_eq!(first_successes + second_successes, 1);
    assert_eq!(first_conflicts + second_conflicts, 1);
    assert_eq!(first_store.mutation_counts(), (0, 0, 0));
    assert_eq!(second_store.mutation_counts(), (0, 0, 0));

    // One surviving exact QPUB with an independently observed ETag.
    let expected_qpub = initial_qpub(logical_shard(index, 0));
    assert_eq!(fixture.root_get(&path0).body, expected_qpub);
    let etag = fixture.root_etag(&path0).expect("pointer ETag");
    assert!(!etag.is_empty());

    // Exactly one guarded progress transition, after B's election and never as
    // an A transaction: both exact initial domains and the bit share its
    // revision.
    let after = cluster.root().snapshot(b"/quervant/v1/").await;
    let progress_after = record(&after, &progress_key(index));
    assert_eq!(
        bitmap(&progress_after.value),
        vec![1],
        "the durable bitmap advances exactly once"
    );
    assert_eq!(
        progress_after.create_revision,
        progress_before.create_revision
    );
    assert_eq!(progress_after.version, progress_before.version + 1);
    assert_eq!(progress_after.mod_revision, after.revision);
    assert!(
        progress_after.mod_revision > elected_leader.mod_revision,
        "progress must commit after B's leader record, never as A's stale transaction"
    );
    assert_eq!(progress_after.lease, 0);
    for key in [grant_key(index, 0), recovery_key(index, 0)] {
        let current = record(&after, &key);
        assert_eq!(current.mod_revision, after.revision);
        assert_eq!(current.create_revision, after.revision);
        assert_eq!(current.version, 1);
        assert_eq!(current.lease, 0);
        assert!(!before.records.contains_key(&key));
    }
    assert_eq!(
        record(&after, &grant_key(index, 0)).value,
        initial_grant(index, 0)
    );
    assert_eq!(
        record(&after, &recovery_key(index, 0)).value,
        initial_recovery(index, 0)
    );

    cluster.finish().await;
}

#[tokio::test]
#[ignore = "requires owned three-member etcd and pinned RustFS; run tests/distributed/run-publication.sh"]
async fn publication_initialization_preserves_partial_domains_on_real_services() {
    let mut cluster = ClusterFixture::start().await;
    let (index, expected) = bootstrap_d02(&cluster).await;
    bootstrap_control_or_panic(&cluster).await;
    let mut coord = coordinator(&cluster, &cluster.pki.coord_a, 1);
    acquire(&mut coord).await;

    let fixture = PublicationFixture::provision("partial", cid(), index, 2).await;
    let operation = provisioning_op(0x4a);
    assert_eq!(
        coord
            .begin_provisioning(index, expected, operation)
            .await
            .expect("begin"),
        BeginOutcome::Admitted
    );

    // Seed exactly one canonical initial domain for each shard and leave its
    // counterpart absent. These are test-root fixtures, not production writes.
    assert!(
        cluster
            .root()
            .try_put(&grant_key(index, 0), &initial_grant(index, 0))
            .await
            .is_ok()
    );
    assert!(
        cluster
            .root()
            .try_put(&recovery_key(index, 1), &initial_recovery(index, 1))
            .await
            .is_ok()
    );
    let seeded = cluster.root().snapshot(b"/quervant/v1/").await;
    let seeded_grant = record(&seeded, &grant_key(index, 0)).clone();
    let seeded_recovery = record(&seeded, &recovery_key(index, 1)).clone();
    assert!(!seeded.records.contains_key(&recovery_key(index, 0)));
    assert!(!seeded.records.contains_key(&grant_key(index, 1)));

    // Shard 0 already has an exact grant: only its recovery and the bit may be
    // written, in one guarded transaction.
    let store0 = GuardedStore::new(fixture.authority_store(0));
    let before0 = cluster.root().snapshot(b"/quervant/v1/").await;
    assert_eq!(
        coord
            .initialize_provisioning_shard(index, operation, 0, &store0)
            .await
            .expect("initialize partial shard 0"),
        ConfirmOutcome::Confirmed
    );
    assert_eq!(store0.counts(), (1, 0, 0));
    assert_eq!(store0.mutation_counts(), (0, 0, 0));
    assert_eq!(
        fixture.root_get(&pointer_path(&fixture, 0)).body,
        initial_qpub(logical_shard(index, 0))
    );
    let after0 = cluster.root().snapshot(b"/quervant/v1/").await;
    assert_eq!(after0.revision, before0.revision + 1);
    let mut expected0 = vec![progress_key(index), recovery_key(index, 0)];
    expected0.sort();
    assert_eq!(changed_keys(&before0, &after0), expected0);
    assert_eq!(record(&after0, &grant_key(index, 0)), &seeded_grant);
    assert_eq!(
        record(&after0, &recovery_key(index, 0)).value,
        initial_recovery(index, 0)
    );
    for key in [progress_key(index), recovery_key(index, 0)] {
        assert_eq!(record(&after0, &key).mod_revision, after0.revision);
    }
    assert_eq!(
        bitmap(&record(&after0, &progress_key(index)).value),
        vec![1]
    );

    // Shard 1 already has an exact recovery: only its grant and the bit may be
    // written, in one guarded transaction.
    let store1 = GuardedStore::new(fixture.authority_store(1));
    let before1 = cluster.root().snapshot(b"/quervant/v1/").await;
    assert_eq!(
        coord
            .initialize_provisioning_shard(index, operation, 1, &store1)
            .await
            .expect("initialize partial shard 1"),
        ConfirmOutcome::Confirmed
    );
    assert_eq!(store1.counts(), (1, 0, 0));
    assert_eq!(store1.mutation_counts(), (0, 0, 0));
    assert_eq!(
        fixture.root_get(&pointer_path(&fixture, 1)).body,
        initial_qpub(logical_shard(index, 1))
    );
    let after1 = cluster.root().snapshot(b"/quervant/v1/").await;
    assert_eq!(after1.revision, before1.revision + 1);
    let mut expected1 = vec![progress_key(index), grant_key(index, 1)];
    expected1.sort();
    assert_eq!(changed_keys(&before1, &after1), expected1);
    assert_eq!(record(&after1, &recovery_key(index, 1)), &seeded_recovery);
    assert_eq!(
        record(&after1, &grant_key(index, 1)).value,
        initial_grant(index, 1)
    );
    for key in [progress_key(index), grant_key(index, 1)] {
        assert_eq!(record(&after1, &key).mod_revision, after1.revision);
    }
    assert_eq!(
        bitmap(&record(&after1, &progress_key(index)).value),
        vec![0b11]
    );

    cluster.finish().await;
}

#[tokio::test]
#[ignore = "requires owned three-member etcd and pinned RustFS; run tests/distributed/run-publication.sh"]
async fn publication_initialization_rejects_bad_domains_on_real_services() {
    let mut cluster = ClusterFixture::start().await;
    let (index, expected) = bootstrap_d02(&cluster).await;
    bootstrap_control_or_panic(&cluster).await;
    let mut coord = coordinator(&cluster, &cluster.pki.coord_a, 1);
    acquire(&mut coord).await;

    let fixture = PublicationFixture::provision("bad-domains", cid(), index, 2).await;
    let operation = provisioning_op(0x4b);
    assert_eq!(
        coord
            .begin_provisioning(index, expected, operation)
            .await
            .expect("begin"),
        BeginOutcome::Admitted
    );

    // A noninitial recovery record under an unset bit is corruption, not an
    // invitation to create the pointer or rewrite the domain.
    let bad_recovery = recovery_record(index, 0, 2, 1, 0);
    assert!(
        cluster
            .root()
            .try_put(&recovery_key(index, 0), &bad_recovery)
            .await
            .is_ok()
    );
    let before_bad_recovery = cluster.root().snapshot(b"/quervant/v1/").await;
    let store0 = GuardedStore::new(fixture.authority_store(0));
    assert_eq!(
        coord
            .initialize_provisioning_shard(index, operation, 0, &store0)
            .await
            .unwrap_err(),
        ControlError::CorruptMetadata
    );
    assert_eq!(store0.mutation_counts(), (0, 0, 0));
    assert_eq!(fixture.root_get(&pointer_path(&fixture, 0)).status, 404);
    assert_eq!(
        cluster.root().snapshot(b"/quervant/v1/").await.records,
        before_bad_recovery.records,
        "an invalid recovery domain must not be repaired or replaced"
    );

    // The corresponding grant-domain inconsistency is also corruption.
    let bad_grant = grant_record(index, 1, 2, 0);
    assert!(
        cluster
            .root()
            .try_put(&grant_key(index, 1), &bad_grant)
            .await
            .is_ok()
    );
    let store1 = GuardedStore::new(fixture.authority_store(1));
    acquire(&mut coord).await;
    let before_bad_grant = cluster.root().snapshot(b"/quervant/v1/").await;
    assert_eq!(
        coord
            .initialize_provisioning_shard(index, operation, 1, &store1)
            .await
            .unwrap_err(),
        ControlError::CorruptMetadata
    );
    assert_eq!(store1.mutation_counts(), (0, 0, 0));
    assert_eq!(fixture.root_get(&pointer_path(&fixture, 1)).status, 404);
    assert_eq!(
        cluster.root().snapshot(b"/quervant/v1/").await.records,
        before_bad_grant.records,
        "an invalid grant domain must not be repaired or replaced"
    );

    // Remove only the deliberate test-root corruption, then establish a valid
    // confirmed shard state.
    assert!(
        cluster
            .root()
            .try_delete(&recovery_key(index, 0))
            .await
            .is_ok()
    );
    assert!(
        cluster
            .root()
            .try_delete(&grant_key(index, 1))
            .await
            .is_ok()
    );
    acquire(&mut coord).await;
    assert_eq!(
        coord
            .initialize_provisioning_shard(index, operation, 0, &store0)
            .await
            .expect("initialize shard 0"),
        ConfirmOutcome::Confirmed
    );
    let path0 = pointer_path(&fixture, 0);
    let expected_qpub = initial_qpub(logical_shard(index, 0));
    assert_eq!(fixture.root_get(&path0).body, expected_qpub);
    let confirmed_etag = fixture.root_etag(&path0).expect("confirmed ETag");

    // Confirmed state with a missing recovery record fails closed without any
    // provider mutation or metadata repair.
    assert!(
        cluster
            .root()
            .try_delete(&recovery_key(index, 0))
            .await
            .is_ok()
    );
    let before_missing = cluster.root().snapshot(b"/quervant/v1/").await;
    let mutations_before_missing = store0.mutation_counts();
    assert_eq!(
        coord
            .initialize_provisioning_shard(index, operation, 0, &store0)
            .await
            .unwrap_err(),
        ControlError::CorruptMetadata
    );
    assert_eq!(store0.mutation_counts(), mutations_before_missing);
    let after_missing = cluster.root().snapshot(b"/quervant/v1/").await;
    assert_eq!(after_missing.records, before_missing.records);
    assert_eq!(
        bitmap(&record(&after_missing, &progress_key(index)).value),
        vec![1]
    );
    assert_eq!(fixture.root_get(&path0).body, expected_qpub);
    assert_eq!(
        fixture.root_etag(&path0).as_deref(),
        Some(confirmed_etag.as_str())
    );

    // Restore the exact initial recovery with the test root only. The confirmed
    // state is valid again and remains read-only.
    let initial_recovery0 = initial_recovery(index, 0);
    assert!(
        cluster
            .root()
            .try_put(&recovery_key(index, 0), &initial_recovery0)
            .await
            .is_ok()
    );
    acquire(&mut coord).await;
    let mutations_before_replay = store0.mutation_counts();
    assert_eq!(
        coord
            .initialize_provisioning_shard(index, operation, 0, &store0)
            .await
            .expect("confirmed replay after restore"),
        ConfirmOutcome::AlreadyConfirmed
    );
    assert_eq!(store0.mutation_counts(), mutations_before_replay);
    assert_eq!(fixture.root_get(&path0).body, expected_qpub);

    // Replace the restored record with a new immutable noninitial MVCC record;
    // repeated initialization must still fail closed with no production write.
    assert!(
        cluster
            .root()
            .try_delete(&recovery_key(index, 0))
            .await
            .is_ok()
    );
    let noninitial_recovery = recovery_record(index, 0, 2, 1, 0);
    assert!(
        cluster
            .root()
            .try_put(&recovery_key(index, 0), &noninitial_recovery)
            .await
            .is_ok()
    );
    let before_noninitial = cluster.root().snapshot(b"/quervant/v1/").await;
    assert_eq!(
        record(&before_noninitial, &recovery_key(index, 0)).version,
        1
    );
    let mutations_before_noninitial = store0.mutation_counts();
    assert_eq!(
        coord
            .initialize_provisioning_shard(index, operation, 0, &store0)
            .await
            .unwrap_err(),
        ControlError::CorruptMetadata
    );
    assert_eq!(store0.mutation_counts(), mutations_before_noninitial);
    assert_eq!(
        cluster.root().snapshot(b"/quervant/v1/").await.records,
        before_noninitial.records
    );
    assert_eq!(
        bitmap(&record(&before_noninitial, &progress_key(index)).value),
        vec![1]
    );
    assert_eq!(
        fixture.root_etag(&path0).as_deref(),
        Some(confirmed_etag.as_str())
    );

    cluster.finish().await;
}

#[tokio::test]
#[ignore = "requires owned three-member etcd and pinned RustFS; run tests/distributed/run-publication.sh"]
async fn publication_finish_checks_complete_authority_on_real_services() {
    let mut cluster = ClusterFixture::start().await;
    let (index, expected) = bootstrap_d02(&cluster).await;
    bootstrap_control_or_panic(&cluster).await;
    let mut coord = coordinator(&cluster, &cluster.pki.coord_a, 1);
    acquire(&mut coord).await;

    let fixture = PublicationFixture::provision("finish-check", cid(), index, 2).await;
    let operation = provisioning_op(0x4c);
    assert_eq!(
        coord
            .begin_provisioning(index, expected, operation)
            .await
            .expect("begin"),
        BeginOutcome::Admitted
    );
    let store = GuardedStore::new(fixture.authority_store(0));
    for shard in 0..2 {
        assert_eq!(
            coord
                .initialize_provisioning_shard(index, operation, shard, &store)
                .await
                .expect("initialize shard"),
            ConfirmOutcome::Confirmed
        );
    }

    let complete = cluster.root().snapshot(b"/quervant/v1/").await;
    assert_eq!(
        bitmap(&record(&complete, &progress_key(index)).value),
        vec![0b11]
    );
    for shard in 0..2 {
        assert_eq!(
            record(&complete, &grant_key(index, shard)).value,
            initial_grant(index, shard)
        );
        assert_eq!(
            record(&complete, &recovery_key(index, shard)).value,
            initial_recovery(index, shard)
        );
        assert_eq!(
            fixture.root_get(&pointer_path(&fixture, shard)).body,
            initial_qpub(logical_shard(index, shard))
        );
    }

    let finish_operation = op(0x4d);
    let finish_receipt = receipt_key(finish_operation);
    assert!(!complete.records.contains_key(&finish_receipt));
    let stable_pointer_etag = fixture
        .root_etag(&pointer_path(&fixture, 0))
        .expect("stable pointer ETag");

    // The complete bitmap is not sufficient: a missing initial pointer fails
    // Finish before any catalog write or receipt.
    assert_eq!(fixture.root_delete(&pointer_path(&fixture, 1)).status, 204);
    let before_missing_pointer = cluster.root().snapshot(b"/quervant/v1/").await;
    let mutations_before_missing_pointer = store.mutation_counts();
    assert_eq!(
        coord
            .finish_provisioning(index, operation, finish_operation, &store)
            .await
            .unwrap_err(),
        ControlError::MissingAuthority
    );
    assert_eq!(store.mutation_counts(), mutations_before_missing_pointer);
    let after_missing_pointer = cluster.root().snapshot(b"/quervant/v1/").await;
    assert_eq!(
        after_missing_pointer.records,
        before_missing_pointer.records
    );
    assert!(!after_missing_pointer.records.contains_key(&finish_receipt));
    assert_eq!(
        bitmap(&record(&after_missing_pointer, &progress_key(index)).value),
        vec![0b11]
    );
    assert_eq!(
        lifecycle_tag(&record(&after_missing_pointer, &index_key(index)).value),
        4,
        "Finish rejection leaves the Provisioning lifecycle unchanged"
    );

    // Restore the exact pointer and remove one recovery record. Finish must
    // reject the incomplete domain set without a receipt, pointer rewrite or
    // metadata repair.
    assert_eq!(
        fixture
            .root_put(
                &pointer_path(&fixture, 1),
                &initial_qpub(logical_shard(index, 1)),
            )
            .status,
        200
    );
    let restored_etag = fixture
        .root_etag(&pointer_path(&fixture, 1))
        .expect("restored ETag");
    assert!(
        cluster
            .root()
            .try_delete(&recovery_key(index, 0))
            .await
            .is_ok()
    );
    let before_corrupt_domain = cluster.root().snapshot(b"/quervant/v1/").await;
    let mutations_before_corrupt = store.mutation_counts();
    assert_eq!(
        coord
            .finish_provisioning(index, operation, finish_operation, &store)
            .await
            .unwrap_err(),
        ControlError::CorruptMetadata
    );
    assert_eq!(store.mutation_counts(), mutations_before_corrupt);
    let after_corrupt_domain = cluster.root().snapshot(b"/quervant/v1/").await;
    assert_eq!(after_corrupt_domain.records, before_corrupt_domain.records);
    assert!(!after_corrupt_domain.records.contains_key(&finish_receipt));
    assert_eq!(
        bitmap(&record(&after_corrupt_domain, &progress_key(index)).value),
        vec![0b11]
    );
    assert_eq!(
        lifecycle_tag(&record(&after_corrupt_domain, &index_key(index)).value),
        4
    );
    assert_eq!(
        fixture.root_etag(&pointer_path(&fixture, 1)).as_deref(),
        Some(restored_etag.as_str())
    );
    assert_eq!(
        fixture.root_etag(&pointer_path(&fixture, 0)).as_deref(),
        Some(stable_pointer_etag.as_str())
    );

    // Restore the exact initial recovery with the test root and finish once.
    assert!(
        cluster
            .root()
            .try_put(&recovery_key(index, 0), &initial_recovery(index, 0))
            .await
            .is_ok()
    );
    acquire(&mut coord).await;
    let before_finish = cluster.root().snapshot(b"/quervant/v1/").await;
    let mutations_before_finish = store.mutation_counts();
    assert_eq!(
        coord
            .finish_provisioning(index, operation, finish_operation, &store)
            .await
            .expect("finish"),
        FinishOutcome::Provisioned
    );
    assert_eq!(store.mutation_counts(), mutations_before_finish);
    let after_finish = cluster.root().snapshot(b"/quervant/v1/").await;
    assert_eq!(after_finish.revision, before_finish.revision + 1);
    assert!(!before_finish.records.contains_key(&finish_receipt));
    assert!(after_finish.records.contains_key(&finish_receipt));
    let receipt = record(&after_finish, &finish_receipt);
    assert_eq!(
        receipt.version, 1,
        "Finish creates its receipt exactly once"
    );
    assert_eq!(receipt.create_revision, after_finish.revision);
    assert_eq!(receipt.mod_revision, after_finish.revision);
    assert_eq!(
        lifecycle_tag(&record(&after_finish, &index_key(index)).value),
        5
    );
    assert_eq!(
        record(&after_finish, &progress_key(index)),
        record(&before_finish, &progress_key(index)),
        "Finish must not rewrite the completed progress bitmap"
    );
    for shard in 0..2 {
        assert_eq!(
            record(&after_finish, &grant_key(index, shard)).value,
            initial_grant(index, shard)
        );
        assert_eq!(
            record(&after_finish, &recovery_key(index, shard)).value,
            initial_recovery(index, shard)
        );
        assert_eq!(
            fixture.root_get(&pointer_path(&fixture, shard)).body,
            initial_qpub(logical_shard(index, shard))
        );
    }
    assert_eq!(
        fixture.root_etag(&pointer_path(&fixture, 0)).as_deref(),
        Some(stable_pointer_etag.as_str()),
        "Finish must not rewrite the surviving pointer"
    );

    cluster.finish().await;
}

// ---------------------------------------------------------------------------
// X1 — grant allocation across real RustFS authority and real etcd.
// ---------------------------------------------------------------------------

fn grant_profile(id: u64) -> NodeProfile {
    NodeProfile::new(
        NodeId::new(id).unwrap(),
        FailureDomain::new(id as u32).unwrap(),
        RoleMask::BOTH,
        NodeCapacity::new(2, 2, 1, 12, 16).unwrap(),
    )
    .unwrap()
}

#[tokio::test]
#[ignore = "requires owned three-member etcd and pinned RustFS; run tests/distributed/run-publication.sh"]
async fn publication_grant_allocation_is_cross_store_safe_on_real_services() {
    let mut cluster = ClusterFixture::start().await;
    let (index, expected) = bootstrap_d02(&cluster).await;
    bootstrap_control_or_panic(&cluster).await;
    let mut coord = coordinator(&cluster, &cluster.pki.coord_a, 1);
    acquire(&mut coord).await;
    coord
        .configure_node(grant_profile(1))
        .await
        .expect("configure node");
    coord
        .manage_index(index, PlacementPolicy::new(2, 2, 3, 3, 4).unwrap())
        .await
        .expect("manage index");
    let mut node = NodeAgent::new(
        cluster.endpoints(&cluster.pki.nodes[0]),
        NodeId::new(1).unwrap(),
        Advertisement::new(RoleMask::BOTH, 1, 0).unwrap(),
    );
    node.tick().await.expect("node registration");
    for _ in 0..6 {
        match coord.tick().await {
            Ok(CoordinatorTick::Changed { .. }) => break,
            Ok(_)
            | Err(ControlError::Conflict | ControlError::Unavailable | ControlError::Deadline) => {}
            Err(error) => panic!("unexpected coordinator tick: {error:?}"),
        }
    }
    let before_writer = ControlReader::new(cluster.endpoints(&cluster.pki.observer))
        .view()
        .await
        .expect("control view");
    let writer = before_writer.managed()[0].shards()[0]
        .writer()
        .expect("writer assignment");
    let assignment_revision = writer.assignment_revision().get();

    let fixture = PublicationFixture::provision("grant", cid(), index, 2).await;
    let operation = provisioning_op(0x81);
    assert_eq!(
        coord
            .begin_provisioning(index, expected, operation)
            .await
            .expect("begin"),
        BeginOutcome::Admitted
    );
    let store0 = GuardedStore::new(fixture.authority_store(0));
    let store1 = GuardedStore::new(fixture.authority_store(1));
    for (shard, store) in [(0u32, &store0), (1u32, &store1)] {
        assert_eq!(
            coord
                .initialize_provisioning_shard(index, operation, shard, store)
                .await
                .expect("initialize"),
            ConfirmOutcome::Confirmed
        );
    }
    assert_eq!(
        coord
            .finish_provisioning(index, operation, op(0x82), &store0)
            .await
            .expect("finish"),
        FinishOutcome::Provisioned
    );

    // Independently observe the exact QPUB bytes and ETag before allocation.
    let path0 = pointer_path(&fixture, 0);
    let pointer_before = fixture.root_get(&path0);
    assert_eq!(pointer_before.status, 200);
    assert_eq!(pointer_before.body, initial_qpub(logical_shard(index, 0)));
    let etag_before = fixture.root_etag(&path0).expect("pointer ETag");
    let etcd_before = cluster.root().snapshot(b"/quervant/v1/").await;
    let grant_before = record(&etcd_before, &grant_key(index, 0)).clone();
    let gets = store0.read_counts();

    // One real etcd grant transaction; the scoped Authority store is read-only.
    let grant = coord
        .allocate_writer_grant(logical_shard(index, 0), &store0)
        .await
        .expect("allocate");
    assert_eq!(grant.epoch().get(), 1);
    assert_eq!(grant.grant_id().as_bytes(), &grant_id_bytes(1, 1));
    assert_eq!(grant.node_id(), NodeId::new(1).unwrap());
    assert_eq!(grant.incarnation().get(), 1);
    assert_eq!(grant.assignment_revision().get(), assignment_revision);

    let etcd_after = cluster.root().snapshot(b"/quervant/v1/").await;
    assert_eq!(etcd_after.revision, etcd_before.revision + 1);
    assert_eq!(
        changed_keys(&etcd_before, &etcd_after),
        vec![grant_key(index, 0)],
        "grant allocation writes only the canonical allocation record"
    );
    let grant_after = record(&etcd_after, &grant_key(index, 0));
    assert_eq!(grant_after.create_revision, grant_before.create_revision);
    assert_eq!(grant_after.version, grant_before.version + 1);
    assert_eq!(grant_after.lease, 0);
    assert_eq!(&grant_after.value[12..28], &CID_BYTES);

    // The authority bytes and ETag are untouched by allocation.
    assert_eq!(fixture.root_get(&path0).body, pointer_before.body);
    assert_eq!(
        fixture.root_etag(&path0).as_deref(),
        Some(etag_before.as_str())
    );
    assert_eq!(store0.read_counts().0, gets.0);
    assert_eq!(store0.read_counts().1, gets.1 + 1);
    assert_eq!(store0.mutation_counts(), (0, 0, 0));

    // Exact replay after a fresh read submits no second transaction.
    let replay = coord
        .allocate_writer_grant(logical_shard(index, 0), &store0)
        .await
        .expect("replay");
    assert_eq!(replay, grant);
    let etcd_replay = cluster.root().snapshot(b"/quervant/v1/").await;
    assert_eq!(etcd_replay.records, etcd_after.records);
    assert_eq!(fixture.root_get(&path0).body, pointer_before.body);
    assert_eq!(
        fixture.root_etag(&path0).as_deref(),
        Some(etag_before.as_str())
    );

    // Missing cross-store authority fails closed and repairs nothing.
    assert_eq!(fixture.root_delete(&path0).status, 204);
    let etcd_missing = cluster.root().snapshot(b"/quervant/v1/").await;
    assert_eq!(
        coord
            .allocate_writer_grant(logical_shard(index, 0), &store0)
            .await
            .unwrap_err(),
        ControlError::MissingAuthority
    );
    assert_eq!(
        cluster.root().snapshot(b"/quervant/v1/").await.records,
        etcd_missing.records
    );
    assert_eq!(fixture.root_get(&path0).status, 404);
    assert_eq!(fixture.root_put(&path0, &pointer_before.body).status, 200);

    // Inconsistent authority bytes (a structurally closed pointer) reject.
    let mut closed = initial_qpub(logical_shard(index, 0));
    closed[52] = 2; // Recovering without the required generation/operation pair.
    let closed = reseal_qpub(closed);
    assert_eq!(fixture.root_put(&path0, &closed).status, 200);
    let etcd_closed = cluster.root().snapshot(b"/quervant/v1/").await;
    assert_eq!(
        coord
            .allocate_writer_grant(logical_shard(index, 0), &store0)
            .await
            .unwrap_err(),
        ControlError::InvalidAuthority
    );
    assert_eq!(
        cluster.root().snapshot(b"/quervant/v1/").await.records,
        etcd_closed.records
    );
    assert_eq!(fixture.root_put(&path0, &pointer_before.body).status, 200);

    // An intact pointer with a missing etcd allocation also fails closed.
    assert!(
        cluster
            .root()
            .try_delete(&grant_key(index, 0))
            .await
            .is_ok()
    );
    let etcd_no_grant = cluster.root().snapshot(b"/quervant/v1/").await;
    assert_eq!(
        coord
            .allocate_writer_grant(logical_shard(index, 0), &store0)
            .await
            .unwrap_err(),
        ControlError::MissingAuthority
    );
    assert_eq!(
        cluster.root().snapshot(b"/quervant/v1/").await.records,
        etcd_no_grant.records
    );
    assert!(!etcd_no_grant.records.contains_key(&grant_key(index, 0)));
    assert_eq!(
        fixture.root_get(&path0).body,
        pointer_before.body,
        "allocation never rewrites or recreates the authority pointer"
    );

    // Node membership remains valid and untouched by the metadata operation.
    assert!(matches!(
        node.tick().await.expect("node renewal"),
        NodeTick::Renewed { .. }
    ));
    cluster.finish().await;
}

fn grant_id_bytes(generation: u64, epoch: u64) -> [u8; 16] {
    let mut bytes = [0u8; 16];
    bytes[..8].copy_from_slice(&generation.to_be_bytes());
    bytes[8..].copy_from_slice(&epoch.to_be_bytes());
    bytes
}

// ---------------------------------------------------------------------------
// X2 — D04-E operational owner installation across real etcd and RustFS.
// ---------------------------------------------------------------------------

/// Independently assemble the QPUB body through the installed-owner block.
fn owner_body(
    shard: LogicalShardId,
    revision: u64,
    epoch: u64,
    node: u64,
    incarnation: u64,
) -> Vec<u8> {
    let mut frame = b"QPUB".to_vec();
    frame.extend_from_slice(&1u16.to_be_bytes());
    frame.extend_from_slice(&[0, 0]);
    frame.extend_from_slice(shard.cluster().as_bytes());
    frame.extend_from_slice(&shard.index().get().to_be_bytes());
    frame.extend_from_slice(&shard.shard().to_be_bytes());
    frame.extend_from_slice(&revision.to_be_bytes());
    frame.extend_from_slice(&1u64.to_be_bytes()); // recovery generation
    frame.push(1); // NORMAL
    frame.push(0); // no recovery operation
    frame.push(1); // owner present
    frame.extend_from_slice(&node.to_be_bytes());
    frame.extend_from_slice(&incarnation.to_be_bytes());
    frame.extend_from_slice(&epoch.to_be_bytes());
    frame.extend_from_slice(&grant_id_bytes(1, epoch));
    frame
}

fn seal_qpub(mut body: Vec<u8>) -> Vec<u8> {
    let mut hasher = Sha256::new();
    hasher.update(b"quervant-publication-pointer-v1\0");
    hasher.update(&body);
    body.extend_from_slice(&hasher.finalize());
    body
}

fn push_descriptor(frame: &mut Vec<u8>, bytes: &[u8]) {
    frame.push(1); // SHA-256 v1
    frame.extend_from_slice(&(bytes.len() as u64).to_be_bytes());
    frame.extend_from_slice(&Sha256::digest(bytes));
}

/// Independently assemble a QPUB with an installed owner and no generation.
fn owner_qpub(
    shard: LogicalShardId,
    revision: u64,
    epoch: u64,
    node: u64,
    incarnation: u64,
) -> Vec<u8> {
    let mut body = owner_body(shard, revision, epoch, node, incarnation);
    body.push(0); // no committed generation
    seal_qpub(body)
}

/// Independently assemble a QPUB with an installed owner and a complete
/// committed generation descriptor.
#[allow(clippy::too_many_arguments)]
fn committed_owner_qpub(
    shard: LogicalShardId,
    revision: u64,
    epoch: u64,
    node: u64,
    incarnation: u64,
    manifest: &[u8],
    publication: [u8; 16],
    intent: &[u8],
) -> Vec<u8> {
    let mut body = owner_body(shard, revision, epoch, node, incarnation);
    body.push(1); // committed generation present
    body.extend_from_slice(&1u64.to_be_bytes());
    push_descriptor(&mut body, manifest);
    body.extend_from_slice(&publication);
    push_descriptor(&mut body, intent);
    seal_qpub(body)
}

/// Independently assemble one populated kind-7 grant record.
#[allow(clippy::too_many_arguments)]
fn populated_grant_record(
    index: IndexId,
    shard: u32,
    recovery_generation: u64,
    highest_epoch: u64,
    grant_id: [u8; 16],
    node: u64,
    incarnation: u64,
    assignment_revision: u64,
    schema_version: u64,
    schema_sha: [u8; 32],
    shard_count: u32,
    hash_tag: u16,
    routing_version: u64,
) -> Vec<u8> {
    let mut body = CID_BYTES.to_vec();
    body.extend_from_slice(&index.get().to_be_bytes());
    body.extend_from_slice(&shard.to_be_bytes());
    body.extend_from_slice(&recovery_generation.to_be_bytes());
    body.push(3);
    body.extend_from_slice(&highest_epoch.to_be_bytes());
    body.extend_from_slice(&grant_id);
    body.extend_from_slice(&node.to_be_bytes());
    body.extend_from_slice(&incarnation.to_be_bytes());
    body.extend_from_slice(&assignment_revision.to_be_bytes());
    body.extend_from_slice(&schema_version.to_be_bytes());
    body.extend_from_slice(&schema_sha);
    body.extend_from_slice(&shard_count.to_be_bytes());
    body.extend_from_slice(&hash_tag.to_be_bytes());
    body.extend_from_slice(&routing_version.to_be_bytes());
    qcat(7, &body)
}

/// One fully provisioned and writer-assigned rig for owner installation.
struct InstallationRig {
    cluster: ClusterFixture,
    fixture: PublicationFixture,
    index: IndexId,
    coord: Coordinator,
    node: NodeAgent,
}

impl InstallationRig {
    fn shard(&self) -> LogicalShardId {
        logical_shard(self.index, 0)
    }

    fn path(&self) -> String {
        pointer_path(&self.fixture, 0)
    }

    fn grant_key(&self) -> Vec<u8> {
        grant_key(self.index, 0)
    }
}

async fn installation_rig(label: &str) -> InstallationRig {
    let cluster = ClusterFixture::start().await;
    let (index, expected) = bootstrap_d02(&cluster).await;
    bootstrap_control_or_panic(&cluster).await;
    let mut coord = coordinator(&cluster, &cluster.pki.coord_a, 1);
    acquire(&mut coord).await;
    coord
        .configure_node(grant_profile(1))
        .await
        .expect("configure node");
    coord
        .manage_index(index, PlacementPolicy::new(2, 2, 3, 3, 4).unwrap())
        .await
        .expect("manage index");
    let mut node = NodeAgent::new(
        cluster.endpoints(&cluster.pki.nodes[0]),
        NodeId::new(1).unwrap(),
        Advertisement::new(RoleMask::BOTH, 1, 0).unwrap(),
    );
    node.tick().await.expect("node registration");
    for _ in 0..8 {
        match coord.tick().await {
            Ok(CoordinatorTick::Changed { .. }) => break,
            Ok(_)
            | Err(ControlError::Conflict | ControlError::Unavailable | ControlError::Deadline) => {}
            Err(error) => panic!("unexpected coordinator tick: {error:?}"),
        }
    }

    let fixture = PublicationFixture::provision(label, cid(), index, 2).await;
    let operation = provisioning_op(0x91);
    assert_eq!(
        coord
            .begin_provisioning(index, expected, operation)
            .await
            .expect("begin"),
        BeginOutcome::Admitted
    );
    let init_store = GuardedStore::new(fixture.authority_store(0));
    for shard in 0..2u32 {
        assert_eq!(
            coord
                .initialize_provisioning_shard(index, operation, shard, &init_store)
                .await
                .expect("initialize"),
            ConfirmOutcome::Confirmed
        );
    }
    let finish_store = GuardedStore::new(fixture.authority_store(0));
    assert_eq!(
        coord
            .finish_provisioning(index, operation, op(0x92), &finish_store)
            .await
            .expect("finish"),
        FinishOutcome::Provisioned
    );
    InstallationRig {
        cluster,
        fixture,
        index,
        coord,
        node,
    }
}

async fn allocate_epoch(rig: &mut InstallationRig) -> WriterGrant {
    let store = GuardedStore::new(rig.fixture.authority_store(0));
    rig.coord
        .allocate_writer_grant(rig.shard(), &store)
        .await
        .expect("allocate writer grant")
}

/// Restart the node incarnation and let the Coordinator reassign the writer.
async fn restart_writer(rig: &mut InstallationRig) {
    rig.node.leave().await.expect("node leave");
    rig.node.tick().await.expect("node re-register");
    let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
    loop {
        assert!(
            tokio::time::Instant::now() < deadline,
            "writer reassignment after restart"
        );
        match rig.coord.tick().await {
            Ok(_)
            | Err(ControlError::Conflict | ControlError::Unavailable | ControlError::Deadline) => {}
            Err(error) => panic!("unexpected coordinator tick: {error:?}"),
        }
        let view = ControlReader::new(rig.cluster.endpoints(&rig.cluster.pki.observer))
            .view()
            .await
            .expect("control view");
        if view.managed()[0].shards()[0]
            .writer()
            .is_some_and(|writer| writer.incarnation().get() == 2)
        {
            return;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

/// Revoke the observed leader lease and elect a fresh Coordinator handle.
async fn elect_successor(rig: &mut InstallationRig, id: u64) {
    let snapshot = rig.cluster.root().snapshot(b"/quervant/v1/").await;
    if let Some(leader) = snapshot.records.get(LEADER_KEY)
        && leader.lease > 0
    {
        assert!(
            rig.cluster
                .root()
                .try_revoke_lease(leader.lease)
                .await
                .is_ok(),
            "revoke the observed leader lease"
        );
    }
    let fresh = coordinator(&rig.cluster, &rig.cluster.pki.coord_a, id);
    rig.coord = fresh;
    acquire_within(&mut rig.coord, Duration::from_secs(30)).await;
}

/// Revoke the observed leader lease and return a fresh, independently elected
/// Coordinator handle without replacing `rig.coord`.
async fn elect_coordinator(rig: &mut InstallationRig, id: u64) -> Coordinator {
    let snapshot = rig.cluster.root().snapshot(b"/quervant/v1/").await;
    if let Some(leader) = snapshot.records.get(LEADER_KEY)
        && leader.lease > 0
    {
        assert!(
            rig.cluster
                .root()
                .try_revoke_lease(leader.lease)
                .await
                .is_ok(),
            "revoke the observed leader lease"
        );
    }
    let mut fresh = coordinator(&rig.cluster, &rig.cluster.pki.coord_a, id);
    acquire_within(&mut fresh, Duration::from_secs(30)).await;
    fresh
}

#[tokio::test]
#[ignore = "requires owned three-member etcd and pinned RustFS; run tests/distributed/run-publication.sh"]
async fn publication_owner_installation_is_cross_store_safe_on_real_services() {
    let mut rig = installation_rig("install-r1").await;
    let shard = rig.shard();
    let grant = allocate_epoch(&mut rig).await;
    assert_eq!(grant.epoch().get(), 1);
    let path = rig.path();
    let pointer_before = rig.fixture.root_get(&path);
    assert_eq!(pointer_before.status, 200);
    assert_eq!(pointer_before.body, initial_qpub(shard));
    let etag_before = rig.fixture.root_etag(&path).expect("initial pointer ETag");
    let etcd_before = rig.cluster.root().snapshot(b"/quervant/v1/").await;

    let store = GuardedStore::new(rig.fixture.authority_store(0));
    let installed = rig
        .coord
        .install_owner(shard, grant.grant_id(), &store)
        .await
        .expect("install owner");
    assert_eq!(installed.owner().epoch().get(), 1);
    assert_eq!(installed.owner().node_id(), NodeId::new(1).unwrap());
    assert_eq!(installed.owner().incarnation().get(), 1);
    assert_eq!(installed.owner().grant_id(), grant.grant_id());
    assert_eq!(installed.revision().get(), 2);

    let expected = owner_qpub(shard, 2, 1, 1, 1);
    let after_install = rig.fixture.root_get(&path);
    assert_eq!(after_install.status, 200);
    assert_eq!(after_install.body, expected);
    let etag_after = rig
        .fixture
        .root_etag(&path)
        .expect("installed pointer ETag");
    assert_ne!(etag_after, etag_before, "the provider replaced the pointer");
    assert_eq!(store.counts(), (0, 1, 0), "one CAS, no create or delete");
    assert_eq!(
        store.mutation_counts(),
        (0, 1, 0),
        "one CAS, no put or delete"
    );
    let etcd_after_install = rig.cluster.root().snapshot(b"/quervant/v1/").await;
    assert_eq!(
        etcd_after_install.records, etcd_before.records,
        "owner installation never writes etcd"
    );

    // Seed a complete committed descriptor independently and prove an exact
    // replay leaves the whole record and its ETag untouched with no CAS.
    let seeded = committed_owner_qpub(
        shard,
        3,
        1,
        1,
        1,
        b"d04e manifest bytes",
        [0xa1; 16],
        b"d04e intent bytes",
    );
    assert_eq!(rig.fixture.root_put(&path, &seeded).status, 200);
    let seeded_etag = rig.fixture.root_etag(&path).expect("seeded ETag");
    let replay_store = GuardedStore::new(rig.fixture.authority_store(0));
    let replay = rig
        .coord
        .install_owner(shard, grant.grant_id(), &replay_store)
        .await
        .expect("exact replay");
    assert_eq!(replay.owner(), installed.owner());
    assert_eq!(replay.revision().get(), 3);
    assert_eq!(replay_store.counts(), (0, 0, 0), "replay submits no CAS");
    assert_eq!(rig.fixture.root_get(&path).body, seeded);
    assert_eq!(
        rig.fixture.root_etag(&path).as_deref(),
        Some(seeded_etag.as_str())
    );
    assert_eq!(
        rig.cluster.root().snapshot(b"/quervant/v1/").await.records,
        etcd_before.records,
        "replay never writes etcd"
    );

    // A genuine higher-epoch owner installation changes the pointer through one
    // real CAS while preserving the complete committed descriptor. The fixture
    // establishes legal successor leadership, writer incarnation and grant; the
    // installation itself must not create/replace/delete any object or write
    // etcd.
    restart_writer(&mut rig).await;
    let successor = allocate_epoch(&mut rig).await;
    assert_eq!(successor.epoch().get(), 2);
    assert_eq!(successor.incarnation().get(), 2);
    let etcd_before_owner_change = rig.cluster.root().snapshot(b"/quervant/v1/").await;
    let successor_store = GuardedStore::new(rig.fixture.authority_store(0));
    let installed_successor = rig
        .coord
        .install_owner(shard, successor.grant_id(), &successor_store)
        .await
        .expect("higher-epoch owner installation");
    assert_eq!(installed_successor.owner().epoch().get(), 2);
    assert_eq!(
        installed_successor.owner().node_id(),
        NodeId::new(1).unwrap()
    );
    assert_eq!(installed_successor.owner().incarnation().get(), 2);
    assert_eq!(installed_successor.owner().grant_id(), successor.grant_id());
    assert_eq!(installed_successor.revision().get(), 4);
    let expected_owner_change = committed_owner_qpub(
        shard,
        4,
        2,
        1,
        2,
        b"d04e manifest bytes",
        [0xa1; 16],
        b"d04e intent bytes",
    );
    assert_eq!(
        rig.fixture.root_get(&path).body,
        expected_owner_change,
        "the complete committed descriptor survives the owner-changing CAS"
    );
    let owner_change_etag = rig.fixture.root_etag(&path).expect("owner-change ETag");
    assert_ne!(owner_change_etag, seeded_etag);
    assert_eq!(successor_store.counts(), (0, 1, 0));
    assert_eq!(successor_store.mutation_counts(), (0, 1, 0));
    assert_eq!(
        rig.cluster.root().snapshot(b"/quervant/v1/").await.records,
        etcd_before_owner_change.records,
        "the owner-changing installation writes no etcd"
    );

    rig.cluster.finish().await;
}

#[tokio::test]
#[ignore = "requires owned three-member etcd and pinned RustFS; run tests/distributed/run-publication.sh"]
async fn publication_owner_installation_cas_order_preserves_final_owner_on_real_services() {
    // Old before successor: a separate old Coordinator is parked before its
    // exact-token CAS while the fixture establishes successor leadership,
    // writer reassignment and a real higher grant. The controlled release still
    // lets the old CAS serialize first; its fresh confirmation must observe the
    // replaced leader and never report success. The successor then advances the
    // revision through its own real CAS.
    let mut rig = installation_rig("install-r2a").await;
    let shard = rig.shard();
    let old = allocate_epoch(&mut rig).await;
    let mut old_coord = elect_coordinator(&mut rig, 2).await;
    let path = rig.path();
    let etcd_before_old = rig.cluster.root().snapshot(b"/quervant/v1/").await;
    let old_store = std::sync::Arc::new(GuardedStore::new(rig.fixture.authority_store(0)));
    let (arrived, release) = old_store.arm_pre_cas_pause();
    let mut old_future = Box::pin(old_coord.install_owner(shard, old.grant_id(), &*old_store));
    tokio::select! {
        result = &mut old_future => panic!("completed before its pre-CAS boundary: {result:?}"),
        arrived = arrived => arrived.expect("pre-CAS arrival"),
    }
    // Parked before the provider submission: no CAS and no etcd write yet.
    assert_eq!(
        old_store.counts().1,
        0,
        "the parked old invocation forwards no CAS"
    );
    assert_eq!(
        rig.cluster.root().snapshot(b"/quervant/v1/").await.records,
        etcd_before_old.records,
        "the parked old invocation writes no etcd"
    );
    let initial_bytes = rig.fixture.root_get(&path).body;
    assert_eq!(initial_bytes, initial_qpub(shard));
    let initial_etag = rig.fixture.root_etag(&path).expect("initial ETag");

    rig.coord = elect_coordinator(&mut rig, 3).await;
    restart_writer(&mut rig).await;
    let successor = allocate_epoch(&mut rig).await;
    assert_eq!(successor.epoch().get(), 2);
    assert_eq!(successor.incarnation().get(), 2);

    // Fixture setup above is legal and changes etcd; the contender-CAS
    // comparison therefore starts from a fresh baseline taken here.
    let etcd_before_old_release = rig.cluster.root().snapshot(b"/quervant/v1/").await;
    let before_release_bytes = rig.fixture.root_get(&path).body;
    assert_eq!(
        before_release_bytes, initial_bytes,
        "fixture setup never writes the QPUB"
    );
    let before_release_etag = rig.fixture.root_etag(&path).expect("pre-release ETag");
    assert_eq!(
        before_release_etag, initial_etag,
        "fixture setup never replaces the QPUB"
    );
    release.send(()).expect("release the parked old CAS");
    assert_eq!(
        old_future.await.unwrap_err(),
        ControlError::NotLeader,
        "the applied old pointer is confirmed only under current leadership"
    );
    let old_bytes = rig.fixture.root_get(&path).body;
    assert_eq!(
        old_bytes,
        owner_qpub(shard, 2, 1, 1, 1),
        "the old exact-token CAS serialized first"
    );
    let old_etag = rig.fixture.root_etag(&path).expect("old-owner ETag");
    assert_ne!(
        old_etag, before_release_etag,
        "the old CAS changed the root-observed ETag"
    );
    assert_eq!(
        rig.cluster.root().snapshot(b"/quervant/v1/").await.records,
        etcd_before_old_release.records,
        "releasing the old CAS writes no etcd"
    );
    assert_eq!(old_store.counts(), (0, 1, 0));
    assert_eq!(old_store.read_counts().0, 2);
    assert_eq!(old_store.mutation_counts(), (0, 1, 0));

    let etcd_before_successor = rig.cluster.root().snapshot(b"/quervant/v1/").await;
    let successor_store = GuardedStore::new(rig.fixture.authority_store(0));
    let successor_installed = rig
        .coord
        .install_owner(shard, successor.grant_id(), &successor_store)
        .await
        .expect("successor installation");
    assert_eq!(successor_installed.owner().epoch().get(), 2);
    assert_eq!(successor_installed.revision().get(), 3);
    let successor_bytes = owner_qpub(shard, 3, 2, 1, 2);
    assert_eq!(rig.fixture.root_get(&path).body, successor_bytes);
    let successor_etag = rig.fixture.root_etag(&path).expect("successor ETag");
    assert_ne!(
        successor_etag, old_etag,
        "the successor CAS changed the root-observed ETag"
    );
    assert_eq!(successor_store.counts(), (0, 1, 0));
    assert_eq!(successor_store.read_counts().0, 2);
    assert_eq!(successor_store.mutation_counts(), (0, 1, 0));
    assert_eq!(old_store.counts(), (0, 1, 0), "no old retry");
    assert_eq!(
        rig.cluster.root().snapshot(b"/quervant/v1/").await.records,
        etcd_before_successor.records,
        "successor installation writes no etcd"
    );
    rig.cluster.finish().await;

    // Successor first: a second real Coordinator installation lands its CAS
    // while the old admitted invocation is parked before its exact-token CAS.
    // The old CAS must conflict and be reported stale, leaving the successor as
    // the final owner with unchanged bytes and ETag.
    let mut rig = installation_rig("install-r2b").await;
    let shard = rig.shard();
    let old = allocate_epoch(&mut rig).await;
    let mut old_coord = elect_coordinator(&mut rig, 2).await;
    let path = rig.path();
    let etcd_before_old = rig.cluster.root().snapshot(b"/quervant/v1/").await;
    let store = std::sync::Arc::new(GuardedStore::new(rig.fixture.authority_store(0)));
    let (arrived, release) = store.arm_pre_cas_pause();
    let mut future = Box::pin(old_coord.install_owner(shard, old.grant_id(), &*store));
    tokio::select! {
        result = &mut future => panic!("completed before its pre-CAS boundary: {result:?}"),
        arrived = arrived => arrived.expect("pre-CAS arrival"),
    }
    assert_eq!(
        store.counts().1,
        0,
        "the parked old invocation forwards no CAS"
    );
    assert_eq!(
        rig.cluster.root().snapshot(b"/quervant/v1/").await.records,
        etcd_before_old.records,
        "the parked old invocation writes no etcd"
    );
    let initial_bytes = rig.fixture.root_get(&path).body;
    assert_eq!(initial_bytes, initial_qpub(shard));
    let initial_etag = rig.fixture.root_etag(&path).expect("initial ETag");

    rig.coord = elect_coordinator(&mut rig, 3).await;
    restart_writer(&mut rig).await;
    let successor = allocate_epoch(&mut rig).await;
    assert_eq!(successor.epoch().get(), 2);
    assert_eq!(successor.incarnation().get(), 2);

    // Fixture setup above is legal and changes etcd; the first contender CAS
    // starts from this fresh baseline.
    let etcd_before_successor = rig.cluster.root().snapshot(b"/quervant/v1/").await;
    let before_successor_bytes = rig.fixture.root_get(&path).body;
    assert_eq!(
        before_successor_bytes, initial_bytes,
        "fixture setup never writes the QPUB"
    );
    let before_successor_etag = rig.fixture.root_etag(&path).expect("pre-successor ETag");
    assert_eq!(
        before_successor_etag, initial_etag,
        "fixture setup never replaces the QPUB"
    );
    let successor_store = GuardedStore::new(rig.fixture.authority_store(0));
    let successor_installed = rig
        .coord
        .install_owner(shard, successor.grant_id(), &successor_store)
        .await
        .expect("successor installation");
    assert_eq!(successor_installed.owner().epoch().get(), 2);
    assert_eq!(successor_installed.revision().get(), 2);
    let successor_bytes = owner_qpub(shard, 2, 2, 1, 2);
    assert_eq!(rig.fixture.root_get(&path).body, successor_bytes);
    let successor_etag = rig.fixture.root_etag(&path).expect("successor ETag");
    assert_ne!(
        successor_etag, before_successor_etag,
        "the successor CAS changed the root-observed ETag"
    );
    assert_eq!(
        rig.cluster.root().snapshot(b"/quervant/v1/").await.records,
        etcd_before_successor.records,
        "successor installation writes no etcd"
    );

    let etcd_before_old_release = rig.cluster.root().snapshot(b"/quervant/v1/").await;
    release.send(()).expect("release the parked CAS");
    assert_eq!(
        future.await.unwrap_err(),
        ControlError::StaleAssignment,
        "the old exact-token CAS conflicts with the already installed successor"
    );
    assert_eq!(
        store.counts(),
        (0, 1, 0),
        "the old exact-token CAS was forwarded once"
    );
    assert_eq!(store.read_counts().0, 2);
    assert_eq!(store.mutation_counts(), (0, 1, 0));
    assert_eq!(successor_store.counts(), (0, 1, 0));
    assert_eq!(successor_store.read_counts().0, 2);
    assert_eq!(successor_store.mutation_counts(), (0, 1, 0));
    assert_eq!(
        rig.cluster.root().snapshot(b"/quervant/v1/").await.records,
        etcd_before_old_release.records,
        "releasing the conflicting old CAS writes no etcd"
    );
    assert_eq!(rig.fixture.root_get(&path).body, successor_bytes);
    assert_eq!(
        rig.fixture.root_etag(&path).as_deref(),
        Some(successor_etag.as_str())
    );
    rig.cluster.finish().await;
}

#[tokio::test]
#[ignore = "requires owned three-member etcd and pinned RustFS; run tests/distributed/run-publication.sh"]
async fn publication_owner_installation_stale_grant_and_leadership_rejects_on_real_services() {
    let mut rig = installation_rig("install-r3").await;
    let shard = rig.shard();
    let grant = allocate_epoch(&mut rig).await;
    let path = rig.path();
    let pointer_before = rig.fixture.root_get(&path).body;
    let etcd_before = rig.cluster.root().snapshot(b"/quervant/v1/").await;
    let raw_grant = record(&etcd_before, &rig.grant_key()).value.clone();

    // Supersede the latest durable grant and prove the request is stale before
    // any provider mutation.
    let grant_key_bytes = rig.grant_key();
    let superseded = populated_grant_record(
        rig.index,
        0,
        1,
        2,
        grant_id_bytes(1, 2),
        grant.node_id().get(),
        grant.incarnation().get(),
        grant.assignment_revision().get(),
        grant.schema_version().get(),
        *grant.schema_sha(),
        grant.routing().shard_count(),
        grant.routing().hash_tag(),
        grant.routing().routing_version(),
    );
    assert!(
        rig.cluster
            .root()
            .try_put(&grant_key_bytes, &superseded)
            .await
            .is_ok()
    );
    let stale_store = GuardedStore::new(rig.fixture.authority_store(0));
    assert_eq!(
        rig.coord
            .install_owner(shard, grant.grant_id(), &stale_store)
            .await
            .unwrap_err(),
        ControlError::StaleAssignment
    );
    assert_eq!(stale_store.counts(), (0, 0, 0));
    assert_eq!(stale_store.mutation_counts(), (0, 0, 0));
    assert_eq!(rig.fixture.root_get(&path).body, pointer_before);

    // Restore the original allocation, restart the writer incarnation, and
    // prove the old grant is stale against the new desired writer.
    assert!(
        rig.cluster
            .root()
            .try_put(&grant_key_bytes, &raw_grant)
            .await
            .is_ok()
    );
    restart_writer(&mut rig).await;
    let incarnation_store = GuardedStore::new(rig.fixture.authority_store(0));
    assert_eq!(
        rig.coord
            .install_owner(shard, grant.grant_id(), &incarnation_store)
            .await
            .unwrap_err(),
        ControlError::StaleAssignment
    );
    assert_eq!(incarnation_store.counts(), (0, 0, 0));
    assert_eq!(rig.fixture.root_get(&path).body, pointer_before);

    // A submitted old request is judged by pointer order even when leadership
    // is revoked while it is parked. It reports observed ownership only and
    // never an activation claim.
    let current = allocate_epoch(&mut rig).await;
    assert_eq!(current.epoch().get(), 2);
    let store = std::sync::Arc::new(GuardedStore::new(rig.fixture.authority_store(0)));
    let (arrived, release) = store.arm_pre_cas_pause();
    let mut future = Box::pin(rig.coord.install_owner(shard, current.grant_id(), &*store));
    tokio::select! {
        result = &mut future => panic!("completed before its pre-CAS boundary: {result:?}"),
        arrived = arrived => arrived.expect("pre-CAS arrival"),
    }
    let leader = record(
        &rig.cluster.root().snapshot(b"/quervant/v1/").await,
        LEADER_KEY,
    )
    .clone();
    assert!(leader.lease > 0);
    assert!(
        rig.cluster
            .root()
            .try_revoke_lease(leader.lease)
            .await
            .is_ok()
    );
    release.send(()).expect("release the parked CAS");
    assert_eq!(
        future.await.unwrap_err(),
        ControlError::NotLeader,
        "the already-submitted request may apply but the replaced leader cannot confirm"
    );
    assert_eq!(store.counts(), (0, 1, 0));
    assert_eq!(store.mutation_counts(), (0, 1, 0));
    let applied = owner_qpub(shard, 2, 2, 1, 2);
    assert_eq!(
        rig.fixture.root_get(&path).body,
        applied,
        "the already-forwarded CAS really applied"
    );

    // The stale local proof is not reused. A later fresh-token stale attempt is
    // rejected without a CAS after a successor grant is seeded.
    let stale_session_store = GuardedStore::new(rig.fixture.authority_store(0));
    assert_eq!(
        rig.coord
            .install_owner(shard, current.grant_id(), &stale_session_store)
            .await
            .unwrap_err(),
        ControlError::NotLeader
    );
    assert_eq!(stale_session_store.counts(), (0, 0, 0));

    let later = populated_grant_record(
        rig.index,
        0,
        1,
        3,
        grant_id_bytes(1, 3),
        current.node_id().get(),
        current.incarnation().get(),
        current.assignment_revision().get(),
        current.schema_version().get(),
        *current.schema_sha(),
        current.routing().shard_count(),
        current.routing().hash_tag(),
        current.routing().routing_version(),
    );
    assert!(
        rig.cluster
            .root()
            .try_put(&grant_key_bytes, &later)
            .await
            .is_ok()
    );
    let installed_bytes = rig.fixture.root_get(&path).body;
    elect_successor(&mut rig, 7).await;
    let late_store = GuardedStore::new(rig.fixture.authority_store(0));
    assert_eq!(
        rig.coord
            .install_owner(shard, current.grant_id(), &late_store)
            .await
            .unwrap_err(),
        ControlError::StaleAssignment
    );
    assert_eq!(late_store.counts(), (0, 0, 0));
    assert_eq!(rig.fixture.root_get(&path).body, installed_bytes);
    rig.cluster.finish().await;
}

#[tokio::test]
#[ignore = "requires owned three-member etcd and pinned RustFS; run tests/distributed/run-publication.sh"]
async fn publication_owner_installation_lost_ack_is_reconciled_once_on_real_services() {
    // A waiting future cancelled after the real CAS leaves the applied owner;
    // a fresh invocation confirms read-only under current admission.
    let mut rig = installation_rig("install-r4a").await;
    let shard = rig.shard();
    let grant = allocate_epoch(&mut rig).await;
    let path = rig.path();
    let store = std::sync::Arc::new(GuardedStore::new(rig.fixture.authority_store(0)));
    let (arrived, release) = store.arm_post_cas_pause();
    let mut future = Box::pin(rig.coord.install_owner(shard, grant.grant_id(), &*store));
    tokio::select! {
        result = &mut future => panic!("completed before its post-CAS boundary: {result:?}"),
        arrived = arrived => arrived.expect("post-CAS arrival"),
    }
    drop(future);
    let _ = release.send(());
    assert_eq!(store.counts(), (0, 1, 0));
    let applied = owner_qpub(shard, 2, 1, 1, 1);
    assert_eq!(rig.fixture.root_get(&path).body, applied);
    // The dropped future abandoned its local proof.
    let no_session = GuardedStore::new(rig.fixture.authority_store(0));
    assert_eq!(
        rig.coord
            .install_owner(shard, grant.grant_id(), &no_session)
            .await
            .unwrap_err(),
        ControlError::NotLeader
    );
    assert_eq!(no_session.counts(), (0, 0, 0));
    elect_successor(&mut rig, 8).await;
    let confirm_store = GuardedStore::new(rig.fixture.authority_store(0));
    let confirmed = rig
        .coord
        .install_owner(shard, grant.grant_id(), &confirm_store)
        .await
        .expect("fresh read-only confirmation");
    assert_eq!(confirmed.owner().epoch().get(), 1);
    assert_eq!(confirmed.revision().get(), 2);
    assert_eq!(confirm_store.counts(), (0, 0, 0));
    assert_eq!(rig.fixture.root_get(&path).body, applied);
    rig.cluster.finish().await;

    // A lost acknowledgment plus an unreadable reconciliation stays ambiguous
    // and never claims success or nonapplication. A later invocation confirms
    // the observed owner without a duplicate CAS.
    let mut rig = installation_rig("install-r4b").await;
    let shard = rig.shard();
    let grant = allocate_epoch(&mut rig).await;
    let path = rig.path();
    let store = std::sync::Arc::new(GuardedStore::new(rig.fixture.authority_store(0)));
    let (arrived, release) = store.arm_pre_cas_pause();
    let mut future = Box::pin(rig.coord.install_owner(shard, grant.grant_id(), &*store));
    tokio::select! {
        result = &mut future => panic!("completed before its pre-CAS boundary: {result:?}"),
        arrived = arrived => arrived.expect("pre-CAS arrival"),
    }
    store.make_next_cas_uncertain();
    store.fail_next_versioned_read();
    release.send(()).expect("release the parked CAS");
    assert_eq!(future.await.unwrap_err(), ControlError::AmbiguousWrite);
    assert_eq!(store.counts(), (0, 1, 0), "no duplicate CAS");
    let applied = owner_qpub(shard, 2, 1, 1, 1);
    assert_eq!(
        rig.fixture.root_get(&path).body,
        applied,
        "the forwarded real CAS really applied"
    );
    elect_successor(&mut rig, 9).await;
    let confirm_store = GuardedStore::new(rig.fixture.authority_store(0));
    let confirmed = rig
        .coord
        .install_owner(shard, grant.grant_id(), &confirm_store)
        .await
        .expect("fresh read-only confirmation");
    assert_eq!(confirmed.owner().epoch().get(), 1);
    assert_eq!(confirmed.revision().get(), 2);
    assert_eq!(confirm_store.counts(), (0, 0, 0));
    assert_eq!(rig.fixture.root_get(&path).body, applied);
    rig.cluster.finish().await;

    // A provider-confirmed apply with the one bounded reconciliation read
    // unavailable is ambiguous. The wrapper returns `Ok(())` for the real CAS;
    // only the follow-up read is faulted. The applied bytes are verified
    // independently and a later invocation confirms them read-only.
    let mut rig = installation_rig("install-r4c").await;
    let shard = rig.shard();
    let grant = allocate_epoch(&mut rig).await;
    let path = rig.path();
    let store = std::sync::Arc::new(GuardedStore::new(rig.fixture.authority_store(0)));
    let (arrived, release) = store.arm_post_cas_pause();
    let mut future = Box::pin(rig.coord.install_owner(shard, grant.grant_id(), &*store));
    tokio::select! {
        result = &mut future => panic!("completed before its post-CAS boundary: {result:?}"),
        arrived = arrived => arrived.expect("post-CAS arrival"),
    }
    store.fail_next_versioned_read();
    release.send(()).expect("release the parked CAS");
    assert_eq!(future.await.unwrap_err(), ControlError::AmbiguousWrite);
    assert_eq!(store.counts(), (0, 1, 0), "no duplicate CAS");
    let applied = owner_qpub(shard, 2, 1, 1, 1);
    assert_eq!(
        rig.fixture.root_get(&path).body,
        applied,
        "the forwarded real CAS really applied"
    );
    elect_successor(&mut rig, 10).await;
    let confirm_store = GuardedStore::new(rig.fixture.authority_store(0));
    let confirmed = rig
        .coord
        .install_owner(shard, grant.grant_id(), &confirm_store)
        .await
        .expect("fresh read-only confirmation");
    assert_eq!(confirmed.owner().epoch().get(), 1);
    assert_eq!(confirmed.revision().get(), 2);
    assert_eq!(confirm_store.counts(), (0, 0, 0));
    assert_eq!(rig.fixture.root_get(&path).body, applied);
    rig.cluster.finish().await;
}

// ===========================================================================
// D05-H — format-1 Active owner installation, transfer and durable history.
// ===========================================================================

fn reseal_qcat_lifecycle(mut value: Vec<u8>) -> Vec<u8> {
    let body_len = value.len() - 32;
    let mut hasher = Sha256::new();
    hasher.update(b"quervant-catalog-record-v1\0");
    hasher.update(&value[..body_len]);
    value.truncate(body_len);
    value.extend_from_slice(&hasher.finalize());
    value
}

async fn seed_active_fixture(cluster: &mut ClusterFixture, index: IndexId) -> Vec<u8> {
    let key = index_key(index);
    let before = cluster.root().snapshot(b"/quervant/v1/").await;
    let provisioned = record(&before, &key).value.clone();
    let offset = index_lifecycle_offset(&provisioned);
    assert_eq!(lifecycle_tag(&provisioned), 5);
    assert_eq!(provisioned[offset], 5);
    let mut active = provisioned.clone();
    active[offset] = 6;
    let active = reseal_qcat_lifecycle(active);
    cluster
        .root()
        .try_put(&key, &active)
        .await
        .expect("Active seed put");
    let after = cluster.root().snapshot(b"/quervant/v1/").await;
    assert_eq!(after.revision, before.revision + 1);
    assert_eq!(after.records.len(), before.records.len());
    for (other_key, before_record) in &before.records {
        let after_record = record(&after, other_key);
        if *other_key == key {
            assert_eq!(before_record.value, provisioned);
            assert_eq!(after_record.value, active);
        } else {
            assert_eq!(
                before_record, after_record,
                "Active seed changed unrelated {other_key:?}"
            );
        }
    }
    assert_eq!(
        record(&after, &key).value,
        active,
        "independent raw Active bytes"
    );
    assert_eq!(
        cluster
            .root()
            .try_exact(&key)
            .await
            .expect("raw Active read")
            .expect("present")
            .value,
        active
    );
    let mut catalog = EtcdCatalog::open(cluster.config(&cluster.pki.catalog_writer))
        .await
        .expect("catalog open");
    let view = catalog.view().await.expect("catalog view");
    assert_eq!(
        catalog
            .get_by_id(&view, index)
            .await
            .expect("Active entry")
            .expect("present")
            .metadata()
            .lifecycle(),
        IndexLifecycle::Active
    );
    active
}

fn closed_recovery_record(index: IndexId, shard: u32) -> Vec<u8> {
    let mut body = CID_BYTES.to_vec();
    body.extend_from_slice(&index.get().to_be_bytes());
    body.extend_from_slice(&shard.to_be_bytes());
    body.extend_from_slice(&1u64.to_be_bytes());
    body.push(2); // FENCING
    body.push(1); // operation present
    body.extend_from_slice(&1u64.to_be_bytes());
    body.extend_from_slice(&2u64.to_be_bytes());
    qcat(8, &body)
}

#[tokio::test]
#[ignore = "requires owned three-member etcd and pinned RustFS; run tests/distributed/run-publication.sh"]
async fn active_real_owner_transfer_publication_and_history() {
    let mut rig = installation_rig("active-transfer").await;
    let shard = rig.shard();
    let path = rig.path();
    seed_active_fixture(&mut rig.cluster, rig.index).await;

    // Initial owner installation on Active: exact independently assembled QPUB,
    // one CAS, no create/delete and no etcd write.
    let grant = allocate_epoch(&mut rig).await;
    assert_eq!(grant.epoch().get(), 1);
    let initial_pointer = rig.fixture.root_get(&path);
    assert_eq!(
        initial_pointer.body,
        initial_qpub(shard),
        "fixture begins from the initial QPUB"
    );
    let initial_etag = initial_pointer.etag().expect("initial ETag");
    let etcd_before_install = rig.cluster.root().snapshot(b"/quervant/v1/").await;
    let keys_before_install = rig.fixture.list_keys();
    let store = GuardedStore::new(rig.fixture.authority_store(0));
    let installed = rig
        .coord
        .install_owner(shard, grant.grant_id(), &store)
        .await
        .expect("Active owner install");
    assert_eq!(installed.owner().epoch().get(), 1);
    assert_eq!(installed.revision().get(), 2);
    let expected_first = owner_qpub(shard, 2, 1, 1, 1);
    let after_install = rig.fixture.root_get(&path);
    assert_eq!(after_install.body, expected_first);
    let etag_after_install = after_install.etag().expect("installed ETag");
    assert_ne!(etag_after_install, initial_etag);
    assert_eq!(store.counts(), (0, 1, 0), "one CAS, no create or delete");
    assert_eq!(store.mutation_counts(), (0, 1, 0));
    assert_eq!(
        rig.cluster.root().snapshot(b"/quervant/v1/").await.records,
        etcd_before_install.records,
        "owner installation writes no etcd"
    );
    assert_eq!(rig.fixture.list_keys(), keys_before_install);

    // A stale future-epoch grant refuses before any CAS or pointer change.
    let stale_store = GuardedStore::new(rig.fixture.authority_store(0));
    assert_eq!(
        rig.coord
            .install_owner(
                shard,
                GrantId::from_parts(
                    RecoveryGeneration::new(1).unwrap(),
                    OwnerEpoch::new(2).unwrap()
                ),
                &stale_store,
            )
            .await
            .unwrap_err(),
        ControlError::StaleAssignment
    );
    assert_eq!(stale_store.counts(), (0, 0, 0));
    assert_eq!(rig.fixture.root_get(&path).body, expected_first);
    assert_eq!(
        rig.fixture.root_etag(&path).as_deref(),
        Some(etag_after_install.as_str())
    );

    // Seed a complete committed descriptor and a predecessor history object
    // independently, then transfer ownership to a restarted writer incarnation.
    let manifest = b"active-t5 manifest bytes".to_vec();
    let intent = b"active-t5 intent bytes".to_vec();
    let committed = committed_owner_qpub(shard, 3, 1, 1, 1, &manifest, [0xa1; 16], &intent);
    assert_eq!(rig.fixture.root_put(&path, &committed).status, 200);
    let committed_etag = rig.fixture.root_etag(&path).expect("committed ETag");
    let history_path = rig.fixture.layouts[0].full(&rig.fixture.layouts[0].rel_history(1));
    let history_bytes = b"active-t5 history sentinel".to_vec();
    assert_eq!(
        rig.fixture.root_put(&history_path, &history_bytes).status,
        200
    );
    let keys_before_transfer = rig.fixture.list_keys();

    restart_writer(&mut rig).await;
    let successor = allocate_epoch(&mut rig).await;
    assert_eq!(successor.epoch().get(), 2);
    assert_eq!(successor.incarnation().get(), 2);
    let etcd_before_transfer = rig.cluster.root().snapshot(b"/quervant/v1/").await;
    let successor_store = GuardedStore::new(rig.fixture.authority_store(0));
    let installed_successor = rig
        .coord
        .install_owner(shard, successor.grant_id(), &successor_store)
        .await
        .expect("Active owner transfer");
    assert_eq!(installed_successor.owner().epoch().get(), 2);
    assert_eq!(installed_successor.owner().incarnation().get(), 2);
    assert_eq!(installed_successor.revision().get(), 4);
    let expected_transfer = committed_owner_qpub(shard, 4, 2, 1, 2, &manifest, [0xa1; 16], &intent);
    let after_transfer = rig.fixture.root_get(&path);
    assert_eq!(
        after_transfer.body, expected_transfer,
        "owner transfer preserves the complete committed descriptor"
    );
    let transfer_etag = after_transfer.etag().expect("transfer ETag");
    assert_ne!(transfer_etag, committed_etag);
    assert_eq!(successor_store.counts(), (0, 1, 0));
    assert_eq!(successor_store.mutation_counts(), (0, 1, 0));
    assert_eq!(
        rig.cluster.root().snapshot(b"/quervant/v1/").await.records,
        etcd_before_transfer.records,
        "owner transfer writes no etcd"
    );
    assert_eq!(
        rig.fixture.root_get(&history_path).body,
        history_bytes,
        "history object is untouched by owner transfer"
    );
    let mut keys_after_transfer = rig.fixture.list_keys();
    keys_after_transfer.sort();
    let mut expected_keys = keys_before_transfer.clone();
    expected_keys.sort();
    assert_eq!(keys_after_transfer, expected_keys);

    // Corrupt, missing and closed-gate authority all refuse without CAS or
    // rewriting/creating any object and preserve the exact pointer bytes.
    let etcd_baseline = rig.cluster.root().snapshot(b"/quervant/v1/").await;
    let gate_key = recovery_key(rig.index, 0);
    let gate_before = record(&etcd_baseline, &gate_key).clone();
    rig.cluster
        .root()
        .try_put(&gate_key, &closed_recovery_record(rig.index, 0))
        .await
        .expect("close gate");
    let closed_etcd = rig.cluster.root().snapshot(b"/quervant/v1/").await;
    let closed_store = GuardedStore::new(rig.fixture.authority_store(0));
    assert_eq!(
        rig.coord
            .install_owner(shard, successor.grant_id(), &closed_store)
            .await
            .unwrap_err(),
        ControlError::InvalidAuthority
    );
    assert_eq!(closed_store.counts(), (0, 0, 0));
    assert_eq!(rig.fixture.root_get(&path).body, expected_transfer);
    assert_eq!(
        rig.fixture.root_etag(&path).as_deref(),
        Some(transfer_etag.as_str())
    );
    assert_eq!(
        rig.cluster.root().snapshot(b"/quervant/v1/").await.records,
        closed_etcd.records
    );
    rig.cluster
        .root()
        .try_put(&gate_key, &gate_before.value)
        .await
        .expect("restore gate");

    assert_eq!(
        rig.fixture
            .root_put(&path, b"corrupt-active-authority")
            .status,
        200
    );
    let corrupt_store = GuardedStore::new(rig.fixture.authority_store(0));
    assert!(
        rig.coord
            .install_owner(shard, successor.grant_id(), &corrupt_store)
            .await
            .is_err()
    );
    assert_eq!(corrupt_store.counts(), (0, 0, 0));
    assert_eq!(
        rig.fixture.root_get(&path).body,
        b"corrupt-active-authority",
        "corrupt authority is never repaired by installation"
    );
    assert_eq!(rig.fixture.root_delete(&path).status, 204);
    let missing_store = GuardedStore::new(rig.fixture.authority_store(0));
    assert_eq!(
        rig.coord
            .install_owner(shard, successor.grant_id(), &missing_store)
            .await
            .unwrap_err(),
        ControlError::MissingAuthority
    );
    assert_eq!(missing_store.counts(), (0, 0, 0));
    assert_ne!(rig.fixture.root_get(&path).status, 200);
    assert_eq!(rig.fixture.root_put(&path, &expected_transfer).status, 200);
    assert_eq!(rig.fixture.root_get(&path).body, expected_transfer);
    assert_eq!(
        rig.fixture.root_etag(&path).as_deref(),
        Some(transfer_etag.as_str())
    );

    rig.cluster.finish().await;
}
