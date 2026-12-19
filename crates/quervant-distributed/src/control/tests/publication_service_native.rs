//! D05-E native publication-authority application admission (N1–N5).
//!
//! These cases drive the real D01 leaf-fingerprint authenticator, the D05-A
//! pinned MVCC enrolment path, the real D04 Coordinator publication engine and
//! a real core-prepared candidate over a forwarding in-memory provider. The
//! only fakes are the independent MVCC control model and the counting provider
//! wrapper; no product codec, admission proof or reconciliation decision is
//! duplicated.
//!
//! This module is nested under `publication_g2` so it can reuse that suite's
//! forwarding provider and candidate fixtures without changing their behaviour.

use std::sync::Arc;
use std::sync::atomic::Ordering;

use quervant_core::analysis::AnalyzerRegistry;
use quervant_core::index::IndexLimits;
use quervant_core::remote::{
    ExternalPublicationWriter, PreparationOutcome, PreparedGeneration, RemoteBaseGeneration,
    RemoteConfig,
};
use quervant_objectstore::{FakeObjectStore, ObjectStore, ObjectStoreCapabilities};

use super::*;
use crate::catalog::codec::{GrantAllocation, PHASE_RECONCILING, RecoveryControl};
use crate::catalog::{LogicalShardId, RoutingTopology};
use crate::enrollment::{EnrollmentEntry, EnrollmentRoster};
use crate::publication::{
    PublicationIntent, PublicationPointer, PublicationVerifier, RecoveryOperationId,
    canonical_data_prefix,
};
use crate::service::admission::AuthRegistry;
use crate::service::application::{
    ApplicationConfigError, ApplicationOutcome, AuthorityScope, PublicationCallResult,
    PublicationService, RenewalOutcome,
};
use crate::service::{
    ApplicationMethod, CAP_PUBLISH_GENERATION_V1, CAP_RECONCILE_PUBLICATION_V1, HeaderInput,
    PeerBinding, RequestId, ServiceRole,
};

// ---------------------------------------------------------------------------
// Fixture.
// ---------------------------------------------------------------------------

fn other_shard() -> LogicalShardId {
    RoutingTopology::new(2)
        .unwrap()
        .shard(cid(), id1(), 1)
        .unwrap()
}

fn leaf_for(tag: u8) -> Vec<u8> {
    format!("publication-service-leaf-{tag}").into_bytes()
}

fn fingerprint_of(leaf: &[u8]) -> [u8; 32] {
    use sha2::{Digest, Sha256};
    let digest = Sha256::digest(leaf);
    let mut out = [0u8; 32];
    out.copy_from_slice(&digest);
    out
}

fn header(capability: u32, id: u8) -> HeaderInput {
    header_with_timeout(capability, id, 5_000)
}

fn header_with_timeout(capability: u32, id: u8, timeout_ms: u32) -> HeaderInput {
    HeaderInput {
        request_id: vec![id; 16],
        supported_versions: vec![1],
        required_capabilities: vec![capability],
        optional_capabilities: Vec::new(),
        timeout_ms,
    }
}

fn unchanged_header(capability: u32, id: u8) -> HeaderInput {
    header(capability, id)
}

struct FailingActivationProbe;

impl crate::control::activation::ActivationProbe for FailingActivationProbe {
    fn observe<'a>(
        &'a self,
        _request: &'a crate::control::lifecycle::LifecycleRequest,
        _timeout: std::time::Duration,
        _cancel: &'a tokio_util::sync::CancellationToken,
    ) -> std::pin::Pin<
        Box<
            dyn std::future::Future<Output = crate::control::lifecycle::LifecycleResult>
                + Send
                + 'a,
        >,
    > {
        Box::pin(async { crate::control::lifecycle::LifecycleResult::Unavailable })
    }
}

struct FailingActivationPointer;

impl crate::control::placement::PointerReader for FailingActivationPointer {
    fn read<'a>(
        &'a self,
        _shard: LogicalShardId,
    ) -> std::pin::Pin<
        Box<
            dyn std::future::Future<
                    Output = crate::control::ControlResult<crate::publication::PublicationPointer>,
                > + Send
                + 'a,
        >,
    > {
        Box::pin(async { Err(crate::control::ControlError::MissingAuthority) })
    }
}

pub(super) struct NativeRig {
    model: Arc<Mutex<Model>>,
    connector: FakeConnector,
    node: NodeDriver<FakeConnector>,
    pub(super) service: Arc<PublicationService<FakeConnector, CountingStore>>,
    raw: Arc<FakeObjectStore>,
    objects: Arc<CountingStore>,
    roster: EnrollmentRoster,
    leaves: [Vec<u8>; 3],
    fingerprints: [[u8; 32]; 3],
    workspaces: Vec<std::path::PathBuf>,
}

impl NativeRig {
    async fn ready(name: &str) -> Self {
        Self::ready_with_leaves(name, [leaf_for(1), leaf_for(2), leaf_for(3)]).await
    }

    pub(super) async fn ready_with_leaves(name: &str, leaves: [Vec<u8>; 3]) -> Self {
        let (model, _seed) = model_with_catalog(1);
        let connector = FakeConnector::new(Arc::clone(&model));
        bootstrap(&connector).await;

        let fingerprints = [
            fingerprint_of(&leaves[0]),
            fingerprint_of(&leaves[1]),
            fingerprint_of(&leaves[2]),
        ];
        let roster = EnrollmentRoster::new(
            cid(),
            NATIVE,
            vec![
                EnrollmentEntry::new(
                    "writer-node",
                    fingerprints[0],
                    NodeId::new(1).unwrap(),
                    Incarnation::new(1).unwrap(),
                    ServiceRole::SearchNode,
                )
                .unwrap(),
                EnrollmentEntry::new(
                    "writer-node-next",
                    fingerprints[1],
                    NodeId::new(1).unwrap(),
                    Incarnation::new(2).unwrap(),
                    ServiceRole::SearchNode,
                )
                .unwrap(),
            ],
        )
        .unwrap();

        let local_profile = profile(1, 1, RoleMask::BOTH, 2, 2, 1);
        let mut coord = guarded_coord(
            connector.clone(),
            roster.clone(),
            &[local_profile],
            TestPlacement::new(),
        );
        assert!(matches!(
            coord.tick().await.unwrap(),
            CoordinatorTick::Acquired { .. }
        ));
        assert_eq!(
            coord.configure_node(local_profile).await.unwrap(),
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
        assert!(matches!(
            node.tick().await.unwrap(),
            NodeTick::Registered { incarnation } if incarnation == Incarnation::new(1).unwrap()
        ));
        for _ in 0..8 {
            if matches!(coord.tick().await.unwrap(), CoordinatorTick::Changed { .. }) {
                break;
            }
        }
        assert_eq!(
            coord.bootstrap_enrollment().await.unwrap(),
            ChangeOutcome::Changed
        );
        assert_eq!(
            coord
                .enrol_node(NodeId::new(1).unwrap(), Incarnation::new(1).unwrap())
                .await
                .unwrap(),
            ChangeOutcome::Changed
        );
        // The writer intent demanded during the first ticks could not commit
        // before the binding existed; fresh ticks must commit it now.
        for _ in 0..8 {
            if matches!(coord.tick().await.unwrap(), CoordinatorTick::Changed { .. }) {
                break;
            }
        }
        let view = read_view(&connector).await;
        assert!(
            view.managed()[0].shards()[0].writer().is_some(),
            "guarded setup must assign a writer"
        );

        let raw = Arc::new(FakeObjectStore::new(
            ObjectStoreCapabilities::IMMUTABLE_BASELINE.with_conditional_versioned_update(true),
        ));
        let key = crate::publication::pointer_key(shard()).unwrap();
        raw.insert_raw(
            &key,
            &PublicationPointer::initial(shard()).encode().unwrap(),
        );
        let objects = Arc::new(CountingStore::new(Arc::clone(&raw)));

        let operation = provisioning_op(0x91);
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
                .finish_provisioning(id1(), operation, op(0x92), objects.as_ref())
                .await
                .unwrap(),
            FinishOutcome::Provisioned
        );
        let allocated = coord
            .allocate_writer_grant(shard(), objects.as_ref())
            .await
            .unwrap();
        assert_eq!(allocated.grant_id(), grant(1));
        assert_eq!(
            coord
                .install_owner(shard(), allocated.grant_id(), objects.as_ref())
                .await
                .unwrap()
                .owner(),
            owner_at(1, 1, 1)
        );

        let scope = AuthorityScope::new(cid(), NATIVE, shard()).unwrap();
        let bindings = vec![
            PeerBinding::new(fingerprints[0], "writer-node", ServiceRole::SearchNode).unwrap(),
            PeerBinding::new(fingerprints[1], "writer-node-next", ServiceRole::SearchNode).unwrap(),
            // A valid D01 identity with the wrong role for this surface.
            PeerBinding::new(
                fingerprints[2],
                "coordinator-extra",
                ServiceRole::Coordinator,
            )
            .unwrap(),
        ];
        let service = Arc::new(
            PublicationService::new(
                bindings,
                coord,
                scope,
                Arc::clone(&objects),
                PublicationVerifier::new(temp_workspace(name)),
            )
            .unwrap()
            .with_activation(
                Arc::new(FailingActivationProbe),
                Arc::new(FailingActivationPointer),
            ),
        );
        objects.reset();
        Self {
            model,
            connector,
            node,
            service,
            raw,
            objects,
            roster,
            leaves,
            fingerprints,
            workspaces: Vec::new(),
        }
    }

    pub(super) fn etcd_image(
        &self,
    ) -> (
        i64,
        std::collections::BTreeMap<Vec<u8>, crate::catalog::kv::KvPair>,
    ) {
        model_image(&self.model.lock().unwrap())
    }

    pub(super) fn seed_raw_bytes(&self, key: &quervant_objectstore::ObjectKey, bytes: &[u8]) {
        self.raw.insert_raw(key, bytes);
    }

    pub(super) fn object_counts(&self) -> (u64, u64, u64) {
        self.objects.counts()
    }

    pub(super) fn object_mutations(&self) -> (u64, u64, u64) {
        self.objects.mutations()
    }

    pub(super) fn stats(&self) -> crate::service::application::ApplicationStatsSnapshot {
        self.service.stats()
    }

    pub(super) fn active_work(&self) -> u64 {
        self.service.active_work()
    }

    pub(super) fn pointer_bytes(&self) -> Vec<u8> {
        self.raw
            .object(&crate::publication::pointer_key(shard()).unwrap())
            .expect("canonical pointer")
    }

    pub(super) fn pointer(&self) -> PublicationPointer {
        PublicationPointer::decode(&self.pointer_bytes(), shard()).unwrap()
    }

    pub(super) async fn prepare(
        &mut self,
        base: RemoteBaseGeneration,
        key: &str,
        value: i64,
    ) -> PreparedGeneration {
        let workspace = temp_workspace(&format!("service-writer-{key}"));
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

    pub(super) fn attempt(
        &self,
        expected_revision: u64,
        base: RemoteBaseGeneration,
        candidate: &PreparedGeneration,
        publication_byte: u8,
    ) -> PublishAttempt {
        PublishAttempt::new(
            shard(),
            grant(1).recovery_generation(),
            grant(1),
            revision(expected_revision),
            base,
            candidate.candidate().clone(),
            publication(publication_byte),
        )
        .unwrap()
    }

    pub(super) fn current_committed(&self) -> crate::publication::CommittedGeneration {
        self.pointer().committed().expect("committed generation")
    }

    pub(super) async fn publish(
        &self,
        leaf: &[u8],
        header: &HeaderInput,
        attempt: PublishAttempt,
    ) -> Result<ApplicationOutcome, crate::service::ServiceError> {
        self.service
            .publish_generation(Some(leaf), header, None, attempt)
            .await
    }

    pub(super) async fn reconcile(
        &self,
        leaf: &[u8],
        header: &HeaderInput,
        intent: PublicationIntent,
    ) -> Result<ApplicationOutcome, crate::service::ServiceError> {
        self.service
            .reconcile_publication(Some(leaf), header, None, intent)
            .await
    }

    pub(super) fn model_value(&self, key: &[u8]) -> Option<Vec<u8>> {
        self.model
            .lock()
            .unwrap()
            .current(key)
            .map(|version| version.value.clone())
    }

    /// Safe numeric leader-key observation for child-side proof diagnostics.
    pub(super) fn leader_key_observation(&self) -> (u64, u64, u64, u64) {
        let key = leader_key();
        let model = self.model.lock().unwrap();
        let Some(version) = model.current(&key) else {
            return (0, 0, 0, 0);
        };
        let lease = u64::try_from(version.lease).unwrap_or(0);
        match crate::control::decode_leader(&version.value, cid().as_bytes(), NATIVE) {
            Ok(record) => (
                1,
                lease,
                u64::try_from(record.lease_id).unwrap_or(0),
                record.term.get(),
            ),
            Err(_) => (1, lease, 0, 0),
        }
    }

    pub(super) fn seed_model(&self, key: &[u8], bytes: &[u8]) {
        let at = self.model.lock().unwrap().revision + 1;
        self.model
            .lock()
            .unwrap()
            .put_at(at, key.to_vec(), bytes.to_vec(), 0);
    }

    /// Replace the current value in place without changing its MVCC metadata.
    /// This is disposable test-fixture setup for a corrupt reverse index.
    pub(super) fn overwrite_model_value(&self, key: &[u8], bytes: &[u8]) {
        let mut model = self.model.lock().unwrap();
        let versions = model.data.get_mut(key).expect("model key");
        let last = versions.last_mut().expect("model version");
        last.value = bytes.to_vec();
    }

    pub(super) fn allocation(&self) -> GrantAllocation {
        GrantAllocation::decode(
            &self
                .model_value(&crate::catalog::store::grant_key(shard()))
                .expect("allocation"),
        )
        .unwrap()
    }

    pub(super) fn seed_allocation(&self, allocation: &GrantAllocation) {
        self.seed_model(
            &crate::catalog::store::grant_key(shard()),
            &allocation.encode().unwrap(),
        );
    }

    pub(super) fn seed_gate(&self, gate: &RecoveryControl) {
        self.seed_model(
            &crate::catalog::store::recovery_key(shard()),
            &gate.encode().unwrap(),
        );
    }

    pub(super) fn expire_node_lease(&self) {
        let key = live_key(NodeId::new(1).unwrap());
        let model = self.model.lock().unwrap();
        let lease = model.current(&key).map(|version| version.lease);
        drop(model);
        if let Some(lease) = lease {
            self.model.lock().unwrap().expire(lease);
        }
    }

    pub(super) fn expire_leader_lease(&self) {
        let key = leader_key();
        let model = self.model.lock().unwrap();
        let lease = model.current(&key).map(|version| version.lease);
        drop(model);
        if let Some(lease) = lease {
            self.model.lock().unwrap().expire(lease);
        }
    }

    /// Replace the durable leader record value in place with a valid record
    /// naming another coordinator while leaving the old leader key present.
    pub(super) fn overwrite_leader_coordinator(&self, coordinator: u64) {
        let key = leader_key();
        let mut model = self.model.lock().unwrap();
        let versions = model.data.get_mut(&key).expect("leader key");
        let last = versions.last_mut().expect("leader version");
        let record = crate::control::decode_leader(&last.value, &CID_BYTES, NATIVE)
            .expect("decode leader record");
        let changed = crate::control::types::LeaderRecord {
            coordinator_id: crate::control::CoordinatorId::new(coordinator).unwrap(),
            ..record
        };
        last.value = crate::control::codec::encode_leader(&CID_BYTES, NATIVE, changed);
    }

    pub(super) async fn takeover_to_incarnation_two(&mut self) {
        let mut coordinator = self.service.coordinator_for_test().lock().await;
        self.node.leave().await.unwrap();
        assert!(matches!(
            self.node.tick().await.unwrap(),
            NodeTick::Registered { incarnation } if incarnation == Incarnation::new(2).unwrap()
        ));
        // Enrol the new incarnation before the guarded planner can commit the
        // writer intent for it.
        assert_eq!(
            coordinator
                .enrol_node(NodeId::new(1).unwrap(), Incarnation::new(2).unwrap())
                .await
                .unwrap(),
            ChangeOutcome::Changed
        );
        for _ in 0..40 {
            let _ = coordinator.tick().await;
            let view = read_view(&self.connector).await;
            if view.managed()[0].shards()[0]
                .writer()
                .is_some_and(|writer| writer.incarnation().get() == 2)
            {
                break;
            }
        }
        let view = read_view(&self.connector).await;
        assert!(
            view.managed()[0].shards()[0]
                .writer()
                .is_some_and(|writer| writer.incarnation().get() == 2),
            "writer reassignment after restart"
        );
        let allocated = coordinator
            .allocate_writer_grant(shard(), self.objects.as_ref())
            .await
            .unwrap();
        assert_eq!(allocated.epoch().get(), 2);
        assert_eq!(
            coordinator
                .install_owner(shard(), allocated.grant_id(), self.objects.as_ref())
                .await
                .unwrap()
                .owner(),
            owner_at(1, 2, 2)
        );
    }

    pub(super) async fn revoke_incarnation_one(&mut self) {
        let mut coordinator = self.service.coordinator_for_test().lock().await;
        assert_eq!(
            coordinator
                .revoke_node(NodeId::new(1).unwrap(), Incarnation::new(1).unwrap())
                .await
                .unwrap(),
            ChangeOutcome::Changed
        );
    }

    pub(super) async fn gen2_publish(&mut self) -> crate::publication::CommittedGeneration {
        let committed = self.current_committed();
        let base_generation =
            RemoteGeneration::new(committed.generation().get(), committed.manifest()).unwrap();
        let base = RemoteBaseGeneration::Committed(base_generation.clone());
        let prepared = self
            .prepare(RemoteBaseGeneration::Committed(base_generation), "b", 2)
            .await;
        let attempt = PublishAttempt::new(
            shard(),
            recovery(1),
            grant(2),
            revision(self.pointer().revision().get()),
            base,
            prepared.candidate().clone(),
            publication(0xb2),
        )
        .unwrap();
        let outcome = self
            .publish(
                &self.leaves[1].clone(),
                &header(CAP_PUBLISH_GENERATION_V1, 0x22),
                attempt,
            )
            .await
            .expect("gen2 admitted");
        match outcome.result() {
            PublicationCallResult::Completed(ReconcileOutcome::CommittedCurrent) => {}
            other => panic!("expected gen2 CommittedCurrent, got {other:?}"),
        }
        self.current_committed()
    }
}

impl Drop for NativeRig {
    fn drop(&mut self) {
        for workspace in &self.workspaces {
            let _ = std::fs::remove_dir_all(workspace);
        }
        let _ = std::fs::remove_dir_all(self.service.scope().shard().cluster().to_string());
    }
}

fn completed(outcome: &ApplicationOutcome) -> &PublicationCallResult {
    outcome.result()
}

// ---------------------------------------------------------------------------
// N1 — authentication, role, capability, scope and binding before dispatch.
// ---------------------------------------------------------------------------

#[tokio::test]
async fn publication_service_n1_refusals_happen_before_the_counted_dispatch() {
    let mut rig = NativeRig::ready("n1-refusals").await;
    let prepared = rig.prepare(RemoteBaseGeneration::Empty, "a", 1).await;
    let attempt = rig.attempt(
        rig.pointer().revision().get(),
        RemoteBaseGeneration::Empty,
        &prepared,
        0xa1,
    );
    let before = rig.etcd_image();
    let pointer_before = rig.pointer_bytes();

    // Unknown leaf: no enrolled binding.
    let error = rig
        .publish(
            b"unknown-leaf",
            &header(CAP_PUBLISH_GENERATION_V1, 0x01),
            attempt.clone(),
        )
        .await
        .expect_err("unknown leaf");
    assert_eq!(error.code(), crate::service::ErrorCode::Unauthenticated);
    assert_eq!(rig.service.stats().publish_dispatched(), 0);
    assert_eq!(rig.objects.counts(), (0, 0, 0));

    // Correct leaf, wrong role: authenticated but forbidden for this surface.
    let wrong_role = rig
        .publish(
            &rig.leaves[2].clone(),
            &header(CAP_PUBLISH_GENERATION_V1, 0x02),
            attempt.clone(),
        )
        .await;
    assert_eq!(
        wrong_role.err().map(|error| error.code()),
        Some(crate::service::ErrorCode::Forbidden)
    );

    // Wrong method capability and wrong version.
    let wrong_capability = rig
        .publish(
            &rig.leaves[0].clone(),
            &header(CAP_RECONCILE_PUBLICATION_V1, 0x03),
            attempt.clone(),
        )
        .await
        .expect_err("wrong capability");
    assert_eq!(
        wrong_capability.code(),
        crate::service::ErrorCode::UnsupportedRequiredCapability
    );
    let mut version_two = header(CAP_PUBLISH_GENERATION_V1, 0x04);
    version_two.supported_versions = vec![2];
    let wrong_version = rig
        .publish(&rig.leaves[0].clone(), &version_two, attempt.clone())
        .await
        .expect_err("wrong version");
    assert_eq!(
        wrong_version.code(),
        crate::service::ErrorCode::IncompatibleProtocol
    );

    // Wrong shard: refused before any Coordinator turn.
    let wrong_shard = PublishAttempt::new(
        other_shard(),
        grant(1).recovery_generation(),
        grant(1),
        revision(1),
        RemoteBaseGeneration::Empty,
        prepared.candidate().clone(),
        publication(0xa2),
    )
    .unwrap();
    let wrong_shard_error = rig
        .publish(
            &rig.leaves[0].clone(),
            &header(CAP_PUBLISH_GENERATION_V1, 0x05),
            wrong_shard,
        )
        .await
        .expect_err("wrong shard");
    assert_eq!(
        wrong_shard_error.code(),
        crate::service::ErrorCode::Forbidden
    );

    assert_eq!(rig.service.stats().publish_dispatched(), 0);
    assert_eq!(rig.service.stats().gate_busy(), 0);
    assert_eq!(rig.objects.counts(), (0, 0, 0));
    assert_eq!(rig.etcd_image(), before);
    assert_eq!(rig.pointer_bytes(), pointer_before);

    // The single corrected input with identical prior state reaches dispatch
    // exactly once and publishes.
    let outcome = rig
        .publish(
            &rig.leaves[0].clone(),
            &header(CAP_PUBLISH_GENERATION_V1, 0x06),
            attempt,
        )
        .await
        .expect("corrected input admitted");
    assert!(
        matches!(
            completed(&outcome),
            PublicationCallResult::Completed(ReconcileOutcome::CommittedCurrent)
        ),
        "outcome: {outcome:?}"
    );
    assert_eq!(rig.service.stats().publish_dispatched(), 1);
    assert_eq!(rig.objects.swaps.load(Ordering::SeqCst), 1);
    assert_eq!(outcome.request_id(), RequestId::new(&[0x06; 16]).unwrap());
    assert_eq!(outcome.capability(), CAP_PUBLISH_GENERATION_V1);
}

#[tokio::test]
async fn publication_service_n1_revoked_and_malformed_bindings_never_dispatch() {
    let mut rig = NativeRig::ready("n1-revoked").await;
    let prepared = rig.prepare(RemoteBaseGeneration::Empty, "a", 1).await;
    let attempt = rig.attempt(
        rig.pointer().revision().get(),
        RemoteBaseGeneration::Empty,
        &prepared,
        0xa1,
    );

    // A valid, unrevoked binding first proves the positive control.
    let positive = rig
        .publish(
            &rig.leaves[0].clone(),
            &header(CAP_PUBLISH_GENERATION_V1, 0x11),
            attempt.clone(),
        )
        .await
        .expect("positive control");
    assert!(matches!(
        completed(&positive),
        PublicationCallResult::Completed(ReconcileOutcome::CommittedCurrent)
    ));
    assert_eq!(rig.service.stats().publish_dispatched(), 1);
    rig.objects.reset();

    // Revocation is append-only; the same authenticated caller is now refused
    // before dispatch and no durable state changes.
    rig.revoke_incarnation_one().await;
    let before = rig.etcd_image();
    let pointer_before = rig.pointer_bytes();
    let revoked = rig
        .publish(
            &rig.leaves[0].clone(),
            &header(CAP_PUBLISH_GENERATION_V1, 0x12),
            attempt,
        )
        .await
        .expect_err("revoked binding");
    assert_eq!(
        revoked.code(),
        crate::service::ErrorCode::Forbidden,
        "revocation is a definite binding refusal"
    );
    assert_eq!(rig.service.stats().publish_dispatched(), 1);
    assert_eq!(rig.objects.counts(), (0, 0, 0));
    assert_eq!(rig.etcd_image(), before);
    assert_eq!(rig.pointer_bytes(), pointer_before);

    // Malformed reverse index: a corrupted leaf-index value must fail closed
    // before dispatch and must not be repaired by the service.
    let mut corrupted = NativeRig::ready("n1-malformed").await;
    let prepared = corrupted.prepare(RemoteBaseGeneration::Empty, "a", 1).await;
    let attempt = corrupted.attempt(
        corrupted.pointer().revision().get(),
        RemoteBaseGeneration::Empty,
        &prepared,
        0xa1,
    );
    let leaf_key = crate::enrollment::leaf_key(&CID_BYTES, &corrupted.fingerprints[0]);
    let original = corrupted.model_value(&leaf_key).unwrap();
    corrupted.overwrite_model_value(&leaf_key, &[0u8; 8]);
    let before = corrupted.etcd_image();
    let error = corrupted
        .publish(
            &corrupted.leaves[0].clone(),
            &header(CAP_PUBLISH_GENERATION_V1, 0x13),
            attempt.clone(),
        )
        .await
        .expect_err("malformed reverse index");
    assert_eq!(error.code(), crate::service::ErrorCode::Forbidden);
    assert_eq!(corrupted.service.stats().publish_dispatched(), 0);
    assert_eq!(corrupted.objects.counts(), (0, 0, 0));
    assert_eq!(corrupted.etcd_image(), before);

    // Repairing only the malformed index reaches dispatch with no other change.
    corrupted.overwrite_model_value(&leaf_key, &original);
    let repaired = corrupted
        .publish(
            &corrupted.leaves[0].clone(),
            &header(CAP_PUBLISH_GENERATION_V1, 0x14),
            attempt,
        )
        .await
        .expect("repaired binding");
    assert!(matches!(
        completed(&repaired),
        PublicationCallResult::Completed(ReconcileOutcome::CommittedCurrent)
    ));
    assert_eq!(corrupted.service.stats().publish_dispatched(), 1);
}

// ---------------------------------------------------------------------------
// N2 — D04 admission is still independent after outer acceptance.
// ---------------------------------------------------------------------------

#[tokio::test]
async fn publication_service_n2_outer_acceptance_does_not_weaken_d04_admission() {
    let mut rig = NativeRig::ready("n2-d04").await;
    let prepared = rig.prepare(RemoteBaseGeneration::Empty, "a", 1).await;
    let attempt = rig.attempt(
        rig.pointer().revision().get(),
        RemoteBaseGeneration::Empty,
        &prepared,
        0xa1,
    );
    let outcome = rig
        .publish(
            &rig.leaves[0].clone(),
            &header(CAP_PUBLISH_GENERATION_V1, 0x21),
            attempt,
        )
        .await
        .expect("first publication");
    assert!(
        matches!(
            completed(&outcome),
            PublicationCallResult::Completed(ReconcileOutcome::CommittedCurrent)
        ),
        "outcome: {outcome:?}"
    );
    assert_eq!(rig.service.stats().publish_dispatched(), 1);
    assert_eq!(rig.objects.swaps.load(Ordering::SeqCst), 1);
    let pointer_before = rig.pointer_bytes();

    // Changed durable grant: outer issuance succeeds, D04 admission refuses
    // before any candidate verification, metadata create or CAS.
    let mut allocation = rig.allocation();
    let record = allocation.grant.as_mut().expect("populated grant");
    record.assignment_revision += 1;
    rig.seed_allocation(&allocation);
    let base = RemoteBaseGeneration::Committed(prepared.candidate().clone());
    let prepared_two = rig.prepare(base.clone(), "b", 2).await;
    let attempt = rig.attempt(rig.pointer().revision().get(), base, &prepared_two, 0xb2);
    let etcd_before = rig.etcd_image();
    rig.objects.reset();
    let outcome = rig
        .publish(
            &rig.leaves[0].clone(),
            &header(CAP_PUBLISH_GENERATION_V1, 0x22),
            attempt.clone(),
        )
        .await
        .expect("outer acceptance");
    assert!(matches!(
        completed(&outcome),
        PublicationCallResult::Failed(PublishError::NotAdmitted(
            AdmissionFailure::Grant | AdmissionFailure::Assignment
        ))
    ));
    assert_eq!(rig.service.stats().publish_dispatched(), 2, "one dispatch");
    assert_eq!(rig.objects.counts(), (0, 0, 0), "no CAS and no create");
    assert_eq!(rig.pointer_bytes(), pointer_before);
    assert_eq!(
        rig.etcd_image(),
        etcd_before,
        "D04 admission writes no etcd"
    );

    // Closed recovery gate: D04 refuses before any provider write.
    let mut closed = NativeRig::ready("n2-closed-gate").await;
    let prepared = closed.prepare(RemoteBaseGeneration::Empty, "a", 1).await;
    let attempt = closed.attempt(
        closed.pointer().revision().get(),
        RemoteBaseGeneration::Empty,
        &prepared,
        0xa1,
    );
    let operation = RecoveryOperationId::from_source(recovery(1)).unwrap();
    let gate =
        RecoveryControl::operational(shard(), PHASE_RECONCILING, *operation.as_bytes()).unwrap();
    closed.seed_gate(&gate);
    let pointer_before = closed.pointer_bytes();
    let outcome = closed
        .publish(
            &closed.leaves[0].clone(),
            &header(CAP_PUBLISH_GENERATION_V1, 0x23),
            attempt,
        )
        .await
        .expect("outer acceptance");
    assert!(matches!(
        completed(&outcome),
        PublicationCallResult::Failed(PublishError::NotAdmitted(
            AdmissionFailure::Gate | AdmissionFailure::Authority
        ))
    ));
    assert_eq!(closed.service.stats().publish_dispatched(), 1);
    assert_eq!(closed.objects.counts(), (0, 0, 0));
    assert_eq!(closed.pointer_bytes(), pointer_before);

    // Invalid candidate: the independently verified core generation fails
    // before metadata or CAS.
    let mut corrupt = NativeRig::ready("n2-corrupt").await;
    let prepared = corrupt.prepare(RemoteBaseGeneration::Empty, "a", 1).await;
    let attempt = corrupt.attempt(
        corrupt.pointer().revision().get(),
        RemoteBaseGeneration::Empty,
        &prepared,
        0xa1,
    );
    let manifest_key = candidate_manifest_key(prepared.candidate());
    corrupt.raw.insert_raw(&manifest_key, b"not-a-manifest");
    let pointer_before = corrupt.pointer_bytes();
    let outcome = corrupt
        .publish(
            &corrupt.leaves[0].clone(),
            &header(CAP_PUBLISH_GENERATION_V1, 0x24),
            attempt,
        )
        .await
        .expect("outer acceptance");
    assert!(matches!(
        completed(&outcome),
        PublicationCallResult::Failed(PublishError::Candidate(_))
    ));
    assert_eq!(corrupt.service.stats().publish_dispatched(), 1);
    assert_eq!(corrupt.objects.counts(), (0, 0, 0));
    assert_eq!(corrupt.pointer_bytes(), pointer_before);

    // Stale live membership: the outer issuer refuses before dispatch and the
    // durable image is untouched.
    let mut stale = NativeRig::ready("n2-stale-live").await;
    let prepared = stale.prepare(RemoteBaseGeneration::Empty, "a", 1).await;
    let attempt = stale.attempt(
        stale.pointer().revision().get(),
        RemoteBaseGeneration::Empty,
        &prepared,
        0xa1,
    );
    stale.expire_node_lease();
    let pointer_before = stale.pointer_bytes();
    let etcd_before = stale.etcd_image();
    let error = stale
        .publish(
            &stale.leaves[0].clone(),
            &header(CAP_PUBLISH_GENERATION_V1, 0x25),
            attempt,
        )
        .await
        .expect_err("stale live membership");
    assert_eq!(error.code(), crate::service::ErrorCode::Forbidden);
    assert_eq!(stale.service.stats().publish_dispatched(), 0);
    assert_eq!(stale.objects.counts(), (0, 0, 0));
    assert_eq!(stale.pointer_bytes(), pointer_before);
    assert_eq!(stale.etcd_image(), etcd_before);
}

// ---------------------------------------------------------------------------
// N3 — historical reconciliation after takeover.
// ---------------------------------------------------------------------------

#[tokio::test]
async fn publication_service_n3_original_owner_reconciles_after_takeover() {
    let mut rig = NativeRig::ready("n3-history").await;
    let prepared = rig.prepare(RemoteBaseGeneration::Empty, "a", 1).await;
    let attempt_one = rig.attempt(
        rig.pointer().revision().get(),
        RemoteBaseGeneration::Empty,
        &prepared,
        0xa1,
    );
    let first = rig
        .publish(
            &rig.leaves[0].clone(),
            &header(CAP_PUBLISH_GENERATION_V1, 0x31),
            attempt_one.clone(),
        )
        .await
        .expect("gen1");
    assert!(matches!(
        completed(&first),
        PublicationCallResult::Completed(ReconcileOutcome::CommittedCurrent)
    ));
    let intent_one = PublicationIntent::new(attempt_one.clone(), rig_owner(&rig, 1, 1, 1)).unwrap();
    let intent_key =
        crate::publication::intent_key(shard(), generation(1), attempt_one.publication_id())
            .unwrap();

    // A successor owner/generation is installed and published through the same
    // real Coordinator. The original incarnation remains durably bound and
    // unrevoked but is no longer the current writer.
    rig.takeover_to_incarnation_two().await;
    let _gen2 = rig.gen2_publish().await;
    let pointer_before = rig.pointer_bytes();
    let etcd_before = rig.etcd_image();
    rig.objects.reset();

    // Exact original intent after takeover: historical confirmation, no writes.
    let outcome = rig
        .reconcile(
            &rig.leaves[0].clone(),
            &unchanged_header(CAP_RECONCILE_PUBLICATION_V1, 0x32),
            intent_one.clone(),
        )
        .await
        .expect("historical reconcile");
    assert!(matches!(
        completed(&outcome),
        PublicationCallResult::Completed(ReconcileOutcome::CommittedHistorical)
    ));
    assert_eq!(outcome.capability(), CAP_RECONCILE_PUBLICATION_V1);
    assert_eq!(rig.service.stats().reconcile_dispatched(), 1);
    assert_eq!(rig.objects.counts(), (0, 0, 0));
    assert_eq!(rig.pointer_bytes(), pointer_before);
    assert_eq!(rig.etcd_image(), etcd_before);

    // Missing QINT: unknown, and the CURRENT observation is never reached.
    rig.objects.reset();
    rig.raw.delete(&intent_key).await.unwrap();
    let reads_before = rig.objects.versioned_reads();
    let outcome = rig
        .reconcile(
            &rig.leaves[0].clone(),
            &unchanged_header(CAP_RECONCILE_PUBLICATION_V1, 0x33),
            intent_one.clone(),
        )
        .await
        .expect("missing intent");
    assert!(matches!(
        completed(&outcome),
        PublicationCallResult::Completed(ReconcileOutcome::OutcomeUnknown)
    ));
    assert_eq!(
        rig.objects.versioned_reads(),
        reads_before,
        "missing QINT returns before any CURRENT read"
    );
    assert_eq!(rig.objects.counts(), (0, 0, 0));

    // Different canonical bytes under the same key with the same owner: an
    // identity conflict, still before CURRENT/history access.
    let different_attempt = rig.attempt(
        attempt_one.expected_revision().get(),
        RemoteBaseGeneration::Empty,
        &prepared,
        0xa2,
    );
    let different_intent =
        PublicationIntent::new(different_attempt, rig_owner(&rig, 1, 1, 1)).unwrap();
    rig.raw
        .insert_raw(&intent_key, &different_intent.encode().unwrap());
    rig.objects.reset();
    let reads_before = rig.objects.versioned_reads();
    let outcome = rig
        .reconcile(
            &rig.leaves[0].clone(),
            &unchanged_header(CAP_RECONCILE_PUBLICATION_V1, 0x34),
            intent_one.clone(),
        )
        .await
        .expect("different bytes");
    assert!(matches!(
        completed(&outcome),
        PublicationCallResult::Failed(PublishError::Metadata(
            crate::publication::MetadataError::IdentityConflict
        ))
    ));
    assert_eq!(
        rig.objects.versioned_reads(),
        reads_before,
        "a different QINT returns before any CURRENT read"
    );
    assert_eq!(rig.objects.counts(), (0, 0, 0));

    // A foreign persisted owner with the supplied intent: unauthorized before
    // any CURRENT/history read.
    let foreign = PublicationIntent::new(attempt_one.clone(), rig_owner(&rig, 2, 1, 1)).unwrap();
    rig.raw.insert_raw(&intent_key, &foreign.encode().unwrap());
    rig.objects.reset();
    let reads_before = rig.objects.versioned_reads();
    let outcome = rig
        .reconcile(
            &rig.leaves[0].clone(),
            &unchanged_header(CAP_RECONCILE_PUBLICATION_V1, 0x35),
            intent_one.clone(),
        )
        .await
        .expect("foreign owner");
    assert!(matches!(
        completed(&outcome),
        PublicationCallResult::Failed(PublishError::NotAuthorized(_))
    ));
    assert_eq!(
        rig.objects.versioned_reads(),
        reads_before,
        "a foreign owner returns before any CURRENT read"
    );
    assert_eq!(rig.objects.counts(), (0, 0, 0));

    // Supplying an intent whose owner is not the sealed caller is refused at
    // the application boundary with zero D04 dispatch.
    let dispatched = rig.service.stats().reconcile_dispatched();
    let error = rig
        .reconcile(
            &rig.leaves[0].clone(),
            &unchanged_header(CAP_RECONCILE_PUBLICATION_V1, 0x36),
            foreign,
        )
        .await
        .expect_err("foreign intent owner");
    assert_eq!(error.code(), crate::service::ErrorCode::Forbidden);
    assert_eq!(rig.service.stats().reconcile_dispatched(), dispatched);
    assert_eq!(rig.objects.counts(), (0, 0, 0));

    // Restoring the exact original intent confirms it again, with no writes.
    rig.raw
        .insert_raw(&intent_key, &intent_one.encode().unwrap());
    let outcome = rig
        .reconcile(
            &rig.leaves[0].clone(),
            &unchanged_header(CAP_RECONCILE_PUBLICATION_V1, 0x37),
            intent_one,
        )
        .await
        .expect("restored intent");
    assert!(matches!(
        completed(&outcome),
        PublicationCallResult::Completed(ReconcileOutcome::CommittedHistorical)
    ));
    assert_eq!(rig.objects.counts(), (0, 0, 0));
    assert_eq!(rig.pointer_bytes(), pointer_before);
    assert_eq!(rig.etcd_image(), etcd_before);
}

fn rig_owner(rig: &NativeRig, node: u64, incarnation: u64, owner_epoch: u64) -> InstalledOwner {
    let _ = rig;
    owner_at(node, incarnation, owner_epoch)
}

async fn assert_historical_reconcile_after_failed_renewal(
    rig: &NativeRig,
    intent: &PublicationIntent,
) {
    let dispatch_before = rig.service.stats().reconcile_dispatched();
    let pointer_before = rig.pointer_bytes();
    let etcd_before = rig.etcd_image();
    rig.objects.reset();
    let outcome = match rig
        .reconcile(
            &rig.leaves[0].clone(),
            &unchanged_header(CAP_RECONCILE_PUBLICATION_V1, 0x3a),
            intent.clone(),
        )
        .await
    {
        Ok(outcome) => outcome,
        Err(error) => {
            assert_eq!(
                error.code(),
                crate::service::ErrorCode::Unavailable,
                "failed renewal must keep publication fenced with Unavailable"
            );
            assert_eq!(
                rig.service.stats().reconcile_dispatched(),
                dispatch_before,
                "refusal must occur before D04 reconciliation dispatch"
            );
            assert_eq!(rig.pointer_bytes(), pointer_before, "QPUB bytes unchanged");
            assert_eq!(rig.etcd_image(), etcd_before, "etcd image unchanged");
            panic!(
                "exact historical reconciliation after a completed failed renewal was refused before D04 dispatch: {error:?}"
            );
        }
    };
    assert!(matches!(
        completed(&outcome),
        PublicationCallResult::Completed(ReconcileOutcome::CommittedHistorical)
    ));
    assert_eq!(
        rig.service.stats().reconcile_dispatched(),
        dispatch_before + 1,
        "one read-only reconciliation dispatch"
    );
    assert_eq!(
        rig.objects.counts(),
        (0, 0, 0),
        "reconciliation writes nothing"
    );
    assert_eq!(
        rig.objects.mutations(),
        (0, 0, 0),
        "zero immutable PUT, pointer CAS or delete"
    );
    assert_eq!(rig.pointer_bytes(), pointer_before, "QPUB bytes unchanged");
    assert_eq!(rig.etcd_image(), etcd_before, "etcd image unchanged");
    assert_eq!(rig.service.active_work(), 0, "admission permit released");
}

#[tokio::test]
async fn publication_service_f1_failed_renewal_allows_exact_historical_reconcile() {
    let mut rig = NativeRig::ready("f1-failed-renewal-history").await;
    let prepared = rig.prepare(RemoteBaseGeneration::Empty, "a", 1).await;
    let attempt_one = rig.attempt(
        rig.pointer().revision().get(),
        RemoteBaseGeneration::Empty,
        &prepared,
        0xa1,
    );
    let first = rig
        .publish(
            &rig.leaves[0].clone(),
            &header(CAP_PUBLISH_GENERATION_V1, 0x38),
            attempt_one.clone(),
        )
        .await
        .expect("generation one");
    assert!(matches!(
        completed(&first),
        PublicationCallResult::Completed(ReconcileOutcome::CommittedCurrent)
    ));
    let intent_one = PublicationIntent::new(attempt_one.clone(), rig_owner(&rig, 1, 1, 1)).unwrap();

    // Install and publish a successor so the original intent is historical.
    rig.takeover_to_incarnation_two().await;
    let _gen2 = rig.gen2_publish().await;
    let pointer_before = rig.pointer_bytes();
    let etcd_before = rig.etcd_image();
    rig.objects.reset();

    // Healthy admission control: the exact original leaf and QINT reconcile
    // read-only and produce CommittedHistorical before any renewal failure.
    let healthy = rig
        .reconcile(
            &rig.leaves[0].clone(),
            &unchanged_header(CAP_RECONCILE_PUBLICATION_V1, 0x39),
            intent_one.clone(),
        )
        .await
        .expect("healthy historical reconcile");
    assert!(matches!(
        completed(&healthy),
        PublicationCallResult::Completed(ReconcileOutcome::CommittedHistorical)
    ));
    assert_eq!(rig.service.stats().reconcile_dispatched(), 1);
    assert_eq!(rig.objects.counts(), (0, 0, 0));
    assert_eq!(rig.objects.mutations(), (0, 0, 0));
    assert_eq!(rig.pointer_bytes(), pointer_before);
    assert_eq!(rig.etcd_image(), etcd_before);

    // A completed typed LeaseLost renewal must not block exact historical
    // reconciliation, while it must still refuse any new publication.
    tokio::time::pause();
    tokio::time::advance(std::time::Duration::from_secs(12) + std::time::Duration::from_nanos(1))
        .await;
    let renewal = rig.service.renew().await;
    tokio::time::resume();
    assert!(
        matches!(&renewal, RenewalOutcome::Failed(ControlError::LeaseLost)),
        "expired local proof must complete with exact LeaseLost, got {renewal:?}"
    );
    assert_eq!(rig.service.stats().renewals(), 0);

    let publish_before = rig.service.stats().publish_dispatched();
    let fresh_base = RemoteBaseGeneration::Committed(
        RemoteGeneration::new(
            rig.current_committed().generation().get(),
            rig.current_committed().manifest(),
        )
        .unwrap(),
    );
    let prepared_successor = rig.prepare(fresh_base.clone(), "c", 3).await;
    let attempt_two = PublishAttempt::new(
        shard(),
        recovery(1),
        grant(2),
        revision(rig.pointer().revision().get()),
        fresh_base,
        prepared_successor.candidate().clone(),
        publication(0xc3),
    )
    .unwrap();
    let refused = rig
        .publish(
            &rig.leaves[1].clone(),
            &header(CAP_PUBLISH_GENERATION_V1, 0x3b),
            attempt_two,
        )
        .await
        .expect_err("failed renewal keeps publication fenced");
    assert_eq!(refused.code(), crate::service::ErrorCode::Unavailable);
    assert_eq!(
        rig.service.stats().publish_dispatched(),
        publish_before,
        "publication refusal happens before D04 dispatch"
    );
    assert_eq!(rig.objects.counts(), (0, 0, 0));
    assert_eq!(rig.pointer_bytes(), pointer_before);
    assert_eq!(rig.etcd_image(), etcd_before);

    assert_historical_reconcile_after_failed_renewal(&rig, &intent_one).await;
}

async fn historical_intent_rig(
    name: &str,
) -> (
    NativeRig,
    PublicationIntent,
    PublicationIntent,
    PublishAttempt,
) {
    let mut rig = NativeRig::ready(name).await;
    let prepared_one = rig.prepare(RemoteBaseGeneration::Empty, "a", 1).await;
    let attempt_one = rig.attempt(
        rig.pointer().revision().get(),
        RemoteBaseGeneration::Empty,
        &prepared_one,
        0xa1,
    );
    let first = rig
        .publish(
            &rig.leaves[0].clone(),
            &header(CAP_PUBLISH_GENERATION_V1, 0x30),
            attempt_one.clone(),
        )
        .await
        .expect("generation one");
    assert!(matches!(
        completed(&first),
        PublicationCallResult::Completed(ReconcileOutcome::CommittedCurrent)
    ));
    let intent_one = PublicationIntent::new(attempt_one, rig_owner(&rig, 1, 1, 1)).unwrap();

    rig.takeover_to_incarnation_two().await;
    let committed = rig.current_committed();
    let base_generation =
        RemoteGeneration::new(committed.generation().get(), committed.manifest()).unwrap();
    let base = RemoteBaseGeneration::Committed(base_generation.clone());
    let prepared_two = rig
        .prepare(RemoteBaseGeneration::Committed(base_generation), "b", 2)
        .await;
    let attempt_two = PublishAttempt::new(
        shard(),
        recovery(1),
        grant(2),
        revision(rig.pointer().revision().get()),
        base,
        prepared_two.candidate().clone(),
        publication(0xb2),
    )
    .unwrap();
    let second = rig
        .publish(
            &rig.leaves[1].clone(),
            &header(CAP_PUBLISH_GENERATION_V1, 0x31),
            attempt_two.clone(),
        )
        .await
        .expect("generation two");
    assert!(matches!(
        completed(&second),
        PublicationCallResult::Completed(ReconcileOutcome::CommittedCurrent)
    ));
    let intent_two = PublicationIntent::new(attempt_two, rig_owner(&rig, 1, 2, 2)).unwrap();

    let committed = rig.current_committed();
    let base_generation =
        RemoteGeneration::new(committed.generation().get(), committed.manifest()).unwrap();
    let base = RemoteBaseGeneration::Committed(base_generation);
    let prepared_three = rig.prepare(base.clone(), "c", 3).await;
    let attempt_current = PublishAttempt::new(
        shard(),
        recovery(1),
        grant(2),
        revision(rig.pointer().revision().get()),
        base,
        prepared_three.candidate().clone(),
        publication(0xc3),
    )
    .unwrap();
    (rig, intent_one, intent_two, attempt_current)
}

async fn complete_lease_lost_renewal(rig: &NativeRig) {
    tokio::time::pause();
    tokio::time::advance(std::time::Duration::from_secs(12) + std::time::Duration::from_nanos(1))
        .await;
    let renewal = rig.service.renew().await;
    tokio::time::resume();
    assert!(
        matches!(&renewal, RenewalOutcome::Failed(ControlError::LeaseLost)),
        "expected completed exact LeaseLost renewal, got {renewal:?}"
    );
    assert_eq!(
        rig.service.stats().renewals(),
        0,
        "a failed renewal does not count as established"
    );
}

#[tokio::test]
async fn publication_service_f1_failed_renewal_current_read_only_and_negative_controls() {
    let (rig, intent_one, intent_two, _attempt_current) =
        historical_intent_rig("f1-failed-matrix").await;
    complete_lease_lost_renewal(&rig).await;
    let pointer_before = rig.pointer_bytes();
    let etcd_before = rig.etcd_image();

    // A CURRENT result remains read-only during FailedAfterTurn; it never
    // counts as a publication or local writer confirmation.
    rig.objects.reset();
    let outcome = rig
        .reconcile(
            &rig.leaves[1].clone(),
            &unchanged_header(CAP_RECONCILE_PUBLICATION_V1, 0x40),
            intent_two.clone(),
        )
        .await
        .expect("current read-only reconciliation after failed renewal");
    assert!(matches!(
        completed(&outcome),
        PublicationCallResult::Completed(ReconcileOutcome::CommittedCurrent)
    ));
    assert_eq!(rig.service.stats().reconcile_dispatched(), 1);
    assert_eq!(rig.service.stats().publish_dispatched(), 2);
    assert_eq!(rig.objects.counts(), (0, 0, 0));
    assert_eq!(rig.objects.mutations(), (0, 0, 0));
    assert_eq!(rig.pointer_bytes(), pointer_before);
    assert_eq!(rig.etcd_image(), etcd_before);
    assert_eq!(rig.service.active_work(), 0);

    // Exact historical intent remains readable read-only during the same state.
    rig.objects.reset();
    let outcome = rig
        .reconcile(
            &rig.leaves[0].clone(),
            &unchanged_header(CAP_RECONCILE_PUBLICATION_V1, 0x41),
            intent_one.clone(),
        )
        .await
        .expect("historical read-only reconciliation after failed renewal");
    assert!(matches!(
        completed(&outcome),
        PublicationCallResult::Completed(ReconcileOutcome::CommittedHistorical)
    ));
    assert_eq!(rig.service.stats().reconcile_dispatched(), 2);
    assert_eq!(rig.objects.counts(), (0, 0, 0));
    assert_eq!(rig.objects.mutations(), (0, 0, 0));
    assert_eq!(rig.pointer_bytes(), pointer_before);
    assert_eq!(rig.etcd_image(), etcd_before);

    // Negative controls in the same FailedAfterTurn state: authentication,
    // role, exact scope and ownership are still enforced before D04.
    let dispatch_before = rig.service.stats().reconcile_dispatched();
    rig.objects.reset();
    let unknown = rig
        .reconcile(
            b"unknown-leaf",
            &unchanged_header(CAP_RECONCILE_PUBLICATION_V1, 0x42),
            intent_one.clone(),
        )
        .await
        .expect_err("unknown leaf");
    assert_eq!(unknown.code(), crate::service::ErrorCode::Unauthenticated);
    let wrong_role = rig
        .reconcile(
            &rig.leaves[2].clone(),
            &unchanged_header(CAP_RECONCILE_PUBLICATION_V1, 0x43),
            intent_one.clone(),
        )
        .await
        .expect_err("wrong role");
    assert_eq!(wrong_role.code(), crate::service::ErrorCode::Forbidden);
    let foreign_owner =
        PublicationIntent::new(intent_two.attempt().clone(), rig_owner(&rig, 2, 1, 2)).unwrap();
    rig.objects.reset();
    let foreign_error = rig
        .reconcile(
            &rig.leaves[1].clone(),
            &unchanged_header(CAP_RECONCILE_PUBLICATION_V1, 0x44),
            foreign_owner,
        )
        .await
        .expect_err("foreign supplied owner");
    assert_eq!(foreign_error.code(), crate::service::ErrorCode::Forbidden);
    let wrong_shard_attempt = PublishAttempt::new(
        other_shard(),
        recovery(1),
        grant(2),
        intent_two.expected_revision(),
        intent_two.base().clone(),
        intent_two.candidate().clone(),
        intent_two.publication_id(),
    )
    .unwrap();
    let wrong_shard =
        PublicationIntent::new(wrong_shard_attempt, rig_owner(&rig, 1, 2, 2)).unwrap();
    rig.objects.reset();
    let wrong_scope = rig
        .reconcile(
            &rig.leaves[1].clone(),
            &unchanged_header(CAP_RECONCILE_PUBLICATION_V1, 0x45),
            wrong_shard,
        )
        .await
        .expect_err("wrong shard");
    assert_eq!(wrong_scope.code(), crate::service::ErrorCode::Forbidden);
    assert_eq!(
        rig.service.stats().reconcile_dispatched(),
        dispatch_before,
        "pre-dispatch denials never invoke D04"
    );
    assert_eq!(rig.objects.counts(), (0, 0, 0));
    assert_eq!(rig.objects.gets(), 0, "pre-dispatch denials make no GET");
    assert_eq!(rig.pointer_bytes(), pointer_before);
    assert_eq!(rig.etcd_image(), etcd_before);

    // Persisted foreign owner, missing intent and conflicting intent retain
    // their D04 typed outcomes with zero writes.
    let intent_key =
        crate::publication::intent_key(shard(), generation(2), intent_two.publication_id())
            .unwrap();
    let persisted_foreign =
        PublicationIntent::new(intent_two.attempt().clone(), rig_owner(&rig, 2, 1, 2)).unwrap();
    rig.raw
        .insert_raw(&intent_key, &persisted_foreign.encode().unwrap());
    rig.objects.reset();
    let reads_before = rig.objects.versioned_reads();
    let foreign = rig
        .reconcile(
            &rig.leaves[1].clone(),
            &unchanged_header(CAP_RECONCILE_PUBLICATION_V1, 0x46),
            intent_two.clone(),
        )
        .await
        .expect("persisted foreign owner");
    assert!(matches!(
        completed(&foreign),
        PublicationCallResult::Failed(PublishError::NotAuthorized(_))
    ));
    assert_eq!(rig.objects.versioned_reads(), reads_before);
    assert_eq!(rig.objects.counts(), (0, 0, 0));
    assert_eq!(rig.pointer_bytes(), pointer_before);

    rig.raw.delete(&intent_key).await.unwrap();
    rig.objects.reset();
    let reads_before = rig.objects.versioned_reads();
    let missing = rig
        .reconcile(
            &rig.leaves[1].clone(),
            &unchanged_header(CAP_RECONCILE_PUBLICATION_V1, 0x47),
            intent_two.clone(),
        )
        .await
        .expect("missing intent");
    assert!(matches!(
        completed(&missing),
        PublicationCallResult::Completed(ReconcileOutcome::OutcomeUnknown)
    ));
    assert_eq!(rig.objects.versioned_reads(), reads_before);
    assert_eq!(rig.objects.counts(), (0, 0, 0));

    let conflicting_attempt = PublishAttempt::new(
        shard(),
        recovery(1),
        grant(2),
        intent_two.expected_revision(),
        intent_two.base().clone(),
        intent_two.candidate().clone(),
        publication(0xd4),
    )
    .unwrap();
    let conflicting =
        PublicationIntent::new(conflicting_attempt, rig_owner(&rig, 1, 2, 2)).unwrap();
    rig.raw
        .insert_raw(&intent_key, &conflicting.encode().unwrap());
    rig.objects.reset();
    let reads_before = rig.objects.versioned_reads();
    let conflict = rig
        .reconcile(
            &rig.leaves[1].clone(),
            &unchanged_header(CAP_RECONCILE_PUBLICATION_V1, 0x48),
            intent_two,
        )
        .await
        .expect("conflicting intent");
    assert!(matches!(
        completed(&conflict),
        PublicationCallResult::Failed(PublishError::Metadata(
            crate::publication::MetadataError::IdentityConflict
        ))
    ));
    assert_eq!(rig.objects.versioned_reads(), reads_before);
    assert_eq!(rig.objects.counts(), (0, 0, 0));
    assert_eq!(rig.objects.mutations(), (0, 0, 0));
    assert_eq!(rig.pointer_bytes(), pointer_before);
    assert_eq!(rig.etcd_image(), etcd_before);
    assert_eq!(rig.service.active_work(), 0);
}

#[tokio::test]
async fn publication_service_f1_failed_renewal_revoked_binding_is_denied_before_d04() {
    let (mut rig, intent_one, _intent_two, _attempt_current) =
        historical_intent_rig("f1-failed-revoked").await;
    rig.revoke_incarnation_one().await;
    complete_lease_lost_renewal(&rig).await;
    let dispatch_before = rig.service.stats().reconcile_dispatched();
    let publish_before = rig.service.stats().publish_dispatched();
    let pointer_before = rig.pointer_bytes();
    let etcd_before = rig.etcd_image();
    rig.objects.reset();
    let error = rig
        .reconcile(
            &rig.leaves[0].clone(),
            &unchanged_header(CAP_RECONCILE_PUBLICATION_V1, 0x49),
            intent_one,
        )
        .await
        .expect_err("revoked historical owner");
    assert_eq!(error.code(), crate::service::ErrorCode::Forbidden);
    assert_eq!(
        rig.service.stats().reconcile_dispatched(),
        dispatch_before,
        "revoked binding is refused before D04"
    );
    assert_eq!(rig.service.stats().publish_dispatched(), publish_before);
    assert_eq!(rig.objects.counts(), (0, 0, 0));
    assert_eq!(rig.objects.gets(), 0);
    assert_eq!(rig.pointer_bytes(), pointer_before);
    assert_eq!(rig.etcd_image(), etcd_before);
    assert_eq!(rig.service.active_work(), 0);
}

#[tokio::test]
async fn publication_service_f1_not_leader_old_key_preserves_historical_and_recovers() {
    let (rig, intent_one, _intent_two, attempt_current) =
        historical_intent_rig("f1-notleader").await;
    let leader_key = leader_key();
    rig.overwrite_leader_coordinator(2);
    assert!(
        rig.model_value(&leader_key).is_some(),
        "old leader key remains durable"
    );
    let renewal = rig.service.renew().await;
    assert!(
        matches!(&renewal, RenewalOutcome::Failed(ControlError::NotLeader)),
        "expected exact NotLeader renewal, got {renewal:?}"
    );
    assert_eq!(rig.service.stats().renewals(), 0);
    assert!(
        rig.model_value(&leader_key).is_some(),
        "old leader key remains after failed renewal"
    );
    rig.objects.reset();
    let publish_before = rig.service.stats().publish_dispatched();
    let pointer_before = rig.pointer_bytes();
    let etcd_before = rig.etcd_image();
    let refused = rig
        .publish(
            &rig.leaves[1].clone(),
            &header(CAP_PUBLISH_GENERATION_V1, 0x4a),
            attempt_current.clone(),
        )
        .await
        .expect_err("NotLeader failed renewal keeps publication fenced");
    assert_eq!(refused.code(), crate::service::ErrorCode::Unavailable);
    assert_eq!(rig.service.stats().publish_dispatched(), publish_before);
    assert_eq!(rig.objects.counts(), (0, 0, 0));
    assert_eq!(rig.pointer_bytes(), pointer_before);
    assert_eq!(rig.etcd_image(), etcd_before);

    rig.objects.reset();
    let outcome = rig
        .reconcile(
            &rig.leaves[0].clone(),
            &unchanged_header(CAP_RECONCILE_PUBLICATION_V1, 0x4b),
            intent_one,
        )
        .await
        .expect("historical reconcile after exact NotLeader");
    assert!(matches!(
        completed(&outcome),
        PublicationCallResult::Completed(ReconcileOutcome::CommittedHistorical)
    ));
    assert_eq!(rig.service.stats().reconcile_dispatched(), 1);
    assert_eq!(rig.objects.counts(), (0, 0, 0));
    assert_eq!(rig.objects.mutations(), (0, 0, 0));
    assert_eq!(rig.pointer_bytes(), pointer_before);
    assert_eq!(rig.etcd_image(), etcd_before);

    // Fresh owned-lease acquisition is the positive control restoring normal
    // publication admission.
    rig.expire_leader_lease();
    let recovered = rig.service.renew().await;
    assert!(
        matches!(
            &recovered,
            RenewalOutcome::Renewed(CoordinatorTick::Acquired { .. })
        ),
        "expected fresh Acquired proof, got {recovered:?}"
    );
    assert_eq!(rig.service.stats().renewals(), 1);
    // Reacquisition restores admission only for the current owner; the
    // superseded original owner remains refused before any D04 dispatch.
    rig.objects.reset();
    let etcd_after_reacquisition = rig.etcd_image();
    let old_owner_dispatches = rig.service.stats().publish_dispatched();
    let old_owner_refused = rig
        .publish(
            &rig.leaves[0].clone(),
            &header(CAP_PUBLISH_GENERATION_V1, 0x4d),
            attempt_current.clone(),
        )
        .await
        .expect_err("superseded original owner cannot publish after reacquisition");
    assert_eq!(
        old_owner_refused.code(),
        crate::service::ErrorCode::Forbidden
    );
    assert_eq!(
        rig.service.stats().publish_dispatched(),
        old_owner_dispatches,
        "superseded owner refusal reaches no D04 dispatch"
    );
    assert_eq!(rig.objects.counts(), (0, 0, 0));
    assert_eq!(rig.objects.mutations(), (0, 0, 0));
    assert_eq!(rig.pointer_bytes(), pointer_before);
    assert_eq!(rig.etcd_image(), etcd_after_reacquisition);
    let outcome = rig
        .publish(
            &rig.leaves[1].clone(),
            &header(CAP_PUBLISH_GENERATION_V1, 0x4c),
            attempt_current.clone(),
        )
        .await
        .expect("publication after fresh Acquired proof");
    assert!(matches!(
        completed(&outcome),
        PublicationCallResult::Completed(ReconcileOutcome::CommittedCurrent)
    ));
    assert_eq!(rig.service.stats().publish_dispatched(), publish_before + 1);
    assert_eq!(
        rig.pointer()
            .committed()
            .expect("committed generation")
            .publication_id(),
        attempt_current.publication_id()
    );
    assert_eq!(rig.service.active_work(), 0);
}

#[tokio::test]
async fn publication_service_f1_deferred_renewal_after_failure_closes_reconciliation() {
    let (rig, intent_one, _intent_two, attempt_current) =
        historical_intent_rig("f1-deferred-after-failure").await;
    complete_lease_lost_renewal(&rig).await;
    rig.objects.reset();

    let guard = rig.service.coordinator_for_test().lock().await;
    let deferred = rig.service.renew().await;
    assert!(
        matches!(deferred, RenewalOutcome::Deferred),
        "renewal contended on held exclusive turn must defer, got {deferred:?}"
    );
    let dispatch_before = rig.service.stats().reconcile_dispatched();
    let publish_before = rig.service.stats().publish_dispatched();
    let pointer_before = rig.pointer_bytes();
    let etcd_before = rig.etcd_image();
    let reconcile_refused = rig
        .reconcile(
            &rig.leaves[0].clone(),
            &unchanged_header(CAP_RECONCILE_PUBLICATION_V1, 0x4d),
            intent_one.clone(),
        )
        .await
        .expect_err("deferred renewal closes reconciliation");
    assert_eq!(
        reconcile_refused.code(),
        crate::service::ErrorCode::Unavailable
    );
    let publish_refused = rig
        .publish(
            &rig.leaves[1].clone(),
            &header(CAP_PUBLISH_GENERATION_V1, 0x4e),
            attempt_current.clone(),
        )
        .await
        .expect_err("deferred renewal closes publication");
    assert_eq!(
        publish_refused.code(),
        crate::service::ErrorCode::Unavailable
    );
    assert_eq!(rig.service.stats().reconcile_dispatched(), dispatch_before);
    assert_eq!(rig.service.stats().publish_dispatched(), publish_before);
    assert_eq!(rig.objects.counts(), (0, 0, 0));
    assert_eq!(rig.pointer_bytes(), pointer_before);
    assert_eq!(rig.etcd_image(), etcd_before);
    drop(guard);

    // Release of the turn alone does not reopen: the newer due token remains
    // closed until a fresh renewal turn actually completes.
    let still_closed = rig
        .reconcile(
            &rig.leaves[0].clone(),
            &unchanged_header(CAP_RECONCILE_PUBLICATION_V1, 0x4f),
            intent_one.clone(),
        )
        .await
        .expect_err("released turn keeps due state closed");
    assert_eq!(still_closed.code(), crate::service::ErrorCode::Unavailable);
    assert_eq!(rig.service.stats().reconcile_dispatched(), dispatch_before);

    rig.expire_leader_lease();
    let fresh = rig.service.renew().await;
    assert!(
        matches!(
            &fresh,
            RenewalOutcome::Renewed(CoordinatorTick::Acquired { .. })
        ),
        "fresh completed Acquired turn must reopen, got {fresh:?}"
    );
    assert_eq!(rig.service.stats().renewals(), 1);
    let outcome = rig
        .reconcile(
            &rig.leaves[0].clone(),
            &unchanged_header(CAP_RECONCILE_PUBLICATION_V1, 0x50),
            intent_one,
        )
        .await
        .expect("fresh proof restores historical reconciliation");
    assert!(matches!(
        completed(&outcome),
        PublicationCallResult::Completed(ReconcileOutcome::CommittedHistorical)
    ));
    assert_eq!(
        rig.service.stats().reconcile_dispatched(),
        dispatch_before + 1
    );
    assert_eq!(rig.objects.counts(), (0, 0, 0));
    assert_eq!(rig.pointer_bytes(), pointer_before);
}

#[tokio::test]
async fn publication_service_f1_overlapping_renewal_cannot_reopen_newer_due() {
    let (rig, intent) = published_intent_rig("f1-overlap").await;
    rig.objects.reset();
    let (arrived, release) = rig.connector.script().pause(ScriptInvocation::AnyRange);
    let service = Arc::clone(&rig.service);
    let first = tokio::spawn(async move { service.renew().await });
    arrived.await.expect("first renewal paused in its turn");

    let second = rig.service.renew().await;
    assert!(
        matches!(second, RenewalOutcome::Deferred),
        "overlapping renewal is deferred, got {second:?}"
    );
    release.send(()).expect("release renewal gate");
    let first = first.await.expect("first renewal task");
    assert!(
        matches!(first, RenewalOutcome::Deferred),
        "superseded live completion must not establish Ready, got {first:?}"
    );
    assert_eq!(
        rig.service.stats().renewals(),
        0,
        "superseded completion is not counted as established"
    );
    let dispatch_before = rig.service.stats().reconcile_dispatched();
    let publish_before = rig.service.stats().publish_dispatched();
    let pointer_before = rig.pointer_bytes();
    let etcd_before = rig.etcd_image();
    let reconcile_refused = rig
        .reconcile(
            &rig.leaves[0].clone(),
            &unchanged_header(CAP_RECONCILE_PUBLICATION_V1, 0x51),
            intent.clone(),
        )
        .await
        .expect_err("superseded completion leaves newer due state closed");
    assert_eq!(
        reconcile_refused.code(),
        crate::service::ErrorCode::Unavailable
    );
    let publish_refused = rig
        .publish(
            &rig.leaves[0].clone(),
            &header(CAP_PUBLISH_GENERATION_V1, 0x52),
            intent.attempt().clone(),
        )
        .await
        .expect_err("newer due state still fences publication");
    assert_eq!(
        publish_refused.code(),
        crate::service::ErrorCode::Unavailable
    );
    assert_eq!(rig.service.stats().reconcile_dispatched(), dispatch_before);
    assert_eq!(rig.service.stats().publish_dispatched(), publish_before);
    assert_eq!(rig.objects.counts(), (0, 0, 0));
    assert_eq!(rig.pointer_bytes(), pointer_before);
    assert_eq!(rig.etcd_image(), etcd_before);

    let fresh = rig.service.renew().await;
    assert!(
        matches!(
            &fresh,
            RenewalOutcome::Renewed(
                CoordinatorTick::Stable { .. }
                    | CoordinatorTick::Changed { .. }
                    | CoordinatorTick::Acquired { .. }
            )
        ),
        "fresh current renewal must establish proof, got {fresh:?}"
    );
    assert_eq!(rig.service.stats().renewals(), 1);
    let outcome = rig
        .reconcile(
            &rig.leaves[0].clone(),
            &unchanged_header(CAP_RECONCILE_PUBLICATION_V1, 0x53),
            intent,
        )
        .await
        .expect("fresh current renewal restores admission");
    assert!(matches!(
        completed(&outcome),
        PublicationCallResult::Completed(ReconcileOutcome::CommittedCurrent)
    ));
    assert_eq!(rig.objects.counts(), (0, 0, 0));
    assert_eq!(rig.pointer_bytes(), pointer_before);
    assert_eq!(rig.etcd_image(), etcd_before);
}

#[tokio::test]
async fn publication_service_f1_superseded_failure_cannot_open_reconciliation() {
    let (rig, intent) = published_intent_rig("f1-superseded-failure").await;
    rig.objects.reset();
    let (arrived, release) = rig.connector.script().pause(ScriptInvocation::AnyRange);
    let service = Arc::clone(&rig.service);
    let first = tokio::spawn(async move { service.renew().await });
    arrived.await.expect("first renewal paused in its turn");
    let second = rig.service.renew().await;
    assert!(matches!(second, RenewalOutcome::Deferred));
    // Mutate the durable leader identity while the first snapshot is parked so
    // its completed turn returns the typed NotLeader failure, not a live proof.
    rig.overwrite_leader_coordinator(2);
    release.send(()).expect("release renewal gate");
    let first = first.await.expect("first renewal task");
    assert!(
        matches!(&first, RenewalOutcome::Failed(ControlError::NotLeader)),
        "superseded first turn observes typed NotLeader, got {first:?}"
    );
    let dispatch_before = rig.service.stats().reconcile_dispatched();
    let publish_before = rig.service.stats().publish_dispatched();
    let pointer_before = rig.pointer_bytes();
    let reconcile_refused = rig
        .reconcile(
            &rig.leaves[0].clone(),
            &unchanged_header(CAP_RECONCILE_PUBLICATION_V1, 0x5f),
            intent.clone(),
        )
        .await
        .expect_err("superseded failure cannot turn newer due into FailedAfterTurn");
    assert_eq!(
        reconcile_refused.code(),
        crate::service::ErrorCode::Unavailable
    );
    let publish_refused = rig
        .publish(
            &rig.leaves[0].clone(),
            &header(CAP_PUBLISH_GENERATION_V1, 0x60),
            intent.attempt().clone(),
        )
        .await
        .expect_err("superseded failure cannot open publication");
    assert_eq!(
        publish_refused.code(),
        crate::service::ErrorCode::Unavailable
    );
    assert_eq!(rig.service.stats().reconcile_dispatched(), dispatch_before);
    assert_eq!(rig.service.stats().publish_dispatched(), publish_before);
    assert_eq!(rig.service.stats().renewals(), 0);
    assert_eq!(rig.objects.counts(), (0, 0, 0));
    assert_eq!(rig.pointer_bytes(), pointer_before);

    rig.expire_leader_lease();
    let fresh = rig.service.renew().await;
    assert!(
        matches!(
            &fresh,
            RenewalOutcome::Renewed(CoordinatorTick::Acquired { .. })
        ),
        "fresh Acquired turn restores admission, got {fresh:?}"
    );
    assert_eq!(rig.service.stats().renewals(), 1);
    let outcome = rig
        .reconcile(
            &rig.leaves[0].clone(),
            &unchanged_header(CAP_RECONCILE_PUBLICATION_V1, 0x61),
            intent,
        )
        .await
        .expect("fresh proof restores advisory admission");
    assert!(matches!(
        completed(&outcome),
        PublicationCallResult::Completed(ReconcileOutcome::CommittedCurrent)
    ));
    assert_eq!(rig.objects.counts(), (0, 0, 0));
    assert_eq!(rig.pointer_bytes(), pointer_before);
}

#[tokio::test]
async fn publication_service_f1_dropped_renewal_stays_due_until_fresh_proof() {
    let (rig, intent) = published_intent_rig("f1-dropped-renewal").await;
    rig.objects.reset();
    let (arrived, _release) = rig.connector.script().pause(ScriptInvocation::AnyRange);
    let service = Arc::clone(&rig.service);
    let task = tokio::spawn(async move { service.renew().await });
    arrived.await.expect("renewal paused in its turn");
    task.abort();
    let _ = task.await;
    assert!(
        rig.service.coordinator_for_test().try_lock().is_ok(),
        "dropping an in-progress renewal releases the exclusive turn"
    );
    let dispatch_before = rig.service.stats().reconcile_dispatched();
    let publish_before = rig.service.stats().publish_dispatched();
    let pointer_before = rig.pointer_bytes();
    let reconcile_refused = rig
        .reconcile(
            &rig.leaves[0].clone(),
            &unchanged_header(CAP_RECONCILE_PUBLICATION_V1, 0x54),
            intent.clone(),
        )
        .await
        .expect_err("dropped renewal remains due and closed");
    assert_eq!(
        reconcile_refused.code(),
        crate::service::ErrorCode::Unavailable
    );
    let publish_refused = rig
        .publish(
            &rig.leaves[0].clone(),
            &header(CAP_PUBLISH_GENERATION_V1, 0x55),
            intent.attempt().clone(),
        )
        .await
        .expect_err("dropped renewal keeps publication closed");
    assert_eq!(
        publish_refused.code(),
        crate::service::ErrorCode::Unavailable
    );
    assert_eq!(rig.service.stats().reconcile_dispatched(), dispatch_before);
    assert_eq!(rig.service.stats().publish_dispatched(), publish_before);
    assert_eq!(rig.service.stats().renewals(), 0);
    assert_eq!(rig.objects.counts(), (0, 0, 0));
    assert_eq!(rig.pointer_bytes(), pointer_before);

    rig.expire_leader_lease();
    let fresh = rig.service.renew().await;
    assert!(
        matches!(
            &fresh,
            RenewalOutcome::Renewed(CoordinatorTick::Acquired { .. })
        ),
        "fresh Acquired renewal after drop must establish proof, got {fresh:?}"
    );
    assert_eq!(rig.service.stats().renewals(), 1);
    let outcome = rig
        .reconcile(
            &rig.leaves[0].clone(),
            &unchanged_header(CAP_RECONCILE_PUBLICATION_V1, 0x56),
            intent,
        )
        .await
        .expect("fresh proof after drop restores admission");
    assert!(matches!(
        completed(&outcome),
        PublicationCallResult::Completed(ReconcileOutcome::CommittedCurrent)
    ));
    assert_eq!(rig.objects.counts(), (0, 0, 0));
    assert_eq!(rig.pointer_bytes(), pointer_before);
}

#[tokio::test]
async fn publication_service_f1_renewal_sequence_exhaustion_stays_closed() {
    let (rig, intent) = published_intent_rig("f1-exhausted-sequence").await;
    rig.objects.reset();
    rig.service.exhaust_renewal_sequence_for_test();
    let renewal = rig.service.renew().await;
    assert!(
        matches!(
            &renewal,
            RenewalOutcome::Failed(ControlError::LimitExceeded)
        ),
        "exhausted renewal sequence must return existing LimitExceeded, got {renewal:?}"
    );
    let dispatch_before = rig.service.stats().reconcile_dispatched();
    let publish_before = rig.service.stats().publish_dispatched();
    let pointer_before = rig.pointer_bytes();
    let etcd_before = rig.etcd_image();
    let reconcile_refused = rig
        .reconcile(
            &rig.leaves[0].clone(),
            &unchanged_header(CAP_RECONCILE_PUBLICATION_V1, 0x57),
            intent.clone(),
        )
        .await
        .expect_err("exhausted renewal leaves reconciliation closed");
    assert_eq!(
        reconcile_refused.code(),
        crate::service::ErrorCode::Unavailable
    );
    let publish_refused = rig
        .publish(
            &rig.leaves[0].clone(),
            &header(CAP_PUBLISH_GENERATION_V1, 0x58),
            intent.attempt().clone(),
        )
        .await
        .expect_err("exhausted renewal leaves publication closed");
    assert_eq!(
        publish_refused.code(),
        crate::service::ErrorCode::Unavailable
    );
    assert_eq!(rig.service.stats().reconcile_dispatched(), dispatch_before);
    assert_eq!(rig.service.stats().publish_dispatched(), publish_before);
    assert_eq!(rig.service.stats().renewals(), 0);
    assert_eq!(rig.objects.counts(), (0, 0, 0));
    assert_eq!(rig.pointer_bytes(), pointer_before);
    assert_eq!(rig.etcd_image(), etcd_before);
    let again = rig.service.renew().await;
    assert!(matches!(
        &again,
        RenewalOutcome::Failed(ControlError::LimitExceeded)
    ));
    let still_closed = rig
        .reconcile(
            &rig.leaves[0].clone(),
            &unchanged_header(CAP_RECONCILE_PUBLICATION_V1, 0x59),
            intent,
        )
        .await
        .expect_err("sequence exhaustion remains closed");
    assert_eq!(still_closed.code(), crate::service::ErrorCode::Unavailable);
    assert_eq!(rig.service.stats().reconcile_dispatched(), dispatch_before);
    assert_eq!(rig.objects.counts(), (0, 0, 0));
}

#[tokio::test]
async fn publication_service_f1_failed_renewal_reconcile_cancellation_deadline_and_closed() {
    // Cancellation while the historical issuer is parked during FailedAfterTurn.
    let (cancelled, _intent_one, intent_two, _attempt_current) =
        historical_intent_rig("f1-failed-cancel").await;
    complete_lease_lost_renewal(&cancelled).await;
    let (arrived, _release) = cancelled
        .connector
        .script()
        .pause(ScriptInvocation::AnyRange);
    let drops_before = cancelled.connector.drops();
    let dispatch_before = cancelled.service.stats().reconcile_dispatched();
    let pointer_before = cancelled.pointer_bytes();
    let etcd_before = cancelled.etcd_image();
    cancelled.objects.reset();
    let leaf_two = cancelled.leaves[1].clone();
    let reconcile_header = unchanged_header(CAP_RECONCILE_PUBLICATION_V1, 0x5a);
    let (result, ()) = tokio::time::timeout(std::time::Duration::from_secs(2), async {
        tokio::join!(
            cancelled.reconcile(&leaf_two, &reconcile_header, intent_two.clone()),
            async {
                arrived.await.expect("historical issuer entered");
                cancelled.service.close();
            }
        )
    })
    .await
    .expect("cancelled historical issuer returns promptly");
    let error = result.expect_err("cancelled historical issuer refused");
    assert_eq!(error.code(), crate::service::ErrorCode::Cancelled);
    assert_eq!(
        cancelled.service.stats().reconcile_dispatched(),
        dispatch_before
    );
    assert_eq!(cancelled.objects.counts(), (0, 0, 0));
    assert_eq!(cancelled.objects.gets(), 0);
    assert_eq!(cancelled.pointer_bytes(), pointer_before);
    assert_eq!(cancelled.etcd_image(), etcd_before);
    assert!(cancelled.connector.drops() > drops_before);
    assert_eq!(cancelled.service.active_work(), 0);

    // Deadline on the same parked issuer, then a positive control after fault
    // removal, and closed-service refusal in FailedAfterTurn.
    let (expired, intent_one, intent_two, attempt_current) =
        historical_intent_rig("f1-failed-deadline").await;
    complete_lease_lost_renewal(&expired).await;
    let (arrived, _release) = expired.connector.script().pause(ScriptInvocation::AnyRange);
    let drops_before = expired.connector.drops();
    let dispatch_before = expired.service.stats().reconcile_dispatched();
    let pointer_before = expired.pointer_bytes();
    let etcd_before = expired.etcd_image();
    expired.objects.reset();
    let leaf_two = expired.leaves[1].clone();
    let mut deadline_header = unchanged_header(CAP_RECONCILE_PUBLICATION_V1, 0x5b);
    deadline_header.timeout_ms = 200;
    let (result, ()) = tokio::time::timeout(std::time::Duration::from_secs(2), async {
        tokio::join!(
            expired.reconcile(&leaf_two, &deadline_header, intent_two),
            async {
                arrived.await.expect("historical issuer entered");
            }
        )
    })
    .await
    .expect("expired historical issuer returns promptly");
    let error = result.expect_err("expired historical issuer refused");
    assert_eq!(error.code(), crate::service::ErrorCode::DeadlineExceeded);
    assert_eq!(
        expired.service.stats().reconcile_dispatched(),
        dispatch_before
    );
    assert_eq!(expired.objects.counts(), (0, 0, 0));
    assert_eq!(expired.objects.gets(), 0);
    assert_eq!(expired.pointer_bytes(), pointer_before);
    assert_eq!(expired.etcd_image(), etcd_before);
    assert!(expired.connector.drops() > drops_before);
    assert_eq!(expired.service.active_work(), 0);

    expired.objects.reset();
    let outcome = expired
        .reconcile(
            &expired.leaves[0].clone(),
            &unchanged_header(CAP_RECONCILE_PUBLICATION_V1, 0x5c),
            intent_one.clone(),
        )
        .await
        .expect("positive control after deadline refusal");
    assert!(matches!(
        completed(&outcome),
        PublicationCallResult::Completed(ReconcileOutcome::CommittedHistorical)
    ));
    assert_eq!(
        expired.service.stats().reconcile_dispatched(),
        dispatch_before + 1
    );
    assert_eq!(expired.objects.counts(), (0, 0, 0));
    assert_eq!(expired.pointer_bytes(), pointer_before);

    // Closed service in FailedAfterTurn refuses both methods before dispatch.
    let publish_before = expired.service.stats().publish_dispatched();
    let reconcile_before = expired.service.stats().reconcile_dispatched();
    expired.service.close();
    let closed_reconcile = expired
        .reconcile(
            &expired.leaves[0].clone(),
            &unchanged_header(CAP_RECONCILE_PUBLICATION_V1, 0x5d),
            intent_one,
        )
        .await
        .expect_err("closed service refuses reconciliation");
    assert_eq!(
        closed_reconcile.code(),
        crate::service::ErrorCode::Unavailable
    );
    let closed_publish = expired
        .publish(
            &expired.leaves[1].clone(),
            &header(CAP_PUBLISH_GENERATION_V1, 0x5e),
            attempt_current,
        )
        .await
        .expect_err("closed service refuses publication");
    assert_eq!(
        closed_publish.code(),
        crate::service::ErrorCode::Unavailable
    );
    assert_eq!(expired.service.stats().publish_dispatched(), publish_before);
    assert_eq!(
        expired.service.stats().reconcile_dispatched(),
        reconcile_before
    );
    assert_eq!(expired.objects.counts(), (0, 0, 0));
    assert_eq!(expired.pointer_bytes(), pointer_before);
    assert_eq!(expired.service.active_work(), 0);
}

// ---------------------------------------------------------------------------
// N4 — submission outcomes remain distinct and typed.
// ---------------------------------------------------------------------------

#[tokio::test]
async fn publication_service_n4_submitted_outcomes_are_typed_and_bound() {
    // Applied-but-lost acknowledgment plus a failed proof read is unknown, not
    // a confirmed abort or commit.
    let mut applied = NativeRig::ready("n4-applied").await;
    let prepared = applied.prepare(RemoteBaseGeneration::Empty, "a", 1).await;
    let attempt = applied.attempt(
        applied.pointer().revision().get(),
        RemoteBaseGeneration::Empty,
        &prepared,
        0xa1,
    );
    applied.objects.set_cas_mode(CasMode::UnknownAfterApply);
    applied.objects.fail_read_after_next_cas();
    let outcome = applied
        .publish(
            &applied.leaves[0].clone(),
            &header(CAP_PUBLISH_GENERATION_V1, 0x41),
            attempt.clone(),
        )
        .await
        .expect("outer acceptance");
    assert!(matches!(
        completed(&outcome),
        PublicationCallResult::Failed(PublishError::OutcomeUnknown)
    ));
    assert_eq!(outcome.request_id(), RequestId::new(&[0x41; 16]).unwrap());
    assert_eq!(outcome.capability(), CAP_PUBLISH_GENERATION_V1);
    if let ApplicationOutcome::Publish { attempt: bound, .. } = &outcome {
        assert_eq!(bound, &attempt, "the complete attempt is bound");
    } else {
        panic!("expected a publication outcome");
    }
    // A subsequent publication requires a renewal because the local proof may
    // have been discarded.
    let error = applied
        .publish(
            &applied.leaves[0].clone(),
            &header(CAP_PUBLISH_GENERATION_V1, 0x42),
            attempt,
        )
        .await
        .expect_err("proof uncertainty");
    assert_eq!(error.code(), crate::service::ErrorCode::Unavailable);

    // Definite preapplication rejection is `Unavailable`, never unknown.
    let mut rejected = NativeRig::ready("n4-rejected").await;
    let prepared = rejected.prepare(RemoteBaseGeneration::Empty, "a", 1).await;
    let attempt = rejected.attempt(
        rejected.pointer().revision().get(),
        RemoteBaseGeneration::Empty,
        &prepared,
        0xa1,
    );
    rejected.objects.set_cas_mode(CasMode::Rejected);
    let outcome = rejected
        .publish(
            &rejected.leaves[0].clone(),
            &header(CAP_PUBLISH_GENERATION_V1, 0x43),
            attempt,
        )
        .await
        .expect("outer acceptance");
    assert!(matches!(
        completed(&outcome),
        PublicationCallResult::Failed(PublishError::Unavailable)
    ));

    // A real compare conflict after observation: the original token was fenced
    // by a later revision, so reconciliation proves nonapplication.
    let mut conflict = NativeRig::ready("n4-conflict").await;
    let prepared = conflict.prepare(RemoteBaseGeneration::Empty, "a", 1).await;
    let attempt = conflict.attempt(
        conflict.pointer().revision().get(),
        RemoteBaseGeneration::Empty,
        &prepared,
        0xa1,
    );
    let (arrived, release) = conflict.objects.arm_pre_cas();
    let conflict_leaf = conflict.leaves[0].clone();
    let conflict_header = header(CAP_PUBLISH_GENERATION_V1, 0x44);
    let (result, ()) = tokio::join!(
        conflict.publish(&conflict_leaf, &conflict_header, attempt.clone()),
        async {
            arrived.await.expect("pre-CAS barrier");
            let pointer = conflict.pointer();
            let rival = PublishAttempt::new(
                shard(),
                attempt.recovery_generation(),
                attempt.grant_id(),
                attempt.expected_revision(),
                attempt.base().clone(),
                attempt.candidate().clone(),
                publication(0x99),
            )
            .unwrap();
            let rival_intent = PublicationIntent::new(rival, owner_at(1, 1, 1)).unwrap();
            conflict.raw.insert_raw(
                &crate::publication::intent_key(
                    shard(),
                    generation(1),
                    rival_intent.publication_id(),
                )
                .unwrap(),
                &rival_intent.encode().unwrap(),
            );
            let winner = pointer
                .publish_generation(
                    pointer.revision(),
                    shard(),
                    recovery(1),
                    owner_at(1, 1, 1),
                    pointer.committed(),
                    rival_intent.committed().unwrap(),
                )
                .unwrap();
            let crate::publication::Transition::Changed(winner) = winner else {
                panic!("expected a changed pointer");
            };
            conflict.raw.insert_raw(
                &crate::publication::pointer_key(shard()).unwrap(),
                &winner.encode().unwrap(),
            );
            release.send(()).expect("release CAS gate");
        }
    );
    let outcome = result.expect("outer acceptance");
    assert!(
        matches!(
            completed(&outcome),
            PublicationCallResult::Completed(ReconcileOutcome::Conflict { .. })
        ),
        "outcome: {outcome:?}"
    );

    // Cancellation after the D04 future starts is unknown, never a confirmed
    // abort, and the next publication requires renewal.
    let mut cancelled = NativeRig::ready("n4-cancelled").await;
    let prepared = cancelled.prepare(RemoteBaseGeneration::Empty, "a", 1).await;
    let attempt = cancelled.attempt(
        cancelled.pointer().revision().get(),
        RemoteBaseGeneration::Empty,
        &prepared,
        0xa1,
    );
    let (arrived, release) = cancelled.objects.arm_pre_cas();
    let cancelled_leaf = cancelled.leaves[0].clone();
    let cancelled_header = header(CAP_PUBLISH_GENERATION_V1, 0x45);
    let (result, ()) = tokio::join!(
        cancelled.publish(&cancelled_leaf, &cancelled_header, attempt),
        async {
            arrived.await.expect("pre-CAS barrier");
            cancelled.service.close();
            release.send(()).expect("release cancelled CAS gate");
        }
    );
    let outcome = result.expect("cancellation is a typed outcome");
    assert!(matches!(
        completed(&outcome),
        PublicationCallResult::Failed(PublishError::OutcomeUnknown)
    ));
}

#[tokio::test]
async fn publication_service_n4_deadline_after_submission_is_unknown() {
    let mut rig = NativeRig::ready("n4-deadline").await;
    let prepared = rig.prepare(RemoteBaseGeneration::Empty, "a", 1).await;
    let attempt = rig.attempt(
        rig.pointer().revision().get(),
        RemoteBaseGeneration::Empty,
        &prepared,
        0xa1,
    );
    let (arrived, release) = rig.objects.arm_pre_cas();
    let leaf = rig.leaves[0].clone();
    let mut deadline_header = header(CAP_PUBLISH_GENERATION_V1, 0x46);
    deadline_header.timeout_ms = 200;
    // The pre-CAS barrier proves the D04 submission point was reached. The
    // short wait lets the real request deadline elapse; the typed outcome, not
    // the wait, is the oracle.
    let (result, ()) = tokio::join!(
        rig.publish(&leaf, &deadline_header, attempt.clone()),
        async {
            arrived.await.expect("pre-CAS barrier");
            tokio::time::sleep(std::time::Duration::from_millis(500)).await;
            drop(release);
        }
    );
    let outcome = result.expect("deadline is a typed outcome");
    assert!(
        matches!(
            completed(&outcome),
            PublicationCallResult::Failed(PublishError::OutcomeUnknown)
        ),
        "outcome: {outcome:?}"
    );
    // The deadline was observed after the D04 future started, so the local
    // proof is uncertain and a renewal is required before retrying.
    let error = rig
        .publish(&leaf, &header(CAP_PUBLISH_GENERATION_V1, 0x47), attempt)
        .await
        .expect_err("proof uncertainty after deadline");
    assert_eq!(error.code(), crate::service::ErrorCode::Unavailable);
}

// ---------------------------------------------------------------------------
// N5 — bounded exclusive admission, renewal priority and cleanup.
// ---------------------------------------------------------------------------

#[tokio::test]
async fn publication_service_n5_exclusive_turn_renewal_and_cleanup() {
    let mut rig = NativeRig::ready("n5-exclusive").await;
    let prepared = rig.prepare(RemoteBaseGeneration::Empty, "a", 1).await;
    let attempt = rig.attempt(
        rig.pointer().revision().get(),
        RemoteBaseGeneration::Empty,
        &prepared,
        0xa1,
    );

    // Hold the exclusive turn at a deterministic pre-CAS barrier.
    let (arrived, release) = rig.objects.arm_pre_cas();
    let first_leaf = rig.leaves[0].clone();
    let first_header = header(CAP_PUBLISH_GENERATION_V1, 0x51);
    let (first_result, ()) = tokio::join!(
        rig.publish(&first_leaf, &first_header, attempt.clone()),
        async {
            arrived.await.expect("pre-CAS barrier");
            // The second call is refused immediately by the exclusive gate.
            let second = rig
                .publish(
                    &rig.leaves[0].clone(),
                    &header(CAP_PUBLISH_GENERATION_V1, 0x52),
                    attempt.clone(),
                )
                .await
                .expect_err("exclusive turn busy");
            assert_eq!(second.code(), crate::service::ErrorCode::ResourceExhausted);
            // A due renewal is deferred while the turn is held and refuses new
            // application dispatch.
            assert!(matches!(
                rig.service.renew().await,
                RenewalOutcome::Deferred
            ));
            let refused = rig
                .publish(
                    &rig.leaves[0].clone(),
                    &header(CAP_PUBLISH_GENERATION_V1, 0x53),
                    attempt.clone(),
                )
                .await
                .expect_err("renewal due");
            assert_eq!(refused.code(), crate::service::ErrorCode::Unavailable);
            release.send(()).expect("release publication gate");
        }
    );
    let outcome = first_result.expect("first publication");
    assert!(matches!(
        completed(&outcome),
        PublicationCallResult::Completed(ReconcileOutcome::CommittedCurrent)
    ));
    assert_eq!(rig.service.stats().publish_dispatched(), 1);
    assert_eq!(rig.service.stats().gate_busy(), 1);
    assert_eq!(rig.service.stats().renewal_refusals(), 1);

    // The next free turn is the due renewal, not another application call.
    assert!(matches!(
        rig.service.renew().await,
        RenewalOutcome::Renewed(CoordinatorTick::Stable { .. })
            | RenewalOutcome::Renewed(CoordinatorTick::Changed { .. })
            | RenewalOutcome::Renewed(CoordinatorTick::Acquired { .. })
    ));

    // Cancellation before dispatch: the permit is released and no D04 call is
    // made. This runs on a fresh rig because `close()` cancels admission.
    let mut cancelled = NativeRig::ready("n5-cancel-before").await;
    let prepared = cancelled.prepare(RemoteBaseGeneration::Empty, "a", 1).await;
    let attempt = cancelled.attempt(
        cancelled.pointer().revision().get(),
        RemoteBaseGeneration::Empty,
        &prepared,
        0xa1,
    );
    let (arrived, release) = cancelled.service.arm_pre_dispatch();
    let cancelled_leaf = cancelled.leaves[0].clone();
    let cancelled_header = header(CAP_PUBLISH_GENERATION_V1, 0x54);
    let (result, ()) = tokio::join!(
        cancelled.publish(&cancelled_leaf, &cancelled_header, attempt),
        async {
            arrived.await.expect("pre-dispatch barrier");
            cancelled.service.close();
            release.send(()).expect("release pre-dispatch gate");
        }
    );
    let error = result.expect_err("pre-dispatch cancellation");
    assert_eq!(error.code(), crate::service::ErrorCode::Cancelled);
    assert_eq!(cancelled.service.stats().publish_dispatched(), 0);
    assert_eq!(cancelled.objects.counts(), (0, 0, 0));
    assert_eq!(
        cancelled.service.active_work(),
        0,
        "the refused call released its admission charge"
    );
}

#[tokio::test]
async fn publication_service_n5_expired_proof_failed_renewal_keeps_admission_closed() {
    let mut rig = NativeRig::ready("n5-expired-proof").await;
    let live_before = {
        let coordinator = rig.service.coordinator_for_test().lock().await;
        coordinator.has_live_session()
    };
    assert!(live_before, "service must start with a live local proof");

    let prepared = rig.prepare(RemoteBaseGeneration::Empty, "a", 1).await;
    let prepared_before = prepared.clone();
    let attempt = rig.attempt(
        rig.pointer().revision().get(),
        RemoteBaseGeneration::Empty,
        &prepared,
        0xa1,
    );
    let pointer_before = rig.pointer_bytes();
    let etcd_before = rig.etcd_image();
    rig.objects.reset();

    tokio::time::pause();
    tokio::time::advance(std::time::Duration::from_secs(12) + std::time::Duration::from_nanos(1))
        .await;
    let live_after_advance = {
        let coordinator = rig.service.coordinator_for_test().lock().await;
        coordinator.has_live_session()
    };
    assert!(
        !live_after_advance,
        "the 12-second local validity bound must have expired"
    );

    let renewal = rig.service.renew().await;
    assert!(
        matches!(&renewal, RenewalOutcome::Failed(ControlError::LeaseLost)),
        "expired local proof must renew to exact LeaseLost, got {renewal:?}"
    );
    assert_eq!(
        rig.service.stats().renewals(),
        0,
        "a failed renewal does not count as established proof"
    );
    let refusals_before = rig.service.stats().renewal_refusals();
    let rejected_before = rig.service.stats().pre_dispatch_rejections();
    let dispatch_before = rig.service.stats().publish_dispatched();

    let refused = rig
        .publish(
            &rig.leaves[0].clone(),
            &header(CAP_PUBLISH_GENERATION_V1, 0x55),
            attempt.clone(),
        )
        .await
        .expect_err("failed renewal keeps admission closed");
    assert_eq!(
        refused.code(),
        crate::service::ErrorCode::Unavailable,
        "due renewal refusal is Unavailable"
    );
    assert_eq!(
        rig.service.stats().renewal_refusals(),
        refusals_before + 1,
        "refusal must come from the retained renewal-due gate"
    );
    assert_eq!(
        rig.service.stats().pre_dispatch_rejections(),
        rejected_before + 1,
        "one pre-dispatch rejection is recorded"
    );
    assert_eq!(
        rig.service.stats().publish_dispatched(),
        dispatch_before,
        "no D04 publication dispatch"
    );
    assert_eq!(rig.service.stats().reconcile_dispatched(), 0);
    assert_eq!(rig.objects.counts(), (0, 0, 0));
    assert_eq!(rig.objects.mutations(), (0, 0, 0));
    assert_eq!(rig.pointer_bytes(), pointer_before, "QPUB bytes unchanged");
    assert_eq!(rig.etcd_image(), etcd_before, "etcd image unchanged");
    assert_eq!(prepared, prepared_before, "prepared candidate unchanged");
    assert_eq!(rig.service.active_work(), 0);

    // Fresh live proof control: expire only the residual leader lease, acquire
    // a new proof, then publish the original prepared candidate exactly once.
    rig.expire_leader_lease();
    let renewed = rig.service.renew().await;
    assert!(
        matches!(
            &renewed,
            RenewalOutcome::Renewed(CoordinatorTick::Acquired { .. })
        ),
        "fresh leader lease must reacquire proof, got {renewed:?}"
    );
    assert_eq!(rig.service.stats().renewals(), 1);
    // The live proof is established; resume normal time so unrelated core
    // materialization work cannot be auto-advanced into the request deadline.
    tokio::time::resume();
    let outcome = rig
        .publish(
            &rig.leaves[0].clone(),
            &header(CAP_PUBLISH_GENERATION_V1, 0x56),
            attempt.clone(),
        )
        .await
        .expect("successful renewal clears due admission");
    assert!(
        matches!(
            completed(&outcome),
            PublicationCallResult::Completed(ReconcileOutcome::CommittedCurrent)
        ),
        "post-renewal outcome: {outcome:?}"
    );
    assert_eq!(rig.service.stats().publish_dispatched(), 1);
    assert_eq!(rig.objects.swaps.load(Ordering::SeqCst), 1);
    assert_eq!(
        rig.pointer()
            .committed()
            .expect("committed generation")
            .publication_id(),
        attempt.publication_id()
    );
    assert_eq!(rig.service.active_work(), 0);
}

#[tokio::test]
async fn publication_service_t6_local_proof_validity_boundary_refuses_then_fresh_proof_renews() {
    let mut rig = NativeRig::ready("t6-proof-boundary").await;
    let live_before = {
        let coordinator = rig.service.coordinator_for_test().lock().await;
        coordinator.has_live_session()
    };
    assert!(live_before, "service must start with a live local proof");
    let leader_key = leader_key();
    let leader_before_bytes = rig.model_value(&leader_key).expect("leader key exists");
    let leader_before =
        crate::control::decode_leader(&leader_before_bytes, cid().as_bytes(), NATIVE)
            .expect("valid leader record");
    let prepared = rig.prepare(RemoteBaseGeneration::Empty, "a", 1).await;
    let attempt = rig.attempt(
        rig.pointer().revision().get(),
        RemoteBaseGeneration::Empty,
        &prepared,
        0xa1,
    );
    let pointer_before = rig.pointer_bytes();
    let etcd_before = rig.etcd_image();
    rig.objects.reset();

    // Cross the exact local proof validity bound (15s lease minus 3s margin).
    tokio::time::pause();
    tokio::time::advance(std::time::Duration::from_secs(12) + std::time::Duration::from_nanos(1))
        .await;
    let live_after_advance = {
        let coordinator = rig.service.coordinator_for_test().lock().await;
        coordinator.has_live_session()
    };
    assert!(
        !live_after_advance,
        "the 12-second local validity bound must have expired"
    );
    assert_eq!(
        rig.model_value(&leader_key).as_deref(),
        Some(leader_before_bytes.as_slice()),
        "aged local proof leaves the authoritative leader key identity unchanged"
    );
    let refused = rig.service.renew().await;
    assert!(
        matches!(&refused, RenewalOutcome::Failed(ControlError::LeaseLost)),
        "aged local proof must refuse renewal with exact LeaseLost, got {refused:?}"
    );
    assert_eq!(
        rig.service.stats().renewals(),
        0,
        "aged refusal is not counted as an established proof"
    );
    let publish_before = rig.service.stats().publish_dispatched();
    let publish_error = rig
        .publish(
            &rig.leaves[0].clone(),
            &header(CAP_PUBLISH_GENERATION_V1, 0x57),
            attempt.clone(),
        )
        .await
        .expect_err("aged proof keeps publication fenced before dispatch");
    assert_eq!(publish_error.code(), crate::service::ErrorCode::Unavailable);
    assert_eq!(
        rig.service.stats().publish_dispatched(),
        publish_before,
        "aged proof refusal reaches no D04 dispatch"
    );
    assert_eq!(rig.objects.counts(), (0, 0, 0));
    assert_eq!(rig.pointer_bytes(), pointer_before);
    assert_eq!(rig.etcd_image(), etcd_before);

    // Fresh-proof positive pair: expire only the remote leader lease, acquire
    // a new distinct live proof, then publish the original candidate once.
    rig.expire_leader_lease();
    let fresh = rig.service.renew().await;
    assert!(
        matches!(
            &fresh,
            RenewalOutcome::Renewed(CoordinatorTick::Acquired { .. })
        ),
        "fresh leader lease must acquire a new proof, got {fresh:?}"
    );
    assert_eq!(rig.service.stats().renewals(), 1);
    let live_after_fresh = {
        let coordinator = rig.service.coordinator_for_test().lock().await;
        coordinator.has_live_session()
    };
    assert!(
        live_after_fresh,
        "fresh renewal must leave a live local proof"
    );
    let leader_after_bytes = rig
        .model_value(&leader_key)
        .expect("fresh leader key exists");
    let leader_after = crate::control::decode_leader(&leader_after_bytes, cid().as_bytes(), NATIVE)
        .expect("fresh leader record");
    assert_ne!(
        leader_after.lease_id, leader_before.lease_id,
        "fresh proof carries a distinct newly granted leader lease identity"
    );
    tokio::time::resume();
    let outcome = rig
        .publish(
            &rig.leaves[0].clone(),
            &header(CAP_PUBLISH_GENERATION_V1, 0x58),
            attempt.clone(),
        )
        .await
        .expect("fresh proof admits publication");
    assert!(matches!(
        completed(&outcome),
        PublicationCallResult::Completed(ReconcileOutcome::CommittedCurrent)
    ));
    assert_eq!(rig.service.stats().publish_dispatched(), 1);
    assert_eq!(rig.objects.counts().1, 1);
    assert_eq!(
        rig.pointer()
            .committed()
            .expect("committed generation")
            .publication_id(),
        attempt.publication_id()
    );
    assert_eq!(rig.service.active_work(), 0);

    // Stage-matched negative control: hold a real admitted publish at the
    // pre-dispatch barrier across its eight-second deadline and the remaining
    // cleanup interval. A two-second pre-age makes that observed interval cross
    // the twelve-second local validity bound without an in-phase renewal.
    let mut negative = NativeRig::ready("t6-held-negative").await;
    let negative_prepared = negative.prepare(RemoteBaseGeneration::Empty, "a", 1).await;
    let negative_attempt = negative.attempt(
        negative.pointer().revision().get(),
        RemoteBaseGeneration::Empty,
        &negative_prepared,
        0xa1,
    );
    let negative_leader_before = negative
        .model_value(&leader_key)
        .expect("negative leader key exists");
    let negative_pointer_before = negative.pointer_bytes();
    let negative_etcd_before = negative.etcd_image();
    negative.objects.reset();
    tokio::time::pause();
    tokio::time::advance(Duration::from_secs(2)).await;
    let negative_live_after_pre_age = {
        let coordinator = negative.service.coordinator_for_test().lock().await;
        coordinator.has_live_session()
    };
    assert!(
        negative_live_after_pre_age,
        "two-second pre-age must leave the local proof live"
    );
    let (negative_arrived, negative_release) = negative.service.arm_pre_dispatch_releasing_turn();
    let negative_service = Arc::clone(&negative.service);
    let negative_leaf = negative.leaves[0].clone();
    let negative_header = header_with_timeout(CAP_PUBLISH_GENERATION_V1, 0x59, 8_000);
    let mut negative_task = tokio::spawn(async move {
        negative_service
            .publish_generation(
                Some(&negative_leaf),
                &negative_header,
                None,
                negative_attempt,
            )
            .await
    });
    tokio::select! {
        biased;
        arrived = negative_arrived => arrived.expect("negative pre-dispatch arrival"),
        outcome = &mut negative_task => {
            panic!("negative held publish completed before pre-dispatch arrival: {outcome:?}");
        }
    }
    assert_eq!(
        negative.service.active_work(),
        1,
        "negative held publish is admitted at pre-dispatch arrival"
    );
    assert_eq!(negative.stats().publish_dispatched(), 0);
    assert_eq!(negative.objects.counts(), (0, 0, 0));
    assert_eq!(negative.objects.mutations(), (0, 0, 0));
    assert_eq!(negative.pointer_bytes(), negative_pointer_before);
    assert_eq!(negative.etcd_image(), negative_etcd_before);
    assert_eq!(
        negative.model_value(&leader_key).as_deref(),
        Some(negative_leader_before.as_slice())
    );
    tokio::time::advance(Duration::from_secs(8) + Duration::from_millis(1)).await;
    let negative_error = negative_task
        .await
        .expect("negative held publish task join")
        .expect_err("held publish deadline must refuse before D04 dispatch");
    assert_eq!(
        negative_error.code(),
        crate::service::ErrorCode::DeadlineExceeded,
        "held pre-dispatch deadline must be typed DeadlineExceeded"
    );
    assert_eq!(negative.service.active_work(), 0);
    assert_eq!(negative.stats().publish_dispatched(), 0);
    assert_eq!(negative.stats().reconcile_dispatched(), 0);
    assert_eq!(negative.objects.counts(), (0, 0, 0));
    assert_eq!(negative.objects.mutations(), (0, 0, 0));
    assert_eq!(negative.pointer_bytes(), negative_pointer_before);
    assert_eq!(negative.etcd_image(), negative_etcd_before);
    // Model the remaining cleanup interval up to the observed eleven-second
    // cutoff. Together with the two-second pre-age the local proof is now
    // beyond its twelve-second validity boundary.
    tokio::time::advance(Duration::from_secs(3)).await;
    let negative_live_after_interval = {
        let coordinator = negative.service.coordinator_for_test().lock().await;
        coordinator.has_live_session()
    };
    assert!(
        !negative_live_after_interval,
        "pre-aged local proof must expire across the observed held plus cleanup interval"
    );
    let negative_renewal = negative.service.renew().await;
    assert!(
        matches!(
            &negative_renewal,
            RenewalOutcome::Failed(ControlError::LeaseLost)
        ),
        "post-phase renewal without an in-phase renewal must fail with exact LeaseLost, got {negative_renewal:?}"
    );
    assert_eq!(
        negative.stats().renewals(),
        0,
        "failed post-phase renewal is not an established proof"
    );
    assert_eq!(negative.objects.counts(), (0, 0, 0));
    assert_eq!(negative.objects.mutations(), (0, 0, 0));
    assert_eq!(negative.pointer_bytes(), negative_pointer_before);
    assert_eq!(negative.etcd_image(), negative_etcd_before);
    assert_eq!(
        negative.model_value(&leader_key).as_deref(),
        Some(negative_leader_before.as_slice()),
        "aged local proof leaves the authoritative leader key identity unchanged"
    );
    assert_eq!(negative.service.active_work(), 0);
    drop(negative_release);
    tokio::time::resume();

    // Stage-matched positive control: the same held pre-dispatch stage and
    // interval, but one typed in-phase renewal preserves a live proof through
    // the deadline and cleanup interval and permits one subsequent publication.
    let mut positive = NativeRig::ready("t6-held-positive").await;
    let positive_prepared = positive.prepare(RemoteBaseGeneration::Empty, "a", 1).await;
    let positive_attempt = positive.attempt(
        positive.pointer().revision().get(),
        RemoteBaseGeneration::Empty,
        &positive_prepared,
        0xa1,
    );
    let positive_leader_before = positive
        .model_value(&leader_key)
        .expect("positive leader key exists");
    let positive_pointer_before = positive.pointer_bytes();
    positive.objects.reset();
    tokio::time::pause();
    tokio::time::advance(Duration::from_secs(2)).await;
    let positive_live_after_pre_age = {
        let coordinator = positive.service.coordinator_for_test().lock().await;
        coordinator.has_live_session()
    };
    assert!(
        positive_live_after_pre_age,
        "positive pre-age leaves the local proof live"
    );
    let (positive_arrived, positive_release) = positive.service.arm_pre_dispatch_releasing_turn();
    let positive_service = Arc::clone(&positive.service);
    let positive_leaf = positive.leaves[0].clone();
    let positive_header = header_with_timeout(CAP_PUBLISH_GENERATION_V1, 0x5a, 8_000);
    let positive_task_attempt = positive_attempt.clone();
    let mut positive_task = tokio::spawn(async move {
        positive_service
            .publish_generation(
                Some(&positive_leaf),
                &positive_header,
                None,
                positive_task_attempt,
            )
            .await
    });
    tokio::select! {
        biased;
        arrived = positive_arrived => arrived.expect("positive pre-dispatch arrival"),
        outcome = &mut positive_task => {
            panic!("positive held publish completed before pre-dispatch arrival: {outcome:?}");
        }
    }
    tokio::time::advance(Duration::from_secs(4)).await;
    assert_eq!(
        positive.service.active_work(),
        1,
        "positive held publish remains admitted at the in-phase renewal point"
    );
    let positive_live_before_renewal = {
        let coordinator = positive.service.coordinator_for_test().lock().await;
        coordinator.has_live_session()
    };
    assert!(
        positive_live_before_renewal,
        "local proof is still live before the in-phase renewal"
    );
    let positive_stats_before_renewal = positive.stats();
    let positive_in_phase = positive.service.renew().await;
    assert!(
        matches!(&positive_in_phase, RenewalOutcome::Renewed(_)),
        "in-phase renewal while the same request is held must succeed, got {positive_in_phase:?}"
    );
    assert_eq!(
        positive.service.active_work(),
        1,
        "in-phase renewal leaves the held publish admitted"
    );
    assert_eq!(
        positive.stats().renewals(),
        positive_stats_before_renewal.renewals() + 1
    );
    assert_eq!(
        positive.stats().renewal_refusals(),
        positive_stats_before_renewal.renewal_refusals()
    );
    assert_eq!(positive.stats().publish_dispatched(), 0);
    assert_eq!(positive.stats().reconcile_dispatched(), 0);
    assert_eq!(
        positive.objects.counts(),
        (0, 0, 0),
        "in-phase renewal causes no publication or pointer side effect"
    );
    assert_eq!(positive.objects.mutations(), (0, 0, 0));
    assert_eq!(positive.pointer_bytes(), positive_pointer_before);
    assert_eq!(
        positive.model_value(&leader_key).as_deref(),
        Some(positive_leader_before.as_slice()),
        "in-phase renewal preserves the authoritative leader key identity"
    );
    tokio::time::advance(Duration::from_secs(4) + Duration::from_millis(1)).await;
    let positive_error = positive_task
        .await
        .expect("positive held publish task join")
        .expect_err("held publish deadline must refuse before D04 dispatch");
    assert_eq!(
        positive_error.code(),
        crate::service::ErrorCode::DeadlineExceeded
    );
    assert_eq!(positive.service.active_work(), 0);
    assert_eq!(positive.stats().publish_dispatched(), 0);
    assert_eq!(positive.objects.counts(), (0, 0, 0));
    assert_eq!(positive.objects.mutations(), (0, 0, 0));
    assert_eq!(positive.pointer_bytes(), positive_pointer_before);
    tokio::time::advance(Duration::from_secs(3)).await;
    let positive_live_after_interval = {
        let coordinator = positive.service.coordinator_for_test().lock().await;
        coordinator.has_live_session()
    };
    assert!(
        positive_live_after_interval,
        "in-phase renewal must keep the proof live across the held plus cleanup interval"
    );
    let positive_post_phase = positive.service.renew().await;
    assert!(
        matches!(&positive_post_phase, RenewalOutcome::Renewed(_)),
        "post-phase renewal after an in-phase renewal must establish fresh proof, got {positive_post_phase:?}"
    );
    assert_eq!(positive.stats().renewals(), 2);
    assert_eq!(positive.objects.counts(), (0, 0, 0));
    assert_eq!(positive.objects.mutations(), (0, 0, 0));
    assert_eq!(positive.pointer_bytes(), positive_pointer_before);
    assert_eq!(
        positive.model_value(&leader_key).as_deref(),
        Some(positive_leader_before.as_slice())
    );
    drop(positive_release);
    tokio::time::resume();
    let subsequent = positive
        .publish(
            &positive.leaves[0].clone(),
            &header(CAP_PUBLISH_GENERATION_V1, 0x5b),
            positive_attempt.clone(),
        )
        .await
        .expect("post-phase renewed proof admits one legitimate publication");
    assert!(matches!(
        completed(&subsequent),
        PublicationCallResult::Completed(ReconcileOutcome::CommittedCurrent)
    ));
    assert_eq!(positive.stats().publish_dispatched(), 1);
    assert_eq!(positive.objects.counts().1, 1);
    assert_eq!(
        positive
            .pointer()
            .committed()
            .expect("committed generation")
            .publication_id(),
        positive_attempt.publication_id()
    );
    assert_eq!(positive.service.active_work(), 0);
}

#[tokio::test]
async fn publication_service_t6_ordinary_publish_guard_defers_renewal() {
    let mut rig = NativeRig::ready("t6-ordinary-paused").await;
    let prepared = rig.prepare(RemoteBaseGeneration::Empty, "a", 1).await;
    let attempt = rig.attempt(
        rig.pointer().revision().get(),
        RemoteBaseGeneration::Empty,
        &prepared,
        0xa1,
    );
    let leader_key = leader_key();
    let leader_before = rig.model_value(&leader_key).expect("leader key exists");
    let pointer_before = rig.pointer_bytes();
    let etcd_before = rig.etcd_image();
    rig.objects.reset();
    let (arrived, release) = rig.service.arm_pre_dispatch();
    let service = Arc::clone(&rig.service);
    let leaf = rig.leaves[0].clone();
    let request = header_with_timeout(CAP_PUBLISH_GENERATION_V1, 0x5c, 5_000);
    let mut task = tokio::spawn(async move {
        service
            .publish_generation(Some(&leaf), &request, None, attempt)
            .await
    });
    tokio::time::timeout(Duration::from_secs(5), async {
        tokio::select! {
            biased;
            arrived = arrived => arrived.expect("ordinary pre-dispatch arrival"),
            outcome = &mut task => {
                panic!("ordinary paused publish completed before arrival: {outcome:?}");
            }
        }
    })
    .await
    .expect("ordinary pre-dispatch arrival bounded");
    assert_eq!(
        rig.service.active_work(),
        1,
        "one real admitted publish is held at the ordinary pre-dispatch gate"
    );
    assert_eq!(rig.stats().publish_dispatched(), 0);
    assert_eq!(rig.stats().reconcile_dispatched(), 0);
    assert_eq!(rig.objects.counts(), (0, 0, 0));
    assert_eq!(rig.objects.mutations(), (0, 0, 0));
    assert_eq!(rig.pointer_bytes(), pointer_before);
    assert_eq!(rig.etcd_image(), etcd_before);
    assert_eq!(
        rig.model_value(&leader_key).as_deref(),
        Some(leader_before.as_slice())
    );
    let renewals_before = rig.stats().renewals();
    let refusals_before = rig.stats().renewal_refusals();
    let renewal = rig.service.renew().await;
    assert!(
        matches!(renewal, RenewalOutcome::Deferred),
        "renewal must defer while the ordinary publish holds the Coordinator turn, got {renewal:?}"
    );
    assert_eq!(
        rig.stats().renewals(),
        renewals_before,
        "a deferred renewal establishes no proof"
    );
    assert_eq!(
        rig.stats().renewal_refusals(),
        refusals_before,
        "a deferred renewal is not counted as an admission refusal"
    );
    assert_eq!(
        rig.service.active_work(),
        1,
        "deferred renewal leaves the same admitted publish held"
    );
    assert_eq!(
        rig.stats().publish_dispatched(),
        0,
        "deferred renewal never lets the held publish dispatch"
    );
    assert_eq!(rig.stats().reconcile_dispatched(), 0);
    assert_eq!(rig.objects.counts(), (0, 0, 0));
    assert_eq!(rig.objects.mutations(), (0, 0, 0));
    assert_eq!(rig.pointer_bytes(), pointer_before);
    assert_eq!(rig.etcd_image(), etcd_before);
    assert_eq!(
        rig.model_value(&leader_key).as_deref(),
        Some(leader_before.as_slice())
    );
    rig.service.close();
    let outcome = tokio::time::timeout(Duration::from_secs(5), task)
        .await
        .expect("cancelled ordinary publish joined")
        .expect("ordinary publish task");
    let error = outcome.expect_err("cancellation refuses the held publish before D04");
    assert_eq!(error.code(), crate::service::ErrorCode::Cancelled);
    drop(release);
    assert_eq!(rig.service.active_work(), 0);
    assert_eq!(rig.stats().publish_dispatched(), 0);
    assert_eq!(rig.stats().reconcile_dispatched(), 0);
    assert_eq!(rig.objects.counts(), (0, 0, 0));
    assert_eq!(rig.objects.mutations(), (0, 0, 0));
    assert_eq!(rig.pointer_bytes(), pointer_before);
    assert_eq!(rig.etcd_image(), etcd_before);
}

#[tokio::test]
async fn publication_service_t6_release_turn_hook_fails_closed_on_early_release() {
    // Explicit release already waiting before the request reaches the pause.
    let mut pre_sent = NativeRig::ready("t6-release-turn-pre-sent").await;
    let prepared = pre_sent.prepare(RemoteBaseGeneration::Empty, "a", 1).await;
    let attempt = pre_sent.attempt(
        pre_sent.pointer().revision().get(),
        RemoteBaseGeneration::Empty,
        &prepared,
        0xa1,
    );
    let leader_key = leader_key();
    let leader_before = pre_sent
        .model_value(&leader_key)
        .expect("pre-sent leader key exists");
    let pointer_before = pre_sent.pointer_bytes();
    let etcd_before = pre_sent.etcd_image();
    pre_sent.objects.reset();
    let (arrived, release) = pre_sent.service.arm_pre_dispatch_releasing_turn();
    release.send(()).expect("send explicit early release");
    let request = header_with_timeout(CAP_PUBLISH_GENERATION_V1, 0x5d, 5_000);
    let error = pre_sent
        .publish(&pre_sent.leaves[0].clone(), &request, attempt)
        .await
        .expect_err("pre-sent explicit release must fail closed before D04 dispatch");
    arrived.await.expect("pre-dispatch arrival observed");
    assert_eq!(error.code(), crate::service::ErrorCode::Cancelled);
    assert_eq!(pre_sent.service.active_work(), 0);
    assert_eq!(pre_sent.stats().publish_dispatched(), 0);
    assert_eq!(pre_sent.stats().reconcile_dispatched(), 0);
    assert_eq!(pre_sent.objects.counts(), (0, 0, 0));
    assert_eq!(pre_sent.objects.mutations(), (0, 0, 0));
    assert_eq!(pre_sent.pointer_bytes(), pointer_before);
    assert_eq!(pre_sent.etcd_image(), etcd_before);
    assert_eq!(
        pre_sent.model_value(&leader_key).as_deref(),
        Some(leader_before.as_slice())
    );

    // Explicit release after the observed pre-dispatch arrival but while the
    // request is still live and before its deadline.
    let mut held = NativeRig::ready("t6-release-turn-held").await;
    let prepared = held.prepare(RemoteBaseGeneration::Empty, "a", 1).await;
    let attempt = held.attempt(
        held.pointer().revision().get(),
        RemoteBaseGeneration::Empty,
        &prepared,
        0xa1,
    );
    let leader_before = held
        .model_value(&leader_key)
        .expect("held leader key exists");
    let pointer_before = held.pointer_bytes();
    let etcd_before = held.etcd_image();
    held.objects.reset();
    let (arrived, release) = held.service.arm_pre_dispatch_releasing_turn();
    let service = Arc::clone(&held.service);
    let leaf = held.leaves[0].clone();
    let request = header_with_timeout(CAP_PUBLISH_GENERATION_V1, 0x5e, 5_000);
    let mut task = tokio::spawn(async move {
        service
            .publish_generation(Some(&leaf), &request, None, attempt)
            .await
    });
    tokio::time::timeout(Duration::from_secs(5), async {
        tokio::select! {
            biased;
            arrived = arrived => arrived.expect("release-turn pre-dispatch arrival"),
            outcome = &mut task => {
                panic!("release-turn publish completed before arrival: {outcome:?}");
            }
        }
    })
    .await
    .expect("release-turn pre-dispatch arrival bounded");
    assert_eq!(held.service.active_work(), 1);
    assert_eq!(held.stats().publish_dispatched(), 0);
    assert_eq!(held.objects.counts(), (0, 0, 0));
    release
        .send(())
        .expect("send explicit early release after arrival");
    let outcome = tokio::time::timeout(Duration::from_secs(5), task)
        .await
        .expect("early-released request joined")
        .expect("release-turn publish task");
    let error = outcome.expect_err("early release must fail closed before D04 dispatch");
    assert_eq!(error.code(), crate::service::ErrorCode::Cancelled);
    assert_eq!(held.service.active_work(), 0);
    assert_eq!(held.stats().publish_dispatched(), 0);
    assert_eq!(held.stats().reconcile_dispatched(), 0);
    assert_eq!(held.objects.counts(), (0, 0, 0));
    assert_eq!(held.objects.mutations(), (0, 0, 0));
    assert_eq!(held.pointer_bytes(), pointer_before);
    assert_eq!(held.etcd_image(), etcd_before);
    assert_eq!(
        held.model_value(&leader_key).as_deref(),
        Some(leader_before.as_slice())
    );
}

// ---------------------------------------------------------------------------
// Five-identity capacity fixture (F4/N5).
// ---------------------------------------------------------------------------

struct CapacityRig {
    model: Arc<Mutex<Model>>,
    connector: FakeConnector,
    service: Arc<PublicationService<FakeConnector, CountingStore>>,
    raw: Arc<FakeObjectStore>,
    objects: Arc<CountingStore>,
    leaves: Vec<Vec<u8>>,
    _nodes: Vec<NodeDriver<FakeConnector>>,
    workspaces: Vec<std::path::PathBuf>,
}

impl CapacityRig {
    async fn ready(name: &str) -> Self {
        let (model, _seed) = model_with_catalog(1);
        let connector = FakeConnector::new(Arc::clone(&model));
        bootstrap(&connector).await;

        let leaves: Vec<Vec<u8>> = (1..=5u8)
            .map(|tag| format!("capacity-service-leaf-{tag}").into_bytes())
            .collect();
        let fingerprints: Vec<[u8; 32]> = leaves.iter().map(|leaf| fingerprint_of(leaf)).collect();
        let entries: Vec<EnrollmentEntry> = (1..=5usize)
            .map(|index| {
                EnrollmentEntry::new(
                    format!("capacity-node-{index}"),
                    fingerprints[index - 1],
                    NodeId::new(index as u64).unwrap(),
                    Incarnation::new(1).unwrap(),
                    ServiceRole::SearchNode,
                )
                .unwrap()
            })
            .collect();
        let roster = EnrollmentRoster::new(cid(), NATIVE, entries).unwrap();
        let profiles: Vec<NodeProfile> = (1..=5u64)
            .map(|id| {
                if id == 1 {
                    profile(1, 1, RoleMask::BOTH, 2, 2, 1)
                } else {
                    profile(id, id as u32, RoleMask::READER, 2, 0, 1)
                }
            })
            .collect();
        let mut coord = guarded_coord(connector.clone(), roster, &profiles, TestPlacement::new());
        assert!(matches!(
            coord.tick().await.unwrap(),
            CoordinatorTick::Acquired { .. }
        ));
        for node_profile in &profiles {
            assert_eq!(
                coord.configure_node(*node_profile).await.unwrap(),
                ChangeOutcome::Changed
            );
        }
        let mut nodes = Vec::new();
        for id in 1..=5u64 {
            let roles = if id == 1 {
                RoleMask::BOTH
            } else {
                RoleMask::READER
            };
            let mut node =
                NodeDriver::new(connector.clone(), NodeId::new(id).unwrap(), advert(roles));
            assert!(matches!(
                node.tick().await.unwrap(),
                NodeTick::Registered { incarnation } if incarnation == Incarnation::new(1).unwrap()
            ));
            nodes.push(node);
        }
        assert_eq!(
            coord.bootstrap_enrollment().await.unwrap(),
            ChangeOutcome::Changed
        );
        for id in 1..=5u64 {
            assert_eq!(
                coord
                    .enrol_node(NodeId::new(id).unwrap(), Incarnation::new(1).unwrap())
                    .await
                    .unwrap(),
                ChangeOutcome::Changed
            );
        }
        assert_eq!(
            coord.manage_index(id1(), policy_one()).await.unwrap(),
            ChangeOutcome::Changed
        );
        for _ in 0..40 {
            if matches!(coord.tick().await.unwrap(), CoordinatorTick::Changed { .. }) {
                let view = read_view(&connector).await;
                if view.managed()[0].shards()[0]
                    .writer()
                    .is_some_and(|writer| writer.node_id() == NodeId::new(1).unwrap())
                {
                    break;
                }
            }
        }
        let view = read_view(&connector).await;
        assert!(
            view.managed()[0].shards()[0]
                .writer()
                .is_some_and(|writer| writer.node_id() == NodeId::new(1).unwrap()),
            "node one is the single writer"
        );

        let raw = Arc::new(FakeObjectStore::new(
            ObjectStoreCapabilities::IMMUTABLE_BASELINE.with_conditional_versioned_update(true),
        ));
        let key = crate::publication::pointer_key(shard()).unwrap();
        raw.insert_raw(
            &key,
            &crate::publication::PublicationPointer::initial(shard())
                .encode()
                .unwrap(),
        );
        let objects = Arc::new(CountingStore::new(Arc::clone(&raw)));
        let operation = provisioning_op(0x93);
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
                .finish_provisioning(id1(), operation, op(0x94), objects.as_ref())
                .await
                .unwrap(),
            FinishOutcome::Provisioned
        );
        let allocated = coord
            .allocate_writer_grant(shard(), objects.as_ref())
            .await
            .unwrap();
        assert_eq!(allocated.grant_id(), grant(1));
        assert_eq!(
            coord
                .install_owner(shard(), allocated.grant_id(), objects.as_ref())
                .await
                .unwrap()
                .owner(),
            owner_at(1, 1, 1)
        );

        let scope = AuthorityScope::new(cid(), NATIVE, shard()).unwrap();
        let bindings: Vec<PeerBinding> = (1..=5usize)
            .map(|index| {
                PeerBinding::new(
                    fingerprints[index - 1],
                    format!("capacity-node-{index}"),
                    ServiceRole::SearchNode,
                )
                .unwrap()
            })
            .collect();
        let service = Arc::new(
            PublicationService::new(
                bindings,
                coord,
                scope,
                Arc::clone(&objects),
                PublicationVerifier::new(temp_workspace(name)),
            )
            .unwrap(),
        );
        objects.reset();
        Self {
            model,
            connector,
            service,
            raw,
            objects,
            leaves,
            _nodes: nodes,
            workspaces: Vec::new(),
        }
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
            .object(&crate::publication::pointer_key(shard()).unwrap())
            .expect("canonical pointer")
    }

    fn pointer(&self) -> crate::publication::PublicationPointer {
        crate::publication::PublicationPointer::decode(&self.pointer_bytes(), shard()).unwrap()
    }

    async fn prepare(
        &mut self,
        base: RemoteBaseGeneration,
        key: &str,
        value: i64,
    ) -> PreparedGeneration {
        let workspace = temp_workspace(&format!("capacity-writer-{key}"));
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

    fn attempt(
        &self,
        base: RemoteBaseGeneration,
        candidate: &PreparedGeneration,
        publication_byte: u8,
    ) -> PublishAttempt {
        PublishAttempt::new(
            shard(),
            grant(1).recovery_generation(),
            grant(1),
            revision(self.pointer().revision().get()),
            base,
            candidate.candidate().clone(),
            publication(publication_byte),
        )
        .unwrap()
    }
}

impl Drop for CapacityRig {
    fn drop(&mut self) {
        for workspace in &self.workspaces {
            let _ = std::fs::remove_dir_all(workspace);
        }
        let _ = std::fs::remove_dir_all(self.service.scope().shard().cluster().to_string());
    }
}

#[tokio::test]
async fn publication_service_f4_admission_capacity_limits_are_exact_and_release() {
    // Per-principal limit: four held calls from one principal fill its four
    // permits; its fifth is refused while another principal can still enter.
    let mut per_principal = CapacityRig::ready("f4-per-principal").await;
    let prepared = per_principal
        .prepare(RemoteBaseGeneration::Empty, "a", 1)
        .await;
    let attempt = per_principal.attempt(RemoteBaseGeneration::Empty, &prepared, 0xa1);
    let etcd_before = per_principal.etcd_image();
    let pointer_before = per_principal.pointer_bytes();
    per_principal.objects.reset();
    let connector_invocations = per_principal.connector.invocations().len();
    let (mut arrived, release) = per_principal.service.arm_service_entry();
    let mut tasks = Vec::new();
    for index in 0..4u8 {
        let service = Arc::clone(&per_principal.service);
        let leaf = per_principal.leaves[0].clone();
        let attempt = attempt.clone();
        let call_header = header(CAP_PUBLISH_GENERATION_V1, 0x90 + index);
        tasks.push(tokio::spawn(async move {
            service
                .publish_generation(Some(&leaf), &call_header, None, attempt)
                .await
        }));
    }
    for _ in 0..4 {
        tokio::time::timeout(std::time::Duration::from_secs(2), arrived.recv())
            .await
            .expect("per-principal arrival bound")
            .expect("per-principal arrival");
    }
    assert_eq!(
        per_principal.service.active_work(),
        4,
        "four same-principal calls hold exactly four permits"
    );

    let overflow = tokio::time::timeout(
        std::time::Duration::from_secs(2),
        per_principal.service.publish_generation(
            Some(&per_principal.leaves[0]),
            &header(CAP_PUBLISH_GENERATION_V1, 0x9f),
            None,
            attempt.clone(),
        ),
    )
    .await
    .expect("fifth same-principal refusal is immediate")
    .expect_err("fifth same-principal call over capacity");
    assert_eq!(
        overflow.code(),
        crate::service::ErrorCode::ResourceExhausted
    );
    assert_eq!(per_principal.service.active_work(), 4);
    assert!(
        arrived.try_recv().is_err(),
        "refused fifth call never enters the service barrier"
    );
    assert_eq!(per_principal.service.stats().publish_dispatched(), 0);
    assert_eq!(per_principal.objects.counts(), (0, 0, 0));
    assert_eq!(per_principal.pointer_bytes(), pointer_before);
    assert_eq!(per_principal.etcd_image(), etcd_before);
    assert_eq!(
        per_principal.connector.invocations().len(),
        connector_invocations,
        "overflow performs no Coordinator work"
    );

    let other_service = Arc::clone(&per_principal.service);
    let other_leaf = per_principal.leaves[1].clone();
    let other_attempt = attempt.clone();
    let other_header = header(CAP_PUBLISH_GENERATION_V1, 0x9e);
    let other_task = tokio::spawn(async move {
        other_service
            .publish_generation(Some(&other_leaf), &other_header, None, other_attempt)
            .await
    });
    tokio::time::timeout(std::time::Duration::from_secs(2), arrived.recv())
        .await
        .expect("other-principal arrival bound")
        .expect("other-principal arrival");
    assert_eq!(
        per_principal.service.active_work(),
        5,
        "another principal enters while the first principal is at its limit"
    );
    assert_eq!(per_principal.service.stats().publish_dispatched(), 0);
    assert_eq!(per_principal.objects.counts(), (0, 0, 0));
    assert_eq!(
        per_principal.connector.invocations().len(),
        connector_invocations
    );

    for task in &tasks {
        task.abort();
    }
    other_task.abort();
    for task in tasks {
        let _ = task.await;
    }
    let _ = other_task.await;
    assert_eq!(
        per_principal.service.active_work(),
        0,
        "aborted parked calls release their global and per-principal permits"
    );

    // Barrier release control: one authorized call proceeds to exactly one D04
    // invocation after the barrier is released.
    let release_service = Arc::clone(&per_principal.service);
    let release_leaf = per_principal.leaves[0].clone();
    let release_header = header(CAP_PUBLISH_GENERATION_V1, 0x9d);
    let release_attempt = attempt.clone();
    let release_task = tokio::spawn(async move {
        release_service
            .publish_generation(Some(&release_leaf), &release_header, None, release_attempt)
            .await
    });
    tokio::time::timeout(std::time::Duration::from_secs(2), arrived.recv())
        .await
        .expect("release arrival bound")
        .expect("release arrival");
    release.send(true).expect("release service-entry barrier");
    let outcome = tokio::time::timeout(std::time::Duration::from_secs(10), release_task)
        .await
        .expect("released call bound")
        .expect("released task")
        .expect("released publication");
    assert!(matches!(
        completed(&outcome),
        PublicationCallResult::Completed(ReconcileOutcome::CommittedCurrent)
    ));
    assert_eq!(per_principal.service.stats().publish_dispatched(), 1);
    assert_eq!(per_principal.objects.swaps.load(Ordering::SeqCst), 1);
    assert_eq!(per_principal.service.active_work(), 0);

    // Global limit: sixteen calls across four principals fill the global
    // sixteen-permit pool; a fifth principal's first call is refused.
    let mut global = CapacityRig::ready("f4-global").await;
    let prepared = global.prepare(RemoteBaseGeneration::Empty, "a", 1).await;
    let attempt = global.attempt(RemoteBaseGeneration::Empty, &prepared, 0xa1);
    let etcd_before = global.etcd_image();
    let pointer_before = global.pointer_bytes();
    global.objects.reset();
    let connector_invocations = global.connector.invocations().len();
    let (mut arrived, release) = global.service.arm_service_entry();
    let mut tasks = Vec::new();
    for principal in 0..4usize {
        for slot in 0..4u8 {
            let service = Arc::clone(&global.service);
            let leaf = global.leaves[principal].clone();
            let attempt = attempt.clone();
            let call_header = header(
                CAP_PUBLISH_GENERATION_V1,
                0x20 + (principal as u8) * 4 + slot,
            );
            tasks.push(tokio::spawn(async move {
                service
                    .publish_generation(Some(&leaf), &call_header, None, attempt)
                    .await
            }));
        }
    }
    for _ in 0..16 {
        tokio::time::timeout(std::time::Duration::from_secs(2), arrived.recv())
            .await
            .expect("global arrival bound")
            .expect("global arrival");
    }
    assert_eq!(
        global.service.active_work(),
        16,
        "four principals holding four calls each fill the global limit"
    );

    let overflow = tokio::time::timeout(
        std::time::Duration::from_secs(2),
        global.service.publish_generation(
            Some(&global.leaves[4]),
            &header(CAP_PUBLISH_GENERATION_V1, 0x3f),
            None,
            attempt.clone(),
        ),
    )
    .await
    .expect("seventeenth refusal is immediate")
    .expect_err("seventeenth global call over capacity");
    assert_eq!(
        overflow.code(),
        crate::service::ErrorCode::ResourceExhausted
    );
    assert_eq!(global.service.active_work(), 16);
    assert!(
        arrived.try_recv().is_err(),
        "refused seventeenth call never enters the service barrier"
    );
    assert_eq!(global.service.stats().publish_dispatched(), 0);
    assert_eq!(global.objects.counts(), (0, 0, 0));
    assert_eq!(global.pointer_bytes(), pointer_before);
    assert_eq!(global.etcd_image(), etcd_before);
    assert_eq!(
        global.connector.invocations().len(),
        connector_invocations,
        "global overflow performs no Coordinator work"
    );

    for task in &tasks {
        task.abort();
    }
    for task in tasks {
        let _ = task.await;
    }
    assert_eq!(
        global.service.active_work(),
        0,
        "aborted global holders release every permit"
    );
    assert_eq!(global.service.stats().publish_dispatched(), 0);
    assert_eq!(global.objects.counts(), (0, 0, 0));

    // Subsequent admission after the barrier is disarmed.
    global.service.disarm_service_entry();
    let outcome = global
        .service
        .publish_generation(
            Some(&global.leaves[0]),
            &header(CAP_PUBLISH_GENERATION_V1, 0x3d),
            None,
            attempt,
        )
        .await
        .expect("subsequent admission after capacity release");
    assert!(matches!(
        completed(&outcome),
        PublicationCallResult::Completed(ReconcileOutcome::CommittedCurrent)
    ));
    assert_eq!(global.service.stats().publish_dispatched(), 1);
    assert_eq!(global.objects.swaps.load(Ordering::SeqCst), 1);
    assert_eq!(global.service.active_work(), 0);
    drop(release);
}

// ---------------------------------------------------------------------------
// review-2:F1 — started D04 reconciliation invocation accounting.
// ---------------------------------------------------------------------------

#[tokio::test]
async fn publication_service_f7_reconcile_pre_dispatch_cancellation_counts_no_invocation() {
    let (rig, intent) = published_intent_rig("f7-reconcile-cancel").await;
    rig.objects.reset();
    let pointer_before = rig.pointer_bytes();
    let etcd_before = rig.etcd_image();
    let rejected_before = rig.service.stats().pre_dispatch_rejections();
    let published_before = rig.service.stats().publish_dispatched();
    let mut fired = rig.service.arm_reconcile_stop_cancel();
    let leaf = rig.leaves[0].clone();
    let reconcile_header = header(CAP_RECONCILE_PUBLICATION_V1, 0x91);
    let result = tokio::time::timeout(
        std::time::Duration::from_secs(2),
        rig.reconcile(&leaf, &reconcile_header, intent),
    )
    .await
    .expect("post-check cancellation must return promptly");
    assert!(
        fired.try_recv().is_ok(),
        "the post-liveness reconciliation stop must have fired"
    );
    let error = result.expect_err("cancellation before D04 dispatch must be refused");
    assert_eq!(error.code(), crate::service::ErrorCode::Cancelled);
    assert_eq!(
        error.request_id(),
        Some(RequestId::new(&[0x91; 16]).unwrap()),
        "the refusal is bound to the validated request"
    );
    assert_zero_reconcile_work(&rig, &pointer_before, &etcd_before);
    assert_eq!(
        rig.service.stats().pre_dispatch_rejections(),
        rejected_before + 1,
        "pre-dispatch rejection is still diagnosed"
    );
    assert_eq!(
        rig.service.stats().publish_dispatched(),
        published_before,
        "publication dispatch count is unchanged"
    );
    assert_eq!(
        rig.service.stats().reconcile_dispatched(),
        0,
        "a cancellation before the D04 future is polled is not an invocation"
    );
}

#[tokio::test]
async fn publication_service_f7_reconcile_pre_dispatch_deadline_counts_no_invocation() {
    let (rig, intent) = published_intent_rig("f7-reconcile-deadline").await;
    rig.objects.reset();
    let pointer_before = rig.pointer_bytes();
    let etcd_before = rig.etcd_image();
    let rejected_before = rig.service.stats().pre_dispatch_rejections();
    let published_before = rig.service.stats().publish_dispatched();
    let mut fired = rig.service.arm_reconcile_stop_deadline();
    let leaf = rig.leaves[0].clone();
    let mut deadline_header = header(CAP_RECONCILE_PUBLICATION_V1, 0x92);
    deadline_header.timeout_ms = 1_000;
    // Freeze the clock only for the admitted call so the seam can advance to
    // its exact effective deadline without perturbing fixture setup.
    tokio::time::pause();
    let result = tokio::time::timeout(
        std::time::Duration::from_secs(2),
        rig.reconcile(&leaf, &deadline_header, intent),
    )
    .await
    .expect("post-check deadline must return promptly");
    assert!(
        fired.try_recv().is_ok(),
        "the post-liveness reconciliation stop must have fired"
    );
    let error = result.expect_err("expiry before D04 dispatch must be refused");
    assert_eq!(error.code(), crate::service::ErrorCode::DeadlineExceeded);
    assert_eq!(
        error.request_id(),
        Some(RequestId::new(&[0x92; 16]).unwrap()),
        "the refusal is bound to the validated request"
    );
    assert_zero_reconcile_work(&rig, &pointer_before, &etcd_before);
    assert_eq!(
        rig.service.stats().pre_dispatch_rejections(),
        rejected_before + 1,
        "pre-dispatch rejection is still diagnosed"
    );
    assert_eq!(
        rig.service.stats().publish_dispatched(),
        published_before,
        "publication dispatch count is unchanged"
    );
    assert_eq!(
        rig.service.stats().reconcile_dispatched(),
        0,
        "an expiry before the D04 future is polled is not an invocation"
    );
}

#[tokio::test]
async fn publication_service_f7_reconcile_positive_counts_started_invocation_and_reads() {
    let (rig, intent) = published_intent_rig("f7-reconcile-positive").await;
    let intent_key =
        crate::publication::intent_key(shard(), generation(1), intent.publication_id()).unwrap();
    rig.objects.reset();
    let pointer_before = rig.pointer_bytes();
    let etcd_before = rig.etcd_image();
    let rejected_before = rig.service.stats().pre_dispatch_rejections();
    let published_before = rig.service.stats().publish_dispatched();
    let dispatched_before = rig.service.stats().reconcile_dispatched();
    let outcome = tokio::time::timeout(
        std::time::Duration::from_secs(2),
        rig.reconcile(
            &rig.leaves[0].clone(),
            &header(CAP_RECONCILE_PUBLICATION_V1, 0x93),
            intent.clone(),
        ),
    )
    .await
    .expect("valid reconciliation must return promptly")
    .expect("exact original intent reconciles");
    assert!(matches!(
        completed(&outcome),
        PublicationCallResult::Completed(ReconcileOutcome::CommittedCurrent)
    ));
    assert_eq!(outcome.capability(), CAP_RECONCILE_PUBLICATION_V1);
    assert_eq!(outcome.request_id(), RequestId::new(&[0x93; 16]).unwrap());
    assert_eq!(
        rig.service.stats().reconcile_dispatched(),
        dispatched_before + 1,
        "one started reconciliation invocation"
    );
    assert_eq!(
        rig.service.stats().publish_dispatched(),
        published_before,
        "publication dispatch count is unchanged"
    );
    assert_eq!(
        rig.service.stats().pre_dispatch_rejections(),
        rejected_before,
        "the valid call is admitted"
    );
    assert!(rig.objects.gets() > 0, "provider QINT GETs are observed");
    assert!(
        rig.objects.versioned_reads() > 0,
        "provider CURRENT versioned read is observed"
    );
    assert!(
        rig.objects
            .get_keys()
            .iter()
            .any(|key| key == intent_key.as_str()),
        "the exact persisted QINT key is read"
    );
    assert_eq!(rig.objects.counts(), (0, 0, 0), "zero create/CAS/delete");
    assert_eq!(rig.objects.mutations(), (0, 0, 0), "zero PUT/CAS/delete");
    assert_eq!(rig.objects.heads(), 0, "zero HEAD");
    assert_eq!(rig.pointer_bytes(), pointer_before, "pointer unchanged");
    assert_eq!(rig.etcd_image(), etcd_before, "etcd image unchanged");
    assert_eq!(rig.service.active_work(), 0, "admission permit released");
    assert!(
        rig.service.coordinator_for_test().try_lock().is_ok(),
        "exclusive Coordinator turn released"
    );

    // A wrong-owner intent is refused before D04 and leaves the started
    // invocation count unchanged.
    let foreign =
        PublicationIntent::new(intent.attempt().clone(), rig_owner(&rig, 2, 1, 1)).unwrap();
    let dispatched_before = rig.service.stats().reconcile_dispatched();
    let rejected_before = rig.service.stats().pre_dispatch_rejections();
    rig.objects.reset();
    let pointer_before = rig.pointer_bytes();
    let etcd_before = rig.etcd_image();
    let error = rig
        .reconcile(
            &rig.leaves[0].clone(),
            &header(CAP_RECONCILE_PUBLICATION_V1, 0x94),
            foreign,
        )
        .await
        .expect_err("wrong owner must be refused before D04");
    assert_eq!(error.code(), crate::service::ErrorCode::Forbidden);
    assert_eq!(
        rig.service.stats().reconcile_dispatched(),
        dispatched_before,
        "wrong-owner refusal does not start a reconciliation invocation"
    );
    assert_eq!(
        rig.service.stats().pre_dispatch_rejections(),
        rejected_before + 1,
        "wrong-owner refusal is diagnosed as a pre-dispatch rejection"
    );
    assert_zero_reconcile_work(&rig, &pointer_before, &etcd_before);
}

#[tokio::test]
async fn publication_service_f7_reconcile_unknown_intent_counts_one_started_invocation() {
    let (rig, intent) = published_intent_rig("f7-reconcile-unknown").await;
    let intent_key =
        crate::publication::intent_key(shard(), generation(1), intent.publication_id()).unwrap();
    rig.raw.delete(&intent_key).await.unwrap();
    rig.objects.reset();
    let pointer_before = rig.pointer_bytes();
    let etcd_before = rig.etcd_image();
    let rejected_before = rig.service.stats().pre_dispatch_rejections();
    let published_before = rig.service.stats().publish_dispatched();
    let dispatched_before = rig.service.stats().reconcile_dispatched();
    let outcome = tokio::time::timeout(
        std::time::Duration::from_secs(2),
        rig.reconcile(
            &rig.leaves[0].clone(),
            &header(CAP_RECONCILE_PUBLICATION_V1, 0x95),
            intent,
        ),
    )
    .await
    .expect("missing QINT reconciliation must return promptly")
    .expect("outer admission accepts the exact intent");
    assert!(matches!(
        completed(&outcome),
        PublicationCallResult::Completed(ReconcileOutcome::OutcomeUnknown)
    ));
    assert_eq!(
        rig.service.stats().reconcile_dispatched(),
        dispatched_before + 1,
        "the D04 reconciliation future actually started"
    );
    assert_eq!(
        rig.service.stats().publish_dispatched(),
        published_before,
        "publication dispatch count is unchanged"
    );
    assert_eq!(
        rig.service.stats().pre_dispatch_rejections(),
        rejected_before,
        "a typed D04 unknown outcome is not a pre-dispatch rejection"
    );
    assert_eq!(
        rig.objects.versioned_reads(),
        0,
        "missing QINT returns before any CURRENT read"
    );
    let read_keys = rig.objects.get_keys();
    assert_eq!(read_keys.len(), 1, "only the exact QINT is read");
    assert_eq!(read_keys[0], intent_key.as_str());
    assert_eq!(rig.objects.heads(), 0, "zero HEAD");
    assert_eq!(rig.objects.counts(), (0, 0, 0), "zero create/CAS/delete");
    assert_eq!(rig.objects.mutations(), (0, 0, 0), "zero PUT/CAS/delete");
    assert_eq!(rig.pointer_bytes(), pointer_before, "pointer unchanged");
    assert_eq!(rig.etcd_image(), etcd_before, "etcd image unchanged");
    assert_eq!(rig.service.active_work(), 0, "admission permit released");
    assert!(
        rig.service.coordinator_for_test().try_lock().is_ok(),
        "exclusive Coordinator turn released"
    );
}

// ---------------------------------------------------------------------------
// F1/F2 — bounded issuer and drop-safe publication proof fencing.
// ---------------------------------------------------------------------------

async fn published_intent_rig(name: &str) -> (NativeRig, PublicationIntent) {
    let mut rig = NativeRig::ready(name).await;
    let prepared = rig.prepare(RemoteBaseGeneration::Empty, "a", 1).await;
    let attempt = rig.attempt(
        rig.pointer().revision().get(),
        RemoteBaseGeneration::Empty,
        &prepared,
        0xa1,
    );
    let outcome = rig
        .publish(
            &rig.leaves[0].clone(),
            &header(CAP_PUBLISH_GENERATION_V1, 0x70),
            attempt.clone(),
        )
        .await
        .expect("seed generation one");
    assert!(matches!(
        completed(&outcome),
        PublicationCallResult::Completed(ReconcileOutcome::CommittedCurrent)
    ));
    let intent = PublicationIntent::new(attempt, rig_owner(&rig, 1, 1, 1)).unwrap();
    (rig, intent)
}

fn assert_no_dispatch_work(
    rig: &NativeRig,
    pointer_before: &[u8],
    etcd_before: &(
        i64,
        std::collections::BTreeMap<Vec<u8>, crate::catalog::kv::KvPair>,
    ),
) {
    assert_eq!(
        rig.objects.counts(),
        (0, 0, 0),
        "issuer refusal mutates no provider"
    );
    assert_eq!(
        rig.objects.versioned_reads(),
        0,
        "issuer refusal reads no authority object"
    );
    assert!(
        rig.objects.get_keys().is_empty(),
        "issuer refusal sends no provider GET"
    );
    assert_eq!(rig.pointer_bytes(), pointer_before, "pointer unchanged");
    assert_eq!(&rig.etcd_image(), etcd_before, "etcd image unchanged");
    assert_eq!(rig.service.active_work(), 0, "admission permit released");
    assert!(
        rig.service.coordinator_for_test().try_lock().is_ok(),
        "exclusive Coordinator turn released"
    );
}

fn assert_zero_reconcile_work(
    rig: &NativeRig,
    pointer_before: &[u8],
    etcd_before: &(
        i64,
        std::collections::BTreeMap<Vec<u8>, crate::catalog::kv::KvPair>,
    ),
) {
    assert_eq!(rig.objects.gets(), 0, "zero provider GET");
    assert_eq!(
        rig.objects.versioned_reads(),
        0,
        "zero provider versioned read"
    );
    assert_eq!(rig.objects.heads(), 0, "zero provider HEAD");
    assert_eq!(rig.objects.mutations(), (0, 0, 0), "zero PUT/CAS/delete");
    assert_eq!(rig.objects.counts(), (0, 0, 0), "zero create/CAS/delete");
    assert!(rig.objects.get_keys().is_empty(), "zero provider GET keys");
    assert_eq!(rig.pointer_bytes(), pointer_before, "pointer unchanged");
    assert_eq!(&rig.etcd_image(), etcd_before, "etcd image unchanged");
    assert_eq!(rig.service.active_work(), 0, "admission permit released");
    assert!(
        rig.service.coordinator_for_test().try_lock().is_ok(),
        "exclusive Coordinator turn released"
    );
}

#[tokio::test]
async fn publication_service_f1_current_issuer_is_bounded_by_cancellation_and_deadline() {
    // Cancellation while the actual pinned issuer read is parked.
    let mut cancelled = NativeRig::ready("f1-current-cancel").await;
    let prepared = cancelled.prepare(RemoteBaseGeneration::Empty, "a", 1).await;
    let attempt = cancelled.attempt(
        cancelled.pointer().revision().get(),
        RemoteBaseGeneration::Empty,
        &prepared,
        0xa1,
    );
    let etcd_before = cancelled.etcd_image();
    let pointer_before = cancelled.pointer_bytes();
    cancelled.objects.reset();
    let drops_before = cancelled.connector.drops();
    let (arrived, _release) = cancelled
        .connector
        .script()
        .pause(ScriptInvocation::AnyRange);
    let leaf = cancelled.leaves[0].clone();
    let cancelled_header = header(CAP_PUBLISH_GENERATION_V1, 0x61);
    let (result, ()) = tokio::time::timeout(std::time::Duration::from_secs(2), async {
        tokio::join!(
            cancelled.publish(&leaf, &cancelled_header, attempt.clone()),
            async {
                arrived.await.expect("current issuer pinned read entered");
                cancelled.service.close();
            }
        )
    })
    .await
    .expect("cancelled issuer must return promptly");
    let error = result.expect_err("cancelled issuer refused");
    assert_eq!(error.code(), crate::service::ErrorCode::Cancelled);
    assert_eq!(cancelled.service.stats().publish_dispatched(), 0);
    assert_eq!(cancelled.service.stats().reconcile_dispatched(), 0);
    assert_no_dispatch_work(&cancelled, &pointer_before, &etcd_before);
    assert!(
        cancelled.connector.drops() > drops_before,
        "stopped issuer future is dropped, not detached"
    );

    // Deadline while the same actual pinned issuer read is parked.
    let mut expired = NativeRig::ready("f1-current-deadline").await;
    let prepared = expired.prepare(RemoteBaseGeneration::Empty, "a", 1).await;
    let attempt = expired.attempt(
        expired.pointer().revision().get(),
        RemoteBaseGeneration::Empty,
        &prepared,
        0xa1,
    );
    let etcd_before = expired.etcd_image();
    let pointer_before = expired.pointer_bytes();
    expired.objects.reset();
    let drops_before = expired.connector.drops();
    let (arrived, _release) = expired.connector.script().pause(ScriptInvocation::AnyRange);
    let leaf = expired.leaves[0].clone();
    let mut deadline_header = header(CAP_PUBLISH_GENERATION_V1, 0x62);
    deadline_header.timeout_ms = 200;
    let (result, ()) = tokio::time::timeout(std::time::Duration::from_secs(2), async {
        tokio::join!(
            expired.publish(&leaf, &deadline_header, attempt.clone()),
            async {
                arrived.await.expect("current issuer pinned read entered");
            }
        )
    })
    .await
    .expect("expired issuer must return promptly");
    let error = result.expect_err("expired issuer refused");
    assert_eq!(error.code(), crate::service::ErrorCode::DeadlineExceeded);
    assert_eq!(expired.service.stats().publish_dispatched(), 0);
    assert_eq!(expired.service.stats().reconcile_dispatched(), 0);
    assert_no_dispatch_work(&expired, &pointer_before, &etcd_before);
    assert!(
        expired.connector.drops() > drops_before,
        "expired issuer future is dropped, not detached"
    );

    // Paired positive control after the fault is removed: one D04 invocation.
    let outcome = expired
        .publish(&leaf, &header(CAP_PUBLISH_GENERATION_V1, 0x63), attempt)
        .await
        .expect("valid publication after fault removal");
    assert!(matches!(
        completed(&outcome),
        PublicationCallResult::Completed(ReconcileOutcome::CommittedCurrent)
    ));
    assert_eq!(expired.service.stats().publish_dispatched(), 1);
    assert_eq!(expired.objects.swaps.load(Ordering::SeqCst), 1);
    assert_eq!(expired.service.active_work(), 0);
}

#[tokio::test]
async fn publication_service_f1_historical_issuer_is_bounded_by_cancellation_and_deadline() {
    let (cancelled, intent) = published_intent_rig("f1-history-cancel").await;
    let etcd_before = cancelled.etcd_image();
    let pointer_before = cancelled.pointer_bytes();
    cancelled.objects.reset();
    let drops_before = cancelled.connector.drops();
    let dispatched_before = cancelled.service.stats().publish_dispatched();
    let (arrived, _release) = cancelled
        .connector
        .script()
        .pause(ScriptInvocation::AnyRange);
    let leaf = cancelled.leaves[0].clone();
    let reconcile_header = header(CAP_RECONCILE_PUBLICATION_V1, 0x71);
    let (result, ()) = tokio::time::timeout(std::time::Duration::from_secs(2), async {
        tokio::join!(
            cancelled.reconcile(&leaf, &reconcile_header, intent.clone()),
            async {
                arrived
                    .await
                    .expect("historical issuer pinned read entered");
                cancelled.service.close();
            }
        )
    })
    .await
    .expect("cancelled historical issuer must return promptly");
    let error = result.expect_err("cancelled historical issuer refused");
    assert_eq!(error.code(), crate::service::ErrorCode::Cancelled);
    assert_eq!(cancelled.service.stats().reconcile_dispatched(), 0);
    assert_eq!(
        cancelled.service.stats().publish_dispatched(),
        dispatched_before
    );
    assert_no_dispatch_work(&cancelled, &pointer_before, &etcd_before);
    assert!(
        cancelled.connector.drops() > drops_before,
        "stopped historical issuer future is dropped"
    );

    // Paired positive control on a fresh service.
    let (control, intent) = published_intent_rig("f1-history-control").await;
    control.objects.reset();
    let pointer_before = control.pointer_bytes();
    let outcome = control
        .reconcile(
            &control.leaves[0].clone(),
            &header(CAP_RECONCILE_PUBLICATION_V1, 0x72),
            intent,
        )
        .await
        .expect("historical reconcile control");
    assert!(matches!(
        completed(&outcome),
        PublicationCallResult::Completed(ReconcileOutcome::CommittedCurrent)
    ));
    assert_eq!(control.service.stats().reconcile_dispatched(), 1);
    assert_eq!(control.objects.counts(), (0, 0, 0));
    assert_eq!(control.pointer_bytes(), pointer_before);
    assert_eq!(control.service.active_work(), 0);

    // Historical deadline on a fresh service, then positive control on it.
    let (expired, intent) = published_intent_rig("f1-history-deadline").await;
    let etcd_before = expired.etcd_image();
    let pointer_before = expired.pointer_bytes();
    expired.objects.reset();
    let drops_before = expired.connector.drops();
    let dispatched_before = expired.service.stats().publish_dispatched();
    let (arrived, _release) = expired.connector.script().pause(ScriptInvocation::AnyRange);
    let leaf = expired.leaves[0].clone();
    let mut deadline_header = header(CAP_RECONCILE_PUBLICATION_V1, 0x73);
    deadline_header.timeout_ms = 200;
    let (result, ()) = tokio::time::timeout(std::time::Duration::from_secs(2), async {
        tokio::join!(
            expired.reconcile(&leaf, &deadline_header, intent.clone()),
            async {
                arrived
                    .await
                    .expect("historical issuer pinned read entered");
            }
        )
    })
    .await
    .expect("expired historical issuer must return promptly");
    let error = result.expect_err("expired historical issuer refused");
    assert_eq!(error.code(), crate::service::ErrorCode::DeadlineExceeded);
    assert_eq!(expired.service.stats().reconcile_dispatched(), 0);
    assert_eq!(
        expired.service.stats().publish_dispatched(),
        dispatched_before
    );
    assert_no_dispatch_work(&expired, &pointer_before, &etcd_before);
    assert!(
        expired.connector.drops() > drops_before,
        "expired historical issuer future is dropped"
    );

    let outcome = expired
        .reconcile(&leaf, &header(CAP_RECONCILE_PUBLICATION_V1, 0x74), intent)
        .await
        .expect("historical reconcile after fault removal");
    assert!(matches!(
        completed(&outcome),
        PublicationCallResult::Completed(ReconcileOutcome::CommittedCurrent)
    ));
    assert_eq!(expired.service.stats().reconcile_dispatched(), 1);
    assert_eq!(expired.objects.counts(), (0, 0, 0));
    assert_eq!(expired.pointer_bytes(), pointer_before);
    assert_eq!(expired.service.active_work(), 0);
}

#[tokio::test]
async fn publication_service_f2_aborted_dispatch_remains_fenced_until_renewal() {
    let mut rig = NativeRig::ready("f2-abort").await;
    let prepared = rig.prepare(RemoteBaseGeneration::Empty, "a", 1).await;
    let attempt = rig.attempt(
        rig.pointer().revision().get(),
        RemoteBaseGeneration::Empty,
        &prepared,
        0xa1,
    );
    let (arrived, _release) = rig.objects.arm_pre_cas();
    let leaf = rig.leaves[0].clone();
    let abort_header = header(CAP_PUBLISH_GENERATION_V1, 0x81);
    {
        let publish = rig.publish(&leaf, &abort_header, attempt.clone());
        tokio::pin!(publish);
        tokio::select! {
            result = &mut publish => panic!("publication completed before abort: {result:?}"),
            _ = async { arrived.await.expect("D04 pre-CAS barrier"); } => {}
        }
    }
    assert_eq!(
        rig.service.stats().publish_dispatched(),
        1,
        "the first D04 invocation started"
    );
    let counts_after_abort = rig.objects.counts();
    assert_eq!(
        counts_after_abort.1, 0,
        "aborted invocation submitted no CAS"
    );
    let pointer_after_abort = rig.pointer_bytes();

    // Immediate second call is refused before any D04 invocation or CAS.
    let error = rig
        .publish(
            &leaf,
            &header(CAP_PUBLISH_GENERATION_V1, 0x82),
            attempt.clone(),
        )
        .await
        .expect_err("dropped publication leaves proof uncertain");
    assert_eq!(error.code(), crate::service::ErrorCode::Unavailable);
    assert_eq!(
        rig.service.stats().publish_dispatched(),
        1,
        "no second D04 invocation"
    );
    assert_eq!(
        rig.objects.counts(),
        counts_after_abort,
        "refusal neither mutates nor resubmits the uncertain CAS"
    );
    assert_eq!(rig.pointer_bytes(), pointer_after_abort);
    assert_eq!(rig.service.active_work(), 0);
    assert!(rig.service.coordinator_for_test().try_lock().is_ok());

    // A failed renewal leaves admission closed.
    assert!(matches!(
        rig.service.renew().await,
        RenewalOutcome::Failed(_)
    ));
    let refused = rig
        .publish(
            &leaf,
            &header(CAP_PUBLISH_GENERATION_V1, 0x83),
            attempt.clone(),
        )
        .await
        .expect_err("failed renewal leaves admission closed");
    assert_eq!(refused.code(), crate::service::ErrorCode::Unavailable);
    assert_eq!(rig.service.stats().publish_dispatched(), 1);

    // Expire only the leader lease, establish a valid renewal proof, then a new
    // authorized call may reach D04 without resubmitting the original CAS.
    rig.expire_leader_lease();
    assert!(matches!(
        rig.service.renew().await,
        RenewalOutcome::Renewed(CoordinatorTick::Acquired { .. })
    ));
    let prepared_two = rig.prepare(RemoteBaseGeneration::Empty, "b", 2).await;
    let new_attempt = rig.attempt(
        rig.pointer().revision().get(),
        RemoteBaseGeneration::Empty,
        &prepared_two,
        0xb2,
    );
    rig.objects.reset();
    let outcome = rig
        .publish(
            &leaf,
            &header(CAP_PUBLISH_GENERATION_V1, 0x84),
            new_attempt.clone(),
        )
        .await
        .expect("post-renewal publication");
    assert!(matches!(
        completed(&outcome),
        PublicationCallResult::Completed(ReconcileOutcome::CommittedCurrent)
    ));
    assert_eq!(rig.service.stats().publish_dispatched(), 2);
    assert_eq!(
        rig.objects.swaps.load(Ordering::SeqCst),
        1,
        "only the new attempt submitted a CAS"
    );
    assert_eq!(
        rig.pointer()
            .committed()
            .expect("committed generation")
            .publication_id(),
        new_attempt.publication_id()
    );
    assert_eq!(rig.service.active_work(), 0);
}

// ---------------------------------------------------------------------------
// Construction invariants.
// ---------------------------------------------------------------------------

#[tokio::test]
async fn publication_service_configuration_is_exact_and_crate_internal() {
    let mut rig = NativeRig::ready("n0-config").await;
    // The scope is exact and cannot be widened.
    assert_eq!(rig.service.scope().shard(), shard());
    assert_eq!(rig.service.scope().cluster(), cid());
    assert_eq!(rig.service.scope().native(), NATIVE);

    // A missing D05 enrollment roster is rejected before serving.
    let (model, _seed) = model_with_catalog(1);
    let connector = FakeConnector::new(model);
    bootstrap(&connector).await;
    let mut plain = CoordinatorDriver::new(connector, CoordinatorId::new(1).unwrap());
    assert!(matches!(
        plain.tick().await.unwrap(),
        CoordinatorTick::Acquired { .. }
    ));
    let scope = AuthorityScope::new(cid(), NATIVE, shard()).unwrap();
    let error = PublicationService::<FakeConnector, CountingStore>::new(
        vec![
            PeerBinding::new(rig.fingerprints[0], "writer-node", ServiceRole::SearchNode).unwrap(),
        ],
        plain,
        scope,
        Arc::clone(&rig.objects),
        PublicationVerifier::new(temp_workspace("n0-no-enrollment")),
    )
    .err()
    .expect("enrollment is required");
    assert_eq!(error, ApplicationConfigError::EnrollmentRequired);

    // The D01 endpoint capability advertisement remains exactly [1, 2].
    assert_eq!(crate::service::SUPPORTED_CAPABILITIES, [1, 2]);
    assert_eq!(
        ApplicationMethod::PublishGeneration.required_capability(),
        3
    );
    assert_eq!(
        ApplicationMethod::ReconcilePublication.required_capability(),
        4
    );

    // The real leaf-fingerprint authenticator is the identity source.
    let registry = AuthRegistry::new(
        &[PeerBinding::new(rig.fingerprints[0], "writer-node", ServiceRole::SearchNode).unwrap()],
        1,
    )
    .unwrap();
    assert!(registry.authenticate_leaf(&rig.leaves[0]).is_some());
    assert!(registry.authenticate_leaf(&rig.leaves[1]).is_none());

    // The test fixture's roster is the operator roster the issuance path uses.
    assert_eq!(rig.roster.entries().len(), 2);
    assert_eq!(
        rig.roster.find_principal("writer-node").unwrap().node(),
        NodeId::new(1).unwrap()
    );
    let _ = &mut rig;
}

// ---------------------------------------------------------------------------
// D05-G2 F5 — trusted instruction admission, split allocation/install and
// separate renewal scheduling controls.
// ---------------------------------------------------------------------------

#[tokio::test]
async fn host_instruction_phase_defers_on_held_turn_and_splits_grant_install() {
    use crate::host::LocalInstruction;
    use crate::host::coordinator::{InstructionPhaseOutcome, InstructionState, instruction_phase};

    let rig = NativeRig::ready("host-instruction-split").await;
    let etcd_before = rig.etcd_image();
    let pointer_before = rig.pointer_bytes();
    rig.objects.reset();

    // While the exclusive Coordinator turn is held, the instruction phase is
    // deferred before any mutation and does not advance or consume backoff.
    let guard = rig.service.coordinator_for_test().lock().await;
    let mut state = InstructionState::new(vec![
        LocalInstruction::AllocateGrant(shard()),
        LocalInstruction::InstallOwner(shard()),
    ]);
    assert_eq!(
        instruction_phase(&rig.service, &mut state).await,
        InstructionPhaseOutcome::WaitForEvidence
    );
    assert_eq!(state.next(), 0);
    assert_eq!(state.allocated(), None);
    assert_eq!(rig.etcd_image(), etcd_before);
    assert_eq!(rig.pointer_bytes(), pointer_before);
    assert_eq!(rig.objects.mutations(), (0, 0, 0));
    drop(guard);

    // AllocateGrant replays the exact existing grant and retains its ID in one
    // turn; it does not install in that same phase.
    assert_eq!(
        instruction_phase(&rig.service, &mut state).await,
        InstructionPhaseOutcome::Completed
    );
    assert_eq!(state.next(), 1);
    assert_eq!(state.allocated(), Some(grant(1)));
    assert_eq!(
        rig.etcd_image(),
        etcd_before,
        "allocation replay writes no etcd"
    );
    assert_eq!(
        rig.pointer_bytes(),
        pointer_before,
        "no install in allocate turn"
    );
    assert_eq!(
        rig.objects.mutations(),
        (0, 0, 0),
        "exact replay performs no CAS"
    );

    // InstallOwner consumes the retained exact GrantId in a later turn.
    assert_eq!(
        instruction_phase(&rig.service, &mut state).await,
        InstructionPhaseOutcome::Completed
    );
    assert_eq!(state.next(), 2);
    assert_eq!(state.allocated(), None);
    assert_eq!(rig.etcd_image(), etcd_before);
    assert_eq!(rig.pointer_bytes(), pointer_before);
    assert_eq!(rig.objects.mutations(), (0, 0, 0));

    // InstallOwner without a preceding allocation first allocates/replays and
    // retains the ID, then installs only on the next independent phase.
    let mut standalone = InstructionState::new(vec![LocalInstruction::InstallOwner(shard())]);
    assert_eq!(
        instruction_phase(&rig.service, &mut standalone).await,
        InstructionPhaseOutcome::Progressed
    );
    assert_eq!(standalone.next(), 0);
    assert_eq!(standalone.allocated(), Some(grant(1)));
    assert_eq!(
        instruction_phase(&rig.service, &mut standalone).await,
        InstructionPhaseOutcome::Completed
    );
    assert_eq!(standalone.next(), 1);
    assert_eq!(rig.objects.mutations(), (0, 0, 0));
    assert_eq!(rig.pointer_bytes(), pointer_before);
}

#[tokio::test]
async fn host_trusted_instruction_refuses_without_ready_renewal_proof() {
    use crate::host::LocalInstruction;
    use crate::host::coordinator::{InstructionPhaseOutcome, InstructionState, instruction_phase};
    use crate::service::application::TrustedOutcome;

    let rig = NativeRig::ready("host-instruction-proof").await;
    rig.expire_leader_lease();
    // Expiring only the remote lease leaves the local proof live until a fresh
    // renewal observes NotLeader. A concrete instruction then fails closed
    // with that typed error instead of mutating state without proof.
    let before = rig.etcd_image();
    let pointer_before = rig.pointer_bytes();
    let mut state = InstructionState::new(vec![LocalInstruction::AllocateGrant(shard())]);
    let outcome = instruction_phase(&rig.service, &mut state).await;
    assert!(matches!(
        outcome,
        InstructionPhaseOutcome::Retryable | InstructionPhaseOutcome::WaitForEvidence
    ));
    assert_eq!(state.next(), 0);
    assert_eq!(rig.etcd_image(), before);
    assert_eq!(rig.pointer_bytes(), pointer_before);

    // An exhausted renewal sequence keeps trusted methods deferred before any
    // mutation and closes publication/reconciliation admission.
    rig.service.exhaust_renewal_sequence_for_test();
    assert_eq!(
        rig.service.trusted_allocate_writer_grant(shard()).await,
        TrustedOutcome::Deferred
    );
    assert_eq!(rig.etcd_image(), before);
    assert_eq!(rig.pointer_bytes(), pointer_before);
    assert_eq!(
        rig.service.trusted_install_owner(shard(), grant(1)).await,
        TrustedOutcome::Deferred
    );
    assert_eq!(rig.etcd_image(), before);
    assert_eq!(rig.pointer_bytes(), pointer_before);
}

#[tokio::test]
async fn host_trusted_turn_rechecks_due_renewal_after_acquiring_the_guard() {
    use crate::service::application::TrustedOutcome;

    let mut rig = NativeRig::ready("host-trusted-turn-recheck").await;
    let node = NodeId::new(1).unwrap();
    let inc_two = Incarnation::new(2).unwrap();

    macro_rules! deferred_without_mutation {
        ($call:expr) => {{
            assert!(matches!(
                rig.service.renew().await,
                RenewalOutcome::Renewed(_)
            ));
            let etcd_before = rig.etcd_image();
            let pointer_before = rig.pointer_bytes();
            rig.objects.reset();
            let (arrived, release) = rig.service.arm_trusted_turn_pause_for_test();
            let (outcome, ()) = tokio::join!($call, async {
                arrived.await.expect("trusted turn paused under guard");
                // Renewal marks itself Due before trying the same held guard;
                // it must defer and leave admission closed when released.
                assert!(matches!(
                    rig.service.renew().await,
                    RenewalOutcome::Deferred
                ));
                release.send(()).expect("release trusted turn barrier");
            });
            assert!(
                matches!(outcome, TrustedOutcome::Deferred),
                "trusted call admitted under a Due renewal: {outcome:?}"
            );
            assert_eq!(rig.etcd_image(), etcd_before, "no etcd mutation");
            assert_eq!(rig.pointer_bytes(), pointer_before, "no QPUB mutation");
            assert_eq!(rig.objects.mutations(), (0, 0, 0), "no provider mutation");
            assert_eq!(rig.objects.counts(), (0, 0, 0), "no provider op");
        }};
    }

    // Every shared trusted mutation entry is fenced by the post-guard check.
    deferred_without_mutation!(rig.service.trusted_bootstrap_enrollment());
    assert!(matches!(
        rig.service.renew().await,
        RenewalOutcome::Renewed(_)
    ));
    assert!(matches!(
        rig.service.trusted_bootstrap_enrollment().await,
        TrustedOutcome::Completed(crate::control::ChangeOutcome::Unchanged)
    ));

    deferred_without_mutation!(rig.service.trusted_allocate_writer_grant(shard()));
    assert!(matches!(
        rig.service.renew().await,
        RenewalOutcome::Renewed(_)
    ));
    match rig.service.trusted_allocate_writer_grant(shard()).await {
        TrustedOutcome::Completed(granted) => assert_eq!(granted.grant_id(), grant(1)),
        other => panic!("renewed allocation must complete once: {other:?}"),
    }

    deferred_without_mutation!(rig.service.trusted_install_owner(shard(), grant(1)));
    assert!(matches!(
        rig.service.renew().await,
        RenewalOutcome::Renewed(_)
    ));
    match rig.service.trusted_install_owner(shard(), grant(1)).await {
        TrustedOutcome::Completed(installed) => {
            assert_eq!(installed.owner(), owner_at(1, 1, 1));
        }
        other => panic!("renewed installation must complete once: {other:?}"),
    }

    // Register the second roster incarnation so the enrollment instruction has
    // a legitimate fresh mutation to apply after its admitted turn.
    rig.node.leave().await.expect("leave inc1");
    assert!(matches!(
        rig.node.tick().await.expect("register inc2"),
        crate::control::NodeTick::Registered { incarnation } if incarnation == inc_two
    ));

    deferred_without_mutation!(rig.service.trusted_enrol_node(node, inc_two));
    assert!(matches!(
        rig.service.renew().await,
        RenewalOutcome::Renewed(_)
    ));
    match rig.service.trusted_enrol_node(node, inc_two).await {
        TrustedOutcome::Completed(crate::control::ChangeOutcome::Changed) => {}
        other => panic!("unexpected enrol outcome: {other:?}"),
    }

    deferred_without_mutation!(rig.service.trusted_revoke_node(node, inc_two));
    assert!(matches!(
        rig.service.renew().await,
        RenewalOutcome::Renewed(_)
    ));
    match rig.service.trusted_revoke_node(node, inc_two).await {
        TrustedOutcome::Completed(crate::control::ChangeOutcome::Changed) => {}
        other => panic!("unexpected revoke outcome: {other:?}"),
    }
}

async fn enrollment_pre_due_absence(
    connector: &FakeConnector,
    expected_count: usize,
    pre_due: tokio::time::Instant,
    label: &str,
) -> Result<(), String> {
    let notified = connector.enrollment_wait_notify().notified();
    tokio::pin!(notified);
    notified.as_mut().enable();
    tokio::select! {
        biased;
        () = &mut notified => {
            let attempts = connector.enrollment_attempt_instants();
            Err(format!(
                "{label}: early enrollment attempt before pre-due {pre_due:?}: expected_count={expected_count} observed={} last_attempt={:?}",
                attempts.len(),
                attempts.last(),
            ))
        }
        () = tokio::time::sleep_until(pre_due) => {
            let attempts = connector.enrollment_attempt_instants();
            if attempts.len() != expected_count {
                Err(format!(
                    "{label}: enrollment attempt count changed before pre-due {pre_due:?}: expected_count={expected_count} observed={} last_attempt={:?}",
                    attempts.len(),
                    attempts.last(),
                ))
            } else {
                Ok(())
            }
        }
    }
}

async fn enrollment_attempt_at_due(
    connector: &FakeConnector,
    expected_count: usize,
    due: tokio::time::Instant,
    label: &str,
) -> Result<Vec<tokio::time::Instant>, String> {
    let notified = connector.enrollment_wait_notify().notified();
    tokio::pin!(notified);
    notified.as_mut().enable();
    tokio::select! {
        biased;
        () = &mut notified => {
            let attempts = connector.enrollment_attempt_instants();
            if attempts.len() < expected_count {
                return Err(format!(
                    "{label}: notification without expected attempts: expected_count={expected_count} observed={} last_attempt={:?}",
                    attempts.len(),
                    attempts.last(),
                ));
            }
            let instant = attempts[expected_count - 1];
            if instant != due {
                return Err(format!(
                    "{label}: attempt at {instant:?} did not match due {due:?}; attempts={attempts:?}"
                ));
            }
            Ok(attempts)
        }
        () = tokio::time::sleep_until(due + Duration::from_millis(1)) => {
            let attempts = connector.enrollment_attempt_instants();
            Err(format!(
                "{label}: no enrollment attempt by due {due:?}: expected_count={expected_count} observed={} last_attempt={:?}",
                attempts.len(),
                attempts.last(),
            ))
        }
    }
}

#[tokio::test(start_paused = true)]
async fn host_instruction_worker_retries_1_2_4_5_without_resetting_on_successful_renewal() {
    use crate::host::LocalInstruction;
    use crate::host::coordinator::instruction_loop;

    let _schedule = crate::host::test_support::arm_instruction_schedule_witness();
    let mut rig = NativeRig::ready("host-instruction-backoff").await;
    let node = NodeId::new(1).unwrap();
    let incarnation = Incarnation::new(1).unwrap();
    let next_incarnation = Incarnation::new(2).unwrap();
    // Move the live identity to the second roster incarnation so the second
    // instruction is a distinct valid enrollment bind after instruction one.
    rig.node.leave().await.expect("leave inc1");
    assert!(matches!(
        rig.node.tick().await.expect("register inc2"),
        crate::control::NodeTick::Registered { incarnation } if incarnation == next_incarnation
    ));
    for _ in 0..4 {
        rig.connector.script().push(
            ScriptInvocation::AnyEnrollmentTxn,
            ScriptAction::KvFailure(crate::catalog::kv::KvFailure::Unavailable),
        );
    }
    rig.connector
        .script()
        .push(ScriptInvocation::AnyEnrollmentTxn, ScriptAction::Delegate);
    rig.connector.script().push(
        ScriptInvocation::AnyEnrollmentTxn,
        ScriptAction::KvFailure(crate::catalog::kv::KvFailure::Unavailable),
    );
    rig.connector
        .script()
        .push(ScriptInvocation::AnyEnrollmentTxn, ScriptAction::Delegate);
    let before = rig.connector.enrollment_attempt_instants().len();
    let cancel = tokio_util::sync::CancellationToken::new();
    let (fatal_tx, mut fatal_rx) = tokio::sync::mpsc::channel(4);
    let service = Arc::clone(&rig.service);
    let stop = cancel.clone();
    let task = tokio::spawn(async move {
        instruction_loop(
            service,
            vec![
                LocalInstruction::RevokeNode(node, incarnation),
                LocalInstruction::EnrolNode(node, next_incarnation),
            ],
            stop,
            fatal_tx,
        )
        .await;
    });
    let attempts = rig
        .connector
        .wait_enrollment_attempts(before + 1, Duration::from_secs(2))
        .await
        .expect("initial scripted enrollment attempt");
    let origin = attempts[before];
    assert_eq!(
        origin.duration_since(tokio::time::Instant::now()),
        Duration::ZERO,
        "first scripted enrollment attempt occurs at the initial instant"
    );
    let mut count = 1usize;
    let mut schedule_count = 0usize;
    for (delay, cumulative) in [(1u64, 1u64), (2, 3), (4, 7), (5, 12)] {
        schedule_count += 1;
        let (scheduled_at, actual_delay) =
            crate::host::test_support::wait_instruction_retry_schedule(
                schedule_count,
                Duration::from_secs(2),
            )
            .await
            .expect("worker schedules exact retry backoff");
        assert_eq!(
            actual_delay,
            Duration::from_secs(delay),
            "retry {schedule_count} schedules the exact delay"
        );
        assert_eq!(
            scheduled_at,
            origin + Duration::from_secs(cumulative - delay),
            "retry {schedule_count} starts from the preceding attempt instant"
        );
        let due = scheduled_at + actual_delay;
        assert_eq!(
            due,
            origin + Duration::from_secs(cumulative),
            "retry {schedule_count} due instant"
        );
        let pre_due = due - Duration::from_millis(1);
        enrollment_pre_due_absence(
            &rig.connector,
            before + count,
            pre_due,
            &format!("retry {schedule_count}"),
        )
        .await
        .expect("no attempt before the due backoff instant");
        if delay == 4 {
            // A successful renewal during the backoff sequence refreshes the
            // local proof without resetting the consecutive failure schedule.
            let notified = rig.connector.enrollment_wait_notify().notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            assert!(matches!(
                rig.service.renew().await,
                RenewalOutcome::Renewed(_)
            ));
            assert_eq!(
                rig.connector.enrollment_attempt_instants().len(),
                before + count,
                "renewal itself submits no enrollment attempt"
            );
        }
        let attempts = enrollment_attempt_at_due(
            &rig.connector,
            before + count + 1,
            due,
            &format!("retry {schedule_count}"),
        )
        .await
        .expect("attempt occurs at exact due instant");
        assert_eq!(
            attempts[before + count].duration_since(origin),
            Duration::from_secs(cumulative),
            "attempt {count} occurs at the exact cumulative backoff instant"
        );
        count += 1;
    }
    // Instruction one completed at 12 seconds and reset the backoff. The
    // second distinct instruction immediately reaches one more enrollment
    // transaction, fails once, and retries after exactly one second.
    let immediate = enrollment_attempt_at_due(
        &rig.connector,
        before + count + 1,
        origin + Duration::from_secs(12),
        "second instruction immediate attempt",
    )
    .await
    .expect("second instruction begins without inherited delay");
    assert_eq!(
        immediate[before + count].duration_since(origin),
        Duration::from_secs(12),
        "second instruction begins at the completion instant"
    );
    count += 1;
    schedule_count += 1;
    let (scheduled_at, actual_delay) = crate::host::test_support::wait_instruction_retry_schedule(
        schedule_count,
        Duration::from_secs(2),
    )
    .await
    .expect("second instruction schedules reset retry backoff");
    assert_eq!(
        actual_delay,
        Duration::from_secs(1),
        "second instruction resets to one second"
    );
    let due = scheduled_at + actual_delay;
    assert_eq!(
        scheduled_at,
        origin + Duration::from_secs(12),
        "reset delay starts at the second instruction failure instant"
    );
    assert_eq!(due, origin + Duration::from_secs(13));
    enrollment_pre_due_absence(
        &rig.connector,
        before + count,
        due - Duration::from_millis(1),
        "second instruction reset retry",
    )
    .await
    .expect("second instruction waits its reset one-second delay");
    let attempts = enrollment_attempt_at_due(
        &rig.connector,
        before + count + 1,
        due,
        "second instruction reset retry",
    )
    .await
    .expect("second instruction retry occurs at due instant");
    assert_eq!(
        attempts[before + count].duration_since(origin),
        Duration::from_secs(13),
        "second instruction retry occurs after one second"
    );
    count += 1;
    assert_eq!(
        rig.connector.enrollment_attempt_instants().len(),
        before + count
    );
    assert!(
        fatal_rx.try_recv().is_err(),
        "no fatal instruction worker result"
    );
    cancel.cancel();
    tokio::time::timeout(Duration::from_secs(2), task)
        .await
        .expect("instruction worker joins")
        .expect("instruction task");
    rig.connector.script().assert_done();
}

#[tokio::test(start_paused = true)]
async fn host_instruction_retry_pre_due_oracle_rejects_scripted_early_attempt() {
    let _schedule = crate::host::test_support::arm_instruction_schedule_witness();
    let connector = FakeConnector::new(Arc::new(Mutex::new(Model::new())));
    let withheld = connector
        .wait_enrollment_attempts(1, Duration::from_millis(25))
        .await
        .unwrap_err();
    assert!(
        withheld.contains("wait_enrollment_attempts")
            && withheld.contains("operation=enrollment_attempts")
            && withheld.contains("expected=1")
            && withheld.contains("observed=0"),
        "{withheld}"
    );

    let origin = tokio::time::Instant::now();
    crate::host::test_support::record_instruction_retry_schedule(Duration::from_secs(1));
    let (scheduled_at, delay) =
        crate::host::test_support::wait_instruction_retry_schedule(1, Duration::from_secs(1))
            .await
            .expect("synthetic schedule entry");
    assert_eq!(scheduled_at, origin);
    assert_eq!(delay, Duration::from_secs(1));
    let due = scheduled_at + delay;
    let early_connector = connector.clone();
    tokio::spawn(async move {
        tokio::time::sleep_until(origin + Duration::from_millis(500)).await;
        early_connector.record_synthetic_enrollment_attempt_at(tokio::time::Instant::now());
    });
    let error = enrollment_pre_due_absence(
        &connector,
        0,
        due - Duration::from_millis(1),
        "scripted early-attempt control",
    )
    .await
    .unwrap_err();
    assert!(
        error.contains("early enrollment attempt")
            && error.contains("scripted early-attempt control")
            && error.contains("expected_count=0")
            && error.contains("observed=1"),
        "{error}"
    );
}

#[tokio::test(start_paused = true)]
async fn enrollment_attempt_timestamp_records_poll_not_construction() {
    use crate::control::Connector as _;
    use crate::control::backend::ControlBackend as _;

    let rig = NativeRig::ready("enrollment-recorder-boundary").await;
    let spec = rig
        .connector
        .calls()
        .into_iter()
        .find_map(|call| match call {
            Call::EnrollmentTxn(spec) => Some(spec),
            _ => None,
        })
        .expect("setup recorded a valid enrollment transaction");
    let mut backend = rig
        .connector
        .connect(0, deadline())
        .await
        .expect("connect recorder boundary");
    let before_attempts = rig.connector.enrollment_attempt_instants().len();
    let before_constructions = rig.connector.enrollment_construction_instants().len();
    let origin = tokio::time::Instant::now();
    let future = backend.enrollment_txn(spec);
    assert_eq!(
        rig.connector.enrollment_attempt_instants().len(),
        before_attempts,
        "constructing the future must not record an attempt"
    );
    assert_eq!(
        rig.connector.enrollment_construction_instants().len(),
        before_constructions + 1,
        "future construction remains recorded separately"
    );
    tokio::time::advance(Duration::from_secs(2)).await;
    let _ = future.await;
    let attempts = rig.connector.enrollment_attempt_instants();
    assert_eq!(
        attempts.len(),
        before_attempts + 1,
        "polling records exactly one polled backend attempt"
    );
    assert_eq!(
        attempts[before_attempts].duration_since(origin),
        Duration::from_secs(2),
        "attempt timestamp is taken at poll time, not construction time"
    );
}

#[tokio::test]
async fn host_trusted_activation_admission_scope_deferred_and_h2_failure() {
    use crate::control::activation::{ActivationOutcome, ActivationRequest};
    use crate::service::application::TrustedOutcome;
    let rig = NativeRig::ready("trusted-activation-native").await;
    let before = rig.etcd_image();
    let out_of_scope = rig
        .service
        .trusted_activate_index(ActivationRequest::new(
            IndexId::new(2).unwrap(),
            provisioning_op(0x91),
            op(0x93),
        ))
        .await;
    assert_eq!(
        out_of_scope,
        TrustedOutcome::Failed(ControlError::InvalidInput)
    );
    assert_eq!(rig.etcd_image(), before);
    let failed = rig
        .service
        .trusted_activate_index(ActivationRequest::new(
            id1(),
            provisioning_op(0x91),
            op(0x93),
        ))
        .await;
    assert!(
        matches!(
            failed,
            TrustedOutcome::Failed(ControlError::MissingAuthority | ControlError::StaleAssignment)
        ),
        "{failed:?}"
    );
    assert_eq!(rig.etcd_image(), before);
    let guard = rig.service.coordinator_for_test().lock().await;
    assert_eq!(
        rig.service
            .trusted_activate_index(ActivationRequest::new(
                id1(),
                provisioning_op(0x91),
                op(0x93),
            ))
            .await,
        TrustedOutcome::Deferred
    );
    drop(guard);
    assert_eq!(rig.etcd_image(), before);
    let _ = std::marker::PhantomData::<ActivationOutcome>;
}
