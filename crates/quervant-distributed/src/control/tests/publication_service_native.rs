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
    HeaderInput {
        request_id: vec![id; 16],
        supported_versions: vec![1],
        required_capabilities: vec![capability],
        optional_capabilities: Vec::new(),
        timeout_ms: 5_000,
    }
}

fn unchanged_header(capability: u32, id: u8) -> HeaderInput {
    header(capability, id)
}

struct NativeRig {
    model: Arc<Mutex<Model>>,
    connector: FakeConnector,
    node: NodeDriver<FakeConnector>,
    service: PublicationService<FakeConnector, CountingStore>,
    raw: Arc<FakeObjectStore>,
    objects: Arc<CountingStore>,
    roster: EnrollmentRoster,
    leaves: [Vec<u8>; 3],
    fingerprints: [[u8; 32]; 3],
    workspaces: Vec<std::path::PathBuf>,
}

impl NativeRig {
    async fn ready(name: &str) -> Self {
        let (model, _seed) = model_with_catalog(1);
        let connector = FakeConnector::new(Arc::clone(&model));
        bootstrap(&connector).await;

        let leaves = [leaf_for(1), leaf_for(2), leaf_for(3)];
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
        let service = PublicationService::new(
            bindings,
            coord,
            scope,
            Arc::clone(&objects),
            PublicationVerifier::new(temp_workspace(name)),
        )
        .unwrap();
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

    fn pointer(&self) -> PublicationPointer {
        PublicationPointer::decode(&self.pointer_bytes(), shard()).unwrap()
    }

    async fn prepare(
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

    fn attempt(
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

    fn current_committed(&self) -> crate::publication::CommittedGeneration {
        self.pointer().committed().expect("committed generation")
    }

    async fn publish(
        &self,
        leaf: &[u8],
        header: &HeaderInput,
        attempt: PublishAttempt,
    ) -> Result<ApplicationOutcome, crate::service::ServiceError> {
        self.service
            .publish_generation(Some(leaf), header, None, attempt)
            .await
    }

    async fn reconcile(
        &self,
        leaf: &[u8],
        header: &HeaderInput,
        intent: PublicationIntent,
    ) -> Result<ApplicationOutcome, crate::service::ServiceError> {
        self.service
            .reconcile_publication(Some(leaf), header, None, intent)
            .await
    }

    fn model_value(&self, key: &[u8]) -> Option<Vec<u8>> {
        self.model
            .lock()
            .unwrap()
            .current(key)
            .map(|version| version.value.clone())
    }

    fn seed_model(&self, key: &[u8], bytes: &[u8]) {
        let at = self.model.lock().unwrap().revision + 1;
        self.model
            .lock()
            .unwrap()
            .put_at(at, key.to_vec(), bytes.to_vec(), 0);
    }

    /// Replace the current value in place without changing its MVCC metadata.
    /// This is disposable test-fixture setup for a corrupt reverse index.
    fn overwrite_model_value(&self, key: &[u8], bytes: &[u8]) {
        let mut model = self.model.lock().unwrap();
        let versions = model.data.get_mut(key).expect("model key");
        let last = versions.last_mut().expect("model version");
        last.value = bytes.to_vec();
    }

    fn allocation(&self) -> GrantAllocation {
        GrantAllocation::decode(
            &self
                .model_value(&crate::catalog::store::grant_key(shard()))
                .expect("allocation"),
        )
        .unwrap()
    }

    fn seed_allocation(&self, allocation: &GrantAllocation) {
        self.seed_model(
            &crate::catalog::store::grant_key(shard()),
            &allocation.encode().unwrap(),
        );
    }

    fn seed_gate(&self, gate: &RecoveryControl) {
        self.seed_model(
            &crate::catalog::store::recovery_key(shard()),
            &gate.encode().unwrap(),
        );
    }

    fn expire_node_lease(&self) {
        let key = live_key(NodeId::new(1).unwrap());
        let model = self.model.lock().unwrap();
        let lease = model.current(&key).map(|version| version.lease);
        drop(model);
        if let Some(lease) = lease {
            self.model.lock().unwrap().expire(lease);
        }
    }

    async fn takeover_to_incarnation_two(&mut self) {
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

    async fn revoke_incarnation_one(&mut self) {
        let mut coordinator = self.service.coordinator_for_test().lock().await;
        assert_eq!(
            coordinator
                .revoke_node(NodeId::new(1).unwrap(), Incarnation::new(1).unwrap())
                .await
                .unwrap(),
            ChangeOutcome::Changed
        );
    }

    async fn gen2_publish(&mut self) -> crate::publication::CommittedGeneration {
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
            let _ = release.send(());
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
            let _ = release.send(());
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
            let _ = release.send(());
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
            let _ = release.send(());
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
            let _ = release.send(());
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
