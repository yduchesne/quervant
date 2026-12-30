//! D04-G2 real-boundary acceptance (R1–R4): owned three-member etcd + RustFS.
//!
//! These cases are `#[ignore]`d by default and selected only by
//! `bash tests/distributed/run-publication.sh`. They live inside the crate
//! because the sealed publication caller can only be minted from a verified D01
//! principal, which is deliberately not constructible from an external
//! integration-test crate; no forgeable production constructor exists.
//!
//! Each case starts an owned authenticated three-member etcd cluster and a fresh
//! owned RustFS bucket with a scoped Authority principal. The production
//! Coordinator receives only the explicitly qualified scoped Authority
//! `S3ObjectStore`; root credentials are test-only for provisioning, candidate
//! uploads, deliberate corruption and independent byte/ETag/etcd observations.

#![allow(dead_code)]

#[path = "../../../tests/control/fixture.rs"]
mod cluster_fixture;
#[path = "../../../../quervant-objectstore/tests/support/credentials.rs"]
mod credentials;
#[path = "../../../tests/control/pki.rs"]
mod pki;
#[path = "../../../../quervant-objectstore/tests/support/rustfs_fixture.rs"]
mod rustfs_fixture;
#[path = "../../../tests/support/publication.rs"]
mod support_publication;

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use sha2::{Digest, Sha256};

use quervant_core::analysis::{AnalyzerRegistry, NeverCancel};
use quervant_core::contract::budget::Budgets;
use quervant_core::contract::document::{Cardinality, Document, DocumentKey, FieldValues};
use quervant_core::contract::query::Query;
use quervant_core::contract::result::TopK;
use quervant_core::contract::schema::{FieldDefinition, FieldOptions, Schema};
use quervant_core::contract::value::{FieldType, FieldValue};
use quervant_core::index::IndexLimits;
use quervant_core::remote::{
    ExternalGenerationReader, ExternalPublicationWriter, PreparationOutcome, PreparedGeneration,
    RemoteBaseGeneration, RemoteConfig, RemoteGeneration,
};
use quervant_core::search::{LexicalSearcher, SearchLimits};
use quervant_core::segment::{Manifest, SegmentLimits};

use quervant_distributed::catalog::{
    EtcdCatalog, IndexId, IndexLifecycle, IndexName, LogicalShardId, OperationId,
    ProvisioningOperationId, RoutingTopology,
};
use quervant_distributed::control::{
    Advertisement, BeginOutcome, ConfirmOutcome, ControlError, ControlReader, Coordinator,
    CoordinatorId, CoordinatorTick, FailureDomain, FinishOutcome, Incarnation, NodeAgent,
    NodeCapacity, NodeId, NodeProfile, PlacementPolicy, RoleMask, bootstrap_control,
};
use quervant_distributed::publication::{
    AdmissionFailure, CommittedGenerationId, GrantId, InstalledOwner, MetadataError,
    NodeEnrollment, OwnerEpoch, PointerRevision, PointerState, PublicationCaller,
    PublicationHistory, PublicationIntent, PublicationPointer, PublicationVerifier, PublishAttempt,
    PublishError, ReconcileOutcome, RecoveryGeneration, RecoveryOperationId, Transition,
    canonical_data_prefix, history_key, intent_key, manifest_key,
};
use quervant_distributed::service::{Principal, ServiceRole};
use quervant_objectstore::{
    ByteRange, ConditionalObjectStore, ConditionalWriteError, ContentDescriptor, ObjectKey,
    ObjectMetadata, ObjectStore, ObjectStoreCapabilities, ObjectStoreError, PutOutcome,
    PutPrecondition, S3Config, S3ObjectStore, TransferLimits, VersionedObject,
};

use cluster_fixture::{ClusterFixture, RawRecord};
use credentials::Layout;
use support_publication::PublicationFixture;

const CID_BYTES: [u8; 16] = [0x21; 16];
const LEADER_KEY: &[u8] = b"/quervant/v1/control/leader";

fn cid() -> quervant_distributed::catalog::ClusterId {
    quervant_distributed::catalog::ClusterId::from_bytes(CID_BYTES).unwrap()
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

fn provisioning_op(byte: u8) -> ProvisioningOperationId {
    ProvisioningOperationId::new(op(byte))
}

fn logical_shard(index: IndexId, shard: u32) -> LogicalShardId {
    RoutingTopology::new(2)
        .unwrap()
        .shard(cid(), index, shard)
        .unwrap()
}

fn numeric_schema() -> Schema {
    let n = FieldDefinition::new(
        "n",
        FieldType::U64,
        Cardinality::Single,
        FieldOptions::new(false, true, false),
    );
    Schema::new(vec![n], None).unwrap()
}

fn text_schema() -> Schema {
    let body = FieldDefinition::new(
        "body",
        FieldType::Text,
        Cardinality::Single,
        FieldOptions::indexed_stored(),
    )
    .with_analyzer("standard_folded");
    Schema::new(vec![body], None).unwrap()
}

fn document(key: &str, value: u64) -> Document {
    let mut document = Document::new(DocumentKey::new(key).unwrap());
    document
        .insert("n", FieldValues::Single(FieldValue::U64(value)))
        .unwrap();
    document
}

fn text_document(key: &str, text: &str) -> Document {
    let mut document = Document::new(DocumentKey::new(key).unwrap());
    document
        .insert(
            "body",
            FieldValues::Single(FieldValue::Text(text.to_owned())),
        )
        .unwrap();
    document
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

fn publication(byte: u8) -> quervant_distributed::publication::PublicationId {
    quervant_distributed::publication::PublicationId::from_bytes([byte; 16]).unwrap()
}

fn generation(value: u64) -> CommittedGenerationId {
    CommittedGenerationId::new(value).unwrap()
}

fn changed(
    result: Result<Transition, quervant_distributed::publication::PublicationError>,
) -> PublicationPointer {
    match result.expect("changed transition") {
        Transition::Changed(pointer) => pointer,
        Transition::Unchanged => panic!("expected a changed transition"),
    }
}

fn temp_workspace(name: &str) -> PathBuf {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    std::env::temp_dir().join(format!(
        "quervant-g2-real-{}-{name}-{nanos}",
        std::process::id()
    ))
}

fn assert_not_admitted(result: Result<ReconcileOutcome, PublishError>, expected: AdmissionFailure) {
    match result {
        Err(PublishError::NotAdmitted(reason)) => assert_eq!(reason, expected),
        other => panic!("expected NotAdmitted({expected:?}), got {other:?}"),
    }
}

fn assert_candidate_rejected(result: Result<ReconcileOutcome, PublishError>) {
    assert!(
        matches!(result, Err(PublishError::Candidate(_))),
        "expected a candidate verification failure, got {result:?}"
    );
}

// ---------------------------------------------------------------------------
// Independent QCAT / QPUB oracles.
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

fn recovery_key(index: IndexId, shard: u32) -> Vec<u8> {
    format!("/quervant/v1/publication/recovery/{index}/{shard:08x}").into_bytes()
}

fn grant_key(index: IndexId, shard: u32) -> Vec<u8> {
    format!("/quervant/v1/publication/grants/{index}/{shard:08x}").into_bytes()
}

fn closed_gate_record(index: IndexId, shard: u32) -> Vec<u8> {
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

fn grant_id_bytes(generation: u64, owner_epoch: u64) -> [u8; 16] {
    let mut bytes = [0u8; 16];
    bytes[..8].copy_from_slice(&generation.to_be_bytes());
    bytes[8..].copy_from_slice(&owner_epoch.to_be_bytes());
    bytes
}

fn owner_body(
    shard: LogicalShardId,
    revision_value: u64,
    owner_epoch: u64,
    node: u64,
    incarnation: u64,
) -> Vec<u8> {
    let mut frame = b"QPUB".to_vec();
    frame.extend_from_slice(&1u16.to_be_bytes());
    frame.extend_from_slice(&[0, 0]);
    frame.extend_from_slice(shard.cluster().as_bytes());
    frame.extend_from_slice(&shard.index().get().to_be_bytes());
    frame.extend_from_slice(&shard.shard().to_be_bytes());
    frame.extend_from_slice(&revision_value.to_be_bytes());
    frame.extend_from_slice(&1u64.to_be_bytes());
    frame.push(1);
    frame.push(0);
    frame.push(1);
    frame.extend_from_slice(&node.to_be_bytes());
    frame.extend_from_slice(&incarnation.to_be_bytes());
    frame.extend_from_slice(&owner_epoch.to_be_bytes());
    frame.extend_from_slice(&grant_id_bytes(1, owner_epoch));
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
    frame.push(1);
    frame.extend_from_slice(&(bytes.len() as u64).to_be_bytes());
    frame.extend_from_slice(&Sha256::digest(bytes));
}

/// Independently assemble a QPUB with an installed owner and no committed
/// generation.
fn owner_qpub(
    shard: LogicalShardId,
    revision_value: u64,
    owner_epoch: u64,
    node: u64,
    incarnation: u64,
) -> Vec<u8> {
    let mut body = owner_body(shard, revision_value, owner_epoch, node, incarnation);
    body.push(0);
    seal_qpub(body)
}

/// Independently assemble a QPUB with an installed owner and one committed
/// generation descriptor.
#[allow(clippy::too_many_arguments)]
pub(super) fn committed_owner_qpub(
    shard: LogicalShardId,
    revision_value: u64,
    owner_epoch: u64,
    node: u64,
    incarnation: u64,
    generation_value: u64,
    manifest: &[u8],
    publication_id: [u8; 16],
    intent: &[u8],
) -> Vec<u8> {
    let mut body = owner_body(shard, revision_value, owner_epoch, node, incarnation);
    body.push(1);
    body.extend_from_slice(&generation_value.to_be_bytes());
    push_descriptor(&mut body, manifest);
    body.extend_from_slice(&publication_id);
    push_descriptor(&mut body, intent);
    seal_qpub(body)
}

/// Independently assemble the exact initial `NORMAL`, generation-one QPUB with
/// no recovery operation, owner or committed generation.
fn remote_of(
    committed: quervant_distributed::publication::CommittedGeneration,
) -> RemoteGeneration {
    RemoteGeneration::new(committed.generation().get(), committed.manifest())
        .expect("committed generation is a valid remote selection")
}

fn initial_qpub(shard: LogicalShardId, revision_value: u64) -> Vec<u8> {
    let mut body = b"QPUB".to_vec();
    body.extend_from_slice(&1u16.to_be_bytes());
    body.extend_from_slice(&[0, 0]);
    body.extend_from_slice(shard.cluster().as_bytes());
    body.extend_from_slice(&shard.index().get().to_be_bytes());
    body.extend_from_slice(&shard.shard().to_be_bytes());
    body.extend_from_slice(&revision_value.to_be_bytes());
    body.extend_from_slice(&1u64.to_be_bytes());
    body.push(1);
    body.push(0);
    body.push(0);
    body.push(0);
    seal_qpub(body)
}

/// Independently assemble the exact initial empty grant-allocation record at
/// generation one.
fn initial_allocation_record(index: IndexId, shard: u32) -> Vec<u8> {
    let mut body = CID_BYTES.to_vec();
    body.extend_from_slice(&index.get().to_be_bytes());
    body.extend_from_slice(&shard.to_be_bytes());
    body.extend_from_slice(&1u64.to_be_bytes());
    body.push(0);
    qcat(7, &body)
}

/// Independently assemble the exact initial `NORMAL`, generation-one recovery
/// gate with no operation.
fn initial_gate_record(index: IndexId, shard: u32) -> Vec<u8> {
    let mut body = CID_BYTES.to_vec();
    body.extend_from_slice(&index.get().to_be_bytes());
    body.extend_from_slice(&shard.to_be_bytes());
    body.extend_from_slice(&1u64.to_be_bytes());
    body.push(1);
    body.push(0);
    qcat(8, &body)
}

fn assert_term_hits(
    rig: &RealRig,
    reader: &ExternalGenerationReader<S3ObjectStore>,
    term: &str,
    expected: &[&str],
) {
    let mut keys = rig.search_keys(
        reader,
        Query::Term {
            field: "body".to_owned(),
            value: FieldValue::Text(term.to_owned()),
        },
    );
    keys.sort();
    let mut expected: Vec<&str> = expected.to_vec();
    expected.sort_unstable();
    assert_eq!(keys, expected, "term {term} hits");
}

pub(super) fn assert_match_all(
    rig: &RealRig,
    reader: &ExternalGenerationReader<S3ObjectStore>,
    expected: &[&str],
) {
    let mut keys = rig.search_keys(reader, Query::MatchAll);
    keys.sort();
    let mut expected: Vec<&str> = expected.to_vec();
    expected.sort_unstable();
    assert_eq!(keys, expected, "materialized document keys");
}

// ---------------------------------------------------------------------------
// A forwarding production-store wrapper with real fault switches.
// ---------------------------------------------------------------------------

/// A forwarding store that counts provider submissions and can hold, withhold or
/// alter an acknowledgment around the real call.
pub(super) struct GuardedStore<S> {
    inner: S,
    creates: AtomicU64,
    puts: AtomicU64,
    swaps: AtomicU64,
    deletes: AtomicU64,
    heads: AtomicU64,
    uncertain_cas_applied: AtomicBool,
    uncertain_cas_not_applied: AtomicBool,
    fail_read_after_cas: AtomicBool,
    fail_next_read: AtomicBool,
    versioned_reads: AtomicU64,
    get_keys: Mutex<Vec<String>>,
    pre_cas: Mutex<Option<Pause>>,
    post_cas: Mutex<Option<Pause>>,
    put_override: Mutex<Option<Arc<S>>>,
}

struct Pause {
    arrived: tokio::sync::oneshot::Sender<()>,
    release: tokio::sync::oneshot::Receiver<()>,
}

impl<S> GuardedStore<S> {
    pub(super) fn new(inner: S) -> Self {
        Self {
            inner,
            creates: AtomicU64::new(0),
            puts: AtomicU64::new(0),
            swaps: AtomicU64::new(0),
            deletes: AtomicU64::new(0),
            heads: AtomicU64::new(0),
            uncertain_cas_applied: AtomicBool::new(false),
            uncertain_cas_not_applied: AtomicBool::new(false),
            fail_read_after_cas: AtomicBool::new(false),
            fail_next_read: AtomicBool::new(false),
            versioned_reads: AtomicU64::new(0),
            get_keys: Mutex::new(Vec::new()),
            pre_cas: Mutex::new(None),
            post_cas: Mutex::new(None),
            put_override: Mutex::new(None),
        }
    }

    /// Routes exactly the next forwarded `put` through the supplied store
    /// while retaining this wrapper's single `puts` submission counter.
    /// Test-only controls use a root-backed store for a disposable key without
    /// changing the scoped store used by the production publication path.
    pub(super) fn use_store_for_next_put(&self, store: S) {
        *self.put_override.lock().unwrap() = Some(Arc::new(store));
    }

    pub(super) fn counts(&self) -> (u64, u64, u64) {
        (
            self.creates.load(Ordering::SeqCst),
            self.swaps.load(Ordering::SeqCst),
            self.deletes.load(Ordering::SeqCst),
        )
    }

    pub(super) fn reset(&self) {
        self.creates.store(0, Ordering::SeqCst);
        self.puts.store(0, Ordering::SeqCst);
        self.swaps.store(0, Ordering::SeqCst);
        self.deletes.store(0, Ordering::SeqCst);
        self.heads.store(0, Ordering::SeqCst);
        self.versioned_reads.store(0, Ordering::SeqCst);
        self.get_keys.lock().unwrap().clear();
        self.put_override.lock().unwrap().take();
    }

    pub(super) fn heads(&self) -> u64 {
        self.heads.load(Ordering::SeqCst)
    }

    pub(super) fn puts(&self) -> u64 {
        self.puts.load(Ordering::SeqCst)
    }

    pub(super) fn get_keys(&self) -> Vec<String> {
        self.get_keys.lock().unwrap().clone()
    }

    pub(super) fn versioned_reads(&self) -> u64 {
        self.versioned_reads.load(Ordering::SeqCst)
    }

    fn arm_pre_cas(
        &self,
    ) -> (
        tokio::sync::oneshot::Receiver<()>,
        tokio::sync::oneshot::Sender<()>,
    ) {
        Self::arm_pause(&self.pre_cas)
    }

    fn arm_post_cas(
        &self,
    ) -> (
        tokio::sync::oneshot::Receiver<()>,
        tokio::sync::oneshot::Sender<()>,
    ) {
        Self::arm_pause(&self.post_cas)
    }

    fn arm_pause(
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

    async fn wait_pause(slot: &Mutex<Option<Pause>>) -> Result<(), ConditionalWriteError> {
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
                crate::host::test_support::StageGateError::SenderLost => {
                    ObjectStoreError::Cancelled
                }
                crate::host::test_support::StageGateError::Expired => ObjectStoreError::Timeout,
            };
            ConditionalWriteError::OutcomeUnknown(error)
        })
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
        let override_store = self.put_override.lock().unwrap().take();
        let target = override_store.as_deref().unwrap_or(&self.inner);
        target.put(key, expected, body, precondition, limits).await
    }

    async fn get(
        &self,
        key: &ObjectKey,
        range: Option<ByteRange>,
        limits: &TransferLimits,
    ) -> Result<Vec<u8>, ObjectStoreError> {
        self.get_keys.lock().unwrap().push(key.as_str().to_owned());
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
        self.creates.fetch_add(1, Ordering::SeqCst);
        self.inner
            .create_if_absent(key, content, body, limits)
            .await
    }

    async fn compare_and_swap(
        &self,
        key: &ObjectKey,
        expected_version: &quervant_objectstore::ObjectVersion,
        content: &ContentDescriptor,
        body: &[u8],
        limits: &TransferLimits,
    ) -> Result<(), ConditionalWriteError> {
        Self::wait_pause(&self.pre_cas).await?;
        self.swaps.fetch_add(1, Ordering::SeqCst);
        if self.uncertain_cas_not_applied.swap(false, Ordering::SeqCst) {
            return Err(ConditionalWriteError::OutcomeUnknown(
                ObjectStoreError::Timeout,
            ));
        }
        let result = self
            .inner
            .compare_and_swap(key, expected_version, content, body, limits)
            .await;
        if result.is_ok() {
            Self::wait_pause(&self.post_cas).await?;
        }
        if self.fail_read_after_cas.swap(false, Ordering::SeqCst) {
            self.fail_next_read.store(true, Ordering::SeqCst);
        }
        if result.is_ok() && self.uncertain_cas_applied.swap(false, Ordering::SeqCst) {
            return Err(ConditionalWriteError::OutcomeUnknown(
                ObjectStoreError::Timeout,
            ));
        }
        result
    }
}

/// Reseal one format-1 QCAT frame after its validated lifecycle byte changed.
fn reseal_qcat(mut value: Vec<u8>) -> Vec<u8> {
    assert_eq!(&value[..4], b"QCAT");
    let body_len = u32::from_be_bytes(value[8..12].try_into().unwrap()) as usize;
    assert_eq!(value.len(), 12 + body_len + 32);
    let mut hasher = Sha256::new();
    hasher.update(b"quervant-catalog-record-v1\0");
    hasher.update(&value[..12 + body_len]);
    value.truncate(12 + body_len);
    value.extend_from_slice(&hasher.finalize());
    value
}

/// Seed format-1 Active only after a real completed Provisioned fixture: copy
/// the validated index body, change only lifecycle to tag 6, reseal the QCAT
/// checksum and write through the fixture-only root client.
async fn seed_active_etcd(cluster: &mut ClusterFixture, index: IndexId) -> Vec<u8> {
    let key = format!("/quervant/v1/catalog/indexes/{:016x}", index.get()).into_bytes();
    let before = cluster.root().snapshot(b"/quervant/v1/").await;
    let provisioned = before
        .records
        .get(&key)
        .expect("seeded index record")
        .value
        .clone();
    let name_len = usize::from(provisioned[12 + 16 + 8]);
    let offset = 12 + 16 + 8 + 1 + name_len;
    assert_eq!(provisioned[offset], 5, "fixture starts Provisioned");
    let mut active = provisioned.clone();
    active[offset] = 6;
    let active = reseal_qcat(active);
    cluster
        .root()
        .try_put(&key, &active)
        .await
        .expect("Active seed put");
    let after = cluster.root().snapshot(b"/quervant/v1/").await;
    assert_eq!(after.revision, before.revision + 1);
    assert_eq!(after.records.len(), before.records.len());
    for (other_key, before_record) in &before.records {
        let after_record = after
            .records
            .get(other_key)
            .unwrap_or_else(|| panic!("missing record after Active seed {other_key:?}"));
        if *other_key == key {
            assert_eq!(before_record.value, provisioned);
            assert_eq!(after_record.value, active);
        } else {
            assert_eq!(
                before_record, after_record,
                "Active seed changed {other_key:?}"
            );
        }
    }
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

// ---------------------------------------------------------------------------
// Real fixture.
// ---------------------------------------------------------------------------

pub(super) struct RealRig {
    pub(super) cluster: ClusterFixture,
    pub(super) fixture: PublicationFixture,
    pub(super) index: IndexId,
    pub(super) coord: Coordinator,
    pub(super) node: NodeAgent,
    pub(super) root: Arc<S3ObjectStore>,
    pub(super) writer: Arc<S3ObjectStore>,
    pub(super) reader: Arc<S3ObjectStore>,
    pub(super) store: Arc<GuardedStore<S3ObjectStore>>,
    pub(super) verifier: PublicationVerifier,
    pub(super) schema: Schema,
    pub(super) workspace: PathBuf,
    pub(super) reader_workspace: PathBuf,
}

impl RealRig {
    pub(super) fn shard(&self) -> LogicalShardId {
        logical_shard(self.index, 0)
    }

    pub(super) fn layout(&self) -> &Layout {
        &self.fixture.layouts[0]
    }

    pub(super) fn pointer_path(&self) -> String {
        self.pointer_path_at(0)
    }

    pub(super) fn pointer_path_at(&self, shard: usize) -> String {
        assert!(shard < self.fixture.layouts.len(), "covered shard");
        self.fixture.layouts[shard].full("authority/CURRENT")
    }

    pub(super) fn shard_at(&self, shard: u32) -> LogicalShardId {
        logical_shard(self.index, shard)
    }

    pub(super) fn relative(&self, key: &ObjectKey) -> String {
        key.as_str()
            .strip_prefix(&format!("{}/", self.layout().shard_root()))
            .unwrap_or_else(|| panic!("key outside the shard root: {}", key.as_str()))
            .to_owned()
    }

    pub(super) fn intent_path(&self, intent: &PublicationIntent) -> String {
        let key = intent_key(
            self.shard(),
            generation(intent.generation()),
            intent.publication_id(),
        )
        .unwrap();
        self.layout().full(&self.relative(&key))
    }

    pub(super) fn history_path(&self, generation_value: u64) -> String {
        let key = history_key(self.shard(), generation(generation_value)).unwrap();
        self.layout().full(&self.relative(&key))
    }

    pub(super) fn caller(&self, node: u64, incarnation: u64) -> PublicationCaller {
        let principal = Principal::new("writer-node".to_owned(), ServiceRole::SearchNode);
        let enrollment = NodeEnrollment::new(
            "writer-node",
            NodeId::new(node).unwrap(),
            Incarnation::new(incarnation).unwrap(),
        )
        .unwrap();
        PublicationCaller::node(&principal, &enrollment).unwrap()
    }

    pub(super) fn owner(&self, node: u64, incarnation: u64, owner_epoch: u64) -> InstalledOwner {
        InstalledOwner::new(
            NodeId::new(node).unwrap(),
            Incarnation::new(incarnation).unwrap(),
            epoch(owner_epoch),
            GrantId::from_parts(recovery(1), epoch(owner_epoch)),
            recovery(1),
        )
        .unwrap()
    }

    pub(super) async fn prepare(
        &self,
        base: RemoteBaseGeneration,
        key: &str,
        value: u64,
    ) -> PreparedGeneration {
        self.prepare_document(base, document(key, value)).await
    }

    pub(super) async fn prepare_text(
        &self,
        base: RemoteBaseGeneration,
        key: &str,
        text: &str,
    ) -> PreparedGeneration {
        self.prepare_document(base, text_document(key, text)).await
    }

    pub(super) async fn prepare_document(
        &self,
        base: RemoteBaseGeneration,
        document: Document,
    ) -> PreparedGeneration {
        let key = document.key().as_str().to_owned();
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
        .expect("open external writer");
        writer.insert(document).expect("insert");
        let outcome = writer
            .prepare_commit()
            .await
            .inspect_err(|error| {
                crate::test_diagnostics::record(crate::test_diagnostics::prepare(&key, error));
            })
            .expect("prepare commit");
        let prepared = match outcome {
            PreparationOutcome::Prepared(prepared) => prepared,
            PreparationOutcome::NoChange => panic!("preparation must advance"),
        };
        writer.close().expect("close writer");
        let _ = std::fs::remove_dir_all(&workspace);
        prepared
    }

    pub(super) async fn open_reader(
        &self,
        selected: &RemoteGeneration,
    ) -> ExternalGenerationReader<S3ObjectStore> {
        let config = RemoteConfig::new(
            canonical_data_prefix(self.shard()).unwrap(),
            &self.reader_workspace,
        );
        ExternalGenerationReader::open_exact(
            Arc::clone(&self.reader),
            config,
            self.schema.clone(),
            AnalyzerRegistry::builtin(),
            IndexLimits::default(),
            selected.clone(),
        )
        .await
        .expect("open scoped reader from committed generation")
    }

    pub(super) fn search_keys(
        &self,
        reader: &ExternalGenerationReader<S3ObjectStore>,
        query: Query,
    ) -> Vec<String> {
        let snapshot = reader.snapshot();
        let registry = AnalyzerRegistry::builtin();
        let searcher =
            LexicalSearcher::new(&snapshot, &self.schema, &registry, SearchLimits::default());
        let response = searcher
            .search(
                &query,
                TopK::new(16).unwrap(),
                &Budgets::new(),
                &NeverCancel,
            )
            .expect("search committed generation");
        let mut keys: Vec<String> = response
            .hits
            .into_iter()
            .map(|hit| hit.key.as_str().to_owned())
            .collect();
        keys.sort();
        keys
    }

    pub(super) fn attempt(
        &self,
        expected_revision: u64,
        base: RemoteBaseGeneration,
        prepared: &PreparedGeneration,
        publication_byte: u8,
        owner_epoch: u64,
    ) -> PublishAttempt {
        PublishAttempt::new(
            self.shard(),
            recovery(1),
            GrantId::from_parts(recovery(1), epoch(owner_epoch)),
            revision(expected_revision),
            base,
            prepared.candidate().clone(),
            publication(publication_byte),
        )
        .unwrap()
    }

    pub(super) fn intent(
        &self,
        attempt: &PublishAttempt,
        node: u64,
        incarnation: u64,
        owner_epoch: u64,
    ) -> PublicationIntent {
        PublicationIntent::new(attempt.clone(), self.owner(node, incarnation, owner_epoch)).unwrap()
    }

    pub(super) async fn publish(
        &mut self,
        caller: &PublicationCaller,
        attempt: PublishAttempt,
    ) -> Result<ReconcileOutcome, PublishError> {
        let verifier = self.verifier.clone();
        self.coord
            .publish_generation(caller, attempt, &verifier, Arc::clone(&self.store))
            .await
    }

    pub(super) async fn etcd_image(&mut self) -> BTreeMap<Vec<u8>, RawRecord> {
        self.cluster.root().snapshot(b"/quervant/v1/").await.records
    }

    pub(super) async fn acquire(&mut self, id: u64) -> Coordinator {
        acquire(&mut self.cluster, id).await
    }

    pub(super) async fn restart_writer(&mut self) {
        reassign_writer(&mut self.node, &mut self.coord, &self.cluster).await;
    }

    pub(super) fn pointer(&self) -> PublicationPointer {
        let bytes = self.fixture.root_get(&self.pointer_path()).body;
        PublicationPointer::decode(&bytes, self.shard()).expect("canonical pointer bytes")
    }

    pub(super) fn authority() -> crate::control::RecoveryAuthorization {
        let principal = Principal::new(
            "publication-authority".to_owned(),
            ServiceRole::PublicationAuthority,
        );
        crate::control::RecoveryAuthorization::issue(&principal).expect("authority role")
    }

    pub(super) async fn recover(
        &mut self,
        operation: RecoveryOperationId,
    ) -> Result<crate::control::RecoveryOutcome, ControlError> {
        let authorization = Self::authority();
        let verifier = self.verifier.clone();
        self.coord
            .recover_generation(
                &authorization,
                self.shard(),
                operation,
                &verifier,
                Arc::clone(&self.store),
            )
            .await
    }

    pub(super) async fn gate(&mut self) -> crate::catalog::codec::RecoveryControl {
        let image = self.etcd_image().await;
        let record = image
            .get(&recovery_key(self.index, 0))
            .expect("durable recovery gate");
        crate::catalog::codec::RecoveryControl::decode(&record.value).expect("valid gate")
    }

    pub(super) async fn allocation(&mut self) -> crate::catalog::codec::GrantAllocation {
        let image = self.etcd_image().await;
        let record = image
            .get(&grant_key(self.index, 0))
            .expect("durable allocation");
        crate::catalog::codec::GrantAllocation::decode(&record.value).expect("valid allocation")
    }

    /// The exact manifest bytes of one prepared generation, read by root.
    pub(super) fn manifest_bytes(&self, candidate: &RemoteGeneration) -> Vec<u8> {
        let key = manifest_key(
            self.shard(),
            generation(candidate.generation()),
            candidate.manifest(),
        )
        .unwrap();
        let response = self
            .fixture
            .root_get(&self.layout().full(&self.relative(&key)));
        assert_eq!(
            response.status,
            200,
            "manifest object exists at {}",
            self.relative(&key)
        );
        response.body
    }
}

impl RealRig {
    /// Remove the disposable local workspaces and stop the owned etcd cluster.
    pub(super) async fn finish(self) {
        let _ = std::fs::remove_dir_all(&self.workspace);
        let _ = std::fs::remove_dir_all(&self.reader_workspace);
        let _ = std::fs::remove_dir_all(self.verifier.workspace_root());
        self.cluster.finish().await;
    }
}

async fn revoke_leader(cluster: &mut ClusterFixture) {
    let snapshot = cluster.root().snapshot(b"/quervant/v1/").await;
    if let Some(leader) = snapshot.records.get(LEADER_KEY)
        && leader.lease > 0
    {
        assert!(
            cluster.root().try_revoke_lease(leader.lease).await.is_ok(),
            "revoke the observed leader lease"
        );
    }
}

async fn acquire(cluster: &mut ClusterFixture, id: u64) -> Coordinator {
    revoke_leader(cluster).await;
    let mut fresh = Coordinator::new(
        cluster.endpoints(&cluster.pki.coord_a),
        CoordinatorId::new(id).unwrap(),
    );
    let deadline = tokio::time::Instant::now() + Duration::from_secs(60);
    loop {
        assert!(
            tokio::time::Instant::now() < deadline,
            "coordinator election"
        );
        match fresh.tick().await {
            Ok(CoordinatorTick::Acquired { .. }) => return fresh,
            Ok(
                CoordinatorTick::Standby
                | CoordinatorTick::Stable { .. }
                | CoordinatorTick::Changed { .. },
            )
            | Err(ControlError::Conflict | ControlError::Unavailable | ControlError::Deadline) => {}
            Err(error) => panic!("unexpected election failure: {error:?}"),
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

async fn reassign_writer(node: &mut NodeAgent, coord: &mut Coordinator, cluster: &ClusterFixture) {
    node.leave().await.expect("node leave");
    node.tick().await.expect("node re-register");
    let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
    loop {
        assert!(
            tokio::time::Instant::now() < deadline,
            "writer reassignment after restart"
        );
        match coord.tick().await {
            Ok(_)
            | Err(ControlError::Conflict | ControlError::Unavailable | ControlError::Deadline) => {}
            Err(error) => panic!("unexpected coordinator tick: {error:?}"),
        }
        let view = ControlReader::new(cluster.endpoints(&cluster.pki.observer))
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

pub(super) async fn real_rig(label: &str) -> RealRig {
    real_rig_with(label, numeric_schema()).await
}

async fn integrated_real_rig(label: &str) -> RealRig {
    real_rig_with(label, text_schema()).await
}

async fn base_real_rig(
    label: &str,
    schema: Schema,
) -> (RealRig, quervant_distributed::catalog::EntryVersion) {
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
    let mut coord = Coordinator::new(
        cluster.endpoints(&cluster.pki.coord_a),
        CoordinatorId::new(1).unwrap(),
    );
    let deadline = tokio::time::Instant::now() + Duration::from_secs(60);
    loop {
        assert!(
            tokio::time::Instant::now() < deadline,
            "initial coordinator election"
        );
        match coord.tick().await {
            Ok(CoordinatorTick::Acquired { .. }) => break,
            Ok(_)
            | Err(ControlError::Conflict | ControlError::Unavailable | ControlError::Deadline) => {}
            Err(error) => panic!("unexpected election failure: {error:?}"),
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    coord
        .configure_node(
            NodeProfile::new(
                NodeId::new(1).unwrap(),
                FailureDomain::new(1).unwrap(),
                RoleMask::BOTH,
                NodeCapacity::new(2, 2, 1, 12, 16).unwrap(),
            )
            .unwrap(),
        )
        .await
        .expect("configure node");
    coord
        .manage_index(index_id(), PlacementPolicy::new(2, 2, 3, 3, 4).unwrap())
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

    let fixture = PublicationFixture::provision(label, cid(), index_id(), 2).await;
    let root = Arc::new(
        S3ObjectStore::new(S3Config::rustfs(
            fixture.http.endpoint().to_owned(),
            fixture.http.region().to_owned(),
            fixture.bucket.clone(),
            fixture.root.access.clone(),
            fixture.root.secret.clone(),
        ))
        .expect("root store"),
    );
    let store = Arc::new(GuardedStore::new(fixture.authority_store(0)));
    let writer = Arc::new(fixture.writer_store(0));
    let reader = Arc::new(fixture.reader_store(0));

    let rig = RealRig {
        workspace: temp_workspace(label),
        reader_workspace: temp_workspace(&format!("{label}-reader")),
        cluster,
        fixture,
        index: index_id(),
        coord,
        node,
        root,
        writer,
        reader,
        store,
        verifier: PublicationVerifier::new(temp_workspace(&format!("{label}-verify"))),
        schema,
    };
    std::fs::create_dir_all(&rig.workspace).unwrap();
    std::fs::create_dir_all(&rig.reader_workspace).unwrap();
    rig.store.reset();
    (rig, expected_entry)
}

async fn provision_all_shards(
    rig: &mut RealRig,
    expected_entry: quervant_distributed::catalog::EntryVersion,
) {
    let operation = provisioning_op(0x91);
    assert_eq!(
        rig.coord
            .begin_provisioning(index_id(), expected_entry, operation)
            .await
            .expect("begin"),
        BeginOutcome::Admitted
    );
    let init_store = GuardedStore::new(rig.fixture.authority_store(0));
    for shard in 0..2u32 {
        assert_eq!(
            rig.coord
                .initialize_provisioning_shard(index_id(), operation, shard, &init_store)
                .await
                .expect("initialize"),
            ConfirmOutcome::Confirmed
        );
    }
    let finish_store = GuardedStore::new(rig.fixture.authority_store(0));
    assert_eq!(
        rig.coord
            .finish_provisioning(index_id(), operation, op(0x92), &finish_store)
            .await
            .expect("finish"),
        FinishOutcome::Provisioned
    );
}

async fn real_rig_with(label: &str, schema: Schema) -> RealRig {
    let (mut rig, expected_entry) = base_real_rig(label, schema).await;
    provision_all_shards(&mut rig, expected_entry).await;
    let shard = rig.shard();
    let grant = rig
        .coord
        .allocate_writer_grant(shard, rig.store.as_ref())
        .await
        .expect("allocate grant");
    assert_eq!(grant.epoch().get(), 1);
    let installed = rig
        .coord
        .install_owner(shard, grant.grant_id(), rig.store.as_ref())
        .await
        .expect("install owner");
    assert_eq!(installed.owner(), rig.owner(1, 1, 1));
    assert_eq!(installed.revision().get(), 2);
    // The integrated fixture always proves the scoped Writer may not replace
    // the occupied authoritative pointer.
    rig.fixture
        .assert_writer_cannot_replace_occupied_current(0)
        .await;
    rig.store.reset();
    rig
}

// ---------------------------------------------------------------------------
// R1 — real generation-1 and generation-2 publication.
// ---------------------------------------------------------------------------

#[tokio::test]
#[ignore = "requires owned three-member etcd and pinned RustFS; run tests/distributed/run-publication.sh"]
async fn publication_g2_real_r01_publishes_two_generations_on_real_services() {
    let mut rig = real_rig("g2-real-r1").await;
    let shard = rig.shard();
    let pointer_path = rig.pointer_path();
    assert_eq!(
        rig.fixture.root_get(&pointer_path).body,
        owner_qpub(shard, 2, 1, 1, 1),
        "the fixture starts from the exact admitted ownership record"
    );
    let initial_etag = rig.fixture.root_etag(&pointer_path).expect("initial ETag");
    let etcd_before = rig.etcd_image().await;

    let first = rig.prepare(RemoteBaseGeneration::Empty, "a", 1).await;
    let first_attempt = rig.attempt(2, RemoteBaseGeneration::Empty, &first, 0xa1, 1);
    let first_intent = rig.intent(&first_attempt, 1, 1, 1);
    assert_eq!(first.candidate().generation(), 1);
    let caller = rig.caller(1, 1);
    assert_eq!(
        rig.publish(&caller, first_attempt).await.unwrap(),
        ReconcileOutcome::CommittedCurrent
    );
    assert_eq!(rig.store.counts().1, 1, "exactly one publication CAS");

    // Independent root-observed bytes: the exact QINT and the exact QPUB.
    let first_intent_bytes = rig.fixture.root_get(&rig.intent_path(&first_intent)).body;
    assert_eq!(
        first_intent_bytes,
        first_intent.encode().expect("canonical intent bytes")
    );
    let expected_first = committed_owner_qpub(
        shard,
        3,
        1,
        1,
        1,
        1,
        &rig.manifest_bytes(first.candidate()),
        *first_intent.publication_id().as_bytes(),
        &first_intent_bytes,
    );
    assert_eq!(
        rig.fixture.root_get(&pointer_path).body,
        expected_first,
        "CURRENT is the exact independently assembled QPUB"
    );
    let first_etag = rig.fixture.root_etag(&pointer_path).expect("first ETag");
    assert_ne!(first_etag, initial_etag, "the pointer ETag changed");
    assert_ne!(
        rig.fixture.root_get(&rig.history_path(1)).status,
        200,
        "generation one creates no predecessor history"
    );

    // Generation two: the exact successor of the confirmed generation one.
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
        0xa2,
        1,
    );
    let second_intent = rig.intent(&second_attempt, 1, 1, 1);
    assert_eq!(
        rig.publish(&caller, second_attempt).await.unwrap(),
        ReconcileOutcome::CommittedCurrent
    );
    assert_eq!(rig.store.counts().1, 2, "one CAS per generation");
    let second_intent_bytes = rig.fixture.root_get(&rig.intent_path(&second_intent)).body;
    assert_eq!(
        second_intent_bytes,
        second_intent.encode().expect("canonical intent bytes")
    );
    let history = PublicationHistory::new(shard, first_intent.committed().unwrap()).unwrap();
    assert_eq!(
        rig.fixture.root_get(&rig.history_path(1)).body,
        history.encode().expect("canonical history bytes"),
        "the exact predecessor QHIS is preserved"
    );
    let expected_second = committed_owner_qpub(
        shard,
        4,
        1,
        1,
        1,
        2,
        &rig.manifest_bytes(second.candidate()),
        *second_intent.publication_id().as_bytes(),
        &second_intent_bytes,
    );
    assert_eq!(rig.fixture.root_get(&pointer_path).body, expected_second);
    let second_etag = rig.fixture.root_etag(&pointer_path).expect("second ETag");
    assert_ne!(second_etag, first_etag, "the pointer ETag changed again");
    assert_eq!(rig.store.counts().2, 0, "publication never deletes");
    assert_eq!(
        rig.etcd_image().await,
        etcd_before,
        "publication writes no etcd"
    );

    // Historical success after a subsequent generation is proven read-only.
    let original = rig.attempt(2, RemoteBaseGeneration::Empty, &first, 0xa1, 1);
    let before = rig.fixture.root_get(&pointer_path).body;
    assert_eq!(
        rig.publish(&caller, original).await.unwrap(),
        ReconcileOutcome::CommittedHistorical
    );
    assert_eq!(rig.fixture.root_get(&pointer_path).body, before);
    assert_eq!(
        rig.store.counts().1,
        2,
        "no second CAS for a historical proof"
    );
    rig.finish().await;
}

// ---------------------------------------------------------------------------
// R2 — a parked stale CAS cannot overwrite a takeover, and closed gates reject.
// ---------------------------------------------------------------------------

#[tokio::test]
#[ignore = "requires owned three-member etcd and pinned RustFS; run tests/distributed/run-publication.sh"]
async fn publication_g2_real_r02_takeover_and_closed_gate_fence_the_single_cas() {
    // Old before successor: a parked exact-token publication is fenced by a real
    // takeover and never overwrites it.
    let mut rig = real_rig("g2-real-r2").await;
    let shard = rig.shard();
    let pointer_path = rig.pointer_path();
    let prepared = rig.prepare(RemoteBaseGeneration::Empty, "a", 1).await;
    let attempt = rig.attempt(2, RemoteBaseGeneration::Empty, &prepared, 0xa1, 1);
    let caller = rig.caller(1, 1);
    let verifier = rig.verifier.clone();
    let (arrived, release) = rig.store.arm_pre_cas();
    let mut parked =
        Box::pin(
            rig.coord
                .publish_generation(&caller, attempt, &verifier, Arc::clone(&rig.store)),
        );
    {
        let arrival_stage = "pre-CAS boundary arrival";
        let arrival = bounded_gate_wait(
            RECOVERY_GATE_WAIT_BOUND,
            arrival_stage,
            || format!("counts={:?}", rig.store.counts()),
            async {
                tokio::select! {
                    result = &mut parked => Err(format!(
                        "completed before the CAS boundary: {result:?}"
                    )),
                    arrived = arrived => arrived
                        .map_err(|_| "pre-CAS arrival sender lost".to_owned()),
                }
            },
        )
        .await;
        if let Err(message) = arrival {
            panic!(
                "{message}: stage={arrival_stage} counts={:?}",
                rig.store.counts()
            );
        }
    }
    assert_eq!(rig.store.counts().1, 0, "a parked call forwards no CAS");
    assert_eq!(
        rig.fixture.root_get(&pointer_path).body,
        owner_qpub(shard, 2, 1, 1, 1),
        "the pointer is untouched while parked"
    );

    // Real takeover while the old invocation is parked: successor leadership, a
    // restarted writer incarnation and a higher durable grant.
    revoke_leader(&mut rig.cluster).await;
    let mut successor = acquire(&mut rig.cluster, 2).await;
    reassign_writer(&mut rig.node, &mut successor, &rig.cluster).await;
    let fresh = successor
        .allocate_writer_grant(shard, rig.store.as_ref())
        .await
        .expect("successor grant");
    assert_eq!(fresh.epoch().get(), 2);
    successor
        .install_owner(shard, fresh.grant_id(), rig.store.as_ref())
        .await
        .expect("successor installation");
    let takeover_bytes = rig.fixture.root_get(&pointer_path).body;
    let takeover_etag = rig.fixture.root_etag(&pointer_path).expect("takeover ETag");
    rig.store.reset();

    release.send(()).expect("release the parked CAS");
    let outcome = bounded_gate_wait(
        RECOVERY_GATE_WAIT_BOUND,
        "r2 fenced publication completion",
        || format!("counts={:?}", rig.store.counts()),
        parked,
    )
    .await
    .expect("a fenced request is definitively rejected");
    assert_eq!(outcome, ReconcileOutcome::Rejected);
    assert_eq!(
        rig.store.counts().1,
        1,
        "exactly one forwarded publication CAS"
    );
    assert_eq!(
        rig.fixture.root_get(&pointer_path).body,
        takeover_bytes,
        "the stale publication never overwrites the takeover"
    );
    assert_eq!(
        rig.fixture.root_etag(&pointer_path).as_deref(),
        Some(takeover_etag.as_str())
    );
    assert_eq!(rig.store.counts().2, 0, "no object is deleted");
    rig.coord = successor;

    // Successor first: a fresh admitted publication wins while an old
    // exact-token request is parked; the old request can only conflict.
    let mut rig = real_rig("g2-real-r2b").await;
    let pointer_path = rig.pointer_path();
    let prepared = rig.prepare(RemoteBaseGeneration::Empty, "a", 1).await;
    let old_attempt = rig.attempt(2, RemoteBaseGeneration::Empty, &prepared, 0xa1, 1);
    let winner_attempt = rig.attempt(2, RemoteBaseGeneration::Empty, &prepared, 0xb1, 1);
    let winner_intent = rig.intent(&winner_attempt, 1, 1, 1);
    let caller = rig.caller(1, 1);
    let verifier = rig.verifier.clone();
    let (arrived, release) = rig.store.arm_pre_cas();
    let mut parked = Box::pin(rig.coord.publish_generation(
        &caller,
        old_attempt,
        &verifier,
        Arc::clone(&rig.store),
    ));
    {
        let arrival_stage = "pre-CAS boundary arrival";
        let arrival = bounded_gate_wait(
            RECOVERY_GATE_WAIT_BOUND,
            arrival_stage,
            || format!("counts={:?}", rig.store.counts()),
            async {
                tokio::select! {
                    result = &mut parked => Err(format!(
                        "completed before the CAS boundary: {result:?}"
                    )),
                    arrived = arrived => arrived
                        .map_err(|_| "pre-CAS arrival sender lost".to_owned()),
                }
            },
        )
        .await;
        if let Err(message) = arrival {
            panic!(
                "{message}: stage={arrival_stage} counts={:?}",
                rig.store.counts()
            );
        }
    }
    revoke_leader(&mut rig.cluster).await;
    let mut successor = acquire(&mut rig.cluster, 3).await;
    let winner_store = Arc::new(GuardedStore::new(rig.fixture.authority_store(0)));
    let winner = successor
        .publish_generation(
            &caller,
            winner_attempt,
            &verifier,
            Arc::clone(&winner_store),
        )
        .await
        .expect("successor publication");
    assert_eq!(winner, ReconcileOutcome::CommittedCurrent);
    let winner_bytes = rig.fixture.root_get(&pointer_path).body;
    rig.store.reset();
    release.send(()).expect("release the parked CAS");
    let outcome = bounded_gate_wait(
        RECOVERY_GATE_WAIT_BOUND,
        "r2 stale publication completion",
        || format!("counts={:?}", rig.store.counts()),
        parked,
    )
    .await
    .expect("the stale request never confirms");
    assert_eq!(
        outcome,
        ReconcileOutcome::Conflict {
            winner: winner_intent.committed().unwrap()
        },
        "a different valid winner for the same generation is a definitive conflict"
    );
    assert_eq!(
        rig.fixture.root_get(&pointer_path).body,
        winner_bytes,
        "the stale exact-token request never overwrites the winner"
    );
    assert_eq!(rig.store.counts().1, 1);
    rig.coord = successor;

    // Closed gate: a modelled recovery barrier pointer and a non-initial gate
    // record both reject a publication before any CAS or metadata create.
    let mut rig = real_rig("g2-real-r2c").await;
    let shard = rig.shard();
    let pointer_path = rig.pointer_path();
    let prepared = rig.prepare(RemoteBaseGeneration::Empty, "a", 1).await;
    let attempt = rig.attempt(2, RemoteBaseGeneration::Empty, &prepared, 0xa1, 1);
    let operation = RecoveryOperationId::from_source(recovery(1)).unwrap();
    let recovering = changed(PublicationPointer::initial(shard).install_owner(
        revision(1),
        shard,
        recovery(1),
        rig.owner(1, 1, 1),
    ));
    let recovering =
        changed(recovering.begin_recovery(recovering.revision(), shard, recovery(1), operation));
    assert_eq!(recovering.state(), PointerState::Recovering);
    let recovering_bytes = recovering.encode().unwrap();
    assert_eq!(
        rig.fixture
            .root_put(&pointer_path, &recovering_bytes)
            .status,
        200
    );
    assert_eq!(rig.fixture.root_get(&pointer_path).body, recovering_bytes);
    rig.store.reset();
    let caller = rig.caller(1, 1);
    assert_not_admitted(
        rig.publish(&caller, attempt.clone()).await,
        AdmissionFailure::Gate,
    );
    assert_eq!(
        rig.store.counts(),
        (0, 0, 0),
        "no metadata create and no CAS"
    );
    assert_eq!(rig.fixture.root_get(&pointer_path).body, recovering_bytes);

    // Restore the normal pointer and close the durable gate record instead.
    let normal = changed(PublicationPointer::initial(shard).install_owner(
        revision(1),
        shard,
        recovery(1),
        rig.owner(1, 1, 1),
    ));
    assert_eq!(
        rig.fixture
            .root_put(&pointer_path, &normal.encode().unwrap())
            .status,
        200
    );
    rig.cluster
        .root()
        .try_put(
            &recovery_key(rig.index, 0),
            &closed_gate_record(rig.index, 0),
        )
        .await
        .expect("seed a non-initial gate record");
    rig.store.reset();
    match rig.publish(&caller, attempt).await {
        Err(PublishError::NotAdmitted(_)) => {}
        other => panic!("a closed gate record never admits a publication: {other:?}"),
    }
    assert_eq!(rig.store.counts(), (0, 0, 0));
    rig.finish().await;
}

// ---------------------------------------------------------------------------
// R3 — lost acknowledgments and read failures around real forwarded operations.
// ---------------------------------------------------------------------------

#[tokio::test]
#[ignore = "requires owned three-member etcd and pinned RustFS; run tests/distributed/run-publication.sh"]
async fn publication_g2_real_r03_lost_acknowledgments_reconcile_against_root_observations() {
    // Applied CAS with a lost acknowledgment is confirmed, never rejected.
    let mut rig = real_rig("g2-real-r3a").await;
    let prepared = rig.prepare(RemoteBaseGeneration::Empty, "a", 1).await;
    let attempt = rig.attempt(2, RemoteBaseGeneration::Empty, &prepared, 0xa1, 1);
    let first_intent = rig.intent(&attempt, 1, 1, 1);
    rig.store
        .uncertain_cas_applied
        .store(true, Ordering::SeqCst);
    let caller = rig.caller(1, 1);
    assert_eq!(
        rig.publish(&caller, attempt).await.unwrap(),
        ReconcileOutcome::CommittedCurrent
    );
    assert_eq!(rig.store.counts().1, 1, "exactly one CAS");
    assert_eq!(
        rig.fixture.root_get(&rig.intent_path(&first_intent)).status,
        200
    );
    assert_ne!(
        rig.fixture.root_get(&rig.pointer_path()).body,
        owner_qpub(rig.shard(), 2, 1, 1, 1)
    );

    // A submission that did not apply stays unknown; the revision is unchanged.
    let mut rig = real_rig("g2-real-r3b").await;
    let prepared = rig.prepare(RemoteBaseGeneration::Empty, "a", 1).await;
    let attempt = rig.attempt(2, RemoteBaseGeneration::Empty, &prepared, 0xa1, 1);
    let before = rig.fixture.root_get(&rig.pointer_path()).body;
    rig.store
        .uncertain_cas_not_applied
        .store(true, Ordering::SeqCst);
    let caller = rig.caller(1, 1);
    assert_eq!(
        rig.publish(&caller, attempt).await.unwrap(),
        ReconcileOutcome::OutcomeUnknown
    );
    assert_eq!(rig.store.counts().1, 1);
    assert_eq!(rig.fixture.root_get(&rig.pointer_path()).body, before);

    // An unreadable post-submission reconciliation is unknown, while root
    // independently observes the applied commit.
    let mut rig = real_rig("g2-real-r3c").await;
    let prepared = rig.prepare(RemoteBaseGeneration::Empty, "a", 1).await;
    let attempt = rig.attempt(2, RemoteBaseGeneration::Empty, &prepared, 0xa1, 1);
    let before = rig.fixture.root_get(&rig.pointer_path()).body;
    rig.store.fail_read_after_cas.store(true, Ordering::SeqCst);
    let caller = rig.caller(1, 1);
    let result = rig.publish(&caller, attempt).await;
    assert!(
        matches!(result, Err(PublishError::OutcomeUnknown)),
        "an unreadable confirmation is unknown, got {result:?}"
    );
    assert_ne!(rig.fixture.root_get(&rig.pointer_path()).body, before);

    // Historical success after a subsequent generation, observed with root
    // credentials, including unauthorized and inaccessible history.
    let mut rig = real_rig("g2-real-r3d").await;
    let first = rig.prepare(RemoteBaseGeneration::Empty, "a", 1).await;
    let first_attempt = rig.attempt(2, RemoteBaseGeneration::Empty, &first, 0xa1, 1);
    let first_intent = rig.intent(&first_attempt, 1, 1, 1);
    let caller = rig.caller(1, 1);
    assert_eq!(
        rig.publish(&caller, first_attempt).await.unwrap(),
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
        0xa2,
        1,
    );
    assert_eq!(
        rig.publish(&caller, second_attempt).await.unwrap(),
        ReconcileOutcome::CommittedCurrent
    );
    assert_eq!(
        rig.fixture.root_get(&rig.history_path(1)).status,
        200,
        "the predecessor history is root-observable"
    );

    // A caller outside the currently admitted node incarnation is denied by the
    // fresh pre-read admission: no scoped ObjectStore read, HEAD or mutation is
    // forwarded even when the otherwise valid generation-three attempt is
    // structurally admissible and the pointer/history are intact.
    let third = rig
        .prepare(
            RemoteBaseGeneration::Committed(second.candidate().clone()),
            "c",
            3,
        )
        .await;
    let pointer_before = rig.fixture.root_get(&rig.pointer_path()).body;
    let current = PublicationPointer::decode(&pointer_before, rig.shard())
        .expect("the real pointer decodes")
        .revision()
        .get();
    assert_eq!(current, 4, "two real publications advanced the pointer");
    let denied_attempt = rig.attempt(
        current,
        RemoteBaseGeneration::Committed(second.candidate().clone()),
        &third,
        0xa3,
        1,
    );
    let etag_before = rig
        .fixture
        .root_etag(&rig.pointer_path())
        .expect("pointer ETag");
    let etcd_before = rig.etcd_image().await;
    let foreign = rig.caller(2, 1);
    rig.store.reset();
    let result = rig.publish(&foreign, denied_attempt).await;
    assert!(
        matches!(
            result,
            Err(PublishError::NotAdmitted(AdmissionFailure::Incarnation))
        ),
        "a foreign node incarnation is denied before authority metadata, got {result:?}"
    );
    assert!(
        rig.store.get_keys().is_empty(),
        "a denied caller forwards no scoped GET"
    );
    assert_eq!(
        rig.store.versioned_reads(),
        0,
        "a denied caller reads no CURRENT or history"
    );
    assert_eq!(rig.store.heads(), 0, "a denied caller sends no HEAD");
    assert_eq!(rig.store.puts(), 0, "a denied caller puts nothing");
    assert_eq!(
        rig.store.counts(),
        (0, 0, 0),
        "a denied caller mutates nothing"
    );
    assert_eq!(
        rig.fixture.root_get(&rig.pointer_path()).body,
        pointer_before,
        "CURRENT is unchanged"
    );
    assert_eq!(
        rig.fixture.root_etag(&rig.pointer_path()).as_deref(),
        Some(etag_before.as_str()),
        "the pointer ETag is unchanged"
    );
    assert_eq!(rig.etcd_image().await, etcd_before, "denial writes no etcd");

    assert_eq!(
        rig.coord
            .reconcile_publication(&caller, &first_intent, rig.store.as_ref())
            .await
            .unwrap(),
        ReconcileOutcome::CommittedHistorical
    );
    assert!(
        matches!(
            rig.coord
                .reconcile_publication(&rig.caller(2, 1), &first_intent, rig.store.as_ref())
                .await,
            Err(PublishError::NotAuthorized(_))
        ),
        "a foreign node incarnation is never authorized"
    );
    assert_eq!(
        rig.coord
            .recover_publication(&first_intent, rig.store.as_ref())
            .await
            .unwrap(),
        ReconcileOutcome::CommittedHistorical
    );

    // After the real later generation, a same-node intent with a distinct
    // publication identity whose exact QINT is absent from root is unknown: no
    // winner, only the scoped exact QINT GET, no CURRENT/history read, no scoped
    // mutation and unchanged root-observed pointer/etcd state.
    let absent_attempt = rig.attempt(
        3,
        RemoteBaseGeneration::Committed(first.candidate().clone()),
        &second,
        0xcf,
        1,
    );
    let absent_intent = rig.intent(&absent_attempt, 1, 1, 1);
    let absent_path = rig.intent_path(&absent_intent);
    assert_eq!(
        rig.fixture.root_get(&absent_path).status,
        404,
        "root confirms the distinct publication intent is absent"
    );
    let absent_key = intent_key(
        rig.shard(),
        generation(absent_intent.generation()),
        absent_intent.publication_id(),
    )
    .unwrap();
    let pointer_before = rig.fixture.root_get(&rig.pointer_path()).body;
    let etag_before = rig
        .fixture
        .root_etag(&rig.pointer_path())
        .expect("pointer ETag");
    let etcd_before = rig.etcd_image().await;
    rig.store.reset();
    assert_eq!(
        rig.coord
            .reconcile_publication(&caller, &absent_intent, rig.store.as_ref())
            .await
            .unwrap(),
        ReconcileOutcome::OutcomeUnknown
    );
    assert_eq!(
        rig.store.get_keys(),
        vec![absent_key.as_str().to_owned()],
        "only the scoped exact QINT key is read"
    );
    assert_eq!(
        rig.store.versioned_reads(),
        0,
        "no CURRENT or history versioned read"
    );
    assert_eq!(rig.store.counts(), (0, 0, 0), "no scoped mutation");
    assert_eq!(
        rig.fixture.root_get(&rig.pointer_path()).body,
        pointer_before
    );
    assert_eq!(
        rig.fixture.root_etag(&rig.pointer_path()).as_deref(),
        Some(etag_before.as_str())
    );
    assert_eq!(rig.etcd_image().await, etcd_before, "no etcd write");

    // Root deletes the predecessor history: authorized reconciliation is a
    // typed error and a foreign node is still unauthorized.
    assert_eq!(rig.fixture.root_delete(&rig.history_path(1)).status, 204);
    let result = rig
        .coord
        .reconcile_publication(&caller, &first_intent, rig.store.as_ref())
        .await;
    assert!(
        matches!(
            result,
            Err(PublishError::Metadata(MetadataError::MissingMetadata))
        ),
        "inaccessible history is a typed error, got {result:?}"
    );
    assert!(matches!(
        rig.coord
            .recover_publication(&first_intent, rig.store.as_ref())
            .await,
        Err(PublishError::Metadata(_))
    ));
    assert!(matches!(
        rig.coord
            .reconcile_publication(&rig.caller(2, 1), &first_intent, rig.store.as_ref())
            .await,
        Err(PublishError::NotAuthorized(_))
    ));
    rig.finish().await;
}

// ---------------------------------------------------------------------------
// R4 — a corrupt or incomplete real candidate is rejected before any CAS.
// ---------------------------------------------------------------------------

#[tokio::test]
#[ignore = "requires owned three-member etcd and pinned RustFS; run tests/distributed/run-publication.sh"]
async fn publication_g2_real_r04_corrupt_candidate_is_rejected_before_any_cas() {
    let mut rig = real_rig("g2-real-r4").await;
    let pointer_path = rig.pointer_path();
    let prepared = rig.prepare(RemoteBaseGeneration::Empty, "a", 1).await;
    let attempt = rig.attempt(2, RemoteBaseGeneration::Empty, &prepared, 0xa1, 1);
    let intent = rig.intent(&attempt, 1, 1, 1);
    let pointer_before = rig.fixture.root_get(&pointer_path).body;
    let etag_before = rig.fixture.root_etag(&pointer_path).expect("pointer ETag");
    let etcd_before = rig.etcd_image().await;

    // Corrupt one real segment: its declared digest no longer matches.
    let manifest = rig.manifest_bytes(prepared.candidate());
    let decoded = Manifest::decode(&manifest, &SegmentLimits::default()).expect("manifest decodes");
    // A manifest reference is the logical data-prefix key; the physical bucket
    // path is the canonical shard root plus `data/`.
    let segment_path = rig
        .layout()
        .full(&format!("data/{}", decoded.segments[0].object_key));
    let segment_bytes = rig.fixture.root_get(&segment_path).body;
    let mut corrupt = segment_bytes.clone();
    let middle = corrupt.len() / 2;
    corrupt[middle] ^= 0xff;
    assert_eq!(rig.fixture.root_put(&segment_path, &corrupt).status, 200);

    rig.store.reset();
    let caller = rig.caller(1, 1);
    assert_candidate_rejected(rig.publish(&caller, attempt.clone()).await);
    assert_eq!(
        rig.store.counts(),
        (0, 0, 0),
        "no metadata create and no CAS"
    );
    assert_eq!(rig.fixture.root_get(&pointer_path).body, pointer_before);
    assert_eq!(
        rig.fixture.root_etag(&pointer_path).as_deref(),
        Some(etag_before.as_str())
    );
    assert_ne!(
        rig.fixture.root_get(&rig.intent_path(&intent)).status,
        200,
        "no intent record is created for a rejected candidate"
    );
    assert_eq!(rig.etcd_image().await, etcd_before, "no etcd write");

    // Missing segment dependency: still rejected before any CAS.
    assert_eq!(rig.fixture.root_delete(&segment_path).status, 204);
    assert_candidate_rejected(rig.publish(&caller, attempt).await);
    assert_eq!(rig.store.counts(), (0, 0, 0));
    assert_eq!(rig.fixture.root_get(&pointer_path).body, pointer_before);
    rig.finish().await;
}

// ---------------------------------------------------------------------------
// R5 — real recovery-generation barrier, allocation reset and new generation.
// ---------------------------------------------------------------------------

fn changed_etcd_keys(
    before: &BTreeMap<Vec<u8>, RawRecord>,
    after: &BTreeMap<Vec<u8>, RawRecord>,
) -> Vec<Vec<u8>> {
    let mut keys = Vec::new();
    for key in before.keys().chain(after.keys()) {
        if before.get(key) != after.get(key) && !keys.contains(key) {
            keys.push(key.clone());
        }
    }
    keys
}

#[tokio::test]
#[ignore = "requires owned three-member etcd and pinned RustFS; run tests/distributed/run-publication.sh"]
async fn publication_g2_real_r05_recovery_generation_barrier_preserves_and_advances() {
    let mut rig = real_rig("g2-real-r5").await;
    let shard = rig.shard();
    let pointer_path = rig.pointer_path();

    // A real generation-one candidate is committed before the barrier.
    let first = rig.prepare(RemoteBaseGeneration::Empty, "a", 1).await;
    let first_attempt = rig.attempt(2, RemoteBaseGeneration::Empty, &first, 0xa1, 1);
    let caller = rig.caller(1, 1);
    assert_eq!(
        rig.publish(&caller, first_attempt).await.unwrap(),
        ReconcileOutcome::CommittedCurrent
    );
    let committed = rig.pointer().committed().expect("committed generation");
    let pointer_before = rig.fixture.root_get(&pointer_path).body;
    let etag_before = rig.fixture.root_etag(&pointer_path).expect("pointer ETag");
    let etcd_before = rig.etcd_image().await;

    // The first Begin CAS applies but its acknowledgment is lost.
    rig.store
        .uncertain_cas_applied
        .store(true, Ordering::SeqCst);
    let first_operation = RecoveryOperationId::from_source(recovery(1)).unwrap();
    assert_eq!(
        rig.recover(first_operation).await.unwrap(),
        crate::control::RecoveryOutcome::Reopened
    );

    // Only the gate and the existing allocation record changed in etcd.
    let etcd_after = rig.etcd_image().await;
    let changed = changed_etcd_keys(&etcd_before, &etcd_after);
    for key in &changed {
        assert!(
            *key == recovery_key(rig.index, 0) || *key == grant_key(rig.index, 0),
            "recovery must not mutate an unrelated etcd key: {}",
            String::from_utf8_lossy(key)
        );
    }
    assert!(changed.contains(&recovery_key(rig.index, 0)));
    assert!(changed.contains(&grant_key(rig.index, 0)));

    let pointer = rig.pointer();
    assert_eq!(pointer.recovery_generation(), recovery(2));
    assert_eq!(pointer.state(), PointerState::Normal);
    assert_eq!(pointer.recovery_operation(), Some(first_operation));
    assert_eq!(pointer.owner(), None);
    assert_eq!(pointer.committed(), Some(committed));
    let pointer_after = rig.fixture.root_get(&pointer_path).body;
    assert_ne!(pointer_after, pointer_before);
    assert_ne!(
        rig.fixture.root_etag(&pointer_path).as_deref(),
        Some(etag_before.as_str())
    );
    let gate = rig.gate().await;
    assert_eq!(gate.phase, crate::catalog::codec::PHASE_NORMAL);
    assert_eq!(gate.effective_generation, 2);
    assert_eq!(gate.operation(), Some(*first_operation.as_bytes()));
    let allocation = rig.allocation().await;
    assert_eq!(allocation.recovery_generation, 2);
    assert!(allocation.is_empty());

    // A new-generation grant starts at epoch one, installs and publishes the
    // exact successor of the preserved committed descriptor.
    let fresh = rig
        .coord
        .allocate_writer_grant(shard, rig.store.as_ref())
        .await
        .expect("new-generation grant");
    assert_eq!(fresh.recovery_generation(), recovery(2));
    assert_eq!(fresh.epoch().get(), 1);
    let owner = InstalledOwner::new(
        NodeId::new(1).unwrap(),
        Incarnation::new(1).unwrap(),
        epoch(1),
        fresh.grant_id(),
        recovery(2),
    )
    .unwrap();
    assert_eq!(
        rig.coord
            .install_owner(shard, fresh.grant_id(), rig.store.as_ref())
            .await
            .expect("new-generation installation")
            .owner(),
        owner
    );
    let old_grant = GrantId::from_parts(recovery(1), epoch(1));
    assert_eq!(
        rig.coord
            .install_owner(shard, old_grant, rig.store.as_ref())
            .await
            .unwrap_err(),
        ControlError::StaleAssignment
    );
    let second = rig
        .prepare(
            RemoteBaseGeneration::Committed(first.candidate().clone()),
            "b",
            2,
        )
        .await;
    let second_pointer = rig.pointer();
    let second_attempt = PublishAttempt::new(
        shard,
        recovery(2),
        fresh.grant_id(),
        revision(second_pointer.revision().get()),
        RemoteBaseGeneration::Committed(first.candidate().clone()),
        second.candidate().clone(),
        publication(0xb1),
    )
    .unwrap();
    assert_eq!(
        rig.publish(&caller, second_attempt).await.unwrap(),
        ReconcileOutcome::CommittedCurrent
    );
    assert_eq!(rig.pointer().recovery_generation(), recovery(2));
    let committed_second = rig.pointer().committed().expect("second commit");
    assert_eq!(committed_second.generation().get(), 2);

    // A successor leader resumes the same closed operation after a Begin
    // acknowledgment is lost without application.
    let second_operation = RecoveryOperationId::from_source(recovery(2)).unwrap();
    rig.store
        .uncertain_cas_not_applied
        .store(true, Ordering::SeqCst);
    assert_eq!(
        rig.recover(second_operation).await.unwrap_err(),
        ControlError::AmbiguousWrite
    );
    let closed_gate = rig.gate().await;
    assert_eq!(closed_gate.phase, crate::catalog::codec::PHASE_FENCING);
    assert_eq!(closed_gate.effective_generation, 2);
    assert_eq!(closed_gate.operation(), Some(*second_operation.as_bytes()));
    let closed_pointer = rig.pointer();
    assert_eq!(closed_pointer.recovery_generation(), recovery(2));
    assert_eq!(closed_pointer.state(), PointerState::Normal);
    assert_eq!(closed_pointer.committed(), Some(committed_second));
    assert_eq!(rig.allocation().await.recovery_generation, 2);

    rig.coord = rig.acquire(3).await;
    assert_eq!(
        rig.coord
            .allocate_writer_grant(shard, rig.store.as_ref())
            .await
            .unwrap_err(),
        ControlError::InvalidAuthority,
        "the closed gate rejects a successor's ordinary grant"
    );

    // CR-2: the authorized successor must deny an earlier valid recovery
    // operation through the production durable FENCING gate comparison, not
    // through the pure pointer operation guard, and must leave every
    // authoritative record untouched. Snapshot after the legitimate election so
    // the only permitted difference is none at all.
    let denied_pointer = rig.fixture.root_get(&pointer_path).body;
    let denied_etag = rig.fixture.root_etag(&pointer_path).expect("pointer ETag");
    let denied_etcd = rig.etcd_image().await;
    let denied_gate = denied_etcd
        .get(&recovery_key(rig.index, 0))
        .expect("durable recovery gate")
        .clone();
    let denied_allocation = denied_etcd
        .get(&grant_key(rig.index, 0))
        .expect("durable allocation")
        .clone();
    rig.store.reset();
    assert_eq!(
        rig.recover(first_operation).await.unwrap_err(),
        ControlError::OperationConflict,
        "the durable FENCING gate rejects a different authorized operation"
    );
    assert_eq!(
        rig.store.counts(),
        (0, 0, 0),
        "the denied recovery operation submits no provider create, CAS or delete"
    );
    assert_eq!(
        rig.store.puts(),
        0,
        "the denied recovery operation writes no provider object"
    );
    let after_denial = rig.etcd_image().await;
    let changed = changed_etcd_keys(&denied_etcd, &after_denial);
    assert!(
        changed.is_empty(),
        "the denied recovery operation writes no etcd record: {:?}",
        changed
            .iter()
            .map(|key| String::from_utf8_lossy(key).into_owned())
            .collect::<Vec<_>>()
    );
    assert_eq!(
        after_denial.get(&recovery_key(rig.index, 0)),
        Some(&denied_gate),
        "the denied recovery operation keeps the exact gate bytes and MVCC version"
    );
    assert_eq!(
        after_denial.get(&grant_key(rig.index, 0)),
        Some(&denied_allocation),
        "the denied recovery operation keeps the exact allocation bytes and MVCC version"
    );
    assert_eq!(
        rig.fixture.root_get(&pointer_path).body,
        denied_pointer,
        "the denied recovery operation keeps the root QPUB bytes"
    );
    assert_eq!(
        rig.fixture.root_etag(&pointer_path).as_deref(),
        Some(denied_etag.as_str()),
        "the denied recovery operation keeps the root QPUB ETag"
    );
    // The typed denial must leave the successor able to resume the operation
    // its durable gate actually names.
    assert_eq!(
        rig.recover(second_operation).await.unwrap(),
        crate::control::RecoveryOutcome::Reopened
    );
    let final_pointer = rig.pointer();
    assert_eq!(final_pointer.recovery_generation(), recovery(3));
    assert_eq!(final_pointer.recovery_operation(), Some(second_operation));
    assert_eq!(final_pointer.state(), PointerState::Normal);
    assert_eq!(final_pointer.owner(), None);
    assert_eq!(final_pointer.committed(), Some(committed_second));
    let final_gate = rig.gate().await;
    assert_eq!(final_gate.phase, crate::catalog::codec::PHASE_NORMAL);
    assert_eq!(final_gate.effective_generation, 3);
    let final_allocation = rig.allocation().await;
    assert_eq!(final_allocation.recovery_generation, 3);
    assert!(final_allocation.is_empty());
    rig.finish().await;
}

// ---------------------------------------------------------------------------
// R6 — a real publication CAS serializes before the recovery Begin CAS.
// ---------------------------------------------------------------------------

#[tokio::test]
#[ignore = "requires owned three-member etcd and pinned RustFS; run tests/distributed/run-publication.sh"]
async fn publication_g2_real_r06_publication_before_begin_preserves_the_winner() {
    let mut rig = real_rig("g2-real-r6").await;
    let shard = rig.shard();
    let operation = RecoveryOperationId::from_source(recovery(1)).unwrap();
    let prepared = rig.prepare(RemoteBaseGeneration::Empty, "r6", 1).await;
    let attempt = rig.attempt(2, RemoteBaseGeneration::Empty, &prepared, 0xa1, 1);
    let caller = rig.caller(1, 1);
    let verifier = rig.verifier.clone();

    // Park the admitted publication immediately before its provider CAS.
    let (publication_arrived, publication_release) = rig.store.arm_pre_cas();
    let mut publication =
        Box::pin(
            rig.coord
                .publish_generation(&caller, attempt, &verifier, Arc::clone(&rig.store)),
        );
    {
        let arrival_stage = "publication pre-CAS arrival";
        let arrival = bounded_gate_wait(
            RECOVERY_GATE_WAIT_BOUND,
            arrival_stage,
            || format!("counts={:?}", rig.store.counts()),
            async {
                tokio::select! {
                    result = &mut publication => Err(format!(
                        "publication completed before its CAS: {result:?}"
                    )),
                    arrived = publication_arrived => arrived
                        .map_err(|_| "publication pre-CAS arrival sender lost".to_owned()),
                }
            },
        )
        .await;
        if let Err(message) = arrival {
            panic!(
                "{message}: stage={arrival_stage} counts={:?}",
                rig.store.counts()
            );
        }
    }

    // An elected successor closes admission and parks at the Begin CAS.
    let mut successor = acquire(&mut rig.cluster, 2).await;
    let (begin_arrived, begin_release) = rig.store.arm_pre_cas();
    let authorization = RealRig::authority();
    let mut recovery_run = Box::pin(successor.recover_generation(
        &authorization,
        shard,
        operation,
        &verifier,
        Arc::clone(&rig.store),
    ));
    {
        let arrival_stage = "recovery Begin pre-CAS arrival";
        let arrival = bounded_gate_wait(
            RECOVERY_GATE_WAIT_BOUND,
            arrival_stage,
            || format!("counts={:?}", rig.store.counts()),
            async {
                tokio::select! {
                    result = &mut recovery_run => Err(format!(
                        "recovery completed before Begin: {result:?}"
                    )),
                    arrived = begin_arrived => arrived
                        .map_err(|_| "Begin pre-CAS arrival sender lost".to_owned()),
                }
            },
        )
        .await;
        if let Err(message) = arrival {
            panic!(
                "{message}: stage={arrival_stage} counts={:?}",
                rig.store.counts()
            );
        }
    }
    let closed = rig
        .cluster
        .root()
        .snapshot(b"/quervant/v1/")
        .await
        .records
        .get(&recovery_key(rig.index, 0))
        .map(|record| crate::catalog::codec::RecoveryControl::decode(&record.value).unwrap())
        .expect("durable FENCING gate");
    assert_eq!(closed.phase, crate::catalog::codec::PHASE_FENCING);

    // The already-admitted publication applies before the stale Begin CAS.
    publication_release
        .send(())
        .expect("release publication CAS");
    let publication_outcome = bounded_gate_wait(
        RECOVERY_GATE_WAIT_BOUND,
        "r6 publication completion after release",
        || format!("counts={:?}", rig.store.counts()),
        publication,
    )
    .await
    .expect("publication outcome");
    assert_eq!(publication_outcome, ReconcileOutcome::CommittedCurrent);
    begin_release.send(()).expect("release Begin CAS");
    let recovery_outcome = bounded_gate_wait(
        RECOVERY_GATE_WAIT_BOUND,
        "r6 Begin recovery completion after release",
        || format!("counts={:?}", rig.store.counts()),
        recovery_run,
    )
    .await;
    assert_eq!(recovery_outcome.unwrap_err(), ControlError::Conflict);
    let winner = rig
        .pointer()
        .committed()
        .expect("winning committed descriptor");

    // A fresh invocation installs the barrier over the winning descriptor and
    // preserves it through reconciliation.
    rig.coord = successor;
    assert_eq!(
        rig.recover(operation).await.unwrap(),
        crate::control::RecoveryOutcome::Reopened
    );
    assert_eq!(rig.pointer().committed(), Some(winner));
    assert_eq!(rig.pointer().recovery_generation(), recovery(2));
    assert_eq!(rig.pointer().recovery_operation(), Some(operation));
    assert_eq!(rig.pointer().owner(), None);
    rig.finish().await;
}

// ---------------------------------------------------------------------------
// R7 — post-barrier dependency/metadata faults block reset and resume.
// ---------------------------------------------------------------------------

#[tokio::test]
#[ignore = "requires owned three-member etcd and pinned RustFS; run tests/distributed/run-publication.sh"]
async fn publication_g2_real_r07_post_barrier_faults_never_reset_and_resume() {
    #[derive(Clone, Copy, Debug)]
    enum Fault {
        MissingManifest,
        CorruptQint,
        MissingQhis,
    }
    let mut rig = real_rig("g2-real-r7").await;
    let shard = rig.shard();
    let first = rig.prepare(RemoteBaseGeneration::Empty, "a", 1).await;
    let first_attempt = rig.attempt(2, RemoteBaseGeneration::Empty, &first, 0xa1, 1);
    let caller = rig.caller(1, 1);
    assert_eq!(
        rig.publish(&caller, first_attempt).await.unwrap(),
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
        0xa2,
        1,
    );
    assert_eq!(
        rig.publish(&caller, second_attempt).await.unwrap(),
        ReconcileOutcome::CommittedCurrent
    );
    let committed = rig.pointer().committed().expect("committed generation");
    assert_eq!(committed.generation().get(), 2);

    for (index, fault) in [
        Fault::MissingManifest,
        Fault::CorruptQint,
        Fault::MissingQhis,
    ]
    .into_iter()
    .enumerate()
    {
        let operation = RecoveryOperationId::from_source(recovery(1 + index as u64)).unwrap();
        let source_allocation = rig.allocation().await;
        let (path, key, corrupt, expected) = match fault {
            Fault::MissingManifest => {
                let key =
                    manifest_key(shard, committed.generation(), committed.manifest()).unwrap();
                (
                    rig.layout().full(&rig.relative(&key)),
                    key,
                    false,
                    ControlError::InvalidAuthority,
                )
            }
            Fault::CorruptQint => {
                let key =
                    intent_key(shard, committed.generation(), committed.publication_id()).unwrap();
                (
                    rig.layout().full(&rig.relative(&key)),
                    key,
                    true,
                    ControlError::InvalidAuthority,
                )
            }
            Fault::MissingQhis => {
                let key = history_key(shard, generation(1)).unwrap();
                (
                    rig.layout().full(&rig.relative(&key)),
                    key,
                    false,
                    ControlError::MissingAuthority,
                )
            }
        };
        let original = rig.fixture.root_get(&path).body;

        // Phase one: apply exactly one Begin barrier against intact dependencies
        // and lose only its immediate confirmation. This proves the barrier is
        // durable before any dependency fault is injected.
        rig.store.reset();
        rig.store.fail_read_after_cas.store(true, Ordering::SeqCst);
        assert_eq!(
            rig.recover(operation).await.unwrap_err(),
            ControlError::AmbiguousWrite,
            "{fault:?} first applies Begin and then loses its confirmation"
        );
        assert_eq!(
            rig.store.counts().1,
            1,
            "{fault:?} forwards exactly one Begin CAS"
        );
        let pointer_path = rig.pointer_path();
        let raw_pointer = rig.fixture.root_get(&pointer_path);
        let recovering = PublicationPointer::decode(&raw_pointer.body, shard)
            .expect("canonical RECOVERING pointer");
        assert_eq!(recovering.state(), PointerState::Recovering);
        assert_eq!(recovering.recovery_generation(), recovery(2 + index as u64));
        assert_eq!(recovering.recovery_operation(), Some(operation));
        assert_eq!(recovering.owner(), None);
        assert_eq!(recovering.committed(), Some(committed));
        let recovering_etag = raw_pointer.etag().expect("RECOVERING pointer root ETag");
        let recovering_bytes = raw_pointer.body;
        let closed = rig.gate().await;
        assert_eq!(closed.phase, crate::catalog::codec::PHASE_FENCING);
        assert_eq!(closed.operation(), Some(*operation.as_bytes()));
        assert_eq!(rig.allocation().await, source_allocation);

        // A successor observes the closed gate; the raw etcd image is the
        // baseline for proving the fault path writes nothing.
        rig.coord = rig.acquire(2 + index as u64).await;
        let baseline = rig.etcd_image().await;
        rig.store.reset();
        if corrupt {
            assert_eq!(
                rig.fixture.root_put(&path, b"corrupted-metadata").status,
                200
            );
        } else {
            assert_eq!(rig.fixture.root_delete(&path).status, 204);
        }
        assert_eq!(
            rig.recover(operation).await.unwrap_err(),
            expected,
            "{fault:?} must fail at the post-barrier dependency read"
        );
        assert!(
            rig.store.get_keys().iter().any(|read| read == key.as_str()),
            "{fault:?} must read the exact targeted dependency {}",
            key.as_str()
        );
        assert_eq!(
            rig.etcd_image().await,
            baseline,
            "{fault:?} must not write the durable gate or allocation"
        );
        assert_eq!(
            rig.store.counts().1,
            0,
            "{fault:?} submits no Reconcile, Finishing or Reopen provider CAS"
        );
        assert_eq!(rig.store.puts(), 0, "{fault:?} writes no provider object");
        let observed = rig.fixture.root_get(&pointer_path);
        assert_eq!(
            observed.body, recovering_bytes,
            "{fault:?} leaves the RECOVERING pointer byte-identical"
        );
        assert_eq!(
            observed.etag(),
            Some(recovering_etag.clone()),
            "{fault:?} leaves the RECOVERING pointer ETag unchanged"
        );
        let closed = rig.gate().await;
        assert_eq!(closed.phase, crate::catalog::codec::PHASE_FENCING);
        assert_eq!(rig.allocation().await, source_allocation);

        assert_eq!(rig.fixture.root_put(&path, &original).status, 200);
        rig.coord = rig.acquire(3 + index as u64).await;
        assert_eq!(
            rig.recover(operation).await.unwrap(),
            crate::control::RecoveryOutcome::Reopened,
            "{fault:?} resumes after restoration"
        );
        assert_eq!(rig.pointer().committed(), Some(committed));
        assert_eq!(
            rig.pointer().recovery_generation(),
            recovery(2 + index as u64)
        );
        assert!(rig.allocation().await.is_empty());
    }
    rig.finish().await;
}

// ---------------------------------------------------------------------------
// R8 — every closed phase refuses ordinary grant/install/publish and resumes.
// ---------------------------------------------------------------------------

/// A test-only connector that can pause, withhold or alter the acknowledgment
/// of exactly one `RecoveryKind::Reconcile` transaction while forwarding every
/// other read, lease and transaction to the real etcd backend.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ReconcileFault {
    None,
    BeforeSubmit,
    AckAfterApply,
    PauseBeforeSubmit,
    PauseAfterApply,
}

struct FaultPause {
    arrived: tokio::sync::oneshot::Sender<()>,
    release: tokio::sync::oneshot::Receiver<()>,
    expiry: Duration,
    expiry_trigger: Option<tokio::sync::oneshot::Receiver<()>>,
}

struct RecoveryGateControl {
    arrived: tokio::sync::oneshot::Receiver<()>,
    release: tokio::sync::oneshot::Sender<()>,
    expiry_trigger: Option<tokio::sync::oneshot::Sender<()>>,
}

async fn await_recovery_gate(
    arrived: tokio::sync::oneshot::Sender<()>,
    release: tokio::sync::oneshot::Receiver<()>,
    expiry: Duration,
) -> Result<(), quervant_distributed::catalog::kv::KvFailure> {
    crate::host::test_support::await_stage_release(arrived, release, expiry)
        .await
        .map_err(|_| quervant_distributed::catalog::kv::KvFailure::Unavailable)
}

const RECOVERY_GATE_WAIT_BOUND: Duration = Duration::from_secs(15);

async fn try_bounded_gate_wait<F: std::future::Future>(
    limit: Duration,
    stage: &str,
    diagnostic: impl FnOnce() -> String,
    future: F,
) -> Result<F::Output, String> {
    let mut deadline = crate::local::test_wait::Deadline::new(limit);
    let future = future;
    tokio::pin!(future);
    tokio::select! {
        output = &mut future => Ok(output),
        () = deadline.expired() => Err(format!(
            "gate wait timed out after {limit:?}: stage={stage} last_state={}",
            diagnostic()
        )),
    }
}

async fn bounded_gate_wait<F: std::future::Future>(
    limit: Duration,
    stage: &str,
    diagnostic: impl FnOnce() -> String,
    future: F,
) -> F::Output {
    try_bounded_gate_wait(limit, stage, diagnostic, future)
        .await
        .unwrap_or_else(|error| panic!("{error}"))
}

async fn abort_and_reap_gate_task<T: Send + 'static>(
    handle: &mut tokio::task::JoinHandle<T>,
    stage: &str,
    diagnostic: impl FnOnce() -> String,
) {
    handle.abort();
    let mut deadline = crate::local::test_wait::Deadline::new(RECOVERY_GATE_WAIT_BOUND);
    tokio::select! {
        outcome = &mut *handle => match outcome {
            Err(error) if error.is_cancelled() => {}
            Err(error) => panic!(
                "{stage}: checked abort join failed: {error:?} ({})",
                diagnostic()
            ),
            Ok(_) => panic!(
                "{stage}: expected an aborted gate task but it completed ({})",
                diagnostic()
            ),
        },
        () = deadline.expired() => panic!(
            "{stage}: aborted gate task did not terminate within {RECOVERY_GATE_WAIT_BOUND:?} ({})",
            diagnostic()
        ),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RecoveryWrapperResult {
    OkCommitted,
    OkConflict,
    ErrUnavailable,
}

#[derive(Clone, Debug, Default)]
struct ReconcileObservation {
    reconcile_requests: u64,
    inner_reconcile_submissions: u64,
    inner_reconcile_applied: u64,
    forwarded_kinds: Vec<crate::control::backend::RecoveryKind>,
    applied_kinds: Vec<crate::control::backend::RecoveryKind>,
    gate_result: Option<Result<(), crate::host::test_support::StageGateError>>,
    wrapper_result: Option<RecoveryWrapperResult>,
}

#[derive(Clone)]
struct ReconcileFaultConnector {
    inner: Arc<crate::control::etcd::EtcdFactory>,
    fault: Arc<Mutex<ReconcileFault>>,
    pause: Arc<Mutex<Option<FaultPause>>>,
    observation: Arc<Mutex<ReconcileObservation>>,
}

impl ReconcileFaultConnector {
    fn new(endpoints: crate::control::ControlEndpoints) -> Self {
        Self {
            inner: Arc::new(crate::control::etcd::EtcdFactory::new(endpoints)),
            fault: Arc::new(Mutex::new(ReconcileFault::None)),
            pause: Arc::new(Mutex::new(None)),
            observation: Arc::new(Mutex::new(ReconcileObservation::default())),
        }
    }

    fn set_fault(&self, fault: ReconcileFault) {
        *self.fault.lock().unwrap() = fault;
    }

    fn arm_pause(
        &self,
    ) -> (
        tokio::sync::oneshot::Receiver<()>,
        tokio::sync::oneshot::Sender<()>,
    ) {
        let control = self.arm_gate_control(Duration::from_secs(60), false);
        (control.arrived, control.release)
    }

    fn arm_gate_control(&self, expiry: Duration, with_expiry_trigger: bool) -> RecoveryGateControl {
        let (arrived, arrived_rx) = tokio::sync::oneshot::channel();
        let (release_tx, release_rx) = tokio::sync::oneshot::channel();
        let (expiry_trigger, expiry_trigger_tx) = if with_expiry_trigger {
            let (trigger_tx, trigger_rx) = tokio::sync::oneshot::channel();
            (Some(trigger_rx), Some(trigger_tx))
        } else {
            (None, None)
        };
        let mut slot = self.pause.lock().unwrap();
        assert!(slot.is_none(), "only one recovery pause may be armed");
        *slot = Some(FaultPause {
            arrived,
            release: release_rx,
            expiry,
            expiry_trigger,
        });
        RecoveryGateControl {
            arrived: arrived_rx,
            release: release_tx,
            expiry_trigger: expiry_trigger_tx,
        }
    }

    fn reconciles(&self) -> u64 {
        self.observation.lock().unwrap().reconcile_requests
    }

    fn observation(&self) -> ReconcileObservation {
        self.observation.lock().unwrap().clone()
    }
}

struct ReconcileFaultBackend {
    inner: crate::control::etcd::EtcdControlBackend,
    fault: Arc<Mutex<ReconcileFault>>,
    pause: Arc<Mutex<Option<FaultPause>>>,
    observation: Arc<Mutex<ReconcileObservation>>,
}

async fn forward_recovery_txn(
    inner: &mut crate::control::etcd::EtcdControlBackend,
    spec: crate::control::backend::RecoveryTxn,
    observation: &Arc<Mutex<ReconcileObservation>>,
) -> Result<quervant_distributed::catalog::kv::TxnReply, quervant_distributed::catalog::kv::KvFailure>
{
    use crate::control::backend::{ControlBackend as _, RecoveryKind};
    let kind = spec.kind;
    {
        let mut observed = observation.lock().unwrap();
        observed.forwarded_kinds.push(kind);
        if kind == RecoveryKind::Reconcile {
            observed.inner_reconcile_submissions =
                observed.inner_reconcile_submissions.saturating_add(1);
        }
    }
    let result = inner.recovery_txn(spec).await;
    if let Ok(reply) = &result
        && reply.succeeded
    {
        let mut observed = observation.lock().unwrap();
        observed.applied_kinds.push(kind);
        if kind == RecoveryKind::Reconcile {
            observed.inner_reconcile_applied = observed.inner_reconcile_applied.saturating_add(1);
        }
    }
    result
}

impl quervant_distributed::catalog::kv::Kv for ReconcileFaultBackend {
    fn range<'a>(
        &'a mut self,
        spec: quervant_distributed::catalog::kv::RangeSpec,
    ) -> std::pin::Pin<
        Box<
            dyn std::future::Future<
                    Output = Result<
                        quervant_distributed::catalog::kv::RangeReply,
                        quervant_distributed::catalog::kv::KvFailure,
                    >,
                > + Send
                + 'a,
        >,
    > {
        self.inner.range(spec)
    }

    fn txn<'a>(
        &'a mut self,
        spec: quervant_distributed::catalog::kv::TxnSpec,
    ) -> std::pin::Pin<
        Box<
            dyn std::future::Future<
                    Output = Result<
                        quervant_distributed::catalog::kv::TxnReply,
                        quervant_distributed::catalog::kv::KvFailure,
                    >,
                > + Send
                + 'a,
        >,
    > {
        self.inner.txn(spec)
    }
}

impl crate::control::backend::ControlBackend for ReconcileFaultBackend {
    fn control_txn<'a>(
        &'a mut self,
        spec: crate::control::backend::ControlTxn,
    ) -> std::pin::Pin<
        Box<
            dyn std::future::Future<
                    Output = Result<
                        quervant_distributed::catalog::kv::TxnReply,
                        quervant_distributed::catalog::kv::KvFailure,
                    >,
                > + Send
                + 'a,
        >,
    > {
        self.inner.control_txn(spec)
    }

    fn desired_txn<'a>(
        &'a mut self,
        spec: crate::control::backend::DesiredTxn,
    ) -> std::pin::Pin<
        Box<
            dyn std::future::Future<
                    Output = Result<
                        quervant_distributed::catalog::kv::TxnReply,
                        quervant_distributed::catalog::kv::KvFailure,
                    >,
                > + Send
                + 'a,
        >,
    > {
        self.inner.desired_txn(spec)
    }

    fn activation_txn<'a>(
        &'a mut self,
        spec: crate::control::backend::ActivationTxn,
    ) -> std::pin::Pin<
        Box<
            dyn std::future::Future<
                    Output = Result<
                        quervant_distributed::catalog::kv::TxnReply,
                        quervant_distributed::catalog::kv::KvFailure,
                    >,
                > + Send
                + 'a,
        >,
    > {
        self.inner.activation_txn(spec)
    }

    fn provisioning_txn<'a>(
        &'a mut self,
        spec: crate::control::backend::ProvisioningTxn,
    ) -> std::pin::Pin<
        Box<
            dyn std::future::Future<
                    Output = Result<
                        quervant_distributed::catalog::kv::TxnReply,
                        quervant_distributed::catalog::kv::KvFailure,
                    >,
                > + Send
                + 'a,
        >,
    > {
        self.inner.provisioning_txn(spec)
    }

    fn grant_txn<'a>(
        &'a mut self,
        spec: crate::control::backend::GrantTxn,
    ) -> std::pin::Pin<
        Box<
            dyn std::future::Future<
                    Output = Result<
                        quervant_distributed::catalog::kv::TxnReply,
                        quervant_distributed::catalog::kv::KvFailure,
                    >,
                > + Send
                + 'a,
        >,
    > {
        self.inner.grant_txn(spec)
    }

    fn recovery_txn<'a>(
        &'a mut self,
        spec: crate::control::backend::RecoveryTxn,
    ) -> std::pin::Pin<
        Box<
            dyn std::future::Future<
                    Output = Result<
                        quervant_distributed::catalog::kv::TxnReply,
                        quervant_distributed::catalog::kv::KvFailure,
                    >,
                > + Send
                + 'a,
        >,
    > {
        let fault = *self.fault.lock().unwrap();
        let is_reconcile = spec.kind == crate::control::backend::RecoveryKind::Reconcile;
        let observation = Arc::clone(&self.observation);
        if is_reconcile {
            let mut observed = observation.lock().unwrap();
            observed.reconcile_requests = observed.reconcile_requests.saturating_add(1);
        }
        Box::pin(async move {
            if !is_reconcile {
                return forward_recovery_txn(&mut self.inner, spec, &observation).await;
            }
            let record_wrapper = |result: &Result<
                quervant_distributed::catalog::kv::TxnReply,
                quervant_distributed::catalog::kv::KvFailure,
            >| {
                let wrapper = match result {
                    Ok(reply) if reply.succeeded => RecoveryWrapperResult::OkCommitted,
                    Ok(_) => RecoveryWrapperResult::OkConflict,
                    Err(_) => RecoveryWrapperResult::ErrUnavailable,
                };
                observation.lock().unwrap().wrapper_result = Some(wrapper);
            };
            match fault {
                ReconcileFault::None => {
                    let result = forward_recovery_txn(&mut self.inner, spec, &observation).await;
                    record_wrapper(&result);
                    result
                }
                ReconcileFault::BeforeSubmit => {
                    observation.lock().unwrap().wrapper_result =
                        Some(RecoveryWrapperResult::ErrUnavailable);
                    Err(quervant_distributed::catalog::kv::KvFailure::Unavailable)
                }
                ReconcileFault::AckAfterApply => {
                    let _reply = forward_recovery_txn(&mut self.inner, spec, &observation).await?;
                    observation.lock().unwrap().wrapper_result =
                        Some(RecoveryWrapperResult::ErrUnavailable);
                    Err(quervant_distributed::catalog::kv::KvFailure::Unavailable)
                }
                ReconcileFault::PauseBeforeSubmit => {
                    let pause = self.pause.lock().unwrap().take();
                    if let Some(pause) = pause {
                        let gate =
                            crate::host::test_support::await_stage_release_with_expiry_trigger(
                                pause.arrived,
                                pause.release,
                                pause.expiry,
                                pause.expiry_trigger,
                            )
                            .await;
                        let mut observed = observation.lock().unwrap();
                        observed.gate_result = Some(gate);
                        if gate.is_err() {
                            observed.wrapper_result = Some(RecoveryWrapperResult::ErrUnavailable);
                            return Err(quervant_distributed::catalog::kv::KvFailure::Unavailable);
                        }
                    }
                    let result = forward_recovery_txn(&mut self.inner, spec, &observation).await;
                    record_wrapper(&result);
                    result
                }
                ReconcileFault::PauseAfterApply => {
                    let result = match forward_recovery_txn(&mut self.inner, spec, &observation)
                        .await
                    {
                        Ok(reply) => {
                            let pause = self.pause.lock().unwrap().take();
                            if let Some(pause) = pause {
                                let gate = crate::host::test_support::await_stage_release_with_expiry_trigger(
                                    pause.arrived,
                                    pause.release,
                                    pause.expiry,
                                    pause.expiry_trigger,
                                )
                                .await;
                                let mut observed = observation.lock().unwrap();
                                observed.gate_result = Some(gate);
                                if gate.is_err() {
                                    observed.wrapper_result =
                                        Some(RecoveryWrapperResult::ErrUnavailable);
                                    return Err(
                                        quervant_distributed::catalog::kv::KvFailure::Unavailable,
                                    );
                                }
                            }
                            Ok(reply)
                        }
                        Err(error) => Err(error),
                    };
                    record_wrapper(&result);
                    result
                }
            }
        })
    }

    fn enrollment_txn<'a>(
        &'a mut self,
        spec: crate::control::backend::EnrollmentTxn,
    ) -> std::pin::Pin<
        Box<
            dyn std::future::Future<
                    Output = Result<
                        quervant_distributed::catalog::kv::TxnReply,
                        quervant_distributed::catalog::kv::KvFailure,
                    >,
                > + Send
                + 'a,
        >,
    > {
        self.inner.enrollment_txn(spec)
    }

    fn grant_lease<'a>(
        &'a mut self,
        ttl: i64,
    ) -> std::pin::Pin<
        Box<
            dyn std::future::Future<
                    Output = crate::control::ControlResult<crate::control::backend::LeaseReply>,
                > + Send
                + 'a,
        >,
    > {
        self.inner.grant_lease(ttl)
    }

    fn renew_lease<'a>(
        &'a mut self,
        id: i64,
    ) -> std::pin::Pin<
        Box<
            dyn std::future::Future<
                    Output = crate::control::ControlResult<crate::control::backend::LeaseReply>,
                > + Send
                + 'a,
        >,
    > {
        self.inner.renew_lease(id)
    }
}

impl crate::control::backend::Connector for ReconcileFaultConnector {
    type Backend = ReconcileFaultBackend;

    fn endpoint_count(&self) -> usize {
        crate::control::backend::Connector::endpoint_count(&*self.inner)
    }

    fn cluster_id(&self) -> quervant_distributed::catalog::ClusterId {
        crate::control::backend::Connector::cluster_id(&*self.inner)
    }

    fn native(&self) -> u64 {
        crate::control::backend::Connector::native(&*self.inner)
    }

    fn connect<'a>(
        &'a self,
        index: usize,
        deadline: tokio::time::Instant,
    ) -> std::pin::Pin<
        Box<
            dyn std::future::Future<Output = crate::control::ControlResult<Self::Backend>>
                + Send
                + 'a,
        >,
    > {
        let inner = crate::control::backend::Connector::connect(&*self.inner, index, deadline);
        let fault = self.fault.clone();
        let pause = self.pause.clone();
        let observation = self.observation.clone();
        Box::pin(async move {
            Ok(ReconcileFaultBackend {
                inner: inner.await?,
                fault,
                pause,
                observation,
            })
        })
    }
}

async fn acquire_fault_driver(
    rig: &mut RealRig,
    connector: ReconcileFaultConnector,
    id: u64,
) -> crate::control::driver::CoordinatorDriver<ReconcileFaultConnector> {
    revoke_leader(&mut rig.cluster).await;
    let mut driver = crate::control::driver::CoordinatorDriver::new(
        connector,
        crate::control::CoordinatorId::new(id).unwrap(),
    );
    let deadline = tokio::time::Instant::now() + Duration::from_secs(60);
    loop {
        assert!(
            tokio::time::Instant::now() < deadline,
            "fault driver election"
        );
        match driver.tick().await {
            Ok(CoordinatorTick::Acquired { .. }) => return driver,
            Ok(
                CoordinatorTick::Standby
                | CoordinatorTick::Stable { .. }
                | CoordinatorTick::Changed { .. },
            )
            | Err(ControlError::Conflict | ControlError::Unavailable | ControlError::Deadline) => {}
            Err(error) => panic!("unexpected fault-driver election failure: {error:?}"),
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

/// Assert every ordinary admission refuses while the durable gate is closed.
async fn assert_closed_gate_refusals(rig: &mut RealRig, successor: &mut Coordinator, tag: &str) {
    let shard = rig.shard();
    let pointer = rig.pointer();
    let etcd_before = rig.etcd_image().await;
    let pointer_bytes = rig.fixture.root_get(&rig.pointer_path()).body;
    let prepared = rig.prepare(RemoteBaseGeneration::Empty, tag, 1).await;
    let attempt = PublishAttempt::new(
        shard,
        pointer.recovery_generation(),
        GrantId::from_parts(pointer.recovery_generation(), epoch(1)),
        revision(pointer.revision().get()),
        RemoteBaseGeneration::Empty,
        prepared.candidate().clone(),
        publication(0xe1),
    )
    .unwrap();
    rig.store.reset();
    assert_eq!(
        successor
            .allocate_writer_grant(shard, rig.store.as_ref())
            .await
            .unwrap_err(),
        ControlError::InvalidAuthority
    );
    assert_eq!(
        successor
            .install_owner(
                shard,
                GrantId::from_parts(pointer.recovery_generation(), epoch(1)),
                rig.store.as_ref(),
            )
            .await
            .unwrap_err(),
        ControlError::InvalidAuthority
    );
    let caller = rig.caller(1, 1);
    let result = successor
        .publish_generation(
            &caller,
            attempt,
            &rig.verifier.clone(),
            Arc::clone(&rig.store),
        )
        .await;
    assert!(
        matches!(
            result,
            Err(PublishError::NotAdmitted(
                AdmissionFailure::Gate
                    | AdmissionFailure::Grant
                    | AdmissionFailure::Assignment
                    | AdmissionFailure::Incarnation
            ))
        ),
        "{tag}: closed gate never admits publication, got {result:?}"
    );
    assert_eq!(rig.store.counts(), (0, 0, 0), "{tag}: no provider mutation");
    assert_eq!(
        rig.fixture.root_get(&rig.pointer_path()).body,
        pointer_bytes,
        "{tag}: pointer is unchanged"
    );
    assert_eq!(rig.etcd_image().await, etcd_before, "{tag}: no etcd write");
}

#[tokio::test]
#[ignore = "requires owned three-member etcd and pinned RustFS; run tests/distributed/run-publication.sh"]
async fn publication_g2_real_r08_closed_phases_refuse_and_resume() {
    let mut rig = real_rig("g2-real-r8").await;
    let shard = rig.shard();
    let first = RecoveryOperationId::from_source(recovery(1)).unwrap();

    // FENCING: withhold the Begin CAS so the durable gate stays closed.
    rig.store
        .uncertain_cas_not_applied
        .store(true, Ordering::SeqCst);
    assert_eq!(
        rig.recover(first).await.unwrap_err(),
        ControlError::AmbiguousWrite
    );
    rig.store
        .uncertain_cas_not_applied
        .store(false, Ordering::SeqCst);
    assert_eq!(rig.gate().await.phase, crate::catalog::codec::PHASE_FENCING);
    assert_eq!(rig.pointer().state(), PointerState::Normal);
    let mut successor = rig.acquire(2).await;
    assert_closed_gate_refusals(&mut rig, &mut successor, "fencing").await;
    // A different bound operation is a definitive conflict.
    let other = RecoveryOperationId::from_source(recovery(2)).unwrap();
    let etcd_before = rig.etcd_image().await;
    assert_eq!(
        successor
            .recover_generation(
                &RealRig::authority(),
                shard,
                other,
                &rig.verifier.clone(),
                Arc::clone(&rig.store),
            )
            .await
            .unwrap_err(),
        ControlError::OperationConflict
    );
    assert_eq!(rig.etcd_image().await, etcd_before);
    // A stale controller never writes.
    let stale = rig
        .coord
        .recover_generation(
            &RealRig::authority(),
            shard,
            first,
            &rig.verifier.clone(),
            Arc::clone(&rig.store),
        )
        .await;
    assert!(matches!(
        stale,
        Err(ControlError::NotLeader | ControlError::LeaseLost)
    ));
    assert_eq!(rig.etcd_image().await, etcd_before);
    rig.coord = successor;
    assert_eq!(
        rig.recover(first).await.unwrap(),
        crate::control::RecoveryOutcome::Reopened
    );

    // FINISHING: stop the first invocation after its real Begin barrier, then
    // pause the successor at the Finish CAS.
    let second = RecoveryOperationId::from_source(recovery(2)).unwrap();
    let authorization = RealRig::authority();
    let verifier = rig.verifier.clone();
    let mut begin_coord = rig.acquire(3).await;
    rig.store.fail_read_after_cas.store(true, Ordering::SeqCst);
    assert_eq!(
        begin_coord
            .recover_generation(
                &authorization,
                shard,
                second,
                &verifier,
                Arc::clone(&rig.store),
            )
            .await
            .unwrap_err(),
        ControlError::AmbiguousWrite
    );
    let records = rig.cluster.root().snapshot(b"/quervant/v1/").await.records;
    let fencing = records
        .get(&recovery_key(rig.index, 0))
        .map(|record| crate::catalog::codec::RecoveryControl::decode(&record.value).unwrap())
        .expect("FENCING gate");
    assert_eq!(fencing.phase, crate::catalog::codec::PHASE_FENCING);
    let mut recovery_coord = rig.acquire(4).await;
    let (arrived, release) = rig.store.arm_pre_cas();
    let mut parked = Box::pin(recovery_coord.recover_generation(
        &authorization,
        shard,
        second,
        &verifier,
        Arc::clone(&rig.store),
    ));
    {
        let arrival_stage = "recovery Finish pre-CAS arrival";
        let arrival = bounded_gate_wait(
            RECOVERY_GATE_WAIT_BOUND,
            arrival_stage,
            || format!("counts={:?}", rig.store.counts()),
            async {
                tokio::select! {
                    result = &mut parked => Err(format!(
                        "recovery completed before the Finish CAS: {result:?}"
                    )),
                    arrived = arrived => arrived
                        .map_err(|_| "Finish pre-CAS arrival sender lost".to_owned()),
                }
            },
        )
        .await;
        if let Err(message) = arrival {
            panic!(
                "{message}: stage={arrival_stage} counts={:?}",
                rig.store.counts()
            );
        }
    }
    let records = rig.cluster.root().snapshot(b"/quervant/v1/").await.records;
    let finishing = records
        .get(&recovery_key(rig.index, 0))
        .map(|record| crate::catalog::codec::RecoveryControl::decode(&record.value).unwrap())
        .expect("FINISHING gate");
    assert_eq!(finishing.phase, crate::catalog::codec::PHASE_FINISHING);
    let mut successor = acquire(&mut rig.cluster, 5).await;
    assert_closed_gate_refusals(&mut rig, &mut successor, "finishing").await;
    drop(parked);
    drop(release);
    rig.coord = successor;
    assert_eq!(
        rig.recover(second).await.unwrap(),
        crate::control::RecoveryOutcome::Reopened
    );

    // RECONCILING: pause immediately after the real Reconcile transaction.
    let third = RecoveryOperationId::from_source(recovery(3)).unwrap();
    let connector = ReconcileFaultConnector::new(rig.cluster.endpoints(&rig.cluster.pki.coord_a));
    connector.set_fault(ReconcileFault::PauseAfterApply);
    let (arrived, release) = connector.arm_pause();
    let mut wrapped = acquire_fault_driver(&mut rig, connector.clone(), 6).await;
    let mut parked = Box::pin(wrapped.recover_generation(
        &authorization,
        shard,
        third,
        &verifier,
        Arc::clone(&rig.store),
    ));
    {
        let arrival_stage = "r8 fault=PauseAfterApply gate=after-apply Reconcile pause arrival";
        let arrival = bounded_gate_wait(
            RECOVERY_GATE_WAIT_BOUND,
            arrival_stage,
            || {
                format!(
                    "fault=PauseAfterApply gate=after-apply observation={:?}",
                    connector.observation()
                )
            },
            async {
                tokio::select! {
                    result = &mut parked => Err(format!(
                        "recovery completed before reconciliation pause: {result:?}"
                    )),
                    arrived = arrived => arrived
                        .map_err(|_| "Reconcile pause arrival sender lost".to_owned()),
                }
            },
        )
        .await;
        if let Err(message) = arrival {
            panic!(
                "{message}: stage={arrival_stage} observation={:?}",
                connector.observation()
            );
        }
    }
    assert_eq!(connector.reconciles(), 1);
    let records = rig.cluster.root().snapshot(b"/quervant/v1/").await.records;
    let gate_record = records
        .get(&recovery_key(rig.index, 0))
        .expect("RECONCILING gate");
    let gate = crate::catalog::codec::RecoveryControl::decode(&gate_record.value).unwrap();
    assert_eq!(gate.phase, crate::catalog::codec::PHASE_RECONCILING);
    let allocation_record = records
        .get(&grant_key(rig.index, 0))
        .expect("reset allocation");
    let allocation =
        crate::catalog::codec::GrantAllocation::decode(&allocation_record.value).unwrap();
    assert_eq!(allocation.recovery_generation, 4);
    assert!(allocation.is_empty());
    assert_eq!(
        gate_record.mod_revision, allocation_record.mod_revision,
        "the gate and allocation reset commit in one etcd revision"
    );
    let mut successor = acquire(&mut rig.cluster, 7).await;
    assert_closed_gate_refusals(&mut rig, &mut successor, "reconciling").await;
    drop(parked);
    drop(release);
    connector.set_fault(ReconcileFault::None);
    rig.coord = successor;
    assert_eq!(
        rig.recover(third).await.unwrap(),
        crate::control::RecoveryOutcome::Reopened
    );
    rig.finish().await;
}

// ---------------------------------------------------------------------------
// R9 — Begin and Finish CAS acknowledgments lost before/after apply.
// ---------------------------------------------------------------------------

#[tokio::test]
#[ignore = "requires owned three-member etcd and pinned RustFS; run tests/distributed/run-publication.sh"]
async fn publication_g2_real_r09_begin_and_finish_acknowledgment_loss() {
    // Begin applied, acknowledgment lost, same invocation reconciles.
    let mut rig = real_rig("g2-real-r9a").await;
    let shard = rig.shard();
    let operation = RecoveryOperationId::from_source(recovery(1)).unwrap();
    rig.store
        .uncertain_cas_applied
        .store(true, Ordering::SeqCst);
    assert_eq!(
        rig.recover(operation).await.unwrap(),
        crate::control::RecoveryOutcome::Reopened
    );
    assert_eq!(rig.pointer().recovery_generation(), recovery(2));
    assert_eq!(
        rig.pointer().state(),
        quervant_distributed::publication::PointerState::Normal
    );
    rig.finish().await;

    // Begin withheld, successor resumes the closed gate.
    let mut rig = real_rig("g2-real-r9b").await;
    let _ = shard;
    let operation = RecoveryOperationId::from_source(recovery(1)).unwrap();
    rig.store
        .uncertain_cas_not_applied
        .store(true, Ordering::SeqCst);
    assert_eq!(
        rig.recover(operation).await.unwrap_err(),
        ControlError::AmbiguousWrite
    );
    rig.store
        .uncertain_cas_not_applied
        .store(false, Ordering::SeqCst);
    assert_eq!(rig.pointer().state(), PointerState::Normal);
    rig.coord = rig.acquire(2).await;
    assert_eq!(
        rig.recover(operation).await.unwrap(),
        crate::control::RecoveryOutcome::Reopened
    );
    rig.finish().await;

    // Finish applied, acknowledgment lost: pause at Finish, then report unknown.
    let mut rig = real_rig("g2-real-r9c").await;
    let shard = rig.shard();
    let operation = RecoveryOperationId::from_source(recovery(1)).unwrap();
    rig.store.fail_read_after_cas.store(true, Ordering::SeqCst);
    assert_eq!(
        rig.recover(operation).await.unwrap_err(),
        ControlError::AmbiguousWrite
    );
    assert_eq!(rig.pointer().state(), PointerState::Recovering);
    rig.coord = rig.acquire(2).await;
    let (arrived, release) = rig.store.arm_pre_cas();
    let authorization = RealRig::authority();
    let verifier = rig.verifier.clone();
    let mut parked = Box::pin(rig.coord.recover_generation(
        &authorization,
        shard,
        operation,
        &verifier,
        Arc::clone(&rig.store),
    ));
    {
        let arrival_stage = "recovery Finish pre-CAS arrival";
        let arrival = bounded_gate_wait(
            RECOVERY_GATE_WAIT_BOUND,
            arrival_stage,
            || format!("counts={:?}", rig.store.counts()),
            async {
                tokio::select! {
                    result = &mut parked => Err(format!(
                        "recovery completed before the Finish CAS: {result:?}"
                    )),
                    arrived = arrived => arrived
                        .map_err(|_| "Finish pre-CAS arrival sender lost".to_owned()),
                }
            },
        )
        .await;
        if let Err(message) = arrival {
            panic!(
                "{message}: stage={arrival_stage} counts={:?}",
                rig.store.counts()
            );
        }
    }
    rig.store
        .uncertain_cas_applied
        .store(true, Ordering::SeqCst);
    release.send(()).expect("release Finish CAS");
    let result = bounded_gate_wait(
        RECOVERY_GATE_WAIT_BOUND,
        "r9c Finish post-CAS recovery completion",
        || format!("counts={:?}", rig.store.counts()),
        parked,
    )
    .await;
    assert_eq!(result.unwrap(), crate::control::RecoveryOutcome::Reopened);
    assert_eq!(
        rig.pointer().state(),
        quervant_distributed::publication::PointerState::Normal
    );
    assert_eq!(rig.pointer().recovery_generation(), recovery(2));
    let _ = shard;
    rig.finish().await;

    // Finish withheld: ambiguous, the gate stays FINISHING, successor resumes.
    let mut rig = real_rig("g2-real-r9d").await;
    let shard = rig.shard();
    let operation = RecoveryOperationId::from_source(recovery(1)).unwrap();
    rig.store.fail_read_after_cas.store(true, Ordering::SeqCst);
    assert_eq!(
        rig.recover(operation).await.unwrap_err(),
        ControlError::AmbiguousWrite
    );
    rig.coord = rig.acquire(2).await;
    let (arrived, release) = rig.store.arm_pre_cas();
    let authorization = RealRig::authority();
    let verifier = rig.verifier.clone();
    let mut parked = Box::pin(rig.coord.recover_generation(
        &authorization,
        shard,
        operation,
        &verifier,
        Arc::clone(&rig.store),
    ));
    {
        let arrival_stage = "recovery Finish pre-CAS arrival";
        let arrival = bounded_gate_wait(
            RECOVERY_GATE_WAIT_BOUND,
            arrival_stage,
            || format!("counts={:?}", rig.store.counts()),
            async {
                tokio::select! {
                    result = &mut parked => Err(format!(
                        "recovery completed before the Finish CAS: {result:?}"
                    )),
                    arrived = arrived => arrived
                        .map_err(|_| "Finish pre-CAS arrival sender lost".to_owned()),
                }
            },
        )
        .await;
        if let Err(message) = arrival {
            panic!(
                "{message}: stage={arrival_stage} counts={:?}",
                rig.store.counts()
            );
        }
    }
    rig.store
        .uncertain_cas_not_applied
        .store(true, Ordering::SeqCst);
    release.send(()).expect("release Finish CAS");
    let result = bounded_gate_wait(
        RECOVERY_GATE_WAIT_BOUND,
        "r9d Finish post-CAS recovery completion",
        || format!("counts={:?}", rig.store.counts()),
        parked,
    )
    .await;
    assert_eq!(result.unwrap_err(), ControlError::AmbiguousWrite);
    assert_eq!(
        rig.gate().await.phase,
        crate::catalog::codec::PHASE_FINISHING
    );
    assert_eq!(rig.pointer().state(), PointerState::Recovering);
    rig.store
        .uncertain_cas_not_applied
        .store(false, Ordering::SeqCst);
    rig.coord = rig.acquire(3).await;
    assert_eq!(
        rig.recover(operation).await.unwrap(),
        crate::control::RecoveryOutcome::Reopened
    );
    rig.finish().await;
}

// ---------------------------------------------------------------------------
// R11 — recovery revision exhaustion submits no forbidden pointer CAS.
// ---------------------------------------------------------------------------

fn assert_changed_etcd_keys(
    before: &BTreeMap<Vec<u8>, RawRecord>,
    after: &BTreeMap<Vec<u8>, RawRecord>,
    expected: &[Vec<u8>],
) {
    let mut expected = expected.to_vec();
    expected.sort();
    assert_eq!(
        changed_etcd_keys(before, after),
        expected,
        "the recovery transition changed an unexpected durable key"
    );
}

fn assert_record_continuity(label: &str, before: &RawRecord, after: &RawRecord, versions: i64) {
    assert_eq!(
        after.create_revision, before.create_revision,
        "{label} keeps its create_revision"
    );
    assert_eq!(after.lease, before.lease, "{label} keeps its lease");
    assert_eq!(
        after.version,
        before.version + versions,
        "{label} records the exact number of phase writes"
    );
    assert!(
        after.mod_revision > before.mod_revision,
        "{label} advanced its modification revision"
    );
    assert!(
        after.mod_revision >= before.mod_revision + versions,
        "{label} contains at least one cluster revision per write"
    );
}

#[tokio::test]
#[ignore = "requires owned three-member etcd and pinned RustFS; run tests/distributed/run-publication.sh"]
async fn publication_g2_real_r11_revision_exhaustion_never_submits_pointer_cas() {
    let shard = logical_shard(index_id(), 0);
    let operation = RecoveryOperationId::from_source(recovery(1)).unwrap();
    let gate_key = recovery_key(index_id(), 0);
    let allocation_key = grant_key(index_id(), 0);

    // Begin exhaustion: Close commits, then the checked pointer successor fails
    // before any provider CAS. The source domain and pointer stay untouched.
    let mut rig = real_rig("g2-real-r11a").await;
    let pointer_path = rig.pointer_path();
    let exhausted = owner_qpub(shard, u64::MAX, 1, 1, 1);
    let exhausted_pointer = PublicationPointer::decode(&exhausted, shard)
        .expect("generation-one owner QPUB at revision MAX decodes");
    assert_eq!(exhausted_pointer.revision().get(), u64::MAX);
    assert_eq!(rig.fixture.root_put(&pointer_path, &exhausted).status, 200);
    let exhausted_etag = rig
        .fixture
        .root_etag(&pointer_path)
        .expect("exhausted pointer ETag");
    let before = rig.etcd_image().await;
    assert_eq!(rig.gate().await.phase, crate::catalog::codec::PHASE_NORMAL);
    rig.store.reset();
    assert_eq!(
        rig.recover(operation).await.unwrap_err(),
        ControlError::LimitExceeded,
        "Close commits but Begin refuses an overflowing revision"
    );
    assert_eq!(rig.store.counts().1, 0, "Begin submits no provider CAS");
    assert_eq!(rig.store.puts(), 0, "Begin writes no provider object");
    let observed = rig.fixture.root_get(&pointer_path);
    assert_eq!(observed.body, exhausted, "the source QPUB is unchanged");
    assert_eq!(
        observed.etag(),
        Some(exhausted_etag),
        "the source QPUB ETag is unchanged"
    );
    let after = rig.etcd_image().await;
    assert_changed_etcd_keys(&before, &after, std::slice::from_ref(&gate_key));
    assert_record_continuity(
        "begin-exhausted gate",
        before.get(&gate_key).expect("source gate"),
        after.get(&gate_key).expect("FENCING gate"),
        1,
    );
    assert_eq!(
        after.get(&allocation_key),
        before.get(&allocation_key),
        "the source allocation is unchanged"
    );
    let gate = rig.gate().await;
    assert_eq!(gate.phase, crate::catalog::codec::PHASE_FENCING);
    assert_eq!(gate.effective_generation, 1);
    assert_eq!(gate.operation(), Some(*operation.as_bytes()));
    let allocation = rig.allocation().await;
    assert_eq!(allocation.recovery_generation, 1);
    assert!(!allocation.is_empty(), "no reset occurred");
    rig.finish().await;

    // Finish exhaustion: Begin, Reconcile and Finishing commit, then Finish
    // refuses before its CAS and admission never reopens.
    let mut rig = real_rig("g2-real-r11b").await;
    let pointer_path = rig.pointer_path();
    let seeded = owner_qpub(shard, u64::MAX - 1, 1, 1, 1);
    let seeded_pointer = PublicationPointer::decode(&seeded, shard)
        .expect("generation-one owner QPUB at revision MAX-1 decodes");
    assert_eq!(seeded_pointer.revision().get(), u64::MAX - 1);
    let expected_recovering = changed(seeded_pointer.begin_recovery(
        seeded_pointer.revision(),
        shard,
        recovery(1),
        operation,
    ));
    let expected_bytes = expected_recovering.encode().expect("canonical bytes");
    assert_eq!(rig.fixture.root_put(&pointer_path, &seeded).status, 200);
    let before = rig.etcd_image().await;
    rig.store.reset();
    assert_eq!(
        rig.recover(operation).await.unwrap_err(),
        ControlError::LimitExceeded,
        "Finishing commits but Finish refuses an overflowing revision"
    );
    assert_eq!(
        rig.store.counts().1,
        1,
        "exactly one Begin CAS is submitted and no Finish CAS follows"
    );
    assert_eq!(rig.store.puts(), 0, "no provider object is written");
    let observed = rig.fixture.root_get(&pointer_path);
    assert_eq!(
        observed.body, expected_bytes,
        "the pointer remains the exact RECOVERING successor"
    );
    let recovering =
        PublicationPointer::decode(&observed.body, shard).expect("canonical RECOVERING pointer");
    assert_eq!(recovering.state(), PointerState::Recovering);
    assert_eq!(recovering.revision().get(), u64::MAX);
    assert_eq!(recovering.recovery_generation(), recovery(2));
    assert_eq!(recovering.recovery_operation(), Some(operation));
    assert_eq!(recovering.owner(), None);
    assert_eq!(recovering.committed(), None);
    let after = rig.etcd_image().await;
    assert_changed_etcd_keys(&before, &after, &[gate_key.clone(), allocation_key.clone()]);
    assert_record_continuity(
        "finish-exhausted gate",
        before.get(&gate_key).expect("source gate"),
        after.get(&gate_key).expect("FINISHING gate"),
        3,
    );
    assert_record_continuity(
        "finish-exhausted allocation",
        before.get(&allocation_key).expect("source allocation"),
        after.get(&allocation_key).expect("reset allocation"),
        1,
    );
    let gate = rig.gate().await;
    assert_eq!(gate.phase, crate::catalog::codec::PHASE_FINISHING);
    assert_eq!(gate.effective_generation, 2);
    assert_eq!(gate.operation(), Some(*operation.as_bytes()));
    let allocation = rig.allocation().await;
    assert_eq!(allocation.recovery_generation, 2);
    assert!(allocation.is_empty(), "the target domain is reset");
    rig.finish().await;
}

// ---------------------------------------------------------------------------
// R12 — RECONCILING needs the exact authoritative RECOVERING QPUB.
// ---------------------------------------------------------------------------

#[tokio::test]
#[ignore = "requires owned three-member etcd and pinned RustFS; run tests/distributed/run-publication.sh"]
async fn publication_g2_real_r12_reconciling_requires_exact_recovering_authority() {
    let mut rig = real_rig("g2-real-r12").await;
    let shard = rig.shard();
    let operation = RecoveryOperationId::from_source(recovery(1)).unwrap();
    let pointer_path = rig.pointer_path();
    let gate_key = recovery_key(rig.index, 0);
    let allocation_key = grant_key(rig.index, 0);

    // Establish and observe a real RECONCILING gate.
    let connector = ReconcileFaultConnector::new(rig.cluster.endpoints(&rig.cluster.pki.coord_a));
    connector.set_fault(ReconcileFault::PauseAfterApply);
    let (arrived, release) = connector.arm_pause();
    let mut parked_driver = acquire_fault_driver(&mut rig, connector.clone(), 2).await;
    let authorization = RealRig::authority();
    let verifier = rig.verifier.clone();
    let mut parked = Box::pin(parked_driver.recover_generation(
        &authorization,
        shard,
        operation,
        &verifier,
        Arc::clone(&rig.store),
    ));
    {
        let arrival_stage = "r12 fault=PauseAfterApply gate=after-apply Reconcile pause arrival";
        let arrival = bounded_gate_wait(
            RECOVERY_GATE_WAIT_BOUND,
            arrival_stage,
            || {
                format!(
                    "fault=PauseAfterApply gate=after-apply observation={:?}",
                    connector.observation()
                )
            },
            async {
                tokio::select! {
                    result = &mut parked => Err(format!(
                        "recovery completed before the Reconcile pause: {result:?}"
                    )),
                    arrived = arrived => arrived
                        .map_err(|_| "Reconcile pause arrival sender lost".to_owned()),
                }
            },
        )
        .await;
        if let Err(message) = arrival {
            panic!(
                "{message}: stage={arrival_stage} observation={:?}",
                connector.observation()
            );
        }
    }
    assert_eq!(connector.reconciles(), 1);
    let records = rig.cluster.root().snapshot(b"/quervant/v1/").await.records;
    let gate_record = records.get(&gate_key).expect("RECONCILING gate");
    let gate = crate::catalog::codec::RecoveryControl::decode(&gate_record.value).unwrap();
    assert_eq!(gate.phase, crate::catalog::codec::PHASE_RECONCILING);
    assert_eq!(gate.operation(), Some(*operation.as_bytes()));
    let allocation_record = records.get(&allocation_key).expect("reset allocation");
    let allocation =
        crate::catalog::codec::GrantAllocation::decode(&allocation_record.value).unwrap();
    assert_eq!(allocation.recovery_generation, 2);
    assert!(allocation.is_empty());
    let raw_pointer = rig.fixture.root_get(&pointer_path);
    let recovering =
        PublicationPointer::decode(&raw_pointer.body, shard).expect("canonical RECOVERING pointer");
    assert_eq!(recovering.state(), PointerState::Recovering);
    assert_eq!(recovering.recovery_generation(), recovery(2));
    assert_eq!(recovering.recovery_operation(), Some(operation));
    assert_eq!(recovering.owner(), None);
    let recovering_etag = raw_pointer.etag().expect("RECOVERING pointer ETag");
    let recovering_bytes = raw_pointer.body;

    // Drop the parked invocation and corrupt only the authoritative QPUB.
    drop(parked);
    drop(release);
    connector.set_fault(ReconcileFault::None);
    let corrupt = b"corrupted-authority".to_vec();
    assert_eq!(rig.fixture.root_put(&pointer_path, &corrupt).status, 200);
    let corrupt_etag = rig
        .fixture
        .root_etag(&pointer_path)
        .expect("corrupt pointer ETag");
    let mut successor = acquire_fault_driver(&mut rig, connector.clone(), 3).await;
    let baseline = rig.etcd_image().await;
    rig.store.reset();
    assert_eq!(
        successor
            .recover_generation(
                &authorization,
                shard,
                operation,
                &verifier,
                Arc::clone(&rig.store),
            )
            .await
            .unwrap_err(),
        ControlError::InvalidAuthority,
        "a corrupt RECOVERING QPUB refuses before Finishing"
    );
    assert_eq!(
        rig.store.counts().1,
        0,
        "no Reconcile, Finishing or Reopen provider CAS is submitted"
    );
    assert_eq!(rig.store.puts(), 0, "no provider object is written");
    assert_eq!(
        rig.etcd_image().await,
        baseline,
        "no durable RECONCILING record or target allocation is written"
    );
    let observed = rig.fixture.root_get(&pointer_path);
    assert_eq!(observed.body, corrupt, "the corrupt QPUB is not rewritten");
    assert_eq!(
        observed.etag(),
        Some(corrupt_etag.clone()),
        "the corrupt QPUB ETag is unchanged"
    );
    assert_ne!(
        corrupt_etag, recovering_etag,
        "the corruption changed the pointer ETag"
    );
    let records = rig.cluster.root().snapshot(b"/quervant/v1/").await.records;
    let gate = crate::catalog::codec::RecoveryControl::decode(
        &records.get(&gate_key).expect("RECONCILING gate").value,
    )
    .unwrap();
    assert_eq!(gate.phase, crate::catalog::codec::PHASE_RECONCILING);
    let allocation = crate::catalog::codec::GrantAllocation::decode(
        &records
            .get(&allocation_key)
            .expect("target allocation")
            .value,
    )
    .unwrap();
    assert_eq!(allocation.recovery_generation, 2);
    assert!(allocation.is_empty());

    // Restoring the exact authoritative QPUB resumes and completes the barrier.
    assert_eq!(
        rig.fixture
            .root_put(&pointer_path, &recovering_bytes)
            .status,
        200
    );
    assert_eq!(
        successor
            .recover_generation(
                &authorization,
                shard,
                operation,
                &verifier,
                Arc::clone(&rig.store),
            )
            .await
            .unwrap(),
        crate::control::RecoveryOutcome::Reopened,
        "the restored exact pointer resumes the same operation"
    );
    let pointer = rig.pointer();
    assert_eq!(pointer.state(), PointerState::Normal);
    assert_eq!(pointer.recovery_generation(), recovery(2));
    assert_eq!(pointer.recovery_operation(), Some(operation));
    assert_eq!(rig.gate().await.phase, crate::catalog::codec::PHASE_NORMAL);
    assert!(rig.allocation().await.is_empty());
    rig.finish().await;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RecoveryLiveGateCase {
    Released,
    SenderLost,
    Expired,
}

async fn run_r10_live_reconcile_gate_case(
    label: &str,
    fault: ReconcileFault,
    case: RecoveryLiveGateCase,
) {
    use crate::control::backend::RecoveryKind;
    use crate::host::test_support::StageGateError;

    assert!(
        matches!(
            fault,
            ReconcileFault::PauseBeforeSubmit | ReconcileFault::PauseAfterApply
        ),
        "live recovery gate case requires a Reconcile pause"
    );
    let mut rig = real_rig(label).await;
    let shard = rig.shard();
    let prepared = rig
        .prepare(RemoteBaseGeneration::Empty, "r10-live-doc", 1)
        .await;
    let attempt = rig.attempt(2, RemoteBaseGeneration::Empty, &prepared, 0xa1, 1);
    let caller = rig.caller(1, 1);
    assert_eq!(
        rig.publish(&caller, attempt).await.unwrap(),
        ReconcileOutcome::CommittedCurrent
    );
    let committed = rig.pointer().committed().expect("committed generation");
    let manifest_before = rig.manifest_bytes(prepared.candidate());
    let operation = RecoveryOperationId::from_source(recovery(1)).unwrap();
    let gate_key = recovery_key(rig.index, 0);
    let allocation_key = grant_key(rig.index, 0);
    let source_allocation = rig.allocation().await;
    let pointer_path = rig.pointer_path();
    let connector = ReconcileFaultConnector::new(rig.cluster.endpoints(&rig.cluster.pki.coord_a));
    connector.set_fault(fault);
    let RecoveryGateControl {
        arrived,
        release,
        expiry_trigger,
    } = connector.arm_gate_control(
        Duration::from_secs(5),
        case == RecoveryLiveGateCase::Expired,
    );
    let mut coord = acquire_fault_driver(&mut rig, connector.clone(), 2).await;
    let authorization = RealRig::authority();
    let verifier = rig.verifier.clone();
    let mut parked = Box::pin(coord.recover_generation(
        &authorization,
        shard,
        operation,
        &verifier,
        Arc::clone(&rig.store),
    ));
    let gate_stage_label = match fault {
        ReconcileFault::PauseBeforeSubmit => "before-submit",
        ReconcileFault::PauseAfterApply => "after-apply",
        _ => unreachable!(),
    };
    let arrival_stage =
        format!("r10 {label} fault={fault:?} case={case:?} gate={gate_stage_label} arrival");
    let arrival = bounded_gate_wait(
        RECOVERY_GATE_WAIT_BOUND,
        &arrival_stage,
        || {
            format!(
                "fault={fault:?} case={case:?} gate={gate_stage_label} observation={:?}",
                connector.observation()
            )
        },
        async {
            tokio::select! {
                biased;
                arrived = arrived => arrived
                    .map_err(|_| "Reconcile gate arrival sender lost".to_owned()),
                result = &mut parked => Err(format!(
                    "recovery completed before Reconcile gate: {result:?}"
                )),
            }
        },
    )
    .await;
    if let Err(message) = arrival {
        panic!(
            "{message}: stage={arrival_stage} fault={fault:?} case={case:?} gate={gate_stage_label} observation={:?}",
            connector.observation()
        );
    }
    let parked_observation = connector.observation();
    assert_eq!(
        parked_observation.reconcile_requests, 1,
        "{parked_observation:?}"
    );
    assert_eq!(
        parked_observation.gate_result, None,
        "{parked_observation:?}"
    );
    assert_eq!(
        parked_observation.wrapper_result, None,
        "{parked_observation:?}"
    );
    let records = rig.cluster.root().snapshot(b"/quervant/v1/").await.records;
    let parked_gate_record = records.get(&gate_key).expect("parked gate").clone();
    let parked_allocation_record = records
        .get(&allocation_key)
        .expect("parked allocation")
        .clone();
    let parked_gate =
        crate::catalog::codec::RecoveryControl::decode(&parked_gate_record.value).unwrap();
    let parked_allocation =
        crate::catalog::codec::GrantAllocation::decode(&parked_allocation_record.value).unwrap();
    let parked_pointer_response = rig.fixture.root_get(&pointer_path);
    let parked_pointer = PublicationPointer::decode(&parked_pointer_response.body, shard)
        .expect("canonical RECOVERING pointer");
    assert_eq!(parked_pointer.state(), PointerState::Recovering);
    assert_eq!(parked_pointer.recovery_generation(), recovery(2));
    assert_eq!(parked_pointer.recovery_operation(), Some(operation));
    assert_eq!(parked_pointer.owner(), None);
    assert_eq!(parked_pointer.committed(), Some(committed));
    let parked_etag = parked_pointer_response.etag();
    match fault {
        ReconcileFault::PauseBeforeSubmit => {
            assert_eq!(parked_gate.phase, crate::catalog::codec::PHASE_FENCING);
            assert_eq!(parked_gate.effective_generation, 1);
            assert_eq!(parked_gate.operation(), Some(*operation.as_bytes()));
            assert_eq!(parked_allocation, source_allocation);
            assert_eq!(
                parked_observation.inner_reconcile_submissions, 0,
                "{parked_observation:?}"
            );
            assert_eq!(parked_observation.inner_reconcile_applied, 0);
            assert!(
                !parked_observation
                    .forwarded_kinds
                    .contains(&RecoveryKind::Reconcile),
                "{parked_observation:?}"
            );
        }
        ReconcileFault::PauseAfterApply => {
            assert_eq!(parked_gate.phase, crate::catalog::codec::PHASE_RECONCILING);
            assert_eq!(parked_gate.effective_generation, 2);
            assert_eq!(parked_gate.operation(), Some(*operation.as_bytes()));
            assert_eq!(parked_allocation.recovery_generation, 2);
            assert!(parked_allocation.is_empty());
            assert_eq!(
                parked_gate_record.mod_revision, parked_allocation_record.mod_revision,
                "RECONCILING gate and empty target allocation share one etcd revision"
            );
            assert_eq!(
                parked_observation.inner_reconcile_submissions, 1,
                "{parked_observation:?}"
            );
            assert_eq!(parked_observation.inner_reconcile_applied, 1);
            assert_eq!(
                parked_observation
                    .forwarded_kinds
                    .iter()
                    .filter(|kind| **kind == RecoveryKind::Reconcile)
                    .count(),
                1,
                "{parked_observation:?}"
            );
            assert_eq!(
                parked_observation
                    .forwarded_kinds
                    .iter()
                    .filter(|kind| **kind == RecoveryKind::Finishing)
                    .count(),
                0,
                "{parked_observation:?}"
            );
            assert_eq!(
                parked_observation
                    .forwarded_kinds
                    .iter()
                    .filter(|kind| **kind == RecoveryKind::Reopen)
                    .count(),
                0,
                "{parked_observation:?}"
            );
        }
        _ => unreachable!(),
    }

    let expect_gate_error = match case {
        RecoveryLiveGateCase::Released => None,
        RecoveryLiveGateCase::SenderLost => Some(StageGateError::SenderLost),
        RecoveryLiveGateCase::Expired => Some(StageGateError::Expired),
    };
    let result = match case {
        RecoveryLiveGateCase::Released => {
            release.send(()).expect("release Reconcile gate");
            bounded_gate_wait(
                RECOVERY_GATE_WAIT_BOUND,
                &format!(
                    "r10 {label} fault={fault:?} case={case:?} gate={gate_stage_label} wrapper-completion after release"
                ),
                || {
                    format!(
                        "fault={fault:?} case={case:?} gate={gate_stage_label} observation={:?}",
                        connector.observation()
                    )
                },
                parked,
            )
            .await
        }
        RecoveryLiveGateCase::SenderLost => {
            drop(release);
            bounded_gate_wait(
                RECOVERY_GATE_WAIT_BOUND,
                &format!(
                    "r10 {label} fault={fault:?} case={case:?} gate={gate_stage_label} wrapper-completion after sender-loss"
                ),
                || {
                    format!(
                        "fault={fault:?} case={case:?} gate={gate_stage_label} observation={:?}",
                        connector.observation()
                    )
                },
                parked,
            )
            .await
        }
        RecoveryLiveGateCase::Expired => {
            expiry_trigger
                .expect("expiry trigger channel")
                .send(())
                .expect("trigger Reconcile gate expiry");
            let result = bounded_gate_wait(
                RECOVERY_GATE_WAIT_BOUND,
                &format!(
                    "r10 {label} fault={fault:?} case={case:?} gate={gate_stage_label} wrapper-completion after expiry"
                ),
                || {
                    format!(
                        "fault={fault:?} case={case:?} gate={gate_stage_label} observation={:?}",
                        connector.observation()
                    )
                },
                parked,
            )
            .await;
            drop(release);
            result
        }
    };
    let final_observation = connector.observation();
    let count_kind = |kinds: &[RecoveryKind], kind: RecoveryKind| {
        kinds.iter().filter(|entry| **entry == kind).count()
    };
    let expect_no_reconcile =
        expect_gate_error.is_some() && fault == ReconcileFault::PauseBeforeSubmit;
    let expected_reconcile_count = if expect_no_reconcile { 0u64 } else { 1u64 };
    assert_eq!(
        final_observation.reconcile_requests, 1,
        "{final_observation:?}"
    );
    assert_eq!(
        final_observation.inner_reconcile_applied, expected_reconcile_count,
        "Reconcile applications match the reached boundary: {final_observation:?}"
    );
    assert_eq!(
        count_kind(&final_observation.forwarded_kinds, RecoveryKind::Reconcile) as u64,
        expected_reconcile_count,
        "no duplicate Reconcile reset: {final_observation:?}"
    );
    assert_eq!(
        count_kind(&final_observation.applied_kinds, RecoveryKind::Reconcile) as u64,
        expected_reconcile_count,
        "{final_observation:?}"
    );
    assert_eq!(
        count_kind(&final_observation.forwarded_kinds, RecoveryKind::Close),
        1,
        "{final_observation:?}"
    );
    match expect_gate_error {
        None => {
            assert_eq!(
                final_observation.gate_result,
                Some(Ok(())),
                "{final_observation:?}"
            );
            assert_eq!(
                final_observation.wrapper_result,
                Some(RecoveryWrapperResult::OkCommitted),
                "{final_observation:?}"
            );
            assert_eq!(
                result.expect("released recovery completes"),
                crate::control::RecoveryOutcome::Reopened
            );
            assert_eq!(
                count_kind(&final_observation.forwarded_kinds, RecoveryKind::Finishing),
                1,
                "{final_observation:?}"
            );
            assert_eq!(
                count_kind(&final_observation.forwarded_kinds, RecoveryKind::Reopen),
                1,
                "{final_observation:?}"
            );
        }
        Some(expected) if fault == ReconcileFault::PauseBeforeSubmit => {
            assert_eq!(
                final_observation.gate_result,
                Some(Err(expected)),
                "{final_observation:?}"
            );
            assert_eq!(
                final_observation.wrapper_result,
                Some(RecoveryWrapperResult::ErrUnavailable),
                "gate failure returns a backend error, never a success ack: {final_observation:?}"
            );
            assert_eq!(
                final_observation.inner_reconcile_submissions, 0,
                "{final_observation:?}"
            );
            assert_eq!(
                final_observation.inner_reconcile_applied, 0,
                "{final_observation:?}"
            );
            assert_eq!(
                count_kind(&final_observation.forwarded_kinds, RecoveryKind::Finishing),
                0,
                "{final_observation:?}"
            );
            assert_eq!(
                count_kind(&final_observation.forwarded_kinds, RecoveryKind::Reopen),
                0,
                "{final_observation:?}"
            );
            assert_eq!(
                result.unwrap_err(),
                ControlError::AmbiguousWrite,
                "pre-submit gate failure cannot acknowledge success"
            );
            let after_records = rig.cluster.root().snapshot(b"/quervant/v1/").await.records;
            assert_eq!(
                after_records.get(&gate_key),
                Some(&parked_gate_record),
                "FENCING gate remains exact"
            );
            assert_eq!(
                after_records.get(&allocation_key),
                Some(&parked_allocation_record),
                "source allocation remains exact"
            );
            let after_pointer = rig.fixture.root_get(&pointer_path);
            assert_eq!(after_pointer.body, parked_pointer_response.body);
            assert_eq!(after_pointer.etag(), parked_etag);
        }
        Some(expected) => {
            assert_eq!(
                final_observation.gate_result,
                Some(Err(expected)),
                "{final_observation:?}"
            );
            assert_eq!(
                final_observation.wrapper_result,
                Some(RecoveryWrapperResult::ErrUnavailable),
                "post-apply gate failure returns a backend error, never a success ack: {final_observation:?}"
            );
            assert_eq!(
                final_observation.inner_reconcile_submissions, 1,
                "{final_observation:?}"
            );
            assert_eq!(
                result.expect("exact fresh confirmation and remaining D04-H steps reopen"),
                crate::control::RecoveryOutcome::Reopened
            );
            assert_eq!(
                count_kind(&final_observation.forwarded_kinds, RecoveryKind::Finishing),
                1,
                "{final_observation:?}"
            );
            assert_eq!(
                count_kind(&final_observation.forwarded_kinds, RecoveryKind::Reopen),
                1,
                "{final_observation:?}"
            );
        }
    }
    if expect_gate_error.is_some() && fault == ReconcileFault::PauseBeforeSubmit {
        let _ = coord;
        rig.finish().await;
        return;
    }
    let final_gate = rig.gate().await;
    assert_eq!(final_gate.phase, crate::catalog::codec::PHASE_NORMAL);
    assert_eq!(final_gate.effective_generation, 2);
    assert_eq!(final_gate.operation(), Some(*operation.as_bytes()));
    let final_allocation = rig.allocation().await;
    assert_eq!(final_allocation.recovery_generation, 2);
    assert!(final_allocation.is_empty());
    let final_pointer = rig.pointer();
    assert_eq!(final_pointer.state(), PointerState::Normal);
    assert_eq!(final_pointer.recovery_generation(), recovery(2));
    assert_eq!(final_pointer.recovery_operation(), Some(operation));
    assert_eq!(final_pointer.owner(), None);
    assert_eq!(final_pointer.committed(), Some(committed));
    assert_eq!(rig.manifest_bytes(prepared.candidate()), manifest_before);
    let _ = coord;
    rig.finish().await;
}

#[tokio::test]
#[ignore = "requires owned three-member etcd and pinned RustFS; run tests/distributed/run-publication.sh"]
async fn publication_g2_real_r10_reconcile_acknowledgment_loss() {
    // Applied then lost: the fresh confirmation resumes the same invocation.
    let mut rig = real_rig("g2-real-r10a").await;
    let shard = rig.shard();
    let operation = RecoveryOperationId::from_source(recovery(1)).unwrap();
    let connector = ReconcileFaultConnector::new(rig.cluster.endpoints(&rig.cluster.pki.coord_a));
    connector.set_fault(ReconcileFault::AckAfterApply);
    let mut coord = acquire_fault_driver(&mut rig, connector.clone(), 2).await;
    let authorization = RealRig::authority();
    let verifier = rig.verifier.clone();
    assert_eq!(
        coord
            .recover_generation(
                &authorization,
                shard,
                operation,
                &verifier,
                Arc::clone(&rig.store),
            )
            .await
            .unwrap(),
        crate::control::RecoveryOutcome::Reopened
    );
    assert_eq!(connector.reconciles(), 1);
    assert_eq!(rig.pointer().recovery_generation(), recovery(2));
    let gate = rig.gate().await;
    assert_eq!(gate.phase, crate::catalog::codec::PHASE_NORMAL);
    assert_eq!(gate.effective_generation, 2);
    let allocation = rig.allocation().await;
    assert_eq!(allocation.recovery_generation, 2);
    assert!(allocation.is_empty());
    rig.finish().await;

    // Withheld before submission: no etcd call, FENCING/source retained and a
    // successor resumes the same operation.
    let mut rig = real_rig("g2-real-r10b").await;
    let shard = rig.shard();
    let operation = RecoveryOperationId::from_source(recovery(1)).unwrap();
    let source_allocation = rig.allocation().await;
    let connector = ReconcileFaultConnector::new(rig.cluster.endpoints(&rig.cluster.pki.coord_a));
    connector.set_fault(ReconcileFault::BeforeSubmit);
    let mut coord = acquire_fault_driver(&mut rig, connector.clone(), 2).await;
    let authorization = RealRig::authority();
    let verifier = rig.verifier.clone();
    assert_eq!(
        coord
            .recover_generation(
                &authorization,
                shard,
                operation,
                &verifier,
                Arc::clone(&rig.store),
            )
            .await
            .unwrap_err(),
        ControlError::AmbiguousWrite
    );
    let records = rig.cluster.root().snapshot(b"/quervant/v1/").await.records;
    let gate = records
        .get(&recovery_key(rig.index, 0))
        .map(|record| crate::catalog::codec::RecoveryControl::decode(&record.value).unwrap())
        .expect("durable gate");
    assert_eq!(gate.phase, crate::catalog::codec::PHASE_FENCING);
    assert_eq!(gate.effective_generation, 1);
    let allocation = records
        .get(&grant_key(rig.index, 0))
        .map(|record| crate::catalog::codec::GrantAllocation::decode(&record.value).unwrap())
        .expect("durable allocation");
    assert_eq!(allocation, source_allocation);
    let pointer = rig.pointer();
    assert_eq!(pointer.state(), PointerState::Recovering);
    assert_eq!(pointer.recovery_generation(), recovery(2));
    let _ = coord;
    connector.set_fault(ReconcileFault::None);
    rig.coord = rig.acquire(3).await;
    assert_eq!(
        rig.recover(operation).await.unwrap(),
        crate::control::RecoveryOutcome::Reopened
    );
    assert!(rig.allocation().await.is_empty());
    rig.finish().await;

    // Live operation-level gate controls for both Reconcile boundaries.
    for (label, fault, case) in [
        (
            "g2-real-r10-pre-release",
            ReconcileFault::PauseBeforeSubmit,
            RecoveryLiveGateCase::Released,
        ),
        (
            "g2-real-r10-pre-loss",
            ReconcileFault::PauseBeforeSubmit,
            RecoveryLiveGateCase::SenderLost,
        ),
        (
            "g2-real-r10-pre-expiry",
            ReconcileFault::PauseBeforeSubmit,
            RecoveryLiveGateCase::Expired,
        ),
        (
            "g2-real-r10-post-release",
            ReconcileFault::PauseAfterApply,
            RecoveryLiveGateCase::Released,
        ),
        (
            "g2-real-r10-post-loss",
            ReconcileFault::PauseAfterApply,
            RecoveryLiveGateCase::SenderLost,
        ),
        (
            "g2-real-r10-post-expiry",
            ReconcileFault::PauseAfterApply,
            RecoveryLiveGateCase::Expired,
        ),
    ] {
        run_r10_live_reconcile_gate_case(label, fault, case).await;
    }
}

// ===========================================================================
// D05-H — format-1 Active owner, publication, history and recovery barrier.
// ===========================================================================

#[tokio::test]
#[ignore = "requires owned three-member etcd and pinned RustFS; run tests/distributed/run-publication.sh"]
async fn active_real_publication_recovery_barrier() {
    let mut rig = integrated_real_rig("active-real").await;
    let index = rig.index;
    let shard = rig.shard();
    let pointer_path = rig.pointer_path();
    seed_active_etcd(&mut rig.cluster, index).await;

    let etcd_before_publish = rig.etcd_image().await;
    let initial = rig.fixture.root_get(&pointer_path);
    assert_eq!(initial.body, owner_qpub(shard, 2, 1, 1, 1));
    let initial_etag = initial.etag().expect("initial ETag");

    // Generation one through the real sealed caller on Active.
    let alpha = rig
        .prepare_text(RemoteBaseGeneration::Empty, "alpha", "alpha")
        .await;
    let first_attempt = rig.attempt(2, RemoteBaseGeneration::Empty, &alpha, 0xa1, 1);
    let first_intent = rig.intent(&first_attempt, 1, 1, 1);
    let caller = rig.caller(1, 1);
    rig.store.reset();
    assert_eq!(
        rig.publish(&caller, first_attempt.clone()).await.unwrap(),
        ReconcileOutcome::CommittedCurrent
    );
    assert_eq!(rig.store.counts().1, 1, "one publication CAS");
    assert_eq!(rig.store.counts().2, 0, "publication never deletes");
    let first_intent_bytes = rig.fixture.root_get(&rig.intent_path(&first_intent)).body;
    assert_eq!(
        first_intent_bytes,
        first_intent.encode().expect("canonical QINT")
    );
    let expected_first = committed_owner_qpub(
        shard,
        3,
        1,
        1,
        1,
        1,
        &rig.manifest_bytes(alpha.candidate()),
        *first_intent.publication_id().as_bytes(),
        &first_intent_bytes,
    );
    let first_pointer = rig.fixture.root_get(&pointer_path);
    assert_eq!(first_pointer.body, expected_first);
    let first_etag = first_pointer.etag().expect("first ETag");
    assert_ne!(first_etag, initial_etag);
    assert_ne!(
        rig.fixture.root_get(&rig.history_path(1)).status,
        200,
        "generation one writes no predecessor history"
    );

    // Generation two under an applied-but-unacknowledged provider CAS.
    let beta = rig
        .prepare_text(
            RemoteBaseGeneration::Committed(alpha.candidate().clone()),
            "beta",
            "beta",
        )
        .await;
    let second_attempt = rig.attempt(
        3,
        RemoteBaseGeneration::Committed(alpha.candidate().clone()),
        &beta,
        0xa2,
        1,
    );
    let second_intent = rig.intent(&second_attempt, 1, 1, 1);
    rig.store.reset();
    rig.store
        .uncertain_cas_applied
        .store(true, Ordering::SeqCst);
    assert_eq!(
        rig.publish(&caller, second_attempt.clone()).await.unwrap(),
        ReconcileOutcome::CommittedCurrent
    );
    assert_eq!(rig.store.counts().1, 1, "exactly one CAS under lost ack");
    let second_intent_bytes = rig.fixture.root_get(&rig.intent_path(&second_intent)).body;
    assert_eq!(
        second_intent_bytes,
        second_intent.encode().expect("canonical QINT")
    );
    let history = PublicationHistory::new(shard, first_intent.committed().unwrap()).unwrap();
    assert_eq!(
        rig.fixture.root_get(&rig.history_path(1)).body,
        history.encode().expect("canonical QHIS")
    );
    let expected_second = committed_owner_qpub(
        shard,
        4,
        1,
        1,
        1,
        2,
        &rig.manifest_bytes(beta.candidate()),
        *second_intent.publication_id().as_bytes(),
        &second_intent_bytes,
    );
    let second_pointer = rig.fixture.root_get(&pointer_path);
    assert_eq!(second_pointer.body, expected_second);
    let second_etag = second_pointer.etag().expect("second ETag");
    assert_ne!(second_etag, first_etag);
    assert_eq!(
        rig.etcd_image().await,
        etcd_before_publish,
        "publication writes no etcd"
    );
    let committed_two = rig.pointer().committed().expect("committed gen2");
    assert_eq!(committed_two.generation().get(), 2);
    let reader = rig.open_reader(&remote_of(committed_two)).await;
    assert_match_all(&rig, &reader, &["alpha", "beta"]);
    assert_term_hits(&rig, &reader, "alpha", &["alpha"]);
    assert_term_hits(&rig, &reader, "beta", &["beta"]);
    assert_term_hits(&rig, &reader, "gamma", &[]);

    // Historical reconciliation remains read-only and independent of Active.
    rig.store.reset();
    assert_eq!(
        rig.coord
            .reconcile_publication(&caller, &first_intent, rig.store.as_ref())
            .await
            .unwrap(),
        ReconcileOutcome::CommittedHistorical
    );
    assert_eq!(rig.store.counts(), (0, 0, 0));
    assert_eq!(rig.fixture.root_get(&pointer_path).body, expected_second);
    assert_eq!(
        rig.fixture.root_etag(&pointer_path).as_deref(),
        Some(second_etag.as_str())
    );
    assert_eq!(rig.etcd_image().await, etcd_before_publish);

    // Corrupt and missing history retain typed read-only errors.
    let history_path = rig.history_path(1);
    let history_bytes = rig.fixture.root_get(&history_path).body;
    let mut corrupt_history = history_bytes.clone();
    let middle = corrupt_history.len() / 2;
    corrupt_history[middle] ^= 0xff;
    assert_eq!(
        rig.fixture.root_put(&history_path, &corrupt_history).status,
        200
    );
    let corrupt_outcome = rig
        .coord
        .reconcile_publication(&caller, &first_intent, rig.store.as_ref())
        .await;
    assert!(
        matches!(
            corrupt_outcome,
            Err(PublishError::Metadata(
                MetadataError::CorruptRecord | MetadataError::InvalidInput
            ))
        ),
        "corrupt history is typed: {corrupt_outcome:?}"
    );
    assert_eq!(rig.fixture.root_delete(&history_path).status, 204);
    assert!(matches!(
        rig.coord
            .reconcile_publication(&caller, &first_intent, rig.store.as_ref())
            .await,
        Err(PublishError::Metadata(MetadataError::MissingMetadata))
    ));
    assert_eq!(
        rig.fixture.root_put(&history_path, &history_bytes).status,
        200
    );
    assert_eq!(rig.fixture.root_get(&pointer_path).body, expected_second);

    // Generation three candidate remains uncommitted through every refusal.
    let gamma = rig
        .prepare_text(
            RemoteBaseGeneration::Committed(beta.candidate().clone()),
            "gamma",
            "gamma",
        )
        .await;
    let gamma_attempt = rig.attempt(
        4,
        RemoteBaseGeneration::Committed(beta.candidate().clone()),
        &gamma,
        0xb3,
        1,
    );
    rig.store.reset();
    let foreign = rig.caller(2, 1);
    assert_not_admitted(
        rig.publish(&foreign, gamma_attempt.clone()).await,
        AdmissionFailure::Incarnation,
    );
    assert!(
        rig.store.get_keys().is_empty(),
        "denied caller forwards no scoped GET"
    );
    assert_eq!(rig.store.counts(), (0, 0, 0));
    let wrong_grant_attempt = PublishAttempt::new(
        shard,
        recovery(1),
        GrantId::from_parts(recovery(1), epoch(2)),
        revision(4),
        RemoteBaseGeneration::Committed(beta.candidate().clone()),
        gamma.candidate().clone(),
        publication(0xb4),
    )
    .unwrap();
    assert_not_admitted(
        rig.publish(&caller, wrong_grant_attempt).await,
        AdmissionFailure::Assignment,
    );
    assert_eq!(rig.store.counts(), (0, 0, 0));
    assert_eq!(rig.fixture.root_get(&pointer_path).body, expected_second);
    assert_eq!(
        rig.fixture.root_etag(&pointer_path).as_deref(),
        Some(second_etag.as_str())
    );

    // A closed recovery pointer refuses publication before any provider
    // submission; restoring the exact Normal pointer restores admission.
    let current = rig.pointer();
    let closed_operation = RecoveryOperationId::from_source(recovery(1)).unwrap();
    let recovering = match current
        .begin_recovery(current.revision(), shard, recovery(1), closed_operation)
        .unwrap()
    {
        Transition::Changed(pointer) => pointer,
        Transition::Unchanged => panic!("recovery must change pointer"),
    };
    let recovering_bytes = recovering.encode().unwrap();
    assert_eq!(
        rig.fixture
            .root_put(&pointer_path, &recovering_bytes)
            .status,
        200
    );
    rig.store.reset();
    match rig.publish(&caller, gamma_attempt.clone()).await {
        Err(PublishError::NotAdmitted(AdmissionFailure::Gate)) => {}
        other => panic!("closed pointer must refuse typed, got {other:?}"),
    }
    assert_eq!(rig.store.counts(), (0, 0, 0));
    assert_eq!(rig.fixture.root_get(&pointer_path).body, recovering_bytes);
    assert_eq!(
        rig.fixture.root_put(&pointer_path, &expected_second).status,
        200
    );
    assert_eq!(rig.fixture.root_get(&pointer_path).body, expected_second);
    assert_eq!(
        rig.fixture.root_etag(&pointer_path).as_deref(),
        Some(second_etag.as_str())
    );

    // Corrupt and missing QPUB refuse before any mutation and are left intact.
    assert_eq!(
        rig.fixture
            .root_put(&pointer_path, b"corrupted-authority")
            .status,
        200
    );
    rig.store.reset();
    assert!(matches!(
        rig.publish(&caller, gamma_attempt.clone()).await,
        Err(PublishError::Metadata(MetadataError::CorruptRecord))
    ));
    assert_eq!(rig.store.counts(), (0, 0, 0));
    assert_eq!(
        rig.fixture.root_get(&pointer_path).body,
        b"corrupted-authority"
    );
    assert_eq!(rig.fixture.root_delete(&pointer_path).status, 204);
    rig.store.reset();
    assert!(matches!(
        rig.publish(&caller, gamma_attempt.clone()).await,
        Err(PublishError::Metadata(MetadataError::MissingAuthority))
    ));
    assert_eq!(rig.store.counts(), (0, 0, 0));
    assert_ne!(rig.fixture.root_get(&pointer_path).status, 200);
    assert_eq!(
        rig.fixture.root_put(&pointer_path, &expected_second).status,
        200
    );
    assert_eq!(
        rig.fixture.root_etag(&pointer_path).as_deref(),
        Some(second_etag.as_str()),
        "restored pointer preserves its exact ETag"
    );

    // Real recovery barrier on Active preserves the committed winner, resets
    // only the allocation/gate domains and reopens generation two.
    let operation = RecoveryOperationId::from_source(recovery(1)).unwrap();
    let etcd_before_recovery = rig.etcd_image().await;
    rig.store.reset();
    assert_eq!(
        rig.recover(operation).await.unwrap(),
        crate::control::RecoveryOutcome::Reopened
    );
    let reopened = rig.pointer();
    assert_eq!(reopened.state(), PointerState::Normal);
    assert_eq!(reopened.recovery_generation(), recovery(2));
    assert_eq!(reopened.owner(), None);
    assert_eq!(reopened.committed(), Some(committed_two));
    let gate = rig.gate().await;
    assert_eq!(gate.phase, crate::catalog::codec::PHASE_NORMAL);
    assert_eq!(gate.effective_generation, 2);
    let allocation = rig.allocation().await;
    assert_eq!(allocation.recovery_generation, 2);
    assert!(allocation.is_empty());
    let changed = changed_etcd_keys(&etcd_before_recovery, &rig.etcd_image().await);
    let mut sorted = changed.clone();
    sorted.sort();
    let mut expected_changed = vec![grant_key(index, 0), recovery_key(index, 0)];
    expected_changed.sort();
    assert_eq!(sorted, expected_changed);
    assert_eq!(rig.store.counts().2, 0, "recovery never deletes objects");
    let reopened_pointer = rig.fixture.root_get(&pointer_path);
    assert_ne!(reopened_pointer.body, expected_second);
    assert_ne!(
        reopened_pointer.etag(),
        Some(second_etag.clone()),
        "recovery advances the pointer ETag"
    );

    let fresh = rig
        .coord
        .allocate_writer_grant(shard, rig.store.as_ref())
        .await
        .expect("generation-two grant");
    assert_eq!(fresh.recovery_generation(), recovery(2));
    assert_eq!(fresh.epoch().get(), 1);
    rig.coord
        .install_owner(shard, fresh.grant_id(), rig.store.as_ref())
        .await
        .expect("generation-two owner");
    let pointer = rig.pointer();
    let gamma_attempt_two = PublishAttempt::new(
        shard,
        recovery(2),
        fresh.grant_id(),
        pointer.revision(),
        RemoteBaseGeneration::Committed(beta.candidate().clone()),
        gamma.candidate().clone(),
        publication(0xb3),
    )
    .unwrap();
    assert_eq!(
        rig.publish(&caller, gamma_attempt_two).await.unwrap(),
        ReconcileOutcome::CommittedCurrent
    );
    let committed_three = rig.pointer().committed().expect("committed gen3");
    assert_eq!(committed_three.generation().get(), 3);
    let final_reader = rig.open_reader(&remote_of(committed_three)).await;
    assert_match_all(&rig, &final_reader, &["alpha", "beta", "gamma"]);
    assert_term_hits(&rig, &final_reader, "alpha", &["alpha"]);
    assert_term_hits(&rig, &final_reader, "beta", &["beta"]);
    assert_term_hits(&rig, &final_reader, "gamma", &["gamma"]);
    assert_eq!(
        rig.fixture.root_get(&rig.history_path(2)).status,
        200,
        "generation-three publication preserves generation-two history"
    );

    // A closed durable recovery gate refuses typed with no provider mutation;
    // this terminal fixture mutation is not restored because the test ends.
    let gate_key = recovery_key(index, 0);
    let final_pointer = rig.pointer();
    let final_bytes = rig.fixture.root_get(&pointer_path).body;
    let final_etag = rig.fixture.root_etag(&pointer_path);
    let closed_attempt = PublishAttempt::new(
        shard,
        recovery(2),
        fresh.grant_id(),
        final_pointer.revision(),
        RemoteBaseGeneration::Committed(beta.candidate().clone()),
        gamma.candidate().clone(),
        publication(0xb6),
    )
    .unwrap();
    rig.cluster
        .root()
        .try_put(&gate_key, &closed_gate_record(index, 0))
        .await
        .expect("close gate");
    let etcd_closed = rig.etcd_image().await;
    rig.store.reset();
    match rig.publish(&caller, closed_attempt).await {
        Err(PublishError::NotAdmitted(AdmissionFailure::Gate)) => {}
        other => panic!("closed gate must refuse typed, got {other:?}"),
    }
    assert_eq!(rig.store.counts(), (0, 0, 0));
    assert_eq!(rig.fixture.root_get(&pointer_path).body, final_bytes);
    assert_eq!(rig.fixture.root_etag(&pointer_path), final_etag);
    assert_eq!(rig.etcd_image().await, etcd_closed);
    rig.finish().await;
}

// ===========================================================================
// D04-I — cross-component correctness (I1–I6).
// ===========================================================================

// ---------------------------------------------------------------------------
// I1/R1 — exact initial domains exist before any ordinary grant.
// ---------------------------------------------------------------------------

#[tokio::test]
#[ignore = "requires owned three-member etcd and pinned RustFS; run tests/distributed/run-publication.sh"]
async fn publication_i_real_r01_initial_domains_precede_grants() {
    let (mut rig, expected_entry) = base_real_rig("i-real-r1", text_schema()).await;
    let operation = provisioning_op(0x91);
    assert_eq!(
        rig.coord
            .begin_provisioning(index_id(), expected_entry, operation)
            .await
            .expect("begin"),
        BeginOutcome::Admitted
    );

    // Interrupt after exactly one shard's pointer, allocation and gate.
    let init_store = GuardedStore::new(rig.fixture.authority_store(0));
    assert_eq!(
        rig.coord
            .initialize_provisioning_shard(index_id(), operation, 0, &init_store)
            .await
            .expect("initialize shard zero"),
        ConfirmOutcome::Confirmed
    );

    let shard0 = rig.shard_at(0);
    let shard1 = rig.shard_at(1);
    let pointer0_path = rig.pointer_path_at(0);
    let pointer1_path = rig.pointer_path_at(1);
    let pointer0 = rig.fixture.root_get(&pointer0_path);
    assert_eq!(
        pointer0.body,
        initial_qpub(shard0, 1),
        "shard zero has the exact initial QPUB"
    );
    let pointer0_etag = pointer0.etag();
    // Only shard zero exists here: the occupied-pointer Writer denial is proven
    // against its real initialized CURRENT before the resume.
    rig.fixture
        .assert_writer_cannot_replace_occupied_current(0)
        .await;
    assert_ne!(
        rig.fixture.root_get(&pointer1_path).status,
        200,
        "the interrupted shard has no pointer"
    );

    let image = rig.etcd_image().await;
    assert_eq!(
        image
            .get(&grant_key(rig.index, 0))
            .map(|record| record.value.clone()),
        Some(initial_allocation_record(rig.index, 0)),
        "shard zero has the exact empty allocation"
    );
    assert_eq!(
        image
            .get(&recovery_key(rig.index, 0))
            .map(|record| record.value.clone()),
        Some(initial_gate_record(rig.index, 0)),
        "shard zero has the exact initial NORMAL gate"
    );
    assert!(!image.contains_key(&grant_key(rig.index, 1)));
    assert!(!image.contains_key(&recovery_key(rig.index, 1)));
    let pointer = PublicationPointer::decode(&pointer0.body, shard0).expect("initial pointer");
    assert_eq!(pointer.revision().get(), 1);
    assert_eq!(pointer.committed(), None, "no document is visible");
    assert_eq!(pointer.owner(), None);

    // Ordinary admission refuses the not-yet-provisioned index and writes no
    // durable domain.
    let before = rig.etcd_image().await;
    assert_eq!(
        rig.coord
            .allocate_writer_grant(shard0, rig.store.as_ref())
            .await
            .unwrap_err(),
        ControlError::InvalidLifecycle,
        "a grant is impossible before Finish"
    );
    assert_eq!(
        rig.etcd_image().await,
        before,
        "a refused grant writes no etcd"
    );

    // A successor Coordinator resumes the same operation and finishes only
    // after both shards have their exact initial QPUB/allocation/gate.
    let mut successor = acquire(&mut rig.cluster, 2).await;
    assert_eq!(
        successor
            .initialize_provisioning_shard(index_id(), operation, 1, &init_store)
            .await
            .expect("resume shard one"),
        ConfirmOutcome::Confirmed
    );
    assert_eq!(
        successor
            .finish_provisioning(index_id(), operation, op(0x92), &init_store)
            .await
            .expect("finish"),
        FinishOutcome::Provisioned
    );

    for (ordinal, shard) in [(0u32, shard0), (1u32, shard1)] {
        let response = rig.fixture.root_get(&rig.pointer_path_at(ordinal as usize));
        assert_eq!(
            response.body,
            initial_qpub(shard, 1),
            "shard {ordinal} has the exact initial QPUB after Finish"
        );
        assert!(
            response.etag().is_some(),
            "shard {ordinal} pointer has an ETag"
        );
    }
    assert_eq!(
        rig.fixture.root_get(&pointer0_path).body,
        pointer0.body,
        "Finish never rewrites the already-confirmed pointer"
    );
    assert_eq!(
        rig.fixture.root_get(&pointer0_path).etag(),
        pointer0_etag,
        "Finish preserves the already-confirmed pointer ETag"
    );

    let image = rig.etcd_image().await;
    for shard_ordinal in 0..2u32 {
        assert_eq!(
            image
                .get(&grant_key(rig.index, shard_ordinal))
                .map(|record| record.value.clone()),
            Some(initial_allocation_record(rig.index, shard_ordinal)),
            "shard {shard_ordinal} has the exact empty allocation"
        );
        assert_eq!(
            image
                .get(&recovery_key(rig.index, shard_ordinal))
                .map(|record| record.value.clone()),
            Some(initial_gate_record(rig.index, shard_ordinal)),
            "shard {shard_ordinal} has the exact initial NORMAL gate"
        );
    }

    // Only now is a normal grant admitted, and it still exposes no document.
    let grant = successor
        .allocate_writer_grant(shard0, rig.store.as_ref())
        .await
        .expect("the completed index admits a grant");
    assert_eq!(grant.epoch().get(), 1);
    let pointer = rig.pointer();
    assert_eq!(
        pointer.revision().get(),
        1,
        "allocation never rewrites CURRENT"
    );
    assert_eq!(pointer.committed(), None, "still no visible document");
    assert_eq!(
        rig.fixture.root_get(&pointer0_path).body,
        pointer0.body,
        "the confirmed pointer is never rewritten by allocation"
    );
    rig.finish().await;
}

// ---------------------------------------------------------------------------
// I2/R2 — monotone allocation and owner takeover preserve the committed
// descriptor while a stale writer cannot publish.
// ---------------------------------------------------------------------------

#[tokio::test]
#[ignore = "requires owned three-member etcd and pinned RustFS; run tests/distributed/run-publication.sh"]
async fn publication_i_real_r02_owner_takeover_preserves_generation_and_opens_both_views() {
    let mut rig = integrated_real_rig("i-real-r2").await;
    let shard = rig.shard();
    let pointer_path = rig.pointer_path();

    // Writer A commits `alpha` at generation one through the scoped Writer.
    let alpha = rig
        .prepare_text(RemoteBaseGeneration::Empty, "alpha", "alpha")
        .await;
    let a_first = rig.attempt(2, RemoteBaseGeneration::Empty, &alpha, 0xa1, 1);
    let caller_a = rig.caller(1, 1);
    assert_eq!(
        rig.publish(&caller_a, a_first).await.unwrap(),
        ReconcileOutcome::CommittedCurrent
    );
    let generation_one = rig.pointer().committed().expect("generation one");
    assert_eq!(generation_one.generation().get(), 1);
    let pointer_one = rig.pointer();
    assert_eq!(pointer_one.revision().get(), 3);
    let old_reader = rig.open_reader(&remote_of(generation_one)).await;
    assert_match_all(&rig, &old_reader, &["alpha"]);
    assert_term_hits(&rig, &old_reader, "alpha", &["alpha"]);
    assert_term_hits(&rig, &old_reader, "beta", &[]);

    // A prepares a second successor from the same committed base; it remains
    // unpublished and is later refused.
    let beta = rig
        .prepare_text(
            RemoteBaseGeneration::Committed(alpha.candidate().clone()),
            "beta",
            "beta",
        )
        .await;
    let a_stale = rig.attempt(
        pointer_one.revision().get(),
        RemoteBaseGeneration::Committed(alpha.candidate().clone()),
        &beta,
        0xcf,
        1,
    );

    // B is installed from a newly allocated, higher durable grant.
    rig.restart_writer().await;
    let fresh = rig
        .coord
        .allocate_writer_grant(shard, rig.store.as_ref())
        .await
        .expect("successor grant");
    assert_eq!(fresh.epoch().get(), 2, "allocation is monotone");
    assert_eq!(fresh.recovery_generation(), recovery(1));
    let installed = rig
        .coord
        .install_owner(shard, fresh.grant_id(), rig.store.as_ref())
        .await
        .expect("successor owner installation");
    let owner_b = InstalledOwner::new(
        NodeId::new(1).unwrap(),
        Incarnation::new(2).unwrap(),
        epoch(2),
        fresh.grant_id(),
        recovery(1),
    )
    .unwrap();
    assert_eq!(installed.owner(), owner_b);

    let pointer_two = rig.pointer();
    assert_eq!(
        pointer_two.revision().get(),
        4,
        "installation advances exactly one revision"
    );
    assert_eq!(pointer_two.owner(), Some(owner_b));
    assert_eq!(
        pointer_two.committed(),
        Some(generation_one),
        "installation preserves the complete committed descriptor"
    );

    // A stale writer and a stale high-epoch grant are both refused before any
    // provider mutation, and the pointer is byte-identical afterwards.
    let bytes_before = rig.fixture.root_get(&pointer_path).body;
    let etag_before = rig.fixture.root_etag(&pointer_path);
    rig.store.reset();
    assert_not_admitted(
        rig.publish(&caller_a, a_stale.clone()).await,
        AdmissionFailure::Assignment,
    );
    assert_eq!(
        rig.store.counts(),
        (0, 0, 0),
        "a stale writer forwards no metadata or CAS"
    );
    let caller_b = rig.caller(1, 2);
    assert_not_admitted(
        rig.publish(&caller_b, a_stale).await,
        AdmissionFailure::Assignment,
    );
    assert_eq!(
        rig.store.counts(),
        (0, 0, 0),
        "a stale grant forwards no metadata or CAS"
    );
    assert_eq!(rig.fixture.root_get(&pointer_path).body, bytes_before);
    assert_eq!(rig.fixture.root_etag(&pointer_path), etag_before);

    // B reopens the exact committed generation from the scoped Reader and
    // publishes `beta` as its checked successor.
    let reopened = rig.open_reader(&remote_of(generation_one)).await;
    assert_match_all(&rig, &reopened, &["alpha"]);
    let beta = rig
        .prepare_text(
            RemoteBaseGeneration::Committed(alpha.candidate().clone()),
            "beta",
            "beta",
        )
        .await;
    let pointer_two = rig.pointer();
    let b_attempt = rig.attempt(
        pointer_two.revision().get(),
        RemoteBaseGeneration::Committed(alpha.candidate().clone()),
        &beta,
        0xb2,
        2,
    );
    let b_intent = rig.intent(&b_attempt, 1, 2, 2);
    assert_eq!(
        rig.publish(&caller_b, b_attempt).await.unwrap(),
        ReconcileOutcome::CommittedCurrent
    );
    let generation_two = rig.pointer().committed().expect("generation two");
    assert_eq!(generation_two.generation().get(), 2);
    assert_eq!(rig.pointer().owner(), Some(owner_b));
    assert_eq!(rig.pointer().revision().get(), 5);

    // Root-observed exact QPUB assembled independently from the prepared
    // manifest and persisted intent.
    let intent_bytes = rig.fixture.root_get(&rig.intent_path(&b_intent)).body;
    assert_eq!(
        intent_bytes,
        b_intent.encode().expect("canonical intent bytes")
    );
    let expected = committed_owner_qpub(
        shard,
        5,
        2,
        1,
        2,
        2,
        &rig.manifest_bytes(beta.candidate()),
        *b_intent.publication_id().as_bytes(),
        &intent_bytes,
    );
    assert_eq!(rig.fixture.root_get(&pointer_path).body, expected);

    // The old reader remains exactly `alpha`; the fresh reader sees both
    // committed generations and no absent term.
    assert_match_all(&rig, &old_reader, &["alpha"]);
    assert_term_hits(&rig, &old_reader, "alpha", &["alpha"]);
    assert_term_hits(&rig, &old_reader, "beta", &[]);
    let fresh_reader = rig.open_reader(&remote_of(generation_two)).await;
    assert_match_all(&rig, &fresh_reader, &["alpha", "beta"]);
    assert_term_hits(&rig, &fresh_reader, "alpha", &["alpha"]);
    assert_term_hits(&rig, &fresh_reader, "beta", &["beta"]);
    assert_term_hits(&rig, &fresh_reader, "gamma", &[]);
    rig.finish().await;
}

// ---------------------------------------------------------------------------
// I3/R3 — exactly one candidate wins each base and the loser never confirms.
// ---------------------------------------------------------------------------

#[tokio::test]
#[ignore = "requires owned three-member etcd and pinned RustFS; run tests/distributed/run-publication.sh"]
async fn publication_i_real_r03_single_winner_per_base_in_both_legal_orders() {
    // Ordering one: an actual owner change fences the parked old CAS.
    let mut rig = integrated_real_rig("i-real-r3a").await;
    let shard = rig.shard();
    let pointer_path = rig.pointer_path();
    let loser = rig
        .prepare_text(RemoteBaseGeneration::Empty, "alpha", "alpha")
        .await;
    let loser_manifest = rig.manifest_bytes(loser.candidate());
    let loser_attempt = rig.attempt(2, RemoteBaseGeneration::Empty, &loser, 0xa1, 1);
    let caller_a = rig.caller(1, 1);
    let verifier = rig.verifier.clone();
    let (arrived, release) = rig.store.arm_pre_cas();
    let mut parked = Box::pin(rig.coord.publish_generation(
        &caller_a,
        loser_attempt,
        &verifier,
        Arc::clone(&rig.store),
    ));
    {
        let arrival_stage = "pre-CAS boundary arrival";
        let arrival = bounded_gate_wait(
            RECOVERY_GATE_WAIT_BOUND,
            arrival_stage,
            || format!("counts={:?}", rig.store.counts()),
            async {
                tokio::select! {
                    result = &mut parked => Err(format!(
                        "completed before the CAS boundary: {result:?}"
                    )),
                    arrived = arrived => arrived
                        .map_err(|_| "pre-CAS arrival sender lost".to_owned()),
                }
            },
        )
        .await;
        if let Err(message) = arrival {
            panic!(
                "{message}: stage={arrival_stage} counts={:?}",
                rig.store.counts()
            );
        }
    }
    assert_eq!(rig.store.counts().1, 0, "a parked call forwards no CAS");

    revoke_leader(&mut rig.cluster).await;
    let mut successor = acquire(&mut rig.cluster, 2).await;
    reassign_writer(&mut rig.node, &mut successor, &rig.cluster).await;
    let fresh = successor
        .allocate_writer_grant(shard, rig.store.as_ref())
        .await
        .expect("takeover grant");
    assert_eq!(fresh.epoch().get(), 2);
    successor
        .install_owner(shard, fresh.grant_id(), rig.store.as_ref())
        .await
        .expect("takeover installation");
    let takeover_bytes = rig.fixture.root_get(&pointer_path).body;
    let takeover_etag = rig.fixture.root_etag(&pointer_path);
    rig.store.reset();
    release.send(()).expect("release the parked CAS");
    let outcome = bounded_gate_wait(
        RECOVERY_GATE_WAIT_BOUND,
        "i3 fenced publication completion",
        || format!("counts={:?}", rig.store.counts()),
        parked,
    )
    .await
    .expect("the fenced request is definitively rejected");
    assert_eq!(outcome, ReconcileOutcome::Rejected);
    assert_eq!(rig.store.counts().1, 1, "exactly one forwarded loser CAS");
    assert_eq!(
        rig.fixture.root_get(&pointer_path).body,
        takeover_bytes,
        "the parked loser never overwrites the takeover"
    );
    assert_eq!(rig.fixture.root_etag(&pointer_path), takeover_etag);

    // The successor publishes the only winner for this base.
    let winner = rig
        .prepare_text(RemoteBaseGeneration::Empty, "beta", "beta")
        .await;
    let winner_manifest_key = rig.layout().full(
        &rig.relative(
            &manifest_key(
                shard,
                generation(winner.candidate().generation()),
                winner.candidate().manifest(),
            )
            .unwrap(),
        ),
    );
    let loser_manifest_key = rig.layout().full(
        &rig.relative(
            &manifest_key(
                shard,
                generation(loser.candidate().generation()),
                loser.candidate().manifest(),
            )
            .unwrap(),
        ),
    );
    assert_ne!(
        winner_manifest_key, loser_manifest_key,
        "the two real candidates are distinct immutable objects"
    );
    let pointer = rig.pointer();
    let winner_attempt = rig.attempt(
        pointer.revision().get(),
        RemoteBaseGeneration::Empty,
        &winner,
        0xb1,
        2,
    );
    let caller_b = rig.caller(1, 2);
    let winner_store = Arc::new(GuardedStore::new(rig.fixture.authority_store(0)));
    assert_eq!(
        successor
            .publish_generation(
                &caller_b,
                winner_attempt,
                &verifier,
                Arc::clone(&winner_store)
            )
            .await
            .unwrap(),
        ReconcileOutcome::CommittedCurrent
    );
    assert_eq!(winner_store.counts().1, 1, "one winner CAS");
    assert_eq!(
        rig.fixture.root_get(&loser_manifest_key).body,
        loser_manifest,
        "the loser's immutable data is unchanged"
    );
    let committed = rig.pointer().committed().expect("winning generation");
    let committed_reader = rig.open_reader(&remote_of(committed)).await;
    assert_match_all(&rig, &committed_reader, &["beta"]);
    assert_term_hits(&rig, &committed_reader, "beta", &["beta"]);
    assert_term_hits(&rig, &committed_reader, "alpha", &[]);
    rig.coord = successor;
    rig.finish().await;

    // Ordering two: a competing publication at the same base wins while the
    // old exact-token request is parked; the old request conflicts and never
    // submits a second CAS with a refreshed token.
    let mut rig = integrated_real_rig("i-real-r3b").await;
    let pointer_path = rig.pointer_path();
    let loser = rig
        .prepare_text(RemoteBaseGeneration::Empty, "alpha", "alpha")
        .await;
    let loser_manifest = rig.manifest_bytes(loser.candidate());
    let winner = rig
        .prepare_text(RemoteBaseGeneration::Empty, "beta", "beta")
        .await;
    let loser_attempt = rig.attempt(2, RemoteBaseGeneration::Empty, &loser, 0xa1, 1);
    let winner_attempt = rig.attempt(2, RemoteBaseGeneration::Empty, &winner, 0xb1, 1);
    let winner_intent = rig.intent(&winner_attempt, 1, 1, 1);
    let caller_a = rig.caller(1, 1);
    let verifier = rig.verifier.clone();
    let (arrived, release) = rig.store.arm_pre_cas();
    let mut parked = Box::pin(rig.coord.publish_generation(
        &caller_a,
        loser_attempt,
        &verifier,
        Arc::clone(&rig.store),
    ));
    {
        let arrival_stage = "pre-CAS boundary arrival";
        let arrival = bounded_gate_wait(
            RECOVERY_GATE_WAIT_BOUND,
            arrival_stage,
            || format!("counts={:?}", rig.store.counts()),
            async {
                tokio::select! {
                    result = &mut parked => Err(format!(
                        "completed before the CAS boundary: {result:?}"
                    )),
                    arrived = arrived => arrived
                        .map_err(|_| "pre-CAS arrival sender lost".to_owned()),
                }
            },
        )
        .await;
        if let Err(message) = arrival {
            panic!(
                "{message}: stage={arrival_stage} counts={:?}",
                rig.store.counts()
            );
        }
    }

    revoke_leader(&mut rig.cluster).await;
    let mut successor = acquire(&mut rig.cluster, 3).await;
    let winner_store = Arc::new(GuardedStore::new(rig.fixture.authority_store(0)));
    assert_eq!(
        successor
            .publish_generation(
                &caller_a,
                winner_attempt,
                &verifier,
                Arc::clone(&winner_store)
            )
            .await
            .unwrap(),
        ReconcileOutcome::CommittedCurrent
    );
    let winner_bytes = rig.fixture.root_get(&pointer_path).body;
    rig.store.reset();
    release.send(()).expect("release the parked CAS");
    let outcome = bounded_gate_wait(
        RECOVERY_GATE_WAIT_BOUND,
        "i3 losing publication completion",
        || format!("counts={:?}", rig.store.counts()),
        parked,
    )
    .await
    .expect("the losing candidate never confirms");
    assert_eq!(
        outcome,
        ReconcileOutcome::Conflict {
            winner: winner_intent.committed().unwrap()
        }
    );
    assert_eq!(
        rig.store.counts().1,
        1,
        "the loser submits no second CAS with a refreshed token"
    );
    assert_eq!(
        rig.fixture.root_get(&pointer_path).body,
        winner_bytes,
        "the winner is unchanged"
    );
    assert_eq!(
        rig.fixture
            .root_get(&prepared_manifest_path(&rig, &loser))
            .body,
        loser_manifest,
        "the loser's immutable data is unchanged"
    );
    let committed = rig.pointer().committed().expect("winning generation");
    let committed_reader = rig.open_reader(&remote_of(committed)).await;
    assert_match_all(&rig, &committed_reader, &["beta"]);
    assert_term_hits(&rig, &committed_reader, "beta", &["beta"]);
    assert_term_hits(&rig, &committed_reader, "alpha", &[]);
    rig.coord = successor;
    rig.finish().await;
}

fn prepared_manifest_path(rig: &RealRig, candidate: &PreparedGeneration) -> String {
    let key = manifest_key(
        rig.shard(),
        generation(candidate.candidate().generation()),
        candidate.candidate().manifest(),
    )
    .unwrap();
    rig.layout().full(&rig.relative(&key))
}

// ---------------------------------------------------------------------------
// I4/R4 — ambiguous submissions confirm only through exact intent/history.
// ---------------------------------------------------------------------------

#[tokio::test]
#[ignore = "requires owned three-member etcd and pinned RustFS; run tests/distributed/run-publication.sh"]
async fn publication_i_real_r04_ambiguous_submission_reconciles_exact_history() {
    let mut rig = integrated_real_rig("i-real-r4a").await;
    let shard = rig.shard();
    let pointer_path = rig.pointer_path();
    let history_path = rig.history_path(1);
    let initial_etag = rig
        .fixture
        .root_etag(&pointer_path)
        .expect("initial pointer ETag");

    // The first CAS applies but both its acknowledgment and the single
    // post-CAS proof read fail, so the publisher cannot resolve the outcome.
    let first = rig
        .prepare_text(RemoteBaseGeneration::Empty, "alpha", "alpha")
        .await;
    let first_attempt = rig.attempt(2, RemoteBaseGeneration::Empty, &first, 0xa1, 1);
    let first_intent = rig.intent(&first_attempt, 1, 1, 1);
    rig.store
        .uncertain_cas_applied
        .store(true, Ordering::SeqCst);
    rig.store.fail_read_after_cas.store(true, Ordering::SeqCst);
    let caller = rig.caller(1, 1);
    assert!(
        matches!(
            rig.publish(&caller, first_attempt.clone()).await,
            Err(PublishError::OutcomeUnknown)
        ),
        "a lost acknowledgment plus a failed proof read leaves the applied outcome unknown"
    );
    assert_eq!(
        rig.store.counts().1,
        1,
        "exactly one forwarded CAS carries the ambiguous submission"
    );

    // Independent root proof: the exact QINT and generation-one QPUB exist, the
    // pointer token changed, and no predecessor history exists yet. The applied
    // attempt itself is deliberately not treated as resolved.
    let first_intent_bytes = rig.fixture.root_get(&rig.intent_path(&first_intent)).body;
    assert_eq!(
        first_intent_bytes,
        first_intent.encode().expect("canonical intent bytes")
    );
    let expected_first = committed_owner_qpub(
        shard,
        3,
        1,
        1,
        1,
        1,
        &rig.manifest_bytes(first.candidate()),
        *first_intent.publication_id().as_bytes(),
        &first_intent_bytes,
    );
    let committed_first = rig.fixture.root_get(&pointer_path);
    assert_eq!(
        committed_first.body, expected_first,
        "the applied generation is the exact QPUB"
    );
    let first_etag = committed_first.etag().expect("first committed ETag");
    assert_ne!(
        first_etag, initial_etag,
        "the ambiguous submission changed the pointer token"
    );
    assert_ne!(
        rig.fixture.root_get(&history_path).status,
        200,
        "generation one writes no predecessor history"
    );

    // The unknown outcome drops the local Coordinator session, so a successor
    // is elected and publishes generation two from the exact first base.
    let successor = rig.acquire(2).await;
    rig.coord = successor;
    let second = rig
        .prepare_text(
            RemoteBaseGeneration::Committed(first.candidate().clone()),
            "beta",
            "beta",
        )
        .await;
    let second_attempt = rig.attempt(
        3,
        RemoteBaseGeneration::Committed(first.candidate().clone()),
        &second,
        0xa2,
        1,
    );
    let second_intent = rig.intent(&second_attempt, 1, 1, 1);
    assert_eq!(
        rig.publish(&caller, second_attempt.clone()).await.unwrap(),
        ReconcileOutcome::CommittedCurrent,
        "the successor publishes the exact successor generation"
    );
    assert_eq!(rig.store.counts().1, 2, "one CAS per generation");
    let second_intent_bytes = rig.fixture.root_get(&rig.intent_path(&second_intent)).body;
    assert_eq!(
        second_intent_bytes,
        second_intent.encode().expect("canonical intent bytes")
    );
    let expected_second = committed_owner_qpub(
        shard,
        4,
        1,
        1,
        1,
        2,
        &rig.manifest_bytes(second.candidate()),
        *second_intent.publication_id().as_bytes(),
        &second_intent_bytes,
    );
    let committed_second = rig.fixture.root_get(&pointer_path);
    assert_eq!(
        committed_second.body, expected_second,
        "the successor generation is the exact QPUB"
    );
    let second_etag = committed_second.etag().expect("second committed ETag");
    assert_ne!(
        second_etag, first_etag,
        "the second publication changed the pointer ETag again"
    );
    let history = PublicationHistory::new(shard, first_intent.committed().unwrap()).unwrap();
    let history_bytes = history.encode().expect("canonical history bytes");
    assert_eq!(
        rig.fixture.root_get(&history_path).body,
        history_bytes,
        "the exact predecessor QHIS is preserved"
    );
    assert_eq!(
        rig.pointer().committed(),
        Some(second_intent.committed().unwrap()),
        "exactly one committed winner exists"
    );

    // Both committed generations stay readable and expose their exact document
    // sets; the successor generation never leaks an absent term.
    let old_reader = rig
        .open_reader(&remote_of(first_intent.committed().unwrap()))
        .await;
    assert_match_all(&rig, &old_reader, &["alpha"]);
    assert_term_hits(&rig, &old_reader, "alpha", &["alpha"]);
    assert_term_hits(&rig, &old_reader, "beta", &[]);
    let fresh_reader = rig
        .open_reader(&remote_of(second_intent.committed().unwrap()))
        .await;
    assert_match_all(&rig, &fresh_reader, &["alpha", "beta"]);
    assert_term_hits(&rig, &fresh_reader, "alpha", &["alpha"]);
    assert_term_hits(&rig, &fresh_reader, "beta", &["beta"]);
    assert_term_hits(&rig, &fresh_reader, "gamma", &[]);

    // Only now is the original applied attempt resolved, and only through its
    // exact persisted intent and the exact generation-one history record.
    let bytes_before = rig.fixture.root_get(&pointer_path).body;
    let etag_before = rig.fixture.root_etag(&pointer_path);
    let image_before = rig.etcd_image().await;
    let counts_before = rig.store.counts();
    assert_eq!(
        rig.coord
            .reconcile_publication(&caller, &first_intent, rig.store.as_ref())
            .await
            .unwrap(),
        ReconcileOutcome::CommittedHistorical,
        "the delayed historical proof resolves the unknown applied attempt"
    );
    assert_eq!(
        rig.store.counts(),
        counts_before,
        "reconciliation never CASes"
    );
    assert_eq!(rig.fixture.root_get(&pointer_path).body, bytes_before);
    assert_eq!(rig.fixture.root_etag(&pointer_path), etag_before);
    assert_eq!(rig.fixture.root_get(&history_path).body, history_bytes);
    assert_eq!(
        rig.fixture.root_get(&rig.intent_path(&first_intent)).body,
        first_intent_bytes
    );
    assert_eq!(
        rig.fixture.root_get(&rig.intent_path(&second_intent)).body,
        second_intent_bytes
    );
    assert_eq!(
        rig.etcd_image().await,
        image_before,
        "reconciliation writes no etcd"
    );

    // A wrong-owner caller is never authorized, even with the exact QINT.
    let foreign = rig.caller(2, 1);
    assert!(matches!(
        rig.coord
            .reconcile_publication(&foreign, &first_intent, rig.store.as_ref())
            .await,
        Err(PublishError::NotAuthorized(_))
    ));
    let other_incarnation = rig.caller(1, 2);
    assert!(matches!(
        rig.coord
            .reconcile_publication(&other_incarnation, &first_intent, rig.store.as_ref())
            .await,
        Err(PublishError::NotAuthorized(_))
    ));
    assert_eq!(rig.fixture.root_get(&pointer_path).body, bytes_before);

    // Missing required history is a typed error, never a false confirmation.
    assert_eq!(rig.fixture.root_delete(&history_path).status, 204);
    assert!(matches!(
        rig.coord
            .reconcile_publication(&caller, &first_intent, rig.store.as_ref())
            .await,
        Err(PublishError::Metadata(MetadataError::MissingMetadata))
    ));
    assert_eq!(rig.fixture.root_get(&pointer_path).body, bytes_before);

    // Corrupt required history is also a typed error.
    let mut corrupt = history_bytes.clone();
    let middle = corrupt.len() / 2;
    corrupt[middle] ^= 0xff;
    assert_eq!(rig.fixture.root_put(&history_path, &corrupt).status, 200);
    let corrupt_outcome = rig
        .coord
        .reconcile_publication(&caller, &first_intent, rig.store.as_ref())
        .await;
    assert!(
        matches!(
            corrupt_outcome,
            Err(PublishError::Metadata(
                MetadataError::CorruptRecord | MetadataError::InvalidInput
            ))
        ),
        "corrupt history is a typed metadata error, got {corrupt_outcome:?}"
    );
    assert_eq!(rig.fixture.root_get(&pointer_path).body, bytes_before);
    rig.finish().await;

    // A submission that never applied stays unknown: no false confirmation,
    // no committed generation and an unchanged pointer.
    let mut rig = integrated_real_rig("i-real-r4b").await;
    let pointer_path = rig.pointer_path();
    let prepared = rig
        .prepare_text(RemoteBaseGeneration::Empty, "alpha", "alpha")
        .await;
    let attempt = rig.attempt(2, RemoteBaseGeneration::Empty, &prepared, 0xa1, 1);
    let intent = rig.intent(&attempt, 1, 1, 1);
    let before = rig.fixture.root_get(&pointer_path).body;
    let etag_before = rig.fixture.root_etag(&pointer_path);
    rig.store
        .uncertain_cas_not_applied
        .store(true, Ordering::SeqCst);
    let caller = rig.caller(1, 1);
    assert_eq!(
        rig.publish(&caller, attempt).await.unwrap(),
        ReconcileOutcome::OutcomeUnknown,
        "a nonapplied submission is never a false confirmation"
    );
    assert_eq!(rig.store.counts().1, 1);
    assert_eq!(rig.fixture.root_get(&pointer_path).body, before);
    assert_eq!(rig.fixture.root_etag(&pointer_path), etag_before);
    assert_eq!(
        rig.fixture.root_get(&rig.intent_path(&intent)).status,
        200,
        "the immutable intent exists but proves no commitment"
    );
    assert_eq!(
        rig.pointer().committed(),
        None,
        "the pointer never commits the ambiguous candidate"
    );
    assert_eq!(
        rig.coord
            .reconcile_publication(&caller, &intent, rig.store.as_ref())
            .await
            .unwrap(),
        ReconcileOutcome::OutcomeUnknown
    );
    assert_eq!(rig.fixture.root_get(&pointer_path).body, before);
    rig.finish().await;
}

// ---------------------------------------------------------------------------
// I5/R5 — Coordinator failover preserves durable operation identity and never
// advances recovery generation by itself.
// ---------------------------------------------------------------------------

#[tokio::test]
#[ignore = "requires owned three-member etcd and pinned RustFS; run tests/distributed/run-publication.sh"]
async fn publication_i_real_r05_failover_resumes_exact_recovery_operation() {
    let mut rig = integrated_real_rig("i-real-r5").await;
    let shard = rig.shard();
    let pointer_path = rig.pointer_path();

    // A committed generation exists before the recovery operations.
    let alpha = rig
        .prepare_text(RemoteBaseGeneration::Empty, "alpha", "alpha")
        .await;
    let attempt = rig.attempt(2, RemoteBaseGeneration::Empty, &alpha, 0xa1, 1);
    let caller = rig.caller(1, 1);
    assert_eq!(
        rig.publish(&caller, attempt).await.unwrap(),
        ReconcileOutcome::CommittedCurrent
    );
    let committed = rig.pointer().committed().expect("committed generation");

    // First recovery completes generation two with a lost Begin acknowledgment.
    rig.store
        .uncertain_cas_applied
        .store(true, Ordering::SeqCst);
    let first_operation = RecoveryOperationId::from_source(recovery(1)).unwrap();
    assert_eq!(
        rig.recover(first_operation).await.unwrap(),
        crate::control::RecoveryOutcome::Reopened
    );
    assert_eq!(rig.pointer().recovery_generation(), recovery(2));
    assert_eq!(rig.pointer().state(), PointerState::Normal);
    assert_eq!(rig.pointer().committed(), Some(committed));

    // The second Begin is interrupted before it applies.
    let second_operation = RecoveryOperationId::from_source(recovery(2)).unwrap();
    rig.store
        .uncertain_cas_not_applied
        .store(true, Ordering::SeqCst);
    assert_eq!(
        rig.recover(second_operation).await.unwrap_err(),
        ControlError::AmbiguousWrite
    );
    let closed_gate = rig.gate().await;
    assert_eq!(closed_gate.phase, crate::catalog::codec::PHASE_FENCING);
    assert_eq!(closed_gate.effective_generation, 2);
    assert_eq!(closed_gate.operation(), Some(*second_operation.as_bytes()));
    let closed_allocation = rig.allocation().await;
    assert_eq!(closed_allocation.recovery_generation, 2);
    assert!(closed_allocation.is_empty());
    let closed_pointer = rig.pointer();
    assert_eq!(closed_pointer.recovery_generation(), recovery(2));
    assert_eq!(closed_pointer.state(), PointerState::Normal);
    assert_eq!(closed_pointer.committed(), Some(committed));
    let closed_revision = closed_pointer.revision().get();
    let closed_bytes = rig.fixture.root_get(&pointer_path).body;
    let closed_etag = rig.fixture.root_etag(&pointer_path);

    // Losing leadership and electing a successor alone changes neither the
    // pointer nor the durable operation identity.
    let image_before = rig.etcd_image().await;
    let mut successor = acquire(&mut rig.cluster, 3).await;
    assert_eq!(rig.fixture.root_get(&pointer_path).body, closed_bytes);
    assert_eq!(rig.fixture.root_etag(&pointer_path), closed_etag);
    let image_after = rig.etcd_image().await;
    assert_eq!(
        image_after.get(&recovery_key(rig.index, 0)),
        image_before.get(&recovery_key(rig.index, 0)),
        "failover preserves the durable recovery gate"
    );
    assert_eq!(
        image_after.get(&grant_key(rig.index, 0)),
        image_before.get(&grant_key(rig.index, 0)),
        "failover preserves the durable allocation"
    );
    for key in changed_etcd_keys(&image_before, &image_after) {
        assert!(
            key.starts_with(b"/quervant/v1/control/"),
            "failover changed only control-plane records, saw {}",
            String::from_utf8_lossy(&key)
        );
    }
    let gate_after_failover = rig.gate().await;
    assert_eq!(gate_after_failover, closed_gate);
    assert_eq!(
        successor
            .allocate_writer_grant(shard, rig.store.as_ref())
            .await
            .unwrap_err(),
        ControlError::InvalidAuthority,
        "the closed gate rejects a successor's ordinary grant"
    );

    // The successor resumes the same durable operation exactly once.
    rig.store.reset();
    rig.coord = successor;
    assert_eq!(
        rig.recover(second_operation).await.unwrap(),
        crate::control::RecoveryOutcome::Reopened
    );
    let final_pointer = rig.pointer();
    assert_eq!(final_pointer.recovery_generation(), recovery(3));
    assert_eq!(final_pointer.recovery_operation(), Some(second_operation));
    assert_eq!(final_pointer.state(), PointerState::Normal);
    assert_eq!(final_pointer.owner(), None);
    assert_eq!(final_pointer.committed(), Some(committed));
    assert_eq!(
        final_pointer.revision().get(),
        closed_revision + 2,
        "one Begin and one Finish advance exactly twice"
    );
    let final_gate = rig.gate().await;
    assert_eq!(final_gate.phase, crate::catalog::codec::PHASE_NORMAL);
    assert_eq!(final_gate.effective_generation, 3);
    assert_eq!(final_gate.operation(), Some(*second_operation.as_bytes()));
    let final_allocation = rig.allocation().await;
    assert_eq!(final_allocation.recovery_generation, 3);
    assert!(final_allocation.is_empty());

    // The committed document set is unchanged across the whole failover.
    let reader = rig.open_reader(&remote_of(committed)).await;
    assert_match_all(&rig, &reader, &["alpha"]);
    assert_term_hits(&rig, &reader, "alpha", &["alpha"]);
    assert_term_hits(&rig, &reader, "beta", &[]);
    rig.finish().await;
}

// ---------------------------------------------------------------------------
// I6/R6 — the recovery barrier fences both publication serialization orders,
// preserves the committed winner and reopens only through exact reconciliation.
// ---------------------------------------------------------------------------

#[tokio::test]
#[ignore = "requires owned three-member etcd and pinned RustFS; run tests/distributed/run-publication.sh"]
async fn publication_i_real_r06_barrier_fences_both_orders_and_reopens_exactly() {
    // Ordering one: the publication CAS serializes before the Begin barrier.
    let mut rig = integrated_real_rig("i-real-r6a").await;
    let shard = rig.shard();
    let pointer_path = rig.pointer_path();
    let operation = RecoveryOperationId::from_source(recovery(1)).unwrap();
    let prepared = rig
        .prepare_text(RemoteBaseGeneration::Empty, "alpha", "alpha")
        .await;
    let attempt = rig.attempt(2, RemoteBaseGeneration::Empty, &prepared, 0xa1, 1);
    let caller = rig.caller(1, 1);
    let verifier = rig.verifier.clone();
    let rejected_candidate = rig
        .prepare_text(RemoteBaseGeneration::Empty, "gamma", "gamma")
        .await;
    let rejected_attempt =
        rig.attempt(2, RemoteBaseGeneration::Empty, &rejected_candidate, 0xcf, 1);

    let (publication_arrived, publication_release) = rig.store.arm_pre_cas();
    let mut parked_publication =
        Box::pin(
            rig.coord
                .publish_generation(&caller, attempt, &verifier, Arc::clone(&rig.store)),
        );
    {
        let arrival_stage = "publication pre-CAS arrival";
        let arrival = bounded_gate_wait(
            RECOVERY_GATE_WAIT_BOUND,
            arrival_stage,
            || format!("counts={:?}", rig.store.counts()),
            async {
                tokio::select! {
                    result = &mut parked_publication => Err(format!(
                        "publication completed before its CAS: {result:?}"
                    )),
                    arrived = publication_arrived => arrived
                        .map_err(|_| "publication pre-CAS arrival sender lost".to_owned()),
                }
            },
        )
        .await;
        if let Err(message) = arrival {
            panic!(
                "{message}: stage={arrival_stage} counts={:?}",
                rig.store.counts()
            );
        }
    }

    let mut successor = acquire(&mut rig.cluster, 2).await;
    let (begin_arrived, begin_release) = rig.store.arm_pre_cas();
    let authorization = RealRig::authority();
    let mut recovery_run = Box::pin(successor.recover_generation(
        &authorization,
        shard,
        operation,
        &verifier,
        Arc::clone(&rig.store),
    ));
    {
        let arrival_stage = "recovery Begin pre-CAS arrival";
        let arrival = bounded_gate_wait(
            RECOVERY_GATE_WAIT_BOUND,
            arrival_stage,
            || format!("counts={:?}", rig.store.counts()),
            async {
                tokio::select! {
                    result = &mut recovery_run => Err(format!(
                        "recovery completed before Begin: {result:?}"
                    )),
                    arrived = begin_arrived => arrived
                        .map_err(|_| "Begin pre-CAS arrival sender lost".to_owned()),
                }
            },
        )
        .await;
        if let Err(message) = arrival {
            panic!(
                "{message}: stage={arrival_stage} counts={:?}",
                rig.store.counts()
            );
        }
    }
    let closed = rig
        .cluster
        .root()
        .snapshot(b"/quervant/v1/")
        .await
        .records
        .get(&recovery_key(rig.index, 0))
        .map(|record| crate::catalog::codec::RecoveryControl::decode(&record.value).unwrap())
        .expect("durable FENCING gate");
    assert_eq!(closed.phase, crate::catalog::codec::PHASE_FENCING);
    assert_eq!(closed.operation(), Some(*operation.as_bytes()));

    // The already-admitted publication applies before the stale Begin CAS.
    publication_release
        .send(())
        .expect("release publication CAS");
    let publication_outcome = bounded_gate_wait(
        RECOVERY_GATE_WAIT_BOUND,
        "i6 publication completion after release",
        || format!("counts={:?}", rig.store.counts()),
        parked_publication,
    )
    .await
    .expect("publication outcome");
    assert_eq!(publication_outcome, ReconcileOutcome::CommittedCurrent);
    begin_release.send(()).expect("release Begin CAS");
    let recovery_outcome = bounded_gate_wait(
        RECOVERY_GATE_WAIT_BOUND,
        "i6 Begin recovery completion after release",
        || format!("counts={:?}", rig.store.counts()),
        recovery_run,
    )
    .await;
    assert_eq!(recovery_outcome.unwrap_err(), ControlError::Conflict);
    let winner = rig.pointer().committed().expect("winning descriptor");
    assert_eq!(winner.generation().get(), 1);
    rig.coord = successor;

    // Every ordinary admission is closed while the barrier is durable.
    let pointer_before = rig.fixture.root_get(&pointer_path).body;
    let etag_before = rig.fixture.root_etag(&pointer_path);
    let image_before = rig.etcd_image().await;
    rig.store.reset();
    assert_eq!(
        rig.coord
            .allocate_writer_grant(shard, rig.store.as_ref())
            .await
            .unwrap_err(),
        ControlError::InvalidAuthority
    );
    assert_eq!(
        rig.coord
            .install_owner(
                shard,
                GrantId::from_parts(recovery(1), epoch(1)),
                rig.store.as_ref()
            )
            .await
            .unwrap_err(),
        ControlError::InvalidAuthority
    );
    assert_not_admitted(
        rig.publish(&caller, rejected_attempt).await,
        AdmissionFailure::Gate,
    );
    assert_eq!(rig.store.counts(), (0, 0, 0), "closed gates never submit");
    assert_eq!(rig.fixture.root_get(&pointer_path).body, pointer_before);
    assert_eq!(rig.fixture.root_etag(&pointer_path), etag_before);
    assert_eq!(rig.etcd_image().await, image_before);

    // A lost Begin acknowledgment is recovered into exactly one reopen, which
    // preserves the post-barrier committed winner and resets allocation.
    rig.store
        .uncertain_cas_applied
        .store(true, Ordering::SeqCst);
    assert_eq!(
        rig.recover(operation).await.unwrap(),
        crate::control::RecoveryOutcome::Reopened
    );
    let reopened = rig.pointer();
    assert_eq!(reopened.state(), PointerState::Normal);
    assert_eq!(reopened.recovery_generation(), recovery(2));
    assert_eq!(reopened.recovery_operation(), Some(operation));
    assert_eq!(reopened.owner(), None);
    assert_eq!(reopened.committed(), Some(winner));
    let gate = rig.gate().await;
    assert_eq!(gate.phase, crate::catalog::codec::PHASE_NORMAL);
    assert_eq!(gate.effective_generation, 2);
    let allocation = rig.allocation().await;
    assert_eq!(allocation.recovery_generation, 2);
    assert!(
        allocation.is_empty(),
        "reopen resets allocation exactly once"
    );

    // A high-epoch grant from the old generation is stale.
    let fresh = rig
        .coord
        .allocate_writer_grant(shard, rig.store.as_ref())
        .await
        .expect("generation-two grant");
    assert_eq!(fresh.recovery_generation(), recovery(2));
    assert_eq!(fresh.epoch().get(), 1);
    assert_eq!(
        rig.coord
            .install_owner(
                shard,
                GrantId::from_parts(recovery(1), epoch(2)),
                rig.store.as_ref(),
            )
            .await
            .unwrap_err(),
        ControlError::StaleAssignment,
        "a stale high-epoch grant is never installed"
    );
    rig.coord
        .install_owner(shard, fresh.grant_id(), rig.store.as_ref())
        .await
        .expect("valid generation-two installation");

    // A valid generation-two publication is the checked successor of the
    // preserved generation-one descriptor.
    let beta = rig
        .prepare_text(
            RemoteBaseGeneration::Committed(prepared.candidate().clone()),
            "beta",
            "beta",
        )
        .await;
    let pointer = rig.pointer();
    let beta_attempt = PublishAttempt::new(
        shard,
        recovery(2),
        fresh.grant_id(),
        pointer.revision(),
        RemoteBaseGeneration::Committed(prepared.candidate().clone()),
        beta.candidate().clone(),
        publication(0xb1),
    )
    .unwrap();
    assert_eq!(
        rig.publish(&caller, beta_attempt).await.unwrap(),
        ReconcileOutcome::CommittedCurrent
    );
    let committed = rig.pointer().committed().expect("generation two");
    assert_eq!(committed.generation().get(), 2);
    let reader = rig.open_reader(&remote_of(committed)).await;
    assert_match_all(&rig, &reader, &["alpha", "beta"]);
    assert_term_hits(&rig, &reader, "alpha", &["alpha"]);
    assert_term_hits(&rig, &reader, "beta", &["beta"]);
    assert_term_hits(&rig, &reader, "gamma", &[]);
    rig.finish().await;

    // Ordering two: the Begin barrier applies before the parked publication
    // CAS. The barrier must preserve the pre-barrier committed descriptor and
    // the late publication must never confirm.
    let mut rig = integrated_real_rig("i-real-r6b").await;
    let shard = rig.shard();
    let pointer_path = rig.pointer_path();
    let operation = RecoveryOperationId::from_source(recovery(1)).unwrap();
    let alpha = rig
        .prepare_text(RemoteBaseGeneration::Empty, "alpha", "alpha")
        .await;
    let alpha_attempt = rig.attempt(2, RemoteBaseGeneration::Empty, &alpha, 0xa1, 1);
    let caller = rig.caller(1, 1);
    assert_eq!(
        rig.publish(&caller, alpha_attempt).await.unwrap(),
        ReconcileOutcome::CommittedCurrent
    );
    let preserved = rig.pointer().committed().expect("pre-barrier generation");
    let beta = rig
        .prepare_text(
            RemoteBaseGeneration::Committed(alpha.candidate().clone()),
            "beta",
            "beta",
        )
        .await;
    let pointer_before = rig.pointer();
    let beta_attempt = rig.attempt(
        pointer_before.revision().get(),
        RemoteBaseGeneration::Committed(alpha.candidate().clone()),
        &beta,
        0xb1,
        1,
    );
    let verifier = rig.verifier.clone();
    let (publication_arrived, publication_release) = rig.store.arm_pre_cas();
    let mut parked_publication = Box::pin(rig.coord.publish_generation(
        &caller,
        beta_attempt,
        &verifier,
        Arc::clone(&rig.store),
    ));
    {
        let arrival_stage = "publication pre-CAS arrival";
        let arrival = bounded_gate_wait(
            RECOVERY_GATE_WAIT_BOUND,
            arrival_stage,
            || format!("counts={:?}", rig.store.counts()),
            async {
                tokio::select! {
                    result = &mut parked_publication => Err(format!(
                        "publication completed before its CAS: {result:?}"
                    )),
                    arrived = publication_arrived => arrived
                        .map_err(|_| "publication pre-CAS arrival sender lost".to_owned()),
                }
            },
        )
        .await;
        if let Err(message) = arrival {
            panic!(
                "{message}: stage={arrival_stage} counts={:?}",
                rig.store.counts()
            );
        }
    }

    let mut successor = acquire(&mut rig.cluster, 3).await;
    let authorization = RealRig::authority();
    assert_eq!(
        successor
            .recover_generation(
                &authorization,
                shard,
                operation,
                &verifier,
                Arc::clone(&rig.store),
            )
            .await
            .unwrap(),
        crate::control::RecoveryOutcome::Reopened
    );
    let barrier_bytes = rig.fixture.root_get(&pointer_path).body;
    let barrier_etag = rig.fixture.root_etag(&pointer_path);
    let barrier_pointer =
        PublicationPointer::decode(&barrier_bytes, shard).expect("canonical barrier pointer");
    assert_eq!(barrier_pointer.state(), PointerState::Normal);
    assert_eq!(barrier_pointer.recovery_generation(), recovery(2));
    assert_eq!(barrier_pointer.owner(), None);
    assert_eq!(
        barrier_pointer.committed(),
        Some(preserved),
        "the barrier preserves the pre-barrier committed generation"
    );
    let barrier_image = rig.cluster.root().snapshot(b"/quervant/v1/").await.records;
    let barrier_gate = crate::catalog::codec::RecoveryControl::decode(
        &barrier_image
            .get(&recovery_key(rig.index, 0))
            .expect("durable reopened gate")
            .value,
    )
    .expect("valid reopened gate");
    assert_eq!(barrier_gate.phase, crate::catalog::codec::PHASE_NORMAL);
    assert_eq!(barrier_gate.effective_generation, 2);
    let barrier_allocation = crate::catalog::codec::GrantAllocation::decode(
        &barrier_image
            .get(&grant_key(rig.index, 0))
            .expect("durable reopened allocation")
            .value,
    )
    .expect("valid reopened allocation");
    assert_eq!(barrier_allocation.recovery_generation, 2);

    rig.store.reset();
    publication_release.send(()).expect("release the late CAS");
    let outcome = bounded_gate_wait(
        RECOVERY_GATE_WAIT_BOUND,
        "i6b late publication completion",
        || format!("counts={:?}", rig.store.counts()),
        parked_publication,
    )
    .await
    .expect("the late publication never confirms");
    assert_eq!(outcome, ReconcileOutcome::Rejected);
    assert_eq!(rig.store.counts().1, 1, "the late publication submits once");
    assert_eq!(
        rig.fixture.root_get(&pointer_path).body,
        barrier_bytes,
        "the late publication never overwrites the barrier result"
    );
    assert_eq!(rig.fixture.root_etag(&pointer_path), barrier_etag);
    assert_eq!(rig.pointer().committed(), Some(preserved));
    let reader = rig.open_reader(&remote_of(preserved)).await;
    assert_match_all(&rig, &reader, &["alpha"]);
    assert_term_hits(&rig, &reader, "alpha", &["alpha"]);
    assert_term_hits(&rig, &reader, "beta", &[]);
    rig.coord = successor;
    rig.finish().await;
}

#[path = "publication_service_real.rs"]
mod publication_service_real;

#[tokio::test(start_paused = true)]
async fn recovery_stage_gate_normal_loss_and_expiry_are_typed() {
    let (arrived_tx, arrived_rx) = tokio::sync::oneshot::channel();
    let (release_tx, release_rx) = tokio::sync::oneshot::channel();
    let mut waiter = tokio::spawn(await_recovery_gate(
        arrived_tx,
        release_rx,
        Duration::from_secs(60),
    ));
    match try_bounded_gate_wait(
        RECOVERY_GATE_WAIT_BOUND,
        "native stage-gate normal arrival",
        || "fault=None case=normal arrival".to_owned(),
        arrived_rx,
    )
    .await
    {
        Ok(arrived) => arrived.expect("arrival"),
        Err(error) => {
            abort_and_reap_gate_task(&mut waiter, "native normal gate owner", || {
                "fault=None case=normal arrival".to_owned()
            })
            .await;
            panic!("{error}");
        }
    }
    release_tx.send(()).expect("release");
    let outcome = match try_bounded_gate_wait(
        RECOVERY_GATE_WAIT_BOUND,
        "native stage-gate normal completion",
        || "fault=None case=normal completion".to_owned(),
        &mut waiter,
    )
    .await
    {
        Ok(joined) => joined.unwrap(),
        Err(error) => {
            abort_and_reap_gate_task(&mut waiter, "native normal gate completion owner", || {
                "fault=None case=normal completion".to_owned()
            })
            .await;
            panic!("{error}");
        }
    };
    assert_eq!(outcome, Ok(()));

    let (arrived_tx, arrived_rx) = tokio::sync::oneshot::channel();
    let (release_tx, release_rx) = tokio::sync::oneshot::channel();
    let mut waiter = tokio::spawn(await_recovery_gate(
        arrived_tx,
        release_rx,
        Duration::from_secs(60),
    ));
    match try_bounded_gate_wait(
        RECOVERY_GATE_WAIT_BOUND,
        "native stage-gate sender-loss arrival",
        || "fault=SenderLost case=sender-loss arrival".to_owned(),
        arrived_rx,
    )
    .await
    {
        Ok(arrived) => arrived.expect("arrival"),
        Err(error) => {
            abort_and_reap_gate_task(&mut waiter, "native sender-loss gate owner", || {
                "fault=SenderLost case=sender-loss arrival".to_owned()
            })
            .await;
            panic!("{error}");
        }
    }
    drop(release_tx);
    let outcome = match try_bounded_gate_wait(
        RECOVERY_GATE_WAIT_BOUND,
        "native stage-gate sender-loss completion",
        || "fault=SenderLost case=sender-loss completion".to_owned(),
        &mut waiter,
    )
    .await
    {
        Ok(joined) => joined.unwrap(),
        Err(error) => {
            abort_and_reap_gate_task(
                &mut waiter,
                "native sender-loss gate completion owner",
                || "fault=SenderLost case=sender-loss completion".to_owned(),
            )
            .await;
            panic!("{error}");
        }
    };
    assert_eq!(
        outcome,
        Err(quervant_distributed::catalog::kv::KvFailure::Unavailable)
    );

    let (arrived_tx, arrived_rx) = tokio::sync::oneshot::channel();
    let (_release_tx, release_rx) = tokio::sync::oneshot::channel();
    let mut waiter = tokio::spawn(await_recovery_gate(
        arrived_tx,
        release_rx,
        Duration::from_secs(60),
    ));
    match try_bounded_gate_wait(
        RECOVERY_GATE_WAIT_BOUND,
        "native stage-gate expiry arrival",
        || "fault=Expired case=expiry arrival".to_owned(),
        arrived_rx,
    )
    .await
    {
        Ok(arrived) => arrived.expect("arrival"),
        Err(error) => {
            abort_and_reap_gate_task(&mut waiter, "native expiry gate owner", || {
                "fault=Expired case=expiry arrival".to_owned()
            })
            .await;
            panic!("{error}");
        }
    }
    tokio::time::advance(Duration::from_secs(60)).await;
    let outcome = match try_bounded_gate_wait(
        RECOVERY_GATE_WAIT_BOUND,
        "native stage-gate expiry completion",
        || "fault=Expired case=expiry completion".to_owned(),
        &mut waiter,
    )
    .await
    {
        Ok(joined) => joined.unwrap(),
        Err(error) => {
            abort_and_reap_gate_task(&mut waiter, "native expiry gate completion owner", || {
                "fault=Expired case=expiry completion".to_owned()
            })
            .await;
            panic!("{error}");
        }
    };
    assert_eq!(
        outcome,
        Err(quervant_distributed::catalog::kv::KvFailure::Unavailable)
    );
}

#[tokio::test]
async fn recovery_stage_gate_withheld_arrival_and_completion_fail_bounded() {
    let (arrived_tx, arrived_rx) = tokio::sync::oneshot::channel::<()>();
    let mut owner = tokio::spawn(std::future::pending::<()>());
    let error = try_bounded_gate_wait(
        Duration::from_millis(50),
        "native withheld arrival",
        || "fault=None case=withheld-arrival".to_owned(),
        arrived_rx,
    )
    .await
    .expect_err("withheld arrival must time out at its stage");
    abort_and_reap_gate_task(&mut owner, "withheld arrival owner", || {
        "fault=None case=withheld-arrival".to_owned()
    })
    .await;
    assert!(
        error.contains("stage=native withheld arrival")
            && error.contains("fault=None case=withheld-arrival"),
        "{error}"
    );
    drop(arrived_tx);

    let (arrived_tx, arrived_rx) = tokio::sync::oneshot::channel();
    let (_release_tx, release_rx) = tokio::sync::oneshot::channel();
    let mut waiter = tokio::spawn(await_recovery_gate(
        arrived_tx,
        release_rx,
        Duration::from_secs(60),
    ));
    bounded_gate_wait(
        RECOVERY_GATE_WAIT_BOUND,
        "native withheld completion arrival",
        || "fault=None case=withheld-completion".to_owned(),
        arrived_rx,
    )
    .await
    .expect("gate arrival precedes completion");
    let error = try_bounded_gate_wait(
        Duration::from_millis(50),
        "native withheld completion",
        || "fault=None case=withheld-completion".to_owned(),
        &mut waiter,
    )
    .await
    .expect_err("withheld completion must time out at its stage");
    abort_and_reap_gate_task(&mut waiter, "withheld completion owner", || {
        "fault=None case=withheld-completion".to_owned()
    })
    .await;
    assert!(
        error.contains("stage=native withheld completion")
            && error.contains("fault=None case=withheld-completion"),
        "{error}"
    );
}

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
async fn g2_real_guarded_store_stage_gates_never_fall_through() {
    use quervant_objectstore::FakeObjectStore;

    let inner = FakeObjectStore::new(
        ObjectStoreCapabilities::IMMUTABLE_BASELINE.with_conditional_versioned_update(true),
    );
    let key = quervant_distributed::publication::pointer_key(logical_shard(index_id(), 0)).unwrap();
    inner.insert_raw(&key, b"base");
    let store = GuardedStore::new(inner);
    let limits = TransferLimits::new(512);
    let version = store
        .read_versioned(&key, &limits)
        .await
        .expect("base version")
        .version;
    let proposed = ContentDescriptor::of(b"proposed");

    // Pre-CAS sender loss and expiry: zero forwarded calls, unchanged raw state.
    for (case, sender_loss) in [("sender-loss", true), ("expiry", false)] {
        let (arrived, release) = store.arm_pre_cas();
        let mut future =
            Box::pin(store.compare_and_swap(&key, &version, &proposed, b"proposed", &limits));
        {
            let arrival_stage = format!("stage=g2-store pre-cas case={case} arrival");
            let arrival = bounded_gate_wait(
                RECOVERY_GATE_WAIT_BOUND,
                &arrival_stage,
                || {
                    format!(
                        "counts={:?} puts={} get_keys={}",
                        store.counts(),
                        store.puts(),
                        store.get_keys().len()
                    )
                },
                async {
                    tokio::select! {
                        result = &mut future => Err(format!(
                            "stage=g2-store pre-cas case={case} fell through before arrival: {result:?}"
                        )),
                        arrived = arrived => arrived
                            .map_err(|_| "pre-CAS arrival sender lost".to_owned()),
                    }
                },
            )
            .await;
            if let Err(message) = arrival {
                panic!(
                    "{message}: stage=g2-store pre-cas case={case} counts={:?} puts={}",
                    store.counts(),
                    store.puts()
                );
            }
        }
        assert_eq!(
            store.counts(),
            (0, 0, 0),
            "stage=g2-store pre-cas case={case} parked counts"
        );
        assert_eq!(
            store.puts(),
            0,
            "stage=g2-store pre-cas case={case} parked puts"
        );
        assert!(
            store.get_keys().is_empty(),
            "stage=g2-store pre-cas case={case} parked get_keys"
        );
        let parked_bytes = store
            .read_versioned(&key, &limits)
            .await
            .expect("parked base bytes")
            .bytes;
        let parked_unchanged = parked_bytes == b"base";
        assert!(
            parked_unchanged,
            "stage=g2-store pre-cas case={case} parked raw bytes changed"
        );
        assert_eq!(
            store.counts(),
            (0, 0, 0),
            "stage=g2-store pre-cas case={case} read does not forward a CAS"
        );
        poll_pending(
            future.as_mut(),
            &format!(
                "stage=g2-store pre-cas case={case} counts={:?} puts={} bytes_unchanged={parked_unchanged}",
                store.counts(),
                store.puts()
            ),
        );
        let expected_outcome = if sender_loss { "Cancelled" } else { "Timeout" };
        if sender_loss {
            drop(release);
        } else {
            assert!(
                !release.is_closed(),
                "stage=g2-store pre-cas case={case} sender must remain live until completion"
            );
            tokio::time::advance(Duration::from_secs(10)).await;
        }
        let result = bounded_gate_wait(
            RECOVERY_GATE_WAIT_BOUND,
            &format!("stage=g2-store pre-cas case={case} completion"),
            || {
                format!(
                    "counts={:?} puts={} get_keys={}",
                    store.counts(),
                    store.puts(),
                    store.get_keys().len()
                )
            },
            future,
        )
        .await;
        let exact = matches!(
            (&result, sender_loss),
            (
                Err(ConditionalWriteError::OutcomeUnknown(
                    ObjectStoreError::Cancelled
                )),
                true
            ) | (
                Err(ConditionalWriteError::OutcomeUnknown(
                    ObjectStoreError::Timeout
                )),
                false
            )
        );
        assert!(
            exact,
            "stage=g2-store pre-cas case={case} expected OutcomeUnknown({expected_outcome}), got {result:?}; counts={:?}; puts={}",
            store.counts(),
            store.puts()
        );
        assert_eq!(
            store.counts(),
            (0, 0, 0),
            "stage=g2-store pre-cas case={case} final counts"
        );
        assert_eq!(
            store.puts(),
            0,
            "stage=g2-store pre-cas case={case} final puts"
        );
        let final_bytes = store
            .read_versioned(&key, &limits)
            .await
            .expect("unchanged base")
            .bytes;
        assert_eq!(
            final_bytes, b"base",
            "stage=g2-store pre-cas case={case} final raw bytes"
        );
    }

    // Post-CAS sender loss and expiry after application: one effect only and
    // a typed uncertain failure, never ordinary success.
    for (sender_loss, label) in [(true, "sender-loss"), (false, "expiry")] {
        let body = format!("applied-{label}");
        let descriptor = ContentDescriptor::of(body.as_bytes());
        store.reset();
        let version = store
            .read_versioned(&key, &limits)
            .await
            .expect("current version")
            .version;
        let (arrived, release) = store.arm_post_cas();
        let mut future =
            Box::pin(store.compare_and_swap(&key, &version, &descriptor, body.as_bytes(), &limits));
        {
            let arrival_stage = format!("stage=g2-store post-cas case={label} arrival");
            let arrival = bounded_gate_wait(
                RECOVERY_GATE_WAIT_BOUND,
                &arrival_stage,
                || {
                    format!(
                        "counts={:?} puts={} get_keys={}",
                        store.counts(),
                        store.puts(),
                        store.get_keys().len()
                    )
                },
                async {
                    tokio::select! {
                        result = &mut future => Err(format!(
                            "stage=g2-store post-cas case={label} fell through before arrival: {result:?}"
                        )),
                        arrived = arrived => arrived
                            .map_err(|_| "post-CAS arrival sender lost".to_owned()),
                    }
                },
            )
            .await;
            if let Err(message) = arrival {
                panic!(
                    "{message}: stage=g2-store post-cas case={label} counts={:?} puts={}",
                    store.counts(),
                    store.puts()
                );
            }
        }
        assert_eq!(
            store.counts(),
            (0, 1, 0),
            "stage=g2-store post-cas case={label} parked counts"
        );
        assert_eq!(
            store.puts(),
            0,
            "stage=g2-store post-cas case={label} parked puts"
        );
        let parked_bytes = store
            .read_versioned(&key, &limits)
            .await
            .expect("post-CAS applied bytes")
            .bytes;
        let parked_applied = parked_bytes == body.as_bytes();
        assert!(
            parked_applied,
            "stage=g2-store post-cas case={label} parked raw bytes not applied"
        );
        assert_eq!(
            store.counts(),
            (0, 1, 0),
            "stage=g2-store post-cas case={label} read does not forward another CAS"
        );
        poll_pending(
            future.as_mut(),
            &format!(
                "stage=g2-store post-cas case={label} counts={:?} puts={} bytes_applied={parked_applied}",
                store.counts(),
                store.puts()
            ),
        );
        let expected_outcome = if sender_loss { "Cancelled" } else { "Timeout" };
        if sender_loss {
            drop(release);
        } else {
            assert!(
                !release.is_closed(),
                "stage=g2-store post-cas case={label} sender must remain live until completion"
            );
            tokio::time::advance(Duration::from_secs(10)).await;
        }
        let result = bounded_gate_wait(
            RECOVERY_GATE_WAIT_BOUND,
            &format!("stage=g2-store post-cas case={label} completion"),
            || {
                format!(
                    "counts={:?} puts={} get_keys={}",
                    store.counts(),
                    store.puts(),
                    store.get_keys().len()
                )
            },
            future,
        )
        .await;
        let exact = matches!(
            (&result, sender_loss),
            (
                Err(ConditionalWriteError::OutcomeUnknown(
                    ObjectStoreError::Cancelled
                )),
                true
            ) | (
                Err(ConditionalWriteError::OutcomeUnknown(
                    ObjectStoreError::Timeout
                )),
                false
            )
        );
        assert!(
            exact,
            "stage=g2-store post-cas case={label} expected OutcomeUnknown({expected_outcome}), got {result:?}; counts={:?}; puts={}",
            store.counts(),
            store.puts()
        );
        assert_eq!(
            store.counts(),
            (0, 1, 0),
            "stage=g2-store post-cas case={label} no duplicate post-gate CAS"
        );
        assert_eq!(
            store.puts(),
            0,
            "stage=g2-store post-cas case={label} final puts"
        );
        let final_bytes = store
            .read_versioned(&key, &limits)
            .await
            .expect("final applied bytes")
            .bytes;
        assert_eq!(
            final_bytes,
            body.as_bytes(),
            "stage=g2-store post-cas case={label} final raw bytes"
        );
    }
}

#[tokio::test(start_paused = true)]
async fn g2_real_guarded_store_pre_cas_release_completes_single_cas() {
    use quervant_objectstore::FakeObjectStore;

    let inner = FakeObjectStore::new(
        ObjectStoreCapabilities::IMMUTABLE_BASELINE.with_conditional_versioned_update(true),
    );
    let key = quervant_distributed::publication::pointer_key(logical_shard(index_id(), 0)).unwrap();
    inner.insert_raw(&key, b"base");
    let store = GuardedStore::new(inner);
    let limits = TransferLimits::new(512);
    let version = store
        .read_versioned(&key, &limits)
        .await
        .expect("base version")
        .version;
    let proposed: &[u8] = b"pre-cas-release";
    let descriptor = ContentDescriptor::of(proposed);
    let (arrived, release) = store.arm_pre_cas();
    let mut future =
        Box::pin(store.compare_and_swap(&key, &version, &descriptor, proposed, &limits));
    let arrival_stage = "stage=g2-store pre-cas-release case=normal arrival";
    let arrival = bounded_gate_wait(
        RECOVERY_GATE_WAIT_BOUND,
        arrival_stage,
        || format!("counts={:?} puts={}", store.counts(), store.puts()),
        async {
            tokio::select! {
                result = &mut future => Err(format!(
                    "stage=g2-store pre-cas-release case=normal fell through before arrival: {result:?}"
                )),
                arrived = arrived => arrived
                    .map_err(|_| "pre-CAS release arrival sender lost".to_owned()),
            }
        },
    )
    .await;
    if let Err(message) = arrival {
        panic!(
            "{message}: stage={arrival_stage} counts={:?} puts={}",
            store.counts(),
            store.puts()
        );
    }
    assert_eq!(
        store.counts(),
        (0, 0, 0),
        "stage=g2-store pre-cas-release case=normal parked counts"
    );
    assert_eq!(
        store.puts(),
        0,
        "stage=g2-store pre-cas-release case=normal parked puts"
    );
    let parked_bytes = store
        .read_versioned(&key, &limits)
        .await
        .expect("parked base bytes")
        .bytes;
    let parked_unchanged = parked_bytes == b"base";
    assert!(
        parked_unchanged,
        "stage=g2-store pre-cas-release case=normal parked raw bytes changed"
    );
    assert_eq!(
        store.counts(),
        (0, 0, 0),
        "stage=g2-store pre-cas-release case=normal parked read forwards no CAS"
    );
    poll_pending(
        future.as_mut(),
        &format!(
            "stage=g2-store pre-cas-release case=normal counts={:?} puts={} bytes_unchanged={parked_unchanged}",
            store.counts(),
            store.puts()
        ),
    );
    release
        .send(())
        .expect("stage=g2-store pre-cas-release case=normal release send");
    let result = bounded_gate_wait(
        RECOVERY_GATE_WAIT_BOUND,
        "stage=g2-store pre-cas-release case=normal completion",
        || format!("counts={:?} puts={}", store.counts(), store.puts()),
        future,
    )
    .await;
    match result {
        Ok(()) => {}
        Err(error) => panic!(
            "stage=g2-store pre-cas-release case=normal expected Ok(()), got {error:?}; counts={:?}; puts={}",
            store.counts(),
            store.puts()
        ),
    }
    assert_eq!(
        store.counts(),
        (0, 1, 0),
        "stage=g2-store pre-cas-release case=normal exactly one forwarded CAS"
    );
    assert_eq!(
        store.puts(),
        0,
        "stage=g2-store pre-cas-release case=normal final puts"
    );
    let final_bytes = store
        .read_versioned(&key, &limits)
        .await
        .expect("final bytes")
        .bytes;
    assert_eq!(
        final_bytes, proposed,
        "stage=g2-store pre-cas-release case=normal exact resulting bytes"
    );
}

#[tokio::test(start_paused = true)]
async fn g2_real_guarded_store_post_cas_release_completes_single_cas() {
    use quervant_objectstore::FakeObjectStore;

    let inner = FakeObjectStore::new(
        ObjectStoreCapabilities::IMMUTABLE_BASELINE.with_conditional_versioned_update(true),
    );
    let key = quervant_distributed::publication::pointer_key(logical_shard(index_id(), 0)).unwrap();
    inner.insert_raw(&key, b"base");
    let store = GuardedStore::new(inner);
    let limits = TransferLimits::new(512);
    let version = store
        .read_versioned(&key, &limits)
        .await
        .expect("base version")
        .version;
    let applied: &[u8] = b"post-cas-release";
    let descriptor = ContentDescriptor::of(applied);
    let (arrived, release) = store.arm_post_cas();
    let mut future =
        Box::pin(store.compare_and_swap(&key, &version, &descriptor, applied, &limits));
    let arrival_stage = "stage=g2-store post-cas-release case=normal arrival";
    let arrival = bounded_gate_wait(
        RECOVERY_GATE_WAIT_BOUND,
        arrival_stage,
        || format!("counts={:?} puts={}", store.counts(), store.puts()),
        async {
            tokio::select! {
                result = &mut future => Err(format!(
                    "stage=g2-store post-cas-release case=normal fell through before arrival: {result:?}"
                )),
                arrived = arrived => arrived
                    .map_err(|_| "post-CAS release arrival sender lost".to_owned()),
            }
        },
    )
    .await;
    if let Err(message) = arrival {
        panic!(
            "{message}: stage={arrival_stage} counts={:?} puts={}",
            store.counts(),
            store.puts()
        );
    }
    assert_eq!(
        store.counts(),
        (0, 1, 0),
        "stage=g2-store post-cas-release case=normal parked counts show one forwarded CAS"
    );
    assert_eq!(
        store.puts(),
        0,
        "stage=g2-store post-cas-release case=normal parked puts"
    );
    let parked_bytes = store
        .read_versioned(&key, &limits)
        .await
        .expect("parked applied bytes")
        .bytes;
    let parked_applied = parked_bytes == applied;
    assert!(
        parked_applied,
        "stage=g2-store post-cas-release case=normal parked raw bytes not applied"
    );
    assert_eq!(
        store.counts(),
        (0, 1, 0),
        "stage=g2-store post-cas-release case=normal parked read forwards no CAS"
    );
    poll_pending(
        future.as_mut(),
        &format!(
            "stage=g2-store post-cas-release case=normal counts={:?} puts={} bytes_applied={parked_applied}",
            store.counts(),
            store.puts()
        ),
    );
    release
        .send(())
        .expect("stage=g2-store post-cas-release case=normal release send");
    let result = bounded_gate_wait(
        RECOVERY_GATE_WAIT_BOUND,
        "stage=g2-store post-cas-release case=normal completion",
        || format!("counts={:?} puts={}", store.counts(), store.puts()),
        future,
    )
    .await;
    match result {
        Ok(()) => {}
        Err(error) => panic!(
            "stage=g2-store post-cas-release case=normal expected Ok(()), got {error:?}; counts={:?}; puts={}",
            store.counts(),
            store.puts()
        ),
    }
    assert_eq!(
        store.counts(),
        (0, 1, 0),
        "stage=g2-store post-cas-release case=normal no duplicate post-gate CAS"
    );
    assert_eq!(
        store.puts(),
        0,
        "stage=g2-store post-cas-release case=normal final puts"
    );
    let final_bytes = store
        .read_versioned(&key, &limits)
        .await
        .expect("final applied bytes")
        .bytes;
    assert_eq!(
        final_bytes, applied,
        "stage=g2-store post-cas-release case=normal exact resulting bytes"
    );
}
