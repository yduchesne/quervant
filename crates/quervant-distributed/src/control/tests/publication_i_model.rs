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
    PointerState, PublicationError, PublicationHistory, PublicationId, PublicationIntent,
    PublicationPointer, PublishAttempt, ReconcileOutcome, RecoveryGeneration, RecoveryOperationId,
    Transition, WriterGrant, history_key, intent_key, pointer_key, reconcile_attempt,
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
        let mut coord = CoordinatorDriver::new(connector.clone(), CoordinatorId::new(1).unwrap());
        let tick = coord.tick().await.expect("branch coordinator election");
        assert!(
            matches!(tick, CoordinatorTick::Acquired { .. }),
            "each branch elects its own coordinator"
        );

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
        let model = self.model.lock().unwrap();
        model
            .current(&recovery_key(self.shard))
            .expect("durable recovery gate")
            .value
            .clone()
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

#[derive(Clone, Debug)]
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
        }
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
    PublishApplied,
    PublishLostAck,
    PublishNotApplied,
    RestartWriter,
    LoseLeadership,
    WriteFencingGate,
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
    const ORDER: [Event; 21] = [
        Event::Allocate,
        Event::InstallApplied,
        Event::InstallLostAck,
        Event::InstallNotApplied,
        Event::PublishApplied,
        Event::PublishLostAck,
        Event::PublishNotApplied,
        Event::RestartWriter,
        Event::LoseLeadership,
        Event::WriteFencingGate,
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
            match state.metadata.histories.get(&target_generation) {
                Some(history) if history.committed() == target => Facts::Historical,
                Some(_) => Facts::Conflict,
                None => Facts::Unresolved,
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

/// Compare one actual reconciliation result with the independent facts and
/// apply only its exact effect to the tracked state.
fn apply_reconcile(
    state: &mut ModelState,
    attempt: &Attempt,
    result: &Result<ReconcileOutcome, MetadataError>,
    reached: &mut Reached,
    record: bool,
) {
    let facts = state_facts(state, attempt);
    match (facts, result) {
        (Facts::Current, Ok(ReconcileOutcome::CommittedCurrent)) => {
            reached.reconcile_current = true;
            confirm_attempt(state, attempt, record);
        }
        (Facts::Historical, Ok(ReconcileOutcome::CommittedHistorical)) => {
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
        (Facts::Historical, Err(error)) => {
            // A possible application whose exact history proof is unavailable
            // is never reported as a definite outcome.
            assert!(
                matches!(
                    error,
                    MetadataError::InconsistentAuthority
                        | MetadataError::MissingMetadata
                        | MetadataError::Unavailable(_)
                        | MetadataError::OutcomeUnknown(_)
                        | MetadataError::Deadline
                ),
                "proof-unavailable reconciliation must fail closed, got {error:?}"
            );
            reached.reconcile_unavailable = true;
        }
        (Facts::Conflict, Ok(ReconcileOutcome::Conflict { winner })) => {
            assert_eq!(
                Some(*winner),
                expected_winner(state, attempt),
                "the conflict winner is the exact stored descriptor"
            );
            reached.reconcile_conflict = true;
            if record && !state.unconfirmed.contains(attempt) {
                state.unconfirmed.push(attempt.clone());
            }
        }
        (Facts::Rejected, Ok(ReconcileOutcome::Rejected)) => {
            reached.reconcile_rejected = true;
            if record && !state.unconfirmed.contains(attempt) {
                state.unconfirmed.push(attempt.clone());
            }
        }
        (Facts::Unresolved, Ok(ReconcileOutcome::OutcomeUnknown)) => {
            reached.reconcile_unknown = true;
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
            state.barrier_owner,
            previous.pointer.owner(),
            "I6 Begin retains the pre-barrier owner for the denial probe"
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
            assert!(
                exact_confirmation(state, attempt),
                "an applied attempt's target is durably committed"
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
            let installed = branch
                .install(grant.grant_id())
                .await
                .expect("the open NORMAL gate admits installation");
            let cas = branch.raw.conditional_write_calls() - before_cas;
            assert_eq!(installed.owner(), proposed);
            assert_eq!(
                branch.etcd_revision(),
                before_revision,
                "installation writes no etcd record"
            );
            let pointer = match transition {
                Transition::Changed(pointer) => {
                    assert_eq!(cas, 1, "a changed installation submits one exact-token CAS");
                    assert_eq!(
                        installed.revision().get(),
                        state.pointer.revision().get() + 1,
                        "the installed revision matches the pure successor"
                    );
                    pointer
                }
                Transition::Unchanged => {
                    assert_eq!(cas, 0, "an exact replay submits no provider CAS");
                    assert_eq!(
                        installed.revision().get(),
                        state.pointer.revision().get(),
                        "the replayed revision is the current one"
                    );
                    state.pointer
                }
            };
            assert_eq!(
                branch.pointer_bytes(),
                pointer.encode().unwrap(),
                "the operational installation is the pure successor"
            );
            next.pointer = pointer;
            if state.outstanding.values().next().is_some() {
                reached.install_while_pending = true;
            }
            if state.pointer.committed().is_some() {
                reached.publish_then_install = true;
            }
            if event == Event::InstallLostAck {
                reached.lost_ack = true;
            }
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
            if state.leader >= 2 {
                return None;
            }
            next.leader = state.leader + 1;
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
            let gate = RecoveryControl::operational(shard, PHASE_FENCING, *operation.as_bytes())
                .expect("valid FENCING gate");
            next.pointer = pointer;
            next.gate_bytes = gate.encode().expect("canonical gate bytes");
            next.gate_phase = PHASE_FENCING;
            next.gate_operation = Some(*operation.as_bytes());
            next.verified = false;
            next.barrier_owner = state.pointer.owner();
            Some(next)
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
            // Only an outcome the engine actually established resolves the
            // attempt; an unavailable historical proof leaves it pending.
            let established = matches!(
                (&facts, &result),
                (Facts::Current, Ok(ReconcileOutcome::CommittedCurrent))
                    | (Facts::Historical, Ok(ReconcileOutcome::CommittedHistorical))
                    | (Facts::Conflict, Ok(ReconcileOutcome::Conflict { .. }))
                    | (Facts::Rejected, Ok(ReconcileOutcome::Rejected))
            );
            if established {
                next.outstanding.remove(&attempt.grant_id());
            }
            apply_reconcile(&mut next, &attempt, &result, reached, true);
            // An unresolved attempt stays outstanding and unconfirmed.
            if facts == Facts::Unresolved {
                assert!(
                    next.outstanding.contains_key(&attempt.grant_id()),
                    "an unresolved attempt remains outstanding"
                );
                assert!(
                    !next.confirmed.contains(&attempt),
                    "an unresolved attempt is never confirmed"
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
            assert!(
                matches!(
                    state_facts(state, &attempt),
                    Facts::Current | Facts::Historical
                ),
                "an already confirmed attempt cannot become a definitive nonconfirmation"
            );
            assert_eq!(
                next.confirmed, state.confirmed,
                "re-verifying a confirmed attempt fabricates no new confirmation"
            );
            assert_eq!(
                next.metadata, state.metadata,
                "re-verifying a confirmed attempt rewrites no metadata"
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
    into.historical |= from.historical;
    into.completed_recovery |= from.completed_recovery;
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

    // A deliberately wrong test-local verdict must trip the no-false-
    // confirmation boundary. Production code and protected evidence are not
    // touched.
    let previous_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(|_| {}));
    let panicked = std::panic::catch_unwind(|| {
        assert_confirmation_is_exact(&state, &attempt, Verdict::CommittedCurrent)
    });
    std::panic::set_hook(previous_hook);
    assert!(
        panicked.is_err(),
        "a false confirmation must trip the oracle"
    );
    assert_confirmation_is_exact(&state, &attempt, Verdict::OutcomeUnknown);
    assert_confirmation_is_exact(&state, &attempt, Verdict::Rejected);

    // Valid controls: exact current and exact historical confirmations pass,
    // and the unknown outcome remains outstanding and unconfirmed.
    let mut reconciled = state.clone();
    let result = run_reconcile(&state, &attempt.intent).await;
    assert_eq!(observed_verdict(&result), Verdict::OutcomeUnknown);
    let mut reached = Reached::default();
    apply_reconcile(&mut reconciled, &attempt, &result, &mut reached, true);
    assert!(reached.reconcile_unknown);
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
    assert_confirmation_is_exact(&current, &attempt, Verdict::CommittedCurrent);
    let current_result = run_reconcile(&current, &attempt.intent).await;
    assert_eq!(observed_verdict(&current_result), Verdict::CommittedCurrent);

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
    assert_confirmation_is_exact(&historical, &attempt, Verdict::CommittedHistorical);
    let historical_result = run_reconcile(&historical, &attempt.intent).await;
    assert_eq!(
        observed_verdict(&historical_result),
        Verdict::CommittedHistorical
    );
}
