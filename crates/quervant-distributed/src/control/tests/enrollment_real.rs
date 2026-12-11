//! Real-boundary D05 enrolment fault forwarding.
//!
//! These cases are `#[ignore]`d by default and selected only by
//! `tests/etcd/run.sh` through the narrow ignored `--lib` filter. They live
//! inside the crate because the production `EtcdControlBackend::enrollment_txn`
//! and the transaction/proof types are crate-private; an external proxy cannot
//! establish that etcd actually applied a transaction before a reply is cut.

#![allow(dead_code)]

#[allow(clippy::duplicate_mod)]
#[path = "../../../tests/control/fixture.rs"]
mod cluster_fixture;
#[allow(clippy::duplicate_mod)]
#[path = "../../../tests/control/pki.rs"]
mod pki;

use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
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
    Advertisement, BeginOutcome, ConfirmOutcome, CoordinatorId, CoordinatorTick, FailureDomain,
    FinishOutcome, Incarnation, NodeAgent, NodeCapacity, NodeId, NodeProfile, NodeTick,
    PlacementPolicy, RoleMask, bootstrap_control,
};
use quervant_distributed::enrollment::{
    BindOutcome, DenialOutcome, EnrollmentConfig, EnrollmentPeer, count_key, enrollment_prefix,
    leaf_key, node_key, principal_key, revoked_key,
};
use quervant_distributed::publication::{PublicationPointer, pointer_key};
use quervant_distributed::service::{PeerBinding, ServiceRole};
use quervant_objectstore::FakeObjectStore;

use super::CoordinatorDriver;
use crate::catalog::kv::{KvFailure, RangeReply, RangeSpec, TxnReply, TxnSpec};
use crate::control::backend::{
    Connector, ControlBackend, ControlTxn, EnrollmentTxn, GrantTxn, LeaseReply, ProvisioningTxn,
    RecoveryTxn, epoch_key, state_key,
};
use crate::control::etcd::{EtcdControlBackend, EtcdFactory};
use crate::control::store::Store;
use crate::control::{ControlEndpoints, ControlError, ControlResult};

use cluster_fixture::ClusterFixture;

const CID_BYTES: [u8; 16] = [0x21; 16];

fn cid() -> ClusterId {
    ClusterId::from_bytes(CID_BYTES).unwrap()
}

fn hex(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        out.push(char::from_digit(u32::from(byte >> 4), 16).unwrap());
        out.push(char::from_digit(u32::from(byte & 0x0f), 16).unwrap());
    }
    out
}

fn sha_of(bytes: &[u8]) -> [u8; 32] {
    let digest = Sha256::digest(bytes);
    let mut out = [0u8; 32];
    out.copy_from_slice(digest.as_slice());
    out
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

fn op(byte: u8) -> OperationId {
    OperationId::from_bytes([byte; 16]).unwrap()
}

async fn bootstrap_d02_with_entry(fixture: &ClusterFixture) -> EntryVersion {
    let config = fixture.config(&fixture.pki.catalog_bootstrap);
    let _ = EtcdCatalog::bootstrap_new(config)
        .await
        .expect("D02 bootstrap");
    let config = fixture.config(&fixture.pki.catalog_writer);
    let mut catalog = EtcdCatalog::open(config).await.expect("D02 open");
    catalog
        .create(
            op(1),
            IndexName::new("alpha").unwrap(),
            &simple_schema(),
            RoutingTopology::new(1).unwrap().shard_count(),
        )
        .await
        .expect("create alpha")
        .entry_version()
}

async fn bootstrap_d02(fixture: &ClusterFixture) {
    let _ = bootstrap_d02_with_entry(fixture).await;
}

fn profile(id: u64) -> NodeProfile {
    NodeProfile::new(
        NodeId::new(id).unwrap(),
        FailureDomain::new(id as u32).unwrap(),
        RoleMask::READER,
        NodeCapacity::new(2, 0, 1, 12, 16).unwrap(),
    )
    .unwrap()
}

fn advert() -> Advertisement {
    Advertisement::new(RoleMask::READER, 1, 0).unwrap()
}

fn config(
    fixture: &ClusterFixture,
    node: u64,
    principal: &str,
    leaf_seed: &[u8],
) -> EnrollmentConfig {
    let fingerprint = sha_of(leaf_seed);
    let binding = PeerBinding::new(fingerprint, principal, ServiceRole::SearchNode).unwrap();
    let peer = EnrollmentPeer::new(
        binding,
        NodeId::new(node).unwrap(),
        Incarnation::new(1).unwrap(),
    )
    .unwrap();
    EnrollmentConfig::new(cid(), fixture.native(), vec![peer]).unwrap()
}

/// One controlled real-etcd enrolment fault.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum EnrollmentFault {
    None,
    /// Return a definitive failure without ever forwarding the transaction.
    FailBeforeApply,
    /// Pause before forwarding so an independent root client can win a guard.
    HoldBeforeApply,
    /// Forward the production transaction, hold its successful reply, then cut it.
    AckLossAfterApply,
}

type FaultPause = (
    tokio::sync::oneshot::Sender<()>,
    tokio::sync::oneshot::Receiver<()>,
);

#[derive(Clone)]
struct EnrollmentFaultConnector {
    inner: Arc<EtcdFactory>,
    fault: Arc<Mutex<EnrollmentFault>>,
    pause: Arc<Mutex<Option<FaultPause>>>,
    forwards: Arc<AtomicU64>,
}

impl EnrollmentFaultConnector {
    fn new(endpoints: ControlEndpoints) -> Self {
        Self {
            inner: Arc::new(EtcdFactory::new(endpoints)),
            fault: Arc::new(Mutex::new(EnrollmentFault::None)),
            pause: Arc::new(Mutex::new(None)),
            forwards: Arc::new(AtomicU64::new(0)),
        }
    }

    fn set_fault(&self, fault: EnrollmentFault) {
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
        *self.pause.lock().unwrap() = Some((arrived, release_rx));
        (arrived_rx, release_tx)
    }
}

struct EnrollmentFaultBackend {
    inner: EtcdControlBackend,
    fault: Arc<Mutex<EnrollmentFault>>,
    pause: Arc<Mutex<Option<FaultPause>>>,
    forwards: Arc<AtomicU64>,
}

async fn hold(pause: &Mutex<Option<FaultPause>>) {
    let held = pause.lock().unwrap().take();
    if let Some((arrived, release)) = held {
        let _ = arrived.send(());
        let _ = tokio::time::timeout(Duration::from_secs(60), release).await;
    }
}

impl crate::catalog::kv::Kv for EnrollmentFaultBackend {
    fn range<'a>(
        &'a mut self,
        spec: RangeSpec,
    ) -> Pin<Box<dyn Future<Output = Result<RangeReply, KvFailure>> + Send + 'a>> {
        self.inner.range(spec)
    }

    fn txn<'a>(
        &'a mut self,
        spec: TxnSpec,
    ) -> Pin<Box<dyn Future<Output = Result<TxnReply, KvFailure>> + Send + 'a>> {
        self.inner.txn(spec)
    }
}

impl ControlBackend for EnrollmentFaultBackend {
    fn control_txn<'a>(
        &'a mut self,
        spec: ControlTxn,
    ) -> Pin<Box<dyn Future<Output = Result<TxnReply, KvFailure>> + Send + 'a>> {
        self.inner.control_txn(spec)
    }

    fn provisioning_txn<'a>(
        &'a mut self,
        spec: ProvisioningTxn,
    ) -> Pin<Box<dyn Future<Output = Result<TxnReply, KvFailure>> + Send + 'a>> {
        self.inner.provisioning_txn(spec)
    }

    fn grant_txn<'a>(
        &'a mut self,
        spec: GrantTxn,
    ) -> Pin<Box<dyn Future<Output = Result<TxnReply, KvFailure>> + Send + 'a>> {
        self.inner.grant_txn(spec)
    }

    fn recovery_txn<'a>(
        &'a mut self,
        spec: RecoveryTxn,
    ) -> Pin<Box<dyn Future<Output = Result<TxnReply, KvFailure>> + Send + 'a>> {
        self.inner.recovery_txn(spec)
    }

    fn enrollment_txn<'a>(
        &'a mut self,
        spec: EnrollmentTxn,
    ) -> Pin<Box<dyn Future<Output = Result<TxnReply, KvFailure>> + Send + 'a>> {
        let fault = *self.fault.lock().unwrap();
        self.forwards.fetch_add(1, Ordering::SeqCst);
        Box::pin(async move {
            match fault {
                EnrollmentFault::None => self.inner.enrollment_txn(spec).await,
                EnrollmentFault::FailBeforeApply => Err(KvFailure::Unavailable),
                EnrollmentFault::HoldBeforeApply => {
                    hold(&self.pause).await;
                    self.inner.enrollment_txn(spec).await
                }
                EnrollmentFault::AckLossAfterApply => {
                    let _reply = self.inner.enrollment_txn(spec).await?;
                    hold(&self.pause).await;
                    Err(KvFailure::Unavailable)
                }
            }
        })
    }

    fn grant_lease<'a>(
        &'a mut self,
        ttl: i64,
    ) -> Pin<Box<dyn Future<Output = ControlResult<LeaseReply>> + Send + 'a>> {
        self.inner.grant_lease(ttl)
    }

    fn renew_lease<'a>(
        &'a mut self,
        id: i64,
    ) -> Pin<Box<dyn Future<Output = ControlResult<LeaseReply>> + Send + 'a>> {
        self.inner.renew_lease(id)
    }
}

impl Connector for EnrollmentFaultConnector {
    type Backend = EnrollmentFaultBackend;

    fn endpoint_count(&self) -> usize {
        self.inner.endpoint_count()
    }

    fn cluster_id(&self) -> ClusterId {
        self.inner.cluster_id()
    }

    fn native(&self) -> u64 {
        self.inner.native()
    }

    fn connect<'a>(
        &'a self,
        index: usize,
        deadline: tokio::time::Instant,
    ) -> Pin<Box<dyn Future<Output = ControlResult<Self::Backend>> + Send + 'a>> {
        Box::pin(async move {
            Ok(EnrollmentFaultBackend {
                inner: self.inner.connect(index, deadline).await?,
                fault: self.fault.clone(),
                pause: self.pause.clone(),
                forwards: self.forwards.clone(),
            })
        })
    }
}

fn enrollment_keys(snapshot: &cluster_fixture::RawSnapshot) -> Vec<Vec<u8>> {
    let prefix = enrollment_prefix(cid());
    let mut keys: Vec<Vec<u8>> = snapshot
        .records
        .keys()
        .filter(|key| key.starts_with(&prefix))
        .cloned()
        .collect();
    keys.sort();
    keys
}

#[tokio::test]
#[ignore = "requires owned three-member etcd v3.6.17; run tests/etcd/run.sh"]
async fn enrollment_applied_ack_loss_conflict_and_failover_on_real_etcd() {
    let mut fixture = ClusterFixture::start().await;
    bootstrap_d02(&fixture).await;
    bootstrap_control(fixture.endpoints(&fixture.pki.bootstrap))
        .await
        .expect("control bootstrap");
    let connector = EnrollmentFaultConnector::new(fixture.endpoints(&fixture.pki.coord_a));
    let mut coord = CoordinatorDriver::new(connector.clone(), CoordinatorId::new(1).unwrap());
    assert!(matches!(
        coord.tick().await.unwrap(),
        CoordinatorTick::Acquired { .. }
    ));
    coord.configure_node(profile(1)).await.unwrap();
    let mut agent = NodeAgent::new_with_expected_incarnation(
        fixture.endpoints(&fixture.pki.nodes[0]),
        NodeId::new(1).unwrap(),
        advert(),
        Incarnation::new(1).unwrap(),
    );
    assert!(matches!(
        agent.tick().await.unwrap(),
        NodeTick::Registered { incarnation } if incarnation.get() == 1
    ));

    let principal = "node-1";
    let leaf_seed = b"node-1-leaf";
    let config = config(&fixture, 1, principal, leaf_seed);
    fixture
        .provision_enrollment_grants(1, 1, &hex(principal.as_bytes()), &hex(&sha_of(leaf_seed)))
        .await;
    assert_eq!(
        coord.bootstrap_enrollment(&config).await.unwrap(),
        quervant_distributed::enrollment::BootstrapOutcome::Created
    );
    let node = NodeId::new(1).unwrap();
    let incarnation = Incarnation::new(1).unwrap();
    let expected = crate::enrollment::EnrollmentBinding::new(
        cid(),
        fixture.native(),
        node,
        incarnation,
        ServiceRole::SearchNode,
        principal,
        sha_of(leaf_seed),
    )
    .unwrap();
    let encoded = crate::enrollment::encode_binding(&expected).unwrap();
    let prefix = enrollment_prefix(cid());

    // A genuine unapplied fault leaves the namespace absent and the session
    // gone; the durable image is independently observed with the root client.
    connector.set_fault(EnrollmentFault::FailBeforeApply);
    assert_eq!(
        coord
            .enroll_node(&config, node, incarnation)
            .await
            .unwrap_err(),
        ControlError::AmbiguousWrite
    );
    let image = fixture.root().snapshot(&prefix).await;
    assert_eq!(
        enrollment_keys(&image),
        vec![count_key(cid())],
        "unapplied control writes nothing"
    );
    connector.set_fault(EnrollmentFault::None);
    let leader = b"/quervant/v1/control/leader";
    let leader_lease = fixture.root().exact(leader).await.unwrap().lease;
    fixture.root().try_revoke_lease(leader_lease).await.unwrap();
    assert!(matches!(
        coord.tick().await.unwrap(),
        CoordinatorTick::Acquired { .. }
    ));

    // Concurrent fenced control: an independent root write wins the count guard
    // while the production transaction is held before apply.
    let (arrived, release) = connector.arm_pause();
    connector.set_fault(EnrollmentFault::HoldBeforeApply);
    let mut pending = Box::pin(coord.enroll_node(&config, node, incarnation));
    tokio::select! {
        _ = arrived => {}
        result = &mut pending => panic!("conflict transaction completed early: {result:?}"),
    }
    let count_value = crate::enrollment::encode_count(cid(), fixture.native(), 1).unwrap();
    fixture
        .root()
        .try_put(count_key(cid()).as_slice(), &count_value)
        .await
        .unwrap();
    release.send(()).unwrap();
    assert_eq!(pending.await.unwrap_err(), ControlError::Conflict);
    let image = fixture.root().snapshot(&prefix).await;
    assert_eq!(
        enrollment_keys(&image),
        vec![count_key(cid())],
        "the losing fenced transaction writes no binding"
    );
    connector.set_fault(EnrollmentFault::None);

    // Applied acknowledgment loss followed by real leader replacement.
    let (arrived, release) = connector.arm_pause();
    connector.set_fault(EnrollmentFault::AckLossAfterApply);
    let mut pending = Box::pin(coord.enroll_node(&config, node, incarnation));
    tokio::select! {
        _ = arrived => {}
        result = &mut pending => panic!("ack-loss transaction completed early: {result:?}"),
    }
    for key in [
        principal_key(cid(), expected.principal_bytes()),
        leaf_key(cid(), expected.fingerprint()),
        node_key(cid(), expected.node(), expected.incarnation()),
    ] {
        assert_eq!(
            fixture.root().exact(&key).await.unwrap().value,
            encoded,
            "etcd applied the exact QENR before the reply was cut"
        );
    }
    let leader_lease = fixture.root().exact(leader).await.unwrap().lease;
    fixture.root().try_revoke_lease(leader_lease).await.unwrap();
    let mut successor = CoordinatorDriver::new(connector.clone(), CoordinatorId::new(2).unwrap());
    assert!(matches!(
        successor.tick().await.unwrap(),
        CoordinatorTick::Acquired { .. }
    ));
    release.send(()).unwrap();
    assert_eq!(pending.await.unwrap(), BindOutcome::DurableNoAdmission);
    connector.set_fault(EnrollmentFault::None);
    // The original owner is gone and cannot be reused.
    assert!(matches!(
        coord.tick().await.unwrap(),
        CoordinatorTick::Standby
    ));
    let image = fixture.root().snapshot(&prefix).await;
    assert_eq!(
        enrollment_keys(&image),
        vec![
            count_key(cid()),
            leaf_key(cid(), expected.fingerprint()),
            node_key(cid(), expected.node(), expected.incarnation()),
            principal_key(cid(), expected.principal_bytes()),
        ],
        "exactly one durable tuple, no rebinding"
    );
    for key in [
        principal_key(cid(), expected.principal_bytes()),
        leaf_key(cid(), expected.fingerprint()),
        node_key(cid(), expected.node(), expected.incarnation()),
    ] {
        let record = fixture.root().exact(&key).await.unwrap();
        assert_eq!(record.value, encoded);
        assert_eq!(record.version, 1);
        assert_eq!(record.lease, 0);
    }
    let count = fixture
        .root()
        .exact(count_key(cid()).as_slice())
        .await
        .unwrap();
    assert_eq!(
        count.value,
        crate::enrollment::encode_count(cid(), fixture.native(), 2).unwrap()
    );
    assert_eq!(count.version, 3);
    assert_eq!(count.lease, 0);

    // Restart/failover replay is exact and writes nothing.
    let revision = fixture.root().snapshot(&prefix).await.revision;
    assert_eq!(
        successor
            .enroll_node(&config, node, incarnation)
            .await
            .unwrap(),
        BindOutcome::AlreadyBound
    );
    assert_eq!(
        fixture.root().snapshot(&prefix).await.revision,
        revision,
        "replay performs no write"
    );

    // Stale membership still permits the permanent denial, which then blocks
    // every current and historical enrolment path.
    let live = b"/quervant/v1/control/nodes/0000000000000001/live";
    let live_lease = fixture.root().exact(live).await.unwrap().lease;
    fixture.root().try_revoke_lease(live_lease).await.unwrap();
    assert_eq!(
        successor
            .deny_node_enrollment(&config, node, incarnation)
            .await
            .unwrap(),
        DenialOutcome::Revoked
    );
    let denial = fixture
        .root()
        .exact(revoked_key(cid(), expected.principal_bytes()).as_slice())
        .await
        .unwrap();
    assert_eq!(
        denial.value,
        crate::enrollment::encode_denial(&expected).unwrap()
    );
    assert_eq!(denial.version, 1);
    assert_eq!(denial.lease, 0);
    assert_eq!(
        successor
            .enroll_node(&config, node, incarnation)
            .await
            .unwrap_err(),
        ControlError::Revoked
    );
    assert_eq!(
        fixture
            .root()
            .exact(count_key(cid()).as_slice())
            .await
            .unwrap()
            .value,
        crate::enrollment::encode_count(cid(), fixture.native(), 2).unwrap(),
        "replay and denial never advance the counter"
    );
    assert!(connector.forwards.load(Ordering::SeqCst) >= 2);
    fixture.finish().await;
}

// ---------------------------------------------------------------------------
// D05-A reserved desired and grant fences on real authenticated etcd.
// ---------------------------------------------------------------------------

fn writer_profile() -> NodeProfile {
    NodeProfile::new(
        NodeId::new(1).unwrap(),
        FailureDomain::new(1).unwrap(),
        RoleMask::BOTH,
        NodeCapacity::new(2, 2, 1, 12, 16).unwrap(),
    )
    .unwrap()
}

fn writer_advert() -> Advertisement {
    Advertisement::new(RoleMask::BOTH, 1, 0).unwrap()
}

fn shard_zero() -> LogicalShardId {
    RoutingTopology::new(1)
        .unwrap()
        .shard(cid(), IndexId::new(1).unwrap(), 0)
        .unwrap()
}

fn proposed_grant(
    shard: LogicalShardId,
    context: &crate::catalog::store::AllocationContext,
    node: NodeId,
    incarnation: Incarnation,
    assignment_revision: crate::control::AssignmentRevision,
) -> crate::catalog::codec::GrantAllocation {
    let generation = context.allocation.recovery_generation;
    let epoch = match context.allocation.highest_epoch {
        None => 1,
        Some(high) => high.checked_add(1).unwrap(),
    };
    let mut grant_id = [0u8; 16];
    grant_id[..8].copy_from_slice(&generation.to_be_bytes());
    grant_id[8..].copy_from_slice(&epoch.to_be_bytes());
    crate::catalog::codec::GrantAllocation::allocated(
        shard,
        generation,
        epoch,
        crate::catalog::codec::GrantRecord {
            grant_id,
            node: node.get(),
            incarnation: incarnation.get(),
            assignment_revision: assignment_revision.get(),
            schema_version: context.binding.schema_version.get(),
            schema_sha: context.binding.schema_sha,
            routing_shard_count: context.binding.routing.shard_count(),
            routing_hash_tag: context.binding.routing.hash_tag(),
            routing_version: context.binding.routing.routing_version(),
        },
    )
}

#[tokio::test]
#[ignore = "requires owned three-member etcd v3.6.17; run tests/etcd/run.sh"]
async fn enrollment_reserved_desired_and_grant_fences_on_real_etcd() {
    let mut fixture = ClusterFixture::start().await;
    let expected_entry = bootstrap_d02_with_entry(&fixture).await;
    bootstrap_control(fixture.endpoints(&fixture.pki.bootstrap))
        .await
        .expect("control bootstrap");
    let connector = EnrollmentFaultConnector::new(fixture.endpoints(&fixture.pki.coord_a));
    let mut coord = CoordinatorDriver::new(connector.clone(), CoordinatorId::new(1).unwrap());
    assert!(matches!(
        coord.tick().await.unwrap(),
        CoordinatorTick::Acquired { .. }
    ));
    coord.configure_node(writer_profile()).await.unwrap();
    coord
        .manage_index(
            IndexId::new(1).unwrap(),
            PlacementPolicy::new(1, 2, 3, 3, 4).unwrap(),
        )
        .await
        .unwrap();
    let mut agent = NodeAgent::new_with_expected_incarnation(
        fixture.endpoints(&fixture.pki.nodes[0]),
        NodeId::new(1).unwrap(),
        writer_advert(),
        Incarnation::new(1).unwrap(),
    );
    assert!(matches!(
        agent.tick().await.unwrap(),
        NodeTick::Registered { incarnation } if incarnation.get() == 1
    ));
    for _ in 0..8 {
        match coord.tick().await {
            Ok(CoordinatorTick::Changed { .. }) => break,
            Ok(_)
            | Err(ControlError::Conflict | ControlError::Unavailable | ControlError::Deadline) => {}
            Err(error) => panic!("unexpected coordinator tick: {error:?}"),
        }
    }

    let shard = shard_zero();
    let objects = FakeObjectStore::immutable();
    let pointer = PublicationPointer::initial(shard).encode().unwrap();
    objects.insert_raw(&pointer_key(shard).unwrap(), &pointer);
    let operation = ProvisioningOperationId::new(op(0x73));
    assert_eq!(
        coord
            .begin_provisioning(IndexId::new(1).unwrap(), expected_entry, operation)
            .await
            .unwrap(),
        BeginOutcome::Admitted
    );
    assert_eq!(
        coord
            .confirm_provisioning_shard(IndexId::new(1).unwrap(), operation, 0, &objects)
            .await
            .unwrap(),
        ConfirmOutcome::Confirmed
    );
    assert_eq!(
        coord
            .finish_provisioning(IndexId::new(1).unwrap(), operation, op(0x74), &objects)
            .await
            .unwrap(),
        FinishOutcome::Provisioned
    );

    let principal = "node-1";
    let leaf_seed = b"node-1-leaf";
    let config = config(&fixture, 1, principal, leaf_seed);
    fixture
        .provision_enrollment_grants(1, 1, &hex(principal.as_bytes()), &hex(&sha_of(leaf_seed)))
        .await;
    coord.bootstrap_enrollment(&config).await.unwrap();
    let node = NodeId::new(1).unwrap();
    let incarnation = Incarnation::new(1).unwrap();
    coord.enroll_node(&config, node, incarnation).await.unwrap();

    let backend = connector
        .connect(0, tokio::time::Instant::now() + Duration::from_secs(30))
        .await
        .unwrap();
    let mut store = Store::new(backend, cid(), fixture.native());
    let deadline = || tokio::time::Instant::now() + Duration::from_secs(30);
    let snapshot = store.snapshot(deadline(), None, None).await.unwrap();
    let context = store
        .allocation_context(deadline(), &snapshot, shard)
        .await
        .unwrap();
    let writer = snapshot
        .state
        .managed(IndexId::new(1).unwrap())
        .unwrap()
        .shards[0]
        .writer
        .unwrap();
    let proposal = proposed_grant(
        shard,
        &context,
        writer.node_id,
        writer.incarnation,
        writer.assignment_rev,
    );
    let proof = crate::enrollment::EnrollmentProofSet::prove(
        &mut store,
        deadline(),
        &config,
        &snapshot,
        &[(node, incarnation)],
    )
    .await
    .unwrap();
    let grant = store
        .d05_grant(deadline(), &snapshot, proof, shard, &proposal)
        .await
        .unwrap();
    grant.validate().unwrap();

    // A real allocation-domain write between the proof and submission
    // conflicts the complete grant transaction and remains the only write.
    let competing = {
        let mut competing = proposal.clone();
        let epoch = competing.highest_epoch.unwrap().checked_add(1).unwrap();
        competing.highest_epoch = Some(epoch);
        competing.grant.as_mut().unwrap().grant_id[8..].copy_from_slice(&epoch.to_be_bytes());
        competing.encode().unwrap()
    };
    assert_ne!(competing, proposal.encode().unwrap());
    let grant_key = crate::catalog::store::grant_key(shard);
    let before = fixture.root().snapshot(b"/quervant/v1/").await;
    fixture
        .root()
        .try_put(&grant_key, &competing)
        .await
        .unwrap();
    let mut submit = Store::new(
        connector
            .connect(0, tokio::time::Instant::now() + Duration::from_secs(30))
            .await
            .unwrap(),
        cid(),
        fixture.native(),
    );
    assert_eq!(
        submit
            .submit_enrollment(deadline(), grant, snapshot.revision)
            .await
            .unwrap(),
        crate::control::store::CommitOutcome::Conflict
    );
    let after = fixture.root().snapshot(b"/quervant/v1/").await;
    assert_eq!(
        after.records.get(&grant_key).unwrap().value,
        competing,
        "the intervening grant-domain write is the only persisted allocation"
    );
    assert_ne!(
        after.records.get(&grant_key).unwrap().value,
        proposal.encode().unwrap()
    );
    assert_eq!(
        after.records.get(&state_key()).map(|record| &record.value),
        before.records.get(&state_key()).map(|record| &record.value),
        "the losing grant transaction writes no desired state"
    );

    // The desired variant carries the complete ordered desired guard set.
    let snapshot = submit.snapshot(deadline(), None, None).await.unwrap();
    let proof = crate::enrollment::EnrollmentProofSet::prove(
        &mut submit,
        deadline(),
        &config,
        &snapshot,
        &[(node, incarnation)],
    )
    .await
    .unwrap();
    let mut next = snapshot.state.clone();
    next.state_rev = snapshot.state.next_state_revision().unwrap().get();
    next.last_writing_term = snapshot.term.term;
    let desired = submit.d05_desired(&snapshot, proof, &next).unwrap();
    desired.validate().unwrap();

    // A real D03 epoch-domain write conflicts the complete desired transaction
    // and the successor state is never written.
    let competing_epoch = vec![0x7f, 0x7f, 0x7f, 0x7f];
    let epoch = epoch_key(node);
    let before = fixture.root().snapshot(b"/quervant/v1/").await;
    let pre_state = before.records.get(&state_key()).unwrap().value.clone();
    fixture
        .root()
        .try_put(&epoch, &competing_epoch)
        .await
        .unwrap();
    let mut submit = Store::new(
        connector
            .connect(0, tokio::time::Instant::now() + Duration::from_secs(30))
            .await
            .unwrap(),
        cid(),
        fixture.native(),
    );
    assert_eq!(
        submit
            .submit_enrollment(deadline(), desired, snapshot.revision)
            .await
            .unwrap(),
        crate::control::store::CommitOutcome::Conflict
    );
    let after = fixture.root().snapshot(b"/quervant/v1/").await;
    assert_eq!(
        after.records.get(&epoch).unwrap().value,
        competing_epoch,
        "the intervening D03 epoch write remains"
    );
    assert_eq!(
        after.records.get(&state_key()).unwrap().value,
        pre_state,
        "the losing desired transaction writes no successor state"
    );
    fixture.finish().await;
}
