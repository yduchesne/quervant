//! Shared control-plane test fixtures and independent oracles.
//!
//! These tests drive the real store/driver over an independent in-memory MVCC
//! model and independently built `QCAT` catalog fixtures. No product catalog
//! write path and no alternate production backend is used.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::sync::atomic::{AtomicUsize, Ordering as AtomicOrdering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use sha2::{Digest, Sha256};

use quervant_core::contract::document::Cardinality;
use quervant_core::contract::schema::{FieldDefinition, FieldOptions, Schema};
use quervant_core::contract::value::FieldType;

use crate::capacity::{CapacityEntry, CapacityRoster, NodeShare};
use crate::catalog::kv::{Kv, KvFailure, KvPair, RangeReply, RangeSpec, TxnReply, TxnSpec};
use crate::catalog::{
    ClusterId, EntryVersion, IndexId, IndexLifecycle, IndexMetadata, IndexName, LogicalShardId,
    RoutingTopology, SchemaDescriptor, SchemaVersion,
};
use crate::enrollment::EnrollmentRoster;
use crate::local::LocalOperationId;
use crate::publication::{CommittedGeneration, PublicationPointer};

use super::backend::{
    ActivationTxn, Connector, ControlBackend, ControlCompare, ControlTxn, ControlWrite, DesiredTxn,
    EnrollmentTxn, GrantTxn, LeaseReply, MAX_CONTROL_COMPARES, ProvisioningTxn, RecoveryKind,
    RecoveryTxn, checked_kv_header, epoch_key, leader_key, live_key, state_key, term_key,
    validate_lease_reply,
};
use super::codec;
use super::driver::{
    CoordinatorDriver, GuardedReportOutcome, NodeDriver, ReportAction, report_action,
};
use super::placement::{
    PointerReader, ReaderSlotProbe, SlotBinding, SlotProbeRequest, SlotProbeResult, SlotTarget,
};
use super::store::{NodeObs, Store};
use super::types::*;

const CID_BYTES: [u8; 16] = [0x21; 16];
const NATIVE: u64 = 0x0102_0304_0506_0708;

fn cid() -> ClusterId {
    ClusterId::from_bytes(CID_BYTES).unwrap()
}

fn id1() -> IndexId {
    IndexId::new(1).unwrap()
}

fn hex(text: &str) -> Vec<u8> {
    let text: String = text
        .chars()
        .filter(|ch| !ch.is_ascii_whitespace())
        .collect();
    (0..text.len())
        .step_by(2)
        .map(|index| u8::from_str_radix(&text[index..index + 2], 16).unwrap())
        .collect()
}

fn hexstring(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn simple_schema() -> Schema {
    let n = FieldDefinition::new(
        "n",
        FieldType::I64,
        Cardinality::Single,
        FieldOptions::new(false, true, false),
    );
    Schema::new(vec![n], None).unwrap()
}

fn simple_schema_u64() -> Schema {
    let n = FieldDefinition::new(
        "n",
        FieldType::U64,
        Cardinality::Single,
        FieldOptions::new(false, true, false),
    );
    Schema::new(vec![n], None).unwrap()
}

// ---------------------------------------------------------------------------
// Independent in-memory MVCC / lease model.
// ---------------------------------------------------------------------------

#[derive(Clone)]
struct Version {
    value: Vec<u8>,
    create_revision: i64,
    mod_revision: i64,
    version: i64,
    lease: i64,
    deleted: bool,
}

#[derive(Clone, Copy)]
struct LeaseState {
    alive: bool,
    ttl: i64,
}

#[derive(Clone, Default)]
pub(super) struct Model {
    data: BTreeMap<Vec<u8>, Vec<Version>>,
    revision: i64,
    leases: BTreeMap<i64, LeaseState>,
    next_lease: i64,
    compact_floor: i64,
}

impl Model {
    fn new() -> Self {
        Self {
            data: BTreeMap::new(),
            revision: 1,
            leases: BTreeMap::new(),
            next_lease: 100,
            compact_floor: 0,
        }
    }

    fn compact(&mut self, floor: i64) {
        assert!(floor > 0 && floor <= self.revision);
        self.compact_floor = self.compact_floor.max(floor);
    }

    fn put_at(&mut self, revision: i64, key: Vec<u8>, value: Vec<u8>, lease: i64) {
        if revision > self.revision {
            self.revision = revision;
        }
        let versions = self.data.entry(key).or_default();
        let prior = versions.last().filter(|version| !version.deleted);
        let (create_revision, version) = match prior {
            Some(prior) => (prior.create_revision, prior.version + 1),
            None => (revision, 1),
        };
        versions.push(Version {
            value,
            create_revision,
            mod_revision: revision,
            version,
            lease,
            deleted: false,
        });
    }

    fn delete_at(&mut self, revision: i64, key: &[u8]) {
        if revision > self.revision {
            self.revision = revision;
        }
        let Some(versions) = self.data.get_mut(key) else {
            return;
        };
        let Some(prior) = versions.last().filter(|version| !version.deleted) else {
            return;
        };
        let (create_revision, version) = (prior.create_revision, prior.version + 1);
        versions.push(Version {
            value: Vec::new(),
            create_revision,
            mod_revision: revision,
            version,
            lease: 0,
            deleted: true,
        });
    }

    fn at(&self, key: &[u8], revision: i64) -> Option<&Version> {
        let versions = self.data.get(key)?;
        let latest = versions
            .iter()
            .rev()
            .find(|version| version.mod_revision <= revision)?;
        if latest.deleted { None } else { Some(latest) }
    }

    fn current(&self, key: &[u8]) -> Option<&Version> {
        self.at(key, self.revision)
    }

    fn range(&self, spec: &RangeSpec) -> Result<RangeReply, KvFailure> {
        let pin = spec.revision.unwrap_or(self.revision);
        if pin < self.compact_floor {
            return Err(KvFailure::Compacted);
        }
        let limit = usize::try_from(spec.limit).unwrap_or(usize::MAX);
        let mut keys: Vec<&Vec<u8>> = match &spec.end {
            None => self.data.keys().filter(|key| *key == &spec.start).collect(),
            Some(end) => self
                .data
                .keys()
                .filter(|key| **key >= spec.start && **key < *end)
                .collect(),
        };
        keys.sort();
        let mut pairs = Vec::new();
        let mut more = false;
        for key in keys {
            let Some(version) = self.at(key, pin) else {
                continue;
            };
            if pairs.len() == limit {
                more = spec.end.is_some();
                break;
            }
            pairs.push(KvPair {
                key: key.clone(),
                value: version.value.clone(),
                create_revision: version.create_revision,
                mod_revision: version.mod_revision,
                version: version.version,
                lease: version.lease,
            });
        }
        Ok(RangeReply {
            native_cluster_id: NATIVE,
            revision: self.revision,
            pairs,
            more,
        })
    }

    fn compare_holds(&self, compare: &ControlCompare) -> bool {
        match compare {
            ControlCompare::VersionEq(key, expected) => {
                self.current(key).map(|v| v.version).unwrap_or(0) == *expected
            }
            ControlCompare::ModRevisionEq(key, expected) => {
                self.current(key).map(|v| v.mod_revision).unwrap_or(0) == *expected
            }
            ControlCompare::ValueEq(key, expected) => {
                self.current(key).map(|v| &v.value) == Some(expected)
            }
            ControlCompare::LeaseEq(key, expected) => {
                self.current(key).map(|v| v.lease).unwrap_or(0) == *expected
            }
            ControlCompare::PrefixVersionZero(prefix) => self
                .data
                .keys()
                .filter(|key| key.starts_with(prefix))
                .all(|key| self.current(key).is_none()),
            ControlCompare::PrefixModRevisionBefore { prefix, end, bound } => self
                .data
                .keys()
                .filter(|key| {
                    key.as_slice() >= prefix.as_slice() && key.as_slice() < end.as_slice()
                })
                .filter_map(|key| self.current(key))
                .all(|version| version.mod_revision < *bound),
        }
    }

    fn txn(&mut self, spec: &ControlTxn) -> Result<TxnReply, KvFailure> {
        if !spec
            .compares
            .iter()
            .all(|compare| self.compare_holds(compare))
        {
            return Ok(TxnReply {
                native_cluster_id: NATIVE,
                revision: self.revision,
                succeeded: false,
            });
        }
        // Leased puts must attach to a live lease before apply.
        for write in &spec.writes {
            if let ControlWrite::Put {
                lease: Some(id), ..
            } = write
                && !self.leases.get(id).is_some_and(|lease| lease.alive)
            {
                return Err(KvFailure::InvalidResponse);
            }
        }
        let at = self.revision + 1;
        for write in &spec.writes {
            match write {
                ControlWrite::Put { key, value, lease } => {
                    self.put_at(at, key.clone(), value.clone(), lease.unwrap_or(0));
                }
                ControlWrite::DeleteExact(key) => self.delete_at(at, key),
            }
        }
        Ok(TxnReply {
            native_cluster_id: NATIVE,
            revision: at,
            succeeded: true,
        })
    }

    fn grant(&mut self, ttl: i64) -> LeaseReply {
        let id = self.next_lease;
        self.next_lease += 1;
        self.leases.insert(id, LeaseState { alive: true, ttl });
        LeaseReply {
            native: NATIVE,
            member: 1,
            revision: self.revision,
            id,
            ttl,
        }
    }

    fn renew(&mut self, id: i64) -> ControlResult<LeaseReply> {
        let lease = self.leases.get(&id).ok_or(ControlError::LeaseLost)?;
        if !lease.alive {
            return Err(ControlError::LeaseLost);
        }
        Ok(LeaseReply {
            native: NATIVE,
            member: 1,
            revision: self.revision,
            id,
            ttl: lease.ttl,
        })
    }

    /// Test action: expire a lease and delete exactly its attached live keys.
    fn expire(&mut self, id: i64) {
        let Some(lease) = self.leases.get_mut(&id) else {
            return;
        };
        lease.alive = false;
        let attached: Vec<Vec<u8>> = self
            .data
            .iter()
            .filter(|(_, versions)| {
                versions
                    .last()
                    .is_some_and(|version| !version.deleted && version.lease == id)
            })
            .map(|(key, _)| key.clone())
            .collect();
        let at = self.revision + 1;
        for key in attached {
            self.delete_at(at, &key);
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum GrantFault {
    Error,
    WrongNative,
    ZeroId,
    BadTtl,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RenewFault {
    Error,
    WrongNative,
    ZeroTtl,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TxnFault {
    ApplyThenFail,
    FailBeforeApply,
    Pending,
    WrongNative,
    ZeroRevision,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RangeFault {
    WrongKey,
    TwoPairs,
    More,
    WrongNative,
    ZeroHeader,
    InvalidMetadata,
}

#[derive(Clone, Debug, Default)]
struct Faults {
    grant: Option<GrantFault>,
    renew: Option<RenewFault>,
    txn: Option<TxnFault>,
    range: Option<(Vec<u8>, RangeFault)>,
}

struct DropWitness(Arc<Mutex<usize>>);

impl Drop for DropWitness {
    fn drop(&mut self) {
        *self.0.lock().unwrap() += 1;
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum ScriptInvocation {
    Connect(usize),
    Range(RangeSpec),
    Txn(ControlTxn),
    Provisioning(ProvisioningTxn),
    GrantTxn(GrantTxn),
    RecoveryTxn(RecoveryTxn),
    ActivationTxn(ActivationTxn),
    EnrollmentTxn(EnrollmentTxn),
    RecoveryTxnKind(RecoveryKind),
    Grant(i64),
    Renew(i64),
    AnyConnect,
    AnyRange,
    AnyTxn,
    AnyProvisioningTxn,
    AnyGrantTxn,
    AnyActivationTxn,
    AnyEnrollmentTxn,
    AnyGrant,
    AnyRenew,
}

impl ScriptInvocation {
    fn is_exact(&self) -> bool {
        matches!(
            self,
            Self::Connect(_)
                | Self::Range(_)
                | Self::Txn(_)
                | Self::Provisioning(_)
                | Self::GrantTxn(_)
                | Self::RecoveryTxn(_)
                | Self::ActivationTxn(_)
                | Self::EnrollmentTxn(_)
                | Self::Grant(_)
                | Self::Renew(_)
        )
    }

    fn matches(&self, actual: &ScriptInvocation) -> bool {
        match (self, actual) {
            (Self::AnyConnect, Self::Connect(_))
            | (Self::AnyRange, Self::Range(_))
            | (Self::AnyTxn, Self::Txn(_))
            | (Self::AnyProvisioningTxn, Self::Provisioning(_))
            | (Self::AnyGrantTxn, Self::GrantTxn(_))
            | (Self::AnyActivationTxn, Self::ActivationTxn(_))
            | (Self::AnyEnrollmentTxn, Self::EnrollmentTxn(_))
            | (Self::AnyGrant, Self::Grant(_))
            | (Self::AnyRenew, Self::Renew(_)) => true,
            (Self::RecoveryTxnKind(expected), Self::RecoveryTxn(actual)) => {
                *expected == actual.kind
            }
            (expected, actual) => expected == actual,
        }
    }
}

enum ScriptAction {
    Delegate,
    ControlError(ControlError),
    KvFailure(KvFailure),
    TxnReply(TxnReply),
    Lease(LeaseReply),
    TxnApplyThenError,
    TxnApplyThenMutateThenError(Box<dyn Fn(&mut Model) + Send + 'static>),
    /// No apply, one independent external mutation, then an unknown outcome.
    TxnFailThenMutateThenError(Box<dyn Fn(&mut Model) + Send + 'static>),
    TxnApplyThenDelay(tokio::time::Instant),
    TxnApplyThenPending,
    RangeReply(RangeReply),
    CaptureRangeThen(Box<dyn Fn(&mut Model) + Send + 'static>),
    RenewThenTtl(i64),
    GrantThenTtl(i64),
    Pending,
    Delay(tokio::time::Instant, Box<ScriptAction>),
    Pause {
        arrived: tokio::sync::oneshot::Sender<()>,
        release: tokio::sync::oneshot::Receiver<()>,
    },
    BeforeTxn(Box<dyn Fn(&mut Model) + Send + 'static>),
}

struct ScriptedCall {
    expected: ScriptInvocation,
    action: ScriptAction,
}

#[derive(Clone)]
struct Script {
    queue: Arc<Mutex<VecDeque<ScriptedCall>>>,
    strict: Arc<Mutex<bool>>,
}

impl Script {
    fn new() -> Self {
        Self {
            queue: Arc::new(Mutex::new(VecDeque::new())),
            strict: Arc::new(Mutex::new(false)),
        }
    }

    fn strict(&self) {
        assert!(self.queue.lock().unwrap().is_empty());
        *self.strict.lock().unwrap() = true;
    }

    fn assert_done(&self) {
        assert!(
            self.queue.lock().unwrap().is_empty(),
            "scripted actions were not consumed"
        );
        *self.strict.lock().unwrap() = false;
    }

    fn push(&self, expected: ScriptInvocation, action: ScriptAction) {
        if *self.strict.lock().unwrap() {
            assert!(
                expected.is_exact(),
                "strict scripts require exact invocations"
            );
        }
        self.queue
            .lock()
            .unwrap()
            .push_back(ScriptedCall { expected, action });
    }

    fn pause(
        &self,
        expected: ScriptInvocation,
    ) -> (
        tokio::sync::oneshot::Receiver<()>,
        tokio::sync::oneshot::Sender<()>,
    ) {
        let (arrived, arrived_rx) = tokio::sync::oneshot::channel();
        let (release_tx, release) = tokio::sync::oneshot::channel();
        self.push(expected, ScriptAction::Pause { arrived, release });
        (arrived_rx, release_tx)
    }

    fn take(&self, invocation: &ScriptInvocation) -> Option<ScriptAction> {
        let strict = *self.strict.lock().unwrap();
        let mut queue = self.queue.lock().unwrap();
        if strict {
            let front = queue
                .front()
                .expect("unexpected invocation after strict script exhausted");
            assert!(
                front.expected.is_exact() && front.expected == *invocation,
                "strict script invocation mismatch"
            );
            return queue.pop_front().map(|call| call.action);
        }
        if queue
            .front()
            .is_some_and(|call| call.expected.matches(invocation))
        {
            queue.pop_front().map(|call| call.action)
        } else {
            None
        }
    }
}

async fn resolve_action(action: ScriptAction, drops: Arc<Mutex<usize>>) -> ScriptAction {
    let mut action = action;
    loop {
        match action {
            ScriptAction::Delay(at, inner) => {
                let _witness = DropWitness(drops.clone());
                tokio::time::sleep_until(at).await;
                action = *inner;
            }
            ScriptAction::Pause { arrived, release } => {
                let _witness = DropWitness(drops.clone());
                let _ = arrived.send(());
                let _ = release.await;
                action = ScriptAction::Delegate;
            }
            other => return other,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Call {
    Range,
    Txn(ControlTxn),
    Provisioning(ProvisioningTxn),
    GrantTxn(GrantTxn),
    RecoveryTxn(RecoveryTxn),
    ActivationTxn(ActivationTxn),
    EnrollmentTxn(EnrollmentTxn),
    Grant(i64),
    Renew(i64),
}

/// Which admitted transaction route produced one fake submission.
enum TxnRoute {
    Control,
    Provisioning(ProvisioningTxn),
    Grant(GrantTxn),
    Recovery(RecoveryTxn),
    Activation(ActivationTxn),
    Enrollment(EnrollmentTxn),
}

type Image = (i64, BTreeMap<Vec<u8>, KvPair>);
type RaceWitness = (ControlTxn, Image, Image, TxnReply);

pub(super) struct FakeBackend {
    model: Arc<Mutex<Model>>,
    calls: Arc<Mutex<Vec<Call>>>,
    faults: Arc<Mutex<Faults>>,
    drops: Arc<Mutex<usize>>,
    script: Script,
    invocations: Arc<Mutex<Vec<ScriptInvocation>>>,
    race: Arc<Mutex<Option<RaceWitness>>>,
    enrollment_attempts: Arc<Mutex<Vec<tokio::time::Instant>>>,
    enrollment_constructions: Arc<Mutex<Vec<tokio::time::Instant>>>,
    enrollment_notify: Arc<tokio::sync::Notify>,
}

impl Kv for FakeBackend {
    fn range<'a>(
        &'a mut self,
        spec: RangeSpec,
    ) -> std::pin::Pin<
        Box<dyn std::future::Future<Output = Result<RangeReply, KvFailure>> + Send + 'a>,
    > {
        self.invocations
            .lock()
            .unwrap()
            .push(ScriptInvocation::Range(spec.clone()));
        Box::pin(async move {
            self.calls.lock().unwrap().push(Call::Range);
            let invocation = ScriptInvocation::Range(spec.clone());
            if let Some(action) = self.script.take(&invocation) {
                match resolve_action(action, self.drops.clone()).await {
                    ScriptAction::Delegate => {}
                    ScriptAction::KvFailure(error) => return Err(error),
                    ScriptAction::RangeReply(reply) => return Ok(reply),
                    ScriptAction::CaptureRangeThen(mutate) => {
                        let mut model = self.model.lock().unwrap();
                        let captured = model.range(&spec)?;
                        mutate(&mut model);
                        return Ok(captured);
                    }
                    ScriptAction::Pending => {
                        let _witness = DropWitness(self.drops.clone());
                        std::future::pending::<()>().await;
                        unreachable!();
                    }
                    _ => panic!("unsupported Range script action"),
                }
            }
            let mut reply = self.model.lock().unwrap().range(&spec)?;
            let fault = self.faults.lock().unwrap().range.clone();
            if let Some((key, fault)) = fault
                && spec.end.is_none()
                && spec.start == key
            {
                match fault {
                    RangeFault::WrongKey => {
                        if let Some(pair) = reply.pairs.first_mut() {
                            pair.key = b"/quervant/v1/control/wrong".to_vec();
                        } else {
                            reply.pairs.push(KvPair {
                                key: b"/quervant/v1/control/wrong".to_vec(),
                                value: vec![1],
                                create_revision: 1,
                                mod_revision: 1,
                                version: 1,
                                lease: 0,
                            });
                        }
                    }
                    RangeFault::TwoPairs => {
                        if let Some(pair) = reply.pairs.first().cloned() {
                            reply.pairs.push(pair);
                        }
                    }
                    RangeFault::More => reply.more = true,
                    RangeFault::WrongNative => reply.native_cluster_id = NATIVE ^ 1,
                    RangeFault::ZeroHeader => reply.native_cluster_id = 0,
                    RangeFault::InvalidMetadata => {
                        if let Some(pair) = reply.pairs.first_mut() {
                            pair.lease = -1;
                        }
                    }
                }
            }
            Ok(reply)
        })
    }

    fn txn<'a>(
        &'a mut self,
        _spec: TxnSpec,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<TxnReply, KvFailure>> + Send + 'a>>
    {
        // The D02 transaction path must never be reached through the bridge.
        panic!("D02 txn must not be called by the control plane");
    }
}

impl FakeBackend {
    /// Shared submission path for the three admitted transaction routes. The
    /// route marker changes only the recorded call/invocation; the independent
    /// MVCC model applies the same exact comparisons and writes.
    fn run_txn<'a>(
        &'a mut self,
        spec: ControlTxn,
        route: TxnRoute,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<TxnReply, KvFailure>> + Send + 'a>>
    {
        let (call, invocation) = match &route {
            TxnRoute::Control => (Call::Txn(spec.clone()), ScriptInvocation::Txn(spec.clone())),
            TxnRoute::Provisioning(spec) => (
                Call::Provisioning(spec.clone()),
                ScriptInvocation::Provisioning(spec.clone()),
            ),
            TxnRoute::Grant(spec) => (
                Call::GrantTxn(spec.clone()),
                ScriptInvocation::GrantTxn(spec.clone()),
            ),
            TxnRoute::Recovery(spec) => (
                Call::RecoveryTxn(spec.clone()),
                ScriptInvocation::RecoveryTxn(spec.clone()),
            ),
            TxnRoute::Activation(spec) => (
                Call::ActivationTxn(spec.clone()),
                ScriptInvocation::ActivationTxn(spec.clone()),
            ),
            TxnRoute::Enrollment(spec) => (
                Call::EnrollmentTxn(spec.clone()),
                ScriptInvocation::EnrollmentTxn(spec.clone()),
            ),
        };
        Box::pin(async move {
            self.calls.lock().unwrap().push(call);
            if let Some(action) = self.script.take(&invocation) {
                match resolve_action(action, self.drops.clone()).await {
                    ScriptAction::Delegate => {}
                    ScriptAction::KvFailure(error) => return Err(error),
                    ScriptAction::TxnReply(reply) => return Ok(reply),
                    ScriptAction::TxnApplyThenError => {
                        let reply = self.model.lock().unwrap().txn(&spec)?;
                        if !reply.succeeded {
                            panic!("apply-then-error requires a successful actual apply");
                        }
                        return Err(KvFailure::Unavailable);
                    }
                    ScriptAction::TxnApplyThenMutateThenError(mutate) => {
                        let mut model = self.model.lock().unwrap();
                        let reply = model.txn(&spec)?;
                        if !reply.succeeded {
                            panic!("apply-mutate-error requires a successful actual apply");
                        }
                        mutate(&mut model);
                        return Err(KvFailure::Unavailable);
                    }
                    ScriptAction::TxnFailThenMutateThenError(mutate) => {
                        let mut model = self.model.lock().unwrap();
                        mutate(&mut model);
                        return Err(KvFailure::Unavailable);
                    }
                    ScriptAction::TxnApplyThenDelay(at) => {
                        let reply = self.model.lock().unwrap().txn(&spec)?;
                        if !reply.succeeded {
                            panic!("apply-then-delay requires a successful actual apply");
                        }
                        let _witness = DropWitness(self.drops.clone());
                        tokio::time::sleep_until(at).await;
                        return Ok(reply);
                    }
                    ScriptAction::TxnApplyThenPending => {
                        let reply = self.model.lock().unwrap().txn(&spec)?;
                        if !reply.succeeded {
                            panic!("apply-then-pending requires a successful actual apply");
                        }
                        let _witness = DropWitness(self.drops.clone());
                        std::future::pending::<()>().await;
                        unreachable!();
                    }
                    ScriptAction::BeforeTxn(mutate) => {
                        let (pre, external, reply) = {
                            let mut model = self.model.lock().unwrap();
                            let pre = model_image(&model);
                            mutate(&mut model);
                            let external = model_image(&model);
                            let reply = model.txn(&spec)?;
                            if reply.succeeded {
                                panic!("BeforeTxn conflict fixture must produce a false compare");
                            }
                            assert_eq!(
                                model_image(&model),
                                external,
                                "false compare must leave the external-only image"
                            );
                            (pre, external, reply)
                        };
                        *self.race.lock().unwrap() = Some((spec.clone(), pre, external, reply));
                        return Ok(reply);
                    }
                    ScriptAction::Pending => {
                        let _witness = DropWitness(self.drops.clone());
                        std::future::pending::<()>().await;
                        unreachable!();
                    }
                    _ => panic!("unsupported Txn script action"),
                }
            }
            let txn_fault = self.faults.lock().unwrap().txn;
            match txn_fault {
                Some(TxnFault::Pending) => {
                    let _witness = DropWitness(self.drops.clone());
                    std::future::pending::<()>().await;
                    unreachable!();
                }
                Some(TxnFault::FailBeforeApply) => Err(KvFailure::Unavailable),
                Some(TxnFault::ApplyThenFail) => {
                    let reply = self.model.lock().unwrap().txn(&spec)?;
                    if !reply.succeeded {
                        panic!("apply-then-fail requires a successful actual apply");
                    }
                    Err(KvFailure::Unavailable)
                }
                Some(TxnFault::WrongNative) => Ok(TxnReply {
                    native_cluster_id: NATIVE ^ 1,
                    revision: self.model.lock().unwrap().revision + 1,
                    succeeded: true,
                }),
                Some(TxnFault::ZeroRevision) => Ok(TxnReply {
                    native_cluster_id: NATIVE,
                    revision: 0,
                    succeeded: true,
                }),
                None => self.model.lock().unwrap().txn(&spec),
            }
        })
    }
}

impl ControlBackend for FakeBackend {
    fn control_txn<'a>(
        &'a mut self,
        spec: ControlTxn,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<TxnReply, KvFailure>> + Send + 'a>>
    {
        self.invocations
            .lock()
            .unwrap()
            .push(ScriptInvocation::Txn(spec.clone()));
        self.run_txn(spec, TxnRoute::Control)
    }

    fn provisioning_txn<'a>(
        &'a mut self,
        spec: ProvisioningTxn,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<TxnReply, KvFailure>> + Send + 'a>>
    {
        if spec.validate().is_err() {
            return Box::pin(async { Err(KvFailure::InvalidResponse) });
        }
        self.invocations
            .lock()
            .unwrap()
            .push(ScriptInvocation::Provisioning(spec.clone()));
        let wire = ControlTxn {
            compares: spec.compares.clone(),
            writes: spec.writes.clone(),
        };
        self.run_txn(wire, TxnRoute::Provisioning(spec))
    }

    fn grant_txn<'a>(
        &'a mut self,
        spec: GrantTxn,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<TxnReply, KvFailure>> + Send + 'a>>
    {
        if spec.validate().is_err() {
            return Box::pin(async { Err(KvFailure::InvalidResponse) });
        }
        self.invocations
            .lock()
            .unwrap()
            .push(ScriptInvocation::GrantTxn(spec.clone()));
        let wire = ControlTxn {
            compares: spec.compares.clone(),
            writes: spec.writes.clone(),
        };
        self.run_txn(wire, TxnRoute::Grant(spec))
    }

    fn recovery_txn<'a>(
        &'a mut self,
        spec: RecoveryTxn,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<TxnReply, KvFailure>> + Send + 'a>>
    {
        if spec.validate().is_err() {
            return Box::pin(async { Err(KvFailure::InvalidResponse) });
        }
        self.invocations
            .lock()
            .unwrap()
            .push(ScriptInvocation::RecoveryTxn(spec.clone()));
        let wire = ControlTxn {
            compares: spec.compares.clone(),
            writes: spec.writes.clone(),
        };
        self.run_txn(wire, TxnRoute::Recovery(spec))
    }

    fn activation_txn<'a>(
        &'a mut self,
        spec: ActivationTxn,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<TxnReply, KvFailure>> + Send + 'a>>
    {
        if spec.validate().is_err() {
            return Box::pin(async { Err(KvFailure::InvalidResponse) });
        }
        self.invocations
            .lock()
            .unwrap()
            .push(ScriptInvocation::ActivationTxn(spec.clone()));
        let wire = ControlTxn {
            compares: spec.compares.clone(),
            writes: spec.writes.clone(),
        };
        self.run_txn(wire, TxnRoute::Activation(spec))
    }

    fn desired_txn<'a>(
        &'a mut self,
        spec: DesiredTxn,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<TxnReply, KvFailure>> + Send + 'a>>
    {
        if spec.validate().is_err() {
            return Box::pin(async { Err(KvFailure::InvalidResponse) });
        }
        self.invocations
            .lock()
            .unwrap()
            .push(ScriptInvocation::Txn(ControlTxn {
                compares: spec.compares.clone(),
                writes: spec.writes.clone(),
            }));
        let wire = ControlTxn {
            compares: spec.compares,
            writes: spec.writes,
        };
        self.run_txn(wire, TxnRoute::Control)
    }

    fn enrollment_txn<'a>(
        &'a mut self,
        spec: EnrollmentTxn,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<TxnReply, KvFailure>> + Send + 'a>>
    {
        if spec.validate().is_err() {
            return Box::pin(async { Err(KvFailure::InvalidResponse) });
        }
        self.invocations
            .lock()
            .unwrap()
            .push(ScriptInvocation::EnrollmentTxn(spec.clone()));
        self.enrollment_constructions
            .lock()
            .unwrap()
            .push(tokio::time::Instant::now());
        let wire = ControlTxn {
            compares: spec.compares.clone(),
            writes: spec.writes.clone(),
        };
        let attempts = Arc::clone(&self.enrollment_attempts);
        let notify = Arc::clone(&self.enrollment_notify);
        Box::pin(async move {
            attempts.lock().unwrap().push(tokio::time::Instant::now());
            notify.notify_waiters();
            self.run_txn(wire, TxnRoute::Enrollment(spec)).await
        })
    }

    fn grant_lease<'a>(
        &'a mut self,
        ttl: i64,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = ControlResult<LeaseReply>> + Send + 'a>>
    {
        self.invocations
            .lock()
            .unwrap()
            .push(ScriptInvocation::Grant(ttl));
        Box::pin(async move {
            self.calls.lock().unwrap().push(Call::Grant(ttl));
            let invocation = ScriptInvocation::Grant(ttl);
            if let Some(action) = self.script.take(&invocation) {
                match resolve_action(action, self.drops.clone()).await {
                    ScriptAction::Delegate => {}
                    ScriptAction::ControlError(error) => return Err(error),
                    ScriptAction::Lease(reply) => return Ok(reply),
                    ScriptAction::GrantThenTtl(ttl) => {
                        let mut reply = self.model.lock().unwrap().grant(ttl);
                        reply.ttl = ttl;
                        return Ok(reply);
                    }
                    ScriptAction::Pending => {
                        let _witness = DropWitness(self.drops.clone());
                        std::future::pending::<()>().await;
                        unreachable!();
                    }
                    _ => panic!("unsupported Grant script action"),
                }
            }
            let grant_fault = self.faults.lock().unwrap().grant;
            match grant_fault {
                Some(GrantFault::Error) => Err(ControlError::Unavailable),
                Some(GrantFault::WrongNative) => Err(ControlError::WrongCluster),
                Some(GrantFault::ZeroId | GrantFault::BadTtl) => Err(ControlError::LeaseUncertain),
                None => Ok(self.model.lock().unwrap().grant(ttl)),
            }
        })
    }

    fn renew_lease<'a>(
        &'a mut self,
        id: i64,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = ControlResult<LeaseReply>> + Send + 'a>>
    {
        self.invocations
            .lock()
            .unwrap()
            .push(ScriptInvocation::Renew(id));
        Box::pin(async move {
            self.calls.lock().unwrap().push(Call::Renew(id));
            let invocation = ScriptInvocation::Renew(id);
            if let Some(action) = self.script.take(&invocation) {
                match resolve_action(action, self.drops.clone()).await {
                    ScriptAction::Delegate => {}
                    ScriptAction::ControlError(error) => return Err(error),
                    ScriptAction::Lease(reply) => return Ok(reply),
                    ScriptAction::RenewThenTtl(ttl) => {
                        let mut reply = self.model.lock().unwrap().renew(id)?;
                        reply.ttl = ttl;
                        return Ok(reply);
                    }
                    ScriptAction::Pending => {
                        let _witness = DropWitness(self.drops.clone());
                        std::future::pending::<()>().await;
                        unreachable!();
                    }
                    _ => panic!("unsupported Renew script action"),
                }
            }
            let renew_fault = self.faults.lock().unwrap().renew;
            match renew_fault {
                Some(RenewFault::Error | RenewFault::ZeroTtl) => Err(ControlError::LeaseUncertain),
                Some(RenewFault::WrongNative) => Err(ControlError::WrongCluster),
                None => self.model.lock().unwrap().renew(id),
            }
        })
    }
}

#[derive(Clone)]
pub(super) struct FakeConnector {
    model: Arc<Mutex<Model>>,
    calls: Arc<Mutex<Vec<Call>>>,
    faults: Arc<Mutex<Faults>>,
    drops: Arc<Mutex<usize>>,
    endpoints: usize,
    connects: Arc<Mutex<Vec<usize>>>,
    connect_deadlines: Arc<Mutex<Vec<(usize, tokio::time::Instant)>>>,
    script: Script,
    invocations: Arc<Mutex<Vec<ScriptInvocation>>>,
    race: Arc<Mutex<Option<RaceWitness>>>,
    enrollment_attempts: Arc<Mutex<Vec<tokio::time::Instant>>>,
    enrollment_constructions: Arc<Mutex<Vec<tokio::time::Instant>>>,
    enrollment_notify: Arc<tokio::sync::Notify>,
}

impl FakeConnector {
    fn new(model: Arc<Mutex<Model>>) -> Self {
        Self {
            model,
            calls: Arc::new(Mutex::new(Vec::new())),
            faults: Arc::new(Mutex::new(Faults::default())),
            drops: Arc::new(Mutex::new(0)),
            endpoints: 1,
            connects: Arc::new(Mutex::new(Vec::new())),
            connect_deadlines: Arc::new(Mutex::new(Vec::new())),
            script: Script::new(),
            invocations: Arc::new(Mutex::new(Vec::new())),
            race: Arc::new(Mutex::new(None)),
            enrollment_attempts: Arc::new(Mutex::new(Vec::new())),
            enrollment_constructions: Arc::new(Mutex::new(Vec::new())),
            enrollment_notify: Arc::new(tokio::sync::Notify::new()),
        }
    }

    fn enrollment_attempt_instants(&self) -> Vec<tokio::time::Instant> {
        self.enrollment_attempts.lock().unwrap().clone()
    }

    fn enrollment_construction_instants(&self) -> Vec<tokio::time::Instant> {
        self.enrollment_constructions.lock().unwrap().clone()
    }

    fn enrollment_wait_notify(&self) -> &tokio::sync::Notify {
        &self.enrollment_notify
    }

    fn record_synthetic_enrollment_attempt_at(&self, instant: tokio::time::Instant) {
        self.enrollment_attempts.lock().unwrap().push(instant);
        self.enrollment_notify.notify_waiters();
    }

    async fn wait_enrollment_attempts(
        &self,
        count: usize,
        limit: Duration,
    ) -> Result<Vec<tokio::time::Instant>, String> {
        let mut deadline = crate::host::test_support::RealDeadline::new(limit);
        loop {
            let notified = self.enrollment_notify.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            let attempts = self.enrollment_attempt_instants();
            if attempts.len() >= count {
                return Ok(attempts);
            }
            tokio::select! {
                () = notified => {}
                () = deadline.expired() => {
                    return Err(format!(
                        "wait_enrollment_attempts timed out after {limit:?}: operation=enrollment_attempts expected={count} observed={} last_attempt={:?}",
                        attempts.len(),
                        attempts.last(),
                    ));
                }
            }
        }
    }

    fn script(&self) -> Script {
        self.script.clone()
    }

    fn invocations(&self) -> Vec<ScriptInvocation> {
        self.invocations.lock().unwrap().clone()
    }

    fn connect_deadlines(&self) -> Vec<(usize, tokio::time::Instant)> {
        self.connect_deadlines.lock().unwrap().clone()
    }

    fn race_witness(&self) -> Option<RaceWitness> {
        self.race.lock().unwrap().clone()
    }

    fn set_faults(&self, faults: Faults) {
        *self.faults.lock().unwrap() = faults;
    }

    fn drops(&self) -> usize {
        *self.drops.lock().unwrap()
    }

    fn with_endpoints(mut self, endpoints: usize) -> Self {
        self.endpoints = endpoints;
        self
    }

    fn calls(&self) -> Vec<Call> {
        self.calls.lock().unwrap().clone()
    }

    fn txn_calls(&self) -> usize {
        self.calls()
            .iter()
            .filter(|call| matches!(call, Call::Txn(_)))
            .count()
    }

    fn grant_txn_calls(&self) -> usize {
        self.calls()
            .iter()
            .filter(|call| matches!(call, Call::GrantTxn(_)))
            .count()
    }

    fn recovery_txn_calls(&self) -> usize {
        self.calls()
            .iter()
            .filter(|call| matches!(call, Call::RecoveryTxn(_)))
            .count()
    }

    fn connects(&self) -> Vec<usize> {
        self.connects.lock().unwrap().clone()
    }
}

impl Connector for FakeConnector {
    type Backend = FakeBackend;

    fn endpoint_count(&self) -> usize {
        self.endpoints
    }

    fn cluster_id(&self) -> ClusterId {
        cid()
    }

    fn native(&self) -> u64 {
        NATIVE
    }

    fn connect<'a>(
        &'a self,
        index: usize,
        deadline: tokio::time::Instant,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = ControlResult<FakeBackend>> + Send + 'a>>
    {
        self.invocations
            .lock()
            .unwrap()
            .push(ScriptInvocation::Connect(index));
        self.connect_deadlines
            .lock()
            .unwrap()
            .push((index, deadline));
        Box::pin(async move {
            self.connects.lock().unwrap().push(index);
            let invocation = ScriptInvocation::Connect(index);
            if let Some(action) = self.script.take(&invocation) {
                match resolve_action(action, self.drops.clone()).await {
                    ScriptAction::Delegate => {}
                    ScriptAction::ControlError(error) => return Err(error),
                    ScriptAction::Pending => {
                        let _witness = DropWitness(self.drops.clone());
                        std::future::pending::<()>().await;
                        unreachable!();
                    }
                    _ => panic!("unsupported Connect script action"),
                }
            }
            Ok(FakeBackend {
                model: self.model.clone(),
                calls: self.calls.clone(),
                faults: self.faults.clone(),
                drops: self.drops.clone(),
                script: self.script.clone(),
                invocations: self.invocations.clone(),
                race: self.race.clone(),
                enrollment_attempts: self.enrollment_attempts.clone(),
                enrollment_constructions: self.enrollment_constructions.clone(),
                enrollment_notify: self.enrollment_notify.clone(),
            })
        })
    }
}

fn deadline() -> tokio::time::Instant {
    tokio::time::Instant::now() + Duration::from_secs(10)
}

// ---------------------------------------------------------------------------
// Independent QCAT catalog fixture.
// ---------------------------------------------------------------------------

const QCAT_DOMAIN: &[u8] = b"quervant-catalog-record-v1\0";

fn qcat(kind: u8, body: &[u8]) -> Vec<u8> {
    let mut frame = Vec::new();
    frame.extend_from_slice(b"QCAT");
    frame.extend_from_slice(&1u16.to_be_bytes());
    frame.push(kind);
    frame.push(0);
    frame.extend_from_slice(&u32::try_from(body.len()).unwrap().to_be_bytes());
    frame.extend_from_slice(body);
    let mut hasher = Sha256::new();
    hasher.update(QCAT_DOMAIN);
    hasher.update(&frame);
    let mut out = frame;
    out.extend_from_slice(&hasher.finalize());
    out
}

fn meta_key() -> Vec<u8> {
    b"/quervant/v1/catalog/meta".to_vec()
}
fn index_key(id: u64) -> Vec<u8> {
    format!("/quervant/v1/catalog/indexes/{id:016x}").into_bytes()
}
fn name_key(name: &str) -> Vec<u8> {
    format!("/quervant/v1/catalog/names/{name}").into_bytes()
}
fn schema_key(id: u64, version: u64) -> Vec<u8> {
    format!("/quervant/v1/catalog/schemas/{id:016x}/{version:016x}").into_bytes()
}

struct CatalogSeed {
    sha: [u8; 32],
    schema_version: u64,
}

/// Seed a valid D02 catalog with one `Creating` index named `alpha`.
fn seed_catalog(model: &mut Model, count: u32) -> CatalogSeed {
    seed_named_index(model, 1, "alpha", count, &simple_schema(), 2)
}

fn seed_named_index(
    model: &mut Model,
    id: u64,
    name: &str,
    count: u32,
    schema: &Schema,
    base_revision: i64,
) -> CatalogSeed {
    let descriptor = SchemaDescriptor::from_schema(schema).unwrap();
    let sha = *descriptor.sha();
    let schema_version = 1u64;

    let mut meta0 = Vec::new();
    meta0.extend_from_slice(&CID_BYTES);
    meta0.extend_from_slice(&NATIVE.to_be_bytes());
    meta0.extend_from_slice(&1u64.to_be_bytes());
    meta0.extend_from_slice(&0u64.to_be_bytes());
    model.put_at(base_revision - 1, meta_key(), qcat(1, &meta0), 0);

    let mut meta1 = Vec::new();
    meta1.extend_from_slice(&CID_BYTES);
    meta1.extend_from_slice(&NATIVE.to_be_bytes());
    meta1.extend_from_slice(&(id + 1).to_be_bytes());
    meta1.extend_from_slice(&1u64.to_be_bytes());
    model.put_at(base_revision, meta_key(), qcat(1, &meta1), 0);

    let name_bytes = name.as_bytes();
    let mut index = Vec::new();
    index.extend_from_slice(&CID_BYTES);
    index.extend_from_slice(&id.to_be_bytes());
    index.push(u8::try_from(name_bytes.len()).unwrap());
    index.extend_from_slice(name_bytes);
    index.push(1); // Creating
    index.extend_from_slice(&1u64.to_be_bytes()); // entry version
    index.extend_from_slice(&schema_version.to_be_bytes());
    index.extend_from_slice(&sha);
    index.extend_from_slice(&count.to_be_bytes());
    index.extend_from_slice(&1u16.to_be_bytes());
    index.extend_from_slice(&1u64.to_be_bytes());
    model.put_at(base_revision, index_key(id), qcat(2, &index), 0);

    let mut name_body = Vec::new();
    name_body.extend_from_slice(&CID_BYTES);
    name_body.push(u8::try_from(name_bytes.len()).unwrap());
    name_body.extend_from_slice(name_bytes);
    name_body.extend_from_slice(&id.to_be_bytes());
    model.put_at(base_revision, name_key(name), qcat(3, &name_body), 0);

    let bytes = descriptor.bytes();
    let mut schema_body = Vec::new();
    schema_body.extend_from_slice(&CID_BYTES);
    schema_body.extend_from_slice(&id.to_be_bytes());
    schema_body.extend_from_slice(&schema_version.to_be_bytes());
    schema_body.extend_from_slice(&u32::try_from(bytes.len()).unwrap().to_be_bytes());
    schema_body.extend_from_slice(bytes);
    schema_body.extend_from_slice(&sha);
    model.put_at(
        base_revision,
        schema_key(id, schema_version),
        qcat(4, &schema_body),
        0,
    );

    CatalogSeed {
        sha,
        schema_version,
    }
}

fn model_with_catalog(count: u32) -> (Arc<Mutex<Model>>, CatalogSeed) {
    let mut model = Model::new();
    let seed = seed_catalog(&mut model, count);
    (Arc::new(Mutex::new(model)), seed)
}

async fn bootstrap(connector: &FakeConnector) {
    let backend = connector.connect(0, deadline()).await.unwrap();
    let mut store = Store::new(backend, cid(), NATIVE);
    store.bootstrap(deadline()).await.unwrap();
}

fn profile(id: u64, domain: u32, roles: RoleMask, reader: u8, writer: u8, boot: u8) -> NodeProfile {
    let capacity = NodeCapacity::new(reader, writer, boot, 12, 16).unwrap();
    NodeProfile::new(
        NodeId::new(id).unwrap(),
        FailureDomain::new(domain).unwrap(),
        roles,
        capacity,
    )
    .unwrap()
}

fn advert(roles: RoleMask) -> Advertisement {
    Advertisement::new(roles, 1, 0).unwrap()
}

fn policy() -> PlacementPolicy {
    PlacementPolicy::new(2, 2, 3, 3, 4).unwrap()
}

fn policy_one() -> PlacementPolicy {
    PlacementPolicy::new(1, 2, 3, 3, 4).unwrap()
}

// ===========================================================================
// U01 — identity, profile and policy bounds.
// ===========================================================================

// ===========================================================================
// U02 — literal codec vectors and corruption.
// ===========================================================================

const TERM0: &str = "5143544c0001010000000020212121212121212121212121212121210102030405060708000000000000000005a13c275578153350c9d663a56731a3c29fb1fd16c577b17a91991312a2cf82";
const TERM1: &str = "5143544c000101000000002021212121212121212121212121212121010203040506070800000000000000013015b62a3f3c668ca11e3b74d1765382fe523ed4103021fa1c49223070faecf3";
const STATE0: &str = "5143544c000102000000002a212121212121212121212121212121210102030405060708000000000000000000000000000000000000665fe531835151f2bb05f68398dddc6be81e5810f7698931beb6e0d48bbc84d6";
const LEADER1: &str = "5143544c0001030000000030212121212121212121212121212121210102030405060708000000000000000100000000000000010000000000000064da91f42feca8d7bd98c229f1341e4d253fc6522768d9cdbaba9db00b81634794";
const EPOCH1: &str = "5143544c000104000000002821212121212121212121212121212121010203040506070800000000000000010000000000000001fb355107a9e52236cc89fa69b4a151be160a38ee80ac99170bed3bda2d884c6e";
const LIVE1: &str = "5143544c000105000000003e2121212121212121212121212121212101020304050607080000000000000001000000000000000100000000000000650000000000000000030001000000b65a9880d262e68b8c279de13e02b61dff8277fd4f3a8692bcf266cd05252e93";
const LIVE_READY: &str = "5143544c000105000000007b212121212121212121212121212121210102030405060708000000000000000100000000000000010000000000000065000000000000000203000100000100000000000000010000000000000000000000040200000000000000077171717171717171717171717171717171717171717171717171717171717171c1b0ff120e8118a655b27b254166f84e88c1c094e8d940b012b5d44ec5c100d5";
const STATE_PROFILE_MANAGED: &str = "5143544c000102000000008c21212121212121212121212121212121010203040506070800000000000000020000000000000001010000000000000001000000010301020201000c001001000000000000000100000000000000010a4f46f5b7d5abfd028468fac4ed2de1d6e18ee6db4f4f674ff0ae9760d84dad00000001000100000000000000010200020003000300040000000000008d6bcc94b55239300e95d6b8ef216ca6dfe9174724745d2afe53144f44b227bf";

/// Recompute the QCTL checksum after a header/body mutation (test helper).
fn resign(frame: &[u8]) -> Vec<u8> {
    let signed = &frame[..frame.len() - 32];
    let mut hasher = Sha256::new();
    hasher.update(b"quervant-control-record-v1\0");
    hasher.update(signed);
    let mut out = signed.to_vec();
    out.extend_from_slice(&hasher.finalize());
    out
}

// ===========================================================================
// U03 — explicit bootstrap.
// ===========================================================================

// ===========================================================================
// U04 — exact election and standby.
// ===========================================================================

// ===========================================================================
// U05 — stale leader fence and term exhaustion.
// ===========================================================================

// ===========================================================================
// U09/U10/U11/U12 — node registration, reports and corruption.
// ===========================================================================

// ===========================================================================
// U19/U20/U21/U24/U25 — scheduler invariants via the real driver.
// ===========================================================================

async fn read_view(connector: &FakeConnector) -> super::types::ControlView {
    let backend = connector.connect(0, deadline()).await.unwrap();
    let mut store = Store::new(backend, cid(), NATIVE);
    store
        .snapshot(deadline(), None, None)
        .await
        .unwrap()
        .to_view()
        .unwrap()
}

// ===========================================================================
// U28 — strict deadline helper.
// ===========================================================================

// ===========================================================================
// U30 — submitted outcomes and no blind retry.
// ===========================================================================

// ===========================================================================
// U33 — endpoints and Debug redaction.
// ===========================================================================

// ===========================================================================
// U34 — control transaction bounds.
// ===========================================================================

// ===========================================================================
// U35 — public contract and D02 bridge regression.
// ===========================================================================

// Each corrupt fixture starts from an actually admitted managed index. Merely
// acquiring a coordinator does not cause snapshot() to read an unmanaged index.

// ===========================================================================
// Telemetry capture and redaction (the one trace parent beyond the 35 families).
// ===========================================================================

#[derive(Clone, Debug, PartialEq, Eq)]
struct CapturedEvent {
    target: String,
    level: tracing::Level,
    fields: BTreeMap<String, String>,
}

#[derive(Default)]
struct FieldVisitor {
    fields: BTreeMap<String, String>,
}

impl FieldVisitor {
    fn insert(&mut self, name: &str, value: String) {
        if self.fields.insert(name.to_owned(), value).is_some() {
            panic!("duplicate tracing field");
        }
    }
}

impl tracing::field::Visit for FieldVisitor {
    fn record_str(&mut self, field: &tracing::field::Field, value: &str) {
        self.insert(field.name(), value.to_owned());
    }

    fn record_u64(&mut self, field: &tracing::field::Field, value: u64) {
        self.insert(field.name(), value.to_string());
    }

    fn record_i64(&mut self, field: &tracing::field::Field, value: i64) {
        self.insert(field.name(), value.to_string());
    }

    fn record_bool(&mut self, field: &tracing::field::Field, value: bool) {
        self.insert(field.name(), value.to_string());
    }

    fn record_debug(&mut self, field: &tracing::field::Field, value: &dyn std::fmt::Debug) {
        self.insert(field.name(), format!("{value:?}"));
    }
}

thread_local! {
    static TRACE_CAPTURE: std::cell::RefCell<Option<Arc<Mutex<Vec<CapturedEvent>>>>> =
        const { std::cell::RefCell::new(None) };
}

struct GlobalCapture;

impl tracing::Subscriber for GlobalCapture {
    fn register_callsite(
        &self,
        _metadata: &'static tracing::Metadata<'static>,
    ) -> tracing::subscriber::Interest {
        tracing::subscriber::Interest::always()
    }

    fn max_level_hint(&self) -> Option<tracing::level_filters::LevelFilter> {
        Some(tracing::level_filters::LevelFilter::TRACE)
    }

    fn enabled(&self, metadata: &tracing::Metadata<'_>) -> bool {
        metadata.target() == "quervant_distributed::control"
    }

    fn new_span(&self, _span: &tracing::span::Attributes<'_>) -> tracing::span::Id {
        tracing::span::Id::from_u64(1)
    }

    fn record(&self, _span: &tracing::span::Id, _values: &tracing::span::Record<'_>) {}

    fn record_follows_from(&self, _span: &tracing::span::Id, _follows: &tracing::span::Id) {}

    fn event(&self, event: &tracing::Event<'_>) {
        let mut visitor = FieldVisitor::default();
        event.record(&mut visitor);
        let captured = CapturedEvent {
            target: event.metadata().target().to_owned(),
            level: *event.metadata().level(),
            fields: visitor.fields,
        };
        let _ = TRACE_CAPTURE.try_with(|slot| {
            if let Some(events) = slot.borrow().as_ref() {
                events.lock().unwrap().push(captured.clone());
            }
        });
    }

    fn enter(&self, _span: &tracing::span::Id) {}

    fn exit(&self, _span: &tracing::span::Id) {}
}

fn install_global_capture() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        let _ = tracing::subscriber::set_global_default(GlobalCapture);
    });
}

struct TraceScope {
    events: Arc<Mutex<Vec<CapturedEvent>>>,
}

impl TraceScope {
    fn new() -> Self {
        install_global_capture();
        let events = Arc::new(Mutex::new(Vec::new()));
        let installed = events.clone();
        TRACE_CAPTURE.with(|slot| *slot.borrow_mut() = Some(installed));
        Self { events }
    }

    fn events(&self) -> Vec<CapturedEvent> {
        self.events.lock().unwrap().clone()
    }

    fn lines(&self) -> Vec<String> {
        self.events()
            .iter()
            .map(|event| {
                format!(
                    "{}/{}/{}",
                    event.target,
                    event
                        .fields
                        .get("event_kind")
                        .map(String::as_str)
                        .unwrap_or(""),
                    event
                        .fields
                        .get("outcome")
                        .map(String::as_str)
                        .unwrap_or("")
                )
            })
            .collect()
    }

    fn count(&self, event_kind: &str, outcome: &str) -> usize {
        self.events()
            .iter()
            .filter(|event| {
                event.fields.get("event_kind").map(String::as_str) == Some(event_kind)
                    && event.fields.get("outcome").map(String::as_str) == Some(outcome)
            })
            .count()
    }
}

impl Drop for TraceScope {
    fn drop(&mut self) {
        TRACE_CAPTURE.with(|slot| *slot.borrow_mut() = None);
    }
}

// ===========================================================================
// Fault-injection and guard families (U06–U08, U13–U15).
// ===========================================================================

async fn snapshot_of(
    connector: &FakeConnector,
    extra_index: Option<IndexId>,
    extra_node: Option<NodeId>,
) -> ControlResult<super::store::Snapshot> {
    let backend = connector.connect(0, deadline()).await.unwrap();
    let mut store = Store::new(backend, cid(), NATIVE);
    store.snapshot(deadline(), extra_index, extra_node).await
}

fn compare_label(compare: &ControlCompare) -> String {
    let (kind, key) = match compare {
        ControlCompare::VersionEq(key, _) => ("version", key),
        ControlCompare::ModRevisionEq(key, _) => ("mod", key),
        ControlCompare::ValueEq(key, _) => ("value", key),
        ControlCompare::LeaseEq(key, _) => ("lease", key),
        ControlCompare::PrefixVersionZero(key) => ("prefix", key),
        ControlCompare::PrefixModRevisionBefore { prefix, .. } => ("range-mod-before", prefix),
    };
    let key = String::from_utf8_lossy(key);
    format!("{kind}:{key}")
}

// U06 — leader lease verification and ambiguous election.

// U07 — explicit resignation and cancellation of a pending transaction.

// U08 — exact ordered desired-write guard set.

// U13 — pinned snapshot never falls back to a newer revision.

// U14 — range response admission.

// U15 — control record relationships.

// Codec structural relationships that are unreachable through valid encodes.

// ===========================================================================
// Configuration, admission bounds and scheduler oracles (U16–U27).
// ===========================================================================

fn wide_profile(
    id: u64,
    domain: u32,
    roles: RoleMask,
    reader: u8,
    writer: u8,
    boot: u8,
) -> NodeProfile {
    NodeProfile::new(
        NodeId::new(id).unwrap(),
        FailureDomain::new(domain).unwrap(),
        roles,
        NodeCapacity::new(reader, writer, boot, 64, 64).unwrap(),
    )
    .unwrap()
}

// Seed multiple valid D02 indexes with sequential catalog versions.
fn seed_indexes(model: &mut Model, specs: &[(u64, u32)]) -> Vec<(IndexId, [u8; 32])> {
    let descriptor = SchemaDescriptor::from_schema(&simple_schema()).unwrap();
    let sha = *descriptor.sha();
    let mut base = 1i64;
    let mut meta0 = Vec::new();
    meta0.extend_from_slice(&CID_BYTES);
    meta0.extend_from_slice(&NATIVE.to_be_bytes());
    meta0.extend_from_slice(&1u64.to_be_bytes());
    meta0.extend_from_slice(&0u64.to_be_bytes());
    model.put_at(base, meta_key(), qcat(1, &meta0), 0);
    let mut out = Vec::new();
    for (ordinal, (id, count)) in specs.iter().enumerate() {
        let catalog_version = ordinal as u64 + 1;
        base += 1;
        let mut meta = Vec::new();
        meta.extend_from_slice(&CID_BYTES);
        meta.extend_from_slice(&NATIVE.to_be_bytes());
        meta.extend_from_slice(&(id + 1).to_be_bytes());
        meta.extend_from_slice(&catalog_version.to_be_bytes());
        model.put_at(base, meta_key(), qcat(1, &meta), 0);
        let index_name = format!("index{ordinal}");
        let name_bytes = index_name.as_bytes();
        let mut index = Vec::new();
        index.extend_from_slice(&CID_BYTES);
        index.extend_from_slice(&id.to_be_bytes());
        index.push(u8::try_from(name_bytes.len()).unwrap());
        index.extend_from_slice(name_bytes);
        index.push(1);
        index.extend_from_slice(&catalog_version.to_be_bytes());
        index.extend_from_slice(&1u64.to_be_bytes());
        index.extend_from_slice(&sha);
        index.extend_from_slice(&count.to_be_bytes());
        index.extend_from_slice(&1u16.to_be_bytes());
        index.extend_from_slice(&1u64.to_be_bytes());
        model.put_at(base, index_key(*id), qcat(2, &index), 0);
        let mut name_body = Vec::new();
        name_body.extend_from_slice(&CID_BYTES);
        name_body.push(u8::try_from(name_bytes.len()).unwrap());
        name_body.extend_from_slice(name_bytes);
        name_body.extend_from_slice(&id.to_be_bytes());
        model.put_at(base, name_key(&index_name), qcat(3, &name_body), 0);
        let bytes = descriptor.bytes();
        let mut schema_body = Vec::new();
        schema_body.extend_from_slice(&CID_BYTES);
        schema_body.extend_from_slice(&id.to_be_bytes());
        schema_body.extend_from_slice(&1u64.to_be_bytes());
        schema_body.extend_from_slice(&u32::try_from(bytes.len()).unwrap().to_be_bytes());
        schema_body.extend_from_slice(bytes);
        schema_body.extend_from_slice(&sha);
        model.put_at(base, schema_key(*id, 1), qcat(4, &schema_body), 0);
        out.push((IndexId::new(*id).unwrap(), sha));
    }
    out
}

// U17 — manage admission bounds and catalog identity.

// A deleted tombstone is invalid for manage.
fn seed_deleted_index(model: &mut Model, id: u64) -> IndexId {
    let descriptor = SchemaDescriptor::from_schema(&simple_schema()).unwrap();
    let sha = *descriptor.sha();
    let mut meta0 = Vec::new();
    meta0.extend_from_slice(&CID_BYTES);
    meta0.extend_from_slice(&NATIVE.to_be_bytes());
    meta0.extend_from_slice(&1u64.to_be_bytes());
    meta0.extend_from_slice(&0u64.to_be_bytes());
    model.put_at(1, meta_key(), qcat(1, &meta0), 0);
    let mut meta = Vec::new();
    meta.extend_from_slice(&CID_BYTES);
    meta.extend_from_slice(&NATIVE.to_be_bytes());
    meta.extend_from_slice(&(id + 1).to_be_bytes());
    meta.extend_from_slice(&1u64.to_be_bytes());
    model.put_at(2, meta_key(), qcat(1, &meta), 0);
    let mut index = Vec::new();
    index.extend_from_slice(&CID_BYTES);
    index.extend_from_slice(&id.to_be_bytes());
    index.push(5);
    index.extend_from_slice(b"deadx");
    index.push(3); // Deleted
    index.extend_from_slice(&1u64.to_be_bytes());
    index.extend_from_slice(&1u64.to_be_bytes());
    index.extend_from_slice(&sha);
    index.extend_from_slice(&1u32.to_be_bytes());
    index.extend_from_slice(&1u16.to_be_bytes());
    index.extend_from_slice(&1u64.to_be_bytes());
    model.put_at(2, index_key(id), qcat(2, &index), 0);
    let bytes = descriptor.bytes();
    let mut schema_body = Vec::new();
    schema_body.extend_from_slice(&CID_BYTES);
    schema_body.extend_from_slice(&id.to_be_bytes());
    schema_body.extend_from_slice(&1u64.to_be_bytes());
    schema_body.extend_from_slice(&u32::try_from(bytes.len()).unwrap().to_be_bytes());
    schema_body.extend_from_slice(bytes);
    schema_body.extend_from_slice(&sha);
    model.put_at(2, schema_key(id, 1), qcat(4, &schema_body), 0);
    IndexId::new(id).unwrap()
}

// U21 — bootstrap pending and per-node boot budgets.

async fn drive_ready(coord: &mut CoordinatorDriver<FakeConnector>, max: usize) {
    for _ in 0..max {
        match coord.tick().await {
            Ok(CoordinatorTick::Stable { .. }) => return,
            Ok(_) => {}
            Err(
                ControlError::Unavailable
                | ControlError::Deadline
                | ControlError::Conflict
                | ControlError::SnapshotExpired
                | ControlError::AmbiguousWrite
                | ControlError::LeaseUncertain
                | ControlError::LeaseLost
                | ControlError::NotLeader,
            ) => {}
            Err(other) => panic!("unexpected tick error: {other:?}"),
        }
    }
}

// U22 — deterministic candidate ordering and tie-breaks.

// U23 — finite independent scheduler candidate oracle.
fn synthetic_pair(key: Vec<u8>, value: Vec<u8>) -> KvPair {
    KvPair {
        key,
        value,
        create_revision: 1,
        mod_revision: 1,
        version: 1,
        lease: 0,
    }
}

fn synthetic_snapshot(
    state: StateRecord,
    live: &BTreeMap<u64, u32>,
    reports: &[(u64, u32, u64, u64)],
) -> super::store::Snapshot {
    let guard = crate::catalog::store::ControlCatalogGuard {
        view: crate::catalog::CatalogView::new(
            cid(),
            NATIVE,
            1,
            crate::catalog::CatalogVersion::new(0),
        )
        .unwrap(),
        meta_bytes: vec![1],
        meta_mod_revision: 1,
    };
    let term = TermRecord { term: 1 };
    let term_pair = synthetic_pair(
        b"/quervant/v1/control/term".to_vec(),
        codec::encode_term(&CID_BYTES, NATIVE, term),
    );
    let state_pair = synthetic_pair(
        b"/quervant/v1/control/state".to_vec(),
        codec::encode_state(&CID_BYTES, NATIVE, &state),
    );
    let mut nodes = BTreeMap::new();
    for profile in &state.profiles {
        let node = profile.profile.node_id();
        let epoch_record = EpochRecord {
            node_id: node,
            incarnation: Incarnation::new(1).unwrap(),
        };
        let epoch = Some(epoch_record);
        let live_record = live.get(&node.get()).map(|_| {
            let mut stored = Vec::new();
            for (index, shard, rev, generation) in reports {
                if *index != 1 {
                    continue;
                }
                stored.push(StoredReport {
                    index_id: id1(),
                    shard: *shard,
                    assignment_rev: AssignmentRevision::new(*rev).unwrap(),
                    report: ReaderReport::ReportedReady {
                        generation: *generation,
                        manifest_digest: [0x71; 32],
                    },
                });
            }
            stored.sort_by_key(StoredReport::order_key);
            LiveRecord {
                node_id: node,
                incarnation: Incarnation::new(1).unwrap(),
                lease_id: 100 + i64::try_from(node.get()).unwrap(),
                report_seq: 1,
                advert: Advertisement::new(profile.profile.roles(), 1, 0).unwrap(),
                reports: stored,
            }
        });
        let live_pair = live_record.as_ref().map(|live| {
            synthetic_pair(live_key(node), codec::encode_live(&CID_BYTES, NATIVE, live))
        });
        nodes.insert(
            node,
            NodeObs {
                epoch_pair: Some(synthetic_pair(
                    epoch_key(node),
                    codec::encode_epoch(&CID_BYTES, NATIVE, epoch_record),
                )),
                live_pair,
                epoch,
                live: live_record,
            },
        );
    }
    super::store::Snapshot {
        cluster_id: cid(),
        guard,
        revision: 1,
        term_pair,
        state_pair,
        leader_pair: None,
        term,
        state,
        leader: None,
        nodes,
        catalog_entries: {
            let mut entries = BTreeMap::new();
            entries.insert(
                id1(),
                Some(IndexMetadata {
                    cluster_id: cid(),
                    index_id: id1(),
                    name: IndexName::new("alpha").unwrap(),
                    lifecycle: IndexLifecycle::Creating,
                    entry_version: EntryVersion::new(1).unwrap(),
                    schema_version: SchemaVersion::new(1).unwrap(),
                    schema_sha: [1; 32],
                    routing: RoutingTopology::new(1).unwrap(),
                }),
            );
            entries
        },
    }
}

fn oracle_select_reader(
    profiles: &[NodeProfile],
    live: &BTreeMap<u64, u32>,
    existing: Option<u64>,
    policy: PlacementPolicy,
) -> Option<u64> {
    let mut used: BTreeMap<u64, (u32, u32, u64, u64)> = BTreeMap::new();
    if let Some(existing) = existing {
        let entry = used.entry(existing).or_default();
        entry.1 += 1;
        entry.2 += u64::from(policy.reader_mem());
        entry.3 += u64::from(policy.reader_disk());
    }
    let existing_domain = existing.and_then(|node| {
        profiles
            .iter()
            .find(|profile| profile.node_id().get() == node)
            .map(|profile| profile.domain().get())
    });
    let mut best: Option<((u32, u64, u64, u64), u64)> = None;
    for profile in profiles {
        let node = profile.node_id().get();
        if !profile.roles().has_reader() || !live.contains_key(&node) {
            continue;
        }
        let capacity = profile.capacity();
        let current = used.get(&node).copied().unwrap_or_default();
        if current.1 + 1 > u32::from(capacity.reader_slots())
            || current.2 + u64::from(policy.reader_mem()) > u64::from(capacity.memory_units())
            || current.3 + u64::from(policy.reader_disk()) > u64::from(capacity.disk_units())
        {
            continue;
        }
        if existing_domain == Some(profile.domain().get()) {
            continue;
        }
        let score = (current.0 + current.1, current.2, current.3, node);
        if best
            .as_ref()
            .is_none_or(|(best_score, _)| score < *best_score)
        {
            best = Some((score, node));
        }
    }
    best.map(|(_, node)| node)
}

// U26 — replacement cancellation and writer-intent transitions.

// U27 — observational diagnostics never claim data-plane readiness.

// ===========================================================================
// Local session budget, renewal outcomes and pending-future ownership (U29/U32).
// ===========================================================================

// ===========================================================================
// U11 — full report phase matrix.
// ===========================================================================

// ===========================================================================
// U19 — candidate role, format, domain and draining constraints.
// ===========================================================================

type CandidateFixture = (u64, u32, RoleMask, u8, u8, u8, u16, u16);

fn candidate_snapshot(
    profiles: Vec<CandidateFixture>,
    live: &[u64],
    existing_reader: Option<u64>,
) -> super::store::Snapshot {
    let profiles: Vec<ProfileRecord> = profiles
        .into_iter()
        .map(
            |(id, domain, roles, reader, writer, boot, mem, disk)| ProfileRecord {
                profile: NodeProfile::new(
                    NodeId::new(id).unwrap(),
                    FailureDomain::new(domain).unwrap(),
                    roles,
                    NodeCapacity::new(reader, writer, boot, mem, disk).unwrap(),
                )
                .unwrap(),
                mode: NodeMode::Enabled,
            },
        )
        .collect();
    let readers = existing_reader
        .map(|node| {
            vec![ReaderRecord {
                node_id: NodeId::new(node).unwrap(),
                incarnation: Incarnation::new(1).unwrap(),
                assignment_rev: AssignmentRevision::new(1).unwrap(),
                mode: ReaderMode::Assign,
            }]
        })
        .unwrap_or_default();
    let state = StateRecord {
        state_rev: 1,
        last_writing_term: 1,
        profiles,
        managed: vec![ManagedRecord {
            index_id: id1(),
            schema_version: SchemaVersion::new(1).unwrap(),
            schema_sha: [1; 32],
            shard_count: 1,
            routing_hash: 1,
            routing_version: 1,
            policy: policy(),
            shards: vec![ShardRecord {
                shard_number: 0,
                writer: None,
                readers,
            }],
        }],
    };
    let live_map: BTreeMap<u64, u32> = live.iter().map(|node| (*node, 1)).collect();
    synthetic_snapshot(state, &live_map, &[])
}

// ===========================================================================
// U18 — catalog schema reset reconciliation, and U31 — sticky endpoints.
// ===========================================================================

/// Replace the seeded index schema (D02 metadata-only change) at a new revision.
fn replace_schema_in_place(model: &mut Model, id: u64, name: &str, count: u32, schema: &Schema) {
    let at = model.revision + 1;
    let descriptor = SchemaDescriptor::from_schema(schema).unwrap();
    let sha = *descriptor.sha();

    let mut meta = Vec::new();
    meta.extend_from_slice(&CID_BYTES);
    meta.extend_from_slice(&NATIVE.to_be_bytes());
    meta.extend_from_slice(&(id + 1).to_be_bytes());
    meta.extend_from_slice(&2u64.to_be_bytes());
    model.put_at(at, meta_key(), qcat(1, &meta), 0);

    let name_bytes = name.as_bytes();
    let mut index = Vec::new();
    index.extend_from_slice(&CID_BYTES);
    index.extend_from_slice(&id.to_be_bytes());
    index.push(u8::try_from(name_bytes.len()).unwrap());
    index.extend_from_slice(name_bytes);
    index.push(1);
    index.extend_from_slice(&2u64.to_be_bytes());
    index.extend_from_slice(&2u64.to_be_bytes());
    index.extend_from_slice(&sha);
    index.extend_from_slice(&count.to_be_bytes());
    index.extend_from_slice(&1u16.to_be_bytes());
    index.extend_from_slice(&1u64.to_be_bytes());
    model.put_at(at, index_key(id), qcat(2, &index), 0);

    let bytes = descriptor.bytes();
    let mut schema_body = Vec::new();
    schema_body.extend_from_slice(&CID_BYTES);
    schema_body.extend_from_slice(&id.to_be_bytes());
    schema_body.extend_from_slice(&2u64.to_be_bytes());
    schema_body.extend_from_slice(&u32::try_from(bytes.len()).unwrap().to_be_bytes());
    schema_body.extend_from_slice(bytes);
    schema_body.extend_from_slice(&sha);
    model.put_at(at, schema_key(id, 2), qcat(4, &schema_body), 0);
}

// ===========================================================================
// F1 — scripted fault discriminator families.
// ===========================================================================

fn model_image(model: &Model) -> (i64, BTreeMap<Vec<u8>, KvPair>) {
    let mut map = BTreeMap::new();
    for key in model.data.keys() {
        if let Some(version) = model.current(key) {
            map.insert(
                key.clone(),
                KvPair {
                    key: key.clone(),
                    value: version.value.clone(),
                    create_revision: version.create_revision,
                    mod_revision: version.mod_revision,
                    version: version.version,
                    lease: version.lease,
                },
            );
        }
    }
    (model.revision, map)
}

fn assert_delta_image(
    before: &Image,
    after: &Image,
    writes: &[(Vec<u8>, Vec<u8>, i64)],
    deletes: &[Vec<u8>],
) {
    let mut expected = before.1.clone();
    for key in deletes {
        assert!(expected.remove(key).is_some(), "deleted key must exist");
    }
    let commit = before.0 + 1;
    for (key, value, lease) in writes {
        let (create_revision, version) = match expected.get(key) {
            Some(previous) => (previous.create_revision, previous.version + 1),
            None => (commit, 1),
        };
        expected.insert(
            key.clone(),
            KvPair {
                key: key.clone(),
                value: value.clone(),
                create_revision,
                mod_revision: commit,
                version,
                lease: *lease,
            },
        );
    }
    assert_eq!(after.0, commit, "one committed MVCC revision");
    assert_eq!(after.1, expected, "complete image equality");
}

fn count_invocations(connector: &FakeConnector, pred: impl Fn(&ScriptInvocation) -> bool) -> usize {
    connector
        .invocations()
        .iter()
        .filter(|inv| pred(inv))
        .count()
}

fn txn_invocations(connector: &FakeConnector) -> usize {
    count_invocations(connector, |inv| matches!(inv, ScriptInvocation::Txn(_)))
}

fn grant_invocations(connector: &FakeConnector) -> usize {
    count_invocations(connector, |inv| matches!(inv, ScriptInvocation::Grant(_)))
}

fn connect_invocations(connector: &FakeConnector) -> usize {
    count_invocations(connector, |inv| matches!(inv, ScriptInvocation::Connect(_)))
}

async fn acquired(model: Arc<Mutex<Model>>) -> (FakeConnector, CoordinatorDriver<FakeConnector>) {
    let connector = FakeConnector::new(model);
    bootstrap(&connector).await;
    let mut coord = CoordinatorDriver::new(connector.clone(), CoordinatorId::new(1).unwrap());
    assert!(matches!(
        coord.tick().await.unwrap(),
        CoordinatorTick::Acquired { .. }
    ));
    (connector, coord)
}

// F-U01 — automatic continuation classification.

// F-U02 — one endpoint per operation and bootstrap.

// F-U03 — strict absolute budget and pre-invocation checks.

// F-U04 — renewal proof-time acceptance.

// F-U05 — verified Conflict re-observation.

// F-U06 — final publication time.

// F-U07 — cancellation drops owned proof.

// ===========================================================================
// F1 — persisted caps, transport admission and command outcomes.
// ===========================================================================

fn force_state(model: &mut Model, state: &StateRecord, version: i64) {
    let at = model.revision + 1;
    let bytes = codec::encode_state(&CID_BYTES, NATIVE, state);
    model.put_at(at, state_key(), bytes, 0);
    model
        .data
        .get_mut(&state_key())
        .unwrap()
        .last_mut()
        .unwrap()
        .version = version;
}

// F-U08 — counter caps reject a new change without writing.

// F-U12 — response and lease admission.

// F-U13 — exact key policy and structural boundaries.

// F-U14 — representative submitted-outcome matrix.

// F-U09 — contextual persisted corruption and codec IDs.

// F-U10 — stale observation after real lease expiry and re-registration.

// F-U11 — accepted report prunes only stale entries.

// ===========================================================================
// F2 — renewed bounds, pruning, drain release, caps and literal vectors.
// ===========================================================================

fn qctl(kind: u8, native: u64, tail: &[u8]) -> Vec<u8> {
    let mut body = vec![0x21u8; 16];
    body.extend_from_slice(&native.to_be_bytes());
    body.extend_from_slice(tail);
    let mut frame = b"QCTL".to_vec();
    frame.extend_from_slice(&1u16.to_be_bytes());
    frame.push(kind);
    frame.push(0);
    frame.extend_from_slice(&u32::try_from(body.len()).unwrap().to_be_bytes());
    frame.extend_from_slice(&body);
    let mut hasher = sha2::Sha256::new();
    hasher.update(b"quervant-control-record-v1\0");
    hasher.update(&frame);
    frame.extend_from_slice(&hasher.finalize());
    frame
}

// F2-U01 — a renewed TTL4 proof must bound Conflict re-observation.

// F2-U06 — an unobserved retiring reader may acknowledge Release.

// F2-U09 — non-vacuous guard race with an exact pre-submit witness.

// F2-U10 — remaining cap paths and no-op stability.

// F2-U07 — compact literal QCTL command vectors.

// F2-U02 — remaining deadline and no-op boundaries.

// F2-U03 — active pending cancellation and node telemetry.

// Helper for the two-index pruning fixture.
fn replace_schema_index1(model: &mut Model, schema: &Schema) {
    replace_schema_in_two_index_catalog(model, 1, "index0", schema);
}

// Both seeded indexes already exist at catalog version 2. A schema update
// advances catalog version to 3, preserving the allocator and name mapping.
fn replace_schema_in_two_index_catalog(model: &mut Model, id: u64, name: &str, schema: &Schema) {
    let at = model.revision + 1;
    let descriptor = SchemaDescriptor::from_schema(schema).unwrap();
    let sha = *descriptor.sha();
    let mut meta = Vec::new();
    meta.extend_from_slice(&CID_BYTES);
    meta.extend_from_slice(&NATIVE.to_be_bytes());
    meta.extend_from_slice(&3u64.to_be_bytes());
    meta.extend_from_slice(&3u64.to_be_bytes());
    model.put_at(at, meta_key(), qcat(1, &meta), 0);
    let mut index = Vec::new();
    index.extend_from_slice(&CID_BYTES);
    index.extend_from_slice(&id.to_be_bytes());
    index.push(u8::try_from(name.len()).unwrap());
    index.extend_from_slice(name.as_bytes());
    index.push(1);
    index.extend_from_slice(&3u64.to_be_bytes());
    index.extend_from_slice(&2u64.to_be_bytes());
    index.extend_from_slice(&sha);
    index.extend_from_slice(&1u32.to_be_bytes());
    index.extend_from_slice(&1u16.to_be_bytes());
    index.extend_from_slice(&1u64.to_be_bytes());
    model.put_at(at, index_key(id), qcat(2, &index), 0);
    let bytes = descriptor.bytes();
    let mut schema_body = Vec::new();
    schema_body.extend_from_slice(&CID_BYTES);
    schema_body.extend_from_slice(&id.to_be_bytes());
    schema_body.extend_from_slice(&2u64.to_be_bytes());
    schema_body.extend_from_slice(&u32::try_from(bytes.len()).unwrap().to_be_bytes());
    schema_body.extend_from_slice(bytes);
    schema_body.extend_from_slice(&sha);
    model.put_at(at, schema_key(id, 2), qcat(4, &schema_body), 0);
}

async fn report_ready_for(
    connector: &FakeConnector,
    node: &mut NodeDriver<FakeConnector>,
    index: IndexId,
) {
    let view = read_view(connector).await;
    let managed = view
        .managed()
        .iter()
        .find(|managed| managed.index_id() == index)
        .unwrap();
    let assignment = managed.shards()[0].readers()[0].assignment();
    let rev = assignment.assignment_revision();
    let inc = assignment.incarnation();
    node.report(ReportRequest::new(index, 0, rev, inc, ReaderReport::Bootstrapping).unwrap())
        .await
        .unwrap();
    node.report(
        ReportRequest::new(
            index,
            0,
            rev,
            inc,
            ReaderReport::ReportedReady {
                generation: 7,
                manifest_digest: [0x71; 32],
            },
        )
        .unwrap(),
    )
    .await
    .unwrap();
}

// F2-U04 — an accepted report prunes a stale report on an invalidated index.

// F2-U08 — representative applied/late outcome matrix for desired and report.

// F3 Batch A — lower-ID profile ordering and two-live-profile guard vector.

// F3 Batch B (first slice) — Bootstrap/Elect outcome matrix.
// F3 seam — connector deadline, TTL override and applied-pending actions.

// F3 Batch B — remaining eight command families x five outcomes.
// F3 Batch B — representative extended reply matrix (SetMode).
// F3 Batch C — pre-state replay, per-guard isolation and pinned/compaction reads.

// Poll only the owned future; the paused test clock, not a detached task,
// controls the operation and idle deadlines.
async fn f6_poll_pending<F: std::future::Future>(mut future: std::pin::Pin<&mut F>) {
    tokio::task::yield_now().await;
    std::future::poll_fn(|cx| match future.as_mut().poll(cx) {
        std::task::Poll::Pending => std::task::Poll::Ready(()),
        std::task::Poll::Ready(_) => panic!("unexpected completion"),
    })
    .await;
}

fn f6_election_writes(term: u64, coordinator: u64, lease: i64) -> Vec<(Vec<u8>, Vec<u8>, i64)> {
    vec![
        (term_key(), qctl(1, NATIVE, &f4_u64b(term)), 0),
        (
            leader_key(),
            qctl(
                3,
                NATIVE,
                &[
                    f4_u64b(term),
                    f4_u64b(coordinator),
                    lease.to_be_bytes().to_vec(),
                ]
                .concat(),
            ),
            lease,
        ),
    ]
}

fn f6_desired_spec(
    before: &Image,
    nodes: &[u64],
    writes: &[(Vec<u8>, Vec<u8>, i64)],
) -> ControlTxn {
    let mut compares = [
        f4_guard_mv(before, &meta_key()),
        f4_guard_mv(before, &term_key()),
        f4_guard_mv(before, &state_key()),
        f4_guard_mv_lease(before, &leader_key()),
    ]
    .concat();
    for &node in nodes {
        let id = NodeId::new(node).unwrap();
        compares.extend(f4_guard_mod(before, &epoch_key(id)));
        compares.extend(f4_guard_live(before, &live_key(id)));
    }
    f4_expected(compares, writes, &[])
}

fn f6_election_spec(before: &Image, term: u64, coordinator: u64, lease: i64) -> ControlTxn {
    f4_expected(
        [
            f4_guard_mv(before, &meta_key()),
            f4_guard_mv(before, &term_key()),
            f4_guard_mv(before, &state_key()),
            vec![ControlCompare::VersionEq(leader_key(), 0)],
        ]
        .concat(),
        &f6_election_writes(term, coordinator, lease),
        &[],
    )
}

// F3 Batch D — actual run continuation for transient errors and one fatal stop.

// F3 Batch D — endpoint rotation and both-driver deadlines.

// F3 Batch D — pending Range/Grant/Renew cancellation.

async fn f6_dropped_image(connector: &FakeConnector, expected: &Image) {
    assert_eq!(connector.drops(), 1);
    let invocations = connector.invocations().len();
    let polls = connector.calls().len();
    tokio::time::advance(Duration::from_secs(20)).await;
    assert_eq!(connector.invocations().len(), invocations);
    assert_eq!(connector.calls().len(), polls);
    assert_eq!(&model_image(&connector.model.lock().unwrap()), expected);
}

// F3 Batch E — all-kind QCTL corruption and truncation.

// F3 Batch E — managed inventory limit.

// F3 Batch E — remaining CAP boundaries: manage and report sequence.

// F4 — Elect and Report representative reply matrices (SetMode retained above).
// F4 — actual run fatal variants stop once with the exact typed error.

// F4 — independent literal expected ControlTxn for each command family.
fn f4_u16b(v: u16) -> Vec<u8> {
    v.to_be_bytes().to_vec()
}
fn f4_u32b(v: u32) -> Vec<u8> {
    v.to_be_bytes().to_vec()
}
fn f4_u64b(v: u64) -> Vec<u8> {
    v.to_be_bytes().to_vec()
}
fn f4_profile_tail(mode: u8) -> Vec<u8> {
    let mut out = f4_u64b(1);
    out.extend(f4_u32b(1));
    out.push(3);
    out.push(mode);
    out.push(2);
    out.push(2);
    out.push(1);
    out.extend(f4_u16b(12));
    out.extend(f4_u16b(16));
    out
}
fn f4_reader_row(node: u64, inc: u64, rev: u64, mode: u8) -> Vec<u8> {
    let mut out = f4_u64b(node);
    out.extend(f4_u64b(inc));
    out.extend(f4_u64b(rev));
    out.push(mode);
    out
}
fn f4_managed_tail(writer: Option<(u64, u64, u64)>, readers: &[(u64, u64, u64, u8)]) -> Vec<u8> {
    let sha = *SchemaDescriptor::from_schema(&simple_schema())
        .unwrap()
        .sha();
    let mut out = f4_u64b(1);
    out.extend(f4_u64b(1));
    out.extend_from_slice(&sha);
    out.extend(f4_u32b(1));
    out.extend(f4_u16b(1));
    out.extend(f4_u64b(1));
    out.push(1);
    out.extend(f4_u16b(2));
    out.extend(f4_u16b(3));
    out.extend(f4_u16b(3));
    out.extend(f4_u16b(4));
    out.extend(f4_u32b(0));
    match writer {
        Some((node, inc, rev)) => {
            out.push(1);
            out.extend(f4_u64b(node));
            out.extend(f4_u64b(inc));
            out.extend(f4_u64b(rev));
        }
        None => out.push(0),
    }
    out.push(u8::try_from(readers.len()).unwrap());
    for (node, inc, rev, mode) in readers {
        out.extend(f4_reader_row(*node, *inc, *rev, *mode));
    }
    out
}
fn f4_state_tail(seq: u64, last_term: u64, mode: u8, managed: Option<Vec<u8>>) -> Vec<u8> {
    let mut out = f4_u64b(seq);
    out.extend(f4_u64b(last_term));
    out.push(1);
    out.extend(f4_profile_tail(mode));
    match managed {
        Some(managed) => {
            out.push(1);
            out.extend(managed);
        }
        None => out.push(0),
    }
    out
}
fn f4_live_tail(lease: u64, seq: u64, reports: &[(u32, u64, u8, u64, [u8; 32])]) -> Vec<u8> {
    let mut out = f4_u64b(1);
    out.extend(f4_u64b(1));
    out.extend(f4_u64b(lease));
    out.extend(f4_u64b(seq));
    out.push(3);
    out.extend(f4_u16b(1));
    out.extend(f4_u16b(0));
    out.push(u8::try_from(reports.len()).unwrap());
    for (shard, rev, phase, generation, digest) in reports {
        out.extend(f4_u64b(1));
        out.extend(f4_u32b(*shard));
        out.extend(f4_u64b(*rev));
        out.push(*phase);
        out.extend(f4_u64b(*generation));
        out.extend_from_slice(digest);
    }
    out
}
fn f4_guard_mv(image: &Image, key: &[u8]) -> Vec<ControlCompare> {
    match image.1.get(key) {
        Some(v) => vec![
            ControlCompare::ModRevisionEq(key.to_vec(), v.mod_revision),
            ControlCompare::ValueEq(key.to_vec(), v.value.clone()),
        ],
        None => vec![ControlCompare::VersionEq(key.to_vec(), 0)],
    }
}
fn f4_guard_mv_lease(image: &Image, key: &[u8]) -> Vec<ControlCompare> {
    match image.1.get(key) {
        Some(v) => vec![
            ControlCompare::ModRevisionEq(key.to_vec(), v.mod_revision),
            ControlCompare::ValueEq(key.to_vec(), v.value.clone()),
            ControlCompare::LeaseEq(key.to_vec(), v.lease),
        ],
        None => vec![ControlCompare::VersionEq(key.to_vec(), 0)],
    }
}
fn f4_guard_mod(image: &Image, key: &[u8]) -> Vec<ControlCompare> {
    match image.1.get(key) {
        Some(v) => vec![ControlCompare::ModRevisionEq(key.to_vec(), v.mod_revision)],
        None => vec![ControlCompare::VersionEq(key.to_vec(), 0)],
    }
}
fn f4_guard_live(image: &Image, key: &[u8]) -> Vec<ControlCompare> {
    match image.1.get(key) {
        Some(v) => vec![
            ControlCompare::ModRevisionEq(key.to_vec(), v.mod_revision),
            ControlCompare::LeaseEq(key.to_vec(), v.lease),
        ],
        None => vec![ControlCompare::VersionEq(key.to_vec(), 0)],
    }
}
fn f4_guard_live_full(image: &Image, key: &[u8]) -> Vec<ControlCompare> {
    match image.1.get(key) {
        Some(v) => vec![
            ControlCompare::ModRevisionEq(key.to_vec(), v.mod_revision),
            ControlCompare::ValueEq(key.to_vec(), v.value.clone()),
            ControlCompare::LeaseEq(key.to_vec(), v.lease),
        ],
        None => vec![ControlCompare::VersionEq(key.to_vec(), 0)],
    }
}
fn f4_expected(
    compares: Vec<ControlCompare>,
    writes: &[(Vec<u8>, Vec<u8>, i64)],
    deletes: &[Vec<u8>],
) -> ControlTxn {
    ControlTxn {
        compares,
        writes: writes
            .iter()
            .map(|(key, value, lease)| ControlWrite::Put {
                key: key.clone(),
                value: value.clone(),
                lease: (*lease != 0).then_some(*lease),
            })
            .chain(
                deletes
                    .iter()
                    .map(|key| ControlWrite::DeleteExact(key.clone())),
            )
            .collect(),
    }
}
fn f4_last_spec(connector: &FakeConnector) -> ControlTxn {
    connector
        .calls()
        .into_iter()
        .rev()
        .find_map(|call| match call {
            Call::Txn(spec) => Some(spec),
            _ => None,
        })
        .expect("submitted txn")
}

// F4 — record body/context negatives beyond the frame-level corruption matrix.

// F5 — same-handle proof ownership after Conflict and ambiguous outcomes.

// F5 — ownership for Resign, Leave and Register ambiguity.

// F6 — bootstrap confirmation and pre-send typed failures.

// F6 — prefix range admission and pinned header relations.

// F6 — constructor, profile, policy and status-map boundaries.

// F6 — true D02 schema update under a captured M anchor, and compaction recovery.
async fn f6_pin_setup() -> (Arc<Mutex<Model>>, FakeConnector, i64, Image) {
    let (model, _seed) = model_with_catalog(1);
    let connector = FakeConnector::new(model.clone());
    bootstrap(&connector).await;
    let mut coord = CoordinatorDriver::new(connector.clone(), CoordinatorId::new(1).unwrap());
    assert!(
        matches!(coord.tick().await.unwrap(), CoordinatorTick::Acquired { term } if term.get() == 1)
    );
    assert_eq!(
        coord
            .configure_node(profile(1, 1, RoleMask::READER, 2, 0, 1))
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
        advert(RoleMask::READER),
    );
    assert!(
        matches!(node.tick().await.unwrap(), NodeTick::Registered { incarnation } if incarnation.get() == 1)
    );
    assert!(
        matches!(coord.tick().await.unwrap(), CoordinatorTick::Changed { term, state_revision } if term.get() == 1 && state_revision.get() == 3)
    );
    assert_eq!(
        coord.tick().await.unwrap(),
        CoordinatorTick::Stable {
            term: LeadershipTerm::new(1).unwrap()
        }
    );
    for report in [
        ReaderReport::Bootstrapping,
        ReaderReport::ReportedReady {
            generation: 7,
            manifest_digest: [0x71; 32],
        },
    ] {
        assert_eq!(
            node.report(
                ReportRequest::new(
                    id1(),
                    0,
                    AssignmentRevision::new(3).unwrap(),
                    Incarnation::new(1).unwrap(),
                    report
                )
                .unwrap()
            )
            .await
            .unwrap(),
            ChangeOutcome::Changed
        );
    }
    let before = model_image(&model.lock().unwrap());
    (model, connector, before.0, before)
}

fn f6_pin_ranges(revision: i64, schema: u64) -> Vec<ScriptInvocation> {
    let n1 = NodeId::new(1).unwrap();
    let mut expected = vec![ScriptInvocation::Range(RangeSpec::exact(meta_key(), None))];
    for key in [
        term_key(),
        state_key(),
        leader_key(),
        epoch_key(n1),
        live_key(n1),
        meta_key(),
        index_key(1),
        name_key("alpha"),
        schema_key(1, schema),
    ] {
        expected.push(ScriptInvocation::Range(RangeSpec::exact(
            key,
            Some(revision),
        )));
    }
    expected
}

fn f6_pin_check_calls(connector: &FakeConnector, start: usize, expected: &[ScriptInvocation]) {
    let calls = connector.invocations();
    let exact: Vec<_> = std::iter::once(ScriptInvocation::Connect(0))
        .chain(expected.iter().cloned())
        .collect();
    assert_eq!(&calls[start..], exact.as_slice());
}

// F6 — contextual E/V mutations beside an admitted assignment.
async fn f6_context_setup() -> (FakeConnector, Arc<Mutex<Model>>) {
    let (model, _seed) = model_with_catalog(1);
    let connector = FakeConnector::new(model.clone());
    bootstrap(&connector).await;
    let mut coord = CoordinatorDriver::new(connector.clone(), CoordinatorId::new(1).unwrap());
    coord.tick().await.unwrap();
    coord
        .configure_node(profile(1, 1, RoleMask::READER, 2, 0, 1))
        .await
        .unwrap();
    coord.manage_index(id1(), policy_one()).await.unwrap();
    let mut node = NodeDriver::new(
        connector.clone(),
        NodeId::new(1).unwrap(),
        advert(RoleMask::READER),
    );
    node.tick().await.unwrap();
    coord.tick().await.unwrap();
    coord.tick().await.unwrap();
    let snap = snapshot_of(&connector, None, None).await.unwrap();
    let n = NodeId::new(1).unwrap();
    let obs = &snap.nodes[&n];
    let epoch = obs.epoch_pair.as_ref().unwrap();
    let live = obs.live_pair.as_ref().unwrap();
    assert_eq!(epoch.version, 1);
    assert_eq!(live.version, 1);
    assert_eq!(live.create_revision, epoch.mod_revision);
    assert_eq!(live.lease, obs.live.as_ref().unwrap().lease_id);
    let view = snap.to_view().unwrap();
    let reader = &view.managed()[0].shards()[0].readers()[0];
    assert_eq!(reader.assignment().assignment_revision().get(), 3);
    assert_eq!(reader.assignment().incarnation().get(), 1);
    assert_eq!(reader.observed(), ObservedReader::NotObserved);
    (connector, model)
}

// F6 — reader endpoint rotation: one Connect per operation, next-op only.

// F6 item 1 — R05 literal sixteen-shard state sequence.
fn f6_profile(
    node: u64,
    domain: u32,
    roles: u8,
    reader: u8,
    writer: u8,
    boot: u8,
    mode: u8,
) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(&node.to_be_bytes());
    out.extend_from_slice(&domain.to_be_bytes());
    out.push(roles);
    out.push(mode);
    out.push(reader);
    out.push(writer);
    out.push(boot);
    out.extend_from_slice(&12u16.to_be_bytes());
    out.extend_from_slice(&16u16.to_be_bytes());
    out
}

fn f6_state(seq: u64, last_term: u64, profiles: &[Vec<u8>], managed: Option<Vec<u8>>) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(&seq.to_be_bytes());
    out.extend_from_slice(&last_term.to_be_bytes());
    out.push(u8::try_from(profiles.len()).unwrap());
    for profile in profiles {
        out.extend_from_slice(profile);
    }
    match managed {
        Some(managed) => {
            out.push(1);
            out.extend(managed);
        }
        None => out.push(0),
    }
    out
}

fn f6_managed16(id: u64, schema: u64, sha: &[u8; 32], readers: &[(u64, u64, u64, u8)]) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(&id.to_be_bytes());
    out.extend_from_slice(&schema.to_be_bytes());
    out.extend_from_slice(sha);
    out.extend_from_slice(&16u32.to_be_bytes());
    out.extend_from_slice(&1u16.to_be_bytes());
    out.extend_from_slice(&1u64.to_be_bytes());
    out.push(1);
    out.extend_from_slice(&2u16.to_be_bytes());
    out.extend_from_slice(&3u16.to_be_bytes());
    out.extend_from_slice(&3u16.to_be_bytes());
    out.extend_from_slice(&4u16.to_be_bytes());
    for shard in 0..16u32 {
        out.extend_from_slice(&shard.to_be_bytes());
        out.push(0);
        if shard == 0 {
            out.push(u8::try_from(readers.len()).unwrap());
            for (node, inc, rev, mode) in readers {
                out.extend_from_slice(&node.to_be_bytes());
                out.extend_from_slice(&inc.to_be_bytes());
                out.extend_from_slice(&rev.to_be_bytes());
                out.push(*mode);
            }
        } else {
            out.push(0);
        }
    }
    out
}

// F6 item 4 — actual driver guard races.

// F6 item 5 — node and coordinator endpoint rotation with proof loss.

// F6 items 3–4: exact independent specs, images and session outcomes for the
// existing command and reply parents. Groups 0/1 are the 50 command rows;
// groups 2/3 are the 36 reply rows. Each row has a fresh admitted fixture.

// F6 item 5 — ControlEndpoints structural validation with valid PEM material.

// F6 item 2 — scheduler last-legal step and refusal at the state cap.

mod activation;
mod admission;
mod catalog_pinning;
mod command_outcomes;
mod election;
mod guards;
mod membership;
mod placement;
mod reader_reports;
mod telemetry;
mod timing_and_sessions;
mod transactions;

// ===========================================================================
// D04-P1 — provisioning lifecycle fixtures.
// ===========================================================================

mod allocation;
mod provisioning;

// ===========================================================================
// D04-G2 — fenced generation publication acceptance.
// ===========================================================================

mod publication_g2;
mod publication_g2_real;
mod publication_i_model;

mod activation_etcd_real;
mod enrollment;
mod enrollment_real;
mod etcd_channel_real;
mod lifecycle_rpc_real;

// ---------------------------------------------------------------------------
// D05-D2 guarded placement fixtures.
// ---------------------------------------------------------------------------

/// Build the matching static capacity roster for one exact profile set.
pub(super) fn test_capacity_roster(profiles: &[NodeProfile]) -> CapacityRoster {
    let entries = profiles
        .iter()
        .map(|profile| {
            let roles = profile.roles();
            let share = NodeShare::new(
                if roles.has_reader() {
                    u64::from(profile.capacity().reader_slots()).max(1)
                } else {
                    0
                },
                if roles.has_writer() {
                    u64::from(profile.capacity().writer_slots()).max(1)
                } else {
                    0
                },
                2,
                32,
                32768,
                49152,
                8,
                128,
                64,
            )
            .unwrap();
            CapacityEntry::new(
                *profile,
                share,
                profile.node_id().get(),
                format!("/var/lib/quervant/test-node-{}", profile.node_id()),
            )
            .unwrap()
        })
        .collect();
    CapacityRoster::new(cid(), NATIVE, entries).unwrap()
}

/// Build one positive probe binding with the exact frozen binding.
pub(super) fn slot_binding(
    managed: &ManagedRecord,
    assignment: Assignment,
    target: SlotTarget,
) -> SlotBinding {
    SlotBinding {
        assignment,
        operation: LocalOperationId::test_operation(assignment, 1).unwrap(),
        schema_version: managed.schema_version,
        schema_sha: managed.schema_sha,
        routing: managed.routing().unwrap(),
        target,
    }
}

/// One drop witness for a stalled guarded observation.
///
/// The counter increments exactly when the future that holds this guard is
/// dropped, so a cancelled `await_before` is observable without sleeping or
/// wall-clock assertions.
#[derive(Clone)]
pub(super) struct DropCounter(Arc<AtomicUsize>);

impl DropCounter {
    pub(super) fn new() -> Self {
        Self(Arc::new(AtomicUsize::new(0)))
    }

    pub(super) fn count(&self) -> usize {
        self.0.load(AtomicOrdering::SeqCst)
    }
}

impl Drop for DropCounter {
    fn drop(&mut self) {
        self.0.fetch_add(1, AtomicOrdering::SeqCst);
    }
}

enum PointerStep {
    Result(Box<Result<PublicationPointer, ControlError>>),
    Pending(DropCounter),
}

/// One deterministic pointer/probe fixture. It owns no local handle and never
/// performs I/O; the driver still uses only its scoped reads.
pub(super) struct TestPlacement {
    pointers: Mutex<BTreeMap<LogicalShardId, PublicationPointer>>,
    missing: Mutex<BTreeSet<LogicalShardId>>,
    probes: Mutex<BTreeMap<(NodeId, u64), SlotProbeResult>>,
    pointer_sequence: Mutex<VecDeque<PointerStep>>,
    probe_pending: Mutex<Option<DropCounter>>,
    probe_pending_by_key: Mutex<BTreeMap<(NodeId, u64), DropCounter>>,
    probe_requests: Mutex<Vec<(NodeId, u64)>>,
    default_probe: Mutex<SlotProbeResult>,
    pub(super) pointer_reads: AtomicUsize,
    pub(super) probe_calls: AtomicUsize,
}

impl TestPlacement {
    pub(super) fn new() -> Arc<Self> {
        Arc::new(Self {
            pointers: Mutex::new(BTreeMap::new()),
            missing: Mutex::new(BTreeSet::new()),
            probes: Mutex::new(BTreeMap::new()),
            pointer_sequence: Mutex::new(VecDeque::new()),
            probe_pending: Mutex::new(None),
            probe_pending_by_key: Mutex::new(BTreeMap::new()),
            probe_requests: Mutex::new(Vec::new()),
            default_probe: Mutex::new(SlotProbeResult::Unavailable),
            pointer_reads: AtomicUsize::new(0),
            probe_calls: AtomicUsize::new(0),
        })
    }

    pub(super) fn set_pointer(&self, shard: LogicalShardId, pointer: PublicationPointer) {
        self.missing.lock().unwrap().remove(&shard);
        self.pointers.lock().unwrap().insert(shard, pointer);
    }

    pub(super) fn remove_pointer(&self, shard: LogicalShardId) {
        self.pointers.lock().unwrap().remove(&shard);
        self.missing.lock().unwrap().insert(shard);
    }

    pub(super) fn push_pointer_result(&self, result: Result<PublicationPointer, ControlError>) {
        self.pointer_sequence
            .lock()
            .unwrap()
            .push_back(PointerStep::Result(Box::new(result)));
    }

    /// Queue one stalled pointer read and return its drop witness.
    pub(super) fn push_pointer_pending(&self) -> DropCounter {
        let witness = DropCounter::new();
        self.pointer_sequence
            .lock()
            .unwrap()
            .push_back(PointerStep::Pending(witness.clone()));
        witness
    }

    /// Stall the next probe batch and return its drop witness.
    pub(super) fn stall_probe(&self) -> DropCounter {
        let witness = DropCounter::new();
        *self.probe_pending.lock().unwrap() = Some(witness.clone());
        witness
    }

    /// Stall only the probe for one exact assignment and return its drop
    /// witness. This selects a result by request identity instead of poll order.
    pub(super) fn stall_probe_for(&self, assignment: Assignment) -> DropCounter {
        let witness = DropCounter::new();
        self.probe_pending_by_key.lock().unwrap().insert(
            (assignment.node_id(), assignment.assignment_revision().get()),
            witness.clone(),
        );
        witness
    }

    /// Select one probe result by exact request identity. The returned binding
    /// may deliberately name a different assignment so a test can prove the
    /// driver rejects a mismatched physical observation.
    pub(super) fn set_probe_result_for(&self, assignment: Assignment, result: SlotProbeResult) {
        self.probes.lock().unwrap().insert(
            (assignment.node_id(), assignment.assignment_revision().get()),
            result,
        );
    }

    /// The exact probe request identities observed by this fixture, in poll
    /// order. A decisive negative must not invoke later siblings.
    pub(super) fn probe_requests(&self) -> Vec<(NodeId, u64)> {
        self.probe_requests.lock().unwrap().clone()
    }

    /// Remove one keyed stall so a later healthy tick can observe the exact
    /// assignment. The returned witness counts the fixture-held guard when the
    /// caller drops it, never a probe that already completed.
    pub(super) fn clear_probe_stall_for(&self, assignment: Assignment) -> Option<DropCounter> {
        self.probe_pending_by_key
            .lock()
            .unwrap()
            .remove(&(assignment.node_id(), assignment.assignment_revision().get()))
    }

    pub(super) fn set_probe(&self, binding: SlotBinding) {
        self.probes.lock().unwrap().insert(
            (
                binding.assignment.node_id(),
                binding.assignment.assignment_revision().get(),
            ),
            if binding.target == SlotTarget::Empty {
                SlotProbeResult::Empty(binding)
            } else {
                SlotProbeResult::Ready(binding)
            },
        );
    }

    pub(super) fn set_released(&self, assignment: Assignment) {
        self.set_released_assignment(assignment, assignment);
    }

    pub(super) fn set_released_assignment(&self, assignment: Assignment, released: Assignment) {
        self.probes.lock().unwrap().insert(
            (assignment.node_id(), assignment.assignment_revision().get()),
            SlotProbeResult::Released {
                assignment: released,
            },
        );
    }

    pub(super) fn pointer_reads(&self) -> usize {
        self.pointer_reads.load(AtomicOrdering::SeqCst)
    }

    pub(super) fn probe_calls(&self) -> usize {
        self.probe_calls.load(AtomicOrdering::SeqCst)
    }
}

impl PointerReader for TestPlacement {
    fn read<'a>(
        &'a self,
        shard: LogicalShardId,
    ) -> std::pin::Pin<
        Box<dyn std::future::Future<Output = ControlResult<PublicationPointer>> + Send + 'a>,
    > {
        Box::pin(async move {
            self.pointer_reads.fetch_add(1, AtomicOrdering::SeqCst);
            let step = self.pointer_sequence.lock().unwrap().pop_front();
            if let Some(step) = step {
                return match step {
                    PointerStep::Result(result) => *result,
                    PointerStep::Pending(witness) => {
                        let _witness = witness;
                        std::future::pending::<()>().await;
                        unreachable!();
                    }
                };
            }
            if self.missing.lock().unwrap().contains(&shard) {
                return Err(ControlError::MissingAuthority);
            }
            self.pointers
                .lock()
                .unwrap()
                .get(&shard)
                .copied()
                .ok_or(ControlError::MissingAuthority)
        })
    }
}

impl ReaderSlotProbe for TestPlacement {
    fn probe<'a>(
        &'a self,
        request: &'a SlotProbeRequest,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = SlotProbeResult> + Send + 'a>> {
        Box::pin(async move {
            self.probe_calls.fetch_add(1, AtomicOrdering::SeqCst);
            let key = (
                request.assignment.node_id(),
                request.assignment.assignment_revision().get(),
            );
            self.probe_requests.lock().unwrap().push(key);
            let pending = self
                .probe_pending_by_key
                .lock()
                .unwrap()
                .remove(&key)
                .or_else(|| self.probe_pending.lock().unwrap().take());
            if let Some(witness) = pending {
                let _witness = witness;
                std::future::pending::<()>().await;
                unreachable!();
            }
            if request.cluster != cid() || request.native != NATIVE {
                return SlotProbeResult::Unavailable;
            }
            self.probes
                .lock()
                .unwrap()
                .get(&key)
                .cloned()
                .unwrap_or_else(|| self.default_probe.lock().unwrap().clone())
        })
    }
}

/// Build one complete guarded D05 Coordinator driver for the native fixture.
pub(super) fn guarded_coord(
    connector: FakeConnector,
    roster: EnrollmentRoster,
    profiles: &[NodeProfile],
    placement: Arc<TestPlacement>,
) -> CoordinatorDriver<FakeConnector> {
    let capacity = test_capacity_roster(profiles);
    let pointer: Arc<dyn PointerReader> = placement.clone();
    let probe: Arc<dyn ReaderSlotProbe> = placement;
    CoordinatorDriver::with_guarded_placement(
        connector,
        CoordinatorId::new(1).unwrap(),
        roster,
        capacity,
        pointer,
        probe,
    )
    .unwrap()
}

/// Seed one canonical NORMAL recovery gate for a shard in the model.
pub(super) fn seed_normal_gate(model: &mut Model, shard: LogicalShardId) {
    let bytes = crate::catalog::codec::RecoveryControl::initial(shard)
        .encode()
        .unwrap();
    let at = model.revision + 1;
    model.put_at(at, crate::catalog::store::recovery_key(shard), bytes, 0);
}

/// Rewrite the desired state directly for an independent native fixture.
/// This is fixture setup, never a product write path.
pub(super) fn rewrite_state(model: &Arc<Mutex<Model>>, edit: impl FnOnce(&mut StateRecord)) {
    let mut model = model.lock().unwrap();
    let pair = model.current(&state_key()).unwrap();
    let mut state = codec::decode_state(&pair.value, &CID_BYTES, NATIVE).unwrap();
    edit(&mut state);
    state.state_rev += 1;
    let bytes = codec::encode_state(&CID_BYTES, NATIVE, &state);
    let at = model.revision + 1;
    model.put_at(at, state_key(), bytes, 0);
}

/// The current raw desired-state bytes and mod revision.
pub(super) fn raw_state(model: &Arc<Mutex<Model>>) -> (Vec<u8>, i64) {
    let model = model.lock().unwrap();
    let pair = model.current(&state_key()).expect("state");
    (pair.value.clone(), pair.mod_revision)
}

/// The current desired-state record decoded independently of the product encoder.
pub(super) fn current_state(model: &Arc<Mutex<Model>>) -> StateRecord {
    let model = model.lock().unwrap();
    let pair = model.current(&state_key()).expect("state");
    codec::decode_state(&pair.value, &CID_BYTES, NATIVE).unwrap()
}

/// The exact current live bytes for one node.
pub(super) fn raw_live(model: &Arc<Mutex<Model>>, node: NodeId) -> Option<Vec<u8>> {
    let model = model.lock().unwrap();
    model
        .current(&live_key(node))
        .map(|pair| pair.value.clone())
}

/// Build one validated committed descriptor for native placement fixtures.
pub(super) fn committed_descriptor(generation: u64, digest_byte: u8) -> CommittedGeneration {
    use quervant_objectstore::{ContentDescriptor, ContentDigest};
    let descriptor =
        ContentDescriptor::new(64, ContentDigest::from_sha256_v1_bytes([digest_byte; 32]));
    CommittedGeneration::new(
        crate::publication::CommittedGenerationId::new(generation).unwrap(),
        descriptor,
        crate::publication::PublicationId::from_bytes([digest_byte; 16]).unwrap(),
        descriptor,
    )
    .unwrap()
}
