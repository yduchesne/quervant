//! D05-F real-boundary writer acceptance: owned three-member etcd + RustFS.
//!
//! These cases are `#[ignore]`d and selected only by the combined publication
//! runner. The D05-F writer uses the enrolled node's guarded etcd session, its
//! exact scoped grant/recovery control reads and the scoped Writer ObjectStore.
//! Root credentials are used only for fixture provisioning, deliberate negative
//! control changes and independent byte/ETag/etcd/listing observations.

#![allow(dead_code)]
#![allow(clippy::duplicate_mod)]
#![allow(clippy::too_many_lines)]

#[path = "../control/fixture.rs"]
mod cluster_fixture;
#[path = "../../../quervant-objectstore/tests/support/credentials.rs"]
mod credentials;
#[path = "../control/pki.rs"]
mod pki;
#[path = "../../../quervant-objectstore/tests/support/rustfs_fixture.rs"]
mod rustfs_fixture;
#[path = "../support/publication.rs"]
mod support_publication;

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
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
use quervant_core::index::IndexLimits;
use quervant_core::remote::{
    ExternalGenerationReader, ExternalPublicationWriter, PreparationOutcome, PreparedGeneration,
    RemoteBaseGeneration, RemoteConfig, RemoteGeneration, RemoteTransferConfig,
};
use quervant_core::search::{LexicalSearcher, SearchLimits};

use quervant_distributed::catalog::{
    EtcdCatalog, IndexId, IndexName, LogicalShardId, OperationId, ProvisioningOperationId,
    RoutingTopology,
};
use quervant_distributed::control::{
    Advertisement, Assignment, BeginOutcome, ChangeOutcome, ConfirmOutcome, ControlError,
    ControlReader, ControlView, Coordinator, CoordinatorDriver, CoordinatorId, CoordinatorTick,
    EtcdFactory, FailureDomain, FinishOutcome, Incarnation, NodeAgent, NodeCapacity, NodeId,
    NodeProfile, NodeTick, PlacementPolicy, RecoveryAuthorization, RecoveryOutcome, RoleMask,
};
use quervant_distributed::enrollment::{EnrollmentEntry, EnrollmentRoster};
use quervant_distributed::publication::{
    AdmissionFailure, CommittedGenerationId, GrantId, InstalledOwner, NodeEnrollment, OwnerEpoch,
    PointerRevision, PointerState, PublicationCaller, PublicationId, PublicationIntent,
    PublicationPointer, PublicationVerifier, PublishAttempt, PublishError, ReconcileOutcome,
    RecoveryGeneration, RecoveryOperationId, Transition, WriterGrant, canonical_data_prefix,
};
use quervant_distributed::rpc::authority::{
    AuthorityAdapter, AuthorityCallResult, AuthorityClient, AuthorityClientConfig, AuthorityServer,
};
use quervant_distributed::rpc::authority_wire as awire;
use quervant_distributed::rpc::tls::{ClientTlsMaterial, ServerTlsMaterial};
use quervant_distributed::service::application::{
    ApplicationOutcome, AuthorityScope, PublicationCallResult, PublicationService, RenewalOutcome,
};
use quervant_distributed::service::{
    CAP_PUBLISH_GENERATION_V1, ErrorCode, HeaderInput, PROTOCOL_V1, PeerBinding, Principal,
    RequestId, ServiceRole,
};
use quervant_objectstore::{
    ByteRange, ConditionalObjectStore, ConditionalWriteError, ContentDescriptor, ObjectKey,
    ObjectMetadata, ObjectStore, ObjectStoreCapabilities, ObjectStoreError, ObjectVersion,
    PutOutcome, PutPrecondition, S3ObjectStore, TransferLimits, VersionedObject,
};

use crate::catalog::codec::{PHASE_FENCING, PHASE_NORMAL, RecoveryControl};
use crate::catalog::store::{grant_key, recovery_key};
use crate::rpc::authority::UnknownPublication;
use crate::rpc::client::CallError;
use cluster_fixture::{ClusterFixture, RawRecord};
use support_publication::PublicationFixture;

use super::writer::{
    GuardedWriterAuthority, WriterAuthority, WriterConfig, WriterError, WriterLifecycle,
    WriterObservation, WriterOperationError, WriterOperationOutcome, WriterPublicationTransport,
};
use super::{LocalOwner, LocalProofSource};

const CID_BYTES: [u8; 16] = [0x21; 16];

fn cid() -> quervant_distributed::catalog::ClusterId {
    quervant_distributed::catalog::ClusterId::from_bytes(CID_BYTES).unwrap()
}

fn node() -> NodeId {
    NodeId::new(1).unwrap()
}

fn cgen(value: u64) -> CommittedGenerationId {
    CommittedGenerationId::new(value).unwrap()
}

fn incarnation() -> Incarnation {
    Incarnation::new(1).unwrap()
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

fn provisioning(byte: u8) -> ProvisioningOperationId {
    ProvisioningOperationId::new(op(byte))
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

fn publication(value: u8) -> PublicationId {
    PublicationId::from_bytes([value; 16]).unwrap()
}

fn logical_shard(shard: u32) -> LogicalShardId {
    RoutingTopology::new(2)
        .unwrap()
        .shard(cid(), index_id(), shard)
        .unwrap()
}

fn principal_name() -> String {
    format!("d03-node-{:016x}", node().get())
}

fn text_schema() -> Schema {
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

fn temp_workspace(label: &str) -> PathBuf {
    tempfile::Builder::new()
        .prefix(&format!("quervant-d05f-real-{label}-"))
        .tempdir()
        .expect("unique real writer workspace")
        .keep()
}

fn profile() -> NodeProfile {
    NodeProfile::new(
        node(),
        FailureDomain::new(1).unwrap(),
        RoleMask::BOTH,
        NodeCapacity::new(2, 2, 2, 12, 16).unwrap(),
    )
    .unwrap()
}

fn query(snapshot: &quervant_core::index::ReaderSnapshot, term: &str) -> Vec<String> {
    let schema = text_schema();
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

async fn acquire(coord: &mut Coordinator) {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(60);
    loop {
        assert!(
            tokio::time::Instant::now() < deadline,
            "coordinator election"
        );
        match coord.tick().await {
            Ok(CoordinatorTick::Acquired { .. }) => return,
            Ok(_)
            | Err(
                ControlError::Conflict
                | ControlError::Unavailable
                | ControlError::Deadline
                | ControlError::AmbiguousWrite,
            ) => {}
            Err(error) => panic!("unexpected election failure: {error:?}"),
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

fn workspace_entries(root: &std::path::Path) -> usize {
    std::fs::read_dir(root)
        .map(|entries| entries.flatten().count())
        .unwrap_or(0)
}

/// Forwarding scoped writer store with deterministic provider GET pause and
/// exact physical operation counters.
struct Pause {
    arrived: tokio::sync::oneshot::Sender<()>,
    release: tokio::sync::oneshot::Receiver<()>,
}

struct WriterStore {
    inner: S3ObjectStore,
    gets: Mutex<Vec<String>>,
    successful_provider_gets: AtomicU64,
    puts: AtomicU64,
    deletes: AtomicU64,
    pause: Mutex<Option<Pause>>,
}

impl WriterStore {
    fn new(inner: S3ObjectStore) -> Self {
        Self {
            inner,
            gets: Mutex::new(Vec::new()),
            successful_provider_gets: AtomicU64::new(0),
            puts: AtomicU64::new(0),
            deletes: AtomicU64::new(0),
            pause: Mutex::new(None),
        }
    }

    fn reset(&self) {
        self.gets.lock().unwrap().clear();
        self.successful_provider_gets.store(0, Ordering::SeqCst);
        self.puts.store(0, Ordering::SeqCst);
        self.deletes.store(0, Ordering::SeqCst);
    }

    fn successful_provider_gets(&self) -> u64 {
        self.successful_provider_gets.load(Ordering::SeqCst)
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

    fn deletes(&self) -> u64 {
        self.deletes.load(Ordering::SeqCst)
    }

    fn arm_pause(
        &self,
    ) -> (
        tokio::sync::oneshot::Receiver<()>,
        tokio::sync::oneshot::Sender<()>,
    ) {
        let (arrived, arrived_rx) = tokio::sync::oneshot::channel();
        let (release, release_rx) = tokio::sync::oneshot::channel();
        *self.pause.lock().unwrap() = Some(Pause {
            arrived,
            release: release_rx,
        });
        (arrived_rx, release)
    }
}

impl ObjectStore for WriterStore {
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
        // Pause only after a successful provider response and before its bytes
        // are forwarded to Core, so the race witness proves provider work.
        let bytes = self.inner.get(key, range, limits).await?;
        self.successful_provider_gets.fetch_add(1, Ordering::SeqCst);
        let pause = if key.as_str().contains("/data/") {
            self.pause.lock().unwrap().take()
        } else {
            None
        };
        if let Some(pause) = pause {
            let _ = pause.arrived.send(());
            let _ = pause.release.await;
        }
        Ok(bytes)
    }

    async fn head(&self, key: &ObjectKey) -> Result<ObjectMetadata, ObjectStoreError> {
        self.inner.head(key).await
    }

    async fn delete(&self, key: &ObjectKey) -> Result<(), ObjectStoreError> {
        self.deletes.fetch_add(1, Ordering::SeqCst);
        self.inner.delete(key).await
    }
}

/// Forwarding production authority store with exact separate create/swap/put
/// counters and no implicit retry or deletion.
struct AuthorityStore {
    inner: S3ObjectStore,
    creates: AtomicU64,
    swaps: AtomicU64,
    puts: AtomicU64,
    deletes: AtomicU64,
}

impl AuthorityStore {
    fn new(inner: S3ObjectStore) -> Self {
        Self {
            inner,
            creates: AtomicU64::new(0),
            swaps: AtomicU64::new(0),
            puts: AtomicU64::new(0),
            deletes: AtomicU64::new(0),
        }
    }

    fn reset(&self) {
        self.creates.store(0, Ordering::SeqCst);
        self.swaps.store(0, Ordering::SeqCst);
        self.puts.store(0, Ordering::SeqCst);
        self.deletes.store(0, Ordering::SeqCst);
    }

    fn counts(&self) -> (u64, u64, u64, u64) {
        (
            self.creates.load(Ordering::SeqCst),
            self.swaps.load(Ordering::SeqCst),
            self.puts.load(Ordering::SeqCst),
            self.deletes.load(Ordering::SeqCst),
        )
    }
}

impl ObjectStore for AuthorityStore {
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

impl ConditionalObjectStore for AuthorityStore {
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
        self.creates.fetch_add(1, Ordering::SeqCst);
        self.inner
            .create_if_absent(key, content, body, limits)
            .await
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

struct FaultPause {
    entered: Option<tokio::sync::oneshot::Sender<()>>,
    arrived: Option<tokio::sync::oneshot::Sender<()>>,
    withhold_arrival: bool,
    release: tokio::sync::oneshot::Receiver<()>,
}

struct FaultControl {
    entered: tokio::sync::oneshot::Receiver<()>,
    arrived: tokio::sync::oneshot::Receiver<()>,
    release: tokio::sync::oneshot::Sender<()>,
}

struct AuthorityFaultState {
    false_success: AtomicBool,
    predispatch_timeout: AtomicBool,
    withhold_publish_reply: AtomicBool,
    unknown_reconcile_reply: AtomicBool,
    pause_before_publish: Mutex<Option<FaultPause>>,
    pause_after_publish: Mutex<Option<FaultPause>>,
}

impl AuthorityFaultState {
    fn new() -> Self {
        Self {
            false_success: AtomicBool::new(false),
            predispatch_timeout: AtomicBool::new(false),
            withhold_publish_reply: AtomicBool::new(false),
            unknown_reconcile_reply: AtomicBool::new(false),
            pause_before_publish: Mutex::new(None),
            pause_after_publish: Mutex::new(None),
        }
    }

    fn reset(&self) {
        self.false_success.store(false, Ordering::SeqCst);
        self.predispatch_timeout.store(false, Ordering::SeqCst);
        self.withhold_publish_reply.store(false, Ordering::SeqCst);
        self.unknown_reconcile_reply.store(false, Ordering::SeqCst);
        *self.pause_before_publish.lock().unwrap() = None;
        *self.pause_after_publish.lock().unwrap() = None;
    }

    fn arm_before_publish_with(&self, withhold_arrival: bool) -> FaultControl {
        let (entered, entered_rx) = tokio::sync::oneshot::channel();
        let (arrived, arrived_rx) = tokio::sync::oneshot::channel();
        let (release, release_rx) = tokio::sync::oneshot::channel();
        *self.pause_before_publish.lock().unwrap() = Some(FaultPause {
            entered: Some(entered),
            arrived: Some(arrived),
            withhold_arrival,
            release: release_rx,
        });
        FaultControl {
            entered: entered_rx,
            arrived: arrived_rx,
            release,
        }
    }

    fn arm_before_publish(
        &self,
    ) -> (
        tokio::sync::oneshot::Receiver<()>,
        tokio::sync::oneshot::Sender<()>,
    ) {
        let FaultControl {
            entered: _,
            arrived,
            release,
        } = self.arm_before_publish_with(false);
        (arrived, release)
    }

    fn arm_after_publish(
        &self,
    ) -> (
        tokio::sync::oneshot::Receiver<()>,
        tokio::sync::oneshot::Sender<()>,
    ) {
        let (arrived, arrived_rx) = tokio::sync::oneshot::channel();
        let (release, release_rx) = tokio::sync::oneshot::channel();
        *self.pause_after_publish.lock().unwrap() = Some(FaultPause {
            entered: None,
            arrived: Some(arrived),
            withhold_arrival: false,
            release: release_rx,
        });
        (arrived_rx, release)
    }
}

struct FaultAuthorityAdapter<
    C: crate::control::Connector + 'static,
    S: ConditionalObjectStore + 'static,
> {
    inner: AuthorityAdapter<C, S>,
    state: Arc<AuthorityFaultState>,
}

impl<C: crate::control::Connector + 'static, S: ConditionalObjectStore + 'static> Clone
    for FaultAuthorityAdapter<C, S>
{
    fn clone(&self) -> Self {
        Self {
            inner: self.inner.clone(),
            state: Arc::clone(&self.state),
        }
    }
}

impl<C: crate::control::Connector + 'static, S: ConditionalObjectStore + 'static>
    FaultAuthorityAdapter<C, S>
{
    fn new(inner: AuthorityAdapter<C, S>, state: Arc<AuthorityFaultState>) -> Self {
        Self { inner, state }
    }
}

fn wire_request_id(message: &awire::PublishGenerationRequest) -> Result<RequestId, tonic::Status> {
    let header = message
        .header
        .as_ref()
        .ok_or_else(|| tonic::Status::new(tonic::Code::InvalidArgument, "missing header"))?;
    let input = quervant_distributed::rpc::authority_codec::header_from_wire(header.clone());
    RequestId::new(&input.request_id)
        .map_err(|_| tonic::Status::new(tonic::Code::InvalidArgument, "invalid request id"))
}

#[tonic::async_trait]
impl<C: crate::control::Connector + 'static, S: ConditionalObjectStore + 'static>
    awire::publication_authority_server::PublicationAuthority for FaultAuthorityAdapter<C, S>
{
    async fn publish_generation(
        &self,
        request: tonic::Request<awire::PublishGenerationRequest>,
    ) -> Result<tonic::Response<awire::PublicationReply>, tonic::Status> {
        let request_id = wire_request_id(request.get_ref())?;
        if self.state.predispatch_timeout.load(Ordering::SeqCst) {
            let detail = crate::rpc::wire::ErrorDetail {
                code: ErrorCode::DeadlineExceeded.as_u32(),
                request_id: request_id.to_bytes().to_vec(),
            };
            let bytes = <crate::rpc::wire::ErrorDetail as prost::Message>::encode_to_vec(&detail);
            return Err(tonic::Status::with_details(
                tonic::Code::DeadlineExceeded,
                "deadline exceeded before dispatch",
                bytes.into(),
            ));
        }
        let pause = self.state.pause_before_publish.lock().unwrap().take();
        if let Some(mut pause) = pause {
            if let Some(entered) = pause.entered.take() {
                let _ = entered.send(());
            }
            if !pause.withhold_arrival
                && let Some(arrived) = pause.arrived.take()
            {
                let _ = arrived.send(());
            }
            let release_result = pause.release.await;
            drop(pause.arrived);
            if release_result.is_err() {
                return Err(tonic::Status::new(
                    tonic::Code::Cancelled,
                    "publication pause sender lost before dispatch",
                ));
            }
        }
        if self.state.false_success.load(Ordering::SeqCst) {
            let message = request.get_ref();
            let attempt_wire = message.attempt.as_ref().ok_or_else(|| {
                tonic::Status::new(tonic::Code::InvalidArgument, "missing attempt")
            })?;
            let attempt = quervant_distributed::rpc::authority_codec::attempt_from_wire(
                attempt_wire,
                Some(request_id),
            )
            .map_err(|_| tonic::Status::new(tonic::Code::InvalidArgument, "bad attempt"))?;
            let outcome = ApplicationOutcome::Publish {
                request_id,
                capability: CAP_PUBLISH_GENERATION_V1,
                attempt,
                result: PublicationCallResult::Completed(ReconcileOutcome::CommittedCurrent),
            };
            let reply = quervant_distributed::rpc::authority_codec::reply_from_outcome(
                &outcome,
                PROTOCOL_V1,
            )
            .map_err(|_| tonic::Status::new(tonic::Code::Internal, "reply"))?;
            return Ok(tonic::Response::new(reply));
        }
        let response = self.inner.publish_generation(request).await;
        if response.is_ok() {
            let pause = self.state.pause_after_publish.lock().unwrap().take();
            if let Some(mut pause) = pause {
                if let Some(arrived) = pause.arrived.take() {
                    let _ = arrived.send(());
                }
                let _ = pause.release.await;
            }
            if self.state.withhold_publish_reply.load(Ordering::SeqCst) {
                return Err(tonic::Status::new(
                    tonic::Code::Internal,
                    "withheld publication reply after application",
                ));
            }
        }
        response
    }

    async fn reconcile_publication(
        &self,
        request: tonic::Request<awire::ReconcilePublicationRequest>,
    ) -> Result<tonic::Response<awire::PublicationReply>, tonic::Status> {
        let response = self.inner.reconcile_publication(request).await;
        if response.is_ok() && self.state.unknown_reconcile_reply.load(Ordering::SeqCst) {
            return Err(tonic::Status::new(
                tonic::Code::Internal,
                "withheld reconciliation reply",
            ));
        }
        response
    }
}

struct RealWriterRig {
    cluster: ClusterFixture,
    fixture: PublicationFixture,
    coord: Coordinator,
    data_store: Arc<S3ObjectStore>,
    store: Arc<WriterStore>,
    lifecycle: Arc<WriterLifecycle<WriterStore>>,
    authority: Arc<GuardedWriterAuthority>,
    workspace: PathBuf,
    verifier: PublicationVerifier,
    verifier_workspace: PathBuf,
    schema: Schema,
    enrollment: EnrollmentEntry,
    roster: EnrollmentRoster,
    assignment: Assignment,
    shard: LogicalShardId,
    grant: Option<WriterGrant>,
}

fn writer_publish_category(result: &Result<ReconcileOutcome, PublishError>) -> &'static str {
    match result {
        Ok(outcome) => crate::test_diagnostics::reconcile_outcome_category(outcome),
        Err(error) => crate::test_diagnostics::publish_error_category(error),
    }
}

fn assert_writer_publish_committed(
    result: Result<ReconcileOutcome, PublishError>,
) -> ReconcileOutcome {
    let category = writer_publish_category(&result);
    crate::test_diagnostics::case_probe("writer_publish", category);
    let outcome = result.expect("publish generation");
    assert_eq!(
        outcome,
        ReconcileOutcome::CommittedCurrent,
        "writer publish expected committed_current outcome={category}"
    );
    outcome
}

#[test]
fn writer_publish_diagnostic_category_is_closed_and_preserves_assertion() {
    use std::panic::{AssertUnwindSafe, catch_unwind};

    assert_eq!(
        assert_writer_publish_committed(Ok(ReconcileOutcome::CommittedCurrent)),
        ReconcileOutcome::CommittedCurrent
    );
    for (result, expected) in [
        (Err(PublishError::Deadline), "failed_deadline"),
        (Err(PublishError::Unavailable), "failed_unavailable"),
        (
            Ok(ReconcileOutcome::CommittedHistorical),
            "committed_historical",
        ),
        (Ok(ReconcileOutcome::OutcomeUnknown), "outcome_unknown"),
    ] {
        assert_eq!(writer_publish_category(&result), expected);
        let panic = catch_unwind(AssertUnwindSafe(|| {
            let _ = assert_writer_publish_committed(result);
        }))
        .expect_err("non-current publication must fail the existing assertion");
        let message = panic
            .downcast_ref::<String>()
            .map(String::as_str)
            .or_else(|| panic.downcast_ref::<&str>().copied())
            .expect("string panic");
        assert!(
            !message.is_empty() && !message.contains("private-detail"),
            "{message}"
        );
    }
}

impl RealWriterRig {
    async fn start(label: &str) -> Self {
        Self::start_inner(label, true).await
    }

    async fn start_with_materializations(label: &str, materializations: u64) -> Self {
        Self::start_inner_with(label, true, materializations).await
    }

    async fn start_uninstalled(label: &str) -> Self {
        Self::start_inner(label, false).await
    }

    async fn start_inner(label: &str, install: bool) -> Self {
        Self::start_inner_with(label, install, 2).await
    }

    async fn start_inner_with(label: &str, install: bool, materializations: u64) -> Self {
        let schema = text_schema();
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
        quervant_distributed::control::bootstrap_control(cluster.endpoints(&cluster.pki.bootstrap))
            .await
            .expect("control bootstrap");
        let fixture = PublicationFixture::provision(label, cid(), index_id(), 2).await;
        let data_store = Arc::new(fixture.writer_store(0));
        let enrollment = EnrollmentEntry::new(
            principal_name(),
            cluster.pki.nodes[0].fingerprint,
            node(),
            incarnation(),
            ServiceRole::SearchNode,
        )
        .unwrap();
        let roster =
            EnrollmentRoster::new(cid(), cluster.native(), vec![enrollment.clone()]).unwrap();
        let node_profile = profile();
        let shard = logical_shard(0);

        let mut enrollment_coord = Coordinator::with_enrollment(
            cluster.endpoints(&cluster.pki.coord_a),
            CoordinatorId::new(1).unwrap(),
            roster.clone(),
        )
        .unwrap();
        acquire(&mut enrollment_coord).await;
        enrollment_coord
            .configure_node(node_profile)
            .await
            .expect("configure node");
        enrollment_coord
            .manage_index(index_id(), PlacementPolicy::new(1, 2, 3, 3, 4).unwrap())
            .await
            .expect("manage index");
        let mut agent = NodeAgent::new_guarded(
            cluster.endpoints(&cluster.pki.nodes[0]),
            node(),
            Advertisement::new(RoleMask::BOTH, 1, 0).unwrap(),
            incarnation(),
        );
        assert!(matches!(
            agent.tick().await.expect("guarded registration"),
            NodeTick::Registered { .. }
        ));
        enrollment_coord
            .bootstrap_enrollment()
            .await
            .expect("enrollment bootstrap");
        enrollment_coord
            .enrol_node(node(), incarnation())
            .await
            .expect("node enrolment");
        let _ = enrollment_coord.resign().await;

        let mut coord = Coordinator::new(
            cluster.endpoints(&cluster.pki.coord_b),
            CoordinatorId::new(2).unwrap(),
        );
        acquire(&mut coord).await;
        let assignment = wait_writer_assignment(&mut coord, &cluster, &mut agent, shard).await;

        let operation = provisioning(0x91);
        assert_eq!(
            coord
                .begin_provisioning(index_id(), expected_entry, operation)
                .await
                .expect("begin provisioning"),
            BeginOutcome::Admitted
        );
        for ordinal in 0..2u32 {
            let store = fixture.authority_store(ordinal as usize);
            assert_eq!(
                coord
                    .initialize_provisioning_shard(index_id(), operation, ordinal, &store)
                    .await
                    .expect("initialize shard"),
                ConfirmOutcome::Confirmed
            );
        }
        let finish_store = fixture.authority_store(0);
        assert_eq!(
            coord
                .finish_provisioning(index_id(), operation, op(0x92), &finish_store)
                .await
                .expect("finish provisioning"),
            FinishOutcome::Provisioned
        );
        let _ = coord.resign().await;

        let mut writer_coord = Coordinator::with_enrollment(
            cluster.endpoints(&cluster.pki.coord_b),
            CoordinatorId::new(3).unwrap(),
            roster.clone(),
        )
        .unwrap();
        acquire(&mut writer_coord).await;
        cluster
            .grant_exact_writer_control_read(node(), &grant_key(shard), &recovery_key(shard))
            .await;
        let mut grant = None;
        if install {
            let allocated = writer_coord
                .allocate_writer_grant(shard, &fixture.authority_store(0))
                .await
                .expect("allocate grant");
            writer_coord
                .install_owner(shard, allocated.grant_id(), &fixture.authority_store(0))
                .await
                .expect("install owner");
            grant = Some(allocated);
        }

        let workspace = temp_workspace(label);
        std::fs::create_dir_all(&workspace).unwrap();
        let verifier_workspace = temp_workspace(&format!("{label}-verify"));
        std::fs::create_dir_all(&verifier_workspace).unwrap();
        let verifier = PublicationVerifier::new(&verifier_workspace);
        let store = Arc::new(WriterStore::new(fixture.writer_store(0)));
        let authority = Arc::new(GuardedWriterAuthority::new(agent, enrollment.clone()));
        authority.refresh().await;
        let share = quervant_distributed::capacity::NodeShare::new(
            2,
            2,
            materializations,
            32,
            4096,
            8192,
            8,
            128,
            64,
        )
        .unwrap();
        let capacity = quervant_distributed::capacity::CapacityRoster::new(
            cid(),
            cluster.native(),
            vec![
                quervant_distributed::capacity::CapacityEntry::new(
                    node_profile,
                    share,
                    1,
                    "/var/lib/quervant/node-1",
                )
                .unwrap(),
            ],
        )
        .unwrap();
        let owner = Arc::new(
            LocalOwner::new(
                capacity,
                node(),
                authority.clone() as Arc<dyn LocalProofSource>,
            )
            .unwrap(),
        );
        let lifecycle = Arc::new(WriterLifecycle::new(
            owner,
            authority.clone() as Arc<dyn WriterAuthority>,
            Arc::clone(&store),
            WriterConfig::new(&workspace),
        ));
        Self {
            cluster,
            fixture,
            coord: writer_coord,
            data_store,
            store,
            lifecycle,
            authority,
            workspace,
            verifier,
            verifier_workspace,
            schema,
            enrollment,
            roster,
            assignment,
            shard,
            grant,
        }
    }

    fn assignment(&self) -> Assignment {
        self.assignment
    }

    fn shard(&self) -> LogicalShardId {
        self.shard
    }

    fn pointer_path(&self) -> String {
        self.fixture.layouts[0].full("authority/CURRENT")
    }

    fn pointer(&self) -> PublicationPointer {
        let bytes = self.fixture.root_get(&self.pointer_path()).body;
        PublicationPointer::decode(&bytes, self.shard).expect("canonical pointer")
    }

    fn put_pointer(&self, pointer: &PublicationPointer) {
        let response = self
            .fixture
            .root_put(&self.pointer_path(), &pointer.encode().unwrap());
        assert_eq!(response.status, 200, "pointer replacement");
    }

    async fn renew(&mut self) {
        self.authority.refresh().await;
        match self.coord.tick().await {
            Ok(_) => {}
            Err(
                ControlError::Conflict
                | ControlError::Unavailable
                | ControlError::Deadline
                | ControlError::AmbiguousWrite
                | ControlError::NotLeader,
            ) => acquire(&mut self.coord).await,
            Err(error) => panic!("coordinator keepalive: {error:?}"),
        }
    }

    async fn allocate(&mut self) -> Result<WriterGrant, ControlError> {
        self.renew().await;
        let grant = self
            .coord
            .allocate_writer_grant(self.shard, &self.fixture.authority_store(0))
            .await?;
        self.grant = Some(grant);
        Ok(grant)
    }

    async fn install(&mut self, grant_id: GrantId) -> Result<(), ControlError> {
        self.renew().await;
        self.coord
            .install_owner(self.shard, grant_id, &self.fixture.authority_store(0))
            .await
            .map(|_| ())
    }

    async fn reconcile(&self, assignment: Assignment) -> Result<WriterObservation, WriterError> {
        self.lifecycle.reconcile(assignment).await
    }

    fn caller(&self) -> PublicationCaller {
        let principal = Principal::new(principal_name(), ServiceRole::SearchNode);
        let enrollment = NodeEnrollment::new(principal_name(), node(), incarnation()).unwrap();
        PublicationCaller::node(&principal, &enrollment).unwrap()
    }

    async fn prepare(
        &self,
        base: RemoteBaseGeneration,
        key: &str,
        body: &str,
        mutation: Option<&str>,
    ) -> PreparedGeneration {
        let workspace = temp_workspace(&format!("writer-{key}"));
        std::fs::create_dir_all(&workspace).unwrap();
        let config = RemoteConfig::new(canonical_data_prefix(self.shard).unwrap(), &workspace);
        let mut writer = ExternalPublicationWriter::open_from_base(
            Arc::clone(&self.data_store),
            config,
            self.schema.clone(),
            AnalyzerRegistry::builtin(),
            IndexLimits::default(),
            base,
        )
        .await
        .expect("open publication writer");
        writer.insert(document(key, body)).expect("insert");
        if let Some(token) = mutation {
            let request = MutationRequest::insert(document("r", "replay"))
                .with_idempotency_key(IdempotencyKey::new(token).unwrap());
            let response = writer.apply(request).expect("apply mutation");
            assert!(!response.replayed);
        }
        let prepared = match writer.prepare_commit().await.expect("prepare commit") {
            PreparationOutcome::Prepared(prepared) => prepared,
            PreparationOutcome::NoChange => panic!("preparation must advance"),
        };
        writer.close().expect("close writer");
        let _ = std::fs::remove_dir_all(&workspace);
        prepared
    }

    async fn publish(&mut self, prepared: &PreparedGeneration, publication_byte: u8) -> u64 {
        self.renew().await;
        let pointer = self.pointer();
        let base = match pointer.committed() {
            Some(committed) => RemoteBaseGeneration::Committed(
                RemoteGeneration::new(committed.generation().get(), committed.manifest()).unwrap(),
            ),
            None => RemoteBaseGeneration::Empty,
        };
        let grant = self.grant.expect("installed grant");
        let attempt = PublishAttempt::new(
            self.shard,
            recovery(1),
            grant.grant_id(),
            pointer.revision(),
            base,
            prepared.candidate().clone(),
            publication(publication_byte),
        )
        .expect("publish attempt");
        let verifier = self.verifier.clone();
        let result = self
            .coord
            .publish_generation(
                &self.caller(),
                attempt,
                &verifier,
                Arc::new(self.fixture.authority_store(0)),
            )
            .await;
        let _ = assert_writer_publish_committed(result);
        self.renew().await;
        self.pointer().revision().get()
    }

    /// Execute the real privileged D04 recovery to the next generation, then
    /// allocate and install the exact successor grant/owner.
    async fn recover_generation_and_install(&mut self, source: u64) -> WriterGrant {
        self.renew().await;
        let operation = RecoveryOperationId::from_source(recovery(source)).expect("operation");
        let principal = Principal::new(
            "publication-authority".to_owned(),
            ServiceRole::PublicationAuthority,
        );
        let authorization = RecoveryAuthorization::issue(&principal).expect("recovery authority");
        let verifier = self.verifier.clone();
        let objects = Arc::new(self.fixture.authority_store(0));
        assert_eq!(
            self.coord
                .recover_generation(&authorization, self.shard, operation, &verifier, objects)
                .await
                .expect("real D04 recovery"),
            RecoveryOutcome::Reopened
        );
        self.renew().await;
        let grant = self
            .coord
            .allocate_writer_grant(self.shard, &self.fixture.authority_store(0))
            .await
            .expect("allocate successor grant");
        self.coord
            .install_owner(
                self.shard,
                grant.grant_id(),
                &self.fixture.authority_store(0),
            )
            .await
            .expect("install successor owner");
        self.grant = Some(grant);
        grant
    }

    async fn etcd_record(&self, key: &[u8]) -> RawRecord {
        let mut raw = self.cluster.raw_client(&self.cluster.pki.root).await;
        raw.try_exact(key)
            .await
            .expect("root exact read")
            .expect("record exists")
    }

    async fn root_put_etcd(&self, key: &[u8], value: &[u8]) {
        let mut raw = self.cluster.raw_client(&self.cluster.pki.root).await;
        raw.try_put(key, value).await.expect("root put");
    }

    async fn wait_records_gone_for(&self, limit: Duration) -> Result<(), String> {
        let owner = self.lifecycle.owner();
        super::test_wait::wait_records(owner, 0, limit)
            .await
            .map_err(|error| {
                let snapshot = owner.snapshot();
                let retained_operations: Vec<_> = owner
                    .assignment_operations(self.assignment)
                    .into_iter()
                    .map(|id| (id, owner.operation(id)))
                    .collect();
                format!(
                    "{error} target_assignment={:?} shard={:?} retained_operations={retained_operations:?} resampled_owner_snapshot={snapshot:?}",
                    self.assignment, self.shard
                )
            })
    }

    async fn wait_records_gone_result(&self) -> Result<(), String> {
        self.wait_records_gone_for(Duration::from_secs(30)).await
    }

    async fn wait_records_gone(&self) {
        self.wait_records_gone_result()
            .await
            .unwrap_or_else(|error| panic!("{error}"));
    }

    async fn finish(self) {
        let _ = std::fs::remove_dir_all(&self.workspace);
        let _ = std::fs::remove_dir_all(&self.verifier_workspace);
        self.cluster.finish().await;
    }
}

fn real_insert_batch(key: &str, body: &str) -> MutationBatch {
    MutationBatch::new(vec![MutationCommand::new(
        MutationTarget::Key(DocumentKey::new(key).unwrap()),
        MutationAction::Insert(document(key, body)),
    )])
}

fn real_insert_batch_with_idempotency(key: &str, body: &str, token: &str) -> MutationBatch {
    real_insert_batch(key, body).with_idempotency_key(IdempotencyKey::new(token).unwrap())
}

struct F2RealRig {
    writer: RealWriterRig,
    service: Arc<PublicationService<EtcdFactory, AuthorityStore>>,
    authority_store: Arc<AuthorityStore>,
    client: Arc<AuthorityClient>,
    fault: Arc<AuthorityFaultState>,
    server_shutdown: tokio_util::sync::CancellationToken,
    server_task: Option<tokio::task::JoinHandle<Result<(), crate::rpc::server::ServerError>>>,
    authority_workspace: PathBuf,
}

impl F2RealRig {
    async fn start(label: &str) -> Self {
        Self::start_inner(label, 2).await
    }

    async fn start_with_materializations(label: &str, materializations: u64) -> Self {
        Self::start_inner(label, materializations).await
    }

    async fn start_inner(label: &str, materializations: u64) -> Self {
        let mut writer = RealWriterRig::start_with_materializations(label, materializations).await;
        writer
            .coord
            .resign()
            .await
            .expect("resign parent coordinator for authority service");
        let authority_store = Arc::new(AuthorityStore::new(writer.fixture.authority_store(0)));
        let endpoints = writer.cluster.endpoints(&writer.cluster.pki.coord_b);
        let mut driver = CoordinatorDriver::with_enrollment(
            EtcdFactory::new(endpoints),
            CoordinatorId::new(9).unwrap(),
            writer.roster.clone(),
        )
        .expect("service coordinator driver");
        let deadline = tokio::time::Instant::now() + Duration::from_secs(60);
        loop {
            assert!(
                tokio::time::Instant::now() < deadline,
                "service coordinator election"
            );
            match driver.tick().await {
                Ok(CoordinatorTick::Acquired { .. }) => break,
                Ok(_)
                | Err(
                    ControlError::Conflict
                    | ControlError::Unavailable
                    | ControlError::Deadline
                    | ControlError::AmbiguousWrite,
                ) => {}
                Err(error) => panic!("unexpected service coordinator failure: {error:?}"),
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        let bindings = vec![
            PeerBinding::new(
                writer.cluster.pki.nodes[0].fingerprint,
                principal_name(),
                ServiceRole::SearchNode,
            )
            .expect("search node peer binding"),
            PeerBinding::new(
                writer.cluster.pki.coord_a.fingerprint,
                "coord-a",
                ServiceRole::Coordinator,
            )
            .expect("coordinator peer binding"),
        ];
        let authority_workspace = temp_workspace(&format!("{label}-authority-verify"));
        std::fs::create_dir_all(&authority_workspace).expect("authority verifier workspace");
        let service = Arc::new(
            PublicationService::new(
                bindings,
                driver,
                AuthorityScope::new(cid(), writer.cluster.native(), writer.shard())
                    .expect("authority scope"),
                Arc::clone(&authority_store),
                PublicationVerifier::new(&authority_workspace),
            )
            .expect("production publication service"),
        );
        let pki = writer.cluster.pki.clone();
        let tls = ServerTlsMaterial::new(
            std::fs::read(&pki.members[0].cert).expect("authority server cert"),
            std::fs::read(&pki.members[0].key).expect("authority server key"),
            std::fs::read(&pki.ca).expect("authority ca"),
        )
        .expect("authority server tls");
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind authority server");
        let port = listener.local_addr().expect("authority port").port();
        let server_shutdown = tokio_util::sync::CancellationToken::new();
        let fault = Arc::new(AuthorityFaultState::new());
        let adapter = FaultAuthorityAdapter::new(
            AuthorityAdapter::new(Arc::clone(&service)),
            Arc::clone(&fault),
        );
        let server = AuthorityServer::new(tls, Arc::clone(&service)).expect("authority server");
        let child_shutdown = server_shutdown.clone();
        let server_task =
            tokio::spawn(async move { server.serve_with(listener, child_shutdown, adapter).await });
        let client_tls = ClientTlsMaterial::new(
            std::fs::read(&pki.nodes[0].cert).expect("node client cert"),
            std::fs::read(&pki.nodes[0].key).expect("node client key"),
            std::fs::read(&pki.ca).expect("node client ca"),
            "localhost",
        )
        .expect("authority client tls");
        let config = AuthorityClientConfig::new(
            format!("https://127.0.0.1:{port}"),
            client_tls,
            pki.members[0].fingerprint,
        )
        .expect("authority client config");
        let client = Arc::new(
            AuthorityClient::connect(config)
                .await
                .expect("authority client connect"),
        );
        let owner = Arc::clone(writer.lifecycle.owner());
        let publisher: Arc<dyn WriterPublicationTransport> = client.clone();
        let lifecycle = Arc::new(WriterLifecycle::new(
            owner,
            writer.authority.clone(),
            Arc::clone(&writer.store),
            WriterConfig::new(&writer.workspace).with_publisher(publisher),
        ));
        writer.lifecycle = lifecycle;
        Self {
            writer,
            service,
            authority_store,
            client,
            fault,
            server_shutdown,
            server_task: Some(server_task),
            authority_workspace,
        }
    }

    fn assignment(&self) -> Assignment {
        self.writer.assignment()
    }

    fn shard(&self) -> LogicalShardId {
        self.writer.shard()
    }

    fn assignment_target(&self) -> Assignment {
        self.writer.assignment()
    }

    fn pointer_path(&self) -> String {
        self.writer.pointer_path()
    }

    fn pointer(&self) -> PublicationPointer {
        self.writer.pointer()
    }

    fn layout(&self) -> &credentials::Layout {
        &self.writer.fixture.layouts[0]
    }

    fn intent_path(&self, intent: &PublicationIntent) -> String {
        let publication = u128::from_be_bytes(*intent.publication_id().as_bytes());
        self.layout()
            .full(&self.layout().rel_intent(intent.generation(), publication))
    }

    fn history_path(&self, generation_value: u64) -> String {
        self.layout()
            .full(&self.layout().rel_history(generation_value))
    }

    fn manifest_path(&self, candidate: &quervant_core::remote::RemoteGeneration) -> String {
        self.layout().full(&self.layout().rel_manifest(
            candidate.generation(),
            &candidate.manifest().digest.to_hex(),
        ))
    }

    async fn renew_authority(&self) {
        self.writer.authority.refresh().await;
        match self.service.renew().await {
            RenewalOutcome::Renewed(_) => {}
            other => panic!("authority service renewal failed: {other:?}"),
        }
    }

    async fn operate(
        &self,
        batch: Option<MutationBatch>,
    ) -> Result<WriterOperationOutcome, WriterOperationError> {
        self.renew_authority().await;
        self.writer
            .lifecycle
            .operate_write(self.assignment(), batch)
            .await
    }

    async fn root_install_owner_takeover(
        &mut self,
        owner_epoch: u64,
    ) -> (WriterGrant, InstalledOwner) {
        let view = ControlReader::new(
            self.writer
                .cluster
                .endpoints(&self.writer.cluster.pki.observer),
        )
        .view()
        .await
        .expect("independent control view");
        let managed = view
            .managed()
            .iter()
            .find(|managed| managed.index_id() == index_id())
            .expect("managed index");
        let assignment_rev = managed
            .shards()
            .iter()
            .find(|entry| entry.shard() == self.shard())
            .and_then(|entry| entry.writer())
            .map(|writer| writer.assignment_revision())
            .expect("writer assignment revision");
        let recovery_generation = recovery(1);
        let owner_epoch_value = epoch(owner_epoch);
        let grant_id = GrantId::from_parts(recovery_generation, owner_epoch_value);
        let allocation = crate::catalog::codec::GrantAllocation::allocated(
            self.shard(),
            1,
            owner_epoch,
            crate::catalog::codec::GrantRecord {
                grant_id: *grant_id.as_bytes(),
                node: node().get(),
                incarnation: incarnation().get(),
                assignment_revision: assignment_rev.get(),
                schema_version: managed.schema_version().get(),
                schema_sha: *managed.schema_sha(),
                routing_shard_count: managed.routing().shard_count(),
                routing_hash_tag: managed.routing().hash_tag(),
                routing_version: managed.routing().routing_version(),
            },
        )
        .encode()
        .expect("canonical successor grant");
        self.writer
            .root_put_etcd(&grant_key(self.shard()), &allocation)
            .await;
        let grant = WriterGrant::new(
            self.shard(),
            recovery_generation,
            owner_epoch_value,
            grant_id,
            node(),
            incarnation(),
            assignment_rev,
            managed.schema_version(),
            *managed.schema_sha(),
            managed.routing(),
        )
        .expect("successor grant");
        let owner = InstalledOwner::new(
            node(),
            incarnation(),
            owner_epoch_value,
            grant_id,
            recovery_generation,
        )
        .expect("successor owner");
        let current = self.pointer();
        let successor = match current
            .install_owner(current.revision(), self.shard(), recovery_generation, owner)
            .expect("install successor owner")
        {
            Transition::Changed(pointer) => pointer,
            Transition::Unchanged => current,
        };
        let response = self.writer.fixture.root_put(
            &self.pointer_path(),
            &successor.encode().expect("successor pointer bytes"),
        );
        assert_eq!(response.status, 200, "root successor owner install");
        (grant, owner)
    }

    async fn root_recover_and_install(&self, source: u64) -> WriterGrant {
        let operation = RecoveryOperationId::from_source(recovery(source)).expect("recovery op");
        let principal = Principal::new(
            "publication-authority".to_owned(),
            ServiceRole::PublicationAuthority,
        );
        let authorization = RecoveryAuthorization::issue(&principal).expect("recovery authority");
        let recovery_workspace = temp_workspace("f2-recovery-verify");
        std::fs::create_dir_all(&recovery_workspace).unwrap();
        let verifier = PublicationVerifier::new(&recovery_workspace);
        let mut coordinator = self.service.coordinator_for_test().lock().await;
        assert_eq!(
            coordinator
                .recover_generation(
                    &authorization,
                    self.shard(),
                    operation,
                    &verifier,
                    Arc::clone(&self.authority_store),
                )
                .await
                .expect("real recovery barrier"),
            RecoveryOutcome::Reopened
        );
        let grant = coordinator
            .allocate_writer_grant(self.shard(), self.authority_store.as_ref())
            .await
            .expect("successor grant");
        coordinator
            .install_owner(
                self.shard(),
                grant.grant_id(),
                self.authority_store.as_ref(),
            )
            .await
            .expect("successor owner install");
        drop(coordinator);
        let _ = std::fs::remove_dir_all(&recovery_workspace);
        grant
    }

    async fn open_reader(
        &self,
        workspace: &Path,
        pointer: &PublicationPointer,
    ) -> ExternalGenerationReader<S3ObjectStore> {
        let committed = pointer.committed().expect("committed descriptor");
        std::fs::create_dir_all(workspace).unwrap();
        ExternalGenerationReader::open_exact(
            Arc::new(self.writer.fixture.reader_store(0)),
            RemoteConfig::new(canonical_data_prefix(self.shard()).unwrap(), workspace)
                .with_transfer(
                    RemoteTransferConfig::default()
                        .with_max_total_http_requests(4)
                        .with_max_concurrent_ranges(2),
                ),
            text_schema(),
            AnalyzerRegistry::builtin(),
            IndexLimits::default(),
            RemoteGeneration::new(committed.generation().get(), committed.manifest()).unwrap(),
        )
        .await
        .expect("independent fresh reader")
    }

    async fn shutdown_authority_server(&mut self) -> Result<(), String> {
        self.server_shutdown.cancel();
        let Some(mut task) = self.server_task.take() else {
            return Ok(());
        };
        match tokio::time::timeout(Duration::from_secs(10), &mut task).await {
            Ok(Ok(Ok(()))) => Ok(()),
            Ok(Ok(Err(error))) => Err(format!("F2 authority server shutdown failed: {error:?}")),
            Ok(Err(error)) => Err(format!("F2 authority server task join failed: {error:?}")),
            Err(_) => {
                task.abort();
                match tokio::time::timeout(Duration::from_secs(10), task).await {
                    Ok(Err(error)) if error.is_cancelled() => Ok(()),
                    Ok(other) => Err(format!("F2 authority server abort/reap failed: {other:?}")),
                    Err(_) => Err("F2 authority server did not terminate after abort".to_owned()),
                }
            }
        }
    }

    async fn finish(mut self) {
        let assignment = self.assignment();
        let _ = self.writer.lifecycle.cancel(assignment);
        if self.writer.lifecycle.owner().snapshot().records != 0 {
            let _ = self.writer.lifecycle.retry_cleanup(assignment);
        }
        let wait_result = self.writer.wait_records_gone_result().await;
        let owner = self.writer.lifecycle.owner().snapshot();
        if let Err(error) = &wait_result {
            // Preserve the first owner-wait diagnostic before any fixture
            // teardown that could itself fail or mask it.
            eprintln!("F2 fixture owner-wait failure before teardown: {error}");
        }
        let server_result = self.shutdown_authority_server().await;
        if let Err(error) = &server_result {
            eprintln!("F2 fixture authority teardown failure: {error}");
        }
        let _ = std::fs::remove_dir_all(&self.authority_workspace);
        self.writer.finish().await;
        if let Err(error) = wait_result {
            panic!("{error}");
        }
        assert_eq!(
            owner.records, 0,
            "F2 fixture writer records must be released: {owner:?}"
        );
        assert_eq!(
            owner.held.materialization_slots(),
            0,
            "F2 fixture materialization charge must be released: {owner:?}"
        );
        assert!(
            !owner.cleanup_pending,
            "F2 fixture pending cleanup must be clear: {owner:?}"
        );
        if let Err(error) = server_result {
            panic!("{error}");
        }
    }
}

async fn wait_writer_assignment(
    coord: &mut Coordinator,
    cluster: &ClusterFixture,
    agent: &mut NodeAgent,
    shard: LogicalShardId,
) -> Assignment {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(90);
    loop {
        agent.tick().await.expect("node renewal");
        let _ = coord.tick().await;
        let mut reader = ControlReader::new(cluster.endpoints(&cluster.pki.observer));
        if let Ok(view) = reader.view().await
            && let Some(writer) = writer_assignment(&view, shard)
        {
            return writer;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "writer assignment was not observed"
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

fn writer_assignment(view: &ControlView, shard: LogicalShardId) -> Option<Assignment> {
    view.managed()
        .iter()
        .find(|index| index.index_id() == shard.index())?
        .shards()
        .iter()
        .find(|entry| entry.shard() == shard)?
        .writer()
}

fn assert_no_remote_mutation(rig: &RealWriterRig, keys_before: &[String], pointer_bytes: &[u8]) {
    assert_eq!(rig.store.puts(), 0, "no candidate or data PUT");
    assert_eq!(rig.store.deletes(), 0, "no remote delete");
    assert_eq!(
        rig.fixture.list_keys(),
        keys_before,
        "object listing is byte-identical (no upload or deletion)"
    );
    assert_eq!(
        rig.fixture.root_get(&rig.pointer_path()).body,
        pointer_bytes,
        "authority pointer bytes are unchanged"
    );
}

// ---------------------------------------------------------------------------
// R1 — enrolled Empty allocation/install, cold open and healthy reconcile.
// ---------------------------------------------------------------------------

#[tokio::test]
#[ignore = "requires owned three-member etcd and pinned RustFS; run tests/distributed/run-publication.sh"]
async fn writer_real_r01_empty_install_cold_open_and_healthy_reconcile() {
    let rig = RealWriterRig::start("d05f-r01").await;
    let assignment = rig.assignment();
    let pointer_path = rig.pointer_path();
    let pointer = rig.fixture.root_get(&pointer_path);
    assert_eq!(pointer.status, 200, "installed QPUB exists");
    let pointer_bytes = pointer.body.clone();
    let pointer_etag = rig.fixture.root_etag(&pointer_path).expect("QPUB ETag");
    let grant_before = rig.etcd_record(&grant_key(rig.shard())).await;
    let gate_before = rig.etcd_record(&recovery_key(rig.shard())).await;
    let keys_before = rig.fixture.list_keys();
    assert_eq!(
        rig.pointer().owner(),
        Some(
            InstalledOwner::new(
                node(),
                incarnation(),
                epoch(1),
                GrantId::from_parts(recovery(1), epoch(1)),
                recovery(1),
            )
            .unwrap()
        )
    );

    rig.store.reset();
    assert_eq!(
        rig.reconcile(assignment).await.expect("cold Empty open"),
        WriterObservation::Empty
    );
    assert_eq!(rig.lifecycle.core_opens(), 1);
    assert_eq!(rig.store.puts(), 0);
    assert_eq!(rig.store.deletes(), 0);
    assert_eq!(workspace_entries(&rig.workspace), 1);

    // Remember the cold open's two QPUB reads, then prove each healthy
    // reconcile performs exactly one bounded QPUB GET and no Core work.
    let qpub_after_open = rig.lifecycle.qpub_reads();
    let opens = rig.lifecycle.core_opens();
    let records = rig.lifecycle.owner().snapshot().records;
    rig.store.reset();
    for _ in 0..5 {
        assert_eq!(
            rig.reconcile(assignment).await.expect("healthy reconcile"),
            WriterObservation::Empty
        );
    }
    assert_eq!(rig.lifecycle.core_opens(), opens, "no Core reopen");
    assert_eq!(rig.lifecycle.qpub_reads(), qpub_after_open + 5);
    assert_eq!(rig.store.qpub_gets(), 5, "one QPUB GET per reconcile");
    assert_eq!(rig.store.data_gets(), 0, "no data transfer");
    assert_eq!(rig.store.puts(), 0);
    assert_eq!(rig.lifecycle.owner().snapshot().records, records);
    assert_eq!(workspace_entries(&rig.workspace), 1);

    let guard = rig
        .lifecycle
        .begin_new_work(assignment)
        .await
        .expect("new-work gate");
    assert!(guard.is_empty());
    guard
        .with_writer(|writer| {
            assert_eq!(writer.confirmed_base(), &RemoteBaseGeneration::Empty);
        })
        .expect("Core writer access");
    drop(guard);

    assert_eq!(
        rig.fixture.root_get(&pointer_path).body,
        pointer_bytes,
        "installed pointer bytes unchanged"
    );
    assert_eq!(
        rig.fixture.root_etag(&pointer_path),
        Some(pointer_etag),
        "installed pointer ETag unchanged"
    );
    assert_eq!(rig.etcd_record(&grant_key(rig.shard())).await, grant_before);
    assert_eq!(
        rig.etcd_record(&recovery_key(rig.shard())).await,
        gate_before
    );
    assert_no_remote_mutation(&rig, &keys_before, &pointer_bytes);

    rig.lifecycle.cancel(assignment).unwrap();
    rig.wait_records_gone().await;
    assert_eq!(workspace_entries(&rig.workspace), 0);
    assert_eq!(
        rig.lifecycle.status(assignment).observation,
        WriterObservation::Released
    );
    assert_no_remote_mutation(&rig, &keys_before, &pointer_bytes);
    rig.finish().await;
}

// ---------------------------------------------------------------------------
// R2 — committed cold open restores documents and mutation state.
// ---------------------------------------------------------------------------

#[tokio::test]
#[ignore = "requires owned three-member etcd and pinned RustFS; run tests/distributed/run-publication.sh"]
async fn writer_real_r02_committed_open_restores_documents_and_mutation_state() {
    let mut rig = RealWriterRig::start("d05f-r02").await;
    let assignment = rig.assignment();
    let prepared = rig
        .prepare(
            RemoteBaseGeneration::Empty,
            "a",
            "alpha",
            Some("idem-d05f-real-r02"),
        )
        .await;
    rig.publish(&prepared, 0xa1).await;
    let pointer = rig.pointer();
    assert_eq!(pointer.committed().unwrap().generation().get(), 1);
    assert_eq!(
        pointer.committed().unwrap().manifest(),
        prepared.candidate().manifest()
    );
    let pointer_path = rig.pointer_path();
    let pointer_bytes = rig.fixture.root_get(&pointer_path).body;
    let pointer_etag = rig.fixture.root_etag(&pointer_path);
    let grant_before = rig.etcd_record(&grant_key(rig.shard())).await;
    let gate_before = rig.etcd_record(&recovery_key(rig.shard())).await;
    let keys_before = rig.fixture.list_keys();

    rig.store.reset();
    assert_eq!(
        rig.reconcile(assignment)
            .await
            .expect("cold committed open"),
        WriterObservation::Ready
    );
    assert_eq!(rig.lifecycle.core_opens(), 1);
    assert!(rig.store.data_gets() > 0, "committed base hydrated");
    assert_eq!(rig.store.puts(), 0, "no D05-F publication");
    assert_eq!(rig.store.deletes(), 0);
    let guard = rig
        .lifecycle
        .begin_new_work(assignment)
        .await
        .expect("new-work gate");
    assert_eq!(
        guard.target().generation().map(|value| value.get()),
        Some(1)
    );
    let expected_remote = RemoteGeneration::new(
        prepared.candidate().generation(),
        prepared.candidate().manifest(),
    )
    .unwrap();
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
            let request = MutationRequest::insert(document("r", "replay"))
                .with_idempotency_key(IdempotencyKey::new("idem-d05f-real-r02").unwrap());
            let replay = writer.apply(request).expect("idempotent replay");
            assert!(replay.replayed, "restored mutation state recognized replay");
            assert_eq!(
                query(&writer.reader().unwrap(), "alpha"),
                vec!["a".to_owned()]
            );
        })
        .expect("writer state inspection");
    drop(guard);

    // Independent fresh reader over the read-only scoped credentials.
    let reader_workspace = temp_workspace("r02-reader");
    std::fs::create_dir_all(&reader_workspace).unwrap();
    let reader_store = Arc::new(rig.fixture.reader_store(0));
    let reader = ExternalGenerationReader::open_exact(
        reader_store,
        RemoteConfig::new(
            canonical_data_prefix(rig.shard()).unwrap(),
            &reader_workspace,
        )
        .with_transfer(
            RemoteTransferConfig::default()
                .with_max_total_http_requests(4)
                .with_max_concurrent_ranges(2),
        ),
        rig.schema.clone(),
        AnalyzerRegistry::builtin(),
        IndexLimits::default(),
        RemoteGeneration::new(
            prepared.candidate().generation(),
            prepared.candidate().manifest(),
        )
        .unwrap(),
    )
    .await
    .expect("independent fresh reader");
    assert_eq!(query(&reader.snapshot(), "alpha"), vec!["a".to_owned()]);
    drop(reader);
    let _ = std::fs::remove_dir_all(&reader_workspace);

    assert_eq!(rig.fixture.root_get(&pointer_path).body, pointer_bytes);
    assert_eq!(rig.fixture.root_etag(&pointer_path), pointer_etag);
    assert_eq!(rig.etcd_record(&grant_key(rig.shard())).await, grant_before);
    assert_eq!(
        rig.etcd_record(&recovery_key(rig.shard())).await,
        gate_before
    );
    assert_no_remote_mutation(&rig, &keys_before, &pointer_bytes);

    rig.lifecycle.cancel(assignment).unwrap();
    rig.wait_records_gone().await;
    assert_eq!(workspace_entries(&rig.workspace), 0);
    rig.finish().await;
}

// ---------------------------------------------------------------------------
// R3 — denied allocation/install and grant-only/installation-only refusals.
// ---------------------------------------------------------------------------

#[tokio::test]
#[ignore = "requires owned three-member etcd and pinned RustFS; run tests/distributed/run-publication.sh"]
async fn writer_real_r03_denied_allocation_install_and_single_evidence_refusals() {
    // Rig A: grant-only refusal, paired valid install, exact replay control,
    // then revoked allocation replay and revoked installation.
    let mut rig = RealWriterRig::start_uninstalled("d05f-r03a").await;
    let assignment = rig.assignment();
    let pointer_path = rig.pointer_path();
    let keys_before = rig.fixture.list_keys();
    let grant = rig.allocate().await.expect("valid allocation");
    let grant_record = rig.etcd_record(&grant_key(rig.shard())).await;
    let gate_record = rig.etcd_record(&recovery_key(rig.shard())).await;
    let pointer_bytes = rig.fixture.root_get(&pointer_path).body;
    let pointer_etag = rig.fixture.root_etag(&pointer_path);

    // Grant-only: latest grant exists but no owner is installed on QPUB.
    rig.store.reset();
    assert_eq!(
        rig.reconcile(assignment).await.unwrap_err(),
        WriterError::OwnerMismatch
    );
    assert_eq!(rig.lifecycle.core_opens(), 0);
    assert_eq!(workspace_entries(&rig.workspace), 0);
    assert_no_remote_mutation(&rig, &keys_before, &pointer_bytes);
    assert_eq!(rig.fixture.root_etag(&pointer_path), pointer_etag);
    assert_eq!(rig.etcd_record(&grant_key(rig.shard())).await, grant_record);
    assert_eq!(
        rig.etcd_record(&recovery_key(rig.shard())).await,
        gate_record
    );

    // Paired valid install control.
    rig.install(grant.grant_id()).await.expect("valid install");
    rig.store.reset();
    assert_eq!(
        rig.reconcile(assignment).await.expect("installed valid"),
        WriterObservation::Empty
    );
    assert_eq!(rig.lifecycle.core_opens(), 1);

    // Exact grant replay with unchanged bytes/version and no pointer CAS.
    let replay_pointer_bytes = rig.fixture.root_get(&pointer_path).body;
    let replay_pointer_etag = rig.fixture.root_etag(&pointer_path);
    let replay_grant_record = rig.etcd_record(&grant_key(rig.shard())).await;
    let replay_gate_record = rig.etcd_record(&recovery_key(rig.shard())).await;
    let replay_keys = rig.fixture.list_keys();
    let replayed = rig.allocate().await.expect("exact grant replay");
    assert_eq!(replayed, grant);
    assert_eq!(
        rig.etcd_record(&grant_key(rig.shard())).await,
        replay_grant_record,
        "grant bytes/version unchanged on replay"
    );
    assert_eq!(
        rig.fixture.root_get(&pointer_path).body,
        replay_pointer_bytes
    );
    assert_eq!(rig.fixture.root_etag(&pointer_path), replay_pointer_etag);
    assert_eq!(
        rig.etcd_record(&recovery_key(rig.shard())).await,
        replay_gate_record
    );
    assert_eq!(rig.fixture.list_keys(), replay_keys);

    // Revoke enrolment: denied allocation replay and denied installation each
    // refuse with no QPUB, grant, gate, object-listing or Core-open effect.
    rig.renew().await;
    assert_eq!(
        rig.coord
            .revoke_node(node(), incarnation())
            .await
            .expect("revoke"),
        ChangeOutcome::Changed
    );
    let denied_pointer_bytes = rig.fixture.root_get(&pointer_path).body;
    let denied_pointer_etag = rig.fixture.root_etag(&pointer_path);
    let denied_grant = rig.etcd_record(&grant_key(rig.shard())).await;
    let denied_gate = rig.etcd_record(&recovery_key(rig.shard())).await;
    let denied_keys = rig.fixture.list_keys();
    let denied_opens = rig.lifecycle.core_opens();
    rig.store.reset();
    assert_eq!(
        rig.coord
            .allocate_writer_grant(rig.shard(), &rig.fixture.authority_store(0))
            .await
            .unwrap_err(),
        ControlError::Revoked,
        "allocated grant cannot replay after revocation"
    );
    assert_eq!(
        rig.install(grant.grant_id()).await.unwrap_err(),
        ControlError::Revoked,
        "installation cannot confirm after revocation"
    );
    assert_eq!(rig.lifecycle.core_opens(), denied_opens);
    assert_eq!(rig.store.puts(), 0);
    assert_eq!(rig.store.deletes(), 0);
    assert_eq!(
        rig.fixture.root_get(&pointer_path).body,
        denied_pointer_bytes
    );
    assert_eq!(rig.fixture.root_etag(&pointer_path), denied_pointer_etag);
    assert_eq!(rig.etcd_record(&grant_key(rig.shard())).await, denied_grant);
    assert_eq!(
        rig.etcd_record(&recovery_key(rig.shard())).await,
        denied_gate
    );
    assert_eq!(rig.fixture.list_keys(), denied_keys);

    // Node reconciliation observes the canonical pinned denial as terminal
    // enrolment loss and retires the active exact writer before any explicit
    // fixture cleanup.
    let retirement_opens = rig.lifecycle.core_opens();
    rig.store.reset();
    assert_eq!(
        rig.reconcile(assignment).await.unwrap_err(),
        WriterError::EnrollmentUnavailable
    );
    assert_eq!(rig.lifecycle.core_opens(), retirement_opens);
    assert_eq!(rig.store.puts(), 0);
    assert_eq!(rig.store.deletes(), 0);
    rig.wait_records_gone().await;
    assert_eq!(rig.lifecycle.owner().snapshot().held.writer_slots(), 0);
    assert!(!rig.lifecycle.owner().snapshot().cleanup_pending);
    assert_eq!(workspace_entries(&rig.workspace), 0);
    assert_eq!(
        rig.lifecycle.status(assignment).observation,
        WriterObservation::Released
    );
    assert_eq!(
        rig.fixture.root_get(&pointer_path).body,
        denied_pointer_bytes
    );
    assert_eq!(rig.fixture.root_etag(&pointer_path), denied_pointer_etag);
    assert_eq!(rig.etcd_record(&grant_key(rig.shard())).await, denied_grant);
    assert_eq!(
        rig.etcd_record(&recovery_key(rig.shard())).await,
        denied_gate
    );
    assert_eq!(rig.fixture.list_keys(), denied_keys);
    rig.finish().await;

    // Rig B: installation-only refusal (QPUB owner present, no durable grant),
    // then paired valid allocation/unchanged installation and healthy open.
    let mut rig = RealWriterRig::start_uninstalled("d05f-r03b").await;
    let assignment = rig.assignment();
    let pointer_path = rig.pointer_path();
    let installed_owner = InstalledOwner::new(
        node(),
        incarnation(),
        epoch(1),
        GrantId::from_parts(recovery(1), epoch(1)),
        recovery(1),
    )
    .unwrap();
    let pointer = match PublicationPointer::initial(rig.shard())
        .install_owner(revision(1), rig.shard(), recovery(1), installed_owner)
        .unwrap()
    {
        Transition::Changed(pointer) => pointer,
        Transition::Unchanged => panic!("owner install must change initial pointer"),
    };
    rig.put_pointer(&pointer);
    let pointer_bytes = rig.fixture.root_get(&pointer_path).body;
    let pointer_etag = rig.fixture.root_etag(&pointer_path);
    let keys_before = rig.fixture.list_keys();
    let empty_grant = rig.etcd_record(&grant_key(rig.shard())).await;
    let gate_before = rig.etcd_record(&recovery_key(rig.shard())).await;
    rig.store.reset();
    assert!(matches!(
        rig.reconcile(assignment).await.unwrap_err(),
        WriterError::GrantUnavailable | WriterError::Proof(_)
    ));
    assert_eq!(rig.lifecycle.core_opens(), 0);
    assert_eq!(workspace_entries(&rig.workspace), 0);
    assert_no_remote_mutation(&rig, &keys_before, &pointer_bytes);
    assert_eq!(rig.fixture.root_etag(&pointer_path), pointer_etag);
    assert_eq!(rig.etcd_record(&grant_key(rig.shard())).await, empty_grant);
    assert_eq!(
        rig.etcd_record(&recovery_key(rig.shard())).await,
        gate_before
    );

    // A paired valid control supplies the exact canonical allocation record
    // matching the installed owner (fixture setup through root etcd, since the
    // authority cannot allocate an epoch behind an already installed owner).
    let read_view = ControlReader::new(rig.cluster.endpoints(&rig.cluster.pki.observer))
        .view()
        .await
        .expect("independent control view");
    let managed = read_view
        .managed()
        .iter()
        .find(|managed| managed.index_id() == index_id())
        .expect("managed index");
    let allocation = crate::catalog::codec::GrantAllocation::allocated(
        rig.shard(),
        1,
        1,
        crate::catalog::codec::GrantRecord {
            grant_id: *installed_owner.grant_id().as_bytes(),
            node: node().get(),
            incarnation: incarnation().get(),
            assignment_revision: assignment.assignment_revision().get(),
            schema_version: managed.schema_version().get(),
            schema_sha: *managed.schema_sha(),
            routing_shard_count: managed.routing().shard_count(),
            routing_hash_tag: managed.routing().hash_tag(),
            routing_version: managed.routing().routing_version(),
        },
    )
    .encode()
    .unwrap();
    rig.root_put_etcd(&grant_key(rig.shard()), &allocation)
        .await;
    rig.store.reset();
    assert_eq!(
        rig.reconcile(assignment)
            .await
            .expect("valid paired control"),
        WriterObservation::Empty
    );
    assert_eq!(rig.lifecycle.core_opens(), 1);
    rig.install(installed_owner.grant_id())
        .await
        .expect("unchanged install replay");
    assert_eq!(
        rig.fixture.root_get(&pointer_path).body,
        pointer_bytes,
        "unchanged install replay submits no second CAS"
    );
    rig.lifecycle.cancel(assignment).unwrap();
    rig.wait_records_gone().await;

    // Denied install after revocation, on this still-live leader session.
    rig.renew().await;
    assert_eq!(
        rig.coord
            .revoke_node(node(), incarnation())
            .await
            .expect("revoke"),
        ChangeOutcome::Changed
    );
    rig.store.reset();
    let denied_pointer = rig.fixture.root_get(&pointer_path).body;
    let denied_etag = rig.fixture.root_etag(&pointer_path);
    let denied_grant = rig.etcd_record(&grant_key(rig.shard())).await;
    let denied_gate = rig.etcd_record(&recovery_key(rig.shard())).await;
    let denied_keys = rig.fixture.list_keys();
    assert_eq!(
        rig.coord
            .install_owner(
                rig.shard(),
                installed_owner.grant_id(),
                &rig.fixture.authority_store(0)
            )
            .await
            .unwrap_err(),
        ControlError::Revoked,
        "installation cannot confirm after revocation"
    );
    assert_eq!(rig.store.puts(), 0);
    assert_eq!(rig.store.deletes(), 0);
    assert_eq!(rig.fixture.root_get(&pointer_path).body, denied_pointer);
    assert_eq!(rig.fixture.root_etag(&pointer_path), denied_etag);
    assert_eq!(rig.etcd_record(&grant_key(rig.shard())).await, denied_grant);
    assert_eq!(
        rig.etcd_record(&recovery_key(rig.shard())).await,
        denied_gate
    );
    assert_eq!(rig.fixture.list_keys(), denied_keys);
    rig.finish().await;
}

// ---------------------------------------------------------------------------
// R4 — parked real GET with changed recovery gate cleans without ready.
// ---------------------------------------------------------------------------

#[tokio::test]
#[ignore = "requires owned three-member etcd and pinned RustFS; run tests/distributed/run-publication.sh"]
async fn writer_real_r04_parked_get_gate_change_discards_and_cleans() {
    let mut rig = RealWriterRig::start("d05f-r04").await;
    let assignment = rig.assignment();
    let prepared = rig
        .prepare(RemoteBaseGeneration::Empty, "a", "alpha", None)
        .await;
    rig.publish(&prepared, 0xa1).await;
    let pointer_path = rig.pointer_path();
    let pointer_bytes = rig.fixture.root_get(&pointer_path).body;
    let pointer_etag = rig.fixture.root_etag(&pointer_path);
    let grant_before = rig.etcd_record(&grant_key(rig.shard())).await;
    let keys_before = rig.fixture.list_keys();
    rig.store.reset();
    let (arrived, release) = rig.store.arm_pause();
    let lifecycle = Arc::clone(&rig.lifecycle);
    let reconcile = lifecycle.reconcile(assignment);
    let store = Arc::clone(&rig.store);
    let shard = rig.shard();
    let mut raw = rig.cluster.raw_client(&rig.cluster.pki.root).await;
    let (result, ()) = tokio::join!(reconcile, async move {
        arrived
            .await
            .expect("completed real scoped data GET response parked");
        assert!(
            store.successful_provider_gets() >= 1,
            "provider GET completed before the race barrier"
        );
        assert!(store.data_gets() >= 1);
        // Change the recovery gate in real etcd while the completed response is
        // parked before Core receives it. A canonical FENCING barrier closes
        // ordinary admission.
        let operation = RecoveryOperationId::from_source(recovery(1)).unwrap();
        let fencing = RecoveryControl::operational(shard, PHASE_FENCING, *operation.as_bytes())
            .unwrap()
            .encode()
            .unwrap();
        raw.try_put(&recovery_key(shard), &fencing)
            .await
            .expect("root FENCING gate write");
        release.send(()).expect("release parked real GET");
    });
    assert_eq!(result.unwrap_err(), WriterError::Recovering);
    assert_eq!(rig.lifecycle.core_opens(), 1);
    assert!(rig.store.successful_provider_gets() >= 1);
    assert!(rig.store.data_gets() >= 1);
    assert_eq!(rig.store.puts(), 0);
    assert_eq!(rig.store.deletes(), 0);
    assert_ne!(
        rig.lifecycle.status(assignment).observation,
        WriterObservation::Ready
    );
    assert_ne!(
        rig.lifecycle.status(assignment).observation,
        WriterObservation::Empty
    );
    assert!(rig.lifecycle.begin_new_work(assignment).await.is_err());
    rig.wait_records_gone().await;
    assert_eq!(rig.lifecycle.owner().snapshot().held.writer_slots(), 0);
    assert!(!rig.lifecycle.owner().snapshot().cleanup_pending);
    assert_eq!(workspace_entries(&rig.workspace), 0);
    assert_no_remote_mutation(&rig, &keys_before, &pointer_bytes);
    assert_eq!(rig.fixture.root_etag(&pointer_path), pointer_etag);
    assert_eq!(rig.etcd_record(&grant_key(rig.shard())).await, grant_before);
    rig.finish().await;
}

// ---------------------------------------------------------------------------
// R5 — response-boundary cancellation retains charge until verified cleanup.
// ---------------------------------------------------------------------------

#[tokio::test]
#[ignore = "requires owned three-member etcd and pinned RustFS; run tests/distributed/run-publication.sh"]
async fn writer_real_r05_response_boundary_cancel_retains_charge_until_cleanup() {
    let mut rig = RealWriterRig::start("d05f-r05").await;
    let assignment = rig.assignment();
    let prepared = rig
        .prepare(RemoteBaseGeneration::Empty, "a", "alpha", None)
        .await;
    rig.publish(&prepared, 0xa1).await;
    let pointer_path = rig.pointer_path();
    let pointer_bytes = rig.fixture.root_get(&pointer_path).body;
    let pointer_etag = rig.fixture.root_etag(&pointer_path);
    let grant_before = rig.etcd_record(&grant_key(rig.shard())).await;
    let gate_before = rig.etcd_record(&recovery_key(rig.shard())).await;
    let keys_before = rig.fixture.list_keys();
    rig.store.reset();
    let (arrived, release) = rig.store.arm_pause();
    let worker_lifecycle = Arc::clone(&rig.lifecycle);
    let reconcile = async move { worker_lifecycle.reconcile(assignment).await };
    let lifecycle = Arc::clone(&rig.lifecycle);
    let store = Arc::clone(&rig.store);
    let owner = Arc::clone(rig.lifecycle.owner());
    let workspace = rig.workspace.clone();
    let (result, ()) = tokio::join!(reconcile, async move {
        arrived
            .await
            .expect("completed provider response parked before forwarding");
        assert!(store.successful_provider_gets() >= 1);
        assert!(store.data_gets() >= 1);
        let operations = owner.assignment_operations(assignment);
        assert_eq!(operations.len(), 1, "exact opening record retained");
        let operation = operations[0];
        let opening = owner.operation(operation).expect("opening B2 record");
        assert_eq!(opening.phase, super::Phase::Opening);
        assert!(opening.charged());
        assert_eq!(owner.snapshot().held.writer_slots(), 1);
        assert_eq!(workspace_entries(&workspace), 1);
        assert_ne!(
            lifecycle.status(assignment).observation,
            WriterObservation::Ready
        );
        assert_ne!(
            lifecycle.status(assignment).observation,
            WriterObservation::Empty
        );
        lifecycle.cancel(assignment).unwrap();
        let retiring = owner
            .operation(operation)
            .expect("retiring B2 record retains charge");
        assert_eq!(retiring.phase, super::Phase::Retiring);
        assert_eq!(owner.snapshot().held.writer_slots(), 1);
        assert_eq!(workspace_entries(&workspace), 1);
        release
            .send(())
            .expect("release completed provider response");
    });
    assert!(matches!(
        result,
        Err(WriterError::Cancelled | WriterError::Unavailable | WriterError::OpenFailed)
    ));
    assert_eq!(rig.lifecycle.core_opens(), 1);
    assert_eq!(rig.store.puts(), 0);
    assert_eq!(rig.store.deletes(), 0);
    assert_ne!(
        rig.lifecycle.status(assignment).observation,
        WriterObservation::Ready
    );
    assert_ne!(
        rig.lifecycle.status(assignment).observation,
        WriterObservation::Empty
    );
    assert!(rig.lifecycle.begin_new_work(assignment).await.is_err());
    rig.wait_records_gone().await;
    assert_eq!(rig.lifecycle.owner().snapshot().held.writer_slots(), 0);
    assert!(!rig.lifecycle.owner().snapshot().cleanup_pending);
    assert_eq!(workspace_entries(&rig.workspace), 0);
    assert_eq!(
        rig.lifecycle.status(assignment).observation,
        WriterObservation::Released
    );
    assert_no_remote_mutation(&rig, &keys_before, &pointer_bytes);
    assert_eq!(rig.fixture.root_etag(&pointer_path), pointer_etag);
    assert_eq!(rig.etcd_record(&grant_key(rig.shard())).await, grant_before);
    assert_eq!(
        rig.etcd_record(&recovery_key(rig.shard())).await,
        gate_before
    );
    rig.finish().await;
}

// ---------------------------------------------------------------------------
// R6 — post-open stale grant after real D04 recovery rejects and cleans.
// ---------------------------------------------------------------------------

#[tokio::test]
#[ignore = "requires owned three-member etcd and pinned RustFS; run tests/distributed/run-publication.sh"]
async fn writer_real_r06_post_open_stale_grant_recovery_rejects_and_cleans() {
    let mut rig = RealWriterRig::start("d05f-r06").await;
    let assignment = rig.assignment();
    let prepared = rig
        .prepare(
            RemoteBaseGeneration::Empty,
            "a",
            "alpha",
            Some("idem-d05f-real-r06"),
        )
        .await;
    rig.publish(&prepared, 0xa1).await;
    let pointer_path = rig.pointer_path();
    let old_committed = rig.pointer().committed();
    assert!(old_committed.is_some());
    rig.store.reset();
    let (arrived, release) = rig.lifecycle.arm_post_open_pause();
    let worker_lifecycle = Arc::clone(&rig.lifecycle);
    let reconcile = async move { worker_lifecycle.reconcile(assignment).await };
    let store = Arc::clone(&rig.store);
    let owner = Arc::clone(rig.lifecycle.owner());
    let workspace = rig.workspace.clone();
    let (result, recovery_state) = tokio::join!(reconcile, async {
        arrived.await.expect("post-open barrier after hydration");
        assert!(store.successful_provider_gets() >= 1);
        assert!(store.data_gets() >= 1);
        assert_eq!(owner.snapshot().held.writer_slots(), 1);
        assert_eq!(workspace_entries(&workspace), 1);
        let grant = rig.recover_generation_and_install(1).await;
        let operation = RecoveryOperationId::from_source(recovery(1)).unwrap();
        let pointer = rig.pointer();
        assert_eq!(pointer.state(), PointerState::Normal);
        assert_eq!(pointer.recovery_generation(), recovery(2));
        assert_eq!(pointer.recovery_operation(), Some(operation));
        assert_eq!(
            pointer.owner().map(|owner| owner.grant_id()),
            Some(grant.grant_id())
        );
        assert_eq!(pointer.committed(), old_committed);
        let pointer_bytes = rig.fixture.root_get(&pointer_path).body;
        let pointer_etag = rig.fixture.root_etag(&pointer_path);
        let grant_record = rig.etcd_record(&grant_key(rig.shard())).await;
        let gate_record = rig.etcd_record(&recovery_key(rig.shard())).await;
        let gate = RecoveryControl::decode(&gate_record.value).expect("canonical gate");
        assert_eq!(gate.phase, PHASE_NORMAL);
        assert_eq!(gate.effective_generation, 2);
        assert_eq!(gate.operation(), Some(*operation.as_bytes()));
        let keys = rig.fixture.list_keys();
        release.send(()).expect("release post-open barrier");
        (
            grant,
            pointer_bytes,
            pointer_etag,
            grant_record,
            gate_record,
            keys,
        )
    });
    assert_eq!(result.unwrap_err(), WriterError::StaleCompletion);
    let (new_grant, pointer_bytes, pointer_etag, grant_record, gate_record, keys) = recovery_state;
    assert_eq!(rig.lifecycle.core_opens(), 1);
    assert_eq!(rig.store.puts(), 0);
    assert_eq!(rig.store.deletes(), 0);
    assert_ne!(
        rig.lifecycle.status(assignment).observation,
        WriterObservation::Ready
    );
    assert_ne!(
        rig.lifecycle.status(assignment).observation,
        WriterObservation::Empty
    );
    assert!(rig.lifecycle.begin_new_work(assignment).await.is_err());
    rig.wait_records_gone().await;
    assert_eq!(rig.lifecycle.owner().snapshot().held.writer_slots(), 0);
    assert!(!rig.lifecycle.owner().snapshot().cleanup_pending);
    assert_eq!(workspace_entries(&rig.workspace), 0);
    assert_eq!(rig.fixture.root_get(&pointer_path).body, pointer_bytes);
    assert_eq!(rig.fixture.root_etag(&pointer_path), pointer_etag);
    assert_eq!(rig.etcd_record(&grant_key(rig.shard())).await, grant_record);
    assert_eq!(
        rig.etcd_record(&recovery_key(rig.shard())).await,
        gate_record
    );
    assert_eq!(rig.fixture.list_keys(), keys);
    assert_no_remote_mutation(&rig, &keys, &pointer_bytes);

    // A subsequent reconcile opens exactly one new operation on the preserved
    // committed base under the new authority, with no publication upload.
    let opens = rig.lifecycle.core_opens();
    assert_eq!(
        rig.reconcile(assignment).await.unwrap(),
        WriterObservation::Ready
    );
    assert_eq!(rig.lifecycle.core_opens(), opens + 1);
    let guard = rig.lifecycle.begin_new_work(assignment).await.unwrap();
    assert_eq!(guard.binding().grant(), new_grant);
    assert_eq!(guard.binding().owner().grant_id(), new_grant.grant_id());
    let expected_remote = RemoteGeneration::new(
        prepared.candidate().generation(),
        prepared.candidate().manifest(),
    )
    .unwrap();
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
            let request = MutationRequest::insert(document("r", "replay"))
                .with_idempotency_key(IdempotencyKey::new("idem-d05f-real-r06").unwrap());
            let replay = writer.apply(request).expect("idempotent replay");
            assert!(replay.replayed, "mutation state preserved after recovery");
        })
        .unwrap();
    drop(guard);
    assert_eq!(rig.store.puts(), 0);
    assert_eq!(rig.store.deletes(), 0);
    assert_no_remote_mutation(&rig, &keys, &pointer_bytes);
    rig.lifecycle.cancel(assignment).unwrap();
    rig.wait_records_gone().await;
    assert_eq!(workspace_entries(&rig.workspace), 0);
    rig.finish().await;
}

// ---------------------------------------------------------------------------
// R7 — valid recovery rollover preserves Empty and committed bases.
// ---------------------------------------------------------------------------

#[tokio::test]
#[ignore = "requires owned three-member etcd and pinned RustFS; run tests/distributed/run-publication.sh"]
async fn writer_real_r07_valid_recovery_rollover_preserves_empty_and_committed_base() {
    for committed in [false, true] {
        let label = if committed {
            "d05f-r07-committed"
        } else {
            "d05f-r07-empty"
        };
        let mut rig = RealWriterRig::start(label).await;
        let assignment = rig.assignment();
        let pointer_path = rig.pointer_path();
        let mutation_token = format!("idem-d05f-real-r07-{committed}");
        let prepared = if committed {
            let prepared = rig
                .prepare(
                    RemoteBaseGeneration::Empty,
                    "a",
                    "alpha",
                    Some(&mutation_token),
                )
                .await;
            rig.publish(&prepared, 0xa1).await;
            Some(prepared)
        } else {
            None
        };
        let old_pointer = rig.pointer();
        let old_committed = old_pointer.committed();
        assert_eq!(old_committed.is_some(), committed);
        let expected = if committed {
            WriterObservation::Ready
        } else {
            WriterObservation::Empty
        };
        rig.store.reset();
        assert_eq!(
            rig.reconcile(assignment)
                .await
                .expect("initial writer open"),
            expected
        );
        let opens = rig.lifecycle.core_opens();
        let old_operation = rig.lifecycle.owner().assignment_operations(assignment)[0];
        let old_guard = rig.lifecycle.begin_new_work(assignment).await.unwrap();
        let old_target = old_guard.target();
        drop(old_guard);

        let new_grant = rig.recover_generation_and_install(1).await;
        let operation = RecoveryOperationId::from_source(recovery(1)).unwrap();
        let new_pointer = rig.pointer();
        assert_eq!(new_pointer.state(), PointerState::Normal);
        assert_eq!(new_pointer.recovery_generation(), recovery(2));
        assert_eq!(new_pointer.recovery_operation(), Some(operation));
        assert_eq!(
            new_pointer.owner().map(|owner| owner.grant_id()),
            Some(new_grant.grant_id())
        );
        assert_eq!(new_pointer.committed(), old_committed);
        let new_pointer_bytes = rig.fixture.root_get(&pointer_path).body;
        let new_pointer_etag = rig.fixture.root_etag(&pointer_path);
        let new_grant_record = rig.etcd_record(&grant_key(rig.shard())).await;
        let new_gate_record = rig.etcd_record(&recovery_key(rig.shard())).await;
        let gate = RecoveryControl::decode(&new_gate_record.value).expect("canonical gate");
        assert_eq!(gate.phase, PHASE_NORMAL);
        assert_eq!(gate.effective_generation, 2);
        assert_eq!(gate.operation(), Some(*operation.as_bytes()));
        let new_keys = rig.fixture.list_keys();
        rig.store.reset();

        // Old admission refuses and retires the old operation without opening.
        assert_eq!(
            rig.lifecycle.begin_new_work(assignment).await.unwrap_err(),
            WriterError::NotReady
        );
        assert!(rig.lifecycle.owner().operation(old_operation).is_none());
        assert_eq!(rig.lifecycle.core_opens(), opens);
        assert_eq!(
            rig.lifecycle.status(assignment).observation,
            WriterObservation::Released
        );
        rig.wait_records_gone().await;
        assert_eq!(workspace_entries(&rig.workspace), 0);
        assert_eq!(rig.lifecycle.owner().snapshot().held.writer_slots(), 0);

        // A subsequent reconcile opens exactly one preserved-base successor.
        assert_eq!(
            rig.reconcile(assignment).await.expect("rollover successor"),
            expected
        );
        assert_eq!(rig.lifecycle.core_opens(), opens + 1);
        if committed {
            assert!(rig.store.data_gets() > 0, "committed base hydrated");
        } else {
            assert_eq!(rig.store.data_gets(), 0, "empty base has no data GET");
        }
        assert_eq!(rig.store.puts(), 0);
        assert_eq!(rig.store.deletes(), 0);
        let new_operation = rig.lifecycle.owner().assignment_operations(assignment)[0];
        assert_ne!(new_operation, old_operation);
        let guard = rig.lifecycle.begin_new_work(assignment).await.unwrap();
        assert_eq!(guard.operation(), new_operation);
        assert_eq!(guard.binding().grant(), new_grant);
        assert_eq!(guard.binding().owner().grant_id(), new_grant.grant_id());
        assert_eq!(
            guard.target(),
            old_target,
            "complete base descriptor preserved"
        );
        if let Some(prepared) = &prepared {
            let expected_remote = RemoteGeneration::new(
                prepared.candidate().generation(),
                prepared.candidate().manifest(),
            )
            .unwrap();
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
                    let request = MutationRequest::insert(document("r", "replay"))
                        .with_idempotency_key(IdempotencyKey::new(&mutation_token).unwrap());
                    let replay = writer.apply(request).expect("idempotent replay");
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

        if let Some(prepared) = &prepared {
            let reader_workspace = temp_workspace("r07-reader");
            std::fs::create_dir_all(&reader_workspace).unwrap();
            let reader_store = Arc::new(rig.fixture.reader_store(0));
            let reader = ExternalGenerationReader::open_exact(
                reader_store,
                RemoteConfig::new(
                    canonical_data_prefix(rig.shard()).unwrap(),
                    &reader_workspace,
                )
                .with_transfer(
                    RemoteTransferConfig::default()
                        .with_max_total_http_requests(4)
                        .with_max_concurrent_ranges(2),
                ),
                rig.schema.clone(),
                AnalyzerRegistry::builtin(),
                IndexLimits::default(),
                RemoteGeneration::new(
                    prepared.candidate().generation(),
                    prepared.candidate().manifest(),
                )
                .unwrap(),
            )
            .await
            .expect("independent fresh reader after recovery rollover");
            assert_eq!(query(&reader.snapshot(), "alpha"), vec!["a".to_owned()]);
            drop(reader);
            let _ = std::fs::remove_dir_all(&reader_workspace);
        }

        assert_eq!(rig.fixture.root_get(&pointer_path).body, new_pointer_bytes);
        assert_eq!(rig.fixture.root_etag(&pointer_path), new_pointer_etag);
        assert_eq!(
            rig.etcd_record(&grant_key(rig.shard())).await,
            new_grant_record
        );
        assert_eq!(
            rig.etcd_record(&recovery_key(rig.shard())).await,
            new_gate_record
        );
        assert_no_remote_mutation(&rig, &new_keys, &new_pointer_bytes);
        rig.lifecycle.cancel(assignment).unwrap();
        rig.wait_records_gone().await;
        assert_eq!(workspace_entries(&rig.workspace), 0);
        rig.finish().await;
    }
}

// ---------------------------------------------------------------------------
// D05-F2 real-boundary private publication, confirmation, reconciliation and
// handoff through the production Authority service and actual E2 mTLS client.
// ---------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires owned three-member etcd and pinned RustFS; run tests/distributed/run-publication.sh"]
async fn writer_real_f2_r08_publication_confirmation_reopen_replay_and_quiet() {
    let rig = F2RealRig::start("d05f2-r08").await;
    let assignment = rig.assignment();
    let pointer_path = rig.pointer_path();
    rig.renew_authority().await;
    assert_eq!(
        rig.writer.lifecycle.reconcile(assignment).await.unwrap(),
        WriterObservation::Empty
    );
    let opens = rig.writer.lifecycle.core_opens();
    let initial_pointer = rig.writer.fixture.root_get(&pointer_path);
    assert_eq!(initial_pointer.status, 200);
    let initial_etag = rig.writer.fixture.root_etag(&pointer_path).unwrap();
    rig.writer.store.reset();
    rig.authority_store.reset();

    let outcome = rig
        .operate(Some(real_insert_batch_with_idempotency(
            "a",
            "alpha",
            "d05f2-r08-idem",
        )))
        .await
        .expect("real first publication");
    let WriterOperationOutcome::Confirmed {
        generation: published_generation,
        publication_id,
    } = outcome
    else {
        panic!("expected confirmed generation, got {outcome:?}");
    };
    assert_eq!(published_generation, 1);
    assert_ne!(publication_id.as_bytes(), &[0u8; 16]);
    assert_eq!(rig.writer.lifecycle.core_opens(), opens);
    assert_eq!(rig.authority_store.counts().1, 1, "one publication CAS");
    assert_eq!(rig.authority_store.counts().3, 0, "no authority delete");
    assert!(rig.writer.store.puts() > 0, "immutable candidate uploaded");

    let pointer = rig.pointer();
    let committed = pointer.committed().expect("committed generation one");
    assert_eq!(committed.generation().get(), 1);
    assert_eq!(committed.publication_id(), publication_id);
    let pointer_bytes = rig.writer.fixture.root_get(&pointer_path).body;
    assert_eq!(
        pointer_bytes,
        pointer.encode().expect("canonical QPUB bytes"),
        "root QPUB bytes match validated pointer"
    );
    let pointer_etag = rig.writer.fixture.root_etag(&pointer_path).unwrap();
    assert_ne!(pointer_etag, initial_etag, "QPUB ETag changed");
    let intent_key = rig.layout().full(
        &rig.layout()
            .rel_intent(1, u128::from_be_bytes(*publication_id.as_bytes())),
    );
    let intent_response = rig.writer.fixture.root_get(&intent_key);
    assert_eq!(intent_response.status, 200);
    assert_eq!(
        ContentDescriptor::of(&intent_response.body),
        committed.intent(),
        "QINT descriptor matches QPUB committed intent"
    );
    let intent = PublicationIntent::decode(&intent_response.body, rig.shard()).expect("valid QINT");
    assert_eq!(intent.publication_id(), publication_id);
    assert_eq!(intent.owner(), pointer.owner().unwrap());
    assert_eq!(intent.committed().unwrap(), committed);
    let manifest_key = rig.manifest_path(intent.candidate());
    assert_eq!(
        rig.writer.fixture.root_get(&manifest_key).status,
        200,
        "candidate manifest exists immutably"
    );

    let reader_workspace = temp_workspace("d05f2-r08-reader1");
    let reader = rig.open_reader(&reader_workspace, &pointer).await;
    assert_eq!(query(&reader.snapshot(), "alpha"), vec!["a".to_owned()]);
    drop(reader);

    // Quiet reconcile of the confirmed unchanged descriptor reuses the handle.
    let before_quiet = rig.writer.lifecycle.core_opens();
    rig.writer.store.reset();
    rig.authority_store.reset();
    for _ in 0..4 {
        assert_eq!(
            rig.writer.lifecycle.reconcile(assignment).await.unwrap(),
            WriterObservation::Ready
        );
    }
    assert_eq!(rig.writer.lifecycle.core_opens(), before_quiet);
    assert_eq!(rig.writer.store.puts(), 0);
    assert_eq!(rig.authority_store.counts().0, 0);
    assert_eq!(rig.authority_store.counts().1, 0);
    assert_eq!(rig.writer.store.qpub_gets(), 4);
    assert_eq!(
        rig.writer.fixture.root_get(&pointer_path).body,
        pointer_bytes
    );
    assert_eq!(
        rig.writer.fixture.root_etag(&pointer_path),
        Some(pointer_etag.clone())
    );

    // Explicit no-change probe does not publish or upload.
    rig.writer.store.reset();
    rig.authority_store.reset();
    assert_eq!(
        rig.operate(None).await.expect("no-change probe"),
        WriterOperationOutcome::NoChange
    );
    assert_eq!(rig.writer.lifecycle.core_opens(), before_quiet);
    assert_eq!(rig.writer.store.puts(), 0);
    assert_eq!(rig.authority_store.counts().0, 0);
    assert_eq!(rig.authority_store.counts().1, 0);
    assert_eq!(
        rig.writer.fixture.root_get(&pointer_path).body,
        pointer_bytes
    );

    // Core replay on the next changed operation reopens once then returns
    // NoChange with zero RNG publication, upload or CAS.
    rig.writer.store.reset();
    rig.authority_store.reset();
    let replay = rig
        .operate(Some(real_insert_batch_with_idempotency(
            "a",
            "alpha",
            "d05f2-r08-idem",
        )))
        .await
        .expect("replay preparation");
    assert_eq!(replay, WriterOperationOutcome::NoChange);
    assert_eq!(rig.writer.lifecycle.core_opens(), before_quiet + 1);
    assert_eq!(rig.writer.store.puts(), 0);
    assert_eq!(rig.authority_store.counts().0, 0);
    assert_eq!(rig.authority_store.counts().1, 0);
    assert_eq!(
        rig.writer.fixture.root_get(&pointer_path).body,
        pointer_bytes
    );

    // A second changed operation commits generation two from generation one.
    rig.authority_store.reset();
    let second = rig
        .operate(Some(real_insert_batch("b", "beta")))
        .await
        .expect("second publication");
    let WriterOperationOutcome::Confirmed {
        generation: 2,
        publication_id: second_publication,
    } = second
    else {
        panic!("expected second confirmed generation");
    };
    assert_eq!(
        rig.authority_store.counts().1,
        1,
        "one CAS for generation two"
    );
    let pointer = rig.pointer();
    assert_eq!(pointer.committed().unwrap().generation().get(), 2);
    assert_eq!(
        pointer.committed().unwrap().publication_id(),
        second_publication
    );
    let history = rig.writer.fixture.root_get(&rig.history_path(1));
    assert_eq!(history.status, 200, "generation-one QHIS created");
    let reader2_workspace = temp_workspace("d05f2-r08-reader2");
    let reader = rig.open_reader(&reader2_workspace, &pointer).await;
    assert_eq!(query(&reader.snapshot(), "alpha"), vec!["a".to_owned()]);
    assert_eq!(query(&reader.snapshot(), "beta"), vec!["b".to_owned()]);
    drop(reader);

    // Drain fences admission immediately and shutdown releases only after
    // actual cleanup; committed bytes remain authoritative.
    let final_pointer = rig.writer.fixture.root_get(&pointer_path).body;
    rig.writer.lifecycle.begin_drain();
    assert_eq!(
        rig.writer.lifecycle.status(assignment).observation,
        WriterObservation::Draining
    );
    assert_eq!(workspace_entries(&rig.writer.workspace), 1);
    rig.writer.lifecycle.shutdown();
    rig.writer.wait_records_gone().await;
    assert_eq!(workspace_entries(&rig.writer.workspace), 0);
    assert_eq!(
        rig.writer.fixture.root_get(&pointer_path).body,
        final_pointer
    );
    rig.finish().await;
}

fn real_header(capability: u32, request_byte: u8) -> HeaderInput {
    HeaderInput {
        request_id: vec![request_byte; 16],
        supported_versions: vec![1],
        required_capabilities: vec![capability],
        optional_capabilities: Vec::new(),
        timeout_ms: 10_000,
    }
}

async fn wait_real(label: &str, mut predicate: impl FnMut() -> bool) {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
    loop {
        if predicate() {
            return;
        }
        let now = tokio::time::Instant::now();
        assert!(now < deadline, "{label} was not observed");
        tokio::time::sleep(
            deadline
                .saturating_duration_since(now)
                .min(Duration::from_millis(20)),
        )
        .await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires owned three-member etcd and pinned RustFS; run tests/distributed/run-publication.sh"]
async fn writer_real_f2_r09_lost_ack_reconciliation_and_predispatch_timeout() {
    let rig = F2RealRig::start("d05f2-r09").await;
    let assignment = rig.assignment();
    let pointer_path = rig.pointer_path();
    rig.renew_authority().await;
    assert_eq!(
        rig.writer.lifecycle.reconcile(assignment).await.unwrap(),
        WriterObservation::Empty
    );
    rig.authority_store.reset();
    rig.writer.store.reset();
    rig.fault
        .withhold_publish_reply
        .store(true, Ordering::SeqCst);
    let outcome = rig
        .operate(Some(real_insert_batch("a", "alpha")))
        .await
        .expect("lost acknowledgment result");
    assert_eq!(outcome, WriterOperationOutcome::OutcomeUnknown);
    assert_eq!(
        rig.authority_store.counts().1,
        1,
        "original CAS applied once"
    );
    assert_eq!(rig.authority_store.counts().3, 0);
    let pointer = rig.pointer();
    assert_eq!(pointer.committed().unwrap().generation().get(), 1);
    let publication_id = pointer.committed().unwrap().publication_id();
    let pointer_bytes = rig.writer.fixture.root_get(&pointer_path).body;
    let pointer_etag = rig.writer.fixture.root_etag(&pointer_path).unwrap();
    assert_ne!(
        rig.writer.lifecycle.status(assignment).observation,
        WriterObservation::Ready
    );
    assert_eq!(
        rig.writer
            .lifecycle
            .begin_new_work(assignment)
            .await
            .unwrap_err(),
        WriterError::PublicationPending
    );

    // An unresolved read-only reconciliation retains admission closure and
    // never issues a second CAS, candidate upload or metadata mutation.
    rig.fault
        .unknown_reconcile_reply
        .store(true, Ordering::SeqCst);
    rig.authority_store.reset();
    rig.writer.store.reset();
    let unresolved = rig.operate(None).await.expect("unresolved reconciliation");
    assert_eq!(unresolved, WriterOperationOutcome::OutcomeUnknown);
    assert_eq!(rig.authority_store.counts(), (0, 0, 0, 0));
    assert_eq!(rig.writer.store.puts(), 0);
    assert_eq!(
        rig.writer.fixture.root_get(&pointer_path).body,
        pointer_bytes
    );
    assert_eq!(
        rig.writer.fixture.root_etag(&pointer_path),
        Some(pointer_etag.clone())
    );
    assert_eq!(
        rig.writer
            .lifecycle
            .begin_new_work(assignment)
            .await
            .unwrap_err(),
        WriterError::PublicationPending
    );

    // Exact reconciliation proves current commitment and confirms Core once.
    rig.fault
        .unknown_reconcile_reply
        .store(false, Ordering::SeqCst);
    rig.authority_store.reset();
    rig.writer.store.reset();
    let current = rig.operate(None).await.expect("current reconciliation");
    assert_eq!(
        current,
        WriterOperationOutcome::ReconciledCurrent {
            generation: 1,
            publication_id,
        }
    );
    assert_eq!(rig.authority_store.counts(), (0, 0, 0, 0));
    assert_eq!(rig.writer.store.puts(), 0);
    assert_eq!(
        rig.writer.fixture.root_get(&pointer_path).body,
        pointer_bytes
    );
    assert_eq!(
        rig.writer.fixture.root_etag(&pointer_path),
        Some(pointer_etag.clone())
    );
    assert_eq!(
        rig.writer.lifecycle.status(assignment).observation,
        WriterObservation::Ready
    );
    let guard = rig
        .writer
        .lifecycle
        .begin_new_work(assignment)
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

    // A proven pre-dispatch timeout has zero CAS and no local confirmation.
    rig.fault.reset();
    rig.fault.predispatch_timeout.store(true, Ordering::SeqCst);
    rig.authority_store.reset();
    rig.writer.store.reset();
    let result = rig.operate(Some(real_insert_batch("b", "beta"))).await;
    assert_eq!(result.unwrap_err(), WriterOperationError::E2Transport);
    assert_eq!(rig.authority_store.counts(), (0, 0, 0, 0));
    assert_eq!(
        rig.writer.fixture.root_get(&pointer_path).body,
        pointer_bytes
    );
    assert_eq!(
        rig.writer.fixture.root_etag(&pointer_path),
        Some(pointer_etag.clone())
    );
    assert_ne!(
        rig.writer.lifecycle.status(assignment).observation,
        WriterObservation::Ready
    );
    rig.writer.wait_records_gone().await;
    assert_eq!(workspace_entries(&rig.writer.workspace), 0);
    rig.finish().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires owned three-member etcd and pinned RustFS; run tests/distributed/run-publication.sh"]
async fn writer_real_f2_r10_false_success_refuses_confirmation_and_positive_control_confirms() {
    let rig = F2RealRig::start("d05f2-r10").await;
    let assignment = rig.assignment();
    let pointer_path = rig.pointer_path();
    rig.renew_authority().await;
    assert_eq!(
        rig.writer.lifecycle.reconcile(assignment).await.unwrap(),
        WriterObservation::Empty
    );
    rig.fault.false_success.store(true, Ordering::SeqCst);
    rig.authority_store.reset();
    rig.writer.store.reset();
    let initial_bytes = rig.writer.fixture.root_get(&pointer_path).body;
    let initial_etag = rig.writer.fixture.root_etag(&pointer_path).unwrap();
    let result = rig.operate(Some(real_insert_batch("a", "alpha"))).await;
    assert_eq!(
        result.unwrap_err(),
        WriterOperationError::ConfirmationRefused
    );
    assert_eq!(
        rig.authority_store.counts(),
        (0, 0, 0, 0),
        "false success performs no metadata write or CAS"
    );
    assert_eq!(
        rig.writer.fixture.root_get(&pointer_path).body,
        initial_bytes
    );
    assert_eq!(
        rig.writer.fixture.root_etag(&pointer_path),
        Some(initial_etag)
    );
    assert_ne!(
        rig.writer.lifecycle.status(assignment).observation,
        WriterObservation::Ready
    );
    assert_eq!(
        rig.writer
            .lifecycle
            .begin_new_work(assignment)
            .await
            .unwrap_err(),
        WriterError::PublicationPending
    );
    rig.finish().await;

    // Paired positive control reaches the same post-preparation boundary and
    // confirms only after authoritative QPUB changes.
    let positive = F2RealRig::start("d05f2-r10-positive").await;
    let assignment = positive.assignment();
    let pointer_path = positive.pointer_path();
    positive.renew_authority().await;
    assert_eq!(
        positive
            .writer
            .lifecycle
            .reconcile(assignment)
            .await
            .unwrap(),
        WriterObservation::Empty
    );
    positive.authority_store.reset();
    let confirmed = positive
        .operate(Some(real_insert_batch("a", "alpha")))
        .await
        .expect("positive confirmation");
    assert!(matches!(
        confirmed,
        WriterOperationOutcome::Confirmed { generation: 1, .. }
    ));
    assert_eq!(positive.authority_store.counts().1, 1);
    assert_eq!(
        positive.pointer().committed().unwrap().generation().get(),
        1
    );
    assert_ne!(
        positive.writer.fixture.root_get(&pointer_path).body,
        initial_bytes
    );
    positive.finish().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires owned three-member etcd and pinned RustFS; run tests/distributed/run-publication.sh"]
async fn writer_real_f2_r11_missing_and_corrupt_qpub_refuse_then_restore_confirms() {
    let rig = F2RealRig::start("d05f2-r11").await;
    let assignment = rig.assignment();
    let pointer_path = rig.pointer_path();
    rig.renew_authority().await;
    assert_eq!(
        rig.writer.lifecycle.reconcile(assignment).await.unwrap(),
        WriterObservation::Empty
    );

    // Missing QPUB after durable application: no Core confirmation; restoring
    // exact authoritative bytes permits the positive confirmation path.
    let (arrived, release) = rig.fault.arm_after_publish();
    let worker = Arc::clone(&rig.writer.lifecycle);
    let target = assignment;
    let task = tokio::spawn(async move {
        worker
            .operate_write(target, Some(real_insert_batch("a", "alpha")))
            .await
    });
    arrived.await.expect("applied publication arrived");
    let applied_bytes = rig.writer.fixture.root_get(&pointer_path).body;
    let deleted = rig.writer.fixture.root_delete(&pointer_path);
    assert!(matches!(deleted.status, 200 | 204));
    assert_eq!(rig.writer.fixture.root_get(&pointer_path).status, 404);
    release.send(()).expect("release applied reply");
    let result = task.await.expect("missing metadata task join");
    assert_eq!(
        result.unwrap_err(),
        WriterOperationError::ConfirmationRefused
    );
    assert_eq!(rig.authority_store.counts().1, 1);
    assert_ne!(
        rig.writer.lifecycle.status(assignment).observation,
        WriterObservation::Ready
    );
    let restored = rig.writer.fixture.root_put(&pointer_path, &applied_bytes);
    assert_eq!(restored.status, 200);
    let restored_etag = rig.writer.fixture.root_etag(&pointer_path).unwrap();
    rig.authority_store.reset();
    rig.writer.store.reset();
    let current = rig.operate(None).await.expect("restored current proof");
    assert!(matches!(
        current,
        WriterOperationOutcome::ReconciledCurrent { generation: 1, .. }
    ));
    assert_eq!(rig.authority_store.counts(), (0, 0, 0, 0));
    assert_eq!(rig.writer.store.puts(), 0);
    assert_eq!(
        rig.writer.fixture.root_get(&pointer_path).body,
        applied_bytes
    );
    assert_eq!(
        rig.writer.fixture.root_etag(&pointer_path),
        Some(restored_etag)
    );

    // Corrupt QPUB on the next generation fails the same post-response gate
    // and restoration again reaches exact current confirmation.
    rig.authority_store.reset();
    rig.writer.store.reset();
    let (arrived, release) = rig.fault.arm_after_publish();
    let worker = Arc::clone(&rig.writer.lifecycle);
    let task = tokio::spawn(async move {
        worker
            .operate_write(target, Some(real_insert_batch("b", "beta")))
            .await
    });
    arrived.await.expect("second applied publication arrived");
    let second_bytes = rig.writer.fixture.root_get(&pointer_path).body;
    let corrupt = rig.writer.fixture.root_put(&pointer_path, b"corrupt-qpub");
    assert_eq!(corrupt.status, 200);
    release.send(()).expect("release second reply");
    let result = task.await.expect("corrupt metadata task join");
    assert_eq!(
        result.unwrap_err(),
        WriterOperationError::ConfirmationRefused
    );
    assert_eq!(rig.authority_store.counts().1, 1);
    assert_ne!(
        rig.writer.lifecycle.status(assignment).observation,
        WriterObservation::Ready
    );
    let restored = rig.writer.fixture.root_put(&pointer_path, &second_bytes);
    assert_eq!(restored.status, 200);
    rig.authority_store.reset();
    rig.writer.store.reset();
    let current = rig.operate(None).await.expect("restored second proof");
    assert!(matches!(
        current,
        WriterOperationOutcome::ReconciledCurrent { generation: 2, .. }
    ));
    assert_eq!(rig.authority_store.counts(), (0, 0, 0, 0));
    assert_eq!(rig.writer.store.puts(), 0);
    assert_eq!(
        rig.writer.fixture.root_get(&pointer_path).body,
        second_bytes
    );
    rig.finish().await;
}

fn definitive_stale_publication_refusal(
    result: &Result<AuthorityCallResult, CallError>,
    expected_request_id: RequestId,
    expected_attempt: &PublishAttempt,
) -> bool {
    match result {
        Ok(AuthorityCallResult::Outcome(ApplicationOutcome::Publish {
            request_id,
            capability,
            attempt,
            result,
        })) => {
            *request_id == expected_request_id
                && *capability == CAP_PUBLISH_GENERATION_V1
                && attempt == expected_attempt
                && matches!(
                    result,
                    PublicationCallResult::Failed(PublishError::NotAdmitted(
                        AdmissionFailure::Assignment
                    ))
                )
        }
        _ => false,
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires owned three-member etcd and pinned RustFS; run tests/distributed/run-publication.sh"]
async fn writer_real_f2_r12_takeover_owner_change_and_recovery_handoff() {
    let mut rig = F2RealRig::start("d05f2-r12").await;
    let assignment = rig.assignment();
    let pointer_path = rig.pointer_path();
    rig.renew_authority().await;
    assert_eq!(
        rig.writer.lifecycle.reconcile(assignment).await.unwrap(),
        WriterObservation::Empty
    );
    let old_grant = rig.writer.grant.expect("initial grant");
    let stale_candidate = rig
        .writer
        .prepare(RemoteBaseGeneration::Empty, "stale", "stale", None)
        .await;
    let stale_attempt = PublishAttempt::new(
        rig.shard(),
        recovery(1),
        old_grant.grant_id(),
        revision(2),
        RemoteBaseGeneration::Empty,
        stale_candidate.candidate().clone(),
        PublicationId::from_bytes([0xdd; 16]).unwrap(),
    )
    .expect("stale old attempt");

    // A success reply delayed until after successor owner installation must
    // not confirm the old writer; the durable committed descriptor survives.
    let (arrived, release) = rig.fault.arm_after_publish();
    let worker = Arc::clone(&rig.writer.lifecycle);
    let target = assignment;
    let task = tokio::spawn(async move {
        worker
            .operate_write(
                target,
                Some(real_insert_batch_with_idempotency(
                    "a",
                    "alpha",
                    "d05f2-r12-idem",
                )),
            )
            .await
    });
    arrived.await.expect("successful publication applied");
    let first_pointer = rig.pointer();
    assert_eq!(first_pointer.committed().unwrap().generation().get(), 1);
    let old_publication = first_pointer.committed().unwrap().publication_id();
    let (new_grant, new_owner) = rig.root_install_owner_takeover(2).await;
    assert_eq!(
        rig.writer
            .etcd_record(&recovery_key(rig.shard()))
            .await
            .value,
        rig.writer
            .etcd_record(&recovery_key(rig.shard()))
            .await
            .value,
        "ordinary takeover leaves the durable recovery domain comparable"
    );
    let gate = RecoveryControl::decode(
        &rig.writer
            .etcd_record(&recovery_key(rig.shard()))
            .await
            .value,
    )
    .expect("canonical gate");
    assert_eq!(gate.phase, PHASE_NORMAL);
    assert_eq!(
        gate.effective_generation, 1,
        "ordinary takeover preserves recovery generation"
    );
    release.send(()).expect("release delayed success reply");
    let result = task.await.expect("owner change task join");
    assert_eq!(
        result.unwrap_err(),
        WriterOperationError::ConfirmationRefused
    );
    assert_eq!(rig.authority_store.counts().1, 1, "only the original CAS");
    let pointer = rig.pointer();
    assert_eq!(pointer.owner(), Some(new_owner));
    assert_eq!(pointer.committed().unwrap().generation().get(), 1);
    assert_ne!(
        rig.writer.lifecycle.status(assignment).observation,
        WriterObservation::Ready
    );

    // The exact successor reopens from the preserved committed base and sees
    // the committed document; old admission remains unconfirmed.
    let opens = rig.writer.lifecycle.core_opens();
    assert_eq!(
        rig.writer.lifecycle.reconcile(assignment).await.unwrap(),
        WriterObservation::Ready
    );
    assert_eq!(rig.writer.lifecycle.core_opens(), opens + 1);
    let guard = rig
        .writer
        .lifecycle
        .begin_new_work(assignment)
        .await
        .unwrap();
    assert_eq!(guard.binding().owner(), new_owner);
    assert_eq!(guard.target().generation(), Some(cgen(1)));
    guard
        .with_writer(|writer| {
            assert_eq!(
                query(&writer.reader().unwrap(), "alpha"),
                vec!["a".to_owned()]
            );
        })
        .unwrap();
    drop(guard);

    // A later generation committed under the successor makes the original old
    // intent historical; reconciliation records that fact without confirming
    // or reopening the old admission.
    let base_generation =
        RemoteGeneration::new(1, first_pointer.committed().unwrap().manifest()).unwrap();
    let later_prepared = rig
        .writer
        .prepare(
            RemoteBaseGeneration::Committed(base_generation),
            "b",
            "beta",
            None,
        )
        .await;
    let later_attempt = PublishAttempt::new(
        rig.shard(),
        recovery(1),
        new_grant.grant_id(),
        pointer.revision(),
        RemoteBaseGeneration::Committed(
            RemoteGeneration::new(1, pointer.committed().unwrap().manifest()).unwrap(),
        ),
        later_prepared.candidate().clone(),
        PublicationId::from_bytes([0xb2; 16]).unwrap(),
    )
    .expect("later successor attempt");
    rig.renew_authority().await;
    let cancel = tokio_util::sync::CancellationToken::new();
    let later = rig
        .client
        .publish_generation(
            real_header(CAP_PUBLISH_GENERATION_V1, 0x41),
            later_attempt,
            Duration::from_secs(10),
            &cancel,
        )
        .await
        .expect("later publish through E2");
    let AuthorityCallResult::Outcome(outcome) = later else {
        panic!("expected later typed outcome");
    };
    assert!(matches!(
        outcome.result(),
        PublicationCallResult::Completed(ReconcileOutcome::CommittedCurrent)
    ));
    assert_eq!(rig.pointer().committed().unwrap().generation().get(), 2);
    let second_bytes = rig.writer.fixture.root_get(&pointer_path).body;
    let historical = rig
        .operate(None)
        .await
        .expect("historical old intent reconciliation");
    assert_eq!(
        historical,
        WriterOperationOutcome::ReconciledHistorical {
            generation: 1,
            publication_id: old_publication,
        }
    );
    assert_eq!(rig.authority_store.counts().1, 2, "no reconciliation CAS");
    assert_eq!(
        rig.writer.fixture.root_get(&pointer_path).body,
        second_bytes
    );
    let historical_known = rig
        .writer
        .lifecycle
        .owner()
        .assignment_operations(assignment);
    assert_eq!(
        historical_known.len(),
        1,
        "only the fresh successor remains"
    );
    assert_eq!(
        rig.writer.lifecycle.reconcile(assignment).await.unwrap(),
        WriterObservation::Ready
    );
    let guard = rig
        .writer
        .lifecycle
        .begin_new_work(assignment)
        .await
        .unwrap();
    assert_eq!(guard.target().generation(), Some(cgen(2)));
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

    // An old-grant publication submitted after successor installation must be
    // a definitive correlated D04 Assignment refusal with zero additional CAS,
    // immutable writes or QPUB/doc changes.
    rig.renew_authority().await;
    let pointer_before_stale = rig.writer.fixture.root_get(&pointer_path);
    let etag_before_stale = rig
        .writer
        .fixture
        .root_etag(&pointer_path)
        .expect("stale QPUB ETag");
    let counts_before = rig.authority_store.counts();
    let stats_before = rig.service.stats();
    let stale_header = real_header(CAP_PUBLISH_GENERATION_V1, 0x42);
    let stale_request_id = RequestId::new(&[0x42; 16]).unwrap();
    let stale_result = rig
        .client
        .publish_generation(
            stale_header,
            stale_attempt.clone(),
            Duration::from_secs(10),
            &cancel,
        )
        .await;
    assert!(
        definitive_stale_publication_refusal(&stale_result, stale_request_id, &stale_attempt),
        "old publication after installation must be a typed Assignment refusal, got {stale_result:?}"
    );
    let stats_after = rig.service.stats();
    assert_eq!(
        stats_after.publish_dispatched(),
        stats_before.publish_dispatched() + 1,
        "the stale attempt dispatches exactly one D04 admission turn"
    );
    assert_eq!(
        stats_after.reconcile_dispatched(),
        stats_before.reconcile_dispatched(),
        "stale admission creates no reconciliation dispatch"
    );
    assert_eq!(
        rig.authority_store.counts(),
        counts_before,
        "stale refusal performs no pointer CAS or immutable metadata/put write"
    );
    assert_eq!(
        rig.writer.fixture.root_get(&pointer_path).body,
        second_bytes,
        "stale refusal leaves canonical QPUB bytes unchanged"
    );
    assert_eq!(
        rig.writer.fixture.root_get(&pointer_path).body,
        pointer_before_stale.body
    );
    assert_eq!(
        rig.writer.fixture.root_etag(&pointer_path),
        Some(etag_before_stale.clone()),
        "stale refusal leaves the QPUB ETag unchanged"
    );

    // Withholding the reply to the same stale-attempt class after D04 returns
    // produces an Unknown outcome, which the same definitive-refusal predicate
    // must reject even though D04 was reached.
    rig.fault
        .withhold_publish_reply
        .store(true, Ordering::SeqCst);
    let dispatches_before_withheld = rig.service.stats().publish_dispatched();
    let withheld_header = real_header(CAP_PUBLISH_GENERATION_V1, 0x43);
    let withheld_request_id = RequestId::new(&[0x43; 16]).unwrap();
    let withheld = rig
        .client
        .publish_generation(
            withheld_header,
            stale_attempt.clone(),
            Duration::from_secs(10),
            &cancel,
        )
        .await;
    assert_eq!(
        rig.service.stats().publish_dispatched(),
        dispatches_before_withheld + 1,
        "withheld stale reply still reached D04 admission"
    );
    match &withheld {
        Ok(AuthorityCallResult::Unknown(UnknownPublication::Publish {
            request_id,
            capability,
            attempt,
        })) => {
            assert_eq!(*request_id, withheld_request_id);
            assert_eq!(*capability, CAP_PUBLISH_GENERATION_V1);
            assert_eq!(attempt, &stale_attempt);
        }
        other => panic!("withheld stale reply must be Unknown, got {other:?}"),
    }
    assert!(
        !definitive_stale_publication_refusal(&withheld, withheld_request_id, &stale_attempt),
        "Unknown outcome must fail the definitive stale-refusal predicate"
    );
    rig.fault
        .withhold_publish_reply
        .store(false, Ordering::SeqCst);
    rig.fault.reset();
    assert_eq!(
        rig.authority_store.counts(),
        counts_before,
        "withheld stale reply remains non-mutating"
    );
    assert_eq!(
        rig.writer.fixture.root_get(&pointer_path).body,
        second_bytes
    );
    assert_eq!(
        rig.writer.fixture.root_etag(&pointer_path),
        Some(etag_before_stale)
    );
    let stale_reader_workspace = temp_workspace("d05f2-r12-stale-reader");
    std::fs::create_dir_all(&stale_reader_workspace).unwrap();
    let stale_reader = rig
        .open_reader(&stale_reader_workspace, &rig.pointer())
        .await;
    assert_eq!(
        query(&stale_reader.snapshot(), "alpha"),
        vec!["a".to_owned()]
    );
    assert_eq!(
        query(&stale_reader.snapshot(), "beta"),
        vec!["b".to_owned()]
    );
    drop(stale_reader);
    let _ = std::fs::remove_dir_all(&stale_reader_workspace);

    rig.finish().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires owned three-member etcd and pinned RustFS; run tests/distributed/run-publication.sh"]
async fn writer_real_f2_r15_recovery_barrier_invalidates_grant_and_preserves_state() {
    let rig = F2RealRig::start("d05f2-r15").await;
    let assignment = rig.assignment();
    let pointer_path = rig.pointer_path();
    rig.renew_authority().await;
    assert_eq!(
        rig.writer.lifecycle.reconcile(assignment).await.unwrap(),
        WriterObservation::Empty
    );
    let old_grant = rig.writer.grant.expect("initial grant");
    let first = rig
        .operate(Some(real_insert_batch_with_idempotency(
            "a",
            "alpha",
            "d05f2-r15-idem",
        )))
        .await
        .expect("first publication before recovery");
    assert!(matches!(
        first,
        WriterOperationOutcome::Confirmed { generation: 1, .. }
    ));
    let before_recovery = rig.pointer();
    assert_eq!(before_recovery.committed().unwrap().generation().get(), 1);
    let gate_before = RecoveryControl::decode(
        &rig.writer
            .etcd_record(&recovery_key(rig.shard()))
            .await
            .value,
    )
    .expect("canonical gate");
    assert_eq!(gate_before.phase, PHASE_NORMAL);
    assert_eq!(gate_before.effective_generation, 1);

    let recovered_grant = rig.root_recover_and_install(1).await;
    assert_ne!(recovered_grant.grant_id(), old_grant.grant_id());
    assert_eq!(recovered_grant.recovery_generation(), recovery(2));
    let gate_after = RecoveryControl::decode(
        &rig.writer
            .etcd_record(&recovery_key(rig.shard()))
            .await
            .value,
    )
    .expect("canonical recovered gate");
    assert_eq!(gate_after.phase, PHASE_NORMAL);
    assert_eq!(gate_after.effective_generation, 2);
    let pointer = rig.pointer();
    assert_eq!(pointer.recovery_generation(), recovery(2));
    assert_eq!(
        pointer.committed().unwrap(),
        before_recovery.committed().unwrap(),
        "recovery barrier preserves exact committed descriptor"
    );
    assert_eq!(
        rig.writer.fixture.root_get(&pointer_path).body,
        pointer.encode().unwrap()
    );

    assert_eq!(
        rig.writer.lifecycle.reconcile(assignment).await.unwrap(),
        WriterObservation::Ready
    );
    let guard = rig
        .writer
        .lifecycle
        .begin_new_work(assignment)
        .await
        .unwrap();
    assert_eq!(guard.binding().grant(), recovered_grant);
    assert_eq!(guard.target().generation(), Some(cgen(1)));
    guard
        .with_writer(|writer| {
            assert_eq!(
                query(&writer.reader().unwrap(), "alpha"),
                vec!["a".to_owned()]
            );
            let replay = writer
                .apply_batch(
                    &real_insert_batch_with_idempotency("a", "alpha", "d05f2-r15-idem"),
                    &NeverCancel,
                )
                .expect("replayed mutation state");
            assert!(replay.replayed, "mutation state preserved across recovery");
        })
        .unwrap();
    drop(guard);

    let second = rig
        .operate(Some(real_insert_batch("b", "beta")))
        .await
        .expect("publication under recovered generation");
    assert!(matches!(
        second,
        WriterOperationOutcome::Confirmed { generation: 2, .. }
    ));
    let pointer = rig.pointer();
    assert_eq!(pointer.recovery_generation(), recovery(2));
    assert_eq!(pointer.committed().unwrap().generation().get(), 2);
    let reader_workspace = temp_workspace("d05f2-r15-reader");
    let reader = rig.open_reader(&reader_workspace, &pointer).await;
    assert_eq!(query(&reader.snapshot(), "alpha"), vec!["a".to_owned()]);
    assert_eq!(query(&reader.snapshot(), "beta"), vec!["b".to_owned()]);
    drop(reader);
    rig.finish().await;
}

const F2_R13_STAGE_WAIT_BOUND: Duration = Duration::from_secs(30);

fn f2_r13_stage_state(rig: &F2RealRig, assignment: Assignment, stage: &str) -> String {
    let owner = rig.writer.lifecycle.owner().snapshot();
    let counts = rig.authority_store.counts();
    let stats = rig.service.stats();
    format!(
        "stage={stage} shard={:?} assignment={assignment:?} last_owner_snapshot={owner:?} core_opens={} uploads={} creates={} cas_swaps={} authority_puts={} authority_deletes={} publish_dispatched={} reconcile_dispatched={}",
        rig.shard(),
        rig.writer.lifecycle.core_opens(),
        rig.writer.store.puts(),
        counts.0,
        counts.1,
        counts.2,
        counts.3,
        stats.publish_dispatched(),
        stats.reconcile_dispatched(),
    )
}

async fn await_f2_r13_arrival<T: std::fmt::Debug + Send + 'static>(
    owner: &mut super::test_wait::OwnedTask<T>,
    arrived: tokio::sync::oneshot::Receiver<()>,
    stage: &str,
    limit: Duration,
    diagnostic: impl FnOnce() -> String,
) -> Result<(), String> {
    super::test_wait::try_stage_arrival(limit, stage, diagnostic, arrived, owner.handle_mut()).await
}

async fn wait_f2_r13_stage<F: std::future::Future>(
    limit: Duration,
    stage: &str,
    diagnostic: impl FnOnce() -> String,
    future: F,
) -> Result<F::Output, String> {
    super::test_wait::try_bounded_stage_wait(limit, stage, diagnostic, future).await
}

async fn settle_f2_r13_negative(
    rig: &F2RealRig,
    assignment: Assignment,
    operation: super::LocalOperationId,
) {
    let _ = rig.writer.lifecycle.cancel(assignment);
    if rig.writer.lifecycle.owner().snapshot().records != 0 {
        let _ = rig.writer.lifecycle.retry_cleanup(assignment);
    }
    super::test_wait::wait_settled(
        rig.writer.lifecycle.owner(),
        operation,
        F2_R13_STAGE_WAIT_BOUND,
    )
    .await
    .unwrap_or_else(|error| panic!("{error}"));
    super::test_wait::wait_released(
        rig.writer.lifecycle.owner(),
        operation,
        F2_R13_STAGE_WAIT_BOUND,
    )
    .await
    .unwrap_or_else(|error| panic!("{error}"));
    let deadline = tokio::time::Instant::now() + F2_R13_STAGE_WAIT_BOUND;
    loop {
        let snapshot = rig.writer.lifecycle.owner().snapshot();
        if snapshot.records == 0
            && snapshot.queued == 0
            && snapshot.unsettled_tasks == 0
            && snapshot.pins == 0
            && snapshot.held.materialization_slots() == 0
            && !snapshot.cleanup_pending
        {
            return;
        }
        if tokio::time::Instant::now() >= deadline {
            panic!(
                "r13 negative cleanup did not settle: operation={operation:?} last_owner_snapshot={snapshot:?} state={}",
                f2_r13_stage_state(rig, assignment, "r13 negative cleanup")
            );
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

async fn run_r13_withheld_arrival_negative_control() {
    let rig = F2RealRig::start_with_materializations("d05f2-r13-withheld-arrival", 1).await;
    let assignment = rig.assignment();
    let pointer_path = rig.pointer_path();
    rig.renew_authority().await;
    assert_eq!(
        rig.writer.lifecycle.reconcile(assignment).await.unwrap(),
        WriterObservation::Empty
    );
    let pointer_before = rig.writer.fixture.root_get(&pointer_path).body;
    let opens_before = rig.writer.lifecycle.core_opens();
    let puts_before = rig.writer.store.puts();
    let authority_before = rig.authority_store.counts();
    let control = rig.fault.arm_before_publish_with(true);
    let first_lifecycle = Arc::clone(&rig.writer.lifecycle);
    let target = assignment;
    let mut first = super::test_wait::OwnedTask::new(tokio::spawn(async move {
        first_lifecycle
            .operate_write(target, Some(real_insert_batch("a", "alpha")))
            .await
    }));
    if let Err(error) = await_f2_r13_arrival(
        &mut first,
        control.entered,
        "r13 withheld arrival adapter entry",
        F2_R13_STAGE_WAIT_BOUND,
        || f2_r13_stage_state(&rig, target, "r13 withheld arrival adapter entry"),
    )
    .await
    {
        if !first.is_finished() {
            super::test_wait::abort_and_reap_stage_task(
                first.handle_mut(),
                super::test_wait::LOCAL_WAIT_BOUND,
                "r13 withheld arrival entry cleanup",
                || f2_r13_stage_state(&rig, target, "r13 withheld arrival entry cleanup"),
            )
            .await;
        }
        drop(control.release);
        panic!("{error}");
    }
    let operation = rig
        .writer
        .lifecycle
        .owner()
        .assignment_operations(target)
        .into_iter()
        .next()
        .expect("live withheld-arrival operation identity must be available");
    assert!(
        rig.writer.lifecycle.owner().operation(operation).is_some(),
        "the live owner record must exist before the short inner timeout"
    );
    let puts_at_stage = rig.writer.store.puts();
    let authority_at_stage = rig.authority_store.counts();
    let stats_at_stage = rig.service.stats();
    assert_eq!(
        rig.writer.lifecycle.core_opens(),
        opens_before,
        "no extra Core open before withheld arrival"
    );
    assert!(
        puts_at_stage > puts_before,
        "prepared candidate uploads reached publish: before={puts_before} stage={puts_at_stage}"
    );
    assert_eq!(
        authority_at_stage, authority_before,
        "no authority write before withheld arrival"
    );
    assert_eq!(authority_at_stage.1, 0, "no authority CAS before arrival");
    assert_eq!(
        stats_at_stage.publish_dispatched(),
        0,
        "adapter entry precedes D04 dispatch"
    );
    assert_eq!(stats_at_stage.reconcile_dispatched(), 0);
    let owner = rig.writer.lifecycle.owner().snapshot();
    assert_eq!(owner.held.materialization_slots(), 1);
    assert!(owner.peak.materialization_slots() <= 1);

    let limit = Duration::from_millis(100);
    let error = tokio::time::timeout(
        Duration::from_secs(5),
        await_f2_r13_arrival(
            &mut first,
            control.arrived,
            "r13 withheld arrival",
            limit,
            || f2_r13_stage_state(&rig, target, "r13 withheld arrival"),
        ),
    )
    .await
    .expect("outer disposable safety watchdog must not fire before the inner stage bound")
    .expect_err("retained arrival sender must not satisfy arrival");
    assert!(
        error.contains("timed out")
            && error.contains("stage=r13 withheld arrival")
            && error.contains("last_owner_snapshot=")
            && error.contains("materialization_slots: 1")
            && error.contains(&format!("core_opens={opens_before}"))
            && error.contains(&format!("uploads={puts_at_stage}"))
            && error.contains("creates=0")
            && error.contains("cas_swaps=0")
            && error.contains("publish_dispatched=0")
            && error.contains("reconcile_dispatched=0"),
        "{error}"
    );
    assert!(
        !first.is_finished(),
        "withheld arrival operation remains live until cleanup"
    );
    assert_eq!(
        rig.writer
            .lifecycle
            .owner()
            .snapshot()
            .held
            .materialization_slots(),
        1
    );
    assert_eq!(rig.authority_store.counts(), authority_at_stage);
    assert_eq!(rig.writer.store.puts(), puts_at_stage);
    assert_eq!(rig.writer.lifecycle.core_opens(), opens_before);
    assert_eq!(
        rig.service.stats().publish_dispatched(),
        stats_at_stage.publish_dispatched()
    );
    assert_eq!(
        rig.service.stats().reconcile_dispatched(),
        stats_at_stage.reconcile_dispatched()
    );
    assert_eq!(
        rig.writer.fixture.root_get(&pointer_path).body,
        pointer_before,
        "held publication leaves the authoritative pointer unchanged"
    );

    // The shared owner-record wait must time out on the retained live record
    // and name the exact target assignment, operation and nonzero owner state.
    // This invokes the inner wait directly; no outer watchdog supplies it.
    let retained_error = rig
        .writer
        .wait_records_gone_for(Duration::from_millis(100))
        .await
        .expect_err("retained withheld-arrival record must time out the owner-record wait");
    assert!(
        retained_error.contains("wait_records timed out")
            && retained_error.contains("operation=records expected=0")
            && retained_error.contains(&format!("target_assignment={target:?}"))
            && retained_error.contains(&format!("{operation:?}"))
            && retained_error.contains("target: Some(OperationTarget(")
            && retained_error.contains("last_owner_snapshot=")
            && retained_error.contains("records: 1"),
        "{retained_error}"
    );
    let retained_owner = rig.writer.lifecycle.owner();
    assert!(
        retained_owner.operation(operation).is_some(),
        "the negative control observes the exact retained record"
    );
    assert_eq!(retained_owner.snapshot().records, 1);
    assert!(
        !first.is_finished(),
        "the retained operation remains live after the bounded wait"
    );

    super::test_wait::abort_and_reap_stage_task(
        first.handle_mut(),
        super::test_wait::LOCAL_WAIT_BOUND,
        "r13 withheld arrival cleanup",
        || f2_r13_stage_state(&rig, target, "r13 withheld arrival cleanup"),
    )
    .await;
    assert!(first.is_finished());
    drop(control.release);
    settle_f2_r13_negative(&rig, target, operation).await;
    assert_eq!(
        rig.authority_store.counts(),
        authority_at_stage,
        "abort/cleanup adds no authority write"
    );
    assert_eq!(
        rig.writer.store.puts(),
        puts_at_stage,
        "abort/cleanup adds no upload"
    );
    assert_eq!(
        rig.service.stats().publish_dispatched(),
        stats_at_stage.publish_dispatched(),
        "abort/cleanup adds no D04 dispatch"
    );
    assert_eq!(
        rig.service.stats().reconcile_dispatched(),
        stats_at_stage.reconcile_dispatched()
    );
    assert_eq!(
        rig.writer.fixture.root_get(&pointer_path).body,
        pointer_before,
        "aborted withheld publication writes no pointer"
    );
    assert!(rig.pointer().committed().is_none());
    rig.finish().await;
}

async fn run_r13_withheld_completion_negative_control() {
    let rig = F2RealRig::start_with_materializations("d05f2-r13-withheld-completion", 1).await;
    let assignment = rig.assignment();
    let pointer_path = rig.pointer_path();
    rig.renew_authority().await;
    assert_eq!(
        rig.writer.lifecycle.reconcile(assignment).await.unwrap(),
        WriterObservation::Empty
    );
    let pointer_before = rig.writer.fixture.root_get(&pointer_path).body;
    let opens_before = rig.writer.lifecycle.core_opens();
    let puts_before = rig.writer.store.puts();
    let authority_before = rig.authority_store.counts();
    let FaultControl {
        entered: _,
        arrived,
        release,
    } = rig.fault.arm_before_publish_with(false);
    let first_lifecycle = Arc::clone(&rig.writer.lifecycle);
    let target = assignment;
    let mut first = super::test_wait::OwnedTask::new(tokio::spawn(async move {
        first_lifecycle
            .operate_write(target, Some(real_insert_batch("a", "alpha")))
            .await
    }));
    if let Err(error) = await_f2_r13_arrival(
        &mut first,
        arrived,
        "r13 stalled completion arrival",
        F2_R13_STAGE_WAIT_BOUND,
        || f2_r13_stage_state(&rig, target, "r13 stalled completion arrival"),
    )
    .await
    {
        if !first.is_finished() {
            super::test_wait::abort_and_reap_stage_task(
                first.handle_mut(),
                super::test_wait::LOCAL_WAIT_BOUND,
                "r13 stalled completion arrival cleanup",
                || f2_r13_stage_state(&rig, target, "r13 stalled completion arrival cleanup"),
            )
            .await;
        }
        drop(release);
        panic!("{error}");
    }
    let operation = rig
        .writer
        .lifecycle
        .owner()
        .assignment_operations(target)
        .into_iter()
        .next()
        .expect("live stalled-completion operation identity must be available");
    let puts_at_stage = rig.writer.store.puts();
    let authority_at_stage = rig.authority_store.counts();
    let stats_at_stage = rig.service.stats();
    assert_eq!(
        rig.writer.lifecycle.core_opens(),
        opens_before,
        "no extra Core open before stalled completion"
    );
    assert!(
        puts_at_stage > puts_before,
        "prepared candidate uploads reached publish: before={puts_before} stage={puts_at_stage}"
    );
    assert_eq!(
        authority_at_stage, authority_before,
        "no authority write before stalled completion"
    );
    assert_eq!(authority_at_stage.1, 0, "no authority CAS before release");
    assert_eq!(stats_at_stage.publish_dispatched(), 0);
    assert_eq!(stats_at_stage.reconcile_dispatched(), 0);
    let owner = rig.writer.lifecycle.owner().snapshot();
    assert_eq!(owner.held.materialization_slots(), 1);
    assert!(owner.peak.materialization_slots() <= 1);

    let limit = Duration::from_millis(100);
    let error = tokio::time::timeout(
        Duration::from_secs(5),
        wait_f2_r13_stage(
            limit,
            "r13 stalled completion",
            || f2_r13_stage_state(&rig, target, "r13 stalled completion"),
            first.handle_mut(),
        ),
    )
    .await
    .expect("outer disposable safety watchdog must not fire before the inner stage bound")
    .expect_err("retained release must stall completion");
    assert!(
        error.contains("timed out")
            && error.contains("stage=r13 stalled completion")
            && error.contains("last_owner_snapshot=")
            && error.contains("materialization_slots: 1")
            && error.contains(&format!("core_opens={opens_before}"))
            && error.contains(&format!("uploads={puts_at_stage}"))
            && error.contains("creates=0")
            && error.contains("cas_swaps=0")
            && error.contains("publish_dispatched=0")
            && error.contains("reconcile_dispatched=0"),
        "{error}"
    );
    assert!(
        !first.is_finished(),
        "stalled completion operation remains live until cleanup"
    );
    assert_eq!(
        rig.writer
            .lifecycle
            .owner()
            .snapshot()
            .held
            .materialization_slots(),
        1
    );
    assert_eq!(rig.authority_store.counts(), authority_at_stage);
    assert_eq!(rig.writer.store.puts(), puts_at_stage);
    assert_eq!(rig.writer.lifecycle.core_opens(), opens_before);
    assert_eq!(
        rig.service.stats().publish_dispatched(),
        stats_at_stage.publish_dispatched()
    );
    assert_eq!(
        rig.service.stats().reconcile_dispatched(),
        stats_at_stage.reconcile_dispatched()
    );
    assert_eq!(
        rig.writer.fixture.root_get(&pointer_path).body,
        pointer_before,
        "stalled publication leaves the authoritative pointer unchanged"
    );

    super::test_wait::abort_and_reap_stage_task(
        first.handle_mut(),
        super::test_wait::LOCAL_WAIT_BOUND,
        "r13 stalled completion cleanup",
        || f2_r13_stage_state(&rig, target, "r13 stalled completion cleanup"),
    )
    .await;
    assert!(first.is_finished());
    drop(release);
    settle_f2_r13_negative(&rig, target, operation).await;
    assert_eq!(
        rig.authority_store.counts(),
        authority_at_stage,
        "abort/cleanup adds no authority write"
    );
    assert_eq!(
        rig.writer.store.puts(),
        puts_at_stage,
        "abort/cleanup adds no upload"
    );
    assert_eq!(
        rig.service.stats().publish_dispatched(),
        stats_at_stage.publish_dispatched(),
        "abort/cleanup adds no D04 dispatch"
    );
    assert_eq!(
        rig.service.stats().reconcile_dispatched(),
        stats_at_stage.reconcile_dispatched()
    );
    assert_eq!(
        rig.writer.fixture.root_get(&pointer_path).body,
        pointer_before,
        "aborted stalled publication writes no pointer"
    );
    assert!(rig.pointer().committed().is_none());
    rig.finish().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires owned three-member etcd and pinned RustFS; run tests/distributed/run-publication.sh"]
async fn writer_real_f2_r13_materialization_limit_and_same_shard_serialization() {
    run_r13_withheld_arrival_negative_control().await;
    run_r13_withheld_completion_negative_control().await;
    let rig = F2RealRig::start_with_materializations("d05f2-r13", 1).await;
    let assignment = rig.assignment();
    let pointer_path = rig.pointer_path();
    rig.renew_authority().await;
    assert_eq!(
        rig.writer.lifecycle.reconcile(assignment).await.unwrap(),
        WriterObservation::Empty
    );
    let opens = rig.writer.lifecycle.core_opens();
    let (arrived, release) = rig.fault.arm_before_publish();
    let first_lifecycle = Arc::clone(&rig.writer.lifecycle);
    let target = assignment;
    let mut first = super::test_wait::OwnedTask::new(tokio::spawn(async move {
        first_lifecycle
            .operate_write(target, Some(real_insert_batch("a", "alpha")))
            .await
    }));
    if let Err(error) = await_f2_r13_arrival(
        &mut first,
        arrived,
        "r13 first publication arrival",
        F2_R13_STAGE_WAIT_BOUND,
        || f2_r13_stage_state(&rig, target, "first publication arrival"),
    )
    .await
    {
        if !first.is_finished() {
            super::test_wait::abort_and_reap_stage_task(
                first.handle_mut(),
                F2_R13_STAGE_WAIT_BOUND,
                "r13 first publication arrival cleanup",
                || f2_r13_stage_state(&rig, target, "first publication arrival cleanup"),
            )
            .await;
        }
        panic!("{error}");
    }
    rig.renew_authority().await;
    assert_eq!(
        rig.writer
            .lifecycle
            .owner()
            .snapshot()
            .held
            .materialization_slots(),
        1
    );
    assert!(
        rig.writer
            .lifecycle
            .owner()
            .snapshot()
            .peak
            .materialization_slots()
            <= 1
    );
    assert_eq!(rig.authority_store.counts().1, 0);
    let puts_before = rig.writer.store.puts();
    use std::future::Future;
    use std::task::{Context, Poll};
    let waker = std::task::Waker::noop();
    let mut context = Context::from_waker(waker);
    let mut second = Box::pin(
        rig.writer
            .lifecycle
            .operate_write(target, Some(real_insert_batch("a2", "alpha2"))),
    );
    assert!(
        matches!(second.as_mut().poll(&mut context), Poll::Pending),
        "second same-shard operation must block at the lane lock"
    );
    assert_eq!(
        rig.writer.lifecycle.core_opens(),
        opens,
        "no extra Core open"
    );
    assert_eq!(
        rig.writer.store.puts(),
        puts_before,
        "no extra local upload"
    );
    assert_eq!(
        rig.authority_store.counts().1,
        0,
        "no extra authority CAS before release"
    );
    let authority_bytes_before = rig.writer.fixture.root_get(&pointer_path).body;
    release.send(()).expect("release first publish");
    let first_join = match wait_f2_r13_stage(
        F2_R13_STAGE_WAIT_BOUND,
        "r13 first publication completion",
        || f2_r13_stage_state(&rig, target, "first publication completion"),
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
                    F2_R13_STAGE_WAIT_BOUND,
                    "r13 first publication completion cleanup",
                    || f2_r13_stage_state(&rig, target, "first publication completion cleanup"),
                )
                .await;
            }
            panic!("{error}");
        }
    };
    let first_result = first_join.expect("first join").unwrap();
    assert!(matches!(
        first_result,
        WriterOperationOutcome::Confirmed { generation: 1, .. }
    ));
    let second_result = match wait_f2_r13_stage(
        F2_R13_STAGE_WAIT_BOUND,
        "r13 second publication completion",
        || f2_r13_stage_state(&rig, target, "second publication completion"),
        second,
    )
    .await
    {
        Ok(result) => result,
        Err(error) => panic!("{error}"),
    };
    assert!(matches!(
        second_result,
        Ok(WriterOperationOutcome::Confirmed { generation: 2, .. })
    ));
    assert_eq!(rig.authority_store.counts().1, 2);
    assert_eq!(
        rig.writer
            .lifecycle
            .owner()
            .snapshot()
            .held
            .materialization_slots(),
        0
    );
    let pointer = rig.pointer();
    assert_eq!(pointer.committed().unwrap().generation().get(), 2);
    let reader_workspace = temp_workspace("d05f2-r13-reader");
    let reader = rig.open_reader(&reader_workspace, &pointer).await;
    assert_eq!(query(&reader.snapshot(), "alpha"), vec!["a".to_owned()]);
    assert_eq!(query(&reader.snapshot(), "alpha2"), vec!["a2".to_owned()]);
    drop(reader);
    assert_eq!(
        rig.writer.fixture.root_get(&pointer_path).body,
        pointer.encode().unwrap()
    );
    assert_ne!(
        rig.writer.fixture.root_get(&pointer_path).body,
        authority_bytes_before,
        "two publications advanced the authoritative pointer bytes"
    );
    rig.finish().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires owned three-member etcd and pinned RustFS; run tests/distributed/run-publication.sh"]
async fn writer_real_f2_r14_cancellation_after_submission_and_cleanup_quarantine() {
    let rig = F2RealRig::start("d05f2-r14").await;
    let assignment = rig.assignment();
    let pointer_path = rig.pointer_path();
    rig.renew_authority().await;
    assert_eq!(
        rig.writer.lifecycle.reconcile(assignment).await.unwrap(),
        WriterObservation::Empty
    );
    let (arrived, release) = rig.fault.arm_after_publish();
    let worker = Arc::clone(&rig.writer.lifecycle);
    let target = assignment;
    let task = tokio::spawn(async move {
        worker
            .operate_write(target, Some(real_insert_batch("a", "alpha")))
            .await
    });
    arrived.await.expect("applied publish response parked");
    assert_eq!(rig.authority_store.counts().1, 1, "CAS applied once");
    let pointer = rig.pointer();
    assert_eq!(pointer.committed().unwrap().generation().get(), 1);
    let pointer_bytes = rig.writer.fixture.root_get(&pointer_path).body;
    assert_eq!(pointer_bytes, pointer.encode().unwrap());
    assert_eq!(workspace_entries(&rig.writer.workspace), 1);
    assert_eq!(
        rig.writer
            .lifecycle
            .owner()
            .snapshot()
            .held
            .materialization_slots(),
        1
    );
    rig.writer.lifecycle.fail_next_workspace_removal();
    rig.writer.lifecycle.cancel(assignment).unwrap();
    let result = task.await.expect("cancelled task join");
    assert_eq!(result.unwrap(), WriterOperationOutcome::OutcomeUnknown);
    assert_eq!(rig.authority_store.counts().1, 1);
    assert_eq!(
        rig.writer.fixture.root_get(&pointer_path).body,
        pointer_bytes
    );
    assert!(rig.writer.lifecycle.owner().snapshot().cleanup_pending);
    assert_eq!(workspace_entries(&rig.writer.workspace), 1);
    assert_eq!(
        rig.writer
            .lifecycle
            .owner()
            .snapshot()
            .held
            .materialization_slots(),
        1
    );
    assert_eq!(
        rig.writer
            .lifecycle
            .begin_new_work(assignment)
            .await
            .unwrap_err(),
        WriterError::CleanupPending
    );
    let _ = release.send(());

    // Failed cleanup remains quarantined; exact retry releases once only after
    // verified workspace removal, and the pending intent stays owned.
    rig.writer.lifecycle.fail_next_workspace_removal();
    assert_eq!(
        rig.writer.lifecycle.retry_cleanup(assignment).unwrap_err(),
        WriterError::CleanupPending
    );
    assert_eq!(workspace_entries(&rig.writer.workspace), 1);
    rig.writer.lifecycle.retry_cleanup(assignment).unwrap();
    assert_eq!(workspace_entries(&rig.writer.workspace), 0);
    assert!(!rig.writer.lifecycle.owner().snapshot().cleanup_pending);
    assert_eq!(
        rig.writer.lifecycle.owner().snapshot().held.writer_slots(),
        0
    );
    assert_eq!(
        rig.writer.fixture.root_get(&pointer_path).body,
        pointer_bytes
    );
    assert_ne!(
        rig.writer.lifecycle.status(assignment).observation,
        WriterObservation::Ready
    );
    rig.finish().await;
}
