//! D05-E real publication-authority application acceptance (R1–R4).
//!
//! Selected only by `tests/distributed/run-publication.sh`. These cases use the
//! owned authenticated three-member etcd cluster, runtime-generated D01 leaves,
//! the real D05-A enrollment roster and the scoped Authority `S3ObjectStore`
//! over the pinned RustFS fixture. Root credentials are used only for setup and
//! independent raw observations.

use super::*;
use crate::control::{ChangeOutcome, CoordinatorDriver, EtcdFactory, OwnershipInstallation};
use crate::enrollment::{EnrollmentEntry, EnrollmentRoster};
use crate::publication::metadata_tests::{oracle_history_bytes, oracle_intent_bytes};
use crate::publication::{MetadataError, PublicationHistory, PublicationIntent};
use crate::service::application::{
    ApplicationOutcome, AuthorityScope, PublicationCallResult, PublicationService, RenewalOutcome,
};
use crate::service::{
    CAP_PUBLISH_GENERATION_V1, CAP_RECONCILE_PUBLICATION_V1, HeaderInput, PeerBinding, ServiceRole,
};

fn node(value: u64) -> NodeId {
    NodeId::new(value).unwrap()
}

fn principal_for(id: u64) -> String {
    format!("d03-node-{id:016x}")
}

fn header(capability: u32, id: u8) -> HeaderInput {
    HeaderInput {
        request_id: vec![id; 16],
        supported_versions: vec![1],
        required_capabilities: vec![capability],
        optional_capabilities: Vec::new(),
        timeout_ms: 10_000,
    }
}

fn owner_at(node_value: u64, incarnation_value: u64, epoch_value: u64) -> InstalledOwner {
    InstalledOwner::new(
        node(node_value),
        Incarnation::new(incarnation_value).unwrap(),
        epoch(epoch_value),
        GrantId::from_parts(recovery(1), epoch(epoch_value)),
        recovery(1),
    )
    .unwrap()
}

fn owner(epoch_value: u64) -> InstalledOwner {
    owner_at(1, 1, epoch_value)
}

fn root_object(rig: &RealRig, path: &str) -> (u16, Vec<u8>, Option<String>) {
    let response = rig.fixture.root_get(path);
    let etag = response.etag();
    (response.status, response.body, etag)
}

struct AuthorityRig {
    rig: RealRig,
    service: PublicationService<EtcdFactory, GuardedStore<S3ObjectStore>>,
    der_one: Vec<u8>,
    der_two: Vec<u8>,
    proof_established: tokio::time::Instant,
}

impl AuthorityRig {
    async fn start(label: &str) -> Self {
        let mut rig = real_rig(label).await;
        assert_eq!(
            rig.coord.resign().await.expect("resign setup coordinator"),
            ChangeOutcome::Changed
        );
        let fingerprint_one = rig.cluster.pki.nodes[0].fingerprint;
        let fingerprint_two = rig.cluster.pki.nodes[1].fingerprint;
        let principal_one = principal_for(1);
        let principal_two = principal_for(2);
        let roster = EnrollmentRoster::new(
            cid(),
            rig.cluster.native(),
            vec![
                EnrollmentEntry::new(
                    principal_one.clone(),
                    fingerprint_one,
                    node(1),
                    Incarnation::new(1).unwrap(),
                    ServiceRole::SearchNode,
                )
                .unwrap(),
                EnrollmentEntry::new(
                    principal_two.clone(),
                    fingerprint_two,
                    node(1),
                    Incarnation::new(2).unwrap(),
                    ServiceRole::SearchNode,
                )
                .unwrap(),
            ],
        )
        .unwrap();
        let mut driver = CoordinatorDriver::with_enrollment(
            EtcdFactory::new(rig.cluster.endpoints(&rig.cluster.pki.coord_a)),
            CoordinatorId::new(9).unwrap(),
            roster.clone(),
        )
        .unwrap();
        let deadline = tokio::time::Instant::now() + Duration::from_secs(60);
        let proof_established = loop {
            assert!(tokio::time::Instant::now() < deadline, "service election");
            match driver.tick().await {
                Ok(CoordinatorTick::Acquired { .. }) => break tokio::time::Instant::now(),
                Ok(_)
                | Err(
                    ControlError::Conflict | ControlError::Unavailable | ControlError::Deadline,
                ) => {}
                Err(error) => panic!("unexpected election failure: {error:?}"),
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        };
        let scope = AuthorityScope::new(cid(), rig.cluster.native(), rig.shard()).unwrap();
        let bindings = vec![
            PeerBinding::new(fingerprint_one, principal_one, ServiceRole::SearchNode).unwrap(),
            PeerBinding::new(fingerprint_two, principal_two, ServiceRole::SearchNode).unwrap(),
            // A valid, authenticated non-SearchNode identity for role refusals.
            PeerBinding::new(
                rig.cluster.pki.coord_a.fingerprint,
                "publication-coord-role",
                ServiceRole::Coordinator,
            )
            .unwrap(),
        ];
        let service = PublicationService::new(
            bindings,
            driver,
            scope,
            Arc::clone(&rig.store),
            rig.verifier.clone(),
        )
        .unwrap();
        // The D05 roster is authoritative only once the count and binding are
        // durably created. The real rig already has a live registered node.
        {
            let mut coordinator = service.coordinator_for_test().lock().await;
            assert_eq!(
                coordinator
                    .bootstrap_enrollment()
                    .await
                    .expect("enrollment bootstrap"),
                ChangeOutcome::Changed
            );
            assert_eq!(
                coordinator
                    .enrol_node(node(1), Incarnation::new(1).unwrap())
                    .await
                    .expect("enrol live node"),
                ChangeOutcome::Changed
            );
        }
        let der_one = std::fs::read(&rig.cluster.pki.nodes[0].der).expect("leaf DER");
        let der_two = std::fs::read(&rig.cluster.pki.nodes[1].der).expect("second leaf DER");
        let _ = &roster;
        Self {
            rig,
            service,
            der_one,
            der_two,
            proof_established,
        }
    }

    async fn publish(
        &self,
        der: &[u8],
        attempt: PublishAttempt,
        capability: u32,
        id: u8,
    ) -> Result<ApplicationOutcome, crate::service::ServiceError> {
        self.service
            .publish_generation(Some(der), &header(capability, id), None, attempt)
            .await
    }

    async fn reconcile(
        &self,
        intent: PublicationIntent,
        id: u8,
    ) -> Result<ApplicationOutcome, crate::service::ServiceError> {
        self.service
            .reconcile_publication(
                Some(&self.der_one),
                &header(CAP_RECONCILE_PUBLICATION_V1, id),
                None,
                intent,
            )
            .await
    }

    async fn expire_node_live(&mut self) {
        let key = crate::control::live_key(node(1));
        let image = self
            .rig
            .cluster
            .root()
            .snapshot(b"/quervant/v1/")
            .await
            .records;
        let live = image.get(&key).expect("live record");
        assert!(live.lease > 0);
        self.rig
            .cluster
            .root()
            .try_revoke_lease(live.lease)
            .await
            .expect("expire node lease");
    }

    async fn renew_node_live_lease(&mut self) {
        let key = crate::control::live_key(node(1));
        let image = self
            .rig
            .cluster
            .root()
            .snapshot(b"/quervant/v1/")
            .await
            .records;
        let live = image.get(&key).expect("live record");
        assert!(live.lease > 0, "live record carries a real lease");
        self.rig
            .cluster
            .root()
            .try_renew_lease(live.lease)
            .await
            .expect("renew fixture node live lease");
    }

    fn pointer_bytes(&self) -> Vec<u8> {
        self.rig.fixture.root_get(&self.rig.pointer_path()).body
    }

    fn put_object(&self, key: &ObjectKey, bytes: &[u8]) {
        let path = self.rig.layout().full(&self.rig.relative(key));
        let response = self.rig.fixture.root_put(&path, bytes);
        assert!(
            response.status == 200 || response.status == 201,
            "root fixture put status {}",
            response.status
        );
    }

    fn pointer_etag(&self) -> String {
        self.rig
            .fixture
            .root_etag(&self.rig.pointer_path())
            .expect("pointer ETag")
    }

    async fn commit_generation_one(&mut self, tag: &str) -> (PublishAttempt, PreparedGeneration) {
        let prepared = self.rig.prepare(RemoteBaseGeneration::Empty, tag, 1).await;
        let attempt = self.rig.attempt(
            self.rig.pointer().revision().get(),
            RemoteBaseGeneration::Empty,
            &prepared,
            0xa1,
            1,
        );
        let outcome = self
            .publish(
                &self.der_one,
                attempt.clone(),
                CAP_PUBLISH_GENERATION_V1,
                0x01,
            )
            .await
            .expect("generation one admitted");
        assert!(
            matches!(
                outcome.result(),
                PublicationCallResult::Completed(ReconcileOutcome::CommittedCurrent)
            ),
            "outcome: {outcome:?}"
        );
        (attempt, prepared)
    }

    async fn commit_generation_two(
        &mut self,
        der: &[u8],
        prepared_one: &PreparedGeneration,
        tag: &str,
        owner_epoch: u64,
    ) -> (PublishAttempt, PreparedGeneration) {
        let base = RemoteBaseGeneration::Committed(prepared_one.candidate().clone());
        let prepared = self.rig.prepare(base.clone(), tag, 2).await;
        let attempt = PublishAttempt::new(
            self.rig.shard(),
            recovery(1),
            GrantId::from_parts(recovery(1), epoch(owner_epoch)),
            revision(self.rig.pointer().revision().get()),
            base,
            prepared.candidate().clone(),
            publication(0xb2),
        )
        .unwrap();
        let outcome = self
            .publish(der, attempt.clone(), CAP_PUBLISH_GENERATION_V1, 0x02)
            .await
            .expect("generation two admitted");
        assert!(
            matches!(
                outcome.result(),
                PublicationCallResult::Completed(ReconcileOutcome::CommittedCurrent)
            ),
            "outcome: {outcome:?}"
        );
        (attempt, prepared)
    }

    async fn takeover_to_incarnation_two(&mut self) -> OwnershipInstallation {
        self.rig.node.leave().await.expect("node leave");
        self.rig
            .node
            .tick()
            .await
            .expect("register incarnation two");
        {
            let mut coordinator = self.service.coordinator_for_test().lock().await;
            assert_eq!(
                coordinator
                    .enrol_node(node(1), Incarnation::new(2).unwrap())
                    .await
                    .expect("enrol incarnation two"),
                ChangeOutcome::Changed
            );
            assert_eq!(
                coordinator
                    .resign()
                    .await
                    .expect("service resign for fixture scheduling"),
                ChangeOutcome::Changed
            );
        }
        let deadline = tokio::time::Instant::now() + Duration::from_secs(60);
        loop {
            assert!(
                tokio::time::Instant::now() < deadline,
                "writer reassignment"
            );
            match self.rig.coord.tick().await {
                Ok(_)
                | Err(
                    ControlError::Conflict | ControlError::Unavailable | ControlError::Deadline,
                ) => {}
                Err(error) => panic!("unexpected fixture coordinator tick: {error:?}"),
            }
            let view =
                ControlReader::new(self.rig.cluster.endpoints(&self.rig.cluster.pki.observer))
                    .view()
                    .await
                    .expect("control view");
            if view.managed()[0].shards()[0]
                .writer()
                .is_some_and(|writer| writer.incarnation().get() == 2)
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        assert_eq!(
            self.rig
                .coord
                .resign()
                .await
                .expect("fixture coordinator resign"),
            ChangeOutcome::Changed
        );
        let mut coordinator = self.service.coordinator_for_test().lock().await;
        let deadline = tokio::time::Instant::now() + Duration::from_secs(60);
        loop {
            assert!(
                tokio::time::Instant::now() < deadline,
                "restore service leadership"
            );
            match coordinator.tick().await {
                Ok(CoordinatorTick::Acquired { .. }) => break,
                Ok(_)
                | Err(
                    ControlError::Conflict | ControlError::Unavailable | ControlError::Deadline,
                ) => {}
                Err(error) => panic!("unexpected service election failure: {error:?}"),
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        let allocated = coordinator
            .allocate_writer_grant(self.rig.shard(), self.rig.store.as_ref())
            .await
            .expect("epoch two grant");
        assert_eq!(allocated.epoch().get(), 2);
        let installed = coordinator
            .install_owner(
                self.rig.shard(),
                allocated.grant_id(),
                self.rig.store.as_ref(),
            )
            .await
            .expect("epoch two owner installation");
        assert_eq!(installed.owner(), owner_at(1, 2, 2));
        assert_eq!(installed.owner().grant_id(), allocated.grant_id());
        installed
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires owned three-member etcd and pinned RustFS; run tests/distributed/run-publication.sh"]
async fn publication_service_real_r1_publishes_and_historically_reconciles() {
    let mut rig = AuthorityRig::start("service-real-r1").await;
    let shard = rig.rig.shard();

    rig.rig.store.reset();
    let (attempt_one, prepared_one) = rig.commit_generation_one("a").await;
    assert_eq!(
        rig.rig.store.counts().1,
        1,
        "generation one submits exactly one CAS"
    );
    let intent_one = PublicationIntent::new(attempt_one.clone(), owner(1)).unwrap();
    let qint_one = oracle_intent_bytes(&intent_one);
    let (status, qint_one_body, qint_one_etag) =
        root_object(&rig.rig, &rig.rig.intent_path(&intent_one));
    assert_eq!(status, 200, "generation one QINT exists");
    assert_eq!(qint_one_body, qint_one, "exact independent QINT bytes");
    assert!(qint_one_etag.is_some());
    let manifest_one = rig.rig.manifest_bytes(prepared_one.candidate());
    let expected_first = committed_owner_qpub(
        shard,
        3,
        1,
        1,
        1,
        1,
        &manifest_one,
        *intent_one.publication_id().as_bytes(),
        &qint_one,
    );
    let (status, first_pointer, first_etag) = root_object(&rig.rig, &rig.rig.pointer_path());
    assert_eq!(status, 200);
    assert_eq!(
        first_pointer, expected_first,
        "exact independent QPUB bytes"
    );
    assert!(first_etag.is_some());
    let reader_one = rig.rig.open_reader(prepared_one.candidate()).await;
    assert_match_all(&rig.rig, &reader_one, &["a"]);

    let installed = rig.takeover_to_incarnation_two().await;
    assert_eq!(installed.owner(), owner_at(1, 2, 2));
    assert_eq!(
        installed.revision().get(),
        4,
        "owner installation advances exactly one revision"
    );
    let pointer_after_takeover = rig.rig.pointer();
    assert_eq!(pointer_after_takeover.revision().get(), 4);
    assert_eq!(pointer_after_takeover.owner(), Some(owner_at(1, 2, 2)));
    assert_eq!(
        pointer_after_takeover.committed(),
        Some(intent_one.committed().unwrap()),
        "the generation-one committed descriptor is preserved across takeover"
    );

    rig.rig.store.reset();
    let der_two = rig.der_two.clone();
    let (attempt_two, prepared_two) = rig
        .commit_generation_two(&der_two, &prepared_one, "b", 2)
        .await;
    assert_eq!(
        rig.rig.store.counts().1,
        1,
        "generation two submits exactly one CAS"
    );
    let intent_two = PublicationIntent::new(attempt_two.clone(), owner_at(1, 2, 2)).unwrap();
    let qint_two = oracle_intent_bytes(&intent_two);
    let (status, qint_two_body, qint_two_etag) =
        root_object(&rig.rig, &rig.rig.intent_path(&intent_two));
    assert_eq!(status, 200, "generation two QINT exists");
    assert_eq!(qint_two_body, qint_two, "exact independent QINT bytes");
    assert!(qint_two_etag.is_some());
    let manifest_two = rig.rig.manifest_bytes(prepared_two.candidate());
    let expected_second = committed_owner_qpub(
        shard,
        5,
        2,
        1,
        2,
        2,
        &manifest_two,
        *intent_two.publication_id().as_bytes(),
        &qint_two,
    );
    let (status, second_pointer, second_etag) = root_object(&rig.rig, &rig.rig.pointer_path());
    assert_eq!(status, 200);
    assert_eq!(
        second_pointer, expected_second,
        "exact successor QPUB bytes"
    );
    assert!(second_etag.is_some());
    assert_ne!(first_pointer, second_pointer, "the successor advanced QPUB");
    assert_ne!(first_etag, second_etag, "the successor changed the ETag");
    let history = PublicationHistory::new(shard, intent_one.committed().unwrap()).unwrap();
    let qhis_one = oracle_history_bytes(&history);
    let (status, qhis_one_body, qhis_one_etag) = root_object(&rig.rig, &rig.rig.history_path(1));
    assert_eq!(status, 200, "generation one QHIS was preserved");
    assert_eq!(qhis_one_body, qhis_one, "exact independent QHIS bytes");
    assert!(qhis_one_etag.is_some());
    let reader_two = rig.rig.open_reader(prepared_two.candidate()).await;
    assert_match_all(&rig.rig, &reader_two, &["a", "b"]);

    rig.expire_node_live().await;
    let etcd_before = rig.rig.etcd_image().await;
    let old_binding =
        crate::enrollment::node_key(cid().as_bytes(), node(1), Incarnation::new(1).unwrap());
    let old_denial =
        crate::enrollment::denial_key(cid().as_bytes(), node(1), Incarnation::new(1).unwrap());
    assert!(
        etcd_before.contains_key(&old_binding),
        "the original binding remains durable and unrevoked"
    );
    assert!(
        !etcd_before.contains_key(&old_denial),
        "no denial exists for the original incarnation"
    );
    let before_pointer = root_object(&rig.rig, &rig.rig.pointer_path());
    let before_qint_one = root_object(&rig.rig, &rig.rig.intent_path(&intent_one));
    let before_qint_two = root_object(&rig.rig, &rig.rig.intent_path(&intent_two));
    let before_qhis = root_object(&rig.rig, &rig.rig.history_path(1));
    rig.rig.store.reset();
    let outcome = rig
        .reconcile(intent_one.clone(), 0x03)
        .await
        .expect("historical reconcile");
    assert!(
        matches!(
            outcome.result(),
            PublicationCallResult::Completed(ReconcileOutcome::CommittedHistorical)
        ),
        "outcome: {outcome:?}"
    );
    assert_eq!(
        rig.rig.store.counts(),
        (0, 0, 0),
        "historical reconciliation never writes"
    );
    assert_eq!(rig.rig.store.puts(), 0, "no object put on reconciliation");
    assert_eq!(
        root_object(&rig.rig, &rig.rig.pointer_path()),
        before_pointer,
        "QPUB bytes and ETag are unchanged by reconciliation"
    );
    assert_eq!(
        root_object(&rig.rig, &rig.rig.intent_path(&intent_one)),
        before_qint_one,
        "generation-one QINT bytes and ETag are unchanged"
    );
    assert_eq!(
        root_object(&rig.rig, &rig.rig.intent_path(&intent_two)),
        before_qint_two,
        "generation-two QINT bytes and ETag are unchanged"
    );
    assert_eq!(
        root_object(&rig.rig, &rig.rig.history_path(1)),
        before_qhis,
        "generation-one QHIS bytes and ETag are unchanged"
    );
    assert_eq!(rig.rig.etcd_image().await, etcd_before);
    let old_reader_after = rig.rig.open_reader(prepared_one.candidate()).await;
    assert_match_all(&rig.rig, &old_reader_after, &["a"]);
    let new_reader_after = rig.rig.open_reader(prepared_two.candidate()).await;
    assert_match_all(&rig.rig, &new_reader_after, &["a", "b"]);
    rig.rig.finish().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires owned three-member etcd and pinned RustFS; run tests/distributed/run-publication.sh"]
async fn publication_service_real_r2_refuses_before_any_dispatch_or_cas() {
    let mut rig = AuthorityRig::start("service-real-r2").await;
    let shard = rig.rig.shard();
    let prepared = rig.rig.prepare(RemoteBaseGeneration::Empty, "a", 1).await;
    let attempt = rig.rig.attempt(
        rig.rig.pointer().revision().get(),
        RemoteBaseGeneration::Empty,
        &prepared,
        0xa1,
        1,
    );
    let attempt_one = attempt.clone();
    let pointer_before = rig.pointer_bytes();
    let etcd_before = rig.rig.etcd_image().await;

    // Wrong leaf: a valid runtime-generated certificate that is not bound.
    let outsider = std::fs::read(&rig.rig.cluster.pki.outsider.der).expect("outsider DER");
    let wrong_leaf = rig
        .service
        .publish_generation(
            Some(&outsider),
            &header(CAP_PUBLISH_GENERATION_V1, 0x11),
            None,
            attempt.clone(),
        )
        .await
        .expect_err("unbound leaf");
    assert_eq!(
        wrong_leaf.code(),
        crate::service::ErrorCode::Unauthenticated
    );

    // Wrong authenticated role: a bound Coordinator may not use this surface.
    let coordinator_der = std::fs::read(&rig.rig.cluster.pki.coord_a.der).expect("coordinator DER");
    let wrong_role = rig
        .service
        .publish_generation(
            Some(&coordinator_der),
            &header(CAP_PUBLISH_GENERATION_V1, 0x12),
            None,
            attempt.clone(),
        )
        .await
        .expect_err("wrong role");
    assert_eq!(wrong_role.code(), crate::service::ErrorCode::Forbidden);

    // Wrong target shard.
    let wrong_shard = PublishAttempt::new(
        logical_shard(index_id(), 1),
        recovery(1),
        GrantId::from_parts(recovery(1), epoch(1)),
        revision(attempt.expected_revision().get()),
        RemoteBaseGeneration::Empty,
        prepared.candidate().clone(),
        publication(0xa2),
    )
    .unwrap();
    let wrong_target = rig
        .publish(&rig.der_one, wrong_shard, CAP_PUBLISH_GENERATION_V1, 0x13)
        .await
        .expect_err("wrong shard");
    assert_eq!(wrong_target.code(), crate::service::ErrorCode::Forbidden);

    assert_eq!(rig.service.stats().publish_dispatched(), 0);
    assert_eq!(rig.rig.store.counts(), (0, 0, 0));
    assert_eq!(rig.pointer_bytes(), pointer_before);
    assert_eq!(rig.rig.etcd_image().await, etcd_before);

    // Positive control: the same state with only the fault corrected dispatches
    // once and publishes under the original old leaf.
    rig.rig.store.reset();
    let outcome = rig
        .publish(&rig.der_one, attempt, CAP_PUBLISH_GENERATION_V1, 0x14)
        .await
        .expect("valid publication");
    assert!(matches!(
        outcome.result(),
        PublicationCallResult::Completed(ReconcileOutcome::CommittedCurrent)
    ));
    assert_eq!(rig.service.stats().publish_dispatched(), 1);
    assert_eq!(rig.rig.store.counts().1, 1, "one old-leaf CAS");

    // A stale/foreign grant epoch reaches D04 and is refused with zero CAS
    // and an unchanged pointer.
    let base = RemoteBaseGeneration::Committed(prepared.candidate().clone());
    let prepared_two = rig.rig.prepare(base.clone(), "b", 2).await;
    let stale = PublishAttempt::new(
        shard,
        recovery(1),
        GrantId::from_parts(recovery(1), epoch(99)),
        revision(rig.rig.pointer().revision().get()),
        base.clone(),
        prepared_two.candidate().clone(),
        publication(0xb2),
    )
    .unwrap();
    let pointer_before = rig.pointer_bytes();
    rig.rig.store.reset();
    let outcome = rig
        .publish(&rig.der_one, stale, CAP_PUBLISH_GENERATION_V1, 0x15)
        .await
        .expect("outer acceptance");
    assert!(matches!(
        outcome.result(),
        PublicationCallResult::Failed(PublishError::NotAdmitted(_))
    ));
    assert_eq!(rig.service.stats().publish_dispatched(), 2);
    assert_eq!(rig.rig.store.counts(), (0, 0, 0));
    assert_eq!(rig.pointer_bytes(), pointer_before);

    // Real takeover installs node 1/incarnation 2 and its epoch-2 owner while
    // preserving the generation-one committed descriptor.
    let installed = rig.takeover_to_incarnation_two().await;
    assert_eq!(installed.owner(), owner_at(1, 2, 2));
    assert_eq!(installed.revision().get(), 4);
    let pointer_after_takeover = rig.rig.pointer();
    assert_eq!(pointer_after_takeover.owner(), Some(owner_at(1, 2, 2)));
    assert_eq!(
        pointer_after_takeover
            .committed()
            .map(|committed| committed.generation()),
        Some(generation(1))
    );

    // The newly bound leaf and exact epoch-2 grant form the positive current
    // owner control, publishing the successor generation.
    let attempt_two = PublishAttempt::new(
        shard,
        recovery(1),
        GrantId::from_parts(recovery(1), epoch(2)),
        revision(pointer_after_takeover.revision().get()),
        base,
        prepared_two.candidate().clone(),
        publication(0xb3),
    )
    .unwrap();
    rig.rig.store.reset();
    let outcome = rig
        .publish(
            &rig.der_two,
            attempt_two.clone(),
            CAP_PUBLISH_GENERATION_V1,
            0x17,
        )
        .await
        .expect("new leaf accepted publication control");
    assert!(matches!(
        outcome.result(),
        PublicationCallResult::Completed(ReconcileOutcome::CommittedCurrent)
    ));
    assert_eq!(rig.service.stats().publish_dispatched(), 3);
    assert_eq!(rig.rig.store.counts().1, 1, "one new-leaf CAS");

    let intent_one = PublicationIntent::new(attempt_one, owner(1)).unwrap();
    let intent_two = PublicationIntent::new(attempt_two.clone(), owner_at(1, 2, 2)).unwrap();
    let dispatch_before_stale = rig.service.stats().publish_dispatched();
    let pointer_before_stale = root_object(&rig.rig, &rig.rig.pointer_path());
    let qint_one_before = root_object(&rig.rig, &rig.rig.intent_path(&intent_one));
    let qint_two_before = root_object(&rig.rig, &rig.rig.intent_path(&intent_two));
    let qhis_before = root_object(&rig.rig, &rig.rig.history_path(1));
    assert_eq!(pointer_before_stale.0, 200);
    assert_eq!(qint_one_before.0, 200);
    assert_eq!(qint_two_before.0, 200);
    assert_eq!(qhis_before.0, 200);
    let etcd_before_stale = rig.rig.etcd_image().await;
    rig.rig.store.reset();

    // The same authenticated old leaf is now a stale incarnation and is
    // refused by the outer issuer before any D04 dispatch or provider access.
    let stale_old = rig
        .publish(
            &rig.der_one,
            attempt_two.clone(),
            CAP_PUBLISH_GENERATION_V1,
            0x18,
        )
        .await
        .expect_err("stale incarnation refused before dispatch");
    assert_eq!(stale_old.code(), crate::service::ErrorCode::Forbidden);
    assert_eq!(
        rig.service.stats().publish_dispatched(),
        dispatch_before_stale,
        "stale leaf causes no D04 dispatch"
    );
    assert_eq!(rig.rig.store.counts(), (0, 0, 0));
    assert_eq!(rig.rig.store.puts(), 0);
    assert_eq!(rig.rig.store.versioned_reads(), 0);
    assert!(rig.rig.store.get_keys().is_empty());
    assert_eq!(rig.rig.store.heads(), 0);
    assert_eq!(
        root_object(&rig.rig, &rig.rig.pointer_path()),
        pointer_before_stale,
        "stale refusal leaves QPUB bytes and ETag unchanged"
    );
    assert_eq!(
        root_object(&rig.rig, &rig.rig.intent_path(&intent_one)),
        qint_one_before,
        "stale refusal leaves generation-one QINT unchanged"
    );
    assert_eq!(
        root_object(&rig.rig, &rig.rig.intent_path(&intent_two)),
        qint_two_before,
        "stale refusal leaves generation-two QINT unchanged"
    );
    assert_eq!(
        root_object(&rig.rig, &rig.rig.history_path(1)),
        qhis_before,
        "stale refusal leaves QHIS unchanged"
    );
    assert_eq!(rig.rig.etcd_image().await, etcd_before_stale);

    // Revocation is append-only: the same authenticated caller is refused
    // before dispatch and no provider write happens.
    {
        let mut coordinator = rig.service.coordinator_for_test().lock().await;
        coordinator
            .revoke_node(node(1), Incarnation::new(1).unwrap())
            .await
            .expect("revoke");
    }
    let pointer_before = root_object(&rig.rig, &rig.rig.pointer_path());
    let etcd_before = rig.rig.etcd_image().await;
    rig.rig.store.reset();
    let revoked = rig
        .publish(&rig.der_one, attempt_two, CAP_PUBLISH_GENERATION_V1, 0x19)
        .await
        .expect_err("revoked");
    assert_eq!(revoked.code(), crate::service::ErrorCode::Forbidden);
    assert_eq!(
        rig.service.stats().publish_dispatched(),
        dispatch_before_stale
    );
    assert_eq!(rig.rig.store.counts(), (0, 0, 0));
    assert_eq!(
        root_object(&rig.rig, &rig.rig.pointer_path()),
        pointer_before
    );
    assert_eq!(rig.rig.etcd_image().await, etcd_before);
    rig.rig.finish().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires owned three-member etcd and pinned RustFS; run tests/distributed/run-publication.sh"]
async fn publication_service_real_r3_uncertainty_conflict_and_corrupt_history() {
    let mut rig = AuthorityRig::start("service-real-r3").await;

    // Applied-but-lost acknowledgment plus an unavailable proof read is an
    // unknown outcome, never a confirmed abort or commit.
    let prepared = rig.rig.prepare(RemoteBaseGeneration::Empty, "a", 1).await;
    let attempt = rig.rig.attempt(
        rig.rig.pointer().revision().get(),
        RemoteBaseGeneration::Empty,
        &prepared,
        0xa1,
        1,
    );
    rig.rig
        .store
        .uncertain_cas_applied
        .store(true, Ordering::SeqCst);
    rig.rig
        .store
        .fail_read_after_cas
        .store(true, Ordering::SeqCst);
    let outcome = rig
        .publish(
            &rig.der_one,
            attempt.clone(),
            CAP_PUBLISH_GENERATION_V1,
            0x21,
        )
        .await
        .expect("outer acceptance");
    assert!(matches!(
        outcome.result(),
        PublicationCallResult::Failed(PublishError::OutcomeUnknown)
    ));
    // The applied generation is confirmed solely by the read-only oracle once
    // an authoritative read is available again.
    let intent_one = PublicationIntent::new(attempt.clone(), owner(1)).unwrap();
    let confirmed = rig
        .reconcile(intent_one.clone(), 0x22)
        .await
        .expect("exact confirmation");
    assert!(matches!(
        confirmed.result(),
        PublicationCallResult::Completed(ReconcileOutcome::CommittedCurrent)
    ));
    // D04 discarded its local leader proof for the unknown outcome. A later
    // renewal must reacquire a valid proof before another publication; the
    // durable lease is released here so the successor term can be acquired.
    revoke_leader(&mut rig.rig.cluster).await;
    assert!(matches!(
        rig.service.renew().await,
        RenewalOutcome::Renewed(CoordinatorTick::Acquired { .. })
    ));

    // Make generation one historical, then prove wrong bytes, a foreign owner
    // and corrupt history fail closed with zero writes.
    let der_one = rig.der_one.clone();
    let (_attempt_two, prepared_two) = rig.commit_generation_two(&der_one, &prepared, "b", 1).await;
    let intent_key =
        crate::publication::intent_key(rig.rig.shard(), generation(1), attempt.publication_id())
            .unwrap();
    let pointer_before = rig.pointer_bytes();
    rig.rig.store.reset();
    let different = PublicationIntent::new(
        PublishAttempt::new(
            rig.rig.shard(),
            recovery(1),
            attempt.grant_id(),
            attempt.expected_revision(),
            attempt.base().clone(),
            attempt.candidate().clone(),
            publication(0x99),
        )
        .unwrap(),
        owner(1),
    )
    .unwrap();
    rig.put_object(&intent_key, &different.encode().unwrap());
    let conflict = rig
        .reconcile(intent_one.clone(), 0x23)
        .await
        .expect("identity conflict");
    assert!(matches!(
        conflict.result(),
        PublicationCallResult::Failed(PublishError::Metadata(
            crate::publication::MetadataError::IdentityConflict
        ))
    ));
    assert_eq!(rig.rig.store.counts(), (0, 0, 0));
    assert_eq!(rig.pointer_bytes(), pointer_before);

    // A foreign persisted owner is unauthorized before any CURRENT/history read
    // and writes nothing.
    let foreign_owner = InstalledOwner::new(
        node(2),
        Incarnation::new(1).unwrap(),
        epoch(1),
        GrantId::from_parts(recovery(1), epoch(1)),
        recovery(1),
    )
    .unwrap();
    let foreign = PublicationIntent::new(attempt.clone(), foreign_owner).unwrap();
    rig.put_object(&intent_key, &foreign.encode().unwrap());
    rig.rig.store.reset();
    let unauthorized = rig
        .reconcile(intent_one.clone(), 0x25)
        .await
        .expect("foreign owner");
    assert!(matches!(
        unauthorized.result(),
        PublicationCallResult::Failed(PublishError::NotAuthorized(_))
    ));
    assert_eq!(rig.rig.store.counts(), (0, 0, 0));
    assert_eq!(rig.pointer_bytes(), pointer_before);

    rig.put_object(&intent_key, &intent_one.encode().unwrap());
    let history_key = crate::publication::history_key(rig.rig.shard(), generation(1)).unwrap();
    let intact_history = oracle_history_bytes(
        &PublicationHistory::new(rig.rig.shard(), intent_one.committed().unwrap()).unwrap(),
    );
    let (status, intact_body, intact_etag) = root_object(&rig.rig, &rig.rig.history_path(1));
    assert_eq!(status, 200);
    assert_eq!(intact_body, intact_history, "intact QHIS is present");
    assert!(intact_etag.is_some());

    // Establish the intact historical confirmation before corruption.
    rig.rig.store.reset();
    let intact = rig
        .reconcile(intent_one.clone(), 0x26)
        .await
        .expect("intact historical reconcile");
    assert!(matches!(
        intact.result(),
        PublicationCallResult::Completed(ReconcileOutcome::CommittedHistorical)
    ));
    assert_eq!(rig.rig.store.counts(), (0, 0, 0));
    assert_eq!(rig.rig.store.puts(), 0);

    // Deliberately overwrite the required QHIS through root with corrupt bytes.
    let mut corrupt_bytes = intact_history.clone();
    let middle = corrupt_bytes.len() / 2;
    corrupt_bytes[middle] ^= 0xff;
    let put = rig
        .rig
        .fixture
        .root_put(&rig.rig.history_path(1), &corrupt_bytes);
    assert!(
        put.status == 200 || put.status == 201,
        "root corrupt history put status {}",
        put.status
    );
    let pointer_before_corrupt = root_object(&rig.rig, &rig.rig.pointer_path());
    let intent_before_corrupt = root_object(&rig.rig, &rig.rig.intent_path(&intent_one));
    let (status, corrupt_body, corrupt_etag) = root_object(&rig.rig, &rig.rig.history_path(1));
    assert_eq!(status, 200, "corrupt QHIS is present");
    assert_eq!(
        corrupt_body, corrupt_bytes,
        "root reads the exact corrupt QHIS"
    );
    assert!(corrupt_etag.is_some());
    let etcd_before_corrupt = rig.rig.etcd_image().await;
    rig.rig.store.reset();
    let corrupt = rig
        .reconcile(intent_one.clone(), 0x24)
        .await
        .expect("corrupt history");
    match corrupt.result() {
        PublicationCallResult::Failed(PublishError::Metadata(MetadataError::CorruptRecord)) => {}
        other => panic!("expected exact corrupt metadata failure, got {other:?}"),
    }
    assert_eq!(
        rig.rig.store.counts(),
        (0, 0, 0),
        "corrupt history writes nothing"
    );
    assert_eq!(rig.rig.store.puts(), 0);
    assert_eq!(
        root_object(&rig.rig, &rig.rig.pointer_path()),
        pointer_before_corrupt,
        "corrupt history refusal leaves QPUB unchanged"
    );
    assert_eq!(
        root_object(&rig.rig, &rig.rig.intent_path(&intent_one)),
        intent_before_corrupt,
        "corrupt history refusal leaves QINT unchanged"
    );
    assert_eq!(
        root_object(&rig.rig, &rig.rig.history_path(1)),
        (status, corrupt_bytes.clone(), corrupt_etag),
        "corrupt QHIS bytes and ETag are unchanged"
    );
    assert_eq!(rig.rig.etcd_image().await, etcd_before_corrupt);

    // Restore the exact intact QHIS and confirm the original intent again.
    rig.put_object(&history_key, &intact_history);
    let (status, restored_body, _) = root_object(&rig.rig, &rig.rig.history_path(1));
    assert_eq!(status, 200);
    assert_eq!(restored_body, intact_history);
    let etcd_before_restore = rig.rig.etcd_image().await;
    let pointer_before_restore = root_object(&rig.rig, &rig.rig.pointer_path());
    rig.rig.store.reset();
    let restored = rig
        .reconcile(intent_one.clone(), 0x27)
        .await
        .expect("restored historical reconcile");
    assert!(matches!(
        restored.result(),
        PublicationCallResult::Completed(ReconcileOutcome::CommittedHistorical)
    ));
    assert_eq!(rig.rig.store.counts(), (0, 0, 0));
    assert_eq!(rig.rig.store.puts(), 0);
    assert_eq!(
        root_object(&rig.rig, &rig.rig.pointer_path()),
        pointer_before_restore
    );
    assert_eq!(rig.rig.etcd_image().await, etcd_before_restore);

    let reader = rig.rig.open_reader(prepared_two.candidate()).await;
    assert_match_all(&rig.rig, &reader, &["a", "b"]);
    rig.rig.finish().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires owned three-member etcd and pinned RustFS; run tests/distributed/run-publication.sh"]
async fn publication_service_real_r4_exclusive_turn_and_due_renewal() {
    let mut rig = AuthorityRig::start("service-real-r4").await;
    let prepared = rig.rig.prepare(RemoteBaseGeneration::Empty, "a", 1).await;
    let attempt = rig.rig.attempt(
        rig.rig.pointer().revision().get(),
        RemoteBaseGeneration::Empty,
        &prepared,
        0xa1,
        1,
    );
    let original_intent = PublicationIntent::new(attempt.clone(), owner(1)).unwrap();
    let (arrived, release) = rig.rig.store.arm_pre_cas();
    let leaf = rig.der_one.clone();
    let first_header = header(CAP_PUBLISH_GENERATION_V1, 0x31);
    let second_header = header(CAP_PUBLISH_GENERATION_V1, 0x32);
    let due_header = header(CAP_PUBLISH_GENERATION_V1, 0x33);
    let (first, ()) = tokio::join!(
        rig.service
            .publish_generation(Some(&leaf), &first_header, None, attempt.clone()),
        async {
            arrived.await.expect("pre-CAS barrier");
            let second = rig
                .service
                .publish_generation(Some(&leaf), &second_header, None, attempt.clone())
                .await
                .expect_err("exclusive turn busy");
            assert_eq!(second.code(), crate::service::ErrorCode::ResourceExhausted);
            assert!(matches!(
                rig.service.renew().await,
                RenewalOutcome::Deferred
            ));
            let refused = rig
                .service
                .publish_generation(Some(&leaf), &due_header, None, attempt.clone())
                .await
                .expect_err("renewal due");
            assert_eq!(refused.code(), crate::service::ErrorCode::Unavailable);
            release.send(()).expect("release gated publication stage");
        }
    );
    let outcome = first.expect("first publication");
    assert!(matches!(
        outcome.result(),
        PublicationCallResult::Completed(ReconcileOutcome::CommittedCurrent)
    ));
    assert_eq!(
        rig.rig.store.counts().1,
        1,
        "the original publication submits one pointer CAS"
    );
    assert_eq!(rig.service.stats().publish_dispatched(), 1);
    assert_eq!(rig.service.stats().gate_busy(), 1);
    assert_eq!(rig.service.stats().renewal_refusals(), 1);
    let committed_pointer = root_object(&rig.rig, &rig.rig.pointer_path());
    assert_eq!(committed_pointer.0, 200, "committed QPUB is present");
    assert!(
        committed_pointer.2.is_some(),
        "committed QPUB exposes an ETag"
    );
    let candidate_manifest = rig.rig.manifest_bytes(prepared.candidate());
    rig.rig.store.reset();

    let renewal = rig.service.renew().await;
    let renewal_elapsed = rig.proof_established.elapsed();
    let renewal_leader = {
        let image = rig.rig.etcd_image().await;
        match image.get(&crate::control::leader_key()) {
            Some(record) => format!(
                "present(lease={},version={},mod_revision={})",
                record.lease, record.version, record.mod_revision
            ),
            None => "absent".to_owned(),
        }
    };
    match renewal {
        RenewalOutcome::Renewed(
            CoordinatorTick::Acquired { .. }
            | CoordinatorTick::Stable { .. }
            | CoordinatorTick::Changed { .. },
        ) => {}
        RenewalOutcome::Failed(ControlError::LeaseLost) => {
            let live_proof = {
                let coordinator = rig.service.coordinator_for_test().lock().await;
                coordinator.has_live_session()
            };
            assert!(
                !live_proof,
                "LeaseLost renewal must leave no live local proof; elapsed={renewal_elapsed:?}; leader={renewal_leader}"
            );
            let dispatch_before = rig.service.stats().publish_dispatched();
            let refusals_before = rig.service.stats().renewal_refusals();
            let fresh_attempt = PublishAttempt::new(
                rig.rig.shard(),
                attempt.recovery_generation(),
                attempt.grant_id(),
                revision(rig.rig.pointer().revision().get()),
                attempt.base().clone(),
                prepared.candidate().clone(),
                publication(0xa2),
            )
            .unwrap();
            let refused = rig
                .service
                .publish_generation(
                    Some(&leaf),
                    &header(CAP_PUBLISH_GENERATION_V1, 0x34),
                    None,
                    fresh_attempt,
                )
                .await
                .expect_err("LeaseLost leaves renewal due and admission closed");
            assert_eq!(
                refused.code(),
                crate::service::ErrorCode::Unavailable,
                "LeaseLost admission refusal is Unavailable; elapsed={renewal_elapsed:?}; leader={renewal_leader}"
            );
            assert_eq!(
                rig.service.stats().publish_dispatched(),
                dispatch_before,
                "LeaseLost refusal reaches no D04 dispatch; elapsed={renewal_elapsed:?}; leader={renewal_leader}"
            );
            assert_eq!(
                rig.service.stats().renewal_refusals(),
                refusals_before + 1,
                "LeaseLost refusal comes from the retained renewal-due gate; elapsed={renewal_elapsed:?}; leader={renewal_leader}"
            );
            assert_eq!(
                rig.rig.store.counts(),
                (0, 0, 0),
                "LeaseLost refusal changes no publication object; elapsed={renewal_elapsed:?}; leader={renewal_leader}"
            );
            assert_eq!(
                rig.rig.store.puts(),
                0,
                "LeaseLost refusal submits no immutable PUT; elapsed={renewal_elapsed:?}; leader={renewal_leader}"
            );
            assert_eq!(
                root_object(&rig.rig, &rig.rig.pointer_path()),
                committed_pointer,
                "LeaseLost refusal leaves QPUB bytes and ETag unchanged"
            );
            assert_eq!(
                rig.rig.manifest_bytes(prepared.candidate()),
                candidate_manifest,
                "LeaseLost refusal leaves the candidate manifest unchanged"
            );

            // Remove any residual old leader lease, then allow at most one
            // LeaseLost turn to discard an expired retained local session.
            revoke_leader(&mut rig.rig.cluster).await;
            let mut reacquired = rig.service.renew().await;
            if matches!(&reacquired, RenewalOutcome::Failed(ControlError::LeaseLost)) {
                reacquired = rig.service.renew().await;
            }
            assert!(
                matches!(
                    &reacquired,
                    RenewalOutcome::Renewed(CoordinatorTick::Acquired { .. })
                ),
                "expected Acquired renewal after lease revocation, got {reacquired:?}; elapsed={renewal_elapsed:?}; leader={renewal_leader}"
            );
        }
        other => panic!(
            "R4 first free renewal must renew or report LeaseLost, got {other:?}; elapsed={renewal_elapsed:?}; leader={renewal_leader}"
        ),
    }

    // One exact read-only reconciliation is the positive admission control in
    // either successful branch and performs no publication work.
    let reconciled = rig
        .reconcile(original_intent, 0x35)
        .await
        .expect("positive admission reconciliation");
    assert!(
        matches!(
            reconciled.result(),
            PublicationCallResult::Completed(ReconcileOutcome::CommittedCurrent)
        ),
        "outcome: {reconciled:?}"
    );
    assert_eq!(rig.service.stats().reconcile_dispatched(), 1);
    assert_eq!(
        rig.service.stats().publish_dispatched(),
        1,
        "reconciliation performs no extra publication dispatch"
    );
    assert_eq!(
        rig.rig.store.counts(),
        (0, 0, 0),
        "reconciliation performs no extra pointer CAS or object creation"
    );
    assert_eq!(
        rig.rig.store.puts(),
        0,
        "reconciliation performs no extra immutable PUT"
    );
    assert_eq!(
        root_object(&rig.rig, &rig.rig.pointer_path()),
        committed_pointer,
        "reconciliation leaves QPUB bytes and ETag unchanged"
    );
    assert_eq!(
        rig.rig.manifest_bytes(prepared.candidate()),
        candidate_manifest,
        "reconciliation leaves the candidate manifest unchanged"
    );
    let reader = rig.rig.open_reader(prepared.candidate()).await;
    assert_match_all(&rig.rig, &reader, &["a"]);
    drop(reader);
    assert_eq!(rig.service.active_work(), 0);
    rig.rig.finish().await;
}

fn safe_etcd_key_class(key: &[u8]) -> String {
    if key == b"/quervant/v1/control/term" {
        return "control/term".to_owned();
    }
    if key == b"/quervant/v1/control/state" {
        return "control/state".to_owned();
    }
    if key == b"/quervant/v1/control/leader" {
        return "control/leader".to_owned();
    }
    if let Some(rest) = key.strip_prefix(b"/quervant/v1/control/nodes/") {
        if rest.ends_with(b"/live") {
            return "control/live".to_owned();
        }
        if rest.ends_with(b"/epoch") {
            return "control/epoch".to_owned();
        }
    }
    if key == b"/quervant/v1/catalog/meta" {
        return "catalog/meta".to_owned();
    }
    for (prefix, class) in [
        (b"/quervant/v1/catalog/indexes/".as_slice(), "catalog/index"),
        (b"/quervant/v1/catalog/names/".as_slice(), "catalog/name"),
        (
            b"/quervant/v1/catalog/schemas/".as_slice(),
            "catalog/schema",
        ),
        (b"/quervant/v1/catalog/ops/".as_slice(), "catalog/op"),
        (
            b"/quervant/v1/catalog/provisioning/".as_slice(),
            "catalog/provisioning",
        ),
        (
            b"/quervant/v1/publication/grants/".as_slice(),
            "publication/grant",
        ),
        (
            b"/quervant/v1/publication/recovery/".as_slice(),
            "publication/recovery",
        ),
    ] {
        if key.starts_with(prefix) {
            return class.to_owned();
        }
    }
    if let Some(rest) = key.strip_prefix(b"/quervant/v1/enrollment/") {
        if rest.ends_with(b"/count") {
            return "enrollment/count".to_owned();
        }
        if rest
            .windows(b"/principal/".len())
            .any(|w| w == b"/principal/")
        {
            return "enrollment/principal".to_owned();
        }
        if rest.windows(b"/leaf/".len()).any(|w| w == b"/leaf/") {
            return "enrollment/leaf".to_owned();
        }
        if rest.windows(b"/node/".len()).any(|w| w == b"/node/") {
            return "enrollment/node".to_owned();
        }
        if rest.windows(b"/revoked/".len()).any(|w| w == b"/revoked/") {
            return "enrollment/denial".to_owned();
        }
        return "enrollment/other".to_owned();
    }
    if key.starts_with(b"/quervant/v1/control/") {
        return "control/other".to_owned();
    }
    if key.starts_with(b"/quervant/v1/catalog/") {
        return "catalog/other".to_owned();
    }
    if key.starts_with(b"/quervant/v1/publication/") {
        return "publication/other".to_owned();
    }
    "other".to_owned()
}

fn raw_change_kind(before: Option<&RawRecord>, after: Option<&RawRecord>) -> String {
    match (before, after) {
        (Some(_), None) => "deleted".to_owned(),
        (None, Some(_)) => "added".to_owned(),
        (Some(before), Some(after)) => {
            let mut fields = Vec::new();
            if before.value != after.value {
                fields.push("value");
            }
            if before.create_revision != after.create_revision {
                fields.push("create_revision");
            }
            if before.mod_revision != after.mod_revision {
                fields.push("mod_revision");
            }
            if before.version != after.version {
                fields.push("version");
            }
            if before.lease != after.lease {
                fields.push("lease");
            }
            if fields.is_empty() {
                "modified".to_owned()
            } else {
                format!("modified[{}]", fields.join(","))
            }
        }
        (None, None) => "none".to_owned(),
    }
}

async fn safe_etcd_delta(
    cluster: &mut ClusterFixture,
    before: &BTreeMap<Vec<u8>, RawRecord>,
    after: &BTreeMap<Vec<u8>, RawRecord>,
) -> String {
    let mut keys: Vec<&Vec<u8>> = Vec::new();
    for key in before.keys().chain(after.keys()) {
        if !keys.contains(&key) {
            keys.push(key);
        }
    }
    let mut lease_status: BTreeMap<i64, String> = BTreeMap::new();
    let mut changes = Vec::new();
    let mut omitted = 0usize;
    for key in keys {
        let before_record = before.get(key);
        let after_record = after.get(key);
        if before_record == after_record {
            continue;
        }
        if changes.len() >= 32 {
            omitted += 1;
            continue;
        }
        let before_lease = before_record.map_or(0, |record| record.lease);
        let after_lease = after_record.map_or(0, |record| record.lease);
        for lease in [before_lease, after_lease] {
            if lease <= 0 || lease_status.contains_key(&lease) {
                continue;
            }
            let status = match cluster.root().lease_time_to_live(lease).await {
                Ok(ttl) if ttl > 0 => format!("live(ttl={ttl})"),
                Ok(ttl) => format!("expired_or_absent(ttl={ttl})"),
                Err(code) => format!("query_error({})", code as i32),
            };
            lease_status.insert(lease, status);
        }
        let status = |lease: i64| {
            if lease <= 0 {
                "unleased".to_owned()
            } else {
                lease_status
                    .get(&lease)
                    .cloned()
                    .unwrap_or_else(|| "unknown".to_owned())
            }
        };
        changes.push(format!(
            "class={} kind={} before_mod_rev={} after_mod_rev={} before_version={} after_version={} before_lease={} after_lease={} before_lease_status={} after_lease_status={}",
            safe_etcd_key_class(key),
            raw_change_kind(before_record, after_record),
            before_record.map_or(0, |record| record.mod_revision),
            after_record.map_or(0, |record| record.mod_revision),
            before_record.map_or(0, |record| record.version),
            after_record.map_or(0, |record| record.version),
            before_lease,
            after_lease,
            status(before_lease),
            status(after_lease),
        ));
    }
    if omitted > 0 {
        changes.push(format!("omitted={omitted}"));
    }
    if changes.is_empty() {
        "none".to_owned()
    } else {
        changes.join("; ")
    }
}

fn raw_mutation_summary(
    before: &BTreeMap<Vec<u8>, RawRecord>,
    after: &BTreeMap<Vec<u8>, RawRecord>,
) -> String {
    let mut keys: Vec<&Vec<u8>> = Vec::new();
    for key in before.keys().chain(after.keys()) {
        if !keys.contains(&key) {
            keys.push(key);
        }
    }
    let mut changes = Vec::new();
    for key in keys {
        let before_record = before.get(key);
        let after_record = after.get(key);
        if before_record == after_record {
            continue;
        }
        if changes.len() >= 32 {
            changes.push("omitted=additional_changes".to_owned());
            break;
        }
        changes.push(format!(
            "class={} kind={} before_mod_rev={} after_mod_rev={} before_lease={} after_lease={}",
            safe_etcd_key_class(key),
            raw_change_kind(before_record, after_record),
            before_record.map_or(0, |record| record.mod_revision),
            after_record.map_or(0, |record| record.mod_revision),
            before_record.map_or(0, |record| record.lease),
            after_record.map_or(0, |record| record.lease),
        ));
    }
    changes.join("; ")
}

/// Compare two raw etcd record images for the refused-publication no-effect
/// interval. The only permitted difference is disappearance of the exact
/// observed lease-bound live record when its positive lease is independently
/// confirmed expired or revoked. Every other key and every RawRecord field
/// must remain byte-for-byte identical.
fn compare_raw_snapshots_allowing_live_expiry(
    before: &BTreeMap<Vec<u8>, RawRecord>,
    after: &BTreeMap<Vec<u8>, RawRecord>,
    target_key: &[u8],
    lease_confirmed_expired: bool,
) -> Result<(), String> {
    let mut changed_keys: Vec<&Vec<u8>> = Vec::new();
    for key in before.keys().chain(after.keys()) {
        if !changed_keys.contains(&key) && before.get(key) != after.get(key) {
            changed_keys.push(key);
        }
    }
    if changed_keys.is_empty() {
        return Ok(());
    }
    if changed_keys.len() == 1 && changed_keys[0].as_slice() == target_key {
        let Some(before_record) = before.get(target_key) else {
            return Err(format!(
                "raw_live_expiry target_added summary={}",
                raw_mutation_summary(before, after)
            ));
        };
        if before_record.lease <= 0 {
            return Err(format!(
                "raw_live_expiry target_not_lease_bound summary={}",
                raw_mutation_summary(before, after)
            ));
        }
        if let Some(after_record) = after.get(target_key) {
            return Err(format!(
                "raw_live_expiry target_changed kind={} summary={}",
                raw_change_kind(Some(before_record), Some(after_record)),
                raw_mutation_summary(before, after)
            ));
        }
        if !lease_confirmed_expired {
            return Err(format!(
                "raw_live_expiry target_deleted_without_confirmed_expiry lease={} summary={}",
                before_record.lease,
                raw_mutation_summary(before, after)
            ));
        }
        return Ok(());
    }
    Err(format!(
        "raw_live_expiry unexpected_raw_mutation summary={}",
        raw_mutation_summary(before, after)
    ))
}

async fn assert_refused_publication_etcd_unchanged(
    cluster: &mut ClusterFixture,
    before: &BTreeMap<Vec<u8>, RawRecord>,
    after: &BTreeMap<Vec<u8>, RawRecord>,
    target_key: &[u8],
) -> Result<(), String> {
    if before == after {
        return Ok(());
    }
    let mut lease_confirmed_expired = false;
    let mut lease_status = "unchecked".to_owned();
    let only_target_deleted = before
        .get(target_key)
        .is_some_and(|record| record.lease > 0)
        && !after.contains_key(target_key)
        && before
            .keys()
            .chain(after.keys())
            .all(|key| key.as_slice() == target_key || before.get(key) == after.get(key));
    if only_target_deleted {
        let lease = before.get(target_key).expect("checked target record").lease;
        match cluster.root().lease_time_to_live(lease).await {
            Ok(ttl) if ttl <= 0 => {
                lease_confirmed_expired = true;
                lease_status = format!("expired_or_absent(ttl={ttl})");
            }
            Ok(ttl) => {
                lease_status = format!("live(ttl={ttl})");
            }
            Err(code) => {
                lease_status = format!("query_error({})", code as i32);
            }
        }
    }
    match compare_raw_snapshots_allowing_live_expiry(
        before,
        after,
        target_key,
        lease_confirmed_expired,
    ) {
        Ok(()) => Ok(()),
        Err(reason) => {
            let delta = safe_etcd_delta(cluster, before, after).await;
            Err(format!(
                "{reason}; lease_status={lease_status}; delta={delta}"
            ))
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires owned three-member etcd and pinned RustFS; run tests/distributed/run-publication.sh"]
async fn publication_service_real_r5_failed_renewal_reconciles_historical_before_reacquisition() {
    let mut rig = AuthorityRig::start("service-real-r5").await;
    let shard = rig.rig.shard();

    // Commit and independently read generation one.
    rig.rig.store.reset();
    let (attempt_one, prepared_one) = rig.commit_generation_one("a").await;
    assert_eq!(
        rig.rig.store.counts().1,
        1,
        "generation one submits exactly one CAS"
    );
    let intent_one = PublicationIntent::new(attempt_one.clone(), owner(1)).unwrap();
    let qint_one = oracle_intent_bytes(&intent_one);
    let (status, qint_one_body, qint_one_etag) =
        root_object(&rig.rig, &rig.rig.intent_path(&intent_one));
    assert_eq!(status, 200, "generation one QINT exists");
    assert_eq!(qint_one_body, qint_one, "exact independent QINT bytes");
    assert!(qint_one_etag.is_some());
    let manifest_one = rig.rig.manifest_bytes(prepared_one.candidate());
    let expected_first = committed_owner_qpub(
        shard,
        3,
        1,
        1,
        1,
        1,
        &manifest_one,
        *intent_one.publication_id().as_bytes(),
        &qint_one,
    );
    let (status, first_pointer, first_etag) = root_object(&rig.rig, &rig.rig.pointer_path());
    assert_eq!(status, 200);
    assert_eq!(
        first_pointer, expected_first,
        "exact independent QPUB bytes"
    );
    assert!(first_etag.is_some());
    let reader_one = rig.rig.open_reader(prepared_one.candidate()).await;
    assert_match_all(&rig.rig, &reader_one, &["a"]);

    // Install and publish the successor while retaining the unrevoked original
    // incarnation binding.
    let installed = rig.takeover_to_incarnation_two().await;
    assert_eq!(installed.owner(), owner_at(1, 2, 2));
    rig.rig.store.reset();
    let der_two = rig.der_two.clone();
    let (attempt_two, prepared_two) = rig
        .commit_generation_two(&der_two, &prepared_one, "b", 2)
        .await;
    assert_eq!(
        rig.rig.store.counts().1,
        1,
        "generation two submits exactly one CAS"
    );
    let intent_two = PublicationIntent::new(attempt_two.clone(), owner_at(1, 2, 2)).unwrap();
    let qint_two = oracle_intent_bytes(&intent_two);
    let (status, qint_two_body, qint_two_etag) =
        root_object(&rig.rig, &rig.rig.intent_path(&intent_two));
    assert_eq!(status, 200, "generation two QINT exists");
    assert_eq!(qint_two_body, qint_two, "exact independent QINT bytes");
    assert!(qint_two_etag.is_some());
    let manifest_two = rig.rig.manifest_bytes(prepared_two.candidate());
    let expected_second = committed_owner_qpub(
        shard,
        5,
        2,
        1,
        2,
        2,
        &manifest_two,
        *intent_two.publication_id().as_bytes(),
        &qint_two,
    );
    let (status, second_pointer, second_etag) = root_object(&rig.rig, &rig.rig.pointer_path());
    assert_eq!(status, 200);
    assert_eq!(
        second_pointer, expected_second,
        "exact successor QPUB bytes"
    );
    assert!(second_etag.is_some());
    assert_ne!(first_pointer, second_pointer, "the successor advanced QPUB");
    assert_ne!(first_etag, second_etag, "the successor changed the ETag");
    let history = PublicationHistory::new(shard, intent_one.committed().unwrap()).unwrap();
    let qhis_one = oracle_history_bytes(&history);
    let (status, qhis_one_body, qhis_one_etag) = root_object(&rig.rig, &rig.rig.history_path(1));
    assert_eq!(status, 200, "generation one QHIS was preserved");
    assert_eq!(qhis_one_body, qhis_one, "exact independent QHIS bytes");
    assert!(qhis_one_etag.is_some());
    let reader_two = rig.rig.open_reader(prepared_two.candidate()).await;
    assert_match_all(&rig.rig, &reader_two, &["a", "b"]);

    let old_binding =
        crate::enrollment::node_key(cid().as_bytes(), node(1), Incarnation::new(1).unwrap());
    let old_denial =
        crate::enrollment::denial_key(cid().as_bytes(), node(1), Incarnation::new(1).unwrap());
    let binding_image = rig.rig.etcd_image().await;
    assert!(
        binding_image.contains_key(&old_binding),
        "the original binding remains durable and unrevoked"
    );
    assert!(
        !binding_image.contains_key(&old_denial),
        "no denial exists for the original incarnation"
    );

    // Establish a fresh live local proof through one bounded controlled turn.
    match rig.service.renew().await {
        RenewalOutcome::Renewed(
            CoordinatorTick::Acquired { .. }
            | CoordinatorTick::Stable { .. }
            | CoordinatorTick::Changed { .. },
        ) => {}
        RenewalOutcome::Failed(ControlError::LeaseLost) => {
            revoke_leader(&mut rig.rig.cluster).await;
            let reacquired = rig.service.renew().await;
            assert!(
                matches!(
                    &reacquired,
                    RenewalOutcome::Renewed(CoordinatorTick::Acquired { .. })
                ),
                "bounded fresh proof reacquisition failed: {reacquired:?}"
            );
        }
        other => panic!("unexpected fresh proof turn: {other:?}"),
    }
    assert_eq!(
        rig.service.stats().renewals(),
        1,
        "fresh live proof is counted once"
    );
    let live = {
        let coordinator = rig.service.coordinator_for_test().lock().await;
        coordinator.has_live_session()
    };
    assert!(live, "fresh proof must be locally live");

    // The fixture-owned node membership lease has its own 15-second lifetime.
    // Keep it alive across the independent service wait and publication work so
    // the later positive current-publication control still has live membership.
    rig.renew_node_live_lease().await;

    // Revoke the owned leader lease, wait for the local validity bound to
    // expire, and require the exact completed typed LeaseLost failure.
    revoke_leader(&mut rig.rig.cluster).await;
    let expiry_deadline = tokio::time::Instant::now() + Duration::from_secs(20);
    loop {
        let live = {
            let coordinator = rig.service.coordinator_for_test().lock().await;
            coordinator.has_live_session()
        };
        if !live {
            break;
        }
        assert!(
            tokio::time::Instant::now() < expiry_deadline,
            "bounded local proof expiry"
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    rig.renew_node_live_lease().await;
    let renewals_before_failure = rig.service.stats().renewals();
    let renewal = rig.service.renew().await;
    assert!(
        matches!(&renewal, RenewalOutcome::Failed(ControlError::LeaseLost)),
        "expected exact completed Failed(LeaseLost), got {renewal:?}"
    );
    assert_eq!(
        rig.service.stats().renewals(),
        renewals_before_failure,
        "failed renewal is not counted as established"
    );

    // Reconcile the original QINT BEFORE any reacquisition. The exact outcome
    // is historical, read-only, and leaves every authoritative root object
    // byte-for-byte identical without any immutable PUT or pointer CAS.
    let pointer_before = root_object(&rig.rig, &rig.rig.pointer_path());
    let qint_one_before = root_object(&rig.rig, &rig.rig.intent_path(&intent_one));
    let qint_two_before = root_object(&rig.rig, &rig.rig.intent_path(&intent_two));
    let qhis_one_before = root_object(&rig.rig, &rig.rig.history_path(1));
    let etcd_before = rig.rig.etcd_image().await;
    let reconcile_dispatched_before = rig.service.stats().reconcile_dispatched();
    let publish_dispatched_before = rig.service.stats().publish_dispatched();
    rig.rig.store.reset();
    let outcome = rig
        .reconcile(intent_one.clone(), 0x05)
        .await
        .expect("exact historical reconciliation after failed renewal");
    assert!(
        matches!(
            outcome.result(),
            PublicationCallResult::Completed(ReconcileOutcome::CommittedHistorical)
        ),
        "outcome: {outcome:?}"
    );
    assert_eq!(
        rig.service.stats().reconcile_dispatched(),
        reconcile_dispatched_before + 1,
        "one new read-only D04 reconciliation dispatch"
    );
    assert_eq!(
        rig.service.stats().publish_dispatched(),
        publish_dispatched_before,
        "reconciliation performs no publication dispatch"
    );
    assert_eq!(
        rig.rig.store.counts(),
        (0, 0, 0),
        "reconciliation creates no object and submits no pointer CAS"
    );
    assert_eq!(
        rig.rig.store.puts(),
        0,
        "reconciliation submits no immutable PUT"
    );
    assert_eq!(
        root_object(&rig.rig, &rig.rig.pointer_path()),
        pointer_before,
        "QPUB bytes and ETag are unchanged"
    );
    assert_eq!(
        root_object(&rig.rig, &rig.rig.intent_path(&intent_one)),
        qint_one_before,
        "generation-one QINT bytes and ETag are unchanged"
    );
    assert_eq!(
        root_object(&rig.rig, &rig.rig.intent_path(&intent_two)),
        qint_two_before,
        "generation-two QINT bytes and ETag are unchanged"
    );
    assert_eq!(
        root_object(&rig.rig, &rig.rig.history_path(1)),
        qhis_one_before,
        "generation-one QHIS bytes and ETag are unchanged"
    );
    let etcd_after_reconcile = rig.rig.etcd_image().await;
    if etcd_after_reconcile != etcd_before {
        let delta =
            safe_etcd_delta(&mut rig.rig.cluster, &etcd_before, &etcd_after_reconcile).await;
        panic!("historical reconciliation writes no etcd state: delta={delta}");
    }
    assert_match_all(&rig.rig, &reader_one, &["a"]);
    assert_match_all(&rig.rig, &reader_two, &["a", "b"]);

    // A new publication under the current owner must still fail before any D04
    // dispatch, immutable write or pointer CAS while renewal is not fresh.
    let committed = rig.rig.pointer().committed().expect("committed");
    let base_generation =
        RemoteGeneration::new(committed.generation().get(), committed.manifest()).unwrap();
    let base = RemoteBaseGeneration::Committed(base_generation);
    let prepared_three = rig.rig.prepare(base.clone(), "c", 3).await;
    let attempt_three = PublishAttempt::new(
        shard,
        recovery(1),
        GrantId::from_parts(recovery(1), epoch(2)),
        revision(rig.rig.pointer().revision().get()),
        base,
        prepared_three.candidate().clone(),
        publication(0xc3),
    )
    .unwrap();
    // The refused-publication interval is bracketed by a fresh, adjacent raw
    // snapshot after candidate preparation. Only independently confirmed expiry
    // of the already observed lease-bound live record may change this baseline.
    let refused_etcd_before = rig.rig.etcd_image().await;
    rig.rig.store.reset();
    let refused = rig
        .publish(
            &der_two,
            attempt_three.clone(),
            CAP_PUBLISH_GENERATION_V1,
            0x06,
        )
        .await
        .expect_err("failed renewal keeps publication fenced");
    assert_eq!(refused.code(), crate::service::ErrorCode::Unavailable);
    assert_eq!(
        rig.service.stats().publish_dispatched(),
        publish_dispatched_before,
        "refused publication reaches no D04 dispatch"
    );
    assert_eq!(
        rig.rig.store.counts(),
        (0, 0, 0),
        "refused publication creates nothing and submits no pointer CAS"
    );
    assert_eq!(
        rig.rig.store.puts(),
        0,
        "refused publication submits no immutable PUT"
    );
    assert_eq!(
        root_object(&rig.rig, &rig.rig.pointer_path()),
        pointer_before,
        "refused publication leaves QPUB bytes and ETag unchanged"
    );
    assert_eq!(
        root_object(&rig.rig, &rig.rig.intent_path(&intent_one)),
        qint_one_before,
        "refused publication leaves generation-one QINT unchanged"
    );
    assert_eq!(
        root_object(&rig.rig, &rig.rig.intent_path(&intent_two)),
        qint_two_before,
        "refused publication leaves generation-two QINT unchanged"
    );
    assert_eq!(
        root_object(&rig.rig, &rig.rig.history_path(1)),
        qhis_one_before,
        "refused publication leaves generation-one QHIS unchanged"
    );
    let refused_etcd_after = rig.rig.etcd_image().await;
    assert_refused_publication_etcd_unchanged(
        &mut rig.rig.cluster,
        &refused_etcd_before,
        &refused_etcd_after,
        &crate::control::live_key(node(1)),
    )
    .await
    .unwrap_or_else(|error| panic!("refused publication writes no etcd state: {error}"));

    // Bounded owned-lease reacquisition is the positive control restoring
    // normal current publication admission exactly once.
    revoke_leader(&mut rig.rig.cluster).await;
    let mut reacquired = rig.service.renew().await;
    if matches!(&reacquired, RenewalOutcome::Failed(ControlError::LeaseLost)) {
        reacquired = rig.service.renew().await;
    }
    assert!(
        matches!(
            &reacquired,
            RenewalOutcome::Renewed(CoordinatorTick::Acquired { .. })
        ),
        "expected bounded Acquired reacquisition, got {reacquired:?}"
    );
    assert_eq!(
        rig.service.stats().renewals(),
        renewals_before_failure + 1,
        "successful reacquisition is counted once"
    );
    rig.rig.store.reset();
    let outcome = rig
        .publish(
            &der_two,
            attempt_three.clone(),
            CAP_PUBLISH_GENERATION_V1,
            0x07,
        )
        .await
        .expect("positive publication control after fresh Acquired proof");
    assert!(
        matches!(
            outcome.result(),
            PublicationCallResult::Completed(ReconcileOutcome::CommittedCurrent)
        ),
        "outcome: {outcome:?}"
    );
    assert_eq!(
        rig.service.stats().publish_dispatched(),
        publish_dispatched_before + 1
    );
    assert_eq!(
        rig.rig.store.counts().1,
        1,
        "positive control submits exactly one pointer CAS"
    );
    assert_eq!(
        rig.rig
            .pointer()
            .committed()
            .expect("committed generation")
            .publication_id(),
        attempt_three.publication_id()
    );
    assert_eq!(rig.service.active_work(), 0);
    rig.rig.finish().await;
}

#[cfg(test)]
mod r5_raw_snapshot_tests {
    use super::super::cluster_fixture::RawSnapshot;
    use super::*;

    type RecordMutation = fn(&mut BTreeMap<Vec<u8>, RawRecord>);

    fn test_live_key() -> Vec<u8> {
        crate::control::live_key(node(1))
    }

    fn record(
        key: Vec<u8>,
        value: &[u8],
        create_revision: i64,
        mod_revision: i64,
        version: i64,
        lease: i64,
    ) -> RawRecord {
        RawRecord {
            key,
            value: value.to_vec(),
            create_revision,
            mod_revision,
            version,
            lease,
        }
    }

    fn base_records() -> BTreeMap<Vec<u8>, RawRecord> {
        let mut records = BTreeMap::new();
        for item in [
            record(b"/quervant/v1/control/state".to_vec(), b"state", 1, 2, 1, 0),
            record(
                b"/quervant/v1/control/leader".to_vec(),
                b"leader",
                2,
                3,
                1,
                7,
            ),
            record(test_live_key(), b"live-record", 10, 20, 1, 42),
            record(
                b"/quervant/v1/publication/grants/1/00000000".to_vec(),
                b"allocation",
                20,
                21,
                1,
                0,
            ),
            record(
                b"/quervant/v1/publication/recovery/1/00000000".to_vec(),
                b"recovery",
                21,
                22,
                1,
                0,
            ),
            record(
                b"/quervant/v1/enrollment/21212121212121212121212121212121/count".to_vec(),
                b"enrollment",
                22,
                23,
                1,
                0,
            ),
        ] {
            records.insert(item.key.clone(), item);
        }
        records
    }

    fn snapshot(records: BTreeMap<Vec<u8>, RawRecord>) -> RawSnapshot {
        RawSnapshot {
            revision: 100,
            native_id: 9,
            records,
        }
    }

    fn old_full_image_accepts(before: &RawSnapshot, after: &RawSnapshot) -> bool {
        before.records == after.records
    }

    #[test]
    fn r5_raw_snapshot_allows_only_confirmed_leased_live_expiry() {
        let original = snapshot(base_records());
        let live_key = test_live_key();

        // Positive control: identical images pass with or without expiry note.
        assert!(
            compare_raw_snapshots_allowing_live_expiry(
                &original.records,
                &original.records,
                &live_key,
                false
            )
            .is_ok()
        );
        assert!(
            compare_raw_snapshots_allowing_live_expiry(
                &original.records,
                &original.records,
                &live_key,
                true
            )
            .is_ok()
        );
        assert!(old_full_image_accepts(&original, &original));

        // Positive control: exact observed live-key deletion with confirmed expiry.
        let mut expired = original.clone();
        expired.records.remove(&live_key);
        assert_eq!(
            compare_raw_snapshots_allowing_live_expiry(
                &original.records,
                &expired.records,
                &live_key,
                true
            ),
            Ok(())
        );
        // Disposable old-oracle control: full-image equality rejects the exact
        // lease deletion that the repaired comparator accepts.
        assert!(!old_full_image_accepts(&original, &expired));

        // Negative control: deletion without confirmed expiry is rejected.
        let without_expiry = compare_raw_snapshots_allowing_live_expiry(
            &original.records,
            &expired.records,
            &live_key,
            false,
        )
        .expect_err("deletion without expiry must fail");
        assert!(without_expiry.contains("target_deleted_without_confirmed_expiry"));

        // Negative controls: exact live record value/mod revision/replacement changes.
        let mutators: [RecordMutation; 3] = [
            |records| {
                records.get_mut(&test_live_key()).unwrap().value = b"changed".to_vec();
            },
            |records| {
                records.get_mut(&test_live_key()).unwrap().mod_revision = 21;
            },
            |records| {
                let live = records.get_mut(&test_live_key()).unwrap();
                live.lease = 43;
                live.version = 2;
            },
        ];
        for mutate in mutators {
            let mut changed = original.clone();
            mutate(&mut changed.records);
            let error = compare_raw_snapshots_allowing_live_expiry(
                &original.records,
                &changed.records,
                &live_key,
                true,
            )
            .expect_err("changed live record must fail");
            assert!(error.contains("target_changed"), "{error}");
            assert!(!old_full_image_accepts(&original, &changed));
        }

        // Negative control: additional key mutation alongside allowed deletion.
        for extra_key in [
            b"/quervant/v1/control/state".to_vec(),
            b"/quervant/v1/publication/grants/1/00000000".to_vec(),
            b"/quervant/v1/enrollment/21212121212121212121212121212121/count".to_vec(),
        ] {
            let mut changed = expired.clone();
            changed.records.get_mut(&extra_key).unwrap().value = b"mutated".to_vec();
            changed.records.get_mut(&extra_key).unwrap().mod_revision += 1;
            let error = compare_raw_snapshots_allowing_live_expiry(
                &original.records,
                &changed.records,
                &live_key,
                true,
            )
            .expect_err("durable mutation alongside deletion must fail");
            assert!(error.contains("unexpected_raw_mutation"), "{error}");
            assert!(!old_full_image_accepts(&original, &changed));
        }

        // Negative control: an extra key alongside deletion must fail.
        let mut extra = expired.clone();
        extra.records.insert(
            b"/quervant/v1/control/term".to_vec(),
            record(b"/quervant/v1/control/term".to_vec(), b"term", 50, 51, 1, 0),
        );
        let error = compare_raw_snapshots_allowing_live_expiry(
            &original.records,
            &extra.records,
            &live_key,
            true,
        )
        .expect_err("extra key must fail");
        assert!(error.contains("unexpected_raw_mutation"), "{error}");
        assert!(!old_full_image_accepts(&original, &extra));

        // Negative control: durable record mutation without live deletion.
        let mut durable_only = original.clone();
        durable_only
            .records
            .get_mut(b"/quervant/v1/control/state".as_slice())
            .unwrap()
            .value = b"other".to_vec();
        let error = compare_raw_snapshots_allowing_live_expiry(
            &original.records,
            &durable_only.records,
            &live_key,
            true,
        )
        .expect_err("durable mutation must fail");
        assert!(error.contains("unexpected_raw_mutation"), "{error}");
        assert!(!old_full_image_accepts(&original, &durable_only));

        // Negative control: deleting a non-target durable key must fail.
        let mut other_deleted = original.clone();
        other_deleted
            .records
            .remove(b"/quervant/v1/control/state".as_slice());
        let error = compare_raw_snapshots_allowing_live_expiry(
            &original.records,
            &other_deleted.records,
            &live_key,
            true,
        )
        .expect_err("non-target deletion must fail");
        assert!(error.contains("unexpected_raw_mutation"), "{error}");

        // Negative control: unleased live key deletion is never permitted.
        let mut unleased = original.clone();
        unleased.records.get_mut(&live_key).unwrap().lease = 0;
        let mut unleased_deleted = unleased.clone();
        unleased_deleted.records.remove(&live_key);
        let error = compare_raw_snapshots_allowing_live_expiry(
            &unleased.records,
            &unleased_deleted.records,
            &live_key,
            true,
        )
        .expect_err("unleased deletion must fail");
        assert!(error.contains("target_not_lease_bound"), "{error}");

        // Already absent at the adjacent baseline: only full equality passes.
        let absent = snapshot({
            let mut records = original.records.clone();
            records.remove(&live_key);
            records
        });
        assert!(
            compare_raw_snapshots_allowing_live_expiry(
                &absent.records,
                &absent.records,
                &live_key,
                false
            )
            .is_ok()
        );
        let mut absent_changed = absent.clone();
        absent_changed
            .records
            .get_mut(b"/quervant/v1/control/state".as_slice())
            .unwrap()
            .value = b"changed".to_vec();
        let error = compare_raw_snapshots_allowing_live_expiry(
            &absent.records,
            &absent_changed.records,
            &live_key,
            true,
        )
        .expect_err("absent baseline mutation must fail");
        assert!(error.contains("unexpected_raw_mutation"), "{error}");
        let mut absent_readded = absent.clone();
        absent_readded.records.insert(
            live_key.clone(),
            original.records.get(&live_key).unwrap().clone(),
        );
        let error = compare_raw_snapshots_allowing_live_expiry(
            &absent.records,
            &absent_readded.records,
            &live_key,
            true,
        )
        .expect_err("re-added target must fail");
        assert!(error.contains("target_added"), "{error}");
    }
}
