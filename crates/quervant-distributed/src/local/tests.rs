//! Deterministic native D05-B2 lifecycle and data-store witnesses.
//!
//! Every case uses the real private owner and the real scoped data-store wrapper
//! around a bounded recording [`ObjectStore`]. Independent observations are the
//! recording store's actual method entry and simultaneous-call counters, the
//! supervised task start and cleanup counters, retained [`PinGuard`]s and the
//! literal D05-B fixture arithmetic. No case asserts a state label as its only
//! evidence.

#![allow(clippy::too_many_lines)]

use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures::FutureExt;

use crate::catalog::{CatalogVersion, ClusterId, IndexId, RoutingTopology, SchemaVersion};
use crate::control::{
    Advertisement, AssignmentRevision, FailureDomain, ManagedIndexView, NodeCapacity, NodeView,
    ObservedReader, ReaderPlacementView, RoleMask, ShardPlacementView,
};
use quervant_objectstore::{
    ByteRange, ContentDescriptor, ContentDigest, ObjectKey, ObjectMetadata, ObjectStore,
    ObjectStoreCapabilities, ObjectStoreError, PutOutcome, PutPrecondition, TransferLimits,
};
use tokio::sync::{Semaphore, oneshot};
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;

use super::store::{CreditWaitHook, MAX_GET_BYTES};
use super::*;

const NATIVE: u64 = 0x0102_0304_0506_0708;
const MIB: u64 = 1024 * 1024;

// ---------------------------------------------------------------------------
// Fixtures.
// ---------------------------------------------------------------------------

fn cid() -> ClusterId {
    ClusterId::from_bytes([0x21; 16]).unwrap()
}

fn other_cid() -> ClusterId {
    ClusterId::from_bytes([0x22; 16]).unwrap()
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

fn policy_min() -> PlacementPolicy {
    PlacementPolicy::new(1, 1, 1, 1, 1).unwrap()
}

fn profile_both(readers: u8, writers: u8, bootstrap: u8) -> NodeProfile {
    NodeProfile::new(
        nid(1),
        FailureDomain::new(1).unwrap(),
        RoleMask::BOTH,
        NodeCapacity::new(readers, writers, bootstrap, 4096, 4096).unwrap(),
    )
    .unwrap()
}

fn share(rate_mib_s: u64, in_flight_calls: u64, queue_items: u64) -> NodeShare {
    NodeShare::new(
        4,
        2,
        2,
        queue_items,
        8192,
        16384,
        in_flight_calls,
        rate_mib_s,
        64,
    )
    .unwrap()
}

fn default_share() -> NodeShare {
    share(128, 8, 32)
}

fn catalog_view(cluster: ClusterId) -> crate::catalog::CatalogView {
    crate::catalog::CatalogView::new(cluster, NATIVE, 1, CatalogVersion::new(0)).unwrap()
}

fn live_node(profile: NodeProfile, incarnation: Incarnation) -> NodeView {
    NodeView {
        profile,
        mode: NodeMode::Enabled,
        last_incarnation: Some(incarnation),
        live_incarnation: Some(incarnation),
        advertisement: Some(Advertisement::new(profile.roles(), 1, 0).unwrap()),
        status: NodeStatus::Active,
    }
}

fn reader_view(assignment: Assignment) -> ReaderPlacementView {
    ReaderPlacementView {
        assignment,
        desired_mode: ReaderMode::Assign,
        observed: ObservedReader::NotObserved,
    }
}

/// One complete, otherwise eligible local world with one node and one index.
struct World {
    proof: Arc<TestProof>,
    roster: CapacityRoster,
    profile: NodeProfile,
    share: NodeShare,
    node: NodeId,
    incarnation: Incarnation,
    shard_count: u32,
    reader: Assignment,
    reader_b: Assignment,
    reader_c: Assignment,
    reader_d: Assignment,
    writer: Assignment,
    view: Arc<ControlView>,
    lease: LocalLeaseProof,
}

impl World {
    fn owner(&self) -> LocalOwner {
        LocalOwner::new(self.roster.clone(), self.node, self.proof.clone()).unwrap()
    }

    fn assignment(
        &self,
        shard: u32,
        role: AssignmentRole,
        node: NodeId,
        incarnation: Incarnation,
        revision: AssignmentRevision,
    ) -> Assignment {
        let shard = RoutingTopology::new(self.shard_count)
            .unwrap()
            .shard(cid(), IndexId::new(1).unwrap(), shard)
            .unwrap();
        Assignment::new(shard, role, node, incarnation, revision).unwrap()
    }
}

fn world_with(
    profile: NodeProfile,
    share: NodeShare,
    policy: PlacementPolicy,
    shard_count: u32,
) -> World {
    let cluster = cid();
    let incarnation = inc(1);
    let revision = rev(1);
    let node = profile.node_id();
    let routing = RoutingTopology::new(shard_count).unwrap();
    let index = IndexId::new(1).unwrap();
    let shard_id = |number: u32| routing.shard(cluster, index, number).unwrap();
    let reader = Assignment::new(
        shard_id(0),
        AssignmentRole::Reader,
        node,
        incarnation,
        revision,
    )
    .unwrap();
    let reader_b = Assignment::new(
        shard_id(1),
        AssignmentRole::Reader,
        node,
        incarnation,
        revision,
    )
    .unwrap();
    let reader_c = Assignment::new(
        shard_id(2),
        AssignmentRole::Reader,
        node,
        incarnation,
        revision,
    )
    .unwrap();
    let reader_d = Assignment::new(
        shard_id(3),
        AssignmentRole::Reader,
        node,
        incarnation,
        revision,
    )
    .unwrap();
    let writer = Assignment::new(
        shard_id(0),
        AssignmentRole::WriterIntent,
        node,
        incarnation,
        revision,
    )
    .unwrap();
    let readers = [reader, reader_b, reader_c, reader_d];
    let shards = (0..shard_count)
        .map(|number| ShardPlacementView {
            shard: shard_id(number),
            writer: (number == 0).then_some(writer),
            readers: match number {
                0..=3 => vec![reader_view(readers[number as usize])],
                _ => Vec::new(),
            },
            diagnostics: Vec::new(),
        })
        .collect();
    let view = Arc::new(ControlView {
        catalog_view: catalog_view(cluster),
        term: 1,
        leader: None,
        state_revision: 1,
        last_writing_term: 1,
        nodes: vec![live_node(profile, incarnation)],
        managed: vec![ManagedIndexView {
            index_id: index,
            schema_version: SchemaVersion::INITIAL,
            schema_sha: [0x11; 32],
            routing,
            policy,
            catalog_current: true,
            shards,
        }],
    });
    let lease = LocalLeaseProof::fixture(
        node,
        incarnation,
        Instant::now() + Duration::from_secs(3600),
    );
    let desired: Arc<[Assignment]> =
        Arc::from(vec![reader, reader_b, reader_c, reader_d, writer].into_boxed_slice());
    let proof = Arc::new(TestProof::new(Arc::clone(&view), desired, Some(lease)));
    let roster = CapacityRoster::new(
        cluster,
        NATIVE,
        vec![CapacityEntry::new(profile, share, 1, "/var/lib/quervant/node-1").unwrap()],
    )
    .unwrap();
    World {
        proof,
        roster,
        profile,
        share,
        node,
        incarnation,
        shard_count,
        reader,
        reader_b,
        reader_c,
        reader_d,
        writer,
        view,
        lease,
    }
}

fn world() -> World {
    world_with(profile_both(4, 2, 2), default_share(), policy_min(), 4)
}

struct TestProofState {
    view: Arc<ControlView>,
    desired: Arc<[Assignment]>,
    lease: Option<LocalLeaseProof>,
    fail: bool,
    observe_delay: Option<Duration>,
}

struct TestProof {
    state: Mutex<TestProofState>,
    observations: AtomicU32,
    observe_hook: Mutex<Option<Box<dyn FnOnce() + Send>>>,
}

impl TestProof {
    fn new(
        view: Arc<ControlView>,
        desired: Arc<[Assignment]>,
        lease: Option<LocalLeaseProof>,
    ) -> Self {
        Self {
            observations: AtomicU32::new(0),
            observe_hook: Mutex::new(None),
            state: Mutex::new(TestProofState {
                view,
                desired,
                lease,
                fail: false,
                observe_delay: None,
            }),
        }
    }

    fn set_view(&self, view: Arc<ControlView>) {
        self.state.lock().unwrap().view = view;
    }

    fn set_desired(&self, desired: Vec<Assignment>) {
        self.state.lock().unwrap().desired = Arc::from(desired.into_boxed_slice());
    }

    fn set_lease(&self, lease: Option<LocalLeaseProof>) {
        self.state.lock().unwrap().lease = lease;
    }

    fn set_fail(&self, fail: bool) {
        self.state.lock().unwrap().fail = fail;
    }

    fn observations(&self) -> u32 {
        self.observations.load(Ordering::SeqCst)
    }

    /// Delay the next proof observation by real time so a lease can expire
    /// between observation and the final commitment check.
    fn set_observe_delay(&self, delay: Option<Duration>) {
        self.state.lock().unwrap().observe_delay = delay;
    }

    fn set_observe_hook(&self, hook: impl FnOnce() + Send + 'static) {
        *self.observe_hook.lock().unwrap() = Some(Box::new(hook));
    }
}

impl LocalProofSource for TestProof {
    fn observe(&self) -> Result<ProofSnapshot, ProofFailure> {
        self.observations.fetch_add(1, Ordering::SeqCst);
        if let Some(hook) = self.observe_hook.lock().unwrap().take() {
            hook();
        }
        let delay = self.state.lock().unwrap().observe_delay;
        if let Some(delay) = delay {
            std::thread::sleep(delay);
        }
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

#[derive(Default)]
struct TaskLog {
    started: AtomicU32,
    cleanups: AtomicU32,
    fail_cleanup: AtomicBool,
}

type Cleanup = Box<dyn FnMut() -> Result<(), CleanupFailure> + Send + 'static>;

fn cleanup_runner(log: &Arc<TaskLog>) -> Cleanup {
    let log = Arc::clone(log);
    Box::new(move || {
        log.cleanups.fetch_add(1, Ordering::SeqCst);
        if log.fail_cleanup.load(Ordering::SeqCst) {
            Err(CleanupFailure)
        } else {
            Ok(())
        }
    })
}

fn immediate_work(log: &Arc<TaskLog>, outcome: OpenOutcome) -> OpenWork {
    let body_log = Arc::clone(log);
    OpenWork::new(
        Box::new(move |_scope| {
            Box::pin(async move {
                body_log.started.fetch_add(1, Ordering::SeqCst);
                outcome
            })
        }),
        cleanup_runner(log),
    )
}

struct ParkedTask {
    work: OpenWork,
    started: oneshot::Receiver<()>,
    release: oneshot::Sender<()>,
    log: Arc<TaskLog>,
}

fn parked_work(log: &Arc<TaskLog>, outcome: OpenOutcome) -> ParkedTask {
    let (started_tx, started) = oneshot::channel();
    let (release, release_rx) = oneshot::channel();
    let body_log = Arc::clone(log);
    let work = OpenWork::new(
        Box::new(move |_scope| {
            Box::pin(async move {
                body_log.started.fetch_add(1, Ordering::SeqCst);
                let _ = started_tx.send(());
                let _ = release_rx.await;
                outcome
            })
        }),
        cleanup_runner(log),
    );
    ParkedTask {
        work,
        started,
        release,
        log: Arc::clone(log),
    }
}

/// A one-shot synchronous seam for a blocking dispatch or proof observation.
/// The test task advances Tokio's paused clock only after the seam is reached.
fn blocking_boundary() -> (
    impl FnOnce() + Send + 'static,
    oneshot::Receiver<()>,
    std::sync::mpsc::Sender<()>,
) {
    let (arrived_tx, arrived_rx) = oneshot::channel();
    let (release_tx, release_rx) = std::sync::mpsc::channel();
    let hook = move || {
        arrived_tx.send(()).expect("boundary observer alive");
        release_rx.recv().expect("boundary release sent");
    };
    (hook, arrived_rx, release_tx)
}

impl ParkedTask {
    /// Dispatch the parked body and wait until it has actually started.
    async fn start(
        self,
        owner: &LocalOwner,
    ) -> (LocalOperationId, oneshot::Sender<()>, Arc<TaskLog>) {
        let id = owner
            .dispatch_next(self.work)
            .expect("parked dispatch admitted")
            .expect("queued operation present");
        self.started.await.expect("task started");
        (id, self.release, self.log)
    }
}

/// One parked opening body that hands back the exact scope it observed.
struct ProbeTask {
    work: OpenWork,
    started: oneshot::Receiver<OperationScope>,
    release: oneshot::Sender<()>,
    log: Arc<TaskLog>,
}

fn probe_work(log: &Arc<TaskLog>, outcome: OpenOutcome) -> ProbeTask {
    let (started_tx, started) = oneshot::channel();
    let (release, release_rx) = oneshot::channel();
    let body_log = Arc::clone(log);
    let work = OpenWork::new(
        Box::new(move |scope| {
            let _ = started_tx.send(scope);
            Box::pin(async move {
                body_log.started.fetch_add(1, Ordering::SeqCst);
                let _ = release_rx.await;
                outcome
            })
        }),
        cleanup_runner(log),
    );
    ProbeTask {
        work,
        started,
        release,
        log: Arc::clone(log),
    }
}

impl ProbeTask {
    async fn start(
        self,
        owner: &LocalOwner,
    ) -> (
        LocalOperationId,
        OperationScope,
        oneshot::Sender<()>,
        Arc<TaskLog>,
    ) {
        let id = owner
            .dispatch_next(self.work)
            .expect("probed dispatch admitted")
            .expect("queued operation present");
        let scope = self.started.await.expect("task started");
        assert_eq!(scope.id(), id);
        (id, scope, self.release, self.log)
    }
}

fn reincarnate(assignment: Assignment, incarnation: Incarnation) -> Assignment {
    Assignment::new(
        assignment.shard(),
        assignment.role(),
        assignment.node_id(),
        incarnation,
        assignment.assignment_revision(),
    )
    .unwrap()
}

/// Advertise a new live/durable incarnation while deliberately leaving the old
/// desired assignments and old lease in place.
fn advertise_incarnation(world: &World, incarnation: Incarnation) {
    let mut view = (*world.view).clone();
    view.nodes = vec![live_node(world.profile, incarnation)];
    world.proof.set_view(Arc::new(view));
}

/// Produce one coherent rollover: live membership, desired assignments and the
/// local lease all move to the new incarnation.
fn rollover_incarnation(world: &World, incarnation: Incarnation) {
    let mut view = (*world.view).clone();
    view.nodes = vec![live_node(world.profile, incarnation)];
    let mut desired = Vec::new();
    for index in &mut view.managed {
        for shard in &mut index.shards {
            for reader in &mut shard.readers {
                reader.assignment = reincarnate(reader.assignment, incarnation);
                desired.push(reader.assignment);
            }
            shard.writer = shard.writer.map(|writer| {
                let writer = reincarnate(writer, incarnation);
                desired.push(writer);
                writer
            });
        }
    }
    world.proof.set_view(Arc::new(view));
    world.proof.set_desired(desired);
    world.proof.set_lease(Some(LocalLeaseProof::fixture(
        world.node,
        incarnation,
        Instant::now() + Duration::from_secs(3600),
    )));
}

/// Dispatch one immediate body and await its actual settlement.
async fn run_immediate(
    owner: &LocalOwner,
    log: &Arc<TaskLog>,
    outcome: OpenOutcome,
) -> LocalOperationId {
    let id = owner
        .dispatch_next(immediate_work(log, outcome))
        .expect("dispatch admitted")
        .expect("queued operation present");
    super::test_wait::wait_settled(owner, id, super::test_wait::LOCAL_WAIT_BOUND)
        .await
        .expect("settled");
    id
}

fn admitted(owner: &LocalOwner, assignment: Assignment) -> LocalOperationId {
    match owner.admit_operation(assignment).expect("admitted") {
        AdmitOutcome::Admitted(id) => id,
        AdmitOutcome::Coalesced(id) => panic!("unexpected coalesce of {id:?}"),
    }
}

fn assert_idle(owner: &LocalOwner) {
    let snapshot = owner.snapshot();
    assert_eq!(snapshot.records, 0, "no retained operation");
    assert_eq!(snapshot.queued, 0, "no queued operation");
    assert_eq!(snapshot.unsettled_tasks, 0, "no unsettled task");
    assert_eq!(snapshot.pins, 0, "no retained pin");
    assert_eq!(snapshot.held.memory_mib(), 0, "no retained memory charge");
    assert_eq!(
        snapshot.held.workspace_mib(),
        0,
        "no retained workspace charge"
    );
}

// ---------------------------------------------------------------------------
// T1: exact proof admission and per-identity refusal.
// ---------------------------------------------------------------------------

/// Apply one disputed proof mutation, prove the intended identity rule is the
/// first refusal, then restore only that proof and observe admission.
fn proof_case(expected: ProofFailure, apply: impl Fn(&World), restore: impl Fn(&World)) {
    let world = world();
    let owner = world.owner();
    apply(&world);
    assert_eq!(
        owner.admit_operation(world.reader).unwrap_err(),
        LocalError::Unproven(expected)
    );
    let snapshot = owner.snapshot();
    assert_eq!(snapshot.records, 0);
    assert_eq!(snapshot.queued, 0);
    assert_eq!(snapshot.tasks_started, 0);
    assert_eq!(snapshot.charge_scans, 0);
    restore(&world);
    assert!(matches!(
        owner.admit_operation(world.reader),
        Ok(AdmitOutcome::Admitted(_))
    ));
    assert_eq!(owner.snapshot().queued, 1);
}

#[test]
fn t01_exact_proof_admits_and_every_wrong_identity_is_refused() {
    let world = world();
    let owner = world.owner();
    assert!(matches!(
        owner.admit_operation(world.reader),
        Ok(AdmitOutcome::Admitted(_))
    ));

    proof_case(
        ProofFailure::WrongCluster,
        |world| {
            let mut view = (*world.view).clone();
            view.catalog_view = catalog_view(other_cid());
            world.proof.set_view(Arc::new(view));
        },
        |world| world.proof.set_view(Arc::clone(&world.view)),
    );

    // Wrong index/shard/role: the desired set no longer contains the exact
    // requested reader identity.
    proof_case(
        ProofFailure::NotDesired,
        |world| world.proof.set_desired(vec![world.reader_b, world.writer]),
        |world| {
            world.proof.set_desired(vec![
                world.reader,
                world.reader_b,
                world.reader_c,
                world.reader_d,
                world.writer,
            ]);
        },
    );

    // Absent desired assignment.
    proof_case(
        ProofFailure::NotDesired,
        |world| world.proof.set_desired(Vec::new()),
        |world| {
            world.proof.set_desired(vec![
                world.reader,
                world.reader_b,
                world.reader_c,
                world.reader_d,
                world.writer,
            ]);
        },
    );

    // A profile/share disagreement between configuration and the live view.
    proof_case(
        ProofFailure::ProfileMismatch,
        |world| {
            let other = NodeProfile::new(
                world.node,
                FailureDomain::new(1).unwrap(),
                RoleMask::BOTH,
                NodeCapacity::new(4, 2, 2, 2048, 4096).unwrap(),
            )
            .unwrap();
            let mut view = (*world.view).clone();
            view.nodes = vec![live_node(other, world.incarnation)];
            world.proof.set_view(Arc::new(view));
        },
        |world| world.proof.set_view(Arc::clone(&world.view)),
    );

    // Expired local lease.
    proof_case(
        ProofFailure::LeaseExpired,
        |world| {
            world.proof.set_lease(Some(LocalLeaseProof::fixture(
                world.node,
                world.incarnation,
                Instant::now() - Duration::from_secs(1),
            )));
        },
        |world| world.proof.set_lease(Some(world.lease)),
    );

    // Missing live node.
    proof_case(
        ProofFailure::NodeNotLive,
        |world| {
            let mut view = (*world.view).clone();
            view.nodes[0].status = NodeStatus::Draining;
            world.proof.set_view(Arc::new(view));
        },
        |world| world.proof.set_view(Arc::clone(&world.view)),
    );

    // Missing live incarnation with a durable last incarnation.
    proof_case(
        ProofFailure::NodeNotLive,
        |world| {
            let mut view = (*world.view).clone();
            view.nodes[0].live_incarnation = None;
            world.proof.set_view(Arc::new(view));
        },
        |world| world.proof.set_view(Arc::clone(&world.view)),
    );

    // Missing advertisement.
    proof_case(
        ProofFailure::NodeNotLive,
        |world| {
            let mut view = (*world.view).clone();
            view.nodes[0].advertisement = None;
            world.proof.set_view(Arc::new(view));
        },
        |world| world.proof.set_view(Arc::clone(&world.view)),
    );

    // Incarnation disagreement.
    proof_case(
        ProofFailure::IncarnationChanged,
        |world| {
            let mut view = (*world.view).clone();
            view.nodes[0].live_incarnation = Some(inc(2));
            world.proof.set_view(Arc::new(view));
        },
        |world| world.proof.set_view(Arc::clone(&world.view)),
    );

    // Lost advertised role.
    proof_case(
        ProofFailure::RoleNotAdvertised,
        |world| {
            let mut view = (*world.view).clone();
            view.nodes[0].advertisement = Some(Advertisement::new(RoleMask::READER, 1, 0).unwrap());
            world.proof.set_view(Arc::new(view));
        },
        |world| world.proof.set_view(Arc::clone(&world.view)),
    );

    // Core format mismatch.
    proof_case(
        ProofFailure::FormatMismatch,
        |world| {
            let mut view = (*world.view).clone();
            view.nodes[0].advertisement = Some(Advertisement::new(RoleMask::BOTH, 2, 0).unwrap());
            world.proof.set_view(Arc::new(view));
        },
        |world| world.proof.set_view(Arc::clone(&world.view)),
    );

    // Source failure is never a positive readiness claim.
    proof_case(
        ProofFailure::SourceUnavailable,
        |world| world.proof.set_fail(true),
        |world| world.proof.set_fail(false),
    );

    // An absent live node observation.
    proof_case(
        ProofFailure::UnknownNode,
        |world| {
            let mut view = (*world.view).clone();
            view.nodes.clear();
            world.proof.set_view(Arc::new(view));
        },
        |world| world.proof.set_view(Arc::clone(&world.view)),
    );

    // A missing local lease proof.
    proof_case(
        ProofFailure::LeaseMissing,
        |world| world.proof.set_lease(None),
        |world| world.proof.set_lease(Some(world.lease)),
    );

    // The desired set contains the exact identity but the view no longer
    // carries its index/shard placement.
    proof_case(
        ProofFailure::UnknownPlacement,
        |world| {
            let mut view = (*world.view).clone();
            view.managed[0].shards.clear();
            world.proof.set_view(Arc::new(view));
        },
        |world| world.proof.set_view(Arc::clone(&world.view)),
    );

    // Wrong node, incarnation, role and revision are decided on the supplied
    // assignment itself, with the rest of the world untouched.
    let owner = world.owner();
    let wrong_node = world.assignment(
        world.reader.shard().shard(),
        AssignmentRole::Reader,
        nid(2),
        world.incarnation,
        rev(1),
    );
    assert_eq!(
        owner.admit_operation(wrong_node).unwrap_err(),
        LocalError::Unproven(ProofFailure::WrongNode)
    );
    let wrong_incarnation = world.assignment(
        world.reader.shard().shard(),
        AssignmentRole::Reader,
        world.node,
        inc(2),
        rev(1),
    );
    assert_eq!(
        owner.admit_operation(wrong_incarnation).unwrap_err(),
        LocalError::Unproven(ProofFailure::LeaseMismatch)
    );
    let wrong_role = world.assignment(
        1,
        AssignmentRole::WriterIntent,
        world.node,
        world.incarnation,
        rev(1),
    );
    assert_eq!(
        owner.admit_operation(wrong_role).unwrap_err(),
        LocalError::Unproven(ProofFailure::NotDesired)
    );
    let wrong_revision = world.assignment(
        world.reader.shard().shard(),
        AssignmentRole::Reader,
        world.node,
        world.incarnation,
        rev(2),
    );
    assert_eq!(
        owner.admit_operation(wrong_revision).unwrap_err(),
        LocalError::Unproven(ProofFailure::NotDesired)
    );
    assert_eq!(owner.snapshot().tasks_started, 0);
    assert_eq!(owner.snapshot().charge_scans, 0);
}

// ---------------------------------------------------------------------------
// T2: duplicate coalescing, stale generations and overflow.
// ---------------------------------------------------------------------------

#[tokio::test]
async fn t02_duplicate_and_stale_generations_never_install_or_release() {
    let world = world();
    let owner = world.owner();
    let first = admitted(&owner, world.reader);
    assert_eq!(first.generation(), 1);
    let snapshot = owner.snapshot();
    assert_eq!(snapshot.tasks_started, 0);
    assert_eq!(snapshot.charge_scans, 0);

    // A replayed identical observation coalesces with no generation, task or
    // physical charge scan.
    assert_eq!(
        owner.admit_operation(world.reader).unwrap(),
        AdmitOutcome::Coalesced(first)
    );
    let report = owner.reconcile();
    assert_eq!(report.released, 0);
    let report = owner.reconcile();
    assert_eq!(report.released, 0);
    let snapshot = owner.snapshot();
    assert_eq!(snapshot.records, 1);
    assert_eq!(snapshot.tasks_started, 0);
    assert_eq!(snapshot.charge_scans, 0);
    assert_eq!(snapshot.peak.reader_slots(), 0);

    // Cancellation followed by a late successful completion cannot install.
    let log = Arc::new(TaskLog::default());
    let parked = parked_work(&log, OpenOutcome::Opened);
    let (id, release, task_log) = parked.start(&owner).await;
    assert_eq!(id, first);
    assert_eq!(owner.operation(id).unwrap().phase, Phase::Opening);
    assert_eq!(owner.snapshot().peak.reader_slots(), 1);
    owner.cancel(id).unwrap();
    let cancelled = owner.operation(id).unwrap();
    assert_eq!(cancelled.phase, Phase::Retiring);
    assert!(!cancelled.settled);
    assert!(cancelled.charged());
    assert!(task_log.started.load(Ordering::SeqCst) > 0);
    release.send(()).unwrap();
    super::test_wait::wait_settled(&owner, id, super::test_wait::LOCAL_WAIT_BOUND)
        .await
        .unwrap();
    assert_eq!(log.cleanups.load(Ordering::SeqCst), 1);
    assert!(
        owner.operation(id).is_none(),
        "cancelled attempt released once"
    );
    assert_eq!(owner.snapshot().released, 1);

    // A genuinely new admission receives the next checked generation.
    let second = admitted(&owner, world.reader);
    assert_eq!(second.generation(), 2);
    assert_eq!(owner.operation(second).unwrap().phase, Phase::Queued);

    // A late completion for the released generation cannot install or release
    // the newer handle.
    owner.settle_for_test(first, OpenOutcome::Opened);
    assert_eq!(owner.operation(second).unwrap().phase, Phase::Queued);
    assert_eq!(owner.snapshot().records, 1);
    assert_eq!(owner.snapshot().released, 1);
    assert_eq!(
        owner.cancel(first).unwrap_err(),
        LocalError::UnknownOperation
    );
    assert_eq!(owner.operation(second).unwrap().phase, Phase::Queued);

    // Generation exhaustion is a typed refusal without wrap.
    owner.force_next_generation(u64::MAX);
    assert_eq!(
        owner.admit_operation(world.writer).unwrap_err(),
        LocalError::GenerationExhausted
    );
    assert_eq!(owner.snapshot().records, 1);
    assert_eq!(owner.operation(second).unwrap().generation, 2);
}

// ---------------------------------------------------------------------------
// T3: proof change between enqueue, dispatch and completion.
// ---------------------------------------------------------------------------

#[tokio::test]
async fn t03_proof_boundaries_never_activate_and_clean_only_owned_attempts() {
    let world = world();
    let owner = world.owner();
    let dispatch_log = Arc::new(TaskLog::default());
    admitted(&owner, world.reader);

    // Boundary 2: the proof changed between enqueue and dispatch.
    world.proof.set_desired(vec![world.reader_b, world.writer]);
    assert_eq!(
        owner
            .dispatch_next(immediate_work(&dispatch_log, OpenOutcome::Opened))
            .unwrap_err(),
        LocalError::Unproven(ProofFailure::NotDesired)
    );
    let snapshot = owner.snapshot();
    assert_eq!(snapshot.records, 0, "refused queued attempt discarded");
    assert_eq!(snapshot.tasks_started, 0);
    assert_eq!(snapshot.charge_scans, 0);
    assert_eq!(dispatch_log.started.load(Ordering::SeqCst), 0);

    // Restore the disputed proof and establish an unrelated active writer with
    // a retained pin.
    world.proof.set_desired(vec![
        world.reader,
        world.reader_b,
        world.reader_c,
        world.reader_d,
        world.writer,
    ]);
    let writer_log = Arc::new(TaskLog::default());
    admitted(&owner, world.writer);
    let writer_id = run_immediate(&owner, &writer_log, OpenOutcome::Opened).await;
    assert_eq!(owner.operation(writer_id).unwrap().phase, Phase::Active);
    let writer_pin = owner.pin(writer_id).unwrap();
    let writer_charge = owner.snapshot().held.memory_mib();
    assert_eq!(writer_charge, 1536, "writer policy minimum retained");

    // Boundary 3: the lease expires while the reader opening task is parked.
    let reader_log = Arc::new(TaskLog::default());
    let reader_id = admitted(&owner, world.reader);
    let parked = parked_work(&reader_log, OpenOutcome::Opened);
    let (id, release, _task_log) = parked.start(&owner).await;
    assert_eq!(id, reader_id);
    let reader_pin = owner.pin(id).unwrap();
    world.proof.set_lease(Some(LocalLeaseProof::fixture(
        world.node,
        world.incarnation,
        Instant::now() - Duration::from_secs(1),
    )));
    release.send(()).unwrap();
    super::test_wait::wait_settled(&owner, id, super::test_wait::LOCAL_WAIT_BOUND)
        .await
        .unwrap();
    let rejected = owner.operation(id).unwrap();
    assert_eq!(rejected.phase, Phase::Retiring);
    assert_eq!(rejected.outcome, Some(OperationOutcome::ProofRejected));
    assert_eq!(rejected.pins, 1);

    // An observed lease expiry at the final commitment is node-wide loss: the
    // unrelated writer is fenced too, and both charges stay retained until
    // settlement, the last pin and one verified cleanup each.
    assert!(owner.snapshot().admission_closed);
    let fenced_writer = owner.operation(writer_id).unwrap();
    assert_eq!(fenced_writer.phase, Phase::Retiring);
    assert_eq!(fenced_writer.outcome, Some(OperationOutcome::ProofRejected));
    assert_eq!(owner.snapshot().held.memory_mib(), writer_charge + 1024);
    assert_eq!(writer_log.cleanups.load(Ordering::SeqCst), 0);
    drop(reader_pin);
    assert!(owner.operation(id).is_none());
    assert_eq!(reader_log.cleanups.load(Ordering::SeqCst), 1);
    assert_eq!(owner.snapshot().held.memory_mib(), writer_charge);
    assert!(
        owner.operation(writer_id).is_some(),
        "the fenced writer charge is retained until its own cleanup"
    );
    drop(writer_pin);
    assert!(owner.operation(writer_id).is_none());
    assert_eq!(writer_log.cleanups.load(Ordering::SeqCst), 1);
    assert_idle(&owner);
    // A fenced owner cannot reopen; a fresh owner is required.
    assert_eq!(
        owner.admit_operation(world.reader).unwrap_err(),
        LocalError::AdmissionClosed
    );

    // A proof source failure at completion is likewise a refusal, never a
    // positive readiness claim.
    let failed_world = self::world();
    let failed_owner = failed_world.owner();
    let failed_log = Arc::new(TaskLog::default());
    admitted(&failed_owner, failed_world.reader);
    let parked = parked_work(&failed_log, OpenOutcome::Opened);
    let (id, release, _task_log) = parked.start(&failed_owner).await;
    let failed_pin = failed_owner.pin(id).unwrap();
    failed_world.proof.set_fail(true);
    release.send(()).unwrap();
    super::test_wait::wait_settled(&failed_owner, id, super::test_wait::LOCAL_WAIT_BOUND)
        .await
        .unwrap();
    let failed = failed_owner.operation(id).unwrap();
    assert_eq!(failed.phase, Phase::Retiring);
    assert_eq!(failed.outcome, Some(OperationOutcome::ProofRejected));
    assert!(failed_owner.snapshot().admission_closed);
    assert_eq!(failed_owner.snapshot().held.memory_mib(), 1024);
    assert_eq!(failed_log.cleanups.load(Ordering::SeqCst), 0);
    drop(failed_pin);
    assert!(failed_owner.operation(id).is_none());
    assert_eq!(failed_log.cleanups.load(Ordering::SeqCst), 1);
}

// ---------------------------------------------------------------------------
// T4: overlapping role/gate charges, queue bounds and fixed cluster totals.
// ---------------------------------------------------------------------------

fn disconnected_node(profile: NodeProfile) -> NodeView {
    NodeView {
        profile,
        mode: NodeMode::Enabled,
        last_incarnation: None,
        live_incarnation: None,
        advertisement: None,
        status: NodeStatus::NotObserved,
    }
}

#[tokio::test]
async fn t04_overlap_peaks_slots_gates_and_queue_bounds() {
    // Two-reader/one-writer node with one bootstrap and two shared
    // materialization slots; the finite queue holds exactly one item.
    let world = world_with(profile_both(2, 1, 1), share(128, 8, 1), policy_min(), 4);
    let owner = world.owner();
    let effective = owner.effective_capacity();
    assert_eq!(effective.reader_slots(), 2);
    assert_eq!(effective.writer_slots(), 1);
    assert_eq!(effective.bootstrap_slots(), 1);
    assert_eq!(effective.materialization_slots(), 2);
    assert_eq!(effective.memory_mib(), 8192);
    assert_eq!(effective.workspace_mib(), 16384);

    // One active reader with no open gates.
    let active_log = Arc::new(TaskLog::default());
    admitted(&owner, world.reader);
    let active = run_immediate(&owner, &active_log, OpenOutcome::Opened).await;
    assert_eq!(owner.operation(active).unwrap().phase, Phase::Active);

    // A retiring writer whose open task has not settled still holds its shared
    // materialization gate until actual settlement.
    let writer_log = Arc::new(TaskLog::default());
    admitted(&owner, world.writer);
    let writer_parked = parked_work(&writer_log, OpenOutcome::Opened);
    let (writer, writer_release, _) = writer_parked.start(&owner).await;
    owner.retire(writer).unwrap();
    let retiring = owner.operation(writer).unwrap();
    assert_eq!(retiring.phase, Phase::Retiring);
    assert!(!retiring.settled);

    // A bootstrapping reader opening concurrently.
    let opening_log = Arc::new(TaskLog::default());
    admitted(&owner, world.reader_b);
    let opening_parked = parked_work(&opening_log, OpenOutcome::Opened);
    let (opening, opening_release, _) = opening_parked.start(&owner).await;
    assert_eq!(owner.operation(opening).unwrap().phase, Phase::Opening);

    // Literal D05-B policy-minimum arithmetic at the overlap:
    //   2 readers x max(1,2)=2 MiB = 2048 MiB
    //   1 writer  x max(1,3)=3 MiB = 1536 MiB
    //   2 reader  x max(1,3)=3 MiB = 3072 MiB workspace
    //   1 writer  x max(1,4)=4 MiB = 2048 MiB workspace
    let snapshot = owner.snapshot();
    assert_eq!(snapshot.peak.reader_slots(), 2);
    assert_eq!(snapshot.peak.writer_slots(), 1);
    assert_eq!(snapshot.peak.bootstrap_slots(), 1);
    assert_eq!(snapshot.peak.materialization_slots(), 2);
    assert_eq!(snapshot.peak.memory_mib(), 3584);
    assert_eq!(snapshot.peak.workspace_mib(), 5120);
    assert_eq!(snapshot.held.reader_slots(), 2);
    assert_eq!(snapshot.held.writer_slots(), 1);
    assert_eq!(snapshot.held.bootstrap_slots(), 1);
    assert_eq!(snapshot.held.materialization_slots(), 2);
    assert_eq!(snapshot.held.memory_mib(), 3584);
    assert_eq!(snapshot.held.workspace_mib(), 5120);
    let peak = snapshot.peak;
    assert!(peak.reader_slots() <= owner.share().readers());
    assert!(peak.writer_slots() <= owner.share().writers());
    assert!(peak.materialization_slots() <= owner.share().materializations());
    assert!(peak.memory_mib() <= effective.memory_mib());
    assert!(peak.workspace_mib() <= effective.workspace_mib());

    // Fill the applicable reader slot and the queue exactly, then one over.
    let denied_scans = snapshot.charge_scans;
    admitted(&owner, world.reader_c);
    assert_eq!(
        owner
            .dispatch_next(immediate_work(
                &Arc::new(TaskLog::default()),
                OpenOutcome::Opened
            ))
            .unwrap_err(),
        LocalError::Capacity(CapacityDenial::ReaderSlots)
    );
    let denied = owner.snapshot();
    assert_eq!(denied.queued, 1, "denied reader waits in the finite queue");
    assert_eq!(denied.tasks_started, snapshot.tasks_started);
    assert_eq!(denied.charge_scans, denied_scans + 1);
    assert_eq!(
        denied.peak, peak,
        "a denied candidate never raises the peak"
    );
    assert_eq!(
        owner.admit_operation(world.reader_d).unwrap_err(),
        LocalError::QueueFull
    );

    // Settling the retired writer cannot make the queued reader start before
    // its own capacity is actually released.
    writer_release.send(()).unwrap();
    super::test_wait::wait_settled(&owner, writer, super::test_wait::LOCAL_WAIT_BOUND)
        .await
        .unwrap();
    assert!(owner.operation(writer).is_none());
    assert_eq!(owner.snapshot().held.writer_slots(), 0);
    assert_eq!(owner.snapshot().held.materialization_slots(), 1);
    assert_eq!(
        owner
            .dispatch_next(immediate_work(
                &Arc::new(TaskLog::default()),
                OpenOutcome::Opened
            ))
            .unwrap_err(),
        LocalError::Capacity(CapacityDenial::ReaderSlots)
    );

    // Completing and retiring the second reader releases its exact slot.
    opening_release.send(()).unwrap();
    super::test_wait::wait_settled(&owner, opening, super::test_wait::LOCAL_WAIT_BOUND)
        .await
        .unwrap();
    assert_eq!(owner.operation(opening).unwrap().phase, Phase::Active);
    owner.retire(opening).unwrap();
    assert!(owner.operation(opening).is_none());
    let admitted_id =
        run_immediate(&owner, &Arc::new(TaskLog::default()), OpenOutcome::Opened).await;
    assert_eq!(owner.operation(admitted_id).unwrap().phase, Phase::Active);
    let after = owner.snapshot();
    assert_eq!(after.held.reader_slots(), 2);
    assert_eq!(after.held.writer_slots(), 0);
    assert_eq!(after.held.bootstrap_slots(), 0);
    assert_eq!(after.held.materialization_slots(), 0);
    assert_eq!(after.held.memory_mib(), 2048);
    assert_eq!(after.held.workspace_mib(), 3072);
    assert!(after.peak.reader_slots() <= owner.share().readers());

    owner.retire(active).unwrap();
    owner.retire(admitted_id).unwrap();
    assert_idle(&owner);
}

#[test]
fn t04b_sixteen_entry_shares_and_cluster_totals_never_donate() {
    let entries = (1..=16)
        .map(|value| {
            let profile = NodeProfile::new(
                nid(value),
                FailureDomain::new(u32::try_from(value).unwrap()).unwrap(),
                RoleMask::BOTH,
                NodeCapacity::new(4, 2, 2, 4096, 4096).unwrap(),
            )
            .unwrap();
            CapacityEntry::new(
                profile,
                NodeShare::default(),
                value,
                format!("/var/lib/quervant/node-{value}"),
            )
            .unwrap()
        })
        .collect::<Vec<_>>();
    let roster = CapacityRoster::new(cid(), NATIVE, entries).unwrap();
    let totals = roster.totals();
    assert_eq!(totals.readers(), 16 * 4);
    assert_eq!(totals.writers(), 16 * 2);
    assert_eq!(totals.materializations(), 16 * 2);
    assert_eq!(totals.queue_items(), 16 * 32);
    assert_eq!(totals.memory_mib(), 16 * 8192);
    assert_eq!(totals.workspace_mib(), 16 * 16384);
    assert_eq!(totals.in_flight_calls(), 16 * 8);
    assert_eq!(totals.get_rate_mib_s(), 16 * 128);
    assert_eq!(totals.get_burst_mib(), 16 * 64);

    // An absent node keeps its reservation: the disconnected node view changes
    // no configured total and donates no share to the live node.
    let mut nodes = (1..=16)
        .map(|value| {
            let profile = roster.entry(nid(value)).unwrap().profile();
            live_node(*profile, inc(1))
        })
        .collect::<Vec<_>>();
    nodes[1] = disconnected_node(*roster.entry(nid(2)).unwrap().profile());
    let view = ControlView {
        catalog_view: catalog_view(cid()),
        term: 1,
        leader: None,
        state_revision: 1,
        last_writing_term: 1,
        nodes,
        managed: Vec::new(),
    };
    let prepared = roster.prepare(&view, Vec::new()).unwrap();
    assert_eq!(prepared.usage(nid(2)).unwrap().reader_slots(), 0);
    assert_eq!(roster.entry(nid(2)).unwrap().share().readers(), 4);
    assert_eq!(roster.totals().readers(), 64);
    let live = roster.effective_capacity(nid(1)).unwrap();
    assert_eq!(live.reader_slots(), 4);
    assert_eq!(live.memory_mib(), 8192);
    for entry in roster.entries() {
        let effective = entry.effective_capacity();
        assert!(effective.reader_slots() <= entry.share().readers());
        assert!(effective.writer_slots() <= entry.share().writers());
        assert!(effective.materialization_slots() <= entry.share().materializations());
        assert!(effective.memory_mib() <= entry.share().memory_mib());
        assert!(effective.workspace_mib() <= entry.share().workspace_mib());
        assert!(effective.in_flight_calls() <= entry.share().in_flight_calls());
        assert!(effective.get_burst_mib() == 64);
    }
}

// ---------------------------------------------------------------------------
// T5: cancellation, pins, deadline and owned cleanup.
// ---------------------------------------------------------------------------

#[tokio::test(start_paused = true)]
async fn t05_cancellation_pins_deadline_and_cleanup_release_once() {
    let world = world();

    // Cancel before reservation: no task, no charge, no cleanup.
    let owner = world.owner();
    let queued = admitted(&owner, world.reader);
    owner.cancel(queued).unwrap();
    assert!(owner.operation(queued).is_none());
    assert_idle(&owner);
    assert_eq!(
        owner.cancel(queued).unwrap_err(),
        LocalError::UnknownOperation
    );

    // Cancel after acquisition while the task and the last pin are retained.
    let log = Arc::new(TaskLog::default());
    admitted(&owner, world.reader);
    let parked = parked_work(&log, OpenOutcome::Opened);
    let (id, release, _) = parked.start(&owner).await;
    let pin = owner.pin(id).unwrap();
    owner.cancel(id).unwrap();
    let cancelled = owner.operation(id).unwrap();
    assert_eq!(cancelled.phase, Phase::Retiring);
    assert_eq!(cancelled.pins, 1);
    assert!(!cancelled.settled);
    assert!(cancelled.charged());

    // A late completion cannot install or clean while the pin is retained.
    release.send(()).unwrap();
    super::test_wait::wait_settled(&owner, id, super::test_wait::LOCAL_WAIT_BOUND)
        .await
        .unwrap();
    let settled = owner.operation(id).unwrap();
    assert_eq!(settled.phase, Phase::Retiring);
    assert_eq!(settled.outcome, Some(OperationOutcome::Cancelled));
    assert_eq!(settled.pins, 1);
    assert_eq!(log.cleanups.load(Ordering::SeqCst), 0);
    assert_eq!(owner.snapshot().held.memory_mib(), 1024);

    // A same-identity replay while the old handle is retained is not an
    // eligible duplicate: the retained retiring record returns its typed
    // cancellation without allocating a new generation.
    assert_eq!(
        owner.admit_operation(world.reader).unwrap_err(),
        LocalError::Cancelled(id)
    );

    // Cleanup retry cannot bypass an unsettled task or a retained pin.
    assert_eq!(
        owner.retry_cleanup(id).unwrap_err(),
        LocalError::CleanupPending(id)
    );

    // The last pin release performs exactly one owned cleanup and release.
    drop(pin);
    assert!(owner.operation(id).is_none());
    assert_eq!(log.cleanups.load(Ordering::SeqCst), 1);
    assert_eq!(owner.snapshot().released, 1);
    assert_eq!(owner.cancel(id).unwrap_err(), LocalError::UnknownOperation);
    assert_idle(&owner);

    // A subsequent admission is possible with no leaked task or reservation,
    // and receives a fresh generation.
    let replacement = admitted(&owner, world.reader);
    assert_eq!(replacement.generation(), id.generation() + 1);
    let replacement_log = Arc::new(TaskLog::default());
    let replacement_id = run_immediate(&owner, &replacement_log, OpenOutcome::Opened).await;
    assert_eq!(
        owner.operation(replacement_id).unwrap().phase,
        Phase::Active
    );
    owner.retire(replacement_id).unwrap();
    assert_idle(&owner);

    // Injected cleanup failure quarantines admission and keeps the charge.
    let failing_owner = world.owner();
    let failing_log = Arc::new(TaskLog::default());
    admitted(&failing_owner, world.reader);
    let active = run_immediate(&failing_owner, &failing_log, OpenOutcome::Opened).await;
    assert_eq!(
        failing_owner.operation(active).unwrap().phase,
        Phase::Active
    );
    failing_log.fail_cleanup.store(true, Ordering::SeqCst);
    assert_eq!(
        failing_owner.retire(active).unwrap_err(),
        LocalError::CleanupPending(active)
    );
    let quarantined = failing_owner.snapshot();
    assert!(quarantined.cleanup_pending);
    assert_eq!(
        failing_owner.pending_cleanup(world.reader),
        Some(active),
        "failed cleanup retains the exact pending record"
    );
    assert_eq!(quarantined.records, 1);
    assert_eq!(quarantined.held.memory_mib(), 1024);
    assert_eq!(
        failing_owner.admit_operation(world.writer).unwrap_err(),
        LocalError::CleanupPending(active)
    );
    assert_eq!(
        failing_owner.retry_cleanup(active).unwrap_err(),
        LocalError::CleanupPending(active)
    );
    assert_eq!(
        failing_owner.pending_cleanup(world.reader),
        Some(active),
        "refused retry keeps the same pending record"
    );
    assert_eq!(failing_log.cleanups.load(Ordering::SeqCst), 2);

    // Retrying the same owned cleanup succeeds and releases exactly once.
    failing_log.fail_cleanup.store(false, Ordering::SeqCst);
    failing_owner.retry_cleanup(active).unwrap();
    super::test_wait::wait_released(&failing_owner, active, super::test_wait::LOCAL_WAIT_BOUND)
        .await
        .unwrap();
    assert_eq!(failing_owner.pending_cleanup(world.reader), None);
    assert!(failing_owner.operation(active).is_none());
    assert_eq!(failing_log.cleanups.load(Ordering::SeqCst), 3);
    assert_eq!(failing_owner.snapshot().released, 1);
    assert!(!failing_owner.snapshot().cleanup_pending);
    assert!(matches!(
        failing_owner.admit_operation(world.writer),
        Ok(AdmitOutcome::Admitted(_))
    ));
    assert_eq!(
        failing_owner.retry_cleanup(active).unwrap_err(),
        LocalError::UnknownOperation
    );

    // The bounded 120-second open deadline requests cancellation, reports a
    // typed pending outcome and never asserts termination.
    let deadline_owner = world.owner();
    let deadline_log = Arc::new(TaskLog::default());
    admitted(&deadline_owner, world.reader);
    let parked = parked_work(&deadline_log, OpenOutcome::Opened);
    let (deadline_id, deadline_release, _) = parked.start(&deadline_owner).await;
    tokio::time::advance(OPEN_DEADLINE).await;
    let report = deadline_owner.reconcile();
    assert_eq!(report.deadlines, 1);
    assert_eq!(report.pending, 1);
    assert_eq!(report.released, 0);
    let pending = deadline_owner.operation(deadline_id).unwrap();
    assert_eq!(pending.phase, Phase::Retiring);
    assert_eq!(pending.outcome, Some(OperationOutcome::Deadline));
    assert!(!pending.settled);
    assert_eq!(deadline_owner.snapshot().held.memory_mib(), 1024);
    deadline_release.send(()).unwrap();
    super::test_wait::wait_settled(
        &deadline_owner,
        deadline_id,
        super::test_wait::LOCAL_WAIT_BOUND,
    )
    .await
    .unwrap();
    assert!(deadline_owner.operation(deadline_id).is_none());
    assert_eq!(deadline_log.cleanups.load(Ordering::SeqCst), 1);
    assert_eq!(deadline_owner.snapshot().released, 1);
    assert!(!deadline_owner.snapshot().admission_closed);
    let after_deadline = admitted(&deadline_owner, world.reader);
    assert_eq!(after_deadline.generation(), deadline_id.generation() + 1);
}

#[tokio::test(start_paused = true)]
async fn t05_split_cancel_request_and_release_preserve_exact_behavior() {
    let world = world();
    let owner = world.owner();
    let log = Arc::new(TaskLog::default());
    admitted(&owner, world.reader);
    let id = run_immediate(&owner, &log, OpenOutcome::Opened).await;
    assert_eq!(owner.operation(id).unwrap().phase, Phase::Active);
    assert_eq!(log.cleanups.load(Ordering::SeqCst), 0);

    // The state-only request retires the exact record under the owner lock and
    // retains its charge without invoking owned cleanup.
    assert!(owner.request_cancel(id).unwrap());
    let retiring = owner.operation(id).unwrap();
    assert_eq!(retiring.phase, Phase::Retiring);
    assert_eq!(retiring.outcome, Some(OperationOutcome::Cancelled));
    assert!(retiring.charged());
    assert_eq!(log.cleanups.load(Ordering::SeqCst), 0);
    assert_eq!(owner.snapshot().held.memory_mib(), 1024);

    // The release-driving phase performs owned cleanup and releases once; a
    // repeated drive for the released identity is an idempotent no-op.
    owner.drive_release_after_cancel(id).unwrap();
    assert!(owner.operation(id).is_none());
    assert_eq!(log.cleanups.load(Ordering::SeqCst), 1);
    assert_eq!(owner.snapshot().released, 1);
    assert_idle(&owner);
    owner.drive_release_after_cancel(id).unwrap();
    assert_eq!(log.cleanups.load(Ordering::SeqCst), 1);

    // A queued reservation is discarded by the request with no release phase.
    let queued = admitted(&owner, world.reader);
    assert!(!owner.request_cancel(queued).unwrap());
    assert!(owner.operation(queued).is_none());
    assert_eq!(log.cleanups.load(Ordering::SeqCst), 1);
    assert_idle(&owner);
    assert_eq!(
        owner.request_cancel(queued).unwrap_err(),
        LocalError::UnknownOperation
    );

    // Public cancel keeps its external behavior through the same split.
    admitted(&owner, world.reader);
    let second = run_immediate(&owner, &log, OpenOutcome::Opened).await;
    owner.cancel(second).unwrap();
    assert!(owner.operation(second).is_none());
    assert_eq!(log.cleanups.load(Ordering::SeqCst), 2);
    assert_idle(&owner);
    let queued_public = admitted(&owner, world.reader);
    owner.cancel(queued_public).unwrap();
    assert!(owner.operation(queued_public).is_none());
    assert_eq!(log.cleanups.load(Ordering::SeqCst), 2);
    assert_idle(&owner);
}

// ---------------------------------------------------------------------------
// T8: empty, bounded queue, closure ordering and typed pending outcomes.
// ---------------------------------------------------------------------------

#[tokio::test(start_paused = true)]
async fn t08_empty_queue_bounds_and_event_order_are_bounded() {
    // Empty owner: no operation, no charge scan, no task, idempotent closure.
    let world = world();
    let owner = world.owner();
    let report = owner.reconcile();
    assert_eq!(report, ReconcileReport::default());
    let empty_log = Arc::new(TaskLog::default());
    assert_eq!(
        owner
            .dispatch_next(immediate_work(&empty_log, OpenOutcome::Opened))
            .unwrap(),
        None
    );
    assert_eq!(empty_log.started.load(Ordering::SeqCst), 0);
    assert_eq!(owner.snapshot().charge_scans, 0);
    assert_eq!(owner.begin_drain(), DrainOutcome::Complete);
    assert_eq!(owner.begin_drain(), DrainOutcome::Complete);
    assert_eq!(owner.shutdown(), DrainOutcome::Complete);
    assert_eq!(owner.shutdown(), DrainOutcome::Complete);

    // Exact queue limit and one over. A full queue is discarded immediately by
    // drain/revocation and never delays closure.
    let bounded = world_with(profile_both(4, 2, 2), share(128, 8, 1), policy_min(), 4);
    let bounded_owner = bounded.owner();
    admitted(&bounded_owner, bounded.reader);
    assert_eq!(
        bounded_owner.admit_operation(bounded.reader_b).unwrap_err(),
        LocalError::QueueFull
    );
    assert_eq!(bounded_owner.begin_drain(), DrainOutcome::Complete);
    assert_idle(&bounded_owner);
    assert_eq!(
        bounded_owner.admit_operation(bounded.reader_b).unwrap_err(),
        LocalError::AdmissionClosed
    );

    // Revocation with a full queue: losing the desired placement discards the
    // queued item without needing queue space.
    let revoked = bounded.owner();
    admitted(&revoked, bounded.reader);
    bounded.proof.set_desired(Vec::new());
    let report = revoked.reconcile();
    assert_eq!(report.pending, 0);
    assert_idle(&revoked);
    // The node itself is still live, so admission can accept a restored desire.
    bounded.proof.set_desired(vec![bounded.reader_b]);
    assert!(matches!(
        revoked.admit_operation(bounded.reader_b),
        Ok(AdmitOutcome::Admitted(_))
    ));

    // Shutdown with a retained pin is a typed pending outcome; settlement and
    // verified cleanup are required before release.
    let pinned = world.owner();
    let pinned_log = Arc::new(TaskLog::default());
    admitted(&pinned, world.writer);
    let active = run_immediate(&pinned, &pinned_log, OpenOutcome::Opened).await;
    let pin = pinned.pin(active).unwrap();
    match pinned.shutdown() {
        DrainOutcome::Pending {
            outstanding,
            cleanup_pending,
        } => {
            assert_eq!(outstanding, 1);
            assert!(!cleanup_pending);
        }
        DrainOutcome::Complete => panic!("pinned operation must remain outstanding"),
    }
    assert_eq!(
        pinned.admit_operation(world.reader).unwrap_err(),
        LocalError::AdmissionClosed
    );
    assert_eq!(pinned_log.cleanups.load(Ordering::SeqCst), 0);
    drop(pin);
    assert!(pinned.operation(active).is_none());
    assert_eq!(pinned_log.cleanups.load(Ordering::SeqCst), 1);
    assert_eq!(pinned.shutdown(), DrainOutcome::Complete);

    // A dispatched store call that is still unresolved is also a typed pending
    // outcome: shutdown retains its permit and the operation charge until the
    // inner call settles, then the last pin and verified cleanup release once.
    let store_world = self::world();
    let store_owner = store_world.owner();
    admitted(&store_owner, store_world.reader);
    let store_log = Arc::new(TaskLog::default());
    let store_id = run_immediate(&store_owner, &store_log, OpenOutcome::Opened).await;
    let store_pin = store_owner.pin(store_id).unwrap();
    let store_scope = store_owner.store_scope(store_id).unwrap();
    let inner = RecordingStore::parked(ObjectStoreCapabilities::IMMUTABLE_BASELINE);
    let wrapped = Arc::new(store_scope.wrap(Arc::clone(&inner)));
    let call = tokio::spawn({
        let wrapped = Arc::clone(&wrapped);
        async move { wrapped.get(&key("s/get"), None, &limits(0)).await }
    });
    inner.wait_until(|store| store.entered() == 1).await;
    match store_owner.shutdown() {
        DrainOutcome::Pending {
            outstanding,
            cleanup_pending,
        } => {
            assert_eq!(outstanding, 1);
            assert!(!cleanup_pending);
        }
        DrainOutcome::Complete => panic!("dispatched call must remain outstanding"),
    }
    assert_eq!(inner.active(), 1, "permit retained until inner settlement");
    inner.release(1);
    assert!(matches!(
        call.await.unwrap(),
        Err(ObjectStoreError::Cancelled)
    ));
    assert_eq!(store_log.cleanups.load(Ordering::SeqCst), 0);
    drop(store_pin);
    assert_eq!(store_log.cleanups.load(Ordering::SeqCst), 1);
    assert_eq!(store_owner.shutdown(), DrainOutcome::Complete);

    // Bounded determinism: every ordering of retire, reconcile and drain ends
    // with exactly one cleanup and one release.
    let orders = [
        [0_u8, 1, 2],
        [0, 2, 1],
        [1, 0, 2],
        [1, 2, 0],
        [2, 0, 1],
        [2, 1, 0],
    ];
    for order in orders {
        let case_world = self::world();
        let owner = case_world.owner();
        let log = Arc::new(TaskLog::default());
        admitted(&owner, case_world.reader);
        let parked = parked_work(&log, OpenOutcome::Opened);
        let (id, release, _) = parked.start(&owner).await;
        for step in order {
            match step {
                0 => owner.retire(id).unwrap(),
                1 => {
                    owner.reconcile();
                }
                _ => {
                    let _ = owner.begin_drain();
                }
            }
        }
        release.send(()).unwrap();
        super::test_wait::wait_settled(&owner, id, super::test_wait::LOCAL_WAIT_BOUND)
            .await
            .unwrap();
        owner.reconcile();
        assert!(owner.operation(id).is_none(), "order {order:?} released");
        assert_eq!(log.cleanups.load(Ordering::SeqCst), 1, "order {order:?}");
        assert_eq!(owner.snapshot().released, 1, "order {order:?}");
        assert_idle(&owner);
    }
}

// ---------------------------------------------------------------------------
// A bounded recording `ObjectStore` used as the real wrapper target.
// ---------------------------------------------------------------------------

#[derive(Clone, Debug)]
struct EntryObservation {
    method: CallMethod,
    key: ObjectKey,
    count: u32,
    instant: Instant,
}

#[derive(Clone, Debug)]
struct LastEntry {
    key: ObjectKey,
    count: u32,
    instant: Instant,
}

struct KeyEntryWatch {
    method: CallMethod,
    key: Option<ObjectKey>,
    sender: oneshot::Sender<EntryObservation>,
}

struct EntryWatch {
    receiver: oneshot::Receiver<EntryObservation>,
    seen: Option<EntryObservation>,
}

impl EntryWatch {
    fn try_observe(&mut self) -> Option<EntryObservation> {
        if self.seen.is_none() {
            match self.receiver.try_recv() {
                Ok(observation) => self.seen = Some(observation),
                Err(oneshot::error::TryRecvError::Empty | oneshot::error::TryRecvError::Closed) => {
                }
            }
        }
        self.seen.clone()
    }

    async fn wait_observation(&mut self) -> EntryObservation {
        if let Some(observation) = self.seen.clone() {
            return observation;
        }
        let observation = (&mut self.receiver)
            .await
            .expect("provider entry observation sender");
        self.seen = Some(observation.clone());
        observation
    }
}

struct RecordingStore {
    capabilities: ObjectStoreCapabilities,
    entered: AtomicU32,
    active: AtomicU32,
    peak: AtomicU32,
    get_bytes: AtomicU64,
    get_entries: AtomicU32,
    put_entries: AtomicU32,
    head_entries: AtomicU32,
    delete_entries: AtomicU32,
    fail_next: AtomicBool,
    gate: Option<Arc<Semaphore>>,
    changed: tokio::sync::Notify,
    entry_watch: Mutex<Option<KeyEntryWatch>>,
    last_entries: Mutex<[Option<LastEntry>; 4]>,
}

struct InFlight<'a>(&'a RecordingStore);

impl Drop for InFlight<'_> {
    fn drop(&mut self) {
        self.0.active.fetch_sub(1, Ordering::SeqCst);
        self.0.changed.notify_waiters();
    }
}

impl RecordingStore {
    fn new(capabilities: ObjectStoreCapabilities) -> Arc<Self> {
        Arc::new(Self {
            capabilities,
            entered: AtomicU32::new(0),
            active: AtomicU32::new(0),
            peak: AtomicU32::new(0),
            get_bytes: AtomicU64::new(0),
            get_entries: AtomicU32::new(0),
            put_entries: AtomicU32::new(0),
            head_entries: AtomicU32::new(0),
            delete_entries: AtomicU32::new(0),
            fail_next: AtomicBool::new(false),
            gate: None,
            changed: tokio::sync::Notify::new(),
            entry_watch: Mutex::new(None),
            last_entries: Mutex::new([None, None, None, None]),
        })
    }

    fn parked(capabilities: ObjectStoreCapabilities) -> Arc<Self> {
        Arc::new(Self {
            capabilities,
            entered: AtomicU32::new(0),
            active: AtomicU32::new(0),
            peak: AtomicU32::new(0),
            get_bytes: AtomicU64::new(0),
            get_entries: AtomicU32::new(0),
            put_entries: AtomicU32::new(0),
            head_entries: AtomicU32::new(0),
            delete_entries: AtomicU32::new(0),
            fail_next: AtomicBool::new(false),
            gate: Some(Arc::new(Semaphore::new(0))),
            changed: tokio::sync::Notify::new(),
            entry_watch: Mutex::new(None),
            last_entries: Mutex::new([None, None, None, None]),
        })
    }

    fn enter(&self) -> InFlight<'_> {
        let active = self.active.fetch_add(1, Ordering::SeqCst) + 1;
        self.peak.fetch_max(active, Ordering::SeqCst);
        self.entered.fetch_add(1, Ordering::SeqCst);
        self.changed.notify_waiters();
        InFlight(self)
    }

    /// Arm one one-shot provider-entry witness before the exact call is polled.
    fn watch_entry(&self, method: CallMethod, key: Option<&ObjectKey>) -> EntryWatch {
        let (sender, receiver) = oneshot::channel();
        let mut slot = self.entry_watch.lock().expect("entry watch lock");
        assert!(slot.is_none(), "a one-shot entry witness is already armed");
        *slot = Some(KeyEntryWatch {
            method,
            key: key.cloned(),
            sender,
        });
        EntryWatch {
            receiver,
            seen: None,
        }
    }

    fn observe_entry(&self, method: CallMethod, key: &ObjectKey) {
        let instant = Instant::now();
        let count = self.entry(method);
        {
            let mut latest = self.last_entries.lock().expect("entry state lock");
            latest[method.index()] = Some(LastEntry {
                key: key.clone(),
                count,
                instant,
            });
        }
        let sender = {
            let mut slot = self.entry_watch.lock().expect("entry watch lock");
            let matches = slot.as_ref().is_some_and(|watch| {
                watch.method == method && watch.key.as_ref().is_none_or(|expected| expected == key)
            });
            if matches {
                Some(slot.take().expect("matching entry watch").sender)
            } else {
                None
            }
        };
        if let Some(sender) = sender {
            let _ = sender.send(EntryObservation {
                method,
                key: key.clone(),
                count,
                instant,
            });
        }
    }

    fn latest_entry(&self, method: CallMethod) -> Option<LastEntry> {
        self.last_entries.lock().expect("entry state lock")[method.index()].clone()
    }

    fn diagnostic_state(&self) -> String {
        format!(
            "entered={} active={} peak={} get_bytes={} put_entries={} get_entries={} head_entries={} delete_entries={}",
            self.entered(),
            self.active(),
            self.peak(),
            self.get_bytes(),
            self.put_entries.load(Ordering::SeqCst),
            self.get_entries.load(Ordering::SeqCst),
            self.head_entries.load(Ordering::SeqCst),
            self.delete_entries.load(Ordering::SeqCst),
        )
    }

    async fn wait_until(&self, mut predicate: impl FnMut(&Self) -> bool) {
        self.try_wait_until(super::test_wait::LOCAL_WAIT_BOUND, &mut predicate)
            .await
            .unwrap_or_else(|error| panic!("{error}"));
    }

    async fn try_wait_until(
        &self,
        limit: std::time::Duration,
        predicate: &mut impl FnMut(&Self) -> bool,
    ) -> Result<(), String> {
        let mut deadline = super::test_wait::Deadline::new(limit);
        loop {
            let changed = self.changed.notified();
            tokio::pin!(changed);
            changed.as_mut().enable();
            if predicate(self) {
                return Ok(());
            }
            tokio::select! {
                biased;
                () = deadline.expired() => {
                    if predicate(self) {
                        return Ok(());
                    }
                    return Err(format!(
                        "RecordingStore::wait_until timed out after {limit:?}: operation=store_condition last_state={}",
                        self.diagnostic_state(),
                    ));
                }
                () = changed => {}
            }
        }
    }

    fn entry(&self, method: CallMethod) -> u32 {
        match method {
            CallMethod::Put => self.put_entries.load(Ordering::SeqCst),
            CallMethod::Get => self.get_entries.load(Ordering::SeqCst),
            CallMethod::Head => self.head_entries.load(Ordering::SeqCst),
            CallMethod::Delete => self.delete_entries.load(Ordering::SeqCst),
        }
    }

    async fn park(&self) {
        let gate = self.gate.clone();
        if let Some(gate) = gate {
            let permit = gate.acquire_owned().await.expect("recording gate open");
            // Consume the permit permanently so each explicit release admits
            // exactly one inner call and test ordering stays deterministic.
            permit.forget();
        }
    }

    fn release(&self, permits: u32) {
        if let Some(gate) = &self.gate {
            gate.add_permits(usize::try_from(permits).unwrap_or(usize::MAX));
            self.changed.notify_waiters();
        }
    }

    fn inject_failure(&self) {
        self.fail_next.store(true, Ordering::SeqCst);
    }

    fn entered(&self) -> u32 {
        self.entered.load(Ordering::SeqCst)
    }

    fn active(&self) -> u32 {
        self.active.load(Ordering::SeqCst)
    }

    fn peak(&self) -> u32 {
        self.peak.load(Ordering::SeqCst)
    }

    fn get_bytes(&self) -> u64 {
        self.get_bytes.load(Ordering::SeqCst)
    }

    fn maybe_fail(&self) -> Result<(), ObjectStoreError> {
        if self.fail_next.swap(false, Ordering::SeqCst) {
            Err(ObjectStoreError::Backend {
                detail: "injected store failure".to_owned(),
            })
        } else {
            Ok(())
        }
    }
}

impl ObjectStore for RecordingStore {
    fn capabilities(&self) -> ObjectStoreCapabilities {
        self.capabilities
    }

    async fn put(
        &self,
        key: &ObjectKey,
        _expected: &ContentDescriptor,
        _body: &[u8],
        _precondition: PutPrecondition,
        _limits: &TransferLimits,
    ) -> Result<PutOutcome, ObjectStoreError> {
        self.put_entries.fetch_add(1, Ordering::SeqCst);
        let _guard = self.enter();
        self.observe_entry(CallMethod::Put, key);
        self.park().await;
        self.maybe_fail()?;
        Ok(PutOutcome::Created)
    }

    async fn get(
        &self,
        key: &ObjectKey,
        _range: Option<ByteRange>,
        limits: &TransferLimits,
    ) -> Result<Vec<u8>, ObjectStoreError> {
        self.get_entries.fetch_add(1, Ordering::SeqCst);
        let _guard = self.enter();
        self.observe_entry(CallMethod::Get, key);
        self.park().await;
        self.get_bytes.fetch_add(limits.max_bytes, Ordering::SeqCst);
        self.maybe_fail()?;
        Ok(Vec::new())
    }

    async fn head(&self, key: &ObjectKey) -> Result<ObjectMetadata, ObjectStoreError> {
        self.head_entries.fetch_add(1, Ordering::SeqCst);
        let _guard = self.enter();
        self.observe_entry(CallMethod::Head, key);
        self.park().await;
        self.maybe_fail()?;
        Ok(ObjectMetadata::new(
            key.clone(),
            0,
            ContentDigest::sha256_v1(b""),
        ))
    }

    async fn delete(&self, key: &ObjectKey) -> Result<(), ObjectStoreError> {
        self.delete_entries.fetch_add(1, Ordering::SeqCst);
        let _guard = self.enter();
        self.observe_entry(CallMethod::Delete, key);
        self.park().await;
        self.maybe_fail()
    }
}

fn key(text: &str) -> ObjectKey {
    ObjectKey::parse(text).unwrap()
}

fn limits(bytes: u64) -> TransferLimits {
    TransferLimits::new(bytes)
}

async fn wait_operation_uncertain(owner: &LocalOwner, id: LocalOperationId) {
    super::test_wait::wait_uncertain(owner, id, super::test_wait::LOCAL_WAIT_BOUND)
        .await
        .unwrap_or_else(|error| panic!("{error}"));
}

async fn try_poll_until(
    stage: &str,
    operation: Option<LocalOperationId>,
    limit: Duration,
    mut condition: impl FnMut() -> bool,
    mut snapshot: impl FnMut() -> String,
) -> Result<(), String> {
    let mut deadline = super::test_wait::Deadline::new(limit);
    loop {
        if condition() {
            return Ok(());
        }
        tokio::select! {
            biased;
            () = deadline.expired() => {
                if condition() {
                    return Ok(());
                }
                return Err(format!(
                    "poll_until timed out after {limit:?}: operation={operation:?} stage={stage} expected=predicate final_state={}",
                    snapshot()
                ));
            }
            () = tokio::task::yield_now() => {}
        }
    }
}

async fn poll_until(
    stage: &str,
    operation: Option<LocalOperationId>,
    condition: impl FnMut() -> bool,
    snapshot: impl FnMut() -> String,
) {
    try_poll_until(
        stage,
        operation,
        Duration::from_secs(5),
        condition,
        snapshot,
    )
    .await
    .unwrap_or_else(|error| panic!("{error}"));
}

fn poll_pending<F: std::future::Future>(mut future: std::pin::Pin<&mut F>, label: &str) {
    let waker = std::task::Waker::noop();
    let mut context = std::task::Context::from_waker(waker);
    assert!(
        matches!(future.as_mut().poll(&mut context), std::task::Poll::Pending),
        "{label}: expected Pending at its synchronization boundary, but it was Ready"
    );
}

fn poll_ready<F: std::future::Future>(mut future: std::pin::Pin<&mut F>, label: &str) -> F::Output {
    let waker = std::task::Waker::noop();
    let mut context = std::task::Context::from_waker(waker);
    match future.as_mut().poll(&mut context) {
        std::task::Poll::Ready(output) => output,
        std::task::Poll::Pending => panic!(
            "{label}: expected Ready at its synchronization boundary, but it remained Pending"
        ),
    }
}

async fn advance_to_due(due: Instant, _stage: &str) {
    let now = Instant::now();
    if now < due {
        tokio::time::advance(due - now).await;
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct EarlyTransition {
    transition: &'static str,
    stage: String,
    observed_at: Instant,
    due: Instant,
    method: Option<CallMethod>,
    key: Option<String>,
    last_state: String,
}

impl std::fmt::Display for EarlyTransition {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            formatter,
            "{} before virtual due instant: stage={} key={} method={:?} observed_at={:?} due={:?} last_state={}",
            self.transition,
            self.stage,
            self.key.as_deref().unwrap_or("-"),
            self.method,
            self.observed_at,
            self.due,
            self.last_state,
        )
    }
}

struct StoreObserver<'a> {
    owner: &'a LocalOwner,
    store: &'a RecordingStore,
    method: CallMethod,
    key: &'a ObjectKey,
}

impl<'a> StoreObserver<'a> {
    fn new(
        owner: &'a LocalOwner,
        store: &'a RecordingStore,
        method: CallMethod,
        key: &'a ObjectKey,
    ) -> Self {
        Self {
            owner,
            store,
            method,
            key,
        }
    }

    fn diagnostic(&self, stage: &str, expected_entries: u32, due: Option<Instant>) -> String {
        format!(
            "key={} method={:?} stage={stage} expected_entries={expected_entries} expected_virtual_due={due:?} last_state={{{}}} owner_snapshot={:?} available_credit={} available_permits={}",
            self.key.as_str(),
            self.method,
            self.store.diagnostic_state(),
            self.owner.snapshot(),
            self.owner.available_get_credit(),
            self.owner.available_provider_calls(),
        )
    }

    fn assert_entry_count(&self, expected_entries: u32, stage: &str) {
        if self.store.entry(self.method) != expected_entries {
            panic!(
                "unexpected provider entry count: {}",
                self.diagnostic(stage, expected_entries, None)
            );
        }
    }

    fn assert_entry_at_or_after(&self, expected_entries: u32, due: Instant, stage: &str) {
        self.assert_entry_count(expected_entries, stage);
        let last = self
            .store
            .latest_entry(self.method)
            .expect("recorded provider entry");
        if last.count != expected_entries || last.instant < due {
            panic!(
                "provider entry before virtual due instant: observed_at={:?} due={due:?} last_entry={{key={}, count={}, instant={:?}}} {}",
                last.instant,
                last.key.as_str(),
                last.count,
                last.instant,
                self.diagnostic(stage, expected_entries, Some(due)),
            );
        }
    }

    async fn wait_entry_count(&self, expected_entries: u32, due: Instant, stage: &str) {
        let mut deadline = super::test_wait::Deadline::new(super::test_wait::LOCAL_WAIT_BOUND);
        loop {
            let changed = self.store.changed.notified();
            tokio::pin!(changed);
            changed.as_mut().enable();
            let actual = self.store.entry(self.method);
            if actual == expected_entries {
                return;
            }
            if actual > expected_entries {
                panic!(
                    "provider entered more times than expected: {}",
                    self.diagnostic(stage, expected_entries, Some(due))
                );
            }
            tokio::select! {
                () = changed => {}
                () = deadline.expired() => {
                    panic!(
                        "provider entry not observed within {:?}: {}",
                        super::test_wait::LOCAL_WAIT_BOUND,
                        self.diagnostic(stage, expected_entries, Some(due))
                    );
                }
            }
        }
    }

    fn early_entry_error(
        &self,
        stage: &str,
        expected_entries: u32,
        due: Instant,
        observation: &EntryObservation,
    ) -> EarlyTransition {
        EarlyTransition {
            transition: "provider entry",
            stage: stage.to_owned(),
            observed_at: observation.instant,
            due,
            method: Some(observation.method),
            key: Some(observation.key.as_str().to_owned()),
            last_state: self.diagnostic(stage, expected_entries, Some(due)),
        }
    }

    fn check_no_early_entry(
        &self,
        expected_entries: u32,
        due: Instant,
        stage: &str,
        watch: &mut EntryWatch,
    ) -> Result<(), Box<EarlyTransition>> {
        if let Some(observation) = watch.try_observe()
            && observation.instant < due
        {
            return Err(Box::new(self.early_entry_error(
                stage,
                expected_entries,
                due,
                &observation,
            )));
        }
        if self.store.entry(self.method) > expected_entries {
            let last = self
                .store
                .latest_entry(self.method)
                .expect("recorded provider entry");
            if last.instant < due {
                let observation = EntryObservation {
                    method: self.method,
                    key: last.key,
                    count: last.count,
                    instant: last.instant,
                };
                return Err(Box::new(self.early_entry_error(
                    stage,
                    expected_entries,
                    due,
                    &observation,
                )));
            }
        }
        Ok(())
    }

    async fn try_no_entry_before_due(
        &self,
        expected_entries: u32,
        due: Instant,
        watch: &mut EntryWatch,
        stage: &str,
        mut at_checkpoint: impl FnMut(),
    ) -> Result<(), Box<EarlyTransition>> {
        let start = Instant::now();
        assert!(
            start < due,
            "pre-due check starts at or after due: {}",
            self.diagnostic(stage, expected_entries, Some(due))
        );
        self.check_no_early_entry(expected_entries, due, stage, watch)?;
        let mut deadline = super::test_wait::Deadline::new(super::test_wait::LOCAL_WAIT_BOUND);
        let checkpoints = [
            due.checked_sub(Duration::from_millis(1)),
            due.checked_sub(Duration::from_micros(500)),
            Some(due),
        ];
        for checkpoint in checkpoints.into_iter().flatten() {
            if checkpoint <= Instant::now() {
                continue;
            }
            {
                let wait = watch.wait_observation();
                tokio::pin!(wait);
                tokio::select! {
                    observed = &mut wait => {
                        if observed.instant < due {
                            return Err(Box::new(self.early_entry_error(stage, expected_entries, due, &observed)));
                        }
                        return Ok(());
                    }
                    () = tokio::time::advance(checkpoint - Instant::now()) => {}
                    () = deadline.expired() => {
                        panic!(
                            "virtual provider-entry watch timed out in real time after {:?}: {}",
                            super::test_wait::LOCAL_WAIT_BOUND,
                            self.diagnostic(stage, expected_entries, Some(due)),
                        );
                    }
                }
            }
            if checkpoint < due {
                settle_virtual_instant().await;
                self.check_no_early_entry(expected_entries, due, stage, watch)?;
                at_checkpoint();
                settle_virtual_instant().await;
                self.check_no_early_entry(expected_entries, due, stage, watch)?;
            } else {
                settle_virtual_due_instant().await;
                self.check_no_early_entry(expected_entries, due, stage, watch)?;
            }
        }
        self.check_no_early_entry(expected_entries, due, stage, watch)?;
        Ok(())
    }

    async fn assert_no_entry_before_due(
        &self,
        expected_entries: u32,
        due: Instant,
        watch: &mut EntryWatch,
        stage: &str,
        at_checkpoint: impl FnMut(),
    ) {
        self.try_no_entry_before_due(expected_entries, due, watch, stage, at_checkpoint)
            .await
            .unwrap_or_else(|error| panic!("{error}"));
    }

    fn assert_key_entry_observed(
        &self,
        watch: &mut EntryWatch,
        expected_entries: u32,
        stage: &str,
    ) -> EntryObservation {
        let observed = watch.try_observe().unwrap_or_else(|| {
            panic!(
                "expected key provider entry was not observed: {}",
                self.diagnostic(stage, expected_entries, None)
            )
        });
        self.assert_entry_count(expected_entries, stage);
        observed
    }

    fn assert_key_entry_observed_at_or_after(
        &self,
        watch: &mut EntryWatch,
        expected_entries: u32,
        due: Instant,
        stage: &str,
    ) {
        let observed = self.assert_key_entry_observed(watch, expected_entries, stage);
        if observed.instant < due {
            panic!(
                "{}",
                self.early_entry_error(stage, expected_entries, due, &observed)
            );
        }
    }

    fn assert_key_entry_not_observed(&self, watch: &mut EntryWatch, stage: &str) {
        if let Some(observation) = watch.try_observe() {
            panic!(
                "unexpected key provider entry at {:?}: {}",
                observation.instant,
                self.diagnostic(stage, self.store.entry(self.method), None)
            );
        }
    }
}

fn cancellation_early_error(
    stage: &str,
    observed_at: Instant,
    due: Instant,
    last_state: String,
) -> EarlyTransition {
    EarlyTransition {
        transition: "operation cancellation",
        stage: stage.to_owned(),
        observed_at,
        due,
        method: None,
        key: None,
        last_state,
    }
}

#[allow(clippy::too_many_arguments)]
async fn assert_not_cancelled_before_due(
    owner: &LocalOwner,
    id: LocalOperationId,
    cancellation: &CancellationToken,
    watch: &LifecycleWatch,
    due: Instant,
    stage: &str,
    at_checkpoint: impl FnMut(),
    last_state: impl Fn() -> String,
) {
    assert_not_cancelled_before_due_with(
        owner,
        id,
        cancellation,
        watch,
        due,
        stage,
        at_checkpoint,
        last_state,
        super::test_wait::LOCAL_WAIT_BOUND,
    )
    .await
    .unwrap_or_else(|error| panic!("{error}"));
}

async fn settle_virtual_instant() {
    for _ in 0..4 {
        tokio::task::yield_now().await;
    }
}

async fn settle_virtual_due_instant() {
    // The due checkpoint is aligned to the current virtual instant here, so a
    // zero-duration Tokio sleep processes timers due now without advancing the
    // paused clock past `due`.
    tokio::time::sleep(Duration::ZERO).await;
    settle_virtual_instant().await;
}

fn check_cancellation_witness(
    owner: &LocalOwner,
    id: LocalOperationId,
    cancellation: &CancellationToken,
    watch: &LifecycleWatch,
    due: Instant,
    stage: &str,
    last_state: &impl Fn() -> String,
) -> Result<bool, Box<EarlyTransition>> {
    if let Some(observed_at) = watch.cancelled_at() {
        if observed_at < due {
            return Err(Box::new(cancellation_early_error(
                stage,
                observed_at,
                due,
                last_state(),
            )));
        }
        return Ok(true);
    }
    if cancellation.is_cancelled() {
        panic!(
            "operation cancellation token cancelled without a recorded source timestamp: stage={stage} due={due:?} operation={id:?} last_state={}",
            last_state()
        );
    }
    if owner.operation(id).is_none() {
        panic!(
            "operation record missing without a recorded cancellation witness: stage={stage} due={due:?} operation={id:?} last_state={}",
            last_state()
        );
    }
    Ok(false)
}

#[allow(clippy::too_many_arguments)]
async fn assert_not_cancelled_before_due_with(
    owner: &LocalOwner,
    id: LocalOperationId,
    cancellation: &CancellationToken,
    watch: &LifecycleWatch,
    due: Instant,
    stage: &str,
    mut at_checkpoint: impl FnMut(),
    last_state: impl Fn() -> String,
    limit: Duration,
) -> Result<(), Box<EarlyTransition>> {
    let start = Instant::now();
    assert!(
        start < due,
        "{stage}: cancellation pre-due check starts at or after due instant {due:?}"
    );
    if check_cancellation_witness(owner, id, cancellation, watch, due, stage, &last_state)? {
        return Ok(());
    }
    let mut deadline = super::test_wait::Deadline::new(limit);
    let checkpoints = [
        due.checked_sub(Duration::from_millis(1)),
        due.checked_sub(Duration::from_micros(500)),
        Some(due),
    ];
    for checkpoint in checkpoints.into_iter().flatten() {
        if checkpoint <= Instant::now() {
            continue;
        }
        {
            let watch_cancellation = watch.wait_cancellation();
            tokio::pin!(watch_cancellation);
            tokio::select! {
                at = &mut watch_cancellation => {
                    return check_cancellation_witness(
                        owner,
                        id,
                        cancellation,
                        watch,
                        due,
                        stage,
                        &last_state,
                    )
                    .and_then(|_| if at < due {
                        Err(Box::new(cancellation_early_error(stage, at, due, last_state())))
                    } else {
                        Ok(())
                    });
                }
                () = tokio::time::advance(checkpoint - Instant::now()) => {}
                () = deadline.expired() => {
                    panic!(
                        "virtual cancellation watch timed out in real time after {limit:?}: stage={stage} cancelled={} last_state={}",
                        cancellation.is_cancelled(),
                        last_state(),
                    );
                }
            }
        }
        if checkpoint < due {
            settle_virtual_instant().await;
            if check_cancellation_witness(owner, id, cancellation, watch, due, stage, &last_state)?
            {
                return Ok(());
            }
            at_checkpoint();
            settle_virtual_instant().await;
            if check_cancellation_witness(owner, id, cancellation, watch, due, stage, &last_state)?
            {
                return Ok(());
            }
        } else {
            settle_virtual_due_instant().await;
            if check_cancellation_witness(owner, id, cancellation, watch, due, stage, &last_state)?
            {
                return Ok(());
            }
        }
    }
    let _ = check_cancellation_witness(owner, id, cancellation, watch, due, stage, &last_state)?;
    Ok(())
}

async fn run_serial_budget_get(
    owner: &LocalOwner,
    store: &RecordingStore,
    wrapped: Arc<ScopedObjectStore<RecordingStore>>,
    operation_id: LocalOperationId,
    key: &ObjectKey,
    bytes: u64,
    stage: &str,
) -> Result<Vec<u8>, ObjectStoreError> {
    let observer = StoreObserver::new(owner, store, CallMethod::Get, key);
    let expected_before = store.entry(CallMethod::Get);
    let expected_after = expected_before + 1;
    let mut watch = store.watch_entry(CallMethod::Get, Some(key));
    let mut request = Box::pin({
        let wrapped = Arc::clone(&wrapped);
        let key = key.clone();
        async move { wrapped.get(&key, None, &limits(bytes)).await }
    });
    poll_pending(request.as_mut(), stage);
    assert_eq!(owner.snapshot().predispatch_calls, 1, "{stage}");
    assert_eq!(
        owner.operation(operation_id).unwrap().calls_waiting,
        1,
        "{stage}"
    );
    observer.assert_entry_count(expected_before, stage);
    let due = Instant::now() + Duration::from_secs(bytes / MIB);
    observer
        .assert_no_entry_before_due(expected_before, due, &mut watch, stage, || {
            poll_pending(request.as_mut(), stage);
        })
        .await;
    advance_to_due(due, stage).await;
    let result = poll_ready(request.as_mut(), stage);
    observer.assert_entry_count(expected_after, stage);
    observer.assert_key_entry_observed_at_or_after(&mut watch, expected_after, due, stage);
    assert_eq!(owner.snapshot().predispatch_calls, 0, "{stage}");
    result
}

fn release_early_error(
    owner: &LocalOwner,
    id: LocalOperationId,
    stage: &str,
    observed_at: Instant,
    due: Instant,
) -> EarlyTransition {
    EarlyTransition {
        transition: "operation release",
        stage: stage.to_owned(),
        observed_at,
        due,
        method: None,
        key: None,
        last_state: format!(
            "operation={id:?} last_record={:?} last_owner_snapshot={:?} available_credit={} available_permits={}",
            owner.operation(id),
            owner.snapshot(),
            owner.available_get_credit(),
            owner.available_provider_calls(),
        ),
    }
}

async fn assert_no_release_before_due(
    owner: &LocalOwner,
    id: LocalOperationId,
    watch: &LifecycleWatch,
    due: Instant,
    stage: &str,
    at_checkpoint: impl FnMut(),
) {
    assert_no_release_before_due_with(
        owner,
        id,
        watch,
        due,
        stage,
        at_checkpoint,
        super::test_wait::LOCAL_WAIT_BOUND,
    )
    .await
    .unwrap_or_else(|error| panic!("{error}"));
}

fn check_release_witness(
    owner: &LocalOwner,
    id: LocalOperationId,
    watch: &LifecycleWatch,
    due: Instant,
    stage: &str,
) -> Result<bool, Box<EarlyTransition>> {
    if let Some(observed_at) = watch.released_at() {
        if observed_at < due {
            return Err(Box::new(release_early_error(
                owner,
                id,
                stage,
                observed_at,
                due,
            )));
        }
        return Ok(true);
    }
    if owner.operation(id).is_none() {
        panic!(
            "operation record missing without a recorded exact-release witness: stage={stage} due={due:?} operation={id:?} last_record={:?} last_owner_snapshot={:?}",
            owner.operation(id),
            owner.snapshot(),
        );
    }
    Ok(false)
}

async fn assert_no_release_before_due_with(
    owner: &LocalOwner,
    id: LocalOperationId,
    watch: &LifecycleWatch,
    due: Instant,
    stage: &str,
    mut at_checkpoint: impl FnMut(),
    limit: Duration,
) -> Result<(), Box<EarlyTransition>> {
    let start = Instant::now();
    assert!(
        start < due,
        "{stage}: release pre-due check starts at or after due instant {due:?}"
    );
    if check_release_witness(owner, id, watch, due, stage)? {
        return Ok(());
    }
    let mut deadline = super::test_wait::Deadline::new(limit);
    let checkpoints = [
        due.checked_sub(Duration::from_millis(1)),
        due.checked_sub(Duration::from_micros(500)),
        Some(due),
    ];
    for checkpoint in checkpoints.into_iter().flatten() {
        if checkpoint <= Instant::now() {
            continue;
        }
        {
            let watch_release = watch.wait_release();
            tokio::pin!(watch_release);
            tokio::select! {
                at = &mut watch_release => {
                    if at < due {
                        return Err(Box::new(release_early_error(owner, id, stage, at, due)));
                    }
                    return Ok(());
                }
                () = tokio::time::advance(checkpoint - Instant::now()) => {}
                () = deadline.expired() => {
                    panic!(
                        "virtual operation-release watch timed out in real time after {limit:?}: stage={stage} last_record={:?} last_owner_snapshot={:?}",
                        owner.operation(id),
                        owner.snapshot(),
                    );
                }
            }
        }
        if checkpoint < due {
            settle_virtual_instant().await;
            if check_release_witness(owner, id, watch, due, stage)? {
                return Ok(());
            }
            at_checkpoint();
            settle_virtual_instant().await;
            if check_release_witness(owner, id, watch, due, stage)? {
                return Ok(());
            }
        } else {
            settle_virtual_due_instant().await;
            if check_release_witness(owner, id, watch, due, stage)? {
                return Ok(());
            }
        }
    }
    let _ = check_release_witness(owner, id, watch, due, stage)?;
    Ok(())
}

// ---------------------------------------------------------------------------
// T6: the single node-wide in-flight call bound and error/capability fidelity.
// ---------------------------------------------------------------------------

#[tokio::test]
async fn t06_node_wide_call_bound_cancellation_and_error_fidelity() {
    let world = world_with(profile_both(4, 2, 2), share(128, 2, 32), policy_min(), 4);
    let owner = world.owner();
    admitted(&owner, world.reader);
    let log = Arc::new(TaskLog::default());
    let id = run_immediate(&owner, &log, OpenOutcome::Opened).await;
    let scope = owner.store_scope(id).unwrap();
    let inner = RecordingStore::parked(ObjectStoreCapabilities::IMMUTABLE_BASELINE);
    let wrapped = Arc::new(scope.wrap(Arc::clone(&inner)));

    let get = |wrapped: Arc<ScopedObjectStore<RecordingStore>>, name: &'static str| {
        tokio::spawn(async move { wrapped.get(&key(name), None, &limits(0)).await })
    };
    let first = get(Arc::clone(&wrapped), "a/one");
    let second = get(Arc::clone(&wrapped), "a/two");
    inner.wait_until(|store| store.entered() == 2).await;
    assert_eq!(inner.active(), 2);
    assert_eq!(inner.peak(), 2);

    // The third call cannot enter the inner store under a two-call share.
    use std::future::Future;
    use std::task::{Context, Poll};
    let waker = std::task::Waker::noop();
    let mut context = Context::from_waker(waker);
    let third_wrapped = Arc::clone(&wrapped);
    let mut third = Box::pin(async move {
        third_wrapped
            .put(
                &key("a/three"),
                &ContentDescriptor::new(0, ContentDigest::sha256_v1(b"")),
                b"",
                PutPrecondition::IfAbsent,
                &limits(0),
            )
            .await
    });
    assert!(
        matches!(third.as_mut().poll(&mut context), Poll::Pending),
        "third call must be directly Pending at the node-wide provider permit"
    );
    assert_eq!(inner.entered(), 2, "third call is blocked before dispatch");
    assert_eq!(inner.peak(), 2);

    // Releasing exactly one parked inner call frees one node-wide permit; the
    // same pinned third PUT enters the inner store and waits at peak two.
    inner.release(1);
    inner.wait_until(|store| store.active() == 1).await;
    assert_eq!(inner.entered(), 2, "third call has not been polled yet");
    assert!(
        matches!(third.as_mut().poll(&mut context), Poll::Pending),
        "third call entered the inner store and remained pending at its gate"
    );
    assert_eq!(
        inner.entered(),
        3,
        "third call entered only after one release"
    );
    assert_eq!(inner.peak(), 2);
    inner.release(8);
    assert!(first.await.unwrap().is_ok());
    assert!(second.await.unwrap().is_ok());
    assert!(third.await.is_ok());
    assert_eq!(inner.peak(), 2);

    // Cancellation after dispatch retains the permit until the inner call
    // settles and never donates an unresolved slot.
    let cancel_world = self::world_with(profile_both(4, 2, 2), share(128, 2, 32), policy_min(), 4);
    let cancel_owner = cancel_world.owner();
    admitted(&cancel_owner, cancel_world.reader);
    let cancel_log = Arc::new(TaskLog::default());
    let cancel_id = run_immediate(&cancel_owner, &cancel_log, OpenOutcome::Opened).await;
    let cancel_scope = cancel_owner.store_scope(cancel_id).unwrap();
    let parked = RecordingStore::parked(ObjectStoreCapabilities::IMMUTABLE_BASELINE);
    let guarded = Arc::new(cancel_scope.wrap(Arc::clone(&parked)));
    let a = get(Arc::clone(&guarded), "b/one");
    let b = get(Arc::clone(&guarded), "b/two");
    parked.wait_until(|store| store.entered() == 2).await;
    let late_key = key("b/three");
    let late_observer = StoreObserver::new(&cancel_owner, &parked, CallMethod::Get, &late_key);
    let mut late_watch = parked.watch_entry(CallMethod::Get, Some(&late_key));
    let mut late = Box::pin({
        let guarded = Arc::clone(&guarded);
        let late_key = late_key.clone();
        async move { guarded.get(&late_key, None, &limits(0)).await }
    });
    poll_pending(late.as_mut(), "t06 late GET waits for the retained permit");
    assert_eq!(cancel_owner.snapshot().predispatch_calls, 1);
    assert_eq!(cancel_owner.operation(cancel_id).unwrap().calls_waiting, 1);
    assert_eq!(cancel_owner.available_provider_calls(), 0);
    assert_eq!(
        parked.entered(),
        2,
        "no dispatch without a free retained permit"
    );
    cancel_owner.cancel(cancel_id).unwrap();
    assert_eq!(
        cancel_owner.operation(cancel_id).unwrap().phase,
        Phase::Retiring
    );
    parked.release(1);
    parked.wait_until(|store| store.active() == 1).await;
    assert_eq!(parked.entered(), 2, "cancelled waiter is not polled yet");
    let third_result = poll_ready(late.as_mut(), "t06 cancelled GET after permit release");
    assert!(matches!(third_result, Err(ObjectStoreError::Cancelled)));
    assert_eq!(
        parked.entered(),
        2,
        "cancelled waiter never dispatches even with a free permit"
    );
    assert_eq!(cancel_owner.available_provider_calls(), 1);
    late_observer.assert_entry_count(2, "t06 cancelled GET");
    late_observer.assert_key_entry_not_observed(&mut late_watch, "t06 cancelled GET");
    assert_eq!(
        parked.active(),
        1,
        "the remaining dispatched call still holds its permit"
    );
    parked.release(8);
    assert!(matches!(a.await.unwrap(), Err(ObjectStoreError::Cancelled)));
    assert!(matches!(b.await.unwrap(), Err(ObjectStoreError::Cancelled)));
    assert_eq!(parked.peak(), 2);

    // Every method shares the same node-wide semaphore. With one permit, a
    // parked put blocks get/head/delete until it settles.
    let single_world = self::world_with(profile_both(4, 2, 2), share(128, 1, 32), policy_min(), 4);
    let single_owner = single_world.owner();
    admitted(&single_owner, single_world.reader);
    let single_log = Arc::new(TaskLog::default());
    let single_id = run_immediate(&single_owner, &single_log, OpenOutcome::Opened).await;
    let single_scope = single_owner.store_scope(single_id).unwrap();
    let serial = RecordingStore::parked(ObjectStoreCapabilities::IMMUTABLE_BASELINE);
    let shared = Arc::new(single_scope.wrap(Arc::clone(&serial)));
    let held_put = tokio::spawn({
        let shared = Arc::clone(&shared);
        async move {
            shared
                .put(
                    &key("c/put"),
                    &ContentDescriptor::new(0, ContentDigest::sha256_v1(b"")),
                    b"",
                    PutPrecondition::IfAbsent,
                    &limits(0),
                )
                .await
        }
    });
    serial.wait_until(|store| store.entered() == 1).await;
    let mut get_waiter = Box::pin({
        let shared = Arc::clone(&shared);
        async move { shared.get(&key("c/get"), None, &limits(0)).await }
    });
    let mut head_waiter = Box::pin({
        let shared = Arc::clone(&shared);
        async move { shared.head(&key("c/head")).await }
    });
    let mut delete_waiter = Box::pin({
        let shared = Arc::clone(&shared);
        async move { shared.delete(&key("c/delete")).await }
    });
    poll_pending(get_waiter.as_mut(), "t06 GET waits for the shared permit");
    assert_eq!(single_owner.snapshot().predispatch_calls, 1);
    assert_eq!(single_owner.operation(single_id).unwrap().calls_waiting, 1);
    poll_pending(head_waiter.as_mut(), "t06 HEAD waits for the shared permit");
    assert_eq!(single_owner.snapshot().predispatch_calls, 2);
    assert_eq!(single_owner.operation(single_id).unwrap().calls_waiting, 2);
    poll_pending(
        delete_waiter.as_mut(),
        "t06 DELETE waits for the shared permit",
    );
    assert_eq!(single_owner.snapshot().predispatch_calls, 3);
    assert_eq!(single_owner.operation(single_id).unwrap().calls_waiting, 3);
    assert_eq!(serial.entered(), 1, "all methods share one semaphore");
    assert_eq!(single_owner.available_provider_calls(), 0);
    serial.release(16);
    assert!(held_put.await.unwrap().is_ok());
    assert!(poll_ready(get_waiter.as_mut(), "t06 GET after shared release").is_ok());
    assert!(poll_ready(head_waiter.as_mut(), "t06 HEAD after shared release").is_ok());
    assert!(poll_ready(delete_waiter.as_mut(), "t06 DELETE after shared release").is_ok());
    assert_eq!(serial.entered(), 4);
    assert_eq!(serial.peak(), 1);
    assert_eq!(single_owner.snapshot().predispatch_calls, 0);
    assert_eq!(single_owner.operation(single_id).unwrap().calls_waiting, 0);

    // Capabilities are forwarded exactly and inner typed errors are unchanged.
    let capabilities = ObjectStoreCapabilities::IMMUTABLE_BASELINE
        .with_conditional_replace(true)
        .with_list(true);
    let exact = RecordingStore::new(capabilities);
    assert_eq!(ObjectStore::capabilities(&*wrapped), inner.capabilities());
    let error_scope = owner.store_scope(id).unwrap();
    let error_store = Arc::new(error_scope.wrap(Arc::clone(&exact)));
    assert_eq!(ObjectStore::capabilities(&*error_store), capabilities);
    exact.inject_failure();
    match error_store.head(&key("d/head")).await {
        Err(ObjectStoreError::Backend { detail }) => {
            assert_eq!(detail, "injected store failure");
        }
        other => panic!("inner typed error changed: {other:?}"),
    }
    assert_eq!(exact.entered(), 1, "no hidden wrapper retry");
}

// ---------------------------------------------------------------------------
// T7: bounded GET token budget.
// ---------------------------------------------------------------------------

#[tokio::test(start_paused = true)]
async fn t07_get_budget_charges_before_dispatch_and_stays_bounded() {
    let world = world_with(profile_both(4, 2, 2), share(1, 8, 32), policy_min(), 4);
    let owner = world.owner();
    admitted(&owner, world.reader);
    let log = Arc::new(TaskLog::default());
    let id = run_immediate(&owner, &log, OpenOutcome::Opened).await;
    let scope = owner.store_scope(id).unwrap();
    let store = RecordingStore::new(ObjectStoreCapabilities::IMMUTABLE_BASELINE);
    let wrapped = Arc::new(scope.wrap(Arc::clone(&store)));
    let get_key = key("e/get");

    // Empty bucket at 1 MiB/s: a 1 MiB GET is polled to its actual credit wait
    // and dispatches exactly once at the observed virtual due instant.
    let first = run_serial_budget_get(
        &owner,
        &store,
        Arc::clone(&wrapped),
        id,
        &get_key,
        MIB,
        "t07 first GET",
    )
    .await;
    assert!(first.is_ok());
    assert_eq!(store.entered(), 1);
    assert_eq!(store.get_bytes(), MIB);

    // A dispatched failure consumes its token; the next GET waits another
    // controlled second and there is no hidden retry.
    store.inject_failure();
    let failed = run_serial_budget_get(
        &owner,
        &store,
        Arc::clone(&wrapped),
        id,
        &get_key,
        MIB,
        "t07 failed GET",
    )
    .await;
    match failed {
        Err(ObjectStoreError::Backend { detail }) => {
            assert_eq!(detail, "injected store failure");
        }
        other => panic!("inner failure was not preserved: {other:?}"),
    }
    assert_eq!(store.entered(), 2, "exactly one dispatch, no retry");
    assert_eq!(store.get_bytes(), 2 * MIB);

    let third = run_serial_budget_get(
        &owner,
        &store,
        Arc::clone(&wrapped),
        id,
        &get_key,
        MIB,
        "t07 third GET",
    )
    .await;
    assert!(third.is_ok());
    assert_eq!(store.entered(), 3);

    // Exactly 64 MiB is admitted after the observed 64-second due instant; one
    // byte over the fixed burst is rejected before any wait or dispatch.
    let burst = run_serial_budget_get(
        &owner,
        &store,
        Arc::clone(&wrapped),
        id,
        &get_key,
        MAX_GET_BYTES,
        "t07 burst GET",
    )
    .await;
    assert!(burst.is_ok());
    assert_eq!(store.entered(), 4);
    let charged = store.get_bytes();
    assert_eq!(charged, 3 * MIB + MAX_GET_BYTES);
    let before_entries = store.entry(CallMethod::Get);
    let before_bytes = store.get_bytes();
    let before_predispatch = owner.snapshot().predispatch_calls;
    match wrapped
        .get(&key("e/over"), None, &limits(MAX_GET_BYTES + 1))
        .await
    {
        Err(ObjectStoreError::LimitExceeded { limit, requested }) => {
            assert_eq!(limit, MAX_GET_BYTES);
            assert_eq!(requested, MAX_GET_BYTES + 1);
        }
        other => panic!("oversized GET was not refused: {other:?}"),
    }
    assert_eq!(store.entry(CallMethod::Get), before_entries);
    assert_eq!(store.get_bytes(), before_bytes);
    assert_eq!(owner.snapshot().predispatch_calls, before_predispatch);
    assert_eq!(owner.operation(id).unwrap().calls_waiting, 0);

    // Concurrent waiters are observed at their actual admitted waiter count
    // before controlled advances, and cannot exceed burst plus rate*elapsed.
    let concurrent_world =
        self::world_with(profile_both(4, 2, 2), share(1, 8, 32), policy_min(), 4);
    let concurrent_owner = concurrent_world.owner();
    admitted(&concurrent_owner, concurrent_world.reader);
    let concurrent_log = Arc::new(TaskLog::default());
    let concurrent_id =
        run_immediate(&concurrent_owner, &concurrent_log, OpenOutcome::Opened).await;
    let concurrent_scope = concurrent_owner.store_scope(concurrent_id).unwrap();
    let concurrent_store = RecordingStore::new(ObjectStoreCapabilities::IMMUTABLE_BASELINE);
    let shared = Arc::new(concurrent_scope.wrap(Arc::clone(&concurrent_store)));
    let concurrent_key = key("f/0");
    let concurrent_observer = StoreObserver::new(
        &concurrent_owner,
        &concurrent_store,
        CallMethod::Get,
        &concurrent_key,
    );
    let mut first_watch = concurrent_store.watch_entry(CallMethod::Get, None);
    let mut handles = Vec::new();
    for index in 0..10 {
        let shared = Arc::clone(&shared);
        handles.push(tokio::spawn(async move {
            let name = format!("f/{index}");
            shared.get(&key(&name), None, &limits(8 * MIB)).await
        }));
    }
    poll_until(
        "t07 concurrent ten waiters admitted",
        Some(concurrent_id),
        || concurrent_owner.snapshot().predispatch_calls == 10,
        || {
            format!(
                "expected=predispatch_calls==10 owner_snapshot={:?} operation={:?} store={{ {} }} available_credit={} available_permits={}",
                concurrent_owner.snapshot(),
                concurrent_owner.operation(concurrent_id),
                concurrent_store.diagnostic_state(),
                concurrent_owner.available_get_credit(),
                concurrent_owner.available_provider_calls(),
            )
        },
    )
    .await;
    assert_eq!(
        concurrent_owner
            .operation(concurrent_id)
            .unwrap()
            .calls_waiting,
        10
    );
    assert_eq!(concurrent_store.entry(CallMethod::Get), 0);
    assert_eq!(concurrent_owner.available_get_credit(), 0);
    let first_due = Instant::now() + Duration::from_secs(8);
    concurrent_observer
        .assert_no_entry_before_due(
            0,
            first_due,
            &mut first_watch,
            "t07 concurrent first credit",
            || {
                assert_eq!(concurrent_owner.snapshot().predispatch_calls, 10);
            },
        )
        .await;
    advance_to_due(first_due, "t07 concurrent first credit").await;
    concurrent_observer
        .wait_entry_count(1, first_due, "t07 concurrent first entry")
        .await;
    concurrent_observer.assert_key_entry_observed_at_or_after(
        &mut first_watch,
        1,
        first_due,
        "t07 concurrent first entry",
    );
    poll_until(
        "t07 concurrent first waiter settles",
        Some(concurrent_id),
        || concurrent_owner.snapshot().predispatch_calls == 9,
        || {
            format!(
                "expected=predispatch_calls==9 owner_snapshot={:?} operation={:?} store={{ {} }} available_credit={} available_permits={}",
                concurrent_owner.snapshot(),
                concurrent_owner.operation(concurrent_id),
                concurrent_store.diagnostic_state(),
                concurrent_owner.available_get_credit(),
                concurrent_owner.available_provider_calls(),
            )
        },
    )
    .await;
    assert_eq!(concurrent_store.get_bytes(), 8 * MIB);
    assert_eq!(concurrent_owner.available_get_credit(), 0);

    let second_due = first_due + Duration::from_secs(8);
    let mut second_watch = concurrent_store.watch_entry(CallMethod::Get, None);
    concurrent_observer
        .assert_no_entry_before_due(
            1,
            second_due,
            &mut second_watch,
            "t07 concurrent second credit",
            || {
                assert_eq!(concurrent_owner.snapshot().predispatch_calls, 9);
            },
        )
        .await;
    advance_to_due(second_due, "t07 concurrent second credit").await;
    concurrent_observer
        .wait_entry_count(2, second_due, "t07 concurrent second entry")
        .await;
    concurrent_observer.assert_key_entry_observed_at_or_after(
        &mut second_watch,
        2,
        second_due,
        "t07 concurrent second entry",
    );
    poll_until(
        "t07 concurrent second waiter settles",
        Some(concurrent_id),
        || concurrent_owner.snapshot().predispatch_calls == 8,
        || {
            format!(
                "expected=predispatch_calls==8 owner_snapshot={:?} operation={:?} store={{ {} }} available_credit={} available_permits={}",
                concurrent_owner.snapshot(),
                concurrent_owner.operation(concurrent_id),
                concurrent_store.diagnostic_state(),
                concurrent_owner.available_get_credit(),
                concurrent_owner.available_provider_calls(),
            )
        },
    )
    .await;
    assert_eq!(concurrent_store.get_bytes(), 16 * MIB);
    assert_eq!(concurrent_owner.available_get_credit(), 0);

    let no_third_due = Instant::now() + Duration::from_secs(4);
    let mut third_watch = concurrent_store.watch_entry(CallMethod::Get, None);
    concurrent_observer
        .assert_no_entry_before_due(
            2,
            no_third_due,
            &mut third_watch,
            "t07 concurrent four-second no-third-dispatch",
            || {
                assert_eq!(concurrent_owner.snapshot().predispatch_calls, 8);
                assert_eq!(concurrent_store.entry(CallMethod::Get), 2);
            },
        )
        .await;
    assert_eq!(concurrent_store.entry(CallMethod::Get), 2);
    assert_eq!(concurrent_store.get_bytes(), 16 * MIB);
    let elapsed_mib = 20;
    let dispatched = concurrent_store.get_bytes();
    assert_eq!(dispatched % (8 * MIB), 0);
    assert!(
        dispatched <= 16 * MIB,
        "at most two 8 MiB requests fit the first 20 refilled seconds"
    );
    assert!(
        dispatched <= MAX_GET_BYTES + elapsed_mib * MIB,
        "consumed bytes stay within burst plus rate times elapsed"
    );
    concurrent_owner.cancel(concurrent_id).unwrap();
    let mut completed = 0;
    let mut cancelled = 0;
    for handle in handles {
        match handle.await.unwrap() {
            Ok(_) => completed += 1,
            Err(ObjectStoreError::Cancelled) => cancelled += 1,
            other => panic!("unexpected concurrent waiter outcome: {other:?}"),
        }
    }
    assert_eq!(completed, 2);
    assert_eq!(cancelled, 8);
    assert_eq!(concurrent_store.entry(CallMethod::Get), 2);
    assert_eq!(concurrent_store.get_bytes(), dispatched);
    assert_eq!(concurrent_owner.snapshot().predispatch_calls, 0);

    // Cancellation after directly polling the waiting GET ends it with zero
    // provider calls and no debit.
    let cancel_world = self::world_with(profile_both(4, 2, 2), share(1, 8, 32), policy_min(), 4);
    let cancel_owner = cancel_world.owner();
    admitted(&cancel_owner, cancel_world.reader);
    let cancel_log = Arc::new(TaskLog::default());
    let cancel_id = run_immediate(&cancel_owner, &cancel_log, OpenOutcome::Opened).await;
    let cancel_scope = cancel_owner.store_scope(cancel_id).unwrap();
    let cancel_store = RecordingStore::new(ObjectStoreCapabilities::IMMUTABLE_BASELINE);
    let cancelled = Arc::new(cancel_scope.wrap(Arc::clone(&cancel_store)));
    let waiting_key = key("g/get");
    let waiting_observer =
        StoreObserver::new(&cancel_owner, &cancel_store, CallMethod::Get, &waiting_key);
    let mut waiting = Box::pin({
        let cancelled = Arc::clone(&cancelled);
        let waiting_key = waiting_key.clone();
        async move { cancelled.get(&waiting_key, None, &limits(MIB)).await }
    });
    poll_pending(waiting.as_mut(), "t07 cancelled GET waits for credit");
    assert_eq!(cancel_owner.snapshot().predispatch_calls, 1);
    assert_eq!(cancel_owner.operation(cancel_id).unwrap().calls_waiting, 1);
    assert_eq!(cancel_store.entered(), 0);
    cancel_owner.cancel(cancel_id).unwrap();
    let waiting_result = poll_ready(waiting.as_mut(), "t07 cancelled GET");
    assert!(matches!(waiting_result, Err(ObjectStoreError::Cancelled)));
    waiting_observer.assert_entry_count(0, "t07 cancelled GET");
    assert_eq!(cancel_store.entered(), 0);
    assert_eq!(cancel_store.get_bytes(), 0);
    assert_eq!(cancel_owner.snapshot().predispatch_calls, 0);

    // An earlier applicable deadline ends a polled pre-dispatch wait with no
    // dispatch or debit at the exact observed deadline.
    let gate = Arc::new(StoreGate::new(share(1, 8, 32)));
    let deadline = Instant::now() + Duration::from_millis(500);
    let earlier = StoreScope::new(
        Arc::clone(&owner.inner),
        id,
        Arc::clone(&gate),
        CancellationToken::new(),
        Arc::new(AtomicBool::new(true)),
        deadline,
    );
    let deadline_store = RecordingStore::new(ObjectStoreCapabilities::IMMUTABLE_BASELINE);
    let deadline_wrapped = earlier.wrap(Arc::clone(&deadline_store));
    let deadline_head = earlier.clone().wrap(Arc::clone(&deadline_store));
    let deadline_key = key("h/get");
    let deadline_observer =
        StoreObserver::new(&owner, &deadline_store, CallMethod::Get, &deadline_key);
    let mut deadline_wait = Box::pin({
        let deadline_wrapped = deadline_wrapped;
        let deadline_key = deadline_key.clone();
        async move {
            deadline_wrapped
                .get(&deadline_key, None, &limits(2 * MIB))
                .await
        }
    });
    let mut deadline_watch = deadline_store.watch_entry(CallMethod::Get, Some(&deadline_key));
    poll_pending(deadline_wait.as_mut(), "t07 deadline GET waits for credit");
    assert_eq!(owner.snapshot().predispatch_calls, 1);
    assert_eq!(owner.operation(id).unwrap().calls_waiting, 1);
    assert_eq!(deadline_store.entered(), 0);
    deadline_observer
        .assert_no_entry_before_due(0, deadline, &mut deadline_watch, "t07 deadline GET", || {
            poll_pending(deadline_wait.as_mut(), "t07 deadline GET pre-due");
        })
        .await;
    advance_to_due(deadline, "t07 deadline GET").await;
    let deadline_result = poll_ready(deadline_wait.as_mut(), "t07 deadline GET");
    assert!(matches!(deadline_result, Err(ObjectStoreError::Timeout)));
    deadline_observer.assert_key_entry_not_observed(&mut deadline_watch, "t07 deadline GET");
    assert!(matches!(
        deadline_head.head(&key("h/head")).await,
        Err(ObjectStoreError::Timeout)
    ));
    assert_eq!(deadline_store.entered(), 0);
    assert_eq!(deadline_store.get_bytes(), 0);
    assert_eq!(owner.snapshot().predispatch_calls, 0);
    assert_eq!(owner.operation(id).unwrap().calls_waiting, 0);
}

#[tokio::test(start_paused = true)]
async fn t07_pre_due_oracle_rejects_injected_early_provider_entry() {
    let world = world_with(profile_both(4, 2, 2), share(1, 8, 32), policy_min(), 4);
    let owner = world.owner();
    admitted(&owner, world.reader);
    let log = Arc::new(TaskLog::default());
    let id = run_immediate(&owner, &log, OpenOutcome::Opened).await;
    let scope = owner.store_scope(id).unwrap();
    let store = RecordingStore::new(ObjectStoreCapabilities::IMMUTABLE_BASELINE);
    let wrapped = Arc::new(scope.wrap(Arc::clone(&store)));
    let expected_key = key("negative/early-entry");
    let observer = StoreObserver::new(&owner, &store, CallMethod::Get, &expected_key);
    let mut watch = store.watch_entry(CallMethod::Get, Some(&expected_key));
    let mut waiting = Box::pin({
        let wrapped = Arc::clone(&wrapped);
        let expected_key = expected_key.clone();
        async move { wrapped.get(&expected_key, None, &limits(MIB)).await }
    });
    poll_pending(waiting.as_mut(), "negative control GET credit wait");
    assert_eq!(owner.snapshot().predispatch_calls, 1);
    assert_eq!(owner.operation(id).unwrap().calls_waiting, 1);
    assert_eq!(store.entry(CallMethod::Get), 0);
    let due = Instant::now() + Duration::from_secs(1);
    let inject_at = due - Duration::from_micros(500);
    let inject_store = Arc::clone(&store);
    let inject_key = expected_key.clone();
    let injector = tokio::spawn(async move {
        while Instant::now() < inject_at {
            tokio::task::yield_now().await;
        }
        assert!(
            ObjectStore::get(inject_store.as_ref(), &inject_key, None, &limits(0))
                .await
                .is_ok()
        );
    });

    // Disposable oracle validation: the injector enters the recorder at
    // due - 500 us only after the real GET is confirmed waiting above. The
    // active watcher must report the typed early transition with its exact
    // recorded instant while leaving the real waiter pending.
    let error = observer
        .try_no_entry_before_due(0, due, &mut watch, "negative early provider entry", || {
            poll_pending(waiting.as_mut(), "negative control pre-due");
        })
        .await
        .expect_err("early provider entry at due - 500 us must be rejected");
    injector.await.expect("early entry injector joins");
    assert_eq!(error.transition, "provider entry");
    assert_eq!(error.stage, "negative early provider entry");
    assert_eq!(error.observed_at, inject_at);
    assert_eq!(error.due, due);
    assert_eq!(error.method, Some(CallMethod::Get));
    assert_eq!(error.key.as_deref(), Some(expected_key.as_str()));
    assert!(
        error
            .to_string()
            .contains("provider entry before virtual due instant")
            && error.to_string().contains("observed_at=")
            && error.to_string().contains("due="),
        "{error}"
    );
    assert_eq!(store.entry(CallMethod::Get), 1);
    poll_pending(waiting.as_mut(), "negative control GET remains waiting");
    assert_eq!(owner.snapshot().predispatch_calls, 1);
    assert_eq!(owner.operation(id).unwrap().calls_waiting, 1);
    assert_eq!(store.active(), 0);
    assert_eq!(store.get_bytes(), 0);
    drop(waiting);
    assert_eq!(owner.snapshot().predispatch_calls, 0);
    assert_eq!(owner.operation(id).unwrap().calls_waiting, 0);
    assert_eq!(log.cleanups.load(Ordering::SeqCst), 0);

    // Due-time positive control using the same watcher and real GET path.
    let world = world_with(profile_both(4, 2, 2), share(1, 8, 32), policy_min(), 4);
    let owner = world.owner();
    admitted(&owner, world.reader);
    let log = Arc::new(TaskLog::default());
    let id = run_immediate(&owner, &log, OpenOutcome::Opened).await;
    let scope = owner.store_scope(id).unwrap();
    let store = RecordingStore::new(ObjectStoreCapabilities::IMMUTABLE_BASELINE);
    let wrapped = Arc::new(scope.wrap(Arc::clone(&store)));
    let due_key = key("positive/due-entry");
    let observer = StoreObserver::new(&owner, &store, CallMethod::Get, &due_key);
    let mut watch = store.watch_entry(CallMethod::Get, Some(&due_key));
    let mut waiting = Box::pin({
        let wrapped = Arc::clone(&wrapped);
        let due_key = due_key.clone();
        async move { wrapped.get(&due_key, None, &limits(MIB)).await }
    });
    poll_pending(waiting.as_mut(), "positive due GET credit wait");
    let due = Instant::now() + Duration::from_secs(1);
    observer
        .assert_no_entry_before_due(0, due, &mut watch, "positive due GET pre-due", || {
            poll_pending(waiting.as_mut(), "positive due GET pre-due");
        })
        .await;
    assert_eq!(store.entry(CallMethod::Get), 0);
    advance_to_due(due, "positive due GET entry").await;
    assert!(poll_ready(waiting.as_mut(), "positive due GET entry").is_ok());
    observer.assert_key_entry_observed_at_or_after(&mut watch, 1, due, "positive due GET entry");
    assert_eq!(store.entry(CallMethod::Get), 1);
    assert_eq!(store.get_bytes(), MIB);
    assert_eq!(owner.snapshot().predispatch_calls, 0);
    owner.retire(id).unwrap();
    assert_eq!(log.cleanups.load(Ordering::SeqCst), 1);
}

// ---------------------------------------------------------------------------
// Additional boundary coverage for construction, accessors and closure paths.
// ---------------------------------------------------------------------------

/// A node whose immutable reader record ceiling is reached exactly.
fn reader_cap_world() -> (LocalOwner, Vec<Assignment>) {
    let profile = NodeProfile::new(
        nid(1),
        FailureDomain::new(1).unwrap(),
        RoleMask::BOTH,
        NodeCapacity::new(16, 2, 2, 4096, 4096).unwrap(),
    )
    .unwrap();
    let share = NodeShare::new(16, 2, 2, 32, 8192, 16384, 8, 128, 64).unwrap();
    let cluster = cid();
    let incarnation = inc(1);
    let revision = rev(1);
    let node = profile.node_id();
    let routing = RoutingTopology::new(17).unwrap();
    let index = IndexId::new(1).unwrap();
    let assignments = (0..17)
        .map(|number| {
            Assignment::new(
                routing.shard(cluster, index, number).unwrap(),
                AssignmentRole::Reader,
                node,
                incarnation,
                revision,
            )
            .unwrap()
        })
        .collect::<Vec<_>>();
    let shards = assignments
        .iter()
        .map(|assignment| ShardPlacementView {
            shard: assignment.shard(),
            writer: None,
            readers: vec![reader_view(*assignment)],
            diagnostics: Vec::new(),
        })
        .collect();
    let view = Arc::new(ControlView {
        catalog_view: catalog_view(cluster),
        term: 1,
        leader: None,
        state_revision: 1,
        last_writing_term: 1,
        nodes: vec![live_node(profile, incarnation)],
        managed: vec![ManagedIndexView {
            index_id: index,
            schema_version: SchemaVersion::INITIAL,
            schema_sha: [0x22; 32],
            routing,
            policy: policy_min(),
            catalog_current: true,
            shards,
        }],
    });
    let lease = LocalLeaseProof::fixture(
        node,
        incarnation,
        Instant::now() + Duration::from_secs(3600),
    );
    let desired: Arc<[Assignment]> = Arc::from(assignments.clone().into_boxed_slice());
    let proof = Arc::new(TestProof::new(view, desired, Some(lease)));
    let roster = CapacityRoster::new(
        cluster,
        NATIVE,
        vec![CapacityEntry::new(profile, share, 1, "/var/lib/quervant/node-1").unwrap()],
    )
    .unwrap();
    (LocalOwner::new(roster, node, proof).unwrap(), assignments)
}

#[test]
fn t09_reader_record_ceiling_is_exact_and_one_over() {
    let (owner, assignments) = reader_cap_world();
    for assignment in &assignments[..MAX_READER_RECORDS] {
        assert!(matches!(
            owner.admit_operation(*assignment),
            Ok(AdmitOutcome::Admitted(_))
        ));
    }
    let snapshot = owner.snapshot();
    assert_eq!(snapshot.records, MAX_READER_RECORDS);
    assert_eq!(snapshot.queued, MAX_READER_RECORDS);
    assert_eq!(
        owner
            .admit_operation(assignments[MAX_READER_RECORDS])
            .unwrap_err(),
        LocalError::QueueFull
    );
    // The immutable configuration and the twenty-four-record global bound.
    assert_eq!(MAX_LOCAL_RECORDS, 24);
    assert_eq!(MAX_WRITER_RECORDS, 8);
}

#[tokio::test(start_paused = true)]
async fn t10_owner_boundaries_scope_accessors_and_close_paths() {
    let world = world();
    assert_eq!(
        LocalOwner::new(world.roster.clone(), nid(9), world.proof.clone()).unwrap_err(),
        LocalError::InvalidConfiguration
    );
    let owner = world.owner();
    assert_eq!(owner.node(), world.node);
    assert_eq!(owner.share().readers(), world.share.readers());
    assert_eq!(owner.effective_capacity().reader_slots(), 4);

    // Unknown operation identities are typed refusals everywhere.
    let unknown = LocalOperationId {
        assignment: world.reader_c,
        generation: 99,
    };
    assert_eq!(
        owner.store_scope(unknown).unwrap_err(),
        LocalError::UnknownOperation
    );
    assert_eq!(
        owner.pin(unknown).unwrap_err(),
        LocalError::UnknownOperation
    );
    assert_eq!(
        owner.cancel(unknown).unwrap_err(),
        LocalError::UnknownOperation
    );
    assert_eq!(
        owner.retry_cleanup(unknown).unwrap_err(),
        LocalError::UnknownOperation
    );
    assert!(format!("{unknown:?}").contains("LocalOperationId"));

    // A queued operation has no model handle to pin.
    let queued = admitted(&owner, world.reader);
    assert_eq!(owner.pin(queued).unwrap_err(), LocalError::Stale(queued));
    assert_eq!(
        owner.store_scope(queued).unwrap_err(),
        LocalError::Cancelled(queued)
    );

    // The opening scope exposes its identity, cancellation, deadline and the
    // only admitted data-store wrapper construction path.
    let log = Arc::new(TaskLog::default());
    let (accessors, observed) = oneshot::channel();
    let expected = world.reader;
    let work = OpenWork::new(
        Box::new(move |scope| {
            Box::pin(async move {
                assert_eq!(scope.id().assignment(), expected);
                let supplied = RecordingStore::new(ObjectStoreCapabilities::NONE);
                let stored = scope.store(Arc::clone(&supplied));
                assert_eq!(
                    ObjectStore::capabilities(&stored),
                    ObjectStoreCapabilities::NONE
                );
                let _ = accessors.send((
                    scope.id(),
                    scope.is_cancelled(),
                    scope.deadline(),
                    scope.cancellation().is_cancelled(),
                    scope.owner_alive(),
                ));
                OpenOutcome::Opened
            })
        }),
        cleanup_runner(&log),
    );
    let id = owner.dispatch_next(work).unwrap().unwrap();
    let (scope_id, cancelled, deadline, token_cancelled, owner_alive) = observed.await.unwrap();
    assert_eq!(scope_id, id);
    assert!(!cancelled);
    assert!(deadline > Instant::now());
    assert!(!token_cancelled);
    assert!(owner_alive);
    super::test_wait::wait_settled(&owner, id, super::test_wait::LOCAL_WAIT_BOUND)
        .await
        .unwrap();
    assert!(format!("{owner:?}").contains("LocalOwner"));
    let pin = owner.pin(id).unwrap();
    assert_eq!(pin.id(), id);
    assert!(format!("{pin:?}").contains("PinGuard"));
    assert_eq!(
        owner.operation(id).unwrap().outcome,
        Some(OperationOutcome::Installed)
    );

    // The active wait retained the history charges and the writer charge; the
    // quarantine keeps every charge in place until verified cleanup.
    assert_eq!(owner.snapshot().held.memory_mib(), 1024);

    // The 120-second opening deadline never expires an installed handle. An
    // active operation still reconciles healthy and obtains a newly bounded,
    // freshly proven store scope.
    tokio::time::advance(OPEN_DEADLINE).await;
    let report = owner.reconcile();
    assert_eq!(report.cancelled, 0);
    assert_eq!(report.deadlines, 0);
    assert_eq!(owner.operation(id).unwrap().phase, Phase::Active);
    let active_scope = owner.store_scope(id).unwrap();
    let active_store = RecordingStore::new(ObjectStoreCapabilities::IMMUTABLE_BASELINE);
    let active_wrapped = active_scope.wrap(Arc::clone(&active_store));
    assert!(active_wrapped.head(&key("t10/head")).await.is_ok());
    assert_eq!(active_store.entered(), 1);

    // Drain with a retained pin is a typed pending outcome.
    match owner.begin_drain() {
        DrainOutcome::Pending {
            outstanding,
            cleanup_pending,
        } => {
            assert_eq!(outstanding, 1);
            assert!(!cleanup_pending);
        }
        DrainOutcome::Complete => panic!("pinned drain must remain pending"),
    }
    assert_eq!(
        owner.admit_operation(world.reader_b).unwrap_err(),
        LocalError::AdmissionClosed
    );
    assert_eq!(
        owner
            .dispatch_next(immediate_work(&log, OpenOutcome::Opened))
            .unwrap_err(),
        LocalError::AdmissionClosed
    );
    drop(pin);
    // Drain does not cancel admitted work before grace expiry.
    assert_eq!(owner.operation(id).unwrap().phase, Phase::Active);
    tokio::time::advance(DRAIN_INTERVAL).await;
    super::test_wait::wait_released(&owner, id, super::test_wait::LOCAL_WAIT_BOUND)
        .await
        .unwrap();
    assert!(owner.operation(id).is_none());
    assert_eq!(owner.begin_drain(), DrainOutcome::Complete);

    // A failed open records its typed outcome and is cleaned once.
    let failed_owner = world.owner();
    let failed_log = Arc::new(TaskLog::default());
    admitted(&failed_owner, world.reader);
    let parked = parked_work(&failed_log, OpenOutcome::Failed);
    let (failed_id, failed_release, _) = parked.start(&failed_owner).await;
    let failed_pin = failed_owner.pin(failed_id).unwrap();
    failed_release.send(()).unwrap();
    super::test_wait::wait_settled(&failed_owner, failed_id, super::test_wait::LOCAL_WAIT_BOUND)
        .await
        .unwrap();
    let failed_state = failed_owner.operation(failed_id).unwrap();
    assert_eq!(failed_state.phase, Phase::Retiring);
    assert_eq!(failed_state.outcome, Some(OperationOutcome::OpenFailed));
    assert_eq!(failed_state.pins, 1);
    assert_eq!(failed_log.cleanups.load(Ordering::SeqCst), 0);
    drop(failed_pin);
    assert!(failed_owner.operation(failed_id).is_none());
    assert_eq!(failed_log.cleanups.load(Ordering::SeqCst), 1);

    // A retiring operation refuses new pins.
    let retiring_owner = world.owner();
    let retiring_log = Arc::new(TaskLog::default());
    admitted(&retiring_owner, world.reader);
    let parked = parked_work(&retiring_log, OpenOutcome::Opened);
    let (retiring_id, retiring_release, _) = parked.start(&retiring_owner).await;
    retiring_owner.cancel(retiring_id).unwrap();
    assert_eq!(
        retiring_owner.pin(retiring_id).unwrap_err(),
        LocalError::Cancelled(retiring_id)
    );
    assert_eq!(
        retiring_owner.store_scope(retiring_id).unwrap_err(),
        LocalError::Cancelled(retiring_id)
    );
    retiring_release.send(()).unwrap();
    super::test_wait::wait_settled(
        &retiring_owner,
        retiring_id,
        super::test_wait::LOCAL_WAIT_BOUND,
    )
    .await
    .unwrap();
    assert!(retiring_owner.operation(retiring_id).is_none());

    // Desired removal retires an already active operation.
    let removal_world = self::world();
    let removal_owner = removal_world.owner();
    let removal_log = Arc::new(TaskLog::default());
    admitted(&removal_owner, removal_world.reader);
    let removal = run_immediate(&removal_owner, &removal_log, OpenOutcome::Opened).await;
    removal_world.proof.set_desired(Vec::new());
    let report = removal_owner.reconcile();
    assert_eq!(report.cancelled, 1);
    assert_eq!(report.released, 1);
    assert!(removal_owner.operation(removal).is_none());
    assert_eq!(removal_log.cleanups.load(Ordering::SeqCst), 1);

    // Uncertain proof closes new admission and cancels owned work without
    // claiming release before settlement/cleanup.
    let lost_world = self::world();
    let lost_owner = lost_world.owner();
    let lost_log = Arc::new(TaskLog::default());
    admitted(&lost_owner, lost_world.reader);
    let parked = parked_work(&lost_log, OpenOutcome::Opened);
    let (lost_id, lost_release, _) = parked.start(&lost_owner).await;
    let lost_pin = lost_owner.pin(lost_id).unwrap();
    lost_world.proof.set_fail(true);
    let report = lost_owner.reconcile();
    assert!(report.proof_failed);
    assert!(report.admission_closed);
    assert_eq!(report.cancelled, 1);
    assert_eq!(report.released, 0);
    assert_eq!(report.pending, 1);
    assert!(lost_owner.snapshot().admission_closed);
    assert_eq!(
        lost_owner.admit_operation(lost_world.reader_b).unwrap_err(),
        LocalError::AdmissionClosed
    );
    lost_release.send(()).unwrap();
    super::test_wait::wait_settled(&lost_owner, lost_id, super::test_wait::LOCAL_WAIT_BOUND)
        .await
        .unwrap();
    assert_eq!(lost_log.cleanups.load(Ordering::SeqCst), 0);
    drop(lost_pin);
    assert!(lost_owner.operation(lost_id).is_none());
    assert_eq!(lost_log.cleanups.load(Ordering::SeqCst), 1);

    // A failed cleanup is reported by drain as a typed pending outcome.
    let pending_world = self::world();
    let pending_owner = pending_world.owner();
    let pending_log = Arc::new(TaskLog::default());
    admitted(&pending_owner, pending_world.reader);
    let pending_id = run_immediate(&pending_owner, &pending_log, OpenOutcome::Opened).await;
    pending_log.fail_cleanup.store(true, Ordering::SeqCst);
    assert_eq!(
        pending_owner.retire(pending_id).unwrap_err(),
        LocalError::CleanupPending(pending_id)
    );
    assert_eq!(
        pending_owner.pending_cleanup(pending_world.reader),
        Some(pending_id),
        "failed cleanup retains the exact pending record"
    );
    assert_eq!(
        pending_owner
            .dispatch_next(immediate_work(
                &Arc::new(TaskLog::default()),
                OpenOutcome::Opened
            ))
            .unwrap_err(),
        LocalError::CleanupPending(pending_id)
    );
    match pending_owner.begin_drain() {
        DrainOutcome::Pending {
            outstanding,
            cleanup_pending,
        } => {
            assert_eq!(outstanding, 1);
            assert!(cleanup_pending);
        }
        DrainOutcome::Complete => panic!("cleanup failure must remain pending"),
    }
    pending_log.fail_cleanup.store(false, Ordering::SeqCst);
    pending_owner.retry_cleanup(pending_id).unwrap();
    super::test_wait::wait_released(
        &pending_owner,
        pending_id,
        super::test_wait::LOCAL_WAIT_BOUND,
    )
    .await
    .unwrap();
    assert_eq!(pending_owner.pending_cleanup(pending_world.reader), None);
    assert_eq!(pending_owner.shutdown(), DrainOutcome::Complete);
}

#[test]
fn t11_typed_failure_display_is_nonempty() {
    let operator = LocalOperationId {
        assignment: world().reader,
        generation: 7,
    };
    let queued =
        OperationRecord::queued(operator, PhysicalRole::Reader, policy_min(), Instant::now());
    assert!(queued.charge(nid(1)).is_ok());
    assert_eq!(queued.id.assignment(), world().reader);
    let proof_failures = [
        ProofFailure::SourceUnavailable,
        ProofFailure::WrongCluster,
        ProofFailure::UnknownNode,
        ProofFailure::ProfileMismatch,
        ProofFailure::NotDesired,
        ProofFailure::WrongNode,
        ProofFailure::LeaseMissing,
        ProofFailure::LeaseExpired,
        ProofFailure::LeaseMismatch,
        ProofFailure::NodeNotLive,
        ProofFailure::IncarnationChanged,
        ProofFailure::RoleNotAdvertised,
        ProofFailure::FormatMismatch,
        ProofFailure::UnknownPlacement,
    ];
    for failure in proof_failures {
        assert!(!failure.to_string().is_empty());
    }
    let errors = [
        LocalError::Unproven(ProofFailure::NotDesired),
        LocalError::Capacity(CapacityDenial::ReaderSlots),
        LocalError::CapacityConfig(ControlError::InvalidInput),
        LocalError::QueueFull,
        LocalError::AdmissionClosed,
        LocalError::CleanupPending(operator),
        LocalError::GenerationExhausted,
        LocalError::UnknownOperation,
        LocalError::InvalidConfiguration,
        LocalError::Deadline(operator),
        LocalError::Cancelled(operator),
        LocalError::Stale(operator),
    ];
    for error in errors {
        assert!(!error.to_string().is_empty());
    }
}

#[test]
fn t12_dispatch_without_runtime_fails_closed_without_a_reservation() {
    let world = world();
    let owner = world.owner();
    let id = admitted(&owner, world.reader);
    let log = Arc::new(TaskLog::default());
    // Plain `#[test]`: there is deliberately no Tokio runtime here.
    assert_eq!(
        owner
            .dispatch_next(immediate_work(&log, OpenOutcome::Opened))
            .unwrap_err(),
        LocalError::InvalidConfiguration
    );
    let operation = owner.operation(id).unwrap();
    assert_eq!(operation.phase, Phase::Queued);
    assert!(!operation.charged());
    let snapshot = owner.snapshot();
    assert_eq!(snapshot.tasks_started, 0);
    assert_eq!(snapshot.records, 1);
    assert_eq!(snapshot.queued, 1);
    assert_eq!(snapshot.peak, Usage::default());
    assert_eq!(snapshot.held, Usage::default());
    assert_eq!(log.started.load(Ordering::SeqCst), 0);
    // No task was started, so there is nothing to cancel beyond the queue item.
    owner.cancel(id).unwrap();
    assert_idle(&owner);
}

#[tokio::test]
async fn t13_in_flight_cleanup_cannot_be_released_by_a_concurrent_retry() {
    let world = world();
    let owner = Arc::new(world.owner());
    let log = Arc::new(TaskLog::default());
    admitted(&owner, world.reader);
    let id = run_immediate(&owner, &log, OpenOutcome::Opened).await;

    type Reentrant = Arc<Mutex<Option<Result<(), LocalError>>>>;
    type Slot = Arc<Mutex<Option<(Arc<LocalOwner>, LocalOperationId, Reentrant)>>>;
    let slot: Slot = Arc::new(Mutex::new(None));
    let observed: Reentrant = Arc::new(Mutex::new(None));
    let closure_slot = Arc::clone(&slot);
    let work = OpenWork::new(
        Box::new(|_scope| Box::pin(async { OpenOutcome::Opened })),
        Box::new(move || {
            let target = closure_slot.lock().unwrap().clone();
            if let Some((owner, id, observed)) = target {
                // Re-enters the owner while this same cleanup is in flight.
                *observed.lock().unwrap() = Some(owner.retry_cleanup(id));
            }
            Ok(())
        }),
    );
    admitted(&owner, world.writer);
    let reentrant_id = owner.dispatch_next(work).unwrap().unwrap();
    super::test_wait::wait_settled(&owner, reentrant_id, super::test_wait::LOCAL_WAIT_BOUND)
        .await
        .unwrap();
    *slot.lock().unwrap() = Some((Arc::clone(&owner), reentrant_id, Arc::clone(&observed)));
    owner.retire(reentrant_id).unwrap();
    assert_eq!(
        *observed.lock().unwrap(),
        Some(Err(LocalError::CleanupPending(reentrant_id)))
    );
    assert!(owner.operation(reentrant_id).is_none());
    assert_eq!(owner.snapshot().released, 1);
    assert!(owner.operation(id).is_some());
}

// ---------------------------------------------------------------------------
// N1 (review F1): exact assignment incarnation at every checked boundary.
// ---------------------------------------------------------------------------

#[tokio::test(start_paused = true)]
async fn n01_incarnation_rollover_refuses_the_old_assignment_everywhere() {
    let world = world();

    // A coherent new live/durable incarnation with the old desired assignment
    // and old (still fresh) lease is not admissible. No lifetime was accepted
    // and no record is owned, so this is a plain refusal that leaves admission
    // open for a fresh valid observation.
    advertise_incarnation(&world, inc(2));
    let owner = world.owner();
    assert_eq!(
        owner.admit_operation(world.reader).unwrap_err(),
        LocalError::Unproven(ProofFailure::IncarnationChanged)
    );
    let snapshot = owner.snapshot();
    assert_eq!(snapshot.records, 0);
    assert_eq!(snapshot.queued, 0);
    assert_eq!(snapshot.tasks_started, 0);
    assert_eq!(snapshot.charge_scans, 0);
    assert!(!snapshot.admission_closed);

    // Positive control: restoring only the disputed membership identity admits.
    advertise_incarnation(&world, inc(1));
    let queued = admitted(&owner, world.reader);
    owner.cancel(queued).unwrap();
    assert_idle(&owner);

    // The same stale identity observed at queued dispatch is node-wide loss: the
    // queued attempt is discarded, no task starts and this owner is fenced.
    let dispatch_world = self::world();
    let dispatch_owner = dispatch_world.owner();
    admitted(&dispatch_owner, dispatch_world.reader);
    advertise_incarnation(&dispatch_world, inc(2));
    let dispatch_log = Arc::new(TaskLog::default());
    assert_eq!(
        dispatch_owner
            .dispatch_next(immediate_work(&dispatch_log, OpenOutcome::Opened))
            .unwrap_err(),
        LocalError::Unproven(ProofFailure::IncarnationChanged)
    );
    let snapshot = dispatch_owner.snapshot();
    assert_eq!(snapshot.records, 0);
    assert_eq!(snapshot.tasks_started, 0);
    assert_eq!(snapshot.charge_scans, 0);
    assert!(
        snapshot.admission_closed,
        "observed rollover closes admission"
    );
    assert_eq!(dispatch_log.started.load(Ordering::SeqCst), 0);

    // A parked opening cannot install after the coherent rollover, and its
    // charge remains until verified cleanup.
    let install_world = self::world();
    let install_owner = install_world.owner();
    let install_log = Arc::new(TaskLog::default());
    admitted(&install_owner, install_world.reader);
    let parked = parked_work(&install_log, OpenOutcome::Opened);
    let (opening, release, _) = parked.start(&install_owner).await;
    let pin = install_owner.pin(opening).unwrap();
    advertise_incarnation(&install_world, inc(2));
    release.send(()).unwrap();
    super::test_wait::wait_settled(&install_owner, opening, super::test_wait::LOCAL_WAIT_BOUND)
        .await
        .unwrap();
    let rejected = install_owner.operation(opening).unwrap();
    assert_eq!(rejected.phase, Phase::Retiring);
    assert_eq!(rejected.outcome, Some(OperationOutcome::ProofRejected));
    assert!(install_owner.snapshot().admission_closed);
    assert_eq!(install_log.cleanups.load(Ordering::SeqCst), 0);
    assert_eq!(install_owner.snapshot().held.memory_mib(), 1024);
    drop(pin);
    assert!(install_owner.operation(opening).is_none());
    assert_eq!(install_log.cleanups.load(Ordering::SeqCst), 1);
    assert_eq!(install_owner.snapshot().released, 1);

    // Reconciliation observes one snapshot, retires the old active record and
    // closes this owner's lifetime.
    let reconcile_world = self::world();
    let reconcile_owner = reconcile_world.owner();
    admitted(&reconcile_owner, reconcile_world.reader);
    let reconcile_log = Arc::new(TaskLog::default());
    let active = run_immediate(&reconcile_owner, &reconcile_log, OpenOutcome::Opened).await;
    assert_eq!(
        reconcile_owner.operation(active).unwrap().phase,
        Phase::Active
    );
    let active_pin = reconcile_owner.pin(active).unwrap();
    advertise_incarnation(&reconcile_world, inc(2));
    let report = reconcile_owner.reconcile();
    assert!(report.admission_closed);
    assert_eq!(report.cancelled, 1);
    assert!(!report.cleanup_pending);
    let retired = reconcile_owner.operation(active).unwrap();
    assert_eq!(retired.phase, Phase::Retiring);
    assert_eq!(retired.outcome, Some(OperationOutcome::ProofRejected));
    assert_eq!(reconcile_owner.snapshot().held.memory_mib(), 1024);
    assert_eq!(reconcile_log.cleanups.load(Ordering::SeqCst), 0);
    drop(active_pin);
    assert!(reconcile_owner.operation(active).is_none());
    assert_eq!(reconcile_log.cleanups.load(Ordering::SeqCst), 1);

    // A coherent rollover observed at a new admission closes the owner's
    // lifetime immediately, retires the old records and requires a fresh owner.
    let lifetime_world = self::world();
    let lifetime_owner = lifetime_world.owner();
    admitted(&lifetime_owner, lifetime_world.reader);
    let lifetime_log = Arc::new(TaskLog::default());
    let lifetime_active = run_immediate(&lifetime_owner, &lifetime_log, OpenOutcome::Opened).await;
    let lifetime_pin = lifetime_owner.pin(lifetime_active).unwrap();
    rollover_incarnation(&lifetime_world, inc(2));
    let rolled_reader = reincarnate(lifetime_world.reader, inc(2));
    assert_eq!(
        lifetime_owner.admit_operation(rolled_reader).unwrap_err(),
        LocalError::AdmissionClosed
    );
    let lifetime_state = lifetime_owner.operation(lifetime_active).unwrap();
    assert_eq!(lifetime_state.phase, Phase::Retiring);
    assert_eq!(
        lifetime_state.outcome,
        Some(OperationOutcome::ProofRejected),
        "the accepted lifetime cannot be replaced in place"
    );
    assert_eq!(lifetime_owner.snapshot().held.memory_mib(), 1024);
    assert_eq!(lifetime_log.cleanups.load(Ordering::SeqCst), 0);
    drop(lifetime_pin);
    assert!(lifetime_owner.operation(lifetime_active).is_none());
    assert_eq!(lifetime_log.cleanups.load(Ordering::SeqCst), 1);
    let after_rollover = lifetime_world.owner();
    match after_rollover.admit_operation(rolled_reader).unwrap() {
        AdmitOutcome::Admitted(fresh) => assert_eq!(fresh.generation(), 1),
        AdmitOutcome::Coalesced(_) => panic!("fresh owner must allocate the first generation"),
    }

    // A fenced owner cannot reopen for the new incarnation: a fresh owner is
    // required, and its first generation is monotone from zero.
    rollover_incarnation(&world, inc(2));
    let new_reader = reincarnate(world.reader, inc(2));
    assert_eq!(
        dispatch_owner.admit_operation(new_reader).unwrap_err(),
        LocalError::AdmissionClosed
    );
    let fresh_owner = world.owner();
    match fresh_owner.admit_operation(new_reader).unwrap() {
        AdmitOutcome::Admitted(fresh) => assert_eq!(fresh.generation(), 1),
        AdmitOutcome::Coalesced(_) => panic!("fresh owner must allocate the first generation"),
    }
    assert_eq!(fresh_owner.snapshot().queued, 1);
}

// ---------------------------------------------------------------------------
// N2 (review F8): replay is validated before it can coalesce.
// ---------------------------------------------------------------------------

#[tokio::test(start_paused = true)]
async fn n02_replay_requires_open_admission_and_an_eligible_record() {
    let world = world();

    // An eligible active duplicate coalesces with zero new generation, task or
    // charge scan.
    let owner = world.owner();
    admitted(&owner, world.reader);
    let log = Arc::new(TaskLog::default());
    let active = run_immediate(&owner, &log, OpenOutcome::Opened).await;
    let before = owner.snapshot();
    assert_eq!(
        owner.admit_operation(world.reader).unwrap(),
        AdmitOutcome::Coalesced(active)
    );
    let after = owner.snapshot();
    assert_eq!(after.tasks_started, before.tasks_started);
    assert_eq!(after.charge_scans, before.charge_scans);
    assert_eq!(after.records, before.records);
    assert_eq!(
        owner.operation(active).unwrap().generation,
        active.generation()
    );

    // A stale proof is a typed refusal even while the eligible record exists.
    // Exact desired loss retires only that record; the node's proof is healthy,
    // so admission stays open and one owned cleanup releases the charge.
    world.proof.set_desired(Vec::new());
    let before_exact = owner.snapshot();
    assert_eq!(
        owner.admit_operation(world.reader).unwrap_err(),
        LocalError::Unproven(ProofFailure::NotDesired)
    );
    assert!(
        owner.operation(active).is_none(),
        "the exact record was retired and released"
    );
    assert_eq!(log.cleanups.load(Ordering::SeqCst), 1);
    assert_eq!(owner.snapshot().released, before_exact.released + 1);
    assert!(
        !owner.snapshot().admission_closed,
        "exact loss is not node loss"
    );
    assert!(!owner.snapshot().cleanup_pending);
    world.proof.set_desired(vec![
        world.reader,
        world.reader_b,
        world.reader_c,
        world.reader_d,
        world.writer,
    ]);

    // Closed admission wins over an otherwise eligible replay.
    let draining = world.owner();
    admitted(&draining, world.reader);
    let drain_log = Arc::new(TaskLog::default());
    let drain_id = run_immediate(&draining, &drain_log, OpenOutcome::Opened).await;
    match draining.begin_drain() {
        DrainOutcome::Pending { .. } => {}
        DrainOutcome::Complete => panic!("active drain must remain pending"),
    }
    assert_eq!(
        draining.admit_operation(world.reader).unwrap_err(),
        LocalError::AdmissionClosed
    );
    assert_eq!(draining.operation(drain_id).unwrap().phase, Phase::Active);
    assert!(draining.operation(drain_id).is_some());

    // A retained retiring record returns Cancelled and never allocates a new
    // generation.
    let retiring = world.owner();
    admitted(&retiring, world.reader);
    let retiring_log = Arc::new(TaskLog::default());
    let parked = parked_work(&retiring_log, OpenOutcome::Opened);
    let (retiring_id, release, _) = parked.start(&retiring).await;
    retiring.cancel(retiring_id).unwrap();
    assert_eq!(
        retiring.admit_operation(world.reader).unwrap_err(),
        LocalError::Cancelled(retiring_id)
    );
    release.send(()).unwrap();
    super::test_wait::wait_settled(&retiring, retiring_id, super::test_wait::LOCAL_WAIT_BOUND)
        .await
        .unwrap();
    // The next admission after actual release is monotone.
    let replacement = admitted(&retiring, world.reader);
    assert_eq!(replacement.generation(), retiring_id.generation() + 1);

    // Cleanup quarantine wins over replay and refuses the same record.
    let failing = world.owner();
    admitted(&failing, world.reader);
    let failing_log = Arc::new(TaskLog::default());
    let failing_id = run_immediate(&failing, &failing_log, OpenOutcome::Opened).await;
    failing_log.fail_cleanup.store(true, Ordering::SeqCst);
    assert_eq!(
        failing.retire(failing_id).unwrap_err(),
        LocalError::CleanupPending(failing_id)
    );
    assert_eq!(
        failing.admit_operation(world.reader).unwrap_err(),
        LocalError::CleanupPending(failing_id)
    );
    failing_log.fail_cleanup.store(false, Ordering::SeqCst);
    failing.retry_cleanup(failing_id).unwrap();
    let readmitted = admitted(&failing, world.reader);
    assert_eq!(readmitted.generation(), failing_id.generation() + 1);
}

// ---------------------------------------------------------------------------
// N3 (review F2): scoped calls own their operation lifetime.
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum CallMethod {
    Put,
    Get,
    Head,
    Delete,
}

impl CallMethod {
    const fn index(self) -> usize {
        match self {
            Self::Put => 0,
            Self::Get => 1,
            Self::Head => 2,
            Self::Delete => 3,
        }
    }
}

async fn invoke(
    store: &ScopedObjectStore<RecordingStore>,
    method: CallMethod,
) -> Result<(), ObjectStoreError> {
    let limits = limits(0);
    match method {
        CallMethod::Put => store
            .put(
                &key("call/put"),
                &ContentDescriptor::new(0, ContentDigest::sha256_v1(b"")),
                b"",
                PutPrecondition::IfAbsent,
                &limits,
            )
            .await
            .map(|_| ()),
        CallMethod::Get => store.get(&key("call/get"), None, &limits).await.map(|_| ()),
        CallMethod::Head => store.head(&key("call/head")).await.map(|_| ()),
        CallMethod::Delete => store.delete(&key("call/delete")).await,
    }
}

#[tokio::test]
async fn n03_each_scoped_call_retains_its_operation_until_provider_settlement() {
    for method in [
        CallMethod::Put,
        CallMethod::Get,
        CallMethod::Head,
        CallMethod::Delete,
    ] {
        let world = world();
        let owner = world.owner();
        admitted(&owner, world.reader);
        let log = Arc::new(TaskLog::default());
        let id = run_immediate(&owner, &log, OpenOutcome::Opened).await;
        let scope = owner.store_scope(id).unwrap();
        let inner = RecordingStore::parked(ObjectStoreCapabilities::IMMUTABLE_BASELINE);
        let wrapped = Arc::new(scope.wrap(Arc::clone(&inner)));
        let call = tokio::spawn({
            let wrapped = Arc::clone(&wrapped);
            async move { invoke(&wrapped, method).await }
        });
        inner.wait_until(|store| store.entry(method) == 1).await;
        assert_eq!(owner.operation(id).unwrap().calls_active, 1, "{method:?}");

        // No model pin exists: the scoped call itself is the owned lifetime.
        owner.cancel(id).unwrap();
        let cancelled = owner.operation(id).unwrap();
        assert_eq!(cancelled.phase, Phase::Retiring, "{method:?}");
        assert_eq!(cancelled.calls_active, 1, "{method:?}");
        assert_eq!(log.cleanups.load(Ordering::SeqCst), 0, "{method:?}");
        assert_eq!(owner.snapshot().held.memory_mib(), 1024, "{method:?}");
        assert_eq!(
            owner.snapshot().tasks_started,
            1,
            "{method:?}: no replacement task starts while the call is unresolved"
        );

        // Actual provider settlement permits exactly one cleanup and release.
        inner.release(1);
        assert!(matches!(
            call.await.unwrap(),
            Err(ObjectStoreError::Cancelled)
        ));
        super::test_wait::wait_released(&owner, id, super::test_wait::LOCAL_WAIT_BOUND)
            .await
            .unwrap();
        assert!(owner.operation(id).is_none());
        assert_eq!(log.cleanups.load(Ordering::SeqCst), 1, "{method:?}");
        assert_eq!(owner.snapshot().released, 1, "{method:?}");
        assert!(matches!(
            owner.admit_operation(world.reader_b),
            Ok(AdmitOutcome::Admitted(_))
        ));
    }
}

#[tokio::test(start_paused = true)]
async fn n03b_dropped_call_futures_fence_the_exact_lifetime() {
    // Dropping before dispatch performs no provider call and no quarantine.
    let wait_world = world_with(profile_both(4, 2, 2), share(1, 8, 32), policy_min(), 4);
    let owner = wait_world.owner();
    admitted(&owner, wait_world.reader);
    let log = Arc::new(TaskLog::default());
    let id = run_immediate(&owner, &log, OpenOutcome::Opened).await;
    let scope = owner.store_scope(id).unwrap();
    let inner = RecordingStore::parked(ObjectStoreCapabilities::IMMUTABLE_BASELINE);
    let wrapped = Arc::new(scope.wrap(Arc::clone(&inner)));
    let waiting = tokio::spawn({
        let wrapped = Arc::clone(&wrapped);
        async move { wrapped.get(&key("drop/wait"), None, &limits(MIB)).await }
    });
    poll_until(
        "n03b waiting GET admitted",
        Some(id),
        || owner.snapshot().predispatch_calls == 1,
        || {
            format!(
                "expected=predispatch_calls==1 owner_snapshot={:?} operation={:?} store={{ {} }} available_credit={} available_permits={}",
                owner.snapshot(),
                owner.operation(id),
                inner.diagnostic_state(),
                owner.available_get_credit(),
                owner.available_provider_calls(),
            )
        },
    )
    .await;
    assert_eq!(inner.entered(), 0);
    waiting.abort();
    let _ = waiting.await;
    poll_until(
        "n03b dropped waiter abandoned",
        Some(id),
        || owner.snapshot().predispatch_calls == 0,
        || {
            format!(
                "expected=predispatch_calls==0 owner_snapshot={:?} operation={:?} store={{ {} }} available_credit={} available_permits={}",
                owner.snapshot(),
                owner.operation(id),
                inner.diagnostic_state(),
                owner.available_get_credit(),
                owner.available_provider_calls(),
            )
        },
    )
    .await;
    assert_eq!(inner.entered(), 0, "no provider call before dispatch");
    assert!(!owner.snapshot().cleanup_pending);
    assert_eq!(owner.operation(id).unwrap().calls_waiting, 0);

    // Dropping after dispatch retains the charge and provider capacity and
    // quarantines admission without claiming settlement.
    let dropped_world = world_with(profile_both(4, 2, 2), share(128, 1, 32), policy_min(), 4);
    let dropped_owner = dropped_world.owner();
    admitted(&dropped_owner, dropped_world.reader);
    let dropped_log = Arc::new(TaskLog::default());
    let dropped_id = run_immediate(&dropped_owner, &dropped_log, OpenOutcome::Opened).await;
    let dropped_scope = dropped_owner.store_scope(dropped_id).unwrap();
    let dropped_inner = RecordingStore::parked(ObjectStoreCapabilities::IMMUTABLE_BASELINE);
    let dropped_wrapped = Arc::new(dropped_scope.wrap(Arc::clone(&dropped_inner)));
    let dispatched = tokio::spawn({
        let wrapped = Arc::clone(&dropped_wrapped);
        async move { wrapped.head(&key("drop/dispatched")).await }
    });
    dropped_inner
        .wait_until(|store| store.entry(CallMethod::Head) == 1)
        .await;
    assert_eq!(dropped_owner.available_provider_calls(), 0);
    dispatched.abort();
    let _ = dispatched.await;
    wait_operation_uncertain(&dropped_owner, dropped_id).await;
    let quarantined = dropped_owner.snapshot();
    assert!(quarantined.cleanup_pending);
    assert_eq!(quarantined.held.memory_mib(), 1024);
    assert_eq!(dropped_log.cleanups.load(Ordering::SeqCst), 0);
    // The forgotten permit is never donated to another call.
    assert_eq!(dropped_owner.available_provider_calls(), 0);
    assert_eq!(
        dropped_owner
            .admit_operation(dropped_world.reader_b)
            .unwrap_err(),
        LocalError::CleanupPending(dropped_id)
    );
    // A retained uncertain record is not an acquisition authority, even before
    // quarantine wins over the identity check.
    assert_eq!(
        dropped_owner.pin(dropped_id).unwrap_err(),
        LocalError::Cancelled(dropped_id)
    );
    assert_eq!(
        dropped_owner.store_scope(dropped_id).unwrap_err(),
        LocalError::Cancelled(dropped_id)
    );
    assert_eq!(
        dropped_owner.cancel(dropped_id).unwrap_err(),
        LocalError::CleanupPending(dropped_id)
    );
    assert_eq!(
        dropped_owner.retry_cleanup(dropped_id).unwrap_err(),
        LocalError::CleanupPending(dropped_id)
    );
    assert_eq!(dropped_log.cleanups.load(Ordering::SeqCst), 0);

    // A surviving scope cannot dispatch after the supervisor is dropped.
    let owner_drop_world = world();
    let owner_drop = owner_drop_world.owner();
    admitted(&owner_drop, owner_drop_world.reader);
    let owner_drop_log = Arc::new(TaskLog::default());
    let owner_drop_id = run_immediate(&owner_drop, &owner_drop_log, OpenOutcome::Opened).await;
    let surviving_scope = owner_drop.store_scope(owner_drop_id).unwrap();
    let after_drop_store = RecordingStore::new(ObjectStoreCapabilities::IMMUTABLE_BASELINE);
    let surviving = Arc::new(surviving_scope.wrap(Arc::clone(&after_drop_store)));
    drop(owner_drop);
    assert!(matches!(
        surviving.head(&key("drop/owner")).await,
        Err(ObjectStoreError::Cancelled)
    ));
    assert_eq!(after_drop_store.entered(), 0);
}

// ---------------------------------------------------------------------------
// N4 (review F3/F4): phase deadlines and graceful drain.
// ---------------------------------------------------------------------------

#[tokio::test(start_paused = true)]
async fn n04_delayed_timer_cannot_dispatch_after_drain_grace() {
    for opening in [false, true] {
        for method in [
            CallMethod::Put,
            CallMethod::Get,
            CallMethod::Head,
            CallMethod::Delete,
        ] {
            let world = world();
            let owner = world.owner();
            admitted(&owner, world.reader);
            let log = Arc::new(TaskLog::default());
            let (id, scope, release) = if opening {
                let (id, _, release, _) = probe_work(&log, OpenOutcome::Opened).start(&owner).await;
                (id, owner.store_scope(id).unwrap(), Some(release))
            } else {
                let id = run_immediate(&owner, &log, OpenOutcome::Opened).await;
                (id, owner.store_scope(id).unwrap(), None)
            };
            let pin = owner.pin(id).unwrap();
            let store = RecordingStore::new(ObjectStoreCapabilities::IMMUTABLE_BASELINE);
            let wrapped = scope.wrap(Arc::clone(&store));
            let _ = owner.begin_drain();
            assert!(scope.deadline() > Instant::now() + DRAIN_INTERVAL);
            assert!(
                invoke(&wrapped, method).await.is_ok(),
                "{opening} {method:?}"
            );
            assert_eq!(store.entry(method), 1);
            {
                let state = owner.inner.lock();
                let timer = state.timer.as_ref().expect("retained timer");
                timer.abort();
                assert!(!timer.is_finished(), "abort has not run the timer task");
            }
            tokio::time::advance(DRAIN_INTERVAL).await;
            assert_eq!(
                owner.operation(id).unwrap().phase,
                if opening {
                    Phase::Opening
                } else {
                    Phase::Active
                }
            );
            assert!(
                !owner
                    .inner
                    .lock()
                    .record(id)
                    .unwrap()
                    .cancellation
                    .is_cancelled()
            );
            let result = invoke(&wrapped, method).await;
            assert_eq!(
                store.entry(method),
                1,
                "no provider entry after grace: {opening} {method:?}"
            );
            assert!(
                matches!(result, Err(ObjectStoreError::Cancelled)),
                "{opening} {method:?}: {result:?}"
            );
            assert_eq!(store.get_bytes(), 0);
            assert!(
                owner
                    .inner
                    .lock()
                    .record(id)
                    .unwrap()
                    .cancellation
                    .is_cancelled()
            );
            assert_eq!(owner.operation(id).unwrap().phase, Phase::Retiring);
            assert_eq!(owner.snapshot().held.memory_mib(), 1024);
            assert_eq!(log.cleanups.load(Ordering::SeqCst), 0);
            if let Some(release) = release {
                release.send(()).unwrap();
                super::test_wait::wait_settled(&owner, id, super::test_wait::LOCAL_WAIT_BOUND)
                    .await
                    .unwrap();
            }
            drop(pin);
            assert!(owner.operation(id).is_none());
            assert_eq!(log.cleanups.load(Ordering::SeqCst), 1);
        }
    }
}

#[tokio::test(start_paused = true)]
async fn n04_reconcile_rechecks_phase_boundary_after_record_scan() {
    for opening in [false, true] {
        let world = world();
        let owner = world.owner();
        admitted(&owner, world.reader);
        let log = Arc::new(TaskLog::default());
        let (id, release) = if opening {
            let (id, _, release, _) = probe_work(&log, OpenOutcome::Opened).start(&owner).await;
            (id, Some(release))
        } else {
            (run_immediate(&owner, &log, OpenOutcome::Opened).await, None)
        };
        let pin = owner.pin(id).unwrap();
        if !opening {
            let _ = owner.begin_drain();
        }
        let before = owner.snapshot();
        let observations = world.proof.observations();
        let inner = Arc::clone(&owner.inner);
        *owner.inner.reconcile_after_scan.lock().unwrap() = Some(Box::new(move || {
            *inner.reconcile_clock_offset.lock().unwrap() = if opening {
                OPEN_DEADLINE
            } else {
                DRAIN_INTERVAL
            };
        }));
        let report = owner.reconcile();
        assert_eq!(world.proof.observations(), observations + 1);
        assert_eq!(report.cancelled, 1, "crossed boundary: opening={opening}");
        assert_eq!(report.deadlines, 1);
        assert_eq!(report.pending, 1);
        assert_eq!(report.released, 0);
        let record = owner.operation(id).unwrap();
        assert_eq!(record.phase, Phase::Retiring);
        assert_eq!(
            record.outcome,
            Some(if opening {
                OperationOutcome::Deadline
            } else {
                OperationOutcome::Cancelled
            })
        );
        assert_eq!(owner.snapshot().held.memory_mib(), before.held.memory_mib());
        assert_eq!(owner.snapshot().tasks_started, before.tasks_started);
        assert_eq!(owner.snapshot().charge_scans, before.charge_scans);
        assert_eq!(log.cleanups.load(Ordering::SeqCst), 0);
        let repeat = owner.reconcile();
        assert_eq!(repeat.cancelled, 0);
        assert_eq!(repeat.deadlines, 0);
        if let Some(release) = release {
            release.send(()).unwrap();
            super::test_wait::wait_settled(&owner, id, super::test_wait::LOCAL_WAIT_BOUND)
                .await
                .unwrap();
        }
        drop(pin);
        assert!(owner.operation(id).is_none());
        assert_eq!(log.cleanups.load(Ordering::SeqCst), 1);
    }
}

#[tokio::test(start_paused = true)]
async fn n04_predispatch_waiters_recheck_grace_before_provider_entry() {
    for method in [CallMethod::Head, CallMethod::Get] {
        let world = world_with(profile_both(4, 2, 2), share(128, 1, 32), policy_min(), 4);
        let owner = world.owner();
        admitted(&owner, world.reader);
        let log = Arc::new(TaskLog::default());
        let id = run_immediate(&owner, &log, OpenOutcome::Opened).await;
        let pin = owner.pin(id).unwrap();
        let scope = owner.store_scope(id).unwrap();
        let store = RecordingStore::parked(ObjectStoreCapabilities::IMMUTABLE_BASELINE);
        let wrapped = Arc::new(scope.wrap(Arc::clone(&store)));
        tokio::time::advance(Duration::from_secs(1)).await;
        let held = tokio::spawn({
            let wrapped = Arc::clone(&wrapped);
            async move { wrapped.head(&key("n04/held")).await }
        });
        store
            .wait_until(|store| store.entry(CallMethod::Head) == 1)
            .await;
        let _ = owner.begin_drain();
        owner.inner.lock().timer.as_ref().unwrap().abort();
        let waiting = tokio::spawn({
            let wrapped = Arc::clone(&wrapped);
            async move {
                if method == CallMethod::Get {
                    wrapped
                        .get(&key("n04/waiting"), None, &limits(MIB))
                        .await
                        .map(|_| ())
                } else {
                    invoke(&wrapped, method).await
                }
            }
        });
        poll_until(
            "n04 predispatch waiter registered",
            Some(id),
            || owner.snapshot().predispatch_calls == 1,
            || {
                format!(
                    "expected=predispatch_calls==1 owner_snapshot={:?} operation={:?} store={{ {} }} available_credit={} available_permits={}",
                    owner.snapshot(),
                    owner.operation(id),
                    store.diagnostic_state(),
                    owner.available_get_credit(),
                    owner.available_provider_calls(),
                )
            },
        )
        .await;
        if method == CallMethod::Get {
            poll_until(
                "n04 credit available before grace expiry",
                Some(id),
                || owner.available_get_credit() >= credit_units(MIB),
                || {
                    format!(
                        "expected=available_get_credit>={} owner_snapshot={:?} operation={:?} store={{ {} }} available_credit={} available_permits={}",
                        credit_units(MIB),
                        owner.snapshot(),
                        owner.operation(id),
                        store.diagnostic_state(),
                        owner.available_get_credit(),
                        owner.available_provider_calls(),
                    )
                },
            )
            .await;
        }
        assert_eq!(owner.operation(id).unwrap().calls_active, 1);
        assert_eq!(owner.operation(id).unwrap().calls_waiting, 1);
        let credit_before = owner.available_get_credit();
        if method == CallMethod::Get {
            assert!(credit_before >= credit_units(MIB));
        }
        tokio::time::advance(DRAIN_INTERVAL).await;
        assert_eq!(owner.operation(id).unwrap().phase, Phase::Active);
        assert_eq!(
            store.entry(method),
            if method == CallMethod::Head { 1 } else { 0 }
        );
        store.release(2);
        assert!(held.await.unwrap().is_ok());
        assert!(matches!(
            waiting.await.unwrap(),
            Err(ObjectStoreError::Cancelled)
        ));
        assert_eq!(store.entry(CallMethod::Head), 1);
        assert_eq!(store.entry(CallMethod::Get), 0);
        assert_eq!(store.get_bytes(), 0);
        assert_eq!(owner.available_get_credit(), credit_before);
        let record = owner.operation(id).unwrap();
        assert_eq!(record.phase, Phase::Retiring);
        assert_eq!(record.calls_active, 0);
        assert_eq!(record.calls_waiting, 0);
        assert_eq!(owner.snapshot().predispatch_calls, 0);
        assert_eq!(owner.available_provider_calls(), 1);
        assert_eq!(owner.snapshot().held.memory_mib(), 1024);
        assert_eq!(log.cleanups.load(Ordering::SeqCst), 0);
        drop(pin);
        assert!(owner.operation(id).is_none());
        assert_eq!(log.cleanups.load(Ordering::SeqCst), 1);
    }
}

#[tokio::test(start_paused = true)]
async fn n04_phase_deadlines_and_graceful_drain_are_independent() {
    // An overdue opening is cancelled by the owned timer without reconcile and
    // stays charged until actual settlement.
    let timer_world = world();
    let timer_owner = timer_world.owner();
    admitted(&timer_owner, timer_world.reader);
    let timer_log = Arc::new(TaskLog::default());
    let probe = probe_work(&timer_log, OpenOutcome::Opened);
    let (timer_id, timer_scope, timer_release, _) = probe.start(&timer_owner).await;
    tokio::time::advance(OPEN_DEADLINE).await;
    poll_until(
        "n04 opening deadline cancels scope",
        Some(timer_id),
        || timer_scope.cancellation().is_cancelled(),
        || {
            format!(
                "expected=scope_cancellation owner_snapshot={:?} operation={:?} cancelled={} available_credit={} available_permits={}",
                timer_owner.snapshot(),
                timer_owner.operation(timer_id),
                timer_scope.cancellation().is_cancelled(),
                timer_owner.available_get_credit(),
                timer_owner.available_provider_calls(),
            )
        },
    )
    .await;
    let overdue = timer_owner.operation(timer_id).unwrap();
    assert_eq!(overdue.phase, Phase::Retiring);
    assert_eq!(overdue.outcome, Some(OperationOutcome::Deadline));
    assert_eq!(timer_owner.snapshot().held.memory_mib(), 1024);
    assert_eq!(timer_log.cleanups.load(Ordering::SeqCst), 0);
    timer_release.send(()).unwrap();
    super::test_wait::wait_settled(&timer_owner, timer_id, super::test_wait::LOCAL_WAIT_BOUND)
        .await
        .unwrap();
    assert!(timer_owner.operation(timer_id).is_none());
    assert_eq!(timer_log.cleanups.load(Ordering::SeqCst), 1);

    // An installed handle survives the opening deadline and obtains a freshly
    // proven, bounded scope.
    let active_world = world();
    let active_owner = active_world.owner();
    admitted(&active_owner, active_world.reader);
    let active_log = Arc::new(TaskLog::default());
    let active_id = run_immediate(&active_owner, &active_log, OpenOutcome::Opened).await;
    tokio::time::advance(OPEN_DEADLINE + Duration::from_secs(1)).await;
    let report = active_owner.reconcile();
    assert_eq!(report.cancelled, 0);
    assert_eq!(report.deadlines, 0);
    assert_eq!(
        active_owner.operation(active_id).unwrap().phase,
        Phase::Active
    );
    let active_scope = active_owner.store_scope(active_id).unwrap();
    let active_store = RecordingStore::new(ObjectStoreCapabilities::IMMUTABLE_BASELINE);
    let active_wrapped = active_scope.wrap(Arc::clone(&active_store));
    assert!(active_wrapped.head(&key("n4/head")).await.is_ok());
    assert_eq!(active_store.entered(), 1);

    // Drain keeps admitted work running until grace expiry; entry and new active
    // scopes are closed immediately.
    let drain_world = world();
    let drain_owner = drain_world.owner();
    admitted(&drain_owner, drain_world.reader);
    let drain_log = Arc::new(TaskLog::default());
    let drain_id = run_immediate(&drain_owner, &drain_log, OpenOutcome::Opened).await;
    let drain_pin = drain_owner.pin(drain_id).unwrap();
    let issued_before = drain_owner.store_scope(drain_id).unwrap();
    let drain_watch = drain_owner.watch_lifecycle(drain_id).unwrap();
    match drain_owner.begin_drain() {
        DrainOutcome::Pending { outstanding, .. } => assert_eq!(outstanding, 1),
        DrainOutcome::Complete => panic!("active drain must remain pending"),
    }
    let drain_due = Instant::now() + DRAIN_INTERVAL;
    assert_eq!(
        drain_owner
            .admit_operation(drain_world.reader_b)
            .unwrap_err(),
        LocalError::AdmissionClosed
    );
    assert_eq!(
        drain_owner
            .dispatch_next(immediate_work(&drain_log, OpenOutcome::Opened))
            .unwrap_err(),
        LocalError::AdmissionClosed
    );
    assert_eq!(
        drain_owner.store_scope(drain_id).unwrap_err(),
        LocalError::Cancelled(drain_id)
    );
    // A scope issued before the drain remains usable during grace.
    let during_grace = RecordingStore::new(ObjectStoreCapabilities::IMMUTABLE_BASELINE);
    let during_wrapped = issued_before.wrap(Arc::clone(&during_grace));
    assert!(during_wrapped.delete(&key("n4/during")).await.is_ok());
    assert_eq!(during_grace.entered(), 1);
    assert_not_cancelled_before_due(
        &drain_owner,
        drain_id,
        &issued_before.cancellation(),
        &drain_watch,
        drain_due,
        "n4 active drain grace",
        || {
            assert_eq!(
                drain_owner.operation(drain_id).unwrap().phase,
                Phase::Active
            );
            assert_eq!(drain_owner.operation(drain_id).unwrap().pins, 1);
            assert_eq!(drain_owner.snapshot().held.memory_mib(), 1024);
            assert_eq!(drain_log.cleanups.load(Ordering::SeqCst), 0);
        },
        || {
            format!(
                "cancelled={} owner_snapshot={:?} operation={:?} cleanups={}",
                issued_before.cancellation().is_cancelled(),
                drain_owner.snapshot(),
                drain_owner.operation(drain_id),
                drain_log.cleanups.load(Ordering::SeqCst),
            )
        },
    )
    .await;
    assert_eq!(drain_log.cleanups.load(Ordering::SeqCst), 0);
    assert_eq!(drain_owner.snapshot().held.memory_mib(), 1024);
    advance_to_due(drain_due, "n4 active drain grace").await;
    poll_until(
        "n04 active drain grace retires operation",
        Some(drain_id),
        || {
            drain_owner
                .operation(drain_id)
                .is_some_and(|record| record.phase == Phase::Retiring)
        },
        || {
            format!(
                "expected=phase==Retiring owner_snapshot={:?} operation={:?} cancelled={} cleanups={}",
                drain_owner.snapshot(),
                drain_owner.operation(drain_id),
                issued_before.cancellation().is_cancelled(),
                drain_log.cleanups.load(Ordering::SeqCst),
            )
        },
    )
    .await;
    assert_eq!(drain_owner.operation(drain_id).unwrap().pins, 1);
    assert_eq!(drain_owner.snapshot().held.memory_mib(), 1024);
    assert_eq!(drain_log.cleanups.load(Ordering::SeqCst), 0);
    drop(drain_pin);
    assert!(drain_owner.operation(drain_id).is_none());
    assert_eq!(drain_log.cleanups.load(Ordering::SeqCst), 1);

    // Repeated drain never extends grace; shutdown still cancels immediately.
    let repeat_world = world();
    let repeat_owner = repeat_world.owner();
    admitted(&repeat_owner, repeat_world.reader);
    let repeat_log = Arc::new(TaskLog::default());
    let repeat_id = run_immediate(&repeat_owner, &repeat_log, OpenOutcome::Opened).await;
    let repeat_pin = repeat_owner.pin(repeat_id).unwrap();
    let repeat_scope = repeat_owner.store_scope(repeat_id).unwrap();
    let repeat_watch = repeat_owner.watch_lifecycle(repeat_id).unwrap();
    let _ = repeat_owner.begin_drain();
    let repeat_due = Instant::now() + DRAIN_INTERVAL;
    tokio::time::advance(Duration::from_secs(20)).await;
    let _ = repeat_owner.begin_drain();
    assert_not_cancelled_before_due(
        &repeat_owner,
        repeat_id,
        &repeat_scope.cancellation(),
        &repeat_watch,
        repeat_due,
        "n4 repeated drain grace",
        || {
            assert_eq!(
                repeat_owner.operation(repeat_id).unwrap().phase,
                Phase::Active
            );
            assert_eq!(repeat_owner.operation(repeat_id).unwrap().pins, 1);
            assert_eq!(repeat_owner.snapshot().held.memory_mib(), 1024);
            assert_eq!(repeat_log.cleanups.load(Ordering::SeqCst), 0);
        },
        || {
            format!(
                "cancelled={} owner_snapshot={:?} operation={:?} cleanups={}",
                repeat_scope.cancellation().is_cancelled(),
                repeat_owner.snapshot(),
                repeat_owner.operation(repeat_id),
                repeat_log.cleanups.load(Ordering::SeqCst),
            )
        },
    )
    .await;
    advance_to_due(repeat_due, "n4 repeated drain grace").await;
    poll_until(
        "n04 repeated drain grace retires operation",
        Some(repeat_id),
        || {
            repeat_owner
                .operation(repeat_id)
                .is_some_and(|record| record.phase == Phase::Retiring)
        },
        || {
            format!(
                "expected=phase==Retiring owner_snapshot={:?} operation={:?} cancelled={} cleanups={}",
                repeat_owner.snapshot(),
                repeat_owner.operation(repeat_id),
                repeat_scope.cancellation().is_cancelled(),
                repeat_log.cleanups.load(Ordering::SeqCst),
            )
        },
    )
    .await;
    let _ = repeat_owner.shutdown();
    assert_eq!(
        repeat_owner.operation(repeat_id).unwrap().phase,
        Phase::Retiring
    );
    assert_eq!(repeat_owner.snapshot().held.memory_mib(), 1024);
    drop(repeat_pin);
    assert!(repeat_owner.operation(repeat_id).is_none());

    // An opening that has not settled cannot install after drain began.
    let install_world = world();
    let install_owner = install_world.owner();
    admitted(&install_owner, install_world.reader);
    let install_log = Arc::new(TaskLog::default());
    let install_parked = parked_work(&install_log, OpenOutcome::Opened);
    let (install_id, install_release, _) = install_parked.start(&install_owner).await;
    let install_pin = install_owner.pin(install_id).unwrap();
    let _ = install_owner.begin_drain();
    install_release.send(()).unwrap();
    super::test_wait::wait_settled(
        &install_owner,
        install_id,
        super::test_wait::LOCAL_WAIT_BOUND,
    )
    .await
    .unwrap();
    let install_state = install_owner.operation(install_id).unwrap();
    assert_eq!(install_state.phase, Phase::Retiring);
    assert_ne!(install_state.outcome, Some(OperationOutcome::Installed));
    assert_eq!(install_owner.snapshot().held.memory_mib(), 1024);
    drop(install_pin);
    assert!(install_owner.operation(install_id).is_none());
}

// ---------------------------------------------------------------------------
// N5 (review F5): settlement notification cannot be lost.
// ---------------------------------------------------------------------------

#[tokio::test]
async fn n05_settlement_notification_is_registered_before_the_state_check() {
    let world = world();

    // Already-settled control.
    let settled_owner = world.owner();
    admitted(&settled_owner, world.reader);
    let settled_log = Arc::new(TaskLog::default());
    let settled = run_immediate(&settled_owner, &settled_log, OpenOutcome::Opened).await;
    super::test_wait::wait_settled(&settled_owner, settled, super::test_wait::LOCAL_WAIT_BOUND)
        .await
        .unwrap();

    // Forced interleaving: settlement happens after the waiter checked the
    // unsettled record and before it awaits, which the pre-fix registration
    // order would miss.
    let hooked_owner = world.owner();
    admitted(&hooked_owner, world.reader);
    let hooked_log = Arc::new(TaskLog::default());
    let hooked_parked = parked_work(&hooked_log, OpenOutcome::Opened);
    let (hooked_id, hooked_release, _) = hooked_parked.start(&hooked_owner).await;
    let owner_ref = &hooked_owner;
    super::test_wait::wait_settled_hooked(
        &hooked_owner,
        hooked_id,
        super::test_wait::LOCAL_WAIT_BOUND,
        move || {
            owner_ref.settle_for_test(hooked_id, OpenOutcome::Opened);
        },
    )
    .await
    .unwrap();
    assert!(hooked_owner.operation(hooked_id).unwrap().settled);
    hooked_release.send(()).unwrap();

    // Ordinary pending waiter control.
    let pending_owner = world.owner();
    admitted(&pending_owner, world.reader);
    let pending_log = Arc::new(TaskLog::default());
    let pending_parked = parked_work(&pending_log, OpenOutcome::Opened);
    let (pending_id, pending_release, _) = pending_parked.start(&pending_owner).await;
    let (registered, registered_rx) = oneshot::channel();
    let waiter = tokio::spawn({
        let owner = Arc::new(pending_owner);
        async move {
            super::test_wait::wait_settled_hooked(
                &owner,
                pending_id,
                super::test_wait::LOCAL_WAIT_BOUND,
                move || {
                    let _ = registered.send(());
                },
            )
            .await
        }
    });
    registered_rx
        .await
        .expect("waiter registered before awaiting");
    pending_release.send(()).unwrap();
    waiter.await.unwrap().unwrap();
}

// ---------------------------------------------------------------------------
// N6 (review F6): panics reach supervised settlement or typed quarantine.
// ---------------------------------------------------------------------------

#[tokio::test]
async fn n06_opening_and_cleanup_unwinds_retain_owned_ownership() {
    let world = world();

    // Panic while constructing the opening body.
    let construct_owner = world.owner();
    admitted(&construct_owner, world.reader);
    let construct_log = Arc::new(TaskLog::default());
    let construct_work = OpenWork::new(
        Box::new(|_scope| panic!("body construction panic")),
        cleanup_runner(&construct_log),
    );
    let construct_id = construct_owner
        .dispatch_next(construct_work)
        .unwrap()
        .unwrap();
    let construct_pin = construct_owner.pin(construct_id).unwrap();
    super::test_wait::wait_settled(
        &construct_owner,
        construct_id,
        super::test_wait::LOCAL_WAIT_BOUND,
    )
    .await
    .unwrap();
    let constructed = construct_owner.operation(construct_id).unwrap();
    assert_eq!(constructed.phase, Phase::Retiring);
    assert_eq!(constructed.outcome, Some(OperationOutcome::OpenFailed));
    assert_eq!(construct_log.cleanups.load(Ordering::SeqCst), 0);
    assert_eq!(construct_owner.snapshot().held.memory_mib(), 1024);
    drop(construct_pin);
    assert!(construct_owner.operation(construct_id).is_none());
    assert_eq!(construct_log.cleanups.load(Ordering::SeqCst), 1);

    // Panic while polling the opening future.
    let poll_owner = world.owner();
    admitted(&poll_owner, world.reader);
    let poll_log = Arc::new(TaskLog::default());
    let poll_work = OpenWork::new(
        Box::new(|_scope| Box::pin(async { panic!("body polling panic") })),
        cleanup_runner(&poll_log),
    );
    let poll_id = poll_owner.dispatch_next(poll_work).unwrap().unwrap();
    let poll_pin = poll_owner.pin(poll_id).unwrap();
    super::test_wait::wait_settled(&poll_owner, poll_id, super::test_wait::LOCAL_WAIT_BOUND)
        .await
        .unwrap();
    let polled = poll_owner.operation(poll_id).unwrap();
    assert_eq!(polled.phase, Phase::Retiring);
    assert_eq!(polled.outcome, Some(OperationOutcome::OpenFailed));
    drop(poll_pin);
    assert!(poll_owner.operation(poll_id).is_none());
    assert_eq!(poll_log.cleanups.load(Ordering::SeqCst), 1);

    // A cleanup callback unwind is an uncertain partial action, not verified
    // success. It retains the charge, blocks admission and refuses retry.
    let panic_owner = world.owner();
    admitted(&panic_owner, world.reader_b);
    let other_log = Arc::new(TaskLog::default());
    let other_id = run_immediate(&panic_owner, &other_log, OpenOutcome::Opened).await;
    admitted(&panic_owner, world.reader);
    let panic_work = OpenWork::new(
        Box::new(|_scope| Box::pin(async { OpenOutcome::Opened })),
        Box::new(|| panic!("cleanup panic")),
    );
    let panic_id = panic_owner.dispatch_next(panic_work).unwrap().unwrap();
    super::test_wait::wait_settled(&panic_owner, panic_id, super::test_wait::LOCAL_WAIT_BOUND)
        .await
        .unwrap();
    let queued = admitted(&panic_owner, world.writer);
    assert_eq!(
        panic_owner.retire(panic_id).unwrap_err(),
        LocalError::CleanupPending(panic_id)
    );
    assert!(panic_owner.snapshot().cleanup_pending);
    assert_eq!(panic_owner.snapshot().held.memory_mib(), 2048);
    assert_eq!(
        panic_owner.admit_operation(world.writer).unwrap_err(),
        LocalError::CleanupPending(panic_id)
    );
    assert_eq!(
        panic_owner.retry_cleanup(panic_id).unwrap_err(),
        LocalError::CleanupPending(panic_id)
    );
    let guard_log = Arc::new(TaskLog::default());
    // Admission is quarantined, so dispatch also refuses; no queued record is
    // silently dropped and the unrelated operation keeps its own record.
    assert_eq!(
        panic_owner
            .dispatch_next(immediate_work(&guard_log, OpenOutcome::Opened))
            .unwrap_err(),
        LocalError::CleanupPending(panic_id)
    );
    assert!(panic_owner.operation(panic_id).is_some());
    assert!(panic_owner.operation(queued).is_some());
    assert_eq!(
        panic_owner.operation(other_id).unwrap().phase,
        Phase::Active
    );
    panic_owner.cancel(other_id).unwrap();
    assert!(panic_owner.operation(other_id).is_none());
    assert_eq!(other_log.cleanups.load(Ordering::SeqCst), 1);
}

// ---------------------------------------------------------------------------
// N7 (review F7): GET credit waits without occupying provider capacity.
// ---------------------------------------------------------------------------

#[tokio::test(start_paused = true)]
async fn n07_get_credit_wait_does_not_hold_a_provider_permit() {
    let world = world_with(profile_both(4, 2, 2), share(1, 1, 2), policy_min(), 4);
    let owner = world.owner();
    admitted(&owner, world.reader);
    let log = Arc::new(TaskLog::default());
    let id = run_immediate(&owner, &log, OpenOutcome::Opened).await;
    let scope = owner.store_scope(id).unwrap();
    let inner = RecordingStore::parked(ObjectStoreCapabilities::IMMUTABLE_BASELINE);
    let wrapped = Arc::new(scope.wrap(Arc::clone(&inner)));
    let get_key = key("n7/get");
    let get_observer = StoreObserver::new(&owner, &inner, CallMethod::Get, &get_key);
    let head_key = key("n7/head");
    let head_observer = StoreObserver::new(&owner, &inner, CallMethod::Head, &head_key);
    let mut get_watch = inner.watch_entry(CallMethod::Get, Some(&get_key));

    // An empty bucket parks the GET on its credit wait without any provider
    // permit or provider entry.
    let mut get_future = Box::pin({
        let wrapped = Arc::clone(&wrapped);
        let get_key = get_key.clone();
        async move { wrapped.get(&get_key, None, &limits(MIB)).await }
    });
    poll_pending(get_future.as_mut(), "n7 GET credit wait");
    assert_eq!(owner.snapshot().predispatch_calls, 1);
    let waiting = owner.operation(id).unwrap();
    assert_eq!(waiting.calls_waiting, 1);
    assert_eq!(waiting.calls_active, 0);
    assert_eq!(owner.available_provider_calls(), 1);
    assert_eq!(inner.entry(CallMethod::Get), 0);
    let due = Instant::now() + Duration::from_secs(1);

    // HEAD enters before any clock advance while GET still has zero entries and
    // retains the only provider permit.
    let mut head_future = Box::pin({
        let wrapped = Arc::clone(&wrapped);
        let head_key = head_key.clone();
        async move { wrapped.head(&head_key).await }
    });
    poll_pending(head_future.as_mut(), "n7 HEAD provider entry");
    head_observer
        .wait_entry_count(1, due, "n7 HEAD provider entry")
        .await;
    assert_eq!(inner.entry(CallMethod::Get), 0);
    assert_eq!(inner.peak(), 1);
    assert_eq!(owner.available_provider_calls(), 0);
    let active = owner.operation(id).unwrap();
    assert_eq!(active.calls_waiting, 1);
    assert_eq!(active.calls_active, 1);

    // Before the observed due instant GET cannot enter the provider while HEAD
    // holds the single permit.
    get_observer
        .assert_no_entry_before_due(
            0,
            due,
            &mut get_watch,
            "n7 GET pre-due with HEAD held",
            || {
                poll_pending(get_future.as_mut(), "n7 GET pre-due with HEAD held");
                assert_eq!(inner.entry(CallMethod::Get), 0);
            },
        )
        .await;
    advance_to_due(due, "n7 GET credit due").await;

    // At the due instant credit is available, but the sole permit is still held
    // by HEAD, so the same GET remains pending without debiting or entering.
    poll_pending(get_future.as_mut(), "n7 GET credit ready but permit held");
    assert_eq!(owner.available_provider_calls(), 0);
    assert!(owner.available_get_credit() >= credit_units(MIB));
    assert_eq!(owner.snapshot().predispatch_calls, 1);
    assert_eq!(inner.entry(CallMethod::Get), 0);
    assert_eq!(inner.peak(), 1);
    get_observer.assert_key_entry_not_observed(&mut get_watch, "n7 GET credit due");

    // Releasing HEAD admits exactly one GET entry, still at peak one.
    inner.release(1);
    let head_result = poll_ready(head_future.as_mut(), "n7 HEAD release");
    assert!(head_result.is_ok());
    poll_pending(get_future.as_mut(), "n7 GET enters provider gate");
    get_observer.assert_key_entry_observed_at_or_after(&mut get_watch, 1, due, "n7 GET entry");
    assert_eq!(inner.peak(), 1);
    assert_eq!(owner.available_get_credit(), 0);
    assert_eq!(owner.available_provider_calls(), 0);
    let entered = owner.operation(id).unwrap();
    assert_eq!(entered.calls_waiting, 0);
    assert_eq!(entered.calls_active, 1);
    inner.release(1);
    let get_result = poll_ready(get_future.as_mut(), "n7 GET release");
    assert!(get_result.is_ok());
    get_observer.assert_entry_count(1, "n7 GET settled");
    assert_eq!(inner.get_bytes(), MIB);
    assert_eq!(inner.peak(), 1);
    assert_eq!(owner.available_provider_calls(), 1);
    assert_eq!(owner.snapshot().predispatch_calls, 0);
    let settled = owner.operation(id).unwrap();
    assert_eq!(settled.calls_waiting, 0);
    assert_eq!(settled.calls_active, 0);

    // The predispatch waiter admission count is exactly the configured queue
    // share; one more call is refused without a provider entry.
    let bounded_world = world_with(profile_both(4, 2, 2), share(1, 8, 2), policy_min(), 4);
    let bounded_owner = bounded_world.owner();
    admitted(&bounded_owner, bounded_world.reader);
    let bounded_log = Arc::new(TaskLog::default());
    let bounded_id = run_immediate(&bounded_owner, &bounded_log, OpenOutcome::Opened).await;
    let bounded_scope = bounded_owner.store_scope(bounded_id).unwrap();
    let bounded_inner = RecordingStore::parked(ObjectStoreCapabilities::IMMUTABLE_BASELINE);
    let bounded = Arc::new(bounded_scope.wrap(Arc::clone(&bounded_inner)));
    let first = tokio::spawn({
        let bounded = Arc::clone(&bounded);
        async move { bounded.get(&key("n7/first"), None, &limits(MIB)).await }
    });
    let second = tokio::spawn({
        let bounded = Arc::clone(&bounded);
        async move { bounded.get(&key("n7/second"), None, &limits(MIB)).await }
    });
    poll_until(
        "n07 bounded waiter saturation admitted",
        Some(bounded_id),
        || bounded_owner.snapshot().predispatch_calls == 2,
        || {
            format!(
                "expected=predispatch_calls==2 owner_snapshot={:?} operation={:?} store={{ {} }} available_credit={} available_permits={}",
                bounded_owner.snapshot(),
                bounded_owner.operation(bounded_id),
                bounded_inner.diagnostic_state(),
                bounded_owner.available_get_credit(),
                bounded_owner.available_provider_calls(),
            )
        },
    )
    .await;
    match bounded.head(&key("n7/over")).await {
        Err(ObjectStoreError::LimitExceeded { limit, requested }) => {
            assert_eq!(limit, 2);
            assert_eq!(requested, 3);
        }
        other => panic!("predispatch saturation was not refused: {other:?}"),
    }
    assert_eq!(bounded_inner.entry(CallMethod::Head), 0);
    assert_eq!(bounded_inner.entered(), 0);
    bounded_owner.cancel(bounded_id).unwrap();
    assert!(matches!(
        first.await.unwrap(),
        Err(ObjectStoreError::Cancelled)
    ));
    assert!(matches!(
        second.await.unwrap(),
        Err(ObjectStoreError::Cancelled)
    ));
    assert_eq!(bounded_inner.entered(), 0);
}

// ---------------------------------------------------------------------------
// N8 (review-2:F1): new pins and explicit scopes require open admission and
// one current exact proof at the moment of acquisition.
// ---------------------------------------------------------------------------

async fn assert_new_acquisition_requires_fresh_proof(
    mutate: impl Fn(&World),
    restore: impl Fn(&World),
    expected: ProofFailure,
    node_wide: bool,
) {
    let world = world();
    let owner = world.owner();
    admitted(&owner, world.reader);
    let log = Arc::new(TaskLog::default());
    let id = run_immediate(&owner, &log, OpenOutcome::Opened).await;

    // Positive control: an active handle may take a pin and an explicit scope
    // while its proof is exact and current, and that scope reaches the provider.
    let control_pin = owner.pin(id).unwrap();
    let control_scope = owner.store_scope(id).unwrap();
    drop(control_pin);
    let control_store = RecordingStore::new(ObjectStoreCapabilities::IMMUTABLE_BASELINE);
    assert!(
        control_scope
            .wrap(Arc::clone(&control_store))
            .head(&key("n8/control"))
            .await
            .is_ok()
    );
    assert_eq!(control_store.entered(), 1);

    // One retained pin keeps the fenced record and its charge observable.
    let pin = owner.pin(id).unwrap();
    mutate(&world);
    let before = owner.snapshot();
    // The first observed refusal keeps the caller's original typed reason and
    // fences the owned record before it returns.
    assert_eq!(
        owner.pin(id).unwrap_err(),
        LocalError::Unproven(expected),
        "a new pin must require fresh proof"
    );
    let fenced = owner
        .operation(id)
        .expect("the retained pin keeps the fenced record");
    assert_eq!(
        fenced.phase,
        Phase::Retiring,
        "observed loss fences the record"
    );
    assert_eq!(fenced.outcome, Some(OperationOutcome::ProofRejected));
    assert_eq!(fenced.pins, 1);
    // A later attempt returns the established closed/retiring type.
    let later = owner.store_scope(id).unwrap_err();
    assert!(
        matches!(later, LocalError::Cancelled(fenced_id) if fenced_id == id)
            || later == LocalError::AdmissionClosed,
        "a fenced record refuses a new scope: {later:?}"
    );
    let after = owner.snapshot();
    assert_eq!(after.pins, before.pins, "no pin was added");
    assert_eq!(after.records, before.records, "no record was added");
    assert_eq!(after.tasks_started, before.tasks_started, "no task started");
    assert_eq!(after.held, before.held, "no charge was added");
    assert_eq!(
        after.admission_closed, node_wide,
        "only node-wide loss closes admission"
    );
    // The scope issued under valid proof can no longer dispatch.
    let fenced_store = RecordingStore::new(ObjectStoreCapabilities::IMMUTABLE_BASELINE);
    assert!(matches!(
        control_scope
            .wrap(Arc::clone(&fenced_store))
            .head(&key("n8/fenced"))
            .await,
        Err(ObjectStoreError::Cancelled)
    ));
    assert_eq!(fenced_store.entered(), 0);
    // The retained charge survives until the pin and one verified cleanup.
    assert_eq!(owner.snapshot().held.memory_mib(), 1024);
    assert_eq!(log.cleanups.load(Ordering::SeqCst), 0);
    drop(pin);
    assert!(owner.operation(id).is_none());
    assert_eq!(log.cleanups.load(Ordering::SeqCst), 1);
    assert_eq!(owner.snapshot().released, 1);

    // Node-wide loss requires a fresh owner; exact loss leaves this one open.
    restore(&world);
    if node_wide {
        assert_eq!(
            owner.admit_operation(world.reader_b).unwrap_err(),
            LocalError::AdmissionClosed
        );
        let fresh = world.owner();
        assert!(matches!(
            fresh.admit_operation(world.reader_b),
            Ok(AdmitOutcome::Admitted(_))
        ));
    } else {
        assert!(matches!(
            owner.admit_operation(world.reader_b),
            Ok(AdmitOutcome::Admitted(_))
        ));
    }
}

#[tokio::test(start_paused = true)]
async fn n08_new_acquisitions_require_open_admission_and_current_proof() {
    // Drain closes new pins and new explicit scopes immediately while retaining
    // the old pin's charge and the already issued scope's bound.
    let world = world();
    let owner = world.owner();
    admitted(&owner, world.reader);
    let log = Arc::new(TaskLog::default());
    let probe = probe_work(&log, OpenOutcome::Opened);
    let (id, _scope, release, _log) = probe.start(&owner).await;
    let pin = owner.pin(id).unwrap();
    let issued = owner.store_scope(id).unwrap();
    match owner.begin_drain() {
        DrainOutcome::Pending { outstanding, .. } => assert_eq!(outstanding, 1),
        DrainOutcome::Complete => panic!("opening drain must remain pending"),
    }

    let before = owner.snapshot();
    assert_eq!(
        owner.pin(id).unwrap_err(),
        LocalError::AdmissionClosed,
        "a new pin is refused by closed admission"
    );
    assert_eq!(
        owner.store_scope(id).unwrap_err(),
        LocalError::Cancelled(id),
        "a new explicit scope is refused by closed admission"
    );
    let after = owner.snapshot();
    assert_eq!(after.pins, before.pins, "refused pin added no ownership");
    assert_eq!(
        after.records, before.records,
        "refused scope added no record"
    );
    assert_eq!(after.tasks_started, before.tasks_started);
    assert_eq!(owner.operation(id).unwrap().pins, 1);

    // The previously issued scope still works during grace under its original
    // opening boundary.
    let during = RecordingStore::new(ObjectStoreCapabilities::IMMUTABLE_BASELINE);
    let during_wrapped = issued.wrap(Arc::clone(&during));
    assert!(during_wrapped.head(&key("n8/during")).await.is_ok());
    assert_eq!(during.entered(), 1);

    // An observed proof loss is a lifecycle event: it closes admission, retires
    // the record and fences the already issued scope.
    world.proof.set_fail(true);
    let report = owner.reconcile();
    assert!(report.proof_failed);
    assert!(report.admission_closed);
    assert_eq!(
        owner.operation(id).unwrap().phase,
        Phase::Retiring,
        "observed loss retires the owned opening"
    );
    let after_loss = RecordingStore::new(ObjectStoreCapabilities::IMMUTABLE_BASELINE);
    let after_loss_wrapped = issued.wrap(Arc::clone(&after_loss));
    assert!(matches!(
        after_loss_wrapped.head(&key("n8/lost")).await,
        Err(ObjectStoreError::Cancelled)
    ));
    assert_eq!(after_loss.entered(), 0);

    // The late success cannot install. The task and pin retain the charge until
    // actual settlement, then one cleanup releases exactly once.
    release.send(()).unwrap();
    super::test_wait::wait_settled(&owner, id, super::test_wait::LOCAL_WAIT_BOUND)
        .await
        .unwrap();
    let settled = owner.operation(id).unwrap();
    assert_eq!(settled.phase, Phase::Retiring);
    assert_ne!(settled.outcome, Some(OperationOutcome::Installed));
    assert_eq!(settled.pins, 1);
    assert_eq!(owner.snapshot().held.memory_mib(), 1024);
    assert_eq!(log.cleanups.load(Ordering::SeqCst), 0);
    drop(pin);
    assert!(owner.operation(id).is_none());
    assert_eq!(log.cleanups.load(Ordering::SeqCst), 1);
    assert_eq!(owner.snapshot().released, 1);

    // Every single-source proof failure refuses a new pin and scope before
    // reconciliation, each paired with the valid active control above.
    // Exact desired removal retires only this record and leaves admission open.
    assert_new_acquisition_requires_fresh_proof(
        |world| world.proof.set_desired(Vec::new()),
        |world| {
            world.proof.set_desired(vec![
                world.reader,
                world.reader_b,
                world.reader_c,
                world.reader_d,
                world.writer,
            ]);
        },
        ProofFailure::NotDesired,
        false,
    )
    .await;
    // Every node-wide loss source fences the record and closes admission.
    assert_new_acquisition_requires_fresh_proof(
        |world| advertise_incarnation(world, inc(2)),
        |world| advertise_incarnation(world, inc(1)),
        ProofFailure::IncarnationChanged,
        true,
    )
    .await;
    assert_new_acquisition_requires_fresh_proof(
        |world| {
            world.proof.set_lease(Some(LocalLeaseProof::fixture(
                world.node,
                world.incarnation,
                Instant::now() - Duration::from_secs(1),
            )));
        },
        |world| world.proof.set_lease(Some(world.lease)),
        ProofFailure::LeaseExpired,
        true,
    )
    .await;
    assert_new_acquisition_requires_fresh_proof(
        |world| world.proof.set_fail(true),
        |world| world.proof.set_fail(false),
        ProofFailure::SourceUnavailable,
        true,
    )
    .await;

    // A surviving scope cannot dispatch after the owner is dropped.
    let drop_world = self::world();
    let drop_owner = drop_world.owner();
    admitted(&drop_owner, drop_world.reader);
    let drop_log = Arc::new(TaskLog::default());
    let drop_id = run_immediate(&drop_owner, &drop_log, OpenOutcome::Opened).await;
    let drop_pin = drop_owner.pin(drop_id).unwrap();
    let drop_scope = drop_owner.store_scope(drop_id).unwrap();
    let live_inner = RecordingStore::new(ObjectStoreCapabilities::IMMUTABLE_BASELINE);
    let live_wrapped = drop_scope.wrap(Arc::clone(&live_inner));
    assert!(live_wrapped.head(&key("n8/live")).await.is_ok());
    assert_eq!(live_inner.entered(), 1);
    drop(drop_owner);
    let dead_inner = RecordingStore::new(ObjectStoreCapabilities::IMMUTABLE_BASELINE);
    let dead_wrapped = drop_scope.wrap(Arc::clone(&dead_inner));
    assert!(matches!(
        dead_wrapped.head(&key("n8/dead")).await,
        Err(ObjectStoreError::Cancelled)
    ));
    assert_eq!(dead_inner.entered(), 0);
    assert_eq!(
        drop_log.cleanups.load(Ordering::SeqCst),
        0,
        "the retained pin keeps the charge after owner drop"
    );
    drop(drop_pin);
    assert_eq!(drop_log.cleanups.load(Ordering::SeqCst), 1);
}

// ---------------------------------------------------------------------------
// N9 (review-2:F2): every opening-issued scope and every final logical dispatch
// is bounded by the observed lease expiry.
// ---------------------------------------------------------------------------

fn credit_units(bytes: u64) -> u128 {
    u128::from(bytes) * 1_000_000_000
}

#[tokio::test(start_paused = true)]
async fn n09_opening_scopes_never_outlive_the_observed_lease() {
    // Dispatch under a lease shorter than the 120-second opening deadline.
    let world = world();
    let lease_until = Instant::now() + Duration::from_secs(10);
    world.proof.set_lease(Some(LocalLeaseProof::fixture(
        world.node,
        world.incarnation,
        lease_until,
    )));
    let owner = world.owner();
    admitted(&owner, world.reader);
    let log = Arc::new(TaskLog::default());
    let probe = probe_work(&log, OpenOutcome::Opened);
    let (id, scope, release, _log) = probe.start(&owner).await;
    assert_eq!(
        scope.deadline(),
        lease_until,
        "the handed-off opening scope is bounded by the observed lease"
    );
    let pin = owner.pin(id).unwrap();
    // A newly acquired explicit opening scope carries the same lease bound.
    let explicit = owner.store_scope(id).unwrap();
    assert_eq!(explicit.deadline(), lease_until);

    // Positive control: an immediate HEAD enters under the short valid lease.
    let positive = RecordingStore::new(ObjectStoreCapabilities::IMMUTABLE_BASELINE);
    assert!(
        scope
            .store(Arc::clone(&positive))
            .head(&key("n9/positive"))
            .await
            .is_ok()
    );
    assert_eq!(positive.entered(), 1);

    // At the exact lease boundary every method is refused with zero provider
    // entry, including a zero-byte GET.
    tokio::time::advance(Duration::from_secs(10)).await;
    let expired = RecordingStore::new(ObjectStoreCapabilities::IMMUTABLE_BASELINE);
    let wrapped = scope.store(Arc::clone(&expired));
    for method in [
        CallMethod::Put,
        CallMethod::Get,
        CallMethod::Head,
        CallMethod::Delete,
    ] {
        assert!(
            matches!(
                invoke(&wrapped, method).await,
                Err(ObjectStoreError::Timeout)
            ),
            "{method:?} must be refused at the lease boundary"
        );
    }
    assert_eq!(expired.entered(), 0);
    let expired_explicit = RecordingStore::new(ObjectStoreCapabilities::IMMUTABLE_BASELINE);
    assert!(matches!(
        explicit
            .wrap(Arc::clone(&expired_explicit))
            .head(&key("n9/explicit"))
            .await,
        Err(ObjectStoreError::Timeout)
    ));
    assert_eq!(expired_explicit.entered(), 0);
    assert_eq!(
        owner.store_scope(id).unwrap_err(),
        LocalError::Unproven(ProofFailure::LeaseExpired)
    );

    // The opening task and pin retain the charge until settlement/cleanup.
    assert_eq!(owner.snapshot().held.memory_mib(), 1024);
    assert_eq!(log.cleanups.load(Ordering::SeqCst), 0);
    release.send(()).unwrap();
    super::test_wait::wait_settled(&owner, id, super::test_wait::LOCAL_WAIT_BOUND)
        .await
        .unwrap();
    let settled = owner.operation(id).unwrap();
    assert_eq!(settled.phase, Phase::Retiring);
    assert_eq!(settled.outcome, Some(OperationOutcome::ProofRejected));
    assert_eq!(settled.pins, 1);
    assert_eq!(owner.snapshot().held.memory_mib(), 1024);
    assert_eq!(log.cleanups.load(Ordering::SeqCst), 0);
    drop(pin);
    assert!(owner.operation(id).is_none());
    assert_eq!(log.cleanups.load(Ordering::SeqCst), 1);

    // A nonzero GET parked on empty credit expires without dispatch or debit.
    let credit_world = world_with(profile_both(4, 2, 2), share(1, 8, 32), policy_min(), 4);
    let credit_lease = Instant::now() + Duration::from_secs(10);
    credit_world.proof.set_lease(Some(LocalLeaseProof::fixture(
        credit_world.node,
        credit_world.incarnation,
        credit_lease,
    )));
    let credit_owner = credit_world.owner();
    admitted(&credit_owner, credit_world.reader);
    let credit_log = Arc::new(TaskLog::default());
    let credit_probe = probe_work(&credit_log, OpenOutcome::Opened);
    let (credit_id, credit_scope, credit_release, _) = credit_probe.start(&credit_owner).await;
    let credit_inner = RecordingStore::new(ObjectStoreCapabilities::IMMUTABLE_BASELINE);
    let credit_wrapped = Arc::new(credit_scope.store(Arc::clone(&credit_inner)));
    let credit_key = key("n9/credit");
    let credit_observer =
        StoreObserver::new(&credit_owner, &credit_inner, CallMethod::Get, &credit_key);
    let mut credit_watch = credit_inner.watch_entry(CallMethod::Get, Some(&credit_key));
    let credit_get = tokio::spawn({
        let wrapped = Arc::clone(&credit_wrapped);
        let credit_key = credit_key.clone();
        async move { wrapped.get(&credit_key, None, &limits(20 * MIB)).await }
    });
    poll_until(
        "n09 expired credit waiter admitted",
        Some(credit_id),
        || credit_owner.snapshot().predispatch_calls == 1,
        || {
            format!(
                "expected=predispatch_calls==1 owner_snapshot={:?} operation={:?} store={{ {} }} available_credit={} available_permits={}",
                credit_owner.snapshot(),
                credit_owner.operation(credit_id),
                credit_inner.diagnostic_state(),
                credit_owner.available_get_credit(),
                credit_owner.available_provider_calls(),
            )
        },
    )
    .await;
    assert_eq!(credit_inner.entry(CallMethod::Get), 0);
    credit_observer
        .assert_no_entry_before_due(
            0,
            credit_lease,
            &mut credit_watch,
            "n09 credit GET pre-lease",
            || {
                assert_eq!(credit_owner.snapshot().predispatch_calls, 1);
                assert_eq!(credit_inner.entry(CallMethod::Get), 0);
                assert!(credit_owner.available_get_credit() < credit_units(20 * MIB));
            },
        )
        .await;
    assert!(matches!(
        credit_get.await.unwrap(),
        Err(ObjectStoreError::Timeout)
    ));
    assert_eq!(credit_inner.entry(CallMethod::Get), 0);
    credit_observer.assert_key_entry_not_observed(&mut credit_watch, "n09 credit GET expired");
    assert_eq!(credit_inner.get_bytes(), 0);
    assert!(
        credit_owner.available_get_credit() < credit_units(20 * MIB),
        "an expired credit waiter never debited the bucket"
    );
    credit_release.send(()).unwrap();
    super::test_wait::wait_settled(&credit_owner, credit_id, super::test_wait::LOCAL_WAIT_BOUND)
        .await
        .unwrap();
    assert!(credit_owner.operation(credit_id).is_none());
    assert_eq!(credit_log.cleanups.load(Ordering::SeqCst), 1);

    // A GET waiting for the only provider permit expires without dispatch and
    // without debiting the credit it observed.
    let permit_world = world_with(profile_both(4, 2, 2), share(1, 1, 32), policy_min(), 4);
    let permit_lease = Instant::now() + Duration::from_secs(10);
    permit_world.proof.set_lease(Some(LocalLeaseProof::fixture(
        permit_world.node,
        permit_world.incarnation,
        permit_lease,
    )));
    let permit_owner = permit_world.owner();
    admitted(&permit_owner, permit_world.reader);
    let permit_log = Arc::new(TaskLog::default());
    let permit_probe = probe_work(&permit_log, OpenOutcome::Opened);
    let (permit_id, permit_scope, permit_release, _) = permit_probe.start(&permit_owner).await;
    let permit_inner = RecordingStore::parked(ObjectStoreCapabilities::IMMUTABLE_BASELINE);
    let permit_wrapped = Arc::new(permit_scope.store(Arc::clone(&permit_inner)));
    let head_key = key("n9/permit-head");
    let head_observer =
        StoreObserver::new(&permit_owner, &permit_inner, CallMethod::Head, &head_key);
    let mut head = Box::pin({
        let permit_wrapped = Arc::clone(&permit_wrapped);
        let head_key = head_key.clone();
        async move { permit_wrapped.head(&head_key).await }
    });
    poll_pending(head.as_mut(), "n9 permit HEAD provider entry");
    head_observer
        .wait_entry_count(1, permit_lease, "n9 permit HEAD provider entry")
        .await;
    assert_eq!(permit_owner.available_provider_calls(), 0);
    assert_eq!(permit_inner.peak(), 1);

    let get_key = key("n9/permit-get");
    let get_observer = StoreObserver::new(&permit_owner, &permit_inner, CallMethod::Get, &get_key);
    let mut get_watch = permit_inner.watch_entry(CallMethod::Get, Some(&get_key));
    let mut get = Box::pin({
        let permit_wrapped = Arc::clone(&permit_wrapped);
        let get_key = get_key.clone();
        async move { permit_wrapped.get(&get_key, None, &limits(MIB)).await }
    });
    poll_pending(get.as_mut(), "n9 permit GET credit wait");
    assert_eq!(permit_owner.snapshot().predispatch_calls, 1);
    let waiting = permit_owner.operation(permit_id).unwrap();
    assert_eq!(waiting.calls_waiting, 1);
    assert_eq!(waiting.calls_active, 1);
    assert_eq!(permit_inner.entry(CallMethod::Get), 0);

    // Watch the full interval through the observed lease boundary without
    // advancing first; credit and permit state are inspected at checkpoints.
    let mut units_before = 0u128;
    get_observer
        .assert_no_entry_before_due(
            0,
            permit_lease,
            &mut get_watch,
            "n9 permit GET pre-lease",
            || {
                poll_pending(get.as_mut(), "n9 permit GET credit ready permit held");
                units_before = permit_owner.available_get_credit();
                assert!(units_before >= credit_units(MIB));
                assert_eq!(permit_owner.available_provider_calls(), 0);
                assert_eq!(permit_inner.entry(CallMethod::Get), 0);
            },
        )
        .await;
    assert!(units_before >= credit_units(MIB));
    advance_to_due(permit_lease, "n9 permit GET lease expiry").await;
    let get_result = poll_ready(get.as_mut(), "n9 permit GET lease expiry");
    assert!(matches!(get_result, Err(ObjectStoreError::Timeout)));
    assert_eq!(permit_inner.entry(CallMethod::Get), 0);
    get_observer.assert_key_entry_not_observed(&mut get_watch, "n09 permit GET expired");
    assert_eq!(permit_inner.get_bytes(), 0);
    assert_eq!(
        permit_owner.available_get_credit(),
        units_before,
        "the expired GET did not debit the credit"
    );
    assert_eq!(permit_owner.snapshot().predispatch_calls, 0);

    // Join the timed-out GET before releasing the held permit, then settle the
    // HEAD at the lease boundary and reject any late GET entry.
    permit_inner.release(1);
    let head_result = poll_ready(head.as_mut(), "n9 permit HEAD after lease expiry");
    assert!(matches!(head_result, Err(ObjectStoreError::Timeout)));
    assert_eq!(permit_inner.entry(CallMethod::Head), 1);
    get_observer.assert_entry_count(0, "n9 permit GET after HEAD settles");
    assert_eq!(permit_inner.get_bytes(), 0);
    assert_eq!(permit_owner.available_get_credit(), units_before);
    assert_eq!(permit_owner.available_provider_calls(), 1);
    permit_release.send(()).unwrap();
    super::test_wait::wait_settled(&permit_owner, permit_id, super::test_wait::LOCAL_WAIT_BOUND)
        .await
        .unwrap();
    assert!(permit_owner.operation(permit_id).is_none());
    assert_eq!(permit_log.cleanups.load(Ordering::SeqCst), 1);

    // Positive fresh active-scope control: a current proof still issues a new
    // bounded scope whose HEAD enters.
    let fresh_world = self::world();
    let fresh_owner = fresh_world.owner();
    admitted(&fresh_owner, fresh_world.reader);
    let fresh_log = Arc::new(TaskLog::default());
    let fresh_id = run_immediate(&fresh_owner, &fresh_log, OpenOutcome::Opened).await;
    let fresh_scope = fresh_owner.store_scope(fresh_id).unwrap();
    let fresh_inner = RecordingStore::new(ObjectStoreCapabilities::IMMUTABLE_BASELINE);
    assert!(
        fresh_scope
            .wrap(Arc::clone(&fresh_inner))
            .head(&key("n9/fresh"))
            .await
            .is_ok()
    );
    assert_eq!(fresh_inner.entered(), 1);
}

// ---------------------------------------------------------------------------
// N10 (review-2:F3): opening expiry and drain grace are strictly ordered in
// both directions and the earlier boundary alone cancels.
// ---------------------------------------------------------------------------

#[tokio::test(start_paused = true)]
async fn n10_opening_and_grace_deadlines_are_strictly_ordered() {
    // Opening at 120 seconds, drain grace at 130 seconds: opening wins.
    let opening_world = world();
    let opening_owner = opening_world.owner();
    admitted(&opening_owner, opening_world.reader);
    let opening_log = Arc::new(TaskLog::default());
    let opening_probe = probe_work(&opening_log, OpenOutcome::Opened);
    let (opening_id, opening_scope, opening_release, _) = opening_probe.start(&opening_owner).await;
    let opening_due = opening_scope.deadline();
    let opening_pin = opening_owner.pin(opening_id).unwrap();
    let opening_watch = opening_owner.watch_lifecycle(opening_id).unwrap();
    tokio::time::advance(OPEN_DEADLINE - Duration::from_secs(20)).await;
    let _ = opening_owner.begin_drain();
    assert_not_cancelled_before_due(
        &opening_owner,
        opening_id,
        opening_scope.cancellation(),
        &opening_watch,
        opening_due,
        "n10 opening deadline over grace",
        || {
            assert_eq!(
                opening_owner.operation(opening_id).unwrap().phase,
                Phase::Opening
            );
            assert_eq!(opening_owner.operation(opening_id).unwrap().pins, 1);
            assert_eq!(opening_owner.snapshot().held.memory_mib(), 1024);
            assert_eq!(opening_log.cleanups.load(Ordering::SeqCst), 0);
        },
        || {
            format!(
                "cancelled={} owner_snapshot={:?} operation={:?} cleanups={}",
                opening_scope.cancellation().is_cancelled(),
                opening_owner.snapshot(),
                opening_owner.operation(opening_id),
                opening_log.cleanups.load(Ordering::SeqCst),
            )
        },
    )
    .await;
    advance_to_due(opening_due, "n10 opening deadline over grace").await;
    poll_until(
        "n10 opening deadline cancels opening",
        Some(opening_id),
        || opening_scope.cancellation().is_cancelled(),
        || {
            format!(
                "expected=scope_cancellation owner_snapshot={:?} operation={:?} cancelled={} cleanups={}",
                opening_owner.snapshot(),
                opening_owner.operation(opening_id),
                opening_scope.cancellation().is_cancelled(),
                opening_log.cleanups.load(Ordering::SeqCst),
            )
        },
    )
    .await;
    let opening_state = opening_owner.operation(opening_id).unwrap();
    assert_eq!(opening_state.phase, Phase::Retiring);
    assert_eq!(opening_state.outcome, Some(OperationOutcome::Deadline));
    assert_eq!(opening_state.pins, 1);
    assert_eq!(opening_owner.snapshot().held.memory_mib(), 1024);
    assert_eq!(opening_log.cleanups.load(Ordering::SeqCst), 0);
    // The late Opened cannot install while grace still has ten seconds left.
    opening_release.send(()).unwrap();
    super::test_wait::wait_settled(
        &opening_owner,
        opening_id,
        super::test_wait::LOCAL_WAIT_BOUND,
    )
    .await
    .unwrap();
    let opening_settled = opening_owner.operation(opening_id).unwrap();
    assert_eq!(opening_settled.phase, Phase::Retiring);
    assert_ne!(opening_settled.outcome, Some(OperationOutcome::Installed));
    assert_eq!(opening_log.cleanups.load(Ordering::SeqCst), 0);
    drop(opening_pin);
    assert!(opening_owner.operation(opening_id).is_none());
    assert_eq!(opening_log.cleanups.load(Ordering::SeqCst), 1);
    assert_eq!(opening_owner.snapshot().released, 1);
    tokio::time::advance(Duration::from_secs(60)).await;
    assert_eq!(opening_log.cleanups.load(Ordering::SeqCst), 1);
    assert_eq!(opening_owner.snapshot().released, 1);
    let post_opening = opening_owner.reconcile();
    assert_eq!(post_opening.released, 0);
    assert_eq!(post_opening.pending, 0);
    assert_eq!(post_opening.cancelled, 0);
    assert_eq!(post_opening.deadlines, 0);

    // Opening at 120 seconds, drain grace at 70 seconds: grace wins while the
    // opening still has fifty seconds left.
    let grace_world = world();
    let grace_owner = grace_world.owner();
    admitted(&grace_owner, grace_world.reader);
    let grace_log = Arc::new(TaskLog::default());
    let grace_probe = probe_work(&grace_log, OpenOutcome::Opened);
    let (grace_id, grace_scope, grace_release, _) = grace_probe.start(&grace_owner).await;
    let grace_opening_due = grace_scope.deadline();
    let grace_pin = grace_owner.pin(grace_id).unwrap();
    let grace_watch = grace_owner.watch_lifecycle(grace_id).unwrap();
    tokio::time::advance(Duration::from_secs(40)).await;
    let _ = grace_owner.begin_drain();
    let grace_due = Instant::now() + DRAIN_INTERVAL;
    assert_not_cancelled_before_due(
        &grace_owner,
        grace_id,
        grace_scope.cancellation(),
        &grace_watch,
        grace_due,
        "n10 drain grace over opening",
        || {
            assert_eq!(
                grace_owner.operation(grace_id).unwrap().phase,
                Phase::Opening
            );
            assert_eq!(grace_owner.operation(grace_id).unwrap().pins, 1);
            assert_eq!(grace_owner.snapshot().held.memory_mib(), 1024);
            assert_eq!(grace_log.cleanups.load(Ordering::SeqCst), 0);
        },
        || {
            format!(
                "cancelled={} owner_snapshot={:?} operation={:?} cleanups={}",
                grace_scope.cancellation().is_cancelled(),
                grace_owner.snapshot(),
                grace_owner.operation(grace_id),
                grace_log.cleanups.load(Ordering::SeqCst),
            )
        },
    )
    .await;
    advance_to_due(grace_due, "n10 drain grace over opening").await;
    poll_until(
        "n10 drain grace cancels opening",
        Some(grace_id),
        || grace_scope.cancellation().is_cancelled(),
        || {
            format!(
                "expected=scope_cancellation owner_snapshot={:?} operation={:?} cancelled={} cleanups={}",
                grace_owner.snapshot(),
                grace_owner.operation(grace_id),
                grace_scope.cancellation().is_cancelled(),
                grace_log.cleanups.load(Ordering::SeqCst),
            )
        },
    )
    .await;
    let grace_state = grace_owner.operation(grace_id).unwrap();
    assert_eq!(grace_state.phase, Phase::Retiring);
    assert_ne!(grace_state.outcome, Some(OperationOutcome::Installed));
    assert_eq!(grace_state.pins, 1);
    assert_eq!(grace_owner.snapshot().held.memory_mib(), 1024);
    assert_eq!(grace_log.cleanups.load(Ordering::SeqCst), 0);
    // The opening deadline has not arrived; only grace expired, and the retained
    // pin keeps the retired record from an early release before the due instant.
    assert_no_release_before_due(
        &grace_owner,
        grace_id,
        &grace_watch,
        grace_opening_due,
        "n10 grace over opening pre-due",
        || {
            let record = grace_owner
                .operation(grace_id)
                .expect("retained pin keeps the exact record");
            assert_eq!(record.phase, Phase::Retiring);
            assert_eq!(record.pins, 1);
            assert_eq!(grace_owner.snapshot().held.memory_mib(), 1024);
            assert_eq!(grace_log.cleanups.load(Ordering::SeqCst), 0);
        },
    )
    .await;
    assert_eq!(
        grace_owner.operation(grace_id).unwrap().phase,
        Phase::Retiring
    );
    assert_eq!(grace_owner.operation(grace_id).unwrap().pins, 1);
    assert_eq!(grace_owner.snapshot().held.memory_mib(), 1024);
    assert_eq!(grace_log.cleanups.load(Ordering::SeqCst), 0);
    grace_release.send(()).unwrap();
    super::test_wait::wait_settled(&grace_owner, grace_id, super::test_wait::LOCAL_WAIT_BOUND)
        .await
        .unwrap();
    let grace_settled = grace_owner.operation(grace_id).unwrap();
    assert_ne!(grace_settled.outcome, Some(OperationOutcome::Installed));
    assert_eq!(grace_log.cleanups.load(Ordering::SeqCst), 0);
    drop(grace_pin);
    assert!(grace_owner.operation(grace_id).is_none());
    assert_eq!(grace_log.cleanups.load(Ordering::SeqCst), 1);
    assert_eq!(grace_owner.snapshot().released, 1);
    tokio::time::advance(Duration::from_secs(60)).await;
    assert_eq!(grace_log.cleanups.load(Ordering::SeqCst), 1);
    assert_eq!(grace_owner.snapshot().released, 1);
    let post_grace = grace_owner.reconcile();
    assert_eq!(post_grace.released, 0);
    assert_eq!(post_grace.pending, 0);
    assert_eq!(post_grace.cancelled, 0);
    assert_eq!(post_grace.deadlines, 0);
}

#[tokio::test(start_paused = true)]
async fn n08b_quarantine_refuses_new_pins_and_scopes_without_adding_ownership() {
    let world = world();
    let owner = world.owner();
    let failing_log = Arc::new(TaskLog::default());
    admitted(&owner, world.reader);
    let failing = run_immediate(&owner, &failing_log, OpenOutcome::Opened).await;
    let healthy_log = Arc::new(TaskLog::default());
    admitted(&owner, world.reader_b);
    let healthy = run_immediate(&owner, &healthy_log, OpenOutcome::Opened).await;

    failing_log.fail_cleanup.store(true, Ordering::SeqCst);
    assert_eq!(
        owner.retire(failing).unwrap_err(),
        LocalError::CleanupPending(failing)
    );
    let before = owner.snapshot();
    assert_eq!(
        owner.pin(healthy).unwrap_err(),
        LocalError::CleanupPending(failing),
        "a quarantined owner refuses a new pin"
    );
    assert_eq!(
        owner.store_scope(healthy).unwrap_err(),
        LocalError::CleanupPending(failing),
        "a quarantined owner refuses a new scope"
    );
    let after = owner.snapshot();
    assert_eq!(after.pins, before.pins);
    assert_eq!(after.records, before.records);
    assert_eq!(after.tasks_started, before.tasks_started);
    assert_eq!(owner.operation(healthy).unwrap().pins, 0);

    // Verified cleanup lifts the quarantine and the healthy handle acquires
    // normally again.
    failing_log.fail_cleanup.store(false, Ordering::SeqCst);
    owner.retry_cleanup(failing).unwrap();
    let healthy_pin = owner.pin(healthy).unwrap();
    let _healthy_scope = owner.store_scope(healthy).unwrap();
    drop(healthy_pin);
    owner.retire(healthy).unwrap();
    assert!(owner.operation(healthy).is_none());
    assert_eq!(healthy_log.cleanups.load(Ordering::SeqCst), 1);
}

#[tokio::test(start_paused = true)]
async fn n08c_expired_opening_refuses_acquisition_before_the_timer_runs() {
    let world = world();
    let owner = world.owner();
    admitted(&owner, world.reader);
    let log = Arc::new(TaskLog::default());
    let probe = probe_work(&log, OpenOutcome::Opened);
    let (id, scope, release, _) = probe.start(&owner).await;
    let retained = owner.pin(id).unwrap();
    let before = owner.snapshot();

    // The opening boundary arrives before the supervision timer can retire the
    // record; the acquisition gate must still return the typed deadline.
    owner.force_opening_boundary(id, Instant::now());
    assert_eq!(owner.pin(id).unwrap_err(), LocalError::Deadline(id));
    assert_eq!(owner.operation(id).unwrap().phase, Phase::Retiring);
    assert!(scope.cancellation().is_cancelled());
    assert!(scope.is_cancelled());
    assert_eq!(
        owner.store_scope(id).unwrap_err(),
        LocalError::Cancelled(id)
    );
    assert_eq!(
        owner.operation(id).unwrap().outcome,
        Some(OperationOutcome::Deadline)
    );
    assert_eq!(owner.operation(id).unwrap().pins, 1);
    assert_eq!(owner.snapshot().held, before.held);
    let store = RecordingStore::new(ObjectStoreCapabilities::IMMUTABLE_BASELINE);
    assert!(matches!(
        scope
            .store(Arc::clone(&store))
            .head(&key("n08c/expired"))
            .await,
        Err(ObjectStoreError::Cancelled)
    ));
    assert_eq!(store.entered(), 0);
    assert_eq!(owner.snapshot().held.memory_mib(), 1024);

    release.send(()).unwrap();
    super::test_wait::wait_settled(&owner, id, super::test_wait::LOCAL_WAIT_BOUND)
        .await
        .unwrap();
    assert_eq!(owner.operation(id).unwrap().pins, 1);
    assert_eq!(log.cleanups.load(Ordering::SeqCst), 0);
    drop(retained);
    assert!(owner.operation(id).is_none());
    assert_eq!(log.cleanups.load(Ordering::SeqCst), 1);
}

#[tokio::test(start_paused = true)]
async fn n08e_acquisition_and_replay_crossing_proof_retire_the_owned_opening() {
    for replay in [false, true] {
        let world = world();
        let owner = world.owner();
        admitted(&owner, world.reader);
        let log = Arc::new(TaskLog::default());
        let (id, scope, release, _) = probe_work(&log, OpenOutcome::Opened).start(&owner).await;
        owner.inner.lock().timer.as_ref().unwrap().abort();
        let retained = owner.pin(id).unwrap();
        let before = owner.snapshot();
        let (hook, arrived, resume) = blocking_boundary();
        world.proof.set_observe_hook(hook);
        let task = tokio::task::spawn_blocking(move || {
            let result = if replay {
                owner.admit_operation(world.reader).map(|_| ())
            } else {
                owner.store_scope(id).map(|_| ())
            };
            (owner, result)
        });
        arrived.await.unwrap();
        tokio::time::advance(OPEN_DEADLINE).await;
        resume.send(()).unwrap();
        let (owner, result) = task.await.unwrap();
        assert_eq!(result, Err(LocalError::Deadline(id)));
        let operation = owner.operation(id).unwrap();
        assert_eq!(operation.phase, Phase::Retiring);
        assert_eq!(operation.outcome, Some(OperationOutcome::Deadline));
        assert!(scope.is_cancelled());
        assert_eq!(owner.snapshot().held, before.held);
        assert_eq!(owner.snapshot().charge_scans, before.charge_scans);
        assert_eq!(owner.snapshot().tasks_started, before.tasks_started);
        assert_eq!(owner.pin(id).unwrap_err(), LocalError::Cancelled(id));
        assert_eq!(log.cleanups.load(Ordering::SeqCst), 0);
        release.send(()).unwrap();
        super::test_wait::wait_settled(&owner, id, super::test_wait::LOCAL_WAIT_BOUND)
            .await
            .unwrap();
        assert_eq!(log.cleanups.load(Ordering::SeqCst), 0);
        drop(retained);
        assert!(owner.operation(id).is_none());
        assert_eq!(log.cleanups.load(Ordering::SeqCst), 1);
    }
}

#[tokio::test(start_paused = true)]
async fn n08f_delayed_timer_replay_and_repeated_drain_fence_exact_work() {
    let world = world();
    let owner = world.owner();
    admitted(&owner, world.reader);
    let log = Arc::new(TaskLog::default());
    let (id, scope, release, _) = probe_work(&log, OpenOutcome::Opened).start(&owner).await;
    owner.inner.lock().timer.as_ref().unwrap().abort();
    let retained = owner.pin(id).unwrap();
    let before = owner.snapshot();
    owner.force_opening_boundary(id, Instant::now());
    let observed = world.proof.observations();
    assert_eq!(
        owner.admit_operation(world.reader),
        Err(LocalError::Deadline(id))
    );
    assert_eq!(
        world.proof.observations(),
        observed,
        "due replay is a cheap refusal"
    );
    assert_eq!(owner.snapshot().charge_scans, before.charge_scans);
    assert_eq!(owner.snapshot().tasks_started, before.tasks_started);
    assert_eq!(owner.operation(id).unwrap().phase, Phase::Retiring);
    assert!(scope.is_cancelled());
    assert_eq!(owner.snapshot().held, before.held);
    assert_eq!(
        owner.admit_operation(world.reader),
        Err(LocalError::Cancelled(id))
    );
    let report = owner.reconcile();
    assert_eq!(report.cancelled, 0);
    assert_eq!(report.deadlines, 1);
    let repeated = owner.reconcile();
    assert_eq!(repeated.cancelled, 0);
    assert_eq!(repeated.deadlines, 0);
    release.send(()).unwrap();
    super::test_wait::wait_settled(&owner, id, super::test_wait::LOCAL_WAIT_BOUND)
        .await
        .unwrap();
    assert_eq!(log.cleanups.load(Ordering::SeqCst), 0);
    drop(retained);
    assert!(owner.operation(id).is_none());
    assert_eq!(log.cleanups.load(Ordering::SeqCst), 1);

    let world = self::world();
    let owner = world.owner();
    admitted(&owner, world.reader);
    let log = Arc::new(TaskLog::default());
    let id = run_immediate(&owner, &log, OpenOutcome::Opened).await;
    let pin = owner.pin(id).unwrap();
    let issued = owner.store_scope(id).unwrap();
    let _ = owner.begin_drain();
    owner.inner.lock().timer.as_ref().unwrap().abort();
    tokio::time::advance(DRAIN_INTERVAL).await;
    assert_eq!(owner.operation(id).unwrap().phase, Phase::Active);
    let before = owner.snapshot();
    let _ = owner.begin_drain();
    assert_eq!(owner.operation(id).unwrap().phase, Phase::Retiring);
    assert_eq!(
        owner.operation(id).unwrap().outcome,
        Some(OperationOutcome::Cancelled)
    );
    let store = RecordingStore::new(ObjectStoreCapabilities::IMMUTABLE_BASELINE);
    assert!(matches!(
        issued
            .wrap(Arc::clone(&store))
            .head(&key("n08f/drained"))
            .await,
        Err(ObjectStoreError::Cancelled)
    ));
    assert_eq!(store.entered(), 0);
    assert_eq!(owner.pin(id).unwrap_err(), LocalError::Cancelled(id));
    assert_eq!(
        owner.store_scope(id).unwrap_err(),
        LocalError::Cancelled(id)
    );
    assert_eq!(owner.snapshot().held, before.held);
    assert_eq!(log.cleanups.load(Ordering::SeqCst), 0);
    assert_eq!(owner.reconcile().cancelled, 0);
    drop(pin);
    assert!(owner.operation(id).is_none());
    assert_eq!(log.cleanups.load(Ordering::SeqCst), 1);

    // AdmissionClosed keeps its refusal priority, but an exact replay still
    // fences an opening whose drain boundary elapsed while its timer was late.
    let world = self::world();
    let owner = world.owner();
    admitted(&owner, world.reader);
    let log = Arc::new(TaskLog::default());
    let (id, scope, release, _) = probe_work(&log, OpenOutcome::Opened).start(&owner).await;
    let pin = owner.pin(id).unwrap();
    let _ = owner.begin_drain();
    owner.inner.lock().timer.as_ref().unwrap().abort();
    tokio::time::advance(DRAIN_INTERVAL).await;
    assert_eq!(owner.operation(id).unwrap().phase, Phase::Opening);
    let before = owner.snapshot();
    let observed = world.proof.observations();
    assert_eq!(
        owner.admit_operation(world.reader),
        Err(LocalError::AdmissionClosed)
    );
    assert_eq!(world.proof.observations(), observed);
    assert_eq!(owner.operation(id).unwrap().phase, Phase::Retiring);
    assert_eq!(
        owner.operation(id).unwrap().outcome,
        Some(OperationOutcome::Deadline)
    );
    assert!(scope.is_cancelled());
    assert_eq!(owner.snapshot().held, before.held);
    release.send(()).unwrap();
    super::test_wait::wait_settled(&owner, id, super::test_wait::LOCAL_WAIT_BOUND)
        .await
        .unwrap();
    assert_eq!(log.cleanups.load(Ordering::SeqCst), 0);
    drop(pin);
    assert!(owner.operation(id).is_none());
    assert_eq!(log.cleanups.load(Ordering::SeqCst), 1);
}

#[tokio::test(start_paused = true)]
async fn n08h_first_post_grace_acquisition_retires_active_work_without_timer() {
    for first_scope in [false, true] {
        let world = world();
        let owner = world.owner();
        admitted(&owner, world.reader);
        let log = Arc::new(TaskLog::default());
        let id = run_immediate(&owner, &log, OpenOutcome::Opened).await;
        let retained = owner.pin(id).unwrap();
        let issued = owner.store_scope(id).unwrap();
        let _ = owner.begin_drain();
        owner.inner.lock().timer.as_ref().unwrap().abort();
        tokio::time::advance(DRAIN_INTERVAL).await;
        assert_eq!(owner.operation(id).unwrap().phase, Phase::Active);
        let before = owner.snapshot();
        if first_scope {
            assert_eq!(
                owner.store_scope(id).unwrap_err(),
                LocalError::Cancelled(id)
            );
        } else {
            assert_eq!(owner.pin(id).unwrap_err(), LocalError::AdmissionClosed);
        }
        assert_eq!(owner.operation(id).unwrap().phase, Phase::Retiring);
        assert_eq!(
            owner.operation(id).unwrap().outcome,
            Some(OperationOutcome::Cancelled)
        );
        assert_eq!(owner.operation(id).unwrap().pins, 1);
        assert_eq!(owner.snapshot().held, before.held);
        let store = RecordingStore::new(ObjectStoreCapabilities::IMMUTABLE_BASELINE);
        assert!(matches!(
            issued
                .wrap(Arc::clone(&store))
                .head(&key("n08h/expired"))
                .await,
            Err(ObjectStoreError::Cancelled)
        ));
        assert_eq!(store.entered(), 0);
        assert_eq!(owner.pin(id).unwrap_err(), LocalError::Cancelled(id));
        assert_eq!(log.cleanups.load(Ordering::SeqCst), 0);
        drop(retained);
        assert!(owner.operation(id).is_none());
        assert_eq!(log.cleanups.load(Ordering::SeqCst), 1);
    }
}

#[tokio::test(start_paused = true)]
async fn n08g_queued_start_deadlines_fence_before_and_after_capacity_preparation() {
    for after_capacity in [false, true] {
        let world = world();
        let owner = world.owner();
        let id = admitted(&owner, world.reader);
        let log = Arc::new(TaskLog::default());
        let provider = RecordingStore::new(ObjectStoreCapabilities::IMMUTABLE_BASELINE);
        let before = owner.snapshot();
        let (hook, arrived, resume) = blocking_boundary();
        if after_capacity {
            *owner.inner.dispatch_after_capacity.lock().unwrap() = Some(Box::new(hook));
        } else {
            world.proof.set_observe_hook(hook);
        }
        let work_log = Arc::clone(&log);
        let body_provider = Arc::clone(&provider);
        let work = OpenWork::new(
            Box::new(move |scope| {
                Box::pin(async move {
                    work_log.started.fetch_add(1, Ordering::SeqCst);
                    let _ = scope
                        .store(body_provider)
                        .head(&key("n08g/late-start"))
                        .await;
                    OpenOutcome::Opened
                })
            }),
            cleanup_runner(&log),
        );
        let task = tokio::task::spawn_blocking(move || {
            let result = owner.dispatch_next(work);
            (owner, result)
        });
        arrived.await.unwrap();
        tokio::time::advance(OPEN_DEADLINE).await;
        resume.send(()).unwrap();
        let (owner, result) = task.await.unwrap();
        if result.is_ok() {
            // The unfenced implementation starts the body after this seam;
            // observe that effect before checking its returned start identity.
            poll_until(
                "n08g late body start observation",
                Some(id),
                || log.started.load(Ordering::SeqCst) > 0,
                || {
                    format!(
                        "expected=started>0 started={} owner_snapshot={:?} operation={:?}",
                        log.started.load(Ordering::SeqCst),
                        owner.snapshot(),
                        owner.operation(id),
                    )
                },
            )
            .await;
        }
        assert_eq!(log.started.load(Ordering::SeqCst), 0);
        assert_eq!(result, Err(LocalError::Deadline(id)));
        let after = owner.snapshot();
        assert_eq!(after.records, 0);
        assert_eq!(after.queued, 0);
        assert_eq!(after.tasks_started, before.tasks_started);
        assert_eq!(
            after.charge_scans - before.charge_scans,
            u64::from(after_capacity)
        );
        assert_eq!(after.held, before.held);
        assert_eq!(after.peak, before.peak);
        assert_eq!(provider.entered(), 0);
        assert_eq!(log.cleanups.load(Ordering::SeqCst), 0);
        let next = admitted(&owner, world.reader);
        assert!(next.generation > id.generation);
        assert_eq!(owner.snapshot().queued, 1);
    }
}

#[tokio::test]
async fn n08d_lease_expiring_during_observation_never_authorizes_new_state() {
    // A new acquisition commits only while the observed lease is still fresh.
    let world = world();
    let owner = world.owner();
    admitted(&owner, world.reader);
    let log = Arc::new(TaskLog::default());
    let id = run_immediate(&owner, &log, OpenOutcome::Opened).await;
    world.proof.set_lease(Some(LocalLeaseProof::fixture(
        world.node,
        world.incarnation,
        Instant::now() + Duration::from_millis(50),
    )));
    world
        .proof
        .set_observe_delay(Some(Duration::from_millis(150)));
    let before = owner.snapshot();
    // The first acquisition observes the expiry at its final commitment. That is
    // node-wide loss: the record is fenced and released by its one owned cleanup.
    assert_eq!(
        owner.pin(id).unwrap_err(),
        LocalError::Unproven(ProofFailure::LeaseExpired)
    );
    assert!(owner.operation(id).is_none());
    assert_eq!(log.cleanups.load(Ordering::SeqCst), 1);
    assert!(owner.snapshot().admission_closed);
    assert_eq!(owner.snapshot().records, before.records - 1);
    assert_eq!(owner.snapshot().pins, before.pins);
    assert_eq!(
        owner.store_scope(id).unwrap_err(),
        LocalError::UnknownOperation
    );
    world.proof.set_observe_delay(None);

    // A queued admission refuses at the final admission transition. No
    // lifetime was accepted and no record is owned, so this refusal leaves the
    // owner open for a fresh valid observation.
    let admit_world = self::world();
    let admit_owner = admit_world.owner();
    admit_world.proof.set_lease(Some(LocalLeaseProof::fixture(
        admit_world.node,
        admit_world.incarnation,
        Instant::now() + Duration::from_millis(50),
    )));
    admit_world
        .proof
        .set_observe_delay(Some(Duration::from_millis(150)));
    assert_eq!(
        admit_owner.admit_operation(admit_world.reader).unwrap_err(),
        LocalError::Unproven(ProofFailure::LeaseExpired)
    );
    assert_idle(&admit_owner);
    assert!(!admit_owner.snapshot().admission_closed);

    // Queued dispatch refuses at the final dispatch transition without a task.
    let dispatch_world = self::world();
    let dispatch_owner = dispatch_world.owner();
    admitted(&dispatch_owner, dispatch_world.reader);
    dispatch_world
        .proof
        .set_lease(Some(LocalLeaseProof::fixture(
            dispatch_world.node,
            dispatch_world.incarnation,
            Instant::now() + Duration::from_millis(50),
        )));
    dispatch_world
        .proof
        .set_observe_delay(Some(Duration::from_millis(150)));
    let dispatch_log = Arc::new(TaskLog::default());
    assert_eq!(
        dispatch_owner
            .dispatch_next(immediate_work(&dispatch_log, OpenOutcome::Opened))
            .unwrap_err(),
        LocalError::Unproven(ProofFailure::LeaseExpired)
    );
    assert_eq!(dispatch_log.started.load(Ordering::SeqCst), 0);
    assert_eq!(dispatch_owner.snapshot().records, 0);
    assert_eq!(dispatch_owner.snapshot().tasks_started, 0);
    assert!(
        dispatch_owner.snapshot().admission_closed,
        "a bound owner cannot reopen after observed loss"
    );
}

#[tokio::test(start_paused = true)]
async fn n09b_final_dispatch_gate_rechecks_the_scope_deadline() {
    let world = world();
    let lease_until = Instant::now() + Duration::from_secs(10);
    world.proof.set_lease(Some(LocalLeaseProof::fixture(
        world.node,
        world.incarnation,
        lease_until,
    )));
    let owner = world.owner();
    admitted(&owner, world.reader);
    let log = Arc::new(TaskLog::default());
    let id = run_immediate(&owner, &log, OpenOutcome::Opened).await;
    let scope = owner.store_scope(id).unwrap();
    let deadline = scope.deadline();
    assert_eq!(deadline, lease_until);

    // Register a predispatch call exactly as the wrapper does, then advance to
    // the captured limit. Both shared final logical dispatch checks must refuse
    // before any waiting-to-active transition or provider work.
    let guard = owner.inner.begin_call(id, deadline).unwrap();
    tokio::time::advance(Duration::from_secs(10)).await;
    assert!(matches!(
        owner.inner.dispatch_call(id, deadline),
        Err(ObjectStoreError::Timeout)
    ));
    assert!(matches!(
        owner.inner.dispatch_get(id, deadline, MIB),
        Err(ObjectStoreError::Timeout)
    ));
    let waiting = owner.operation(id).unwrap();
    assert_eq!(waiting.calls_waiting, 1);
    assert_eq!(waiting.calls_active, 0);
    assert_eq!(owner.snapshot().predispatch_calls, 1);
    drop(guard);
    assert_eq!(owner.snapshot().predispatch_calls, 0);
    owner.retire(id).unwrap();
    assert!(owner.operation(id).is_none());
    assert_eq!(log.cleanups.load(Ordering::SeqCst), 1);
}

#[tokio::test(start_paused = true)]
async fn n09c_contended_get_resumes_its_credit_wait_without_dispatch() {
    // One GET dispatches with the observed credit; a second GET that observed
    // the same credit while parked on the only provider permit must recheck,
    // release the permit, and wait for fresh credit instead of dispatching.
    let world = world_with(profile_both(4, 2, 2), share(1, 1, 32), policy_min(), 4);
    let owner = world.owner();
    admitted(&owner, world.reader);
    let log = Arc::new(TaskLog::default());
    let id = run_immediate(&owner, &log, OpenOutcome::Opened).await;
    let scope = owner.store_scope(id).unwrap();
    let inner = RecordingStore::parked(ObjectStoreCapabilities::IMMUTABLE_BASELINE);
    let wrapped = Arc::new(scope.wrap(Arc::clone(&inner)));

    // A dispatched HEAD holds the sole node-wide provider permit.
    let holder = tokio::spawn({
        let wrapped = Arc::clone(&wrapped);
        async move { wrapped.head(&key("n9c/holder")).await }
    });
    inner
        .wait_until(|store| store.entry(CallMethod::Head) == 1)
        .await;
    assert_eq!(owner.available_provider_calls(), 0);

    // The first GET observes credit and queues for the held permit.
    let first = tokio::spawn({
        let wrapped = Arc::clone(&wrapped);
        async move { wrapped.get(&key("n9c/first"), None, &limits(8 * MIB)).await }
    });
    poll_until(
        "n09c first GET predispatch admission",
        Some(id),
        || owner.snapshot().predispatch_calls == 1,
        || {
            format!(
                "expected=predispatch_calls==1 owner_snapshot={:?} operation={:?} store={{ {} }} available_credit={} available_permits={}",
                owner.snapshot(),
                owner.operation(id),
                inner.diagnostic_state(),
                owner.available_get_credit(),
                owner.available_provider_calls(),
            )
        },
    )
    .await;
    // The second GET then observes the same still-undebited credit.
    let second = tokio::spawn({
        let wrapped = Arc::clone(&wrapped);
        async move {
            wrapped
                .get(&key("n9c/second"), None, &limits(8 * MIB))
                .await
        }
    });
    poll_until(
        "n09c second GET predispatch admission",
        Some(id),
        || owner.snapshot().predispatch_calls == 2,
        || {
            format!(
                "expected=predispatch_calls==2 owner_snapshot={:?} operation={:?} store={{ {} }} available_credit={} available_permits={}",
                owner.snapshot(),
                owner.operation(id),
                inner.diagnostic_state(),
                owner.available_get_credit(),
                owner.available_provider_calls(),
            )
        },
    )
    .await;
    tokio::time::advance(Duration::from_secs(8)).await;
    poll_until(
        "n09c fresh credit available",
        Some(id),
        || owner.available_get_credit() >= credit_units(8 * MIB),
        || {
            format!(
                "expected=available_get_credit>={} owner_snapshot={:?} operation={:?} store={{ {} }} available_credit={} available_permits={}",
                credit_units(8 * MIB),
                owner.snapshot(),
                owner.operation(id),
                inner.diagnostic_state(),
                owner.available_get_credit(),
                owner.available_provider_calls(),
            )
        },
    )
    .await;
    assert_eq!(inner.entry(CallMethod::Get), 0);

    // The holder settles: the first queued GET acquires the permit, debits and
    // dispatches into the provider.
    inner.release(1);
    assert!(holder.await.unwrap().is_ok());
    inner
        .wait_until(|store| store.entry(CallMethod::Get) == 1)
        .await;
    assert_eq!(owner.available_get_credit(), 0);
    assert!(!first.is_finished());

    // The first GET settles: the second acquires the permit with its stale
    // credit observation, debits nothing, and returns to the finite credit wait.
    inner.release(1);
    assert!(first.await.unwrap().is_ok());
    poll_until(
        "n09c stale credit waiter resumes credit wait",
        Some(id),
        || owner.snapshot().predispatch_calls == 1 && owner.available_provider_calls() == 1,
        || {
            format!(
                "expected=predispatch_calls==1&&available_provider_calls==1 owner_snapshot={:?} operation={:?} store={{ {} }} available_credit={} available_permits={}",
                owner.snapshot(),
                owner.operation(id),
                inner.diagnostic_state(),
                owner.available_get_credit(),
                owner.available_provider_calls(),
            )
        },
    )
    .await;
    assert_eq!(
        inner.entry(CallMethod::Get),
        1,
        "the stale credit waiter never entered the provider"
    );
    assert_eq!(inner.get_bytes(), 8 * MIB);
    assert_eq!(owner.available_get_credit(), 0);
    assert!(!second.is_finished());

    // Fresh credit admits exactly one retry with one debit and one dispatch.
    tokio::time::advance(Duration::from_secs(8)).await;
    inner
        .wait_until(|store| store.entry(CallMethod::Get) == 2)
        .await;
    inner.release(1);
    assert!(second.await.unwrap().is_ok());
    assert_eq!(inner.entry(CallMethod::Get), 2);
    assert_eq!(inner.get_bytes(), 16 * MIB);
}

// ---------------------------------------------------------------------------
// F1 (review-3:F1): an observed loss of the bound node's proof, or of one exact
// owned assignment, is a lifecycle fence and not a bare refusal. Previously an
// acquisition returned the proof error while the record stayed live, so an
// already issued scope could still dispatch after known proof loss.
// ---------------------------------------------------------------------------

/// The proof entry point that observes the loss.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum LossEntry {
    Pin,
    Scope,
    Replay,
    QueuedDispatch,
    Settlement,
}

/// One node-wide loss source, its repair and its first typed refusal.
type LossCase = (&'static str, fn(&World), fn(&World), ProofFailure);

/// The loss sources that invalidate the bound node's whole proof.
fn node_loss_cases() -> Vec<LossCase> {
    fn source(world: &World) {
        world.proof.set_fail(true);
    }
    fn source_restore(world: &World) {
        world.proof.set_fail(false);
    }
    fn lease_missing(world: &World) {
        world.proof.set_lease(None);
    }
    fn lease_restore(world: &World) {
        world.proof.set_lease(Some(world.lease));
    }
    fn lease_expired(world: &World) {
        world.proof.set_lease(Some(LocalLeaseProof::fixture(
            world.node,
            world.incarnation,
            Instant::now() - Duration::from_secs(1),
        )));
    }
    fn lease_foreign(world: &World) {
        world.proof.set_lease(Some(LocalLeaseProof::fixture(
            nid(2),
            world.incarnation,
            Instant::now() + Duration::from_secs(60),
        )));
    }
    fn profile_lost(world: &World) {
        let other = NodeProfile::new(
            world.node,
            FailureDomain::new(1).unwrap(),
            RoleMask::BOTH,
            NodeCapacity::new(4, 2, 2, 2048, 4096).unwrap(),
        )
        .unwrap();
        let mut view = (*world.view).clone();
        view.nodes = vec![live_node(other, world.incarnation)];
        world.proof.set_view(Arc::new(view));
    }
    fn status_lost(world: &World) {
        let mut view = (*world.view).clone();
        view.nodes[0].status = NodeStatus::Draining;
        world.proof.set_view(Arc::new(view));
    }
    fn view_restore(world: &World) {
        world.proof.set_view(Arc::clone(&world.view));
    }
    vec![
        (
            "source",
            source as fn(&World),
            source_restore as fn(&World),
            ProofFailure::SourceUnavailable,
        ),
        (
            "lease-missing",
            lease_missing,
            lease_restore,
            ProofFailure::LeaseMissing,
        ),
        (
            "lease-expired",
            lease_expired,
            lease_restore,
            ProofFailure::LeaseExpired,
        ),
        (
            "lease-foreign",
            lease_foreign,
            lease_restore,
            ProofFailure::LeaseMismatch,
        ),
        (
            "profile",
            profile_lost,
            view_restore,
            ProofFailure::ProfileMismatch,
        ),
        (
            "status",
            status_lost,
            view_restore,
            ProofFailure::NodeNotLive,
        ),
        (
            "incarnation",
            |world| advertise_incarnation(world, inc(2)),
            |world| advertise_incarnation(world, inc(1)),
            ProofFailure::IncarnationChanged,
        ),
    ]
}

/// Establish two owned records (one pinned, one with an unsettled task), a
/// queued attempt and two already issued scopes, then observe one node-wide
/// proof loss through the requested entry point.
async fn assert_node_loss_fences(
    mutate: impl Fn(&World),
    restore: impl Fn(&World),
    expected: ProofFailure,
    entry: LossEntry,
) {
    let world = world();
    let owner = world.owner();
    admitted(&owner, world.reader);
    let pinned_log = Arc::new(TaskLog::default());
    let pinned = run_immediate(&owner, &pinned_log, OpenOutcome::Opened).await;
    let pinned_pin = owner.pin(pinned).unwrap();
    admitted(&owner, world.reader_b);
    let opening_log = Arc::new(TaskLog::default());
    let parked = parked_work(&opening_log, OpenOutcome::Opened);
    let (opening, release, _) = parked.start(&owner).await;
    let mut release = Some(release);
    let queued = admitted(&owner, world.reader_c);
    let pinned_scope = owner.store_scope(pinned).unwrap();
    let opening_scope = owner.store_scope(opening).unwrap();

    // Positive control: both issued scopes reach the real provider first.
    let before_store = RecordingStore::new(ObjectStoreCapabilities::IMMUTABLE_BASELINE);
    let before_wrapped = pinned_scope.wrap(Arc::clone(&before_store));
    assert!(before_wrapped.head(&key("f1/before")).await.is_ok());
    assert_eq!(before_store.entered(), 1);
    let opening_store = RecordingStore::new(ObjectStoreCapabilities::IMMUTABLE_BASELINE);
    assert!(
        opening_scope
            .wrap(Arc::clone(&opening_store))
            .head(&key("f1/opening"))
            .await
            .is_ok()
    );
    assert_eq!(opening_store.entered(), 1);
    let charge_before = owner.snapshot().held.memory_mib();
    assert_eq!(charge_before, 2048, "two reader charges retained");
    let tasks_before = owner.snapshot().tasks_started;

    mutate(&world);
    let dispatch_log = Arc::new(TaskLog::default());
    match entry {
        LossEntry::Pin => assert_eq!(
            owner.pin(pinned).unwrap_err(),
            LocalError::Unproven(expected),
            "the first caller keeps its typed reason"
        ),
        LossEntry::Scope => assert_eq!(
            owner.store_scope(opening).unwrap_err(),
            LocalError::Unproven(expected),
            "the first caller keeps its typed reason"
        ),
        LossEntry::Replay => assert_eq!(
            owner.admit_operation(world.reader_c).unwrap_err(),
            LocalError::Unproven(expected),
            "the first caller keeps its typed reason"
        ),
        LossEntry::QueuedDispatch => assert_eq!(
            owner
                .dispatch_next(immediate_work(&dispatch_log, OpenOutcome::Opened))
                .unwrap_err(),
            LocalError::Unproven(expected),
            "the first caller keeps its typed reason"
        ),
        LossEntry::Settlement => {
            release
                .take()
                .expect("one release channel")
                .send(())
                .unwrap();
            super::test_wait::wait_settled(&owner, opening, super::test_wait::LOCAL_WAIT_BOUND)
                .await
                .unwrap();
        }
    }

    // Node admission is closed, the queued attempt is gone and no later task
    // starts from the fenced owner.
    let fenced = owner.snapshot();
    assert!(fenced.admission_closed, "{entry:?}: admission closed");
    assert_eq!(
        fenced.tasks_started, tasks_before,
        "{entry:?}: no task start"
    );
    assert_eq!(dispatch_log.started.load(Ordering::SeqCst), 0);
    assert_eq!(fenced.queued, 0, "{entry:?}: queued attempt discarded");
    assert!(owner.operation(queued).is_none());
    let pinned_state = owner.operation(pinned).expect("the pin retains its record");
    assert_eq!(pinned_state.phase, Phase::Retiring);
    assert_eq!(pinned_state.outcome, Some(OperationOutcome::ProofRejected));
    assert_eq!(pinned_state.pins, 1);
    assert_eq!(pinned_log.cleanups.load(Ordering::SeqCst), 0);
    match entry {
        // Real settlement already ended this task, so the fence releases it
        // after exactly one verified cleanup while the pin still holds its own.
        LossEntry::Settlement => {
            assert!(owner.operation(opening).is_none());
            assert_eq!(opening_log.cleanups.load(Ordering::SeqCst), 1);
            assert_eq!(fenced.records, 1);
            assert_eq!(fenced.held.memory_mib(), 1024);
        }
        _ => {
            let opening_state = owner
                .operation(opening)
                .expect("the task retains its record");
            assert_eq!(opening_state.phase, Phase::Retiring);
            assert_eq!(opening_state.outcome, Some(OperationOutcome::ProofRejected));
            assert!(!opening_state.settled, "{entry:?}: the task is unsettled");
            assert_eq!(
                opening_log.cleanups.load(Ordering::SeqCst),
                0,
                "{entry:?}: the unsettled task retains its charge"
            );
            assert_eq!(fenced.records, 2, "{entry:?}: both owned records retained");
            assert_eq!(fenced.held.memory_mib(), charge_before, "charges retained");
        }
    }

    // Previously issued scopes cannot dispatch after known proof loss.
    for (label, scope) in [("pinned", &pinned_scope), ("opening", &opening_scope)] {
        let after = RecordingStore::new(ObjectStoreCapabilities::IMMUTABLE_BASELINE);
        let after_wrapped = scope.wrap(Arc::clone(&after));
        assert!(
            matches!(
                after_wrapped.head(&key("f1/after")).await,
                Err(ObjectStoreError::Cancelled)
            ),
            "{entry:?}/{label}: fenced scope refuses to dispatch"
        );
        let after_get = RecordingStore::new(ObjectStoreCapabilities::IMMUTABLE_BASELINE);
        assert!(
            matches!(
                scope
                    .wrap(Arc::clone(&after_get))
                    .get(&key("f1/after-get"), None, &limits(MIB))
                    .await,
                Err(ObjectStoreError::Cancelled)
            ),
            "{entry:?}/{label}: fenced GET never reaches the provider"
        );
        assert_eq!(after.entered(), 0);
        assert_eq!(after_get.entered(), 0);
        assert_eq!(after_get.get_bytes(), 0);
    }

    // Restoring the proof cannot reopen a bound owner; every attempt refuses
    // before a new task or charge.
    restore(&world);
    assert_eq!(
        owner.admit_operation(world.reader_d).unwrap_err(),
        LocalError::AdmissionClosed
    );
    assert_eq!(
        owner.pin(pinned).unwrap_err(),
        LocalError::Cancelled(pinned)
    );
    assert_eq!(owner.snapshot().tasks_started, tasks_before);

    // Old charges settle independently: the pin and the parked task each hold
    // their own charge until they actually finish, then one cleanup each.
    if let Some(release) = release.take() {
        release.send(()).unwrap();
        super::test_wait::wait_settled(&owner, opening, super::test_wait::LOCAL_WAIT_BOUND)
            .await
            .unwrap();
    }
    assert_eq!(opening_log.cleanups.load(Ordering::SeqCst), 1);
    assert!(owner.operation(opening).is_none());
    assert_eq!(owner.operation(pinned).unwrap().pins, 1);
    assert_eq!(pinned_log.cleanups.load(Ordering::SeqCst), 0);
    assert_eq!(owner.snapshot().held.memory_mib(), 1024);
    drop(pinned_pin);
    assert!(owner.operation(pinned).is_none());
    assert_eq!(pinned_log.cleanups.load(Ordering::SeqCst), 1);
    assert_idle(&owner);

    // A fresh owner under the restored proof performs real work again.
    let fresh = world.owner();
    let fresh_log = Arc::new(TaskLog::default());
    let fresh_id = admitted(&fresh, world.reader_d);
    assert_eq!(fresh_id.generation(), 1);
    let fresh_active = run_immediate(&fresh, &fresh_log, OpenOutcome::Opened).await;
    let fresh_scope = fresh.store_scope(fresh_active).unwrap();
    let fresh_store = RecordingStore::new(ObjectStoreCapabilities::IMMUTABLE_BASELINE);
    assert!(
        fresh_scope
            .wrap(Arc::clone(&fresh_store))
            .head(&key("f1/fresh"))
            .await
            .is_ok()
    );
    assert_eq!(fresh_store.entered(), 1);
}

#[tokio::test]
async fn f01a_every_node_loss_source_fences_owned_work_at_each_proof_entry() {
    for (name, mutate, restore, expected) in node_loss_cases() {
        for entry in [
            LossEntry::Pin,
            LossEntry::Scope,
            LossEntry::Replay,
            LossEntry::QueuedDispatch,
            LossEntry::Settlement,
        ] {
            // The observer of the loss is the first refusal for every entry
            // except settlement, which records the terminal reason instead.
            let result = std::panic::AssertUnwindSafe(assert_node_loss_fences(
                &mutate, &restore, expected, entry,
            ))
            .catch_unwind()
            .await;
            assert!(
                result.is_ok(),
                "{name}/{entry:?} did not fence the owned work: {:?}",
                result.err().map(|_| "panic")
            );
        }
    }
}

// ---------------------------------------------------------------------------
// F1 (review-3:F1): a node-wide loss retains a real dispatched call charge, and
// an exact loss retires only its own record.
// ---------------------------------------------------------------------------

#[tokio::test]
async fn f01b_node_loss_retains_a_dispatched_call_until_it_settles() {
    let world = world();
    let owner = world.owner();
    admitted(&owner, world.reader);
    let log = Arc::new(TaskLog::default());
    let id = run_immediate(&owner, &log, OpenOutcome::Opened).await;
    let pin = owner.pin(id).unwrap();
    let scope = owner.store_scope(id).unwrap();
    let inner = RecordingStore::parked(ObjectStoreCapabilities::IMMUTABLE_BASELINE);
    let wrapped = Arc::new(scope.wrap(Arc::clone(&inner)));
    let call = tokio::spawn({
        let wrapped = Arc::clone(&wrapped);
        async move { wrapped.head(&key("f1b/dispatched")).await }
    });
    inner
        .wait_until(|store| store.entry(CallMethod::Head) == 1)
        .await;
    assert_eq!(owner.available_provider_calls(), 7);

    // The node-wide loss fences the record while its call is in flight.
    world.proof.set_fail(true);
    assert_eq!(
        owner.admit_operation(world.reader_b).unwrap_err(),
        LocalError::Unproven(ProofFailure::SourceUnavailable)
    );
    assert_eq!(
        owner.operation(id).unwrap().calls_active,
        1,
        "the dispatched call is still owned"
    );
    assert_eq!(owner.snapshot().held.memory_mib(), 1024);
    assert_eq!(log.cleanups.load(Ordering::SeqCst), 0);
    drop(pin);
    assert!(
        owner.operation(id).is_some(),
        "the call charge keeps the record after the pin is dropped"
    );

    // Actual provider settlement releases the call, then the pin and one
    // verified cleanup release the record exactly once.
    inner.release(1);
    assert!(matches!(
        call.await.unwrap(),
        Err(ObjectStoreError::Cancelled)
    ));
    assert!(owner.operation(id).is_none());
    assert_eq!(log.cleanups.load(Ordering::SeqCst), 1);
    assert_eq!(owner.snapshot().released, 1);
    assert_idle(&owner);
}

#[tokio::test]
async fn f01c_exact_loss_retires_only_its_own_record() {
    for placement in [false, true] {
        let world = world();
        let owner = world.owner();
        admitted(&owner, world.reader);
        let reader_log = Arc::new(TaskLog::default());
        let reader = run_immediate(&owner, &reader_log, OpenOutcome::Opened).await;
        admitted(&owner, world.reader_b);
        let other_log = Arc::new(TaskLog::default());
        let other = run_immediate(&owner, &other_log, OpenOutcome::Opened).await;
        let reader_pin = owner.pin(reader).unwrap();
        let other_pin = owner.pin(other).unwrap();
        let other_scope = owner.store_scope(other).unwrap();

        if placement {
            // The desired set still names the exact assignment, but the view no
            // longer carries its shard placement.
            let mut view = (*world.view).clone();
            for shard in &mut view.managed[0].shards {
                shard
                    .readers
                    .retain(|reader| reader.assignment != world.reader);
            }
            world.proof.set_view(Arc::new(view));
        } else {
            world.proof.set_desired(vec![
                world.reader_b,
                world.reader_c,
                world.reader_d,
                world.writer,
            ]);
        }
        let expected = if placement {
            ProofFailure::UnknownPlacement
        } else {
            ProofFailure::NotDesired
        };

        // The first refusal is the exact typed reason, and only that record is
        // fenced. Admission stays open because the node proof is healthy.
        assert_eq!(
            owner.pin(reader).unwrap_err(),
            LocalError::Unproven(expected)
        );
        let fenced = owner.operation(reader).unwrap();
        assert_eq!(fenced.phase, Phase::Retiring);
        assert_eq!(fenced.outcome, Some(OperationOutcome::ProofRejected));
        assert!(!owner.snapshot().admission_closed);
        assert_eq!(
            owner.operation(other).unwrap().phase,
            Phase::Active,
            "an unrelated valid record is not fenced"
        );
        assert_eq!(owner.snapshot().held.memory_mib(), 2048);

        // The unrelated issued scope still enters the provider.
        let unrelated = RecordingStore::new(ObjectStoreCapabilities::IMMUTABLE_BASELINE);
        assert!(
            other_scope
                .wrap(Arc::clone(&unrelated))
                .head(&key("f1c/unrelated"))
                .await
                .is_ok()
        );
        assert_eq!(unrelated.entered(), 1);

        // Restoring only the exact desire/placement re-admits the same
        // assignment with a monotone generation while the unrelated record
        // keeps its own charge and lifetime.
        world.proof.set_view(Arc::clone(&world.view));
        world.proof.set_desired(vec![
            world.reader,
            world.reader_b,
            world.reader_c,
            world.reader_d,
            world.writer,
        ]);
        assert_eq!(
            owner.admit_operation(world.reader).unwrap_err(),
            LocalError::Cancelled(reader),
            "the retained fenced record must be released before re-admission"
        );
        drop(reader_pin);
        assert!(owner.operation(reader).is_none());
        assert_eq!(reader_log.cleanups.load(Ordering::SeqCst), 1);
        assert_eq!(owner.snapshot().held.memory_mib(), 1024);
        let readmitted = admitted(&owner, world.reader);
        assert!(readmitted.generation() > reader.generation());
        assert_eq!(owner.operation(other).unwrap().phase, Phase::Active);
        assert!(
            !owner.operation(readmitted).unwrap().charged(),
            "the queued replacement reserves no charge"
        );
        assert_eq!(owner.snapshot().held.memory_mib(), 1024);
        drop(other_pin);
        owner.retire(other).unwrap();
        assert!(owner.operation(other).is_none());
        assert_eq!(other_log.cleanups.load(Ordering::SeqCst), 1);
    }
}

#[tokio::test]
async fn f01d_foreign_invalid_requests_leave_owned_work_live() {
    let world = world();
    let owner = world.owner();
    admitted(&owner, world.reader);
    let log = Arc::new(TaskLog::default());
    let id = run_immediate(&owner, &log, OpenOutcome::Opened).await;
    let pin = owner.pin(id).unwrap();
    let scope = owner.store_scope(id).unwrap();

    // A foreign cluster, node, incarnation, role and revision are the caller's
    // own identity problems while the bound node's proof is healthy.
    let foreign_cluster = Assignment::new(
        RoutingTopology::new(world.shard_count)
            .unwrap()
            .shard(other_cid(), IndexId::new(9).unwrap(), 0)
            .unwrap(),
        AssignmentRole::Reader,
        world.node,
        world.incarnation,
        rev(1),
    )
    .unwrap();
    let foreign_node =
        world.assignment(0, AssignmentRole::Reader, nid(2), world.incarnation, rev(1));
    let foreign_incarnation =
        world.assignment(0, AssignmentRole::Reader, world.node, inc(9), rev(1));
    let foreign_revision = world.assignment(
        0,
        AssignmentRole::Reader,
        world.node,
        world.incarnation,
        rev(9),
    );
    for (candidate, expected) in [
        (foreign_cluster, ProofFailure::WrongCluster),
        (foreign_node, ProofFailure::WrongNode),
        (foreign_incarnation, ProofFailure::LeaseMismatch),
        (foreign_revision, ProofFailure::NotDesired),
    ] {
        assert_eq!(
            owner.admit_operation(candidate).unwrap_err(),
            LocalError::Unproven(expected)
        );
        assert!(
            !owner.snapshot().admission_closed,
            "{expected}: no node loss"
        );
        assert_eq!(owner.operation(id).unwrap().phase, Phase::Active);
        assert_eq!(owner.snapshot().tasks_started, 1);
    }

    // The owned record is still usable and its issued scope still dispatches.
    let store = RecordingStore::new(ObjectStoreCapabilities::IMMUTABLE_BASELINE);
    assert!(
        scope
            .wrap(Arc::clone(&store))
            .head(&key("f1d/live"))
            .await
            .is_ok()
    );
    assert_eq!(store.entered(), 1);
    assert!(owner.pin(id).is_ok());
    assert_eq!(owner.snapshot().held.memory_mib(), 1024);
    drop(pin);
    owner.retire(id).unwrap();
    assert!(owner.operation(id).is_none());
    assert_eq!(log.cleanups.load(Ordering::SeqCst), 1);
}

// ---------------------------------------------------------------------------
// F2 (review-3:F2): the final GET deadline and liveness decision follows the
// credit-lock acquisition, so a contended credit lock cannot debit and dispatch
// past the scope bound.
// ---------------------------------------------------------------------------

#[tokio::test(start_paused = true)]
async fn f02_get_rechecks_its_deadline_after_the_final_credit_lock() {
    let world = world_with(profile_both(4, 2, 2), share(128, 8, 32), policy_min(), 4);
    let lease_until = Instant::now() + Duration::from_secs(10);
    world.proof.set_lease(Some(LocalLeaseProof::fixture(
        world.node,
        world.incarnation,
        lease_until,
    )));
    let owner = world.owner();
    admitted(&owner, world.reader);
    let log = Arc::new(TaskLog::default());
    let id = run_immediate(&owner, &log, OpenOutcome::Opened).await;
    let scope = owner.store_scope(id).unwrap();
    assert_eq!(scope.deadline(), lease_until);
    let inner = RecordingStore::new(ObjectStoreCapabilities::IMMUTABLE_BASELINE);
    let wrapped = scope.wrap(Arc::clone(&inner));

    // Positive control: with credit, a free permit and no cancellation a GET
    // before the boundary enters and debits exactly once.
    tokio::time::advance(Duration::from_secs(1)).await;
    assert!(
        wrapped
            .get(&key("f02/positive"), None, &limits(MIB))
            .await
            .is_ok()
    );
    assert_eq!(inner.entry(CallMethod::Get), 1);
    assert_eq!(inner.get_bytes(), MIB);
    assert_eq!(owner.credit_commit_samples(), 1);
    tokio::time::advance(Duration::from_secs(1)).await;
    assert!(
        owner.available_get_credit() >= credit_units(MIB),
        "the positive case left reusable credit"
    );

    // Controlled crossing: the credit wait observes time before the deadline,
    // then the post-credit-lock sample observes exactly the deadline.
    owner.force_commit_clock_offset(Some(Duration::from_secs(10)));
    let crossed = wrapped.get(&key("f02/crossed"), None, &limits(MIB)).await;
    assert!(
        matches!(crossed, Err(ObjectStoreError::Timeout)),
        "the crossed GET must time out, not dispatch: {crossed:?}"
    );
    assert_eq!(owner.credit_commit_samples(), 2, "the post-lock commit ran");
    assert_eq!(
        inner.entry(CallMethod::Get),
        1,
        "the expired GET never reached the provider"
    );
    assert_eq!(inner.get_bytes(), MIB, "no additional GET was charged");
    // The bucket refilled to its 64 MiB burst cap while waiting; a debit would
    // leave it exactly one request below the cap.
    assert_eq!(
        owner.available_get_credit(),
        credit_units(64 * MIB),
        "the expired GET did not debit credit"
    );
    let after = owner.operation(id).unwrap();
    assert_eq!(after.calls_waiting, 0);
    assert_eq!(after.calls_active, 0);
    assert_eq!(owner.snapshot().predispatch_calls, 0);
    assert_eq!(
        owner.available_provider_calls(),
        8,
        "the permit was released"
    );

    // The record and its charge are untouched, so a fresh scope still works.
    let fresh = owner.store_scope(id).unwrap();
    let fresh_store = RecordingStore::new(ObjectStoreCapabilities::IMMUTABLE_BASELINE);
    assert!(
        fresh
            .wrap(Arc::clone(&fresh_store))
            .head(&key("f02/fresh"))
            .await
            .is_ok()
    );
    assert_eq!(fresh_store.entered(), 1);
    owner.retire(id).unwrap();
    assert!(owner.operation(id).is_none());
    assert_eq!(log.cleanups.load(Ordering::SeqCst), 1);
}

// The observed lease can expire after reconciliation's first sample, either
// while waiting for the owner lock or during its bounded record pass.
#[tokio::test(start_paused = true)]
async fn f04_reconcile_fences_lease_crossings_before_unlock() {
    for after_scan in [true, false] {
        let world = world();
        let owner = world.owner();
        let active_log = Arc::new(TaskLog::default());
        admitted(&owner, world.reader);
        let active = run_immediate(&owner, &active_log, OpenOutcome::Opened).await;
        let pin = owner.pin(active).unwrap();
        let old_scope = owner.store_scope(active).unwrap();
        assert!(old_scope.deadline() > Instant::now() + Duration::from_secs(2));
        let store = RecordingStore::new(ObjectStoreCapabilities::IMMUTABLE_BASELINE);
        let wrapped = old_scope.wrap(Arc::clone(&store));
        assert!(wrapped.head(&key("f04/healthy")).await.is_ok());
        assert_eq!(store.entry(CallMethod::Head), 1);

        admitted(&owner, world.reader_b);
        let opening_log = Arc::new(TaskLog::default());
        let (opening, opening_scope, release, _) = probe_work(&opening_log, OpenOutcome::Opened)
            .start(&owner)
            .await;
        assert!(!opening_scope.cancellation().is_cancelled());
        let queued = admitted(&owner, world.reader_c);
        assert_eq!(owner.operation(queued).unwrap().phase, Phase::Queued);
        let before = owner.snapshot();
        let observations_before = world.proof.observations();

        world.proof.set_lease(Some(LocalLeaseProof::fixture(
            world.node,
            world.incarnation,
            Instant::now() + Duration::from_secs(1),
        )));
        let inner = Arc::clone(&owner.inner);
        let hook: Box<dyn FnOnce() + Send> = Box::new(move || {
            *inner.reconcile_clock_offset.lock().unwrap() = Duration::from_secs(2);
        });
        if after_scan {
            *owner.inner.reconcile_after_scan.lock().unwrap() = Some(hook);
        } else {
            *owner.inner.reconcile_before_lock.lock().unwrap() = Some(hook);
        }

        let report = owner.reconcile();
        assert_eq!(world.proof.observations(), observations_before + 1);
        let old_head = wrapped.head(&key("f04/old-head")).await;
        let old_get = wrapped.get(&key("f04/old-get"), None, &limits(0)).await;
        assert_eq!(
            store.entry(CallMethod::Head),
            1,
            "expired lease must block old HEAD scope"
        );
        assert_eq!(
            store.entry(CallMethod::Get),
            0,
            "expired lease must block old GET scope"
        );
        assert!(matches!(old_head, Err(ObjectStoreError::Cancelled)));
        assert!(matches!(old_get, Err(ObjectStoreError::Cancelled)));
        assert!(!report.proof_failed, "the source returned a snapshot");
        assert!(
            report.admission_closed,
            "crossing {after_scan} must close admission"
        );
        assert_eq!(report.cancelled, 2);
        assert_eq!(report.pending, 2);
        assert_eq!(report.released, 0);
        assert!(!report.cleanup_pending);
        assert!(owner.operation(queued).is_none(), "queued work discarded");
        assert_eq!(owner.operation(active).unwrap().phase, Phase::Retiring);
        assert_eq!(owner.operation(opening).unwrap().phase, Phase::Retiring);
        assert!(opening_scope.cancellation().is_cancelled());
        assert_eq!(
            owner.admit_operation(world.reader_d),
            Err(LocalError::AdmissionClosed)
        );
        assert_eq!(world.proof.observations(), observations_before + 1);
        assert_eq!(owner.snapshot().held.memory_mib(), before.held.memory_mib());
        assert_eq!(owner.snapshot().tasks_started, before.tasks_started);
        assert_eq!(owner.snapshot().charge_scans, before.charge_scans);
        assert_eq!(store.get_bytes(), 0);
        assert_eq!(active_log.cleanups.load(Ordering::SeqCst), 0);
        assert_eq!(opening_log.cleanups.load(Ordering::SeqCst), 0);

        release.send(()).unwrap();
        super::test_wait::wait_settled(&owner, opening, super::test_wait::LOCAL_WAIT_BOUND)
            .await
            .unwrap();
        assert_eq!(opening_log.cleanups.load(Ordering::SeqCst), 1);
        assert_eq!(active_log.cleanups.load(Ordering::SeqCst), 0);
        drop(pin);
        assert!(owner.operation(active).is_none());
        assert_eq!(active_log.cleanups.load(Ordering::SeqCst), 1);
        assert_eq!(owner.snapshot().released, 2);
    }
}

#[tokio::test(start_paused = true)]
async fn f04_unbound_empty_owner_remains_usable_after_a_crossed_observation() {
    let world = world();
    let owner = world.owner();
    world.proof.set_lease(Some(LocalLeaseProof::fixture(
        world.node,
        world.incarnation,
        Instant::now() + Duration::from_secs(1),
    )));
    let inner = Arc::clone(&owner.inner);
    *owner.inner.reconcile_after_scan.lock().unwrap() = Some(Box::new(move || {
        *inner.reconcile_clock_offset.lock().unwrap() = Duration::from_secs(2);
    }));
    let observed_before = world.proof.observations();
    let report = owner.reconcile();
    assert_eq!(world.proof.observations(), observed_before + 1);
    assert!(!report.proof_failed);
    assert!(!report.admission_closed);
    assert_eq!(report.pending, 0);
    assert_eq!(owner.snapshot().records, 0);
    assert!(!owner.snapshot().admission_closed);

    world.proof.set_lease(Some(world.lease));
    let queued = admitted(&owner, world.reader);
    assert_eq!(owner.operation(queued).unwrap().phase, Phase::Queued);
    assert_eq!(owner.snapshot().queued, 1);
}

#[tokio::test(start_paused = true)]
async fn f04_credit_waiter_cannot_rewind_elapsed_credit() {
    let world = world_with(profile_both(4, 2, 2), share(1, 1, 32), policy_min(), 4);
    let owner = world.owner();
    admitted(&owner, world.reader);
    let log = Arc::new(TaskLog::default());
    let id = run_immediate(&owner, &log, OpenOutcome::Opened).await;
    let store = RecordingStore::new(ObjectStoreCapabilities::IMMUTABLE_BASELINE);
    let wrapped = Arc::new(owner.store_scope(id).unwrap().wrap(Arc::clone(&store)));
    tokio::time::advance(Duration::from_secs(1)).await;

    let (before_lock, reached) = oneshot::channel();
    let (resume, resume_rx) = oneshot::channel();
    let (after_wait, computed) = oneshot::channel();
    owner.inner.gate.set_credit_wait_hook(CreditWaitHook {
        before_lock,
        resume: resume_rx,
        after_wait,
    });
    let first_key = key("f04/first");
    let mut first = Box::pin({
        let wrapped = Arc::clone(&wrapped);
        let first_key = first_key.clone();
        async move { wrapped.get(&first_key, None, &limits(MIB)).await }
    });
    poll_pending(first.as_mut(), "f04 first GET before credit-lock hook");
    reached.await.unwrap();
    assert_eq!(owner.snapshot().predispatch_calls, 1);
    assert_eq!(owner.operation(id).unwrap().calls_waiting, 1);
    assert_eq!(owner.available_provider_calls(), 1);
    assert_eq!(store.entry(CallMethod::Get), 0);
    tokio::time::advance(Duration::from_secs(1)).await;
    assert!(
        wrapped
            .get(&key("f04/second"), None, &limits(2 * MIB))
            .await
            .is_ok()
    );
    assert_eq!(store.entry(CallMethod::Get), 1);
    assert_eq!(store.get_bytes(), 2 * MIB);
    assert_eq!(owner.available_get_credit(), 0);
    resume.send(()).unwrap();
    poll_pending(first.as_mut(), "f04 first GET resumes into credit wait");
    computed.await.unwrap();
    assert_eq!(owner.snapshot().predispatch_calls, 1);
    assert_eq!(owner.operation(id).unwrap().calls_waiting, 1);
    assert_eq!(store.entry(CallMethod::Get), 1, "no duplicated credit");
    let due = Instant::now() + Duration::from_secs(1);

    let third_key = key("f04/third");
    let third_observer = StoreObserver::new(&owner, &store, CallMethod::Get, &third_key);
    let mut third_watch = store.watch_entry(CallMethod::Get, Some(&third_key));
    let mut third = Box::pin({
        let wrapped = Arc::clone(&wrapped);
        let third_key = third_key.clone();
        async move { wrapped.get(&third_key, None, &limits(MIB)).await }
    });
    poll_pending(third.as_mut(), "f04 third GET credit wait");
    assert_eq!(owner.snapshot().predispatch_calls, 2);
    assert_eq!(owner.operation(id).unwrap().calls_waiting, 2);
    assert_eq!(store.entry(CallMethod::Get), 1, "no duplicated credit");
    assert_eq!(store.get_bytes(), 2 * MIB);
    assert_eq!(owner.available_get_credit(), 0);
    assert_eq!(owner.available_provider_calls(), 1);

    // Both same-method GETs remain pending before their observed due instant;
    // the key-specific witness rejects any early third entry and the direct
    // first poll plus global entry count rejects an early first entry.
    third_observer
        .assert_no_entry_before_due(
            1,
            due,
            &mut third_watch,
            "f04 first and third pre-due",
            || {
                poll_pending(first.as_mut(), "f04 first GET pre-due");
                poll_pending(third.as_mut(), "f04 third GET pre-due");
            },
        )
        .await;
    assert_eq!(store.entry(CallMethod::Get), 1, "no duplicated credit");
    assert_eq!(store.get_bytes(), 2 * MIB);
    assert_eq!(owner.available_get_credit(), 0);
    assert_eq!(owner.available_provider_calls(), 1);

    // HEAD makes progress while both credit waiters hold no provider permit.
    assert!(wrapped.head(&key("f04/head")).await.is_ok());
    assert_eq!(store.entry(CallMethod::Head), 1);
    assert_eq!(store.entry(CallMethod::Get), 1);
    assert_eq!(owner.available_provider_calls(), 1);

    // Cancelling the first future leaves the exact third waiter.
    drop(first);
    assert_eq!(owner.snapshot().predispatch_calls, 1);
    assert_eq!(owner.operation(id).unwrap().calls_waiting, 1);
    assert_eq!(owner.available_get_credit(), 0);
    assert_eq!(owner.available_provider_calls(), 1);
    assert!(!owner.snapshot().cleanup_pending);
    third_observer.assert_key_entry_not_observed(&mut third_watch, "f04 after first cancellation");

    advance_to_due(due, "f04 third GET due").await;
    let third_result = poll_ready(third.as_mut(), "f04 third GET due");
    assert!(third_result.is_ok());
    third_observer.assert_key_entry_observed_at_or_after(
        &mut third_watch,
        2,
        due,
        "f04 third GET entry",
    );
    assert_eq!(store.entry(CallMethod::Get), 2);
    assert_eq!(store.get_bytes(), 3 * MIB);
    assert_eq!(owner.available_get_credit(), 0);
    assert_eq!(owner.available_provider_calls(), 1);
    assert_eq!(owner.snapshot().predispatch_calls, 0);
    owner.retire(id).unwrap();
    assert_eq!(log.cleanups.load(Ordering::SeqCst), 1);
}

// ---------------------------------------------------------------------------
// F3 (review-3:F3): quarantine is derived from every retained unresolved record,
// so resolving one failure can never reopen admission while another remains.
// ---------------------------------------------------------------------------

#[tokio::test]
async fn f03a_two_cleanup_failures_stay_quarantined_until_each_is_verified() {
    for release_later_first in [true, false] {
        let world = world();
        let owner = world.owner();
        let first_log = Arc::new(TaskLog::default());
        admitted(&owner, world.reader);
        let first = run_immediate(&owner, &first_log, OpenOutcome::Opened).await;
        let second_log = Arc::new(TaskLog::default());
        admitted(&owner, world.reader_b);
        let second = run_immediate(&owner, &second_log, OpenOutcome::Opened).await;

        first_log.fail_cleanup.store(true, Ordering::SeqCst);
        second_log.fail_cleanup.store(true, Ordering::SeqCst);
        assert_eq!(
            owner.retire(first).unwrap_err(),
            LocalError::CleanupPending(first)
        );
        assert_eq!(
            owner.retire(second).unwrap_err(),
            LocalError::CleanupPending(second)
        );
        // Both failures are retained; the first record in stable order names the
        // quarantine regardless of release order.
        assert_eq!(
            owner.admit_operation(world.reader_c).unwrap_err(),
            LocalError::CleanupPending(first)
        );
        assert_eq!(owner.snapshot().held.memory_mib(), 2048);

        // Resolve one verified cleanup; the other exact record must still block
        // new admission and keep its own charge.
        if release_later_first {
            second_log.fail_cleanup.store(false, Ordering::SeqCst);
            owner.retry_cleanup(second).unwrap();
            assert!(owner.operation(second).is_none());
            assert_eq!(owner.snapshot().held.memory_mib(), 1024);
            assert_eq!(
                owner.admit_operation(world.reader_c).unwrap_err(),
                LocalError::CleanupPending(first),
                "resolving the later failure must not reopen admission"
            );
            let dispatch_log = Arc::new(TaskLog::default());
            assert_eq!(
                owner
                    .dispatch_next(immediate_work(&dispatch_log, OpenOutcome::Opened))
                    .unwrap_err(),
                LocalError::CleanupPending(first),
                "the remaining exact failure still blocks dispatch"
            );
            assert_eq!(dispatch_log.started.load(Ordering::SeqCst), 0);
            assert_eq!(owner.operation(first).unwrap().phase, Phase::Retiring);
            assert_eq!(first_log.cleanups.load(Ordering::SeqCst), 1);
            assert_eq!(second_log.cleanups.load(Ordering::SeqCst), 2);

            first_log.fail_cleanup.store(false, Ordering::SeqCst);
            owner.retry_cleanup(first).unwrap();
        } else {
            first_log.fail_cleanup.store(false, Ordering::SeqCst);
            owner.retry_cleanup(first).unwrap();
            assert!(owner.operation(first).is_none());
            assert_eq!(owner.snapshot().held.memory_mib(), 1024);
            assert_eq!(
                owner.admit_operation(world.reader_c).unwrap_err(),
                LocalError::CleanupPending(second),
                "resolving the earlier failure must not reopen admission"
            );
            let dispatch_log = Arc::new(TaskLog::default());
            assert_eq!(
                owner
                    .dispatch_next(immediate_work(&dispatch_log, OpenOutcome::Opened))
                    .unwrap_err(),
                LocalError::CleanupPending(second),
                "the remaining exact failure still blocks dispatch"
            );
            assert_eq!(dispatch_log.started.load(Ordering::SeqCst), 0);
            assert_eq!(owner.operation(second).unwrap().phase, Phase::Retiring);
            assert_eq!(second_log.cleanups.load(Ordering::SeqCst), 1);
            assert_eq!(first_log.cleanups.load(Ordering::SeqCst), 2);

            second_log.fail_cleanup.store(false, Ordering::SeqCst);
            owner.retry_cleanup(second).unwrap();
        }

        // Only after both verified cleanups does admission accept new work.
        assert_idle(&owner);
        assert!(!owner.snapshot().cleanup_pending);
        let fresh = admitted(&owner, world.reader_c);
        assert_eq!(
            fresh.generation(),
            second.generation() + 1,
            "the new generation is monotone"
        );
        let fresh_log = Arc::new(TaskLog::default());
        let fresh_id = run_immediate(&owner, &fresh_log, OpenOutcome::Opened).await;
        assert_eq!(fresh_id, fresh);
        owner.retire(fresh).unwrap();
        assert_eq!(fresh_log.cleanups.load(Ordering::SeqCst), 1);
    }
}

#[tokio::test]
async fn f03b_uncertain_call_and_cleanup_failure_quarantine_in_either_order() {
    for uncertain_first in [true, false] {
        let world = world_with(profile_both(4, 2, 2), share(128, 1, 32), policy_min(), 4);
        let owner = world.owner();
        // One record whose dispatched call is dropped (uncertain) and one whose
        // cleanup returns a failure.
        admitted(&owner, world.reader);
        let uncertain_log = Arc::new(TaskLog::default());
        let uncertain = run_immediate(&owner, &uncertain_log, OpenOutcome::Opened).await;
        admitted(&owner, world.reader_b);
        let failing_log = Arc::new(TaskLog::default());
        let failing = run_immediate(&owner, &failing_log, OpenOutcome::Opened).await;

        let scope = owner.store_scope(uncertain).unwrap();
        let inner = RecordingStore::parked(ObjectStoreCapabilities::IMMUTABLE_BASELINE);
        let wrapped = Arc::new(scope.wrap(Arc::clone(&inner)));
        let call = tokio::spawn({
            let wrapped = Arc::clone(&wrapped);
            async move { wrapped.head(&key("f3b/dropped")).await }
        });
        inner
            .wait_until(|store| store.entry(CallMethod::Head) == 1)
            .await;
        assert_eq!(owner.available_provider_calls(), 0);

        failing_log.fail_cleanup.store(true, Ordering::SeqCst);
        if uncertain_first {
            call.abort();
            let _ = call.await;
            wait_operation_uncertain(&owner, uncertain).await;
            assert_eq!(
                owner.retire(uncertain).unwrap_err(),
                LocalError::CleanupPending(uncertain)
            );
            assert_eq!(
                owner.retire(failing).unwrap_err(),
                LocalError::CleanupPending(failing)
            );
            // The uncertain record is first in stable order.
            assert_eq!(
                owner.admit_operation(world.reader_c).unwrap_err(),
                LocalError::CleanupPending(uncertain)
            );
        } else {
            assert_eq!(
                owner.retire(failing).unwrap_err(),
                LocalError::CleanupPending(failing)
            );
            call.abort();
            let _ = call.await;
            wait_operation_uncertain(&owner, uncertain).await;
            assert_eq!(
                owner.retire(uncertain).unwrap_err(),
                LocalError::CleanupPending(uncertain)
            );
            assert_eq!(
                owner.admit_operation(world.reader_c).unwrap_err(),
                LocalError::CleanupPending(uncertain),
                "quarantine names the first retained failure in record order"
            );
        }

        // Resolving the retryable failure leaves the uncertain record and its
        // forgotten permit retained, so admission stays closed.
        failing_log.fail_cleanup.store(false, Ordering::SeqCst);
        owner.retry_cleanup(failing).unwrap();
        assert!(owner.operation(failing).is_none());
        let quarantined = owner.snapshot();
        assert!(quarantined.cleanup_pending);
        assert_eq!(quarantined.held.memory_mib(), 1024);
        assert_eq!(
            owner.admit_operation(world.reader_c).unwrap_err(),
            LocalError::CleanupPending(uncertain)
        );
        assert_eq!(
            owner.pin(uncertain).unwrap_err(),
            LocalError::Cancelled(uncertain)
        );
        assert_eq!(
            owner.retry_cleanup(uncertain).unwrap_err(),
            LocalError::CleanupPending(uncertain)
        );
        assert_eq!(
            owner.available_provider_calls(),
            0,
            "the uncertain call's permit is never donated"
        );
        assert_eq!(uncertain_log.cleanups.load(Ordering::SeqCst), 0);
        assert_eq!(failing_log.cleanups.load(Ordering::SeqCst), 2);
    }
}

// ---------------------------------------------------------------------------
// F1 (review F1): withheld settlement/release/record waits fail with state.
// ---------------------------------------------------------------------------

#[tokio::test]
async fn n07_withheld_local_waits_fail_bounded_with_last_state() {
    let world = world();
    let owner = world.owner();
    admitted(&owner, world.reader);
    let log = Arc::new(TaskLog::default());
    let parked = parked_work(&log, OpenOutcome::Opened);
    let (id, release, _) = parked.start(&owner).await;
    let pin = owner.pin(id).unwrap();

    let error = super::test_wait::wait_settled(&owner, id, Duration::from_millis(50))
        .await
        .unwrap_err();
    assert!(
        error.contains("wait_settled")
            && error.contains("expected=settled")
            && error.contains("last_record=Some")
            && error.contains("settled: false")
            && error.contains("last_owner_snapshot"),
        "{error}"
    );
    assert!(!owner.operation(id).unwrap().settled);
    assert_eq!(log.cleanups.load(Ordering::SeqCst), 0);
    assert_eq!(owner.snapshot().records, 1);

    let error = super::test_wait::wait_records(&owner, 0, Duration::from_millis(50))
        .await
        .unwrap_err();
    assert!(
        error.contains("wait_records")
            && error.contains("expected=0")
            && error.contains("records: 1")
            && error.contains("last_owner_snapshot"),
        "{error}"
    );
    assert_eq!(owner.snapshot().records, 1);
    super::test_wait::wait_records(&owner, 1, Duration::from_millis(50))
        .await
        .expect("matching record count settles immediately");

    let error = super::test_wait::wait_uncertain(&owner, id, Duration::from_millis(50))
        .await
        .unwrap_err();
    assert!(
        error.contains("wait_operation_uncertain")
            && error.contains("expected=uncertain")
            && error.contains("last_record=Some")
            && error.contains("uncertain: false")
            && error.contains("last_owner_snapshot"),
        "{error}"
    );
    assert!(!owner.operation(id).unwrap().uncertain);

    owner.cancel(id).unwrap();
    release.send(()).unwrap();
    super::test_wait::wait_settled(&owner, id, Duration::from_millis(500))
        .await
        .expect("released task settles");
    assert!(owner.operation(id).unwrap().pins >= 1);

    let error = super::test_wait::wait_released(&owner, id, Duration::from_millis(50))
        .await
        .unwrap_err();
    assert!(
        error.contains("wait_released")
            && error.contains("expected=released")
            && error.contains("last_record=Some")
            && error.contains("pins: 1")
            && error.contains("last_owner_snapshot"),
        "{error}"
    );
    assert!(owner.operation(id).is_some());
    assert_eq!(log.cleanups.load(Ordering::SeqCst), 0);

    drop(pin);
    super::test_wait::wait_released(&owner, id, Duration::from_millis(500))
        .await
        .expect("actual pin release releases record");
    assert!(owner.operation(id).is_none());
    assert_eq!(log.cleanups.load(Ordering::SeqCst), 1);

    let store = RecordingStore::new(ObjectStoreCapabilities::IMMUTABLE_BASELINE);
    let mut never = |store: &RecordingStore| store.entered() == 1;
    let error = store
        .try_wait_until(Duration::from_millis(50), &mut never)
        .await
        .unwrap_err();
    assert!(
        error.contains("RecordingStore::wait_until")
            && error.contains("operation=store_condition")
            && error.contains("entered=0")
            && error.contains("active=0")
            && error.contains("put_entries=0"),
        "{error}"
    );
    let mut reached = |store: &RecordingStore| store.entered() == 0;
    store
        .try_wait_until(Duration::from_millis(50), &mut reached)
        .await
        .expect("positive store condition observes current state");
}

#[tokio::test(start_paused = true)]
async fn n04_boundary_oracle_rejects_early_cancellation_and_accepts_due() {
    // Early cancellation at due - 500 us through the watched owner retirement
    // path is rejected using the recorded source timestamp.
    let world = world_with(profile_both(4, 2, 2), share(1, 8, 32), policy_min(), 4);
    let owner = Arc::new(world.owner());
    admitted(&owner, world.reader);
    let log = Arc::new(TaskLog::default());
    let id = run_immediate(&owner, &log, OpenOutcome::Opened).await;
    let scope = owner.store_scope(id).unwrap();
    let store = RecordingStore::new(ObjectStoreCapabilities::IMMUTABLE_BASELINE);
    let wrapped = Arc::new(scope.wrap(Arc::clone(&store)));
    let waiting_key = key("n04/early-cancel");
    let mut waiting = Box::pin({
        let wrapped = Arc::clone(&wrapped);
        let waiting_key = waiting_key.clone();
        async move { wrapped.get(&waiting_key, None, &limits(MIB)).await }
    });
    poll_pending(
        waiting.as_mut(),
        "n04 early cancellation GET waits for credit",
    );
    assert_eq!(owner.snapshot().predispatch_calls, 1);
    assert_eq!(owner.operation(id).unwrap().calls_waiting, 1);
    assert_eq!(store.entry(CallMethod::Get), 0);
    let watch = owner.watch_lifecycle(id).unwrap();
    let due = Instant::now() + Duration::from_secs(1);
    let cancel_at = due - Duration::from_micros(500);
    let cancellation = scope.cancellation();
    let inject_owner = Arc::clone(&owner);
    let injector = tokio::spawn(async move {
        while Instant::now() < cancel_at {
            tokio::task::yield_now().await;
        }
        inject_owner
            .cancel(id)
            .expect("early cancellation traverses owner retirement");
    });
    let result = assert_not_cancelled_before_due_with(
        &owner,
        id,
        &cancellation,
        &watch,
        due,
        "n04 early cancellation control",
        || {
            poll_pending(waiting.as_mut(), "n04 early cancellation pre-due");
        },
        || {
            format!(
                "cancelled={} owner_snapshot={:?} operation={:?} store={{ {} }} available_credit={} available_permits={} cleanups={}",
                cancellation.is_cancelled(),
                owner.snapshot(),
                owner.operation(id),
                store.diagnostic_state(),
                owner.available_get_credit(),
                owner.available_provider_calls(),
                log.cleanups.load(Ordering::SeqCst),
            )
        },
        super::test_wait::LOCAL_WAIT_BOUND,
    )
    .await;
    injector.await.expect("early cancellation injector joins");
    let error = result.expect_err("early cancellation at due - 500 us must be rejected");
    assert_eq!(error.transition, "operation cancellation");
    assert_eq!(error.stage, "n04 early cancellation control");
    assert_eq!(error.observed_at, cancel_at);
    assert_eq!(watch.cancelled_at(), Some(cancel_at));
    assert_eq!(error.due, due);
    assert!(
        error
            .to_string()
            .contains("operation cancellation before virtual due instant"),
        "{error}"
    );
    // The cancellation itself does not dispatch or release the waiting call's
    // retained charge and cleanup until that call actually settles.
    let retiring = owner.operation(id).unwrap();
    assert_eq!(retiring.phase, Phase::Retiring);
    assert_eq!(retiring.outcome, Some(OperationOutcome::Cancelled));
    assert_eq!(retiring.calls_waiting, 1);
    assert_eq!(store.entry(CallMethod::Get), 0);
    assert_eq!(store.entered(), 0);
    assert_eq!(store.get_bytes(), 0);
    assert_eq!(log.cleanups.load(Ordering::SeqCst), 0);
    assert_eq!(owner.snapshot().held.memory_mib(), 1024);
    assert!(matches!(
        poll_ready(waiting.as_mut(), "n04 early-cancelled GET"),
        Err(ObjectStoreError::Cancelled)
    ));
    assert_eq!(store.entry(CallMethod::Get), 0);
    assert_eq!(store.entered(), 0);
    assert_eq!(store.get_bytes(), 0);
    assert!(owner.operation(id).is_none());
    assert_eq!(owner.snapshot().released, 1);
    assert_eq!(owner.snapshot().held.memory_mib(), 0);
    assert_eq!(log.cleanups.load(Ordering::SeqCst), 1);

    // Due-time positive control: cancellation at the boundary is permitted.
    let world = world_with(profile_both(4, 2, 2), share(1, 8, 32), policy_min(), 4);
    let owner = Arc::new(world.owner());
    admitted(&owner, world.reader);
    let log = Arc::new(TaskLog::default());
    let id = run_immediate(&owner, &log, OpenOutcome::Opened).await;
    let scope = owner.store_scope(id).unwrap();
    let store = RecordingStore::new(ObjectStoreCapabilities::IMMUTABLE_BASELINE);
    let wrapped = Arc::new(scope.wrap(Arc::clone(&store)));
    let waiting_key = key("n04/due-cancel");
    let mut waiting = Box::pin({
        let wrapped = Arc::clone(&wrapped);
        let waiting_key = waiting_key.clone();
        async move { wrapped.get(&waiting_key, None, &limits(MIB)).await }
    });
    poll_pending(
        waiting.as_mut(),
        "n04 due cancellation GET waits for credit",
    );
    let watch = owner.watch_lifecycle(id).unwrap();
    let due = Instant::now() + Duration::from_secs(1);
    let cancellation = scope.cancellation();
    let inject_owner = Arc::clone(&owner);
    let injector = tokio::spawn(async move {
        while Instant::now() < due {
            tokio::task::yield_now().await;
        }
        inject_owner
            .cancel(id)
            .expect("due cancellation traverses owner retirement");
    });
    assert_not_cancelled_before_due(
        &owner,
        id,
        &cancellation,
        &watch,
        due,
        "n04 due cancellation positive control",
        || {
            poll_pending(waiting.as_mut(), "n04 due cancellation pre-due");
            assert_eq!(store.entry(CallMethod::Get), 0);
        },
        || {
            format!(
                "cancelled={} owner_snapshot={:?} operation={:?} store={{ {} }} cleanups={}",
                cancellation.is_cancelled(),
                owner.snapshot(),
                owner.operation(id),
                store.diagnostic_state(),
                log.cleanups.load(Ordering::SeqCst),
            )
        },
    )
    .await;
    injector.await.expect("due cancellation injector joins");
    assert!(cancellation.is_cancelled());
    assert_eq!(watch.cancelled_at(), Some(due));
    assert_eq!(owner.operation(id).unwrap().calls_waiting, 1);
    assert_eq!(log.cleanups.load(Ordering::SeqCst), 0);
    assert_eq!(owner.snapshot().held.memory_mib(), 1024);
    assert!(matches!(
        poll_ready(waiting.as_mut(), "n04 due-cancelled GET"),
        Err(ObjectStoreError::Cancelled)
    ));
    assert_eq!(store.entry(CallMethod::Get), 0);
    assert_eq!(store.entered(), 0);
    assert!(owner.operation(id).is_none());
    assert_eq!(owner.snapshot().released, 1);
    assert_eq!(owner.snapshot().held.memory_mib(), 0);
    assert_eq!(log.cleanups.load(Ordering::SeqCst), 1);

    // Full-interval negative control: an owner transition at due - 250 us
    // occurs after the due - 500 us checkpoint while the watcher notification
    // is buffered until due. The recorded source timestamp still rejects it
    // when the helper finally observes the notification at due.
    let world = world_with(profile_both(4, 2, 2), share(1, 8, 32), policy_min(), 4);
    let owner = Arc::new(world.owner());
    admitted(&owner, world.reader);
    let log = Arc::new(TaskLog::default());
    let id = run_immediate(&owner, &log, OpenOutcome::Opened).await;
    let scope = owner.store_scope(id).unwrap();
    let store = RecordingStore::new(ObjectStoreCapabilities::IMMUTABLE_BASELINE);
    let wrapped = Arc::new(scope.wrap(Arc::clone(&store)));
    let waiting_key = key("n04/delayed-cancel");
    let mut waiting = Box::pin({
        let wrapped = Arc::clone(&wrapped);
        let waiting_key = waiting_key.clone();
        async move { wrapped.get(&waiting_key, None, &limits(MIB)).await }
    });
    poll_pending(
        waiting.as_mut(),
        "n04 delayed cancellation GET waits for credit",
    );
    let watch = owner.watch_lifecycle(id).unwrap();
    watch.hold_notifications();
    let due = Instant::now() + Duration::from_secs(1);
    let checkpoints_due = due - Duration::from_micros(500);
    let cancel_at = due - Duration::from_micros(250);
    let cancellation = scope.cancellation();
    tokio::time::advance(checkpoints_due - Instant::now()).await;
    assert_eq!(Instant::now(), checkpoints_due);
    assert!(!cancellation.is_cancelled());
    tokio::time::advance(cancel_at - Instant::now()).await;
    assert_eq!(Instant::now(), cancel_at);
    owner
        .cancel(id)
        .expect("delayed early cancellation traverses owner retirement");
    assert_eq!(watch.cancelled_at(), Some(cancel_at));
    tokio::time::advance(due - Instant::now()).await;
    assert_eq!(Instant::now(), due);
    watch.release_notifications();
    assert!(
        Instant::now() >= due,
        "delayed notification is finally observed only at due"
    );
    let error = check_cancellation_witness(
        &owner,
        id,
        &cancellation,
        &watch,
        due,
        "n04 delayed early cancellation control",
        &|| {
            format!(
                "cancelled={} owner_snapshot={:?} operation={:?} store={{ {} }} cleanups={}",
                cancellation.is_cancelled(),
                owner.snapshot(),
                owner.operation(id),
                store.diagnostic_state(),
                log.cleanups.load(Ordering::SeqCst),
            )
        },
    )
    .expect_err("delayed early cancellation at due - 250 us must be rejected");
    assert_eq!(error.transition, "operation cancellation");
    assert_eq!(error.stage, "n04 delayed early cancellation control");
    assert_eq!(error.observed_at, cancel_at);
    assert_eq!(error.due, due);
    assert!(
        error
            .to_string()
            .contains("operation cancellation before virtual due instant"),
        "{error}"
    );
    assert_eq!(owner.operation(id).unwrap().calls_waiting, 1);
    assert_eq!(store.entry(CallMethod::Get), 0);
    assert_eq!(store.entered(), 0);
    assert_eq!(log.cleanups.load(Ordering::SeqCst), 0);
    assert_eq!(owner.snapshot().held.memory_mib(), 1024);
    assert!(matches!(
        poll_ready(waiting.as_mut(), "n04 delayed-cancelled GET"),
        Err(ObjectStoreError::Cancelled)
    ));
    assert_eq!(store.entry(CallMethod::Get), 0);
    assert_eq!(store.entered(), 0);
    assert!(owner.operation(id).is_none());
    assert_eq!(owner.snapshot().released, 1);
    assert_eq!(log.cleanups.load(Ordering::SeqCst), 1);
}

#[tokio::test(start_paused = true)]
async fn n10_boundary_oracle_rejects_early_release_and_ignores_unrelated() {
    // Early exact-release inside the final millisecond while the watcher is
    // active is rejected after the target's wait is armed.
    let world = self::world();
    let owner = Arc::new(world.owner());
    admitted(&owner, world.reader);
    let target_log = Arc::new(TaskLog::default());
    let target = run_immediate(&owner, &target_log, OpenOutcome::Opened).await;
    let target_pin = owner.pin(target).unwrap();
    let target_watch = owner.watch_lifecycle(target).unwrap();
    owner.cancel(target).unwrap();
    assert_eq!(owner.operation(target).unwrap().phase, Phase::Retiring);
    assert_eq!(owner.operation(target).unwrap().pins, 1);
    assert_eq!(owner.snapshot().held.memory_mib(), 1024);
    assert_eq!(target_log.cleanups.load(Ordering::SeqCst), 0);
    let due = Instant::now() + Duration::from_secs(1);
    let release_at = due - Duration::from_micros(500);
    let inject_owner = Arc::clone(&owner);
    let injector = tokio::spawn(async move {
        while Instant::now() < release_at {
            tokio::task::yield_now().await;
        }
        drop(target_pin);
        assert!(inject_owner.operation(target).is_none());
    });
    let result = assert_no_release_before_due_with(
        &owner,
        target,
        &target_watch,
        due,
        "n10 early release control",
        || {
            assert_eq!(owner.operation(target).unwrap().phase, Phase::Retiring);
            assert_eq!(owner.operation(target).unwrap().pins, 1);
        },
        super::test_wait::LOCAL_WAIT_BOUND,
    )
    .await;
    injector.await.expect("early release injector joins");
    let error = result.expect_err("early exact release at due - 500 us must be rejected");
    assert_eq!(error.transition, "operation release");
    assert_eq!(error.stage, "n10 early release control");
    assert_eq!(error.observed_at, release_at);
    assert_eq!(target_watch.released_at(), Some(release_at));
    assert_eq!(error.due, due);
    assert!(
        error
            .to_string()
            .contains("operation release before virtual due instant"),
        "{error}"
    );
    assert!(owner.operation(target).is_none());
    assert_eq!(target_log.cleanups.load(Ordering::SeqCst), 1);
    assert_eq!(owner.snapshot().released, 1);

    // An unrelated operation release notification before due is ignored while
    // the exact target record remains retained; the target releases only after
    // its actual pin drop.
    let world = self::world();
    let owner = Arc::new(world.owner());
    admitted(&owner, world.reader);
    let target_log = Arc::new(TaskLog::default());
    let target = run_immediate(&owner, &target_log, OpenOutcome::Opened).await;
    let target_pin = owner.pin(target).unwrap();
    let target_watch = owner.watch_lifecycle(target).unwrap();
    owner.cancel(target).unwrap();
    admitted(&owner, world.reader_b);
    let other_log = Arc::new(TaskLog::default());
    let other = run_immediate(&owner, &other_log, OpenOutcome::Opened).await;
    let due = Instant::now() + Duration::from_secs(1);
    let other_release_at = due - Duration::from_micros(500);
    let inject_owner = Arc::clone(&owner);
    let injector = tokio::spawn(async move {
        while Instant::now() < other_release_at {
            tokio::task::yield_now().await;
        }
        inject_owner.cancel(other).unwrap();
        assert!(inject_owner.operation(other).is_none());
    });
    assert_no_release_before_due(
        &owner,
        target,
        &target_watch,
        due,
        "n10 unrelated release ignored",
        || {
            let record = owner
                .operation(target)
                .expect("retained pin keeps the exact target record");
            assert_eq!(record.phase, Phase::Retiring);
            assert_eq!(record.pins, 1);
            assert!(record.charged());
            assert!(owner.snapshot().held.memory_mib() >= 1024);
            assert_eq!(target_log.cleanups.load(Ordering::SeqCst), 0);
        },
    )
    .await;
    injector.await.expect("unrelated release injector joins");
    assert!(owner.operation(other).is_none());
    assert_eq!(other_log.cleanups.load(Ordering::SeqCst), 1);
    assert!(target_watch.released_at().is_none());
    assert_eq!(owner.operation(target).unwrap().phase, Phase::Retiring);
    assert_eq!(owner.operation(target).unwrap().pins, 1);
    assert_eq!(target_log.cleanups.load(Ordering::SeqCst), 0);
    drop(target_pin);
    assert!(owner.operation(target).is_none());
    assert_eq!(target_log.cleanups.load(Ordering::SeqCst), 1);

    // Due-time positive control: release at the exact due instant is allowed.
    let world = self::world();
    let owner = Arc::new(world.owner());
    admitted(&owner, world.reader);
    let target_log = Arc::new(TaskLog::default());
    let target = run_immediate(&owner, &target_log, OpenOutcome::Opened).await;
    let target_pin = owner.pin(target).unwrap();
    let target_watch = owner.watch_lifecycle(target).unwrap();
    owner.cancel(target).unwrap();
    let due = Instant::now() + Duration::from_secs(1);
    let inject_owner = Arc::clone(&owner);
    let injector = tokio::spawn(async move {
        while Instant::now() < due {
            tokio::task::yield_now().await;
        }
        drop(target_pin);
        assert!(inject_owner.operation(target).is_none());
    });
    assert_no_release_before_due(
        &owner,
        target,
        &target_watch,
        due,
        "n10 due release positive control",
        || {
            assert_eq!(owner.operation(target).unwrap().phase, Phase::Retiring);
            assert_eq!(owner.operation(target).unwrap().pins, 1);
        },
    )
    .await;
    injector.await.expect("due release injector joins");
    assert!(owner.operation(target).is_none());
    assert_eq!(target_watch.released_at(), Some(due));
    assert_eq!(target_log.cleanups.load(Ordering::SeqCst), 1);

    // Full-interval negative control: exact release at due - 250 us occurs
    // after the due - 500 us checkpoint while the watcher notification is
    // buffered until due. The recorded source removal timestamp still rejects
    // it when finally observed at due.
    let world = self::world();
    let owner = Arc::new(world.owner());
    admitted(&owner, world.reader);
    let target_log = Arc::new(TaskLog::default());
    let target = run_immediate(&owner, &target_log, OpenOutcome::Opened).await;
    let target_pin = owner.pin(target).unwrap();
    let target_watch = owner.watch_lifecycle(target).unwrap();
    target_watch.hold_notifications();
    owner.cancel(target).unwrap();
    let due = Instant::now() + Duration::from_secs(1);
    let checkpoints_due = due - Duration::from_micros(500);
    let release_at = due - Duration::from_micros(250);
    tokio::time::advance(checkpoints_due - Instant::now()).await;
    assert_eq!(Instant::now(), checkpoints_due);
    assert_eq!(owner.operation(target).unwrap().pins, 1);
    tokio::time::advance(release_at - Instant::now()).await;
    assert_eq!(Instant::now(), release_at);
    drop(target_pin);
    assert!(owner.operation(target).is_none());
    assert_eq!(target_watch.released_at(), Some(release_at));
    tokio::time::advance(due - Instant::now()).await;
    assert_eq!(Instant::now(), due);
    target_watch.release_notifications();
    assert!(
        Instant::now() >= due,
        "delayed release notification is finally observed only at due"
    );
    let error = check_release_witness(
        &owner,
        target,
        &target_watch,
        due,
        "n10 delayed early release control",
    )
    .expect_err("delayed early release at due - 250 us must be rejected");
    assert_eq!(error.transition, "operation release");
    assert_eq!(error.stage, "n10 delayed early release control");
    assert_eq!(error.observed_at, release_at);
    assert_eq!(error.due, due);
    assert!(
        error
            .to_string()
            .contains("operation release before virtual due instant"),
        "{error}"
    );
    assert!(owner.operation(target).is_none());
    assert_eq!(target_log.cleanups.load(Ordering::SeqCst), 1);
    assert_eq!(owner.snapshot().released, 1);
}

#[tokio::test(start_paused = true)]
async fn n04_lifecycle_watch_rejects_absent_transitioned_and_preserves_first_timestamp() {
    let world = world();
    let owner = world.owner();
    let queued = admitted(&owner, world.reader);
    match owner.watch_lifecycle(queued) {
        Err(LocalError::Stale(id)) if id == queued => {}
        Err(error) => panic!("queued registration must be refused as stale: {error:?}"),
        Ok(_) => panic!("queued registration must not arm a released-reservation witness"),
    }
    owner.cancel(queued).unwrap();
    assert!(owner.operation(queued).is_none());
    assert_eq!(
        owner.snapshot().released,
        0,
        "queued discard is not retained-record release"
    );

    admitted(&owner, world.reader);
    let log = Arc::new(TaskLog::default());
    let id = run_immediate(&owner, &log, OpenOutcome::Opened).await;
    let pin = owner.pin(id).unwrap();
    let watch = owner.watch_lifecycle(id).unwrap();
    match owner.watch_lifecycle(id) {
        Err(LocalError::InvalidConfiguration) => {}
        Err(error) => panic!("duplicate registration must be refused: {error:?}"),
        Ok(_) => panic!("duplicate registration must not replace the armed witness"),
    }
    owner.cancel(id).unwrap();
    let first_cancellation = Instant::now();
    assert_eq!(watch.cancelled_at(), Some(first_cancellation));
    tokio::time::advance(Duration::from_secs(5)).await;
    owner.cancel(id).unwrap();
    assert_eq!(
        watch.cancelled_at(),
        Some(first_cancellation),
        "later retirement cannot overwrite the first cancellation instant"
    );
    assert_eq!(owner.operation(id).unwrap().pins, 1);
    assert_eq!(log.cleanups.load(Ordering::SeqCst), 0);
    let release_before = Instant::now();
    drop(pin);
    assert!(owner.operation(id).is_none());
    assert_eq!(log.cleanups.load(Ordering::SeqCst), 1);
    assert_eq!(watch.released_at(), Some(release_before));
    match owner.watch_lifecycle(id) {
        Err(LocalError::UnknownOperation) => {}
        Err(error) => panic!("registration for released target must fail: {error:?}"),
        Ok(_) => panic!("absent target must not arm a witness"),
    }
}

#[tokio::test]
async fn n07_wait_records_deadline_race_observes_released_target() {
    let world = world();
    let owner = world.owner();
    admitted(&owner, world.reader);
    let log = Arc::new(TaskLog::default());
    let parked = parked_work(&log, OpenOutcome::Opened);
    let (id, release, log) = parked.start(&owner).await;
    assert_eq!(owner.snapshot().records, 1);
    let mut wait = Box::pin(super::test_wait::wait_records(
        &owner,
        0,
        Duration::from_millis(20),
    ));
    poll_pending(
        wait.as_mut(),
        "wait_records starts pending on retained record",
    );
    std::thread::sleep(Duration::from_millis(50));
    owner.settle_for_test(id, OpenOutcome::Failed);
    assert_eq!(owner.snapshot().records, 0);
    assert_eq!(log.cleanups.load(Ordering::SeqCst), 1);
    let result = poll_ready(wait.as_mut(), "wait_records resamples at deadline");
    assert!(
        result.is_ok(),
        "the deadline branch must observe the target reached before it: {result:?}"
    );
    release.send(()).expect("release settled parked body");
}

#[tokio::test]
async fn n07_withheld_poll_until_reports_stage_operation_and_last_state() {
    let world = world_with(profile_both(4, 2, 2), share(1, 8, 32), policy_min(), 4);
    let owner = world.owner();
    admitted(&owner, world.reader);
    let log = Arc::new(TaskLog::default());
    let id = run_immediate(&owner, &log, OpenOutcome::Opened).await;
    let scope = owner.store_scope(id).unwrap();
    let store = RecordingStore::new(ObjectStoreCapabilities::IMMUTABLE_BASELINE);
    let wrapped = Arc::new(scope.wrap(Arc::clone(&store)));
    let waiting_key = key("n07/withheld-poll");
    let mut waiting = Box::pin({
        let wrapped = Arc::clone(&wrapped);
        let waiting_key = waiting_key.clone();
        async move { wrapped.get(&waiting_key, None, &limits(MIB)).await }
    });
    poll_pending(waiting.as_mut(), "n07 withheld poll GET waits for credit");
    assert_eq!(owner.snapshot().predispatch_calls, 1);
    assert_eq!(owner.operation(id).unwrap().calls_waiting, 1);
    assert_eq!(store.entered(), 0);

    let error = try_poll_until(
        "n07 withheld predicate",
        Some(id),
        Duration::from_millis(50),
        || owner.snapshot().predispatch_calls == 0,
        || {
            format!(
                "expected=predispatch_calls==0 owner_snapshot={:?} operation={:?} store={{ {} }} available_credit={} available_permits={} cleanups={}",
                owner.snapshot(),
                owner.operation(id),
                store.diagnostic_state(),
                owner.available_get_credit(),
                owner.available_provider_calls(),
                log.cleanups.load(Ordering::SeqCst),
            )
        },
    )
    .await
    .expect_err("withheld predicate must time out with last state");
    assert!(
        error.contains("poll_until timed out")
            && error.contains("stage=n07 withheld predicate")
            && error.contains("expected=predicate")
            && error.contains("owner_snapshot=")
            && error.contains("operation=Some")
            && error.contains("store={ entered=0")
            && error.contains("available_credit=")
            && error.contains("available_permits=")
            && error.contains("cleanups=0"),
        "{error}"
    );
    assert_eq!(store.entered(), 0);
    assert_eq!(store.entry(CallMethod::Get), 0);
    assert_eq!(store.get_bytes(), 0);
    assert_eq!(log.cleanups.load(Ordering::SeqCst), 0);
    assert_eq!(owner.snapshot().predispatch_calls, 1);
    assert_eq!(owner.operation(id).unwrap().calls_waiting, 1);
    assert_eq!(owner.snapshot().held.memory_mib(), 1024);

    // Positive control observes the established waiting state.
    try_poll_until(
        "n07 withheld predicate positive",
        Some(id),
        Duration::from_millis(50),
        || owner.snapshot().predispatch_calls == 1,
        || "expected=predispatch_calls==1".to_owned(),
    )
    .await
    .expect("matching predicate settles immediately");

    drop(waiting);
    assert_eq!(owner.snapshot().predispatch_calls, 0);
    assert_eq!(owner.operation(id).unwrap().calls_waiting, 0);
    assert_eq!(store.entered(), 0, "no provider entry from abandoned wait");
    assert_eq!(log.cleanups.load(Ordering::SeqCst), 0);
}
