//! D05-E real publication-authority application acceptance (R1–R4).
//!
//! Selected only by `tests/distributed/run-publication.sh`. These cases use the
//! owned authenticated three-member etcd cluster, runtime-generated D01 leaves,
//! the real D05-A enrollment roster and the scoped Authority `S3ObjectStore`
//! over the pinned RustFS fixture. Root credentials are used only for setup and
//! independent raw observations.

use super::*;
use crate::control::{ChangeOutcome, CoordinatorDriver, EtcdFactory};
use crate::enrollment::{EnrollmentEntry, EnrollmentRoster};
use crate::publication::PublicationIntent;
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

fn owner(epoch_value: u64) -> InstalledOwner {
    InstalledOwner::new(
        node(1),
        Incarnation::new(1).unwrap(),
        epoch(epoch_value),
        GrantId::from_parts(recovery(1), epoch(epoch_value)),
        recovery(1),
    )
    .unwrap()
}

struct AuthorityRig {
    rig: RealRig,
    service: PublicationService<EtcdFactory, GuardedStore<S3ObjectStore>>,
    der_one: Vec<u8>,
}

impl AuthorityRig {
    async fn start(label: &str) -> Self {
        let mut rig = real_rig(label).await;
        assert_eq!(
            rig.coord.resign().await.expect("resign setup coordinator"),
            ChangeOutcome::Changed
        );
        let fingerprint_one = rig.cluster.pki.nodes[0].fingerprint;
        let principal_one = principal_for(1);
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
        loop {
            assert!(tokio::time::Instant::now() < deadline, "service election");
            match driver.tick().await {
                Ok(CoordinatorTick::Acquired { .. }) => break,
                Ok(_)
                | Err(
                    ControlError::Conflict | ControlError::Unavailable | ControlError::Deadline,
                ) => {}
                Err(error) => panic!("unexpected election failure: {error:?}"),
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        let scope = AuthorityScope::new(cid(), rig.cluster.native(), rig.shard()).unwrap();
        let bindings = vec![
            PeerBinding::new(fingerprint_one, principal_one, ServiceRole::SearchNode).unwrap(),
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
        let _ = &roster;
        Self {
            rig,
            service,
            der_one,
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
        prepared_one: &PreparedGeneration,
        tag: &str,
    ) -> PreparedGeneration {
        let base = RemoteBaseGeneration::Committed(prepared_one.candidate().clone());
        let prepared = self.rig.prepare(base.clone(), tag, 2).await;
        let attempt = PublishAttempt::new(
            self.rig.shard(),
            recovery(1),
            GrantId::from_parts(recovery(1), epoch(1)),
            revision(self.rig.pointer().revision().get()),
            base,
            prepared.candidate().clone(),
            publication(0xb2),
        )
        .unwrap();
        let outcome = self
            .publish(&self.der_one, attempt, CAP_PUBLISH_GENERATION_V1, 0x02)
            .await
            .expect("generation two admitted");
        assert!(
            matches!(
                outcome.result(),
                PublicationCallResult::Completed(ReconcileOutcome::CommittedCurrent)
            ),
            "outcome: {outcome:?}"
        );
        prepared
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires owned three-member etcd and pinned RustFS; run tests/distributed/run-publication.sh"]
async fn publication_service_real_r1_publishes_and_historically_reconciles() {
    let mut rig = AuthorityRig::start("service-real-r1").await;
    let (attempt_one, prepared_one) = rig.commit_generation_one("a").await;
    let intent_one = PublicationIntent::new(attempt_one.clone(), owner(1)).unwrap();
    assert_eq!(
        rig.rig
            .fixture
            .root_get(&rig.rig.intent_path(&intent_one))
            .status,
        200,
        "the immutable intent exists under the supplied identity"
    );
    let first_pointer = rig.pointer_bytes();
    let first_etag = rig.pointer_etag();
    let reader = rig.rig.open_reader(prepared_one.candidate()).await;
    assert_match_all(&rig.rig, &reader, &["a"]);

    let prepared_two = rig.commit_generation_two(&prepared_one, "b").await;
    let second_pointer = rig.pointer_bytes();
    let second_etag = rig.pointer_etag();
    assert_ne!(first_pointer, second_pointer, "the successor advanced QPUB");
    assert_ne!(first_etag, second_etag, "the successor changed the ETag");
    assert_eq!(
        rig.rig.fixture.root_get(&rig.rig.history_path(1)).status,
        200,
        "generation one history was preserved"
    );
    let reader_two = rig.rig.open_reader(prepared_two.candidate()).await;
    assert_match_all(&rig.rig, &reader_two, &["a", "b"]);

    rig.expire_node_live().await;
    let etcd_before = rig.rig.etcd_image().await;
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
    assert_eq!(rig.pointer_bytes(), second_pointer);
    assert_eq!(rig.pointer_etag(), second_etag);
    assert_eq!(rig.rig.etcd_image().await, etcd_before);
    rig.rig.finish().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires owned three-member etcd and pinned RustFS; run tests/distributed/run-publication.sh"]
async fn publication_service_real_r2_refuses_before_any_dispatch_or_cas() {
    let mut rig = AuthorityRig::start("service-real-r2").await;
    let prepared = rig.rig.prepare(RemoteBaseGeneration::Empty, "a", 1).await;
    let attempt = rig.rig.attempt(
        rig.rig.pointer().revision().get(),
        RemoteBaseGeneration::Empty,
        &prepared,
        0xa1,
        1,
    );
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
    // once and publishes.
    let outcome = rig
        .publish(&rig.der_one, attempt, CAP_PUBLISH_GENERATION_V1, 0x14)
        .await
        .expect("valid publication");
    assert!(matches!(
        outcome.result(),
        PublicationCallResult::Completed(ReconcileOutcome::CommittedCurrent)
    ));
    assert_eq!(rig.service.stats().publish_dispatched(), 1);

    // A stale/foreign grant epoch reaches D04 and is refused with zero CAS
    // and an unchanged pointer.
    let base = RemoteBaseGeneration::Committed(prepared.candidate().clone());
    let prepared_two = rig.rig.prepare(base.clone(), "b", 2).await;
    let stale = PublishAttempt::new(
        rig.rig.shard(),
        recovery(1),
        GrantId::from_parts(recovery(1), epoch(99)),
        revision(rig.rig.pointer().revision().get()),
        base,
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
    assert_eq!(rig.rig.store.counts(), (0, 0, 0));
    assert_eq!(rig.pointer_bytes(), pointer_before);

    // Revocation is append-only: the same authenticated caller is refused
    // before dispatch and no provider write happens.
    {
        let mut coordinator = rig.service.coordinator_for_test().lock().await;
        coordinator
            .revoke_node(node(1), Incarnation::new(1).unwrap())
            .await
            .expect("revoke");
    }
    let pointer_before = rig.pointer_bytes();
    rig.rig.store.reset();
    let revoked_attempt = PublishAttempt::new(
        rig.rig.shard(),
        recovery(1),
        GrantId::from_parts(recovery(1), epoch(1)),
        revision(rig.rig.pointer().revision().get()),
        RemoteBaseGeneration::Committed(prepared.candidate().clone()),
        prepared_two.candidate().clone(),
        publication(0xb3),
    )
    .unwrap();
    let revoked = rig
        .publish(
            &rig.der_one,
            revoked_attempt,
            CAP_PUBLISH_GENERATION_V1,
            0x16,
        )
        .await
        .expect_err("revoked");
    assert_eq!(revoked.code(), crate::service::ErrorCode::Forbidden);
    assert_eq!(rig.rig.store.counts(), (0, 0, 0));
    assert_eq!(rig.pointer_bytes(), pointer_before);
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
    let prepared_two = rig.commit_generation_two(&prepared, "b").await;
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
    rig.put_object(&history_key, b"corrupt-history");
    rig.rig.store.reset();
    let corrupt = rig
        .reconcile(intent_one.clone(), 0x24)
        .await
        .expect("corrupt history");
    assert!(matches!(
        corrupt.result(),
        PublicationCallResult::Failed(PublishError::Metadata(_))
            | PublicationCallResult::Failed(PublishError::OutcomeUnknown)
    ));
    assert_eq!(rig.rig.store.counts(), (0, 0, 0));

    let reader = rig.rig.open_reader(prepared_two.candidate()).await;
    assert_match_all(&rig.rig, &reader, &["a", "b"]);
    rig.rig.finish().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires owned three-member etcd and pinned RustFS; run tests/distributed/run-publication.sh"]
async fn publication_service_real_r4_exclusive_turn_and_due_renewal() {
    let rig = AuthorityRig::start("service-real-r4").await;
    let prepared = rig.rig.prepare(RemoteBaseGeneration::Empty, "a", 1).await;
    let attempt = rig.rig.attempt(
        rig.rig.pointer().revision().get(),
        RemoteBaseGeneration::Empty,
        &prepared,
        0xa1,
        1,
    );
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
            let _ = release.send(());
        }
    );
    let outcome = first.expect("first publication");
    assert!(matches!(
        outcome.result(),
        PublicationCallResult::Completed(ReconcileOutcome::CommittedCurrent)
    ));
    assert_eq!(rig.service.stats().publish_dispatched(), 1);
    assert_eq!(rig.service.stats().gate_busy(), 1);
    assert_eq!(rig.service.stats().renewal_refusals(), 1);
    assert!(matches!(
        rig.service.renew().await,
        RenewalOutcome::Renewed(CoordinatorTick::Stable { .. })
            | RenewalOutcome::Renewed(CoordinatorTick::Changed { .. })
            | RenewalOutcome::Renewed(CoordinatorTick::Acquired { .. })
    ));
    assert_eq!(rig.service.active_work(), 0);
    rig.rig.finish().await;
}
