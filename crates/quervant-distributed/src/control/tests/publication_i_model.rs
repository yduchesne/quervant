//! D04-I bounded deterministic state exploration (I2–I6, M1–M5).
//!
//! The model drives the actual `PublicationPointer` transitions and drives the
//! real `CoordinatorDriver::allocate_writer_grant` and
//! `CoordinatorDriver::install_owner` operations over independent in-memory
//! MVCC control models and qualified fake object stores. Every explored branch
//! replays its own durable bytes: the exact `QPUB` pointer, the durable
//! recovery gate, the durable grant allocation and the desired writer
//! incarnation. No branch borrows a grant, a pointer or mutable control state
//! from another branch.
//!
//! Reconciliation is decided only by the production `reconcile_attempt`
//! read-only engine against a branch store seeded with the canonical `QINT`
//! and `QHIS` records that the modeled publication path would have written.
//! The expected verdict is derived independently from the tracked
//! CAS-application fact and the exact stored current/history descriptor, and a
//! deliberately wrong verdict trips the no-false-confirmation assertion.
//!
//! The model explores a fixed event order up to eight transitions, deduplicates
//! by a canonical state tuple and asserts the component-boundary invariants
//! after every step. It is a supplementary deterministic model: it is not a
//! proof about arbitrary S3 providers, multi-node RustFS, out-of-band rollback,
//! D05 activation or D14 garbage collection/restore.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::sync::{Arc, Mutex};

use futures::FutureExt;

use quervant_core::remote::{RemoteBaseGeneration, RemoteGeneration};
use quervant_objectstore::{
    ConditionalObjectStore, ContentDescriptor, FakeObjectStore, ObjectKey, ObjectStoreCapabilities,
    ObjectVersion, TransferLimits,
};

use super::*;
use crate::catalog::codec::{GrantAllocation, PHASE_FENCING, PHASE_NORMAL, RecoveryControl};
use crate::catalog::store::{grant_key, recovery_key};
use crate::catalog::{LogicalShardId, OperationId, ProvisioningOperationId};
use crate::publication::{
    CommittedGeneration, CommittedGenerationId, GrantId, InstalledOwner, MetadataError, OwnerEpoch,
    PointerRevision, PointerState, PublicationError, PublicationHistory, PublicationId,
    PublicationIntent, PublicationPointer, PublishAttempt, ReconcileOutcome, RecoveryGeneration,
    RecoveryOperationId, Transition, WriterGrant, history_key, intent_key, pointer_key,
    reconcile_attempt,
};

const POINTER_LIMIT_BYTES: u64 = 512;

fn metadata_store_limits() -> TransferLimits {
    TransferLimits::new(POINTER_LIMIT_BYTES)
}

// ---------------------------------------------------------------------------
// Branch-local real operations.
// ---------------------------------------------------------------------------

/// One independent branch world: a private MVCC control model, an elected
/// coordinator, a qualified fake object store and the exact durable bytes of
/// one modeled state.
struct Branch {
    model: Arc<Mutex<super::Model>>,
    connector: FakeConnector,
    coord: CoordinatorDriver<FakeConnector>,
    raw: FakeObjectStore,
    shard: LogicalShardId,
}

/// Replay one durable domain record onto an explicit initial value.
fn seed_domain(model: &mut super::Model, key: Vec<u8>, initial: &[u8], bytes: &[u8]) {
    model.data.remove(&key);
    let at = model.revision + 1;
    model.put_at(at, key.clone(), initial.to_vec(), 0);
    if bytes != initial {
        let at = model.revision + 1;
        model.put_at(at, key, bytes.to_vec(), 0);
    }
}

impl Branch {
    /// Build a branch world from the base catalog/node facts and seed exactly
    /// the durable pointer, gate and allocation bytes of this branch.
    async fn open(
        world: &AllocationWorld,
        pointer: &PublicationPointer,
        gate_bytes: &[u8],
        allocation_bytes: &[u8],
        writer_incarnation: u64,
        leader: u64,
    ) -> Self {
        let shard = world.shard;
        let mut base = world.base_for(writer_incarnation);
        // The base snapshot carries the coordinator election that produced it.
        // A branch is an independent execution, so it replays its own
        // election: remove only the durable leader record and keep every
        // catalog, node, lease and assignment record.
        let at = base.revision + 1;
        base.delete_at(at, &leader_key());
        let model = Arc::new(Mutex::new(base));
        let connector = FakeConnector::new(model.clone());
        let mut first = CoordinatorDriver::new(connector.clone(), CoordinatorId::new(1).unwrap());
        let tick = first.tick().await.expect("branch coordinator election");
        assert!(
            matches!(tick, CoordinatorTick::Acquired { .. }),
            "each branch elects its own coordinator"
        );
        let coord = if leader == 1 {
            first
        } else {
            assert_eq!(leader, 2, "unmodeled coordinator identity {leader}");
            // A real fake failover: expire only the observed first leader's
            // lease, then elect the typed successor with the same connector.
            let lease = model
                .lock()
                .unwrap()
                .current(&leader_key())
                .expect("the first branch leader record")
                .lease;
            assert_ne!(lease, 0, "the elected leader record is lease-attached");
            model.lock().unwrap().expire(lease);
            assert!(
                model.lock().unwrap().current(&leader_key()).is_none(),
                "expiring the observed lease removes only the leader record"
            );
            let mut successor =
                CoordinatorDriver::new(connector.clone(), CoordinatorId::new(2).unwrap());
            let tick = successor
                .tick()
                .await
                .expect("successor coordinator election");
            assert!(
                matches!(tick, CoordinatorTick::Acquired { term } if term.get() >= 2),
                "the successor coordinator is elected at a higher term"
            );
            successor
        };

        // Each branch starts from the explicit initial gate and allocation and
        // then replays its own durable replacement, exactly as the operational
        // protocol does. The initial records must remain the immutable first
        // version; operational records must be visible replacements.
        {
            let mut base = model.lock().unwrap();
            let initial_gate = RecoveryControl::initial(shard)
                .encode()
                .expect("initial gate bytes");
            let initial_allocation = GrantAllocation::initial(shard)
                .encode()
                .expect("initial allocation bytes");
            seed_domain(&mut base, recovery_key(shard), &initial_gate, gate_bytes);
            seed_domain(
                &mut base,
                grant_key(shard),
                &initial_allocation,
                allocation_bytes,
            );
        }

        let raw = FakeObjectStore::new(
            ObjectStoreCapabilities::IMMUTABLE_BASELINE.with_conditional_versioned_update(true),
        );
        raw.insert_raw(
            &pointer_key(shard).expect("canonical pointer key"),
            &pointer.encode().expect("canonical pointer bytes"),
        );
        Self {
            model,
            connector,
            coord,
            raw,
            shard,
        }
    }

    fn grant_txn_calls(&self) -> usize {
        self.connector.grant_txn_calls()
    }

    fn etcd_revision(&self) -> i64 {
        self.model.lock().unwrap().revision
    }

    /// The durable allocation record and its MVCC version.
    fn allocation(&self) -> (GrantAllocation, i64) {
        let model = self.model.lock().unwrap();
        let record = model
            .current(&grant_key(self.shard))
            .expect("durable allocation record");
        (
            GrantAllocation::decode(&record.value).expect("canonical allocation bytes"),
            record.version,
        )
    }

    fn allocation_bytes(&self) -> Vec<u8> {
        let model = self.model.lock().unwrap();
        model
            .current(&grant_key(self.shard))
            .expect("durable allocation record")
            .value
            .clone()
    }

    fn gate_bytes(&self) -> Vec<u8> {
        self.gate().0
    }

    /// The durable recovery gate and its MVCC version.
    fn gate(&self) -> (Vec<u8>, i64) {
        let model = self.model.lock().unwrap();
        let record = model
            .current(&recovery_key(self.shard))
            .expect("durable recovery gate");
        (record.value.clone(), record.version)
    }

    fn pointer_bytes(&self) -> Vec<u8> {
        self.raw
            .object(&pointer_key(self.shard).expect("canonical pointer key"))
            .expect("branch pointer")
    }

    async fn pointer_version(&self) -> ObjectVersion {
        self.raw
            .read_versioned(
                &pointer_key(self.shard).expect("canonical pointer key"),
                &metadata_store_limits(),
            )
            .await
            .expect("branch pointer version")
            .version
    }

    async fn allocate(&mut self) -> ControlResult<WriterGrant> {
        self.coord
            .allocate_writer_grant(self.shard, &self.raw)
            .await
    }

    async fn install(&mut self, grant_id: GrantId) -> ControlResult<OwnershipInstallation> {
        self.coord
            .install_owner(self.shard, grant_id, &self.raw)
            .await
    }
}

/// The immutable fixture facts: two base catalogs (desired writer incarnation
/// one and two), one shard and one actually allocated generation-one
/// high-epoch grant used by the stale-generation control.
struct AllocationWorld {
    base_one: super::Model,
    base_two: super::Model,
    shard: LogicalShardId,
    stale_grant: WriterGrant,
    stale_grant_bytes: Vec<u8>,
}

impl AllocationWorld {
    fn base_for(&self, writer_incarnation: u64) -> super::Model {
        match writer_incarnation {
            1 => self.base_one.clone(),
            2 => self.base_two.clone(),
            other => panic!("unmodeled writer incarnation {other}"),
        }
    }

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
        let raw = FakeObjectStore::new(
            ObjectStoreCapabilities::IMMUTABLE_BASELINE.with_conditional_versioned_update(true),
        );
        raw.insert_raw(
            &pointer_key(shard).unwrap(),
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
                .confirm_provisioning_shard(id1(), operation, 0, &raw)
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
                    &raw
                )
                .await
                .unwrap(),
            FinishOutcome::Provisioned
        );

        // Desired writer incarnation one: the exact base catalog.
        let base_one = model.lock().unwrap().clone();

        // Real epoch one for the first writer incarnation, then the exact
        // replay through the same operation.
        let first = coord
            .allocate_writer_grant(shard, &raw)
            .await
            .expect("epoch one");
        assert_eq!(first.recovery_generation(), recovery(1));
        assert_eq!(first.epoch().get(), 1);
        assert_eq!(first.incarnation().get(), 1);
        assert_eq!(
            coord
                .allocate_writer_grant(shard, &raw)
                .await
                .expect("exact replay"),
            first,
            "an exact replay returns the same durable grant"
        );

        // A real writer restart advances the desired incarnation.
        node.leave().await.unwrap();
        node.tick().await.unwrap();
        for _ in 0..40 {
            let _ = coord.tick().await;
            let view = read_view(&connector).await;
            if view.managed()[0].shards()[0]
                .writer()
                .is_some_and(|writer| writer.incarnation().get() == 2)
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        let view = read_view(&connector).await;
        assert!(
            view.managed()[0].shards()[0]
                .writer()
                .is_some_and(|writer| writer.incarnation().get() == 2),
            "the writer restart changes the desired incarnation"
        );

        // Desired writer incarnation two: the exact base catalog after the
        // restart and before any generation-one high-epoch allocation.
        let base_two = model.lock().unwrap().clone();

        // A real generation-one epoch-two grant. The restart must have changed
        // the durable incarnation carried by the new grant.
        let stale_grant = coord
            .allocate_writer_grant(shard, &raw)
            .await
            .expect("epoch two");
        assert_eq!(stale_grant.recovery_generation(), recovery(1));
        assert_eq!(stale_grant.epoch().get(), 2);
        assert_eq!(stale_grant.incarnation().get(), 2);
        assert_ne!(
            stale_grant.incarnation(),
            first.incarnation(),
            "the restart changed the desired incarnation before allocation"
        );
        let stale_grant_bytes = model
            .lock()
            .unwrap()
            .current(&grant_key(shard))
            .expect("durable high-epoch allocation")
            .value
            .clone();
        let stale_allocation =
            GrantAllocation::decode(&stale_grant_bytes).expect("canonical allocation bytes");
        assert_eq!(stale_allocation.recovery_generation, 1);
        assert_eq!(stale_allocation.highest_epoch, Some(2));

        Self {
            base_one,
            base_two,
            shard,
            stale_grant,
            stale_grant_bytes,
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

#[derive(Clone, Debug, PartialEq, Eq)]
struct Attempt {
    intent: PublicationIntent,
    ack: Ack,
}

impl Attempt {
    fn applied(&self) -> bool {
        !matches!(self.ack, Ack::NotApplied)
    }

    fn grant_id(&self) -> GrantId {
        self.intent.grant_id()
    }

    fn generation(&self) -> u64 {
        self.intent.generation()
    }

    fn expected_revision(&self) -> u64 {
        self.intent.expected_revision().get()
    }

    fn target(&self) -> CommittedGeneration {
        self.intent
            .committed()
            .expect("the intent derives one committed descriptor")
    }
}

/// The durable canonical QINT and QHIS records this branch wrote.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Metadata {
    intents: BTreeMap<(u64, [u8; 16]), PublicationIntent>,
    histories: BTreeMap<u64, PublicationHistory>,
}

/// One test-only installation whose applied successor has not yet been
/// observed through the branch store. The operational acknowledgment was
/// withheld, so the model keeps the exact intended successor pending instead of
/// inferring delivery from the returned operation.
///
/// Each withheld acknowledgment is an independent durable fact: a later changed
/// installation is a *different* successor and never a receipt for an earlier
/// one, so the model retains one entry per exact successor pointer revision.
#[derive(Clone, Debug, PartialEq, Eq)]
struct PendingInstall {
    grant: WriterGrant,
    owner: InstalledOwner,
    pointer_bytes: Vec<u8>,
    revision: PointerRevision,
}

impl PendingInstall {
    /// Whether one real versioned pointer observation is exactly this pending
    /// installation's applied successor.
    fn matches(&self, revision: PointerRevision, pointer_bytes: &[u8]) -> bool {
        self.revision == revision && self.pointer_bytes == pointer_bytes
    }
}

/// The disposable proof image of one generation's canonical QHIS.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ProofKind {
    Missing,
    Corrupt,
}

/// One test-only QHIS availability fault applied to a disposable branch store.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct ProofFault {
    generation: u64,
    kind: ProofKind,
}

#[derive(Clone, Debug, PartialEq)]
struct ModelState {
    pointer: PublicationPointer,
    gate_bytes: Vec<u8>,
    gate_phase: u8,
    gate_operation: Option<[u8; 16]>,
    allocation_bytes: Vec<u8>,
    allocation_generation: u64,
    highest_epoch: Option<u64>,
    outstanding: BTreeMap<GrantId, Attempt>,
    confirmed: Vec<Attempt>,
    unconfirmed: Vec<Attempt>,
    metadata: Metadata,
    verified: bool,
    writer_incarnation: u64,
    leader: u64,
    attempt_count: u8,
    barrier_owner: Option<InstalledOwner>,
    /// Every unresolved withheld installation acknowledgment, keyed by the
    /// exact successor pointer revision. Two recovery generations with at most
    /// two epochs each admit at most four changed installations, so the bound is
    /// asserted rather than truncated and no entry is ever overwritten.
    pending_install: BTreeMap<u64, PendingInstall>,
    proof_fault: Option<ProofFault>,
}

impl ModelState {
    fn initial(shard: LogicalShardId) -> Self {
        Self {
            pointer: PublicationPointer::initial(shard),
            gate_bytes: RecoveryControl::initial(shard)
                .encode()
                .expect("initial gate bytes"),
            gate_phase: PHASE_NORMAL,
            gate_operation: None,
            allocation_bytes: GrantAllocation::empty(shard, 1)
                .encode()
                .expect("initial allocation bytes"),
            allocation_generation: 1,
            highest_epoch: None,
            outstanding: BTreeMap::new(),
            confirmed: Vec::new(),
            unconfirmed: Vec::new(),
            metadata: Metadata::default(),
            verified: false,
            writer_incarnation: 1,
            leader: 1,
            attempt_count: 0,
            barrier_owner: None,
            pending_install: BTreeMap::new(),
            proof_fault: None,
        }
    }

    /// Whether the branch store currently exposes an unusable history image for
    /// the requested generation.
    fn proof_unavailable(&self, generation_value: u64) -> bool {
        self.proof_fault
            .is_some_and(|fault| fault.generation == generation_value)
    }

    fn gate(&self) -> RecoveryControl {
        RecoveryControl::decode(&self.gate_bytes).expect("canonical gate bytes")
    }

    fn allocation(&self) -> GrantAllocation {
        GrantAllocation::decode(&self.allocation_bytes).expect("canonical allocation bytes")
    }

    /// The exact NORMAL gate bytes that would have produced this generation's
    /// allocation domain. Used only for the positive differential control of
    /// the closed-gate guards: everything else in the branch is unchanged.
    fn normal_gate_bytes(&self) -> Vec<u8> {
        if self.allocation_generation == 1 {
            RecoveryControl::initial(self.pointer.shard())
                .encode()
                .expect("initial gate bytes")
        } else {
            let previous =
                RecoveryOperationId::from_source(recovery(self.allocation_generation - 1))
                    .expect("previous recovery operation");
            RecoveryControl::operational(self.pointer.shard(), PHASE_NORMAL, *previous.as_bytes())
                .expect("normal gate bytes")
                .encode()
                .expect("normal gate bytes")
        }
    }

    fn canonical_key(&self) -> String {
        format!("{self:?}")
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Event {
    Allocate,
    InstallApplied,
    InstallLostAck,
    InstallNotApplied,
    ObserveInstall,
    PublishApplied,
    PublishLostAck,
    PublishNotApplied,
    RestartWriter,
    LoseLeadership,
    WriteFencingGate,
    BeginRecovery,
    VerifyPostBarrier,
    FinishRecovery,
    PureOperationMismatch,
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
    const ORDER: [Event; 23] = [
        Event::Allocate,
        Event::InstallApplied,
        Event::InstallLostAck,
        Event::InstallNotApplied,
        Event::ObserveInstall,
        Event::PublishApplied,
        Event::PublishLostAck,
        Event::PublishNotApplied,
        Event::RestartWriter,
        Event::LoseLeadership,
        Event::WriteFencingGate,
        Event::BeginRecovery,
        Event::VerifyPostBarrier,
        Event::FinishRecovery,
        Event::PureOperationMismatch,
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

#[derive(Default, Debug, PartialEq, Eq)]
struct Reached {
    install_while_pending: bool,
    publish_then_install: bool,
    install_replay: bool,
    install_observed: bool,
    install_observation_mismatch: bool,
    multiple_pending_installs: bool,
    historical: bool,
    completed_recovery: bool,
    fenced_begin: bool,
    pure_operation_guard: bool,
    leader_failover: bool,
    leader_two_allocation: bool,
    stale_grant: bool,
    wrong_owner: bool,
    lost_ack: bool,
    closed_gate: bool,
    mismatched_operation: bool,
    new_grant: bool,
    grant_replay: bool,
    closed_allocate: bool,
    closed_install: bool,
    closed_publish: bool,
    install_not_applied: bool,
    publish_not_applied: bool,
    fencing_gate: bool,
    reconcile_current: bool,
    reconcile_unknown: bool,
    reconcile_conflict: bool,
    reconcile_rejected: bool,
    reconcile_unavailable: bool,
    reconcile_earlier: bool,
    delayed_pending_historical: bool,
}

// ---------------------------------------------------------------------------
// Independent oracles over the canonical state.
// ---------------------------------------------------------------------------

fn exact_confirmation(state: &ModelState, attempt: &Attempt) -> bool {
    let target = attempt.target();
    state.pointer.committed() == Some(target)
        || state
            .metadata
            .histories
            .get(&target.generation().get())
            .is_some_and(|history| history.committed() == target)
}

fn expected_winner(state: &ModelState, attempt: &Attempt) -> Option<CommittedGeneration> {
    let target_generation = attempt.generation();
    match state.pointer.committed() {
        Some(current) if current.generation().get() > target_generation => state
            .metadata
            .histories
            .get(&target_generation)
            .map(PublicationHistory::committed),
        Some(current) if current.generation().get() == target_generation => Some(current),
        _ => None,
    }
}

/// The independently derived durable fact for one attempt.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Facts {
    Current,
    Historical,
    Conflict,
    Rejected,
    Unresolved,
    /// A later committed generation requires this attempt's exact history, but
    /// the disposable branch store cannot read or decode it. This is a
    /// fail-closed availability fact, never a rejection or an unknown success.
    ProofUnavailable,
}

/// Derive the durable fact of one attempt directly from the tracked
/// CAS-application result and the exact stored current/history descriptors.
fn state_facts(state: &ModelState, attempt: &Attempt) -> Facts {
    let target = attempt.target();
    let target_generation = target.generation().get();
    if state.pointer.committed() == Some(target) {
        return Facts::Current;
    }
    match state.pointer.committed() {
        Some(current) if current.generation().get() > target_generation => {
            if state.proof_unavailable(target_generation) {
                return Facts::ProofUnavailable;
            }
            match state.metadata.histories.get(&target_generation) {
                Some(history) if history.committed() == target => Facts::Historical,
                Some(_) => Facts::Conflict,
                // A later pointer requires this exact history; an absent
                // canonical record is unavailable proof, not an unknown
                // application outcome.
                None => Facts::ProofUnavailable,
            }
        }
        Some(current) if current.generation().get() == target_generation => Facts::Conflict,
        _ => {
            let observed = state.pointer.revision().get();
            let expected_revision = attempt.expected_revision();
            assert!(
                observed >= expected_revision,
                "the pointer revision never moves backwards"
            );
            if observed > expected_revision {
                Facts::Rejected
            } else {
                Facts::Unresolved
            }
        }
    }
}

fn verdict_of(outcome: ReconcileOutcome) -> Verdict {
    match outcome {
        ReconcileOutcome::CommittedCurrent => Verdict::CommittedCurrent,
        ReconcileOutcome::CommittedHistorical => Verdict::CommittedHistorical,
        ReconcileOutcome::Conflict { .. } => Verdict::Conflict,
        ReconcileOutcome::Rejected => Verdict::Rejected,
        ReconcileOutcome::OutcomeUnknown => Verdict::OutcomeUnknown,
    }
}

/// The single no-false-confirmation boundary: a confirmation is accepted only
/// when the independent state facts establish the exact attempt.
fn assert_confirmation_is_exact(state: &ModelState, attempt: &Attempt, verdict: Verdict) {
    if matches!(
        verdict,
        Verdict::CommittedCurrent | Verdict::CommittedHistorical
    ) {
        assert!(
            exact_confirmation(state, attempt),
            "a confirmation requires the exact current or historical descriptor: {verdict:?}"
        );
    }
}

/// The exact effect an observed reconciliation result is allowed to have.
///
/// Classification performs every comparison the oracle needs before any
/// confirmation collection, outstanding status or reached flag is touched, so a
/// rejected verdict provably changes nothing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ReconcileEffect {
    ConfirmedCurrent,
    ConfirmedHistorical,
    Conflict(CommittedGeneration),
    Rejected,
    Unknown,
    ProofUnavailable,
}

/// Compare one actual reconciliation result with the independent facts and
/// return its exact effect, panicking on any mismatch.
fn classify_reconcile(
    state: &ModelState,
    attempt: &Attempt,
    result: &Result<ReconcileOutcome, MetadataError>,
) -> ReconcileEffect {
    let facts = state_facts(state, attempt);
    match (facts, result) {
        (Facts::Current, Ok(ReconcileOutcome::CommittedCurrent)) => {
            assert_confirmation_is_exact(state, attempt, Verdict::CommittedCurrent);
            ReconcileEffect::ConfirmedCurrent
        }
        (Facts::Historical, Ok(ReconcileOutcome::CommittedHistorical)) => {
            assert_confirmation_is_exact(state, attempt, Verdict::CommittedHistorical);
            ReconcileEffect::ConfirmedHistorical
        }
        (Facts::Conflict, Ok(ReconcileOutcome::Conflict { winner })) => {
            assert_eq!(
                Some(*winner),
                expected_winner(state, attempt),
                "the conflict winner is the exact stored descriptor"
            );
            ReconcileEffect::Conflict(*winner)
        }
        (Facts::Rejected, Ok(ReconcileOutcome::Rejected)) => ReconcileEffect::Rejected,
        (Facts::Unresolved, Ok(ReconcileOutcome::OutcomeUnknown)) => ReconcileEffect::Unknown,
        (Facts::ProofUnavailable, Err(error)) => {
            // Unavailable required proof is a fail-closed metadata error, never
            // a definitive rejection and never an unknown application outcome.
            let exact = match state.proof_fault {
                Some(fault)
                    if fault.generation == attempt.generation()
                        && fault.kind == ProofKind::Missing =>
                {
                    matches!(error, MetadataError::MissingMetadata)
                }
                Some(fault)
                    if fault.generation == attempt.generation()
                        && fault.kind == ProofKind::Corrupt =>
                {
                    matches!(error, MetadataError::CorruptRecord)
                }
                // The canonical ledger itself has no history record for the
                // required generation, so the store has none either.
                _ => matches!(error, MetadataError::MissingMetadata),
            };
            assert!(
                exact,
                "unavailable historical proof must fail closed with its exact typed error, got {error:?}"
            );
            ReconcileEffect::ProofUnavailable
        }
        (_, Err(error)) => {
            panic!("reconciliation failed ({error:?}) although the canonical state is definite")
        }
        (facts, Ok(outcome)) => panic!(
            "reconciliation disclosed {:?} although the canonical state establishes {facts:?}",
            verdict_of(*outcome)
        ),
    }
}

/// Apply one actual reconciliation result to the tracked state.
///
/// This is the single complete update boundary: the produced result is fully
/// classified -- including the exact conflict winner -- before *any* canonical
/// state or witness changes. A rejected verdict therefore removes no
/// outstanding attempt, records no confirmation or nonconfirmation and sets no
/// reached flag. Only a definitive outcome (exact current/historical, conflict
/// or rejection) resolves the matching outstanding attempt; an unresolved or
/// proof-unavailable result keeps it pending.
fn apply_reconcile(
    state: &mut ModelState,
    attempt: &Attempt,
    result: &Result<ReconcileOutcome, MetadataError>,
    reached: &mut Reached,
    record: bool,
) {
    let effect = classify_reconcile(state, attempt, result);
    let definitive = matches!(
        effect,
        ReconcileEffect::ConfirmedCurrent
            | ReconcileEffect::ConfirmedHistorical
            | ReconcileEffect::Conflict(_)
            | ReconcileEffect::Rejected
    );
    if record && definitive && state.outstanding.get(&attempt.grant_id()) == Some(attempt) {
        // Remove only this exact resolved attempt; a same-grant later candidate
        // and every unrelated outstanding attempt stay outstanding.
        state.outstanding.remove(&attempt.grant_id());
    }
    match effect {
        ReconcileEffect::ConfirmedCurrent => {
            reached.reconcile_current = true;
            confirm_attempt(state, attempt, record);
        }
        ReconcileEffect::ConfirmedHistorical => {
            reached.historical = true;
            if attempt.ack == Ack::AppliedAckLost
                && attempt.generation() == 1
                && state
                    .pointer
                    .committed()
                    .is_some_and(|current| current.generation().get() > 1)
            {
                reached.delayed_pending_historical = true;
            }
            confirm_attempt(state, attempt, record);
        }
        ReconcileEffect::Conflict(_) => {
            reached.reconcile_conflict = true;
            if record && !state.unconfirmed.contains(attempt) {
                state.unconfirmed.push(attempt.clone());
            }
        }
        ReconcileEffect::Rejected => {
            reached.reconcile_rejected = true;
            if record && !state.unconfirmed.contains(attempt) {
                state.unconfirmed.push(attempt.clone());
            }
        }
        ReconcileEffect::Unknown => {
            reached.reconcile_unknown = true;
        }
        ReconcileEffect::ProofUnavailable => {
            reached.reconcile_unavailable = true;
        }
    }
}

fn confirm_attempt(state: &mut ModelState, attempt: &Attempt, record: bool) {
    assert!(
        exact_confirmation(state, attempt),
        "a confirmation requires the exact current or historical descriptor"
    );
    if record && !state.confirmed.contains(attempt) {
        state.confirmed.push(attempt.clone());
    }
}

/// The authoritative key set of one branch: the pointer plus every canonical
/// QINT/QHIS record the modeled publication path wrote.
fn branch_keys(state: &ModelState) -> Vec<ObjectKey> {
    let shard = state.pointer.shard();
    let mut keys = vec![pointer_key(shard).expect("canonical pointer key")];
    for (generation_value, publication_id) in state.metadata.intents.keys() {
        keys.push(
            intent_key(
                shard,
                generation(*generation_value),
                PublicationId::from_bytes(*publication_id).expect("canonical publication id"),
            )
            .expect("canonical intent key"),
        );
    }
    for generation_value in state.metadata.histories.keys() {
        keys.push(
            history_key(shard, generation(*generation_value)).expect("canonical history key"),
        );
    }
    keys
}

/// Build the read-only authoritative store image of one branch.
fn branch_store(state: &ModelState) -> FakeObjectStore {
    let shard = state.pointer.shard();
    let store = FakeObjectStore::new(
        ObjectStoreCapabilities::IMMUTABLE_BASELINE.with_conditional_versioned_update(true),
    );
    store.insert_raw(
        &pointer_key(shard).expect("canonical pointer key"),
        &state.pointer.encode().expect("canonical pointer bytes"),
    );
    for ((generation_value, publication_id), intent) in &state.metadata.intents {
        let key = intent_key(
            shard,
            generation(*generation_value),
            PublicationId::from_bytes(*publication_id).expect("canonical publication id"),
        )
        .expect("canonical intent key");
        store.insert_raw(&key, &intent.encode().expect("canonical intent bytes"));
    }
    for (generation_value, history) in &state.metadata.histories {
        if state.proof_unavailable(*generation_value) {
            match state.proof_fault.map(|fault| fault.kind) {
                Some(ProofKind::Missing) => continue,
                Some(ProofKind::Corrupt) => {
                    let mut bytes = history.encode().expect("canonical history bytes");
                    bytes[..4].copy_from_slice(b"QHIX");
                    store.insert_raw(
                        &history_key(shard, generation(*generation_value))
                            .expect("canonical history key"),
                        &bytes,
                    );
                    continue;
                }
                None => {}
            }
        }
        let key = history_key(shard, generation(*generation_value)).expect("canonical history key");
        store.insert_raw(&key, &history.encode().expect("canonical history bytes"));
    }
    store
}

/// Invoke the production read-only reconciliation engine and require it to
/// leave every authoritative byte and every provider operation untouched.
async fn run_reconcile(
    state: &ModelState,
    intent: &PublicationIntent,
) -> Result<ReconcileOutcome, MetadataError> {
    let store = branch_store(state);
    let before: Vec<Option<Vec<u8>>> = branch_keys(state)
        .iter()
        .map(|key| store.object(key))
        .collect();
    let outcome = reconcile_attempt(&store, intent, deadline()).await;
    assert_eq!(store.put_calls(), 0, "reconciliation writes no object");
    assert_eq!(store.delete_calls(), 0, "reconciliation deletes no object");
    assert_eq!(
        store.conditional_write_calls(),
        0,
        "reconciliation performs no conditional write"
    );
    let after: Vec<Option<Vec<u8>>> = branch_keys(state)
        .iter()
        .map(|key| store.object(key))
        .collect();
    assert_eq!(
        before, after,
        "reconciliation preserves every authoritative byte"
    );
    outcome
}

fn check_state(previous: Option<&ModelState>, state: &ModelState, event: Event, trace: &[Event]) {
    let shard = state.pointer.shard();
    // The durable bytes are the canonical record of the modeled facts.
    let gate = state.gate();
    assert_eq!(gate.phase, state.gate_phase, "gate phase matches its bytes");
    assert_eq!(
        gate.operation(),
        state.gate_operation,
        "gate operation matches its bytes"
    );
    let allocation = state.allocation();
    assert_eq!(
        allocation.recovery_generation, state.allocation_generation,
        "allocation generation matches its bytes"
    );
    assert_eq!(
        allocation.highest_epoch, state.highest_epoch,
        "allocation high-water mark matches its bytes"
    );
    assert!(
        matches!(state.leader, 1 | 2),
        "the modeled control plane has exactly two coordinator identities"
    );
    // A withheld installation acknowledgment stays pending until the branch
    // store exposes exactly the intended successor, and a later successor never
    // retroactively confirms it. Every entry is independently checked: one
    // exact successor per exercised revision.
    for (key, pending) in &state.pending_install {
        assert_eq!(
            *key,
            pending.revision.get(),
            "a pending installation is keyed by its exact successor revision"
        );
        assert_eq!(
            pending.owner,
            owner_for(&pending.grant),
            "a pending installation carries its exact grant"
        );
        let observed = PublicationPointer::decode(&pending.pointer_bytes, shard)
            .expect("the pending successor is a canonical pointer");
        assert_eq!(observed.revision(), pending.revision);
        assert_eq!(
            observed.owner(),
            Some(pending.owner),
            "the pending successor installs the intended owner"
        );
        assert!(
            state.pointer.revision().get() >= pending.revision.get(),
            "the durable pointer never precedes an applied installation"
        );
        if state.pointer.revision() == pending.revision {
            assert_eq!(
                state.pointer.encode().expect("canonical pointer bytes"),
                pending.pointer_bytes,
                "an unresolved pending installation still names the durable successor"
            );
            assert_eq!(state.pointer.owner(), Some(pending.owner));
        } else {
            assert_ne!(
                state.pointer.encode().expect("canonical pointer bytes"),
                pending.pointer_bytes,
                "a later successor does not inherit the pending acknowledgment"
            );
        }
    }
    assert!(
        state.pending_install.len() <= 4,
        "the two-generation/two-epoch model admits at most four withheld installations"
    );
    // A proof fault only hides an intact canonical historical descriptor for a
    // generation a later pointer requires.
    if let Some(fault) = state.proof_fault {
        assert!(
            state.metadata.histories.contains_key(&fault.generation),
            "the application ledger survives the disposable proof fault"
        );
        assert!(
            state
                .pointer
                .committed()
                .is_some_and(|current| current.generation().get() > fault.generation),
            "a proof fault only hides required historical proof"
        );
    }

    // I1: the initial pointer keeps the exact empty generation-one domains. The
    // starting state additionally has the initial NORMAL gate; only the durable
    // gate write may precede the recovery barrier on an unchanged pointer.
    if state.pointer == PublicationPointer::initial(shard) {
        assert_eq!(state.allocation_generation, 1, "I1 allocation generation");
        assert_eq!(state.pointer.owner(), None, "I1 no owner");
        assert_eq!(state.pointer.committed(), None, "I1 no committed document");
        if previous.is_none() {
            assert_eq!(state.gate_phase, PHASE_NORMAL, "I1 NORMAL gate");
            assert_eq!(state.gate_operation, None, "I1 no gate operation");
        } else {
            assert!(
                matches!(state.gate_phase, PHASE_NORMAL | PHASE_FENCING),
                "I1 the initial pointer only admits a NORMAL or FENCING gate"
            );
        }
    }
    // I2: allocation epochs are bounded inside one recovery generation and a
    // committed descriptor survives owner installation unchanged.
    if let Some(high) = state.highest_epoch {
        assert!((1..=2).contains(&high), "I2 allocation epoch bound");
    }
    if let Some(previous) = previous {
        if previous.allocation_generation == state.allocation_generation
            && allocation.highest_epoch != previous.highest_epoch
        {
            let before = previous.highest_epoch.unwrap_or(0);
            let after = allocation.highest_epoch.unwrap_or(0);
            assert!(after >= before, "I2 allocation is monotone: {event:?}");
            assert_eq!(
                after,
                before + 1,
                "I2 a new grant advances the allocation exactly once: {event:?}"
            );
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
        // Every nonpublication transition preserves the committed winner and
        // never moves the pointer revision or recovery generation backwards.
        if !matches!(event, Event::PublishApplied | Event::PublishLostAck) {
            assert_eq!(
                previous.pointer.committed(),
                state.pointer.committed(),
                "a nonpublication transition preserves the committed descriptor: {event:?}"
            );
        }
        assert!(
            state.pointer.revision().get() >= previous.pointer.revision().get(),
            "the pointer revision is monotone: {event:?}"
        );
        assert!(
            state.pointer.recovery_generation().get()
                >= previous.pointer.recovery_generation().get(),
            "the recovery generation is monotone: {event:?}"
        );
        assert!(
            state.allocation_generation >= previous.allocation_generation,
            "the allocation generation is monotone: {event:?}"
        );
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
        assert_eq!(
            state.leader, 2,
            "I5 failover elects the typed successor coordinator"
        );
    }
    // I6: the gate write alone never rewrites the pointer.
    if event == Event::WriteFencingGate
        && let Some(previous) = previous
    {
        assert_eq!(
            previous.pointer, state.pointer,
            "I6 a durable FENCING gate never rewrites CURRENT"
        );
        assert_eq!(state.gate_phase, PHASE_FENCING);
        assert_eq!(
            gate.effective_generation,
            state.pointer.recovery_generation().get(),
            "I6 a FENCING gate keeps the source generation"
        );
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
        assert_eq!(state.gate_phase, PHASE_FENCING);
        assert_eq!(
            gate.effective_generation,
            previous.pointer.recovery_generation().get(),
            "I6 Begin keeps the source generation"
        );
        assert_eq!(
            state.pointer.revision().get(),
            previous.pointer.revision().get() + 1,
            "I6 Begin advances exactly one pointer revision"
        );
        let expected_operation =
            RecoveryOperationId::from_source(previous.pointer.recovery_generation())
                .expect("checked recovery successor");
        assert_eq!(
            state.pointer.recovery_operation(),
            Some(expected_operation),
            "I6 Begin retains the exact recovery operation"
        );
        if previous.gate_phase == PHASE_FENCING {
            assert_eq!(
                previous.gate_operation,
                Some(*expected_operation.as_bytes()),
                "the durable FENCING gate names the exact operation"
            );
            assert_eq!(
                state.gate_operation, previous.gate_operation,
                "I6 Begin rewrites no durable gate operation"
            );
            assert_eq!(
                state.gate_bytes, previous.gate_bytes,
                "I6 Begin from an existing FENCING gate preserves its exact bytes"
            );
        } else {
            assert_eq!(
                previous.gate_operation, None,
                "a NORMAL predecessor admits Begin without a bound operation"
            );
            assert_eq!(
                state.gate_operation,
                Some(*expected_operation.as_bytes()),
                "Begin establishes the matching durable FENCING gate"
            );
        }
        assert_eq!(
            state.allocation_bytes, previous.allocation_bytes,
            "I6 Begin rewrites no allocation bytes"
        );
        assert_eq!(
            state.barrier_owner,
            previous.pointer.owner(),
            "I6 Begin retains the pre-barrier owner for the denial probe"
        );
    }
    if event == Event::ObserveInstall
        && let Some(previous) = previous
    {
        assert_eq!(
            previous.pointer, state.pointer,
            "an install observation never rewrites CURRENT"
        );
        assert_eq!(previous.gate_bytes, state.gate_bytes);
        assert_eq!(previous.allocation_bytes, state.allocation_bytes);
        assert!(
            !previous.pending_install.is_empty(),
            "an observation resolves an outstanding pending installation"
        );
        // Exactly one real observation removes exactly its unique matching
        // successor and preserves every mismatched pending installation.
        assert_eq!(
            state.pending_install.len() + 1,
            previous.pending_install.len(),
            "an observation resolves exactly its one matching successor"
        );
        let mut removed = Vec::new();
        for (key, pending) in &previous.pending_install {
            match state.pending_install.get(key) {
                Some(retained) => assert_eq!(
                    retained, pending,
                    "an observation never rewrites an unresolved pending installation"
                ),
                None => removed.push(*key),
            }
        }
        assert_eq!(
            removed,
            vec![state.pointer.revision().get()],
            "the resolved entry is the successor the durable pointer names"
        );
    }
    if event == Event::InstallLostAck
        && let Some(previous) = previous
    {
        assert_ne!(
            state.pointer, previous.pointer,
            "a lost installation acknowledgment applied a changed successor"
        );
        assert_eq!(
            state.pending_install.len(),
            previous.pending_install.len() + 1,
            "a withheld installation acknowledgment adds exactly one pending record"
        );
        for (key, pending) in &previous.pending_install {
            assert_eq!(
                state.pending_install.get(key),
                Some(pending),
                "a second lost installation acknowledgment never replaces an unresolved one"
            );
        }
        let recorded = state
            .pending_install
            .get(&state.pointer.revision().get())
            .expect("a withheld installation acknowledgment records its exact successor");
        assert_eq!(
            recorded.pointer_bytes,
            state.pointer.encode().expect("canonical pointer bytes"),
            "the pending record is the exact durable successor"
        );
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
        assert_eq!(
            gate.effective_generation, state.allocation_generation,
            "I6 a NORMAL gate names the target generation"
        );
        assert!(
            state.allocation().is_empty(),
            "I6 reopen resets the target allocation domain"
        );
        assert_eq!(state.barrier_owner, None);
    }
    if state.pointer.state() == PointerState::Recovering {
        assert_ne!(
            state.gate_phase, PHASE_NORMAL,
            "I6 recovering gate is closed"
        );
    }

    // Every tracked attempt keeps its exact durable intent, and only exact
    // current/historical proofs are recorded as confirmations.
    for attempt in state
        .outstanding
        .values()
        .chain(state.confirmed.iter())
        .chain(state.unconfirmed.iter())
    {
        let key = (
            attempt.generation(),
            *attempt.intent.publication_id().as_bytes(),
        );
        assert_eq!(
            state.metadata.intents.get(&key),
            Some(&attempt.intent),
            "every modeled attempt has its exact durable QINT"
        );
        assert_eq!(
            attempt.target(),
            attempt.intent.committed().expect("derived descriptor"),
            "the committed descriptor is derived from the canonical QINT"
        );
        if attempt.applied() {
            // A pending attempt whose exact historical proof is temporarily
            // unavailable stays unconfirmed; only its reached generation is
            // asserted here. Newly recorded confirmations are checked below.
            assert!(
                state
                    .pointer
                    .committed()
                    .is_some_and(|current| current.generation().get() >= attempt.generation()),
                "an applied attempt's generation was durably reached"
            );
        }
    }
    for attempt in &state.confirmed {
        assert!(
            exact_confirmation(state, attempt),
            "confirmed attempts are exactly current or historical"
        );
    }
    for attempt in &state.unconfirmed {
        assert!(
            !exact_confirmation(state, attempt),
            "definitive nonconfirmations are never the committed descriptor"
        );
    }
    for attempt in state.outstanding.values() {
        if !attempt.applied() {
            let next = state
                .pointer
                .committed()
                .map_or(1, |current| current.generation().get() + 1);
            assert!(
                attempt.generation() <= next,
                "a nonapplied candidate never targets a future generation"
            );
        }
    }
    // A QHIS record is only ever written for a generation the branch has
    // already reached; a withheld or lost-acknowledged publication still
    // preserves the current predecessor before its CAS.
    for generation_value in state.metadata.histories.keys() {
        assert!(
            state
                .pointer
                .committed()
                .is_some_and(|current| current.generation().get() >= *generation_value),
            "history never names an unreached committed generation"
        );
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

fn manifest_descriptor(generation_value: u64, publication_byte: u8) -> ContentDescriptor {
    ContentDescriptor::of(
        format!("model-manifest-{generation_value}-{publication_byte}").as_bytes(),
    )
}

fn base_of(current: Option<CommittedGeneration>) -> RemoteBaseGeneration {
    match current {
        None => RemoteBaseGeneration::Empty,
        Some(current) => RemoteBaseGeneration::Committed(
            RemoteGeneration::new(current.generation().get(), current.manifest())
                .expect("committed base generation"),
        ),
    }
}

fn candidate_for(generation_value: u64, publication_byte: u8) -> RemoteGeneration {
    RemoteGeneration::new(
        generation_value,
        manifest_descriptor(generation_value, publication_byte),
    )
    .expect("valid candidate generation")
}

/// A structurally valid next committed generation for pure denied-transition
/// probes. It is never persisted, confirmed or reconciled, and both descriptors
/// are canonical SHA-256 content descriptors.
fn denial_candidate(
    current: Option<CommittedGeneration>,
    publication_byte: u8,
) -> CommittedGeneration {
    let generation_value = current.map_or(1, |current| current.generation().get() + 1);
    CommittedGeneration::new(
        generation(generation_value),
        manifest_descriptor(generation_value, publication_byte),
        publication(publication_byte),
        ContentDescriptor::of(
            format!("model-denied-intent-{generation_value}-{publication_byte}").as_bytes(),
        ),
    )
    .expect("valid next committed generation")
}

/// Whether the branch's durable allocation already belongs to the current
/// desired writer incarnation, so an installation replays it instead of
/// allocating a new epoch.
fn installable_grant(state: &ModelState) -> bool {
    state
        .allocation()
        .grant
        .as_ref()
        .is_some_and(|record| record.incarnation == state.writer_incarnation)
}

/// Build one exact publication attempt from the branch's current pointer and
/// installed owner.
fn attempt_for(
    state: &ModelState,
    owner: InstalledOwner,
    publication_byte: u8,
    ack: Ack,
) -> Attempt {
    let current = state.pointer.committed();
    let generation_value = current.map_or(1, |current| current.generation().get() + 1);
    let attempt = PublishAttempt::new(
        state.pointer.shard(),
        state.pointer.recovery_generation(),
        owner.grant_id(),
        state.pointer.revision(),
        base_of(current),
        candidate_for(generation_value, publication_byte),
        publication(publication_byte),
    )
    .expect("valid publication attempt");
    let intent = PublicationIntent::new(attempt, owner).expect("valid publication intent");
    Attempt { intent, ack }
}

fn hold_intent(state: &mut ModelState, attempt: &Attempt) {
    if let Some(current) = state.pointer.committed() {
        state.metadata.histories.insert(
            current.generation().get(),
            PublicationHistory::new(state.pointer.shard(), current)
                .expect("valid publication history"),
        );
    }
    state.metadata.intents.insert(
        (
            attempt.generation(),
            *attempt.intent.publication_id().as_bytes(),
        ),
        attempt.intent.clone(),
    );
}

async fn next_state(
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
            let mut branch = Branch::open(
                world,
                &state.pointer,
                &state.gate_bytes,
                &state.allocation_bytes,
                state.writer_incarnation,
                state.leader,
            )
            .await;
            let (before_allocation, before_version) = branch.allocation();
            let before_revision = branch.etcd_revision();
            let before_transactions = branch.grant_txn_calls();
            let grant = branch
                .allocate()
                .await
                .expect("an open NORMAL gate admits allocation");
            let (after_allocation, after_version) = branch.allocation();
            let transactions = branch.grant_txn_calls() - before_transactions;

            // The decoded durable record and the returned grant are one fact.
            assert_eq!(grant.shard(), shard);
            assert_eq!(
                grant.recovery_generation(),
                recovery(state.allocation_generation)
            );
            assert_eq!(
                grant.incarnation().get(),
                state.writer_incarnation,
                "the durable grant carries the current desired incarnation"
            );
            assert_eq!(grant.node_id(), NodeId::new(1).unwrap());
            assert_eq!(
                after_allocation.recovery_generation,
                state.allocation_generation
            );
            // The durable record and the returned grant are the same binding.
            let record = after_allocation
                .grant
                .as_ref()
                .expect("a populated allocation record");
            assert_eq!(record.node, grant.node_id().get());
            assert_eq!(record.incarnation, grant.incarnation().get());
            assert_eq!(
                record.assignment_revision,
                grant.assignment_revision().get()
            );
            assert_eq!(record.schema_version, grant.schema_version().get());
            assert_eq!(&record.schema_sha, grant.schema_sha());
            assert_eq!(record.routing_shard_count, grant.routing().shard_count());
            assert_eq!(record.routing_hash_tag, grant.routing().hash_tag());
            assert_eq!(record.routing_version, grant.routing().routing_version());
            assert_eq!(
                after_allocation.highest_epoch,
                Some(grant.epoch().get()),
                "the durable high-water mark is the returned grant epoch"
            );

            let expected_epoch = state.highest_epoch.map_or(1, |high| high + 1);
            if grant.epoch().get() == expected_epoch {
                assert_eq!(
                    transactions, 1,
                    "a new grant commits exactly one allocation transaction"
                );
                assert_eq!(
                    after_version,
                    before_version + 1,
                    "a new grant advances the allocation MVCC version exactly once"
                );
                assert!(
                    branch.etcd_revision() > before_revision,
                    "a new grant writes the durable allocation"
                );
                assert_eq!(
                    grant.epoch().get(),
                    state.highest_epoch.map_or(1, |high| high + 1)
                );
                assert_eq!(
                    branch.pointer_bytes(),
                    state.pointer.encode().unwrap(),
                    "allocation never rewrites CURRENT"
                );
                next.highest_epoch = Some(grant.epoch().get());
                next.allocation_bytes = branch.allocation_bytes();
                reached.new_grant = true;
                if state.leader == 2 && state.writer_incarnation == 2 {
                    // The post-failover coordinator drives the real allocation
                    // of a new grant for the restarted writer.
                    assert_eq!(grant.incarnation().get(), 2);
                    reached.leader_two_allocation = true;
                }
                return Some(next);
            }
            // An exact replay: the same durable grant and no transaction.
            assert_eq!(
                Some(grant.epoch().get()),
                state.highest_epoch,
                "an exact replay returns the current high-water grant"
            );
            assert_eq!(
                transactions, 0,
                "an exact replay writes no grant transaction"
            );
            assert_eq!(
                after_version, before_version,
                "an exact replay keeps the allocation MVCC version"
            );
            assert_eq!(
                after_allocation, before_allocation,
                "an exact replay returns the durable allocation"
            );
            assert_eq!(branch.etcd_revision(), before_revision);
            assert_eq!(branch.allocation_bytes(), state.allocation_bytes);
            reached.grant_replay = true;
            None
        }
        Event::InstallApplied | Event::InstallLostAck | Event::InstallNotApplied => {
            if closed {
                return None;
            }
            let high = state.highest_epoch?;
            if !installable_grant(state) {
                return None;
            }
            let mut branch = Branch::open(
                world,
                &state.pointer,
                &state.gate_bytes,
                &state.allocation_bytes,
                state.writer_incarnation,
                state.leader,
            )
            .await;
            let before_transactions = branch.grant_txn_calls();
            let grant = branch
                .allocate()
                .await
                .expect("the durable grant replays under the open gate");
            assert_eq!(
                grant.epoch().get(),
                high,
                "installation uses the current durable grant"
            );
            assert_eq!(
                branch.grant_txn_calls() - before_transactions,
                0,
                "installation replays the durable grant without a new transaction"
            );
            assert_eq!(
                branch.allocation_bytes(),
                state.allocation_bytes,
                "the durable allocation is unchanged by the replay"
            );
            let proposed = owner_for(&grant);
            let transition = state
                .pointer
                .install_owner(
                    state.pointer.revision(),
                    shard,
                    state.pointer.recovery_generation(),
                    proposed,
                )
                .expect("the current grant is a valid installation");
            if event == Event::InstallNotApplied {
                // Only a proposed successor can be withheld as a nonapplied
                // submission; an exact replay has no replacement to lose.
                if matches!(transition, Transition::Changed(_)) {
                    reached.install_not_applied = true;
                }
                return None;
            }
            let before_cas = branch.raw.conditional_write_calls();
            let before_revision = branch.etcd_revision();
            let before_version = branch.pointer_version().await;
            let installed = branch
                .install(grant.grant_id())
                .await
                .expect("the open NORMAL gate admits installation");
            let cas = branch.raw.conditional_write_calls() - before_cas;
            let after_version = branch.pointer_version().await;
            assert_eq!(installed.owner(), proposed);
            assert_eq!(
                branch.etcd_revision(),
                before_revision,
                "installation writes no etcd record"
            );
            // Effects are qualified by the pure successor: a takeover witness
            // requires a changed owner, one forwarded CAS and exactly one
            // revision; an exact replay requires none of them.
            let (pointer, changed_owner) = match transition {
                Transition::Changed(pointer) => {
                    assert_eq!(cas, 1, "a changed installation submits one exact-token CAS");
                    assert_eq!(
                        installed.revision().get(),
                        state.pointer.revision().get() + 1,
                        "the installed revision matches the pure successor"
                    );
                    assert_ne!(
                        Some(installed.owner()),
                        state.pointer.owner(),
                        "a changed installation installs a different owner"
                    );
                    assert_ne!(
                        after_version, before_version,
                        "a changed installation advances the provider token"
                    );
                    (pointer, true)
                }
                Transition::Unchanged => {
                    assert_eq!(cas, 0, "an exact replay submits no provider CAS");
                    assert_eq!(
                        installed.revision().get(),
                        state.pointer.revision().get(),
                        "the replayed revision is the current one"
                    );
                    assert_eq!(
                        Some(installed.owner()),
                        state.pointer.owner(),
                        "an exact replay observes the installed owner"
                    );
                    assert_eq!(
                        after_version, before_version,
                        "an exact replay keeps the provider token"
                    );
                    (state.pointer, false)
                }
            };
            assert_eq!(
                branch.pointer_bytes(),
                pointer.encode().unwrap(),
                "the operational installation is the pure successor"
            );
            next.pointer = pointer;
            if changed_owner {
                assert_eq!(
                    next.pointer.revision().get(),
                    state.pointer.revision().get() + 1,
                    "a changed installation advances exactly one revision"
                );
                assert_ne!(
                    next.pointer.owner(),
                    state.pointer.owner(),
                    "a changed installation changes the installed owner"
                );
                if state.outstanding.values().next().is_some() {
                    reached.install_while_pending = true;
                }
                if state.pointer.committed().is_some() {
                    reached.publish_then_install = true;
                }
                if event == Event::InstallLostAck {
                    reached.lost_ack = true;
                    let key = pointer.revision().get();
                    let replaced = next.pending_install.insert(
                        key,
                        PendingInstall {
                            grant,
                            owner: installed.owner(),
                            pointer_bytes: pointer.encode().expect("canonical pointer bytes"),
                            revision: pointer.revision(),
                        },
                    );
                    assert!(
                        replaced.is_none(),
                        "a lost acknowledgment never overwrites an unresolved installation"
                    );
                    assert!(
                        next.pending_install.len() <= 4,
                        "the two-generation/two-epoch model admits at most four withheld installations"
                    );
                    if next.pending_install.len() > 1 {
                        reached.multiple_pending_installs = true;
                    }
                }
            } else {
                reached.install_replay = true;
                assert!(
                    !reached.install_while_pending,
                    "an exact replay is never a takeover witness"
                );
                assert!(
                    !reached.publish_then_install,
                    "an exact replay never marks publish-then-install"
                );
                assert!(
                    !reached.lost_ack,
                    "an exact replay is never a lost installation acknowledgment"
                );
                if event == Event::InstallLostAck {
                    // An exact replay replaces nothing, so there is no applied
                    // installation whose acknowledgment could be withheld and
                    // no lost-ack record is created.
                    assert_eq!(
                        next.pending_install, state.pending_install,
                        "an exact owner replay creates no lost-ack installation record"
                    );
                    return None;
                }
            }
            Some(next)
        }
        Event::ObserveInstall => {
            if state.pending_install.is_empty() {
                return None;
            }
            let branch = Branch::open(
                world,
                &state.pointer,
                &state.gate_bytes,
                &state.allocation_bytes,
                state.writer_incarnation,
                state.leader,
            )
            .await;
            let before_etcd = branch.etcd_revision();
            let before_pointer = branch.pointer_bytes();
            let before_gate = branch.gate_bytes();
            let before_allocation = branch.allocation_bytes();
            let before_reads = branch.raw.versioned_read_calls();
            let before_mutations = (
                branch.raw.put_calls(),
                branch.raw.delete_calls(),
                branch.raw.conditional_write_calls(),
            );
            let key = pointer_key(shard).expect("canonical pointer key");
            let observed = branch
                .raw
                .read_versioned(&key, &metadata_store_limits())
                .await
                .expect("the branch store exposes its authoritative pointer");
            assert!(
                branch.raw.versioned_read_calls() > before_reads,
                "observation performs the real versioned authority read"
            );
            assert_eq!(
                (
                    branch.raw.put_calls(),
                    branch.raw.delete_calls(),
                    branch.raw.conditional_write_calls()
                ),
                before_mutations,
                "observation never writes or deletes an object"
            );
            assert_eq!(
                branch.etcd_revision(),
                before_etcd,
                "observation writes no etcd record"
            );
            assert_eq!(branch.pointer_bytes(), before_pointer, "QPUB unchanged");
            assert_eq!(branch.gate_bytes(), before_gate, "the gate is unchanged");
            assert_eq!(
                branch.allocation_bytes(),
                before_allocation,
                "the allocation record is unchanged"
            );
            let observed_pointer = PublicationPointer::decode(&observed.bytes, shard)
                .expect("the observed pointer is canonical");
            assert_eq!(
                observed_pointer.encode().expect("canonical pointer bytes"),
                observed.bytes,
                "the observed pointer round-trips byte-for-byte"
            );
            // Compare the one real observation against every exact pending
            // successor. Revisions are unique, so at most one entry matches.
            let mut matches = Vec::new();
            for (key, pending) in &state.pending_install {
                assert!(
                    observed_pointer.revision().get() >= pending.revision.get(),
                    "the durable pointer never precedes a pending installation"
                );
                if pending.matches(observed_pointer.revision(), &observed.bytes) {
                    matches.push(*key);
                } else {
                    assert_ne!(
                        observed.bytes, pending.pointer_bytes,
                        "a mismatched observation never confirms a pending installation"
                    );
                }
            }
            assert!(
                matches.len() <= 1,
                "at most one pending installation can name the observed revision"
            );
            let Some(matched) = matches.first() else {
                // No pending successor matches this authoritative observation:
                // the earlier record stays pending because a later owner is not
                // a historical installation receipt.
                assert_eq!(
                    next.pending_install, state.pending_install,
                    "an unmatched observation resolves no pending installation"
                );
                reached.install_observation_mismatch = true;
                return None;
            };
            let pending = state
                .pending_install
                .get(matched)
                .expect("the matched pending installation");
            assert_eq!(
                observed_pointer.owner(),
                Some(pending.owner),
                "the resolved observation names the intended owner"
            );
            assert_eq!(
                next.pending_install.remove(matched),
                Some(pending.clone()),
                "exactly the observed successor stops being pending"
            );
            assert_eq!(
                next.pending_install.len() + 1,
                state.pending_install.len(),
                "one observation resolves exactly one pending installation"
            );
            reached.install_observed = true;
            Some(next)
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
            if state.outstanding.contains_key(&owner.grant_id()) {
                // At most one outstanding candidate per writer identity.
                return None;
            }
            let publication_byte = 0xa0u8.wrapping_add(state.attempt_count);
            let attempt = attempt_for(
                state,
                owner,
                publication_byte,
                match event {
                    Event::PublishApplied => Ack::Applied,
                    Event::PublishLostAck => Ack::AppliedAckLost,
                    _ => Ack::NotApplied,
                },
            );
            let target = attempt.target();
            next.attempt_count = state.attempt_count.wrapping_add(1);
            hold_intent(&mut next, &attempt);

            let proposed = state.pointer.publish_generation(
                state.pointer.revision(),
                shard,
                state.pointer.recovery_generation(),
                owner,
                current,
                target,
            );
            if event == Event::PublishNotApplied {
                assert!(
                    matches!(proposed, Ok(Transition::Changed(_))),
                    "the withheld publication would advance the pointer"
                );
                reached.publish_not_applied = true;
                next.outstanding.insert(attempt.grant_id(), attempt);
                return Some(next);
            }
            let pointer = match proposed {
                Ok(Transition::Changed(pointer)) => pointer,
                other => panic!("the publication is a valid successor: {other:?}"),
            };
            next.pointer = pointer;
            if event == Event::PublishLostAck {
                reached.lost_ack = true;
                next.outstanding.insert(attempt.grant_id(), attempt);
                return Some(next);
            }
            // An applied and acknowledged publication confirms only through
            // the exact read-only reconciliation the publisher performs.
            let result = run_reconcile(&next, &attempt.intent).await;
            let mut observed = Reached::default();
            apply_reconcile(&mut next, &attempt, &result, &mut observed, true);
            merge_reached(reached, &observed);
            assert_eq!(
                observed_verdict(&result),
                Verdict::CommittedCurrent,
                "an applied and acknowledged publication is exactly current"
            );
            Some(next)
        }
        Event::RestartWriter => {
            if state.writer_incarnation != 1 || state.highest_epoch != Some(1) {
                return None;
            }
            next.writer_incarnation = 2;
            Some(next)
        }
        Event::LoseLeadership => {
            // Both the superseded and the successor coordinator must have a
            // valid, already durable grant operation to submit, so the only
            // difference between their calls is leadership.
            if state.leader != 1
                || closed
                || state.pointer.state() != PointerState::Normal
                || state.highest_epoch.is_none()
                || !installable_grant(state)
            {
                return None;
            }
            let high = state.highest_epoch.expect("a durable grant epoch");
            let mut branch = Branch::open(
                world,
                &state.pointer,
                &state.gate_bytes,
                &state.allocation_bytes,
                state.writer_incarnation,
                state.leader,
            )
            .await;
            // Pre-expiry: the live leader-1 branch replays the exact durable
            // grant with no new allocation transaction.
            let before_transactions = branch.grant_txn_calls();
            let grant = branch
                .allocate()
                .await
                .expect("the live leader replays its exact durable grant");
            assert_eq!(
                grant.epoch().get(),
                high,
                "the pre-expiry replay returns the current durable grant"
            );
            assert_eq!(
                branch.grant_txn_calls(),
                before_transactions,
                "the pre-expiry replay submits no grant transaction"
            );
            assert_eq!(
                branch.allocation_bytes(),
                state.allocation_bytes,
                "the pre-expiry replay keeps the durable allocation"
            );
            assert_eq!(
                branch.pointer_bytes(),
                state.pointer.encode().expect("canonical pointer bytes"),
                "the pre-expiry replay never rewrites CURRENT"
            );

            // Expire only the actual observed leader lease, then elect the
            // typed successor coordinator over the same connector.
            let lease = branch
                .model
                .lock()
                .unwrap()
                .current(&leader_key())
                .expect("the live branch leader record")
                .lease;
            assert_ne!(lease, 0, "the elected leader record is lease-attached");
            branch.model.lock().unwrap().expire(lease);
            assert!(
                branch
                    .model
                    .lock()
                    .unwrap()
                    .current(&leader_key())
                    .is_none(),
                "the expired leader lease removes the leader record"
            );
            let mut successor =
                CoordinatorDriver::new(branch.connector.clone(), CoordinatorId::new(2).unwrap());
            let tick = successor
                .tick()
                .await
                .expect("the successor coordinator election");
            assert!(
                matches!(tick, CoordinatorTick::Acquired { term } if term.get() >= 2),
                "the successor coordinator is elected at a higher term"
            );

            // The replaced leader's still-valid grant operation is typed-ly
            // denied and changes no authoritative record or provider object.
            let image = model_image(&branch.model.lock().unwrap());
            let pointer_before = branch.pointer_bytes();
            let version_before = branch.pointer_version().await;
            let allocation_before = branch.allocation();
            let gate_before = branch.gate();
            let transactions_before = branch.grant_txn_calls();
            let mutations_before = (
                branch.raw.put_calls(),
                branch.raw.delete_calls(),
                branch.raw.conditional_write_calls(),
            );
            let stale = branch
                .allocate()
                .await
                .expect_err("the replaced coordinator is denied its grant operation");
            assert_eq!(
                stale,
                ControlError::NotLeader,
                "a superseded leader returns the exact typed denial"
            );
            assert_eq!(
                branch.grant_txn_calls(),
                transactions_before,
                "the stale leader submits no grant transaction"
            );
            assert_eq!(
                branch.pointer_bytes(),
                pointer_before,
                "the stale leader never rewrites CURRENT"
            );
            assert_eq!(
                branch.pointer_version().await,
                version_before,
                "the stale leader keeps the QPUB provider token"
            );
            assert_eq!(
                branch.allocation(),
                allocation_before,
                "the stale leader keeps the durable allocation"
            );
            assert_eq!(
                branch.gate(),
                gate_before,
                "the stale leader keeps the durable gate bytes and MVCC version"
            );
            assert_eq!(
                (
                    branch.raw.put_calls(),
                    branch.raw.delete_calls(),
                    branch.raw.conditional_write_calls()
                ),
                mutations_before,
                "the stale leader mutates no provider object"
            );
            assert_eq!(
                model_image(&branch.model.lock().unwrap()),
                image,
                "the stale leader writes no etcd record"
            );

            // The successor replays the same durable grant without mutation.
            let replay = successor
                .allocate_writer_grant(shard, &branch.raw)
                .await
                .expect("the successor replays the durable grant");
            assert_eq!(replay, grant, "the successor observes the same grant");
            assert_eq!(
                branch.grant_txn_calls(),
                transactions_before,
                "the successor replay submits no grant transaction"
            );
            assert_eq!(
                branch.allocation(),
                allocation_before,
                "the successor replay keeps the durable allocation"
            );
            assert_eq!(
                branch.pointer_bytes(),
                pointer_before,
                "the successor replay never rewrites CURRENT"
            );
            assert_eq!(
                model_image(&branch.model.lock().unwrap()),
                image,
                "the successor replay writes no etcd record"
            );
            reached.leader_failover = true;
            next.leader = 2;
            Some(next)
        }
        Event::WriteFencingGate => {
            if closed || state.pointer.state() != PointerState::Normal {
                return None;
            }
            let source = state.pointer.recovery_generation();
            if source.get() >= 2 {
                return None;
            }
            let operation = RecoveryOperationId::from_source(source).ok()?;
            let gate = RecoveryControl::operational(shard, PHASE_FENCING, *operation.as_bytes())
                .expect("valid FENCING gate");
            assert_eq!(gate.effective_generation, source.get());
            let bytes = gate.encode().expect("canonical gate bytes");
            assert_eq!(
                RecoveryControl::decode(&bytes).unwrap(),
                gate,
                "the durable FENCING gate round-trips"
            );
            next.gate_bytes = bytes;
            next.gate_phase = PHASE_FENCING;
            next.gate_operation = Some(*operation.as_bytes());
            reached.fencing_gate = true;
            Some(next)
        }
        Event::BeginRecovery => {
            if state.pointer.state() != PointerState::Normal {
                return None;
            }
            let source = state.pointer.recovery_generation();
            if source.get() >= 2 {
                return None;
            }
            let operation = RecoveryOperationId::from_source(source).ok()?;
            let expected_gate =
                RecoveryControl::operational(shard, PHASE_FENCING, *operation.as_bytes())
                    .expect("valid FENCING gate");
            let gate_bytes = match state.gate_phase {
                PHASE_NORMAL => expected_gate.encode().expect("canonical gate bytes"),
                PHASE_FENCING => {
                    // The already-durable interruption point must name exactly
                    // this operation, source generation and target.
                    assert_eq!(
                        state.gate_operation,
                        Some(*operation.as_bytes()),
                        "the durable FENCING gate names the exact recovery operation"
                    );
                    assert_eq!(
                        state.gate().effective_generation,
                        source.get(),
                        "the durable FENCING gate keeps the source generation"
                    );
                    assert_eq!(
                        state.gate_bytes,
                        expected_gate.encode().expect("canonical gate bytes"),
                        "the durable FENCING gate image is exact"
                    );
                    state.gate_bytes.clone()
                }
                _ => return None,
            };
            let transition =
                state
                    .pointer
                    .begin_recovery(state.pointer.revision(), shard, source, operation);
            let pointer = match transition {
                Ok(Transition::Changed(pointer)) => pointer,
                other => {
                    panic!("Begin is a changed successor from an exact predecessor: {other:?}")
                }
            };
            assert_eq!(
                pointer.revision().get(),
                state.pointer.revision().get() + 1,
                "Begin advances exactly one pointer revision"
            );
            assert_eq!(
                pointer.recovery_generation(),
                operation.target(),
                "Begin targets the checked successor generation"
            );
            assert_eq!(pointer.owner(), None, "Begin fences the prior owner");
            assert_eq!(
                pointer.recovery_operation(),
                Some(operation),
                "Begin retains the exact operation"
            );
            assert_eq!(
                pointer.committed(),
                state.pointer.committed(),
                "Begin preserves the committed descriptor"
            );
            assert_eq!(pointer.state(), PointerState::Recovering);
            let fenced_predecessor = state.gate_phase == PHASE_FENCING;
            next.pointer = pointer;
            next.gate_bytes = gate_bytes;
            next.gate_phase = PHASE_FENCING;
            next.gate_operation = Some(*operation.as_bytes());
            next.verified = false;
            next.barrier_owner = state.pointer.owner();
            if fenced_predecessor {
                assert_eq!(
                    next.gate_bytes, state.gate_bytes,
                    "Begin from an existing FENCING gate rewrites no gate bytes"
                );
                assert_eq!(
                    next.allocation_bytes, state.allocation_bytes,
                    "Begin from an existing FENCING gate rewrites no allocation bytes"
                );
                reached.fenced_begin = true;
            }
            Some(next)
        }
        Event::PureOperationMismatch => {
            // The pure `PublicationPointer` operation guard, kept under an
            // accurate name: the durable gate already names the correct
            // operation, so only the pointer's source/target-pair binding can
            // reject the call. The durable-gate comparison itself is exercised
            // through the authorized successor recovery call in real R5.
            if state.gate_phase != PHASE_FENCING || state.pointer.state() != PointerState::Normal {
                return None;
            }
            let source = state.pointer.recovery_generation();
            let correct = RecoveryOperationId::from_source(source).ok()?;
            let foreign_source = source.get().checked_add(1).map(recovery)?;
            let foreign = RecoveryOperationId::from_source(foreign_source).ok()?;
            assert_ne!(correct, foreign);
            assert_eq!(
                state.gate_operation,
                Some(*correct.as_bytes()),
                "the durable predecessor gate names the local operation"
            );
            let before_pointer = state.pointer.encode().expect("canonical pointer bytes");
            let before_gate = state.gate_bytes.clone();
            let error = state
                .pointer
                .begin_recovery(state.pointer.revision(), shard, source, foreign)
                .expect_err("a foreign operation identity never begins recovery");
            assert_eq!(
                error,
                PublicationError::OperationMismatch,
                "the pure pointer operation guard reports OperationMismatch"
            );
            assert_eq!(
                state.pointer.encode().expect("canonical pointer bytes"),
                before_pointer,
                "a rejected Begin leaves the pointer unchanged"
            );
            assert_eq!(
                state.gate_bytes, before_gate,
                "a rejected Begin leaves the durable gate unchanged"
            );
            assert_eq!(state.pointer.state(), PointerState::Normal);
            reached.pure_operation_guard = true;
            None
        }
        Event::VerifyPostBarrier => {
            if state.pointer.state() != PointerState::Recovering || state.verified {
                return None;
            }
            next.verified = true;
            Some(next)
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
            let gate = RecoveryControl::operational(shard, PHASE_NORMAL, *operation.as_bytes())
                .expect("valid NORMAL gate");
            assert_eq!(
                gate.effective_generation,
                pointer.recovery_generation().get()
            );
            next.pointer = pointer;
            next.gate_bytes = gate.encode().expect("canonical gate bytes");
            next.gate_phase = PHASE_NORMAL;
            next.gate_operation = Some(*operation.as_bytes());
            next.allocation_generation = pointer.recovery_generation().get();
            next.allocation_bytes = GrantAllocation::empty(shard, next.allocation_generation)
                .encode()
                .expect("canonical allocation bytes");
            next.highest_epoch = None;
            next.verified = false;
            next.barrier_owner = None;
            reached.completed_recovery = true;
            Some(next)
        }
        Event::Reconcile => {
            let attempt = state
                .outstanding
                .values()
                .min_by_key(|attempt| (attempt.generation(), attempt.grant_id()))?
                .clone();
            let result = run_reconcile(state, &attempt.intent).await;
            let facts = state_facts(state, &attempt);
            // The shared boundary validates the complete result and then
            // performs every permitted update itself; the event performs no
            // collection mutation beforehand.
            apply_reconcile(&mut next, &attempt, &result, reached, true);
            // An unresolved or proof-unavailable attempt stays outstanding,
            // unconfirmed and never definitively rejected.
            if matches!(facts, Facts::Unresolved | Facts::ProofUnavailable) {
                assert!(
                    next.outstanding.contains_key(&attempt.grant_id()),
                    "a pending attempt remains outstanding"
                );
                assert!(
                    !next.confirmed.contains(&attempt),
                    "a pending attempt is never confirmed"
                );
                assert!(
                    !next.unconfirmed.contains(&attempt),
                    "a pending attempt is never a definitive nonconfirmation"
                );
            } else {
                assert!(
                    !next.outstanding.contains_key(&attempt.grant_id()),
                    "a definitively resolved attempt stops being outstanding"
                );
            }
            Some(next)
        }
        Event::ReconcileEarlier => {
            let attempt = state.confirmed.last()?.clone();
            let result = run_reconcile(state, &attempt.intent).await;
            let mut observed = Reached::default();
            apply_reconcile(&mut next, &attempt, &result, &mut observed, false);
            merge_reached(reached, &observed);
            match state_facts(state, &attempt) {
                Facts::Current => assert_eq!(
                    observed_verdict(&result),
                    Verdict::CommittedCurrent,
                    "a confirmed current attempt re-verifies as exactly current"
                ),
                Facts::Historical => assert_eq!(
                    observed_verdict(&result),
                    Verdict::CommittedHistorical,
                    "a confirmed historical attempt re-verifies from exact history"
                ),
                Facts::ProofUnavailable => assert!(
                    result.is_err(),
                    "unavailable proof never fabricates a definite outcome"
                ),
                other => panic!("an already confirmed attempt cannot become {other:?}"),
            }
            assert_eq!(
                next.confirmed, state.confirmed,
                "re-verifying a confirmed attempt fabricates no new confirmation"
            );
            assert_eq!(
                next.metadata, state.metadata,
                "re-verifying a confirmed attempt rewrites no metadata"
            );
            assert_eq!(
                next.pointer, state.pointer,
                "re-verification never rewrites CURRENT"
            );
            assert_eq!(
                next.outstanding, state.outstanding,
                "re-verification never resolves an attempt"
            );
            reached.reconcile_earlier = true;
            None
        }
        Event::ClosedAllocate => {
            if !closed || state.pointer.state() != PointerState::Normal {
                return None;
            }
            // Positive differential control: the identical branch with only the
            // durable gate restored to NORMAL admits the same operation, so the
            // rejection below is the closed-gate guard and not an earlier
            // pointer-state guard.
            let normal_gate = state.normal_gate_bytes();
            let mut normal = Branch::open(
                world,
                &state.pointer,
                &normal_gate,
                &state.allocation_bytes,
                state.writer_incarnation,
                state.leader,
            )
            .await;
            normal
                .allocate()
                .await
                .expect("the identical branch with a NORMAL gate admits allocation");

            let mut branch = Branch::open(
                world,
                &state.pointer,
                &state.gate_bytes,
                &state.allocation_bytes,
                state.writer_incarnation,
                state.leader,
            )
            .await;
            let before_revision = branch.etcd_revision();
            let before_transactions = branch.grant_txn_calls();
            let before_reads = branch.raw.get_calls();
            let before_pointer = branch.pointer_bytes();
            let before_version = branch.pointer_version().await;
            let before_gate = branch.gate_bytes();
            let before_allocation = branch.allocation_bytes();
            let error = branch
                .allocate()
                .await
                .expect_err("a durably FENCING gate rejects allocation");
            assert_eq!(
                error,
                ControlError::InvalidAuthority,
                "the closed-gate guard reports its typed authority error"
            );
            assert!(
                branch.raw.get_calls() > before_reads,
                "the denied allocation operation still read the QPUB first"
            );
            assert_eq!(
                branch.grant_txn_calls(),
                before_transactions,
                "a closed gate submits no grant transaction"
            );
            assert_eq!(
                branch.etcd_revision(),
                before_revision,
                "a closed gate writes no etcd record"
            );
            assert_eq!(branch.pointer_bytes(), before_pointer, "QPUB unchanged");
            assert_eq!(
                branch.pointer_version().await,
                before_version,
                "the QPUB token is unchanged"
            );
            assert_eq!(branch.gate_bytes(), before_gate, "the gate is unchanged");
            assert_eq!(
                branch.allocation_bytes(),
                before_allocation,
                "the allocation record is unchanged"
            );
            reached.closed_gate = true;
            reached.closed_allocate = true;
            None
        }
        Event::ClosedInstall => {
            if !closed || state.pointer.state() != PointerState::Normal {
                return None;
            }
            let high = state.highest_epoch?;
            if !installable_grant(state) {
                return None;
            }
            // Positive differential control: the same grant installs under the
            // NORMAL predecessor gate of this exact generation.
            let normal_gate = state.normal_gate_bytes();
            let mut normal = Branch::open(
                world,
                &state.pointer,
                &normal_gate,
                &state.allocation_bytes,
                state.writer_incarnation,
                state.leader,
            )
            .await;
            let grant = normal
                .allocate()
                .await
                .expect("the NORMAL gate replays the durable grant");
            assert_eq!(grant.epoch().get(), high);
            let installed = normal
                .install(grant.grant_id())
                .await
                .expect("the NORMAL gate admits the same installation");
            assert_eq!(installed.owner(), owner_for(&grant));

            let mut branch = Branch::open(
                world,
                &state.pointer,
                &state.gate_bytes,
                &state.allocation_bytes,
                state.writer_incarnation,
                state.leader,
            )
            .await;
            let before_revision = branch.etcd_revision();
            let before_cas = branch.raw.conditional_write_calls();
            let before_reads = branch.raw.versioned_read_calls();
            let before_pointer = branch.pointer_bytes();
            let before_version = branch.pointer_version().await;
            let before_allocation = branch.allocation_bytes();
            let error = branch
                .install(grant.grant_id())
                .await
                .expect_err("a durably FENCING gate rejects installation");
            assert_eq!(
                error,
                ControlError::InvalidAuthority,
                "the closed-gate guard reports its typed authority error"
            );
            assert!(
                branch.raw.versioned_read_calls() > before_reads,
                "the denied installation operation still read the QPUB first"
            );
            assert_eq!(
                branch.raw.conditional_write_calls(),
                before_cas,
                "a closed gate submits no provider CAS"
            );
            assert_eq!(
                branch.etcd_revision(),
                before_revision,
                "a closed gate writes no etcd record"
            );
            assert_eq!(branch.pointer_bytes(), before_pointer, "QPUB unchanged");
            assert_eq!(
                branch.pointer_version().await,
                before_version,
                "the QPUB token is unchanged"
            );
            assert_eq!(
                branch.allocation_bytes(),
                before_allocation,
                "the allocation record is unchanged"
            );
            reached.closed_gate = true;
            reached.closed_install = true;
            None
        }
        Event::ClosedPublish => {
            if !closed || state.pointer.state() != PointerState::Recovering {
                return None;
            }
            let owner = state.barrier_owner?;
            let before = state.pointer.encode().expect("canonical pointer bytes");
            let candidate = denial_candidate(state.pointer.committed(), 0xcf);
            let install_error = state
                .pointer
                .install_owner(
                    state.pointer.revision(),
                    shard,
                    state.pointer.recovery_generation(),
                    owner,
                )
                .expect_err("a RECOVERING pointer rejects installation");
            assert_eq!(
                install_error,
                PublicationError::InvalidState,
                "the recovering-pointer guard reports InvalidState"
            );
            let publish_error = state
                .pointer
                .publish_generation(
                    state.pointer.revision(),
                    shard,
                    state.pointer.recovery_generation(),
                    owner,
                    state.pointer.committed(),
                    candidate,
                )
                .expect_err("a RECOVERING pointer rejects publication");
            assert_eq!(
                publish_error,
                PublicationError::InvalidState,
                "the recovering-pointer guard reports InvalidState"
            );
            assert_eq!(
                state.pointer.encode().expect("canonical pointer bytes"),
                before,
                "rejected transitions leave the pointer unchanged"
            );
            reached.closed_gate = true;
            reached.closed_publish = true;
            None
        }
        Event::StaleGrant => {
            // A generation-two NORMAL pointer and allocation, with an actually
            // allocated generation-one epoch-two grant.
            if closed
                || state.pointer.state() != PointerState::Normal
                || state.allocation_generation != 2
                || state.highest_epoch.is_none()
            {
                return None;
            }
            let stale = &world.stale_grant;
            assert_eq!(stale.recovery_generation(), recovery(1));
            let stale_allocation =
                GrantAllocation::decode(&world.stale_grant_bytes).expect("canonical bytes");
            assert_eq!(stale_allocation.recovery_generation, 1);
            assert_eq!(stale_allocation.highest_epoch, Some(stale.epoch().get()));
            assert_ne!(
                stale.grant_id(),
                state
                    .allocation()
                    .grant
                    .as_ref()
                    .map(|record| GrantId::from_bytes(record.grant_id).unwrap())
                    .expect("the generation-two allocation is populated"),
                "the stale grant is not the current durable grant"
            );
            let before = state.pointer.encode().expect("canonical pointer bytes");
            let error = state
                .pointer
                .install_owner(
                    state.pointer.revision(),
                    shard,
                    stale.recovery_generation(),
                    owner_for(stale),
                )
                .expect_err("a generation-one grant never installs on a generation-two pointer");
            assert_eq!(
                error,
                PublicationError::RecoveryMismatch,
                "the stale generation reaches the recovery-generation guard"
            );
            assert_eq!(
                state.pointer.encode().expect("canonical pointer bytes"),
                before,
                "a stale grant leaves the pointer unchanged"
            );
            reached.stale_grant = true;
            None
        }
        Event::WrongOwner => {
            let owner = state.pointer.owner()?;
            if closed || state.pointer.state() != PointerState::Normal {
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
            .expect("a structurally valid different owner");
            assert_ne!(wrong, owner);
            // The candidate is derived from a real canonical QINT bound to the
            // different owner, so only the owner relationship is wrong.
            let generation_value = state
                .pointer
                .committed()
                .map_or(1, |current| current.generation().get() + 1);
            let attempt = PublishAttempt::new(
                shard,
                state.pointer.recovery_generation(),
                wrong.grant_id(),
                state.pointer.revision(),
                base_of(state.pointer.committed()),
                candidate_for(generation_value, 0xcf),
                publication(0xcf),
            )
            .expect("structurally valid wrong-owner attempt");
            let candidate = PublicationIntent::new(attempt, wrong)
                .expect("structurally valid wrong-owner intent")
                .committed()
                .expect("derived wrong-owner descriptor");
            let before = state.pointer.encode().expect("canonical pointer bytes");
            let error = state
                .pointer
                .publish_generation(
                    state.pointer.revision(),
                    shard,
                    state.pointer.recovery_generation(),
                    wrong,
                    state.pointer.committed(),
                    candidate,
                )
                .expect_err("a different owner never publishes");
            assert_eq!(
                error,
                PublicationError::OwnerMismatch,
                "the wrong-owner guard reports OwnerMismatch"
            );
            assert_eq!(
                state.pointer.encode().expect("canonical pointer bytes"),
                before,
                "a wrong owner leaves the pointer unchanged"
            );
            reached.wrong_owner = true;
            None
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
            assert_ne!(
                wrong.target(),
                state.pointer.recovery_generation(),
                "the wrong-source operation has a different target"
            );
            let before = state.pointer.encode().expect("canonical pointer bytes");
            let error = state
                .pointer
                .finish_recovery(state.pointer.revision(), shard, wrong)
                .expect_err("a mismatched recovery operation never finishes");
            assert_eq!(
                error,
                PublicationError::RecoveryMismatch,
                "the mismatched finish reaches the recovery-generation guard"
            );
            assert_eq!(
                state.pointer.encode().expect("canonical pointer bytes"),
                before,
                "a mismatched finish leaves the pointer unchanged"
            );
            reached.mismatched_operation = true;
            None
        }
    }
}

fn observed_verdict(result: &Result<ReconcileOutcome, MetadataError>) -> Verdict {
    match result {
        Ok(outcome) => verdict_of(*outcome),
        Err(error) => panic!("expected a reconciliation outcome, got {error:?}"),
    }
}

async fn explore(world: &AllocationWorld) -> Reached {
    let shard = world.shard;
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
    assert!(start.allocation().is_empty());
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
            // run against a valid preceding state and reach their owning
            // operation.
            let produced =
                std::panic::AssertUnwindSafe(next_state(world, &state, event, &mut next_reached))
                    .catch_unwind()
                    .await;
            let produced = match produced {
                Ok(produced) => produced,
                Err(payload) => {
                    eprintln!("shortest failing event trace: {trace:?} then {event:?}");
                    eprintln!("failing predecessor state: {state:?}");
                    std::panic::resume_unwind(payload);
                }
            };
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
    eprintln!("bounded publication model explored {explored} branch events");
    reached
}

fn merge_reached(into: &mut Reached, from: &Reached) {
    into.install_while_pending |= from.install_while_pending;
    into.publish_then_install |= from.publish_then_install;
    into.install_replay |= from.install_replay;
    into.install_observed |= from.install_observed;
    into.install_observation_mismatch |= from.install_observation_mismatch;
    into.multiple_pending_installs |= from.multiple_pending_installs;
    into.historical |= from.historical;
    into.completed_recovery |= from.completed_recovery;
    into.fenced_begin |= from.fenced_begin;
    into.pure_operation_guard |= from.pure_operation_guard;
    into.leader_failover |= from.leader_failover;
    into.leader_two_allocation |= from.leader_two_allocation;
    into.stale_grant |= from.stale_grant;
    into.wrong_owner |= from.wrong_owner;
    into.lost_ack |= from.lost_ack;
    into.closed_gate |= from.closed_gate;
    into.mismatched_operation |= from.mismatched_operation;
    into.new_grant |= from.new_grant;
    into.grant_replay |= from.grant_replay;
    into.closed_allocate |= from.closed_allocate;
    into.closed_install |= from.closed_install;
    into.closed_publish |= from.closed_publish;
    into.install_not_applied |= from.install_not_applied;
    into.publish_not_applied |= from.publish_not_applied;
    into.fencing_gate |= from.fencing_gate;
    into.reconcile_current |= from.reconcile_current;
    into.reconcile_unknown |= from.reconcile_unknown;
    into.reconcile_conflict |= from.reconcile_conflict;
    into.reconcile_rejected |= from.reconcile_rejected;
    into.reconcile_unavailable |= from.reconcile_unavailable;
    into.reconcile_earlier |= from.reconcile_earlier;
    into.delayed_pending_historical |= from.delayed_pending_historical;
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
    let reached = explore(&world).await;
    assert!(
        reached.new_grant,
        "positive control: a branch-local allocation advances the durable grant"
    );
    assert!(
        reached.grant_replay,
        "positive control: an exact allocation replay writes no grant transaction"
    );
    assert!(
        reached.install_while_pending,
        "positive control: takeover while a candidate is outstanding"
    );
    assert!(
        reached.publish_then_install,
        "positive control: publish then owner change"
    );
    assert!(
        reached.install_replay,
        "positive control: an exact owner replay submits no CAS"
    );
    assert!(
        reached.install_observed,
        "positive control: a lost installation acknowledgment resolves only through \
         an exact versioned observation"
    );
    assert!(
        reached.install_observation_mismatch,
        "negative control: a later different owner never confirms a pending installation"
    );
    assert!(
        reached.multiple_pending_installs,
        "positive control: two changed-owner lost acknowledgments stay independently pending"
    );
    assert!(
        reached.leader_failover,
        "positive control: a real fake lease expiry, successor election and typed \
         stale-leader denial"
    );
    assert!(
        reached.leader_two_allocation,
        "positive control: the successor coordinator allocates a new restarted-writer grant"
    );
    assert!(
        reached.fenced_begin,
        "positive control: Begin resumes from the durable FENCING interruption point"
    );
    assert!(
        reached.pure_operation_guard,
        "negative control: the pure pointer operation guard rejects a foreign operation \
         identity while the durable gate already names the correct one"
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
    assert!(
        reached.install_not_applied,
        "negative control: withheld installation"
    );
    assert!(
        reached.publish_not_applied,
        "negative control: withheld publication"
    );
    assert!(
        reached.stale_grant,
        "negative control: stale generation grant"
    );
    assert!(reached.wrong_owner, "negative control: wrong owner");
    assert!(reached.closed_gate, "negative control: closed gate");
    assert!(
        reached.mismatched_operation,
        "negative control: mismatched operation"
    );
    assert!(
        reached.fencing_gate,
        "reachable state: durable FENCING gate before Begin"
    );
    assert!(
        reached.closed_allocate,
        "negative control: closed gate rejects the owning allocation operation"
    );
    assert!(
        reached.closed_install,
        "negative control: closed gate rejects the owning installation operation"
    );
    assert!(
        reached.closed_publish,
        "negative control: recovering pointer rejects publication"
    );
    assert!(
        reached.reconcile_current,
        "positive control: exact current reconciliation"
    );
    assert!(
        reached.reconcile_unknown,
        "negative control: unresolved reconciliation stays pending"
    );
    assert!(
        reached.reconcile_conflict,
        "negative control: a different winner is a definitive nonconfirmation"
    );
    assert!(
        reached.reconcile_rejected,
        "negative control: a fenced token is a definitive nonconfirmation"
    );
    assert!(
        reached.reconcile_earlier,
        "positive control: a confirmed attempt re-verifies without a new confirmation"
    );
    assert!(
        reached.delayed_pending_historical,
        "positive control: a lost-ack generation-one attempt stays pending across a \
         successor publication and then confirms from exact history"
    );
}

#[tokio::test]
async fn publication_i_model_m2_no_false_confirmation_verdict_trips() {
    let shard = RoutingTopology::new(1)
        .unwrap()
        .shard(cid(), id1(), 0)
        .unwrap();
    let world = AllocationWorld::ready().await;

    // A pointer with an installed owner and one withheld (nonapplied) attempt.
    let mut state = ModelState::initial(shard);
    let grant = &world.stale_grant;
    let owner = InstalledOwner::new(
        grant.node_id(),
        Incarnation::new(1).unwrap(),
        epoch(1),
        GrantId::from_parts(recovery(1), epoch(1)),
        recovery(1),
    )
    .unwrap();
    state.pointer = changed(state.pointer.install_owner(
        state.pointer.revision(),
        shard,
        recovery(1),
        owner,
    ));
    let attempt = attempt_for(&state, owner, 0xa1, Ack::NotApplied);
    hold_intent(&mut state, &attempt);
    state
        .outstanding
        .insert(attempt.grant_id(), attempt.clone());
    assert!(
        !exact_confirmation(&state, &attempt),
        "the withheld candidate is not committed"
    );

    // A deliberately wrong test-local verdict must be rejected by the same
    // comparison-and-update boundary every explored event uses. The injected
    // result never reaches production code and no global panic hook changes.
    let mut rejected_state = state.clone();
    let mut rejected_reached = Reached::default();
    let rejected = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        apply_reconcile(
            &mut rejected_state,
            &attempt,
            &Ok(ReconcileOutcome::CommittedCurrent),
            &mut rejected_reached,
            true,
        );
    }));
    assert!(
        rejected.is_err(),
        "a false confirmation verdict must be rejected by the shared boundary"
    );
    assert_eq!(
        rejected_state, state,
        "a rejected verdict changes no canonical state"
    );
    assert_eq!(
        rejected_reached,
        Reached::default(),
        "a rejected verdict records no confirmation, outstanding removal or witness"
    );
    assert!(
        rejected_state.outstanding.contains_key(&attempt.grant_id()),
        "a rejected verdict leaves the withheld attempt outstanding"
    );
    assert!(
        rejected_state.confirmed.is_empty(),
        "a rejected verdict confirms nothing"
    );
    assert!(
        rejected_state.unconfirmed.is_empty(),
        "a rejected verdict is not a definitive nonconfirmation"
    );

    // A conflict result must name the independently stored winner. Any other
    // descriptor is a false verdict and the same complete boundary rejects it
    // before the outstanding attempt is removed, a nonconfirmation recorded or a
    // witness flag set.
    let competitor = attempt_for(&state, owner, 0xa3, Ack::Applied);
    let mut conflicting = state.clone();
    hold_intent(&mut conflicting, &competitor);
    conflicting.pointer = changed(conflicting.pointer.publish_generation(
        conflicting.pointer.revision(),
        shard,
        recovery(1),
        owner,
        None,
        competitor.target(),
    ));
    let stored_winner = conflicting
        .pointer
        .committed()
        .expect("the competing committed descriptor");
    assert_ne!(stored_winner, attempt.target());
    assert_eq!(
        state_facts(&conflicting, &attempt),
        Facts::Conflict,
        "the withheld attempt lost to a different committed descriptor"
    );

    // Positive control: the actual engine result passes the same boundary and is
    // applied as the exact stored winner.
    let actual_conflict = run_reconcile(&conflicting, &attempt.intent).await;
    assert_eq!(observed_verdict(&actual_conflict), Verdict::Conflict);
    assert!(
        matches!(
            &actual_conflict,
            Ok(ReconcileOutcome::Conflict { winner }) if *winner == stored_winner
        ),
        "the engine reports the exact stored winner"
    );
    let mut actual_updated = conflicting.clone();
    let mut actual_reached = Reached::default();
    apply_reconcile(
        &mut actual_updated,
        &attempt,
        &actual_conflict,
        &mut actual_reached,
        true,
    );
    assert!(actual_reached.reconcile_conflict);
    assert_eq!(
        actual_updated.unconfirmed,
        vec![attempt.clone()],
        "an exact conflict is the only nonconfirmation recorded"
    );
    assert!(
        !actual_updated.outstanding.contains_key(&attempt.grant_id()),
        "an exact conflict resolves the matching outstanding attempt"
    );
    assert!(actual_updated.confirmed.is_empty());

    // Negative control: a conflict claiming the withheld attempt itself won.
    let mut false_winner_state = conflicting.clone();
    let mut false_winner_reached = Reached::default();
    let rejected_conflict = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        apply_reconcile(
            &mut false_winner_state,
            &attempt,
            &Ok(ReconcileOutcome::Conflict {
                winner: attempt.target(),
            }),
            &mut false_winner_reached,
            true,
        );
    }));
    assert!(
        rejected_conflict.is_err(),
        "a conflict naming any other winner must be rejected by the shared boundary"
    );
    assert_eq!(
        false_winner_state, conflicting,
        "a rejected conflict changes no canonical state"
    );
    assert_eq!(
        false_winner_reached,
        Reached::default(),
        "a rejected conflict removes nothing, records no nonconfirmation and sets no witness"
    );
    assert!(
        false_winner_state
            .outstanding
            .contains_key(&attempt.grant_id()),
        "a rejected conflict leaves the withheld attempt outstanding"
    );
    assert!(false_winner_state.unconfirmed.is_empty());
    assert!(false_winner_state.confirmed.is_empty());

    // Valid controls run through the same update function: exact current and
    // exact historical confirm, while the actual unknown outcome stays
    // outstanding and unconfirmed.
    let mut reconciled = state.clone();
    let result = run_reconcile(&state, &attempt.intent).await;
    assert_eq!(observed_verdict(&result), Verdict::OutcomeUnknown);
    let mut reached = Reached::default();
    apply_reconcile(&mut reconciled, &attempt, &result, &mut reached, true);
    assert!(reached.reconcile_unknown);
    assert_eq!(
        reconciled, state,
        "an unknown outcome changes no canonical state"
    );
    assert!(
        reconciled.outstanding.contains_key(&attempt.grant_id()),
        "an unknown outcome stays outstanding"
    );
    assert!(
        reconciled.confirmed.is_empty(),
        "an unknown outcome is never confirmed"
    );

    let mut current = state.clone();
    current.pointer = changed(current.pointer.publish_generation(
        current.pointer.revision(),
        shard,
        recovery(1),
        owner,
        None,
        attempt.target(),
    ));
    let current_result = run_reconcile(&current, &attempt.intent).await;
    assert_eq!(observed_verdict(&current_result), Verdict::CommittedCurrent);
    let mut current_updated = current.clone();
    let mut current_reached = Reached::default();
    apply_reconcile(
        &mut current_updated,
        &attempt,
        &current_result,
        &mut current_reached,
        true,
    );
    assert!(current_reached.reconcile_current);
    assert_eq!(
        current_updated.confirmed,
        vec![attempt.clone()],
        "an exact current result is the only confirmation recorded"
    );
    assert_eq!(
        current_updated.pointer, current.pointer,
        "reconciliation never rewrites CURRENT"
    );

    let successor_attempt = attempt_for(&current, owner, 0xa2, Ack::Applied);
    let mut historical = current.clone();
    hold_intent(&mut historical, &successor_attempt);
    historical.pointer = changed(historical.pointer.publish_generation(
        historical.pointer.revision(),
        shard,
        recovery(1),
        owner,
        historical.pointer.committed(),
        successor_attempt.target(),
    ));
    let historical_result = run_reconcile(&historical, &attempt.intent).await;
    assert_eq!(
        observed_verdict(&historical_result),
        Verdict::CommittedHistorical
    );
    let mut historical_updated = historical.clone();
    let mut historical_reached = Reached::default();
    apply_reconcile(
        &mut historical_updated,
        &attempt,
        &historical_result,
        &mut historical_reached,
        true,
    );
    assert!(historical_reached.historical);
    assert_eq!(
        historical_updated.confirmed,
        vec![attempt.clone()],
        "an exact historical result is the only confirmation recorded"
    );
}

#[tokio::test]
async fn publication_i_model_m3_fencing_predecessor_resumes_recovery() {
    let world = AllocationWorld::ready().await;
    let shard = world.shard;
    // A NORMAL pointer with a real durable allocation and installed owner, so
    // the barrier has a valid pre-barrier owner and the closed-gate denial is
    // exercised through the owning operations.
    let mut state = ModelState::initial(shard);
    let mut fixture_trace = Vec::new();
    for event in [Event::Allocate, Event::InstallApplied] {
        let next = next_state(&world, &state, event, &mut Reached::default())
            .await
            .unwrap_or_else(|| panic!("the fixture event {event:?} has no successor"));
        fixture_trace.push(event);
        check_state(Some(&state), &next, event, &fixture_trace);
        state = next;
    }
    let owner = state
        .pointer
        .owner()
        .expect("the fixture installs a real owner");
    assert_eq!(state.gate_phase, PHASE_NORMAL);

    // 1. The durable FENCING gate is written before Begin; CURRENT is unchanged.
    let mut reached = Reached::default();
    let fenced = next_state(
        &world,
        &state,
        Event::WriteFencingGate,
        &mut Reached::default(),
    )
    .await
    .expect("the FENCING gate is durable before Begin");
    let mut trace = vec![Event::WriteFencingGate];
    check_state(Some(&state), &fenced, Event::WriteFencingGate, &trace);
    assert_eq!(
        fenced.pointer, state.pointer,
        "a gate write never rewrites CURRENT"
    );
    assert_eq!(fenced.gate_phase, PHASE_FENCING);
    assert_ne!(fenced.gate_bytes, state.gate_bytes);
    assert_eq!(fenced.allocation_bytes, state.allocation_bytes);

    // 2. Begin resumes from that exact interruption point without rewriting the
    // already-durable gate or allocation.
    let mut begin_reached = Reached::default();
    let begun = next_state(&world, &fenced, Event::BeginRecovery, &mut begin_reached)
        .await
        .expect("Begin continues from the durable FENCING predecessor");
    trace.push(Event::BeginRecovery);
    check_state(Some(&fenced), &begun, Event::BeginRecovery, &trace);
    merge_reached(&mut reached, &begin_reached);
    assert!(
        reached.fenced_begin,
        "the FENCING predecessor reaches Begin"
    );
    assert_eq!(
        begun.gate_bytes, fenced.gate_bytes,
        "Begin rewrites no gate bytes"
    );
    assert_eq!(
        begun.allocation_bytes, fenced.allocation_bytes,
        "Begin rewrites no allocation bytes"
    );
    assert_eq!(begun.pointer.state(), PointerState::Recovering);
    assert_eq!(
        begun.pointer.revision().get(),
        fenced.pointer.revision().get() + 1
    );
    assert_eq!(begun.pointer.owner(), None);
    assert_eq!(begun.pointer.recovery_generation(), recovery(2));
    assert_eq!(
        begun.pointer.recovery_operation(),
        RecoveryOperationId::from_source(recovery(1)).ok()
    );
    assert_eq!(begun.pointer.committed(), fenced.pointer.committed());
    assert_eq!(begun.barrier_owner, Some(owner));
    assert!(!begun.verified);

    // Direct Begin from the NORMAL predecessor remains valid and identical.
    let direct = next_state(
        &world,
        &state,
        Event::BeginRecovery,
        &mut Reached::default(),
    )
    .await
    .expect("direct Begin remains valid");
    assert_eq!(direct.pointer, begun.pointer);
    assert_eq!(direct.gate_bytes, begun.gate_bytes);

    // The pure `PublicationPointer` operation guard independently rejects a
    // foreign operation identity while the durable gate still names the correct
    // one. The production durable-gate comparison is a different guard and is
    // exercised by the authorized successor recovery call in real R5.
    let mut mismatch = Reached::default();
    assert!(
        next_state(&world, &fenced, Event::PureOperationMismatch, &mut mismatch)
            .await
            .is_none()
    );
    assert!(mismatch.pure_operation_guard);

    // The durably FENCING gate still denies ordinary allocation.
    let mut closed = Reached::default();
    assert!(
        next_state(&world, &fenced, Event::ClosedAllocate, &mut closed)
            .await
            .is_none()
    );
    assert!(closed.closed_gate && closed.closed_allocate);

    // 3. Finish before verification is rejected; verification changes nothing
    // but the local post-barrier proof.
    assert!(
        next_state(
            &world,
            &begun,
            Event::FinishRecovery,
            &mut Reached::default()
        )
        .await
        .is_none(),
        "recovery reopens only after post-barrier verification"
    );
    let verified_state = next_state(
        &world,
        &begun,
        Event::VerifyPostBarrier,
        &mut Reached::default(),
    )
    .await
    .expect("post-barrier verification is admitted");
    trace.push(Event::VerifyPostBarrier);
    check_state(
        Some(&begun),
        &verified_state,
        Event::VerifyPostBarrier,
        &trace,
    );
    assert!(verified_state.verified);
    assert_eq!(verified_state.pointer, begun.pointer);
    assert_eq!(verified_state.gate_bytes, begun.gate_bytes);

    // 4. Finish reopens only after verification and resets the target domain.
    let finished = next_state(
        &world,
        &verified_state,
        Event::FinishRecovery,
        &mut Reached::default(),
    )
    .await
    .expect("verified recovery finishes");
    trace.push(Event::FinishRecovery);
    check_state(
        Some(&verified_state),
        &finished,
        Event::FinishRecovery,
        &trace,
    );
    assert_eq!(
        trace,
        vec![
            Event::WriteFencingGate,
            Event::BeginRecovery,
            Event::VerifyPostBarrier,
            Event::FinishRecovery
        ],
        "the focused trace is four events from the interruption point to completion"
    );
    assert_eq!(finished.pointer.state(), PointerState::Normal);
    assert_eq!(finished.pointer.recovery_generation(), recovery(2));
    assert_eq!(finished.pointer.owner(), None);
    assert_eq!(
        finished.pointer.recovery_operation(),
        begun.pointer.recovery_operation()
    );
    assert_eq!(finished.gate_phase, PHASE_NORMAL);
    assert_eq!(finished.allocation_generation, 2);
    assert_eq!(finished.highest_epoch, None);
    assert!(finished.allocation().is_empty());
    assert_eq!(finished.barrier_owner, None);

    // The RECOVERING pointer rejects installation and publication outright.
    let mut closed = Reached::default();
    assert!(
        next_state(&world, &begun, Event::ClosedPublish, &mut closed)
            .await
            .is_none()
    );
    assert!(closed.closed_publish && closed.closed_gate);
}

#[tokio::test]
async fn publication_i_model_m4_unavailable_history_proof_fails_closed() {
    let world = AllocationWorld::ready().await;
    let shard = world.shard;
    // Reach a modeled applied generation-one lost-acknowledgment attempt with a
    // generation-two successor through the real driver operations.
    let events = [
        Event::Allocate,
        Event::InstallApplied,
        Event::PublishLostAck,
        Event::RestartWriter,
        Event::Allocate,
        Event::InstallApplied,
        Event::PublishApplied,
    ];
    let mut state = ModelState::initial(shard);
    let mut trace = Vec::new();
    for event in events {
        let mut step = Reached::default();
        let next = next_state(&world, &state, event, &mut step)
            .await
            .unwrap_or_else(|| panic!("the fixture event {event:?} has no successor"));
        trace.push(event);
        check_state(Some(&state), &next, event, &trace);
        state = next;
    }
    assert_eq!(
        state
            .pointer
            .committed()
            .map(|value| value.generation().get()),
        Some(2),
        "the successor publication commits generation two"
    );
    let attempt = state
        .outstanding
        .values()
        .min_by_key(|attempt| (attempt.generation(), attempt.grant_id()))
        .expect("the generation-one lost-ack attempt is still pending")
        .clone();
    assert_eq!(attempt.generation(), 1);
    assert_eq!(attempt.ack, Ack::AppliedAckLost);
    assert!(attempt.applied());
    let history_key_one = history_key(shard, generation(1)).expect("canonical history key");
    assert_eq!(
        state
            .metadata
            .histories
            .get(&1)
            .map(PublicationHistory::committed),
        Some(attempt.target()),
        "the application ledger keeps the exact generation-one descriptor"
    );

    // A missing disposable proof image fails closed with the production
    // metadata error and leaves the same applied attempt outstanding.
    let mut missing = state.clone();
    missing.proof_fault = Some(ProofFault {
        generation: 1,
        kind: ProofKind::Missing,
    });
    assert_eq!(branch_store(&missing).object(&history_key_one), None);
    let mut step = Reached::default();
    let missing_next = next_state(&world, &missing, Event::Reconcile, &mut step)
        .await
        .expect("unavailable historical proof retains the pending attempt");
    check_state(Some(&missing), &missing_next, Event::Reconcile, &trace);
    assert!(step.reconcile_unavailable, "missing proof is fail-closed");
    assert!(!step.historical && !step.reconcile_current);
    assert!(!step.reconcile_conflict && !step.reconcile_rejected);
    assert_eq!(
        missing_next.outstanding, missing.outstanding,
        "the applied attempt stays pending, not rejected"
    );
    assert_eq!(
        missing_next.outstanding.get(&attempt.grant_id()),
        Some(&attempt),
        "the exact generation-one attempt survives the missing-proof successor"
    );
    assert_eq!(
        missing_next.confirmed, missing.confirmed,
        "an unavailable proof records no new confirmation"
    );
    assert!(!missing_next.confirmed.contains(&attempt));
    assert_eq!(
        missing_next.unconfirmed, missing.unconfirmed,
        "an unavailable proof is never a definitive nonconfirmation"
    );
    assert_eq!(missing_next.pointer, missing.pointer, "QPUB unchanged");
    assert_eq!(missing_next.metadata, missing.metadata);
    assert_eq!(missing_next.gate_bytes, missing.gate_bytes);
    assert_eq!(missing_next.allocation_bytes, missing.allocation_bytes);
    assert_eq!(
        missing_next.proof_fault, missing.proof_fault,
        "the missing image is the only difference from the unfaulted successor"
    );
    let missing_result = run_reconcile(&missing, &attempt.intent).await;
    assert!(
        matches!(missing_result, Err(MetadataError::MissingMetadata)),
        "a missing required history is the exact MissingMetadata error"
    );

    // A separate disposable corrupt-magic image fails closed with the exact
    // corrupt-record error and the same non-effects.
    let mut corrupt = state.clone();
    corrupt.proof_fault = Some(ProofFault {
        generation: 1,
        kind: ProofKind::Corrupt,
    });
    let corrupt_bytes = branch_store(&corrupt)
        .object(&history_key_one)
        .expect("the corrupt image still stores a QHIS-shaped record");
    assert_ne!(
        &corrupt_bytes[..4],
        b"QHIS",
        "the canonical magic is corrupted"
    );
    let mut step = Reached::default();
    let corrupt_next = next_state(&world, &corrupt, Event::Reconcile, &mut step)
        .await
        .expect("a corrupt historical proof retains the pending attempt");
    check_state(Some(&corrupt), &corrupt_next, Event::Reconcile, &trace);
    assert!(step.reconcile_unavailable, "corrupt proof is fail-closed");
    assert!(!step.historical && !step.reconcile_current);
    assert!(!step.reconcile_conflict && !step.reconcile_rejected);
    assert_eq!(corrupt_next.outstanding, corrupt.outstanding);
    assert_eq!(
        corrupt_next.outstanding.get(&attempt.grant_id()),
        Some(&attempt),
        "the exact generation-one attempt survives the corrupt-proof successor"
    );
    assert_eq!(
        corrupt_next.confirmed, corrupt.confirmed,
        "a corrupt proof records no new confirmation"
    );
    assert!(!corrupt_next.confirmed.contains(&attempt));
    assert_eq!(corrupt_next.unconfirmed, corrupt.unconfirmed);
    assert_eq!(corrupt_next.pointer, corrupt.pointer);
    assert_eq!(corrupt_next.metadata, corrupt.metadata);
    assert_eq!(corrupt_next.gate_bytes, corrupt.gate_bytes);
    assert_eq!(corrupt_next.allocation_bytes, corrupt.allocation_bytes);
    assert_eq!(
        corrupt_next.proof_fault, corrupt.proof_fault,
        "the corrupt image is the only difference from the unfaulted successor"
    );
    let corrupt_result = run_reconcile(&corrupt, &attempt.intent).await;
    assert!(
        matches!(corrupt_result, Err(MetadataError::CorruptRecord)),
        "a corrupt required history is the exact CorruptRecord error"
    );

    // Restoring the exact QHIS must be done *from each returned faulted
    // successor*, never from a pristine predecessor: the same applied attempt
    // must survive the fault and then reconcile historically.
    restore_faulted_successor(&world, &missing_next, &attempt, ProofKind::Missing, &trace).await;
    restore_faulted_successor(&world, &corrupt_next, &attempt, ProofKind::Corrupt, &trace).await;
}

/// Clear only the disposable proof fault on one returned faulted successor,
/// require the restored store to expose the exact canonical `QHIS`, and
/// reconcile the *same* pending attempt from it.
async fn restore_faulted_successor(
    world: &AllocationWorld,
    faulted: &ModelState,
    attempt: &Attempt,
    kind: ProofKind,
    trace: &[Event],
) {
    let shard = faulted.pointer.shard();
    let history_key_one = history_key(shard, generation(1)).expect("canonical history key");
    assert_eq!(
        faulted.proof_fault,
        Some(ProofFault {
            generation: 1,
            kind
        }),
        "the returned successor is the one whose proof still faults"
    );
    assert_eq!(
        faulted.outstanding.get(&attempt.grant_id()),
        Some(attempt),
        "the same applied attempt is pending in the returned faulted successor"
    );
    // Keeping the fault retains its original typed error on this exact successor.
    let still_faulted = run_reconcile(faulted, &attempt.intent).await;
    assert!(
        matches!(
            (&kind, &still_faulted),
            (ProofKind::Missing, Err(MetadataError::MissingMetadata))
                | (ProofKind::Corrupt, Err(MetadataError::CorruptRecord))
        ),
        "the retained {kind:?} fault keeps its exact typed error: {still_faulted:?}"
    );

    let mut restored_state = faulted.clone();
    restored_state.proof_fault = None;
    let canonical = faulted
        .metadata
        .histories
        .get(&1)
        .expect("the canonical generation-one ledger survives the fault")
        .encode()
        .expect("canonical history bytes");
    assert_eq!(
        branch_store(&restored_state)
            .object(&history_key_one)
            .as_deref(),
        Some(canonical.as_slice()),
        "clearing only the fault restores the exact canonical QHIS"
    );
    assert_eq!(
        restored_state.outstanding.get(&attempt.grant_id()),
        Some(attempt),
        "the same attempt is outstanding immediately before the restored transition"
    );

    let mut step = Reached::default();
    let restored = next_state(world, &restored_state, Event::Reconcile, &mut step)
        .await
        .expect("the exact restored history reconciles the same attempt");
    check_state(Some(&restored_state), &restored, Event::Reconcile, trace);
    assert!(step.historical, "restored exact history confirms");
    assert!(
        step.delayed_pending_historical,
        "a generation-one lost-ack attempt confirms from exact history after a later commit"
    );
    assert!(!step.reconcile_unavailable && !step.reconcile_current);
    assert!(!step.reconcile_conflict && !step.reconcile_rejected);
    let mut expected_outstanding = restored_state.outstanding.clone();
    expected_outstanding.remove(&attempt.grant_id());
    assert_eq!(
        restored.outstanding, expected_outstanding,
        "only the exact reconciled attempt leaves the outstanding collection"
    );
    assert_eq!(
        restored.confirmed.len(),
        restored_state.confirmed.len() + 1,
        "restoration records exactly one confirmation"
    );
    assert_eq!(
        restored.confirmed.last(),
        Some(attempt),
        "the restored attempt is the recorded confirmation"
    );
    assert_eq!(
        restored
            .confirmed
            .iter()
            .filter(|confirmed| *confirmed == attempt)
            .count(),
        1,
        "the restored attempt is confirmed exactly once"
    );
    assert_eq!(
        restored.unconfirmed, restored_state.unconfirmed,
        "a historical confirmation is never a definitive nonconfirmation"
    );
    assert_eq!(restored.pointer, restored_state.pointer, "QPUB unchanged");
    assert_eq!(restored.metadata, restored_state.metadata);
    assert_eq!(restored.gate_bytes, restored_state.gate_bytes);
    assert_eq!(restored.allocation_bytes, restored_state.allocation_bytes);
    assert_eq!(restored.proof_fault, None);
}

/// Two changed-owner lost installation acknowledgments remain independent exact
/// successors until each one is observed, and a later owner never resolves an
/// earlier unresolved installation.
#[tokio::test]
async fn publication_i_model_m5_lost_install_acknowledgments_stay_independent() {
    let world = AllocationWorld::ready().await;
    let shard = world.shard;
    let events = [
        Event::Allocate,
        Event::InstallLostAck,
        Event::RestartWriter,
        Event::Allocate,
        Event::InstallLostAck,
    ];
    let mut state = ModelState::initial(shard);
    let mut trace = Vec::new();
    let mut after_first_lost_ack = None;
    for event in events {
        assert!(
            trace.len() < 6,
            "the two-lost-acknowledgment trace is within the exploration bound"
        );
        let mut step = Reached::default();
        let next = next_state(&world, &state, event, &mut step)
            .await
            .unwrap_or_else(|| panic!("the fixture event {event:?} has no successor"));
        if event == Event::InstallLostAck {
            assert!(
                step.lost_ack,
                "each withheld changed installation is a lost acknowledgment"
            );
        }
        trace.push(event);
        check_state(Some(&state), &next, event, &trace);
        state = next;
        if trace.len() == 2 {
            after_first_lost_ack = Some(state.clone());
        }
    }
    assert_eq!(
        trace,
        vec![
            Event::Allocate,
            Event::InstallLostAck,
            Event::RestartWriter,
            Event::Allocate,
            Event::InstallLostAck
        ],
        "the five-event trace is exactly the two changed-owner lost acknowledgments"
    );
    let after_first = after_first_lost_ack.expect("the first lost acknowledgment state");
    let first_key = after_first.pointer.revision().get();
    let second_key = state.pointer.revision().get();
    assert_eq!(
        second_key,
        first_key + 1,
        "each changed installation advances the pointer exactly one revision"
    );
    assert_eq!(
        state.pending_install.len(),
        2,
        "a second lost acknowledgment must not overwrite the first unresolved one"
    );
    let first = state
        .pending_install
        .get(&first_key)
        .expect("the first withheld installation remains pending")
        .clone();
    let second = state
        .pending_install
        .get(&second_key)
        .expect("the second withheld installation is a distinct record")
        .clone();
    assert_eq!(first.revision, after_first.pointer.revision());
    assert_eq!(second.revision, state.pointer.revision());
    assert_eq!(
        after_first
            .pending_install
            .get(&first_key)
            .map(|pending| pending.pointer_bytes.clone()),
        Some(first.pointer_bytes.clone()),
        "the first record is unchanged after the second lost acknowledgment"
    );
    assert_ne!(
        first.pointer_bytes, second.pointer_bytes,
        "the two pending records are different exact successors"
    );
    assert_ne!(first.owner, second.owner);
    assert_ne!(first.grant.grant_id(), second.grant.grant_id());
    assert_eq!(
        Some(&second),
        state.pending_install.get(&state.pointer.revision().get()),
        "the current successor is the later pending record"
    );

    // An exact owner replay submits no CAS and creates no lost-ack record.
    let mut replay = Reached::default();
    assert!(
        next_state(&world, &state, Event::InstallLostAck, &mut replay)
            .await
            .is_none(),
        "an exact owner replay produces no successor state"
    );
    assert!(replay.install_replay, "the replay is an exact owner replay");
    assert!(
        !replay.lost_ack,
        "an exact owner replay is never a lost installation acknowledgment"
    );
    assert_eq!(
        state.pending_install.len(),
        2,
        "an exact owner replay creates no lost-ack record"
    );

    // One real versioned observation resolves only the successor the durable
    // pointer currently names; the earlier record stays pending.
    let mut step = Reached::default();
    let observed = next_state(&world, &state, Event::ObserveInstall, &mut step)
        .await
        .expect("the durable successor is observable");
    check_state(Some(&state), &observed, Event::ObserveInstall, &trace);
    assert!(step.install_observed);
    assert!(
        !step.install_observation_mismatch,
        "an exact observation is not a mismatch"
    );
    assert_eq!(observed.pending_install.len(), 1);
    assert_eq!(
        observed.pending_install.get(&first_key),
        Some(&first),
        "the earlier withheld installation stays pending after a later owner is observed"
    );
    assert!(
        !observed.pending_install.contains_key(&second_key),
        "the observed successor stops being pending"
    );
    assert_eq!(
        observed.pointer, state.pointer,
        "observation rewrites no CURRENT"
    );

    // A further observation still cannot resolve the earlier installation: the
    // current pointer is a later owner, not a historical installation receipt.
    let mut step = Reached::default();
    assert!(
        next_state(&world, &observed, Event::ObserveInstall, &mut step)
            .await
            .is_none(),
        "an unmatched observation resolves nothing"
    );
    assert!(step.install_observation_mismatch);
    assert!(!step.install_observed);
    assert_eq!(
        observed.pending_install.get(&first_key),
        Some(&first),
        "an unmatched observation keeps the earlier record pending"
    );

    // Independent branch: the first successor is observable on its own, so the
    // retained entry is resolvable rather than an inert record.
    assert_eq!(after_first.pending_install.len(), 1);
    assert_eq!(after_first.pending_install.get(&first_key), Some(&first));
    let mut step = Reached::default();
    let first_observed = next_state(&world, &after_first, Event::ObserveInstall, &mut step)
        .await
        .expect("the first successor is observable in its own branch");
    check_state(
        Some(&after_first),
        &first_observed,
        Event::ObserveInstall,
        &trace,
    );
    assert!(step.install_observed);
    assert!(
        first_observed.pending_install.is_empty(),
        "the exact first successor observation resolves only that record"
    );
    assert_eq!(
        first_observed.pointer, after_first.pointer,
        "resolving the first installation rewrites no CURRENT"
    );
}
