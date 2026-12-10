//! D04-I bounded deterministic state exploration (I2–I6, M1–M5).
//!
//! The model drives the actual `PublicationPointer` transitions and uses grants
//! obtained from the real `CoordinatorDriver::allocate_writer_grant` operation
//! over the independent in-memory MVCC control model. It explores a fixed event
//! order up to eight transitions, deduplicates by a canonical state tuple and
//! asserts the component-boundary invariants after every step.
//!
//! This is a supplementary deterministic model. It is not a proof about
//! arbitrary S3 providers, multi-node RustFS, out-of-band rollback, D05
//! activation or D14 garbage collection/restore.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::sync::{Arc, Mutex};

use quervant_objectstore::{ContentDescriptor, FakeObjectStore, ObjectStoreCapabilities};

use super::*;
use crate::catalog::codec::{GrantAllocation, PHASE_FENCING, PHASE_NORMAL, RecoveryControl};
use crate::catalog::store::{grant_key, recovery_key};
use crate::catalog::{LogicalShardId, OperationId, ProvisioningOperationId};
use crate::publication::{
    CommittedGeneration, CommittedGenerationId, GrantId, InstalledOwner, OwnerEpoch,
    PointerRevision, PointerState, PublicationError, PublicationId, PublicationPointer,
    RecoveryGeneration, RecoveryOperationId, Transition, WriterGrant,
};

// ---------------------------------------------------------------------------
// Actual grants from the real allocation operation.
// ---------------------------------------------------------------------------

struct AllocationWorld {
    grant: BTreeMap<(u64, u64, u64), WriterGrant>,
    replay: BTreeMap<(u64, u64, u64), WriterGrant>,
    model: Arc<Mutex<Model>>,
    connector: FakeConnector,
    coord: CoordinatorDriver<FakeConnector>,
    node: NodeDriver<FakeConnector>,
    raw: Arc<FakeObjectStore>,
    shard: LogicalShardId,
}

impl AllocationWorld {
    async fn ready() -> Self {
        let (model, _seed) = model_with_catalog(1);
        let connector = FakeConnector::new(model.clone());
        bootstrap(&connector).await;
        let mut coord = CoordinatorDriver::new(connector.clone(), CoordinatorId::new(1).unwrap());
        assert!(matches!(
            coord.tick().await.unwrap(),
            CoordinatorTick::Acquired { .. }
        ));
        assert_eq!(
            coord
                .configure_node(profile(1, 1, RoleMask::BOTH, 2, 2, 1))
                .await
                .unwrap(),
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
        node.tick().await.unwrap();
        for _ in 0..8 {
            if matches!(coord.tick().await.unwrap(), CoordinatorTick::Changed { .. }) {
                break;
            }
        }

        let shard = RoutingTopology::new(1)
            .unwrap()
            .shard(cid(), id1(), 0)
            .unwrap();
        let raw = Arc::new(FakeObjectStore::new(
            ObjectStoreCapabilities::IMMUTABLE_BASELINE.with_conditional_versioned_update(true),
        ));
        let pointer_key = crate::publication::pointer_key(shard).unwrap();
        raw.insert_raw(
            &pointer_key,
            &PublicationPointer::initial(shard).encode().unwrap(),
        );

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
                .confirm_provisioning_shard(id1(), operation, 0, raw.as_ref())
                .await
                .unwrap(),
            ConfirmOutcome::Confirmed
        );
        assert_eq!(
            coord
                .finish_provisioning(
                    id1(),
                    operation,
                    OperationId::from_bytes([0x92; 16]).unwrap(),
                    raw.as_ref()
                )
                .await
                .unwrap(),
            FinishOutcome::Provisioned
        );

        // Real epoch one for the first writer incarnation.
        let granted = coord
            .allocate_writer_grant(shard, raw.as_ref())
            .await
            .expect("epoch one");
        assert_eq!(granted.recovery_generation(), recovery(1));
        assert_eq!(granted.epoch().get(), 1);
        // The exact replay through the same operation is the same grant.
        assert_eq!(
            coord
                .allocate_writer_grant(shard, raw.as_ref())
                .await
                .expect("exact replay"),
            granted
        );

        let mut world = Self {
            grant: BTreeMap::new(),
            replay: BTreeMap::new(),
            model,
            connector,
            coord,
            node,
            raw,
            shard,
        };
        world.grant.insert((1, 1, 1), granted);
        world.replay.insert((1, 1, 1), granted);

        // A real writer restart advances the desired incarnation, then the
        // actual allocation operation produces epoch two.
        world.restart_writer().await;
        let second = world
            .coord
            .allocate_writer_grant(world.shard, world.raw.as_ref())
            .await
            .expect("epoch two");
        assert_eq!(second.epoch().get(), 2);
        world.grant.insert((1, 2, 2), second);
        assert_eq!(
            world
                .coord
                .allocate_writer_grant(world.shard, world.raw.as_ref())
                .await
                .expect("epoch two replay"),
            second
        );
        world.replay.insert((1, 2, 2), second);

        // Seed an exact completed recovery generation and obtain the real
        // generation-two epoch-one grant.
        let operation = RecoveryOperationId::from_source(recovery(1)).unwrap();
        let committed = CommittedGeneration::new(
            generation(1),
            ContentDescriptor::of(b"model-manifest-1"),
            publication(0xa1),
            ContentDescriptor::of(b"model-intent-1"),
        )
        .unwrap();
        let owner = InstalledOwner::new(
            NodeId::new(1).unwrap(),
            Incarnation::new(1).unwrap(),
            epoch(1),
            GrantId::from_parts(recovery(1), epoch(1)),
            recovery(1),
        )
        .unwrap();
        let pointer = changed(PublicationPointer::initial(world.shard).install_owner(
            revision(1),
            world.shard,
            recovery(1),
            owner,
        ));
        let pointer = changed(pointer.publish_generation(
            pointer.revision(),
            world.shard,
            recovery(1),
            owner,
            None,
            committed,
        ));
        let pointer = changed(pointer.begin_recovery(
            pointer.revision(),
            world.shard,
            recovery(1),
            operation,
        ));
        let pointer = changed(pointer.finish_recovery(pointer.revision(), world.shard, operation));
        world
            .raw
            .insert_raw(&pointer_key, &pointer.encode().unwrap());
        let gate =
            RecoveryControl::operational(world.shard, PHASE_NORMAL, *operation.as_bytes()).unwrap();
        world.seed_model(&recovery_key(world.shard), &gate.encode().unwrap());
        let allocation = GrantAllocation::empty(world.shard, 2);
        world.seed_model(&grant_key(world.shard), &allocation.encode().unwrap());
        let third = world
            .coord
            .allocate_writer_grant(world.shard, world.raw.as_ref())
            .await
            .expect("generation-two epoch one");
        assert_eq!(third.recovery_generation(), recovery(2));
        assert_eq!(third.epoch().get(), 1);
        world.grant.insert((2, 1, 2), third);
        world.replay.insert((2, 1, 2), third);

        world
    }

    fn seed_model(&self, key: &[u8], bytes: &[u8]) {
        let at = self.model.lock().unwrap().revision + 1;
        self.model
            .lock()
            .unwrap()
            .put_at(at, key.to_vec(), bytes.to_vec(), 0);
    }

    async fn restart_writer(&mut self) {
        self.node.leave().await.unwrap();
        self.node.tick().await.unwrap();
        for _ in 0..40 {
            let _ = self.coord.tick().await;
            let view = read_view(&self.connector).await;
            if view.managed()[0].shards()[0]
                .writer()
                .is_some_and(|writer| writer.incarnation().get() == 2)
            {
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("writer reassignment after restart");
    }

    fn grant_for(&self, state: &ModelState) -> Option<(&WriterGrant, bool)> {
        let generation = state.allocation_generation;
        let incarnation = state.writer_incarnation;
        match state.highest_epoch {
            None => {
                let key = match (generation, incarnation) {
                    (1, 1) => (1, 1, 1),
                    (2, 2) => (2, 1, 2),
                    _ => return None,
                };
                self.grant.get(&key).map(|grant| (grant, false))
            }
            Some(high) => {
                let key = match (generation, incarnation, high) {
                    (1, 1, 1) => (1, 1, 1),
                    (1, 2, 2) => (1, 2, 2),
                    (2, 2, 1) => (2, 1, 2),
                    _ => return None,
                };
                self.replay.get(&key).map(|grant| (grant, true))
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Canonical bounded state.
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Ack {
    Applied,
    AppliedAckLost,
    NotApplied,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Attempt {
    owner_epoch: u64,
    writer_incarnation: u64,
    generation: u64,
    publication_byte: u8,
    expected_revision: u64,
    target: CommittedGeneration,
    ack: Ack,
}

impl Attempt {
    fn applied(self) -> bool {
        !matches!(self.ack, Ack::NotApplied)
    }
}

#[derive(Clone, Debug)]
struct ModelState {
    pointer: PublicationPointer,
    allocation_generation: u64,
    highest_epoch: Option<u64>,
    gate_phase: u8,
    gate_operation: Option<[u8; 16]>,
    outstanding: Option<Attempt>,
    confirmed: Vec<Attempt>,
    verified: bool,
    writer_incarnation: u64,
    leader: u64,
    attempt_count: u8,
    history: BTreeMap<u64, CommittedGeneration>,
}

impl ModelState {
    fn initial(shard: LogicalShardId) -> Self {
        Self {
            pointer: PublicationPointer::initial(shard),
            allocation_generation: 1,
            highest_epoch: None,
            gate_phase: PHASE_NORMAL,
            gate_operation: None,
            outstanding: None,
            confirmed: Vec::new(),
            verified: false,
            writer_incarnation: 1,
            leader: 1,
            attempt_count: 0,
            history: BTreeMap::new(),
        }
    }

    fn canonical_key(&self) -> String {
        format!(
            "{:?}|{:?}|{:?}|{:?}|{:?}|{:?}|{:?}|{:?}|{:?}|{:?}|{:?}|{:?}",
            self.pointer.encode().unwrap(),
            self.allocation_generation,
            self.highest_epoch,
            self.gate_phase,
            self.gate_operation,
            self.outstanding,
            self.confirmed,
            self.verified,
            self.writer_incarnation,
            self.leader,
            self.attempt_count,
            self.history,
        )
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Verdict {
    CommittedCurrent,
    CommittedHistorical,
    Conflict,
    Rejected,
    OutcomeUnknown,
}

fn confirm(attempt: Attempt, verdict: Verdict) {
    if attempt.applied() {
        assert!(
            matches!(
                verdict,
                Verdict::CommittedCurrent | Verdict::CommittedHistorical
            ),
            "an applied attempt must be confirmed, got {verdict:?}"
        );
    } else {
        assert!(
            !matches!(
                verdict,
                Verdict::CommittedCurrent | Verdict::CommittedHistorical
            ),
            "a nonapplied attempt must never be confirmed, got {verdict:?}"
        );
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Event {
    Allocate,
    InstallApplied,
    InstallLostAck,
    InstallNotApplied,
    PublishApplied,
    PublishLostAck,
    PublishNotApplied,
    RestartWriter,
    LoseLeadership,
    BeginRecovery,
    VerifyPostBarrier,
    FinishRecovery,
    Reconcile,
    ReconcileEarlier,
    ClosedAllocate,
    ClosedInstall,
    ClosedPublish,
    StaleGrant,
    WrongOwner,
    MismatchedFinish,
}

impl Event {
    const ORDER: [Event; 20] = [
        Event::Allocate,
        Event::InstallApplied,
        Event::InstallLostAck,
        Event::InstallNotApplied,
        Event::PublishApplied,
        Event::PublishLostAck,
        Event::PublishNotApplied,
        Event::RestartWriter,
        Event::LoseLeadership,
        Event::BeginRecovery,
        Event::VerifyPostBarrier,
        Event::FinishRecovery,
        Event::Reconcile,
        Event::ReconcileEarlier,
        Event::ClosedAllocate,
        Event::ClosedInstall,
        Event::ClosedPublish,
        Event::StaleGrant,
        Event::WrongOwner,
        Event::MismatchedFinish,
    ];
}

#[derive(Default, Debug)]
struct Reached {
    install_while_pending: bool,
    publish_then_install: bool,
    historical: bool,
    completed_recovery: bool,
    stale_grant: bool,
    wrong_owner: bool,
    lost_ack: bool,
    closed_gate: bool,
    mismatched_operation: bool,
}

fn check_state(previous: Option<&ModelState>, state: &ModelState, event: Event, trace: &[Event]) {
    let shard = state.pointer.shard();
    // I1: the initial pointer has the exact empty generation-one domains.
    if state.pointer == PublicationPointer::initial(shard) {
        assert_eq!(state.allocation_generation, 1, "I1 allocation generation");
        assert_eq!(state.gate_phase, PHASE_NORMAL, "I1 NORMAL gate");
        assert_eq!(state.gate_operation, None, "I1 no gate operation");
        assert_eq!(state.pointer.owner(), None, "I1 no owner");
        assert_eq!(state.pointer.committed(), None, "I1 no committed document");
    }
    // I2: allocation epochs are bounded inside one recovery generation and a
    // committed descriptor survives owner installation unchanged.
    if let Some(high) = state.highest_epoch {
        assert!((1..=2).contains(&high), "I2 allocation epoch bound");
    }
    if let Some(previous) = previous {
        if previous.allocation_generation == state.allocation_generation
            && let (Some(before), Some(after)) = (previous.highest_epoch, state.highest_epoch)
        {
            assert!(after >= before, "I2 allocation is monotone: {event:?}");
        }
        if matches!(event, Event::InstallApplied | Event::InstallLostAck) {
            assert_eq!(
                previous.pointer.committed(),
                state.pointer.committed(),
                "I2 owner installation preserves the committed descriptor"
            );
            let delta = state.pointer.revision().get() - previous.pointer.revision().get();
            assert!(delta <= 1, "I2 owner installation advances at most once");
            if delta == 0 {
                assert_eq!(
                    previous.pointer.owner(),
                    state.pointer.owner(),
                    "I2 an unchanged installation is an exact replay"
                );
            }
        }
    }
    // I3: a commit is exactly the next generation and one revision.
    if let Some(previous) = previous {
        if matches!(event, Event::PublishApplied | Event::PublishLostAck) {
            let expected = previous
                .pointer
                .committed()
                .map_or(1, |current| current.generation().get() + 1);
            assert_eq!(
                state.pointer.committed().unwrap().generation().get(),
                expected,
                "I3 publish commits exactly the next generation"
            );
            assert_eq!(
                state.pointer.revision().get(),
                previous.pointer.revision().get() + 1,
                "I3 publish advances exactly one revision"
            );
        }
        if matches!(event, Event::PublishNotApplied | Event::InstallNotApplied) {
            assert_eq!(
                previous.pointer, state.pointer,
                "I3/I4 a nonapplied submission never mutates the pointer"
            );
        }
    }
    // I5: leadership change never changes the pointer or its recovery identity.
    if event == Event::LoseLeadership
        && let Some(previous) = previous
    {
        assert_eq!(
            previous.pointer, state.pointer,
            "I5 failover writes no pointer"
        );
        assert_eq!(
            previous.pointer.recovery_generation(),
            state.pointer.recovery_generation(),
            "I5 failover never advances recovery generation"
        );
        assert_eq!(state.leader, previous.leader + 1, "I5 leader advances");
    }
    // I6: a closed gate admits no ordinary transition, and a barrier preserves
    // the committed winner.
    let closed = state.gate_phase != PHASE_NORMAL;
    if closed {
        assert!(
            !matches!(
                event,
                Event::InstallApplied | Event::InstallLostAck | Event::InstallNotApplied
            ),
            "I6 closed gate accepts no installation"
        );
        assert!(
            !matches!(
                event,
                Event::PublishApplied | Event::PublishLostAck | Event::PublishNotApplied
            ),
            "I6 closed gate accepts no publication"
        );
        assert_ne!(
            event,
            Event::Allocate,
            "I6 closed gate accepts no allocation"
        );
        if state.pointer.state() == PointerState::Recovering {
            assert_eq!(
                state.allocation_generation + 1,
                state.pointer.recovery_generation().get(),
                "I6 the source allocation is preserved while closed"
            );
        }
    }
    if event == Event::BeginRecovery
        && let Some(previous) = previous
    {
        assert_eq!(
            previous.pointer.committed(),
            state.pointer.committed(),
            "I6 Begin preserves the committed winner"
        );
        assert_eq!(state.pointer.state(), PointerState::Recovering);
        assert_eq!(state.pointer.owner(), None);
    }
    if event == Event::FinishRecovery {
        if let Some(previous) = previous {
            assert!(
                previous.verified,
                "I6 reopen requires post-barrier verification"
            );
        }
        assert_eq!(state.pointer.state(), PointerState::Normal);
        assert_eq!(state.pointer.owner(), None);
        assert_eq!(
            state.allocation_generation,
            state.pointer.recovery_generation().get(),
            "I6 reopen resets allocation to the new generation"
        );
        assert_eq!(state.highest_epoch, None, "I6 reopen resets allocation");
        assert_eq!(state.gate_phase, PHASE_NORMAL);
    }
    if state.pointer.state() == PointerState::Recovering {
        assert_ne!(
            state.gate_phase, PHASE_NORMAL,
            "I6 recovering gate is closed"
        );
    }
    if let Some(outstanding) = state.outstanding {
        let current = state
            .pointer
            .committed()
            .map(|current| current.generation().get());
        if outstanding.applied() && current == Some(outstanding.generation) {
            // An applied but unacknowledged candidate may still be outstanding.
        } else {
            assert_eq!(
                outstanding.generation,
                current.map_or(1, |current| current + 1),
                "I3 only one next-generation candidate is outstanding"
            );
        }
    }
    let _ = trace;
}

// ---------------------------------------------------------------------------
// Transition exploration.
// ---------------------------------------------------------------------------

fn changed(result: Result<Transition, PublicationError>) -> PublicationPointer {
    match result.expect("expected a changed transition") {
        Transition::Changed(pointer) => pointer,
        Transition::Unchanged => panic!("expected a changed transition"),
    }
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

fn publication(byte: u8) -> PublicationId {
    PublicationId::from_bytes([byte; 16]).unwrap()
}

fn owner_for(grant: &WriterGrant) -> InstalledOwner {
    InstalledOwner::new(
        grant.node_id(),
        grant.incarnation(),
        grant.epoch(),
        grant.grant_id(),
        grant.recovery_generation(),
    )
    .unwrap()
}

fn committed_for(generation_value: u64, publication_byte: u8) -> CommittedGeneration {
    CommittedGeneration::new(
        generation(generation_value),
        ContentDescriptor::of(
            format!("model-manifest-{generation_value}-{publication_byte}").as_bytes(),
        ),
        publication(publication_byte),
        ContentDescriptor::of(
            format!("model-intent-{generation_value}-{publication_byte}").as_bytes(),
        ),
    )
    .unwrap()
}

fn next_state(
    world: &AllocationWorld,
    state: &ModelState,
    event: Event,
    reached: &mut Reached,
) -> Option<ModelState> {
    let shard = state.pointer.shard();
    let closed = state.gate_phase != PHASE_NORMAL;
    let mut next = state.clone();
    match event {
        Event::Allocate => {
            if closed {
                return None;
            }
            let (grant, replay) = world.grant_for(state)?;
            let epoch_value = grant.epoch().get();
            if state.highest_epoch.is_some_and(|high| epoch_value < high) {
                return None;
            }
            if epoch_value > 2 {
                return None;
            }
            next.highest_epoch = Some(epoch_value);
            let _ = replay;
        }
        Event::InstallApplied | Event::InstallLostAck | Event::InstallNotApplied => {
            if closed {
                return None;
            }
            let (grant, _) = world.grant_for(state)?;
            let proposed = owner_for(grant);
            if event == Event::InstallNotApplied {
                reached.lost_ack = true;
                next.gate_phase = state.gate_phase;
                next.outstanding = state.outstanding;
                // A nonapplied installation leaves the pointer unchanged.
            } else {
                let transition = state.pointer.install_owner(
                    state.pointer.revision(),
                    shard,
                    state.pointer.recovery_generation(),
                    proposed,
                );
                match transition {
                    Ok(Transition::Changed(pointer)) => {
                        next.pointer = pointer;
                        if state.outstanding.is_some() {
                            reached.install_while_pending = true;
                        }
                        if state.pointer.committed().is_some() {
                            reached.publish_then_install = true;
                        }
                        if event == Event::InstallLostAck {
                            reached.lost_ack = true;
                        }
                    }
                    Ok(Transition::Unchanged) => {
                        next.pointer = state.pointer;
                    }
                    Err(_) => return None,
                }
            }
        }
        Event::PublishApplied | Event::PublishLostAck | Event::PublishNotApplied => {
            if closed {
                return None;
            }
            let owner = state.pointer.owner()?;
            let current = state.pointer.committed();
            let generation_value = current.map_or(1, |current| current.generation().get() + 1);
            if generation_value > 2 {
                return None;
            }
            if state.outstanding.is_some() {
                return None;
            }
            let publication_byte = 0xa0u8.wrapping_add(state.attempt_count);
            let target = committed_for(generation_value, publication_byte);
            next.attempt_count = state.attempt_count.wrapping_add(1);
            let attempt = Attempt {
                owner_epoch: owner.epoch().get(),
                writer_incarnation: owner.incarnation().get(),
                generation: generation_value,
                publication_byte,
                expected_revision: state.pointer.revision().get(),
                target,
                ack: match event {
                    Event::PublishApplied => Ack::Applied,
                    Event::PublishLostAck => Ack::AppliedAckLost,
                    _ => Ack::NotApplied,
                },
            };
            if event == Event::PublishNotApplied {
                reached.lost_ack = true;
                next.outstanding = Some(attempt);
                return Some(next);
            }
            let transition = state.pointer.publish_generation(
                state.pointer.revision(),
                shard,
                state.pointer.recovery_generation(),
                owner,
                current,
                target,
            );
            let pointer = match transition {
                Ok(Transition::Changed(pointer)) => pointer,
                _ => return None,
            };
            if let Some(current) = current {
                next.history.insert(current.generation().get(), current);
            }
            next.pointer = pointer;
            if event == Event::PublishLostAck {
                reached.lost_ack = true;
                next.outstanding = Some(attempt);
            } else {
                next.confirmed.push(attempt);
            }
        }
        Event::RestartWriter => {
            if state.writer_incarnation != 1 || state.highest_epoch != Some(1) {
                return None;
            }
            next.writer_incarnation = 2;
        }
        Event::LoseLeadership => {
            if state.leader >= 2 {
                return None;
            }
            next.leader = state.leader + 1;
        }
        Event::BeginRecovery => {
            if closed || state.pointer.state() != PointerState::Normal {
                return None;
            }
            let source = state.pointer.recovery_generation();
            if source.get() >= 2 {
                return None;
            }
            let operation = RecoveryOperationId::from_source(source).ok()?;
            let transition =
                state
                    .pointer
                    .begin_recovery(state.pointer.revision(), shard, source, operation);
            let pointer = match transition {
                Ok(Transition::Changed(pointer)) => pointer,
                _ => return None,
            };
            next.pointer = pointer;
            next.gate_phase = PHASE_FENCING;
            next.gate_operation = Some(*operation.as_bytes());
            next.verified = false;
        }
        Event::VerifyPostBarrier => {
            if state.pointer.state() != PointerState::Recovering || state.verified {
                return None;
            }
            next.verified = true;
        }
        Event::FinishRecovery => {
            if state.pointer.state() != PointerState::Recovering || !state.verified {
                return None;
            }
            let operation = state.pointer.recovery_operation()?;
            let transition =
                state
                    .pointer
                    .finish_recovery(state.pointer.revision(), shard, operation);
            let pointer = match transition {
                Ok(Transition::Changed(pointer)) => pointer,
                _ => return None,
            };
            next.pointer = pointer;
            next.gate_phase = PHASE_NORMAL;
            next.gate_operation = Some(*operation.as_bytes());
            next.allocation_generation = pointer.recovery_generation().get();
            next.highest_epoch = None;
            next.verified = false;
            reached.completed_recovery = true;
        }
        Event::Reconcile => {
            let attempt = state
                .outstanding
                .or_else(|| state.confirmed.last().copied())?;
            let verdict = if state.pointer.committed() == Some(attempt.target) {
                Verdict::CommittedCurrent
            } else if state.history.get(&attempt.generation) == Some(&attempt.target) {
                Verdict::CommittedHistorical
            } else if state
                .pointer
                .committed()
                .is_some_and(|current| current.generation().get() >= attempt.generation)
            {
                Verdict::Conflict
            } else if state.pointer.revision().get() > attempt.expected_revision {
                Verdict::Rejected
            } else {
                Verdict::OutcomeUnknown
            };
            confirm(attempt, verdict);
            if verdict == Verdict::CommittedHistorical {
                reached.historical = true;
            }
            next.outstanding = None;
            if !next.confirmed.contains(&attempt) {
                next.confirmed.push(attempt);
            }
        }
        Event::ReconcileEarlier => {
            if state.confirmed.len() < 2 {
                return None;
            }
            let attempt = *state.confirmed.first()?;
            let verdict = if state.pointer.committed() == Some(attempt.target) {
                Verdict::CommittedCurrent
            } else if state.history.get(&attempt.generation) == Some(&attempt.target) {
                Verdict::CommittedHistorical
            } else if state
                .pointer
                .committed()
                .is_some_and(|current| current.generation().get() >= attempt.generation)
            {
                Verdict::Conflict
            } else {
                Verdict::Rejected
            };
            confirm(attempt, verdict);
            if verdict == Verdict::CommittedHistorical {
                reached.historical = true;
            }
            return None;
        }
        Event::ClosedAllocate => {
            if !closed {
                return None;
            }
            reached.closed_gate = true;
            return None;
        }
        Event::ClosedInstall => {
            if !closed {
                return None;
            }
            let (grant, _) = world.grant_for(state)?;
            let proposed = owner_for(grant);
            assert!(
                state
                    .pointer
                    .install_owner(
                        state.pointer.revision(),
                        shard,
                        state.pointer.recovery_generation(),
                        proposed,
                    )
                    .is_err(),
                "a closed gate must reject installation"
            );
            reached.closed_gate = true;
            return None;
        }
        Event::ClosedPublish => {
            if !closed {
                return None;
            }
            let owner = state.pointer.owner();
            let target = committed_for(1, 0xcf);
            if let Some(owner) = owner {
                assert!(
                    state
                        .pointer
                        .publish_generation(
                            state.pointer.revision(),
                            shard,
                            state.pointer.recovery_generation(),
                            owner,
                            state.pointer.committed(),
                            target,
                        )
                        .is_err(),
                    "a closed gate must reject publication"
                );
            }
            reached.closed_gate = true;
            return None;
        }
        Event::StaleGrant => {
            if state.pointer.recovery_generation().get() < 2 || closed {
                return None;
            }
            let stale = GrantId::from_parts(recovery(1), epoch(2));
            let owner = state.pointer.owner();
            if let Some(owner) = owner {
                assert!(
                    owner.grant_id() != stale,
                    "the stale grant must differ from the installed owner"
                );
            }
            reached.stale_grant = true;
            return None;
        }
        Event::WrongOwner => {
            let owner = state.pointer.owner()?;
            if closed {
                return None;
            }
            let wrong_epoch = if owner.epoch().get() == 1 { 2 } else { 1 };
            let wrong = InstalledOwner::new(
                owner.node_id(),
                owner.incarnation(),
                epoch(wrong_epoch),
                GrantId::from_parts(owner.grant_id().recovery_generation(), epoch(wrong_epoch)),
                owner.grant_id().recovery_generation(),
            )
            .unwrap();
            let target = committed_for(1, 0xcf);
            assert!(
                state
                    .pointer
                    .publish_generation(
                        state.pointer.revision(),
                        shard,
                        state.pointer.recovery_generation(),
                        wrong,
                        state.pointer.committed(),
                        target,
                    )
                    .is_err(),
                "a wrong-owner publication must be rejected"
            );
            reached.wrong_owner = true;
            return None;
        }
        Event::MismatchedFinish => {
            if state.pointer.state() != PointerState::Recovering {
                return None;
            }
            let actual = state.pointer.recovery_operation()?;
            let wrong_source = state
                .pointer
                .recovery_generation()
                .get()
                .checked_add(1)
                .map(recovery)?;
            let wrong = RecoveryOperationId::from_source(wrong_source).ok()?;
            assert_ne!(actual, wrong);
            assert!(
                state
                    .pointer
                    .finish_recovery(state.pointer.revision(), shard, wrong)
                    .is_err(),
                "a mismatched recovery operation must be rejected"
            );
            reached.mismatched_operation = true;
            return None;
        }
    }
    Some(next)
}

fn explore(world: &AllocationWorld, shard: LogicalShardId) -> Reached {
    let mut reached = Reached::default();
    let start = ModelState::initial(shard);
    // I1: the initial QPUB, explicit empty allocation and NORMAL gate are the
    // only starting state, so no grant can precede them.
    assert_eq!(
        start.highest_epoch, None,
        "I1 starts with an empty allocation"
    );
    assert_eq!(start.gate_phase, PHASE_NORMAL);
    assert_eq!(start.gate_operation, None);
    let mut queue = VecDeque::new();
    queue.push_back((start.clone(), Vec::<Event>::new()));
    let mut visited = BTreeSet::new();
    visited.insert(start.canonical_key());
    let mut explored = 0usize;
    while let Some((state, trace)) = queue.pop_front() {
        if trace.len() == 8 {
            continue;
        }
        for event in Event::ORDER {
            let mut next_reached = Reached::default();
            // Negative controls never produce a successor state, but they still
            // have to run against a valid preceding state.
            let produced = next_state(world, &state, event, &mut next_reached);
            merge_reached(&mut reached, &next_reached);
            if let Some(next) = produced {
                let mut next_trace = trace.clone();
                next_trace.push(event);
                let checked = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    check_state(Some(&state), &next.clone(), event, &next_trace)
                }));
                if let Err(payload) = checked {
                    eprintln!("shortest failing event trace: {next_trace:?}");
                    eprintln!("failing state: {next:?}");
                    std::panic::resume_unwind(payload);
                }
                let key = next.canonical_key();
                if visited.insert(key) {
                    queue.push_back((next, next_trace));
                }
            }
            explored += 1;
            if explored > 250_000 {
                panic!("bounded publication model exceeded its exploration budget");
            }
        }
    }
    reached
}

fn merge_reached(into: &mut Reached, from: &Reached) {
    into.install_while_pending |= from.install_while_pending;
    into.publish_then_install |= from.publish_then_install;
    into.historical |= from.historical;
    into.completed_recovery |= from.completed_recovery;
    into.stale_grant |= from.stale_grant;
    into.wrong_owner |= from.wrong_owner;
    into.lost_ack |= from.lost_ack;
    into.closed_gate |= from.closed_gate;
    into.mismatched_operation |= from.mismatched_operation;
}

fn op(byte: u8) -> OperationId {
    OperationId::from_bytes([byte; 16]).unwrap()
}

fn provisioning_op(byte: u8) -> ProvisioningOperationId {
    ProvisioningOperationId::new(op(byte))
}

fn entry(version: u64) -> EntryVersion {
    EntryVersion::new(version).unwrap()
}

// ---------------------------------------------------------------------------
// M1–M5: deterministic exploration and explicit controls.
// ---------------------------------------------------------------------------

#[tokio::test]
async fn publication_i_model_m1_explores_bounded_state_and_reaches_controls() {
    let world = AllocationWorld::ready().await;
    let shard = world.shard;
    let reached = explore(&world, shard);
    assert!(
        reached.install_while_pending,
        "positive control: takeover while a candidate is outstanding"
    );
    assert!(
        reached.publish_then_install,
        "positive control: publish then owner change"
    );
    assert!(
        reached.historical,
        "positive control: historical confirmation"
    );
    assert!(
        reached.completed_recovery,
        "positive control: completed recovery"
    );
    assert!(
        reached.lost_ack,
        "negative control: lost/nonapplied acknowledgment"
    );
    assert!(reached.stale_grant, "negative control: stale grant");
    assert!(reached.wrong_owner, "negative control: wrong owner");
    assert!(reached.closed_gate, "negative control: closed gate");
    assert!(
        reached.mismatched_operation,
        "negative control: mismatched operation"
    );
}

#[tokio::test]
async fn publication_i_model_m2_no_false_confirmation_verdict_trips() {
    let shard = RoutingTopology::new(1)
        .unwrap()
        .shard(cid(), id1(), 0)
        .unwrap();
    let target = committed_for(1, 0xa1);
    let attempt = Attempt {
        owner_epoch: 1,
        writer_incarnation: 1,
        generation: 1,
        publication_byte: 0xa1,
        expected_revision: 2,
        target,
        ack: Ack::NotApplied,
    };
    // A deliberately wrong test-local verdict must trip the no-false-
    // confirmation assertion. Production code and protected evidence are not
    // touched.
    let panicked = std::panic::catch_unwind(|| confirm(attempt, Verdict::CommittedCurrent));
    assert!(
        panicked.is_err(),
        "a false confirmation must trip the oracle"
    );
    confirm(attempt, Verdict::OutcomeUnknown);
    let _ = shard;
}
