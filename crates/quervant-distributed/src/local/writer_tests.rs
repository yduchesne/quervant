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
use quervant_core::contract::mutation::{
    MutationAction, MutationBatch, MutationCommand, MutationTarget,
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
use crate::catalog::{
    CatalogVersion, ClusterId, IndexId, LogicalShardId, RoutingTopology, SchemaVersion,
};
use crate::control::{
    Advertisement, Assignment, AssignmentRevision, AssignmentRole, ControlView, FailureDomain,
    Incarnation, ManagedIndexView, NodeCapacity, NodeId, NodeMode, NodeProfile, NodeStatus,
    NodeView, PlacementPolicy, RoleMask, ShardPlacementView,
};
use crate::publication::{
    CommittedGeneration, CommittedGenerationId, GrantId, InstalledOwner, OwnerEpoch,
    PointerRevision, PointerState, PublicationId, PublicationIntent, PublicationPointer,
    PublishAttempt, PublishError, ReconcileOutcome, RecoveryGeneration, RecoveryOperationId,
    Transition, WriterGrant, canonical_data_prefix, pointer_key,
};

use super::reader::RecoveryDomain;
use super::writer::{
    CoreStage, GuardedWriterAuthority, LocalWriterTarget, WriterAuthority, WriterAuthorityFailure,
    WriterBarrierPoint, WriterConfig, WriterError, WriterEvidence, WriterIdentityLoss,
    WriterLifecycle, WriterObservation, WriterOperationError, WriterOperationOutcome,
    WriterPublicationTransport,
};
use super::{
    LocalError, LocalLeaseProof, LocalOwner, LocalProofSource, OpenOutcome, OpenWork, ProofFailure,
    ProofSnapshot,
};
use crate::rpc::authority::{AuthorityCallResult, UnknownPublication};
use crate::rpc::client::CallError;
use crate::service::application::{ApplicationOutcome, PublicationCallResult};
use crate::service::{
    CAP_PUBLISH_GENERATION_V1, CAP_RECONCILE_PUBLICATION_V1, ErrorCode, HeaderInput, ServiceError,
};
use tokio_util::sync::CancellationToken;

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

fn insert_batch(key: &str, body: &str) -> MutationBatch {
    MutationBatch::new(vec![MutationCommand::new(
        MutationTarget::Key(DocumentKey::new(key).unwrap()),
        MutationAction::Insert(document(key, body)),
    )])
}

fn insert_batch_of(count: usize) -> MutationBatch {
    MutationBatch::new(
        (0..count)
            .map(|index| {
                let key = format!("k{index:03}");
                MutationCommand::new(
                    MutationTarget::Key(DocumentKey::new(key.clone()).unwrap()),
                    MutationAction::Insert(document(&key, &format!("value-{index}"))),
                )
            })
            .collect(),
    )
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
    grant_with_recovery(1, 1, assignment_rev)
}

fn grant_with_recovery(recovery_gen: u64, owner_epoch: u64, assignment_rev: u64) -> WriterGrant {
    grant_with_recovery_for_shard(shard(0), recovery_gen, owner_epoch, assignment_rev)
}

fn grant_with_recovery_for_shard(
    shard_id: LogicalShardId,
    recovery_gen: u64,
    owner_epoch: u64,
    assignment_rev: u64,
) -> WriterGrant {
    let recovery_generation = recovery(recovery_gen);
    let owner_epoch = epoch(owner_epoch);
    WriterGrant::new(
        shard_id,
        recovery_generation,
        owner_epoch,
        GrantId::from_parts(recovery_generation, owner_epoch),
        nid(1),
        inc(1),
        rev(assignment_rev),
        SchemaVersion::INITIAL,
        SCHEMA_SHA,
        RoutingTopology::new(2).unwrap(),
    )
    .unwrap()
}

fn owner_with_recovery(recovery_gen: u64, owner_epoch: u64) -> InstalledOwner {
    let recovery_generation = recovery(recovery_gen);
    let owner_epoch = epoch(owner_epoch);
    InstalledOwner::new(
        nid(1),
        inc(1),
        owner_epoch,
        GrantId::from_parts(recovery_generation, owner_epoch),
        recovery_generation,
    )
    .unwrap()
}

fn recovered_pointer(
    current: &PublicationPointer,
    source: u64,
    owner_epoch: u64,
) -> PublicationPointer {
    let operation = RecoveryOperationId::from_source(recovery(source)).unwrap();
    let recovering = changed(current.begin_recovery(
        current.revision(),
        current.shard(),
        recovery(source),
        operation,
    ));
    let recovered =
        changed(recovering.finish_recovery(recovering.revision(), current.shard(), operation));
    changed(recovered.install_owner(
        recovered.revision(),
        current.shard(),
        recovery(source + 1),
        owner_with_recovery(source + 1, owner_epoch),
    ))
}

fn completed_recovery(
    shard_id: crate::catalog::LogicalShardId,
    source: u64,
) -> Option<RecoveryDomain> {
    let operation = RecoveryOperationId::from_source(recovery(source)).unwrap();
    let control = crate::catalog::codec::RecoveryControl::operational(
        shard_id,
        crate::catalog::codec::PHASE_NORMAL,
        *operation.as_bytes(),
    )
    .unwrap();
    RecoveryDomain::from_control(shard_id, &control)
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

    fn gets_empty(&self) -> bool {
        self.get_keys().is_empty()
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

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum FakePublishMode {
    Apply,
    ApplyThenUnknown,
    FalseSuccess,
    MismatchedAttemptEcho,
    HoldUntilCancel,
    PredispatchError,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum FakeReconcileMode {
    Compute,
    Unknown,
    WrongIntentEcho,
    Forbidden,
    PredispatchError,
}

struct FakePublishPause {
    arrived: oneshot::Sender<()>,
    release: oneshot::Receiver<()>,
    withhold_arrival: bool,
    entered: Option<oneshot::Sender<()>>,
}

struct FakeAuthority {
    fake: Arc<FakeObjectStore>,
    shard: crate::catalog::LogicalShardId,
    publish_calls: AtomicU64,
    reconcile_calls: AtomicU64,
    reconcile_dispatched: AtomicU64,
    reconcile_failure: Mutex<Option<ErrorCode>>,
    cas_applied: AtomicU64,
    committed: Mutex<Vec<PublicationIntent>>,
    publish_mode: Mutex<FakePublishMode>,
    reconcile_mode: Mutex<FakeReconcileMode>,
    last_publish: Mutex<Option<(PublishAttempt, Vec<u8>)>>,
    publish_pause: Mutex<Option<FakePublishPause>>,
    defer_failure: Mutex<Option<CallError>>,
    post_apply_hook: Mutex<Option<Box<dyn FnOnce() + Send>>>,
}

impl FakeAuthority {
    fn new(fake: Arc<FakeObjectStore>, shard: crate::catalog::LogicalShardId) -> Self {
        Self {
            fake,
            shard,
            publish_calls: AtomicU64::new(0),
            reconcile_calls: AtomicU64::new(0),
            reconcile_dispatched: AtomicU64::new(0),
            reconcile_failure: Mutex::new(None),
            cas_applied: AtomicU64::new(0),
            committed: Mutex::new(Vec::new()),
            publish_mode: Mutex::new(FakePublishMode::Apply),
            reconcile_mode: Mutex::new(FakeReconcileMode::Compute),
            last_publish: Mutex::new(None),
            publish_pause: Mutex::new(None),
            defer_failure: Mutex::new(None),
            post_apply_hook: Mutex::new(None),
        }
    }

    fn set_publish_mode(&self, mode: FakePublishMode) {
        *self.publish_mode.lock().unwrap() = mode;
    }

    fn set_reconcile_mode(&self, mode: FakeReconcileMode) {
        *self.reconcile_mode.lock().unwrap() = mode;
    }

    fn arm_publish_pause(&self) -> (oneshot::Receiver<()>, oneshot::Sender<()>) {
        let (arrived, arrived_rx) = oneshot::channel();
        let (release, release_rx) = oneshot::channel();
        *self.publish_pause.lock().unwrap() = Some(FakePublishPause {
            arrived,
            release: release_rx,
            withhold_arrival: false,
            entered: None,
        });
        (arrived_rx, release)
    }

    #[cfg(test)]
    fn arm_publish_pause_withheld_arrival(
        &self,
    ) -> (
        oneshot::Receiver<()>,
        oneshot::Sender<()>,
        oneshot::Receiver<()>,
    ) {
        let (arrived, arrived_rx) = oneshot::channel();
        let (entered, entered_rx) = oneshot::channel();
        let (release, release_rx) = oneshot::channel();
        *self.publish_pause.lock().unwrap() = Some(FakePublishPause {
            arrived,
            release: release_rx,
            withhold_arrival: true,
            entered: Some(entered),
        });
        (arrived_rx, release, entered_rx)
    }

    fn publish_calls(&self) -> u64 {
        self.publish_calls.load(Ordering::SeqCst)
    }

    fn reconcile_calls(&self) -> u64 {
        self.reconcile_calls.load(Ordering::SeqCst)
    }

    fn reconcile_dispatched(&self) -> u64 {
        self.reconcile_dispatched.load(Ordering::SeqCst)
    }

    fn reconcile_failure(&self) -> Option<ErrorCode> {
        *self.reconcile_failure.lock().unwrap()
    }

    fn cas_applied(&self) -> u64 {
        self.cas_applied.load(Ordering::SeqCst)
    }

    fn committed(&self) -> Vec<PublicationIntent> {
        self.committed.lock().unwrap().clone()
    }

    fn last_publish(&self) -> Option<(PublishAttempt, Vec<u8>)> {
        self.last_publish.lock().unwrap().clone()
    }

    fn set_post_apply_hook(&self, hook: impl FnOnce() + Send + 'static) {
        *self.post_apply_hook.lock().unwrap() = Some(Box::new(hook));
    }

    fn pointer_for(&self, shard: crate::catalog::LogicalShardId) -> PublicationPointer {
        let key = pointer_key(shard).unwrap();
        let bytes = self.fake.object(&key).expect("pointer object");
        PublicationPointer::decode(&bytes, shard).expect("valid pointer")
    }

    fn pointer(&self) -> PublicationPointer {
        self.pointer_for(self.shard)
    }

    fn set_pointer_for(&self, pointer: &PublicationPointer) {
        self.fake.insert_raw(
            &pointer_key(pointer.shard()).unwrap(),
            &pointer.encode().unwrap(),
        );
    }

    fn set_pointer(&self, pointer: &PublicationPointer) {
        self.set_pointer_for(pointer);
    }

    fn apply_publish(&self, attempt: &PublishAttempt, intent: &PublicationIntent) -> bool {
        let pointer = self.pointer_for(attempt.shard());
        if pointer.revision() != attempt.expected_revision() {
            return false;
        }
        let committed = match intent.committed() {
            Ok(committed) => committed,
            Err(_) => return false,
        };
        let transition = pointer.publish_generation(
            attempt.expected_revision(),
            attempt.shard(),
            attempt.recovery_generation(),
            intent.owner(),
            pointer.committed(),
            committed,
        );
        let Ok(Transition::Changed(successor)) = transition else {
            return false;
        };
        self.set_pointer_for(&successor);
        self.cas_applied.fetch_add(1, Ordering::SeqCst);
        self.committed.lock().unwrap().push(intent.clone());
        true
    }

    fn outcome(
        request_id: crate::service::RequestId,
        capability: u32,
        attempt: PublishAttempt,
        result: PublicationCallResult,
    ) -> ApplicationOutcome {
        ApplicationOutcome::Publish {
            request_id,
            capability,
            attempt,
            result,
        }
    }

    fn reconcile_outcome(
        &self,
        intent: &PublicationIntent,
    ) -> Result<ReconcileOutcome, PublishError> {
        let pointer = self.pointer_for(intent.shard());
        let target = intent.committed().map_err(|_| PublishError::Unavailable)?;
        let committed = self.committed.lock().unwrap().clone();
        let recorded = committed.iter().any(|entry| entry == intent);
        match pointer.committed() {
            Some(current) if current == target => Ok(ReconcileOutcome::CommittedCurrent),
            Some(current) if current.generation().get() > target.generation().get() => {
                if recorded {
                    Ok(ReconcileOutcome::CommittedHistorical)
                } else {
                    Ok(ReconcileOutcome::Conflict { winner: current })
                }
            }
            Some(current) => Ok(ReconcileOutcome::Conflict { winner: current }),
            None => {
                if pointer.revision().get() > intent.expected_revision().get() {
                    Ok(ReconcileOutcome::Rejected)
                } else {
                    Ok(ReconcileOutcome::OutcomeUnknown)
                }
            }
        }
    }
}

fn fake_header_request_id(header: &HeaderInput) -> crate::service::RequestId {
    crate::service::RequestId::new(&header.request_id).expect("valid request id")
}

impl WriterPublicationTransport for FakeAuthority {
    fn publish_generation<'a>(
        &'a self,
        header: HeaderInput,
        attempt: PublishAttempt,
        _timeout: Duration,
        cancel: &'a CancellationToken,
    ) -> std::pin::Pin<
        Box<dyn std::future::Future<Output = Result<AuthorityCallResult, CallError>> + Send + 'a>,
    > {
        Box::pin(async move {
            self.publish_calls.fetch_add(1, Ordering::SeqCst);
            let request_id = fake_header_request_id(&header);
            let capability = CAP_PUBLISH_GENERATION_V1;
            *self.last_publish.lock().unwrap() = Some((attempt.clone(), header.request_id));
            let mode = *self.publish_mode.lock().unwrap();
            if let Some(error) = self.defer_failure.lock().unwrap().take() {
                return Err(error);
            }
            if mode == FakePublishMode::PredispatchError {
                return Err(CallError::Remote(ServiceError::new(
                    ErrorCode::Unavailable,
                    None,
                )));
            }
            if mode == FakePublishMode::HoldUntilCancel {
                let pause = self.publish_pause.lock().unwrap().take();
                if let Some(pause) = pause {
                    if let Some(entered) = pause.entered {
                        let _ = entered.send(());
                    }
                    if !pause.withhold_arrival {
                        let _ = pause.arrived.send(());
                    }
                    tokio::select! {
                        biased;
                        () = cancel.cancelled() => {
                            return Ok(AuthorityCallResult::Unknown(
                                UnknownPublication::Publish {
                                    request_id,
                                    capability,
                                    attempt,
                                },
                            ));
                        }
                        _ = pause.release => {}
                    }
                }
                if cancel.is_cancelled() {
                    return Ok(AuthorityCallResult::Unknown(UnknownPublication::Publish {
                        request_id,
                        capability,
                        attempt,
                    }));
                }
            } else {
                let pause = self.publish_pause.lock().unwrap().take();
                if let Some(pause) = pause {
                    if let Some(entered) = pause.entered {
                        let _ = entered.send(());
                    }
                    if !pause.withhold_arrival {
                        let _ = pause.arrived.send(());
                    }
                    let _ = pause.release.await;
                }
            }
            let owner = InstalledOwner::new(
                nid(1),
                inc(1),
                attempt.grant_id().owner_epoch(),
                attempt.grant_id(),
                attempt.recovery_generation(),
            )
            .unwrap();
            let intent = PublicationIntent::new(attempt.clone(), owner).unwrap();
            let result = match mode {
                FakePublishMode::FalseSuccess => {
                    PublicationCallResult::Completed(ReconcileOutcome::CommittedCurrent)
                }
                FakePublishMode::MismatchedAttemptEcho => {
                    let alternate = PublishAttempt::new(
                        attempt.shard(),
                        attempt.recovery_generation(),
                        attempt.grant_id(),
                        attempt.expected_revision(),
                        attempt.base().clone(),
                        attempt.candidate().clone(),
                        PublicationId::from_bytes([0xee; 16]).unwrap(),
                    )
                    .unwrap();
                    return Ok(AuthorityCallResult::Outcome(Self::outcome(
                        request_id,
                        capability,
                        alternate,
                        PublicationCallResult::Completed(ReconcileOutcome::CommittedCurrent),
                    )));
                }
                FakePublishMode::ApplyThenUnknown => {
                    if self.apply_publish(&attempt, &intent) {
                        return Ok(AuthorityCallResult::Unknown(UnknownPublication::Publish {
                            request_id,
                            capability,
                            attempt,
                        }));
                    }
                    PublicationCallResult::Completed(ReconcileOutcome::Rejected)
                }
                FakePublishMode::Apply | FakePublishMode::HoldUntilCancel => {
                    if self.apply_publish(&attempt, &intent) {
                        if let Some(hook) = self.post_apply_hook.lock().unwrap().take() {
                            hook();
                        }
                        PublicationCallResult::Completed(ReconcileOutcome::CommittedCurrent)
                    } else {
                        PublicationCallResult::Completed(ReconcileOutcome::Rejected)
                    }
                }
                FakePublishMode::PredispatchError => unreachable!(),
            };
            Ok(AuthorityCallResult::Outcome(Self::outcome(
                request_id, capability, attempt, result,
            )))
        })
    }

    fn reconcile_publication<'a>(
        &'a self,
        header: HeaderInput,
        intent: PublicationIntent,
        _timeout: Duration,
        _cancel: &'a CancellationToken,
    ) -> std::pin::Pin<
        Box<dyn std::future::Future<Output = Result<AuthorityCallResult, CallError>> + Send + 'a>,
    > {
        Box::pin(async move {
            self.reconcile_calls.fetch_add(1, Ordering::SeqCst);
            let request_id = fake_header_request_id(&header);
            let capability = CAP_RECONCILE_PUBLICATION_V1;
            let mode = *self.reconcile_mode.lock().unwrap();
            *self.reconcile_failure.lock().unwrap() = None;
            if mode == FakeReconcileMode::Forbidden {
                *self.reconcile_failure.lock().unwrap() = Some(ErrorCode::Forbidden);
                return Err(CallError::Remote(ServiceError::new(
                    ErrorCode::Forbidden,
                    Some(request_id),
                )));
            }
            if mode == FakeReconcileMode::PredispatchError {
                *self.reconcile_failure.lock().unwrap() = Some(ErrorCode::Unavailable);
                return Err(CallError::Remote(ServiceError::new(
                    ErrorCode::Unavailable,
                    None,
                )));
            }
            self.reconcile_dispatched.fetch_add(1, Ordering::SeqCst);
            let (echoed_intent, outcome) = if mode == FakeReconcileMode::Unknown {
                (intent.clone(), ReconcileOutcome::OutcomeUnknown)
            } else {
                let outcome = match self.reconcile_outcome(&intent) {
                    Ok(outcome) => outcome,
                    Err(error) => {
                        return Ok(AuthorityCallResult::Outcome(
                            ApplicationOutcome::Reconcile {
                                request_id,
                                capability,
                                intent,
                                result: PublicationCallResult::Failed(error),
                            },
                        ));
                    }
                };
                if mode == FakeReconcileMode::WrongIntentEcho {
                    let alternate = PublishAttempt::new(
                        intent.shard(),
                        intent.recovery_generation(),
                        intent.grant_id(),
                        intent.expected_revision(),
                        intent.base().clone(),
                        intent.candidate().clone(),
                        PublicationId::from_bytes([0xef; 16]).unwrap(),
                    )
                    .unwrap();
                    let alternate = PublicationIntent::new(alternate, intent.owner()).unwrap();
                    (alternate, outcome)
                } else {
                    (intent.clone(), outcome)
                }
            };
            Ok(AuthorityCallResult::Outcome(
                ApplicationOutcome::Reconcile {
                    request_id,
                    capability,
                    intent: echoed_intent,
                    result: PublicationCallResult::Completed(outcome),
                },
            ))
        })
    }
}

struct ShardAuthorityState {
    assignment: Assignment,
    recovery: Option<RecoveryDomain>,
    grant: Option<WriterGrant>,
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
    terminal: Option<WriterIdentityLoss>,
    shard_authorities: Vec<ShardAuthorityState>,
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

    fn set_terminal(&self, terminal: Option<WriterIdentityLoss>) {
        self.state.lock().unwrap().terminal = terminal;
    }

    fn set_desired(&self, desired: Vec<Assignment>) {
        self.state.lock().unwrap().desired = Arc::from(desired.into_boxed_slice());
    }

    fn set_grant(&self, grant: Option<WriterGrant>) {
        self.state.lock().unwrap().grant = grant;
    }

    fn set_state_revision(&self, revision: u64, desired: Vec<Assignment>) {
        let mut state = self.state.lock().unwrap();
        let mut view = (*state.view).clone();
        view.state_revision = revision;
        state.view = Arc::new(view);
        state.desired = Arc::from(desired.into_boxed_slice());
    }

    fn set_shard_authority(
        &self,
        assignment: Assignment,
        recovery: Option<RecoveryDomain>,
        grant: Option<WriterGrant>,
    ) {
        let mut state = self.state.lock().unwrap();
        if let Some(entry) = state
            .shard_authorities
            .iter_mut()
            .find(|entry| entry.assignment.shard() == assignment.shard())
        {
            entry.assignment = assignment;
            entry.recovery = recovery;
            entry.grant = grant;
        } else {
            state.shard_authorities.push(ShardAuthorityState {
                assignment,
                recovery,
                grant,
            });
        }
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

    fn evidence(&self, requested: Assignment) -> Result<WriterEvidence, WriterAuthorityFailure> {
        self.async_observations.fetch_add(1, Ordering::SeqCst);
        let state = self.state.lock().unwrap();
        if let Some(loss) = state.terminal {
            return Err(WriterAuthorityFailure::Terminal(loss));
        }
        if state.fail {
            return Err(WriterAuthorityFailure::Uncertain(
                ProofFailure::SourceUnavailable,
            ));
        }
        let (assignment, recovery, grant) = if requested.shard() == state.assignment.shard() {
            (state.assignment, state.recovery, state.grant)
        } else if let Some(entry) = state
            .shard_authorities
            .iter()
            .find(|entry| entry.assignment.shard() == requested.shard())
        {
            (entry.assignment, entry.recovery, entry.grant)
        } else {
            (state.assignment, state.recovery, state.grant)
        };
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
            recovery,
            state.enrollment_current,
            grant,
            assignment,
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
        assignment: Assignment,
    ) -> std::pin::Pin<
        Box<
            dyn std::future::Future<Output = Result<WriterEvidence, WriterAuthorityFailure>>
                + Send
                + 'a,
        >,
    > {
        Box::pin(async move { self.evidence(assignment) })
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
    authority: Arc<FakeAuthority>,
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
                terminal: None,
                shard_authorities: Vec::new(),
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
        let authority = Arc::new(FakeAuthority::new(Arc::clone(&fake), shard(0)));
        let lifecycle = Arc::new(WriterLifecycle::new(
            owner,
            proof.clone(),
            Arc::clone(&store),
            WriterConfig::new(&workspace).with_publisher(authority.clone()),
        ));
        Self {
            proof,
            store,
            fake,
            authority,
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
    prepare_generation_for_shard(fake, workspace, shard(0), documents, mutation).await
}

async fn prepare_generation_for_shard(
    fake: &Arc<FakeObjectStore>,
    workspace: &std::path::Path,
    shard_id: LogicalShardId,
    documents: &[(&str, &str)],
    mutation: Option<&str>,
) -> PreparedGeneration {
    prepare_from_base_with_mutation_for_shard(
        shard_id,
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
    prepare_from_base_with_mutation_for_shard(shard(0), fake, workspace, documents, base, mutation)
        .await
}

async fn prepare_from_base_with_mutation_for_shard(
    shard_id: LogicalShardId,
    fake: &Arc<FakeObjectStore>,
    workspace: &std::path::Path,
    documents: &[(&str, &str)],
    base: RemoteBaseGeneration,
    mutation: Option<&str>,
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

const WRITER_PUB_T3_STAGE_WAIT_BOUND: Duration = super::test_wait::LOCAL_WAIT_BOUND;

fn writer_pub_t3_stage_state(world: &World, target: Assignment, stage: &str) -> String {
    let owner = world.lifecycle.owner().snapshot();
    format!(
        "stage={stage} shard={:?} assignment={target:?} last_owner_snapshot={owner:?} core_opens={} uploads={} publish_calls={} reconcile_calls={} cas_applied={}",
        target.shard(),
        world.lifecycle.core_opens(),
        world.store.puts(),
        world.authority.publish_calls(),
        world.authority.reconcile_calls(),
        world.authority.cas_applied(),
    )
}

async fn writer_pub_t3_await_arrival(
    world: &World,
    target: Assignment,
    first: &mut super::test_wait::OwnedTask<Result<WriterOperationOutcome, WriterOperationError>>,
    arrived: oneshot::Receiver<()>,
    stage: &str,
    limit: Duration,
) -> Result<(), String> {
    super::test_wait::try_stage_arrival(
        limit,
        stage,
        || writer_pub_t3_stage_state(world, target, stage),
        arrived,
        first.handle_mut(),
    )
    .await
}

async fn wait_assignment_released(world: &World, assignment: Assignment) {
    let operations = world.lifecycle.owner().assignment_operations(assignment);
    for operation in operations {
        owner_wait_released(world, operation).await;
    }
    assert!(
        world
            .lifecycle
            .owner()
            .assignment_operations(assignment)
            .is_empty(),
        "exact assignment operations released"
    );
}

struct PreparedPair {
    fake: Arc<FakeObjectStore>,
    second: PreparedGeneration,
    first: CommittedGeneration,
    second_descriptor: CommittedGeneration,
    legal_first: PublicationPointer,
    legal_second: PublicationPointer,
}

impl PreparedPair {
    async fn new(label: &str) -> Self {
        let fake = Arc::new(FakeObjectStore::immutable());
        let first_workspace = temp_workspace(&format!("{label}-prepare-first"));
        let first =
            prepare_generation(&fake, first_workspace.path(), &[("a", "alpha")], None).await;
        let second_workspace = temp_workspace(&format!("{label}-prepare-second"));
        let base = RemoteBaseGeneration::Committed(
            RemoteGeneration::new(first.candidate().generation(), first.candidate().manifest())
                .unwrap(),
        );
        let second =
            prepare_from_base(&fake, second_workspace.path(), &[("b", "beta")], base).await;
        assert_eq!(first.candidate().generation(), 1);
        assert_eq!(second.candidate().generation(), 2);
        let first_descriptor = CommittedGeneration::new(
            generation(1),
            first.candidate().manifest(),
            publication(0xa1),
            ContentDescriptor::of(b"writer-intent"),
        )
        .unwrap();
        let second_descriptor = CommittedGeneration::new(
            generation(2),
            second.candidate().manifest(),
            publication(0xb2),
            ContentDescriptor::of(b"writer-successor-intent"),
        )
        .unwrap();
        let owner = owner_at(1);
        let empty = owner_pointer(shard(0), owner);
        let legal_first = changed(empty.publish_generation(
            empty.revision(),
            shard(0),
            recovery(1),
            owner,
            None,
            first_descriptor,
        ));
        let legal_second = changed(legal_first.publish_generation(
            legal_first.revision(),
            shard(0),
            recovery(1),
            owner,
            Some(first_descriptor),
            second_descriptor,
        ));
        assert_eq!(legal_first.revision(), revision(3));
        assert_eq!(legal_second.revision(), revision(4));
        Self {
            fake,
            second,
            first: first_descriptor,
            second_descriptor,
            legal_first,
            legal_second,
        }
    }

    fn world(&self, label: &str, slots: u8, materializations: u64) -> World {
        let world = World::from_parts(
            temp_workspace(label),
            Arc::clone(&self.fake),
            self.second.clone(),
            false,
            slots,
            materializations,
            false,
        );
        world.set_pointer(&self.legal_second);
        world
    }

    fn world_with_pointer(
        &self,
        label: &str,
        pointer: &PublicationPointer,
        slots: u8,
        materializations: u64,
    ) -> World {
        let world = World::from_parts(
            temp_workspace(label),
            Arc::clone(&self.fake),
            self.second.clone(),
            false,
            slots,
            materializations,
            false,
        );
        world.set_pointer(pointer);
        world
    }
}

struct TwoShardFixture {
    world: World,
    target_a: Assignment,
    target_b: Assignment,
    b_first_descriptor: CommittedGeneration,
    b_second_pointer: PublicationPointer,
    b_second_descriptor: CommittedGeneration,
    b_stale_pointer: PublicationPointer,
    grant_b: WriterGrant,
}

impl TwoShardFixture {
    async fn new(label: &str) -> Self {
        Self::new_with(label, 2, 2).await
    }

    async fn new_with(label: &str, writer_slots: u8, materializations: u64) -> Self {
        let world = World::new(
            &format!("{label}-world"),
            false,
            writer_slots,
            materializations,
        )
        .await;
        let target_a = assignment(0);
        let target_b = assignment(1);
        let b_first_ws = temp_workspace(&format!("{label}-b-first"));
        let b_first = prepare_generation_for_shard(
            &world.fake,
            b_first_ws.path(),
            shard(1),
            &[("b1", "gamma")],
            None,
        )
        .await;
        let b_first_pointer = committed_pointer(shard(1), &b_first, 0xb1, owner_at(1));
        let b_first_descriptor = b_first_pointer.committed().unwrap();
        let b_second_ws = temp_workspace(&format!("{label}-b-second"));
        let base = RemoteBaseGeneration::Committed(
            RemoteGeneration::new(
                b_first.candidate().generation(),
                b_first.candidate().manifest(),
            )
            .unwrap(),
        );
        let b_second = prepare_from_base_with_mutation_for_shard(
            shard(1),
            &world.fake,
            b_second_ws.path(),
            &[("b2", "delta")],
            base,
            None,
        )
        .await;
        let b_second_pointer = successor_pointer(&b_first_pointer, &b_second, 0xb2);
        let b_second_descriptor = b_second_pointer.committed().unwrap();
        let b_stale_pointer =
            PublicationPointer::test_normal(shard(1), 5, 1, Some(b_first_descriptor));
        let grant_b = grant_with_recovery_for_shard(shard(1), 1, 1, 1);
        world
            .proof
            .set_shard_authority(target_b, initial_recovery(shard(1)), Some(grant_b));
        world.fake.insert_raw(
            &pointer_key(shard(1)).unwrap(),
            &b_second_pointer.encode().unwrap(),
        );
        Self {
            world,
            target_a,
            target_b,
            b_first_descriptor,
            b_second_pointer,
            b_second_descriptor,
            b_stale_pointer,
            grant_b,
        }
    }

    fn activate_second_shard(&self) {
        self.world.proof.add_writer_assignment(self.target_b);
        self.world
            .proof
            .set_state_revision(2, vec![self.target_a, self.target_b]);
    }

    fn set_b_pointer(&self, pointer: &PublicationPointer) {
        self.world
            .fake
            .insert_raw(&pointer_key(shard(1)).unwrap(), &pointer.encode().unwrap());
    }

    fn b_pointer(&self) -> PublicationPointer {
        let bytes = self
            .world
            .fake
            .object(&pointer_key(shard(1)).unwrap())
            .expect("B pointer object");
        PublicationPointer::decode(&bytes, shard(1)).expect("valid B pointer")
    }
}

fn assert_not_ready_or_empty(status: super::writer::WriterStatus) {
    assert!(
        !matches!(
            status.observation,
            WriterObservation::Ready | WriterObservation::Empty
        ),
        "rejected writer status must not report Ready/Empty: {status:?}"
    );
}

fn install_replacement_b(
    proof: &NativeProof,
    fake: &FakeObjectStore,
    state_revision: u64,
    desired: Vec<Assignment>,
) -> Assignment {
    let target_b = assignment_at(0, 2);
    let key = pointer_key(shard(0)).unwrap();
    let current =
        PublicationPointer::decode(&fake.object(&key).expect("current QPUB"), shard(0)).unwrap();
    let new_grant = grant_with_recovery(1, 2, 2);
    let new_owner = owner_with_recovery(1, 2);
    let replacement =
        changed(current.install_owner(current.revision(), shard(0), recovery(1), new_owner));
    proof.set_assignment_in_view(target_b);
    proof.set_grant(Some(new_grant));
    proof.set_state_revision(state_revision, desired);
    fake.insert_raw(&key, &replacement.encode().unwrap());
    target_b
}

async fn wait_cleanup_barrier(
    rx: &std::sync::mpsc::Receiver<()>,
    limit: std::time::Duration,
) -> Result<(), String> {
    let deadline = std::time::Instant::now() + limit;
    loop {
        match rx.try_recv() {
            Ok(()) => return Ok(()),
            Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                return Err(format!(
                    "wait_cleanup_barrier timed out: operation=cleanup_barrier stage=pause channel=disconnected last_limit={limit:?}"
                ));
            }
            Err(std::sync::mpsc::TryRecvError::Empty) => {
                if std::time::Instant::now() >= deadline {
                    return Err(format!(
                        "wait_cleanup_barrier timed out after {limit:?}: operation=cleanup_barrier stage=pause channel=empty"
                    ));
                }
                tokio::task::yield_now().await;
            }
        }
    }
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
    let retired = revoked.lifecycle.owner().assignment_operations(target);
    assert!(
        retired.is_empty()
            || retired.iter().all(|id| {
                revoked
                    .lifecycle
                    .owner()
                    .operation(*id)
                    .is_none_or(|snapshot| snapshot.phase == super::Phase::Retiring)
            })
    );
    assert_eq!(
        revoked.lifecycle.status(target).observation,
        WriterObservation::Released
    );
    assert!(revoked.lifecycle.begin_new_work(target).await.is_err());
    wait_records(&revoked, 0).await;
    assert_eq!(workspace_entries(&revoked.workspace), 0);
    revoked.proof.set_enrollment_current(true);
    assert!(revoked.lifecycle.begin_new_work(target).await.is_err());
    assert_eq!(
        revoked.lifecycle.reconcile(target).await.unwrap(),
        WriterObservation::Ready
    );
    assert_eq!(revoked.lifecycle.core_opens(), 2);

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
        WriterObservation::Released
    );
    assert!(gate.lifecycle.begin_new_work(target).await.is_err());
    wait_records(&gate, 0).await;
    assert_eq!(workspace_entries(&gate.workspace), 0);
    gate.proof.set_recovery(initial_recovery(shard(0)));
    assert!(gate.lifecycle.begin_new_work(target).await.is_err());
    assert_eq!(
        gate.lifecycle.reconcile(target).await.unwrap(),
        WriterObservation::Ready
    );
    assert_eq!(gate.lifecycle.core_opens(), 2);
}

// ---------------------------------------------------------------------------
// N7 — fresh new-work gate refuses every stale/closed evidence class.
// ---------------------------------------------------------------------------

#[tokio::test]
async fn writer_n7_begin_new_work_revalidates_and_closes_immediately() {
    let world = World::new("n7-transient", false, 2, 2).await;
    assert_eq!(
        world.lifecycle.reconcile(assignment(0)).await.unwrap(),
        WriterObservation::Empty
    );
    let opens = world.lifecycle.core_opens();
    let puts = world.store.puts();
    let target = assignment(0);
    let operation = world.lifecycle.owner().assignment_operations(target)[0];

    // Healthy unchanged observation is admitted.
    let guard = world.lifecycle.begin_new_work(target).await.unwrap();
    assert_eq!(guard.binding().assignment(), target);
    assert_eq!(guard.operation(), operation);
    drop(guard);

    // A transient/corrupt control observation fences admission without
    // inventing terminal identity loss or retiring the exact operation.
    world.proof.set_fail(true);
    assert_eq!(
        world.lifecycle.begin_new_work(target).await.unwrap_err(),
        WriterError::Proof(ProofFailure::SourceUnavailable)
    );
    assert_eq!(
        world.lifecycle.status(target).observation,
        WriterObservation::Unavailable
    );
    assert_eq!(world.lifecycle.owner().snapshot().records, 1);
    assert_eq!(world.lifecycle.owner().snapshot().held.writer_slots(), 1);
    world.proof.set_fail(false);

    // Unreadable then corrupt QPUB also fence without retiring the operation.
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

    // Fresh healthy checks recover the same still-valid operation.
    assert_eq!(
        world.lifecycle.owner().assignment_operations(target),
        vec![operation]
    );
    assert_eq!(world.lifecycle.core_opens(), opens);
    assert_eq!(world.store.puts(), puts);
    let guard = world.lifecycle.begin_new_work(target).await.unwrap();
    assert_eq!(guard.operation(), operation);
    assert_eq!(guard.target(), LocalWriterTarget::Empty);
    drop(guard);

    // Verified revocation is terminal: it retires the exact operation and a
    // later toggle cannot restore that operation identity.
    let revoked = World::new("n7-revoked", false, 2, 2).await;
    assert_eq!(
        revoked.lifecycle.reconcile(target).await.unwrap(),
        WriterObservation::Empty
    );
    let old_operation = revoked.lifecycle.owner().assignment_operations(target)[0];
    revoked.proof.set_enrollment_current(false);
    assert_eq!(
        revoked.lifecycle.begin_new_work(target).await.unwrap_err(),
        WriterError::EnrollmentUnavailable
    );
    assert!(revoked.lifecycle.owner().operation(old_operation).is_none());
    assert_eq!(
        revoked.lifecycle.status(target).observation,
        WriterObservation::Released
    );
    wait_records(&revoked, 0).await;
    assert_eq!(workspace_entries(&revoked.workspace), 0);
    revoked.proof.set_enrollment_current(true);
    assert_eq!(
        revoked.lifecycle.begin_new_work(target).await.unwrap_err(),
        WriterError::NotReady
    );
    assert_eq!(
        revoked.lifecycle.reconcile(target).await.unwrap(),
        WriterObservation::Empty
    );
    let new_operation = revoked.lifecycle.owner().assignment_operations(target)[0];
    assert_ne!(new_operation, old_operation);
    assert_eq!(revoked.lifecycle.core_opens(), 2);
    let guard = revoked.lifecycle.begin_new_work(target).await.unwrap();
    assert_eq!(guard.operation(), new_operation);
    drop(guard);

    // Verified stale desired assignment is terminal and retires the exact
    // operation.
    let stale = World::new("n7-stale", false, 2, 2).await;
    assert_eq!(
        stale.lifecycle.reconcile(target).await.unwrap(),
        WriterObservation::Empty
    );
    let stale_operation = stale.lifecycle.owner().assignment_operations(target)[0];
    stale.proof.set_assignment_in_view(assignment_at(0, 2));
    assert_eq!(
        stale.lifecycle.begin_new_work(target).await.unwrap_err(),
        WriterError::AssignmentMismatch
    );
    assert!(stale.lifecycle.owner().operation(stale_operation).is_none());
    wait_records(&stale, 0).await;
    assert_eq!(workspace_entries(&stale.workspace), 0);
    stale.proof.set_assignment_in_view(assignment_at(0, 1));
    assert_eq!(
        stale.lifecycle.begin_new_work(target).await.unwrap_err(),
        WriterError::NotReady
    );
    assert_eq!(
        stale.lifecycle.reconcile(target).await.unwrap(),
        WriterObservation::Empty
    );
    assert_ne!(
        stale.lifecycle.owner().assignment_operations(target)[0],
        stale_operation
    );

    // Confirmed closed recovery gate is terminal gate loss and retires the
    // operation before a fresh reconcile opens a successor.
    let gate = World::new("n7-gate", false, 2, 2).await;
    assert_eq!(
        gate.lifecycle.reconcile(target).await.unwrap(),
        WriterObservation::Empty
    );
    let gate_operation = gate.lifecycle.owner().assignment_operations(target)[0];
    gate.proof.set_recovery(None);
    assert_eq!(
        gate.lifecycle.begin_new_work(target).await.unwrap_err(),
        WriterError::Recovering
    );
    assert!(gate.lifecycle.owner().operation(gate_operation).is_none());
    wait_records(&gate, 0).await;
    assert_eq!(workspace_entries(&gate.workspace), 0);
    gate.proof.set_recovery(initial_recovery(shard(0)));
    assert_eq!(
        gate.lifecycle.begin_new_work(target).await.unwrap_err(),
        WriterError::NotReady
    );
    assert_eq!(
        gate.lifecycle.reconcile(target).await.unwrap(),
        WriterObservation::Empty
    );
    assert_ne!(
        gate.lifecycle.owner().assignment_operations(target)[0],
        gate_operation
    );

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
    let old_operation = old_pin.operation();
    drop(old_pin);
    owner_wait_released(&limited, old_operation).await;
    assert_eq!(limited.lifecycle.owner().snapshot().records, 0);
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
    let held_operation = pin.operation();
    drop(pin);
    held.lifecycle.shutdown();
    owner_wait_released(&held, held_operation).await;
    assert_eq!(held.lifecycle.owner().snapshot().records, 0);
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
    let cleanup_operation = cleanup.lifecycle.owner().assignment_operations(target)[0];
    cleanup.lifecycle.fail_next_workspace_removal();
    assert_eq!(
        cleanup.lifecycle.cancel(target).unwrap_err(),
        WriterError::CleanupPending
    );
    assert_eq!(
        cleanup.lifecycle.owner().pending_cleanup(target),
        Some(cleanup_operation),
        "failed cleanup retains the exact pending record"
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
    assert_eq!(
        cleanup.lifecycle.owner().pending_cleanup(target),
        Some(cleanup_operation),
        "refused retry keeps the same exact pending record"
    );
    assert_eq!(workspace_entries(&cleanup.workspace), 2);
    cleanup.lifecycle.retry_cleanup(target).unwrap();
    owner_wait_released(&cleanup, cleanup_operation).await;
    assert_eq!(cleanup.lifecycle.owner().pending_cleanup(target), None);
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

// ---------------------------------------------------------------------------
// F1 — verified terminal identity loss retires the exact B2 operation.
// ---------------------------------------------------------------------------

#[tokio::test]
async fn writer_f1_terminal_loss_retires_exact_operation_after_held_pin_and_cleanup_retry() {
    let target = assignment(0);

    // Revoked enrolment with a held pin: the exact operation is retired but
    // its slot, workspace and model pin are retained until the pin ends.
    let revoked = World::new("f1-enroll-pin", false, 1, 1).await;
    assert_eq!(
        revoked.lifecycle.reconcile(target).await.unwrap(),
        WriterObservation::Empty
    );
    let old_operation = revoked.lifecycle.owner().assignment_operations(target)[0];
    let pin = revoked.lifecycle.begin_new_work(target).await.unwrap();
    assert_eq!(revoked.lifecycle.owner().snapshot().held.writer_slots(), 1);
    revoked.proof.set_enrollment_current(false);
    assert_eq!(
        revoked.lifecycle.reconcile(target).await.unwrap_err(),
        WriterError::EnrollmentUnavailable
    );
    assert_eq!(
        revoked
            .lifecycle
            .owner()
            .operation(old_operation)
            .unwrap()
            .phase,
        super::Phase::Retiring
    );
    assert_eq!(revoked.lifecycle.owner().snapshot().held.writer_slots(), 1);
    assert_eq!(revoked.lifecycle.owner().snapshot().peak.writer_slots(), 1);
    assert_eq!(
        revoked.lifecycle.status(target).observation,
        WriterObservation::Unavailable
    );
    assert!(revoked.lifecycle.begin_new_work(target).await.is_err());
    assert_eq!(workspace_entries(&revoked.workspace), 1);
    revoked.proof.set_enrollment_current(true);
    assert_eq!(
        revoked.lifecycle.reconcile(target).await.unwrap_err(),
        WriterError::Capacity,
        "one-slot capacity refuses overlap while the retired pin remains"
    );
    assert_eq!(revoked.lifecycle.core_opens(), 1);
    assert_eq!(revoked.lifecycle.owner().snapshot().held.writer_slots(), 1);
    let pinned_operation = pin.operation();
    assert!(
        revoked
            .lifecycle
            .owner()
            .operation(pinned_operation)
            .is_some()
    );
    drop(pin);
    owner_wait_released(&revoked, pinned_operation).await;
    assert_eq!(revoked.lifecycle.owner().snapshot().records, 0);
    assert_eq!(workspace_entries(&revoked.workspace), 0);
    assert_eq!(revoked.lifecycle.owner().snapshot().held.writer_slots(), 0);
    assert_eq!(
        revoked.lifecycle.status(target).observation,
        WriterObservation::Released
    );
    assert_eq!(
        revoked.lifecycle.reconcile(target).await.unwrap(),
        WriterObservation::Empty
    );
    assert_eq!(revoked.lifecycle.core_opens(), 2);
    let new_operation = revoked.lifecycle.owner().assignment_operations(target)[0];
    assert_ne!(new_operation, old_operation);
    let guard = revoked.lifecycle.begin_new_work(target).await.unwrap();
    assert_eq!(guard.operation(), new_operation);
    drop(guard);
    assert_eq!(revoked.store.puts(), 0);

    // Cleanup failure surfaces quarantine and keeps the charge until the same
    // owned cleanup is verified by an explicit retry.
    let cleanup = World::new("f1-cleanup", false, 2, 2).await;
    assert_eq!(
        cleanup.lifecycle.reconcile(target).await.unwrap(),
        WriterObservation::Empty
    );
    let cleanup_operation = cleanup.lifecycle.owner().assignment_operations(target)[0];
    cleanup.proof.set_enrollment_current(false);
    cleanup.lifecycle.fail_next_cleanup();
    assert_eq!(
        cleanup.lifecycle.reconcile(target).await.unwrap_err(),
        WriterError::CleanupPending
    );
    assert_eq!(
        cleanup.lifecycle.owner().pending_cleanup(target),
        Some(cleanup_operation),
        "injected refusal retains the exact pending record"
    );
    assert!(cleanup.lifecycle.owner().snapshot().cleanup_pending);
    assert!(
        cleanup
            .lifecycle
            .owner()
            .operation(cleanup_operation)
            .is_some()
    );
    assert_eq!(
        cleanup
            .lifecycle
            .owner()
            .operation(cleanup_operation)
            .unwrap()
            .phase,
        super::Phase::Retiring
    );
    assert_ne!(
        cleanup.lifecycle.status(target).observation,
        WriterObservation::Released
    );
    assert_eq!(workspace_entries(&cleanup.workspace), 1);
    cleanup.lifecycle.retry_cleanup(target).unwrap();
    owner_wait_released(&cleanup, cleanup_operation).await;
    assert!(!cleanup.lifecycle.owner().snapshot().cleanup_pending);
    assert_eq!(cleanup.lifecycle.owner().pending_cleanup(target), None);
    assert_eq!(workspace_entries(&cleanup.workspace), 0);
    assert_eq!(
        cleanup.lifecycle.status(target).observation,
        WriterObservation::Released
    );

    // A fresh replacement assignment for the same shard retires the retained
    // older local assignment before admission, respects the held one-slot
    // charge, and opens only after actual release.
    let replaced = World::new("f1-replaced", false, 1, 1).await;
    assert_eq!(
        replaced.lifecycle.reconcile(target).await.unwrap(),
        WriterObservation::Empty
    );
    let replaced_operation = replaced.lifecycle.owner().assignment_operations(target)[0];
    let old_pin = replaced.lifecycle.begin_new_work(target).await.unwrap();
    let new_assignment = assignment_at(0, 2);
    let new_grant = grant_with_recovery(1, 2, 2);
    let new_owner = owner_with_recovery(1, 2);
    let current = replaced.pointer();
    let new_pointer =
        changed(current.install_owner(current.revision(), shard(0), recovery(1), new_owner));
    replaced.proof.set_assignment_in_view(new_assignment);
    replaced.proof.set_desired(vec![new_assignment]);
    replaced.proof.set_grant(Some(new_grant));
    replaced.set_pointer(&new_pointer);
    assert_eq!(
        replaced.lifecycle.reconcile(target).await.unwrap_err(),
        WriterError::AssignmentMismatch
    );
    assert_eq!(
        replaced
            .lifecycle
            .owner()
            .operation(replaced_operation)
            .unwrap()
            .phase,
        super::Phase::Retiring
    );
    assert_eq!(replaced.lifecycle.owner().snapshot().held.writer_slots(), 1);
    assert_eq!(
        replaced
            .lifecycle
            .reconcile(new_assignment)
            .await
            .unwrap_err(),
        WriterError::Capacity
    );
    assert_eq!(replaced.lifecycle.core_opens(), 1);
    assert!(replaced.lifecycle.owner().snapshot().peak.writer_slots() <= 1);
    assert_eq!(
        replaced
            .lifecycle
            .begin_new_work(new_assignment)
            .await
            .unwrap_err(),
        WriterError::NotReady
    );
    let pinned_operation = old_pin.operation();
    assert!(
        replaced
            .lifecycle
            .owner()
            .operation(pinned_operation)
            .is_some()
    );
    drop(old_pin);
    owner_wait_released(&replaced, pinned_operation).await;
    assert_eq!(replaced.lifecycle.owner().snapshot().records, 0);
    assert_eq!(workspace_entries(&replaced.workspace), 0);
    assert_eq!(replaced.lifecycle.owner().snapshot().held.writer_slots(), 0);
    assert_eq!(
        replaced.lifecycle.reconcile(new_assignment).await.unwrap(),
        WriterObservation::Empty
    );
    assert_eq!(replaced.lifecycle.core_opens(), 2);
    let successor = replaced
        .lifecycle
        .owner()
        .assignment_operations(new_assignment)[0];
    assert_ne!(successor, replaced_operation);
    assert!(
        replaced
            .lifecycle
            .owner()
            .assignment_operations(target)
            .is_empty()
    );
    let guard = replaced
        .lifecycle
        .begin_new_work(new_assignment)
        .await
        .unwrap();
    assert_eq!(guard.operation(), successor);
    assert_eq!(guard.binding().assignment(), new_assignment);
    assert_eq!(guard.binding().grant(), new_grant);
    assert_eq!(guard.binding().owner(), new_owner);
    drop(guard);
    assert_eq!(replaced.store.puts(), 0);
}

#[tokio::test]
async fn writer_f1_terminal_authority_seam_classification_retires_exact_loss() {
    let target = assignment(0);
    for (loss, expected, label) in [
        (
            WriterIdentityLoss::Enrollment,
            WriterError::EnrollmentUnavailable,
            "f1-seam-enrollment",
        ),
        (
            WriterIdentityLoss::Placement,
            WriterError::AssignmentMismatch,
            "f1-seam-placement",
        ),
        (
            WriterIdentityLoss::Gate,
            WriterError::Recovering,
            "f1-seam-gate",
        ),
    ] {
        let world = World::new(label, false, 2, 2).await;
        assert_eq!(
            world.lifecycle.reconcile(target).await.unwrap(),
            WriterObservation::Empty
        );
        let old = world.lifecycle.owner().assignment_operations(target)[0];
        world.proof.set_terminal(Some(loss));
        assert_eq!(
            world.lifecycle.reconcile(target).await.unwrap_err(),
            expected
        );
        assert!(world.lifecycle.owner().operation(old).is_none());
        wait_records(&world, 0).await;
        assert_eq!(workspace_entries(&world.workspace), 0);
        assert_eq!(
            world.lifecycle.status(target).observation,
            WriterObservation::Released
        );
        world.proof.set_terminal(None);
        assert_eq!(
            world.lifecycle.reconcile(target).await.unwrap(),
            WriterObservation::Empty
        );
        assert_ne!(
            world.lifecycle.owner().assignment_operations(target)[0],
            old
        );
        assert_eq!(world.store.puts(), 0);
    }
}

#[tokio::test]
async fn writer_f1_post_open_barrier_revalidation_retires_hydrated_operation() {
    let target = assignment(0);
    let world = World::new("f1-post-open", true, 2, 2).await;
    let (arrived, release) = world.lifecycle.arm_post_open_pause();
    let lifecycle = Arc::clone(&world.lifecycle);
    let proof = Arc::clone(&world.proof);
    let reconcile = async move { lifecycle.reconcile(target).await };
    let (result, ()) = tokio::join!(reconcile, async move {
        arrived.await.expect("post-open barrier");
        proof.set_enrollment_current(false);
        release.send(()).expect("release post-open barrier");
    });
    assert_eq!(result.unwrap_err(), WriterError::EnrollmentUnavailable);
    assert_eq!(world.lifecycle.core_opens(), 1);
    assert_eq!(
        world.lifecycle.status(target).observation,
        WriterObservation::Released
    );
    wait_records(&world, 0).await;
    assert_eq!(workspace_entries(&world.workspace), 0);
    assert_eq!(world.store.puts(), 0);
}

// ---------------------------------------------------------------------------
// F2 — valid D04 recovery base preservation and writer-only classification.
// ---------------------------------------------------------------------------

#[tokio::test]
async fn writer_f2_valid_recovery_rollover_empty_and_committed_preserves_state() {
    let target = assignment(0);
    for committed in [false, true] {
        let (world, prepared_check) = if committed {
            let fake = Arc::new(FakeObjectStore::immutable());
            let temp = temp_workspace("f2-committed-prepare");
            let workspace = temp.path().to_path_buf();
            let prepared =
                prepare_generation(&fake, &workspace, &[("a", "alpha")], Some("idem-d05f-f2"))
                    .await;
            let world = World::from_parts(
                temp_workspace("f2-committed-world"),
                Arc::clone(&fake),
                prepared.clone(),
                true,
                2,
                2,
                false,
            );
            (world, Some(prepared))
        } else {
            (World::new("f2-empty-world", false, 2, 2).await, None)
        };
        let expected = if committed {
            WriterObservation::Ready
        } else {
            WriterObservation::Empty
        };
        assert_eq!(world.lifecycle.reconcile(target).await.unwrap(), expected);
        let opens = world.lifecycle.core_opens();
        let old_operation = world.lifecycle.owner().assignment_operations(target)[0];
        let old_pointer = world.pointer();
        let old_committed = old_pointer.committed();
        let old_guard = world.lifecycle.begin_new_work(target).await.unwrap();
        let old_target = old_guard.target();
        drop(old_guard);

        let new_pointer = recovered_pointer(&old_pointer, 1, 1);
        assert_eq!(new_pointer.committed(), old_committed);
        assert_eq!(new_pointer.recovery_generation(), recovery(2));
        assert_eq!(
            new_pointer.recovery_operation(),
            Some(RecoveryOperationId::from_source(recovery(1)).unwrap())
        );
        let new_grant = grant_with_recovery(2, 1, 1);
        let new_owner = owner_with_recovery(2, 1);
        assert_eq!(new_pointer.owner(), Some(new_owner));
        world.proof.set_recovery(completed_recovery(shard(0), 1));
        world.proof.set_grant(Some(new_grant));
        world.set_pointer(&new_pointer);
        world.store.reset();

        // The old binding's new-work gate refuses the successor and retires the
        // exact old operation; only a subsequent reconcile opens the new base.
        assert_eq!(
            world.lifecycle.begin_new_work(target).await.unwrap_err(),
            WriterError::NotReady
        );
        assert!(world.lifecycle.owner().operation(old_operation).is_none());
        assert_eq!(world.lifecycle.core_opens(), opens);
        assert_eq!(
            world.lifecycle.status(target).observation,
            WriterObservation::Released
        );
        assert_eq!(workspace_entries(&world.workspace), 0);

        assert_eq!(world.lifecycle.reconcile(target).await.unwrap(), expected);
        assert_eq!(world.lifecycle.core_opens(), opens + 1);
        assert_eq!(world.store.puts(), 0);
        let new_operation = world.lifecycle.owner().assignment_operations(target)[0];
        assert_ne!(new_operation, old_operation);
        let guard = world.lifecycle.begin_new_work(target).await.unwrap();
        assert_eq!(guard.operation(), new_operation);
        assert_eq!(guard.binding().grant(), new_grant);
        assert_eq!(guard.binding().owner(), new_owner);
        assert_eq!(
            guard.target(),
            old_target,
            "complete base descriptor preserved"
        );
        if let Some(prepared) = &prepared_check {
            let remote = RemoteGeneration::new(
                prepared.candidate().generation(),
                prepared.candidate().manifest(),
            )
            .unwrap();
            guard
                .with_writer(|writer| {
                    assert_eq!(
                        writer.confirmed_base(),
                        &RemoteBaseGeneration::Committed(remote)
                    );
                    assert_eq!(
                        query(&writer.reader().unwrap(), "alpha"),
                        vec!["a".to_owned()]
                    );
                    let request = MutationRequest::insert(document("r", "replay"))
                        .with_idempotency_key(IdempotencyKey::new("idem-d05f-f2").unwrap());
                    let replay = writer.apply(request).unwrap();
                    assert!(replay.replayed, "mutation state preserved across recovery");
                    assert_eq!(
                        query(&writer.reader().unwrap(), "alpha"),
                        vec!["a".to_owned()]
                    );
                })
                .unwrap();
        } else {
            assert!(guard.is_empty());
            guard
                .with_writer(|writer| {
                    assert_eq!(writer.confirmed_base(), &RemoteBaseGeneration::Empty);
                })
                .unwrap();
        }
        drop(guard);

        // Stale/regressive authority is rejected without opening or replacing
        // the current successor.
        world.proof.set_recovery(initial_recovery(shard(0)));
        world.proof.set_grant(Some(grant_at(1)));
        world.set_pointer(&old_pointer);
        assert_eq!(
            world.lifecycle.reconcile(target).await.unwrap_err(),
            WriterError::RegressiveAuthority
        );
        assert!(world.lifecycle.owner().operation(new_operation).is_none());
        assert_eq!(world.lifecycle.core_opens(), opens + 1);
        assert_eq!(workspace_entries(&world.workspace), 0);
        assert_eq!(world.store.puts(), 0);
    }
}

#[tokio::test]
async fn writer_f2_held_pin_successor_waits_for_capacity_and_release() {
    let target = assignment(0);
    let world = World::new("f2-capacity", false, 1, 1).await;
    assert_eq!(
        world.lifecycle.reconcile(target).await.unwrap(),
        WriterObservation::Empty
    );
    let old_operation = world.lifecycle.owner().assignment_operations(target)[0];
    let old_pin = world.lifecycle.begin_new_work(target).await.unwrap();
    let old_pointer = world.pointer();
    let new_pointer = recovered_pointer(&old_pointer, 1, 1);
    let new_grant = grant_with_recovery(2, 1, 1);
    let new_owner = owner_with_recovery(2, 1);
    world.proof.set_recovery(completed_recovery(shard(0), 1));
    world.proof.set_grant(Some(new_grant));
    world.set_pointer(&new_pointer);

    assert_eq!(
        world.lifecycle.reconcile(target).await.unwrap_err(),
        WriterError::Capacity
    );
    assert_eq!(world.lifecycle.core_opens(), 1);
    assert_eq!(world.lifecycle.owner().snapshot().held.writer_slots(), 1);
    assert!(world.lifecycle.owner().snapshot().peak.writer_slots() <= 1);
    assert_eq!(
        world
            .lifecycle
            .owner()
            .operation(old_operation)
            .unwrap()
            .phase,
        super::Phase::Retiring
    );
    assert_eq!(
        world.lifecycle.begin_new_work(target).await.unwrap_err(),
        WriterError::NotReady
    );
    assert_eq!(workspace_entries(&world.workspace), 1);
    let old_operation = old_pin.operation();
    drop(old_pin);
    owner_wait_released(&world, old_operation).await;
    assert_eq!(world.lifecycle.owner().snapshot().records, 0);
    assert_eq!(workspace_entries(&world.workspace), 0);
    assert_eq!(world.lifecycle.owner().snapshot().held.writer_slots(), 0);
    assert_eq!(
        world.lifecycle.reconcile(target).await.unwrap(),
        WriterObservation::Empty
    );
    assert_eq!(world.lifecycle.core_opens(), 2);
    let new_operation = world.lifecycle.owner().assignment_operations(target)[0];
    assert_ne!(new_operation, old_operation);
    let guard = world.lifecycle.begin_new_work(target).await.unwrap();
    assert_eq!(guard.operation(), new_operation);
    assert_eq!(guard.binding().grant(), new_grant);
    assert_eq!(guard.binding().owner(), new_owner);
    drop(guard);
    assert_eq!(world.store.puts(), 0);
}

#[tokio::test]
async fn writer_f2_same_authority_divergence_regression_and_pointer_anomaly_reject() {
    let target = assignment(0);
    let fake = Arc::new(FakeObjectStore::immutable());
    let temp = temp_workspace("f2-neg-prepare");
    let workspace = temp.path().to_path_buf();
    let prepared = prepare_generation(&fake, &workspace, &[("a", "alpha")], None).await;

    // Same-authority committed generation with a different complete descriptor
    // is divergence, retires the old operation and opens nothing.
    let descriptor = World::from_parts(
        temp_workspace("f2-neg-descriptor"),
        Arc::clone(&fake),
        prepared.clone(),
        true,
        2,
        2,
        false,
    );
    assert_eq!(
        descriptor.lifecycle.reconcile(target).await.unwrap(),
        WriterObservation::Ready
    );
    let descriptor_operation = descriptor.lifecycle.owner().assignment_operations(target)[0];
    let base = owner_pointer(shard(0), owner_at(1));
    let committed = CommittedGeneration::new(
        generation(prepared.candidate().generation()),
        prepared.candidate().manifest(),
        publication(0xcc),
        ContentDescriptor::of(b"writer-intent"),
    )
    .unwrap();
    let alternate = changed(base.publish_generation(
        base.revision(),
        shard(0),
        recovery(1),
        owner_at(1),
        None,
        committed,
    ));
    assert_ne!(alternate, descriptor.pointer());
    descriptor.set_pointer(&alternate);
    assert_eq!(
        descriptor.lifecycle.reconcile(target).await.unwrap_err(),
        WriterError::DivergentEqualGeneration
    );
    assert!(
        descriptor
            .lifecycle
            .owner()
            .operation(descriptor_operation)
            .is_none()
    );
    assert_eq!(descriptor.lifecycle.core_opens(), 1);
    assert_eq!(workspace_entries(&descriptor.workspace), 0);
    assert!(descriptor.lifecycle.begin_new_work(target).await.is_err());
    assert_eq!(descriptor.store.puts(), 0);

    // Committed-to-Empty target regression is rejected.
    let regression = World::from_parts(
        temp_workspace("f2-neg-regression"),
        Arc::clone(&fake),
        prepared.clone(),
        true,
        2,
        2,
        false,
    );
    assert_eq!(
        regression.lifecycle.reconcile(target).await.unwrap(),
        WriterObservation::Ready
    );
    let regression_operation = regression.lifecycle.owner().assignment_operations(target)[0];
    regression.set_pointer(&owner_pointer(shard(0), owner_at(1)));
    assert_eq!(
        regression.lifecycle.reconcile(target).await.unwrap_err(),
        WriterError::TargetRegression
    );
    assert!(
        regression
            .lifecycle
            .owner()
            .operation(regression_operation)
            .is_none()
    );
    assert_eq!(regression.lifecycle.core_opens(), 1);
    assert_eq!(workspace_entries(&regression.workspace), 0);
    assert!(regression.lifecycle.begin_new_work(target).await.is_err());
    assert_eq!(regression.store.puts(), 0);

    // An unexpected pointer revision with identical authority and complete
    // target is also divergence.
    let revision_anomaly = World::from_parts(
        temp_workspace("f2-neg-revision"),
        Arc::clone(&fake),
        prepared.clone(),
        true,
        2,
        2,
        false,
    );
    assert_eq!(
        revision_anomaly.lifecycle.reconcile(target).await.unwrap(),
        WriterObservation::Ready
    );
    let revision_operation = revision_anomaly
        .lifecycle
        .owner()
        .assignment_operations(target)[0];
    let current = revision_anomaly.pointer();
    let bumped = PublicationPointer::test_normal(
        shard(0),
        current.revision().get() + 1,
        1,
        current.committed(),
    );
    assert_eq!(bumped.owner(), current.owner());
    assert_eq!(bumped.committed(), current.committed());
    revision_anomaly.set_pointer(&bumped);
    assert_eq!(
        revision_anomaly
            .lifecycle
            .reconcile(target)
            .await
            .unwrap_err(),
        WriterError::DivergentEqualGeneration
    );
    assert!(
        revision_anomaly
            .lifecycle
            .owner()
            .operation(revision_operation)
            .is_none()
    );
    assert_eq!(revision_anomaly.lifecycle.core_opens(), 1);
    assert_eq!(workspace_entries(&revision_anomaly.workspace), 0);
    assert_eq!(revision_anomaly.store.puts(), 0);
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
    let operation = world.lifecycle.owner().assignment_operations(target)[0];
    let workspace_before = workspace_entries(&world.workspace);
    assert_eq!(workspace_before, 1);
    world.lifecycle.fail_next_cleanup();
    assert_eq!(
        world.lifecycle.cancel(target).unwrap_err(),
        WriterError::CleanupPending
    );
    assert_eq!(
        world.lifecycle.owner().pending_cleanup(target),
        Some(operation)
    );
    assert!(world.lifecycle.owner().snapshot().cleanup_pending);
    assert_eq!(workspace_entries(&world.workspace), workspace_before);
    assert_ne!(
        world.lifecycle.status(target).observation,
        WriterObservation::Released
    );
    // The exact owned cleanup is retried and only then releases the charge.
    world.lifecycle.fail_next_cleanup();
    assert_eq!(
        world.lifecycle.retry_cleanup(target).unwrap_err(),
        WriterError::CleanupPending
    );
    assert_eq!(
        world.lifecycle.owner().pending_cleanup(target),
        Some(operation)
    );
    world.lifecycle.retry_cleanup(target).unwrap();
    owner_wait_released(&world, operation).await;
    assert_eq!(world.lifecycle.owner().pending_cleanup(target), None);
    assert!(!world.lifecycle.owner().snapshot().cleanup_pending);
    assert_eq!(workspace_entries(&world.workspace), 0);
    assert_eq!(
        world.lifecycle.status(target).observation,
        WriterObservation::Released
    );
}

#[derive(Clone, Copy, Debug)]
enum WriterEntry {
    Reconcile,
    BeginNewWork,
}

#[tokio::test]
async fn writer_f3_lower_committed_generation_rejects_both_entry_points_and_retry() {
    let target = assignment(0);
    for (entry, label) in [
        (WriterEntry::Reconcile, "f3-lower-reconcile"),
        (WriterEntry::BeginNewWork, "f3-lower-new-work"),
    ] {
        let pair = PreparedPair::new(label).await;
        let world = pair.world(label, 2, 2);
        assert_eq!(
            world.lifecycle.reconcile(target).await.unwrap(),
            WriterObservation::Ready
        );
        let opens = world.lifecycle.core_opens();
        let old_operation = world.lifecycle.owner().assignment_operations(target)[0];
        let installed_pointer = world.pointer();
        assert_eq!(installed_pointer.revision(), revision(4));
        assert_eq!(installed_pointer.committed(), Some(pair.second_descriptor));
        assert_eq!(
            world
                .lifecycle
                .begin_new_work(target)
                .await
                .unwrap()
                .target()
                .generation(),
            Some(generation(2))
        );

        let stale = PublicationPointer::test_normal(
            shard(0),
            installed_pointer.revision().get() + 1,
            1,
            Some(pair.first),
        );
        assert_eq!(stale.shard(), shard(0));
        assert_eq!(stale.revision(), revision(5));
        assert_eq!(stale.state(), PointerState::Normal);
        assert_eq!(stale.recovery_generation(), recovery(1));
        assert_eq!(stale.recovery_operation(), None);
        assert_eq!(stale.owner(), Some(owner_at(1)));
        assert_eq!(stale.committed(), Some(pair.first));
        assert!(stale.revision() > installed_pointer.revision());
        assert_ne!(stale.committed(), installed_pointer.committed());
        let stale_bytes = stale.encode().unwrap();
        let decoded = PublicationPointer::decode(&stale_bytes, shard(0)).unwrap();
        assert_eq!(decoded, stale, "canonical stale QPUB decodes exactly");
        world
            .fake
            .insert_raw(&pointer_key(shard(0)).unwrap(), &stale_bytes);
        world.store.reset();

        match entry {
            WriterEntry::Reconcile => {
                assert_eq!(
                    world.lifecycle.reconcile(target).await.unwrap_err(),
                    WriterError::RegressiveAuthority
                );
            }
            WriterEntry::BeginNewWork => {
                assert_eq!(
                    world.lifecycle.begin_new_work(target).await.unwrap_err(),
                    WriterError::RegressiveAuthority
                );
            }
        }
        wait_records(&world, 0).await;
        assert!(world.lifecycle.owner().operation(old_operation).is_none());
        assert_eq!(world.lifecycle.core_opens(), opens, "no older Core open");
        assert_eq!(world.store.data_gets(), 0, "no data transfer");
        assert_eq!(world.store.puts(), 0, "no upload");
        assert_eq!(world.store.qpub_gets(), 1, "one bounded QPUB GET");
        assert_eq!(workspace_entries(&world.workspace), 0);
        assert_eq!(world.lifecycle.owner().snapshot().held.writer_slots(), 0);
        assert_not_ready_or_empty(world.lifecycle.status(target));

        // Repeated stale QPUB after verified release still cannot reopen the
        // older base through the provisional path.
        world.store.reset();
        let opens_now = world.lifecycle.core_opens();
        assert_eq!(
            world.lifecycle.reconcile(target).await.unwrap_err(),
            WriterError::RegressiveAuthority
        );
        wait_records(&world, 0).await;
        assert_eq!(world.lifecycle.core_opens(), opens_now);
        assert_eq!(world.store.data_gets(), 0);
        assert_eq!(world.store.puts(), 0);
        assert_eq!(world.store.qpub_gets(), 1);
        assert_eq!(workspace_entries(&world.workspace), 0);
        assert_eq!(world.lifecycle.owner().snapshot().held.writer_slots(), 0);
        assert!(!world.lifecycle.owner().snapshot().cleanup_pending);
        assert_not_ready_or_empty(world.lifecycle.status(target));

        // Restoring the legitimate pointer performs one fresh exact open with
        // independent document results and no upload.
        world.set_pointer(&installed_pointer);
        world.store.reset();
        assert_eq!(
            world.lifecycle.reconcile(target).await.unwrap(),
            WriterObservation::Ready
        );
        assert_eq!(world.lifecycle.core_opens(), opens_now + 1);
        assert!(world.store.data_gets() > 0);
        assert_eq!(world.store.puts(), 0);
        let new_operation = world.lifecycle.owner().assignment_operations(target)[0];
        assert_ne!(new_operation, old_operation);
        let guard = world.lifecycle.begin_new_work(target).await.unwrap();
        assert_eq!(guard.operation(), new_operation);
        assert_eq!(guard.target().generation(), Some(generation(2)));
        guard
            .with_writer(|writer| {
                let reader = writer.reader().unwrap();
                assert_eq!(query(&reader, "alpha"), vec!["a".to_owned()]);
                assert_eq!(query(&reader, "beta"), vec!["b".to_owned()]);
            })
            .unwrap();
        drop(guard);
        assert_eq!(world.store.puts(), 0);
    }
}

#[tokio::test]
async fn writer_f3_non_advancing_pointer_revision_rejects_higher_generation() {
    let target = assignment(0);
    for (entry, entry_label) in [
        (WriterEntry::Reconcile, "reconcile"),
        (WriterEntry::BeginNewWork, "new-work"),
    ] {
        for (candidate_revision, revision_label) in [(50_u64, "equal"), (49_u64, "lower")] {
            let label = format!("f3-rev-{entry_label}-{revision_label}");
            let pair = PreparedPair::new(&label).await;
            let gen1_high = PublicationPointer::test_normal(shard(0), 50, 1, Some(pair.first));
            let world = pair.world_with_pointer(&label, &gen1_high, 2, 2);
            assert_eq!(
                world.lifecycle.reconcile(target).await.unwrap(),
                WriterObservation::Ready
            );
            let opens = world.lifecycle.core_opens();
            let old_operation = world.lifecycle.owner().assignment_operations(target)[0];
            let installed = world.pointer();
            assert_eq!(installed.revision(), revision(50));
            assert_eq!(installed.committed(), Some(pair.first));
            let guard = world.lifecycle.begin_new_work(target).await.unwrap();
            assert_eq!(guard.target().generation(), Some(generation(1)));
            drop(guard);

            let non_advancing = PublicationPointer::test_normal(
                shard(0),
                candidate_revision,
                1,
                Some(pair.second_descriptor),
            );
            assert_eq!(non_advancing.revision(), revision(candidate_revision));
            assert_eq!(non_advancing.committed(), Some(pair.second_descriptor));
            assert_eq!(non_advancing.owner(), Some(owner_at(1)));
            assert_eq!(non_advancing.recovery_generation(), recovery(1));
            assert!(non_advancing.revision() <= installed.revision());
            let bytes = non_advancing.encode().unwrap();
            assert_eq!(
                PublicationPointer::decode(&bytes, shard(0)).unwrap(),
                non_advancing
            );
            world
                .fake
                .insert_raw(&pointer_key(shard(0)).unwrap(), &bytes);
            world.store.reset();

            match entry {
                WriterEntry::Reconcile => {
                    assert_eq!(
                        world.lifecycle.reconcile(target).await.unwrap_err(),
                        WriterError::RegressiveAuthority
                    );
                }
                WriterEntry::BeginNewWork => {
                    assert_eq!(
                        world.lifecycle.begin_new_work(target).await.unwrap_err(),
                        WriterError::RegressiveAuthority
                    );
                }
            }
            wait_records(&world, 0).await;
            assert!(world.lifecycle.owner().operation(old_operation).is_none());
            assert_eq!(world.lifecycle.core_opens(), opens);
            assert_eq!(world.store.data_gets(), 0);
            assert_eq!(world.store.puts(), 0);
            assert_eq!(world.store.qpub_gets(), 1);
            assert_eq!(workspace_entries(&world.workspace), 0);
            assert_eq!(world.lifecycle.owner().snapshot().held.writer_slots(), 0);
            assert_not_ready_or_empty(world.lifecycle.status(target));

            // A genuinely advancing revision for the higher committed target
            // remains an accepted successor control.
            let legitimate =
                PublicationPointer::test_normal(shard(0), 51, 1, Some(pair.second_descriptor));
            world.set_pointer(&legitimate);
            world.store.reset();
            assert_eq!(
                world.lifecycle.reconcile(target).await.unwrap(),
                WriterObservation::Ready
            );
            assert_eq!(world.lifecycle.core_opens(), opens + 1);
            assert!(world.store.data_gets() > 0);
            assert_eq!(world.store.puts(), 0);
            let fresh = world.lifecycle.begin_new_work(target).await.unwrap();
            assert_eq!(fresh.target().generation(), Some(generation(2)));
            fresh
                .with_writer(|writer| {
                    let reader = writer.reader().unwrap();
                    assert_eq!(query(&reader, "alpha"), vec!["a".to_owned()]);
                    assert_eq!(query(&reader, "beta"), vec!["b".to_owned()]);
                })
                .unwrap();
            drop(fresh);
            assert_eq!(world.store.puts(), 0);
        }
    }
}

#[tokio::test]
async fn writer_f3_valid_empty_to_generation_pair_and_unchanged_reuse() {
    let target = assignment(0);
    let pair = PreparedPair::new("f3-valid-progression").await;
    let empty = owner_pointer(shard(0), owner_at(1));
    let world = pair.world_with_pointer("f3-valid-world", &empty, 2, 2);
    assert_eq!(
        world.lifecycle.reconcile(target).await.unwrap(),
        WriterObservation::Empty
    );
    assert_eq!(world.lifecycle.core_opens(), 1);

    world.set_pointer(&pair.legal_first);
    assert_eq!(
        world.lifecycle.reconcile(target).await.unwrap(),
        WriterObservation::Ready
    );
    assert_eq!(world.lifecycle.core_opens(), 2);
    let first_guard = world.lifecycle.begin_new_work(target).await.unwrap();
    assert_eq!(first_guard.target().generation(), Some(generation(1)));
    first_guard
        .with_writer(|writer| {
            let reader = writer.reader().unwrap();
            assert_eq!(query(&reader, "alpha"), vec!["a".to_owned()]);
            assert!(query(&reader, "beta").is_empty());
        })
        .unwrap();
    drop(first_guard);

    // Unchanged reconciliation reuses the healthy binding without Core or data
    // work and performs only one bounded QPUB GET.
    world.store.reset();
    assert_eq!(
        world.lifecycle.reconcile(target).await.unwrap(),
        WriterObservation::Ready
    );
    assert_eq!(world.lifecycle.core_opens(), 2);
    assert_eq!(world.store.qpub_gets(), 1);
    assert_eq!(world.store.data_gets(), 0);
    assert_eq!(world.store.puts(), 0);

    world.set_pointer(&pair.legal_second);
    assert_eq!(
        world.lifecycle.reconcile(target).await.unwrap(),
        WriterObservation::Ready
    );
    assert_eq!(world.lifecycle.core_opens(), 3);
    let second_guard = world.lifecycle.begin_new_work(target).await.unwrap();
    assert_eq!(second_guard.target().generation(), Some(generation(2)));
    second_guard
        .with_writer(|writer| {
            let reader = writer.reader().unwrap();
            assert_eq!(query(&reader, "alpha"), vec!["a".to_owned()]);
            assert_eq!(query(&reader, "beta"), vec!["b".to_owned()]);
        })
        .unwrap();
    drop(second_guard);
    assert_eq!(world.store.puts(), 0);
}

#[tokio::test]
async fn writer_f3_regressive_held_pin_one_slot_capacity_and_cleanup_retry() {
    let target = assignment(0);

    // Held pin with one slot retains the retiring charge and workspace while
    // refusing overlap; after release the retained floor still refuses stale.
    let pair = PreparedPair::new("f3-held-pin").await;
    let world = pair.world("f3-held-pin-world", 1, 1);
    assert_eq!(
        world.lifecycle.reconcile(target).await.unwrap(),
        WriterObservation::Ready
    );
    let opens = world.lifecycle.core_opens();
    let old_operation = world.lifecycle.owner().assignment_operations(target)[0];
    let pin = world.lifecycle.begin_new_work(target).await.unwrap();
    let stale = PublicationPointer::test_normal(shard(0), 5, 1, Some(pair.first));
    world.set_pointer(&stale);
    world.store.reset();
    assert_eq!(
        world.lifecycle.reconcile(target).await.unwrap_err(),
        WriterError::RegressiveAuthority
    );
    assert_eq!(
        world
            .lifecycle
            .owner()
            .operation(old_operation)
            .unwrap()
            .phase,
        super::Phase::Retiring
    );
    assert_eq!(world.lifecycle.owner().snapshot().held.writer_slots(), 1);
    assert_eq!(world.lifecycle.owner().snapshot().peak.writer_slots(), 1);
    assert_eq!(world.lifecycle.core_opens(), opens);
    assert_eq!(world.store.data_gets(), 0);
    assert_eq!(world.store.puts(), 0);
    assert_eq!(workspace_entries(&world.workspace), 1);
    assert_not_ready_or_empty(world.lifecycle.status(target));

    // Legitimate generation 2 cannot overlap the held one-slot charge.
    world.set_pointer(&pair.legal_second);
    world.store.reset();
    assert_eq!(
        world.lifecycle.reconcile(target).await.unwrap_err(),
        WriterError::Capacity
    );
    assert_eq!(world.lifecycle.core_opens(), opens);
    assert_eq!(world.store.data_gets(), 0);
    let pin_operation = pin.operation();
    assert_eq!(workspace_entries(&world.workspace), 1);
    drop(pin);
    owner_wait_released(&world, pin_operation).await;
    assert_eq!(world.lifecycle.owner().snapshot().records, 0);
    assert_eq!(workspace_entries(&world.workspace), 0);
    assert_eq!(world.lifecycle.owner().snapshot().held.writer_slots(), 0);

    // The floor still refuses stale generation 1 after full release.
    world.set_pointer(&stale);
    world.store.reset();
    assert_eq!(
        world.lifecycle.reconcile(target).await.unwrap_err(),
        WriterError::RegressiveAuthority
    );
    wait_records(&world, 0).await;
    assert_eq!(world.lifecycle.core_opens(), opens);
    assert_eq!(world.store.data_gets(), 0);
    assert_eq!(world.store.puts(), 0);
    assert_eq!(world.store.qpub_gets(), 1);
    assert_eq!(workspace_entries(&world.workspace), 0);
    assert_eq!(world.lifecycle.owner().snapshot().held.writer_slots(), 0);
    assert_not_ready_or_empty(world.lifecycle.status(target));

    // Cleanup failure surfaces quarantine and keeps the charge until explicit
    // verified retry; the stale floor remains afterwards.
    let cleanup_pair = PreparedPair::new("f3-cleanup").await;
    let cleanup = cleanup_pair.world("f3-cleanup-world", 2, 2);
    assert_eq!(
        cleanup.lifecycle.reconcile(target).await.unwrap(),
        WriterObservation::Ready
    );
    let cleanup_opens = cleanup.lifecycle.core_opens();
    let cleanup_operation = cleanup.lifecycle.owner().assignment_operations(target)[0];
    let cleanup_stale = PublicationPointer::test_normal(shard(0), 5, 1, Some(cleanup_pair.first));
    cleanup.set_pointer(&cleanup_stale);
    cleanup.lifecycle.fail_next_cleanup();
    cleanup.store.reset();
    assert_eq!(
        cleanup.lifecycle.reconcile(target).await.unwrap_err(),
        WriterError::CleanupPending
    );
    assert_eq!(
        cleanup.lifecycle.owner().pending_cleanup(target),
        Some(cleanup_operation),
        "first cleanup refusal retains the exact pending record"
    );
    assert!(cleanup.lifecycle.owner().snapshot().cleanup_pending);
    assert_eq!(
        cleanup
            .lifecycle
            .owner()
            .operation(cleanup_operation)
            .unwrap()
            .phase,
        super::Phase::Retiring
    );
    assert_eq!(cleanup.lifecycle.owner().snapshot().held.writer_slots(), 1);
    assert_eq!(cleanup.lifecycle.core_opens(), cleanup_opens);
    assert_eq!(cleanup.store.data_gets(), 0);
    assert_eq!(cleanup.store.puts(), 0);
    assert_eq!(workspace_entries(&cleanup.workspace), 1);
    assert_not_ready_or_empty(cleanup.lifecycle.status(target));
    cleanup.lifecycle.retry_cleanup(target).unwrap();
    owner_wait_released(&cleanup, cleanup_operation).await;
    assert!(!cleanup.lifecycle.owner().snapshot().cleanup_pending);
    assert_eq!(cleanup.lifecycle.owner().pending_cleanup(target), None);
    assert_eq!(workspace_entries(&cleanup.workspace), 0);
    assert_eq!(cleanup.lifecycle.owner().snapshot().held.writer_slots(), 0);
    assert_eq!(
        cleanup.lifecycle.status(target).observation,
        WriterObservation::Released
    );

    cleanup.store.reset();
    assert_eq!(
        cleanup.lifecycle.reconcile(target).await.unwrap_err(),
        WriterError::RegressiveAuthority
    );
    wait_records(&cleanup, 0).await;
    assert_eq!(cleanup.lifecycle.core_opens(), cleanup_opens);
    assert_eq!(cleanup.store.data_gets(), 0);
    assert_eq!(cleanup.store.puts(), 0);
    assert_eq!(cleanup.store.qpub_gets(), 1);
    assert_eq!(workspace_entries(&cleanup.workspace), 0);
    assert_not_ready_or_empty(cleanup.lifecycle.status(target));

    // A provisional stale refusal whose cleanup fails surfaces quarantine and
    // retains its transient charge until the explicit owned retry.
    cleanup.lifecycle.fail_next_cleanup();
    cleanup.store.reset();
    assert_eq!(
        cleanup.lifecycle.reconcile(target).await.unwrap_err(),
        WriterError::CleanupPending
    );
    let provisional_operation = cleanup.lifecycle.owner().assignment_operations(target)[0];
    assert_eq!(
        cleanup.lifecycle.owner().pending_cleanup(target),
        Some(provisional_operation),
        "provisional cleanup refusal retains the exact transient record"
    );
    assert!(cleanup.lifecycle.owner().snapshot().cleanup_pending);
    assert_eq!(cleanup.lifecycle.owner().snapshot().records, 1);
    assert_eq!(cleanup.lifecycle.owner().snapshot().held.writer_slots(), 1);
    assert_eq!(cleanup.lifecycle.core_opens(), cleanup_opens);
    assert_eq!(cleanup.store.data_gets(), 0);
    assert_eq!(cleanup.store.puts(), 0);
    assert_eq!(cleanup.store.qpub_gets(), 1);
    assert_eq!(workspace_entries(&cleanup.workspace), 0);
    assert_not_ready_or_empty(cleanup.lifecycle.status(target));
    cleanup.lifecycle.retry_cleanup(target).unwrap();
    owner_wait_released(&cleanup, provisional_operation).await;
    assert!(!cleanup.lifecycle.owner().snapshot().cleanup_pending);
    assert_eq!(cleanup.lifecycle.owner().pending_cleanup(target), None);
    assert_eq!(cleanup.lifecycle.owner().snapshot().held.writer_slots(), 0);
    assert_eq!(cleanup.store.puts(), 0);

    cleanup.set_pointer(&cleanup_pair.legal_second);
    cleanup.store.reset();
    assert_eq!(
        cleanup.lifecycle.reconcile(target).await.unwrap(),
        WriterObservation::Ready
    );
    assert_eq!(cleanup.lifecycle.core_opens(), cleanup_opens + 1);
    assert_eq!(cleanup.store.puts(), 0);
}

#[tokio::test]
async fn writer_f3_same_shard_replacement_transfers_floor_and_foreign_shard_is_untouched() {
    let target = assignment(0);
    let pair = PreparedPair::new("f3-replacement").await;
    let world = pair.world("f3-replacement-world", 2, 2);
    assert_eq!(
        world.lifecycle.reconcile(target).await.unwrap(),
        WriterObservation::Ready
    );
    let opens = world.lifecycle.core_opens();
    let old_operation = world.lifecycle.owner().assignment_operations(target)[0];

    let new_assignment = assignment_at(0, 2);
    let new_grant = grant_with_recovery(1, 2, 2);
    let new_owner = owner_with_recovery(1, 2);
    let current = world.pointer();
    let replacement =
        changed(current.install_owner(current.revision(), shard(0), recovery(1), new_owner));
    assert_eq!(replacement.revision(), revision(5));
    assert_eq!(replacement.committed(), Some(pair.second_descriptor));
    world.proof.set_assignment_in_view(new_assignment);
    world.proof.set_desired(vec![new_assignment]);
    world.proof.set_grant(Some(new_grant));
    world.set_pointer(&replacement);
    world.store.reset();

    assert_eq!(
        world.lifecycle.reconcile(new_assignment).await.unwrap(),
        WriterObservation::Ready
    );
    assert_eq!(world.lifecycle.core_opens(), opens + 1);
    assert_eq!(world.store.puts(), 0);
    owner_wait_released(&world, old_operation).await;
    assert!(
        world
            .lifecycle
            .owner()
            .assignment_operations(target)
            .is_empty()
    );
    let new_operation = world
        .lifecycle
        .owner()
        .assignment_operations(new_assignment)[0];
    assert_ne!(new_operation, old_operation);

    // A lower generated base under the replacement authority is regressive
    // even at a higher pointer revision and unchanged complete authority.
    let stale_base = PublicationPointer::test_normal(shard(0), 50, 1, Some(pair.first));
    let stale =
        changed(stale_base.install_owner(stale_base.revision(), shard(0), recovery(1), new_owner));
    assert_eq!(stale.revision(), revision(51));
    assert_eq!(stale.owner(), Some(new_owner));
    assert_eq!(stale.committed(), Some(pair.first));
    world.set_pointer(&stale);
    world.store.reset();
    assert_eq!(
        world.lifecycle.reconcile(new_assignment).await.unwrap_err(),
        WriterError::RegressiveAuthority
    );
    wait_records(&world, 0).await;
    assert_eq!(world.lifecycle.core_opens(), opens + 1);
    assert_eq!(world.store.data_gets(), 0);
    assert_eq!(world.store.puts(), 0);
    assert_eq!(world.store.qpub_gets(), 1);
    assert_eq!(workspace_entries(&world.workspace), 0);
    assert_eq!(world.lifecycle.owner().snapshot().held.writer_slots(), 0);
    assert_not_ready_or_empty(world.lifecycle.status(new_assignment));

    // Foreign-shard retained work is never cancelled or fenced by a regressive
    // rejection on this shard, and the shard floor remains effective.
    let foreign_pair = PreparedPair::new("f3-foreign").await;
    let foreign_world = foreign_pair.world("f3-foreign-world", 2, 2);
    assert_eq!(
        foreign_world.lifecycle.reconcile(target).await.unwrap(),
        WriterObservation::Ready
    );
    let foreign_opens = foreign_world.lifecycle.core_opens();
    let foreign = assignment(1);
    foreign_world.proof.add_writer_assignment(foreign);
    let admitted = foreign_world
        .lifecycle
        .owner()
        .admit_provisional_operation(foreign)
        .expect("foreign provisional reservation");
    let foreign_id = match admitted {
        super::AdmitOutcome::Admitted(id) | super::AdmitOutcome::Coalesced(id) => id,
    };
    let body: Box<dyn FnOnce(super::OperationScope) -> super::OpenFuture + Send + 'static> =
        Box::new(|scope| {
            Box::pin(async move {
                scope.cancellation().cancelled().await;
                OpenOutcome::Failed
            })
        });
    foreign_world
        .lifecycle
        .owner()
        .dispatch(foreign_id, OpenWork::new(body, Box::new(|| Ok(()))))
        .expect("dispatch foreign opening holder");
    assert_eq!(
        foreign_world
            .lifecycle
            .owner()
            .operation(foreign_id)
            .unwrap()
            .phase,
        super::Phase::Opening
    );
    let stale_foreign = PublicationPointer::test_normal(shard(0), 5, 1, Some(foreign_pair.first));
    foreign_world.set_pointer(&stale_foreign);
    foreign_world.store.reset();
    assert_eq!(
        foreign_world.lifecycle.reconcile(target).await.unwrap_err(),
        WriterError::RegressiveAuthority
    );
    wait_assignment_released(&foreign_world, target).await;
    assert_eq!(
        foreign_world
            .lifecycle
            .owner()
            .operation(foreign_id)
            .unwrap()
            .phase,
        super::Phase::Opening,
        "foreign-shard operation is not cancelled"
    );
    // Repeated stale QPUB on shard zero also leaves the foreign operation alone.
    assert_eq!(
        foreign_world.lifecycle.reconcile(target).await.unwrap_err(),
        WriterError::RegressiveAuthority
    );
    wait_assignment_released(&foreign_world, target).await;
    assert_eq!(
        foreign_world
            .lifecycle
            .owner()
            .operation(foreign_id)
            .unwrap()
            .phase,
        super::Phase::Opening
    );
    assert_eq!(foreign_world.lifecycle.core_opens(), foreign_opens);
    assert_eq!(foreign_world.store.data_gets(), 0);
    assert_eq!(foreign_world.store.puts(), 0);
    assert_eq!(workspace_entries(&foreign_world.workspace), 0);
    foreign_world.lifecycle.owner().cancel(foreign_id).unwrap();
    wait_records(&foreign_world, 0).await;
}

#[tokio::test]
async fn writer_f1_older_desired_view_preserves_released_floor() {
    let fixture = TwoShardFixture::new("f1-older-view").await;
    let target_a = fixture.target_a;
    let target_b = fixture.target_b;
    let b_first_descriptor = fixture.b_first_descriptor;
    let legal_second_b = fixture.b_second_pointer;
    let second_descriptor_b = fixture.b_second_descriptor;
    let stale_b = fixture.b_stale_pointer;
    let grant_b = fixture.grant_b;
    let world = fixture.world;

    assert_eq!(stale_b.shard(), shard(1));
    assert_eq!(stale_b.state(), PointerState::Normal);
    assert_eq!(stale_b.recovery_generation(), recovery(1));
    assert_eq!(stale_b.recovery_operation(), None);
    assert_eq!(stale_b.owner(), Some(owner_at(1)));
    assert_eq!(stale_b.committed(), Some(b_first_descriptor));
    assert_eq!(stale_b.revision(), revision(5));
    assert_eq!(legal_second_b.revision(), revision(4));
    assert!(stale_b.revision() > legal_second_b.revision());
    assert_eq!(b_first_descriptor.generation(), generation(1));
    assert_eq!(second_descriptor_b.generation(), generation(2));
    let stale_bytes = stale_b.encode().unwrap();
    let decoded_stale = PublicationPointer::decode(&stale_bytes, shard(1)).unwrap();
    assert_eq!(
        decoded_stale, stale_b,
        "canonical stale QPUB decodes exactly"
    );
    assert_eq!(grant_b.shard(), shard(1));
    assert_eq!(
        InstalledOwner::new(
            grant_b.node_id(),
            grant_b.incarnation(),
            grant_b.epoch(),
            grant_b.grant_id(),
            grant_b.recovery_generation(),
        )
        .unwrap(),
        owner_at(1)
    );
    assert_eq!(
        world.lifecycle.owner().effective_capacity().writer_slots(),
        2
    );

    let (arrived_a, release_a) = world
        .lifecycle
        .arm_barrier(WriterBarrierPoint::BeforeDesireBookkeeping, target_a);
    let proof = Arc::clone(&world.proof);
    let lifecycle_a = Arc::clone(&world.lifecycle);
    let lifecycle = Arc::clone(&world.lifecycle);
    let fake = Arc::clone(&world.fake);
    let store = Arc::clone(&world.store);
    let stale_bytes_flow = stale_bytes.clone();
    let (result_a, flow) = tokio::join!(lifecycle_a.reconcile(target_a), async move {
        arrived_a.await.expect("A observation barrier");
        proof.add_writer_assignment(target_b);
        proof.set_state_revision(2, vec![target_a, target_b]);
        let b_open = lifecycle.reconcile(target_b).await;
        let opens_after_open = lifecycle.core_opens();
        let data_after_open = store.data_gets();
        let installed_pointer_b = PublicationPointer::decode(
            &fake
                .object(&pointer_key(shard(1)).unwrap())
                .expect("installed B pointer"),
            shard(1),
        )
        .unwrap();

        fake.insert_raw(&pointer_key(shard(1)).unwrap(), &stale_bytes_flow);
        store.reset();
        let installed_reject = lifecycle.reconcile(target_b).await;
        for b_operation in lifecycle.owner().assignment_operations(target_b) {
            super::test_wait::wait_released(
                lifecycle.owner(),
                b_operation,
                super::test_wait::LOCAL_WAIT_BOUND,
            )
            .await
            .unwrap();
        }
        assert!(lifecycle.owner().assignment_operations(target_b).is_empty());
        let reject_opens = lifecycle.core_opens();
        let reject_data = store.data_gets();
        let reject_qpub = store.qpub_gets();
        let reject_records = lifecycle.owner().snapshot().records;
        let status_after_reject = lifecycle.status(target_b);
        let held_before_resume = lifecycle.owner().snapshot().held.writer_slots();
        release_a.send(()).expect("release A observation barrier");
        (
            b_open,
            opens_after_open,
            data_after_open,
            installed_pointer_b,
            installed_reject,
            reject_opens,
            reject_data,
            reject_qpub,
            reject_records,
            status_after_reject,
            held_before_resume,
        )
    });

    assert_eq!(flow.0, Ok(WriterObservation::Ready));
    assert_eq!(flow.3.committed(), Some(second_descriptor_b));
    assert_eq!(flow.3.revision(), revision(4));
    assert!(flow.2 > 0, "prepared generation-2 data was hydrated");
    assert_eq!(flow.4.unwrap_err(), WriterError::RegressiveAuthority);
    assert_eq!(flow.5, flow.1, "regressive refusal opened no Core writer");
    assert_eq!(flow.6, 0, "regressive refusal transferred no data");
    assert_eq!(flow.7, 1, "one bounded QPUB GET for the refusal");
    assert_eq!(flow.8, 0, "B was fully released before resuming A");
    assert_not_ready_or_empty(flow.9);
    assert_eq!(flow.10, 0, "no capacity was held when A resumed");

    // A's delayed R observation is rejected before floor mutation and before
    // any A QPUB, workspace or Core work; it cannot cancel B or alter its floor.
    assert_eq!(
        result_a.unwrap_err(),
        WriterError::Proof(ProofFailure::SourceUnavailable)
    );
    assert_eq!(
        world.lifecycle.core_opens(),
        flow.1,
        "delayed A observation opened no Core writer"
    );
    assert_eq!(world.lifecycle.owner().snapshot().records, 0);
    assert_eq!(world.lifecycle.owner().snapshot().held.writer_slots(), 0);
    assert_eq!(world.store.data_gets(), 0);
    assert_eq!(world.store.qpub_gets(), 1, "A performed no QPUB GET");
    assert_eq!(world.store.puts(), 0);
    assert_eq!(workspace_entries(&world.workspace), 0);
    assert_not_ready_or_empty(world.lifecycle.status(target_a));
    assert_not_ready_or_empty(world.lifecycle.status(target_b));

    // With B's released floor preserved, the repeated stale QPUB reaches the
    // provisional selection but is refused before workspace or Core work.
    world.store.reset();
    let tasks_before = world.lifecycle.owner().snapshot().tasks_started;
    let second_b = world.lifecycle.reconcile(target_b).await;
    assert_eq!(second_b.unwrap_err(), WriterError::RegressiveAuthority);
    wait_records(&world, 0).await;
    assert_eq!(
        world.lifecycle.owner().snapshot().tasks_started,
        tasks_before + 1,
        "the provisional reservation was dispatched before QPUB comparison"
    );
    assert_eq!(world.lifecycle.core_opens(), flow.1);
    assert_eq!(world.store.data_gets(), 0);
    assert_eq!(world.store.puts(), 0);
    assert_eq!(world.store.qpub_gets(), 1);
    assert_eq!(workspace_entries(&world.workspace), 0);
    assert_eq!(world.lifecycle.owner().snapshot().held.writer_slots(), 0);
    assert!(!world.lifecycle.owner().snapshot().cleanup_pending);
    assert_not_ready_or_empty(world.lifecycle.status(target_b));
    let still_stale = PublicationPointer::decode(
        &world
            .fake
            .object(&pointer_key(shard(1)).unwrap())
            .expect("B pointer after stale reconcile"),
        shard(1),
    )
    .unwrap();
    assert_eq!(still_stale, stale_b);
    assert_eq!(still_stale.committed(), Some(b_first_descriptor));

    // Restoring the legitimate generation-2 QPUB opens it exactly once and
    // restores both generation-1 and generation-2 documents without an upload.
    world.fake.insert_raw(
        &pointer_key(shard(1)).unwrap(),
        &legal_second_b.encode().unwrap(),
    );
    world.store.reset();
    let opens_before_restore = world.lifecycle.core_opens();
    assert_eq!(
        world.lifecycle.reconcile(target_b).await.unwrap(),
        WriterObservation::Ready
    );
    assert_eq!(world.lifecycle.core_opens(), opens_before_restore + 1);
    assert!(world.store.data_gets() > 0);
    assert!(world.store.qpub_gets() >= 1);
    assert_eq!(world.store.puts(), 0);
    assert_eq!(
        world.lifecycle.status(target_b).observation,
        WriterObservation::Ready
    );
    let guard = world.lifecycle.begin_new_work(target_b).await.unwrap();
    assert_eq!(guard.target().generation(), Some(generation(2)));
    guard
        .with_writer(|writer| {
            let reader = writer.reader().unwrap();
            assert_eq!(query(&reader, "gamma"), vec!["b1".to_owned()]);
            assert_eq!(query(&reader, "delta"), vec!["b2".to_owned()]);
        })
        .unwrap();
    drop(guard);
    assert_eq!(world.store.puts(), 0);
}

#[tokio::test]
async fn writer_f1_ordered_two_shard_views_and_equal_revision_reuse() {
    let fixture = TwoShardFixture::new("f1-ordered").await;
    let target_a = fixture.target_a;
    let target_b = fixture.target_b;
    let world = &fixture.world;

    assert_eq!(
        world.lifecycle.reconcile(target_a).await.unwrap(),
        WriterObservation::Empty
    );
    assert_eq!(world.lifecycle.core_opens(), 1);
    let op_a = world.lifecycle.owner().assignment_operations(target_a)[0];

    // Equal-revision unchanged reconcile reuses the healthy writer without a
    // Core reopen, data transfer or upload, with one bounded QPUB GET.
    world.store.reset();
    assert_eq!(
        world.lifecycle.reconcile(target_a).await.unwrap(),
        WriterObservation::Empty
    );
    assert_eq!(world.lifecycle.core_opens(), 1);
    assert_eq!(world.store.qpub_gets(), 1);
    assert_eq!(world.store.data_gets(), 0);
    assert_eq!(world.store.puts(), 0);
    let guard = world.lifecycle.begin_new_work(target_a).await.unwrap();
    assert_eq!(guard.operation(), op_a);
    assert_eq!(guard.target(), LocalWriterTarget::Empty);
    drop(guard);

    // Ordered R then R+1 two-shard views both open and then reuse exactly.
    fixture.activate_second_shard();
    assert_eq!(
        world.lifecycle.reconcile(target_b).await.unwrap(),
        WriterObservation::Ready
    );
    assert_eq!(world.lifecycle.core_opens(), 2);
    assert!(world.store.data_gets() > 0);
    assert_eq!(world.store.puts(), 0);
    let op_b = world.lifecycle.owner().assignment_operations(target_b)[0];

    world.store.reset();
    assert_eq!(
        world.lifecycle.reconcile(target_a).await.unwrap(),
        WriterObservation::Empty
    );
    assert_eq!(world.lifecycle.core_opens(), 2);
    assert_eq!(world.store.qpub_gets(), 1);
    assert_eq!(world.store.data_gets(), 0);
    assert_eq!(world.store.puts(), 0);
    assert_eq!(
        world.lifecycle.owner().assignment_operations(target_a),
        vec![op_a]
    );

    // A second observation at the same R+1 revision is idempotent and healthy.
    world.store.reset();
    assert_eq!(
        world.lifecycle.reconcile(target_a).await.unwrap(),
        WriterObservation::Empty
    );
    assert_eq!(world.lifecycle.core_opens(), 2);
    assert_eq!(world.store.qpub_gets(), 1);
    assert_eq!(world.store.data_gets(), 0);
    assert_eq!(world.store.puts(), 0);
    assert_eq!(
        world.lifecycle.owner().assignment_operations(target_a),
        vec![op_a]
    );
    assert_eq!(
        world.lifecycle.owner().assignment_operations(target_b),
        vec![op_b]
    );
    assert_eq!(
        world.lifecycle.status(target_a).observation,
        WriterObservation::Empty
    );
    assert_eq!(
        world.lifecycle.status(target_b).observation,
        WriterObservation::Ready
    );
    let guard_b = world.lifecycle.begin_new_work(target_b).await.unwrap();
    assert_eq!(guard_b.operation(), op_b);
    assert_eq!(guard_b.target().generation(), Some(generation(2)));
    drop(guard_b);
    assert_eq!(world.store.puts(), 0);
}

#[tokio::test]
async fn writer_f1_newer_same_shard_replacement_preserves_ordered_floor() {
    let target = assignment(0);
    let pair = PreparedPair::new("f1-replacement-newer").await;
    let world = pair.world("f1-replacement-newer-world", 2, 2);
    assert_eq!(
        world.lifecycle.reconcile(target).await.unwrap(),
        WriterObservation::Ready
    );
    let opens = world.lifecycle.core_opens();
    let old_operation = world.lifecycle.owner().assignment_operations(target)[0];

    world.proof.set_state_revision(2, vec![target]);
    world.store.reset();
    assert_eq!(
        world.lifecycle.reconcile(target).await.unwrap(),
        WriterObservation::Ready
    );
    assert_eq!(world.lifecycle.core_opens(), opens);
    assert_eq!(world.store.qpub_gets(), 1);
    assert_eq!(world.store.data_gets(), 0);
    assert_eq!(world.store.puts(), 0);

    let new_assignment = assignment_at(0, 2);
    let new_grant = grant_with_recovery(1, 2, 2);
    let new_owner = owner_with_recovery(1, 2);
    let current = world.pointer();
    let replacement =
        changed(current.install_owner(current.revision(), shard(0), recovery(1), new_owner));
    world.proof.set_assignment_in_view(new_assignment);
    world.proof.set_desired(vec![new_assignment]);
    world.proof.set_grant(Some(new_grant));
    world.proof.set_state_revision(3, vec![new_assignment]);
    world.set_pointer(&replacement);
    world.store.reset();

    assert_eq!(
        world.lifecycle.reconcile(new_assignment).await.unwrap(),
        WriterObservation::Ready
    );
    assert_eq!(world.lifecycle.core_opens(), opens + 1);
    assert_eq!(world.store.puts(), 0);
    owner_wait_released(&world, old_operation).await;
    assert!(
        world
            .lifecycle
            .owner()
            .assignment_operations(target)
            .is_empty()
    );
    let new_operation = world
        .lifecycle
        .owner()
        .assignment_operations(new_assignment)[0];
    assert_ne!(new_operation, old_operation);
    assert_eq!(
        world.lifecycle.status(new_assignment).observation,
        WriterObservation::Ready
    );
    assert_not_ready_or_empty(world.lifecycle.status(target));

    let stale_base = PublicationPointer::test_normal(shard(0), 50, 1, Some(pair.first));
    let stale =
        changed(stale_base.install_owner(stale_base.revision(), shard(0), recovery(1), new_owner));
    world.set_pointer(&stale);
    world.store.reset();
    assert_eq!(
        world.lifecycle.reconcile(new_assignment).await.unwrap_err(),
        WriterError::RegressiveAuthority
    );
    wait_records(&world, 0).await;
    assert_eq!(world.lifecycle.core_opens(), opens + 1);
    assert_eq!(world.store.data_gets(), 0);
    assert_eq!(world.store.puts(), 0);
    assert_eq!(world.store.qpub_gets(), 1);
    assert_eq!(workspace_entries(&world.workspace), 0);
    assert_eq!(world.lifecycle.owner().snapshot().held.writer_slots(), 0);
    assert_not_ready_or_empty(world.lifecycle.status(new_assignment));
}

#[tokio::test]
async fn writer_f1_stale_installed_reuse_refusal_recovers_without_reopen() {
    let fixture = TwoShardFixture::new("f1-stale-reuse").await;
    let target_a = fixture.target_a;
    let target_b = fixture.target_b;
    fixture.activate_second_shard();
    let world = fixture.world;
    assert_eq!(
        world.lifecycle.reconcile(target_a).await.unwrap(),
        WriterObservation::Empty
    );
    assert_eq!(
        world.lifecycle.reconcile(target_b).await.unwrap(),
        WriterObservation::Ready
    );
    let opens = world.lifecycle.core_opens();
    assert_eq!(opens, 2);
    let op_a = world.lifecycle.owner().assignment_operations(target_a)[0];
    let op_b = world.lifecycle.owner().assignment_operations(target_b)[0];

    let (arrived, release) = world
        .lifecycle
        .arm_barrier(WriterBarrierPoint::AfterSelection, target_a);
    let proof = Arc::clone(&world.proof);
    let lifecycle_a = Arc::clone(&world.lifecycle);
    let lifecycle = Arc::clone(&world.lifecycle);
    world.store.reset();
    let (result_a, b_result) = tokio::join!(lifecycle_a.reconcile(target_a), async move {
        arrived.await.expect("A reuse selection barrier");
        proof.set_state_revision(3, vec![target_a, target_b]);
        let b = lifecycle.reconcile(target_b).await;
        release.send(()).expect("release A reuse barrier");
        b
    });
    assert_eq!(b_result, Ok(WriterObservation::Ready));
    assert_eq!(
        result_a.unwrap_err(),
        WriterError::Proof(ProofFailure::SourceUnavailable)
    );
    assert_eq!(world.lifecycle.core_opens(), opens);
    assert_eq!(world.store.data_gets(), 0);
    assert_eq!(world.store.puts(), 0);
    assert_eq!(world.store.qpub_gets(), 2);
    assert_eq!(workspace_entries(&world.workspace), 2);
    assert_eq!(world.lifecycle.owner().snapshot().records, 2);
    assert_eq!(world.lifecycle.owner().snapshot().held.writer_slots(), 2);
    assert_eq!(
        world.lifecycle.owner().assignment_operations(target_a),
        vec![op_a]
    );
    assert_eq!(
        world.lifecycle.owner().assignment_operations(target_b),
        vec![op_b]
    );
    assert_not_ready_or_empty(world.lifecycle.status(target_a));
    assert_eq!(
        world.lifecycle.status(target_b).observation,
        WriterObservation::Ready
    );

    world.store.reset();
    assert_eq!(
        world.lifecycle.reconcile(target_a).await.unwrap(),
        WriterObservation::Empty
    );
    assert_eq!(world.lifecycle.core_opens(), opens);
    assert_eq!(world.store.qpub_gets(), 1);
    assert_eq!(world.store.data_gets(), 0);
    assert_eq!(world.store.puts(), 0);
    assert_eq!(
        world.lifecycle.owner().assignment_operations(target_a),
        vec![op_a]
    );
    assert_eq!(
        world.lifecycle.status(target_a).observation,
        WriterObservation::Empty
    );
    assert_eq!(
        world.lifecycle.status(target_b).observation,
        WriterObservation::Ready
    );
}

#[tokio::test]
async fn writer_f1_stale_provisional_selection_refuses_before_core_open() {
    let fixture = TwoShardFixture::new("f1-stale-provisional").await;
    let target_a = fixture.target_a;
    let target_b = fixture.target_b;
    fixture.activate_second_shard();
    let world = fixture.world;
    assert_eq!(
        world.lifecycle.reconcile(target_b).await.unwrap(),
        WriterObservation::Ready
    );
    let opens = world.lifecycle.core_opens();
    assert_eq!(opens, 1);
    let op_b = world.lifecycle.owner().assignment_operations(target_b)[0];

    let (arrived, release) = world
        .lifecycle
        .arm_barrier(WriterBarrierPoint::AfterSelection, target_a);
    let proof = Arc::clone(&world.proof);
    let lifecycle_a = Arc::clone(&world.lifecycle);
    let lifecycle = Arc::clone(&world.lifecycle);
    world.store.reset();
    let (result_a, b_result) = tokio::join!(lifecycle_a.reconcile(target_a), async move {
        arrived.await.expect("A provisional selection barrier");
        proof.set_state_revision(3, vec![target_a, target_b]);
        let b = lifecycle.reconcile(target_b).await;
        release.send(()).expect("release A provisional barrier");
        b
    });
    assert_eq!(b_result, Ok(WriterObservation::Ready));
    assert_eq!(
        result_a.unwrap_err(),
        WriterError::Proof(ProofFailure::SourceUnavailable)
    );
    wait_assignment_released(&world, target_a).await;
    assert_eq!(world.lifecycle.core_opens(), opens);
    assert_eq!(world.store.data_gets(), 0);
    assert_eq!(world.store.puts(), 0);
    assert_eq!(world.store.qpub_gets(), 2);
    assert_eq!(workspace_entries(&world.workspace), 1);
    assert_eq!(world.lifecycle.owner().snapshot().records, 1);
    assert_eq!(world.lifecycle.owner().snapshot().held.writer_slots(), 1);
    assert_eq!(
        world.lifecycle.owner().assignment_operations(target_b),
        vec![op_b]
    );
    assert_not_ready_or_empty(world.lifecycle.status(target_a));
    assert_eq!(
        world.lifecycle.status(target_b).observation,
        WriterObservation::Ready
    );

    world.store.reset();
    assert_eq!(
        world.lifecycle.reconcile(target_a).await.unwrap(),
        WriterObservation::Empty
    );
    assert_eq!(world.lifecycle.core_opens(), opens + 1);
    assert_eq!(world.store.data_gets(), 0);
    assert_eq!(world.store.puts(), 0);
    assert_eq!(workspace_entries(&world.workspace), 2);
    assert_eq!(world.lifecycle.owner().snapshot().records, 2);
    assert_eq!(world.lifecycle.owner().snapshot().held.writer_slots(), 2);
    assert_eq!(
        world.lifecycle.owner().assignment_operations(target_b),
        vec![op_b]
    );
    assert_eq!(
        world.lifecycle.status(target_a).observation,
        WriterObservation::Empty
    );
    assert_eq!(
        world.lifecycle.status(target_b).observation,
        WriterObservation::Ready
    );
}

#[tokio::test]
async fn writer_f1_newer_view_between_revalidation_and_publication_refuses() {
    let fixture = TwoShardFixture::new("f1-stale-publication").await;
    let target_a = fixture.target_a;
    let target_b = fixture.target_b;
    fixture.activate_second_shard();
    let world = fixture.world;
    assert_eq!(
        world.lifecycle.reconcile(target_b).await.unwrap(),
        WriterObservation::Ready
    );
    let opens = world.lifecycle.core_opens();
    assert_eq!(opens, 1);
    let op_b = world.lifecycle.owner().assignment_operations(target_b)[0];

    let (arrived, release) = world
        .lifecycle
        .arm_barrier(WriterBarrierPoint::BeforeReadiness, target_a);
    let proof = Arc::clone(&world.proof);
    let lifecycle_a = Arc::clone(&world.lifecycle);
    let lifecycle = Arc::clone(&world.lifecycle);
    world.store.reset();
    let (result_a, b_result) = tokio::join!(lifecycle_a.reconcile(target_a), async move {
        arrived.await.expect("A readiness barrier");
        proof.set_state_revision(3, vec![target_a, target_b]);
        let b = lifecycle.reconcile(target_b).await;
        release.send(()).expect("release A readiness barrier");
        b
    });
    assert_eq!(b_result, Ok(WriterObservation::Ready));
    assert_eq!(
        result_a.unwrap_err(),
        WriterError::Proof(ProofFailure::SourceUnavailable)
    );
    wait_assignment_released(&world, target_a).await;
    assert_eq!(world.lifecycle.core_opens(), opens + 1);
    assert_eq!(world.store.data_gets(), 0);
    assert_eq!(world.store.puts(), 0);
    assert_eq!(world.store.qpub_gets(), 3);
    assert_eq!(workspace_entries(&world.workspace), 1);
    assert_eq!(world.lifecycle.owner().snapshot().records, 1);
    assert_eq!(world.lifecycle.owner().snapshot().held.writer_slots(), 1);
    assert_eq!(
        world.lifecycle.owner().assignment_operations(target_b),
        vec![op_b]
    );
    assert_not_ready_or_empty(world.lifecycle.status(target_a));
    assert_eq!(
        world.lifecycle.status(target_b).observation,
        WriterObservation::Ready
    );

    world.store.reset();
    assert_eq!(
        world.lifecycle.reconcile(target_a).await.unwrap(),
        WriterObservation::Empty
    );
    assert_eq!(world.lifecycle.core_opens(), opens + 2);
    assert_eq!(world.store.data_gets(), 0);
    assert_eq!(world.store.puts(), 0);
    assert_eq!(workspace_entries(&world.workspace), 2);
    assert_eq!(world.lifecycle.owner().snapshot().records, 2);
    assert_eq!(world.lifecycle.owner().snapshot().held.writer_slots(), 2);
    assert_eq!(
        world.lifecycle.owner().assignment_operations(target_b),
        vec![op_b]
    );
    assert_eq!(
        world.lifecycle.status(target_a).observation,
        WriterObservation::Empty
    );
    assert_eq!(
        world.lifecycle.status(target_b).observation,
        WriterObservation::Ready
    );
}

#[tokio::test]
async fn writer_f1_older_known_writer_new_work_refuses_and_recovers() {
    let fixture = TwoShardFixture::new("f1-stale-new-work").await;
    let target_a = fixture.target_a;
    let target_b = fixture.target_b;
    let world = fixture.world;
    assert_eq!(
        world.lifecycle.reconcile(target_a).await.unwrap(),
        WriterObservation::Empty
    );
    let opens = world.lifecycle.core_opens();
    assert_eq!(opens, 1);
    let op_a = world.lifecycle.owner().assignment_operations(target_a)[0];

    let (arrived, release) = world
        .lifecycle
        .arm_barrier(WriterBarrierPoint::BeforeDesireBookkeeping, target_a);
    let proof = Arc::clone(&world.proof);
    let lifecycle_a = Arc::clone(&world.lifecycle);
    let lifecycle = Arc::clone(&world.lifecycle);
    world.store.reset();
    let (result_a, b_result) = tokio::join!(lifecycle_a.begin_new_work(target_a), async move {
        arrived.await.expect("A new-work bookkeeping barrier");
        proof.add_writer_assignment(target_b);
        proof.set_state_revision(2, vec![target_a, target_b]);
        let b = lifecycle.reconcile(target_b).await;
        release.send(()).expect("release A new-work barrier");
        b
    });
    assert_eq!(b_result, Ok(WriterObservation::Ready));
    assert_eq!(
        result_a.unwrap_err(),
        WriterError::Proof(ProofFailure::SourceUnavailable)
    );
    assert_eq!(world.lifecycle.core_opens(), opens + 1);
    assert_eq!(world.store.puts(), 0);
    assert_eq!(workspace_entries(&world.workspace), 2);
    assert_eq!(world.lifecycle.owner().snapshot().records, 2);
    assert_eq!(world.lifecycle.owner().snapshot().held.writer_slots(), 2);
    assert_eq!(world.lifecycle.owner().snapshot().pins, 0);
    let op_b = world.lifecycle.owner().assignment_operations(target_b)[0];
    assert_eq!(
        world.lifecycle.owner().assignment_operations(target_a),
        vec![op_a]
    );
    assert_not_ready_or_empty(world.lifecycle.status(target_a));
    assert_eq!(
        world.lifecycle.status(target_b).observation,
        WriterObservation::Ready
    );

    world.store.reset();
    let guard = world.lifecycle.begin_new_work(target_a).await.unwrap();
    assert_eq!(guard.operation(), op_a);
    assert_eq!(guard.target(), LocalWriterTarget::Empty);
    assert_eq!(world.lifecycle.core_opens(), opens + 1);
    assert_eq!(world.store.data_gets(), 0);
    assert_eq!(world.store.qpub_gets(), 1);
    assert_eq!(world.store.puts(), 0);
    assert_eq!(world.lifecycle.owner().snapshot().pins, 1);
    drop(guard);
    assert_eq!(
        world.lifecycle.status(target_a).observation,
        WriterObservation::Empty
    );
    assert_eq!(
        world.lifecycle.owner().assignment_operations(target_b),
        vec![op_b]
    );
}

#[tokio::test]
async fn writer_f1_newer_view_between_selection_and_pin_refuses_without_pin() {
    let fixture = TwoShardFixture::new("f1-stale-pin").await;
    let target_a = fixture.target_a;
    let target_b = fixture.target_b;
    let world = fixture.world;
    assert_eq!(
        world.lifecycle.reconcile(target_a).await.unwrap(),
        WriterObservation::Empty
    );
    let opens = world.lifecycle.core_opens();
    assert_eq!(opens, 1);
    let op_a = world.lifecycle.owner().assignment_operations(target_a)[0];

    let (arrived, release) = world
        .lifecycle
        .arm_barrier(WriterBarrierPoint::BeforePin, target_a);
    let proof = Arc::clone(&world.proof);
    let lifecycle_a = Arc::clone(&world.lifecycle);
    let lifecycle = Arc::clone(&world.lifecycle);
    world.store.reset();
    let (result_a, b_result) = tokio::join!(lifecycle_a.begin_new_work(target_a), async move {
        arrived.await.expect("A pin barrier");
        proof.add_writer_assignment(target_b);
        proof.set_state_revision(2, vec![target_a, target_b]);
        let b = lifecycle.reconcile(target_b).await;
        release.send(()).expect("release A pin barrier");
        b
    });
    assert_eq!(b_result, Ok(WriterObservation::Ready));
    assert_eq!(
        result_a.unwrap_err(),
        WriterError::Proof(ProofFailure::SourceUnavailable)
    );
    assert_eq!(world.lifecycle.core_opens(), opens + 1);
    assert_eq!(world.store.puts(), 0);
    assert_eq!(workspace_entries(&world.workspace), 2);
    assert_eq!(world.lifecycle.owner().snapshot().records, 2);
    assert_eq!(world.lifecycle.owner().snapshot().held.writer_slots(), 2);
    assert_eq!(world.lifecycle.owner().snapshot().pins, 0);
    let op_b = world.lifecycle.owner().assignment_operations(target_b)[0];
    assert_eq!(
        world.lifecycle.owner().assignment_operations(target_a),
        vec![op_a]
    );
    assert_eq!(
        world.lifecycle.owner().assignment_operations(target_b),
        vec![op_b]
    );
    assert_not_ready_or_empty(world.lifecycle.status(target_a));
    assert_eq!(
        world.lifecycle.status(target_b).observation,
        WriterObservation::Ready
    );

    world.store.reset();
    let guard = world.lifecycle.begin_new_work(target_a).await.unwrap();
    assert_eq!(guard.operation(), op_a);
    assert_eq!(guard.target(), LocalWriterTarget::Empty);
    assert_eq!(world.lifecycle.core_opens(), opens + 1);
    assert_eq!(world.store.data_gets(), 0);
    assert_eq!(world.store.qpub_gets(), 1);
    assert_eq!(world.store.puts(), 0);
    assert_eq!(world.lifecycle.owner().snapshot().pins, 1);
    drop(guard);
    assert_eq!(
        world.lifecycle.owner().assignment_operations(target_b),
        vec![op_b]
    );
    assert_eq!(
        world.lifecycle.status(target_a).observation,
        WriterObservation::Empty
    );
    assert_eq!(
        world.lifecycle.status(target_b).observation,
        WriterObservation::Ready
    );
}

#[tokio::test]
async fn writer_f1_delayed_post_bookkeeping_view_cannot_retire_newer_writer() {
    let target_a = assignment(0);
    let target_b = assignment_at(0, 2);
    for (entry, label) in [
        (WriterEntry::Reconcile, "f1-post-bookkeeping-reconcile"),
        (WriterEntry::BeginNewWork, "f1-post-bookkeeping-new-work"),
    ] {
        let pair = PreparedPair::new(label).await;
        let world = pair.world(&format!("{label}-world"), 2, 2);
        if matches!(entry, WriterEntry::BeginNewWork) {
            assert_eq!(
                world.lifecycle.reconcile(target_a).await.unwrap(),
                WriterObservation::Ready
            );
        }
        let (arrived_a, release_a) = world
            .lifecycle
            .arm_barrier(WriterBarrierPoint::AfterDesireBookkeeping, target_a);
        let lifecycle_a = Arc::clone(&world.lifecycle);
        let lifecycle = Arc::clone(&world.lifecycle);
        let proof = Arc::clone(&world.proof);
        let fake = Arc::clone(&world.fake);
        let store = Arc::clone(&world.store);
        let workspace = world.workspace.clone();
        let (result_a, flow) = tokio::join!(
            async move {
                match entry {
                    WriterEntry::Reconcile => lifecycle_a.reconcile(target_a).await.map(|_| ()),
                    WriterEntry::BeginNewWork => {
                        lifecycle_a.begin_new_work(target_a).await.map(|_| ())
                    }
                }
            },
            async move {
                arrived_a.await.expect("A post-bookkeeping barrier");
                let key = pointer_key(shard(0)).unwrap();
                let current =
                    PublicationPointer::decode(&fake.object(&key).expect("current QPUB"), shard(0))
                        .unwrap();
                let new_grant = grant_with_recovery(1, 2, 2);
                let new_owner = owner_with_recovery(1, 2);
                let replacement = changed(current.install_owner(
                    current.revision(),
                    shard(0),
                    recovery(1),
                    new_owner,
                ));
                proof.set_assignment_in_view(target_b);
                proof.set_desired(vec![target_b]);
                proof.set_grant(Some(new_grant));
                proof.set_state_revision(2, vec![target_b]);
                fake.insert_raw(&key, &replacement.encode().unwrap());

                assert_eq!(
                    lifecycle.reconcile(target_b).await,
                    Ok(WriterObservation::Ready)
                );
                let operations = lifecycle.owner().assignment_operations(target_b);
                assert_eq!(operations.len(), 1, "B is installed before A resumes");
                let operation = operations[0];
                let before = lifecycle.owner().operation(operation).unwrap();
                assert_eq!(before.phase, super::Phase::Active);
                assert_eq!(before.outcome, Some(super::OperationOutcome::Installed));
                let status = lifecycle.status(target_b);
                assert_eq!(status.observation, WriterObservation::Ready);
                assert_eq!(status.operation, Some(operation));
                assert_eq!(lifecycle.owner().snapshot().held.writer_slots(), 1);
                assert_eq!(workspace_entries(&workspace), 1);
                let opens = lifecycle.core_opens();
                let workspace_b = workspace_entries(&workspace);
                let pointer_bytes = fake.object(&key).unwrap();
                store.reset();
                release_a.send(()).expect("release A barrier");
                (operation, before, status, opens, workspace_b, pointer_bytes)
            }
        );

        assert_eq!(
            world.lifecycle.owner().assignment_operations(target_b),
            vec![flow.0],
            "delayed A must not retire or replace B's exact operation"
        );
        assert_eq!(
            world.lifecycle.owner().operation(flow.0),
            Some(flow.1),
            "B's phase, target, pins and outcome remain unchanged"
        );
        assert_eq!(world.lifecycle.status(target_b), flow.2);
        assert_eq!(world.lifecycle.core_opens(), flow.3);
        assert_eq!(world.store.qpub_gets(), 0, "A performs no QPUB GET");
        assert_eq!(world.store.data_gets(), 0, "A transfers no data");
        assert_eq!(world.store.puts(), 0, "A performs no upload");
        assert_eq!(workspace_entries(&world.workspace), flow.4);
        assert_eq!(world.lifecycle.owner().snapshot().held.writer_slots(), 1);
        let key = pointer_key(shard(0)).unwrap();
        assert_eq!(
            world.fake.object(&key).unwrap(),
            flow.5,
            "QPUB bytes remain unchanged"
        );
        assert_eq!(
            result_a.unwrap_err(),
            WriterError::Proof(ProofFailure::SourceUnavailable)
        );
        assert_not_ready_or_empty(world.lifecycle.status(target_a));
        assert_eq!(
            world.lifecycle.status(target_b).observation,
            WriterObservation::Ready
        );

        let fresh = world
            .lifecycle
            .begin_new_work(target_b)
            .await
            .expect("fresh B pin succeeds after A refusal");
        assert_eq!(fresh.operation(), flow.0);
        assert_eq!(fresh.target().generation(), Some(generation(2)));
        drop(fresh);
        assert_eq!(world.store.puts(), 0);
    }
}

#[tokio::test]
async fn writer_f1_delayed_post_bookkeeping_view_preserves_opening_writer() {
    let target_a = assignment(0);
    let target_b = assignment_at(0, 2);
    for (entry, label) in [
        (WriterEntry::Reconcile, "f1-post-opening-reconcile"),
        (WriterEntry::BeginNewWork, "f1-post-opening-new-work"),
    ] {
        let pair = PreparedPair::new(label).await;
        let world = pair.world(&format!("{label}-world"), 2, 2);
        if matches!(entry, WriterEntry::BeginNewWork) {
            assert_eq!(
                world.lifecycle.reconcile(target_a).await.unwrap(),
                WriterObservation::Ready
            );
        }
        let (store_arrived, store_release) = world.store.arm_pause_on("/authority/CURRENT");
        let (arrived_a, release_a) = world
            .lifecycle
            .arm_barrier(WriterBarrierPoint::AfterDesireBookkeeping, target_a);
        let lifecycle_a = Arc::clone(&world.lifecycle);
        let a_task = tokio::spawn(async move {
            match entry {
                WriterEntry::Reconcile => lifecycle_a.reconcile(target_a).await.map(|_| ()),
                WriterEntry::BeginNewWork => lifecycle_a.begin_new_work(target_a).await.map(|_| ()),
            }
        });
        arrived_a.await.expect("A post-bookkeeping barrier");
        let installed_b = install_replacement_b(&world.proof, &world.fake, 2, vec![target_b]);
        assert_eq!(installed_b, target_b);
        let lifecycle_b = Arc::clone(&world.lifecycle);
        let b_task = tokio::spawn(async move { lifecycle_b.reconcile(target_b).await });
        store_arrived.await.expect("B opening QPUB GET pause");

        let operations = world.lifecycle.owner().assignment_operations(target_b);
        assert_eq!(operations.len(), 1, "B has one opening operation");
        let operation = operations[0];
        let opening = world.lifecycle.owner().operation(operation).unwrap();
        assert_eq!(opening.phase, super::Phase::Opening);
        assert_eq!(
            world.lifecycle.status(target_b).observation,
            WriterObservation::Opening
        );
        assert_eq!(world.lifecycle.owner().snapshot().held.writer_slots(), 1);
        assert_eq!(workspace_entries(&world.workspace), 0);
        let opens_b = world.lifecycle.core_opens();
        world.store.reset();
        release_a.send(()).expect("release A barrier");
        let a_result = a_task.await.expect("A task joins");

        assert_eq!(
            world.lifecycle.owner().assignment_operations(target_b),
            vec![operation],
            "delayed A must not retire B's opening operation"
        );
        assert_eq!(
            world.lifecycle.owner().operation(operation),
            Some(opening),
            "B remains in the same opening phase with its charge"
        );
        assert_eq!(
            world.lifecycle.status(target_b).observation,
            WriterObservation::Opening
        );
        assert_eq!(world.lifecycle.core_opens(), opens_b);
        assert_eq!(world.store.qpub_gets(), 0, "A performs no QPUB GET");
        assert_eq!(world.store.data_gets(), 0, "A transfers no data");
        assert_eq!(world.store.puts(), 0, "A performs no upload");
        assert_eq!(workspace_entries(&world.workspace), 0);
        assert_eq!(world.lifecycle.owner().snapshot().held.writer_slots(), 1);
        assert_eq!(
            a_result.unwrap_err(),
            WriterError::Proof(ProofFailure::SourceUnavailable)
        );
        assert_not_ready_or_empty(world.lifecycle.status(target_a));

        store_release.send(()).expect("release B opening GET");
        assert_eq!(
            b_task.await.expect("B task joins"),
            Ok(WriterObservation::Ready)
        );
        let active = world.lifecycle.owner().operation(operation).unwrap();
        assert_eq!(active.phase, super::Phase::Active);
        assert_eq!(active.outcome, Some(super::OperationOutcome::Installed));
        let status = world.lifecycle.status(target_b);
        assert_eq!(status.observation, WriterObservation::Ready);
        assert_eq!(status.operation, Some(operation));
        assert_eq!(world.lifecycle.core_opens(), opens_b + 1);
        assert_eq!(world.store.puts(), 0);
        assert_eq!(workspace_entries(&world.workspace), 1);
        assert_eq!(world.lifecycle.owner().snapshot().held.writer_slots(), 1);

        let fresh = world.lifecycle.begin_new_work(target_b).await.unwrap();
        assert_eq!(fresh.operation(), operation);
        assert_eq!(fresh.target().generation(), Some(generation(2)));
        fresh
            .with_writer(|writer| {
                let reader = writer.reader().unwrap();
                assert_eq!(query(&reader, "alpha"), vec!["a".to_owned()]);
                assert_eq!(query(&reader, "beta"), vec!["b".to_owned()]);
            })
            .unwrap();
        drop(fresh);
        assert_eq!(world.store.puts(), 0);
    }
}

#[tokio::test]
async fn writer_f1_delayed_post_bookkeeping_view_preserves_pinned_writer() {
    let target_a = assignment(0);
    let target_b = assignment_at(0, 2);
    for (entry, label) in [
        (WriterEntry::Reconcile, "f1-post-pinned-reconcile"),
        (WriterEntry::BeginNewWork, "f1-post-pinned-new-work"),
    ] {
        let pair = PreparedPair::new(label).await;
        let world = pair.world(&format!("{label}-world"), 2, 2);
        if matches!(entry, WriterEntry::BeginNewWork) {
            assert_eq!(
                world.lifecycle.reconcile(target_a).await.unwrap(),
                WriterObservation::Ready
            );
        }
        let (arrived_a, release_a) = world
            .lifecycle
            .arm_barrier(WriterBarrierPoint::AfterDesireBookkeeping, target_a);
        let lifecycle_a = Arc::clone(&world.lifecycle);
        let a_task = tokio::spawn(async move {
            match entry {
                WriterEntry::Reconcile => lifecycle_a.reconcile(target_a).await.map(|_| ()),
                WriterEntry::BeginNewWork => lifecycle_a.begin_new_work(target_a).await.map(|_| ()),
            }
        });
        arrived_a.await.expect("A post-bookkeeping barrier");
        install_replacement_b(&world.proof, &world.fake, 2, vec![target_b]);
        assert_eq!(
            world.lifecycle.reconcile(target_b).await,
            Ok(WriterObservation::Ready)
        );
        let operation = world.lifecycle.owner().assignment_operations(target_b)[0];
        let held_pin = world.lifecycle.begin_new_work(target_b).await.unwrap();
        assert_eq!(held_pin.operation(), operation);
        assert_eq!(held_pin.target().generation(), Some(generation(2)));
        let before = world.lifecycle.owner().operation(operation).unwrap();
        assert_eq!(before.phase, super::Phase::Active);
        assert_eq!(before.pins, 1);
        let status_before = world.lifecycle.status(target_b);
        assert_eq!(status_before.observation, WriterObservation::Ready);
        assert_eq!(status_before.operation, Some(operation));
        assert_eq!(world.lifecycle.owner().snapshot().pins, 1);
        assert_eq!(world.lifecycle.owner().snapshot().held.writer_slots(), 1);
        assert_eq!(workspace_entries(&world.workspace), 1);
        let opens_b = world.lifecycle.core_opens();
        let key = pointer_key(shard(0)).unwrap();
        let pointer_bytes = world.fake.object(&key).unwrap();
        world.store.reset();
        release_a.send(()).expect("release A barrier");
        let a_result = a_task.await.expect("A task joins");

        assert_eq!(
            world.lifecycle.owner().assignment_operations(target_b),
            vec![operation],
            "delayed A must not retire the pinned B operation"
        );
        assert_eq!(
            world.lifecycle.owner().operation(operation),
            Some(before),
            "B phase, pins and target remain unchanged"
        );
        assert_eq!(world.lifecycle.status(target_b), status_before);
        assert_eq!(world.lifecycle.owner().snapshot().pins, 1);
        assert_eq!(world.lifecycle.owner().snapshot().held.writer_slots(), 1);
        assert_eq!(world.lifecycle.core_opens(), opens_b);
        assert_eq!(world.store.qpub_gets(), 0, "A performs no QPUB GET");
        assert_eq!(world.store.data_gets(), 0, "A transfers no data");
        assert_eq!(world.store.puts(), 0, "A performs no upload");
        assert_eq!(workspace_entries(&world.workspace), 1);
        assert_eq!(world.fake.object(&key).unwrap(), pointer_bytes);
        assert_eq!(
            a_result.unwrap_err(),
            WriterError::Proof(ProofFailure::SourceUnavailable)
        );
        assert_not_ready_or_empty(world.lifecycle.status(target_a));

        let fresh = world.lifecycle.begin_new_work(target_b).await.unwrap();
        assert_eq!(fresh.operation(), operation);
        assert_eq!(fresh.target().generation(), Some(generation(2)));
        assert_eq!(world.lifecycle.owner().snapshot().pins, 2);
        drop(fresh);
        assert_eq!(world.lifecycle.owner().snapshot().pins, 1);
        assert_eq!(
            world.lifecycle.status(target_b).observation,
            WriterObservation::Ready
        );

        // The held pin and its exact charge remain across an explicit
        // retirement until actual pin release drives owned cleanup.
        assert_eq!(world.lifecycle.cancel(target_b), Ok(()));
        let retiring = world.lifecycle.owner().operation(operation).unwrap();
        assert_eq!(retiring.phase, super::Phase::Retiring);
        assert_eq!(retiring.pins, 1);
        assert_eq!(world.lifecycle.owner().snapshot().pins, 1);
        assert_eq!(world.lifecycle.owner().snapshot().held.writer_slots(), 1);
        assert_eq!(workspace_entries(&world.workspace), 1);
        assert_eq!(
            world.lifecycle.owner().assignment_operations(target_b),
            vec![operation]
        );
        drop(held_pin);
        wait_records(&world, 0).await;
        assert_eq!(world.lifecycle.owner().snapshot().pins, 0);
        assert_eq!(world.lifecycle.owner().snapshot().held.writer_slots(), 0);
        assert_eq!(workspace_entries(&world.workspace), 0);
        assert_eq!(
            world.lifecycle.status(target_b).observation,
            WriterObservation::Released
        );
        assert_eq!(world.store.puts(), 0);
    }
}

#[tokio::test]
async fn writer_f1_ordered_same_shard_replacement_retires_pinned_predecessor() {
    let target_a = assignment(0);
    let target_b = assignment_at(0, 2);
    let pair = PreparedPair::new("f1-ordered-replacement-control").await;
    let world = pair.world("f1-ordered-replacement-world", 2, 2);
    assert_eq!(
        world.lifecycle.reconcile(target_a).await.unwrap(),
        WriterObservation::Ready
    );
    let opens = world.lifecycle.core_opens();
    let old_operation = world.lifecycle.owner().assignment_operations(target_a)[0];
    let held_pin = world.lifecycle.begin_new_work(target_a).await.unwrap();
    assert_eq!(held_pin.operation(), old_operation);
    assert_eq!(world.lifecycle.owner().snapshot().held.writer_slots(), 1);

    install_replacement_b(&world.proof, &world.fake, 2, vec![target_b]);
    world.store.reset();
    assert_eq!(
        world.lifecycle.reconcile(target_b).await.unwrap(),
        WriterObservation::Ready
    );
    assert_eq!(world.lifecycle.core_opens(), opens + 1);
    assert!(world.store.data_gets() > 0);
    assert_eq!(world.store.puts(), 0);
    let old = world.lifecycle.owner().operation(old_operation).unwrap();
    assert_eq!(old.phase, super::Phase::Retiring);
    assert_eq!(old.outcome, Some(super::OperationOutcome::Cancelled));
    assert_eq!(old.pins, 1);
    assert_eq!(
        world.lifecycle.owner().assignment_operations(target_a),
        vec![old_operation]
    );
    let new_operation = world.lifecycle.owner().assignment_operations(target_b)[0];
    assert_ne!(new_operation, old_operation);
    assert_eq!(world.lifecycle.owner().snapshot().held.writer_slots(), 2);
    assert_eq!(world.lifecycle.owner().snapshot().pins, 1);
    assert_eq!(workspace_entries(&world.workspace), 2);
    assert_eq!(
        world.lifecycle.status(target_b).observation,
        WriterObservation::Ready
    );
    assert_not_ready_or_empty(world.lifecycle.status(target_a));

    let fresh_b = world.lifecycle.begin_new_work(target_b).await.unwrap();
    assert_eq!(fresh_b.operation(), new_operation);
    assert_eq!(fresh_b.target().generation(), Some(generation(2)));
    fresh_b
        .with_writer(|writer| {
            let reader = writer.reader().unwrap();
            assert_eq!(query(&reader, "alpha"), vec!["a".to_owned()]);
            assert_eq!(query(&reader, "beta"), vec!["b".to_owned()]);
        })
        .unwrap();
    drop(fresh_b);
    assert_eq!(world.lifecycle.core_opens(), opens + 1);
    assert_eq!(world.store.puts(), 0);

    drop(held_pin);
    wait_records(&world, 1).await;
    assert!(
        world
            .lifecycle
            .owner()
            .assignment_operations(target_a)
            .is_empty()
    );
    assert_eq!(workspace_entries(&world.workspace), 1);
    assert_eq!(world.lifecycle.owner().snapshot().held.writer_slots(), 1);
    assert_eq!(
        world.lifecycle.status(target_b).observation,
        WriterObservation::Ready
    );
    assert_eq!(
        world.lifecycle.owner().assignment_operations(target_b),
        vec![new_operation]
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn writer_f1_cleanup_pause_allows_unrelated_bookkeeping_and_keeps_charge() {
    let fixture = TwoShardFixture::new("f1-cleanup-pause").await;
    let target_a = fixture.target_a;
    let target_c = fixture.target_b;
    let world = &fixture.world;
    fixture.activate_second_shard();
    assert_eq!(
        world.lifecycle.reconcile(target_a).await.unwrap(),
        WriterObservation::Empty
    );
    assert_eq!(
        world.lifecycle.reconcile(target_c).await.unwrap(),
        WriterObservation::Ready
    );
    let old_operation = world.lifecycle.owner().assignment_operations(target_a)[0];
    let c_operation = world.lifecycle.owner().assignment_operations(target_c)[0];
    assert_eq!(world.lifecycle.owner().snapshot().held.writer_slots(), 2);
    assert_eq!(workspace_entries(&world.workspace), 2);
    let opens = world.lifecycle.core_opens();
    assert_eq!(opens, 2);

    let (cleanup_arrived, cleanup_release) = world.lifecycle.arm_cleanup_pause();
    let new_assignment = assignment_at(0, 2);
    let key = pointer_key(shard(0)).unwrap();
    let current = PublicationPointer::decode(&world.fake.object(&key).unwrap(), shard(0)).unwrap();
    let replacement = changed(current.install_owner(
        current.revision(),
        shard(0),
        recovery(1),
        owner_with_recovery(1, 2),
    ));
    world.proof.set_assignment_in_view(new_assignment);
    world.proof.set_grant(Some(grant_with_recovery(1, 2, 2)));
    world
        .proof
        .set_state_revision(3, vec![new_assignment, target_c]);
    world.fake.insert_raw(&key, &replacement.encode().unwrap());
    world.store.reset();
    let lifecycle_b = Arc::clone(&world.lifecycle);
    let b_task = tokio::spawn(async move { lifecycle_b.reconcile(new_assignment).await });
    wait_cleanup_barrier(&cleanup_arrived, Duration::from_secs(10))
        .await
        .unwrap_or_else(|error| panic!("{error}"));

    let paused = world.lifecycle.owner().operation(old_operation).unwrap();
    assert_eq!(paused.phase, super::Phase::Retiring);
    assert!(!paused.cleanup_done);
    assert_eq!(workspace_entries(&world.workspace), 2);
    assert_eq!(world.lifecycle.owner().snapshot().held.writer_slots(), 2);
    assert_eq!(world.lifecycle.owner().snapshot().records, 2);
    assert_eq!(world.lifecycle.core_opens(), opens);

    // Another eligible assignment completes its short serialized bookkeeping
    // and admission while A's local cleanup is stalled; A remains charged and
    // the transition lock is not held across cleanup.
    let c_guard = tokio::time::timeout(
        Duration::from_secs(30),
        world.lifecycle.begin_new_work(target_c),
    )
    .await
    .expect("unrelated admission does not wait for stalled cleanup")
    .unwrap();
    assert_eq!(c_guard.operation(), c_operation);
    assert_eq!(c_guard.target().generation(), Some(generation(2)));
    assert_eq!(world.lifecycle.owner().snapshot().pins, 1);
    assert_eq!(world.lifecycle.owner().snapshot().held.writer_slots(), 2);
    let still_paused = world.lifecycle.owner().operation(old_operation).unwrap();
    assert_eq!(still_paused.phase, super::Phase::Retiring);
    assert!(!still_paused.cleanup_done);
    assert_eq!(workspace_entries(&world.workspace), 2);
    assert_eq!(world.lifecycle.core_opens(), opens);
    drop(c_guard);
    assert_eq!(world.lifecycle.owner().snapshot().pins, 0);

    cleanup_release.send(()).expect("release A cleanup pause");
    let b_result = tokio::time::timeout(Duration::from_secs(30), b_task)
        .await
        .expect("B reconcile joins")
        .unwrap();
    assert_eq!(b_result, Ok(WriterObservation::Empty));
    assert!(
        world
            .lifecycle
            .owner()
            .assignment_operations(target_a)
            .is_empty()
    );
    let b_operation = world
        .lifecycle
        .owner()
        .assignment_operations(new_assignment)[0];
    let b_active = world.lifecycle.owner().operation(b_operation).unwrap();
    assert_eq!(b_active.phase, super::Phase::Active);
    assert_eq!(world.lifecycle.core_opens(), opens + 1);
    assert_eq!(world.lifecycle.owner().snapshot().held.writer_slots(), 2);
    assert_eq!(workspace_entries(&world.workspace), 2);
    assert_eq!(
        world.lifecycle.status(new_assignment).observation,
        WriterObservation::Empty
    );
    assert_eq!(
        world.lifecycle.status(target_c).observation,
        WriterObservation::Ready
    );
    assert_eq!(world.store.puts(), 0);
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
        WriterError::RegressiveAuthority,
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

// ---------------------------------------------------------------------------
// D05-F2 — private publication composition, confirmation and reconciliation.
// ---------------------------------------------------------------------------

fn insert_batch_with_idempotency(key: &str, body: &str, token: &str) -> MutationBatch {
    insert_batch(key, body).with_idempotency_key(IdempotencyKey::new(token).unwrap())
}

async fn open_reader_for_pointer(
    world: &World,
    workspace: &std::path::Path,
    pointer: &PublicationPointer,
) -> ExternalGenerationReader<FakeObjectStore> {
    open_reader_for_pointer_on_shard(world, shard(0), workspace, pointer).await
}

async fn open_reader_for_pointer_on_shard(
    world: &World,
    shard_id: LogicalShardId,
    workspace: &std::path::Path,
    pointer: &PublicationPointer,
) -> ExternalGenerationReader<FakeObjectStore> {
    let committed = pointer.committed().expect("committed descriptor");
    ExternalGenerationReader::open_exact(
        Arc::clone(&world.fake),
        RemoteConfig::new(canonical_data_prefix(shard_id).unwrap(), workspace),
        schema(),
        AnalyzerRegistry::builtin(),
        IndexLimits::default(),
        RemoteGeneration::new(committed.generation().get(), committed.manifest()).unwrap(),
    )
    .await
    .expect("independent reader")
}

#[tokio::test]
async fn writer_pub_t1_empty_commit_confirmed_reopen_and_documents() {
    let world = World::new("pub-t1", false, 2, 2).await;
    let target = assignment(0);
    assert_eq!(
        world.lifecycle.reconcile(target).await.unwrap(),
        WriterObservation::Empty
    );
    let opens = world.lifecycle.core_opens();
    assert_eq!(opens, 1);
    let outcome = world
        .lifecycle
        .operate_write(target, Some(insert_batch("a", "alpha")))
        .await
        .expect("first publication");
    let WriterOperationOutcome::Confirmed {
        generation: published_generation,
        publication_id,
    } = outcome
    else {
        panic!("expected confirmed generation, got {outcome:?}");
    };
    assert_eq!(published_generation, 1);
    assert_ne!(publication_id.as_bytes(), &[0u8; 16]);
    assert_eq!(world.authority.publish_calls(), 1);
    assert_eq!(world.authority.cas_applied(), 1);
    assert_eq!(
        world.lifecycle.core_opens(),
        opens,
        "first batch reuses open"
    );
    let pointer = world.pointer();
    let committed = pointer.committed().expect("current committed");
    let intents = world.authority.committed();
    assert_eq!(intents.len(), 1);
    assert_eq!(intents[0].publication_id(), publication_id);
    assert_eq!(intents[0].committed().unwrap(), committed);
    assert_eq!(pointer.owner(), Some(owner_at(1)));
    assert_eq!(pointer.revision(), revision(3));
    assert!(world.store.puts() > 0, "candidate was uploaded");

    let reader_ws = temp_workspace("pub-t1-reader1");
    let reader = open_reader_for_pointer(&world, reader_ws.path(), &pointer).await;
    assert_eq!(query(&reader.snapshot(), "alpha"), vec!["a".to_owned()]);
    drop(reader);

    // Quiet reconcile of the confirmed unchanged descriptor reuses the handle.
    let before_quiet_opens = world.lifecycle.core_opens();
    world.store.reset();
    assert_eq!(
        world.lifecycle.reconcile(target).await.unwrap(),
        WriterObservation::Ready
    );
    assert_eq!(world.lifecycle.core_opens(), before_quiet_opens);
    assert_eq!(world.store.puts(), 0);
    assert_eq!(world.store.qpub_gets(), 1);
    assert_eq!(world.authority.cas_applied(), 1);
    let status = world.lifecycle.status(target);
    assert_eq!(status.observation, WriterObservation::Ready);
    assert_eq!(
        status.target.and_then(|value| value.generation()),
        Some(generation(1))
    );

    // The next changed batch rolls over once from the confirmed base.
    let outcome = world
        .lifecycle
        .operate_write(target, Some(insert_batch("b", "beta")))
        .await
        .expect("successor publication");
    let WriterOperationOutcome::Confirmed {
        generation: second_generation,
        ..
    } = outcome
    else {
        panic!("expected second confirmed generation");
    };
    assert_eq!(second_generation, 2);
    assert_eq!(world.lifecycle.core_opens(), before_quiet_opens + 1);
    assert_eq!(world.authority.publish_calls(), 2);
    assert_eq!(world.authority.cas_applied(), 2);
    let pointer = world.pointer();
    assert_eq!(pointer.committed().unwrap().generation(), generation(2));
    let reader = open_reader_for_pointer(&world, reader_ws.path(), &pointer).await;
    assert_eq!(query(&reader.snapshot(), "alpha"), vec!["a".to_owned()]);
    assert_eq!(query(&reader.snapshot(), "beta"), vec!["b".to_owned()]);
    drop(reader);

    // Explicit no-change probe publishes nothing and uploads nothing.
    let opens = world.lifecycle.core_opens();
    let calls = world.authority.publish_calls();
    world.store.reset();
    assert_eq!(
        world.lifecycle.operate_write(target, None).await.unwrap(),
        WriterOperationOutcome::NoChange
    );
    assert_eq!(world.lifecycle.core_opens(), opens);
    assert_eq!(world.authority.publish_calls(), calls);
    assert_eq!(world.authority.cas_applied(), 2);
    assert_eq!(world.store.puts(), 0);

    world.lifecycle.cancel(target).unwrap();
    wait_records(&world, 0).await;
    assert_eq!(workspace_entries(&world.workspace), 0);
}

#[tokio::test]
async fn writer_pub_t2_no_change_replay_and_quiet_confirmation_do_no_publication_work() {
    let world = World::new("pub-t2", false, 2, 2).await;
    let target = assignment(0);
    assert_eq!(
        world.lifecycle.reconcile(target).await.unwrap(),
        WriterObservation::Empty
    );
    let batch = insert_batch_with_idempotency("a", "alpha", "pub-t2-replay");
    assert!(matches!(
        world
            .lifecycle
            .operate_write(target, Some(batch.clone()))
            .await
            .unwrap(),
        WriterOperationOutcome::Confirmed { generation: 1, .. }
    ));
    assert_eq!(world.authority.publish_calls(), 1);
    assert_eq!(world.authority.cas_applied(), 1);

    let opens = world.lifecycle.core_opens();
    let pointer_bytes = world.fake.object(&pointer_key(shard(0)).unwrap()).unwrap();
    world.store.reset();
    let outcome = world
        .lifecycle
        .operate_write(target, Some(batch))
        .await
        .expect("replay preparation");
    assert_eq!(outcome, WriterOperationOutcome::NoChange);
    assert_eq!(world.lifecycle.core_opens(), opens + 1, "one clean reopen");
    assert_eq!(
        world.authority.publish_calls(),
        1,
        "no second publication ID"
    );
    assert_eq!(world.authority.cas_applied(), 1, "no second CAS");
    assert_eq!(world.store.puts(), 0, "no candidate upload");
    assert_eq!(
        world.fake.object(&pointer_key(shard(0)).unwrap()).unwrap(),
        pointer_bytes
    );

    // Quiet reconciliation after confirmation remains zero-open, zero-upload.
    let opens = world.lifecycle.core_opens();
    let qpub = world.lifecycle.qpub_reads();
    let evidence = world.lifecycle.evidence_observations();
    world.store.reset();
    for _ in 0..16 {
        assert_eq!(
            world.lifecycle.reconcile(target).await.unwrap(),
            WriterObservation::Ready
        );
    }
    assert_eq!(world.lifecycle.core_opens(), opens);
    assert_eq!(world.store.puts(), 0);
    assert_eq!(world.store.qpub_gets(), 16);
    assert_eq!(world.lifecycle.qpub_reads(), qpub + 16);
    assert_eq!(world.lifecycle.evidence_observations(), evidence + 16);
    assert_eq!(world.authority.publish_calls(), 1);
    assert_eq!(world.authority.cas_applied(), 1);

    world.lifecycle.cancel(target).unwrap();
    wait_records(&world, 0).await;
}

#[tokio::test]
async fn writer_pub_t4_lost_ack_reconciles_once_and_unresolved_keeps_admission_closed() {
    let world = World::new("pub-t4", false, 2, 2).await;
    let target = assignment(0);
    assert_eq!(
        world.lifecycle.reconcile(target).await.unwrap(),
        WriterObservation::Empty
    );
    world
        .authority
        .set_publish_mode(FakePublishMode::ApplyThenUnknown);
    let outcome = world
        .lifecycle
        .operate_write(target, Some(insert_batch("a", "alpha")))
        .await
        .expect("lost acknowledgment outcome");
    assert_eq!(outcome, WriterOperationOutcome::OutcomeUnknown);
    assert_eq!(world.authority.publish_calls(), 1);
    assert_eq!(world.authority.cas_applied(), 1);
    let pointer_before = world.fake.object(&pointer_key(shard(0)).unwrap()).unwrap();
    let pointer = world.pointer();
    assert_eq!(pointer.committed().unwrap().generation(), generation(1));
    let committed = world.authority.committed();
    assert_eq!(committed.len(), 1);
    let original_publication = committed[0].publication_id();
    assert_eq!(
        pointer.committed().unwrap(),
        committed[0].committed().unwrap()
    );
    assert_ne!(
        world.lifecycle.status(target).observation,
        WriterObservation::Ready
    );
    assert_eq!(
        world.lifecycle.begin_new_work(target).await.unwrap_err(),
        WriterError::PublicationPending
    );
    assert_eq!(
        world
            .lifecycle
            .operate_write(target, Some(insert_batch("x", "xray")))
            .await
            .unwrap_err(),
        WriterOperationError::PendingPublication
    );

    // Reconciliation confirms the exact original current commitment once,
    // without a second CAS or candidate upload.
    world.store.reset();
    let outcome = world
        .lifecycle
        .operate_write(target, None)
        .await
        .expect("current reconciliation");
    assert_eq!(
        outcome,
        WriterOperationOutcome::ReconciledCurrent {
            generation: 1,
            publication_id: original_publication,
        }
    );
    assert_eq!(world.authority.reconcile_calls(), 1);
    assert_eq!(world.authority.cas_applied(), 1, "no second CAS");
    assert_eq!(world.authority.publish_calls(), 1, "no second publish");
    assert_eq!(
        world.store.puts(),
        0,
        "no candidate upload during reconcile"
    );
    assert_eq!(
        world.fake.object(&pointer_key(shard(0)).unwrap()).unwrap(),
        pointer_before
    );
    assert_eq!(
        world.lifecycle.status(target).observation,
        WriterObservation::Ready
    );
    let guard = world.lifecycle.begin_new_work(target).await.unwrap();
    assert_eq!(guard.target().generation(), Some(generation(1)));
    drop(guard);

    // A second changed operation reaches a second lost acknowledgment and an
    // explicitly unresolved reconciliation keeps admission closed and charges
    // owned until cleanup releases them exactly once.
    world
        .authority
        .set_publish_mode(FakePublishMode::ApplyThenUnknown);
    let outcome = world
        .lifecycle
        .operate_write(target, Some(insert_batch("b", "beta")))
        .await
        .unwrap();
    assert_eq!(outcome, WriterOperationOutcome::OutcomeUnknown);
    assert_eq!(world.authority.cas_applied(), 2);
    let second_pointer_bytes = world.fake.object(&pointer_key(shard(0)).unwrap()).unwrap();
    world
        .authority
        .set_reconcile_mode(FakeReconcileMode::Unknown);
    let opens = world.lifecycle.core_opens();
    world.store.reset();
    assert_eq!(
        world.lifecycle.operate_write(target, None).await.unwrap(),
        WriterOperationOutcome::OutcomeUnknown
    );
    assert_eq!(
        world.lifecycle.operate_write(target, None).await.unwrap(),
        WriterOperationOutcome::OutcomeUnknown
    );
    assert_eq!(world.authority.reconcile_calls(), 3);
    assert_eq!(world.authority.cas_applied(), 2);
    assert_eq!(world.authority.publish_calls(), 2);
    assert_eq!(world.lifecycle.core_opens(), opens);
    assert_eq!(world.store.puts(), 0);
    assert_eq!(
        world.fake.object(&pointer_key(shard(0)).unwrap()).unwrap(),
        second_pointer_bytes
    );
    assert_eq!(
        world.lifecycle.begin_new_work(target).await.unwrap_err(),
        WriterError::PublicationPending
    );
    assert_eq!(world.lifecycle.owner().snapshot().held.writer_slots(), 1);
    assert_eq!(workspace_entries(&world.workspace), 1);
    world.lifecycle.cancel(target).unwrap();
    wait_records(&world, 0).await;
    assert_eq!(world.lifecycle.owner().snapshot().held.writer_slots(), 0);
    assert_eq!(workspace_entries(&world.workspace), 0);
}

#[tokio::test]
async fn writer_pub_t5_pre_submission_and_stale_identity_refuse_without_cas() {
    let target = assignment(0);
    let batch = || insert_batch("a", "alpha");

    // Verified pre-dispatch timeout and Authority leadership refusal happen
    // after local preparation but before any CAS or local confirmation.
    for (label, error) in [
        (
            "timeout",
            CallError::Remote(ServiceError::new(ErrorCode::DeadlineExceeded, None)),
        ),
        (
            "leadership",
            CallError::Remote(ServiceError::new(ErrorCode::Unavailable, None)),
        ),
    ] {
        let world = World::new(&format!("pub-t5-{label}"), false, 2, 2).await;
        assert_eq!(
            world.lifecycle.reconcile(target).await.unwrap(),
            WriterObservation::Empty
        );
        let pointer_bytes = world.fake.object(&pointer_key(shard(0)).unwrap()).unwrap();
        *world.authority.defer_failure.lock().unwrap() = Some(error);
        let result = world.lifecycle.operate_write(target, Some(batch())).await;
        assert_eq!(result.unwrap_err(), WriterOperationError::E2Transport);
        assert_eq!(world.authority.cas_applied(), 0);
        assert_eq!(world.authority.publish_calls(), 1);
        assert_eq!(
            world.fake.object(&pointer_key(shard(0)).unwrap()).unwrap(),
            pointer_bytes
        );
        assert_ne!(
            world.lifecycle.status(target).observation,
            WriterObservation::Ready
        );
        assert!(world.lifecycle.begin_new_work(target).await.is_err());
        wait_records(&world, 0).await;
        assert_eq!(workspace_entries(&world.workspace), 0);
    }

    // Wrong assignment, incarnation, owner/grant, enrolment, recovery gate and
    // expired lease each refuse new submission with zero CAS and unchanged QPUB.
    for case in [
        "assignment",
        "incarnation",
        "grant",
        "enrolment",
        "recovery",
        "lease",
    ] {
        let world = World::new(&format!("pub-t5-{case}"), false, 2, 2).await;
        assert_eq!(
            world.lifecycle.reconcile(target).await.unwrap(),
            WriterObservation::Empty
        );
        let pointer_bytes = world.fake.object(&pointer_key(shard(0)).unwrap()).unwrap();
        let old_operation = world.lifecycle.owner().assignment_operations(target)[0];
        match case {
            "assignment" => world.proof.set_assignment_in_view(assignment_at(0, 2)),
            "incarnation" => world.proof.set_live_incarnation(inc(2)),
            "grant" => world.proof.set_grant(Some(grant_with_recovery(1, 2, 1))),
            "enrolment" => world.proof.set_enrollment_current(false),
            "recovery" => world.proof.set_recovery(None),
            "lease" => world.proof.set_lease(Some(LocalLeaseProof::fixture(
                nid(1),
                inc(1),
                tokio::time::Instant::now() - Duration::from_secs(1),
            ))),
            _ => unreachable!(),
        }
        let result = world.lifecycle.operate_write(target, Some(batch())).await;
        let error = result.expect_err("stale identity must refuse");
        assert!(
            matches!(error, WriterOperationError::Writer(_)),
            "{case}: expected typed writer refusal, got {error:?}"
        );
        assert_eq!(world.authority.publish_calls(), 0, "{case}: no E2 call");
        assert_eq!(world.authority.cas_applied(), 0, "{case}: no CAS");
        assert_eq!(
            world.fake.object(&pointer_key(shard(0)).unwrap()).unwrap(),
            pointer_bytes,
            "{case}: QPUB unchanged"
        );
        assert_ne!(
            world.lifecycle.status(target).observation,
            WriterObservation::Ready,
            "{case}: no local readiness"
        );
        let _ = old_operation;
    }
}

#[tokio::test]
async fn writer_pub_t9_false_success_echo_and_authority_corruption_refuse_confirmation() {
    let target = assignment(0);
    // Correlated false success without QPUB mutation must not confirm Core.
    for (label, mode, corrupt) in [
        ("false-success", FakePublishMode::FalseSuccess, None),
        (
            "mismatched-echo",
            FakePublishMode::MismatchedAttemptEcho,
            None,
        ),
        ("missing-qpub", FakePublishMode::Apply, Some("missing")),
        ("corrupt-qpub", FakePublishMode::Apply, Some("corrupt")),
    ] {
        let world = World::new(&format!("pub-t9-{label}"), false, 2, 2).await;
        assert_eq!(
            world.lifecycle.reconcile(target).await.unwrap(),
            WriterObservation::Empty
        );
        world.authority.set_publish_mode(mode);
        let key = pointer_key(shard(0)).unwrap();
        if let Some(kind) = corrupt {
            if kind == "missing" {
                let store = Arc::clone(&world.store);
                let key_text = key.as_str().to_owned();
                world
                    .authority
                    .set_post_apply_hook(move || store.set_missing(key_text));
            } else {
                let fake = Arc::clone(&world.fake);
                let key_clone = key.clone();
                world.authority.set_post_apply_hook(move || {
                    fake.insert_raw(&key_clone, b"corrupt");
                });
            }
        }
        let pointer_before = world.fake.object(&key).unwrap();
        let result = world
            .lifecycle
            .operate_write(target, Some(insert_batch("a", "alpha")))
            .await;
        let expected_error = match mode {
            FakePublishMode::FalseSuccess => WriterOperationError::ConfirmationRefused,
            FakePublishMode::MismatchedAttemptEcho => WriterOperationError::E2InvalidReply,
            _ => WriterOperationError::ConfirmationRefused,
        };
        assert_eq!(
            result.unwrap_err(),
            expected_error,
            "{label}: expected refusal at the post-preparation boundary"
        );
        assert_ne!(
            world.lifecycle.status(target).observation,
            WriterObservation::Ready,
            "{label}: no local readiness"
        );
        assert_eq!(
            world.lifecycle.begin_new_work(target).await.unwrap_err(),
            WriterError::PublicationPending,
            "{label}: pending remains admission-closed"
        );
        if corrupt.is_none() {
            assert_eq!(
                world.fake.object(&key).unwrap(),
                pointer_before,
                "{label}: QPUB unchanged"
            );
        }
        if mode == FakePublishMode::Apply {
            assert_eq!(world.authority.cas_applied(), 1, "{label}: CAS applied");
        } else {
            assert_eq!(world.authority.cas_applied(), 0, "{label}: no CAS");
        }
    }
}

#[tokio::test]
async fn writer_pub_t3_materialization_limit_pending_serialization_and_competing_winner() {
    let fixture = TwoShardFixture::new_with("pub-t3", 2, 1).await;
    fixture.activate_second_shard();
    let target_a = fixture.target_a;
    let target_b = fixture.target_b;
    let world = fixture.world;
    assert_eq!(
        world.lifecycle.reconcile(target_a).await.unwrap(),
        WriterObservation::Empty
    );
    assert_eq!(
        world.lifecycle.reconcile(target_b).await.unwrap(),
        WriterObservation::Ready
    );
    let opens = world.lifecycle.core_opens();
    assert_eq!(opens, 2);

    let (arrived, release) = world.authority.arm_publish_pause();
    let first_lifecycle = Arc::clone(&world.lifecycle);
    let mut first = super::test_wait::OwnedTask::new(tokio::spawn(async move {
        first_lifecycle
            .operate_write(target_a, Some(insert_batch("a1", "alpha")))
            .await
    }));
    if let Err(error) = writer_pub_t3_await_arrival(
        &world,
        target_a,
        &mut first,
        arrived,
        "writer_pub_t3 first publication arrival",
        WRITER_PUB_T3_STAGE_WAIT_BOUND,
    )
    .await
    {
        if !first.is_finished() {
            super::test_wait::abort_and_reap_stage_task(
                first.handle_mut(),
                WRITER_PUB_T3_STAGE_WAIT_BOUND,
                "writer_pub_t3 first publication arrival cleanup",
                || writer_pub_t3_stage_state(&world, target_a, "first publication arrival cleanup"),
            )
            .await;
        }
        panic!("{error}");
    }
    assert_eq!(world.authority.publish_calls(), 1);
    assert_eq!(world.authority.cas_applied(), 0);
    assert_eq!(
        world
            .lifecycle
            .owner()
            .snapshot()
            .held
            .materialization_slots(),
        1
    );
    assert!(
        world
            .lifecycle
            .owner()
            .snapshot()
            .peak
            .materialization_slots()
            <= 1
    );

    // One-over-limit materialization admission rejects before apply/prepare.
    let puts_before = world.store.puts();
    let capacity = world
        .lifecycle
        .operate_write(target_b, Some(insert_batch("b1", "beta")))
        .await
        .unwrap_err();
    assert_eq!(
        capacity,
        WriterOperationError::Writer(WriterError::Capacity)
    );
    assert_eq!(world.lifecycle.core_opens(), opens, "no extra Core open");
    assert_eq!(world.store.puts(), puts_before, "no second local upload");
    assert_eq!(world.authority.publish_calls(), 1);
    assert_eq!(
        world
            .lifecycle
            .owner()
            .snapshot()
            .held
            .materialization_slots(),
        1
    );

    // A simultaneous same-shard changed operation reaches the same-assignment
    // lane synchronously and remains directly Pending without preparing a
    // second candidate while the first is pending.
    use std::future::Future;
    use std::task::{Context, Poll};
    let waker = std::task::Waker::noop();
    let mut context = Context::from_waker(waker);
    let mut second = Box::pin(
        world
            .lifecycle
            .operate_write(target_a, Some(insert_batch("a2", "alpha2"))),
    );
    assert!(
        matches!(second.as_mut().poll(&mut context), Poll::Pending),
        "second same-shard operation must block at the lane lock"
    );
    assert_eq!(world.lifecycle.core_opens(), opens, "no extra Core open");
    assert_eq!(world.store.puts(), puts_before, "no extra local upload");
    assert_eq!(
        world.authority.publish_calls(),
        1,
        "no extra CAS submission"
    );
    assert_eq!(
        world.authority.cas_applied(),
        0,
        "first publication is still parked"
    );
    assert_ne!(
        world.lifecycle.status(target_a).observation,
        WriterObservation::Ready
    );

    release.send(()).expect("release first publish");
    let first_join = match super::test_wait::try_bounded_stage_wait(
        WRITER_PUB_T3_STAGE_WAIT_BOUND,
        "writer_pub_t3 first publication completion",
        || writer_pub_t3_stage_state(&world, target_a, "first publication completion"),
        first.handle_mut(),
    )
    .await
    {
        Ok(joined) => joined,
        Err(error) => {
            drop(second);
            if !first.is_finished() {
                super::test_wait::abort_and_reap_stage_task(
                    first.handle_mut(),
                    WRITER_PUB_T3_STAGE_WAIT_BOUND,
                    "writer_pub_t3 first publication completion cleanup",
                    || {
                        writer_pub_t3_stage_state(
                            &world,
                            target_a,
                            "first publication completion cleanup",
                        )
                    },
                )
                .await;
            }
            panic!("{error}");
        }
    };
    let first_outcome = first_join.expect("first join").expect("first result");
    assert!(matches!(
        first_outcome,
        WriterOperationOutcome::Confirmed { generation: 1, .. }
    ));
    let second_outcome = match super::test_wait::try_bounded_stage_wait(
        WRITER_PUB_T3_STAGE_WAIT_BOUND,
        "writer_pub_t3 second publication completion",
        || writer_pub_t3_stage_state(&world, target_a, "second publication completion"),
        second,
    )
    .await
    {
        Ok(result) => result,
        Err(error) => panic!("{error}"),
    };
    assert!(matches!(
        second_outcome,
        Ok(WriterOperationOutcome::Confirmed { generation: 2, .. })
    ));
    assert_eq!(world.authority.cas_applied(), 2);
    assert_eq!(world.lifecycle.core_opens(), opens + 1, "one rollover open");
    assert_eq!(
        world
            .lifecycle
            .owner()
            .snapshot()
            .held
            .materialization_slots(),
        0
    );

    // Competing valid owner attempts produce one winning generation; the loser
    // leaves immutable bytes uncommitted and submits no CAS.
    let fake = Arc::new(FakeObjectStore::immutable());
    let seed_ws = temp_workspace("pub-t3-seed");
    let prepared = prepare_generation(&fake, seed_ws.path(), &[("seed", "seed")], None).await;
    let first_world = World::from_parts(
        temp_workspace("pub-t3-compete-a"),
        Arc::clone(&fake),
        prepared.clone(),
        false,
        2,
        2,
        false,
    );
    let second_world = World::from_parts(
        temp_workspace("pub-t3-compete-b"),
        Arc::clone(&fake),
        prepared,
        false,
        2,
        2,
        false,
    );
    assert_eq!(
        first_world.lifecycle.reconcile(target_a).await.unwrap(),
        WriterObservation::Empty
    );
    assert_eq!(
        second_world.lifecycle.reconcile(target_a).await.unwrap(),
        WriterObservation::Empty
    );
    let (arrived, release) = first_world.authority.arm_publish_pause();
    let old_lifecycle = Arc::clone(&first_world.lifecycle);
    let mut old_call = super::test_wait::OwnedTask::new(tokio::spawn(async move {
        old_lifecycle
            .operate_write(target_a, Some(insert_batch("old", "epsilon")))
            .await
    }));
    if let Err(error) = writer_pub_t3_await_arrival(
        &first_world,
        target_a,
        &mut old_call,
        arrived,
        "writer_pub_t3 competing old-attempt arrival",
        WRITER_PUB_T3_STAGE_WAIT_BOUND,
    )
    .await
    {
        if !old_call.is_finished() {
            super::test_wait::abort_and_reap_stage_task(
                old_call.handle_mut(),
                WRITER_PUB_T3_STAGE_WAIT_BOUND,
                "writer_pub_t3 competing old-attempt arrival cleanup",
                || {
                    writer_pub_t3_stage_state(
                        &first_world,
                        target_a,
                        "competing old-attempt arrival cleanup",
                    )
                },
            )
            .await;
        }
        panic!("{error}");
    }
    let winner = match super::test_wait::try_bounded_stage_wait(
        WRITER_PUB_T3_STAGE_WAIT_BOUND,
        "writer_pub_t3 competing winner completion",
        || writer_pub_t3_stage_state(&second_world, target_a, "competing winner completion"),
        second_world
            .lifecycle
            .operate_write(target_a, Some(insert_batch("winner", "omega"))),
    )
    .await
    {
        Ok(result) => result,
        Err(error) => {
            drop(release);
            if !old_call.is_finished() {
                super::test_wait::abort_and_reap_stage_task(
                    old_call.handle_mut(),
                    WRITER_PUB_T3_STAGE_WAIT_BOUND,
                    "writer_pub_t3 competing winner completion cleanup",
                    || {
                        writer_pub_t3_stage_state(
                            &first_world,
                            target_a,
                            "competing winner completion cleanup",
                        )
                    },
                )
                .await;
            }
            panic!("{error}");
        }
    }
    .expect("winner publication");
    assert!(matches!(
        winner,
        WriterOperationOutcome::Confirmed { generation: 1, .. }
    ));
    release.send(()).expect("release losing old attempt");
    let loser_join = match super::test_wait::try_bounded_stage_wait(
        WRITER_PUB_T3_STAGE_WAIT_BOUND,
        "writer_pub_t3 competing loser completion",
        || writer_pub_t3_stage_state(&first_world, target_a, "competing loser completion"),
        old_call.handle_mut(),
    )
    .await
    {
        Ok(joined) => joined,
        Err(error) => {
            if !old_call.is_finished() {
                super::test_wait::abort_and_reap_stage_task(
                    old_call.handle_mut(),
                    WRITER_PUB_T3_STAGE_WAIT_BOUND,
                    "writer_pub_t3 competing loser completion cleanup",
                    || {
                        writer_pub_t3_stage_state(
                            &first_world,
                            target_a,
                            "competing loser completion cleanup",
                        )
                    },
                )
                .await;
            }
            panic!("{error}");
        }
    };
    let loser = loser_join
        .expect("loser join")
        .expect("loser typed outcome");
    assert_eq!(loser, WriterOperationOutcome::Rejected);
    let pointer_bytes = fake
        .object(&pointer_key(shard(0)).unwrap())
        .expect("committed pointer");
    let pointer = PublicationPointer::decode(&pointer_bytes, shard(0)).unwrap();
    let winning_attempt = second_world.authority.last_publish().unwrap().0;
    let losing_attempt = first_world.authority.last_publish().unwrap().0;
    assert_ne!(
        winning_attempt.publication_id(),
        losing_attempt.publication_id()
    );
    assert_eq!(
        pointer.committed().unwrap().publication_id(),
        winning_attempt.publication_id()
    );
    assert_ne!(
        pointer.committed().unwrap().manifest(),
        losing_attempt.candidate().manifest()
    );
    assert_eq!(second_world.authority.cas_applied(), 1);
    assert_eq!(first_world.authority.cas_applied(), 0);
    // Losing immutable candidate bytes exist but no authoritative pointer names them.
    let losing_manifest_key = format!(
        "{}/index/manifests/g-{:016x}-{}.manifest",
        canonical_data_prefix(shard(0)).unwrap().as_str(),
        losing_attempt.generation(),
        losing_attempt.candidate().manifest().digest.to_hex()
    );
    assert!(fake.contains(&ObjectKey::parse(losing_manifest_key).unwrap()));
}

#[tokio::test]
async fn writer_pub_t3_withheld_arrival_and_completion_are_bounded_and_cleaned() {
    let limit = Duration::from_millis(100);
    let target = assignment(0);

    // Withheld arrival: the publish handler reaches the paused stage and
    // retains the arrival sender without sending its event. The stage wait
    // times out with exact work counters and no forbidden extra work.
    let arrival_world = World::new("pub-t3-withheld-arrival", false, 2, 1).await;
    assert_eq!(
        arrival_world.lifecycle.reconcile(target).await.unwrap(),
        WriterObservation::Empty
    );
    let opens_before = arrival_world.lifecycle.core_opens();
    let (arrived, release, entered) = arrival_world.authority.arm_publish_pause_withheld_arrival();
    let first_lifecycle = Arc::clone(&arrival_world.lifecycle);
    let mut first = super::test_wait::OwnedTask::new(tokio::spawn(async move {
        first_lifecycle
            .operate_write(target, Some(insert_batch("a1", "alpha")))
            .await
    }));
    super::test_wait::try_bounded_stage_wait(
        super::test_wait::LOCAL_WAIT_BOUND,
        "writer_pub_t3 withheld arrival stage entry",
        || writer_pub_t3_stage_state(&arrival_world, target, "withheld arrival stage entry"),
        entered,
    )
    .await
    .expect("withheld arrival stage entry bound")
    .expect("publish handler reached paused stage");
    let entered_state = writer_pub_t3_stage_state(&arrival_world, target, "withheld arrival stage");
    assert_eq!(arrival_world.authority.publish_calls(), 1);
    assert_eq!(arrival_world.authority.cas_applied(), 0);
    assert_eq!(arrival_world.lifecycle.core_opens(), opens_before);
    let puts_at_stage = arrival_world.store.puts();
    assert!(
        puts_at_stage > 0,
        "prepared candidate uploads reached publish: {puts_at_stage}"
    );
    assert_eq!(
        arrival_world
            .lifecycle
            .owner()
            .snapshot()
            .held
            .materialization_slots(),
        1
    );
    let error = tokio::time::timeout(
        Duration::from_secs(5),
        writer_pub_t3_await_arrival(
            &arrival_world,
            target,
            &mut first,
            arrived,
            "writer_pub_t3 withheld arrival",
            limit,
        ),
    )
    .await
    .expect("outer disposable safety watchdog must not fire before the inner stage bound")
    .expect_err("retained arrival sender must not satisfy arrival");
    assert!(
        error.contains("timed out")
            && error.contains("stage=writer_pub_t3 withheld arrival")
            && error.contains("publish_calls=1")
            && error.contains("cas_applied=0")
            && error.contains(&format!("uploads={puts_at_stage}"))
            && error.contains(&format!("core_opens={opens_before}"))
            && error.contains("last_owner_snapshot="),
        "{error}"
    );
    let after_timeout_state =
        writer_pub_t3_stage_state(&arrival_world, target, "withheld arrival after timeout");
    assert!(
        after_timeout_state
            .contains(&entered_state[entered_state.find("last_owner_snapshot=").unwrap()..]),
        "no work changed during withheld arrival wait: before={entered_state} after={after_timeout_state}"
    );
    assert_eq!(arrival_world.authority.publish_calls(), 1);
    assert_eq!(arrival_world.authority.cas_applied(), 0);
    assert_eq!(arrival_world.store.puts(), puts_at_stage);
    assert_eq!(arrival_world.lifecycle.core_opens(), opens_before);
    assert!(!first.is_finished(), "withheld arrival owner still parked");
    super::test_wait::abort_and_reap_stage_task(
        first.handle_mut(),
        super::test_wait::LOCAL_WAIT_BOUND,
        "writer_pub_t3 withheld arrival cleanup",
        || writer_pub_t3_stage_state(&arrival_world, target, "withheld arrival cleanup"),
    )
    .await;
    assert!(first.is_finished(), "aborted arrival owner reaped");
    drop(release);

    // Post-arrival stalled completion: arrival succeeds, the release sender is
    // retained, and the first spawned join times out with last owner and work
    // counters. No extra publication or CAS occurs before cleanup.
    let completion_world = World::new("pub-t3-stalled-completion", false, 2, 1).await;
    assert_eq!(
        completion_world.lifecycle.reconcile(target).await.unwrap(),
        WriterObservation::Empty
    );
    let (arrived, release) = completion_world.authority.arm_publish_pause();
    let first_lifecycle = Arc::clone(&completion_world.lifecycle);
    let mut first = super::test_wait::OwnedTask::new(tokio::spawn(async move {
        first_lifecycle
            .operate_write(target, Some(insert_batch("a1", "alpha")))
            .await
    }));
    writer_pub_t3_await_arrival(
        &completion_world,
        target,
        &mut first,
        arrived,
        "writer_pub_t3 stalled completion arrival",
        super::test_wait::LOCAL_WAIT_BOUND,
    )
    .await
    .expect("arrival precedes stalled completion");
    let completion_puts = completion_world.store.puts();
    let completion_opens = completion_world.lifecycle.core_opens();
    let error = tokio::time::timeout(
        Duration::from_secs(5),
        super::test_wait::try_bounded_stage_wait(
            limit,
            "writer_pub_t3 stalled first completion",
            || writer_pub_t3_stage_state(&completion_world, target, "stalled first completion"),
            first.handle_mut(),
        ),
    )
    .await
    .expect("outer disposable safety watchdog must not fire before the inner stage bound")
    .expect_err("retained release must stall first completion");
    assert!(
        error.contains("timed out")
            && error.contains("stage=writer_pub_t3 stalled first completion")
            && error.contains("publish_calls=1")
            && error.contains("cas_applied=0")
            && error.contains(&format!("uploads={completion_puts}"))
            && error.contains(&format!("core_opens={completion_opens}"))
            && error.contains("last_owner_snapshot="),
        "{error}"
    );
    assert_eq!(completion_world.authority.publish_calls(), 1);
    assert_eq!(completion_world.authority.cas_applied(), 0);
    assert_eq!(completion_world.store.puts(), completion_puts);
    assert_eq!(completion_world.lifecycle.core_opens(), completion_opens);
    assert_eq!(
        completion_world
            .lifecycle
            .owner()
            .snapshot()
            .held
            .materialization_slots(),
        1
    );
    super::test_wait::abort_and_reap_stage_task(
        first.handle_mut(),
        super::test_wait::LOCAL_WAIT_BOUND,
        "writer_pub_t3 stalled first completion cleanup",
        || writer_pub_t3_stage_state(&completion_world, target, "stalled first cleanup"),
    )
    .await;
    assert!(first.is_finished(), "aborted completion owner reaped");
    drop(release);

    // Post-arrival stalled inline second completion: the second same-shard
    // operation remains directly Pending behind the held first lane and its
    // completion wait times out without preparing or submitting extra work.
    let second_world = World::new("pub-t3-stalled-second", false, 2, 1).await;
    assert_eq!(
        second_world.lifecycle.reconcile(target).await.unwrap(),
        WriterObservation::Empty
    );
    let (arrived, release) = second_world.authority.arm_publish_pause();
    let first_lifecycle = Arc::clone(&second_world.lifecycle);
    let mut first = super::test_wait::OwnedTask::new(tokio::spawn(async move {
        first_lifecycle
            .operate_write(target, Some(insert_batch("a1", "alpha")))
            .await
    }));
    writer_pub_t3_await_arrival(
        &second_world,
        target,
        &mut first,
        arrived,
        "writer_pub_t3 stalled second arrival",
        super::test_wait::LOCAL_WAIT_BOUND,
    )
    .await
    .expect("first arrival precedes second pending");
    use std::future::Future;
    use std::task::{Context, Poll};
    let waker = std::task::Waker::noop();
    let mut context = Context::from_waker(waker);
    let mut second = Box::pin(
        second_world
            .lifecycle
            .operate_write(target, Some(insert_batch("a2", "alpha2"))),
    );
    assert!(
        matches!(second.as_mut().poll(&mut context), Poll::Pending),
        "second same-shard operation blocks at the lane lock"
    );
    let second_puts = second_world.store.puts();
    let second_opens = second_world.lifecycle.core_opens();
    let error = tokio::time::timeout(
        Duration::from_secs(5),
        super::test_wait::try_bounded_stage_wait(
            limit,
            "writer_pub_t3 stalled second completion",
            || writer_pub_t3_stage_state(&second_world, target, "stalled second completion"),
            second,
        ),
    )
    .await
    .expect("outer disposable safety watchdog must not fire before the inner stage bound")
    .expect_err("held first lane must stall second completion");
    assert!(
        error.contains("timed out")
            && error.contains("stage=writer_pub_t3 stalled second completion")
            && error.contains("publish_calls=1")
            && error.contains("cas_applied=0")
            && error.contains(&format!("uploads={second_puts}"))
            && error.contains(&format!("core_opens={second_opens}"))
            && error.contains("last_owner_snapshot="),
        "{error}"
    );
    assert_eq!(second_world.authority.publish_calls(), 1);
    assert_eq!(second_world.authority.cas_applied(), 0);
    assert_eq!(second_world.store.puts(), second_puts);
    assert_eq!(second_world.lifecycle.core_opens(), second_opens);
    super::test_wait::abort_and_reap_stage_task(
        first.handle_mut(),
        super::test_wait::LOCAL_WAIT_BOUND,
        "writer_pub_t3 stalled second cleanup",
        || writer_pub_t3_stage_state(&second_world, target, "stalled second cleanup"),
    )
    .await;
    assert!(first.is_finished(), "aborted second-lane owner reaped");
    drop(release);
}

#[tokio::test]
async fn writer_pub_t6_old_publication_before_takeover_reconciles_historical_without_old_admission()
{
    let target = assignment(0);
    let fake = Arc::new(FakeObjectStore::immutable());
    let seed_ws = temp_workspace("pub-t6-seed");
    let prepared = prepare_generation(&fake, seed_ws.path(), &[("seed", "seed")], None).await;
    let old_world = World::from_parts(
        temp_workspace("pub-t6-old"),
        Arc::clone(&fake),
        prepared.clone(),
        false,
        2,
        2,
        false,
    );
    assert_eq!(
        old_world.lifecycle.reconcile(target).await.unwrap(),
        WriterObservation::Empty
    );
    old_world
        .authority
        .set_publish_mode(FakePublishMode::ApplyThenUnknown);
    let old_outcome = old_world
        .lifecycle
        .operate_write(target, Some(insert_batch("a", "alpha")))
        .await
        .unwrap();
    assert_eq!(old_outcome, WriterOperationOutcome::OutcomeUnknown);
    assert_eq!(old_world.authority.cas_applied(), 1);
    let old_intent = old_world.authority.committed().pop().unwrap();
    let old_publication = old_intent.publication_id();

    // Successor owner installation preserves the committed generation/document.
    let current = old_world.pointer();
    let new_grant = grant_with_recovery(1, 2, 1);
    let new_owner = owner_with_recovery(1, 2);
    let successor_pointer =
        changed(current.install_owner(current.revision(), shard(0), recovery(1), new_owner));
    let successor_world = World::from_parts(
        temp_workspace("pub-t6-succ"),
        Arc::clone(&fake),
        prepared,
        false,
        2,
        2,
        false,
    );
    successor_world.set_pointer(&successor_pointer);
    successor_world.proof.set_grant(Some(new_grant));
    assert_eq!(
        successor_world.lifecycle.reconcile(target).await.unwrap(),
        WriterObservation::Ready
    );
    let guard = successor_world
        .lifecycle
        .begin_new_work(target)
        .await
        .unwrap();
    let expected_remote =
        RemoteGeneration::new(1, successor_pointer.committed().unwrap().manifest()).unwrap();
    guard
        .with_writer(|writer| {
            assert_eq!(
                writer.confirmed_base(),
                &RemoteBaseGeneration::Committed(expected_remote)
            );
            assert_eq!(
                query(&writer.reader().unwrap(), "alpha"),
                vec!["a".to_owned()]
            );
        })
        .unwrap();
    drop(guard);

    // A later commit under the successor makes the old intent historical.
    let later = successor_world
        .lifecycle
        .operate_write(target, Some(insert_batch("b", "beta")))
        .await
        .expect("later successor commit");
    assert!(matches!(
        later,
        WriterOperationOutcome::Confirmed { generation: 2, .. }
    ));
    let pointer_before = fake.object(&pointer_key(shard(0)).unwrap()).unwrap();
    let historical = old_world
        .lifecycle
        .operate_write(target, None)
        .await
        .expect("historical reconciliation");
    assert_eq!(
        historical,
        WriterOperationOutcome::ReconciledHistorical {
            generation: 1,
            publication_id: old_publication,
        }
    );
    assert_eq!(old_world.authority.cas_applied(), 1, "no second CAS");
    assert_eq!(old_world.authority.publish_calls(), 1, "no second publish");
    assert_eq!(
        fake.object(&pointer_key(shard(0)).unwrap()).unwrap(),
        pointer_before
    );
    assert_ne!(
        old_world.lifecycle.status(target).observation,
        WriterObservation::Ready
    );
    assert!(
        old_world.lifecycle.begin_new_work(target).await.is_err(),
        "historical proof never reopens old admission"
    );
    wait_records(&old_world, 0).await;
    // Old publication after successor installation is refused with no CAS.
    let rejected = old_world
        .lifecycle
        .operate_write(target, Some(insert_batch("c", "gamma")))
        .await;
    assert!(rejected.is_err());
    assert_eq!(old_world.authority.publish_calls(), 1);
    assert_eq!(old_world.authority.cas_applied(), 1);
    assert_eq!(
        fake.object(&pointer_key(shard(0)).unwrap()).unwrap(),
        pointer_before
    );
    successor_world.lifecycle.cancel(target).unwrap();
    wait_records(&successor_world, 0).await;
}

#[tokio::test]
async fn writer_pub_t7_success_reply_owner_change_never_confirms_old_and_recovery_reopens_exact() {
    let target = assignment(0);
    let world = World::new("pub-t7", false, 2, 2).await;
    assert_eq!(
        world.lifecycle.reconcile(target).await.unwrap(),
        WriterObservation::Empty
    );
    let new_grant = grant_with_recovery(1, 2, 1);
    let new_owner = owner_with_recovery(1, 2);
    let fake = Arc::clone(&world.fake);
    let proof = Arc::clone(&world.proof);
    world.authority.set_post_apply_hook(move || {
        let key = pointer_key(shard(0)).unwrap();
        let current = PublicationPointer::decode(&fake.object(&key).unwrap(), shard(0)).unwrap();
        let successor =
            changed(current.install_owner(current.revision(), shard(0), recovery(1), new_owner));
        fake.insert_raw(&key, &successor.encode().unwrap());
        proof.set_grant(Some(new_grant));
    });
    let result = world
        .lifecycle
        .operate_write(target, Some(insert_batch("a", "alpha")))
        .await;
    assert_eq!(
        result.unwrap_err(),
        WriterOperationError::ConfirmationRefused
    );
    assert_eq!(world.authority.cas_applied(), 1, "durable success recorded");
    let old_publication = world.authority.committed()[0].publication_id();
    let pointer = world.pointer();
    assert_eq!(pointer.committed().unwrap().generation(), generation(1));
    assert_eq!(pointer.owner(), Some(new_owner));
    assert_eq!(
        world.lifecycle.begin_new_work(target).await.unwrap_err(),
        WriterError::PublicationPending
    );

    // The exact successor opens from the verified committed base without
    // confirming or presenting the old admission as ready.
    let opens = world.lifecycle.core_opens();
    assert_eq!(
        world.lifecycle.reconcile(target).await.unwrap(),
        WriterObservation::Ready
    );
    assert_eq!(world.lifecycle.core_opens(), opens + 1);
    let guard = world.lifecycle.begin_new_work(target).await.unwrap();
    assert_eq!(guard.binding().owner(), new_owner);
    guard
        .with_writer(|writer| {
            assert_eq!(
                query(&writer.reader().unwrap(), "alpha"),
                vec!["a".to_owned()]
            );
        })
        .unwrap();
    drop(guard);

    // The fresh successor may publish its own new generation while the old
    // superseded intent remains bounded for read-only historical reconciliation.
    let second = world
        .lifecycle
        .operate_write(target, Some(insert_batch("b", "beta")))
        .await
        .unwrap();
    let WriterOperationOutcome::Confirmed { generation: 2, .. } = second else {
        panic!("expected successor confirmation");
    };
    assert_eq!(
        world.lifecycle.operate_write(target, None).await.unwrap(),
        WriterOperationOutcome::ReconciledHistorical {
            generation: 1,
            publication_id: old_publication,
        }
    );
    assert_eq!(
        world.pointer().committed().unwrap().generation(),
        generation(2)
    );

    // Recovery barrier advances the recovery generation and invalidates the old
    // grant while preserving the committed base and documents.
    let recovered_grant = grant_with_recovery(2, 1, 1);
    let recovered_owner = owner_with_recovery(2, 1);
    let recovered = recovered_pointer(&world.pointer(), 1, 1);
    world.proof.set_recovery(completed_recovery(shard(0), 1));
    world.proof.set_grant(Some(recovered_grant));
    world.set_pointer(&recovered);
    assert_eq!(
        world.lifecycle.reconcile(target).await.unwrap(),
        WriterObservation::Ready
    );
    let guard = world.lifecycle.begin_new_work(target).await.unwrap();
    assert_eq!(guard.binding().grant(), recovered_grant);
    assert_eq!(guard.binding().owner(), recovered_owner);
    assert_eq!(guard.target().generation(), Some(generation(2)));
    guard
        .with_writer(|writer| {
            assert_eq!(
                query(&writer.reader().unwrap(), "alpha"),
                vec!["a".to_owned()]
            );
            assert_eq!(
                query(&writer.reader().unwrap(), "beta"),
                vec!["b".to_owned()]
            );
        })
        .unwrap();
    drop(guard);
    world.lifecycle.cancel(target).unwrap();
    wait_records(&world, 0).await;
}

#[tokio::test]
async fn writer_pub_t8_cancellation_during_preparation_submission_and_drain_retains_charges() {
    let target = assignment(0);

    // Cancellation during preparation read-back settles the provider call,
    // closes the writer and releases charges exactly once without publication.
    let prep = World::new("pub-t8-prep", false, 2, 2).await;
    assert_eq!(
        prep.lifecycle.reconcile(target).await.unwrap(),
        WriterObservation::Empty
    );
    let (arrived, release) = prep.store.arm_pause();
    let worker = Arc::clone(&prep.lifecycle);
    let task = tokio::spawn(async move {
        worker
            .operate_write(target, Some(insert_batch("a", "alpha")))
            .await
    });
    arrived.await.expect("preparation read-back parked");
    assert_eq!(
        prep.lifecycle
            .owner()
            .snapshot()
            .held
            .materialization_slots(),
        1
    );
    assert_eq!(workspace_entries(&prep.workspace), 1);
    prep.lifecycle.cancel(target).unwrap();
    release.send(()).expect("release preparation read-back");
    let result = task.await.expect("prep task join");
    assert!(matches!(
        result,
        Err(WriterOperationError::Core(CoreStage::Prepare))
            | Err(WriterOperationError::Writer(WriterError::Cancelled))
    ));
    wait_records(&prep, 0).await;
    assert_eq!(prep.authority.publish_calls(), 0);
    assert_eq!(prep.authority.cas_applied(), 0);
    assert_eq!(
        prep.lifecycle
            .owner()
            .snapshot()
            .held
            .materialization_slots(),
        0
    );
    assert_eq!(workspace_entries(&prep.workspace), 0);

    // Cancellation after possible client submission keeps the pending original
    // intent and charges until the call settles and cleanup is verified.
    let submitted = World::new("pub-t8-submit", false, 2, 2).await;
    assert_eq!(
        submitted.lifecycle.reconcile(target).await.unwrap(),
        WriterObservation::Empty
    );
    submitted
        .authority
        .set_publish_mode(FakePublishMode::HoldUntilCancel);
    let (arrived, _release) = submitted.authority.arm_publish_pause();
    let worker = Arc::clone(&submitted.lifecycle);
    let task = tokio::spawn(async move {
        worker
            .operate_write(target, Some(insert_batch("a", "alpha")))
            .await
    });
    arrived.await.expect("client submission parked");
    assert_eq!(submitted.authority.publish_calls(), 1);
    assert_eq!(submitted.authority.cas_applied(), 0);
    assert_eq!(
        submitted
            .lifecycle
            .owner()
            .snapshot()
            .held
            .materialization_slots(),
        1
    );
    assert_eq!(workspace_entries(&submitted.workspace), 1);
    submitted.lifecycle.fail_next_workspace_removal();
    submitted.lifecycle.cancel(target).unwrap();
    let result = task.await.expect("submit task join");
    assert_eq!(result.unwrap(), WriterOperationOutcome::OutcomeUnknown);
    assert_eq!(submitted.authority.cas_applied(), 0);
    assert!(submitted.lifecycle.owner().snapshot().cleanup_pending);
    assert_eq!(workspace_entries(&submitted.workspace), 1);
    assert_eq!(
        submitted
            .lifecycle
            .owner()
            .snapshot()
            .held
            .materialization_slots(),
        1
    );
    submitted.lifecycle.fail_next_workspace_removal();
    assert_eq!(
        submitted.lifecycle.retry_cleanup(target).unwrap_err(),
        WriterError::CleanupPending
    );
    assert_eq!(workspace_entries(&submitted.workspace), 1);
    submitted.lifecycle.retry_cleanup(target).unwrap();
    assert_eq!(workspace_entries(&submitted.workspace), 0);
    assert!(!submitted.lifecycle.owner().snapshot().cleanup_pending);
    assert_eq!(
        submitted.lifecycle.owner().snapshot().held.writer_slots(),
        0
    );

    // Drain fences new admission immediately but lets in-flight work settle;
    // shutdown retains charges until actual release.
    let drained = World::new("pub-t8-drain", false, 2, 2).await;
    assert_eq!(
        drained.lifecycle.reconcile(target).await.unwrap(),
        WriterObservation::Empty
    );
    let (arrived, release) = drained.authority.arm_publish_pause();
    let worker = Arc::clone(&drained.lifecycle);
    let task = tokio::spawn(async move {
        worker
            .operate_write(target, Some(insert_batch("a", "alpha")))
            .await
    });
    arrived.await.expect("drain publish parked");
    drained.lifecycle.begin_drain();
    assert_eq!(
        drained.lifecycle.status(target).observation,
        WriterObservation::Draining
    );
    assert_eq!(workspace_entries(&drained.workspace), 1);
    release.send(()).expect("release drain publish");
    let result = task.await.expect("drain task join");
    assert_eq!(
        result.unwrap_err(),
        WriterOperationError::ConfirmationRefused
    );
    assert_eq!(
        drained.lifecycle.begin_new_work(target).await.unwrap_err(),
        WriterError::Unavailable
    );
    assert_eq!(drained.authority.cas_applied(), 1);
    assert_eq!(drained.lifecycle.owner().snapshot().held.writer_slots(), 1);
    assert_eq!(workspace_entries(&drained.workspace), 1);
    drained.lifecycle.shutdown();
    wait_records(&drained, 0).await;
    assert_eq!(drained.lifecycle.owner().snapshot().held.writer_slots(), 0);
    assert_eq!(workspace_entries(&drained.workspace), 0);
}

#[tokio::test(start_paused = true)]
async fn writer_pub_t9_delayed_first_mutation_after_opening_deadline_renews_scope() {
    let world = World::new("pub-t9-idle", false, 2, 2).await;
    let target = assignment(0);
    assert_eq!(
        world.lifecycle.reconcile(target).await.unwrap(),
        WriterObservation::Empty
    );
    let opens = world.lifecycle.core_opens();
    tokio::time::advance(Duration::from_secs(121)).await;
    let outcome = world
        .lifecycle
        .operate_write(target, Some(insert_batch("a", "alpha")))
        .await
        .expect("idle writer scope renewed from fresh acquisition");
    assert!(matches!(
        outcome,
        WriterOperationOutcome::Confirmed { generation: 1, .. }
    ));
    assert_eq!(world.lifecycle.core_opens(), opens);
    assert_eq!(world.authority.publish_calls(), 1);
    assert_eq!(world.authority.cas_applied(), 1);
    let reader_ws = temp_workspace("pub-t9-idle-reader");
    let reader = open_reader_for_pointer(&world, reader_ws.path(), &world.pointer()).await;
    assert_eq!(query(&reader.snapshot(), "alpha"), vec!["a".to_owned()]);
}

// ---------------------------------------------------------------------------
// D05-F2 review-2 fixups: F1 read-only reconciliation without local admission,
// exact pending settlement, and F2 cooperative Core planning cancellation.
// ---------------------------------------------------------------------------

#[tokio::test]
async fn writer_f1_stale_grant_and_retired_handle_reconcile_independently() {
    let target = assignment(0);

    // F1 stale grant: the original incarnation stays unrevoked and the exact
    // original intent is still current, but its superseded grant no longer
    // validates current writer evidence. The read-only E2 call must happen
    // before any local admission check, while local confirmation stays refused.
    let stale = World::new("f1-stale-grant-current", false, 2, 2).await;
    assert_eq!(
        stale.lifecycle.reconcile(target).await.unwrap(),
        WriterObservation::Empty
    );
    stale
        .authority
        .set_publish_mode(FakePublishMode::ApplyThenUnknown);
    assert_eq!(
        stale
            .lifecycle
            .operate_write(target, Some(insert_batch("a", "alpha")))
            .await
            .unwrap(),
        WriterOperationOutcome::OutcomeUnknown
    );
    let pointer_key_value = pointer_key(shard(0)).unwrap();
    let pointer_before = stale.fake.object(&pointer_key_value).unwrap();
    let old_operations = stale.lifecycle.owner().assignment_operations(target);
    assert_eq!(old_operations.len(), 1);
    assert_eq!(stale.lifecycle.pending_publication_count(), 1);
    assert_eq!(
        stale.lifecycle.pending_publication_operations(),
        old_operations
    );
    assert_eq!(stale.authority.publish_calls(), 1);
    assert_eq!(stale.authority.cas_applied(), 1);
    let opens = stale.lifecycle.core_opens();
    let qpub_reads = stale.lifecycle.qpub_reads();
    let evidence = stale.lifecycle.evidence_observations();
    stale.store.reset();
    // A later assignment revision with a higher owner epoch supersedes the
    // original grant; the node incarnation is still the original unrevoked one.
    let replacement = assignment_at(0, 2);
    stale.proof.set_grant(Some(grant_with_recovery(1, 2, 2)));
    stale.proof.set_state_revision(2, vec![replacement]);
    stale.proof.set_assignment_in_view(replacement);
    let result = stale.lifecycle.operate_write(target, None).await;
    assert_eq!(
        result.unwrap_err(),
        WriterOperationError::ConfirmationRefused
    );
    assert_eq!(stale.authority.reconcile_calls(), 1);
    assert_eq!(stale.authority.reconcile_dispatched(), 1);
    assert_eq!(stale.authority.publish_calls(), 1);
    assert_eq!(stale.authority.cas_applied(), 1);
    assert_eq!(stale.store.puts(), 0);
    assert_eq!(stale.lifecycle.core_opens(), opens);
    assert_eq!(stale.lifecycle.evidence_observations(), evidence);
    assert_eq!(
        stale.fake.object(&pointer_key_value).unwrap(),
        pointer_before
    );
    assert_eq!(stale.lifecycle.pending_publication_count(), 1);
    assert_ne!(
        stale.lifecycle.status(target).observation,
        WriterObservation::Ready
    );
    assert!(stale.lifecycle.begin_new_work(target).await.is_err());
    assert_eq!(
        stale
            .lifecycle
            .operate_write(target, Some(insert_batch("x", "xray")))
            .await
            .unwrap_err(),
        WriterOperationError::PendingPublication
    );
    assert_eq!(stale.authority.publish_calls(), 1);
    assert_eq!(stale.authority.cas_applied(), 1);
    assert_eq!(stale.lifecycle.core_opens(), opens);
    assert_eq!(stale.lifecycle.qpub_reads(), qpub_reads);

    // F1 retired handle: retiring the original local operation leaves the
    // exact pending intent without any installed handle. The E2 read still
    // happens once and still refuses local confirmation without touching QPUB.
    let retired = World::new("f1-retired-handle-current", false, 2, 2).await;
    assert_eq!(
        retired.lifecycle.reconcile(target).await.unwrap(),
        WriterObservation::Empty
    );
    retired
        .authority
        .set_publish_mode(FakePublishMode::ApplyThenUnknown);
    assert_eq!(
        retired
            .lifecycle
            .operate_write(target, Some(insert_batch("a", "alpha")))
            .await
            .unwrap(),
        WriterOperationOutcome::OutcomeUnknown
    );
    let pointer_before = retired.fake.object(&pointer_key_value).unwrap();
    let opens = retired.lifecycle.core_opens();
    let qpub_reads = retired.lifecycle.qpub_reads();
    let evidence = retired.lifecycle.evidence_observations();
    retired.lifecycle.cancel(target).unwrap();
    wait_records(&retired, 0).await;
    assert_eq!(workspace_entries(&retired.workspace), 0);
    assert_eq!(retired.lifecycle.owner().snapshot().held.writer_slots(), 0);
    assert_eq!(retired.lifecycle.pending_publication_count(), 1);
    retired.store.reset();
    let result = retired.lifecycle.operate_write(target, None).await;
    assert_eq!(
        result.unwrap_err(),
        WriterOperationError::ConfirmationRefused
    );
    assert_eq!(retired.authority.reconcile_calls(), 1);
    assert_eq!(retired.authority.reconcile_dispatched(), 1);
    assert_eq!(retired.authority.publish_calls(), 1);
    assert_eq!(retired.authority.cas_applied(), 1);
    assert_eq!(retired.store.puts(), 0);
    assert!(retired.store.gets_empty());
    assert_eq!(retired.lifecycle.core_opens(), opens);
    assert_eq!(retired.lifecycle.qpub_reads(), qpub_reads);
    assert_eq!(retired.lifecycle.evidence_observations(), evidence);
    assert_eq!(
        retired.fake.object(&pointer_key_value).unwrap(),
        pointer_before
    );
    assert_eq!(retired.lifecycle.pending_publication_count(), 1);
    assert_ne!(
        retired.lifecycle.status(target).observation,
        WriterObservation::Ready
    );
    assert!(retired.lifecycle.begin_new_work(target).await.is_err());
    assert_eq!(
        retired
            .lifecycle
            .operate_write(target, Some(insert_batch("x", "xray")))
            .await
            .unwrap_err(),
        WriterOperationError::PendingPublication
    );
    assert_eq!(retired.authority.publish_calls(), 1);
    assert_eq!(retired.authority.cas_applied(), 1);
    assert_eq!(retired.lifecycle.core_opens(), opens);

    // Positive control: a live original owner still confirms exactly once with
    // zero new upload/CAS and restores the committed document.
    let live = World::new("f1-live-owner-control", false, 2, 2).await;
    assert_eq!(
        live.lifecycle.reconcile(target).await.unwrap(),
        WriterObservation::Empty
    );
    live.authority
        .set_publish_mode(FakePublishMode::ApplyThenUnknown);
    assert_eq!(
        live.lifecycle
            .operate_write(target, Some(insert_batch("a", "alpha")))
            .await
            .unwrap(),
        WriterOperationOutcome::OutcomeUnknown
    );
    let live_publication = live.authority.committed()[0].publication_id();
    let pointer_before = live.fake.object(&pointer_key_value).unwrap();
    let opens = live.lifecycle.core_opens();
    live.store.reset();
    assert_eq!(
        live.lifecycle.operate_write(target, None).await.unwrap(),
        WriterOperationOutcome::ReconciledCurrent {
            generation: 1,
            publication_id: live_publication,
        }
    );
    assert_eq!(live.authority.reconcile_calls(), 1);
    assert_eq!(live.authority.reconcile_dispatched(), 1);
    assert_eq!(live.authority.publish_calls(), 1);
    assert_eq!(live.authority.cas_applied(), 1);
    assert_eq!(live.store.puts(), 0);
    assert_eq!(live.lifecycle.core_opens(), opens);
    assert_eq!(
        live.fake.object(&pointer_key_value).unwrap(),
        pointer_before
    );
    assert_eq!(live.lifecycle.pending_publication_count(), 0);
    assert_eq!(
        live.lifecycle.status(target).observation,
        WriterObservation::Ready
    );
    let reader_ws = temp_workspace("f1-live-owner-reader");
    let reader = open_reader_for_pointer(&live, reader_ws.path(), &live.pointer()).await;
    assert_eq!(query(&reader.snapshot(), "alpha"), vec!["a".to_owned()]);
    drop(reader);
}

#[tokio::test]
async fn writer_f1_retired_handle_historical_reconciliation_preserves_successor() {
    let target = assignment(0);
    let fake = Arc::new(FakeObjectStore::immutable());
    let seed_ws = temp_workspace("f1-hist-seed");
    let prepared = prepare_generation(&fake, seed_ws.path(), &[("seed", "seed")], None).await;
    let old_world = World::from_parts(
        temp_workspace("f1-hist-old"),
        Arc::clone(&fake),
        prepared.clone(),
        false,
        2,
        2,
        false,
    );
    assert_eq!(
        old_world.lifecycle.reconcile(target).await.unwrap(),
        WriterObservation::Empty
    );
    old_world
        .authority
        .set_publish_mode(FakePublishMode::ApplyThenUnknown);
    assert_eq!(
        old_world
            .lifecycle
            .operate_write(target, Some(insert_batch("a", "alpha")))
            .await
            .unwrap(),
        WriterOperationOutcome::OutcomeUnknown
    );
    let old_intent = old_world.authority.committed()[0].clone();
    let old_publication = old_intent.publication_id();
    let current = old_world.pointer();
    let old_world_pointer_key = pointer_key(shard(0)).unwrap();

    // Retire the old local handle completely before any reconciliation.
    old_world.lifecycle.cancel(target).unwrap();
    wait_records(&old_world, 0).await;
    assert_eq!(workspace_entries(&old_world.workspace), 0);
    assert_eq!(
        old_world.lifecycle.owner().snapshot().held.writer_slots(),
        0
    );
    assert_eq!(old_world.lifecycle.pending_publication_count(), 1);

    // A new owner epoch installs over the preserved committed base and commits a
    // later generation from an independently opened successor.
    let successor_pointer = changed(current.install_owner(
        current.revision(),
        shard(0),
        recovery(1),
        owner_with_recovery(1, 2),
    ));
    let successor_world = World::from_parts(
        temp_workspace("f1-hist-succ"),
        Arc::clone(&fake),
        prepared,
        false,
        2,
        2,
        false,
    );
    successor_world.set_pointer(&successor_pointer);
    successor_world
        .proof
        .set_grant(Some(grant_with_recovery(1, 2, 1)));
    assert_eq!(
        successor_world.lifecycle.reconcile(target).await.unwrap(),
        WriterObservation::Ready
    );
    let guard = successor_world
        .lifecycle
        .begin_new_work(target)
        .await
        .unwrap();
    guard
        .with_writer(|writer| {
            assert_eq!(
                query(&writer.reader().unwrap(), "alpha"),
                vec!["a".to_owned()]
            );
        })
        .unwrap();
    drop(guard);
    let later = successor_world
        .lifecycle
        .operate_write(target, Some(insert_batch("b", "beta")))
        .await
        .expect("successor generation two");
    assert!(matches!(
        later,
        WriterOperationOutcome::Confirmed { generation: 2, .. }
    ));
    assert_eq!(
        successor_world.pointer().committed().unwrap().generation(),
        generation(2)
    );

    // Old retired-handle reconciliation still reaches E2 once, settles the old
    // intent as historical and leaves every authoritative/successor artifact
    // untouched.
    let pointer_before = fake.object(&old_world_pointer_key).unwrap();
    let opens = old_world.lifecycle.core_opens();
    let qpub_reads = old_world.lifecycle.qpub_reads();
    old_world.store.reset();
    let historical = old_world
        .lifecycle
        .operate_write(target, None)
        .await
        .expect("historical old intent");
    assert_eq!(
        historical,
        WriterOperationOutcome::ReconciledHistorical {
            generation: 1,
            publication_id: old_publication,
        }
    );
    assert_eq!(old_world.authority.reconcile_calls(), 1);
    assert_eq!(old_world.authority.reconcile_dispatched(), 1);
    assert_eq!(old_world.authority.publish_calls(), 1);
    assert_eq!(old_world.authority.cas_applied(), 1);
    assert_eq!(old_world.store.puts(), 0);
    assert!(old_world.store.gets_empty());
    assert_eq!(old_world.lifecycle.core_opens(), opens);
    assert_eq!(old_world.lifecycle.qpub_reads(), qpub_reads);
    assert_eq!(fake.object(&old_world_pointer_key).unwrap(), pointer_before);
    assert_eq!(old_world.lifecycle.pending_publication_count(), 0);
    assert_eq!(old_world.lifecycle.owner().snapshot().records, 0);
    assert_eq!(workspace_entries(&old_world.workspace), 0);
    assert_ne!(
        old_world.lifecycle.status(target).observation,
        WriterObservation::Ready
    );
    assert!(old_world.lifecycle.begin_new_work(target).await.is_err());

    // The successor and its independently materialized documents are intact.
    let reader_ws = temp_workspace("f1-hist-successor-reader");
    let reader = open_reader_for_pointer(
        &successor_world,
        reader_ws.path(),
        &successor_world.pointer(),
    )
    .await;
    assert_eq!(query(&reader.snapshot(), "alpha"), vec!["a".to_owned()]);
    assert_eq!(query(&reader.snapshot(), "beta"), vec!["b".to_owned()]);
    drop(reader);
    assert_eq!(
        successor_world.lifecycle.status(target).observation,
        WriterObservation::Ready
    );
    let guard = successor_world
        .lifecycle
        .begin_new_work(target)
        .await
        .unwrap();
    assert_eq!(guard.target().generation(), Some(generation(2)));
    guard
        .with_writer(|writer| {
            assert_eq!(
                query(&writer.reader().unwrap(), "alpha"),
                vec!["a".to_owned()]
            );
            assert_eq!(
                query(&writer.reader().unwrap(), "beta"),
                vec!["b".to_owned()]
            );
        })
        .unwrap();
    drop(guard);
    successor_world.lifecycle.cancel(target).unwrap();
    wait_records(&successor_world, 0).await;
}

#[tokio::test]
async fn writer_f1_pending_settlement_isolated_from_successor_handle_and_block() {
    let target = assignment(0);
    let world = World::new("f1-overlap-successor", false, 2, 2).await;
    assert_eq!(
        world.lifecycle.reconcile(target).await.unwrap(),
        WriterObservation::Empty
    );
    let old_pin = world.lifecycle.begin_new_work(target).await.unwrap();
    let old_operation = old_pin.operation();
    let new_grant = grant_with_recovery(1, 2, 1);
    let new_owner = owner_with_recovery(1, 2);
    let fake = Arc::clone(&world.fake);
    let proof = Arc::clone(&world.proof);
    world.authority.set_post_apply_hook(move || {
        let key = pointer_key(shard(0)).unwrap();
        let current = PublicationPointer::decode(&fake.object(&key).unwrap(), shard(0)).unwrap();
        let successor =
            changed(current.install_owner(current.revision(), shard(0), recovery(1), new_owner));
        fake.insert_raw(&key, &successor.encode().unwrap());
        proof.set_grant(Some(new_grant));
    });
    let refused = world
        .lifecycle
        .operate_write(target, Some(insert_batch("a", "alpha")))
        .await;
    assert_eq!(
        refused.unwrap_err(),
        WriterOperationError::ConfirmationRefused
    );
    assert_eq!(world.lifecycle.pending_publication_count(), 1);
    let old_publication = world.authority.committed()[0].publication_id();

    // The independently admitted successor opens from the preserved committed
    // base while the pinned old operation still retains its exact charge and
    // workspace. The old pending record remains bounded and unchanged.
    let opens = world.lifecycle.core_opens();
    assert_eq!(
        world.lifecycle.reconcile(target).await.unwrap(),
        WriterObservation::Ready
    );
    assert_eq!(world.lifecycle.core_opens(), opens + 1);
    let successor_operation = world
        .lifecycle
        .owner()
        .assignment_operations(target)
        .into_iter()
        .find(|operation| *operation != old_operation)
        .expect("successor operation");
    assert_eq!(
        world.lifecycle.owner().snapshot().held.writer_slots(),
        2,
        "old pinned charge and successor charge both retained during overlap"
    );
    assert_eq!(workspace_entries(&world.workspace), 2);
    assert_eq!(
        world.lifecycle.pending_publication_operations(),
        vec![old_operation]
    );

    let confirmed = world
        .lifecycle
        .operate_write(target, Some(insert_batch("b", "beta")))
        .await
        .expect("successor publication");
    assert!(matches!(
        confirmed,
        WriterOperationOutcome::Confirmed { generation: 2, .. }
    ));
    let pointer_before = world.fake.object(&pointer_key(shard(0)).unwrap()).unwrap();
    let publish_calls = world.authority.publish_calls();
    let cas = world.authority.cas_applied();
    let opens = world.lifecycle.core_opens();
    world.store.reset();
    let historical = world
        .lifecycle
        .operate_write(target, None)
        .await
        .expect("old historical settlement");
    assert_eq!(
        historical,
        WriterOperationOutcome::ReconciledHistorical {
            generation: 1,
            publication_id: old_publication,
        }
    );
    assert_eq!(world.authority.reconcile_calls(), 1);
    assert_eq!(world.authority.reconcile_dispatched(), 1);
    assert_eq!(world.authority.publish_calls(), publish_calls);
    assert_eq!(world.authority.cas_applied(), cas);
    assert_eq!(world.store.puts(), 0);
    assert_eq!(world.store.qpub_gets(), 0);
    assert_eq!(world.lifecycle.core_opens(), opens);
    assert_eq!(
        world.fake.object(&pointer_key(shard(0)).unwrap()).unwrap(),
        pointer_before
    );
    assert_eq!(world.lifecycle.pending_publication_count(), 0);
    // The old operation is cancelled but its held pin retains its charge until
    // actual release; the successor handle remains active and untouched.
    let old_snapshot = world
        .lifecycle
        .owner()
        .operation(old_operation)
        .expect("old operation retained by pin");
    assert_eq!(old_snapshot.phase, super::Phase::Retiring);
    assert_eq!(world.lifecycle.owner().snapshot().held.writer_slots(), 2);
    assert_eq!(workspace_entries(&world.workspace), 2);
    assert_eq!(
        world.lifecycle.status(target).observation,
        WriterObservation::Ready
    );
    let guard = world.lifecycle.begin_new_work(target).await.unwrap();
    assert_eq!(guard.operation(), successor_operation);
    assert_eq!(guard.target().generation(), Some(generation(2)));
    guard
        .with_writer(|writer| {
            assert_eq!(
                query(&writer.reader().unwrap(), "alpha"),
                vec!["a".to_owned()]
            );
            assert_eq!(
                query(&writer.reader().unwrap(), "beta"),
                vec!["b".to_owned()]
            );
        })
        .unwrap();
    drop(guard);
    drop(old_pin);
    owner_wait_released(&world, old_operation).await;
    assert!(world.lifecycle.owner().operation(old_operation).is_none());
    assert_eq!(
        world.lifecycle.owner().assignment_operations(target),
        vec![successor_operation]
    );
    assert_eq!(world.lifecycle.owner().snapshot().held.writer_slots(), 1);
    assert_eq!(workspace_entries(&world.workspace), 1);
    let reader_ws = temp_workspace("f1-overlap-reader");
    let reader = open_reader_for_pointer(&world, reader_ws.path(), &world.pointer()).await;
    assert_eq!(query(&reader.snapshot(), "alpha"), vec!["a".to_owned()]);
    assert_eq!(query(&reader.snapshot(), "beta"), vec!["b".to_owned()]);
    drop(reader);
    world.lifecycle.cancel(target).unwrap();
    wait_records(&world, 0).await;
}

#[tokio::test]
async fn writer_f1_successor_pending_at_same_assignment_settles_exactly() {
    let target = assignment(0);
    let world = World::new("f1-two-pending", false, 2, 2).await;
    assert_eq!(
        world.lifecycle.reconcile(target).await.unwrap(),
        WriterObservation::Empty
    );
    let old_operation = world.lifecycle.owner().assignment_operations(target)[0];
    world
        .authority
        .set_publish_mode(FakePublishMode::ApplyThenUnknown);
    assert_eq!(
        world
            .lifecycle
            .operate_write(target, Some(insert_batch("a", "alpha")))
            .await
            .unwrap(),
        WriterOperationOutcome::OutcomeUnknown
    );
    let old_publication = world.authority.committed()[0].publication_id();
    let current = world.pointer();
    let successor_pointer = changed(current.install_owner(
        current.revision(),
        shard(0),
        recovery(1),
        owner_with_recovery(1, 2),
    ));
    world.set_pointer(&successor_pointer);
    world.proof.set_grant(Some(grant_with_recovery(1, 2, 1)));
    assert_eq!(
        world.lifecycle.reconcile(target).await.unwrap(),
        WriterObservation::Ready
    );
    assert_eq!(world.lifecycle.owner().operation(old_operation), None);
    assert_eq!(
        world.lifecycle.pending_publication_operations(),
        vec![old_operation]
    );

    // A second lost acknowledgment under the successor creates a second exact
    // pending record at the same assignment. Recovery selection targets the
    // installed successor's pending record only.
    world
        .authority
        .set_reconcile_mode(FakeReconcileMode::Compute);
    world
        .authority
        .set_publish_mode(FakePublishMode::ApplyThenUnknown);
    assert_eq!(
        world
            .lifecycle
            .operate_write(target, Some(insert_batch("b", "beta")))
            .await
            .unwrap(),
        WriterOperationOutcome::OutcomeUnknown
    );
    let successor_operation = world
        .lifecycle
        .owner()
        .assignment_operations(target)
        .into_iter()
        .find(|operation| *operation != old_operation)
        .expect("successor operation");
    assert_eq!(world.lifecycle.pending_publication_count(), 2);
    assert_eq!(
        world.lifecycle.pending_publication_operations(),
        vec![old_operation, successor_operation]
    );
    world.authority.set_publish_mode(FakePublishMode::Apply);
    let successor_publication = world.authority.committed()[1].publication_id();
    world.store.reset();
    assert_eq!(
        world.lifecycle.operate_write(target, None).await.unwrap(),
        WriterOperationOutcome::ReconciledCurrent {
            generation: 2,
            publication_id: successor_publication,
        }
    );
    assert_eq!(
        world.lifecycle.pending_publication_operations(),
        vec![old_operation],
        "settling the successor pending record never removes the old exact intent"
    );
    assert_eq!(world.lifecycle.pending_publication_count(), 1);
    assert_eq!(world.store.puts(), 0);
    assert_eq!(
        world.lifecycle.status(target).observation,
        WriterObservation::Ready
    );

    world.store.reset();
    assert_eq!(
        world.lifecycle.operate_write(target, None).await.unwrap(),
        WriterOperationOutcome::ReconciledHistorical {
            generation: 1,
            publication_id: old_publication,
        }
    );
    assert_eq!(world.lifecycle.pending_publication_count(), 0);
    assert_eq!(world.store.puts(), 0);
    assert_eq!(world.authority.publish_calls(), 2);
    assert_eq!(world.authority.cas_applied(), 2);
    let guard = world.lifecycle.begin_new_work(target).await.unwrap();
    assert_eq!(guard.operation(), successor_operation);
    assert_eq!(guard.target().generation(), Some(generation(2)));
    guard
        .with_writer(|writer| {
            assert_eq!(
                query(&writer.reader().unwrap(), "alpha"),
                vec!["a".to_owned()]
            );
            assert_eq!(
                query(&writer.reader().unwrap(), "beta"),
                vec!["b".to_owned()]
            );
        })
        .unwrap();
    drop(guard);
    world.lifecycle.cancel(target).unwrap();
    wait_records(&world, 0).await;
}

#[tokio::test]
async fn writer_f1_reconcile_negative_modes_retain_pending_and_refuse_confirmation() {
    let target = assignment(0);
    for (label, mode) in [
        ("revoked", FakeReconcileMode::Forbidden),
        ("unknown", FakeReconcileMode::Unknown),
        ("wrong-echo", FakeReconcileMode::WrongIntentEcho),
    ] {
        let world = World::new(&format!("f1-neg-{label}"), false, 2, 2).await;
        assert_eq!(
            world.lifecycle.reconcile(target).await.unwrap(),
            WriterObservation::Empty
        );
        world
            .authority
            .set_publish_mode(FakePublishMode::ApplyThenUnknown);
        assert_eq!(
            world
                .lifecycle
                .operate_write(target, Some(insert_batch("a", "alpha")))
                .await
                .unwrap(),
            WriterOperationOutcome::OutcomeUnknown
        );
        let pointer_before = world.fake.object(&pointer_key(shard(0)).unwrap()).unwrap();
        let opens = world.lifecycle.core_opens();
        let qpub_reads = world.lifecycle.qpub_reads();
        let evidence = world.lifecycle.evidence_observations();
        world.store.reset();
        world.authority.set_reconcile_mode(mode);
        let result = world.lifecycle.operate_write(target, None).await;
        match mode {
            FakeReconcileMode::Forbidden => {
                assert_eq!(result.unwrap_err(), WriterOperationError::E2Transport);
                assert_eq!(
                    world.authority.reconcile_failure(),
                    Some(ErrorCode::Forbidden)
                );
                assert_eq!(world.authority.reconcile_dispatched(), 0);
            }
            FakeReconcileMode::Unknown => {
                assert_eq!(result.unwrap(), WriterOperationOutcome::OutcomeUnknown);
                assert_eq!(world.authority.reconcile_dispatched(), 1);
            }
            FakeReconcileMode::WrongIntentEcho => {
                assert_eq!(result.unwrap_err(), WriterOperationError::E2InvalidReply);
                assert_eq!(world.authority.reconcile_dispatched(), 1);
            }
            _ => unreachable!(),
        }
        assert_eq!(world.authority.reconcile_calls(), 1);
        assert_eq!(world.authority.publish_calls(), 1);
        assert_eq!(world.authority.cas_applied(), 1);
        assert_eq!(world.store.puts(), 0);
        assert_eq!(world.lifecycle.core_opens(), opens);
        assert_eq!(world.lifecycle.qpub_reads(), qpub_reads);
        assert_eq!(world.lifecycle.evidence_observations(), evidence);
        assert!(world.store.gets_empty());
        assert_eq!(
            world.fake.object(&pointer_key(shard(0)).unwrap()).unwrap(),
            pointer_before
        );
        assert_eq!(world.lifecycle.pending_publication_count(), 1);
        assert_ne!(
            world.lifecycle.status(target).observation,
            WriterObservation::Ready
        );
        assert_eq!(
            world.lifecycle.begin_new_work(target).await.unwrap_err(),
            WriterError::PublicationPending
        );
    }
}

#[tokio::test]
async fn writer_f1_conflict_rejected_and_cleanup_failure_retain_or_settle_exactly() {
    let target = assignment(0);

    // Conflict settles the exact pending operation and releases its charge only
    // after verified cleanup, with zero upload/CAS and unchanged QPUB.
    let conflict = World::new("f1-conflict", false, 2, 2).await;
    assert_eq!(
        conflict.lifecycle.reconcile(target).await.unwrap(),
        WriterObservation::Empty
    );
    conflict
        .authority
        .set_publish_mode(FakePublishMode::ApplyThenUnknown);
    assert_eq!(
        conflict
            .lifecycle
            .operate_write(target, Some(insert_batch("a", "alpha")))
            .await
            .unwrap(),
        WriterOperationOutcome::OutcomeUnknown
    );
    let next = conflict.prepare_next("b", "beta").await;
    let winner_pointer = successor_pointer(&conflict.pointer(), &next, 0xc3);
    conflict.set_pointer(&winner_pointer);
    conflict.authority.committed.lock().unwrap().clear();
    let pointer_before = conflict
        .fake
        .object(&pointer_key(shard(0)).unwrap())
        .unwrap();
    let opens = conflict.lifecycle.core_opens();
    let qpub_reads = conflict.lifecycle.qpub_reads();
    conflict.store.reset();
    assert_eq!(
        conflict
            .lifecycle
            .operate_write(target, None)
            .await
            .unwrap(),
        WriterOperationOutcome::Conflict {
            winner_generation: 2,
        }
    );
    assert_eq!(conflict.authority.reconcile_calls(), 1);
    assert_eq!(conflict.authority.reconcile_dispatched(), 1);
    assert_eq!(conflict.authority.publish_calls(), 1);
    assert_eq!(conflict.authority.cas_applied(), 1);
    assert_eq!(conflict.store.puts(), 0);
    assert!(conflict.store.gets_empty());
    assert_eq!(conflict.lifecycle.core_opens(), opens);
    assert_eq!(conflict.lifecycle.qpub_reads(), qpub_reads);
    assert_eq!(
        conflict
            .fake
            .object(&pointer_key(shard(0)).unwrap())
            .unwrap(),
        pointer_before
    );
    assert_eq!(conflict.lifecycle.pending_publication_count(), 0);
    assert_eq!(conflict.lifecycle.owner().snapshot().records, 0);
    assert_eq!(conflict.lifecycle.owner().snapshot().held.writer_slots(), 0);
    assert_eq!(workspace_entries(&conflict.workspace), 0);
    assert!(conflict.lifecycle.begin_new_work(target).await.is_err());

    // Rejected with a failed workspace cleanup keeps the pending intent and the
    // exact charge/workspace quarantined until verified retry settles it.
    let rejected = World::new("f1-rejected-cleanup", false, 2, 2).await;
    assert_eq!(
        rejected.lifecycle.reconcile(target).await.unwrap(),
        WriterObservation::Empty
    );
    rejected
        .authority
        .set_publish_mode(FakePublishMode::ApplyThenUnknown);
    assert_eq!(
        rejected
            .lifecycle
            .operate_write(target, Some(insert_batch("a", "alpha")))
            .await
            .unwrap(),
        WriterOperationOutcome::OutcomeUnknown
    );
    let old_expected = rejected.authority.committed()[0].expected_revision();
    let owned = changed(PublicationPointer::initial(shard(0)).install_owner(
        revision(1),
        shard(0),
        recovery(1),
        owner_at(1),
    ));
    let rejected_pointer =
        changed(owned.install_owner(owned.revision(), shard(0), recovery(1), owner_at(2)));
    assert!(rejected_pointer.revision() > old_expected);
    rejected.set_pointer(&rejected_pointer);
    let pointer_before = rejected
        .fake
        .object(&pointer_key(shard(0)).unwrap())
        .unwrap();
    let opens = rejected.lifecycle.core_opens();
    let qpub_reads = rejected.lifecycle.qpub_reads();
    rejected.store.reset();
    rejected.lifecycle.fail_next_workspace_removal();
    assert_eq!(
        rejected
            .lifecycle
            .operate_write(target, None)
            .await
            .unwrap_err(),
        WriterOperationError::Writer(WriterError::CleanupPending)
    );
    assert_eq!(rejected.authority.reconcile_calls(), 1);
    assert_eq!(rejected.authority.reconcile_dispatched(), 1);
    assert_eq!(rejected.authority.publish_calls(), 1);
    assert_eq!(rejected.authority.cas_applied(), 1);
    assert_eq!(rejected.store.puts(), 0);
    assert!(rejected.store.gets_empty());
    assert_eq!(rejected.lifecycle.core_opens(), opens);
    assert_eq!(rejected.lifecycle.qpub_reads(), qpub_reads);
    assert_eq!(
        rejected
            .fake
            .object(&pointer_key(shard(0)).unwrap())
            .unwrap(),
        pointer_before
    );
    assert_eq!(rejected.lifecycle.pending_publication_count(), 1);
    assert!(rejected.lifecycle.owner().snapshot().cleanup_pending);
    assert_eq!(workspace_entries(&rejected.workspace), 1);
    assert_eq!(rejected.lifecycle.owner().snapshot().held.writer_slots(), 1);
    rejected.lifecycle.fail_next_workspace_removal();
    assert_eq!(
        rejected.lifecycle.retry_cleanup(target).unwrap_err(),
        WriterError::CleanupPending
    );
    assert_eq!(workspace_entries(&rejected.workspace), 1);
    assert_eq!(rejected.lifecycle.pending_publication_count(), 1);
    rejected.lifecycle.retry_cleanup(target).unwrap();
    assert_eq!(workspace_entries(&rejected.workspace), 0);
    assert!(!rejected.lifecycle.owner().snapshot().cleanup_pending);
    assert_eq!(
        rejected
            .lifecycle
            .operate_write(target, None)
            .await
            .unwrap(),
        WriterOperationOutcome::Rejected
    );
    assert_eq!(rejected.authority.reconcile_calls(), 2);
    assert_eq!(rejected.lifecycle.pending_publication_count(), 0);
    assert_eq!(rejected.lifecycle.owner().snapshot().records, 0);
    assert_eq!(rejected.lifecycle.owner().snapshot().held.writer_slots(), 0);
}

#[tokio::test]
async fn writer_f2_operation_cancellation_interrupts_core_planning_atomically() {
    let target = assignment(0);
    let world = World::new("f2-plan-cancel", true, 2, 2).await;
    assert_eq!(
        world.lifecycle.reconcile(target).await.unwrap(),
        WriterObservation::Ready
    );
    let pointer_before = world.fake.object(&pointer_key(shard(0)).unwrap()).unwrap();
    let opens = world.lifecycle.core_opens();
    let guard = world.lifecycle.begin_new_work(target).await.unwrap();
    let token = guard.cancellation();
    drop(guard);
    world.lifecycle.arm_cancellation_poll_cancel(token, 6);
    world.store.reset();
    let result = world
        .lifecycle
        .operate_write(target, Some(insert_batch_of(16)))
        .await;
    assert!(
        world.lifecycle.cancellation_poll_count() >= 6,
        "Core planning cancellation poll was not reached"
    );
    assert_eq!(
        result.unwrap_err(),
        WriterOperationError::Writer(WriterError::Cancelled)
    );
    assert_eq!(world.authority.publish_calls(), 0);
    assert_eq!(world.authority.cas_applied(), 0);
    assert_eq!(world.store.puts(), 0);
    assert_eq!(world.lifecycle.core_opens(), opens);
    assert_eq!(world.lifecycle.pending_publication_count(), 0);
    assert_eq!(
        world.fake.object(&pointer_key(shard(0)).unwrap()).unwrap(),
        pointer_before
    );
    wait_records(&world, 0).await;
    assert_eq!(workspace_entries(&world.workspace), 0);
    assert_eq!(world.lifecycle.owner().snapshot().held.writer_slots(), 0);
    assert_eq!(
        world
            .lifecycle
            .owner()
            .snapshot()
            .held
            .materialization_slots(),
        0
    );
    let reader_ws = temp_workspace("f2-plan-cancel-reader");
    let reader = open_reader_for_pointer(&world, reader_ws.path(), &world.pointer()).await;
    assert_eq!(query(&reader.snapshot(), "alpha"), vec!["a".to_owned()]);
    assert!(query(&reader.snapshot(), "value-0").is_empty());
    drop(reader);

    // Cancellation on the very first planning poll also leaves zero effects.
    assert_eq!(
        world.lifecycle.reconcile(target).await.unwrap(),
        WriterObservation::Ready
    );
    let guard = world.lifecycle.begin_new_work(target).await.unwrap();
    let token = guard.cancellation();
    drop(guard);
    world.lifecycle.arm_cancellation_poll_cancel(token, 1);
    let opens = world.lifecycle.core_opens();
    let result = world
        .lifecycle
        .operate_write(target, Some(insert_batch_of(8)))
        .await;
    assert_eq!(world.lifecycle.cancellation_poll_count(), 1);
    assert_eq!(
        result.unwrap_err(),
        WriterOperationError::Writer(WriterError::Cancelled)
    );
    assert_eq!(world.authority.publish_calls(), 0);
    assert_eq!(world.authority.cas_applied(), 0);
    assert_eq!(world.store.puts(), 0);
    assert_eq!(world.lifecycle.core_opens(), opens);
    assert_eq!(
        world.fake.object(&pointer_key(shard(0)).unwrap()).unwrap(),
        pointer_before
    );
    wait_records(&world, 0).await;
    assert_eq!(workspace_entries(&world.workspace), 0);

    // Failed cleanup after planning cancellation retains the exact charge,
    // workspace and quarantine until verified retry releases it.
    let quarantine = World::new("f2-plan-cancel-quarantine", true, 2, 2).await;
    assert_eq!(
        quarantine.lifecycle.reconcile(target).await.unwrap(),
        WriterObservation::Ready
    );
    let opens = quarantine.lifecycle.core_opens();
    let guard = quarantine.lifecycle.begin_new_work(target).await.unwrap();
    let token = guard.cancellation();
    drop(guard);
    quarantine.lifecycle.arm_cancellation_poll_cancel(token, 5);
    quarantine.lifecycle.fail_next_workspace_removal();
    let result = quarantine
        .lifecycle
        .operate_write(target, Some(insert_batch_of(16)))
        .await;
    assert_eq!(
        result.unwrap_err(),
        WriterOperationError::Writer(WriterError::Cancelled)
    );
    assert!(quarantine.lifecycle.owner().snapshot().cleanup_pending);
    assert_eq!(workspace_entries(&quarantine.workspace), 1);
    assert_eq!(
        quarantine.lifecycle.owner().snapshot().held.writer_slots(),
        1
    );
    assert_eq!(
        quarantine
            .lifecycle
            .owner()
            .snapshot()
            .held
            .materialization_slots(),
        1,
        "deferred materialization charge retained through quarantine"
    );
    assert_eq!(quarantine.authority.publish_calls(), 0);
    assert_eq!(quarantine.authority.cas_applied(), 0);
    assert_eq!(quarantine.store.puts(), 0);
    assert_eq!(quarantine.lifecycle.core_opens(), opens);
    quarantine.lifecycle.retry_cleanup(target).unwrap();
    assert!(!quarantine.lifecycle.owner().snapshot().cleanup_pending);
    assert_eq!(workspace_entries(&quarantine.workspace), 0);
    assert_eq!(
        quarantine.lifecycle.owner().snapshot().held.writer_slots(),
        0
    );
    assert_eq!(
        quarantine
            .lifecycle
            .owner()
            .snapshot()
            .held
            .materialization_slots(),
        0
    );

    // Positive controls: uncancelled changed work still publishes normally and
    // an idempotent replay still returns NoChange without publication work.
    assert_eq!(
        world.lifecycle.reconcile(target).await.unwrap(),
        WriterObservation::Ready
    );
    let replay_batch = insert_batch_with_idempotency("b", "beta", "f2-plan-positive");
    let confirmed = world
        .lifecycle
        .operate_write(target, Some(replay_batch.clone()))
        .await
        .expect("uncancelled changed work");
    assert!(matches!(
        confirmed,
        WriterOperationOutcome::Confirmed { generation: 2, .. }
    ));
    assert_eq!(world.authority.publish_calls(), 1);
    assert_eq!(world.authority.cas_applied(), 1);
    let opens = world.lifecycle.core_opens();
    world.store.reset();
    assert_eq!(
        world
            .lifecycle
            .operate_write(target, Some(replay_batch))
            .await
            .unwrap(),
        WriterOperationOutcome::NoChange
    );
    assert_eq!(world.authority.publish_calls(), 1);
    assert_eq!(world.authority.cas_applied(), 1);
    assert_eq!(world.store.puts(), 0);
    assert_eq!(world.lifecycle.core_opens(), opens + 1);
    world.lifecycle.cancel(target).unwrap();
    wait_records(&world, 0).await;
}

// ---------------------------------------------------------------------------
// D05-F2 review-3 F1: one serialized exact-operation confirmation finalization
// boundary for direct-confirmation and reconciled-CURRENT paths.
// ---------------------------------------------------------------------------

async fn pending_current_world(
    label: &str,
) -> (World, Assignment, super::LocalOperationId, PublicationId) {
    let target = assignment(0);
    let world = World::new(label, false, 2, 2).await;
    assert_eq!(
        world.lifecycle.reconcile(target).await.unwrap(),
        WriterObservation::Empty
    );
    world
        .authority
        .set_publish_mode(FakePublishMode::ApplyThenUnknown);
    assert_eq!(
        world
            .lifecycle
            .operate_write(target, Some(insert_batch("a", "alpha")))
            .await
            .unwrap(),
        WriterOperationOutcome::OutcomeUnknown
    );
    let operation = world.lifecycle.owner().assignment_operations(target)[0];
    let publication = world.authority.committed()[0].publication_id();
    (world, target, operation, publication)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum PreFinalizationLoss {
    Cancel,
    Drain,
    ProofRetirement,
    DeadlineRetirement,
}

#[tokio::test]
async fn writer_f1_reconciled_current_pre_finalization_losses_refuse_without_core_confirm() {
    for (label, loss) in [
        ("cancel", PreFinalizationLoss::Cancel),
        ("drain", PreFinalizationLoss::Drain),
        ("proof", PreFinalizationLoss::ProofRetirement),
        ("deadline", PreFinalizationLoss::DeadlineRetirement),
    ] {
        let (world, target, operation, publication) =
            pending_current_world(&format!("r3-pre-{label}")).await;
        let pointer_key_value = pointer_key(shard(0)).unwrap();
        let pointer_before = world.fake.object(&pointer_key_value).unwrap();
        let publish_calls = world.authority.publish_calls();
        let cas_applied = world.authority.cas_applied();
        let core_opens = world.lifecycle.core_opens();
        let core_confirmations = world.lifecycle.core_confirmation_calls();
        let (arrived, release) = world
            .lifecycle
            .arm_barrier(WriterBarrierPoint::AfterCurrentProof, target);
        let worker = Arc::clone(&world.lifecycle);
        let task = tokio::spawn(async move { worker.operate_write(target, None).await });
        arrived.await.expect("CURRENT proof boundary arrival");
        assert_eq!(world.authority.reconcile_calls(), 1);
        assert_eq!(world.authority.reconcile_dispatched(), 1);
        assert_eq!(
            world.lifecycle.core_confirmation_calls(),
            core_confirmations
        );
        let puts_at_boundary = world.store.puts();
        match loss {
            PreFinalizationLoss::Cancel => world.lifecycle.cancel(target).unwrap(),
            PreFinalizationLoss::Drain => {
                world.lifecycle.begin_drain();
            }
            PreFinalizationLoss::ProofRetirement => {
                world.proof.set_fail(true);
                let report = world.lifecycle.owner().reconcile();
                assert!(report.cancelled >= 1, "B2 supervision retires exact op");
            }
            PreFinalizationLoss::DeadlineRetirement => {
                world.lifecycle.owner().begin_drain();
                world
                    .lifecycle
                    .owner()
                    .force_reconcile_clock_offset(Duration::from_secs(31));
                let report = world.lifecycle.owner().reconcile();
                assert!(report.cancelled >= 1, "B2 deadline retires exact op");
            }
        }
        if loss != PreFinalizationLoss::Drain {
            assert_ne!(
                world
                    .lifecycle
                    .owner()
                    .operation(operation)
                    .map(|snapshot| snapshot.phase),
                Some(super::Phase::Active),
                "{label}: the exact original operation must be retired before finalization"
            );
        }
        release.send(()).expect("release CURRENT proof boundary");
        let result = task.await.expect("reconcile task join");
        assert_eq!(
            result.unwrap_err(),
            WriterOperationError::ConfirmationRefused,
            "{label}: lost finalization eligibility must refuse"
        );
        assert_eq!(
            world.lifecycle.core_confirmation_calls(),
            core_confirmations,
            "{label}: retired operation must never confirm Core"
        );
        assert_eq!(world.lifecycle.pending_publication_count(), 1, "{label}");
        assert_eq!(
            world.lifecycle.pending_publication_operations(),
            vec![operation],
            "{label}: exact original intent retained"
        );
        assert_eq!(world.authority.publish_calls(), publish_calls, "{label}");
        assert_eq!(world.authority.cas_applied(), cas_applied, "{label}");
        assert_eq!(world.authority.reconcile_calls(), 1, "{label}: no extra E2");
        assert_eq!(
            world.authority.reconcile_dispatched(),
            1,
            "{label}: no extra E2 dispatch"
        );
        assert_eq!(
            world.store.puts(),
            puts_at_boundary,
            "{label}: no new immutable upload"
        );
        assert_eq!(
            world.fake.object(&pointer_key_value).unwrap(),
            pointer_before,
            "{label}: authoritative QPUB unchanged"
        );
        assert_ne!(
            world.lifecycle.status(target).observation,
            WriterObservation::Ready,
            "{label}: no old writer is exposed as ready"
        );
        assert!(
            world.lifecycle.begin_new_work(target).await.is_err(),
            "{label}: old admission is closed"
        );
        wait_records(&world, 0).await;
        assert_eq!(
            world.lifecycle.owner().snapshot().held.writer_slots(),
            0,
            "{label}: B2 charge released only after verified cleanup"
        );
        assert_eq!(workspace_entries(&world.workspace), 0, "{label}");
        assert_eq!(world.lifecycle.core_opens(), core_opens, "{label}");
        let reader_ws = temp_workspace(&format!("r3-pre-reader-{label}"));
        let reader = open_reader_for_pointer(&world, reader_ws.path(), &world.pointer()).await;
        assert_eq!(
            query(&reader.snapshot(), "alpha"),
            vec!["a".to_owned()],
            "{label}: committed document remains materializable"
        );
        drop(reader);
        let _ = publication;
        match loss {
            PreFinalizationLoss::Drain | PreFinalizationLoss::DeadlineRetirement => {
                world.lifecycle.shutdown();
            }
            _ => {}
        }
    }
}

#[tokio::test]
async fn writer_f1_reconciled_refusal_cleanup_failure_quarantines_until_exact_retry() {
    let (world, target, operation, _publication) = pending_current_world("r3-cleanup").await;
    let pointer_key_value = pointer_key(shard(0)).unwrap();
    let pointer_before = world.fake.object(&pointer_key_value).unwrap();
    let core_confirmations = world.lifecycle.core_confirmation_calls();
    let (arrived, release) = world
        .lifecycle
        .arm_barrier(WriterBarrierPoint::AfterCurrentProof, target);
    let worker = Arc::clone(&world.lifecycle);
    let task = tokio::spawn(async move { worker.operate_write(target, None).await });
    arrived.await.expect("CURRENT proof boundary arrival");
    world.lifecycle.cancel(target).unwrap();
    world.lifecycle.fail_next_workspace_removal();
    release.send(()).expect("release boundary");
    assert_eq!(
        task.await.expect("task join").unwrap_err(),
        WriterOperationError::ConfirmationRefused
    );
    assert_eq!(
        world.lifecycle.core_confirmation_calls(),
        core_confirmations
    );
    assert!(world.lifecycle.owner().snapshot().cleanup_pending);
    assert_eq!(workspace_entries(&world.workspace), 1);
    assert_eq!(world.lifecycle.owner().snapshot().held.writer_slots(), 1);
    assert_eq!(
        world
            .lifecycle
            .owner()
            .snapshot()
            .held
            .materialization_slots(),
        0
    );
    assert_eq!(world.lifecycle.pending_publication_count(), 1);
    assert_eq!(
        world.lifecycle.pending_publication_operations(),
        vec![operation]
    );
    assert_eq!(
        world.fake.object(&pointer_key_value).unwrap(),
        pointer_before
    );
    assert_ne!(
        world.lifecycle.status(target).observation,
        WriterObservation::Ready
    );
    world.lifecycle.retry_cleanup(target).unwrap();
    assert!(!world.lifecycle.owner().snapshot().cleanup_pending);
    assert_eq!(workspace_entries(&world.workspace), 0);
    assert_eq!(world.lifecycle.owner().snapshot().held.writer_slots(), 0);
    assert_eq!(world.lifecycle.pending_publication_count(), 1);
    assert_eq!(
        world.lifecycle.pending_publication_operations(),
        vec![operation]
    );
    wait_records(&world, 0).await;
    assert!(world.lifecycle.begin_new_work(target).await.is_err());
    assert_ne!(
        world.lifecycle.status(target).observation,
        WriterObservation::Ready
    );
}

#[tokio::test]
async fn writer_f1_reconciled_newer_view_refuses_and_preserves_overlapping_successor() {
    let fixture = TwoShardFixture::new("r3-overlap").await;
    let target_a = fixture.target_a;
    let target_b = fixture.target_b;
    let world = &fixture.world;
    assert_eq!(
        world.lifecycle.reconcile(target_a).await.unwrap(),
        WriterObservation::Empty
    );
    world
        .authority
        .set_publish_mode(FakePublishMode::ApplyThenUnknown);
    assert_eq!(
        world
            .lifecycle
            .operate_write(target_a, Some(insert_batch("a", "alpha")))
            .await
            .unwrap(),
        WriterOperationOutcome::OutcomeUnknown
    );
    let old_operation = world.lifecycle.owner().assignment_operations(target_a)[0];
    let pointer_a = pointer_key(shard(0)).unwrap();
    let pointer_a_before = world.fake.object(&pointer_a).unwrap();
    let core_confirmations = world.lifecycle.core_confirmation_calls();
    let (arrived, release) = world
        .lifecycle
        .arm_barrier(WriterBarrierPoint::AfterCurrentProof, target_a);
    let worker = Arc::clone(&world.lifecycle);
    let task = tokio::spawn(async move { worker.operate_write(target_a, None).await });
    arrived.await.expect("A CURRENT proof boundary arrival");
    assert_eq!(world.authority.reconcile_calls(), 1);

    // A newer accepted control view opens a successor writer on the second
    // shard and reaches a second lost acknowledgment with its own pending
    // record while A remains parked before finalization.
    world.proof.add_writer_assignment(target_b);
    world.proof.set_state_revision(2, vec![target_a, target_b]);
    assert_eq!(
        world.lifecycle.reconcile(target_b).await.unwrap(),
        WriterObservation::Ready
    );
    let successor_operation = world.lifecycle.owner().assignment_operations(target_b)[0];
    world
        .authority
        .set_publish_mode(FakePublishMode::ApplyThenUnknown);
    assert_eq!(
        world
            .lifecycle
            .operate_write(target_b, Some(insert_batch("b3", "epsilon")))
            .await
            .unwrap(),
        WriterOperationOutcome::OutcomeUnknown
    );
    assert_eq!(
        world.lifecycle.pending_publication_operations(),
        vec![old_operation, successor_operation]
    );
    let pointer_b = pointer_key(shard(1)).unwrap();
    let pointer_b_before = world.fake.object(&pointer_b).unwrap();
    let publish_calls = world.authority.publish_calls();
    let cas_applied = world.authority.cas_applied();
    let puts_before_release = world.store.puts();
    let successor_status_before = world
        .lifecycle
        .owner()
        .operation(successor_operation)
        .unwrap();

    release.send(()).expect("release A proof boundary");
    assert_eq!(
        task.await.expect("A task join").unwrap_err(),
        WriterOperationError::ConfirmationRefused
    );
    assert_eq!(
        world.lifecycle.core_confirmation_calls(),
        core_confirmations
    );
    assert_eq!(
        world.lifecycle.pending_publication_operations(),
        vec![old_operation, successor_operation],
        "A refusal settles and removes only its original exact intent"
    );
    assert_eq!(world.lifecycle.pending_publication_count(), 2);
    assert_eq!(world.authority.publish_calls(), publish_calls);
    assert_eq!(world.authority.cas_applied(), cas_applied);
    assert_eq!(world.authority.reconcile_calls(), 1);
    assert_eq!(world.store.puts(), puts_before_release);
    assert_eq!(world.fake.object(&pointer_a).unwrap(), pointer_a_before);
    assert_eq!(world.fake.object(&pointer_b).unwrap(), pointer_b_before);
    assert_eq!(
        world
            .lifecycle
            .owner()
            .operation(successor_operation)
            .unwrap(),
        successor_status_before,
        "successor operation identity/target/phase/charge remain unchanged"
    );
    assert_eq!(
        world
            .lifecycle
            .owner()
            .assignment_operations(target_a)
            .len(),
        0,
        "only the refused original operation is retired"
    );
    assert_eq!(world.lifecycle.owner().snapshot().records, 1);
    assert_eq!(world.lifecycle.owner().snapshot().held.writer_slots(), 1);
    assert_eq!(workspace_entries(&world.workspace), 1);
    assert_ne!(
        world.lifecycle.status(target_a).observation,
        WriterObservation::Ready
    );
    assert!(
        world.lifecycle.begin_new_work(target_a).await.is_err(),
        "old A admission remains closed"
    );

    // The successor's authoritative pointer, pending intent and documents are
    // independently observable and untouched.
    let reader_a_ws = temp_workspace("r3-overlap-reader-a");
    let reader_a = open_reader_for_pointer(world, reader_a_ws.path(), &world.pointer()).await;
    assert_eq!(query(&reader_a.snapshot(), "alpha"), vec!["a".to_owned()]);
    drop(reader_a);
    let b_pointer = fixture.b_pointer();
    let reader_b_ws = temp_workspace("r3-overlap-reader-b");
    let reader_b =
        open_reader_for_pointer_on_shard(world, shard(1), reader_b_ws.path(), &b_pointer).await;
    assert_eq!(query(&reader_b.snapshot(), "gamma"), vec!["b1".to_owned()]);
    assert_eq!(query(&reader_b.snapshot(), "delta"), vec!["b2".to_owned()]);
    assert_eq!(
        query(&reader_b.snapshot(), "epsilon"),
        vec!["b3".to_owned()]
    );
    drop(reader_b);

    world.lifecycle.cancel(target_b).unwrap();
    wait_records(world, 0).await;
    assert_eq!(workspace_entries(&world.workspace), 0);
    assert_eq!(world.lifecycle.owner().snapshot().held.writer_slots(), 0);
}

#[tokio::test]
async fn writer_f1_direct_pre_finalization_retirement_and_cleanup_failure_refuse() {
    let target = assignment(0);
    for cleanup_failure in [false, true] {
        let label = if cleanup_failure {
            "r3-direct-cleanup"
        } else {
            "r3-direct-cancel"
        };
        let world = World::new(label, false, 2, 2).await;
        assert_eq!(
            world.lifecycle.reconcile(target).await.unwrap(),
            WriterObservation::Empty
        );
        let operation = world.lifecycle.owner().assignment_operations(target)[0];
        let pointer_key_value = pointer_key(shard(0)).unwrap();
        let (arrived, release) = world
            .lifecycle
            .arm_barrier(WriterBarrierPoint::AfterCurrentProof, target);
        let worker = Arc::clone(&world.lifecycle);
        let task = tokio::spawn(async move {
            worker
                .operate_write(target, Some(insert_batch("a", "alpha")))
                .await
        });
        arrived
            .await
            .expect("direct CURRENT proof boundary arrival");
        assert_eq!(world.authority.publish_calls(), 1);
        assert_eq!(world.authority.cas_applied(), 1);
        assert_eq!(world.lifecycle.core_confirmation_calls(), 0);
        let pointer_before = world.fake.object(&pointer_key_value).unwrap();
        let puts_at_boundary = world.store.puts();
        world.lifecycle.owner().cancel(operation).unwrap();
        assert_eq!(
            world.lifecycle.owner().operation(operation).unwrap().phase,
            super::Phase::Retiring
        );
        if cleanup_failure {
            world.lifecycle.fail_next_workspace_removal();
        }
        release.send(()).expect("release direct proof boundary");
        assert_eq!(
            task.await.expect("direct task join").unwrap_err(),
            WriterOperationError::ConfirmationRefused
        );
        assert_eq!(
            world.lifecycle.core_confirmation_calls(),
            0,
            "retired direct operation must never confirm Core"
        );
        assert_eq!(world.lifecycle.pending_publication_count(), 1);
        assert_eq!(
            world.lifecycle.pending_publication_operations(),
            vec![operation]
        );
        assert_eq!(world.authority.publish_calls(), 1);
        assert_eq!(world.authority.cas_applied(), 1);
        assert_eq!(world.store.puts(), puts_at_boundary);
        assert_eq!(
            world.fake.object(&pointer_key_value).unwrap(),
            pointer_before
        );
        assert_ne!(
            world.lifecycle.status(target).observation,
            WriterObservation::Ready
        );
        assert!(world.lifecycle.begin_new_work(target).await.is_err());
        if cleanup_failure {
            assert!(world.lifecycle.owner().snapshot().cleanup_pending);
            assert_eq!(workspace_entries(&world.workspace), 1);
            assert_eq!(world.lifecycle.owner().snapshot().held.writer_slots(), 1);
            world.lifecycle.retry_cleanup(target).unwrap();
        }
        assert!(!world.lifecycle.owner().snapshot().cleanup_pending);
        assert_eq!(workspace_entries(&world.workspace), 0);
        assert_eq!(world.lifecycle.owner().snapshot().held.writer_slots(), 0);
        assert_eq!(
            world
                .lifecycle
                .owner()
                .snapshot()
                .held
                .materialization_slots(),
            0
        );
        wait_records(&world, 0).await;
        assert_eq!(world.lifecycle.pending_publication_count(), 1);
        let reader_ws = temp_workspace(&format!("{label}-reader"));
        let reader = open_reader_for_pointer(&world, reader_ws.path(), &world.pointer()).await;
        assert_eq!(query(&reader.snapshot(), "alpha"), vec!["a".to_owned()]);
        drop(reader);
    }
}

#[tokio::test]
async fn writer_f1_confirmation_linearization_before_cancellation_closes_admission() {
    // Direct success linearizes first; a later cancellation still closes all
    // subsequent old admission without falsifying the committed result.
    let target = assignment(0);
    let direct = World::new("r3-post-direct", false, 2, 2).await;
    assert_eq!(
        direct.lifecycle.reconcile(target).await.unwrap(),
        WriterObservation::Empty
    );
    let (arrived, release) = direct
        .lifecycle
        .arm_barrier(WriterBarrierPoint::AfterConfirmation, target);
    let worker = Arc::clone(&direct.lifecycle);
    let task = tokio::spawn(async move {
        worker
            .operate_write(target, Some(insert_batch("a", "alpha")))
            .await
    });
    arrived.await.expect("direct post-confirmation arrival");
    assert_eq!(direct.lifecycle.pending_publication_count(), 0);
    assert_eq!(direct.lifecycle.core_confirmation_calls(), 1);
    direct.lifecycle.cancel(target).unwrap();
    release.send(()).expect("release post-confirmation");
    let result = task.await.expect("direct join").unwrap();
    assert!(matches!(
        result,
        WriterOperationOutcome::Confirmed { generation: 1, .. }
    ));
    assert_eq!(direct.lifecycle.pending_publication_count(), 0);
    assert_ne!(
        direct.lifecycle.status(target).observation,
        WriterObservation::Ready
    );
    assert!(direct.lifecycle.begin_new_work(target).await.is_err());
    wait_records(&direct, 0).await;
    assert_eq!(workspace_entries(&direct.workspace), 0);
    assert_eq!(direct.lifecycle.owner().snapshot().held.writer_slots(), 0);
    let direct_reader_ws = temp_workspace("r3-post-direct-reader");
    let direct_reader =
        open_reader_for_pointer(&direct, direct_reader_ws.path(), &direct.pointer()).await;
    assert_eq!(
        query(&direct_reader.snapshot(), "alpha"),
        vec!["a".to_owned()]
    );
    drop(direct_reader);

    // Reconciled current confirmation linearizes first; cancellation after the
    // linearization point leaves the result while closing old admission.
    let (reconciled, _, operation, publication) = pending_current_world("r3-post-reconcile").await;
    let (arrived, release) = reconciled
        .lifecycle
        .arm_barrier(WriterBarrierPoint::AfterConfirmation, target);
    let worker = Arc::clone(&reconciled.lifecycle);
    let task = tokio::spawn(async move { worker.operate_write(target, None).await });
    arrived.await.expect("reconciled post-confirmation arrival");
    assert_eq!(reconciled.lifecycle.pending_publication_count(), 0);
    assert_eq!(reconciled.lifecycle.core_confirmation_calls(), 1);
    reconciled.lifecycle.cancel(target).unwrap();
    release
        .send(())
        .expect("release reconciled post-confirmation");
    assert_eq!(
        task.await.expect("reconciled join").unwrap(),
        WriterOperationOutcome::ReconciledCurrent {
            generation: 1,
            publication_id: publication,
        }
    );
    assert_eq!(reconciled.lifecycle.pending_publication_count(), 0);
    assert_ne!(
        reconciled.lifecycle.status(target).observation,
        WriterObservation::Ready
    );
    assert!(reconciled.lifecycle.begin_new_work(target).await.is_err());
    wait_records(&reconciled, 0).await;
    assert_eq!(workspace_entries(&reconciled.workspace), 0);
    assert_eq!(
        reconciled.lifecycle.owner().snapshot().held.writer_slots(),
        0
    );
    assert_eq!(reconciled.authority.cas_applied(), 1);
    assert_eq!(reconciled.lifecycle.owner().operation(operation), None);
}

#[tokio::test]
async fn writer_f1_live_current_confirmation_positive_reopen_and_quiet_no_work() {
    let (world, target, _operation, publication) = pending_current_world("r3-positive").await;
    let pointer_key_value = pointer_key(shard(0)).unwrap();
    let pointer_before = world.fake.object(&pointer_key_value).unwrap();
    let opens = world.lifecycle.core_opens();
    world.store.reset();
    assert_eq!(
        world.lifecycle.operate_write(target, None).await.unwrap(),
        WriterOperationOutcome::ReconciledCurrent {
            generation: 1,
            publication_id: publication,
        }
    );
    assert_eq!(world.lifecycle.core_confirmation_calls(), 1);
    assert_eq!(world.authority.reconcile_calls(), 1);
    assert_eq!(world.authority.publish_calls(), 1);
    assert_eq!(world.authority.cas_applied(), 1);
    assert_eq!(world.store.puts(), 0);
    assert_eq!(world.lifecycle.core_opens(), opens);
    assert_eq!(
        world.fake.object(&pointer_key_value).unwrap(),
        pointer_before
    );
    assert_eq!(world.lifecycle.pending_publication_count(), 0);
    assert_eq!(
        world.lifecycle.status(target).observation,
        WriterObservation::Ready
    );

    // The live confirmed writer executes one changed-work reopen from its
    // authoritative base and confirms exactly one new generation.
    world.authority.set_publish_mode(FakePublishMode::Apply);
    let outcome = world
        .lifecycle
        .operate_write(target, Some(insert_batch("b", "beta")))
        .await
        .expect("changed-work reopen");
    assert!(matches!(
        outcome,
        WriterOperationOutcome::Confirmed { generation: 2, .. }
    ));
    assert_eq!(world.lifecycle.core_opens(), opens + 1);
    assert_eq!(world.authority.publish_calls(), 2);
    assert_eq!(world.authority.cas_applied(), 2);
    assert_eq!(world.lifecycle.core_confirmation_calls(), 2);
    let reader_ws = temp_workspace("r3-positive-reader");
    let reader = open_reader_for_pointer(&world, reader_ws.path(), &world.pointer()).await;
    assert_eq!(query(&reader.snapshot(), "alpha"), vec!["a".to_owned()]);
    assert_eq!(query(&reader.snapshot(), "beta"), vec!["b".to_owned()]);
    drop(reader);

    // Quiet reconciliation and an explicit no-change probe do not reopen, upload
    // or publish.
    let opens = world.lifecycle.core_opens();
    let pointer_bytes = world.fake.object(&pointer_key_value).unwrap();
    world.store.reset();
    assert_eq!(
        world.lifecycle.reconcile(target).await.unwrap(),
        WriterObservation::Ready
    );
    assert_eq!(
        world.lifecycle.operate_write(target, None).await.unwrap(),
        WriterOperationOutcome::NoChange
    );
    assert_eq!(world.lifecycle.core_opens(), opens);
    assert_eq!(world.store.puts(), 0);
    assert_eq!(world.authority.publish_calls(), 2);
    assert_eq!(world.authority.cas_applied(), 2);
    assert_eq!(
        world.fake.object(&pointer_key_value).unwrap(),
        pointer_bytes
    );
    world.lifecycle.cancel(target).unwrap();
    wait_records(&world, 0).await;
    assert_eq!(workspace_entries(&world.workspace), 0);
}

#[tokio::test]
async fn writer_f1_reconciled_core_confirmation_error_poisons_exact_writer_and_retains_pending() {
    let (world, target, operation, _publication) = pending_current_world("r3-core-confirm").await;
    let wrong_prepared = world.prepare_next("b", "beta").await;
    assert!(
        world
            .lifecycle
            .corrupt_pending_prepared_for_test(operation, wrong_prepared)
    );
    let pointer_key_value = pointer_key(shard(0)).unwrap();
    let pointer_before = world.fake.object(&pointer_key_value).unwrap();
    world.store.reset();
    let result = world.lifecycle.operate_write(target, None).await;
    assert_eq!(
        result.unwrap_err(),
        WriterOperationError::Core(CoreStage::Confirm)
    );
    assert_eq!(world.lifecycle.core_confirmation_calls(), 1);
    assert_eq!(world.lifecycle.pending_publication_count(), 1);
    assert_eq!(
        world.lifecycle.pending_publication_operations(),
        vec![operation]
    );
    assert_eq!(world.authority.publish_calls(), 1);
    assert_eq!(world.authority.cas_applied(), 1);
    assert_eq!(world.store.puts(), 0);
    assert_eq!(
        world.fake.object(&pointer_key_value).unwrap(),
        pointer_before
    );
    assert_ne!(
        world.lifecycle.status(target).observation,
        WriterObservation::Ready
    );
    assert!(world.lifecycle.begin_new_work(target).await.is_err());
    wait_records(&world, 0).await;
    assert_eq!(world.lifecycle.owner().snapshot().held.writer_slots(), 0);
    assert_eq!(workspace_entries(&world.workspace), 0);
    assert_ne!(
        world.lifecycle.status(target).observation,
        WriterObservation::Ready
    );
    let reader_ws = temp_workspace("r3-core-confirm-reader");
    let reader = open_reader_for_pointer(&world, reader_ws.path(), &world.pointer()).await;
    assert_eq!(query(&reader.snapshot(), "alpha"), vec!["a".to_owned()]);
    drop(reader);
}

// ---------------------------------------------------------------------------
// D05-F2 review-4 F1: the fresh CURRENT proof scope deadline is part of the
// shared serialized local finalization decision for both direct and E2 paths.
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum CurrentConfirmationPath {
    Direct,
    Reconcile,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum CurrentScopeLimit {
    Lease,
    OpenCap,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum CurrentDeadlineOutcome {
    Live,
    AtBoundary,
    AfterBoundary,
}

async fn pending_current_world_for_paused_race(
    label: &str,
) -> (World, Assignment, super::LocalOperationId, PublicationId) {
    let target = assignment(0);
    let world = World::new(label, false, 2, 2).await;
    assert_eq!(
        world.lifecycle.reconcile(target).await.unwrap(),
        WriterObservation::Empty
    );
    // Flush the reconcile opening timer before beginning the publication so
    // the paused clock cannot auto-advance to that stale timer during the
    // initial operation. Active operations have no phase deadline.
    tokio::time::advance(Duration::from_secs(121)).await;
    tokio::task::yield_now().await;
    world
        .authority
        .set_publish_mode(FakePublishMode::ApplyThenUnknown);
    assert_eq!(
        world
            .lifecycle
            .operate_write(target, Some(insert_batch("a", "alpha")))
            .await
            .unwrap(),
        WriterOperationOutcome::OutcomeUnknown
    );
    let operation = world.lifecycle.owner().assignment_operations(target)[0];
    let publication = world.authority.committed()[0].publication_id();
    (world, target, operation, publication)
}

async fn run_current_deadline_case(
    path: CurrentConfirmationPath,
    limit: CurrentScopeLimit,
    outcome: CurrentDeadlineOutcome,
    paused: bool,
    label: &str,
) {
    let target = assignment(0);
    let (world, operation, expected_publication) = match path {
        CurrentConfirmationPath::Direct => {
            let world = World::new(label, false, 2, 2).await;
            assert_eq!(
                world.lifecycle.reconcile(target).await.unwrap(),
                WriterObservation::Empty
            );
            let operation = world.lifecycle.owner().assignment_operations(target)[0];
            (world, operation, None)
        }
        CurrentConfirmationPath::Reconcile => {
            let (world, target, operation, publication) = if paused {
                pending_current_world_for_paused_race(label).await
            } else {
                pending_current_world(label).await
            };
            assert_eq!(target, assignment(0));
            (world, operation, Some(publication))
        }
    };
    if paused {
        // Flush the reconcile opening timer, which may still be sleeping until
        // its original 120-second boundary after the operation became Active.
        // A leftover paused-clock timer would otherwise auto-advance during the
        // parked proof race. Active operations have no phase deadline.
        tokio::time::advance(Duration::from_secs(121)).await;
        tokio::task::yield_now().await;
    }
    let core_opens_before = world.lifecycle.core_opens();
    let core_confirmations_before = world.lifecycle.core_confirmation_calls();
    assert_eq!(core_confirmations_before, 0);

    let invocation_now = tokio::time::Instant::now();
    let lease_until = match limit {
        CurrentScopeLimit::Lease => invocation_now + Duration::from_secs(30),
        CurrentScopeLimit::OpenCap => invocation_now + Duration::from_secs(3600),
    };
    world
        .proof
        .set_lease(Some(LocalLeaseProof::fixture(nid(1), inc(1), lease_until)));
    let pointer_key_value = pointer_key(shard(0)).unwrap();
    let (arrived, release) = world
        .lifecycle
        .arm_barrier(WriterBarrierPoint::AfterCurrentProof, target);
    let worker = Arc::clone(&world.lifecycle);
    let task = tokio::spawn(async move {
        match path {
            CurrentConfirmationPath::Direct => {
                worker
                    .operate_write(target, Some(insert_batch("a", "alpha")))
                    .await
            }
            CurrentConfirmationPath::Reconcile => worker.operate_write(target, None).await,
        }
    });
    arrived.await.expect("CURRENT proof boundary arrival");

    // The invocation reached the post-verification barrier with authoritative
    // CURRENT for the exact original intent and zero local Core confirmation.
    let intents = world.authority.committed();
    assert_eq!(intents.len(), 1, "{label}: one original publication intent");
    let publication = intents[0].publication_id();
    if let Some(expected) = expected_publication {
        assert_eq!(publication, expected, "{label}: original intent identity");
    }
    let pointer_at_boundary = world.pointer();
    assert_eq!(
        intents[0].committed().unwrap(),
        pointer_at_boundary
            .committed()
            .expect("authoritative QPUB committed target"),
        "{label}: QPUB matches the original intent"
    );
    match path {
        CurrentConfirmationPath::Direct => {
            assert_eq!(world.authority.publish_calls(), 1, "{label}");
            assert_eq!(world.authority.cas_applied(), 1, "{label}");
            assert_eq!(world.authority.reconcile_calls(), 0, "{label}");
            assert_eq!(world.authority.reconcile_dispatched(), 0, "{label}");
        }
        CurrentConfirmationPath::Reconcile => {
            assert_eq!(
                world.authority.publish_calls(),
                1,
                "{label}: only the original publication call"
            );
            assert_eq!(
                world.authority.cas_applied(),
                1,
                "{label}: only the original publication CAS"
            );
            assert_eq!(
                world.authority.reconcile_calls(),
                1,
                "{label}: one read-only E2 reconcile"
            );
            assert_eq!(
                world.authority.reconcile_dispatched(),
                1,
                "{label}: one read-only E2 dispatch"
            );
        }
    }
    assert_eq!(
        world.lifecycle.core_confirmation_calls(),
        core_confirmations_before,
        "{label}: Core confirmation is still zero at the barrier"
    );
    assert_eq!(
        world.lifecycle.core_opens(),
        core_opens_before,
        "{label}: no new physical Core open"
    );
    assert_eq!(world.lifecycle.pending_publication_count(), 1, "{label}");
    assert_eq!(
        world.lifecycle.pending_publication_identities(),
        vec![(operation, publication)],
        "{label}: exact original pending intent retained"
    );
    assert_eq!(
        world
            .lifecycle
            .owner()
            .operation(operation)
            .expect("exact B2 record")
            .phase,
        super::Phase::Active,
        "{label}: original B2 record remains Active at the barrier"
    );
    assert!(
        !world.lifecycle.owner().snapshot().admission_closed,
        "{label}: admission was not explicitly retired"
    );
    let pointer_bytes_at_boundary = world.fake.object(&pointer_key_value).unwrap();
    let puts_at_boundary = world.store.puts();
    let publish_calls_at_boundary = world.authority.publish_calls();
    let cas_applied_at_boundary = world.authority.cas_applied();
    let reconcile_calls_at_boundary = world.authority.reconcile_calls();
    let reconcile_dispatched_at_boundary = world.authority.reconcile_dispatched();

    let reader_ws = temp_workspace(&format!("{label}-barrier-reader"));
    let reader = open_reader_for_pointer(&world, reader_ws.path(), &pointer_at_boundary).await;
    assert_eq!(
        query(&reader.snapshot(), "alpha"),
        vec!["a".to_owned()],
        "{label}: committed document materializes through an independent reader"
    );
    drop(reader);

    let deadline = world
        .lifecycle
        .current_scope_deadline(target)
        .expect("fresh verification scope deadline");
    let now = tokio::time::Instant::now();
    assert!(
        deadline > now,
        "{label}: fresh proof scope is live at barrier"
    );
    match limit {
        CurrentScopeLimit::Lease => assert_eq!(
            deadline, lease_until,
            "{label}: lease bounds the fresh proof scope"
        ),
        CurrentScopeLimit::OpenCap => {
            assert!(
                deadline < lease_until,
                "{label}: the 120-second cap bounds the fresh proof scope"
            );
            assert!(
                deadline <= now + Duration::from_secs(120),
                "{label}: captured scope deadline is bounded by the open cap"
            );
        }
    }

    match outcome {
        CurrentDeadlineOutcome::Live => {
            if paused {
                let advance = Duration::from_secs(1);
                assert!(
                    tokio::time::Instant::now() + advance < deadline,
                    "{label}: positive control remains strictly before the deadline"
                );
                tokio::time::advance(advance).await;
            }
            assert!(
                tokio::time::Instant::now() < deadline,
                "{label}: positive control releases before the deadline"
            );
            release
                .send(())
                .expect("release live CURRENT proof barrier");
            let result = task
                .await
                .expect("live task join")
                .expect("live before-deadline confirmation succeeds");
            match path {
                CurrentConfirmationPath::Direct => assert_eq!(
                    result,
                    WriterOperationOutcome::Confirmed {
                        generation: 1,
                        publication_id: publication,
                    }
                ),
                CurrentConfirmationPath::Reconcile => assert_eq!(
                    result,
                    WriterOperationOutcome::ReconciledCurrent {
                        generation: 1,
                        publication_id: publication,
                    }
                ),
            }
            assert_eq!(world.lifecycle.core_confirmation_calls(), 1, "{label}");
            assert_eq!(world.lifecycle.pending_publication_count(), 0, "{label}");
            assert_eq!(world.lifecycle.core_opens(), core_opens_before, "{label}");
            assert_eq!(
                world.lifecycle.status(target).observation,
                WriterObservation::Ready,
                "{label}: live confirmation readies the old writer"
            );
            assert_eq!(
                world.authority.publish_calls(),
                publish_calls_at_boundary,
                "{label}: confirmation performs no extra publish"
            );
            assert_eq!(
                world.authority.cas_applied(),
                cas_applied_at_boundary,
                "{label}: confirmation performs no extra CAS"
            );
            assert_eq!(
                world.authority.reconcile_calls(),
                reconcile_calls_at_boundary,
                "{label}: confirmation performs no extra E2 call"
            );
            assert_eq!(
                world.authority.reconcile_dispatched(),
                reconcile_dispatched_at_boundary,
                "{label}: confirmation performs no extra E2 dispatch"
            );
            assert_eq!(
                world.store.puts(),
                puts_at_boundary,
                "{label}: confirmation performs no extra immutable PUT"
            );
            assert_eq!(
                world.fake.object(&pointer_key_value).unwrap(),
                pointer_bytes_at_boundary,
                "{label}: authoritative QPUB unchanged by confirmation"
            );

            world.authority.set_publish_mode(FakePublishMode::Apply);
            let opens_before_reopen = world.lifecycle.core_opens();
            let confirmations_before_reopen = world.lifecycle.core_confirmation_calls();
            let reopen = world
                .lifecycle
                .operate_write(target, Some(insert_batch("b", "beta")))
                .await
                .expect("changed-work reopen from authoritative base");
            assert!(
                matches!(
                    reopen,
                    WriterOperationOutcome::Confirmed { generation: 2, .. }
                ),
                "{label}: changed-work reopen confirms one successor generation, got {reopen:?}"
            );
            assert_eq!(
                world.lifecycle.core_opens(),
                opens_before_reopen + 1,
                "{label}: changed-work reopen performs one physical Core open"
            );
            assert_eq!(
                world.lifecycle.core_confirmation_calls(),
                confirmations_before_reopen + 1,
                "{label}: changed-work reopen confirms once"
            );
            assert_eq!(
                world.authority.publish_calls(),
                publish_calls_at_boundary + 1,
                "{label}"
            );
            assert_eq!(
                world.authority.cas_applied(),
                cas_applied_at_boundary + 1,
                "{label}"
            );
            let reopen_ws = temp_workspace(&format!("{label}-reopen-reader"));
            let reopen_reader =
                open_reader_for_pointer(&world, reopen_ws.path(), &world.pointer()).await;
            assert_eq!(
                query(&reopen_reader.snapshot(), "alpha"),
                vec!["a".to_owned()],
                "{label}"
            );
            assert_eq!(
                query(&reopen_reader.snapshot(), "beta"),
                vec!["b".to_owned()],
                "{label}"
            );
            drop(reopen_reader);
            world.lifecycle.cancel(target).unwrap();
            wait_records(&world, 0).await;
            assert_eq!(workspace_entries(&world.workspace), 0, "{label}");
            assert_eq!(
                world.lifecycle.owner().snapshot().held.writer_slots(),
                0,
                "{label}: charge released only after verified cleanup"
            );
        }
        CurrentDeadlineOutcome::AtBoundary | CurrentDeadlineOutcome::AfterBoundary => {
            let now = tokio::time::Instant::now();
            let to_deadline = deadline.saturating_duration_since(now);
            tokio::time::advance(to_deadline).await;
            if outcome == CurrentDeadlineOutcome::AfterBoundary {
                tokio::time::advance(Duration::from_nanos(1)).await;
            }
            assert!(
                tokio::time::Instant::now() >= deadline,
                "{label}: reached the captured proof deadline"
            );
            assert_eq!(
                world
                    .lifecycle
                    .owner()
                    .operation(operation)
                    .expect("still-Active B2 record")
                    .phase,
                super::Phase::Active,
                "{label}: expiry alone leaves the exact B2 record Active"
            );
            assert!(
                !world.lifecycle.owner().snapshot().admission_closed,
                "{label}: expiry alone does not explicitly retire admission"
            );
            release
                .send(())
                .expect("release expired CURRENT proof barrier");
            let result = task.await.expect("expired task join");
            assert_eq!(
                result,
                Err(WriterOperationError::ConfirmationRefused),
                "{label}: expired fresh proof must refuse local confirmation"
            );
            assert_eq!(
                world.lifecycle.core_confirmation_calls(),
                0,
                "{label}: expired proof never confirms Core"
            );
            assert_eq!(
                world.lifecycle.core_opens(),
                core_opens_before,
                "{label}: refusal performs no physical Core open"
            );
            assert_eq!(
                world.lifecycle.pending_publication_count(),
                1,
                "{label}: exact original pending intent retained"
            );
            assert_eq!(
                world.lifecycle.pending_publication_identities(),
                vec![(operation, publication)],
                "{label}: original pending operation and PublicationId retained"
            );
            assert_eq!(
                world.authority.publish_calls(),
                publish_calls_at_boundary,
                "{label}: no second publication attempt"
            );
            assert_eq!(
                world.authority.cas_applied(),
                cas_applied_at_boundary,
                "{label}: no second pointer CAS"
            );
            assert_eq!(
                world.authority.reconcile_calls(),
                reconcile_calls_at_boundary,
                "{label}: no extra E2 call"
            );
            assert_eq!(
                world.authority.reconcile_dispatched(),
                reconcile_dispatched_at_boundary,
                "{label}: no extra E2 dispatch"
            );
            assert_eq!(
                world.store.puts(),
                puts_at_boundary,
                "{label}: no extra immutable PUT"
            );
            assert_eq!(
                world.fake.object(&pointer_key_value).unwrap(),
                pointer_bytes_at_boundary,
                "{label}: authoritative QPUB bytes unchanged"
            );
            assert_ne!(
                world.lifecycle.status(target).observation,
                WriterObservation::Ready,
                "{label}: refused old writer is never Ready"
            );
            assert!(
                world.lifecycle.begin_new_work(target).await.is_err(),
                "{label}: old admission is closed"
            );
            wait_records(&world, 0).await;
            assert!(
                world.lifecycle.owner().operation(operation).is_none(),
                "{label}: refused exact B2 operation retired"
            );
            assert_eq!(
                world.lifecycle.owner().snapshot().held.writer_slots(),
                0,
                "{label}: B2 writer charge released only after verified cleanup"
            );
            assert_eq!(
                world
                    .lifecycle
                    .owner()
                    .snapshot()
                    .held
                    .materialization_slots(),
                0,
                "{label}: materialization charge released only after cleanup"
            );
            assert_eq!(workspace_entries(&world.workspace), 0, "{label}");
            let refused_ws = temp_workspace(&format!("{label}-refused-reader"));
            let refused_reader =
                open_reader_for_pointer(&world, refused_ws.path(), &world.pointer()).await;
            assert_eq!(
                query(&refused_reader.snapshot(), "alpha"),
                vec!["a".to_owned()],
                "{label}: committed document remains independently readable"
            );
            drop(refused_reader);
        }
    }
}

#[tokio::test(start_paused = true)]
async fn writer_f1_current_confirmation_refuses_expired_lease_bounded_proof() {
    for (path, label) in [
        (CurrentConfirmationPath::Direct, "r4-lease-direct"),
        (CurrentConfirmationPath::Reconcile, "r4-lease-reconcile"),
    ] {
        for outcome in [
            CurrentDeadlineOutcome::AtBoundary,
            CurrentDeadlineOutcome::AfterBoundary,
        ] {
            run_current_deadline_case(
                path,
                CurrentScopeLimit::Lease,
                outcome,
                true,
                &format!("{label}-{outcome:?}"),
            )
            .await;
        }
    }
}

#[tokio::test(start_paused = true)]
async fn writer_f1_current_confirmation_refuses_expired_open_cap_bounded_proof() {
    for (path, label) in [
        (CurrentConfirmationPath::Direct, "r4-cap-direct"),
        (CurrentConfirmationPath::Reconcile, "r4-cap-reconcile"),
    ] {
        for outcome in [
            CurrentDeadlineOutcome::AtBoundary,
            CurrentDeadlineOutcome::AfterBoundary,
        ] {
            run_current_deadline_case(
                path,
                CurrentScopeLimit::OpenCap,
                outcome,
                true,
                &format!("{label}-{outcome:?}"),
            )
            .await;
        }
    }
}

#[tokio::test]
async fn writer_f1_current_confirmation_before_deadline_positive_controls() {
    for (path, label) in [
        (CurrentConfirmationPath::Direct, "r4-live-direct"),
        (CurrentConfirmationPath::Reconcile, "r4-live-reconcile"),
    ] {
        for limit in [CurrentScopeLimit::Lease, CurrentScopeLimit::OpenCap] {
            run_current_deadline_case(
                path,
                limit,
                CurrentDeadlineOutcome::Live,
                false,
                &format!("{label}-{limit:?}"),
            )
            .await;
        }
    }
}

// ---------------------------------------------------------------------------
// D05-G — actual writer owner observation (T2).
// ---------------------------------------------------------------------------

#[tokio::test]
async fn writer_probe_slot_observes_active_owner_rejects_diagnostic_targets_and_release() {
    use crate::control::lifecycle::{LifecycleRequest, LifecycleResult};
    use crate::control::placement::SlotTarget;

    let world = World::new("probe-slot-owner", false, 2, 2).await;
    let target = assignment(0);
    assert_eq!(
        world.lifecycle.reconcile(target).await.unwrap(),
        WriterObservation::Empty
    );
    let operation = world.lifecycle.owner().assignment_operations(target)[0];
    let request = LifecycleRequest::new(NATIVE, target, None).unwrap();
    let observed = world.lifecycle.probe_slot(&request);
    match &observed {
        LifecycleResult::WriterEmpty(binding) => {
            assert_eq!(binding.assignment, target);
            assert_eq!(binding.operation, operation);
            assert_eq!(binding.target, SlotTarget::Empty);
            assert_eq!(binding.schema_version(), SchemaVersion::INITIAL);
            assert_eq!(binding.schema_sha(), &SCHEMA_SHA);
            assert_eq!(binding.routing(), RoutingTopology::new(2).unwrap());
            assert_eq!(binding.grant, grant_at(1));
            assert_eq!(binding.owner, owner_at(1));
        }
        other => panic!("expected active WriterEmpty, got {other:?}"),
    }
    assert!(observed.is_positive());
    assert_eq!(observed.operation(), Some(operation));

    // Exact expected operation passes; a different generation, native or
    // cluster, a foreign role or an unowned assignment cannot.
    let expected = LifecycleRequest::new(NATIVE, target, Some(operation)).unwrap();
    assert!(matches!(
        world.lifecycle.probe_slot(&expected),
        LifecycleResult::WriterEmpty(_)
    ));
    let other_operation =
        crate::local::LocalOperationId::for_assignment(target, operation.generation() + 1).unwrap();
    assert_eq!(
        world
            .lifecycle
            .probe_slot(&LifecycleRequest::new(NATIVE, target, Some(other_operation)).unwrap()),
        LifecycleResult::Unavailable
    );
    let zero_native = LifecycleRequest {
        native: 0,
        ..request
    };
    assert_eq!(
        world.lifecycle.probe_slot(&zero_native),
        LifecycleResult::Unavailable
    );
    let reader_role = Assignment::new(
        target.shard(),
        AssignmentRole::Reader,
        target.node_id(),
        target.incarnation(),
        target.assignment_revision(),
    )
    .unwrap();
    assert_eq!(
        world
            .lifecycle
            .probe_slot(&LifecycleRequest::new(NATIVE, reader_role, None).unwrap()),
        LifecycleResult::Unavailable
    );
    let idle = World::new("probe-slot-never", false, 2, 2).await;
    assert_eq!(
        idle.lifecycle.probe_slot(&request),
        LifecycleResult::Unavailable
    );

    // A held pin followed by drain leaves a plausible diagnostic target
    // (Empty) in status, but the operation is draining and no positive
    // observation may be returned.
    let pin = world.lifecycle.begin_new_work(target).await.unwrap();
    assert_eq!(world.lifecycle.owner().snapshot().pins, 1);
    world.lifecycle.begin_drain();
    let draining = world.lifecycle.status(target);
    assert_eq!(draining.observation, WriterObservation::Draining);
    assert_eq!(
        draining.target,
        Some(super::writer::LocalWriterTarget::Empty)
    );
    // A status-target-derived probe would falsely accept this diagnostic.
    assert!(draining.target.is_some());
    assert_eq!(
        world.lifecycle.probe_slot(&request),
        LifecycleResult::Unavailable
    );
    assert_eq!(
        world.lifecycle.probe_slot(&expected),
        LifecycleResult::Unavailable
    );

    // Settled physical release is the only source of Released; the diagnostic
    // target may remain in status but carries no active installed cell.
    drop(pin);
    world.lifecycle.shutdown();
    wait_records(&world, 0).await;
    let released = world.lifecycle.status(target);
    assert_eq!(released.observation, WriterObservation::Released);
    assert!(released.target.is_some());
    assert_eq!(released.operation, None);
    assert_eq!(
        world.lifecycle.probe_slot(&request),
        LifecycleResult::Released { assignment: target }
    );
    assert_eq!(
        world.lifecycle.probe_slot(&expected),
        LifecycleResult::Unavailable
    );
    assert_eq!(world.lifecycle.probe_slot(&request).operation(), None);
    assert!(!world.lifecycle.probe_slot(&request).is_positive());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn writer_probe_slot_revalidates_during_replacement_cleanup_pause() {
    use crate::control::lifecycle::{LifecycleRequest, LifecycleResult};
    use crate::control::placement::SlotTarget;

    let fixture = TwoShardFixture::new("probe-slot-replacement").await;
    let target_a = fixture.target_a;
    let target_c = fixture.target_b;
    let world = &fixture.world;
    fixture.activate_second_shard();
    assert_eq!(
        world.lifecycle.reconcile(target_a).await.unwrap(),
        WriterObservation::Empty
    );
    assert_eq!(
        world.lifecycle.reconcile(target_c).await.unwrap(),
        WriterObservation::Ready
    );
    let old_operation = world.lifecycle.owner().assignment_operations(target_a)[0];
    let old_request = LifecycleRequest::new(NATIVE, target_a, Some(old_operation)).unwrap();

    let (cleanup_arrived, cleanup_release) = world.lifecycle.arm_cleanup_pause();
    let new_assignment = assignment_at(0, 2);
    let key = pointer_key(shard(0)).unwrap();
    let current = PublicationPointer::decode(&world.fake.object(&key).unwrap(), shard(0)).unwrap();
    let replacement = changed(current.install_owner(
        current.revision(),
        shard(0),
        recovery(1),
        owner_with_recovery(1, 2),
    ));
    world.proof.set_assignment_in_view(new_assignment);
    world.proof.set_grant(Some(grant_with_recovery(1, 2, 2)));
    world
        .proof
        .set_state_revision(3, vec![new_assignment, target_c]);
    world.fake.insert_raw(&key, &replacement.encode().unwrap());
    world.store.reset();
    let lifecycle_b = Arc::clone(&world.lifecycle);
    let b_task = tokio::spawn(async move { lifecycle_b.reconcile(new_assignment).await });
    wait_cleanup_barrier(&cleanup_arrived, Duration::from_secs(10))
        .await
        .unwrap_or_else(|error| panic!("{error}"));

    // The old operation is retiring and cleanup-pending. Neither a probe of
    // the retiring assignment nor one of the not-yet-installed successor can
    // produce positive readiness while cleanup is stalled.
    let retiring = world.lifecycle.owner().operation(old_operation).unwrap();
    assert_eq!(retiring.phase, super::Phase::Retiring);
    assert_eq!(
        world.lifecycle.probe_slot(&old_request),
        LifecycleResult::Unavailable
    );
    let new_request = LifecycleRequest::new(NATIVE, new_assignment, None).unwrap();
    assert_eq!(
        world.lifecycle.probe_slot(&new_request),
        LifecycleResult::Unavailable
    );
    assert!(
        world
            .lifecycle
            .probe_slot(&LifecycleRequest::new(NATIVE, target_c, None).unwrap())
            .is_positive(),
        "unrelated installed slot remains observable"
    );

    cleanup_release.send(()).expect("release A cleanup pause");
    let b_result = tokio::time::timeout(Duration::from_secs(30), b_task)
        .await
        .expect("B reconcile joins")
        .unwrap();
    assert_eq!(b_result, Ok(WriterObservation::Empty));
    let new_operation = world
        .lifecycle
        .owner()
        .assignment_operations(new_assignment)[0];
    assert_ne!(new_operation, old_operation);
    let observed = world.lifecycle.probe_slot(&new_request);
    match observed {
        LifecycleResult::WriterEmpty(binding) => {
            assert_eq!(binding.assignment, new_assignment);
            assert_eq!(binding.operation, new_operation);
            assert_eq!(binding.target, SlotTarget::Empty);
            assert_eq!(binding.owner, owner_with_recovery(1, 2));
        }
        other => panic!("expected successor WriterEmpty, got {other:?}"),
    }
    assert_eq!(
        world.lifecycle.probe_slot(&old_request),
        LifecycleResult::Unavailable,
        "Released rejects an expected operation generation"
    );
    let old_release_request = LifecycleRequest::new(NATIVE, target_a, None).unwrap();
    assert_eq!(
        world.lifecycle.probe_slot(&old_release_request),
        LifecycleResult::Released {
            assignment: target_a
        }
    );
}

#[tokio::test]
async fn writer_two_phase_fence_closes_admission_before_exact_retire() {
    use crate::control::lifecycle::{LifecycleRequest, LifecycleResult};

    let world = World::new("writer-two-phase-fence", false, 2, 2).await;
    let target = assignment(0);
    assert_eq!(
        world.lifecycle.reconcile(target).await.unwrap(),
        WriterObservation::Empty
    );
    let pin = world.lifecycle.begin_new_work(target).await.unwrap();
    let operation = pin.operation();
    let before = world.lifecycle.owner().snapshot();
    assert_eq!(before.records, 1);
    assert_eq!(before.pins, 1);

    world.lifecycle.fence_assignment(target);
    let request = LifecycleRequest::new(NATIVE, target, None).unwrap();
    assert_eq!(
        world.lifecycle.probe_slot(&request),
        LifecycleResult::Unavailable
    );
    assert_ne!(
        world.lifecycle.status(target).observation,
        WriterObservation::Empty
    );
    assert!(matches!(
        world.lifecycle.begin_new_work(target).await,
        Err(WriterError::Unavailable)
    ));
    assert!(matches!(
        world.lifecycle.reconcile(target).await,
        Err(WriterError::Unavailable)
    ));
    let fenced = world.lifecycle.owner().snapshot();
    assert_eq!(fenced.records, 1);
    assert_eq!(fenced.pins, 1);
    assert_eq!(fenced.held.workspace_mib(), before.held.workspace_mib());

    assert!(world.lifecycle.retire_assignment(target).is_ok());
    assert_eq!(world.lifecycle.owner().snapshot().records, 1);
    assert_ne!(
        world.lifecycle.status(target).observation,
        WriterObservation::Released
    );

    // The held pin retains the exact operation: the shared bounded wait must
    // name that record and its owner state rather than releasing prematurely.
    let retained = world
        .lifecycle
        .owner()
        .operation(operation)
        .expect("held pin retains the exact operation");
    assert_eq!(retained.pins, 1);
    assert!(retained.phase != super::Phase::Queued);
    let error = super::test_wait::wait_released(
        world.lifecycle.owner(),
        operation,
        Duration::from_millis(50),
    )
    .await
    .unwrap_err();
    assert!(
        error.contains("wait_released timed out")
            && error.contains(&format!("operation={operation:?}"))
            && error.contains("expected=released")
            && error.contains("last_record=Some")
            && error.contains("pins: 1")
            && error.contains("last_owner_snapshot=")
            && error.contains("records: 1"),
        "{error}"
    );
    assert!(world.lifecycle.owner().operation(operation).is_some());
    assert_eq!(world.lifecycle.owner().snapshot().records, 1);

    drop(pin);
    owner_wait_released(&world, operation).await;
    assert_eq!(
        world.lifecycle.status(target).observation,
        WriterObservation::Released,
        "pinned writer operation releases only after pin drop"
    );
    assert_eq!(world.lifecycle.owner().snapshot().records, 0);
    assert_eq!(
        world.lifecycle.probe_slot(&request),
        LifecycleResult::Released { assignment: target }
    );
    assert!(world.lifecycle.verified_workspace_clean());
}

#[tokio::test]
async fn writer_100_completed_stable_cycles_reuse_one_open_and_workspace() {
    let world = World::new("stable-100-writer", false, 2, 2).await;
    let target = assignment(0);
    assert_eq!(
        world.lifecycle.reconcile(target).await.unwrap(),
        WriterObservation::Empty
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
            world.lifecycle.reconcile(target).await.unwrap(),
            WriterObservation::Empty,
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
        after.peak.writer_slots(),
        before.peak.writer_slots(),
        "one-slot peak"
    );
    let entries_after = std::fs::read_dir(&world.workspace)
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .collect::<Vec<_>>();
    assert_eq!(entries_after, entries_before);
}

#[tokio::test]
async fn writer_f1_cleanup_barrier_withheld_event_fails_with_channel_state() {
    let (tx, rx) = std::sync::mpsc::channel::<()>();
    let error = wait_cleanup_barrier(&rx, Duration::from_millis(50))
        .await
        .unwrap_err();
    assert!(
        error.contains("wait_cleanup_barrier")
            && error.contains("operation=cleanup_barrier")
            && error.contains("channel=empty"),
        "{error}"
    );
    tx.send(()).expect("send cleanup arrival");
    wait_cleanup_barrier(&rx, Duration::from_millis(500))
        .await
        .expect("arrived cleanup barrier succeeds");
    drop(tx);
    let error = wait_cleanup_barrier(&rx, Duration::from_millis(50))
        .await
        .unwrap_err();
    assert!(error.contains("channel=disconnected"), "{error}");
}
