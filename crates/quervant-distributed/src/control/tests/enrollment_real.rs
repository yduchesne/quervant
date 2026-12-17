//! Real authenticated three-member etcd enrolment fault cases (D05-A F4).
//!
//! These cases live inside the crate so a test-only forwarding `Connector`
//! can wrap the production `EtcdFactory` and suppress exactly one real reply
//! after the real transaction applied. Root credentials are used only for
//! fixture setup and independent raw observations.

#![allow(dead_code)]
#![allow(clippy::duplicate_mod)]

#[path = "../../../tests/control/fixture.rs"]
mod cluster_fixture;
#[path = "../../../tests/control/pki.rs"]
mod pki;

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use cluster_fixture::{ClusterFixture, RawRecord};

use crate::catalog::kv::{Kv, KvFailure, RangeReply, RangeSpec, TxnReply, TxnSpec};
use crate::catalog::{ClusterId, EtcdCatalog, OperationId};
use crate::control::backend::{
    Connector, ControlBackend, ControlTxn, EnrollmentTxn, GrantTxn, LeaseReply, ProvisioningTxn,
    RecoveryTxn,
};
use crate::control::etcd::{EtcdControlBackend, EtcdFactory};
use crate::control::{
    Advertisement, ChangeOutcome, ControlError, ControlResult, Coordinator, CoordinatorId,
    CoordinatorTick, FailureDomain, Incarnation, NodeAgent, NodeCapacity, NodeId, NodeProfile,
    NodeTick, RoleMask, bootstrap_control,
};
use crate::enrollment::{EnrollmentEntry, EnrollmentRoster};
use crate::service::ServiceRole;

const CID_BYTES: [u8; 16] = [0x21; 16];

fn cid() -> ClusterId {
    ClusterId::from_bytes(CID_BYTES).unwrap()
}

fn node(value: u64) -> NodeId {
    NodeId::new(value).unwrap()
}

fn profile(id: u64) -> NodeProfile {
    NodeProfile::new(
        node(id),
        FailureDomain::new(id as u32).unwrap(),
        RoleMask::BOTH,
        NodeCapacity::new(2, 2, 1, 12, 16).unwrap(),
    )
    .unwrap()
}

fn advert() -> Advertisement {
    Advertisement::new(RoleMask::BOTH, 1, 0).unwrap()
}

fn principal_for(id: u64) -> String {
    format!("d03-node-{id:016x}")
}

fn roster(fixture: &ClusterFixture, ids: &[u64]) -> EnrollmentRoster {
    let entries = ids
        .iter()
        .map(|id| {
            EnrollmentEntry::new(
                principal_for(*id),
                fixture.pki.nodes[(*id - 1) as usize].fingerprint,
                node(*id),
                Incarnation::new(1).unwrap(),
                ServiceRole::SearchNode,
            )
            .expect("roster entry")
        })
        .collect();
    EnrollmentRoster::new(cid(), fixture.native(), entries).expect("roster")
}

async fn acquire_driver(
    driver: &mut super::CoordinatorDriver<EnrollmentFaultConnector>,
) -> crate::control::ControlResult<()> {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(60);
    loop {
        assert!(
            tokio::time::Instant::now() < deadline,
            "coordinator election"
        );
        match driver.tick().await {
            Ok(CoordinatorTick::Acquired { .. }) => return Ok(()),
            Ok(_)
            | Err(ControlError::Conflict | ControlError::Unavailable | ControlError::Deadline) => {}
            Err(error) => panic!("unexpected election failure: {error:?}"),
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

async fn acquire_coordinator(coord: &mut Coordinator) {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(60);
    loop {
        assert!(
            tokio::time::Instant::now() < deadline,
            "coordinator election"
        );
        match coord.tick().await {
            Ok(CoordinatorTick::Acquired { .. }) => return,
            Ok(_)
            | Err(ControlError::Conflict | ControlError::Unavailable | ControlError::Deadline) => {}
            Err(error) => panic!("unexpected election failure: {error:?}"),
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

fn key_count() -> Vec<u8> {
    crate::enrollment::count_key(&CID_BYTES)
}

fn key_principal(principal: &str) -> Vec<u8> {
    crate::enrollment::principal_key(&CID_BYTES, principal.as_bytes()).expect("principal key")
}

fn key_leaf(fingerprint: &[u8; 32]) -> Vec<u8> {
    crate::enrollment::leaf_key(&CID_BYTES, fingerprint)
}

fn key_node(node: NodeId, incarnation: Incarnation) -> Vec<u8> {
    crate::enrollment::node_key(&CID_BYTES, node, incarnation)
}

fn key_prefix() -> Vec<u8> {
    crate::enrollment::prefix(&CID_BYTES)
}

fn key_leader() -> &'static [u8] {
    b"/quervant/v1/control/leader"
}

fn count_bytes(native: u64, count: u32) -> Vec<u8> {
    crate::enrollment::encode_count(&CID_BYTES, native, count).expect("canonical count")
}

async fn start_fixture() -> ClusterFixture {
    let fixture = ClusterFixture::start().await;
    let _ = EtcdCatalog::bootstrap_new(fixture.config(&fixture.pki.catalog_bootstrap))
        .await
        .expect("D02 bootstrap");
    let mut catalog = EtcdCatalog::open(fixture.config(&fixture.pki.catalog_writer))
        .await
        .expect("D02 open");
    let _ = catalog
        .create(
            OperationId::from_bytes([1; 16]).unwrap(),
            crate::catalog::IndexName::new("alpha").unwrap(),
            &super::simple_schema(),
            2,
        )
        .await
        .expect("create");
    bootstrap_control(fixture.endpoints(&fixture.pki.bootstrap))
        .await
        .expect("control bootstrap");
    fixture
}

/// Remove the current leader's lease through the real etcd lease API so a
/// successor can be elected by the ordinary protocol.
async fn revoke_current_leader(fixture: &mut ClusterFixture) {
    let leader = fixture
        .exact_retry(key_leader(), Duration::from_secs(10))
        .await;
    fixture
        .root()
        .try_revoke_lease(leader.lease)
        .await
        .expect("revoke leader lease");
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Fault {
    None,
    BeforeSubmit,
    AckAfterApply,
    ApplyThenPauseBeforeError,
    PauseBeforeSubmit,
}

struct FaultPause {
    arrived: tokio::sync::oneshot::Sender<()>,
    release: tokio::sync::oneshot::Receiver<()>,
}

#[derive(Clone)]
struct EnrollmentFaultConnector {
    inner: Arc<EtcdFactory>,
    fault: Arc<Mutex<Fault>>,
    pause: Arc<Mutex<Option<FaultPause>>>,
    submissions: Arc<AtomicU64>,
}

impl EnrollmentFaultConnector {
    fn new(endpoints: crate::control::ControlEndpoints) -> Self {
        Self {
            inner: Arc::new(EtcdFactory::new(endpoints)),
            fault: Arc::new(Mutex::new(Fault::None)),
            pause: Arc::new(Mutex::new(None)),
            submissions: Arc::new(AtomicU64::new(0)),
        }
    }

    fn set_fault(&self, fault: Fault) {
        *self.fault.lock().unwrap() = fault;
    }

    fn arm_pause(
        &self,
    ) -> (
        tokio::sync::oneshot::Receiver<()>,
        tokio::sync::oneshot::Sender<()>,
    ) {
        let (arrived, arrived_rx) = tokio::sync::oneshot::channel();
        let (release_tx, release_rx) = tokio::sync::oneshot::channel();
        *self.pause.lock().unwrap() = Some(FaultPause {
            arrived,
            release: release_rx,
        });
        (arrived_rx, release_tx)
    }

    fn submissions(&self) -> u64 {
        self.submissions.load(Ordering::SeqCst)
    }
}

struct EnrollmentFaultBackend {
    inner: EtcdControlBackend,
    fault: Arc<Mutex<Fault>>,
    pause: Arc<Mutex<Option<FaultPause>>>,
    submissions: Arc<AtomicU64>,
}

impl Kv for EnrollmentFaultBackend {
    fn range<'a>(
        &'a mut self,
        spec: RangeSpec,
    ) -> std::pin::Pin<
        Box<dyn std::future::Future<Output = Result<RangeReply, KvFailure>> + Send + 'a>,
    > {
        self.inner.range(spec)
    }

    fn txn<'a>(
        &'a mut self,
        spec: TxnSpec,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<TxnReply, KvFailure>> + Send + 'a>>
    {
        self.inner.txn(spec)
    }
}

impl ControlBackend for EnrollmentFaultBackend {
    fn control_txn<'a>(
        &'a mut self,
        spec: ControlTxn,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<TxnReply, KvFailure>> + Send + 'a>>
    {
        self.inner.control_txn(spec)
    }

    fn desired_txn<'a>(
        &'a mut self,
        spec: crate::control::backend::DesiredTxn,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<TxnReply, KvFailure>> + Send + 'a>>
    {
        self.inner.desired_txn(spec)
    }

    fn activation_txn<'a>(
        &'a mut self,
        spec: crate::control::backend::ActivationTxn,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<TxnReply, KvFailure>> + Send + 'a>>
    {
        self.inner.activation_txn(spec)
    }

    fn provisioning_txn<'a>(
        &'a mut self,
        spec: ProvisioningTxn,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<TxnReply, KvFailure>> + Send + 'a>>
    {
        self.inner.provisioning_txn(spec)
    }

    fn grant_txn<'a>(
        &'a mut self,
        spec: GrantTxn,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<TxnReply, KvFailure>> + Send + 'a>>
    {
        self.inner.grant_txn(spec)
    }

    fn recovery_txn<'a>(
        &'a mut self,
        spec: RecoveryTxn,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<TxnReply, KvFailure>> + Send + 'a>>
    {
        self.inner.recovery_txn(spec)
    }

    fn enrollment_txn<'a>(
        &'a mut self,
        spec: EnrollmentTxn,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<TxnReply, KvFailure>> + Send + 'a>>
    {
        let fault = *self.fault.lock().unwrap();
        let pause = self.pause.clone();
        let submissions = self.submissions.clone();
        Box::pin(async move {
            submissions.fetch_add(1, Ordering::SeqCst);
            match fault {
                Fault::None => self.inner.enrollment_txn(spec).await,
                Fault::BeforeSubmit => Err(KvFailure::Unavailable),
                Fault::AckAfterApply => {
                    let _reply = self.inner.enrollment_txn(spec).await?;
                    Err(KvFailure::Unavailable)
                }
                Fault::ApplyThenPauseBeforeError => {
                    let _reply = self.inner.enrollment_txn(spec).await?;
                    let barrier = pause.lock().unwrap().take();
                    if let Some(barrier) = barrier {
                        let _ = barrier.arrived.send(());
                        let _ =
                            tokio::time::timeout(Duration::from_secs(60), barrier.release).await;
                    }
                    Err(KvFailure::Unavailable)
                }
                Fault::PauseBeforeSubmit => {
                    let barrier = pause.lock().unwrap().take();
                    if let Some(barrier) = barrier {
                        let _ = barrier.arrived.send(());
                        let _ =
                            tokio::time::timeout(Duration::from_secs(60), barrier.release).await;
                    }
                    self.inner.enrollment_txn(spec).await
                }
            }
        })
    }

    fn grant_lease<'a>(
        &'a mut self,
        ttl: i64,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = ControlResult<LeaseReply>> + Send + 'a>>
    {
        self.inner.grant_lease(ttl)
    }

    fn renew_lease<'a>(
        &'a mut self,
        id: i64,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = ControlResult<LeaseReply>> + Send + 'a>>
    {
        self.inner.renew_lease(id)
    }
}

impl Connector for EnrollmentFaultConnector {
    type Backend = EnrollmentFaultBackend;

    fn endpoint_count(&self) -> usize {
        Connector::endpoint_count(&*self.inner)
    }

    fn cluster_id(&self) -> ClusterId {
        Connector::cluster_id(&*self.inner)
    }

    fn native(&self) -> u64 {
        Connector::native(&*self.inner)
    }

    fn connect<'a>(
        &'a self,
        index: usize,
        deadline: tokio::time::Instant,
    ) -> std::pin::Pin<
        Box<dyn std::future::Future<Output = ControlResult<Self::Backend>> + Send + 'a>,
    > {
        let inner = Connector::connect(&*self.inner, index, deadline);
        let fault = self.fault.clone();
        let pause = self.pause.clone();
        let submissions = self.submissions.clone();
        Box::pin(async move {
            Ok(EnrollmentFaultBackend {
                inner: inner.await?,
                fault,
                pause,
                submissions,
            })
        })
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires the pinned authenticated three-member etcd fixture"]
async fn enrollment_real_lost_acknowledgment_fenced_conflicts_and_no_resubmit() {
    let mut fixture = ClusterFixture::start().await;
    let _ = EtcdCatalog::bootstrap_new(fixture.config(&fixture.pki.catalog_bootstrap))
        .await
        .expect("D02 bootstrap");
    let mut catalog = EtcdCatalog::open(fixture.config(&fixture.pki.catalog_writer))
        .await
        .expect("D02 open");
    let _ = catalog
        .create(
            OperationId::from_bytes([1; 16]).unwrap(),
            crate::catalog::IndexName::new("alpha").unwrap(),
            &super::simple_schema(),
            2,
        )
        .await
        .expect("create");
    bootstrap_control(fixture.endpoints(&fixture.pki.bootstrap))
        .await
        .expect("control bootstrap");

    let entries = roster(&fixture, &[1, 2, 3, 4]);
    let connector = EnrollmentFaultConnector::new(fixture.endpoints(&fixture.pki.coord_a));
    let mut driver = super::CoordinatorDriver::with_enrollment(
        connector.clone(),
        CoordinatorId::new(1).unwrap(),
        entries,
    )
    .expect("D05 driver");
    acquire_driver(&mut driver).await.expect("acquire");
    for id in 1..=4u64 {
        assert_eq!(
            driver.configure_node(profile(id)).await.expect("configure"),
            ChangeOutcome::Changed
        );
    }
    let mut agents = Vec::new();
    for id in 1..=4u64 {
        let mut agent = NodeAgent::new_guarded(
            fixture.endpoints(&fixture.pki.nodes[(id - 1) as usize]),
            node(id),
            advert(),
            Incarnation::new(1).unwrap(),
        );
        assert!(matches!(
            agent.tick().await.expect("registration"),
            NodeTick::Registered { incarnation } if incarnation == Incarnation::new(1).unwrap()
        ));
        agents.push(agent);
    }
    assert_eq!(
        driver.bootstrap_enrollment().await.expect("bootstrap"),
        ChangeOutcome::Changed
    );
    // A real applied bind whose reply is suppressed is confirmed by one exact
    // re-observation and never resubmitted.
    connector.set_fault(Fault::AckAfterApply);
    let before = connector.submissions();
    assert_eq!(
        driver
            .enrol_node(node(1), Incarnation::new(1).unwrap())
            .await
            .expect("reconciled bind"),
        ChangeOutcome::Unchanged
    );
    assert_eq!(connector.submissions() - before, 1, "no blind resubmit");
    let applied = fixture
        .snapshot_retry(&key_prefix(), Duration::from_secs(10))
        .await;
    assert_eq!(applied.records.len(), 4);
    for key in [
        key_principal(&principal_for(1)),
        key_leaf(&fixture.pki.nodes[0].fingerprint),
        key_node(node(1), Incarnation::new(1).unwrap()),
    ] {
        assert!(record(&applied, &key).create_revision == record(&applied, &key).mod_revision);
    }

    // A real applied bind loses membership before reconciliation: the exact
    // effect exists but cannot be reported as enrolment success.
    let (arrived, release) = connector.arm_pause();
    connector.set_fault(Fault::ApplyThenPauseBeforeError);
    let (result, ()) = tokio::join!(
        async {
            driver
                .enrol_node(node(2), Incarnation::new(1).unwrap())
                .await
        },
        async {
            arrived.await.expect("apply barrier");
            assert_eq!(
                agents[1].leave().await.expect("leave"),
                ChangeOutcome::Changed
            );
            let _ = release.send(());
        }
    );
    assert_eq!(result.err(), Some(ControlError::StaleAssignment));
    let lost = fixture
        .snapshot_retry(&key_prefix(), Duration::from_secs(10))
        .await;
    assert_eq!(lost.records.len(), 7, "the applied bind effect remains");
    assert!(
        lost.records
            .contains_key(&key_node(node(2), Incarnation::new(1).unwrap())),
        "the exact durable effect is retained for diagnosis"
    );

    // A real compare conflict: the transaction is held before the provider
    // submission while the node leaves, so the actual etcd compare rejects it.
    let (arrived, release) = connector.arm_pause();
    connector.set_fault(Fault::PauseBeforeSubmit);
    let (result, ()) = tokio::join!(
        async {
            driver
                .enrol_node(node(3), Incarnation::new(1).unwrap())
                .await
        },
        async {
            arrived.await.expect("pre-submit barrier");
            assert_eq!(
                agents[2].leave().await.expect("leave"),
                ChangeOutcome::Changed
            );
            let _ = release.send(());
        }
    );
    assert_eq!(result.err(), Some(ControlError::Conflict));
    let after_conflict = fixture
        .snapshot_retry(&key_prefix(), Duration::from_secs(10))
        .await;
    assert!(
        !after_conflict
            .records
            .contains_key(&key_node(node(3), Incarnation::new(1).unwrap())),
        "the rejected commit wrote no QENR binding"
    );
    assert_eq!(
        record(&after_conflict, &key_count()).value,
        record(&lost, &key_count()).value,
        "the real compare conflict never advanced the count"
    );
    // A reply lost before submission is ambiguity with no durable effect. This
    // phase abandons the local proof, so it runs last.
    connector.set_fault(Fault::BeforeSubmit);
    let txns = connector.submissions();
    assert_eq!(
        driver
            .enrol_node(node(4), Incarnation::new(1).unwrap())
            .await
            .err(),
        Some(ControlError::AmbiguousWrite)
    );
    assert_eq!(
        connector.submissions() - txns,
        1,
        "one attempted submission"
    );
    let after_before_submit = fixture
        .snapshot_retry(&key_prefix(), Duration::from_secs(10))
        .await;
    assert_eq!(
        after_before_submit.records.len(),
        lost.records.len(),
        "no durable effect for a pre-submit failure"
    );
    assert!(
        !after_before_submit
            .records
            .contains_key(&key_node(node(4), Incarnation::new(1).unwrap()))
    );
    fixture.finish().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires the pinned authenticated three-member etcd fixture"]
async fn enrollment_real_ambiguous_bootstrap_requires_original_leader() {
    // The real bootstrap applies, its reply is suppressed, and the original
    // leader lease is replaced before confirmation.
    let mut fixture = start_fixture().await;
    let entries = roster(&fixture, &[1, 2]);
    let connector = EnrollmentFaultConnector::new(fixture.endpoints(&fixture.pki.coord_a));
    let mut driver = super::CoordinatorDriver::with_enrollment(
        connector.clone(),
        CoordinatorId::new(1).unwrap(),
        entries.clone(),
    )
    .expect("D05 driver");
    acquire_driver(&mut driver).await.expect("acquire");
    let native = fixture.native();
    let (arrived, release) = connector.arm_pause();
    connector.set_fault(Fault::ApplyThenPauseBeforeError);
    let before = connector.submissions();
    let (result, ()) = tokio::join!(async { driver.bootstrap_enrollment().await }, async {
        arrived.await.expect("apply barrier");
        revoke_current_leader(&mut fixture).await;
        let mut successor = Coordinator::with_enrollment(
            fixture.endpoints(&fixture.pki.coord_b),
            CoordinatorId::new(2).unwrap(),
            entries.clone(),
        )
        .expect("successor");
        acquire_coordinator(&mut successor).await;
        let _ = release.send(());
    });
    assert_eq!(result.err(), Some(ControlError::NotLeader));
    assert_eq!(connector.submissions() - before, 1, "no resubmit");
    let counter = fixture
        .exact_retry(&key_count(), Duration::from_secs(10))
        .await;
    assert_eq!(counter.value, count_bytes(native, 0));
    assert_eq!(counter.version, 1);
    assert_eq!(counter.lease, 0);
    // The old coordinator discarded its proof and cannot retry the operation.
    let before = connector.submissions();
    assert_eq!(
        driver.bootstrap_enrollment().await.err(),
        Some(ControlError::NotLeader)
    );
    assert_eq!(connector.submissions(), before);
    fixture.finish().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires the pinned authenticated three-member etcd fixture"]
async fn enrollment_real_competing_bootstrap_never_reports_successor_effect() {
    // The original submission is held before the provider call; a successor is
    // elected and commits the sole bootstrap count; the old etcd compare fails.
    let mut fixture = start_fixture().await;
    let entries = roster(&fixture, &[1, 2]);
    let connector = EnrollmentFaultConnector::new(fixture.endpoints(&fixture.pki.coord_a));
    let mut driver = super::CoordinatorDriver::with_enrollment(
        connector.clone(),
        CoordinatorId::new(1).unwrap(),
        entries.clone(),
    )
    .expect("D05 driver");
    acquire_driver(&mut driver).await.expect("acquire");
    let native = fixture.native();
    let (arrived, release) = connector.arm_pause();
    connector.set_fault(Fault::PauseBeforeSubmit);
    let before = connector.submissions();
    let (result, ()) = tokio::join!(async { driver.bootstrap_enrollment().await }, async {
        arrived.await.expect("pre-submit barrier");
        revoke_current_leader(&mut fixture).await;
        let mut successor = Coordinator::with_enrollment(
            fixture.endpoints(&fixture.pki.coord_b),
            CoordinatorId::new(2).unwrap(),
            entries.clone(),
        )
        .expect("successor");
        acquire_coordinator(&mut successor).await;
        assert_eq!(
            successor
                .bootstrap_enrollment()
                .await
                .expect("successor bootstrap"),
            ChangeOutcome::Changed
        );
        let _ = release.send(());
    });
    assert_eq!(result.err(), Some(ControlError::Conflict));
    assert_eq!(
        connector.submissions() - before,
        1,
        "one attempted submission"
    );
    let snapshot = fixture
        .snapshot_retry(&key_prefix(), Duration::from_secs(10))
        .await;
    assert_eq!(snapshot.records.len(), 1, "only the successor count exists");
    let counter = record(&snapshot, &key_count());
    assert_eq!(counter.value, count_bytes(native, 0));
    assert_eq!(counter.version, 1);
    let before = connector.submissions();
    assert_eq!(
        driver.bootstrap_enrollment().await.err(),
        Some(ControlError::NotLeader)
    );
    assert_eq!(connector.submissions(), before);
    fixture.finish().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires the pinned authenticated three-member etcd fixture"]
async fn enrollment_real_ambiguous_denial_requires_original_leader() {
    // A real applied denial whose reply is suppressed loses its leader proof and
    // is never reported as Changed; then the same old coordinator cannot report
    // a successor's competing denial change.
    let mut fixture = start_fixture().await;
    let entries = roster(&fixture, &[1, 2]);
    let connector = EnrollmentFaultConnector::new(fixture.endpoints(&fixture.pki.coord_a));
    let mut driver = super::CoordinatorDriver::with_enrollment(
        connector.clone(),
        CoordinatorId::new(1).unwrap(),
        entries.clone(),
    )
    .expect("D05 driver");
    acquire_driver(&mut driver).await.expect("acquire");
    for id in 1..=2u64 {
        assert_eq!(
            driver.configure_node(profile(id)).await.expect("configure"),
            ChangeOutcome::Changed
        );
    }
    let mut agents = Vec::new();
    for id in 1..=2u64 {
        let mut agent = NodeAgent::new_guarded(
            fixture.endpoints(&fixture.pki.nodes[(id - 1) as usize]),
            node(id),
            advert(),
            Incarnation::new(1).unwrap(),
        );
        assert!(matches!(
            agent.tick().await.expect("registration"),
            NodeTick::Registered { incarnation } if incarnation == Incarnation::new(1).unwrap()
        ));
        agents.push(agent);
    }
    assert_eq!(
        driver.bootstrap_enrollment().await.expect("bootstrap"),
        ChangeOutcome::Changed
    );
    for id in 1..=2u64 {
        assert_eq!(
            driver
                .enrol_node(node(id), Incarnation::new(1).unwrap())
                .await
                .expect("enrol"),
            ChangeOutcome::Changed
        );
    }
    let count = fixture
        .exact_retry(&key_count(), Duration::from_secs(10))
        .await;

    // Applied denial, reply suppressed, leader replaced before confirmation.
    let mut successor = Coordinator::with_enrollment(
        fixture.endpoints(&fixture.pki.coord_b),
        CoordinatorId::new(2).unwrap(),
        entries.clone(),
    )
    .expect("successor");
    let (arrived, release) = connector.arm_pause();
    connector.set_fault(Fault::ApplyThenPauseBeforeError);
    let before = connector.submissions();
    let (result, ()) = tokio::join!(
        async {
            driver
                .revoke_node(node(1), Incarnation::new(1).unwrap())
                .await
        },
        async {
            arrived.await.expect("apply barrier");
            revoke_current_leader(&mut fixture).await;
            acquire_coordinator(&mut successor).await;
            let _ = release.send(());
        }
    );
    assert_eq!(result.err(), Some(ControlError::NotLeader));
    assert_eq!(connector.submissions() - before, 1, "no resubmit");
    assert!(
        fixture
            .root()
            .try_exact(&crate::enrollment::denial_key(
                &CID_BYTES,
                node(1),
                Incarnation::new(1).unwrap()
            ))
            .await
            .expect("raw denial")
            .is_some(),
        "the applied denial remains for independent diagnosis"
    );
    assert_eq!(
        fixture
            .exact_retry(&key_count(), Duration::from_secs(10))
            .await,
        count,
        "denial never writes the count"
    );
    assert_eq!(
        driver
            .revoke_node(node(1), Incarnation::new(1).unwrap())
            .await
            .err(),
        Some(ControlError::NotLeader)
    );

    // Re-acquire the old coordinator after the successor resigns, then hold a
    // competing denial before submission while the successor commits it.
    successor.resign().await.expect("resign successor");
    assert!(matches!(
        driver.tick().await.expect("re-acquire"),
        CoordinatorTick::Acquired { .. }
    ));
    let mut competing = Coordinator::with_enrollment(
        fixture.endpoints(&fixture.pki.coord_b),
        CoordinatorId::new(3).unwrap(),
        entries.clone(),
    )
    .expect("successor");
    let (arrived, release) = connector.arm_pause();
    connector.set_fault(Fault::PauseBeforeSubmit);
    let before = connector.submissions();
    let (result, ()) = tokio::join!(
        async {
            driver
                .revoke_node(node(2), Incarnation::new(1).unwrap())
                .await
        },
        async {
            arrived.await.expect("pre-submit barrier");
            revoke_current_leader(&mut fixture).await;
            acquire_coordinator(&mut competing).await;
            assert_eq!(
                competing
                    .revoke_node(node(2), Incarnation::new(1).unwrap())
                    .await
                    .expect("successor denial"),
                ChangeOutcome::Changed
            );
            let _ = release.send(());
        }
    );
    assert_eq!(result.err(), Some(ControlError::Conflict));
    assert_eq!(
        connector.submissions() - before,
        1,
        "one attempted submission"
    );
    assert!(
        fixture
            .root()
            .try_exact(&crate::enrollment::denial_key(
                &CID_BYTES,
                node(2),
                Incarnation::new(1).unwrap()
            ))
            .await
            .expect("raw denial")
            .is_some(),
        "the successor's denial is durable"
    );
    assert_eq!(
        fixture
            .exact_retry(&key_count(), Duration::from_secs(10))
            .await,
        count,
        "the count is unchanged throughout"
    );
    assert_eq!(
        driver
            .revoke_node(node(2), Incarnation::new(1).unwrap())
            .await
            .err(),
        Some(ControlError::NotLeader)
    );
    drop(agents);
    fixture.finish().await;
}

fn record<'a>(snapshot: &'a cluster_fixture::RawSnapshot, key: &[u8]) -> &'a RawRecord {
    snapshot
        .records
        .get(key)
        .unwrap_or_else(|| panic!("missing raw record {}", String::from_utf8_lossy(key)))
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires the pinned authenticated three-member etcd fixture"]
async fn enrollment_real_historical_issuer_survives_membership_loss() {
    let mut fixture = start_fixture().await;
    let entries = roster(&fixture, &[1, 2]);
    let connector = EnrollmentFaultConnector::new(fixture.endpoints(&fixture.pki.coord_a));
    let mut driver = super::CoordinatorDriver::with_enrollment(
        connector.clone(),
        CoordinatorId::new(1).unwrap(),
        entries,
    )
    .expect("D05 driver");
    acquire_driver(&mut driver).await.expect("acquire");
    for id in 1..=2u64 {
        assert_eq!(
            driver.configure_node(profile(id)).await.expect("configure"),
            ChangeOutcome::Changed
        );
    }
    let mut agents = Vec::new();
    for id in 1..=2u64 {
        let mut agent = NodeAgent::new_guarded(
            fixture.endpoints(&fixture.pki.nodes[(id - 1) as usize]),
            node(id),
            advert(),
            Incarnation::new(1).unwrap(),
        );
        assert!(matches!(
            agent.tick().await.expect("registration"),
            NodeTick::Registered { incarnation } if incarnation == Incarnation::new(1).unwrap()
        ));
        agents.push(agent);
    }
    assert_eq!(
        driver.bootstrap_enrollment().await.expect("bootstrap"),
        ChangeOutcome::Changed
    );
    for id in 1..=2u64 {
        assert_eq!(
            driver
                .enrol_node(node(id), Incarnation::new(1).unwrap())
                .await
                .expect("enrol"),
            ChangeOutcome::Changed
        );
    }

    let der = std::fs::read(&fixture.pki.nodes[0].der).expect("leaf DER");
    let registry = crate::service::admission::AuthRegistry::new(
        &[crate::service::PeerBinding::new(
            fixture.pki.nodes[0].fingerprint,
            principal_for(1),
            ServiceRole::SearchNode,
        )
        .expect("binding")],
        1,
    )
    .expect("registry");
    let peer = registry.authenticate_leaf(&der).expect("authenticated");

    // While current membership still holds, both issuers agree.
    assert_eq!(
        driver
            .issue_node_caller(&peer)
            .await
            .expect("current caller")
            .node_identity(),
        Some((node(1), Incarnation::new(1).unwrap()))
    );
    let before = fixture
        .snapshot_retry(&key_prefix(), Duration::from_secs(10))
        .await;

    // The node leaves. Current write eligibility is gone, but the durable
    // unrevoked binding remains and the historical issuer still works.
    assert_eq!(
        agents[0].leave().await.expect("leave"),
        ChangeOutcome::Changed
    );
    assert_eq!(
        driver.issue_node_caller(&peer).await.err(),
        Some(ControlError::PermissionDenied)
    );
    let historical = driver
        .issue_historical_node_caller(&peer)
        .await
        .expect("historical caller");
    assert_eq!(
        historical.node_identity(),
        Some((node(1), Incarnation::new(1).unwrap()))
    );
    assert!(!historical.is_recovery());
    let after = fixture
        .snapshot_retry(&key_prefix(), Duration::from_secs(10))
        .await;
    assert_eq!(
        after.records, before.records,
        "historical issuance is read-only"
    );

    // An append-only denial blocks both issuers.
    assert_eq!(
        driver
            .revoke_node(node(1), Incarnation::new(1).unwrap())
            .await
            .expect("revoke"),
        ChangeOutcome::Changed
    );
    assert_eq!(
        driver.issue_historical_node_caller(&peer).await.err(),
        Some(ControlError::Revoked)
    );
    assert_eq!(
        driver.issue_node_caller(&peer).await.err(),
        Some(ControlError::Revoked)
    );
    drop(agents);
    fixture.finish().await;
}
