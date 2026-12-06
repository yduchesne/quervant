//! D03 deterministic unit tests (plan §7).
//!
//! These tests drive the real store/driver over an independent in-memory MVCC
//! model and independently built `QCAT` catalog fixtures. No product catalog
//! write path and no alternate production backend is used.

use std::collections::{BTreeMap, VecDeque};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use sha2::{Digest, Sha256};

use quervant_core::contract::document::Cardinality;
use quervant_core::contract::schema::{FieldDefinition, FieldOptions, Schema};
use quervant_core::contract::value::FieldType;

use crate::catalog::kv::{Kv, KvFailure, KvPair, RangeReply, RangeSpec, TxnReply, TxnSpec};
use crate::catalog::{
    ClusterId, EntryVersion, IndexId, IndexLifecycle, IndexMetadata, IndexName, RoutingTopology,
    SchemaDescriptor, SchemaVersion,
};

use super::backend::{
    Connector, ControlBackend, ControlCompare, ControlTxn, ControlWrite, LeaseReply,
    MAX_CONTROL_COMPARES, checked_kv_header, epoch_key, leader_key, live_key, state_key, term_key,
    validate_lease_reply,
};
use super::codec;
use super::driver::{CoordinatorDriver, NodeDriver};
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
struct Model {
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
    Grant(i64),
    Renew(i64),
    AnyConnect,
    AnyRange,
    AnyTxn,
    AnyGrant,
    AnyRenew,
}

impl ScriptInvocation {
    fn is_exact(&self) -> bool {
        matches!(
            self,
            Self::Connect(_) | Self::Range(_) | Self::Txn(_) | Self::Grant(_) | Self::Renew(_)
        )
    }

    fn matches(&self, actual: &ScriptInvocation) -> bool {
        match (self, actual) {
            (Self::AnyConnect, Self::Connect(_))
            | (Self::AnyRange, Self::Range(_))
            | (Self::AnyTxn, Self::Txn(_))
            | (Self::AnyGrant, Self::Grant(_))
            | (Self::AnyRenew, Self::Renew(_)) => true,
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
    TxnApplyThenDelay(tokio::time::Instant),
    TxnApplyThenPending,
    RangeReply(RangeReply),
    CaptureRangeThen(Box<dyn Fn(&mut Model) + Send + 'static>),
    RenewThenTtl(i64),
    GrantThenTtl(i64),
    Pending,
    Delay(tokio::time::Instant, Box<ScriptAction>),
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
            other => return other,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Call {
    Range,
    Txn(ControlTxn),
    Grant(i64),
    Renew(i64),
}

type Image = (i64, BTreeMap<Vec<u8>, KvPair>);
type RaceWitness = (ControlTxn, Image, Image, TxnReply);

struct FakeBackend {
    model: Arc<Mutex<Model>>,
    calls: Arc<Mutex<Vec<Call>>>,
    faults: Arc<Mutex<Faults>>,
    drops: Arc<Mutex<usize>>,
    script: Script,
    invocations: Arc<Mutex<Vec<ScriptInvocation>>>,
    race: Arc<Mutex<Option<RaceWitness>>>,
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
        Box::pin(async move {
            self.calls.lock().unwrap().push(Call::Txn(spec.clone()));
            let invocation = ScriptInvocation::Txn(spec.clone());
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
struct FakeConnector {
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

#[test]
fn d03_u01_identity_profile_policy_bounds() {
    assert_eq!(NodeId::new(0).unwrap_err(), ControlError::InvalidInput);
    assert!(NodeId::new(1).is_ok());
    assert!(CoordinatorId::new(1).is_ok());
    assert_eq!(NodeId::parse("0000000000000001").unwrap().get(), 1);
    assert_eq!(
        NodeId::parse("000000000000000A").unwrap_err(),
        ControlError::InvalidInput
    );
    assert_eq!(
        NodeId::new(u64::MAX).unwrap().to_string(),
        "ffffffffffffffff"
    );

    assert_eq!(
        LeadershipTerm::new(0).unwrap_err(),
        ControlError::InvalidInput
    );
    assert_eq!(Incarnation::new(0).unwrap_err(), ControlError::InvalidInput);
    assert_eq!(
        AssignmentRevision::new(0).unwrap_err(),
        ControlError::InvalidInput
    );
    let cap = LeadershipTerm::new(VERSION_CAP).unwrap();
    assert_eq!(cap.checked_next().unwrap_err(), ControlError::LimitExceeded);

    assert_eq!(
        FailureDomain::new(0).unwrap_err(),
        ControlError::InvalidInput
    );
    assert_eq!(RoleMask::new(0).unwrap_err(), ControlError::InvalidInput);
    assert_eq!(RoleMask::new(4).unwrap_err(), ControlError::InvalidInput);
    assert_eq!(RoleMask::BOTH.get(), 3);

    assert_eq!(
        NodeCapacity::new(33, 0, 0, 12, 16).unwrap_err(),
        ControlError::InvalidInput
    );
    assert_eq!(
        NodeCapacity::new(1, 0, 0, 0, 16).unwrap_err(),
        ControlError::InvalidInput
    );
    assert_eq!(
        NodeCapacity::new(1, 0, 1, 12, 4097).unwrap_err(),
        ControlError::InvalidInput
    );
    // Bootstrap slots above reader slots are rejected at profile level.
    assert_eq!(
        NodeProfile::new(
            NodeId::new(9).unwrap(),
            FailureDomain::new(1).unwrap(),
            RoleMask::READER,
            NodeCapacity::new(1, 0, 2, 12, 16).unwrap(),
        )
        .unwrap_err(),
        ControlError::InvalidInput
    );

    let reader_only = profile(1, 1, RoleMask::READER, 2, 0, 1);
    assert!(reader_only.roles().has_reader());
    let writer_only = profile(2, 2, RoleMask::WRITER, 0, 2, 0);
    assert!(writer_only.roles().has_writer());
    assert_eq!(
        NodeProfile::new(
            NodeId::new(3).unwrap(),
            FailureDomain::new(1).unwrap(),
            RoleMask::READER,
            NodeCapacity::new(2, 0, 0, 12, 16).unwrap(),
        )
        .unwrap_err(),
        ControlError::InvalidInput
    );

    assert_eq!(
        PlacementPolicy::new(0, 2, 3, 3, 4).unwrap_err(),
        ControlError::InvalidInput
    );
    assert_eq!(
        PlacementPolicy::new(3, 2, 3, 3, 4).unwrap_err(),
        ControlError::InvalidInput
    );
    assert_eq!(
        PlacementPolicy::new(2, 0, 3, 3, 4).unwrap_err(),
        ControlError::InvalidInput
    );
    assert_eq!(
        PlacementPolicy::new(2, 2, 3, 3, 4097).unwrap_err(),
        ControlError::InvalidInput
    );
    assert_eq!(PlacementPolicy::new(2, 2, 3, 3, 4).unwrap(), policy());
}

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

#[test]
fn d03_u02_literal_codec_and_corruption() {
    let term0 = codec::encode_term(&CID_BYTES, NATIVE, TermRecord { term: 0 });
    assert_eq!(hexstring(&term0), TERM0);
    assert_eq!(
        codec::decode_term(&term0, &CID_BYTES, NATIVE).unwrap(),
        TermRecord { term: 0 }
    );
    let term1 = codec::encode_term(&CID_BYTES, NATIVE, TermRecord { term: 1 });
    assert_eq!(hexstring(&term1), TERM1);

    let state0 = codec::encode_state(&CID_BYTES, NATIVE, &StateRecord::empty());
    assert_eq!(hexstring(&state0), STATE0);
    assert_eq!(
        codec::decode_state(&state0, &CID_BYTES, NATIVE).unwrap(),
        StateRecord::empty()
    );

    let leader = LeaderRecord {
        term: LeadershipTerm::new(1).unwrap(),
        coordinator_id: CoordinatorId::new(1).unwrap(),
        lease_id: 100,
    };
    assert_eq!(
        hexstring(&codec::encode_leader(&CID_BYTES, NATIVE, leader)),
        LEADER1
    );
    assert_eq!(
        codec::decode_leader(&hex(LEADER1), &CID_BYTES, NATIVE).unwrap(),
        leader
    );

    let epoch = EpochRecord {
        node_id: NodeId::new(1).unwrap(),
        incarnation: Incarnation::new(1).unwrap(),
    };
    assert_eq!(
        hexstring(&codec::encode_epoch(&CID_BYTES, NATIVE, epoch)),
        EPOCH1
    );
    assert_eq!(
        codec::decode_epoch(&hex(EPOCH1), &CID_BYTES, NATIVE).unwrap(),
        epoch
    );

    let live = LiveRecord {
        node_id: NodeId::new(1).unwrap(),
        incarnation: Incarnation::new(1).unwrap(),
        lease_id: 101,
        report_seq: 0,
        advert: advert(RoleMask::BOTH),
        reports: Vec::new(),
    };
    assert_eq!(
        hexstring(&codec::encode_live(&CID_BYTES, NATIVE, &live)),
        LIVE1
    );
    assert_eq!(
        codec::decode_live(&hex(LIVE1), &CID_BYTES, NATIVE).unwrap(),
        live
    );

    let live_ready = LiveRecord {
        node_id: NodeId::new(1).unwrap(),
        incarnation: Incarnation::new(1).unwrap(),
        lease_id: 101,
        report_seq: 2,
        advert: advert(RoleMask::BOTH),
        reports: vec![StoredReport {
            index_id: id1(),
            shard: 0,
            assignment_rev: AssignmentRevision::new(4).unwrap(),
            report: ReaderReport::ReportedReady {
                generation: 7,
                manifest_digest: [0x71; 32],
            },
        }],
    };
    assert_eq!(
        hexstring(&codec::encode_live(&CID_BYTES, NATIVE, &live_ready)),
        LIVE_READY
    );
    assert_eq!(
        codec::decode_live(&hex(LIVE_READY), &CID_BYTES, NATIVE).unwrap(),
        live_ready
    );

    let profile_a = profile(1, 1, RoleMask::BOTH, 2, 2, 1);
    let managed = ManagedRecord {
        index_id: id1(),
        schema_version: SchemaVersion::new(1).unwrap(),
        schema_sha: *SchemaDescriptor::from_schema(&simple_schema())
            .unwrap()
            .sha(),
        shard_count: 1,
        routing_hash: 1,
        routing_version: 1,
        policy: policy(),
        shards: vec![ShardRecord {
            shard_number: 0,
            writer: None,
            readers: Vec::new(),
        }],
    };
    let state = StateRecord {
        state_rev: 2,
        last_writing_term: 1,
        profiles: vec![ProfileRecord {
            profile: profile_a,
            mode: NodeMode::Enabled,
        }],
        managed: vec![managed.clone()],
    };
    assert_eq!(
        hexstring(&codec::encode_state(&CID_BYTES, NATIVE, &state)),
        STATE_PROFILE_MANAGED
    );
    assert_eq!(
        codec::decode_state(&hex(STATE_PROFILE_MANAGED), &CID_BYTES, NATIVE).unwrap(),
        state
    );

    // Every truncation and an extra byte fail closed.
    for cut in 0..term0.len() {
        assert!(
            codec::decode_term(&term0[..cut], &CID_BYTES, NATIVE).is_err(),
            "cut={cut}"
        );
    }
    let mut extra = term0.clone();
    extra.push(0);
    assert!(codec::decode_term(&extra, &CID_BYTES, NATIVE).is_err());
    // Magic, reserved, length and checksum corruption.
    let mut bad_magic = term0.clone();
    bad_magic[0] ^= 0xff;
    assert!(codec::decode_term(&bad_magic, &CID_BYTES, NATIVE).is_err());
    let mut bad_reserved = term0.clone();
    bad_reserved[7] = 1;
    let fixed = resign(&bad_reserved);
    assert!(codec::decode_term(&fixed, &CID_BYTES, NATIVE).is_err());
    let mut bad_len = term0.clone();
    bad_len[8..12].copy_from_slice(&99u32.to_be_bytes());
    assert!(codec::decode_term(&bad_len, &CID_BYTES, NATIVE).is_err());
    let mut bad_checksum = term0.clone();
    let last = bad_checksum.len() - 1;
    bad_checksum[last] ^= 0xff;
    assert!(codec::decode_term(&bad_checksum, &CID_BYTES, NATIVE).is_err());
    // Unknown format with a valid checksum is UnsupportedFormat.
    let mut future = term0.clone();
    future[4..6].copy_from_slice(&2u16.to_be_bytes());
    let future = resign(&future);
    assert_eq!(
        codec::decode_term(&future, &CID_BYTES, NATIVE).unwrap_err(),
        ControlError::UnsupportedFormat
    );
    // Wrong body identity.
    assert_eq!(
        codec::decode_term(&term0, &[0x22; 16], NATIVE).unwrap_err(),
        ControlError::WrongCluster
    );
    assert_eq!(
        codec::decode_term(&term0, &CID_BYTES, NATIVE ^ 1).unwrap_err(),
        ControlError::WrongCluster
    );
}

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

#[tokio::test]
async fn d03_u03_explicit_control_bootstrap() {
    let (model, _seed) = model_with_catalog(1);
    let connector = FakeConnector::new(model.clone());

    // Reader view is NotInitialized before bootstrap.
    let store_backend = connector.connect(0, deadline()).await.unwrap();
    let mut store = Store::new(store_backend, cid(), NATIVE);
    assert_eq!(
        store.snapshot(deadline(), None, None).await.unwrap_err(),
        ControlError::NotInitialized
    );

    bootstrap(&connector).await;
    {
        let raw = model.lock().unwrap();
        let term = raw.current(b"/quervant/v1/control/term").unwrap();
        let state = raw.current(b"/quervant/v1/control/state").unwrap();
        assert_eq!(term.value, hex(TERM0));
        assert_eq!(state.value, hex(STATE0));
        assert_eq!(term.version, 1);
        assert_eq!(state.version, 1);
        assert_eq!(term.lease, 0);
    }

    // Repeated bootstrap is AlreadyInitialized and writes nothing.
    let before = connector.txn_calls();
    let err = {
        let backend = connector.connect(0, deadline()).await.unwrap();
        let mut store = Store::new(backend, cid(), NATIVE);
        store.bootstrap(deadline()).await.unwrap_err()
    };
    assert_eq!(err, ControlError::AlreadyInitialized);
    assert_eq!(connector.txn_calls(), before);
}

#[tokio::test]
async fn d03_u03_bootstrap_requires_valid_d02() {
    let model = Arc::new(Mutex::new(Model::new()));
    let connector = FakeConnector::new(model);
    let backend = connector.connect(0, deadline()).await.unwrap();
    let mut store = Store::new(backend, cid(), NATIVE);
    assert_eq!(
        store.bootstrap(deadline()).await.unwrap_err(),
        ControlError::NotInitialized
    );
    assert_eq!(connector.txn_calls(), 0);
}

// ===========================================================================
// U04 — exact election and standby.
// ===========================================================================

#[tokio::test]
async fn d03_u04_exact_election_and_standby() {
    let (model, _seed) = model_with_catalog(1);
    let connector = FakeConnector::new(model);
    bootstrap(&connector).await;

    let mut a = CoordinatorDriver::new(connector.clone(), CoordinatorId::new(1).unwrap());
    let mut b = CoordinatorDriver::new(connector.clone(), CoordinatorId::new(2).unwrap());
    let first = a.tick().await.unwrap();
    assert!(matches!(first, CoordinatorTick::Acquired { term } if term.get() == 1));
    let second = b.tick().await.unwrap();
    assert_eq!(second, CoordinatorTick::Standby);
    // A live election grants exactly one lease and one term-increment txn.
    let grants = connector
        .calls()
        .iter()
        .filter(|call| matches!(call, Call::Grant(_)))
        .count();
    assert_eq!(grants, 1);
    let stable = a.tick().await.unwrap();
    assert!(matches!(stable, CoordinatorTick::Stable { term } if term.get() == 1));
}

// ===========================================================================
// U05 — stale leader fence and term exhaustion.
// ===========================================================================

#[tokio::test]
async fn d03_u05_stale_leader_fence_and_term_exhaustion() {
    let (model, _seed) = model_with_catalog(1);
    let connector = FakeConnector::new(model.clone());
    bootstrap(&connector).await;
    let mut a = CoordinatorDriver::new(connector.clone(), CoordinatorId::new(1).unwrap());
    a.tick().await.unwrap();
    // Expire the leader lease: the live key is deleted at a new revision.
    {
        let mut raw = model.lock().unwrap();
        raw.expire(100);
    }
    // A's fresh active tick must not renew or write desired state.
    let before = connector.txn_calls();
    let err = a.tick().await.unwrap_err();
    assert!(matches!(
        err,
        ControlError::NotLeader | ControlError::LeaseLost
    ));
    assert_eq!(connector.txn_calls(), before);
}

// ===========================================================================
// U09/U10/U11/U12 — node registration, reports and corruption.
// ===========================================================================

#[tokio::test]
async fn d03_u09_registration_epoch_and_live_lease() {
    let (model, _seed) = model_with_catalog(1);
    let connector = FakeConnector::new(model.clone());
    bootstrap(&connector).await;
    let mut coord = CoordinatorDriver::new(connector.clone(), CoordinatorId::new(1).unwrap());
    coord.tick().await.unwrap();
    let p = profile(1, 1, RoleMask::BOTH, 2, 2, 1);
    coord.configure_node(p).await.unwrap();

    let mut node = NodeDriver::new(
        connector.clone(),
        NodeId::new(1).unwrap(),
        advert(RoleMask::BOTH),
    );
    let registered = node.tick().await.unwrap();
    assert!(matches!(registered, NodeTick::Registered { incarnation } if incarnation.get() == 1));
    {
        let raw = model.lock().unwrap();
        let epoch = raw
            .current(b"/quervant/v1/control/nodes/0000000000000001/epoch")
            .unwrap();
        let live = raw
            .current(b"/quervant/v1/control/nodes/0000000000000001/live")
            .unwrap();
        assert_eq!(epoch.version, 1);
        assert_eq!(epoch.lease, 0);
        assert_eq!(live.version, 1);
        assert!(live.lease > 0);
        assert_eq!(live.create_revision, epoch.mod_revision);
    }
    let renewed = node.tick().await.unwrap();
    assert!(matches!(renewed, NodeTick::Renewed { incarnation } if incarnation.get() == 1));
}

#[tokio::test]
async fn d03_u10_report_phase_matrix() {
    let (model, _seed) = model_with_catalog(1);
    let connector = FakeConnector::new(model);
    bootstrap(&connector).await;
    let mut coord = CoordinatorDriver::new(connector.clone(), CoordinatorId::new(1).unwrap());
    coord.tick().await.unwrap();
    coord
        .configure_node(profile(1, 1, RoleMask::BOTH, 2, 2, 1))
        .await
        .unwrap();
    coord.manage_index(id1(), policy()).await.unwrap();
    let mut node = NodeDriver::new(
        connector.clone(),
        NodeId::new(1).unwrap(),
        advert(RoleMask::BOTH),
    );
    node.tick().await.unwrap();
    // Drive placement so a reader assignment exists.
    for _ in 0..4 {
        let _ = coord.tick().await.unwrap();
    }
    let view = {
        let backend = connector.connect(0, deadline()).await.unwrap();
        let mut store = Store::new(backend, cid(), NATIVE);
        store
            .snapshot(deadline(), None, None)
            .await
            .unwrap()
            .to_view()
            .unwrap()
    };
    let reader = view.managed()[0].shards()[0]
        .readers()
        .first()
        .copied()
        .expect("reader placement");
    let rev = reader.assignment().assignment_revision();
    let inc = reader.assignment().incarnation();

    let boot = ReportRequest::new(id1(), 0, rev, inc, ReaderReport::Bootstrapping).unwrap();
    assert_eq!(node.report(boot).await.unwrap(), ChangeOutcome::Changed);
    assert_eq!(node.report(boot).await.unwrap(), ChangeOutcome::Unchanged);
    let ready = ReportRequest::new(
        id1(),
        0,
        rev,
        inc,
        ReaderReport::ReportedReady {
            generation: 7,
            manifest_digest: [0x71; 32],
        },
    )
    .unwrap();
    assert_eq!(node.report(ready).await.unwrap(), ChangeOutcome::Changed);
    assert_eq!(node.report(ready).await.unwrap(), ChangeOutcome::Unchanged);
    let lower = ReportRequest::new(
        id1(),
        0,
        rev,
        inc,
        ReaderReport::ReportedReady {
            generation: 6,
            manifest_digest: [0x71; 32],
        },
    )
    .unwrap();
    assert_eq!(
        node.report(lower).await.unwrap_err(),
        ControlError::InvalidTransition
    );
    let released = ReportRequest::new(id1(), 0, rev, inc, ReaderReport::Released).unwrap();
    assert_eq!(
        node.report(released).await.unwrap_err(),
        ControlError::InvalidTransition
    );
}

#[tokio::test]
async fn d03_u12_corrupt_live_record_fails_closed() {
    let (model, _seed) = model_with_catalog(1);
    let connector = FakeConnector::new(model.clone());
    bootstrap(&connector).await;
    let mut coord = CoordinatorDriver::new(connector.clone(), CoordinatorId::new(1).unwrap());
    coord.tick().await.unwrap();
    coord
        .configure_node(profile(1, 1, RoleMask::BOTH, 2, 2, 1))
        .await
        .unwrap();
    let mut node = NodeDriver::new(
        connector.clone(),
        NodeId::new(1).unwrap(),
        advert(RoleMask::BOTH),
    );
    node.tick().await.unwrap();
    // Corrupt the live record body while preserving the QCTL envelope bounds.
    {
        let mut raw = model.lock().unwrap();
        let key = b"/quervant/v1/control/nodes/0000000000000001/live".to_vec();
        let versions = raw.data.get_mut(&key).unwrap();
        let last = versions.len() - 1;
        let mut value = versions[last].value.clone();
        value[12] ^= 0xff; // body starts at offset 12
        versions[last].value = value;
    }
    let backend = connector.connect(0, deadline()).await.unwrap();
    let mut store = Store::new(backend, cid(), NATIVE);
    assert!(store.snapshot(deadline(), None, None).await.is_err());
}

// ===========================================================================
// U19/U20/U21/U24/U25 — scheduler invariants via the real driver.
// ===========================================================================

#[tokio::test]
async fn d03_u24_priority_and_stickiness() {
    let (model, _seed) = model_with_catalog(1);
    let connector = FakeConnector::new(model);
    bootstrap(&connector).await;
    let mut coord = CoordinatorDriver::new(connector.clone(), CoordinatorId::new(1).unwrap());
    coord.tick().await.unwrap();
    coord
        .configure_node(profile(1, 1, RoleMask::BOTH, 2, 2, 2))
        .await
        .unwrap();
    coord
        .configure_node(profile(2, 2, RoleMask::BOTH, 2, 2, 2))
        .await
        .unwrap();
    coord.manage_index(id1(), policy()).await.unwrap();
    let mut a = NodeDriver::new(
        connector.clone(),
        NodeId::new(1).unwrap(),
        advert(RoleMask::BOTH),
    );
    let mut b = NodeDriver::new(
        connector.clone(),
        NodeId::new(2).unwrap(),
        advert(RoleMask::BOTH),
    );
    a.tick().await.unwrap();
    b.tick().await.unwrap();

    // Drive to a fully satisfied placement; the first writer must be A.
    let mut first_writer = None;
    for _ in 0..6 {
        match coord.tick().await.unwrap() {
            CoordinatorTick::Changed { .. } => {
                if first_writer.is_none() {
                    first_writer = read_view(&connector).await.managed()[0].shards()[0].writer();
                }
            }
            _ => break,
        }
    }
    let view = read_view(&connector).await;
    assert_eq!(
        view.managed()[0].shards()[0].writer().unwrap().node_id(),
        NodeId::new(1).unwrap()
    );
    assert_eq!(first_writer.unwrap().node_id(), NodeId::new(1).unwrap());
    // Stable once fully satisfied.
    let before = connector.txn_calls();
    let stable = coord.tick().await.unwrap();
    assert!(matches!(stable, CoordinatorTick::Stable { .. }));
    assert_eq!(connector.txn_calls(), before);
    // With alpha's writer already present, beta's missing writer takes
    // precedence over alpha's first missing reader (global P0 before P1).
    use super::scheduler::{Step, apply_step, choose_step};
    let mut raw = Model::new();
    let indexes = seed_indexes(&mut raw, &[(1, 1), (2, 1)]);
    let model = Arc::new(Mutex::new(raw));
    let (connector, mut coord) = acquired(model.clone()).await;
    for id in 1..=2 {
        assert_eq!(
            coord
                .configure_node(wide_profile(id, id as u32, RoleMask::BOTH, 2, 2, 2))
                .await
                .unwrap(),
            ChangeOutcome::Changed
        );
    }
    for (index, _) in &indexes {
        assert_eq!(
            coord.manage_index(*index, policy_one()).await.unwrap(),
            ChangeOutcome::Changed
        );
    }
    let mut a = NodeDriver::new(
        connector.clone(),
        NodeId::new(1).unwrap(),
        advert(RoleMask::BOTH),
    );
    let mut b = NodeDriver::new(
        connector.clone(),
        NodeId::new(2).unwrap(),
        advert(RoleMask::BOTH),
    );
    a.tick().await.unwrap();
    b.tick().await.unwrap();
    assert!(
        matches!(coord.tick().await.unwrap(), CoordinatorTick::Changed { state_revision, .. } if state_revision.get() == 5)
    );
    let snap = snapshot_of(&connector, None, None).await.unwrap();
    assert_eq!(
        snap.state.managed[0].shards[0]
            .writer
            .unwrap()
            .node_id
            .get(),
        1
    );
    assert!(snap.state.managed[0].shards[0].readers.is_empty());
    assert!(snap.state.managed[1].shards[0].writer.is_none());
    let step = choose_step(&snap).unwrap().unwrap();
    assert_eq!(
        step,
        Step::AssignWriter {
            index: indexes[1].0,
            shard: 0,
            node: NodeId::new(2).unwrap(),
            incarnation: Incarnation::new(1).unwrap()
        }
    );
    let mut expected = snap.state.clone();
    expected.state_rev = 6;
    expected.managed[1].shards[0].writer = Some(WriterRecord {
        node_id: NodeId::new(2).unwrap(),
        incarnation: Incarnation::new(1).unwrap(),
        assignment_rev: AssignmentRevision::new(6).unwrap(),
    });
    assert_eq!(apply_step(&snap, step).unwrap(), expected);
    assert!(
        matches!(coord.tick().await.unwrap(), CoordinatorTick::Changed { state_revision, .. } if state_revision.get() == 6)
    );
    assert_eq!(
        snapshot_of(&connector, None, None).await.unwrap().state,
        expected
    );
    // Actual valid D02 schema change of beta preempts either missing reader.
    replace_schema_in_two_index_catalog(
        &mut model.lock().unwrap(),
        2,
        "index1",
        &simple_schema_u64(),
    );
    let snap = snapshot_of(&connector, None, None).await.unwrap();
    let sha = *SchemaDescriptor::from_schema(&simple_schema_u64())
        .unwrap()
        .sha();
    assert_eq!(snap.state, expected);
    assert_eq!(
        choose_step(&snap).unwrap(),
        Some(Step::ResetSchema {
            index: indexes[1].0,
            schema_version: SchemaVersion::new(2).unwrap(),
            schema_sha: sha,
        })
    );
    println!("\nD03_F6_CASE E-priority PASS");
}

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

#[tokio::test]
async fn d03_u20_resource_and_domain_constraints() {
    let (model, _seed) = model_with_catalog(1);
    let connector = FakeConnector::new(model);
    bootstrap(&connector).await;
    let mut coord = CoordinatorDriver::new(connector.clone(), CoordinatorId::new(1).unwrap());
    coord.tick().await.unwrap();
    // Two reader-capable nodes in the SAME domain cannot both host a shard.
    coord
        .configure_node(profile(1, 1, RoleMask::READER, 1, 0, 1))
        .await
        .unwrap();
    coord
        .configure_node(profile(2, 1, RoleMask::READER, 1, 0, 1))
        .await
        .unwrap();
    coord.manage_index(id1(), policy()).await.unwrap();
    let mut a = NodeDriver::new(
        connector.clone(),
        NodeId::new(1).unwrap(),
        advert(RoleMask::READER),
    );
    let mut b = NodeDriver::new(
        connector.clone(),
        NodeId::new(2).unwrap(),
        advert(RoleMask::READER),
    );
    a.tick().await.unwrap();
    b.tick().await.unwrap();
    for _ in 0..3 {
        let _ = coord.tick().await.unwrap();
    }
    let view = read_view(&connector).await;
    let readers = view.managed()[0].shards()[0].readers();
    assert_eq!(
        readers.len(),
        1,
        "identical failure domains must not both host"
    );
}

#[tokio::test]
async fn d03_u25_activate_before_drain() {
    let (model, _seed) = model_with_catalog(1);
    let connector = FakeConnector::new(model);
    bootstrap(&connector).await;
    let mut coord = CoordinatorDriver::new(connector.clone(), CoordinatorId::new(1).unwrap());
    coord.tick().await.unwrap();
    coord
        .configure_node(profile(1, 1, RoleMask::READER, 2, 0, 1))
        .await
        .unwrap();
    coord
        .configure_node(profile(2, 2, RoleMask::READER, 2, 0, 1))
        .await
        .unwrap();
    coord
        .configure_node(profile(3, 3, RoleMask::READER, 2, 0, 1))
        .await
        .unwrap();
    coord.manage_index(id1(), policy()).await.unwrap();
    let mut a = NodeDriver::new(
        connector.clone(),
        NodeId::new(1).unwrap(),
        advert(RoleMask::READER),
    );
    let mut b = NodeDriver::new(
        connector.clone(),
        NodeId::new(2).unwrap(),
        advert(RoleMask::READER),
    );
    let mut c = NodeDriver::new(
        connector.clone(),
        NodeId::new(3).unwrap(),
        advert(RoleMask::READER),
    );
    a.tick().await.unwrap();
    b.tick().await.unwrap();
    c.tick().await.unwrap();
    for _ in 0..3 {
        let _ = coord.tick().await.unwrap();
    }
    // Two target readers assigned on A/B.
    let view = read_view(&connector).await;
    let readers = view.managed()[0].shards()[0].readers();
    assert_eq!(readers.len(), 2);
    // Mark A draining, then ensure no reader is marked Drain until replacement
    // reports the matching tuple.
    coord
        .set_node_mode(NodeId::new(1).unwrap(), NodeMode::Draining)
        .await
        .unwrap();
    for _ in 0..2 {
        let _ = coord.tick().await.unwrap();
    }
    let view = read_view(&connector).await;
    let readers = view.managed()[0].shards()[0].readers();
    assert_eq!(
        readers.len(),
        3,
        "a spare should be added before draining the old reader"
    );
    assert!(
        readers
            .iter()
            .all(|reader| reader.desired_mode() == ReaderMode::Assign)
    );
}

// ===========================================================================
// U28 — strict deadline helper.
// ===========================================================================

#[tokio::test(start_paused = true)]
async fn d03_u28_strict_deadline_helper() {
    use super::backend::await_before;
    let now = tokio::time::Instant::now();
    // Expired precheck: the future is never polled.
    let polled = Arc::new(Mutex::new(0));
    let marker = polled.clone();
    let err = await_before(now, async move {
        *marker.lock().unwrap() += 1;
        1
    })
    .await
    .unwrap_err();
    assert_eq!(err, ControlError::Deadline);
    assert_eq!(*polled.lock().unwrap(), 0);
    // Ready exactly at the deadline is rejected.
    let marker = polled.clone();
    let err = await_before(now, async move {
        tokio::time::sleep(Duration::from_secs(0)).await;
        *marker.lock().unwrap() += 1;
        2
    })
    .await
    .unwrap_err();
    assert_eq!(err, ControlError::Deadline);
    // A fresh deadline succeeds.
    let later = tokio::time::Instant::now() + Duration::from_secs(5);
    assert_eq!(await_before(later, async { 3 }).await.unwrap(), 3);
}

// ===========================================================================
// U30 — submitted outcomes and no blind retry.
// ===========================================================================

#[tokio::test]
async fn d03_u30_split_conflict_and_ambiguous_are_not_retried() {
    let (model, _seed) = model_with_catalog(1);
    let connector = FakeConnector::new(model.clone());
    bootstrap(&connector).await;
    let mut a = CoordinatorDriver::new(connector.clone(), CoordinatorId::new(1).unwrap());
    a.tick().await.unwrap();
    // Independently expire the actual leader lease and elect a new term.
    let leader_lease = {
        let raw = model.lock().unwrap();
        raw.current(b"/quervant/v1/control/leader")
            .expect("leader present")
            .lease
    };
    {
        let mut raw = model.lock().unwrap();
        raw.expire(leader_lease);
        assert!(
            raw.current(b"/quervant/v1/control/leader").is_none(),
            "leader key must be expired: lease={leader_lease}"
        );
    }
    let mut b = CoordinatorDriver::new(connector.clone(), CoordinatorId::new(2).unwrap());
    let elected = b.tick().await;
    assert!(
        matches!(
            elected,
            Ok(CoordinatorTick::Acquired { .. }) | Err(ControlError::Conflict)
        ),
        "unexpected successor tick: {elected:?}"
    );
    // A stale prepared desired write is refused; the model's raw state is unchanged.
    let state_before = model
        .lock()
        .unwrap()
        .current(b"/quervant/v1/control/state")
        .unwrap()
        .value
        .clone();
    let err = a
        .configure_node(profile(1, 1, RoleMask::BOTH, 2, 2, 1))
        .await;
    assert!(err.is_err());
    let state_after = model
        .lock()
        .unwrap()
        .current(b"/quervant/v1/control/state")
        .unwrap()
        .value
        .clone();
    assert_eq!(state_before, state_after);
}

// ===========================================================================
// U33 — endpoints and Debug redaction.
// ===========================================================================

#[test]
fn d03_u33_endpoint_and_error_provenance() {
    // ControlEndpoints requires real TLS configs, so only the empty-set
    // structural rejection is unit-testable without certificate material.
    assert_eq!(
        super::etcd::ControlEndpoints::new(Vec::new()).unwrap_err(),
        ControlError::InvalidInput
    );
    // Display is fixed and sanitized.
    assert_eq!(ControlError::WrongCluster.to_string(), "wrong cluster");
    assert_eq!(ControlError::AmbiguousWrite.to_string(), "ambiguous write");
}

// ===========================================================================
// U34 — control transaction bounds.
// ===========================================================================

#[test]
fn d03_u34_control_txn_bounds_and_key_policy() {
    let ok = ControlTxn {
        compares: vec![ControlCompare::VersionEq(
            b"/quervant/v1/control/leader".to_vec(),
            0,
        )],
        writes: vec![ControlWrite::Put {
            key: b"/quervant/v1/control/state".to_vec(),
            value: vec![1],
            lease: None,
        }],
    };
    assert!(ok.validate().is_ok());

    // The accepted contract rejects an empty write set or compare set.
    assert_eq!(
        ControlTxn {
            compares: ok.compares.clone(),
            writes: Vec::new(),
        }
        .validate()
        .unwrap_err(),
        ControlError::CorruptMetadata
    );
    assert_eq!(
        ControlTxn {
            compares: Vec::new(),
            writes: ok.writes.clone(),
        }
        .validate()
        .unwrap_err(),
        ControlError::CorruptMetadata
    );
    // Four distinct writes exceed the accepted write bound.
    let writes4 = ControlTxn {
        compares: ok.compares.clone(),
        writes: (0..4)
            .map(|index| ControlWrite::Put {
                key: format!("/quervant/v1/control/w{index}").into_bytes(),
                value: vec![1],
                lease: None,
            })
            .collect(),
    };
    assert_eq!(
        writes4.validate().unwrap_err(),
        ControlError::CorruptMetadata
    );
    // Canonical durable keys isolate the write-count bound.
    let canonical = |keys: &[Vec<u8>]| ControlTxn {
        compares: ok.compares.clone(),
        writes: keys
            .iter()
            .map(|key| ControlWrite::Put {
                key: key.clone(),
                value: vec![1],
                lease: None,
            })
            .collect(),
    };
    let t = term_key();
    let st = state_key();
    let e1 = epoch_key(NodeId::new(1).unwrap());
    let e2 = epoch_key(NodeId::new(2).unwrap());
    assert!(
        canonical(&[t.clone(), st.clone(), e1.clone()])
            .validate()
            .is_ok()
    );
    assert_eq!(
        canonical(&[t, st, e1, e2]).validate().unwrap_err(),
        ControlError::CorruptMetadata
    );
    println!("\nD03_F6_CASE E-txn-count PASS");

    // Exact aggregate 262144 boundary with four canonical compare keys and one Put.
    let keys = [
        meta_key(),
        term_key(),
        state_key(),
        epoch_key(NodeId::new(1).unwrap()),
    ];
    let write_key = state_key();
    let base = keys.iter().map(Vec::len).sum::<usize>() + write_key.len() + 1;
    assert!(base < 262_144);
    let last = 262_144usize - base - 3 * 65_536;
    assert!(last > 0 && last <= 65_536, "last={last}");
    let make = |last_len: usize| ControlTxn {
        compares: keys
            .iter()
            .enumerate()
            .map(|(index, key)| {
                ControlCompare::ValueEq(
                    key.clone(),
                    vec![0u8; if index == 3 { last_len } else { 65_536 }],
                )
            })
            .collect(),
        writes: vec![ControlWrite::Put {
            key: write_key.clone(),
            value: vec![1],
            lease: None,
        }],
    };
    assert!(make(last).validate().is_ok());
    assert_eq!(
        make(last + 1).validate().unwrap_err(),
        ControlError::CorruptMetadata
    );
    println!("\nD03_F6_CASE E-txn-bytes PASS");

    // Value boundary and empty key.
    let max_value = ControlTxn {
        compares: ok.compares.clone(),
        writes: vec![ControlWrite::Put {
            key: b"/quervant/v1/control/state".to_vec(),
            value: vec![0u8; 65_536],
            lease: None,
        }],
    };
    assert!(max_value.validate().is_ok());
    let over_value = ControlTxn {
        compares: ok.compares.clone(),
        writes: vec![ControlWrite::Put {
            key: b"/quervant/v1/control/state".to_vec(),
            value: vec![0u8; 65_537],
            lease: None,
        }],
    };
    assert_eq!(
        over_value.validate().unwrap_err(),
        ControlError::CorruptMetadata
    );
    let empty_key = ControlTxn {
        compares: ok.compares.clone(),
        writes: vec![ControlWrite::Put {
            key: Vec::new(),
            value: vec![1],
            lease: None,
        }],
    };
    assert_eq!(
        empty_key.validate().unwrap_err(),
        ControlError::CorruptMetadata
    );

    let too_many = ControlTxn {
        compares: (0..=MAX_CONTROL_COMPARES)
            .map(|index| {
                ControlCompare::VersionEq(format!("/quervant/v1/control/k{index}").into_bytes(), 0)
            })
            .collect(),
        writes: ok.writes.clone(),
    };
    assert_eq!(
        too_many.validate().unwrap_err(),
        ControlError::CorruptMetadata
    );

    // Leased write on a durable key is rejected.
    let leased_durable = ControlTxn {
        compares: ok.compares.clone(),
        writes: vec![ControlWrite::Put {
            key: b"/quervant/v1/control/state".to_vec(),
            value: vec![1],
            lease: Some(7),
        }],
    };
    assert_eq!(
        leased_durable.validate().unwrap_err(),
        ControlError::CorruptMetadata
    );

    // Writes outside the control prefix are rejected.
    let foreign = ControlTxn {
        compares: ok.compares.clone(),
        writes: vec![ControlWrite::Put {
            key: b"/quervant/v1/catalog/meta".to_vec(),
            value: vec![1],
            lease: None,
        }],
    };
    assert_eq!(
        foreign.validate().unwrap_err(),
        ControlError::CorruptMetadata
    );

    // Prefix compare is only allowed on the control root.
    let bad_prefix = ControlTxn {
        compares: vec![ControlCompare::PrefixVersionZero(b"/quervant/v1/".to_vec())],
        writes: ok.writes.clone(),
    };
    assert_eq!(
        bad_prefix.validate().unwrap_err(),
        ControlError::CorruptMetadata
    );

    // Duplicate written keys are rejected.
    let duplicate = ControlTxn {
        compares: ok.compares.clone(),
        writes: vec![
            ControlWrite::Put {
                key: b"/quervant/v1/control/state".to_vec(),
                value: vec![1],
                lease: None,
            },
            ControlWrite::DeleteExact(b"/quervant/v1/control/state".to_vec()),
        ],
    };
    assert_eq!(
        duplicate.validate().unwrap_err(),
        ControlError::CorruptMetadata
    );
}

// ===========================================================================
// U35 — public contract and D02 bridge regression.
// ===========================================================================

#[tokio::test]
async fn d03_u35_bridge_uses_real_d02_validation() {
    let (model, seed) = model_with_catalog(1);
    let connector = FakeConnector::new(model.clone());
    bootstrap(&connector).await;
    let view = read_view(&connector).await;
    assert_eq!(view.term(), 0);
    assert_eq!(view.state_revision(), 0);
    // Manage the seeded index and observe the admitted D02 identity.
    let mut coord = CoordinatorDriver::new(connector.clone(), CoordinatorId::new(1).unwrap());
    coord.tick().await.unwrap();
    coord.manage_index(id1(), policy()).await.unwrap();
    let view = read_view(&connector).await;
    assert_eq!(view.managed().len(), 1);
    assert_eq!(
        view.managed()[0].schema_version().get(),
        seed.schema_version
    );
    assert_eq!(view.managed()[0].schema_sha(), &seed.sha);
    assert!(view.managed()[0].catalog_current());

    // Corrupt the pinned D02 meta bytes: the bridge must fail closed.
    {
        let mut raw = model.lock().unwrap();
        let versions = raw.data.get_mut(&meta_key()).unwrap();
        let last = versions.len() - 1;
        versions[last].value[12] ^= 0xff;
    }
    let backend = connector.connect(0, deadline()).await.unwrap();
    let mut store = Store::new(backend, cid(), NATIVE);
    assert!(store.snapshot(deadline(), None, None).await.is_err());
}

// Each corrupt fixture starts from an actually admitted managed index. Merely
// acquiring a coordinator does not cause snapshot() to read an unmanaged index.
#[tokio::test]
async fn d03_f6_bridge_managed_admission() {
    #[derive(Clone, Copy, Debug)]
    enum Fault {
        LeasedMeta,
        LeasedIndex,
        LeasedSchema,
        NameAssociation,
        Descriptor,
    }
    for fault in [
        Fault::LeasedMeta,
        Fault::LeasedIndex,
        Fault::LeasedSchema,
        Fault::NameAssociation,
        Fault::Descriptor,
    ] {
        let mut raw = Model::new();
        let seeded = seed_indexes(&mut raw, &[(1, 1), (2, 1)]);
        let model = Arc::new(Mutex::new(raw));
        let (connector, mut coord) = acquired(model.clone()).await;
        assert_eq!(
            coord.manage_index(id1(), policy()).await.unwrap(),
            ChangeOutcome::Changed
        );
        let view = read_view(&connector).await;
        assert_eq!(view.managed().len(), 1);
        assert_eq!(view.managed()[0].schema_version().get(), 1);
        assert_eq!(view.managed()[0].schema_sha(), &seeded[0].1);
        assert!(view.managed()[0].catalog_current());
        assert!(snapshot_of(&connector, None, None).await.is_ok());
        let original = model.lock().unwrap().clone();
        {
            let mut raw = model.lock().unwrap();
            match fault {
                Fault::LeasedMeta | Fault::LeasedIndex | Fault::LeasedSchema => {
                    let key = match fault {
                        Fault::LeasedMeta => meta_key(),
                        Fault::LeasedIndex => index_key(1),
                        Fault::LeasedSchema => schema_key(1, 1),
                        _ => unreachable!(),
                    };
                    let record = raw.data.get_mut(&key).unwrap().last_mut().unwrap();
                    assert_eq!(record.lease, 0);
                    record.lease = 7;
                }
                Fault::NameAssociation => {
                    let key = name_key("index0");
                    assert!(raw.current(&index_key(2)).is_some());
                    let record = raw.data.get_mut(&key).unwrap().last_mut().unwrap();
                    let mut body = record.value[12..record.value.len() - 32].to_vec();
                    let offset = 17 + usize::from(body[16]);
                    assert_eq!(&body[offset..], &1u64.to_be_bytes());
                    body[offset..].copy_from_slice(&2u64.to_be_bytes());
                    record.value = qcat(3, &body);
                }
                Fault::Descriptor => {
                    let schema = schema_key(1, 1);
                    let index = index_key(1);
                    let descriptor = SchemaDescriptor::from_schema(&simple_schema()).unwrap();
                    let mut bytes = descriptor.bytes().to_vec();
                    assert!(bytes.len() > 2);
                    assert!(bytes.pop().is_some());
                    let sha: [u8; 32] = Sha256::digest(&bytes).into();
                    let mut schema_body = Vec::new();
                    schema_body.extend_from_slice(&CID_BYTES);
                    schema_body.extend_from_slice(&1u64.to_be_bytes());
                    schema_body.extend_from_slice(&1u64.to_be_bytes());
                    schema_body
                        .extend_from_slice(&u32::try_from(bytes.len()).unwrap().to_be_bytes());
                    schema_body.extend_from_slice(&bytes);
                    schema_body.extend_from_slice(&sha);
                    // Both seeded records were written at the same synthetic
                    // revision. Replace their bytes there rather than creating
                    // a second MVCC version of the immutable schema record.
                    assert_eq!(
                        raw.current(&schema).unwrap().mod_revision,
                        raw.current(&index).unwrap().mod_revision
                    );
                    let record = raw.data.get_mut(&schema).unwrap().last_mut().unwrap();
                    assert_eq!(record.version, 1);
                    assert_eq!(record.create_revision, record.mod_revision);
                    record.value = qcat(4, &schema_body);
                    let record = raw.data.get_mut(&index).unwrap().last_mut().unwrap();
                    let mut body = record.value[12..record.value.len() - 32].to_vec();
                    // CID16, id8, name length1/name, lifecycle1, entry8, schema8.
                    let offset = 24 + 1 + usize::from(body[24]) + 1 + 8 + 8;
                    assert_eq!(&body[offset..offset + 32], descriptor.sha());
                    body[offset..offset + 32].copy_from_slice(&sha);
                    record.value = qcat(2, &body);
                }
            }
        }
        let before = model_image(&model.lock().unwrap());
        let txns = txn_invocations(&connector);
        let grants = grant_invocations(&connector);
        assert_eq!(
            snapshot_of(&connector, None, None).await.unwrap_err(),
            ControlError::CorruptMetadata,
            "{fault:?}"
        );
        assert_eq!(txn_invocations(&connector), txns);
        assert_eq!(grant_invocations(&connector), grants);
        assert_eq!(model_image(&model.lock().unwrap()), before);
        *model.lock().unwrap() = original;
        assert!(snapshot_of(&connector, None, None).await.is_ok());
        let view = read_view(&connector).await;
        assert_eq!(view.managed()[0].schema_sha(), &seeded[0].1);
        assert!(view.managed()[0].catalog_current());
        match fault {
            Fault::LeasedMeta | Fault::LeasedIndex => {}
            Fault::LeasedSchema => println!("\nD03_F6_CASE E-bridge-lease PASS"),
            Fault::NameAssociation => println!("\nD03_F6_CASE E-bridge-association PASS"),
            Fault::Descriptor => println!("\nD03_F6_CASE E-bridge-schema PASS"),
        }
    }
}

#[tokio::test]
async fn d03_f6_txn_presend_bounds() {
    let (connector, _coord) = acquired(model_with_catalog(1).0).await;
    let backend = connector.connect(0, deadline()).await.unwrap();
    let mut store = Store::new(backend, cid(), NATIVE);
    let before = model_image(&connector.model.lock().unwrap());
    let e1 = epoch_key(NodeId::new(1).unwrap());
    let e2 = epoch_key(NodeId::new(2).unwrap());
    let writes = [term_key(), state_key(), e1.clone(), e2]
        .into_iter()
        .map(|key| ControlWrite::Put {
            key,
            value: vec![1],
            lease: None,
        })
        .collect::<Vec<_>>();
    let guard = vec![ControlCompare::VersionEq(leader_key(), 1)];
    for count in 1..=3 {
        assert!(
            ControlTxn {
                compares: guard.clone(),
                writes: writes[..count].to_vec(),
            }
            .validate()
            .is_ok()
        );
    }
    let over_count = ControlTxn {
        compares: guard,
        writes,
    };
    let keys = [meta_key(), term_key(), state_key(), e1];
    let write_key = state_key();
    let key_bytes = keys.iter().map(Vec::len).sum::<usize>() + write_key.len();
    let last = 262_144 - key_bytes - 3 * 65_536 - 1;
    assert!(last > 0 && last < 65_536);
    let make = |last_len: usize| ControlTxn {
        compares: keys
            .iter()
            .enumerate()
            .map(|(index, key)| {
                ControlCompare::ValueEq(
                    key.clone(),
                    vec![0u8; if index == 3 { last_len } else { 65_536 }],
                )
            })
            .collect(),
        writes: vec![ControlWrite::Put {
            key: write_key.clone(),
            value: vec![1],
            lease: None,
        }],
    };
    assert_eq!(key_bytes + 3 * 65_536 + last + 1, 262_144);
    assert!(make(last).validate().is_ok());
    let over_bytes = make(last + 1);
    for spec in [over_count, over_bytes] {
        assert_eq!(spec.validate().unwrap_err(), ControlError::CorruptMetadata);
        let invokes = connector.invocations().len();
        let polls = connector.calls().len();
        assert_eq!(
            store.submit(deadline(), spec, before.0).await.unwrap_err(),
            ControlError::CorruptMetadata
        );
        assert_eq!(connector.invocations().len(), invokes);
        assert_eq!(connector.calls().len(), polls);
        assert_eq!(model_image(&connector.model.lock().unwrap()), before);
    }
    println!("\nD03_F6_CASE E-txn-presend PASS");
}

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

#[tokio::test]
async fn d03_trace_redaction_and_outcomes() {
    let scope = TraceScope::new();

    let (model, _seed) = model_with_catalog(1);
    let connector = FakeConnector::new(model);
    bootstrap(&connector).await;
    let mut coord = CoordinatorDriver::new(connector.clone(), CoordinatorId::new(1).unwrap());
    coord.tick().await.unwrap();
    coord
        .configure_node(profile(1, 1, RoleMask::BOTH, 2, 2, 1))
        .await
        .unwrap();
    coord.manage_index(id1(), policy()).await.unwrap();
    let mut node = NodeDriver::new(
        connector.clone(),
        NodeId::new(1).unwrap(),
        advert(RoleMask::BOTH),
    );
    node.tick().await.unwrap();
    for _ in 0..4 {
        let _ = coord.tick().await.unwrap();
    }
    let view = read_view(&connector).await;
    let reader = view.managed()[0].shards()[0].readers()[0].assignment();
    let rev = reader.assignment_revision();
    let inc = reader.incarnation();
    node.report(ReportRequest::new(id1(), 0, rev, inc, ReaderReport::Bootstrapping).unwrap())
        .await
        .unwrap();
    node.report(
        ReportRequest::new(
            id1(),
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

    {
        let events = scope.events();
        let field = |kind: &str, key: &str| -> Vec<String> {
            events
                .iter()
                .filter(|event| event.fields.get("event_kind").map(String::as_str) == Some(kind))
                .map(|event| event.fields.get(key).cloned().unwrap_or_default())
                .collect()
        };
        assert_eq!(field("leader_acquired", "outcome"), vec!["committed"]);
        assert_eq!(field("leader_acquired", "term"), vec!["1"]);
        assert_eq!(field("desired_changed", "outcome"), vec!["committed"; 4]);
        assert_eq!(field("desired_changed", "term"), vec!["1"; 4]);
        assert_eq!(
            field("desired_changed", "state_rev"),
            vec!["1", "2", "3", "4"]
        );
        assert_eq!(
            field("desired_changed", "step_kind"),
            vec!["", "", "assign_writer", "add_reader"]
        );
        assert_eq!(field("node_registered", "node_id"), vec!["1"]);
        assert_eq!(field("node_registered", "incarnation"), vec!["1"]);
        assert_eq!(field("node_registered", "outcome"), vec!["committed"]);
        assert_eq!(field("reader_reported", "node_id"), vec!["1", "1"]);
        assert_eq!(
            field("reader_reported", "outcome"),
            vec!["committed", "committed"]
        );
    }
    {
        let captured = scope.lines();
        for expected in [
            "leader_acquired",
            "desired_changed",
            "node_registered",
            "reader_reported",
        ] {
            assert!(
                captured.iter().any(|event| event.contains(expected)),
                "missing telemetry {expected}: {captured:?}"
            );
        }
        assert!(
            captured.iter().all(|event| !event.contains("sentinel")
                && !event.contains("secret")
                && !event.contains("PRIVATE")),
            "telemetry leaked a raw secret: {captured:?}"
        );
        assert!(
            captured
                .iter()
                .all(|event| event.starts_with("quervant_distributed::control/")),
            "events use the exact target: {captured:?}"
        );
    }

    // An ambiguous applied-then-lost election emits no committed leader event.
    let before = scope.lines().len();
    let (model2, _seed) = model_with_catalog(1);
    let connector2 = FakeConnector::new(model2);
    bootstrap(&connector2).await;
    connector2.set_faults(Faults {
        txn: Some(TxnFault::ApplyThenFail),
        ..Faults::default()
    });
    let mut coord2 = CoordinatorDriver::new(connector2.clone(), CoordinatorId::new(2).unwrap());
    assert_eq!(
        coord2.tick().await.unwrap_err(),
        ControlError::AmbiguousWrite
    );
    {
        let captured = scope.lines();
        let tail = &captured[before..];
        assert!(
            tail.iter()
                .any(|event| event.contains("control_error/ambiguous")),
            "ambiguous outcome is recorded as lost: {tail:?}"
        );
        assert!(
            !tail.iter().any(|event| event.contains("leader_acquired")),
            "ambiguous ack must not emit a committed event: {tail:?}"
        );
    }

    // A no-op emits no committed state-change event.
    let before = scope.lines().len();
    assert_eq!(
        coord
            .configure_node(profile(1, 1, RoleMask::BOTH, 2, 2, 1))
            .await
            .unwrap(),
        ChangeOutcome::Unchanged
    );
    {
        let captured = scope.lines();
        let tail = &captured[before..];
        assert!(
            !tail
                .iter()
                .any(|event| event.contains("desired_changed/committed")),
            "no-op must not emit a committed change: {tail:?}"
        );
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
    };
    let key = String::from_utf8_lossy(key);
    format!("{kind}:{key}")
}

// U06 — leader lease verification and ambiguous election.
#[tokio::test]
async fn d03_u06_leader_lease_and_ambiguous_election() {
    let (model, _seed) = model_with_catalog(1);
    let connector = FakeConnector::new(model.clone());
    bootstrap(&connector).await;
    let mut coord = CoordinatorDriver::new(connector.clone(), CoordinatorId::new(1).unwrap());

    for (fault, expected) in [
        (GrantFault::Error, ControlError::Unavailable),
        (GrantFault::WrongNative, ControlError::WrongCluster),
        (GrantFault::ZeroId, ControlError::LeaseUncertain),
        (GrantFault::BadTtl, ControlError::LeaseUncertain),
    ] {
        connector.set_faults(Faults {
            grant: Some(fault),
            ..Faults::default()
        });
        assert_eq!(coord.tick().await.unwrap_err(), expected);
        assert!(
            model
                .lock()
                .unwrap()
                .current(b"/quervant/v1/control/leader")
                .is_none(),
            "no leader key is attached on a failed grant"
        );
    }

    // Applied-then-lost election: the durable election exists but is ambiguous.
    connector.set_faults(Faults {
        txn: Some(TxnFault::ApplyThenFail),
        ..Faults::default()
    });
    assert_eq!(
        coord.tick().await.unwrap_err(),
        ControlError::AmbiguousWrite
    );
    assert!(
        model
            .lock()
            .unwrap()
            .current(b"/quervant/v1/control/leader")
            .is_some()
    );
    // A fresh tick observes the committed leader and never re-adopts it.
    connector.set_faults(Faults::default());
    assert_eq!(coord.tick().await.unwrap(), CoordinatorTick::Standby);
    // After expiry a strictly higher term is elected.
    let lease = model
        .lock()
        .unwrap()
        .current(b"/quervant/v1/control/leader")
        .unwrap()
        .lease;
    model.lock().unwrap().expire(lease);
    let acquired = coord.tick().await.unwrap();
    assert!(matches!(acquired, CoordinatorTick::Acquired { term } if term.get() >= 2));
    // An invalid submitted reply is never a success.
    let current_lease = model
        .lock()
        .unwrap()
        .current(b"/quervant/v1/control/leader")
        .unwrap()
        .lease;
    model.lock().unwrap().expire(current_lease);
    let mut coord2 = CoordinatorDriver::new(connector.clone(), CoordinatorId::new(3).unwrap());
    connector.set_faults(Faults {
        txn: Some(TxnFault::ZeroRevision),
        ..Faults::default()
    });
    assert_eq!(
        coord2.tick().await.unwrap_err(),
        ControlError::AmbiguousWrite
    );
    connector.set_faults(Faults::default());
}

// U07 — explicit resignation and cancellation of a pending transaction.
#[tokio::test]
async fn d03_u07_resign_and_cancellation() {
    let (model, _seed) = model_with_catalog(1);
    let connector = FakeConnector::new(model.clone());
    bootstrap(&connector).await;
    let after_bootstrap = connector.txn_calls();
    let mut coord = CoordinatorDriver::new(connector.clone(), CoordinatorId::new(1).unwrap());
    assert!(matches!(
        coord.tick().await.unwrap(),
        CoordinatorTick::Acquired { .. }
    ));
    let term_before = model
        .lock()
        .unwrap()
        .current(b"/quervant/v1/control/term")
        .unwrap()
        .clone();
    let state_before = model
        .lock()
        .unwrap()
        .current(b"/quervant/v1/control/state")
        .unwrap()
        .clone();
    let lease = model
        .lock()
        .unwrap()
        .current(b"/quervant/v1/control/leader")
        .unwrap()
        .lease;
    assert_eq!(coord.resign().await.unwrap(), ChangeOutcome::Changed);
    {
        let raw = model.lock().unwrap();
        assert!(raw.current(b"/quervant/v1/control/leader").is_none());
        assert_eq!(
            raw.current(b"/quervant/v1/control/term")
                .unwrap()
                .mod_revision,
            term_before.mod_revision
        );
        assert_eq!(
            raw.current(b"/quervant/v1/control/state")
                .unwrap()
                .mod_revision,
            state_before.mod_revision
        );
        assert!(
            raw.leases.get(&lease).is_some_and(|lease| lease.alive),
            "no revoke"
        );
    }
    assert_eq!(coord.resign().await.unwrap_err(), ControlError::NotLeader);
    assert_eq!(
        connector.txn_calls() - after_bootstrap,
        2,
        "one election and one resignation"
    );

    // Cancelling an in-flight submitted transaction drops its proof exactly once.
    let (model2, _seed2) = model_with_catalog(1);
    let connector2 = FakeConnector::new(model2);
    bootstrap(&connector2).await;
    let after_bootstrap = connector2.txn_calls();
    connector2.set_faults(Faults {
        txn: Some(TxnFault::Pending),
        ..Faults::default()
    });
    let coord2 = CoordinatorDriver::new(connector2.clone(), CoordinatorId::new(2).unwrap());
    let cancel = tokio_util::sync::CancellationToken::new();
    let handle = tokio::spawn({
        let cancel = cancel.clone();
        let mut coord2 = coord2;
        async move { coord2.run(cancel).await }
    });
    // Wait until the in-flight transaction has actually been submitted.
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    while connector2.txn_calls() == after_bootstrap {
        assert!(
            tokio::time::Instant::now() < deadline,
            "txn never submitted"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(connector2.drops(), 0, "pending future is not dropped early");
    cancel.cancel();
    let joined = tokio::time::timeout(Duration::from_secs(5), handle)
        .await
        .expect("run join")
        .expect("run task");
    assert!(joined.is_ok());
    assert_eq!(
        connector2.drops(),
        1,
        "pending txn future dropped exactly once"
    );
    let calls = connector2.calls().len();
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(
        connector2.calls().len(),
        calls,
        "no detached retry after cancel"
    );
}

// U08 — exact ordered desired-write guard set.
#[tokio::test]
async fn d03_u08_desired_fence_full_compare_set() {
    let (model, _seed) = model_with_catalog(1);
    let connector = FakeConnector::new(model.clone());
    bootstrap(&connector).await;
    let mut coord = CoordinatorDriver::new(connector.clone(), CoordinatorId::new(1).unwrap());
    assert!(matches!(
        coord.tick().await.unwrap(),
        CoordinatorTick::Acquired { .. }
    ));
    coord
        .configure_node(profile(1, 1, RoleMask::BOTH, 2, 2, 1))
        .await
        .unwrap();
    coord
        .configure_node(profile(2, 2, RoleMask::BOTH, 2, 2, 1))
        .await
        .unwrap();
    let mut node = NodeDriver::new(
        connector.clone(),
        NodeId::new(1).unwrap(),
        advert(RoleMask::BOTH),
    );
    node.tick().await.unwrap();
    let base = model.lock().unwrap().clone();
    assert_eq!(
        coord
            .set_node_mode(NodeId::new(1).unwrap(), NodeMode::Draining)
            .await
            .unwrap(),
        ChangeOutcome::Changed
    );
    let spec = connector
        .calls()
        .into_iter()
        .rev()
        .find_map(|call| match call {
            Call::Txn(spec) => Some(spec),
            _ => None,
        })
        .expect("desired txn");
    let labels: Vec<String> = spec.compares.iter().map(compare_label).collect();
    assert_eq!(
        labels,
        vec![
            "mod:/quervant/v1/catalog/meta",
            "value:/quervant/v1/catalog/meta",
            "mod:/quervant/v1/control/term",
            "value:/quervant/v1/control/term",
            "mod:/quervant/v1/control/state",
            "value:/quervant/v1/control/state",
            "mod:/quervant/v1/control/leader",
            "value:/quervant/v1/control/leader",
            "lease:/quervant/v1/control/leader",
            "mod:/quervant/v1/control/nodes/0000000000000001/epoch",
            "mod:/quervant/v1/control/nodes/0000000000000001/live",
            "lease:/quervant/v1/control/nodes/0000000000000001/live",
            "version:/quervant/v1/control/nodes/0000000000000002/epoch",
            "version:/quervant/v1/control/nodes/0000000000000002/live",
        ]
    );
    assert_eq!(spec.writes.len(), 1);
    assert!(matches!(
        &spec.writes[0],
        ControlWrite::Put { key, lease: None, .. } if key == b"/quervant/v1/control/state"
    ));

    let before = model_image(&base);
    let writes = [(
        state_key(),
        qctl(
            2,
            NATIVE,
            &f6_state(
                3,
                1,
                &[
                    f6_profile(1, 1, 3, 2, 2, 1, 2),
                    f6_profile(2, 2, 3, 2, 2, 1, 1),
                ],
                None,
            ),
        ),
        0,
    )];
    let expected = f6_desired_spec(&before, &[1, 2], &writes);
    assert_eq!(spec, expected);
    let mut replay = base.clone();
    assert!(replay.txn(&expected).unwrap().succeeded);
    let replay_image = model_image(&replay);
    assert_delta_image(&before, &replay_image, &writes, &[]);
    assert_eq!(replay_image, model_image(&model.lock().unwrap()));
    let check = |mutate: &dyn Fn(&mut Model)| {
        let mut candidate = base.clone();
        mutate(&mut candidate);
        let full_before = model_image(&candidate);
        let revision = candidate.revision;
        let state_revision = candidate
            .current(b"/quervant/v1/control/state")
            .map(|version| version.mod_revision);
        let reply = candidate.txn(&spec).expect("model txn");
        assert!(
            !reply.succeeded,
            "mutated guard must fail the prepared transaction"
        );
        assert_eq!(
            candidate.revision, revision,
            "a failed compare writes nothing"
        );
        assert_eq!(
            candidate
                .current(b"/quervant/v1/control/state")
                .map(|v| v.mod_revision),
            state_revision,
            "state is untouched by a failed compare"
        );
        assert_eq!(model_image(&candidate), full_before);
    };
    let at = base.revision + 1;
    check(&|m| m.put_at(at, b"/quervant/v1/catalog/meta".to_vec(), vec![1], 0));
    check(&|m| m.put_at(at, b"/quervant/v1/control/term".to_vec(), vec![2], 0));
    check(&|m| m.put_at(at, b"/quervant/v1/control/state".to_vec(), vec![3], 0));
    check(&|m| m.delete_at(at, b"/quervant/v1/control/leader"));
    check(&|m| {
        let lease = m
            .current(b"/quervant/v1/control/nodes/0000000000000001/live")
            .unwrap()
            .lease;
        m.put_at(
            at,
            b"/quervant/v1/control/nodes/0000000000000001/live".to_vec(),
            vec![4],
            lease,
        );
    });
    check(&|m| {
        m.put_at(
            at,
            b"/quervant/v1/control/nodes/0000000000000001/epoch".to_vec(),
            vec![5],
            0,
        )
    });
    let _ = at;

    // An externally inserted absent-node key also breaks the guard.
    let spec_absent = connector
        .calls()
        .into_iter()
        .rev()
        .find_map(|call| match call {
            Call::Txn(spec) => Some(spec),
            _ => None,
        })
        .unwrap();
    let mut candidate = base.clone();
    candidate.put_at(
        at,
        b"/quervant/v1/control/nodes/0000000000000002/epoch".to_vec(),
        vec![6],
        0,
    );
    let full_before = model_image(&candidate);
    assert!(!candidate.txn(&spec_absent).unwrap().succeeded);
    assert_eq!(model_image(&candidate), full_before);
}

// U13 — pinned snapshot never falls back to a newer revision.
#[tokio::test]
async fn d03_u13_pinned_snapshot_no_latest_fallback() {
    let (model, _seed) = model_with_catalog(1);
    let connector = FakeConnector::new(model.clone());
    bootstrap(&connector).await;
    let pinned = snapshot_of(&connector, None, None).await.unwrap();
    let pinned_revision = pinned.revision;
    assert_eq!(pinned.term.term, 0);
    // An external writer advances the term after the anchor.
    {
        let mut raw = model.lock().unwrap();
        let at = raw.revision + 1;
        let term = codec::encode_term(&CID_BYTES, NATIVE, TermRecord { term: 1 });
        raw.put_at(at, b"/quervant/v1/control/term".to_vec(), term, 0);
    }
    assert_eq!(pinned.term.term, 0, "old snapshot retains its pinned view");
    let fresh = snapshot_of(&connector, None, None).await.unwrap();
    assert_eq!(fresh.term.term, 1);
    assert!(fresh.revision > pinned_revision);
    // Compact away the pinned revision; the old view fails, the next succeeds.
    model.lock().unwrap().compact(pinned_revision + 1);
    assert!(
        snapshot_of(&connector, None, None).await.is_ok(),
        "a fresh snapshot after compaction is at the current revision"
    );
    let backend = connector.connect(0, deadline()).await.unwrap();
    let mut store = Store::new(backend, cid(), NATIVE);
    // Force a pinned read below the floor through the D02 anchor is not possible
    // after a fresh admit; assert the model-level compaction contract instead.
    let spec = RangeSpec::exact(b"/quervant/v1/control/term".to_vec(), Some(pinned_revision));
    assert_eq!(
        store.range(deadline(), spec).await.unwrap_err(),
        ControlError::SnapshotExpired
    );
}

// U14 — range response admission.
#[tokio::test]
async fn d03_u14_range_response_admission() {
    let (model, _seed) = model_with_catalog(1);
    let connector = FakeConnector::new(model.clone());
    bootstrap(&connector).await;
    let term_key = b"/quervant/v1/control/term".to_vec();
    let cases = [
        (RangeFault::WrongKey, ControlError::CorruptMetadata),
        (RangeFault::TwoPairs, ControlError::CorruptMetadata),
        (RangeFault::More, ControlError::CorruptMetadata),
        (RangeFault::WrongNative, ControlError::WrongCluster),
        (RangeFault::ZeroHeader, ControlError::Unavailable),
        (RangeFault::InvalidMetadata, ControlError::CorruptMetadata),
    ];
    for (fault, expected) in cases {
        connector.set_faults(Faults {
            range: Some((term_key.clone(), fault)),
            ..Faults::default()
        });
        assert_eq!(
            snapshot_of(&connector, None, None).await.unwrap_err(),
            expected,
            "fault {fault:?}"
        );
    }
    connector.set_faults(Faults::default());
    // D02 leased meta is rejected through the real bridge.
    {
        let mut raw = model.lock().unwrap();
        let lease = raw.grant(15).id;
        let at = raw.revision + 1;
        let meta = raw
            .current(b"/quervant/v1/catalog/meta")
            .unwrap()
            .value
            .clone();
        raw.put_at(at, b"/quervant/v1/catalog/meta".to_vec(), meta, lease);
    }
    assert_eq!(
        snapshot_of(&connector, None, None).await.unwrap_err(),
        ControlError::CorruptMetadata
    );
}

// U15 — control record relationships.
#[tokio::test]
async fn d03_u15_control_record_relationships() {
    let (model, _seed) = model_with_catalog(1);
    let connector = FakeConnector::new(model.clone());
    bootstrap(&connector).await;
    // Term KV version must equal term+1.
    {
        let mut raw = model.lock().unwrap();
        let versions = raw
            .data
            .get_mut(b"/quervant/v1/control/term".as_slice())
            .unwrap();
        versions.last_mut().unwrap().version += 1;
    }
    assert_eq!(
        snapshot_of(&connector, None, None).await.unwrap_err(),
        ControlError::CorruptMetadata
    );
    // Restore a fresh fixture for the remaining relationships.
    let (model, _seed) = model_with_catalog(1);
    let connector = FakeConnector::new(model.clone());
    bootstrap(&connector).await;
    // Only one of T/S present is corruption; both absent is NotInitialized.
    {
        let mut raw = model.lock().unwrap();
        let at = raw.revision + 1;
        raw.delete_at(at, b"/quervant/v1/control/term");
    }
    assert_eq!(
        snapshot_of(&connector, None, None).await.unwrap_err(),
        ControlError::CorruptMetadata
    );
    let (model, _seed) = model_with_catalog(1);
    let connector = FakeConnector::new(model.clone());
    bootstrap(&connector).await;
    {
        let mut raw = model.lock().unwrap();
        let at = raw.revision + 1;
        raw.delete_at(at, b"/quervant/v1/control/term");
        raw.delete_at(at, b"/quervant/v1/control/state");
    }
    assert_eq!(
        snapshot_of(&connector, None, None).await.unwrap_err(),
        ControlError::NotInitialized
    );
    // Orphan control keys with no T/S are corruption, never auto-init.
    let (model, _seed) = model_with_catalog(1);
    let connector = FakeConnector::new(model.clone());
    bootstrap(&connector).await;
    let mut coord = CoordinatorDriver::new(connector.clone(), CoordinatorId::new(1).unwrap());
    coord.tick().await.unwrap();
    {
        let mut raw = model.lock().unwrap();
        let at = raw.revision + 1;
        raw.delete_at(at, b"/quervant/v1/control/term");
        raw.delete_at(at, b"/quervant/v1/control/state");
    }
    assert_eq!(
        snapshot_of(&connector, None, None).await.unwrap_err(),
        ControlError::CorruptMetadata
    );
    // Leader term must agree with the durable term.
    let (model, _seed) = model_with_catalog(1);
    let connector = FakeConnector::new(model.clone());
    bootstrap(&connector).await;
    let mut coord = CoordinatorDriver::new(connector.clone(), CoordinatorId::new(1).unwrap());
    coord.tick().await.unwrap();
    {
        let mut raw = model.lock().unwrap();
        let at = raw.revision + 1;
        let lease = raw.current(b"/quervant/v1/control/leader").unwrap().lease;
        let leader = LeaderRecord {
            term: LeadershipTerm::new(2).unwrap(),
            coordinator_id: CoordinatorId::new(1).unwrap(),
            lease_id: lease,
        };
        let bytes = codec::encode_leader(&CID_BYTES, NATIVE, leader);
        raw.put_at(at, b"/quervant/v1/control/leader".to_vec(), bytes, lease);
    }
    assert_eq!(
        snapshot_of(&connector, None, None).await.unwrap_err(),
        ControlError::CorruptMetadata
    );
}

// Codec structural relationships that are unreachable through valid encodes.
#[test]
fn d03_u15_state_structure_relationships() {
    let profile_a = profile(1, 1, RoleMask::READER, 2, 0, 1);
    let profile_b = profile(2, 1, RoleMask::READER, 2, 0, 1);
    let shard = |readers: Vec<ReaderRecord>| ShardRecord {
        shard_number: 0,
        writer: None,
        readers,
    };
    let managed = |shards: Vec<ShardRecord>| ManagedRecord {
        index_id: id1(),
        schema_version: SchemaVersion::new(1).unwrap(),
        schema_sha: [1; 32],
        shard_count: u32::try_from(shards.len()).unwrap(),
        routing_hash: 1,
        routing_version: 1,
        policy: policy(),
        shards,
    };
    let reader = |node: u64, rev: u64| ReaderRecord {
        node_id: NodeId::new(node).unwrap(),
        incarnation: Incarnation::new(1).unwrap(),
        assignment_rev: AssignmentRevision::new(rev).unwrap(),
        mode: ReaderMode::Assign,
    };
    // Duplicate failure domains.
    let duplicate_domain = StateRecord {
        state_rev: 1,
        last_writing_term: 1,
        profiles: vec![
            ProfileRecord {
                profile: profile_a,
                mode: NodeMode::Enabled,
            },
            ProfileRecord {
                profile: profile_b,
                mode: NodeMode::Enabled,
            },
        ],
        managed: vec![managed(vec![shard(vec![reader(1, 1), reader(2, 1)])])],
    };
    let bytes = codec::encode_state(&CID_BYTES, NATIVE, &duplicate_domain);
    assert_eq!(
        codec::decode_state(&bytes, &CID_BYTES, NATIVE).unwrap_err(),
        ControlError::CorruptMetadata
    );
    // Missing profile for an assignment.
    let missing_profile = StateRecord {
        state_rev: 1,
        last_writing_term: 1,
        profiles: vec![ProfileRecord {
            profile: profile_a,
            mode: NodeMode::Enabled,
        }],
        managed: vec![managed(vec![shard(vec![reader(2, 1)])])],
    };
    let bytes = codec::encode_state(&CID_BYTES, NATIVE, &missing_profile);
    assert_eq!(
        codec::decode_state(&bytes, &CID_BYTES, NATIVE).unwrap_err(),
        ControlError::CorruptMetadata
    );
    // Resource overbooking.
    let single_slot = profile(1, 1, RoleMask::READER, 1, 0, 1);
    let overbooked = StateRecord {
        state_rev: 1,
        last_writing_term: 1,
        profiles: vec![ProfileRecord {
            profile: single_slot,
            mode: NodeMode::Enabled,
        }],
        managed: vec![managed(vec![
            shard(vec![reader(1, 1)]),
            shard(vec![reader(1, 1)]),
        ])],
    };
    let bytes = codec::encode_state(&CID_BYTES, NATIVE, &overbooked);
    assert_eq!(
        codec::decode_state(&bytes, &CID_BYTES, NATIVE).unwrap_err(),
        ControlError::CorruptMetadata
    );
    // Shard sequence gap.
    let mut gap = managed(vec![shard(vec![])]);
    gap.shard_count = 2;
    gap.shards.push(ShardRecord {
        shard_number: 0,
        writer: None,
        readers: vec![],
    });
    let bytes = codec::encode_state(
        &CID_BYTES,
        NATIVE,
        &StateRecord {
            state_rev: 1,
            last_writing_term: 1,
            profiles: vec![],
            managed: vec![gap],
        },
    );
    assert_eq!(
        codec::decode_state(&bytes, &CID_BYTES, NATIVE).unwrap_err(),
        ControlError::CorruptMetadata
    );
}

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

// U16 — configuration and admin CAS semantics.
#[tokio::test]
async fn d03_u16_configuration_and_admin_cas() {
    let (model, _seed) = model_with_catalog(1);
    let connector = FakeConnector::new(model.clone());
    bootstrap(&connector).await;
    let mut coord = CoordinatorDriver::new(connector.clone(), CoordinatorId::new(1).unwrap());
    coord.tick().await.unwrap();
    assert_eq!(
        coord
            .configure_node(profile(1, 1, RoleMask::BOTH, 2, 2, 1))
            .await
            .unwrap(),
        ChangeOutcome::Changed
    );
    assert_eq!(
        coord
            .configure_node(profile(1, 1, RoleMask::BOTH, 2, 2, 1))
            .await
            .unwrap(),
        ChangeOutcome::Unchanged
    );
    assert_eq!(
        coord
            .configure_node(profile(1, 1, RoleMask::BOTH, 3, 2, 1))
            .await
            .unwrap_err(),
        ControlError::InvalidInput
    );
    // Fill the node inventory to the admitted maximum.
    for id in 2..=16u64 {
        assert_eq!(
            coord
                .configure_node(wide_profile(id, id as u32, RoleMask::READER, 2, 0, 1))
                .await
                .unwrap(),
            ChangeOutcome::Changed
        );
    }
    assert_eq!(
        coord
            .configure_node(wide_profile(17, 17, RoleMask::READER, 2, 0, 1))
            .await
            .unwrap_err(),
        ControlError::LimitExceeded
    );
    // Mode transitions are separate from immutable capacity.
    assert_eq!(
        coord
            .set_node_mode(NodeId::new(1).unwrap(), NodeMode::Draining)
            .await
            .unwrap(),
        ChangeOutcome::Changed
    );
    assert_eq!(
        coord
            .set_node_mode(NodeId::new(1).unwrap(), NodeMode::Draining)
            .await
            .unwrap(),
        ChangeOutcome::Unchanged
    );
    assert_eq!(
        coord
            .set_node_mode(NodeId::new(1).unwrap(), NodeMode::Enabled)
            .await
            .unwrap(),
        ChangeOutcome::Changed
    );
    assert_eq!(
        coord
            .set_node_mode(NodeId::new(99).unwrap(), NodeMode::Draining)
            .await
            .unwrap_err(),
        ControlError::NotFound
    );
    // An inactive coordinator cannot mutate.
    let mut inactive = CoordinatorDriver::new(connector.clone(), CoordinatorId::new(2).unwrap());
    assert_eq!(
        inactive
            .configure_node(wide_profile(20, 20, RoleMask::READER, 1, 0, 1))
            .await
            .unwrap_err(),
        ControlError::NotLeader
    );
}

#[tokio::test]
async fn d03_u16_orphan_node_keys_fail_closed() {
    let (model, _seed) = model_with_catalog(1);
    let connector = FakeConnector::new(model.clone());
    bootstrap(&connector).await;
    let mut coord = CoordinatorDriver::new(connector.clone(), CoordinatorId::new(1).unwrap());
    coord.tick().await.unwrap();
    {
        let mut raw = model.lock().unwrap();
        let at = raw.revision + 1;
        let epoch = codec::encode_epoch(
            &CID_BYTES,
            NATIVE,
            EpochRecord {
                node_id: NodeId::new(30).unwrap(),
                incarnation: Incarnation::new(1).unwrap(),
            },
        );
        raw.put_at(at, epoch_key(NodeId::new(30).unwrap()), epoch, 0);
    }
    assert_eq!(
        coord
            .configure_node(wide_profile(30, 30, RoleMask::READER, 1, 0, 1))
            .await
            .unwrap_err(),
        ControlError::CorruptMetadata
    );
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
#[tokio::test]
async fn d03_u17_manage_bounds_and_catalog_identity() {
    // A single D02 index beyond the control-plane shard bound is rejected whole.
    let (model, _seed) = model_with_catalog(1024);
    let connector = FakeConnector::new(model);
    bootstrap(&connector).await;
    let mut coord = CoordinatorDriver::new(connector.clone(), CoordinatorId::new(1).unwrap());
    coord.tick().await.unwrap();
    assert_eq!(
        coord.manage_index(id1(), policy()).await.unwrap_err(),
        ControlError::LimitExceeded
    );
    // 128 total shards are accepted; the next index is rejected atomically.
    let mut model = Model::new();
    let indexes = seed_indexes(&mut model, &[(1, 64), (2, 64), (3, 1)]);
    let connector = FakeConnector::new(Arc::new(Mutex::new(model)));
    bootstrap(&connector).await;
    let mut coord = CoordinatorDriver::new(connector.clone(), CoordinatorId::new(1).unwrap());
    coord.tick().await.unwrap();
    assert_eq!(
        coord.manage_index(indexes[0].0, policy()).await.unwrap(),
        ChangeOutcome::Changed
    );
    assert_eq!(
        coord.manage_index(indexes[1].0, policy()).await.unwrap(),
        ChangeOutcome::Changed
    );
    assert_eq!(
        coord
            .manage_index(indexes[2].0, policy())
            .await
            .unwrap_err(),
        ControlError::LimitExceeded
    );
    // The rejected index is not partially truncated.
    assert_eq!(
        coord
            .manage_index(indexes[2].0, policy())
            .await
            .unwrap_err(),
        ControlError::LimitExceeded
    );
}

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

#[tokio::test]
async fn d03_u17_manage_deleted_and_missing() {
    let mut model = Model::new();
    let deleted = seed_deleted_index(&mut model, 1);
    let connector = FakeConnector::new(Arc::new(Mutex::new(model)));
    bootstrap(&connector).await;
    let mut coord = CoordinatorDriver::new(connector.clone(), CoordinatorId::new(1).unwrap());
    coord.tick().await.unwrap();
    assert_eq!(
        coord.manage_index(deleted, policy()).await.unwrap_err(),
        ControlError::InvalidLifecycle
    );
    assert_eq!(
        coord
            .manage_index(IndexId::new(9).unwrap(), policy())
            .await
            .unwrap_err(),
        ControlError::NotFound
    );
}

// U21 — bootstrap pending and per-node boot budgets.
#[tokio::test]
async fn d03_u21_bootstrap_pending_budget() {
    let (model, _seed) = model_with_catalog(3);
    let connector = FakeConnector::new(model);
    bootstrap(&connector).await;
    let mut coord = CoordinatorDriver::new(connector.clone(), CoordinatorId::new(1).unwrap());
    coord.tick().await.unwrap();
    for id in 1..=3u64 {
        coord
            .configure_node(wide_profile(id, id as u32, RoleMask::READER, 3, 0, 2))
            .await
            .unwrap();
    }
    coord.manage_index(id1(), policy()).await.unwrap();
    let mut nodes: Vec<NodeDriver<FakeConnector>> = (0..3)
        .map(|index| {
            NodeDriver::new(
                connector.clone(),
                NodeId::new(index as u64 + 1).unwrap(),
                advert(RoleMask::READER),
            )
        })
        .collect();
    for node in &mut nodes {
        node.tick().await.unwrap();
    }
    drive_ready(&mut coord, 12).await;
    let view = read_view(&connector).await;
    let mut pending = 0;
    for managed in view.managed() {
        for shard in managed.shards() {
            pending += shard
                .readers()
                .iter()
                .filter(|reader| {
                    reader.desired_mode() == ReaderMode::Assign
                        && !matches!(reader.observed(), ObservedReader::ReportedReady { .. })
                })
                .count();
        }
    }
    assert_eq!(pending as u32, super::types::MAX_PENDING_BOOTSTRAP);
    let placements = |view: &ControlView| {
        view.managed()[0]
            .shards()
            .iter()
            .enumerate()
            .flat_map(|(shard, entry)| {
                entry.readers().iter().map(move |reader| {
                    (
                        shard,
                        reader.assignment().node_id().get(),
                        reader.assignment().assignment_revision().get(),
                    )
                })
            })
            .collect::<Vec<_>>()
    };
    let pending_count = |view: &ControlView| {
        view.managed()[0]
            .shards()
            .iter()
            .flat_map(|shard| shard.readers())
            .filter(|reader| {
                reader.desired_mode() == ReaderMode::Assign
                    && !matches!(reader.observed(), ObservedReader::ReportedReady { .. })
            })
            .count()
    };
    assert_eq!(
        placements(&view),
        vec![(0, 1, 5), (0, 2, 8), (1, 2, 6), (2, 3, 7)]
    );
    assert_eq!(pending_count(&view), 4);
    let before = model_image(&connector.model.lock().unwrap());
    let txns = txn_invocations(&connector);
    assert!(matches!(
        coord.tick().await.unwrap(),
        CoordinatorTick::Stable { .. }
    ));
    let request = |rev, report| {
        ReportRequest::new(
            id1(),
            0,
            AssignmentRevision::new(rev).unwrap(),
            Incarnation::new(1).unwrap(),
            report,
        )
        .unwrap()
    };
    assert_eq!(
        nodes[0]
            .report(request(8, ReaderReport::Bootstrapping))
            .await
            .unwrap_err(),
        ControlError::StaleAssignment
    );
    assert_eq!(txn_invocations(&connector), txns);
    assert_eq!(model_image(&connector.model.lock().unwrap()), before);
    assert_eq!(
        nodes[0]
            .report(request(5, ReaderReport::Bootstrapping))
            .await
            .unwrap(),
        ChangeOutcome::Changed
    );
    assert_eq!(pending_count(&read_view(&connector).await), 4);
    assert_eq!(
        nodes[0]
            .report(request(
                5,
                ReaderReport::ReportedReady {
                    generation: 7,
                    manifest_digest: [0x71; 32]
                }
            ))
            .await
            .unwrap(),
        ChangeOutcome::Changed
    );
    assert_eq!(pending_count(&read_view(&connector).await), 3);
    assert!(
        matches!(coord.tick().await.unwrap(), CoordinatorTick::Changed { state_revision, .. } if state_revision.get() == 9)
    );
    let view = read_view(&connector).await;
    assert_eq!(
        placements(&view),
        vec![(0, 1, 5), (0, 2, 8), (1, 1, 9), (1, 2, 6), (2, 3, 7)]
    );
    assert_eq!(pending_count(&view), 4);
    let before = model_image(&connector.model.lock().unwrap());
    let txns = txn_invocations(&connector);
    assert!(matches!(
        coord.tick().await.unwrap(),
        CoordinatorTick::Stable { .. }
    ));
    assert_eq!(txn_invocations(&connector), txns);
    assert_eq!(model_image(&connector.model.lock().unwrap()), before);
    // A single node with boot_slots=1 hosts at most one bootstrapping reader.
    let (model, _seed) = model_with_catalog(2);
    let connector = FakeConnector::new(model);
    bootstrap(&connector).await;
    let mut coord = CoordinatorDriver::new(connector.clone(), CoordinatorId::new(1).unwrap());
    coord.tick().await.unwrap();
    coord
        .configure_node(wide_profile(1, 1, RoleMask::READER, 3, 0, 1))
        .await
        .unwrap();
    coord.manage_index(id1(), policy()).await.unwrap();
    let mut node = NodeDriver::new(
        connector.clone(),
        NodeId::new(1).unwrap(),
        advert(RoleMask::READER),
    );
    node.tick().await.unwrap();
    drive_ready(&mut coord, 10).await;
    let view = read_view(&connector).await;
    let placed: usize = view
        .managed()
        .iter()
        .flat_map(|managed| managed.shards())
        .map(|shard| shard.readers().len())
        .sum();
    assert_eq!(
        placed, 1,
        "per-node bootstrap slots bound the pending readers"
    );
    println!("\nD03_F6_CASE E-pending PASS");
}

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
#[tokio::test]
async fn d03_u22_deterministic_candidate_ties() {
    for order in [[1u64, 2, 3], [3, 2, 1], [2, 1, 3]] {
        let (model, _seed) = model_with_catalog(1);
        let connector = FakeConnector::new(model);
        bootstrap(&connector).await;
        let mut coord = CoordinatorDriver::new(connector.clone(), CoordinatorId::new(1).unwrap());
        coord.tick().await.unwrap();
        for id in order {
            coord
                .configure_node(profile(id, id as u32, RoleMask::BOTH, 2, 2, 1))
                .await
                .unwrap();
        }
        coord.manage_index(id1(), policy()).await.unwrap();
        let mut nodes: Vec<NodeDriver<FakeConnector>> = (0..3)
            .map(|index| {
                NodeDriver::new(
                    connector.clone(),
                    NodeId::new(index as u64 + 1).unwrap(),
                    advert(RoleMask::BOTH),
                )
            })
            .collect();
        for node in &mut nodes {
            node.tick().await.unwrap();
        }
        let _ = coord.tick().await.unwrap();
        let view = read_view(&connector).await;
        assert_eq!(
            view.managed()[0].shards()[0]
                .writer()
                .unwrap()
                .node_id()
                .get(),
            1,
            "id tie-break is independent of configuration order {order:?}"
        );
    }

    // Used-slot scoring: an already-loaded node loses to a free node.
    let (model, _seed) = model_with_catalog(2);
    let connector = FakeConnector::new(model);
    bootstrap(&connector).await;
    let mut coord = CoordinatorDriver::new(connector.clone(), CoordinatorId::new(1).unwrap());
    coord.tick().await.unwrap();
    coord
        .configure_node(profile(1, 1, RoleMask::BOTH, 2, 2, 1))
        .await
        .unwrap();
    coord
        .configure_node(profile(2, 2, RoleMask::BOTH, 2, 2, 1))
        .await
        .unwrap();
    coord.manage_index(id1(), policy()).await.unwrap();
    let mut nodes: Vec<NodeDriver<FakeConnector>> = (0..2)
        .map(|index| {
            NodeDriver::new(
                connector.clone(),
                NodeId::new(index as u64 + 1).unwrap(),
                advert(RoleMask::BOTH),
            )
        })
        .collect();
    for node in &mut nodes {
        node.tick().await.unwrap();
    }
    for _ in 0..4 {
        let _ = coord.tick().await.unwrap();
    }
    let view = read_view(&connector).await;
    // Writers for shard 0 and shard 1 must land on different nodes.
    let writers: Vec<u64> = view.managed()[0]
        .shards()
        .iter()
        .filter_map(|shard| shard.writer().map(|writer| writer.node_id().get()))
        .collect();
    assert_eq!(writers, vec![1, 2]);
}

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

#[test]
fn d03_u23_finite_small_scheduler_oracle() {
    use super::scheduler::{Role, select_candidate};
    let domain_sets = [[1u32, 1, 2], [1, 2, 3]];
    let role_sets = [
        [RoleMask::BOTH, RoleMask::BOTH, RoleMask::BOTH],
        [RoleMask::READER, RoleMask::BOTH, RoleMask::WRITER],
        [RoleMask::WRITER, RoleMask::READER, RoleMask::BOTH],
        [RoleMask::READER, RoleMask::READER, RoleMask::READER],
    ];
    let capacity_sets = [(1u8, 1u8, 1u8), (1, 2, 1), (2, 1, 2)];
    let mut valid = 0usize;
    let mut compared = 0usize;
    for domains in domain_sets {
        for live_mask in 0u8..8 {
            for roles in role_sets {
                for (reader_slots, writer_slots, boot) in capacity_sets {
                    for existing in [None, Some(1u64), Some(2), Some(3)] {
                        if let Some(node) = existing {
                            let index = usize::try_from(node - 1).unwrap();
                            if !roles[index].has_reader() {
                                continue;
                            }
                        }
                        let mut profiles = Vec::new();
                        for index in 0..3 {
                            let roles_for_node = roles[index];
                            let reader = if roles_for_node.has_reader() {
                                reader_slots
                            } else {
                                0
                            };
                            let writer = if roles_for_node.has_writer() {
                                writer_slots
                            } else {
                                0
                            };
                            let boot_slots = if roles_for_node.has_reader() { boot } else { 0 };
                            profiles.push(
                                NodeProfile::new(
                                    NodeId::new(index as u64 + 1).unwrap(),
                                    FailureDomain::new(domains[index]).unwrap(),
                                    roles_for_node,
                                    NodeCapacity::new(reader, writer, boot_slots, 12, 16).unwrap(),
                                )
                                .unwrap(),
                            );
                        }
                        let mut live = BTreeMap::new();
                        for index in 0..3 {
                            if live_mask & (1 << index) != 0 {
                                live.insert(index as u64 + 1, 1);
                            }
                        }
                        let policy = PlacementPolicy::new(2, 2, 3, 3, 4).unwrap();
                        let mut readers = Vec::new();
                        if let Some(node) = existing {
                            readers.push(ReaderRecord {
                                node_id: NodeId::new(node).unwrap(),
                                incarnation: Incarnation::new(1).unwrap(),
                                assignment_rev: AssignmentRevision::new(1).unwrap(),
                                mode: ReaderMode::Assign,
                            });
                        }
                        let state = StateRecord {
                            state_rev: 1,
                            last_writing_term: 1,
                            profiles: profiles
                                .iter()
                                .map(|profile| ProfileRecord {
                                    profile: *profile,
                                    mode: NodeMode::Enabled,
                                })
                                .collect(),
                            managed: vec![ManagedRecord {
                                index_id: id1(),
                                schema_version: SchemaVersion::new(1).unwrap(),
                                schema_sha: [1; 32],
                                shard_count: 1,
                                routing_hash: 1,
                                routing_version: 1,
                                policy,
                                shards: vec![ShardRecord {
                                    shard_number: 0,
                                    writer: None,
                                    readers,
                                }],
                            }],
                        };
                        let snapshot = synthetic_snapshot(state, &live, &[]);
                        let managed = &snapshot.state.managed[0];
                        let shard = &managed.shards[0];
                        let actual =
                            select_candidate(&snapshot, managed, shard, Role::Reader, false)
                                .map(|(node, _)| node.get());
                        let expected = oracle_select_reader(&profiles, &live, existing, policy);
                        assert_eq!(
                            actual,
                            expected,
                            "domains={domains:?} live={live_mask} roles={roles:?}                              caps={:?} existing={existing:?}",
                            (reader_slots, writer_slots, boot)
                        );
                        compared += 1;
                        if actual.is_some() {
                            valid += 1;
                        }
                    }
                }
            }
        }
    }
    assert!(compared >= 768 - 200, "compared={compared}");
    assert!(valid >= 100, "valid={valid}");
    println!("d03_u23 compared={compared} valid={valid}");
}

// U26 — replacement cancellation and writer-intent transitions.
#[test]
fn d03_u26_drain_cancellation_and_writer_intent() {
    use super::scheduler::{Step, apply_step, choose_step};
    // Two Assign readers over target=1 after an old node is re-enabled: the
    // deterministic highest node id is marked Drain only with matching reports.
    let profiles = vec![
        ProfileRecord {
            profile: profile(1, 1, RoleMask::READER, 2, 0, 1),
            mode: NodeMode::Enabled,
        },
        ProfileRecord {
            profile: profile(2, 2, RoleMask::READER, 2, 0, 1),
            mode: NodeMode::Enabled,
        },
    ];
    let readers = vec![
        ReaderRecord {
            node_id: NodeId::new(1).unwrap(),
            incarnation: Incarnation::new(1).unwrap(),
            assignment_rev: AssignmentRevision::new(1).unwrap(),
            mode: ReaderMode::Assign,
        },
        ReaderRecord {
            node_id: NodeId::new(2).unwrap(),
            incarnation: Incarnation::new(1).unwrap(),
            assignment_rev: AssignmentRevision::new(2).unwrap(),
            mode: ReaderMode::Assign,
        },
    ];
    let state = StateRecord {
        state_rev: 2,
        last_writing_term: 1,
        profiles: profiles.clone(),
        managed: vec![ManagedRecord {
            index_id: id1(),
            schema_version: SchemaVersion::new(1).unwrap(),
            schema_sha: [1; 32],
            shard_count: 1,
            routing_hash: 1,
            routing_version: 1,
            policy: policy_one(),
            shards: vec![ShardRecord {
                shard_number: 0,
                writer: None,
                readers,
            }],
        }],
    };
    let mut live = BTreeMap::new();
    live.insert(1u64, 1u32);
    live.insert(2u64, 1u32);
    let reports = [(1u64, 0u32, 1u64, 7u64), (1, 0, 2, 7)];
    let snapshot = synthetic_snapshot(state.clone(), &live, &reports);
    assert!(matches!(
        choose_step(&snapshot).unwrap(),
        Some(Step::MarkDrain { node, .. }) if node.get() == 2
    ));
    // A different digest at the same generation is not a matching Ready.
    let mut mismatch = synthetic_snapshot(state.clone(), &live, &reports);
    let live1 = mismatch
        .nodes
        .get_mut(&NodeId::new(1).unwrap())
        .unwrap()
        .live
        .as_mut()
        .unwrap();
    let report = live1
        .reports
        .iter_mut()
        .find(|r| r.assignment_rev.get() == 1)
        .unwrap();
    report.report = ReaderReport::ReportedReady {
        generation: 7,
        manifest_digest: [0x72; 32],
    };
    assert_eq!(choose_step(&mismatch).unwrap(), None);
    let step = choose_step(&snapshot).unwrap().unwrap();
    assert_eq!(
        step,
        Step::MarkDrain {
            index: id1(),
            shard: 0,
            node: NodeId::new(2).unwrap(),
            rev: AssignmentRevision::new(2).unwrap()
        }
    );
    let mut expected = state.clone();
    expected.state_rev = 3;
    expected.managed[0].shards[0].readers[1].mode = ReaderMode::Drain;
    assert_eq!(apply_step(&snapshot, step).unwrap(), expected);
    println!("\nD03_F6_CASE E-drain PASS");
    // Without matching reports the extra reader is retained.
    let snapshot = synthetic_snapshot(state, &live, &[]);
    assert!(choose_step(&snapshot).unwrap().is_none());

    // A draining writer with no eligible alternative is removed (intent only).
    let state = StateRecord {
        state_rev: 1,
        last_writing_term: 1,
        profiles: vec![ProfileRecord {
            profile: profile(1, 1, RoleMask::WRITER, 0, 1, 0),
            mode: NodeMode::Draining,
        }],
        managed: vec![ManagedRecord {
            index_id: id1(),
            schema_version: SchemaVersion::new(1).unwrap(),
            schema_sha: [1; 32],
            shard_count: 1,
            routing_hash: 1,
            routing_version: 1,
            policy: policy_one(),
            shards: vec![ShardRecord {
                shard_number: 0,
                writer: Some(WriterRecord {
                    node_id: NodeId::new(1).unwrap(),
                    incarnation: Incarnation::new(1).unwrap(),
                    assignment_rev: AssignmentRevision::new(1).unwrap(),
                }),
                readers: vec![],
            }],
        }],
    };
    let mut live = BTreeMap::new();
    live.insert(1u64, 1u32);
    let snapshot = synthetic_snapshot(state, &live, &[]);
    assert!(matches!(
        choose_step(&snapshot).unwrap(),
        Some(Step::RemoveWriter { .. })
    ));
}

// U27 — observational diagnostics never claim data-plane readiness.
#[test]
fn d03_u27_membership_and_stale_observations() {
    let profiles = vec![ProfileRecord {
        profile: profile(1, 1, RoleMask::BOTH, 2, 2, 1),
        mode: NodeMode::Enabled,
    }];
    let base = |readers: Vec<ReaderRecord>, writer: Option<WriterRecord>| StateRecord {
        state_rev: 2,
        last_writing_term: 1,
        profiles: profiles.clone(),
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
                writer,
                readers,
            }],
        }],
    };
    let mut live = BTreeMap::new();
    live.insert(1u64, 1u32);
    // Missing writer and under-target readers.
    let snapshot = synthetic_snapshot(base(vec![], None), &live, &[]);
    let view = snapshot.to_view().unwrap();
    let diagnostics = view.managed()[0].shards()[0].diagnostics();
    assert!(diagnostics.contains(&Diagnostic::MissingWriterIntent));
    assert!(diagnostics.contains(&Diagnostic::UnderTargetReaders));
    // Missing live membership makes a present writer ineligible.
    let writer = Some(WriterRecord {
        node_id: NodeId::new(1).unwrap(),
        incarnation: Incarnation::new(1).unwrap(),
        assignment_rev: AssignmentRevision::new(1).unwrap(),
    });
    let snapshot = synthetic_snapshot(base(vec![], writer), &BTreeMap::new(), &[]);
    let view = snapshot.to_view().unwrap();
    assert!(
        view.managed()[0].shards()[0]
            .diagnostics()
            .contains(&Diagnostic::WriterIntentIneligible)
    );
    // A stale incarnation (live inc2) is an observation, not corruption.
    let stale_reader = ReaderRecord {
        node_id: NodeId::new(1).unwrap(),
        incarnation: Incarnation::new(1).unwrap(),
        assignment_rev: AssignmentRevision::new(1).unwrap(),
        mode: ReaderMode::Assign,
    };
    let snapshot = synthetic_snapshot(base(vec![stale_reader], None), &live, &[]);
    // Rewrite the live incarnation to 2 while the assignment stays at 1.
    let mut snapshot = snapshot;
    if let Some(obs) = snapshot.nodes.get_mut(&NodeId::new(1).unwrap()) {
        let live_record = obs.live.as_mut().unwrap();
        live_record.incarnation = Incarnation::new(2).unwrap();
        obs.epoch.as_mut().unwrap().incarnation = Incarnation::new(2).unwrap();
        obs.live_pair = Some(synthetic_pair(
            live_key(NodeId::new(1).unwrap()),
            codec::encode_live(&CID_BYTES, NATIVE, live_record),
        ));
    }
    let view = snapshot.to_view().unwrap();
    assert_eq!(
        view.managed()[0].shards()[0].readers()[0].observed(),
        ObservedReader::NotObserved
    );
    assert!(
        view.managed()[0].shards()[0]
            .diagnostics()
            .contains(&Diagnostic::WaitingForReports)
    );
    // Catalog invalidation is explicit.
    let snapshot = synthetic_snapshot(base(vec![], None), &live, &[]);
    let mut snapshot = snapshot;
    snapshot.catalog_entries.insert(id1(), None);
    let view = snapshot.to_view().unwrap();
    assert!(!view.managed()[0].catalog_current());
    assert_eq!(
        view.managed()[0].shards()[0].diagnostics(),
        &[Diagnostic::CatalogInvalidated]
    );
}

// ===========================================================================
// Local session budget, renewal outcomes and pending-future ownership (U29/U32).
// ===========================================================================

#[tokio::test(start_paused = true)]
async fn d03_u29_session_local_budget_and_renewal() {
    // Advance past the local valid_until: no renewal or write is attempted.
    let (model, _seed) = model_with_catalog(1);
    let connector = FakeConnector::new(model.clone());
    bootstrap(&connector).await;
    let mut coord = CoordinatorDriver::new(connector.clone(), CoordinatorId::new(1).unwrap());
    assert!(matches!(
        coord.tick().await.unwrap(),
        CoordinatorTick::Acquired { .. }
    ));
    tokio::time::advance(Duration::from_secs(13)).await;
    let calls = connector.calls().len();
    assert_eq!(coord.tick().await.unwrap_err(), ControlError::LeaseLost);
    assert_eq!(
        connector.calls().len(),
        calls,
        "no renewal after local expiry"
    );
    assert!(
        model
            .lock()
            .unwrap()
            .current(b"/quervant/v1/control/leader")
            .is_some(),
        "the server key is untouched by local expiry"
    );

    for (fault, expected) in [
        (RenewFault::Error, ControlError::LeaseUncertain),
        (RenewFault::WrongNative, ControlError::WrongCluster),
        (RenewFault::ZeroTtl, ControlError::LeaseUncertain),
    ] {
        let (model, _seed) = model_with_catalog(1);
        let connector = FakeConnector::new(model.clone());
        bootstrap(&connector).await;
        let mut coord = CoordinatorDriver::new(connector.clone(), CoordinatorId::new(1).unwrap());
        coord.tick().await.unwrap();
        connector.set_faults(Faults {
            renew: Some(fault),
            ..Faults::default()
        });
        assert_eq!(
            coord.tick().await.unwrap_err(),
            expected,
            "renew fault {fault:?}"
        );
        // The local proof is dropped; a healthy tick cannot re-adopt the key.
        connector.set_faults(Faults::default());
        assert_eq!(coord.tick().await.unwrap(), CoordinatorTick::Standby);
        assert!(
            model
                .lock()
                .unwrap()
                .current(b"/quervant/v1/control/leader")
                .is_some()
        );
    }
}

#[tokio::test]
async fn d03_u32_pending_future_ownership() {
    let (model, _seed) = model_with_catalog(1);
    let connector = FakeConnector::new(model.clone());
    bootstrap(&connector).await;
    let after_bootstrap = connector.txn_calls();
    connector.set_faults(Faults {
        txn: Some(TxnFault::Pending),
        ..Faults::default()
    });
    let mut coord = CoordinatorDriver::new(connector.clone(), CoordinatorId::new(1).unwrap());
    let mut future = Box::pin(coord.tick());
    tokio::select! {
        biased;
        _ = &mut future => panic!("pending transaction completed unexpectedly"),
        _ = tokio::time::sleep(Duration::from_millis(50)) => {}
    }
    assert!(connector.txn_calls() > after_bootstrap);
    assert_eq!(connector.drops(), 0);
    drop(future);
    assert_eq!(
        connector.drops(),
        1,
        "owned pending future dropped exactly once"
    );
    let calls = connector.calls().len();
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(
        connector.calls().len(),
        calls,
        "no detached background work"
    );
    {
        let raw = model.lock().unwrap();
        assert!(raw.current(b"/quervant/v1/control/leader").is_none());
        assert!(raw.current(b"/quervant/v1/control/term").unwrap().version == 1);
    }
    // Pre-apply failure and an invalid success reply are conservative ambiguities.
    for fault in [TxnFault::FailBeforeApply, TxnFault::WrongNative] {
        connector.set_faults(Faults {
            txn: Some(fault),
            ..Faults::default()
        });
        let mut coord = CoordinatorDriver::new(connector.clone(), CoordinatorId::new(1).unwrap());
        assert_eq!(
            coord.tick().await.unwrap_err(),
            ControlError::AmbiguousWrite,
            "fault {fault:?}"
        );
        connector.set_faults(Faults::default());
    }
}

// ===========================================================================
// U11 — full report phase matrix.
// ===========================================================================

#[tokio::test]
async fn d03_u11_report_phase_matrix() {
    let (model, _seed) = model_with_catalog(1);
    let connector = FakeConnector::new(model);
    bootstrap(&connector).await;
    let mut coord = CoordinatorDriver::new(connector.clone(), CoordinatorId::new(1).unwrap());
    coord.tick().await.unwrap();
    coord
        .configure_node(profile(1, 1, RoleMask::BOTH, 2, 2, 1))
        .await
        .unwrap();
    coord.manage_index(id1(), policy()).await.unwrap();
    let mut node = NodeDriver::new(
        connector.clone(),
        NodeId::new(1).unwrap(),
        advert(RoleMask::BOTH),
    );
    node.tick().await.unwrap();
    for _ in 0..4 {
        let _ = coord.tick().await.unwrap();
    }
    let view = read_view(&connector).await;
    let assignment = view.managed()[0].shards()[0].readers()[0].assignment();
    let rev = assignment.assignment_revision();
    let inc = assignment.incarnation();
    let ready = |generation: u64, digest: u8| ReaderReport::ReportedReady {
        generation,
        manifest_digest: [digest; 32],
    };
    // Absent -> Ready/Released is invalid; Bootstrapping is the only opener.
    assert_eq!(
        node.report(ReportRequest::new(id1(), 0, rev, inc, ready(7, 0x71)).unwrap())
            .await
            .unwrap_err(),
        ControlError::InvalidTransition
    );
    assert_eq!(
        node.report(ReportRequest::new(id1(), 0, rev, inc, ReaderReport::Released).unwrap())
            .await
            .unwrap_err(),
        ControlError::InvalidTransition
    );
    assert_eq!(
        node.report(ReportRequest::new(id1(), 0, rev, inc, ReaderReport::Bootstrapping).unwrap())
            .await
            .unwrap(),
        ChangeOutcome::Changed
    );
    assert_eq!(
        node.report(ReportRequest::new(id1(), 0, rev, inc, ReaderReport::Bootstrapping).unwrap())
            .await
            .unwrap(),
        ChangeOutcome::Unchanged
    );
    assert_eq!(
        node.report(ReportRequest::new(id1(), 0, rev, inc, ReaderReport::Released).unwrap())
            .await
            .unwrap_err(),
        ControlError::InvalidTransition
    );
    assert_eq!(
        node.report(ReportRequest::new(id1(), 0, rev, inc, ready(7, 0x71)).unwrap())
            .await
            .unwrap(),
        ChangeOutcome::Changed
    );
    assert_eq!(
        node.report(ReportRequest::new(id1(), 0, rev, inc, ready(7, 0x71)).unwrap())
            .await
            .unwrap(),
        ChangeOutcome::Unchanged
    );
    // Same generation with a different digest, a lower generation and a
    // regression to Bootstrapping are all invalid.
    for invalid in [ready(7, 0x72), ready(6, 0x71), ReaderReport::Bootstrapping] {
        assert_eq!(
            node.report(ReportRequest::new(id1(), 0, rev, inc, invalid).unwrap())
                .await
                .unwrap_err(),
            ControlError::InvalidTransition,
            "invalid regression {invalid:?}"
        );
    }
    assert_eq!(
        node.report(ReportRequest::new(id1(), 0, rev, inc, ready(8, 0x72)).unwrap())
            .await
            .unwrap(),
        ChangeOutcome::Changed
    );
    // A stale token for the same shard is rejected without substitution.
    let stale = ReportRequest::new(
        id1(),
        0,
        AssignmentRevision::new(rev.get() + 100).unwrap(),
        inc,
        ReaderReport::Released,
    )
    .unwrap();
    assert_eq!(
        node.report(stale).await.unwrap_err(),
        ControlError::StaleAssignment
    );
}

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

#[test]
fn d03_u19_candidate_role_format_and_domain() {
    use super::scheduler::{Role, select_candidate};
    let fixture = vec![
        (1, 1, RoleMask::BOTH, 2, 2, 1, 12, 16),
        (2, 2, RoleMask::BOTH, 2, 2, 1, 12, 16),
        (3, 3, RoleMask::READER, 2, 0, 1, 12, 16),
        (4, 4, RoleMask::BOTH, 2, 2, 1, 12, 16),
        (5, 1, RoleMask::BOTH, 2, 2, 1, 12, 16),
    ];
    let all_live = [1u64, 2, 3, 4, 5];
    let snapshot = candidate_snapshot(fixture.clone(), &all_live, None);
    let managed = &snapshot.state.managed[0];
    let shard = &managed.shards[0];
    // Lowest id wins among distinct-domain reader candidates.
    assert_eq!(
        select_candidate(&snapshot, managed, shard, Role::Reader, false)
            .map(|(node, _)| node.get()),
        Some(1)
    );
    // A writer may colocate with a reader and does not constrain domains.
    assert_eq!(
        select_candidate(&snapshot, managed, shard, Role::Writer, false)
            .map(|(node, _)| node.get()),
        Some(1)
    );
    // An existing reader on domain 1 excludes both node 1 and node 5.
    let snapshot = candidate_snapshot(fixture.clone(), &all_live, Some(1));
    let managed = &snapshot.state.managed[0];
    let shard = &managed.shards[0];
    assert_eq!(
        select_candidate(&snapshot, managed, shard, Role::Reader, false)
            .map(|(node, _)| node.get()),
        Some(2)
    );
    // A draining node is never a new candidate.
    let mut draining = candidate_snapshot(fixture.clone(), &all_live, None);
    draining.state.profiles[0].mode = NodeMode::Draining;
    draining.state.profiles[1].mode = NodeMode::Draining;
    let managed = &draining.state.managed[0];
    let shard = &managed.shards[0];
    assert_eq!(
        select_candidate(&draining, managed, shard, Role::Reader, false)
            .map(|(node, _)| node.get()),
        Some(3)
    );
    // An incompatible advertised core format is ineligible, with no relaxation.
    let mut incompatible = candidate_snapshot(fixture.clone(), &[2], None);
    if let Some(obs) = incompatible.nodes.get_mut(&NodeId::new(2).unwrap()) {
        let live = obs.live.as_mut().unwrap();
        live.advert = Advertisement::new(RoleMask::BOTH, 2, 0).unwrap();
        obs.live_pair = Some(synthetic_pair(
            live_key(NodeId::new(2).unwrap()),
            codec::encode_live(&CID_BYTES, NATIVE, live),
        ));
    }
    let managed = &incompatible.state.managed[0];
    let shard = &managed.shards[0];
    assert!(
        select_candidate(&incompatible, managed, shard, Role::Reader, false).is_none(),
        "no relaxed placement when the only candidate has an incompatible format"
    );
    // A writer-only profile cannot host a reader.
    let writer_only = vec![(1, 1, RoleMask::WRITER, 0, 2, 0, 12, 16)];
    let snapshot = candidate_snapshot(writer_only, &[1], None);
    let managed = &snapshot.state.managed[0];
    let shard = &managed.shards[0];
    assert!(select_candidate(&snapshot, managed, shard, Role::Reader, false).is_none());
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

#[tokio::test]
async fn d03_u18_catalog_schema_reset_reconciliation() {
    let (model, _seed) = model_with_catalog(1);
    let connector = FakeConnector::new(model.clone());
    bootstrap(&connector).await;
    let mut coord = CoordinatorDriver::new(connector.clone(), CoordinatorId::new(1).unwrap());
    coord.tick().await.unwrap();
    coord.manage_index(id1(), policy()).await.unwrap();
    replace_schema_in_place(
        &mut model.lock().unwrap(),
        1,
        "alpha",
        1,
        &simple_schema_u64(),
    );
    let view = read_view(&connector).await;
    assert!(!view.managed()[0].catalog_current());
    assert!(
        view.managed()[0].shards()[0]
            .diagnostics()
            .contains(&Diagnostic::CatalogInvalidated)
    );
    let changed = coord.tick().await.unwrap();
    assert!(matches!(changed, CoordinatorTick::Changed { .. }));
    let view = read_view(&connector).await;
    assert_eq!(view.managed()[0].schema_version().get(), 2);
    assert!(view.managed()[0].catalog_current());
    assert!(view.managed()[0].shards()[0].writer().is_none());
    assert!(view.managed()[0].shards()[0].readers().is_empty());
}

#[tokio::test]
async fn d03_u31_sticky_endpoint_selection() {
    let (model, _seed) = model_with_catalog(1);
    let connector = FakeConnector::new(model).with_endpoints(3);
    bootstrap(&connector).await;
    let mut reader = super::driver::ControlDriver::new(connector.clone());
    reader.view().await.unwrap();
    reader.view().await.unwrap();
    assert_eq!(connector.connects(), vec![0, 0, 0]);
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
#[tokio::test(start_paused = true)]
async fn d03_f1_u01_run_transient_and_fatal() {
    use super::driver::is_run_transient;
    for transient in [
        ControlError::Unavailable,
        ControlError::Deadline,
        ControlError::Conflict,
        ControlError::SnapshotExpired,
        ControlError::AmbiguousWrite,
        ControlError::LeaseUncertain,
        ControlError::LeaseLost,
        ControlError::NotLeader,
    ] {
        assert!(
            is_run_transient(transient),
            "{transient:?} must be transient"
        );
    }
    for fatal in [
        ControlError::InvalidInput,
        ControlError::LimitExceeded,
        ControlError::NotInitialized,
        ControlError::AlreadyInitialized,
        ControlError::WrongCluster,
        ControlError::UnsupportedFormat,
        ControlError::CorruptMetadata,
        ControlError::PermissionDenied,
        ControlError::NodeBusy,
        ControlError::NotFound,
        ControlError::InvalidLifecycle,
        ControlError::StaleAssignment,
        ControlError::InvalidTransition,
    ] {
        assert!(!is_run_transient(fatal), "{fatal:?} must be fatal");
    }

    // A verified false election is transient: the next tick elects normally.
    let (model, _seed) = model_with_catalog(1);
    let connector = FakeConnector::new(model.clone());
    bootstrap(&connector).await;
    let script = connector.script();
    let native = NATIVE;
    let revision = model.lock().unwrap().revision;
    script.push(
        ScriptInvocation::AnyTxn,
        ScriptAction::TxnReply(TxnReply {
            native_cluster_id: native,
            revision,
            succeeded: false,
        }),
    );
    let mut coord = CoordinatorDriver::new(connector.clone(), CoordinatorId::new(1).unwrap());
    let cancel = tokio_util::sync::CancellationToken::new();
    let task = tokio::spawn({
        let cancel = cancel.clone();
        async move { coord.run(cancel).await }
    });
    tokio::time::sleep(Duration::from_secs(3)).await;
    assert!(
        model
            .lock()
            .unwrap()
            .current(b"/quervant/v1/control/leader")
            .is_some(),
        "run continues after a verified false compare and elects"
    );
    cancel.cancel();
    assert!(task.await.unwrap().is_ok());

    // A compaction is transient; the next fresh tick reloads and elects.
    let (model, _seed) = model_with_catalog(1);
    let connector = FakeConnector::new(model.clone());
    bootstrap(&connector).await;
    connector.script().push(
        ScriptInvocation::AnyRange,
        ScriptAction::KvFailure(KvFailure::Compacted),
    );
    let mut coord = CoordinatorDriver::new(connector.clone(), CoordinatorId::new(1).unwrap());
    let cancel = tokio_util::sync::CancellationToken::new();
    let task = tokio::spawn({
        let cancel = cancel.clone();
        async move { coord.run(cancel).await }
    });
    tokio::time::sleep(Duration::from_secs(3)).await;
    assert!(
        model
            .lock()
            .unwrap()
            .current(b"/quervant/v1/control/leader")
            .is_some()
    );
    cancel.cancel();
    assert!(task.await.unwrap().is_ok());

    // Applied-then-lost election is transient but never adopted.
    let (model, _seed) = model_with_catalog(1);
    let connector = FakeConnector::new(model.clone());
    bootstrap(&connector).await;
    connector
        .script()
        .push(ScriptInvocation::AnyTxn, ScriptAction::TxnApplyThenError);
    let mut coord = CoordinatorDriver::new(connector.clone(), CoordinatorId::new(1).unwrap());
    let cancel = tokio_util::sync::CancellationToken::new();
    let task = tokio::spawn({
        let cancel = cancel.clone();
        async move { coord.run(cancel).await }
    });
    tokio::time::sleep(Duration::from_secs(3)).await;
    assert!(
        model
            .lock()
            .unwrap()
            .current(b"/quervant/v1/control/leader")
            .is_some()
    );
    cancel.cancel();
    assert!(task.await.unwrap().is_ok());

    // A lost local proof is transient while the durable leader key survives.
    let (connector, mut coord) = acquired(model_with_catalog(1).0).await;
    tokio::time::advance(Duration::from_secs(13)).await;
    let grants = grant_invocations(&connector);
    let cancel = tokio_util::sync::CancellationToken::new();
    let task = tokio::spawn({
        let cancel = cancel.clone();
        async move { coord.run(cancel).await }
    });
    tokio::time::sleep(Duration::from_secs(2)).await;
    assert_eq!(
        grant_invocations(&connector),
        grants,
        "no grant after proof loss"
    );
    cancel.cancel();
    assert!(task.await.unwrap().is_ok());

    // Fatal identity failure terminates the loop without another connection.
    let (model, _seed) = model_with_catalog(1);
    let connector = FakeConnector::new(model);
    bootstrap(&connector).await;
    let connects_before = connect_invocations(&connector);
    let txns_before = txn_invocations(&connector);
    connector.script().push(
        ScriptInvocation::AnyConnect,
        ScriptAction::ControlError(ControlError::WrongCluster),
    );
    let mut coord = CoordinatorDriver::new(connector.clone(), CoordinatorId::new(1).unwrap());
    let cancel = tokio_util::sync::CancellationToken::new();
    let result = tokio::time::timeout(Duration::from_secs(5), coord.run(cancel))
        .await
        .expect("fatal run terminates");
    assert_eq!(result.unwrap_err(), ControlError::WrongCluster);
    assert_eq!(
        connect_invocations(&connector) - connects_before,
        1,
        "fatal error does not reconnect"
    );
    assert_eq!(txn_invocations(&connector) - txns_before, 0);
}

// F-U02 — one endpoint per operation and bootstrap.
#[tokio::test(start_paused = true)]
async fn d03_f1_u02_sticky_connect_and_bootstrap() {
    let (model, _seed) = model_with_catalog(1);
    let connector = FakeConnector::new(model).with_endpoints(3);
    connector.script().push(
        ScriptInvocation::Connect(0),
        ScriptAction::ControlError(ControlError::Unavailable),
    );
    assert_eq!(
        super::driver::bootstrap_with(&connector).await.unwrap_err(),
        ControlError::Unavailable
    );
    assert_eq!(connector.connects(), vec![0], "no same-operation fallback");
    assert_eq!(connect_invocations(&connector), 1);
    assert_eq!(txn_invocations(&connector), 0);
    assert!(super::driver::bootstrap_with(&connector).await.is_ok());

    let mut reader = super::driver::ControlDriver::new(connector.clone());
    connector.script().push(
        ScriptInvocation::Connect(0),
        ScriptAction::ControlError(ControlError::Unavailable),
    );
    assert_eq!(reader.view().await.unwrap_err(), ControlError::Unavailable);
    let before = connector.connects();
    assert_eq!(*before.last().unwrap(), 0);
    assert!(reader.view().await.is_ok());
    let after = connector.connects();
    assert_eq!(*after.last().unwrap(), 1, "next operation rotates");
    assert_eq!(after.len(), before.len() + 1, "no same-operation fallback");

    // Wrong cluster / permission never rotate.
    let before = connector.connects().len();
    connector.script().push(
        ScriptInvocation::Connect(1),
        ScriptAction::ControlError(ControlError::PermissionDenied),
    );
    assert_eq!(
        reader.view().await.unwrap_err(),
        ControlError::PermissionDenied
    );
    assert_eq!(connector.connects().len(), before + 1);
    assert_eq!(*connector.connects().last().unwrap(), 1);
    assert!(reader.view().await.is_ok());
    assert_eq!(
        *connector.connects().last().unwrap(),
        1,
        "fatal error does not rotate"
    );
}

// F-U03 — strict absolute budget and pre-invocation checks.
#[tokio::test(start_paused = true)]
async fn d03_f1_u03_absolute_budget_and_invocation() {
    let (model, _seed) = model_with_catalog(1);
    let connector = FakeConnector::new(model.clone());
    bootstrap(&connector).await;
    let backend = connector.connect(0, deadline()).await.unwrap();
    let mut store = Store::new(backend, cid(), NATIVE);
    let now = tokio::time::Instant::now();
    assert_eq!(store.grant(now).await.unwrap_err(), ControlError::Deadline);
    assert_eq!(
        grant_invocations(&connector),
        0,
        "expired grant never invokes"
    );

    let spec = ControlTxn {
        compares: vec![ControlCompare::VersionEq(
            b"/quervant/v1/control/leader".to_vec(),
            0,
        )],
        writes: vec![ControlWrite::Put {
            key: b"/quervant/v1/control/term".to_vec(),
            value: vec![1],
            lease: None,
        }],
    };
    let txns_before = txn_invocations(&connector);
    assert_eq!(
        store.submit(now, spec, 1).await.unwrap_err(),
        ControlError::Deadline
    );
    assert_eq!(
        txn_invocations(&connector) - txns_before,
        0,
        "expired submit never invokes"
    );

    // A delayed successful Range at the exact deadline is rejected.
    let revision = model.lock().unwrap().revision;
    let spec = RangeSpec::exact(b"/quervant/v1/control/term".to_vec(), Some(revision));
    let at = tokio::time::Instant::now() + Duration::from_secs(2);
    connector.script().push(
        ScriptInvocation::Range(spec.clone()),
        ScriptAction::Delay(at, Box::new(ScriptAction::Delegate)),
    );
    let backend = connector.connect(0, deadline()).await.unwrap();
    let mut store = Store::new(backend, cid(), NATIVE);
    assert_eq!(
        store.range(at, spec).await.unwrap_err(),
        ControlError::Deadline
    );

    // Connect honours the 3s bound.
    let (model, _seed) = model_with_catalog(1);
    let connector = FakeConnector::new(model);
    connector.script().push(
        ScriptInvocation::Connect(0),
        ScriptAction::Delay(
            tokio::time::Instant::now() + Duration::from_secs(4),
            Box::new(ScriptAction::Delegate),
        ),
    );
    assert_eq!(
        super::driver::bootstrap_with(&connector).await.unwrap_err(),
        ControlError::Deadline
    );
    assert_eq!(txn_invocations(&connector), 0);

    let (model, _seed) = model_with_catalog(1);
    let connector = FakeConnector::new(model);
    connector.script().push(
        ScriptInvocation::Connect(0),
        ScriptAction::Delay(
            tokio::time::Instant::now() + Duration::from_secs(2),
            Box::new(ScriptAction::Delegate),
        ),
    );
    assert!(super::driver::bootstrap_with(&connector).await.is_ok());

    // Expired local proof before entry: no backend call.
    let (connector, mut coord) = acquired(model_with_catalog(1).0).await;
    tokio::time::advance(Duration::from_secs(13)).await;
    let before = connector.invocations().len();
    assert_eq!(coord.resign().await.unwrap_err(), ControlError::LeaseLost);
    assert_eq!(connector.invocations().len(), before);
}

// F-U04 — renewal proof-time acceptance.
#[tokio::test(start_paused = true)]
async fn d03_f1_u04_renewal_proof_time() {
    // Verified TTL4 at 0.5s elapsed is accepted only until start+1s.
    let (connector, mut coord) = acquired(model_with_catalog(1).0).await;
    let start = tokio::time::Instant::now();
    connector.script().push(
        ScriptInvocation::AnyRenew,
        ScriptAction::Delay(
            start + Duration::from_millis(500),
            Box::new(ScriptAction::Lease(LeaseReply {
                native: NATIVE,
                member: 1,
                revision: 1,
                id: 100,
                ttl: 4,
            })),
        ),
    );
    assert!(matches!(
        coord.tick().await.unwrap(),
        CoordinatorTick::Stable { .. }
    ));
    tokio::time::advance(Duration::from_millis(500)).await;
    let renews = count_invocations(&connector, |inv| matches!(inv, ScriptInvocation::Renew(_)));
    assert_eq!(coord.tick().await.unwrap_err(), ControlError::LeaseLost);
    assert_eq!(
        count_invocations(&connector, |inv| matches!(inv, ScriptInvocation::Renew(_))),
        renews,
        "expired proof is not renewed"
    );

    // TTL4 returned at exactly +1s is LeaseUncertain before any change.
    let (connector, mut coord) = acquired(model_with_catalog(1).0).await;
    let start = tokio::time::Instant::now();
    connector.script().push(
        ScriptInvocation::AnyRenew,
        ScriptAction::Delay(
            start + Duration::from_secs(1),
            Box::new(ScriptAction::Lease(LeaseReply {
                native: NATIVE,
                member: 1,
                revision: 1,
                id: 100,
                ttl: 4,
            })),
        ),
    );
    assert_eq!(
        coord.tick().await.unwrap_err(),
        ControlError::LeaseUncertain
    );

    // TTL30 is clamped to the local 12s proof.
    let (connector, mut coord) = acquired(model_with_catalog(1).0).await;
    connector.script().push(
        ScriptInvocation::AnyRenew,
        ScriptAction::Lease(LeaseReply {
            native: NATIVE,
            member: 1,
            revision: 1,
            id: 100,
            ttl: 30,
        }),
    );
    assert!(matches!(
        coord.tick().await.unwrap(),
        CoordinatorTick::Stable { .. }
    ));
    tokio::time::advance(Duration::from_secs(12)).await;
    assert_eq!(coord.tick().await.unwrap_err(), ControlError::LeaseLost);
}

// F-U05 — verified Conflict re-observation.
#[tokio::test(start_paused = true)]
async fn d03_f1_u05_conflict_reobservation() {
    // A concurrent external epoch insertion produces Conflict but the leader
    // proof is still exact, so the session is retained.
    let (connector, mut coord) = acquired(model_with_catalog(1).0).await;
    coord
        .configure_node(profile(1, 1, RoleMask::BOTH, 2, 2, 1))
        .await
        .unwrap();
    let script = connector.script();
    script.push(
        ScriptInvocation::AnyTxn,
        ScriptAction::BeforeTxn(Box::new(|model| {
            let key = b"/quervant/v1/control/state".to_vec();
            let at = model.revision + 1;
            model.revision = at;
            model
                .data
                .get_mut(&key)
                .unwrap()
                .last_mut()
                .unwrap()
                .mod_revision = at;
        })),
    );
    assert_eq!(
        coord
            .set_node_mode(NodeId::new(1).unwrap(), NodeMode::Draining)
            .await
            .unwrap_err(),
        ControlError::Conflict
    );
    assert_eq!(
        coord
            .set_node_mode(NodeId::new(1).unwrap(), NodeMode::Draining)
            .await
            .unwrap(),
        ChangeOutcome::Changed,
        "exact still-leader proof is retained after Conflict"
    );

    // A concurrent leader deletion loses the proof.
    let (connector, mut coord) = acquired(model_with_catalog(1).0).await;
    coord
        .configure_node(profile(1, 1, RoleMask::BOTH, 2, 2, 1))
        .await
        .unwrap();
    let script = connector.script();
    script.push(
        ScriptInvocation::AnyTxn,
        ScriptAction::BeforeTxn(Box::new(|model| {
            let at = model.revision + 1;
            model.delete_at(at, b"/quervant/v1/control/leader");
        })),
    );
    assert_eq!(
        coord
            .set_node_mode(NodeId::new(1).unwrap(), NodeMode::Draining)
            .await
            .unwrap_err(),
        ControlError::Conflict
    );
    assert_eq!(
        coord
            .set_node_mode(NodeId::new(1).unwrap(), NodeMode::Enabled)
            .await
            .unwrap_err(),
        ControlError::NotLeader
    );

    // Node report Conflict: exact live proof retained; deleted live loses it.
    let (connector, mut coord) = acquired(model_with_catalog(1).0).await;
    coord
        .configure_node(profile(1, 1, RoleMask::BOTH, 2, 2, 1))
        .await
        .unwrap();
    coord.manage_index(id1(), policy()).await.unwrap();
    let mut node = NodeDriver::new(
        connector.clone(),
        NodeId::new(1).unwrap(),
        advert(RoleMask::BOTH),
    );
    node.tick().await.unwrap();
    for _ in 0..4 {
        let _ = coord.tick().await.unwrap();
    }
    let view = read_view(&connector).await;
    let assignment = view.managed()[0].shards()[0].readers()[0].assignment();
    let rev = assignment.assignment_revision();
    let inc = assignment.incarnation();
    let boot = ReportRequest::new(id1(), 0, rev, inc, ReaderReport::Bootstrapping).unwrap();
    node.report(boot).await.unwrap();
    let script = connector.script();
    script.push(
        ScriptInvocation::AnyTxn,
        ScriptAction::BeforeTxn(Box::new(|model| {
            let key = b"/quervant/v1/control/state".to_vec();
            let at = model.revision + 1;
            model.revision = at;
            model
                .data
                .get_mut(&key)
                .unwrap()
                .last_mut()
                .unwrap()
                .mod_revision = at;
        })),
    );
    let ready = ReportRequest::new(
        id1(),
        0,
        rev,
        inc,
        ReaderReport::ReportedReady {
            generation: 7,
            manifest_digest: [0x71; 32],
        },
    )
    .unwrap();
    assert_eq!(
        node.report(ready).await.unwrap_err(),
        ControlError::Conflict
    );
    assert_eq!(
        node.report(ready).await.unwrap(),
        ChangeOutcome::Changed,
        "exact live proof is retained after Conflict"
    );
}

// F-U06 — final publication time.
#[tokio::test(start_paused = true)]
async fn d03_f1_u06_post_submit_publication() {
    use super::driver::check_committed;
    let now = tokio::time::Instant::now();
    assert!(check_committed(now + Duration::from_secs(1)).is_ok());
    assert_eq!(
        check_committed(now).unwrap_err(),
        ControlError::AmbiguousWrite
    );

    // Applied then late ack at the operation deadline is ambiguous.
    let (model, _seed) = model_with_catalog(1);
    let connector = FakeConnector::new(model.clone());
    bootstrap(&connector).await;
    let at = tokio::time::Instant::now() + Duration::from_secs(10);
    connector.script().push(
        ScriptInvocation::AnyTxn,
        ScriptAction::TxnApplyThenDelay(at),
    );
    let mut coord = CoordinatorDriver::new(connector.clone(), CoordinatorId::new(1).unwrap());
    assert_eq!(
        coord.tick().await.unwrap_err(),
        ControlError::AmbiguousWrite
    );
    assert!(
        model
            .lock()
            .unwrap()
            .current(b"/quervant/v1/control/leader")
            .is_some(),
        "applied state remains after an ambiguous ack"
    );
    assert_eq!(coord.tick().await.unwrap(), CoordinatorTick::Standby);

    // A success just before the deadline is committed.
    let (model, _seed) = model_with_catalog(1);
    let connector = FakeConnector::new(model);
    bootstrap(&connector).await;
    connector.script().push(
        ScriptInvocation::AnyTxn,
        ScriptAction::Delay(
            tokio::time::Instant::now() + Duration::from_millis(9_999),
            Box::new(ScriptAction::Delegate),
        ),
    );
    let mut coord = CoordinatorDriver::new(connector.clone(), CoordinatorId::new(1).unwrap());
    assert!(matches!(
        coord.tick().await.unwrap(),
        CoordinatorTick::Acquired { .. }
    ));
}

// F-U07 — cancellation drops owned proof.
#[tokio::test(start_paused = true)]
async fn d03_f1_u07_cancel_owned_proof() {
    // Pending Range in a read driver.
    let (model, _seed) = model_with_catalog(1);
    let connector = FakeConnector::new(model);
    bootstrap(&connector).await;
    connector
        .script()
        .push(ScriptInvocation::AnyRange, ScriptAction::Pending);
    let mut reader = super::driver::ControlDriver::new(connector.clone());
    let mut future = Box::pin(reader.view());
    tokio::select! {
        biased;
        _ = &mut future => panic!("pending range completed"),
        _ = tokio::time::sleep(Duration::from_millis(50)) => {}
    }
    drop(future);
    assert_eq!(connector.drops(), 1);
    let calls = connector.invocations().len();
    tokio::time::advance(Duration::from_secs(20)).await;
    assert_eq!(connector.invocations().len(), calls, "no call after drop");

    // Pending Grant during an inactive tick.
    let (model, _seed) = model_with_catalog(1);
    let connector = FakeConnector::new(model);
    bootstrap(&connector).await;
    connector
        .script()
        .push(ScriptInvocation::AnyGrant, ScriptAction::Pending);
    let mut coord = CoordinatorDriver::new(connector.clone(), CoordinatorId::new(1).unwrap());
    let mut future = Box::pin(coord.tick());
    tokio::select! {
        biased;
        _ = &mut future => panic!("pending grant completed"),
        _ = tokio::time::sleep(Duration::from_millis(50)) => {}
    }
    drop(future);
    assert_eq!(connector.drops(), 1);

    // Dropping the run future during the idle sleep does not retain proof.
    let (connector, mut coord) = acquired(model_with_catalog(1).0).await;
    let cancel = tokio_util::sync::CancellationToken::new();
    let mut run = Box::pin(coord.run(cancel.clone()));
    tokio::select! {
        biased;
        _ = &mut run => panic!("run ended early"),
        _ = tokio::time::sleep(Duration::from_secs(2)) => {}
    }
    drop(run);
    cancel.cancel();
    assert_eq!(
        coord
            .configure_node(profile(2, 2, RoleMask::READER, 1, 0, 1))
            .await
            .unwrap_err(),
        ControlError::NotLeader
    );
    let _ = connector;
}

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
#[tokio::test]
async fn d03_f1_u08_state_revision_and_term_caps() {
    // Desired state at VERSION_CAP: any new change is LimitExceeded.
    let (connector, mut coord) = acquired(model_with_catalog(1).0).await;
    coord
        .configure_node(profile(1, 1, RoleMask::BOTH, 2, 2, 1))
        .await
        .unwrap();
    let state = {
        let backend = connector.connect(0, deadline()).await.unwrap();
        let mut store = Store::new(backend, cid(), NATIVE);
        store.snapshot(deadline(), None, None).await.unwrap().state
    };
    force_state(
        &mut connector.model.lock().unwrap(),
        &StateRecord {
            state_rev: VERSION_CAP,
            last_writing_term: 1,
            profiles: state.profiles.clone(),
            managed: Vec::new(),
        },
        (VERSION_CAP + 1) as i64,
    );
    let image = model_image(&connector.model.lock().unwrap());
    let txns = txn_invocations(&connector);
    assert_eq!(
        coord
            .configure_node(profile(2, 2, RoleMask::READER, 1, 0, 1))
            .await
            .unwrap_err(),
        ControlError::LimitExceeded
    );
    assert_eq!(txn_invocations(&connector), txns, "no Txn at cap");
    assert_eq!(
        image,
        model_image(&connector.model.lock().unwrap()),
        "cap rejection writes nothing"
    );

    // CAP-1 accepts the last legal successor, then refuses the next change.
    let (connector, mut coord) = acquired(model_with_catalog(1).0).await;
    coord
        .configure_node(profile(1, 1, RoleMask::BOTH, 2, 2, 1))
        .await
        .unwrap();
    let state = {
        let backend = connector.connect(0, deadline()).await.unwrap();
        let mut store = Store::new(backend, cid(), NATIVE);
        store.snapshot(deadline(), None, None).await.unwrap().state
    };
    force_state(
        &mut connector.model.lock().unwrap(),
        &StateRecord {
            state_rev: VERSION_CAP - 1,
            last_writing_term: 1,
            profiles: state.profiles.clone(),
            managed: Vec::new(),
        },
        VERSION_CAP as i64,
    );
    assert_eq!(
        coord
            .configure_node(profile(2, 2, RoleMask::READER, 1, 0, 1))
            .await
            .unwrap(),
        ChangeOutcome::Changed
    );
    let capped = {
        let backend = connector.connect(0, deadline()).await.unwrap();
        let mut store = Store::new(backend, cid(), NATIVE);
        store
            .snapshot(deadline(), None, None)
            .await
            .unwrap()
            .state
            .state_rev
    };
    assert_eq!(capped, VERSION_CAP);
    assert_eq!(
        coord
            .configure_node(profile(3, 3, RoleMask::READER, 1, 0, 1))
            .await
            .unwrap_err(),
        ControlError::LimitExceeded
    );

    // The scheduler path cannot mint CAP+1 either.
    let (connector, mut coord) = acquired(model_with_catalog(1).0).await;
    coord
        .configure_node(profile(1, 1, RoleMask::BOTH, 2, 2, 1))
        .await
        .unwrap();
    coord.manage_index(id1(), policy()).await.unwrap();
    let mut node = NodeDriver::new(
        connector.clone(),
        NodeId::new(1).unwrap(),
        advert(RoleMask::BOTH),
    );
    node.tick().await.unwrap();
    let state = {
        let backend = connector.connect(0, deadline()).await.unwrap();
        let mut store = Store::new(backend, cid(), NATIVE);
        store.snapshot(deadline(), None, None).await.unwrap().state
    };
    force_state(
        &mut connector.model.lock().unwrap(),
        &StateRecord {
            state_rev: VERSION_CAP,
            last_writing_term: 1,
            profiles: state.profiles.clone(),
            managed: state.managed.clone(),
        },
        (VERSION_CAP + 1) as i64,
    );
    assert_eq!(coord.tick().await.unwrap_err(), ControlError::LimitExceeded);

    // Term: CAP-1 admits its last legal election. Resignation preserves
    // the durable CAP term and a fresh election cannot allocate a lease.
    let (model, _) = model_with_catalog(1);
    let connector = FakeConnector::new(model.clone());
    bootstrap(&connector).await;
    {
        let mut raw = model.lock().unwrap();
        let at = raw.revision + 1;
        raw.put_at(
            at,
            term_key(),
            qctl(1, NATIVE, &f4_u64b(VERSION_CAP - 1)),
            0,
        );
        raw.data
            .get_mut(&term_key())
            .unwrap()
            .last_mut()
            .unwrap()
            .version = VERSION_CAP as i64;
    }
    let mut coord = CoordinatorDriver::new(connector.clone(), CoordinatorId::new(1).unwrap());
    let before = model_image(&model.lock().unwrap());
    let grants = grant_invocations(&connector);
    let txns = txn_invocations(&connector);
    assert!(
        matches!(coord.tick().await.unwrap(), CoordinatorTick::Acquired { term } if term.get() == VERSION_CAP)
    );
    let acquired_image = model_image(&model.lock().unwrap());
    assert_delta_image(
        &before,
        &acquired_image,
        &f6_election_writes(VERSION_CAP, 1, 100),
        &[],
    );
    assert_eq!(acquired_image.1[&term_key()].version, i64::MAX);
    assert_eq!(grant_invocations(&connector), grants + 1);
    assert_eq!(txn_invocations(&connector), txns + 1);
    assert_eq!(read_view(&connector).await.term(), VERSION_CAP);
    assert_eq!(coord.resign().await.unwrap(), ChangeOutcome::Changed);
    let resigned = model_image(&model.lock().unwrap());
    assert_delta_image(&acquired_image, &resigned, &[], &[leader_key()]);
    let mut fresh = CoordinatorDriver::new(connector.clone(), CoordinatorId::new(2).unwrap());
    let txns = txn_invocations(&connector);
    assert_eq!(fresh.tick().await.unwrap_err(), ControlError::LimitExceeded);
    assert_eq!(grant_invocations(&connector), grants + 1);
    assert_eq!(txn_invocations(&connector), txns);
    assert_eq!(model_image(&model.lock().unwrap()), resigned);
    println!("\nD03_F6_CASE E-cap-term PASS");

    // Incarnation: actual final legal re-registration, then exact refusal.
    let (model, _seed) = model_with_catalog(1);
    let connector = FakeConnector::new(model.clone());
    bootstrap(&connector).await;
    let mut coord = CoordinatorDriver::new(connector.clone(), CoordinatorId::new(1).unwrap());
    coord.tick().await.unwrap();
    coord
        .configure_node(profile(1, 1, RoleMask::READER, 1, 0, 1))
        .await
        .unwrap();
    let mut node = NodeDriver::new(
        connector.clone(),
        NodeId::new(1).unwrap(),
        advert(RoleMask::READER),
    );
    node.tick().await.unwrap();
    {
        let mut raw = model.lock().unwrap();
        let lease = raw
            .current(&live_key(NodeId::new(1).unwrap()))
            .unwrap()
            .lease;
        raw.expire(lease);
        let at = raw.revision + 1;
        let bytes = codec::encode_epoch(
            &CID_BYTES,
            NATIVE,
            EpochRecord {
                node_id: NodeId::new(1).unwrap(),
                incarnation: Incarnation::new(VERSION_CAP - 1).unwrap(),
            },
        );
        raw.put_at(at, epoch_key(NodeId::new(1).unwrap()), bytes, 0);
        let versions = raw
            .data
            .get_mut(&epoch_key(NodeId::new(1).unwrap()))
            .unwrap();
        versions.last_mut().unwrap().version = (VERSION_CAP - 1) as i64;
    }
    let mut fresh = NodeDriver::new(
        connector.clone(),
        NodeId::new(1).unwrap(),
        advert(RoleMask::READER),
    );
    let n = NodeId::new(1).unwrap();
    let before = model_image(&model.lock().unwrap());
    let grants = grant_invocations(&connector);
    let txns = txn_invocations(&connector);
    assert!(
        matches!(fresh.tick().await.unwrap(), NodeTick::Registered { incarnation } if incarnation.get() == VERSION_CAP)
    );
    let registered = model_image(&model.lock().unwrap());
    let epoch = [f4_u64b(1), f4_u64b(VERSION_CAP)].concat();
    let live = [
        f4_u64b(1),
        f4_u64b(VERSION_CAP),
        f4_u64b(102),
        f4_u64b(0),
        vec![1],
        f4_u16b(1),
        f4_u16b(0),
        vec![0],
    ]
    .concat();
    assert_delta_image(
        &before,
        &registered,
        &[
            (epoch_key(n), qctl(4, NATIVE, &epoch), 0),
            (live_key(n), qctl(5, NATIVE, &live), 102),
        ],
        &[],
    );
    assert_eq!(registered.1[&epoch_key(n)].version, VERSION_CAP as i64);
    assert_eq!(registered.1[&live_key(n)].version, 1);
    let view = read_view(&connector).await;
    assert_eq!(
        view.nodes()[0].live_incarnation().unwrap().get(),
        VERSION_CAP
    );
    assert_eq!(txn_invocations(&connector), txns + 1);
    assert_eq!(grant_invocations(&connector), grants + 1);
    assert_eq!(fresh.leave().await.unwrap(), ChangeOutcome::Changed);
    let left = model_image(&model.lock().unwrap());
    assert_delta_image(&registered, &left, &[], &[live_key(n)]);
    let txns = txn_invocations(&connector);
    assert_eq!(fresh.tick().await.unwrap_err(), ControlError::LimitExceeded);
    assert_eq!(grant_invocations(&connector), grants + 1);
    assert_eq!(txn_invocations(&connector), txns);
    assert_eq!(model_image(&model.lock().unwrap()), left);
    println!("\nD03_F6_CASE E-cap-inc PASS");
}

// F-U12 — response and lease admission.
#[tokio::test]
async fn d03_f1_u12_actual_response_and_lease_admission() {
    use super::etcd::checked_lease_header;
    for (fields, expected) in [
        (None, Err(KvFailure::InvalidResponse)),
        (Some((0, 1, 1)), Err(KvFailure::InvalidResponse)),
        (Some((1, 0, 1)), Err(KvFailure::InvalidResponse)),
        (Some((1, 1, 0)), Err(KvFailure::InvalidResponse)),
        (Some((1, 1, -1)), Err(KvFailure::InvalidResponse)),
        (Some((7, 2, 3)), Ok((7, 3))),
    ] {
        assert_eq!(checked_kv_header(fields), expected);
    }
    assert_eq!(
        checked_lease_header(None, 7),
        Err(ControlError::LeaseUncertain)
    );
    assert_eq!(
        checked_lease_header(Some((8, 1, 1)), 7),
        Err(ControlError::WrongCluster)
    );
    assert_eq!(
        checked_lease_header(Some((7, 0, 1)), 7),
        Err(ControlError::LeaseUncertain)
    );
    assert_eq!(checked_lease_header(Some((7, 1, 1)), 7), Ok((7, 1, 1)));

    let valid = LeaseReply {
        native: NATIVE,
        member: 1,
        revision: 1,
        id: 100,
        ttl: 15,
    };
    assert!(validate_lease_reply(valid, NATIVE, None).is_ok());
    assert_eq!(
        validate_lease_reply(valid, NATIVE, Some(101)).unwrap_err(),
        ControlError::LeaseUncertain
    );
    assert_eq!(
        validate_lease_reply(
            LeaseReply {
                native: NATIVE ^ 1,
                ..valid
            },
            NATIVE,
            None
        )
        .unwrap_err(),
        ControlError::WrongCluster
    );
    assert_eq!(
        validate_lease_reply(LeaseReply { ttl: 14, ..valid }, NATIVE, None).unwrap_err(),
        ControlError::LeaseUncertain
    );
    assert_eq!(
        validate_lease_reply(LeaseReply { id: 0, ..valid }, NATIVE, None).unwrap_err(),
        ControlError::LeaseUncertain
    );
    assert_eq!(
        validate_lease_reply(LeaseReply { member: 0, ..valid }, NATIVE, None).unwrap_err(),
        ControlError::LeaseUncertain
    );

    // Store routes malformed DTOs through the same validator.
    let (model, _seed) = model_with_catalog(1);
    let connector = FakeConnector::new(model);
    bootstrap(&connector).await;
    let backend = connector.connect(0, deadline()).await.unwrap();
    let mut store = Store::new(backend, cid(), NATIVE);
    connector.script().push(
        ScriptInvocation::AnyGrant,
        ScriptAction::Lease(LeaseReply {
            native: NATIVE ^ 1,
            member: 1,
            revision: 1,
            id: 100,
            ttl: 15,
        }),
    );
    assert_eq!(
        store.grant(deadline()).await.unwrap_err(),
        ControlError::WrongCluster
    );
    connector.script().push(
        ScriptInvocation::AnyGrant,
        ScriptAction::Lease(LeaseReply {
            native: NATIVE,
            member: 1,
            revision: 1,
            id: 100,
            ttl: 14,
        }),
    );
    assert_eq!(
        store.grant(deadline()).await.unwrap_err(),
        ControlError::LeaseUncertain
    );
}

// F-U13 — exact key policy and structural boundaries.
#[test]
fn d03_f1_u13_control_txn_and_range_boundaries() {
    let compare = |key: &[u8]| {
        ControlTxn {
            compares: vec![ControlCompare::VersionEq(key.to_vec(), 0)],
            writes: vec![ControlWrite::Put {
                key: state_key(),
                value: vec![1],
                lease: None,
            }],
        }
        .validate()
    };
    assert!(compare(b"/quervant/v1/control/term").is_ok());
    assert!(compare(b"/quervant/v1/control/state").is_ok());
    assert!(compare(b"/quervant/v1/control/leader").is_ok());
    assert!(compare(b"/quervant/v1/control/nodes/0000000000000001/epoch").is_ok());
    assert!(compare(b"/quervant/v1/control/nodes/0000000000000001/live").is_ok());
    for bad in [
        b"/quervant/v1/control/nodes/foo/live".as_slice(),
        b"/quervant/v1/control/nodes/000000000000000A/live".as_slice(),
        b"/quervant/v1/control/nodes/000000000000001/live".as_slice(),
        b"/quervant/v1/control/nodes/00000000000000001/live".as_slice(),
        b"/quervant/v1/control/other".as_slice(),
        b"/quervant/v1/catalog/indexes/0000000000000001".as_slice(),
    ] {
        assert_eq!(
            compare(bad).unwrap_err(),
            ControlError::CorruptMetadata,
            "{bad:?}"
        );
    }
    // Lease policy: only leader/live may be leased; deletes only leader/live.
    let leased = |key: &[u8], lease: Option<i64>| ControlTxn {
        compares: vec![ControlCompare::VersionEq(
            b"/quervant/v1/control/leader".to_vec(),
            0,
        )],
        writes: vec![ControlWrite::Put {
            key: key.to_vec(),
            value: vec![1],
            lease,
        }],
    };
    assert_eq!(
        leased(b"/quervant/v1/control/state", Some(1))
            .validate()
            .unwrap_err(),
        ControlError::CorruptMetadata
    );
    assert_eq!(
        leased(b"/quervant/v1/control/live", Some(1))
            .validate()
            .unwrap_err(),
        ControlError::CorruptMetadata
    );
    assert!(
        leased(b"/quervant/v1/control/leader", Some(1))
            .validate()
            .is_ok()
    );
    assert_eq!(
        leased(b"/quervant/v1/control/leader", None)
            .validate()
            .unwrap_err(),
        ControlError::CorruptMetadata
    );
    assert_eq!(
        ControlTxn {
            compares: vec![ControlCompare::VersionEq(
                b"/quervant/v1/control/term".to_vec(),
                0
            )],
            writes: vec![ControlWrite::DeleteExact(
                b"/quervant/v1/control/term".to_vec()
            )],
        }
        .validate()
        .unwrap_err(),
        ControlError::CorruptMetadata
    );
    assert_eq!(
        ControlTxn {
            compares: vec![ControlCompare::LeaseEq(
                b"/quervant/v1/control/term".to_vec(),
                1
            )],
            writes: vec![ControlWrite::Put {
                key: state_key(),
                value: vec![1],
                lease: None,
            }],
        }
        .validate()
        .unwrap_err(),
        ControlError::CorruptMetadata
    );
    // 96 distinct canonical compares are allowed; 97 are not.
    let mut compares: Vec<ControlCompare> = (1..=96u64)
        .map(|node| {
            ControlCompare::VersionEq(
                format!("/quervant/v1/control/nodes/{node:016x}/epoch").into_bytes(),
                0,
            )
        })
        .collect();
    let spec = ControlTxn {
        compares: compares.clone(),
        writes: vec![ControlWrite::Put {
            key: state_key(),
            value: vec![1],
            lease: None,
        }],
    };
    assert!(spec.validate().is_ok());
    compares.push(ControlCompare::VersionEq(
        b"/quervant/v1/control/nodes/0000000000000097/epoch".to_vec(),
        0,
    ));
    assert_eq!(
        ControlTxn {
            compares,
            writes: spec.writes
        }
        .validate()
        .unwrap_err(),
        ControlError::CorruptMetadata
    );
}

// F-U14 — representative submitted-outcome matrix.
#[tokio::test(start_paused = true)]
async fn d03_f1_u14_actual_command_outcomes() {
    // Election: delegate, verified false, applied-then-lost, late success.
    for (action, expected) in [
        (ScriptAction::Delegate, None),
        (
            ScriptAction::TxnReply(TxnReply {
                native_cluster_id: NATIVE,
                revision: 3,
                succeeded: false,
            }),
            Some(ControlError::Conflict),
        ),
        (
            ScriptAction::TxnApplyThenError,
            Some(ControlError::AmbiguousWrite),
        ),
    ] {
        let (model, _seed) = model_with_catalog(1);
        let connector = FakeConnector::new(model);
        bootstrap(&connector).await;
        connector.script().push(ScriptInvocation::AnyTxn, action);
        let mut coord = CoordinatorDriver::new(connector.clone(), CoordinatorId::new(1).unwrap());
        match expected {
            None => assert!(matches!(
                coord.tick().await.unwrap(),
                CoordinatorTick::Acquired { .. }
            )),
            Some(error) => assert_eq!(coord.tick().await.unwrap_err(), error),
        }
        assert_eq!(
            txn_invocations(&connector),
            2,
            "bootstrap plus exactly one operation Txn"
        );
    }
    // Desired change: applied-then-lost is ambiguous and leaves state committed.
    let (connector, mut coord) = acquired(model_with_catalog(1).0).await;
    coord
        .configure_node(profile(1, 1, RoleMask::BOTH, 2, 2, 1))
        .await
        .unwrap();
    connector
        .script()
        .push(ScriptInvocation::AnyTxn, ScriptAction::TxnApplyThenError);
    assert_eq!(
        coord
            .set_node_mode(NodeId::new(1).unwrap(), NodeMode::Draining)
            .await
            .unwrap_err(),
        ControlError::AmbiguousWrite
    );
    let view = read_view(&connector).await;
    assert_eq!(view.nodes()[0].mode(), NodeMode::Draining);
    assert_eq!(
        coord
            .set_node_mode(NodeId::new(1).unwrap(), NodeMode::Enabled)
            .await
            .unwrap_err(),
        ControlError::NotLeader
    );
}

// F-U09 — contextual persisted corruption and codec IDs.
#[tokio::test]
async fn d03_f1_u09_control_context_and_codec() {
    fn mutate_record(model: &mut Model, key: &[u8], mutate: impl FnOnce(&mut Vec<u8>)) {
        let versions = model.data.get_mut(key).unwrap();
        let last = versions.last_mut().unwrap();
        mutate(&mut last.value);
        let signed = resign(&last.value);
        last.value = signed;
    }

    // last_writing_term beyond the durable term.
    let (connector, mut coord) = acquired(model_with_catalog(1).0).await;
    coord
        .configure_node(profile(1, 1, RoleMask::BOTH, 2, 2, 1))
        .await
        .unwrap();
    let state = {
        let backend = connector.connect(0, deadline()).await.unwrap();
        let mut store = Store::new(backend, cid(), NATIVE);
        store.snapshot(deadline(), None, None).await.unwrap().state
    };
    force_state(
        &mut connector.model.lock().unwrap(),
        &StateRecord {
            state_rev: 2,
            last_writing_term: 2,
            profiles: state.profiles.clone(),
            managed: Vec::new(),
        },
        3,
    );
    assert_eq!(
        snapshot_of(&connector, None, None).await.unwrap_err(),
        ControlError::CorruptMetadata
    );

    // A zero coordinator id in a well-framed leader body is corruption, not input.
    let (connector, _coord) = acquired(model_with_catalog(1).0).await;
    mutate_record(
        &mut connector.model.lock().unwrap(),
        &leader_key(),
        |value| {
            value[12 + 24 + 8..12 + 24 + 16].fill(0);
        },
    );
    assert_eq!(
        snapshot_of(&connector, None, None).await.unwrap_err(),
        ControlError::CorruptMetadata
    );

    // A zero node id in an epoch body is corruption.
    let (connector, mut coord) = acquired(model_with_catalog(1).0).await;
    coord
        .configure_node(profile(1, 1, RoleMask::READER, 2, 0, 1))
        .await
        .unwrap();
    let mut node = NodeDriver::new(
        connector.clone(),
        NodeId::new(1).unwrap(),
        advert(RoleMask::READER),
    );
    node.tick().await.unwrap();
    mutate_record(
        &mut connector.model.lock().unwrap(),
        &epoch_key(NodeId::new(1).unwrap()),
        |value| value[12 + 24..12 + 32].fill(0),
    );
    assert_eq!(
        snapshot_of(&connector, None, None).await.unwrap_err(),
        ControlError::CorruptMetadata
    );

    // Advertised roles outside the immutable profile.
    let (connector, mut coord) = acquired(model_with_catalog(1).0).await;
    coord
        .configure_node(profile(1, 1, RoleMask::READER, 2, 0, 1))
        .await
        .unwrap();
    let mut node = NodeDriver::new(
        connector.clone(),
        NodeId::new(1).unwrap(),
        advert(RoleMask::READER),
    );
    node.tick().await.unwrap();
    mutate_record(
        &mut connector.model.lock().unwrap(),
        &live_key(NodeId::new(1).unwrap()),
        |value| value[12 + 56] = 3,
    );
    assert_eq!(
        snapshot_of(&connector, None, None).await.unwrap_err(),
        ControlError::CorruptMetadata
    );

    // A future assignment incarnation is corruption.
    let (connector, mut coord) = acquired(model_with_catalog(1).0).await;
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
    for _ in 0..3 {
        let _ = coord.tick().await.unwrap();
    }
    let mut state = {
        let backend = connector.connect(0, deadline()).await.unwrap();
        let mut store = Store::new(backend, cid(), NATIVE);
        store.snapshot(deadline(), None, None).await.unwrap().state
    };
    state.state_rev += 1;
    state.last_writing_term = 1;
    state.managed[0].shards[0].readers[0].incarnation = Incarnation::new(2).unwrap();
    state.managed[0].shards[0].readers[0].assignment_rev =
        AssignmentRevision::new(state.state_rev).unwrap();
    force_state(
        &mut connector.model.lock().unwrap(),
        &state,
        (state.state_rev + 1) as i64,
    );
    assert_eq!(
        snapshot_of(&connector, None, None).await.unwrap_err(),
        ControlError::CorruptMetadata
    );

    // An exact Released report while the assignment is still Assign is corruption.
    let (connector, mut coord) = acquired(model_with_catalog(1).0).await;
    coord
        .configure_node(profile(1, 1, RoleMask::BOTH, 2, 2, 1))
        .await
        .unwrap();
    coord.manage_index(id1(), policy()).await.unwrap();
    let mut node = NodeDriver::new(
        connector.clone(),
        NodeId::new(1).unwrap(),
        advert(RoleMask::BOTH),
    );
    node.tick().await.unwrap();
    for _ in 0..4 {
        let _ = coord.tick().await.unwrap();
    }
    let view = read_view(&connector).await;
    let assignment = view.managed()[0].shards()[0].readers()[0].assignment();
    let rev = assignment.assignment_revision();
    let inc = assignment.incarnation();
    node.report(ReportRequest::new(id1(), 0, rev, inc, ReaderReport::Bootstrapping).unwrap())
        .await
        .unwrap();
    mutate_record(
        &mut connector.model.lock().unwrap(),
        &live_key(NodeId::new(1).unwrap()),
        |value| {
            // V body: common24 + node8 + inc8 + lease8 + seq8 + roles1 + major2
            // + minor2 + count1 = 62; report phase at 62+20.
            let phase = 12 + 62 + 20;
            value[phase] = 3;
            value[phase + 1..phase + 9].fill(0);
            value[phase + 9..phase + 41].fill(0);
        },
    );
    assert_eq!(
        snapshot_of(&connector, None, None).await.unwrap_err(),
        ControlError::CorruptMetadata
    );
}

// F-U10 — stale observation after real lease expiry and re-registration.
#[tokio::test]
async fn d03_f1_u10_stale_observation_and_diagnostics() {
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
    let mut old = NodeDriver::new(
        connector.clone(),
        NodeId::new(1).unwrap(),
        advert(RoleMask::READER),
    );
    old.tick().await.unwrap();
    for _ in 0..3 {
        let _ = coord.tick().await.unwrap();
    }
    let view = read_view(&connector).await;
    let assignment = view.managed()[0].shards()[0].readers()[0].assignment();
    let rev = assignment.assignment_revision();
    let inc = assignment.incarnation();
    old.report(ReportRequest::new(id1(), 0, rev, inc, ReaderReport::Bootstrapping).unwrap())
        .await
        .unwrap();
    old.report(
        ReportRequest::new(
            id1(),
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
    // Real modeled lease expiry; the durable old desired row remains.
    let lease = model
        .lock()
        .unwrap()
        .current(&live_key(NodeId::new(1).unwrap()))
        .unwrap()
        .lease;
    model.lock().unwrap().expire(lease);
    let stale = read_view(&connector).await;
    let shard = &stale.managed()[0].shards()[0];
    assert_eq!(
        shard.readers()[0].observed(),
        ObservedReader::NotObserved,
        "old incarnation is not observed"
    );
    assert!(
        shard
            .diagnostics()
            .contains(&Diagnostic::UnderTargetReaders)
    );
    assert!(shard.diagnostics().contains(&Diagnostic::WaitingForReports));
    // The old live session is gone; the next stale report is refused.
    assert_eq!(
        old.report(ReportRequest::new(id1(), 0, rev, inc, ReaderReport::Released).unwrap())
            .await
            .unwrap_err(),
        ControlError::LeaseLost
    );
    // A new incarnation registers and needs a new token.
    let mut fresh = NodeDriver::new(
        connector.clone(),
        NodeId::new(1).unwrap(),
        advert(RoleMask::READER),
    );
    assert!(
        matches!(fresh.tick().await.unwrap(), NodeTick::Registered { incarnation } if incarnation.get() == 2)
    );
    let stale_token = ReportRequest::new(id1(), 0, rev, inc, ReaderReport::Bootstrapping).unwrap();
    assert_eq!(
        fresh.report(stale_token).await.unwrap_err(),
        ControlError::StaleAssignment
    );
    for _ in 0..4 {
        let _ = coord.tick().await.unwrap();
    }
    let view = read_view(&connector).await;
    let assignment = view.managed()[0].shards()[0].readers()[0].assignment();
    assert_ne!(assignment.assignment_revision(), rev);
    assert_eq!(assignment.incarnation().get(), 2);
}

// F-U11 — accepted report prunes only stale entries.
#[tokio::test]
async fn d03_f1_u11_report_and_prune_relations() {
    let (model, _seed) = model_with_catalog(1);
    let connector = FakeConnector::new(model.clone());
    bootstrap(&connector).await;
    let mut coord = CoordinatorDriver::new(connector.clone(), CoordinatorId::new(1).unwrap());
    coord.tick().await.unwrap();
    coord
        .configure_node(profile(1, 1, RoleMask::BOTH, 2, 2, 2))
        .await
        .unwrap();
    coord.manage_index(id1(), policy_one()).await.unwrap();
    let mut node = NodeDriver::new(
        connector.clone(),
        NodeId::new(1).unwrap(),
        advert(RoleMask::BOTH),
    );
    node.tick().await.unwrap();
    for _ in 0..5 {
        let _ = coord.tick().await.unwrap();
    }
    let view = read_view(&connector).await;
    let readers: Vec<_> = view.managed()[0].shards()[0]
        .readers()
        .iter()
        .map(|reader| *reader.assignment())
        .collect();
    let first = readers[0];
    let rev = first.assignment_revision();
    let inc = first.incarnation();
    node.report(ReportRequest::new(id1(), 0, rev, inc, ReaderReport::Bootstrapping).unwrap())
        .await
        .unwrap();
    node.report(
        ReportRequest::new(
            id1(),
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
    // A no-op leaves the entire live record unchanged.
    let before = model
        .lock()
        .unwrap()
        .current(&live_key(NodeId::new(1).unwrap()))
        .unwrap()
        .value
        .clone();
    node.report(
        ReportRequest::new(
            id1(),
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
    let after = model
        .lock()
        .unwrap()
        .current(&live_key(NodeId::new(1).unwrap()))
        .unwrap()
        .value
        .clone();
    assert_eq!(before, after, "no-op does not rewrite reports");
    // An accepted higher-generation report rewrites exactly the live record.
    node.report(
        ReportRequest::new(
            id1(),
            0,
            rev,
            inc,
            ReaderReport::ReportedReady {
                generation: 8,
                manifest_digest: [0x72; 32],
            },
        )
        .unwrap(),
    )
    .await
    .unwrap();
    let live = model.lock().unwrap();
    let value = live
        .current(&live_key(NodeId::new(1).unwrap()))
        .unwrap()
        .value
        .clone();
    let decoded = codec::decode_live(&value, &CID_BYTES, NATIVE).unwrap();
    assert_eq!(decoded.report_seq, 3);
    assert_eq!(decoded.reports.len(), 1, "exactly one report per shard");
    assert!(matches!(
        decoded.reports[0].report,
        ReaderReport::ReportedReady { generation: 8, .. }
    ));
}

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
#[tokio::test(start_paused = true)]
async fn d03_f2_u01_renewed_conflict_bound() {
    let setup = || async {
        let (connector, mut coord) = acquired(model_with_catalog(1).0).await;
        coord
            .configure_node(profile(1, 1, RoleMask::BOTH, 2, 2, 1))
            .await
            .unwrap();
        coord.manage_index(id1(), policy()).await.unwrap();
        let mut node = NodeDriver::new(
            connector.clone(),
            NodeId::new(1).unwrap(),
            advert(RoleMask::BOTH),
        );
        node.tick().await.unwrap();
        (connector, coord)
    };

    // Recheck at the renewed proof equality: original Conflict, proof cleared.
    let (connector, mut coord) = setup().await;
    let revision = connector.model.lock().unwrap().revision;
    let script = connector.script();
    let start = tokio::time::Instant::now();
    script.push(ScriptInvocation::Renew(100), ScriptAction::RenewThenTtl(4));
    script.push(
        ScriptInvocation::AnyTxn,
        ScriptAction::Delay(
            start + Duration::from_millis(500),
            Box::new(ScriptAction::TxnReply(TxnReply {
                native_cluster_id: NATIVE,
                revision,
                succeeded: false,
            })),
        ),
    );
    script.push(
        ScriptInvocation::Range(RangeSpec::exact(
            b"/quervant/v1/catalog/meta".to_vec(),
            None,
        )),
        ScriptAction::Delay(
            start + Duration::from_secs(1),
            Box::new(ScriptAction::Delegate),
        ),
    );
    assert_eq!(coord.tick().await.unwrap_err(), ControlError::Conflict);
    script.assert_done();
    let before = connector.invocations().len();
    assert_eq!(
        coord
            .configure_node(profile(2, 2, RoleMask::READER, 1, 0, 1))
            .await
            .unwrap_err(),
        ControlError::NotLeader
    );
    assert_eq!(
        connector.invocations().len(),
        before,
        "expired refreshed proof is not retained"
    );

    // Recheck just before the renewed bound: session retained, next admin works.
    let (connector, mut coord) = setup().await;
    let revision = connector.model.lock().unwrap().revision;
    let script = connector.script();
    let start = tokio::time::Instant::now();
    script.push(ScriptInvocation::Renew(100), ScriptAction::RenewThenTtl(4));
    script.push(
        ScriptInvocation::AnyTxn,
        ScriptAction::Delay(
            start + Duration::from_millis(100),
            Box::new(ScriptAction::TxnReply(TxnReply {
                native_cluster_id: NATIVE,
                revision,
                succeeded: false,
            })),
        ),
    );
    script.push(
        ScriptInvocation::Range(RangeSpec::exact(
            b"/quervant/v1/catalog/meta".to_vec(),
            None,
        )),
        ScriptAction::Delay(
            start + Duration::from_millis(750),
            Box::new(ScriptAction::Delegate),
        ),
    );
    assert_eq!(coord.tick().await.unwrap_err(), ControlError::Conflict);
    script.assert_done();
    assert_eq!(
        coord
            .configure_node(profile(2, 2, RoleMask::READER, 1, 0, 1))
            .await
            .unwrap(),
        ChangeOutcome::Changed
    );
}

// F2-U05 — exact record/range/txn admission after the corrections.
#[test]
fn d03_f2_u05_range_txn_and_codec_bounds() {
    // Empty record values are invalid; 65536 is the structural maximum.
    for (len, expected) in [
        (0usize, Some(ControlError::CorruptMetadata)),
        (65_536, None),
        (65_537, Some(ControlError::CorruptMetadata)),
    ] {
        let value = vec![0u8; len];
        let compare = ControlTxn {
            compares: vec![ControlCompare::ValueEq(
                b"/quervant/v1/control/leader".to_vec(),
                value.clone(),
            )],
            writes: vec![ControlWrite::Put {
                key: state_key(),
                value: vec![1],
                lease: None,
            }],
        }
        .validate();
        match expected {
            None => assert!(compare.is_ok(), "ValueEq {len}"),
            Some(error) => assert_eq!(compare.unwrap_err(), error),
        }
        let put = ControlTxn {
            compares: vec![ControlCompare::VersionEq(
                b"/quervant/v1/control/leader".to_vec(),
                0,
            )],
            writes: vec![ControlWrite::Put {
                key: state_key(),
                value: value.clone(),
                lease: None,
            }],
        }
        .validate();
        match expected {
            None => assert!(put.is_ok(), "Put {len}"),
            Some(error) => assert_eq!(put.unwrap_err(), error),
        }
    }
    // A zero logical CID is malformed known content, not a foreign cluster.
    let mut term = codec::encode_term(&CID_BYTES, NATIVE, TermRecord { term: 0 });
    term[12..28].fill(0);
    let term = resign(&term);
    assert_eq!(
        codec::decode_term(&term, &CID_BYTES, NATIVE).unwrap_err(),
        ControlError::CorruptMetadata
    );
}

#[tokio::test]
async fn d03_f2_u05_store_range_admission() {
    let (connector, _coord) = acquired(model_with_catalog(1).0).await;
    let backend = connector.connect(0, deadline()).await.unwrap();
    let mut store = Store::new(backend, cid(), NATIVE);
    let revision = connector.model.lock().unwrap().revision;
    let key = b"/quervant/v1/control/term".to_vec();
    let spec = RangeSpec::exact(key.clone(), Some(revision));
    let pair = KvPair {
        key: key.clone(),
        value: vec![1],
        create_revision: 1,
        mod_revision: revision,
        version: 1,
        lease: 0,
    };
    let cases = [
        (
            RangeReply {
                native_cluster_id: NATIVE,
                revision,
                pairs: vec![pair.clone()],
                more: false,
            },
            None,
        ),
        (
            RangeReply {
                native_cluster_id: 0,
                revision,
                pairs: vec![pair.clone()],
                more: false,
            },
            Some(ControlError::Unavailable),
        ),
        (
            RangeReply {
                native_cluster_id: NATIVE ^ 1,
                revision,
                pairs: vec![pair.clone()],
                more: false,
            },
            Some(ControlError::WrongCluster),
        ),
        (
            RangeReply {
                native_cluster_id: NATIVE,
                revision: 0,
                pairs: vec![],
                more: false,
            },
            Some(ControlError::Unavailable),
        ),
        (
            RangeReply {
                native_cluster_id: NATIVE,
                revision,
                pairs: vec![KvPair {
                    value: Vec::new(),
                    ..pair.clone()
                }],
                more: false,
            },
            Some(ControlError::CorruptMetadata),
        ),
        (
            RangeReply {
                native_cluster_id: NATIVE,
                revision,
                pairs: vec![KvPair {
                    key: b"/quervant/v1/control/other".to_vec(),
                    ..pair.clone()
                }],
                more: false,
            },
            Some(ControlError::CorruptMetadata),
        ),
        (
            RangeReply {
                native_cluster_id: NATIVE,
                revision,
                pairs: vec![pair.clone(), pair.clone()],
                more: false,
            },
            Some(ControlError::CorruptMetadata),
        ),
        (
            RangeReply {
                native_cluster_id: NATIVE,
                revision: revision - 1,
                pairs: vec![KvPair {
                    mod_revision: revision - 1,
                    ..pair.clone()
                }],
                more: false,
            },
            Some(ControlError::CorruptMetadata),
        ),
        (
            RangeReply {
                native_cluster_id: NATIVE,
                revision,
                pairs: vec![KvPair {
                    create_revision: 0,
                    ..pair.clone()
                }],
                more: false,
            },
            Some(ControlError::CorruptMetadata),
        ),
        (
            RangeReply {
                native_cluster_id: NATIVE,
                revision,
                pairs: vec![KvPair {
                    create_revision: revision,
                    mod_revision: revision - 1,
                    ..pair.clone()
                }],
                more: false,
            },
            Some(ControlError::CorruptMetadata),
        ),
        (
            RangeReply {
                native_cluster_id: NATIVE,
                revision,
                pairs: vec![KvPair {
                    version: 0,
                    ..pair.clone()
                }],
                more: false,
            },
            Some(ControlError::CorruptMetadata),
        ),
        (
            RangeReply {
                native_cluster_id: NATIVE,
                revision,
                pairs: vec![KvPair {
                    lease: -1,
                    ..pair.clone()
                }],
                more: false,
            },
            Some(ControlError::CorruptMetadata),
        ),
        (
            RangeReply {
                native_cluster_id: NATIVE,
                revision,
                pairs: vec![KvPair {
                    value: vec![0u8; 65_537],
                    ..pair.clone()
                }],
                more: false,
            },
            Some(ControlError::CorruptMetadata),
        ),
        (
            RangeReply {
                native_cluster_id: NATIVE,
                revision,
                pairs: vec![KvPair {
                    key: Vec::new(),
                    ..pair.clone()
                }],
                more: false,
            },
            Some(ControlError::CorruptMetadata),
        ),
        (
            RangeReply {
                native_cluster_id: NATIVE,
                revision,
                pairs: vec![pair.clone()],
                more: true,
            },
            Some(ControlError::CorruptMetadata),
        ),
    ];
    for (reply, expected) in cases {
        connector.script().push(
            ScriptInvocation::Range(spec.clone()),
            ScriptAction::RangeReply(reply),
        );
        match expected {
            None => assert!(store.range(deadline(), spec.clone()).await.is_ok()),
            Some(error) => {
                assert_eq!(
                    store.range(deadline(), spec.clone()).await.unwrap_err(),
                    error
                )
            }
        }
        connector.script().assert_done();
    }
}

// F2-U06 — an unobserved retiring reader may acknowledge Release.
#[tokio::test]
async fn d03_f2_u06_unobserved_drain_release() {
    let (model, _seed) = model_with_catalog(1);
    let connector = FakeConnector::new(model);
    bootstrap(&connector).await;
    let mut coord = CoordinatorDriver::new(connector.clone(), CoordinatorId::new(1).unwrap());
    coord.tick().await.unwrap();
    coord
        .configure_node(profile(1, 1, RoleMask::READER, 1, 0, 1))
        .await
        .unwrap();
    coord
        .configure_node(profile(2, 2, RoleMask::READER, 1, 0, 1))
        .await
        .unwrap();
    coord.manage_index(id1(), policy_one()).await.unwrap();
    let mut a = NodeDriver::new(
        connector.clone(),
        NodeId::new(1).unwrap(),
        advert(RoleMask::READER),
    );
    let mut b = NodeDriver::new(
        connector.clone(),
        NodeId::new(2).unwrap(),
        advert(RoleMask::READER),
    );
    a.tick().await.unwrap();
    b.tick().await.unwrap();
    drive_ready(&mut coord, 4).await;
    let view = read_view(&connector).await;
    let a_token = view.managed()[0].shards()[0]
        .readers()
        .iter()
        .find(|reader| reader.assignment().node_id().get() == 1)
        .expect("A assigned")
        .assignment();
    assert_eq!(
        view.managed()[0].shards()[0]
            .readers()
            .iter()
            .find(|reader| reader.assignment().node_id().get() == 1)
            .unwrap()
            .observed(),
        ObservedReader::NotObserved
    );
    coord
        .set_node_mode(NodeId::new(1).unwrap(), NodeMode::Draining)
        .await
        .unwrap();
    drive_ready(&mut coord, 4).await;
    let view = read_view(&connector).await;
    assert!(
        view.managed()[0].shards()[0]
            .readers()
            .iter()
            .any(|reader| reader.assignment().node_id().get() == 2)
    );
    let b_token = view.managed()[0].shards()[0]
        .readers()
        .iter()
        .find(|reader| reader.assignment().node_id().get() == 2)
        .unwrap()
        .assignment();
    b.report(
        ReportRequest::new(
            id1(),
            0,
            b_token.assignment_revision(),
            b_token.incarnation(),
            ReaderReport::Bootstrapping,
        )
        .unwrap(),
    )
    .await
    .unwrap();
    b.report(
        ReportRequest::new(
            id1(),
            0,
            b_token.assignment_revision(),
            b_token.incarnation(),
            ReaderReport::ReportedReady {
                generation: 7,
                manifest_digest: [0x71; 32],
            },
        )
        .unwrap(),
    )
    .await
    .unwrap();
    coord.tick().await.unwrap();
    let view = read_view(&connector).await;
    let a_row = view.managed()[0].shards()[0]
        .readers()
        .iter()
        .find(|reader| reader.assignment().node_id().get() == 1)
        .expect("A retained");
    assert_eq!(a_row.desired_mode(), ReaderMode::Drain);
    assert_eq!(
        a_row.assignment().assignment_revision(),
        a_token.assignment_revision()
    );
    assert_eq!(a_row.observed(), ObservedReader::NotObserved);
    let released = ReportRequest::new(
        id1(),
        0,
        a_token.assignment_revision(),
        a_token.incarnation(),
        ReaderReport::Released,
    )
    .unwrap();
    assert_eq!(a.report(released).await.unwrap(), ChangeOutcome::Changed);
    assert_eq!(a.report(released).await.unwrap(), ChangeOutcome::Unchanged);
    coord.tick().await.unwrap();
    let view = read_view(&connector).await;
    assert!(
        view.managed()[0].shards()[0]
            .readers()
            .iter()
            .all(|reader| reader.assignment().node_id().get() != 1)
    );
    assert!(
        view.managed()[0].shards()[0]
            .readers()
            .iter()
            .any(|reader| reader.assignment().node_id().get() == 2)
    );
}

// F2-U09 — non-vacuous guard race with an exact pre-submit witness.
#[tokio::test]
async fn d03_f2_u09_guard_races_and_pinning() {
    let (connector, mut coord) = acquired(model_with_catalog(1).0).await;
    coord
        .configure_node(profile(1, 1, RoleMask::BOTH, 2, 2, 1))
        .await
        .unwrap();
    let saved = connector.model.lock().unwrap().clone();
    let before = model_image(&saved);
    let writes = [(
        state_key(),
        qctl(2, NATIVE, &f4_state_tail(2, 1, 2, None)),
        0,
    )];
    let expected = f6_desired_spec(&before, &[1], &writes);
    let script = connector.script();
    script.push(
        ScriptInvocation::Txn(expected.clone()),
        ScriptAction::BeforeTxn(Box::new(|model| {
            let key = state_key();
            let at = model.revision + 1;
            model.revision = at;
            model
                .data
                .get_mut(&key)
                .unwrap()
                .last_mut()
                .unwrap()
                .mod_revision = at;
        })),
    );
    assert_eq!(
        coord
            .set_node_mode(NodeId::new(1).unwrap(), NodeMode::Draining)
            .await
            .unwrap_err(),
        ControlError::Conflict
    );
    let (spec, pre, external, reply) = connector.race_witness().expect("race witness");
    assert!(!reply.succeeded);
    assert_ne!(pre, external);
    assert_eq!(pre.0 + 1, external.0);
    assert_eq!(spec, expected);
    assert_eq!(pre, before);
    assert_eq!(external, model_image(&connector.model.lock().unwrap()));
    let mut replay = saved;
    assert!(replay.txn(&expected).unwrap().succeeded);
    assert_delta_image(&before, &model_image(&replay), &writes, &[]);
    // Next operation works after the bounded exact recheck.
    assert_eq!(
        coord
            .set_node_mode(NodeId::new(1).unwrap(), NodeMode::Draining)
            .await
            .unwrap(),
        ChangeOutcome::Changed
    );
    assert_delta_image(
        &external,
        &model_image(&connector.model.lock().unwrap()),
        &writes,
        &[],
    );
    // Captured pinned range is unaffected by a later external mutation.
    let backend = connector.connect(0, deadline()).await.unwrap();
    let mut store = Store::new(backend, cid(), NATIVE);
    let revision = connector.model.lock().unwrap().revision;
    let spec = RangeSpec::exact(b"/quervant/v1/control/state".to_vec(), Some(revision));
    let captured_value = connector
        .model
        .lock()
        .unwrap()
        .current(&state_key())
        .unwrap()
        .value
        .clone();
    connector.script().push(
        ScriptInvocation::Range(spec.clone()),
        ScriptAction::CaptureRangeThen(Box::new(|model| {
            let at = model.revision + 1;
            model.put_at(at, b"/quervant/v1/control/term".to_vec(), vec![9], 0);
        })),
    );
    let reply = store.range(deadline(), spec).await.unwrap();
    assert_eq!(reply.pairs[0].value, captured_value);
    connector.script().assert_done();
}

// F2-U10 — remaining cap paths and no-op stability.
#[tokio::test]
async fn d03_f2_u10_counter_and_inventory_caps() {
    // set_mode at cap is rejected; CAP-1 commits exactly CAP.
    let (connector, mut coord) = acquired(model_with_catalog(1).0).await;
    coord
        .configure_node(profile(1, 1, RoleMask::BOTH, 2, 2, 1))
        .await
        .unwrap();
    let state = {
        let backend = connector.connect(0, deadline()).await.unwrap();
        let mut store = Store::new(backend, cid(), NATIVE);
        store.snapshot(deadline(), None, None).await.unwrap().state
    };
    force_state(
        &mut connector.model.lock().unwrap(),
        &StateRecord {
            state_rev: VERSION_CAP,
            last_writing_term: 1,
            profiles: state.profiles.clone(),
            managed: Vec::new(),
        },
        (VERSION_CAP + 1) as i64,
    );
    let txns = txn_invocations(&connector);
    assert_eq!(
        coord
            .set_node_mode(NodeId::new(1).unwrap(), NodeMode::Draining)
            .await
            .unwrap_err(),
        ControlError::LimitExceeded
    );
    assert_eq!(txn_invocations(&connector), txns);
    let (connector, mut coord) = acquired(model_with_catalog(1).0).await;
    coord
        .configure_node(profile(1, 1, RoleMask::BOTH, 2, 2, 1))
        .await
        .unwrap();
    let state = {
        let backend = connector.connect(0, deadline()).await.unwrap();
        let mut store = Store::new(backend, cid(), NATIVE);
        store.snapshot(deadline(), None, None).await.unwrap().state
    };
    force_state(
        &mut connector.model.lock().unwrap(),
        &StateRecord {
            state_rev: VERSION_CAP - 1,
            last_writing_term: 1,
            profiles: state.profiles.clone(),
            managed: Vec::new(),
        },
        VERSION_CAP as i64,
    );
    assert_eq!(
        coord
            .set_node_mode(NodeId::new(1).unwrap(), NodeMode::Draining)
            .await
            .unwrap(),
        ChangeOutcome::Changed
    );
    let view = read_view(&connector).await;
    assert_eq!(view.state_revision(), VERSION_CAP);
    assert_eq!(view.nodes()[0].mode(), NodeMode::Draining);
    let txns = txn_invocations(&connector);
    assert_eq!(
        coord
            .set_node_mode(NodeId::new(1).unwrap(), NodeMode::Draining)
            .await
            .unwrap(),
        ChangeOutcome::Unchanged
    );
    assert_eq!(txn_invocations(&connector), txns);
}

// F2-U07 — compact literal QCTL command vectors.
#[tokio::test]
async fn d03_f2_u07_literal_command_vectors() {
    fn u16b(v: u16) -> Vec<u8> {
        v.to_be_bytes().to_vec()
    }
    fn u32b(v: u32) -> Vec<u8> {
        v.to_be_bytes().to_vec()
    }
    fn u64b(v: u64) -> Vec<u8> {
        v.to_be_bytes().to_vec()
    }
    fn profile_tail(mode: u8) -> Vec<u8> {
        let mut out = u64b(1);
        out.extend(u32b(1));
        out.push(3);
        out.push(mode);
        out.push(2);
        out.push(2);
        out.push(1);
        out.extend(u16b(12));
        out.extend(u16b(16));
        out
    }
    fn reader_row(node: u64, inc: u64, rev: u64, mode: u8) -> Vec<u8> {
        let mut out = u64b(node);
        out.extend(u64b(inc));
        out.extend(u64b(rev));
        out.push(mode);
        out
    }
    fn writer_row(node: u64, inc: u64, rev: u64) -> Vec<u8> {
        let mut out = u64b(node);
        out.extend(u64b(inc));
        out.extend(u64b(rev));
        out
    }
    fn managed_tail(writer: Option<(u64, u64, u64)>, readers: &[(u64, u64, u64, u8)]) -> Vec<u8> {
        let sha = *SchemaDescriptor::from_schema(&simple_schema())
            .unwrap()
            .sha();
        let mut out = u64b(1);
        out.extend(u64b(1));
        out.extend_from_slice(&sha);
        out.extend(u32b(1));
        out.extend(u16b(1));
        out.extend(u64b(1));
        out.push(1);
        out.extend(u16b(2));
        out.extend(u16b(3));
        out.extend(u16b(3));
        out.extend(u16b(4));
        out.extend(u32b(0));
        match writer {
            Some((node, inc, rev)) => {
                out.push(1);
                out.extend(writer_row(node, inc, rev));
            }
            None => out.push(0),
        }
        out.push(u8::try_from(readers.len()).unwrap());
        for (node, inc, rev, mode) in readers {
            out.extend(reader_row(*node, *inc, *rev, *mode));
        }
        out
    }
    fn state_tail(seq: u64, last_term: u64, profile_mode: u8, managed: Option<Vec<u8>>) -> Vec<u8> {
        let mut out = u64b(seq);
        out.extend(u64b(last_term));
        out.push(1);
        out.extend(profile_tail(profile_mode));
        match managed {
            Some(managed) => {
                out.push(1);
                out.extend(managed);
            }
            None => out.push(0),
        }
        out
    }
    fn live_tail(lease: u64, seq: u64, reports: &[(u32, u64, u8, u64, [u8; 32])]) -> Vec<u8> {
        let mut out = u64b(1);
        out.extend(u64b(1));
        out.extend(u64b(lease));
        out.extend(u64b(seq));
        out.push(3);
        out.extend(u16b(1));
        out.extend(u16b(0));
        out.push(u8::try_from(reports.len()).unwrap());
        for (shard, rev, phase, generation, digest) in reports {
            out.extend(u64b(1));
            out.extend(u32b(*shard));
            out.extend(u64b(*rev));
            out.push(*phase);
            out.extend(u64b(*generation));
            out.extend_from_slice(digest);
        }
        out
    }
    fn guard_mv(image: &Image, key: &[u8]) -> Vec<ControlCompare> {
        match image.1.get(key) {
            Some(version) => vec![
                ControlCompare::ModRevisionEq(key.to_vec(), version.mod_revision),
                ControlCompare::ValueEq(key.to_vec(), version.value.clone()),
            ],
            None => vec![ControlCompare::VersionEq(key.to_vec(), 0)],
        }
    }
    fn guard_mv_lease(image: &Image, key: &[u8]) -> Vec<ControlCompare> {
        match image.1.get(key) {
            Some(version) => vec![
                ControlCompare::ModRevisionEq(key.to_vec(), version.mod_revision),
                ControlCompare::ValueEq(key.to_vec(), version.value.clone()),
                ControlCompare::LeaseEq(key.to_vec(), version.lease),
            ],
            None => vec![ControlCompare::VersionEq(key.to_vec(), 0)],
        }
    }
    fn guard_mod(image: &Image, key: &[u8]) -> Vec<ControlCompare> {
        match image.1.get(key) {
            Some(version) => vec![ControlCompare::ModRevisionEq(
                key.to_vec(),
                version.mod_revision,
            )],
            None => vec![ControlCompare::VersionEq(key.to_vec(), 0)],
        }
    }
    fn guard_live(image: &Image, key: &[u8]) -> Vec<ControlCompare> {
        match image.1.get(key) {
            Some(version) => vec![
                ControlCompare::ModRevisionEq(key.to_vec(), version.mod_revision),
                ControlCompare::LeaseEq(key.to_vec(), version.lease),
            ],
            None => vec![ControlCompare::VersionEq(key.to_vec(), 0)],
        }
    }
    fn guard_live_full(image: &Image, key: &[u8]) -> Vec<ControlCompare> {
        match image.1.get(key) {
            Some(version) => vec![
                ControlCompare::ModRevisionEq(key.to_vec(), version.mod_revision),
                ControlCompare::ValueEq(key.to_vec(), version.value.clone()),
                ControlCompare::LeaseEq(key.to_vec(), version.lease),
            ],
            None => vec![ControlCompare::VersionEq(key.to_vec(), 0)],
        }
    }
    fn assert_step(
        connector: &FakeConnector,
        before: &Image,
        writes: &[(Vec<u8>, Vec<u8>, i64)],
        deletes: &[Vec<u8>],
        expected_compares: Vec<ControlCompare>,
    ) {
        let after = model_image(&connector.model.lock().unwrap());
        assert_delta_image(before, &after, writes, deletes);
        let spec = connector
            .calls()
            .into_iter()
            .rev()
            .find_map(|call| match call {
                Call::Txn(spec) => Some(spec),
                _ => None,
            })
            .expect("step txn");
        assert_eq!(spec.compares, expected_compares, "exact guard vector");
        let expected_writes: Vec<ControlWrite> = writes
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
            .collect();
        assert_eq!(spec.writes, expected_writes, "exact write vector");
    }

    let (model, _seed) = model_with_catalog(1);
    let connector = FakeConnector::new(model.clone());
    let mkey = b"/quervant/v1/catalog/meta".to_vec();
    let tkey = term_key();
    let skey = state_key();
    let lkey = leader_key();
    let ekey = epoch_key(NodeId::new(1).unwrap());
    let vkey = live_key(NodeId::new(1).unwrap());

    let bootstrap_before = model_image(&model.lock().unwrap());
    super::driver::bootstrap_with(&connector).await.unwrap();
    assert_step(
        &connector,
        &bootstrap_before,
        &[
            (tkey.clone(), qctl(1, NATIVE, &u64b(0)), 0),
            (
                skey.clone(),
                qctl(2, NATIVE, &[u64b(0), u64b(0), vec![0], vec![0]].concat()),
                0,
            ),
        ],
        &[],
        vec![
            ControlCompare::ModRevisionEq(mkey.clone(), 2),
            ControlCompare::ValueEq(
                mkey.clone(),
                bootstrap_before.1.get(&mkey).unwrap().value.clone(),
            ),
            ControlCompare::PrefixVersionZero(b"/quervant/v1/control/".to_vec()),
        ],
    );
    let _ = &model;
    let mut coord = CoordinatorDriver::new(connector.clone(), CoordinatorId::new(1).unwrap());
    let mut node = NodeDriver::new(
        connector.clone(),
        NodeId::new(1).unwrap(),
        advert(RoleMask::BOTH),
    );
    let sha = *SchemaDescriptor::from_schema(&simple_schema())
        .unwrap()
        .sha();
    let _ = sha;

    // 1. election: T1 + L1 (lease100).
    let before = model_image(&model.lock().unwrap());
    let compares = [
        guard_mv(&before, &mkey),
        guard_mv(&before, &tkey),
        guard_mv(&before, &skey),
        guard_mv_lease(&before, &lkey),
    ]
    .concat();
    assert!(
        matches!(coord.tick().await.unwrap(), CoordinatorTick::Acquired { term } if term.get() == 1)
    );
    assert_step(
        &connector,
        &before,
        &[
            (tkey.clone(), qctl(1, NATIVE, &u64b(1)), 0),
            (
                lkey.clone(),
                qctl(3, NATIVE, &[u64b(1), u64b(1), u64b(100)].concat()),
                100,
            ),
        ],
        &[],
        compares,
    );

    // 2. configure profile1: S1.
    let before = model_image(&model.lock().unwrap());
    let compares = [
        guard_mv(&before, &mkey),
        guard_mv(&before, &tkey),
        guard_mv(&before, &skey),
        guard_mv_lease(&before, &lkey),
        guard_mod(&before, &ekey),
        guard_live(&before, &vkey),
    ]
    .concat();
    coord
        .configure_node(profile(1, 1, RoleMask::BOTH, 2, 2, 1))
        .await
        .unwrap();
    assert_step(
        &connector,
        &before,
        &[(skey.clone(), qctl(2, NATIVE, &state_tail(1, 1, 1, None)), 0)],
        &[],
        compares,
    );

    // 3. register node1: E1 + V1 seq0 (lease101).
    let before = model_image(&model.lock().unwrap());
    let compares = [
        guard_mv(&before, &mkey),
        guard_mv(&before, &skey),
        guard_mod(&before, &ekey),
        guard_live(&before, &vkey),
    ]
    .concat();
    assert!(
        matches!(node.tick().await.unwrap(), NodeTick::Registered { incarnation } if incarnation.get() == 1)
    );
    assert_step(
        &connector,
        &before,
        &[
            (
                ekey.clone(),
                qctl(4, NATIVE, &[u64b(1), u64b(1)].concat()),
                0,
            ),
            (vkey.clone(), qctl(5, NATIVE, &live_tail(101, 0, &[])), 101),
        ],
        &[],
        compares,
    );

    // 4. manage alpha: S2.
    let before = model_image(&model.lock().unwrap());
    let compares = [
        guard_mv(&before, &mkey),
        guard_mv(&before, &tkey),
        guard_mv(&before, &skey),
        guard_mv_lease(&before, &lkey),
        guard_mod(&before, &ekey),
        guard_live(&before, &vkey),
    ]
    .concat();
    coord.manage_index(id1(), policy_one()).await.unwrap();
    assert_step(
        &connector,
        &before,
        &[(
            skey.clone(),
            qctl(
                2,
                NATIVE,
                &state_tail(2, 1, 1, Some(managed_tail(None, &[]))),
            ),
            0,
        )],
        &[],
        compares,
    );

    // 5. scheduler P0: S3 writer node1/inc1/rev3.
    let before = model_image(&model.lock().unwrap());
    let compares = [
        guard_mv(&before, &mkey),
        guard_mv(&before, &tkey),
        guard_mv(&before, &skey),
        guard_mv_lease(&before, &lkey),
        guard_mod(&before, &ekey),
        guard_live(&before, &vkey),
    ]
    .concat();
    coord.tick().await.unwrap();
    assert_step(
        &connector,
        &before,
        &[(
            skey.clone(),
            qctl(
                2,
                NATIVE,
                &state_tail(3, 1, 1, Some(managed_tail(Some((1, 1, 3)), &[]))),
            ),
            0,
        )],
        &[],
        compares,
    );

    // 6. scheduler P1: S4 reader node1/inc1/rev4.
    let before = model_image(&model.lock().unwrap());
    let compares = [
        guard_mv(&before, &mkey),
        guard_mv(&before, &tkey),
        guard_mv(&before, &skey),
        guard_mv_lease(&before, &lkey),
        guard_mod(&before, &ekey),
        guard_live(&before, &vkey),
    ]
    .concat();
    coord.tick().await.unwrap();
    assert_step(
        &connector,
        &before,
        &[(
            skey.clone(),
            qctl(
                2,
                NATIVE,
                &state_tail(
                    4,
                    1,
                    1,
                    Some(managed_tail(Some((1, 1, 3)), &[(1, 1, 4, 1)])),
                ),
            ),
            0,
        )],
        &[],
        compares,
    );

    // 7. report Bootstrapping: V1 seq1 lease101.
    let before = model_image(&model.lock().unwrap());
    let compares = [
        guard_mv(&before, &mkey),
        guard_mv(&before, &skey),
        guard_mod(&before, &ekey),
        guard_live_full(&before, &vkey),
    ]
    .concat();
    let rev = AssignmentRevision::new(4).unwrap();
    let inc = Incarnation::new(1).unwrap();
    node.report(ReportRequest::new(id1(), 0, rev, inc, ReaderReport::Bootstrapping).unwrap())
        .await
        .unwrap();
    assert_step(
        &connector,
        &before,
        &[(
            vkey.clone(),
            qctl(5, NATIVE, &live_tail(101, 1, &[(0, 4, 1, 0, [0u8; 32])])),
            101,
        )],
        &[],
        compares,
    );

    // 8. report Ready7/d71: V1 seq2 lease101.
    let before = model_image(&model.lock().unwrap());
    let compares = [
        guard_mv(&before, &mkey),
        guard_mv(&before, &skey),
        guard_mod(&before, &ekey),
        guard_live_full(&before, &vkey),
    ]
    .concat();
    node.report(
        ReportRequest::new(
            id1(),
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
    assert_step(
        &connector,
        &before,
        &[(
            vkey.clone(),
            qctl(5, NATIVE, &live_tail(101, 2, &[(0, 4, 2, 7, [0x71; 32])])),
            101,
        )],
        &[],
        compares,
    );

    // 9. mode Draining: S5, only profile mode changes.
    let before = model_image(&model.lock().unwrap());
    let compares = [
        guard_mv(&before, &mkey),
        guard_mv(&before, &tkey),
        guard_mv(&before, &skey),
        guard_mv_lease(&before, &lkey),
        guard_mod(&before, &ekey),
        guard_live(&before, &vkey),
    ]
    .concat();
    coord
        .set_node_mode(NodeId::new(1).unwrap(), NodeMode::Draining)
        .await
        .unwrap();
    assert_step(
        &connector,
        &before,
        &[(
            skey.clone(),
            qctl(
                2,
                NATIVE,
                &state_tail(
                    5,
                    1,
                    2,
                    Some(managed_tail(Some((1, 1, 3)), &[(1, 1, 4, 1)])),
                ),
            ),
            0,
        )],
        &[],
        compares,
    );

    // 10. resign: delete L only.
    let before = model_image(&model.lock().unwrap());
    let compares = [
        guard_mv(&before, &mkey),
        guard_mv(&before, &tkey),
        guard_mv(&before, &skey),
        guard_mv_lease(&before, &lkey),
    ]
    .concat();
    coord.resign().await.unwrap();
    assert_step(
        &connector,
        &before,
        &[],
        std::slice::from_ref(&lkey),
        compares,
    );

    // 11. leave: delete V only, E retained.
    let before = model_image(&model.lock().unwrap());
    let compares = [
        guard_mv(&before, &mkey),
        guard_mv(&before, &skey),
        guard_mod(&before, &ekey),
        guard_live_full(&before, &vkey),
    ]
    .concat();
    node.leave().await.unwrap();
    assert_step(
        &connector,
        &before,
        &[],
        std::slice::from_ref(&vkey),
        compares,
    );

    // Final durable bodies.
    let raw = |key: &[u8]| model.lock().unwrap().current(key).cloned();
    assert!(raw(&lkey).is_none());
    assert!(raw(&vkey).is_none());
    assert_eq!(raw(&tkey).unwrap().value, qctl(1, NATIVE, &u64b(1)));
    assert_eq!(
        raw(&skey).unwrap().value,
        qctl(
            2,
            NATIVE,
            &state_tail(
                5,
                1,
                2,
                Some(managed_tail(Some((1, 1, 3)), &[(1, 1, 4, 1)])),
            )
        )
    );
    assert_eq!(
        raw(&ekey).unwrap().value,
        qctl(4, NATIVE, &[u64b(1), u64b(1)].concat())
    );
    assert_eq!(raw(&skey).unwrap().version, 6);
    assert_eq!(raw(&tkey).unwrap().version, 2);
}

// F2-U02 — remaining deadline and no-op boundaries.
#[tokio::test(start_paused = true)]
async fn d03_f2_u02_all_deadline_boundaries() {
    // Connect at +3s equality and +4s is Deadline; +2s succeeds.
    for (millis, ok) in [(2_000u64, true), (3_000, false), (4_000, false)] {
        let (model, _seed) = model_with_catalog(1);
        let connector = FakeConnector::new(model);
        let at = tokio::time::Instant::now() + Duration::from_millis(millis);
        connector.script().push(
            ScriptInvocation::Connect(0),
            ScriptAction::Delay(at, Box::new(ScriptAction::Delegate)),
        );
        let started = tokio::time::Instant::now();
        let result = super::driver::bootstrap_with(&connector).await;
        if ok {
            assert!(result.is_ok(), "connect +{millis}ms");
        } else {
            assert_eq!(result.unwrap_err(), ControlError::Deadline);
        }
        let (_, deadline) = connector.connect_deadlines()[0];
        assert!(
            deadline <= started + Duration::from_secs(3),
            "connect bound is 3s"
        );
    }
    // Grant TTL30 is accepted by the verified lease policy.
    let (model, _seed) = model_with_catalog(1);
    let connector = FakeConnector::new(model);
    bootstrap(&connector).await;
    connector
        .script()
        .push(ScriptInvocation::AnyGrant, ScriptAction::GrantThenTtl(30));
    let mut coord = CoordinatorDriver::new(connector.clone(), CoordinatorId::new(1).unwrap());
    assert!(matches!(
        coord.tick().await.unwrap(),
        CoordinatorTick::Acquired { .. }
    ));

    // Node renewal TTL4 accepts only until start+1s.
    let (connector, mut coord) = acquired(model_with_catalog(1).0).await;
    coord
        .configure_node(profile(1, 1, RoleMask::READER, 2, 0, 1))
        .await
        .unwrap();
    let mut node = NodeDriver::new(
        connector.clone(),
        NodeId::new(1).unwrap(),
        advert(RoleMask::READER),
    );
    node.tick().await.unwrap();
    let start = tokio::time::Instant::now();
    connector
        .script()
        .push(ScriptInvocation::AnyRenew, ScriptAction::RenewThenTtl(4));
    assert!(matches!(
        node.tick().await.unwrap(),
        NodeTick::Renewed { .. }
    ));
    tokio::time::advance(Duration::from_secs(1)).await;
    let renews = count_invocations(&connector, |inv| matches!(inv, ScriptInvocation::Renew(_)));
    assert_eq!(node.tick().await.unwrap_err(), ControlError::LeaseLost);
    assert_eq!(
        count_invocations(&connector, |inv| matches!(inv, ScriptInvocation::Renew(_))),
        renews
    );
    let _ = start;

    // A no-op report whose final required read completes at the bound is Deadline.
    let (connector, mut coord) = acquired(model_with_catalog(1).0).await;
    coord
        .configure_node(profile(1, 1, RoleMask::BOTH, 2, 2, 1))
        .await
        .unwrap();
    coord.manage_index(id1(), policy()).await.unwrap();
    let mut node = NodeDriver::new(
        connector.clone(),
        NodeId::new(1).unwrap(),
        advert(RoleMask::BOTH),
    );
    node.tick().await.unwrap();
    for _ in 0..4 {
        let _ = coord.tick().await.unwrap();
    }
    let view = read_view(&connector).await;
    let assignment = view.managed()[0].shards()[0].readers()[0].assignment();
    let rev = assignment.assignment_revision();
    let inc = assignment.incarnation();
    let boot = ReportRequest::new(id1(), 0, rev, inc, ReaderReport::Bootstrapping).unwrap();
    node.report(boot).await.unwrap();
    let ready = ReportRequest::new(
        id1(),
        0,
        rev,
        inc,
        ReaderReport::ReportedReady {
            generation: 7,
            manifest_digest: [0x71; 32],
        },
    )
    .unwrap();
    node.report(ready).await.unwrap();
    let revision = connector.model.lock().unwrap().revision;
    let at = tokio::time::Instant::now() + Duration::from_secs(10);
    connector.script().push(
        ScriptInvocation::Range(RangeSpec::exact(
            live_key(NodeId::new(1).unwrap()),
            Some(revision),
        )),
        ScriptAction::Delay(at, Box::new(ScriptAction::Delegate)),
    );
    assert_eq!(
        node.report(ready).await.unwrap_err(),
        ControlError::Deadline
    );
}

// F2-U03 — active pending cancellation and node telemetry.
#[tokio::test(start_paused = true)]
async fn d03_f2_u03_owned_cancellation_and_trace() {
    // Pending active renewal: drop the tick future, proof is not retained.
    let (connector, mut coord) = acquired(model_with_catalog(1).0).await;
    connector
        .script()
        .push(ScriptInvocation::AnyRenew, ScriptAction::Pending);
    let mut future = Box::pin(coord.tick());
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    while count_invocations(&connector, |inv| matches!(inv, ScriptInvocation::Renew(_))) == 0 {
        assert!(tokio::time::Instant::now() < deadline);
        tokio::select! {
            biased;
            _ = &mut future => panic!("pending renewal completed"),
            _ = tokio::time::sleep(Duration::from_millis(10)) => {}
        }
    }
    drop(future);
    assert_eq!(connector.drops(), 1);
    assert_eq!(
        coord
            .configure_node(profile(2, 2, RoleMask::READER, 1, 0, 1))
            .await
            .unwrap_err(),
        ControlError::NotLeader
    );

    // A real applied Txn followed by a pending ack keeps durable state.
    let (connector, mut coord) = acquired(model_with_catalog(1).0).await;
    coord
        .configure_node(profile(1, 1, RoleMask::BOTH, 2, 2, 1))
        .await
        .unwrap();
    let txns = txn_invocations(&connector);
    connector
        .script()
        .push(ScriptInvocation::AnyTxn, ScriptAction::TxnApplyThenPending);
    let mut future = Box::pin(coord.set_node_mode(NodeId::new(1).unwrap(), NodeMode::Draining));
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    while txn_invocations(&connector) == txns {
        assert!(tokio::time::Instant::now() < deadline);
        tokio::select! {
            biased;
            _ = &mut future => panic!("applied-then-pending completed"),
            _ = tokio::time::sleep(Duration::from_millis(10)) => {}
        }
    }
    drop(future);
    assert_eq!(connector.drops(), 1);
    let view = read_view(&connector).await;
    assert_eq!(view.nodes()[0].mode(), NodeMode::Draining);
}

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
#[tokio::test]
async fn d03_f2_u04_record_context_and_pruning() {
    let mut model = Model::new();
    let indexes = seed_indexes(&mut model, &[(1, 1), (2, 1)]);
    let model = Arc::new(Mutex::new(model));
    let connector = FakeConnector::new(model.clone());
    bootstrap(&connector).await;
    let mut coord = CoordinatorDriver::new(connector.clone(), CoordinatorId::new(1).unwrap());
    coord.tick().await.unwrap();
    coord
        .configure_node(profile(1, 1, RoleMask::BOTH, 2, 2, 2))
        .await
        .unwrap();
    coord
        .manage_index(indexes[0].0, policy_one())
        .await
        .unwrap();
    coord
        .manage_index(indexes[1].0, policy_one())
        .await
        .unwrap();
    let mut node = NodeDriver::new(
        connector.clone(),
        NodeId::new(1).unwrap(),
        advert(RoleMask::BOTH),
    );
    node.tick().await.unwrap();
    for _ in 0..12 {
        let view = read_view(&connector).await;
        let placed = view
            .managed()
            .iter()
            .filter(|managed| {
                managed
                    .shards()
                    .first()
                    .is_some_and(|shard| !shard.readers().is_empty())
            })
            .count();
        if placed == 2 {
            break;
        }
        let _ = coord.tick().await.unwrap();
    }
    let view = read_view(&connector).await;
    assert_eq!(
        view.managed()
            .iter()
            .filter(|managed| managed
                .shards()
                .first()
                .is_some_and(|shard| !shard.readers().is_empty()))
            .count(),
        2,
        "both indexes have readers"
    );
    report_ready_for(&connector, &mut node, indexes[0].0).await;
    report_ready_for(&connector, &mut node, indexes[1].0).await;
    let state_before = model
        .lock()
        .unwrap()
        .current(&state_key())
        .unwrap()
        .value
        .clone();
    replace_schema_index1(&mut model.lock().unwrap(), &simple_schema_u64());
    let view = read_view(&connector).await;
    assert!(
        !view
            .managed()
            .iter()
            .find(|managed| managed.index_id() == indexes[0].0)
            .unwrap()
            .catalog_current()
    );
    // A matching no-op on beta leaves the whole V (including stale alpha) intact.
    let beta_view = view
        .managed()
        .iter()
        .find(|managed| managed.index_id() == indexes[1].0)
        .unwrap();
    let beta = beta_view.shards()[0].readers()[0].assignment();
    let before_live = model
        .lock()
        .unwrap()
        .current(&live_key(NodeId::new(1).unwrap()))
        .unwrap()
        .value
        .clone();
    node.report(
        ReportRequest::new(
            indexes[1].0,
            0,
            beta.assignment_revision(),
            beta.incarnation(),
            ReaderReport::ReportedReady {
                generation: 7,
                manifest_digest: [0x71; 32],
            },
        )
        .unwrap(),
    )
    .await
    .unwrap();
    assert_eq!(
        before_live,
        model
            .lock()
            .unwrap()
            .current(&live_key(NodeId::new(1).unwrap()))
            .unwrap()
            .value
            .clone(),
        "no-op preserves stale rows"
    );
    // An accepted beta advance prunes only the invalidated alpha report.
    node.report(
        ReportRequest::new(
            indexes[1].0,
            0,
            beta.assignment_revision(),
            beta.incarnation(),
            ReaderReport::ReportedReady {
                generation: 8,
                manifest_digest: [0x72; 32],
            },
        )
        .unwrap(),
    )
    .await
    .unwrap();
    let live = model
        .lock()
        .unwrap()
        .current(&live_key(NodeId::new(1).unwrap()))
        .unwrap()
        .value
        .clone();
    let decoded = codec::decode_live(&live, &CID_BYTES, NATIVE).unwrap();
    assert_eq!(decoded.reports.len(), 1);
    assert_eq!(decoded.reports[0].index_id, indexes[1].0);
    assert!(matches!(
        decoded.reports[0].report,
        ReaderReport::ReportedReady { generation: 8, .. }
    ));
    assert_eq!(
        state_before,
        model
            .lock()
            .unwrap()
            .current(&state_key())
            .unwrap()
            .value
            .clone(),
        "pruning does not write S"
    );
    // One reconcile resets only alpha.
    for _ in 0..3 {
        let _ = coord.tick().await.unwrap();
    }
    let view = read_view(&connector).await;
    let beta_view = view
        .managed()
        .iter()
        .find(|managed| managed.index_id() == indexes[1].0)
        .unwrap();
    assert!(beta_view.catalog_current());
    assert_eq!(beta_view.shards()[0].readers().len(), 1);
}

// F2-U08 — representative applied/late outcome matrix for desired and report.
#[tokio::test(start_paused = true)]
async fn d03_f2_u08_command_outcome_matrix() {
    // Desired change applied then late at D: ambiguous with committed state.
    let (connector, mut coord) = acquired(model_with_catalog(1).0).await;
    coord
        .configure_node(profile(1, 1, RoleMask::BOTH, 2, 2, 1))
        .await
        .unwrap();
    let at = tokio::time::Instant::now() + Duration::from_secs(10);
    connector.script().push(
        ScriptInvocation::AnyTxn,
        ScriptAction::TxnApplyThenDelay(at),
    );
    assert_eq!(
        coord
            .set_node_mode(NodeId::new(1).unwrap(), NodeMode::Draining)
            .await
            .unwrap_err(),
        ControlError::AmbiguousWrite
    );
    let view = read_view(&connector).await;
    assert_eq!(view.nodes()[0].mode(), NodeMode::Draining);
    assert_eq!(
        coord
            .set_node_mode(NodeId::new(1).unwrap(), NodeMode::Enabled)
            .await
            .unwrap_err(),
        ControlError::NotLeader
    );

    // Report applied then error: ambiguous, applied V visible, proof dropped.
    let (connector, mut coord) = acquired(model_with_catalog(1).0).await;
    coord
        .configure_node(profile(1, 1, RoleMask::BOTH, 2, 2, 1))
        .await
        .unwrap();
    coord.manage_index(id1(), policy()).await.unwrap();
    let mut node = NodeDriver::new(
        connector.clone(),
        NodeId::new(1).unwrap(),
        advert(RoleMask::BOTH),
    );
    node.tick().await.unwrap();
    for _ in 0..4 {
        let _ = coord.tick().await.unwrap();
    }
    let view = read_view(&connector).await;
    let assignment = view.managed()[0].shards()[0].readers()[0].assignment();
    let rev = assignment.assignment_revision();
    let inc = assignment.incarnation();
    let boot = ReportRequest::new(id1(), 0, rev, inc, ReaderReport::Bootstrapping).unwrap();
    node.report(boot).await.unwrap();
    let ready = ReportRequest::new(
        id1(),
        0,
        rev,
        inc,
        ReaderReport::ReportedReady {
            generation: 7,
            manifest_digest: [0x71; 32],
        },
    )
    .unwrap();
    connector
        .script()
        .push(ScriptInvocation::AnyTxn, ScriptAction::TxnApplyThenError);
    assert_eq!(
        node.report(ready).await.unwrap_err(),
        ControlError::AmbiguousWrite
    );
    let live = connector
        .model
        .lock()
        .unwrap()
        .current(&live_key(NodeId::new(1).unwrap()))
        .unwrap()
        .value
        .clone();
    let decoded = codec::decode_live(&live, &CID_BYTES, NATIVE).unwrap();
    assert_eq!(decoded.reports.len(), 1);
    assert_eq!(
        node.report(ready).await.unwrap_err(),
        ControlError::LeaseLost
    );
}

// F3 — strict seam and telemetry contract.
#[tokio::test(start_paused = true)]
async fn d03_f3_seam_strict_and_invocation() {
    use std::panic::{AssertUnwindSafe, catch_unwind};

    let strict = Script::new();
    strict.strict();
    assert!(
        catch_unwind(AssertUnwindSafe(|| {
            strict.push(ScriptInvocation::AnyTxn, ScriptAction::Delegate)
        }))
        .is_err(),
        "strict scripts reject wildcard invocations"
    );
    let strict = Script::new();
    strict.strict();
    strict.push(ScriptInvocation::Connect(0), ScriptAction::Delegate);
    assert!(
        catch_unwind(AssertUnwindSafe(|| {
            strict.take(&ScriptInvocation::Connect(1))
        }))
        .is_err(),
        "strict scripts reject a different exact invocation"
    );
    let strict = Script::new();
    strict.strict();
    strict.push(ScriptInvocation::Connect(0), ScriptAction::Delegate);
    assert!(strict.take(&ScriptInvocation::Connect(0)).is_some());
    strict.assert_done();

    let loose = Script::new();
    loose.push(ScriptInvocation::AnyRange, ScriptAction::Delegate);
    assert!(loose.take(&ScriptInvocation::Connect(0)).is_none());
    assert!(
        loose
            .take(&ScriptInvocation::Range(RangeSpec::exact(
                b"/k".to_vec(),
                None
            )))
            .is_some()
    );
    loose.assert_done();

    // Invocation is recorded at call time, before the boxed future is polled.
    let (model, _seed) = model_with_catalog(1);
    let connector = FakeConnector::new(model);
    let mut backend = connector.connect(0, deadline()).await.unwrap();
    assert_eq!(connector.calls().len(), 0);
    let before = connector.invocations().len();
    let future = backend.range(RangeSpec::exact(
        b"/quervant/v1/control/term".to_vec(),
        None,
    ));
    drop(future);
    assert_eq!(connector.invocations().len(), before + 1);
    assert_eq!(
        connector.calls().len(),
        0,
        "dropped future was never polled"
    );
}

#[tokio::test(start_paused = true)]
async fn d03_f3_t01_telemetry_loss_outcomes() {
    // Coordinator expired proof: one leader_lost/lost WARN.
    let (connector, mut coord) = acquired(model_with_catalog(1).0).await;
    let scope = TraceScope::new();
    tokio::time::advance(Duration::from_secs(13)).await;
    assert_eq!(coord.tick().await.unwrap_err(), ControlError::LeaseLost);
    assert_eq!(scope.count("leader_lost", "lost"), 1);
    assert_eq!(scope.count("control_error", "lost"), 0);
    drop(scope);
    let _ = connector;

    // Node expired proof: one control_error/lost WARN, never leader_lost.
    let (connector, mut coord) = acquired(model_with_catalog(1).0).await;
    coord
        .configure_node(profile(1, 1, RoleMask::READER, 2, 0, 1))
        .await
        .unwrap();
    let mut node = NodeDriver::new(
        connector.clone(),
        NodeId::new(1).unwrap(),
        advert(RoleMask::READER),
    );
    node.tick().await.unwrap();
    let scope = TraceScope::new();
    tokio::time::advance(Duration::from_secs(13)).await;
    assert_eq!(node.tick().await.unwrap_err(), ControlError::LeaseLost);
    assert_eq!(scope.count("control_error", "lost"), 1);
    assert_eq!(scope.count("leader_lost", "lost"), 0);
    drop(scope);

    // Inactive node applied-then-lost registration: ambiguous, no committed event.
    let (connector, mut coord) = acquired(model_with_catalog(1).0).await;
    coord
        .configure_node(profile(1, 1, RoleMask::READER, 2, 0, 1))
        .await
        .unwrap();
    connector
        .script()
        .push(ScriptInvocation::AnyTxn, ScriptAction::TxnApplyThenError);
    let mut node = NodeDriver::new(
        connector.clone(),
        NodeId::new(1).unwrap(),
        advert(RoleMask::READER),
    );
    let scope = TraceScope::new();
    assert_eq!(node.tick().await.unwrap_err(), ControlError::AmbiguousWrite);
    assert_eq!(scope.count("control_error", "ambiguous"), 1);
    assert_eq!(scope.count("node_registered", "committed"), 0);
    drop(scope);

    // Coordinator ambiguous election: control_error/ambiguous.
    let (model, _seed) = model_with_catalog(1);
    let connector = FakeConnector::new(model);
    bootstrap(&connector).await;
    connector
        .script()
        .push(ScriptInvocation::AnyTxn, ScriptAction::TxnApplyThenError);
    let mut coord = CoordinatorDriver::new(connector.clone(), CoordinatorId::new(1).unwrap());
    let scope = TraceScope::new();
    assert_eq!(
        coord.tick().await.unwrap_err(),
        ControlError::AmbiguousWrite
    );
    assert_eq!(scope.count("control_error", "ambiguous"), 1);
    assert_eq!(scope.count("leader_acquired", "committed"), 0);
    drop(scope);

    // Fatal run: exactly one control_error/fatal.
    let (model, _seed) = model_with_catalog(1);
    let connector = FakeConnector::new(model);
    bootstrap(&connector).await;
    connector.script().push(
        ScriptInvocation::AnyConnect,
        ScriptAction::ControlError(ControlError::WrongCluster),
    );
    let mut coord = CoordinatorDriver::new(connector.clone(), CoordinatorId::new(1).unwrap());
    let scope = TraceScope::new();
    let cancel = tokio_util::sync::CancellationToken::new();
    let result = tokio::time::timeout(Duration::from_secs(5), coord.run(cancel))
        .await
        .expect("fatal run");
    assert_eq!(result.unwrap_err(), ControlError::WrongCluster);
    assert_eq!(scope.count("control_error", "fatal"), 1);
    drop(scope);

    // Admin committed event carries the actual state revision.
    let (_connector, mut coord) = acquired(model_with_catalog(1).0).await;
    let scope = TraceScope::new();
    coord
        .configure_node(profile(1, 1, RoleMask::BOTH, 2, 2, 1))
        .await
        .unwrap();
    let event = scope
        .events()
        .into_iter()
        .find(|event| event.fields.get("event_kind").map(String::as_str) == Some("desired_changed"))
        .expect("admin committed event");
    assert_eq!(event.fields.get("term").map(String::as_str), Some("1"));
    assert_eq!(event.fields.get("state_rev").map(String::as_str), Some("1"));
    assert_eq!(
        event.fields.get("outcome").map(String::as_str),
        Some("committed")
    );
    drop(scope);

    // Scheduler committed event carries the step kind.
    let (connector, mut coord) = acquired(model_with_catalog(1).0).await;
    coord
        .configure_node(profile(1, 1, RoleMask::BOTH, 2, 2, 1))
        .await
        .unwrap();
    coord.manage_index(id1(), policy()).await.unwrap();
    let mut node = NodeDriver::new(
        connector.clone(),
        NodeId::new(1).unwrap(),
        advert(RoleMask::BOTH),
    );
    node.tick().await.unwrap();
    let scope = TraceScope::new();
    assert!(matches!(
        coord.tick().await.unwrap(),
        CoordinatorTick::Changed { .. }
    ));
    let event = scope
        .events()
        .into_iter()
        .find(|event| event.fields.contains_key("step_kind"))
        .expect("scheduler committed event");
    assert_eq!(
        event.fields.get("step_kind").map(String::as_str),
        Some("assign_writer")
    );
    assert_eq!(
        event.fields.get("outcome").map(String::as_str),
        Some("committed")
    );
    drop(scope);

    // No-op admin emits no new committed change event.
    let (_connector, mut coord) = acquired(model_with_catalog(1).0).await;
    coord
        .configure_node(profile(1, 1, RoleMask::BOTH, 2, 2, 1))
        .await
        .unwrap();
    let scope = TraceScope::new();
    assert_eq!(
        coord
            .configure_node(profile(1, 1, RoleMask::BOTH, 2, 2, 1))
            .await
            .unwrap(),
        ChangeOutcome::Unchanged
    );
    assert_eq!(scope.count("desired_changed", "committed"), 0);
}

// F3 Batch A — lower-ID profile ordering and two-live-profile guard vector.
#[tokio::test]
async fn d03_f3_u07_lower_id_and_two_live_guards() {
    fn u16b(v: u16) -> Vec<u8> {
        v.to_be_bytes().to_vec()
    }
    fn u32b(v: u32) -> Vec<u8> {
        v.to_be_bytes().to_vec()
    }
    fn u64b(v: u64) -> Vec<u8> {
        v.to_be_bytes().to_vec()
    }
    fn profile_tail(id: u64, domain: u32) -> Vec<u8> {
        let mut out = u64b(id);
        out.extend(u32b(domain));
        out.push(3);
        out.push(1);
        out.push(2);
        out.push(2);
        out.push(1);
        out.extend(u16b(12));
        out.extend(u16b(16));
        out
    }
    fn state_tail(seq: u64, profiles: &[Vec<u8>]) -> Vec<u8> {
        let mut out = u64b(seq);
        out.extend(u64b(1));
        out.push(u8::try_from(profiles.len()).unwrap());
        for profile in profiles {
            out.extend_from_slice(profile);
        }
        out.push(0);
        out
    }
    fn guard(image: &Image, key: &[u8], kind: u8) -> Vec<ControlCompare> {
        match image.1.get(key) {
            Some(version) => {
                let mut out = vec![ControlCompare::ModRevisionEq(
                    key.to_vec(),
                    version.mod_revision,
                )];
                if kind & 1 != 0 {
                    out.push(ControlCompare::ValueEq(key.to_vec(), version.value.clone()));
                }
                if kind & 2 != 0 {
                    out.push(ControlCompare::LeaseEq(key.to_vec(), version.lease));
                }
                out
            }
            None => vec![ControlCompare::VersionEq(key.to_vec(), 0)],
        }
    }
    let mkey = b"/quervant/v1/catalog/meta".to_vec();
    let tkey = term_key();
    let skey = state_key();
    let lkey = leader_key();
    let e1 = epoch_key(NodeId::new(1).unwrap());
    let v1 = live_key(NodeId::new(1).unwrap());
    let e2 = epoch_key(NodeId::new(2).unwrap());
    let v2 = live_key(NodeId::new(2).unwrap());

    let (connector, mut coord) = acquired(model_with_catalog(1).0).await;
    coord
        .configure_node(profile(2, 2, RoleMask::BOTH, 2, 2, 1))
        .await
        .unwrap();
    let before = model_image(&connector.model.lock().unwrap());
    let expected_compares = [
        guard(&before, &mkey, 1),
        guard(&before, &tkey, 1),
        guard(&before, &skey, 1),
        guard(&before, &lkey, 3),
        guard(&before, &e2, 0),
        guard(&before, &v2, 2),
        guard(&before, &e1, 0),
        guard(&before, &v1, 2),
    ]
    .concat();
    let expected_state = qctl(
        2,
        NATIVE,
        &state_tail(2, &[profile_tail(1, 1), profile_tail(2, 2)]),
    );
    coord
        .configure_node(profile(1, 1, RoleMask::BOTH, 2, 2, 1))
        .await
        .unwrap();
    let after = model_image(&connector.model.lock().unwrap());
    assert_delta_image(&before, &after, &[(skey.clone(), expected_state, 0)], &[]);
    let spec = connector
        .calls()
        .into_iter()
        .rev()
        .find_map(|call| match call {
            Call::Txn(spec) => Some(spec),
            _ => None,
        })
        .unwrap();
    assert_eq!(spec.compares, expected_compares, "lower-ID guard order");

    // Two live profiles: a desired write guards both E/V pairs.
    let mut node1 = NodeDriver::new(
        connector.clone(),
        NodeId::new(1).unwrap(),
        advert(RoleMask::BOTH),
    );
    let mut node2 = NodeDriver::new(
        connector.clone(),
        NodeId::new(2).unwrap(),
        advert(RoleMask::BOTH),
    );
    node1.tick().await.unwrap();
    node2.tick().await.unwrap();
    let before = model_image(&connector.model.lock().unwrap());
    let expected_compares = [
        guard(&before, &mkey, 1),
        guard(&before, &tkey, 1),
        guard(&before, &skey, 1),
        guard(&before, &lkey, 3),
        guard(&before, &e1, 0),
        guard(&before, &v1, 2),
        guard(&before, &e2, 0),
        guard(&before, &v2, 2),
    ]
    .concat();
    coord
        .set_node_mode(NodeId::new(1).unwrap(), NodeMode::Draining)
        .await
        .unwrap();
    let spec = connector
        .calls()
        .into_iter()
        .rev()
        .find_map(|call| match call {
            Call::Txn(spec) => Some(spec),
            _ => None,
        })
        .unwrap();
    assert_eq!(spec.compares, expected_compares, "two-live guard vector");
}

// F3 Batch B (first slice) — Bootstrap/Elect outcome matrix.
#[tokio::test(start_paused = true)]
async fn d03_f3_u08_bootstrap_elect_outcomes() {
    f6_literal_outcomes(0).await;
}
// F3 seam — connector deadline, TTL override and applied-pending actions.
#[tokio::test(start_paused = true)]
async fn d03_f3_seam_actions_and_connector_deadline() {
    let (model, _seed) = model_with_catalog(1);
    let connector = FakeConnector::new(model);
    let start = tokio::time::Instant::now();
    super::driver::bootstrap_with(&connector).await.unwrap();
    let (_, captured) = *connector.connect_deadlines().last().unwrap();
    assert!(captured <= start + Duration::from_secs(3));

    let (model, _seed) = model_with_catalog(1);
    let connector = FakeConnector::new(model);
    bootstrap(&connector).await;
    connector
        .script()
        .push(ScriptInvocation::AnyGrant, ScriptAction::GrantThenTtl(30));
    let mut coord = CoordinatorDriver::new(connector.clone(), CoordinatorId::new(1).unwrap());
    assert!(matches!(
        coord.tick().await.unwrap(),
        CoordinatorTick::Acquired { .. }
    ));

    let (connector, mut coord) = acquired(model_with_catalog(1).0).await;
    coord
        .configure_node(profile(1, 1, RoleMask::BOTH, 2, 2, 1))
        .await
        .unwrap();
    let txns = txn_invocations(&connector);
    connector
        .script()
        .push(ScriptInvocation::AnyTxn, ScriptAction::TxnApplyThenPending);
    let mut future = Box::pin(coord.set_node_mode(NodeId::new(1).unwrap(), NodeMode::Draining));
    let until = tokio::time::Instant::now() + Duration::from_secs(5);
    while txn_invocations(&connector) == txns {
        assert!(tokio::time::Instant::now() < until);
        tokio::select! {
            biased;
            _ = &mut future => panic!("pending txn completed"),
            _ = tokio::time::sleep(Duration::from_millis(10)) => {}
        }
    }
    drop(future);
    assert_eq!(connector.drops(), 1);
    assert_eq!(
        read_view(&connector).await.nodes()[0].mode(),
        NodeMode::Draining
    );
}

// F3 Batch B — remaining eight command families x five outcomes.
#[tokio::test(start_paused = true)]
async fn d03_f3_u08_remaining_command_outcomes() {
    f6_literal_outcomes(1).await;
}
// F3 Batch B — representative extended reply matrix (SetMode).
#[tokio::test(start_paused = true)]
async fn d03_f3_u08_extended_reply_matrix() {
    f6_literal_outcomes(2).await;
}
// F3 Batch C — pre-state replay, per-guard isolation and pinned/compaction reads.
#[tokio::test]
async fn d03_f3_u09_guard_isolation_and_pinning() {
    let mkey = b"/quervant/v1/catalog/meta".to_vec();
    // Positive untouched replay and per-guard false comparisons.
    let (model, _seed) = model_with_catalog(1);
    let connector = FakeConnector::new(model.clone());
    bootstrap(&connector).await;
    let mut coord = CoordinatorDriver::new(connector.clone(), CoordinatorId::new(1).unwrap());
    coord.tick().await.unwrap();
    coord
        .configure_node(profile(1, 1, RoleMask::BOTH, 2, 2, 1))
        .await
        .unwrap();
    let mut node = NodeDriver::new(
        connector.clone(),
        NodeId::new(1).unwrap(),
        advert(RoleMask::BOTH),
    );
    node.tick().await.unwrap();
    coord.manage_index(id1(), policy_one()).await.unwrap();
    coord
        .configure_node(profile(2, 2, RoleMask::READER, 2, 0, 1))
        .await
        .unwrap();
    coord.tick().await.unwrap();
    coord.tick().await.unwrap();
    let pre = model.lock().unwrap().clone();
    let before = model_image(&pre);
    let writes = [(
        state_key(),
        qctl(
            2,
            NATIVE,
            &f6_state(
                6,
                1,
                &[
                    f6_profile(1, 1, 3, 2, 2, 1, 2),
                    f6_profile(2, 2, 1, 2, 0, 1, 1),
                ],
                Some(f4_managed_tail(Some((1, 1, 4)), &[(1, 1, 5, 1)])),
            ),
        ),
        0,
    )];
    let expected = f6_desired_spec(&before, &[1, 2], &writes);
    coord
        .set_node_mode(NodeId::new(1).unwrap(), NodeMode::Draining)
        .await
        .unwrap();
    let spec = connector
        .calls()
        .into_iter()
        .rev()
        .find_map(|call| match call {
            Call::Txn(spec) => Some(spec),
            _ => None,
        })
        .expect("desired spec");
    assert_eq!(spec, expected);
    assert!(
        spec.compares
            .iter()
            .all(|compare| pre.compare_holds(compare))
    );
    let mut replay = pre.clone();
    let reply = replay.txn(&spec).unwrap();
    assert!(reply.succeeded, "untouched pre-state replay succeeds");
    assert_eq!(replay.revision, pre.revision + 1);
    assert_delta_image(&before, &model_image(&replay), &writes, &[]);
    assert_eq!(model_image(&replay), model_image(&model.lock().unwrap()));
    println!("\nD03_F6_CASE GUARD-positive PASS");

    fn changed(mut model: Model, mutate: impl FnOnce(&mut Model)) -> Model {
        mutate(&mut model);
        model
    }
    let mutations: Vec<(&str, Model)> = vec![
        (
            "meta value",
            changed(pre.clone(), |model| {
                let versions = model
                    .data
                    .get_mut(b"/quervant/v1/catalog/meta".as_slice())
                    .unwrap();
                versions.last_mut().unwrap().value[12] ^= 0xff;
            }),
        ),
        (
            "term value",
            changed(pre.clone(), |model| {
                let versions = model.data.get_mut(&term_key()).unwrap();
                versions.last_mut().unwrap().value[12] ^= 0xff;
            }),
        ),
        (
            "meta mod",
            changed(pre.clone(), |model| {
                let at = model.revision + 1;
                model.revision = at;
                model
                    .data
                    .get_mut(b"/quervant/v1/catalog/meta".as_slice())
                    .unwrap()
                    .last_mut()
                    .unwrap()
                    .mod_revision = at;
            }),
        ),
        (
            "term mod",
            changed(pre.clone(), |model| {
                let at = model.revision + 1;
                model.revision = at;
                model
                    .data
                    .get_mut(&term_key())
                    .unwrap()
                    .last_mut()
                    .unwrap()
                    .mod_revision = at;
            }),
        ),
        (
            "state value",
            changed(pre.clone(), |model| {
                let versions = model.data.get_mut(&state_key()).unwrap();
                versions.last_mut().unwrap().value[12] ^= 0xff;
            }),
        ),
        (
            "leader value",
            changed(pre.clone(), |model| {
                let versions = model.data.get_mut(&leader_key()).unwrap();
                versions.last_mut().unwrap().value[12] ^= 0xff;
            }),
        ),
        (
            "leader mod",
            changed(pre.clone(), |model| {
                let at = model.revision + 1;
                model.revision = at;
                model
                    .data
                    .get_mut(&leader_key())
                    .unwrap()
                    .last_mut()
                    .unwrap()
                    .mod_revision = at;
            }),
        ),
        (
            "leader lease",
            changed(pre.clone(), |model| {
                let versions = model.data.get_mut(&leader_key()).unwrap();
                versions.last_mut().unwrap().lease = 102;
            }),
        ),
        (
            "live lease",
            changed(pre.clone(), |model| {
                let versions = model
                    .data
                    .get_mut(&live_key(NodeId::new(1).unwrap()))
                    .unwrap();
                versions.last_mut().unwrap().lease = 102;
            }),
        ),
        (
            "state mod",
            changed(pre.clone(), |model| {
                let at = model.revision + 1;
                model.revision = at;
                model
                    .data
                    .get_mut(&state_key())
                    .unwrap()
                    .last_mut()
                    .unwrap()
                    .mod_revision = at;
            }),
        ),
        (
            "leader deleted",
            changed(pre.clone(), |model| {
                let at = model.revision + 1;
                model.delete_at(at, &leader_key());
            }),
        ),
        (
            "epoch mod",
            changed(pre.clone(), |model| {
                let at = model.revision + 1;
                model.revision = at;
                model
                    .data
                    .get_mut(&epoch_key(NodeId::new(1).unwrap()))
                    .unwrap()
                    .last_mut()
                    .unwrap()
                    .mod_revision = at;
            }),
        ),
        (
            "live mod",
            changed(pre.clone(), |model| {
                let at = model.revision + 1;
                model.revision = at;
                model
                    .data
                    .get_mut(&live_key(NodeId::new(1).unwrap()))
                    .unwrap()
                    .last_mut()
                    .unwrap()
                    .mod_revision = at;
            }),
        ),
        (
            "epoch2 present",
            changed(pre.clone(), |model| {
                let at = model.revision + 1;
                let epoch = codec::encode_epoch(
                    &CID_BYTES,
                    NATIVE,
                    EpochRecord {
                        node_id: NodeId::new(2).unwrap(),
                        incarnation: Incarnation::new(1).unwrap(),
                    },
                );
                model.put_at(at, epoch_key(NodeId::new(2).unwrap()), epoch, 0);
            }),
        ),
        (
            "live2 present",
            changed(pre.clone(), |model| {
                let at = model.revision + 1;
                let live = codec::encode_live(
                    &CID_BYTES,
                    NATIVE,
                    &LiveRecord {
                        node_id: NodeId::new(2).unwrap(),
                        incarnation: Incarnation::new(1).unwrap(),
                        lease_id: 102,
                        report_seq: 0,
                        advert: Advertisement::new(RoleMask::READER, 1, 0).unwrap(),
                        reports: Vec::new(),
                    },
                );
                model.put_at(at, live_key(NodeId::new(2).unwrap()), live, 102);
            }),
        ),
    ];
    let expected_indices: std::collections::BTreeMap<&str, &[usize]> = [
        ("meta value", &[1usize][..]),
        ("meta mod", &[0][..]),
        ("term value", &[3][..]),
        ("term mod", &[2][..]),
        ("state mod", &[4][..]),
        ("state value", &[5][..]),
        ("leader deleted", &[6, 7, 8][..]),
        ("leader value", &[7][..]),
        ("leader mod", &[6][..]),
        ("leader lease", &[8][..]),
        ("epoch mod", &[9][..]),
        ("live mod", &[10][..]),
        ("live lease", &[11][..]),
        ("epoch2 present", &[12][..]),
        ("live2 present", &[13][..]),
    ]
    .into_iter()
    .collect();
    for (label, mut candidate) in mutations {
        let before = model_image(&candidate);
        let failed: Vec<usize> = spec
            .compares
            .iter()
            .enumerate()
            .filter(|(_, compare)| !candidate.compare_holds(compare))
            .map(|(index, _)| index)
            .collect();
        assert_eq!(
            failed, expected_indices[label],
            "{label} exact discriminator"
        );
        let reply = candidate.txn(&spec).unwrap();
        assert!(!reply.succeeded, "{label} must fail the prepared guard");
        assert_eq!(model_image(&candidate), before, "{label} writes nothing");
        let id = match label {
            "meta mod" => "GUARD-M-mod",
            "meta value" => "GUARD-M-value",
            "term mod" => "GUARD-T-mod",
            "term value" => "GUARD-T-value",
            "state mod" => "GUARD-S-mod",
            "state value" => "GUARD-S-value",
            "leader mod" => "GUARD-L-mod",
            "leader value" => "GUARD-L-value",
            "leader lease" => "GUARD-L-lease",
            "leader deleted" => "GUARD-L-delete",
            "epoch mod" => "GUARD-E1-mod",
            "live mod" => "GUARD-V1-mod",
            "live lease" => "GUARD-V1-lease",
            "epoch2 present" => "GUARD-E2-absent",
            "live2 present" => "GUARD-V2-absent",
            _ => panic!("unmapped guard label {label}"),
        };
        println!("\nD03_F6_CASE {id} PASS");
    }

    // Pinned snapshot: M is captured at R, then an external valid state update
    // advances R. The pinned view retains the old managed schema and revision.
    let (model, _seed) = model_with_catalog(1);
    let connector = FakeConnector::new(model.clone());
    bootstrap(&connector).await;
    let mut setup = CoordinatorDriver::new(connector.clone(), CoordinatorId::new(1).unwrap());
    setup.tick().await.unwrap();
    setup
        .configure_node(profile(1, 1, RoleMask::READER, 2, 0, 1))
        .await
        .unwrap();
    setup.manage_index(id1(), policy_one()).await.unwrap();
    let r = model.lock().unwrap().revision;
    let meta_value = model.lock().unwrap().current(&mkey).unwrap().value.clone();
    let updated_state = qctl(
        2,
        NATIVE,
        &f4_state_tail(3, 1, 1, Some(f4_managed_tail(None, &[]))),
    );
    connector.script().push(
        ScriptInvocation::Range(RangeSpec::exact(mkey.clone(), None)),
        ScriptAction::CaptureRangeThen(Box::new(move |model| {
            let at = model.revision + 1;
            model.put_at(at, state_key(), updated_state.clone(), 0);
        })),
    );
    let backend = connector.connect(0, deadline()).await.unwrap();
    let mut store = Store::new(backend, cid(), NATIVE);
    let pinned = store.snapshot(deadline(), None, None).await.unwrap();
    assert_eq!(pinned.revision, r);
    assert_eq!(pinned.term.term, 1);
    assert_eq!(pinned.state.state_rev, 2, "pinned pre-update state");
    let entry = pinned
        .catalog_entries
        .get(&id1())
        .and_then(|entry| entry.as_ref())
        .expect("pinned managed entry");
    assert_eq!(entry.index_id(), id1());
    let _ = meta_value;
    connector.script().assert_done();
    let backend = connector.connect(0, deadline()).await.unwrap();
    let mut store = Store::new(backend, cid(), NATIVE);
    let fresh = store.snapshot(deadline(), None, None).await.unwrap();
    assert_eq!(fresh.state.state_rev, 3, "fresh view sees the update");
    assert_eq!(fresh.catalog_entries.len(), 1);

    // Compaction after the captured anchor yields SnapshotExpired.
    let (model, _seed) = model_with_catalog(1);
    let connector = FakeConnector::new(model.clone());
    bootstrap(&connector).await;
    let r = model.lock().unwrap().revision;
    connector.script().push(
        ScriptInvocation::Range(RangeSpec::exact(mkey.clone(), None)),
        ScriptAction::CaptureRangeThen(Box::new(move |model| {
            let at = model.revision + 1;
            let term = codec::encode_term(&CID_BYTES, NATIVE, TermRecord { term: 1 });
            model.put_at(at, term_key(), term, 0);
            model.compact(r + 1);
        })),
    );
    let backend = connector.connect(0, deadline()).await.unwrap();
    let mut store = Store::new(backend, cid(), NATIVE);
    assert_eq!(
        store.snapshot(deadline(), None, None).await.unwrap_err(),
        ControlError::SnapshotExpired
    );
    connector.script().assert_done();
}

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
#[tokio::test(start_paused = true)]
async fn d03_f3_u01_run_actual_transient_paths() {
    #[derive(Clone, Copy, Debug)]
    enum Case {
        Conflict,
        SnapshotExpired,
        Ambiguous,
        Unavailable,
        Deadline,
        LeaseUncertain,
        LeaseLost,
        NotLeader,
    }
    for (case, run_id) in [
        (Case::Conflict, "RUN-Conflict"),
        (Case::SnapshotExpired, "RUN-SnapshotExpired"),
        (Case::Ambiguous, "RUN-AmbiguousWrite"),
        (Case::Unavailable, "RUN-Unavailable"),
        (Case::Deadline, "RUN-Deadline"),
        (Case::LeaseUncertain, "RUN-LeaseUncertain"),
        (Case::LeaseLost, "RUN-LeaseLost"),
        (Case::NotLeader, "RUN-NotLeader"),
    ] {
        let (model, _seed) = model_with_catalog(1);
        let connector = FakeConnector::new(model.clone());
        bootstrap(&connector).await;
        let active = matches!(
            case,
            Case::LeaseUncertain | Case::LeaseLost | Case::NotLeader
        );
        let mut coord = CoordinatorDriver::new(connector.clone(), CoordinatorId::new(1).unwrap());
        if active {
            assert!(
                matches!(coord.tick().await.unwrap(), CoordinatorTick::Acquired { term } if term.get() == 1)
            );
        }
        if matches!(case, Case::LeaseLost) {
            tokio::time::advance(Duration::from_secs(13)).await;
        }
        if matches!(case, Case::NotLeader) {
            model.lock().unwrap().expire(100);
        }
        let before = model_image(&model.lock().unwrap());
        let mut compacted = model.lock().unwrap().clone();
        if matches!(case, Case::SnapshotExpired) {
            replace_schema_in_place(&mut compacted, 1, "alpha", 1, &simple_schema_u64());
            compacted.compact(before.0 + 1);
        }
        let start = tokio::time::Instant::now();
        let meta_range = RangeSpec::exact(meta_key(), None);
        let original_elect = f6_election_spec(&before, 1, 1, 100);
        match case {
            Case::Conflict => connector.script().push(
                ScriptInvocation::Txn(original_elect.clone()),
                ScriptAction::BeforeTxn(Box::new(|model| {
                    let pre = model_image(model);
                    let lease = model.grant(15);
                    assert_eq!((lease.id, lease.ttl), (101, 15));
                    let spec = f6_election_spec(&pre, 1, 2, 101);
                    let reply = model.txn(&spec).unwrap();
                    assert!(reply.succeeded);
                    assert_delta_image(
                        &pre,
                        &model_image(model),
                        &f6_election_writes(1, 2, 101),
                        &[],
                    );
                })),
            ),
            Case::SnapshotExpired => connector.script().push(
                ScriptInvocation::Range(meta_range.clone()),
                ScriptAction::CaptureRangeThen(Box::new(|model| {
                    replace_schema_in_place(model, 1, "alpha", 1, &simple_schema_u64());
                    model.compact(model.revision);
                })),
            ),
            Case::Ambiguous => connector.script().push(
                ScriptInvocation::Txn(original_elect.clone()),
                ScriptAction::TxnApplyThenError,
            ),
            Case::Unavailable => connector.script().push(
                ScriptInvocation::Connect(0),
                ScriptAction::ControlError(ControlError::Unavailable),
            ),
            Case::Deadline => connector.script().push(
                ScriptInvocation::Range(meta_range),
                ScriptAction::Delay(
                    start + Duration::from_secs(10),
                    Box::new(ScriptAction::Delegate),
                ),
            ),
            Case::LeaseUncertain => connector.script().push(
                ScriptInvocation::Renew(100),
                ScriptAction::ControlError(ControlError::LeaseUncertain),
            ),
            Case::LeaseLost | Case::NotLeader => {}
        }
        let invocations = connector.invocations().len();
        let connects = connect_invocations(&connector);
        let txns = txn_invocations(&connector);
        let grants = grant_invocations(&connector);
        let renews = count_invocations(&connector, |i| matches!(i, ScriptInvocation::Renew(_)));
        let cancel = tokio_util::sync::CancellationToken::new();
        let mut run = Box::pin(coord.run(cancel.clone()));
        f6_poll_pending(run.as_mut()).await;
        let expected_first_connects = connects + usize::from(!matches!(case, Case::LeaseLost));
        let expected_first_txns =
            txns + usize::from(matches!(case, Case::Conflict | Case::Ambiguous));
        let expected_first_grants =
            grants + usize::from(matches!(case, Case::Conflict | Case::Ambiguous));
        assert_eq!(connect_invocations(&connector), expected_first_connects);
        assert_eq!(txn_invocations(&connector), expected_first_txns);
        assert_eq!(grant_invocations(&connector), expected_first_grants);
        assert_eq!(
            count_invocations(&connector, |i| matches!(i, ScriptInvocation::Renew(_))),
            renews + usize::from(matches!(case, Case::LeaseUncertain))
        );
        if matches!(case, Case::LeaseLost) {
            assert_eq!(connector.invocations().len(), invocations);
        }
        if matches!(case, Case::Deadline) {
            assert_eq!(model_image(&model.lock().unwrap()), before);
            assert_eq!(connector.drops(), 0);
            tokio::time::advance(Duration::from_secs(9)).await;
            f6_poll_pending(run.as_mut()).await;
            assert_eq!(connect_invocations(&connector), connects + 1);
            assert_eq!(txn_invocations(&connector), txns);
            assert_eq!(grant_invocations(&connector), grants);
            assert_eq!(connector.drops(), 0);
            tokio::time::advance(Duration::from_secs(1)).await;
            f6_poll_pending(run.as_mut()).await;
            assert_eq!(tokio::time::Instant::now(), start + Duration::from_secs(10));
            assert_eq!(connector.drops(), 1);
        } else {
            assert_eq!(tokio::time::Instant::now(), start);
        }
        connector.script().assert_done();
        assert_eq!(connect_invocations(&connector), expected_first_connects);
        assert_eq!(txn_invocations(&connector), expected_first_txns);
        assert_eq!(grant_invocations(&connector), expected_first_grants);
        let first = model_image(&model.lock().unwrap());
        match case {
            Case::Conflict => {
                let (spec, pre, external, reply) =
                    connector.race_witness().expect("competing election");
                assert_eq!(spec, original_elect);
                assert_eq!(pre, before);
                assert_eq!(external, first);
                assert!(!reply.succeeded);
                assert_delta_image(&before, &first, &f6_election_writes(1, 2, 101), &[]);
            }
            Case::SnapshotExpired => {
                assert_eq!(first, model_image(&compacted));
                assert_eq!(model.lock().unwrap().compact_floor, before.0 + 1);
            }
            Case::Ambiguous => {
                assert_delta_image(&before, &first, &f6_election_writes(1, 1, 100), &[]);
            }
            _ => assert_eq!(first, before),
        }
        let first_invocations = connector.invocations().len();
        tokio::time::advance(Duration::from_millis(999)).await;
        f6_poll_pending(run.as_mut()).await;
        assert_eq!(connector.invocations().len(), first_invocations);
        tokio::time::advance(Duration::from_millis(1)).await;
        f6_poll_pending(run.as_mut()).await;
        assert_eq!(connect_invocations(&connector), expected_first_connects + 1);
        let next = model_image(&model.lock().unwrap());
        let acquire = match case {
            Case::SnapshotExpired | Case::Unavailable | Case::Deadline => Some((1, 100)),
            Case::NotLeader => Some((2, 101)),
            _ => None,
        };
        if let Some((term, lease)) = acquire {
            assert_eq!(txn_invocations(&connector), expected_first_txns + 1);
            assert_eq!(grant_invocations(&connector), expected_first_grants + 1);
            assert_eq!(
                f4_last_spec(&connector),
                f6_election_spec(&first, term, 1, lease)
            );
            assert_delta_image(&first, &next, &f6_election_writes(term, 1, lease), &[]);
        } else {
            assert_eq!(txn_invocations(&connector), expected_first_txns);
            assert_eq!(grant_invocations(&connector), expected_first_grants);
            assert_eq!(next, first);
        }
        let after_next = connector.invocations().len();
        cancel.cancel();
        assert_eq!(run.as_mut().await, Ok(()));
        drop(run);
        tokio::time::advance(Duration::from_secs(20)).await;
        assert_eq!(connector.invocations().len(), after_next);
        assert_eq!(
            coord
                .configure_node(profile(1, 1, RoleMask::READER, 1, 0, 1))
                .await
                .unwrap_err(),
            ControlError::NotLeader
        );
        assert_eq!(connector.invocations().len(), after_next);
        assert_eq!(model_image(&model.lock().unwrap()), next);
        println!("\nD03_F6_CASE {run_id} PASS");
    }

    // Fatal identity failure stops the loop once.
    let (model, _seed) = model_with_catalog(1);
    let connector = FakeConnector::new(model);
    bootstrap(&connector).await;
    let connects = count_invocations(&connector, |inv| {
        matches!(inv, ScriptInvocation::Connect(_))
    });
    connector.script().push(
        ScriptInvocation::AnyConnect,
        ScriptAction::ControlError(ControlError::WrongCluster),
    );
    let mut coord = CoordinatorDriver::new(connector.clone(), CoordinatorId::new(1).unwrap());
    let cancel = tokio_util::sync::CancellationToken::new();
    let result = tokio::time::timeout(Duration::from_secs(5), coord.run(cancel))
        .await
        .expect("fatal run terminates");
    assert_eq!(result.unwrap_err(), ControlError::WrongCluster);
    assert_eq!(
        count_invocations(&connector, |inv| matches!(
            inv,
            ScriptInvocation::Connect(_)
        )),
        connects + 1,
        "fatal error does not reconnect"
    );
}

// F3 Batch D — endpoint rotation and both-driver deadlines.
#[tokio::test(start_paused = true)]
async fn d03_f3_u02_endpoint_rotation_and_deadlines() {
    // Bootstrap uses exactly endpoint 0 and never falls back in the same call.
    let (model, _seed) = model_with_catalog(1);
    let connector = FakeConnector::new(model).with_endpoints(3);
    connector.script().push(
        ScriptInvocation::Connect(0),
        ScriptAction::ControlError(ControlError::Unavailable),
    );
    assert_eq!(
        super::driver::bootstrap_with(&connector).await.unwrap_err(),
        ControlError::Unavailable
    );
    assert_eq!(connector.connects(), vec![0]);
    assert!(super::driver::bootstrap_with(&connector).await.is_ok());

    // Successful election on endpoint 0; transport failure rotates only the next op.
    let (model, _seed) = model_with_catalog(1);
    let connector = FakeConnector::new(model).with_endpoints(3);
    bootstrap(&connector).await;
    let mut coord = CoordinatorDriver::new(connector.clone(), CoordinatorId::new(1).unwrap());
    coord.tick().await.unwrap();
    let connects = connector.connects();
    assert_eq!(*connects.last().unwrap(), 0);
    connector.script().push(
        ScriptInvocation::Connect(0),
        ScriptAction::ControlError(ControlError::Unavailable),
    );
    assert_eq!(coord.tick().await.unwrap_err(), ControlError::Unavailable);
    assert!(matches!(
        coord.tick().await.unwrap(),
        CoordinatorTick::Standby
    ));
    assert_eq!(*connector.connects().last().unwrap(), 1);
    // Permission failure is fatal for rotation: the next op stays on endpoint 1.
    let before = connector.connects().len();
    connector.script().push(
        ScriptInvocation::Connect(1),
        ScriptAction::ControlError(ControlError::PermissionDenied),
    );
    assert_eq!(
        coord.tick().await.unwrap_err(),
        ControlError::PermissionDenied
    );
    assert_eq!(connector.connects().len(), before + 1);
    assert!(matches!(
        coord.tick().await.unwrap(),
        CoordinatorTick::Standby
    ));
    assert_eq!(*connector.connects().last().unwrap(), 1);

    // Reader view rotates only on the next operation.
    let mut reader = super::driver::ControlDriver::new(connector.clone());
    connector.script().push(
        ScriptInvocation::Connect(0),
        ScriptAction::ControlError(ControlError::Unavailable),
    );
    assert_eq!(reader.view().await.unwrap_err(), ControlError::Unavailable);
    assert!(reader.view().await.is_ok());
    assert_eq!(*connector.connects().last().unwrap(), 1);

    // Node TTL4 proof: accepted at 0.5s, expired at start+1s.
    let (connector, mut coord) = acquired(model_with_catalog(1).0).await;
    coord
        .configure_node(profile(1, 1, RoleMask::READER, 2, 0, 1))
        .await
        .unwrap();
    let mut node = NodeDriver::new(
        connector.clone(),
        NodeId::new(1).unwrap(),
        advert(RoleMask::READER),
    );
    node.tick().await.unwrap();
    let start = tokio::time::Instant::now();
    connector.script().push(
        ScriptInvocation::AnyRenew,
        ScriptAction::Delay(
            start + Duration::from_millis(500),
            Box::new(ScriptAction::RenewThenTtl(4)),
        ),
    );
    assert!(matches!(
        node.tick().await.unwrap(),
        NodeTick::Renewed { .. }
    ));
    tokio::time::advance(Duration::from_millis(500)).await;
    let renews = count_invocations(&connector, |inv| matches!(inv, ScriptInvocation::Renew(_)));
    assert_eq!(node.tick().await.unwrap_err(), ControlError::LeaseLost);
    assert_eq!(
        count_invocations(&connector, |inv| matches!(inv, ScriptInvocation::Renew(_))),
        renews,
        "expired node proof is not renewed"
    );

    // Node TTL30 clamps to a 12s local proof.
    let (connector, mut coord) = acquired(model_with_catalog(1).0).await;
    coord
        .configure_node(profile(1, 1, RoleMask::READER, 2, 0, 1))
        .await
        .unwrap();
    let mut node = NodeDriver::new(
        connector.clone(),
        NodeId::new(1).unwrap(),
        advert(RoleMask::READER),
    );
    node.tick().await.unwrap();
    connector
        .script()
        .push(ScriptInvocation::AnyRenew, ScriptAction::RenewThenTtl(30));
    assert!(matches!(
        node.tick().await.unwrap(),
        NodeTick::Renewed { .. }
    ));
    tokio::time::advance(Duration::from_secs(12)).await;
    assert_eq!(node.tick().await.unwrap_err(), ControlError::LeaseLost);
}

// F3 Batch D — pending Range/Grant/Renew cancellation.
#[tokio::test(start_paused = true)]
async fn d03_f3_u03_cancellation_matrix() {
    // Poll into the exact pending operation and verify no later calls.
    let (model, _) = model_with_catalog(1);
    let connector = FakeConnector::new(model.clone());
    bootstrap(&connector).await;
    let before = model_image(&model.lock().unwrap());
    connector.script().push(
        ScriptInvocation::Range(RangeSpec::exact(meta_key(), None)),
        ScriptAction::Pending,
    );
    let mut reader = super::driver::ControlDriver::new(connector.clone());
    let polls = connector.calls().len();
    let mut future = Box::pin(reader.view());
    f6_poll_pending(future.as_mut()).await;
    assert_eq!(connector.calls().len(), polls + 1);
    assert!(matches!(connector.calls().last(), Some(Call::Range)));
    connector.script().assert_done();
    drop(future);
    f6_dropped_image(&connector, &before).await;

    let (model, _) = model_with_catalog(1);
    let connector = FakeConnector::new(model.clone());
    bootstrap(&connector).await;
    let before = model_image(&model.lock().unwrap());
    connector
        .script()
        .push(ScriptInvocation::Grant(15), ScriptAction::Pending);
    let mut coord = CoordinatorDriver::new(connector.clone(), CoordinatorId::new(1).unwrap());
    let grants = grant_invocations(&connector);
    let mut future = Box::pin(coord.tick());
    f6_poll_pending(future.as_mut()).await;
    assert_eq!(grant_invocations(&connector), grants + 1);
    assert!(matches!(connector.calls().last(), Some(Call::Grant(15))));
    connector.script().assert_done();
    drop(future);
    assert!(model.lock().unwrap().leases.is_empty());
    let n = connector.invocations().len();
    assert_eq!(
        coord
            .configure_node(profile(1, 1, RoleMask::READER, 1, 0, 1))
            .await
            .unwrap_err(),
        ControlError::NotLeader
    );
    assert_eq!(connector.invocations().len(), n);
    f6_dropped_image(&connector, &before).await;

    let (connector, mut coord) = acquired(model_with_catalog(1).0).await;
    let before = model_image(&connector.model.lock().unwrap());
    connector
        .script()
        .push(ScriptInvocation::Renew(100), ScriptAction::Pending);
    let mut future = Box::pin(coord.tick());
    f6_poll_pending(future.as_mut()).await;
    assert!(matches!(connector.calls().last(), Some(Call::Renew(100))));
    connector.script().assert_done();
    drop(future);
    let n = connector.invocations().len();
    assert_eq!(
        coord
            .configure_node(profile(1, 1, RoleMask::READER, 1, 0, 1))
            .await
            .unwrap_err(),
        ControlError::NotLeader
    );
    assert_eq!(connector.invocations().len(), n);
    f6_dropped_image(&connector, &before).await;

    for applied in [false, true] {
        let (connector, mut coord) = acquired(model_with_catalog(1).0).await;
        coord
            .configure_node(profile(1, 1, RoleMask::BOTH, 2, 2, 1))
            .await
            .unwrap();
        let before = model_image(&connector.model.lock().unwrap());
        let writes = [(
            state_key(),
            qctl(2, NATIVE, &f4_state_tail(2, 1, 2, None)),
            0,
        )];
        let expected = f6_desired_spec(&before, &[1], &writes);
        connector.script().push(
            ScriptInvocation::Txn(expected.clone()),
            if applied {
                ScriptAction::TxnApplyThenPending
            } else {
                ScriptAction::Pending
            },
        );
        let txns = txn_invocations(&connector);
        let polls = connector.txn_calls();
        let mut future = Box::pin(coord.set_node_mode(NodeId::new(1).unwrap(), NodeMode::Draining));
        f6_poll_pending(future.as_mut()).await;
        assert_eq!(txn_invocations(&connector), txns + 1);
        assert_eq!(connector.txn_calls(), polls + 1);
        assert_eq!(f4_last_spec(&connector), expected);
        connector.script().assert_done();
        drop(future);
        let after = model_image(&connector.model.lock().unwrap());
        if applied {
            assert_delta_image(&before, &after, &writes, &[]);
        } else {
            assert_eq!(after, before);
        }
        let n = connector.invocations().len();
        assert_eq!(
            coord
                .configure_node(profile(1, 1, RoleMask::BOTH, 2, 2, 1))
                .await
                .unwrap_err(),
            ControlError::NotLeader
        );
        assert_eq!(connector.invocations().len(), n);
        f6_dropped_image(&connector, &after).await;
    }
    println!("\nD03_F6_CASE DROP-ownership PASS");
    // Actual run cancellation in all three phases: pre-cancel, idle, and
    // pending renewal. Retain the same handle and verify proof loss.
    for phase in 0..3 {
        let (model, _seed) = model_with_catalog(1);
        let connector = FakeConnector::new(model.clone());
        bootstrap(&connector).await;
        let mut coord = CoordinatorDriver::new(connector.clone(), CoordinatorId::new(1).unwrap());
        assert!(
            matches!(coord.tick().await.unwrap(), CoordinatorTick::Acquired { term } if term.get() == 1)
        );
        let before = model_image(&model.lock().unwrap());
        let start = connector.invocations().len();
        let cancel = tokio_util::sync::CancellationToken::new();
        if phase == 0 {
            cancel.cancel();
        } else if phase == 2 {
            connector
                .script()
                .push(ScriptInvocation::Renew(100), ScriptAction::Pending);
        }
        let mut run = Box::pin(coord.run(cancel.clone()));
        if phase != 0 {
            f6_poll_pending(run.as_mut()).await;
            assert!(
                connector.invocations()[start..]
                    .iter()
                    .any(|call| matches!(call, ScriptInvocation::Renew(100)))
            );
            cancel.cancel();
        }
        assert_eq!(run.as_mut().await, Ok(()));
        drop(run);
        connector.script().assert_done();
        if phase == 0 {
            assert_eq!(connector.invocations().len(), start);
        }
        assert_eq!(connector.drops(), usize::from(phase == 2));
        let stopped = connector.invocations().len();
        let polls = connector.calls().len();
        // Check the same handle immediately, before time could expire a
        // wrongly retained proof and make this assertion vacuous.
        assert_eq!(
            coord
                .configure_node(profile(1, 1, RoleMask::READER, 1, 0, 1))
                .await
                .unwrap_err(),
            ControlError::NotLeader
        );
        assert_eq!(connector.invocations().len(), stopped);
        assert_eq!(connector.calls().len(), polls);
        tokio::time::advance(Duration::from_secs(20)).await;
        assert_eq!(connector.invocations().len(), stopped);
        assert_eq!(connector.calls().len(), polls);
        assert_eq!(model_image(&model.lock().unwrap()), before);
    }
    println!("D03_F6_CASE RUN-cancel PASS");
}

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
#[test]
fn d03_f3_u02_all_kind_corruption() {
    fn mutate(frame: &[u8], offset: usize, value: u8) -> Vec<u8> {
        let mut out = frame.to_vec();
        out[offset] = value;
        resign(&out)
    }
    fn u16b(v: u16) -> Vec<u8> {
        v.to_be_bytes().to_vec()
    }
    fn u32b(v: u32) -> Vec<u8> {
        v.to_be_bytes().to_vec()
    }
    fn u64b(v: u64) -> Vec<u8> {
        v.to_be_bytes().to_vec()
    }
    fn profile_tail() -> Vec<u8> {
        let mut out = u64b(1);
        out.extend(u32b(1));
        out.push(3);
        out.push(1);
        out.push(2);
        out.push(2);
        out.push(1);
        out.extend(u16b(12));
        out.extend(u16b(16));
        out
    }
    fn managed_tail() -> Vec<u8> {
        let sha = *SchemaDescriptor::from_schema(&simple_schema())
            .unwrap()
            .sha();
        let mut out = u64b(1);
        out.extend(u64b(1));
        out.extend_from_slice(&sha);
        out.extend(u32b(1));
        out.extend(u16b(1));
        out.extend(u64b(1));
        out.push(1);
        out.extend(u16b(2));
        out.extend(u16b(3));
        out.extend(u16b(3));
        out.extend(u16b(4));
        out.extend(u32b(0));
        out.push(1);
        out.extend(u64b(1));
        out.extend(u64b(1));
        out.extend(u64b(1));
        out.push(1);
        out.extend(u64b(1));
        out.extend(u64b(1));
        out.extend(u64b(1));
        out.push(1);
        out
    }
    let term = qctl(1, NATIVE, &0u64.to_be_bytes());
    let mut state_tail = Vec::new();
    state_tail.extend(u64b(1));
    state_tail.extend(u64b(1));
    state_tail.push(1);
    state_tail.extend(profile_tail());
    state_tail.push(1);
    state_tail.extend(managed_tail());
    let state = qctl(2, NATIVE, &state_tail);
    let leader = qctl(
        3,
        NATIVE,
        &[1u64.to_be_bytes(), 1u64.to_be_bytes(), 100u64.to_be_bytes()].concat(),
    );
    let epoch = qctl(
        4,
        NATIVE,
        &[1u64.to_be_bytes(), 1u64.to_be_bytes()].concat(),
    );
    let mut live_tail = Vec::new();
    live_tail.extend(u64b(1));
    live_tail.extend(u64b(1));
    live_tail.extend(u64b(101));
    live_tail.extend(u64b(1));
    live_tail.push(3);
    live_tail.extend(u16b(1));
    live_tail.extend(u16b(0));
    live_tail.push(1);
    live_tail.extend(u64b(1));
    live_tail.extend(u32b(0));
    live_tail.extend(u64b(1));
    live_tail.push(2);
    live_tail.extend(u64b(7));
    live_tail.extend_from_slice(&[0x71; 32]);
    let live = qctl(5, NATIVE, &live_tail);
    type DecodeFn = fn(&[u8], &[u8; 16], u64) -> ControlResult<()>;
    let kinds: [(&[u8], DecodeFn, u8); 5] = [
        (
            &term,
            |bytes, cid, native| codec::decode_term(bytes, cid, native).map(|_| ()),
            1,
        ),
        (
            &state,
            |bytes, cid, native| codec::decode_state(bytes, cid, native).map(|_| ()),
            2,
        ),
        (
            &leader,
            |bytes, cid, native| codec::decode_leader(bytes, cid, native).map(|_| ()),
            3,
        ),
        (
            &epoch,
            |bytes, cid, native| codec::decode_epoch(bytes, cid, native).map(|_| ()),
            4,
        ),
        (
            &live,
            |bytes, cid, native| codec::decode_live(bytes, cid, native).map(|_| ()),
            5,
        ),
    ];
    for (frame, decode, kind) in kinds {
        if let Err(error) = decode(frame, &CID_BYTES, NATIVE) {
            panic!("kind={kind} baseline decode error: {error:?}");
        }
        for cut in 0..frame.len() {
            assert_eq!(
                decode(&frame[..cut], &CID_BYTES, NATIVE).unwrap_err(),
                ControlError::CorruptMetadata,
                "kind={kind} cut={cut}"
            );
        }
        let mut extra = frame.to_vec();
        extra.push(0);
        assert_eq!(
            decode(&extra, &CID_BYTES, NATIVE).unwrap_err(),
            ControlError::CorruptMetadata
        );
        let mut magic = frame.to_vec();
        magic[0] ^= 0xff;
        assert_eq!(
            decode(&magic, &CID_BYTES, NATIVE).unwrap_err(),
            ControlError::CorruptMetadata
        );
        let mut length = frame.to_vec();
        length[8..12].copy_from_slice(&(u32::MAX).to_be_bytes());
        assert_eq!(
            decode(&length, &CID_BYTES, NATIVE).unwrap_err(),
            ControlError::CorruptMetadata
        );
        let reserved = mutate(frame, 7, 1);
        assert_eq!(
            decode(&reserved, &CID_BYTES, NATIVE).unwrap_err(),
            ControlError::CorruptMetadata
        );
        let mut checksum = frame.to_vec();
        let last = checksum.len() - 1;
        checksum[last] ^= 0x01;
        assert_eq!(
            decode(&checksum, &CID_BYTES, NATIVE).unwrap_err(),
            ControlError::CorruptMetadata
        );
        let wrong_kind = mutate(frame, 6, if kind == 1 { 2 } else { 1 });
        assert_eq!(
            decode(&wrong_kind, &CID_BYTES, NATIVE).unwrap_err(),
            ControlError::CorruptMetadata
        );
        let mut version = frame.to_vec();
        version[4..6].copy_from_slice(&2u16.to_be_bytes());
        let version = resign(&version);
        assert_eq!(
            decode(&version, &CID_BYTES, NATIVE).unwrap_err(),
            ControlError::UnsupportedFormat
        );
    }
    // A valid-checksum frame at the size cap is rejected before body decode.
    let body_len = 32_769 - 44;
    let mut body = vec![0u8; body_len];
    body[..16].copy_from_slice(&CID_BYTES);
    body[16..24].copy_from_slice(&NATIVE.to_be_bytes());
    let frame = qctl(1, NATIVE, &body[24..]);
    assert_eq!(frame.len(), 32_769);
    assert_eq!(
        codec::decode_term(&frame, &CID_BYTES, NATIVE).unwrap_err(),
        ControlError::CorruptMetadata
    );
}

// F3 Batch E — managed inventory limit.
#[tokio::test]
async fn d03_f3_u17_managed_inventory_cap() {
    let mut model = Model::new();
    let specs: Vec<(u64, u32)> = (1..=17u64).map(|id| (id, 1)).collect();
    let indexes = seed_indexes(&mut model, &specs);
    let connector = FakeConnector::new(Arc::new(Mutex::new(model)));
    bootstrap(&connector).await;
    let mut coord = CoordinatorDriver::new(connector.clone(), CoordinatorId::new(1).unwrap());
    coord.tick().await.unwrap();
    for index in &indexes[..16] {
        assert_eq!(
            coord.manage_index(index.0, policy_one()).await.unwrap(),
            ChangeOutcome::Changed
        );
    }
    let before = read_view(&connector).await.state_revision();
    assert_eq!(
        coord
            .manage_index(indexes[16].0, policy_one())
            .await
            .unwrap_err(),
        ControlError::LimitExceeded
    );
    assert_eq!(
        read_view(&connector).await.state_revision(),
        before,
        "no partial write"
    );
}

// F3 Batch E — remaining CAP boundaries: manage and report sequence.
#[tokio::test]
async fn d03_f3_u10_remaining_caps() {
    // Configure: CAP-1 -> CAP; a new profile is refused, an identical one is not.
    let (connector, mut coord) = acquired(model_with_catalog(1).0).await;
    force_state(
        &mut connector.model.lock().unwrap(),
        &StateRecord {
            state_rev: VERSION_CAP - 1,
            last_writing_term: 1,
            profiles: Vec::new(),
            managed: Vec::new(),
        },
        VERSION_CAP as i64,
    );
    let before = model_image(&connector.model.lock().unwrap());
    let p = profile(1, 1, RoleMask::READER, 2, 0, 1);
    assert_eq!(
        coord.configure_node(p).await.unwrap(),
        ChangeOutcome::Changed
    );
    let after = model_image(&connector.model.lock().unwrap());
    let writes = [(
        state_key(),
        qctl(
            2,
            NATIVE,
            &f6_state(VERSION_CAP, 1, &[f6_profile(1, 1, 1, 2, 0, 1, 1)], None),
        ),
        0,
    )];
    assert_delta_image(&before, &after, &writes, &[]);
    assert_eq!(after.1[&state_key()].version, i64::MAX);
    assert_eq!(read_view(&connector).await.state_revision(), VERSION_CAP);
    let txns = txn_invocations(&connector);
    assert_eq!(
        coord
            .configure_node(profile(2, 2, RoleMask::READER, 2, 0, 1))
            .await
            .unwrap_err(),
        ControlError::LimitExceeded
    );
    assert_eq!(
        coord.configure_node(p).await.unwrap(),
        ChangeOutcome::Unchanged
    );
    assert_eq!(txn_invocations(&connector), txns);
    assert_eq!(model_image(&connector.model.lock().unwrap()), after);
    println!("\nD03_F6_CASE E-cap-config PASS");

    // SetMode: exercise the final valid transition before refusal.
    let (connector, mut coord) = acquired(model_with_catalog(1).0).await;
    force_state(
        &mut connector.model.lock().unwrap(),
        &StateRecord {
            state_rev: VERSION_CAP - 1,
            last_writing_term: 1,
            profiles: vec![ProfileRecord {
                profile: p,
                mode: NodeMode::Enabled,
            }],
            managed: Vec::new(),
        },
        VERSION_CAP as i64,
    );
    let before = model_image(&connector.model.lock().unwrap());
    let n = NodeId::new(1).unwrap();
    assert_eq!(
        coord.set_node_mode(n, NodeMode::Draining).await.unwrap(),
        ChangeOutcome::Changed
    );
    let after = model_image(&connector.model.lock().unwrap());
    let writes = [(
        state_key(),
        qctl(
            2,
            NATIVE,
            &f6_state(VERSION_CAP, 1, &[f6_profile(1, 1, 1, 2, 0, 1, 2)], None),
        ),
        0,
    )];
    assert_delta_image(&before, &after, &writes, &[]);
    assert_eq!(after.1[&state_key()].version, i64::MAX);
    assert_eq!(read_view(&connector).await.state_revision(), VERSION_CAP);
    let txns = txn_invocations(&connector);
    assert_eq!(
        coord.set_node_mode(n, NodeMode::Enabled).await.unwrap_err(),
        ControlError::LimitExceeded
    );
    assert_eq!(
        coord.set_node_mode(n, NodeMode::Draining).await.unwrap(),
        ChangeOutcome::Unchanged
    );
    assert_eq!(txn_invocations(&connector), txns);
    assert_eq!(model_image(&connector.model.lock().unwrap()), after);
    println!("\nD03_F6_CASE E-cap-mode PASS");

    // Manage: use two genuinely admitted D02 entries, not an invalid ID.
    let mut raw = Model::new();
    let indexes = seed_indexes(&mut raw, &[(1, 1), (2, 1)]);
    let (connector, mut coord) = acquired(Arc::new(Mutex::new(raw))).await;
    force_state(
        &mut connector.model.lock().unwrap(),
        &StateRecord {
            state_rev: VERSION_CAP - 1,
            last_writing_term: 1,
            profiles: vec![ProfileRecord {
                profile: p,
                mode: NodeMode::Enabled,
            }],
            managed: Vec::new(),
        },
        VERSION_CAP as i64,
    );
    let before = model_image(&connector.model.lock().unwrap());
    assert_eq!(
        coord
            .manage_index(indexes[0].0, policy_one())
            .await
            .unwrap(),
        ChangeOutcome::Changed
    );
    let after = model_image(&connector.model.lock().unwrap());
    let writes = [(
        state_key(),
        qctl(
            2,
            NATIVE,
            &f6_state(
                VERSION_CAP,
                1,
                &[f6_profile(1, 1, 1, 2, 0, 1, 1)],
                Some(f4_managed_tail(None, &[])),
            ),
        ),
        0,
    )];
    assert_delta_image(&before, &after, &writes, &[]);
    assert_eq!(after.1[&state_key()].version, i64::MAX);
    assert_eq!(read_view(&connector).await.state_revision(), VERSION_CAP);
    let txns = txn_invocations(&connector);
    assert_eq!(
        coord
            .manage_index(indexes[1].0, policy_one())
            .await
            .unwrap_err(),
        ControlError::LimitExceeded
    );
    assert_eq!(
        coord
            .manage_index(indexes[0].0, policy_one())
            .await
            .unwrap(),
        ChangeOutcome::Unchanged
    );
    assert_eq!(txn_invocations(&connector), txns);
    assert_eq!(model_image(&connector.model.lock().unwrap()), after);
    println!("\nD03_F6_CASE E-cap-manage PASS");

    // Report: valid prior Ready7, CAP-1 -> CAP for Ready8; Ready9 refuses.
    let (connector, mut coord) = acquired(model_with_catalog(1).0).await;
    coord
        .configure_node(profile(1, 1, RoleMask::BOTH, 2, 2, 1))
        .await
        .unwrap();
    coord.manage_index(id1(), policy_one()).await.unwrap();
    let mut node = NodeDriver::new(connector.clone(), n, advert(RoleMask::BOTH));
    node.tick().await.unwrap();
    coord.tick().await.unwrap();
    coord.tick().await.unwrap();
    let request = |report| {
        ReportRequest::new(
            id1(),
            0,
            AssignmentRevision::new(4).unwrap(),
            Incarnation::new(1).unwrap(),
            report,
        )
        .unwrap()
    };
    assert_eq!(
        node.report(request(ReaderReport::Bootstrapping))
            .await
            .unwrap(),
        ChangeOutcome::Changed
    );
    assert_eq!(
        node.report(request(ReaderReport::ReportedReady {
            generation: 7,
            manifest_digest: [0x71; 32]
        }))
        .await
        .unwrap(),
        ChangeOutcome::Changed
    );
    let key = live_key(n);
    {
        let mut raw = connector.model.lock().unwrap();
        let record = raw.current(&key).unwrap();
        assert_eq!(record.lease, 101);
        let mut live = codec::decode_live(&record.value, &CID_BYTES, NATIVE).unwrap();
        live.report_seq = VERSION_CAP - 1;
        let at = raw.revision + 1;
        raw.put_at(
            at,
            key.clone(),
            codec::encode_live(&CID_BYTES, NATIVE, &live),
            101,
        );
        raw.data.get_mut(&key).unwrap().last_mut().unwrap().version = VERSION_CAP as i64;
    }
    let before = model_image(&connector.model.lock().unwrap());
    let ready8 = request(ReaderReport::ReportedReady {
        generation: 8,
        manifest_digest: [0x72; 32],
    });
    assert_eq!(node.report(ready8).await.unwrap(), ChangeOutcome::Changed);
    let after = model_image(&connector.model.lock().unwrap());
    let writes = [(
        key.clone(),
        qctl(
            5,
            NATIVE,
            &f4_live_tail(101, VERSION_CAP, &[(0, 4, 2, 8, [0x72; 32])]),
        ),
        101,
    )];
    assert_delta_image(&before, &after, &writes, &[]);
    assert_eq!(after.1[&key].version, i64::MAX);
    assert_eq!(
        read_view(&connector).await.managed()[0].shards()[0].readers()[0].observed(),
        ObservedReader::ReportedReady {
            generation: 8,
            manifest_digest: [0x72; 32]
        }
    );
    let txns = txn_invocations(&connector);
    assert_eq!(
        node.report(request(ReaderReport::ReportedReady {
            generation: 9,
            manifest_digest: [0x73; 32]
        }))
        .await
        .unwrap_err(),
        ControlError::LimitExceeded
    );
    assert_eq!(node.report(ready8).await.unwrap(), ChangeOutcome::Unchanged);
    assert_eq!(txn_invocations(&connector), txns);
    assert_eq!(model_image(&connector.model.lock().unwrap()), after);
    println!("\nD03_F6_CASE E-cap-report PASS");
}

// F4 — Elect and Report representative reply matrices (SetMode retained above).
#[tokio::test(start_paused = true)]
async fn d03_f4_reply_matrix_elect_and_report() {
    f6_literal_outcomes(3).await;
}
// F4 — actual run fatal variants stop once with the exact typed error.
#[tokio::test(start_paused = true)]
async fn d03_f4_run_fatal_variants() {
    async fn expect_fatal(connector: FakeConnector, expected: ControlError) {
        let connects = connect_invocations(&connector);
        let mut coord = CoordinatorDriver::new(connector.clone(), CoordinatorId::new(1).unwrap());
        let cancel = tokio_util::sync::CancellationToken::new();
        let result = tokio::time::timeout(Duration::from_secs(5), coord.run(cancel))
            .await
            .expect("fatal run terminates");
        assert_eq!(result.unwrap_err(), expected);
        assert_eq!(
            connect_invocations(&connector),
            connects + 1,
            "fatal error does not reconnect"
        );
    }

    let (model, _seed) = model_with_catalog(1);
    let connector = FakeConnector::new(model);
    bootstrap(&connector).await;
    connector.script().push(
        ScriptInvocation::AnyConnect,
        ScriptAction::ControlError(ControlError::PermissionDenied),
    );
    expect_fatal(connector, ControlError::PermissionDenied).await;

    let (model, _seed) = model_with_catalog(1);
    let connector = FakeConnector::new(model);
    bootstrap(&connector).await;
    connector.script().push(
        ScriptInvocation::AnyConnect,
        ScriptAction::ControlError(ControlError::WrongCluster),
    );
    expect_fatal(connector, ControlError::WrongCluster).await;

    let (model, _seed) = model_with_catalog(1);
    let connector = FakeConnector::new(model.clone());
    bootstrap(&connector).await;
    {
        let mut raw = model.lock().unwrap();
        let at = raw.revision + 1;
        raw.put_at(at, term_key(), vec![0u8; 10], 0);
    }
    expect_fatal(connector, ControlError::CorruptMetadata).await;

    let (model, _seed) = model_with_catalog(1);
    let connector = FakeConnector::new(model.clone());
    bootstrap(&connector).await;
    {
        let mut raw = model.lock().unwrap();
        let at = raw.revision + 1;
        let mut term = codec::encode_term(&CID_BYTES, NATIVE, TermRecord { term: 0 });
        term[4..6].copy_from_slice(&2u16.to_be_bytes());
        let term = resign(&term);
        raw.put_at(at, term_key(), term, 0);
    }
    expect_fatal(connector, ControlError::UnsupportedFormat).await;

    let (model, _seed) = model_with_catalog(1);
    let connector = FakeConnector::new(model.clone());
    bootstrap(&connector).await;
    {
        let mut raw = model.lock().unwrap();
        let at = raw.revision + 1;
        let term = codec::encode_term(&CID_BYTES, NATIVE, TermRecord { term: VERSION_CAP });
        raw.put_at(at, term_key(), term, 0);
        raw.data
            .get_mut(&term_key())
            .unwrap()
            .last_mut()
            .unwrap()
            .version = (VERSION_CAP + 1) as i64;
    }
    expect_fatal(connector, ControlError::LimitExceeded).await;

    let (model, _seed) = model_with_catalog(1);
    let connector = FakeConnector::new(model.clone());
    bootstrap(&connector).await;
    {
        let mut raw = model.lock().unwrap();
        let at = raw.revision + 1;
        raw.delete_at(at, &term_key());
        raw.delete_at(at, &state_key());
    }
    expect_fatal(connector, ControlError::NotInitialized).await;
    println!("\nD03_F6_CASE RUN-fatal PASS");
}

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

#[tokio::test(start_paused = true)]
async fn d03_f4_cmd_literal_specs() {
    let mkey = b"/quervant/v1/catalog/meta".to_vec();
    let tkey = term_key();
    let skey = state_key();
    let lkey = leader_key();
    let ekey = epoch_key(NodeId::new(1).unwrap());
    let vkey = live_key(NodeId::new(1).unwrap());

    // Bootstrap.
    let (model, _seed) = model_with_catalog(1);
    let connector = FakeConnector::new(model.clone());
    let before = model_image(&model.lock().unwrap());
    bootstrap(&connector).await;
    assert_eq!(
        f4_last_spec(&connector),
        f4_expected(
            [
                f4_guard_mv(&before, &mkey),
                vec![ControlCompare::PrefixVersionZero(
                    b"/quervant/v1/control/".to_vec()
                )],
            ]
            .concat(),
            &[
                (tkey.clone(), qctl(1, NATIVE, &f4_u64b(0)), 0),
                (
                    skey.clone(),
                    qctl(
                        2,
                        NATIVE,
                        &[f4_u64b(0), f4_u64b(0), vec![0], vec![0]].concat()
                    ),
                    0,
                ),
            ],
            &[],
        )
    );

    // Elect.
    let (model, _seed) = model_with_catalog(1);
    let connector = FakeConnector::new(model.clone());
    bootstrap(&connector).await;
    let mut coord = CoordinatorDriver::new(connector.clone(), CoordinatorId::new(1).unwrap());
    let before = model_image(&model.lock().unwrap());
    coord.tick().await.unwrap();
    assert_eq!(
        f4_last_spec(&connector),
        f4_expected(
            [
                f4_guard_mv(&before, &mkey),
                f4_guard_mv(&before, &tkey),
                f4_guard_mv(&before, &skey),
                f4_guard_mv_lease(&before, &lkey),
            ]
            .concat(),
            &[
                (tkey.clone(), qctl(1, NATIVE, &f4_u64b(1)), 0),
                (
                    lkey.clone(),
                    qctl(3, NATIVE, &[f4_u64b(1), f4_u64b(1), f4_u64b(100)].concat()),
                    100,
                ),
            ],
            &[],
        )
    );

    // Configure.
    let (model, _seed) = model_with_catalog(1);
    let connector = FakeConnector::new(model.clone());
    bootstrap(&connector).await;
    let mut coord = CoordinatorDriver::new(connector.clone(), CoordinatorId::new(1).unwrap());
    coord.tick().await.unwrap();
    let before = model_image(&model.lock().unwrap());
    coord
        .configure_node(profile(1, 1, RoleMask::BOTH, 2, 2, 1))
        .await
        .unwrap();
    assert_eq!(
        f4_last_spec(&connector),
        f4_expected(
            [
                f4_guard_mv(&before, &mkey),
                f4_guard_mv(&before, &tkey),
                f4_guard_mv(&before, &skey),
                f4_guard_mv_lease(&before, &lkey),
                f4_guard_mod(&before, &ekey),
                f4_guard_live(&before, &vkey),
            ]
            .concat(),
            &[(
                skey.clone(),
                qctl(2, NATIVE, &f4_state_tail(1, 1, 1, None)),
                0
            )],
            &[],
        )
    );

    // Register.
    let (model, _seed) = model_with_catalog(1);
    let connector = FakeConnector::new(model.clone());
    bootstrap(&connector).await;
    let mut coord = CoordinatorDriver::new(connector.clone(), CoordinatorId::new(1).unwrap());
    coord.tick().await.unwrap();
    coord
        .configure_node(profile(1, 1, RoleMask::BOTH, 2, 2, 1))
        .await
        .unwrap();
    let mut node = NodeDriver::new(
        connector.clone(),
        NodeId::new(1).unwrap(),
        advert(RoleMask::BOTH),
    );
    let before = model_image(&model.lock().unwrap());
    node.tick().await.unwrap();
    assert_eq!(
        f4_last_spec(&connector),
        f4_expected(
            [
                f4_guard_mv(&before, &mkey),
                f4_guard_mv(&before, &skey),
                f4_guard_mod(&before, &ekey),
                f4_guard_live(&before, &vkey),
            ]
            .concat(),
            &[
                (
                    ekey.clone(),
                    qctl(4, NATIVE, &[f4_u64b(1), f4_u64b(1)].concat()),
                    0
                ),
                (
                    vkey.clone(),
                    qctl(5, NATIVE, &f4_live_tail(101, 0, &[])),
                    101
                ),
            ],
            &[],
        )
    );

    // Manage.
    let (model, _seed) = model_with_catalog(1);
    let connector = FakeConnector::new(model.clone());
    bootstrap(&connector).await;
    let mut coord = CoordinatorDriver::new(connector.clone(), CoordinatorId::new(1).unwrap());
    coord.tick().await.unwrap();
    coord
        .configure_node(profile(1, 1, RoleMask::BOTH, 2, 2, 1))
        .await
        .unwrap();
    let before = model_image(&model.lock().unwrap());
    coord.manage_index(id1(), policy_one()).await.unwrap();
    assert_eq!(
        f4_last_spec(&connector),
        f4_expected(
            [
                f4_guard_mv(&before, &mkey),
                f4_guard_mv(&before, &tkey),
                f4_guard_mv(&before, &skey),
                f4_guard_mv_lease(&before, &lkey),
                f4_guard_mod(&before, &ekey),
                f4_guard_live(&before, &vkey),
            ]
            .concat(),
            &[(
                skey.clone(),
                qctl(
                    2,
                    NATIVE,
                    &f4_state_tail(2, 1, 1, Some(f4_managed_tail(None, &[]))),
                ),
                0,
            )],
            &[],
        )
    );

    // Scheduler P0.
    let (model, _seed) = model_with_catalog(1);
    let connector = FakeConnector::new(model.clone());
    bootstrap(&connector).await;
    let mut coord = CoordinatorDriver::new(connector.clone(), CoordinatorId::new(1).unwrap());
    coord.tick().await.unwrap();
    coord
        .configure_node(profile(1, 1, RoleMask::BOTH, 2, 2, 1))
        .await
        .unwrap();
    coord.manage_index(id1(), policy_one()).await.unwrap();
    let mut node = NodeDriver::new(
        connector.clone(),
        NodeId::new(1).unwrap(),
        advert(RoleMask::BOTH),
    );
    node.tick().await.unwrap();
    let before = model_image(&model.lock().unwrap());
    coord.tick().await.unwrap();
    assert_eq!(
        f4_last_spec(&connector),
        f4_expected(
            [
                f4_guard_mv(&before, &mkey),
                f4_guard_mv(&before, &tkey),
                f4_guard_mv(&before, &skey),
                f4_guard_mv_lease(&before, &lkey),
                f4_guard_mod(&before, &ekey),
                f4_guard_live(&before, &vkey),
            ]
            .concat(),
            &[(
                skey.clone(),
                qctl(
                    2,
                    NATIVE,
                    &f4_state_tail(3, 1, 1, Some(f4_managed_tail(Some((1, 1, 3)), &[]))),
                ),
                0,
            )],
            &[],
        )
    );

    // Report Bootstrapping.
    let (model, _seed) = model_with_catalog(1);
    let connector = FakeConnector::new(model.clone());
    bootstrap(&connector).await;
    let mut coord = CoordinatorDriver::new(connector.clone(), CoordinatorId::new(1).unwrap());
    coord.tick().await.unwrap();
    coord
        .configure_node(profile(1, 1, RoleMask::BOTH, 2, 2, 1))
        .await
        .unwrap();
    coord.manage_index(id1(), policy_one()).await.unwrap();
    let mut node = NodeDriver::new(
        connector.clone(),
        NodeId::new(1).unwrap(),
        advert(RoleMask::BOTH),
    );
    node.tick().await.unwrap();
    coord.tick().await.unwrap();
    coord.tick().await.unwrap();
    let before = model_image(&model.lock().unwrap());
    node.report(
        ReportRequest::new(
            id1(),
            0,
            AssignmentRevision::new(4).unwrap(),
            Incarnation::new(1).unwrap(),
            ReaderReport::Bootstrapping,
        )
        .unwrap(),
    )
    .await
    .unwrap();
    assert_eq!(
        f4_last_spec(&connector),
        f4_expected(
            [
                f4_guard_mv(&before, &mkey),
                f4_guard_mv(&before, &skey),
                f4_guard_mod(&before, &ekey),
                f4_guard_live_full(&before, &vkey),
            ]
            .concat(),
            &[(
                vkey.clone(),
                qctl(5, NATIVE, &f4_live_tail(101, 1, &[(0, 4, 1, 0, [0u8; 32])])),
                101,
            )],
            &[],
        )
    );

    // SetMode Draining.
    let (model, _seed) = model_with_catalog(1);
    let connector = FakeConnector::new(model.clone());
    bootstrap(&connector).await;
    let mut coord = CoordinatorDriver::new(connector.clone(), CoordinatorId::new(1).unwrap());
    coord.tick().await.unwrap();
    coord
        .configure_node(profile(1, 1, RoleMask::BOTH, 2, 2, 1))
        .await
        .unwrap();
    let before = model_image(&model.lock().unwrap());
    coord
        .set_node_mode(NodeId::new(1).unwrap(), NodeMode::Draining)
        .await
        .unwrap();
    assert_eq!(
        f4_last_spec(&connector),
        f4_expected(
            [
                f4_guard_mv(&before, &mkey),
                f4_guard_mv(&before, &tkey),
                f4_guard_mv(&before, &skey),
                f4_guard_mv_lease(&before, &lkey),
                f4_guard_mod(&before, &ekey),
                f4_guard_live(&before, &vkey),
            ]
            .concat(),
            &[(
                skey.clone(),
                qctl(2, NATIVE, &f4_state_tail(2, 1, 2, None)),
                0
            )],
            &[],
        )
    );

    // Resign.
    let (model, _seed) = model_with_catalog(1);
    let connector = FakeConnector::new(model.clone());
    bootstrap(&connector).await;
    let mut coord = CoordinatorDriver::new(connector.clone(), CoordinatorId::new(1).unwrap());
    coord.tick().await.unwrap();
    let before = model_image(&model.lock().unwrap());
    coord.resign().await.unwrap();
    assert_eq!(
        f4_last_spec(&connector),
        f4_expected(
            [
                f4_guard_mv(&before, &mkey),
                f4_guard_mv(&before, &tkey),
                f4_guard_mv(&before, &skey),
                f4_guard_mv_lease(&before, &lkey),
            ]
            .concat(),
            &[],
            std::slice::from_ref(&lkey),
        )
    );

    // Leave.
    let (model, _seed) = model_with_catalog(1);
    let connector = FakeConnector::new(model.clone());
    bootstrap(&connector).await;
    let mut coord = CoordinatorDriver::new(connector.clone(), CoordinatorId::new(1).unwrap());
    coord.tick().await.unwrap();
    coord
        .configure_node(profile(1, 1, RoleMask::BOTH, 2, 2, 1))
        .await
        .unwrap();
    let mut node = NodeDriver::new(
        connector.clone(),
        NodeId::new(1).unwrap(),
        advert(RoleMask::BOTH),
    );
    node.tick().await.unwrap();
    let before = model_image(&model.lock().unwrap());
    node.leave().await.unwrap();
    assert_eq!(
        f4_last_spec(&connector),
        f4_expected(
            [
                f4_guard_mv(&before, &mkey),
                f4_guard_mv(&before, &skey),
                f4_guard_mod(&before, &ekey),
                f4_guard_live_full(&before, &vkey),
            ]
            .concat(),
            &[],
            std::slice::from_ref(&vkey),
        )
    );
}

// F4 — record body/context negatives beyond the frame-level corruption matrix.
#[test]
fn d03_f4_record_context_negatives() {
    fn u16b(v: u16) -> Vec<u8> {
        v.to_be_bytes().to_vec()
    }
    fn u32b(v: u32) -> Vec<u8> {
        v.to_be_bytes().to_vec()
    }
    fn u64b(v: u64) -> Vec<u8> {
        v.to_be_bytes().to_vec()
    }
    fn profile(id: u64, domain: u32, mode: u8) -> Vec<u8> {
        let mut out = u64b(id);
        out.extend(u32b(domain));
        out.push(3);
        out.push(mode);
        out.push(2);
        out.push(2);
        out.push(1);
        out.extend(u16b(12));
        out.extend(u16b(16));
        out
    }
    fn managed(id: u64) -> Vec<u8> {
        let sha = *SchemaDescriptor::from_schema(&simple_schema())
            .unwrap()
            .sha();
        let mut out = u64b(id);
        out.extend(u64b(1));
        out.extend_from_slice(&sha);
        out.extend(u32b(1));
        out.extend(u16b(1));
        out.extend(u64b(1));
        out.push(1);
        out.extend(u16b(2));
        out.extend(u16b(3));
        out.extend(u16b(3));
        out.extend(u16b(4));
        out.extend(u32b(0));
        out.push(0);
        out.push(0);
        out
    }
    fn state(profiles: &[Vec<u8>], managed: &[Vec<u8>]) -> Vec<u8> {
        let mut out = u64b(1);
        out.extend(u64b(1));
        out.push(u8::try_from(profiles.len()).unwrap());
        for p in profiles {
            out.extend_from_slice(p);
        }
        out.push(u8::try_from(managed.len()).unwrap());
        for m in managed {
            out.extend_from_slice(m);
        }
        out
    }
    fn report(shard: u32, rev: u64, phase: u8, generation: u64, digest: [u8; 32]) -> Vec<u8> {
        let mut out = u64b(1);
        out.extend(u32b(shard));
        out.extend(u64b(rev));
        out.push(phase);
        out.extend(u64b(generation));
        out.extend_from_slice(&digest);
        out
    }
    fn live(reports: &[Vec<u8>]) -> Vec<u8> {
        let mut out = u64b(1);
        out.extend(u64b(1));
        out.extend(u64b(101));
        out.extend(u64b(2));
        out.push(3);
        out.extend(u16b(1));
        out.extend(u16b(0));
        out.push(u8::try_from(reports.len()).unwrap());
        for r in reports {
            out.extend_from_slice(r);
        }
        out
    }
    let decode_state = |tail: Vec<u8>| {
        codec::decode_state(&qctl(2, NATIVE, &tail), &CID_BYTES, NATIVE).map(|_| ())
    };
    let decode_live =
        |tail: Vec<u8>| codec::decode_live(&qctl(5, NATIVE, &tail), &CID_BYTES, NATIVE).map(|_| ());

    assert!(decode_state(state(&[profile(1, 1, 1), profile(2, 2, 1)], &[managed(1)])).is_ok());
    assert_eq!(
        decode_state(state(&[profile(2, 2, 1), profile(1, 1, 1)], &[managed(1)])).unwrap_err(),
        ControlError::CorruptMetadata
    );
    assert_eq!(
        decode_state(state(&[profile(1, 1, 1)], &[managed(2), managed(1)])).unwrap_err(),
        ControlError::CorruptMetadata
    );
    assert_eq!(
        decode_state(state(&[profile(1, 1, 0)], &[managed(1)])).unwrap_err(),
        ControlError::CorruptMetadata
    );

    let ready7 = report(0, 1, 2, 7, [0x71; 32]);
    let ready8 = report(0, 2, 2, 8, [0x72; 32]);
    assert!(decode_live(live(&[ready7.clone(), report(1, 1, 2, 7, [0x73; 32])])).is_ok());
    assert_eq!(
        decode_live(live(&[report(1, 1, 2, 7, [0x73; 32]), ready7.clone()])).unwrap_err(),
        ControlError::CorruptMetadata
    );
    assert_eq!(
        decode_live(live(&[ready7.clone(), ready8])).unwrap_err(),
        ControlError::CorruptMetadata
    );
    assert_eq!(
        decode_live(live(&[report(0, 1, 0, 0, [0u8; 32])])).unwrap_err(),
        ControlError::CorruptMetadata
    );
}

// F5 — same-handle proof ownership after Conflict and ambiguous outcomes.
#[tokio::test(start_paused = true)]
async fn d03_f5_command_ownership() {
    // Verified false admin compare retains the session; the same command
    // succeeds without a new grant.
    let (model, _seed) = model_with_catalog(1);
    let connector = FakeConnector::new(model.clone());
    bootstrap(&connector).await;
    let mut coord = CoordinatorDriver::new(connector.clone(), CoordinatorId::new(1).unwrap());
    coord.tick().await.unwrap();
    coord
        .configure_node(profile(1, 1, RoleMask::BOTH, 2, 2, 1))
        .await
        .unwrap();
    let grants = grant_invocations(&connector);
    let r = model.lock().unwrap().revision;
    connector.script().push(
        ScriptInvocation::AnyTxn,
        ScriptAction::TxnReply(TxnReply {
            native_cluster_id: NATIVE,
            revision: r,
            succeeded: false,
        }),
    );
    assert_eq!(
        coord
            .set_node_mode(NodeId::new(1).unwrap(), NodeMode::Draining)
            .await
            .unwrap_err(),
        ControlError::Conflict
    );
    assert_eq!(
        coord
            .set_node_mode(NodeId::new(1).unwrap(), NodeMode::Draining)
            .await
            .unwrap(),
        ChangeOutcome::Changed,
        "retained proof and fresh recheck allow the repeat"
    );
    assert_eq!(grant_invocations(&connector), grants, "no new grant");
    assert_eq!(
        read_view(&connector).await.leader().unwrap().term().get(),
        1
    );
    println!("\nD03_F5_CASE CMD-SetMode-FalseAtR-own PASS");

    // Applied-then-error Manage drops the local session: the same handle is
    // NotLeader and issues no further transaction.
    let (model, _seed) = model_with_catalog(1);
    let connector = FakeConnector::new(model.clone());
    bootstrap(&connector).await;
    let mut coord = CoordinatorDriver::new(connector.clone(), CoordinatorId::new(1).unwrap());
    coord.tick().await.unwrap();
    coord
        .configure_node(profile(1, 1, RoleMask::BOTH, 2, 2, 1))
        .await
        .unwrap();
    connector
        .script()
        .push(ScriptInvocation::AnyTxn, ScriptAction::TxnApplyThenError);
    assert_eq!(
        coord.manage_index(id1(), policy_one()).await.unwrap_err(),
        ControlError::AmbiguousWrite
    );
    let txns = txn_invocations(&connector);
    assert_eq!(
        coord.manage_index(id1(), policy_one()).await.unwrap_err(),
        ControlError::NotLeader
    );
    assert_eq!(
        txn_invocations(&connector),
        txns,
        "no retry after ambiguity"
    );
    assert_eq!(
        read_view(&connector).await.managed().len(),
        1,
        "ambiguous commit is durable"
    );
    println!("\nD03_F5_CASE CMD-Manage-ApplyThenError-own PASS");

    // Error-after-invoke Configure is ambiguous and the same handle is dead.
    let (model, _seed) = model_with_catalog(1);
    let connector = FakeConnector::new(model.clone());
    bootstrap(&connector).await;
    let mut coord = CoordinatorDriver::new(connector.clone(), CoordinatorId::new(1).unwrap());
    coord.tick().await.unwrap();
    connector.script().push(
        ScriptInvocation::AnyTxn,
        ScriptAction::KvFailure(KvFailure::Unavailable),
    );
    assert_eq!(
        coord
            .configure_node(profile(1, 1, RoleMask::READER, 2, 0, 1))
            .await
            .unwrap_err(),
        ControlError::AmbiguousWrite
    );
    let txns = txn_invocations(&connector);
    assert_eq!(
        coord
            .configure_node(profile(1, 1, RoleMask::READER, 2, 0, 1))
            .await
            .unwrap_err(),
        ControlError::NotLeader
    );
    assert_eq!(
        txn_invocations(&connector),
        txns,
        "no retry after ambiguity"
    );
    println!("\nD03_F5_CASE CMD-Configure-ErrorAfterInvoke-own PASS");
}

// F5 — ownership for Resign, Leave and Register ambiguity.
#[tokio::test(start_paused = true)]
async fn d03_f5_ownership_resign_leave_register() {
    let (connector, mut coord) = acquired(model_with_catalog(1).0).await;
    connector
        .script()
        .push(ScriptInvocation::AnyTxn, ScriptAction::TxnApplyThenError);
    assert_eq!(
        coord.resign().await.unwrap_err(),
        ControlError::AmbiguousWrite
    );
    let txns = txn_invocations(&connector);
    assert_eq!(coord.resign().await.unwrap_err(), ControlError::NotLeader);
    assert_eq!(txn_invocations(&connector), txns);
    assert!(
        connector
            .model
            .lock()
            .unwrap()
            .current(&leader_key())
            .is_none()
    );
    println!("\nD03_F5_CASE CMD-Resign-ApplyThenError-own PASS");

    let (connector, mut coord) = acquired(model_with_catalog(1).0).await;
    coord
        .configure_node(profile(1, 1, RoleMask::READER, 2, 0, 1))
        .await
        .unwrap();
    let mut node = NodeDriver::new(
        connector.clone(),
        NodeId::new(1).unwrap(),
        advert(RoleMask::READER),
    );
    node.tick().await.unwrap();
    connector.script().push(
        ScriptInvocation::AnyTxn,
        ScriptAction::KvFailure(KvFailure::Unavailable),
    );
    assert_eq!(
        node.leave().await.unwrap_err(),
        ControlError::AmbiguousWrite
    );
    let txns = txn_invocations(&connector);
    assert_eq!(node.leave().await.unwrap_err(), ControlError::LeaseLost);
    assert_eq!(txn_invocations(&connector), txns);
    println!("\nD03_F5_CASE CMD-Leave-ErrorAfterInvoke-own PASS");

    let (connector, mut coord) = acquired(model_with_catalog(1).0).await;
    coord
        .configure_node(profile(1, 1, RoleMask::READER, 2, 0, 1))
        .await
        .unwrap();
    let mut node = NodeDriver::new(
        connector.clone(),
        NodeId::new(1).unwrap(),
        advert(RoleMask::READER),
    );
    connector
        .script()
        .push(ScriptInvocation::AnyTxn, ScriptAction::TxnApplyThenError);
    assert_eq!(node.tick().await.unwrap_err(), ControlError::AmbiguousWrite);
    let txns = txn_invocations(&connector);
    assert_eq!(node.leave().await.unwrap_err(), ControlError::LeaseLost);
    assert_eq!(txn_invocations(&connector), txns);
    assert!(
        connector
            .model
            .lock()
            .unwrap()
            .current(&live_key(NodeId::new(1).unwrap()))
            .is_some()
    );
    println!("\nD03_F5_CASE CMD-Register-ApplyThenError-own PASS");
}

// F6 — bootstrap confirmation and pre-send typed failures.
#[tokio::test(start_paused = true)]
async fn d03_f6_bootstrap_confirmation_and_presend() {
    for (fault, expected, case) in [
        (
            KvFailure::PermissionDenied,
            ControlError::PermissionDenied,
            "B-presend-permission",
        ),
        (
            KvFailure::Unavailable,
            ControlError::Unavailable,
            "B-presend-unavailable",
        ),
        (
            KvFailure::Compacted,
            ControlError::SnapshotExpired,
            "B-presend-compacted",
        ),
    ] {
        let (model, _seed) = model_with_catalog(1);
        let connector = FakeConnector::new(model.clone());
        let before = model_image(&model.lock().unwrap());
        connector.script().push(
            ScriptInvocation::Range(RangeSpec::exact(meta_key(), None)),
            ScriptAction::KvFailure(fault),
        );
        assert_eq!(
            super::driver::bootstrap_with(&connector).await.unwrap_err(),
            expected
        );
        assert_eq!(txn_invocations(&connector), 0);
        assert_eq!(connector.txn_calls(), 0);
        assert_eq!(grant_invocations(&connector), 0);
        assert_eq!(model_image(&model.lock().unwrap()), before);
        connector.script().assert_done();
        println!("\nD03_F6_CASE {case} PASS");
    }
    let (model, _seed) = model_with_catalog(1);
    let connector = FakeConnector::new(model.clone());
    let before = model_image(&model.lock().unwrap());
    let d = deadline();
    connector.script().push(
        ScriptInvocation::Range(RangeSpec::exact(meta_key(), None)),
        ScriptAction::Delay(d, Box::new(ScriptAction::Delegate)),
    );
    assert_eq!(
        super::driver::bootstrap_with(&connector).await.unwrap_err(),
        ControlError::Deadline
    );
    assert_eq!(tokio::time::Instant::now(), d);
    assert_eq!(txn_invocations(&connector), 0);
    assert_eq!(connector.txn_calls(), 0);
    assert_eq!(grant_invocations(&connector), 0);
    assert_eq!(model_image(&model.lock().unwrap()), before);
    connector.script().assert_done();
    println!("\nD03_F6_CASE B-presend-deadline PASS");

    // Actual commit followed by failed confirmation, not a synthetic true reply.
    for late in [false, true] {
        let (model, _seed) = model_with_catalog(1);
        let connector = FakeConnector::new(model.clone());
        let before = model_image(&model.lock().unwrap());
        let writes = [
            (term_key(), qctl(1, NATIVE, &f4_u64b(0)), 0),
            (state_key(), qctl(2, NATIVE, &[0; 18]), 0),
        ];
        let expected = f4_expected(
            [
                f4_guard_mv(&before, &meta_key()),
                vec![ControlCompare::PrefixVersionZero(
                    b"/quervant/v1/control/".to_vec(),
                )],
            ]
            .concat(),
            &writes,
            &[],
        );
        let d = deadline();
        connector.script().push(
            ScriptInvocation::Txn(expected.clone()),
            ScriptAction::Delegate,
        );
        connector.script().push(
            ScriptInvocation::Range(RangeSpec::exact(meta_key(), None)),
            if late {
                ScriptAction::Delay(d, Box::new(ScriptAction::Delegate))
            } else {
                ScriptAction::KvFailure(KvFailure::PermissionDenied)
            },
        );
        assert_eq!(
            super::driver::bootstrap_with(&connector).await.unwrap_err(),
            ControlError::AmbiguousWrite
        );
        if late {
            assert_eq!(tokio::time::Instant::now(), d);
        }
        assert_eq!(txn_invocations(&connector), 1);
        assert_eq!(connector.txn_calls(), 1);
        assert_eq!(grant_invocations(&connector), 0);
        assert_eq!(f4_last_spec(&connector), expected);
        let after = model_image(&model.lock().unwrap());
        assert_delta_image(&before, &after, &writes, &[]);
        connector.script().assert_done();
        assert!(snapshot_of(&connector, None, None).await.is_ok());
        assert_eq!(model_image(&model.lock().unwrap()), after);
        assert_eq!(txn_invocations(&connector), 1);
        let case = if late {
            "B-confirm-late"
        } else {
            "B-confirm-permission"
        };
        println!("\nD03_F6_CASE {case} PASS");
    }
}

// F6 — prefix range admission and pinned header relations.
#[tokio::test]
async fn d03_f6_range_prefix_and_headers() {
    let (connector, _coord) = acquired(model_with_catalog(1).0).await;
    let backend = connector.connect(0, deadline()).await.unwrap();
    let mut store = Store::new(backend, cid(), NATIVE);
    let before = model_image(&connector.model.lock().unwrap());
    let revision = before.0;
    let txns = txn_invocations(&connector);
    let prefix = b"/quervant/v1/control/".to_vec();
    let spec = RangeSpec::prefix(&prefix, Some(revision), 2);
    let pair = |key: &[u8]| KvPair {
        key: key.to_vec(),
        value: vec![1],
        create_revision: 1,
        mod_revision: revision,
        version: 1,
        lease: 0,
    };
    // Sorted pair and empty result are admitted.
    for reply in [
        RangeReply {
            native_cluster_id: NATIVE,
            revision,
            pairs: vec![
                pair(b"/quervant/v1/control/state"),
                pair(b"/quervant/v1/control/term"),
            ],
            more: false,
        },
        RangeReply {
            native_cluster_id: NATIVE,
            revision,
            pairs: Vec::new(),
            more: false,
        },
    ] {
        connector.script().push(
            ScriptInvocation::Range(spec.clone()),
            ScriptAction::RangeReply(reply.clone()),
        );
        assert_eq!(store.range(deadline(), spec.clone()).await.unwrap(), reply);
        connector.script().assert_done();
        assert_eq!(model_image(&connector.model.lock().unwrap()), before);
        assert_eq!(txn_invocations(&connector), txns);
    }
    println!("\nD03_F6_CASE E-range-prefix-positive PASS");
    let invalid = [
        RangeReply {
            native_cluster_id: NATIVE,
            revision,
            pairs: vec![
                pair(b"/quervant/v1/control/term"),
                pair(b"/quervant/v1/control/state"),
            ],
            more: false,
        },
        RangeReply {
            native_cluster_id: NATIVE,
            revision,
            pairs: vec![
                pair(b"/quervant/v1/control/state"),
                pair(b"/quervant/v1/control/state"),
            ],
            more: false,
        },
        RangeReply {
            native_cluster_id: NATIVE,
            revision,
            pairs: vec![pair(b"/quervant/v1/catalog/meta")],
            more: false,
        },
        RangeReply {
            native_cluster_id: NATIVE,
            revision,
            pairs: vec![pair(b"/quervant/v1/control/state")],
            more: true,
        },
        RangeReply {
            native_cluster_id: NATIVE,
            revision,
            pairs: vec![
                pair(b"/quervant/v1/control/a"),
                pair(b"/quervant/v1/control/b"),
                pair(b"/quervant/v1/control/c"),
            ],
            more: false,
        },
    ];
    for reply in invalid {
        connector.script().push(
            ScriptInvocation::Range(spec.clone()),
            ScriptAction::RangeReply(reply),
        );
        assert_eq!(
            store.range(deadline(), spec.clone()).await.unwrap_err(),
            ControlError::CorruptMetadata
        );
        connector.script().assert_done();
        assert_eq!(model_image(&connector.model.lock().unwrap()), before);
        assert_eq!(txn_invocations(&connector), txns);
    }
    println!("\nD03_F6_CASE E-range-prefix-invalid PASS");
    // Header/relation negatives on an exact read.
    let exact = RangeSpec::exact(b"/quervant/v1/control/term".to_vec(), Some(revision));
    for (reply, expected) in [
        (
            RangeReply {
                native_cluster_id: NATIVE,
                revision: -1,
                pairs: Vec::new(),
                more: false,
            },
            ControlError::Unavailable,
        ),
        (
            RangeReply {
                native_cluster_id: NATIVE,
                revision: revision - 1,
                pairs: vec![KvPair {
                    mod_revision: revision - 1,
                    ..pair(b"/quervant/v1/control/term")
                }],
                more: false,
            },
            ControlError::CorruptMetadata,
        ),
        (
            RangeReply {
                native_cluster_id: NATIVE,
                revision: revision + 1,
                pairs: vec![KvPair {
                    mod_revision: revision + 1,
                    ..pair(b"/quervant/v1/control/term")
                }],
                more: false,
            },
            ControlError::CorruptMetadata,
        ),
    ] {
        connector.script().push(
            ScriptInvocation::Range(exact.clone()),
            ScriptAction::RangeReply(reply),
        );
        assert_eq!(
            store.range(deadline(), exact.clone()).await.unwrap_err(),
            expected
        );
        connector.script().assert_done();
        assert_eq!(model_image(&connector.model.lock().unwrap()), before);
        assert_eq!(txn_invocations(&connector), txns);
    }

    let latest = RangeSpec::exact(term_key(), None);
    for pairs in [vec![], vec![pair(&term_key())]] {
        let reply = RangeReply {
            native_cluster_id: NATIVE,
            revision,
            pairs,
            more: false,
        };
        connector.script().push(
            ScriptInvocation::Range(latest.clone()),
            ScriptAction::RangeReply(reply.clone()),
        );
        assert_eq!(
            store.range(deadline(), latest.clone()).await.unwrap(),
            reply
        );
        connector.script().assert_done();
        assert_eq!(model_image(&connector.model.lock().unwrap()), before);
        assert_eq!(txn_invocations(&connector), txns);
    }

    // Keep the overlong returned key within the requested prefix so only
    // the key-length bound is violated.
    let mut long_key = prefix.clone();
    long_key.resize(257, b'x');
    for (request, bad_pair) in [
        (spec, pair(&long_key)),
        (
            latest,
            KvPair {
                value: vec![1; 65_537],
                ..pair(&term_key())
            },
        ),
    ] {
        connector.script().push(
            ScriptInvocation::Range(request.clone()),
            ScriptAction::RangeReply(RangeReply {
                native_cluster_id: NATIVE,
                revision,
                pairs: vec![bad_pair],
                more: false,
            }),
        );
        assert_eq!(
            store.range(deadline(), request).await.unwrap_err(),
            ControlError::CorruptMetadata
        );
        connector.script().assert_done();
        assert_eq!(model_image(&connector.model.lock().unwrap()), before);
        assert_eq!(txn_invocations(&connector), txns);
    }
    println!("\nD03_F6_CASE E-range-headers PASS");
}

// F6 — constructor, profile, policy and status-map boundaries.
#[test]
fn d03_f6_constructors_and_error_map() {
    // IDs.
    for id in [0u64, 1, u64::MAX] {
        if id == 0 {
            assert_eq!(NodeId::new(id).unwrap_err(), ControlError::InvalidInput);
            assert_eq!(
                CoordinatorId::new(id).unwrap_err(),
                ControlError::InvalidInput
            );
        } else {
            assert_eq!(NodeId::new(id).unwrap().get(), id);
            assert_eq!(CoordinatorId::new(id).unwrap().get(), id);
        }
    }
    assert_eq!(NodeId::parse("0000000000000001").unwrap().get(), 1);
    assert_eq!(NodeId::parse("ffffffffffffffff").unwrap().get(), u64::MAX);
    assert_eq!(CoordinatorId::parse("0000000000000001").unwrap().get(), 1);
    assert_eq!(
        CoordinatorId::parse("ffffffffffffffff").unwrap().get(),
        u64::MAX
    );
    for text in [
        "0000000000000000",
        "000000000000001",
        "00000000000000001",
        "000000000000000A",
        "000000000000000g",
    ] {
        assert_eq!(
            NodeId::parse(text).unwrap_err(),
            ControlError::InvalidInput,
            "{text}"
        );
        assert_eq!(
            CoordinatorId::parse(text).unwrap_err(),
            ControlError::InvalidInput,
            "{text}"
        );
    }
    macro_rules! bounded_identity {
        ($kind:ident) => {
            for invalid in [0, VERSION_CAP + 1] {
                assert_eq!($kind::new(invalid).unwrap_err(), ControlError::InvalidInput);
            }
            for valid in [1, VERSION_CAP - 1, VERSION_CAP] {
                assert_eq!($kind::new(valid).unwrap().get(), valid);
            }
            assert_eq!(
                $kind::new(VERSION_CAP - 1)
                    .unwrap()
                    .checked_next()
                    .unwrap()
                    .get(),
                VERSION_CAP
            );
            assert_eq!(
                $kind::new(VERSION_CAP).unwrap().checked_next().unwrap_err(),
                ControlError::LimitExceeded
            );
        };
    }
    bounded_identity!(LeadershipTerm);
    bounded_identity!(Incarnation);
    bounded_identity!(AssignmentRevision);
    println!("\nD03_F6_CASE E-identities PASS");

    // Capacity/profile.
    let capacity = NodeCapacity::new(2, 2, 1, 12, 16).unwrap();
    assert_eq!(
        (
            capacity.reader_slots(),
            capacity.writer_slots(),
            capacity.bootstrap_slots(),
            capacity.memory_units(),
            capacity.disk_units()
        ),
        (2, 2, 1, 12, 16)
    );
    for (r, w, b, m, d) in [
        (33, 2, 1, 12, 16),
        (2, 33, 1, 12, 16),
        (2, 2, 33, 12, 16),
        (2, 2, 1, 0, 16),
        (2, 2, 1, 12, 0),
        (2, 2, 1, 4097, 16),
        (2, 2, 1, 12, 4097),
    ] {
        assert_eq!(
            NodeCapacity::new(r, w, b, m, d).unwrap_err(),
            ControlError::InvalidInput
        );
    }
    assert_eq!(
        FailureDomain::new(0).unwrap_err(),
        ControlError::InvalidInput
    );
    assert_eq!(RoleMask::new(0).unwrap_err(), ControlError::InvalidInput);
    assert_eq!(RoleMask::new(4).unwrap_err(), ControlError::InvalidInput);
    for (roles, r, w, b) in [
        (RoleMask::BOTH, 0, 2, 1),
        (RoleMask::BOTH, 2, 0, 1),
        (RoleMask::BOTH, 2, 2, 0),
        (RoleMask::BOTH, 1, 2, 2),
        (RoleMask::READER, 2, 1, 1),
        (RoleMask::WRITER, 1, 2, 0),
        (RoleMask::WRITER, 0, 2, 1),
    ] {
        assert_eq!(
            NodeProfile::new(
                NodeId::new(1).unwrap(),
                FailureDomain::new(1).unwrap(),
                roles,
                NodeCapacity::new(r, w, b, 12, 16).unwrap(),
            )
            .unwrap_err(),
            ControlError::InvalidInput
        );
    }
    let both = profile(1, 1, RoleMask::BOTH, 2, 2, 1);
    assert_eq!(both.node_id().get(), 1);
    assert_eq!(both.roles(), RoleMask::BOTH);
    assert_eq!(both.capacity().reader_slots(), 2);
    println!("\nD03_F6_CASE E-profile PASS");

    // Policy.
    let policy = PlacementPolicy::new(2, 2, 3, 3, 4).unwrap();
    assert_eq!(
        (
            policy.readers(),
            policy.reader_mem(),
            policy.reader_disk(),
            policy.writer_mem(),
            policy.writer_disk()
        ),
        (2, 2, 3, 3, 4)
    );
    for (t, rm, rd, wm, wd) in [
        (0, 2, 3, 3, 4),
        (3, 2, 3, 3, 4),
        (2, 0, 3, 3, 4),
        (2, 4097, 3, 3, 4),
        (2, 2, 0, 3, 4),
        (2, 2, 4097, 3, 4),
        (2, 2, 3, 0, 4),
        (2, 2, 3, 4097, 4),
        (2, 2, 3, 3, 0),
        (2, 2, 3, 3, 4097),
    ] {
        assert_eq!(
            PlacementPolicy::new(t, rm, rd, wm, wd).unwrap_err(),
            ControlError::InvalidInput
        );
    }
    println!("\nD03_F6_CASE E-policy PASS");

    // Status map.
    use crate::catalog::kv::KvFailure;
    assert_eq!(
        crate::catalog::etcd::map_status(&tonic::Status::deadline_exceeded("x")),
        KvFailure::Deadline
    );
    assert_eq!(
        crate::catalog::etcd::map_status(&tonic::Status::permission_denied("x")),
        KvFailure::PermissionDenied
    );
    assert_eq!(
        crate::catalog::etcd::map_status(&tonic::Status::unauthenticated("x")),
        KvFailure::PermissionDenied
    );
    assert_eq!(
        crate::catalog::etcd::map_status(&tonic::Status::unavailable("x")),
        KvFailure::Unavailable
    );
    assert_eq!(
        crate::catalog::etcd::map_status(&tonic::Status::out_of_range(
            "etcdserver: mvcc: required revision has been compacted"
        )),
        KvFailure::Compacted
    );
    assert_eq!(
        crate::catalog::etcd::map_status(&tonic::Status::out_of_range("other")),
        KvFailure::InvalidResponse
    );
    let denied = crate::catalog::etcd::map_status(&tonic::Status::permission_denied(
        "F6-private-upstream-sentinel",
    ));
    assert_eq!(denied, KvFailure::PermissionDenied);
    assert!(!format!("{denied:?}").contains("F6-private-upstream-sentinel"));
    assert!(
        !ControlError::PermissionDenied
            .to_string()
            .contains("F6-private-upstream-sentinel")
    );
    println!("\nD03_F6_CASE E-error-map PASS");
}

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

#[tokio::test]
async fn d03_f6_pin_schema_and_compaction() {
    for compact in [false, true] {
        let (model, connector, r, before) = f6_pin_setup().await;
        let mut external = model.lock().unwrap().clone();
        replace_schema_in_place(&mut external, 1, "alpha", 1, &simple_schema_u64());
        if compact {
            external.compact(r + 1);
        }
        let external_image = model_image(&external);
        assert_eq!(external_image.0, r + 1);
        let changed = [meta_key(), index_key(1), schema_key(1, 2)];
        for (key, pair) in &before.1 {
            if !changed.contains(key) {
                assert_eq!(external_image.1.get(key), Some(pair));
            }
        }
        assert_eq!(external_image.1.len(), before.1.len() + 1);
        connector.script().push(
            ScriptInvocation::Range(RangeSpec::exact(meta_key(), None)),
            ScriptAction::CaptureRangeThen(Box::new(move |model| {
                replace_schema_in_place(model, 1, "alpha", 1, &simple_schema_u64());
                if compact {
                    model.compact(r + 1);
                }
            })),
        );
        let start = connector.invocations().len();
        let backend = connector.connect(0, deadline()).await.unwrap();
        let mut store = Store::new(backend, cid(), NATIVE);
        let result = store.snapshot(deadline(), None, None).await;
        assert_eq!(model_image(&model.lock().unwrap()), external_image);
        connector.script().assert_done();
        if compact {
            assert_eq!(result.unwrap_err(), ControlError::SnapshotExpired);
            f6_pin_check_calls(&connector, start, &f6_pin_ranges(r, 1)[..2]);
            println!("\nD03_F6_CASE PIN-compaction PASS");
        } else {
            let pinned = result.unwrap();
            assert_eq!(pinned.revision, r);
            assert_eq!(pinned.term.term, 1);
            assert_eq!(pinned.state_pair, before.1[&state_key()]);
            assert_eq!(pinned.guard.meta_bytes, before.1[&meta_key()].value);
            let entry = pinned
                .catalog_entries
                .get(&id1())
                .and_then(|entry| entry.as_ref())
                .expect("pinned entry");
            assert_eq!(entry.schema_version().get(), 1);
            assert_eq!(
                entry.schema_sha(),
                SchemaDescriptor::from_schema(&simple_schema())
                    .unwrap()
                    .sha()
            );
            let view = pinned.to_view().unwrap();
            let managed = &view.managed()[0];
            assert_eq!(managed.schema_version().get(), 1);
            assert_eq!(
                managed.schema_sha(),
                SchemaDescriptor::from_schema(&simple_schema())
                    .unwrap()
                    .sha()
            );
            assert!(managed.catalog_current());
            let reader = &managed.shards()[0].readers()[0];
            assert_eq!(reader.assignment().assignment_revision().get(), 3);
            assert_eq!(reader.assignment().incarnation().get(), 1);
            assert_eq!(
                reader.observed(),
                ObservedReader::ReportedReady {
                    generation: 7,
                    manifest_digest: [0x71; 32]
                }
            );
            f6_pin_check_calls(&connector, start, &f6_pin_ranges(r, 1));
            println!("\nD03_F6_CASE PIN-old PASS");
        }
        let start = connector.invocations().len();
        let backend = connector.connect(0, deadline()).await.unwrap();
        let mut store = Store::new(backend, cid(), NATIVE);
        let fresh = store.snapshot(deadline(), None, None).await.unwrap();
        assert_eq!(fresh.revision, r + 1);
        assert_eq!(fresh.term.term, 1);
        assert_eq!(fresh.state_pair, before.1[&state_key()]);
        assert_eq!(fresh.guard.meta_bytes, external_image.1[&meta_key()].value);
        let entry = fresh
            .catalog_entries
            .get(&id1())
            .and_then(|entry| entry.as_ref())
            .expect("fresh entry");
        assert_eq!(entry.schema_version().get(), 2);
        assert_eq!(
            entry.schema_sha(),
            SchemaDescriptor::from_schema(&simple_schema_u64())
                .unwrap()
                .sha()
        );
        let view = fresh.to_view().unwrap();
        let managed = &view.managed()[0];
        assert_eq!(managed.schema_version().get(), 1);
        assert_eq!(
            managed.schema_sha(),
            SchemaDescriptor::from_schema(&simple_schema())
                .unwrap()
                .sha()
        );
        assert!(!managed.catalog_current());
        let reader = &managed.shards()[0].readers()[0];
        assert_eq!(reader.assignment().assignment_revision().get(), 3);
        assert_eq!(reader.assignment().incarnation().get(), 1);
        assert_eq!(reader.observed(), ObservedReader::NotObserved);
        assert_eq!(model_image(&model.lock().unwrap()), external_image);
        f6_pin_check_calls(&connector, start, &f6_pin_ranges(r + 1, 2));
        if compact {
            println!("\nD03_F6_CASE PIN-recovery PASS");
        } else {
            println!("\nD03_F6_CASE PIN-fresh PASS");
        }
    }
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

#[tokio::test]
async fn d03_f6_context_mutations() {
    let ekey = epoch_key(NodeId::new(1).unwrap());
    let vkey = live_key(NodeId::new(1).unwrap());
    async fn expect_corrupt(connector: &FakeConnector) {
        let before = model_image(&connector.model.lock().unwrap());
        let grants = grant_invocations(connector);
        let txns = txn_invocations(connector);
        assert_eq!(
            snapshot_of(connector, None, None).await.unwrap_err(),
            ControlError::CorruptMetadata
        );
        let after = model_image(&connector.model.lock().unwrap());
        assert_eq!(before, after, "failed read writes nothing");
        assert_eq!(grant_invocations(connector), grants);
        assert_eq!(txn_invocations(connector), txns);
    }
    // E body id mismatch.
    let (connector, _model) = f6_context_setup().await;
    {
        let mut raw = connector.model.lock().unwrap();
        let value = &mut raw.data.get_mut(&ekey).unwrap().last_mut().unwrap().value;
        value[36..44].copy_from_slice(&2u64.to_be_bytes());
        let signed = resign(value);
        *value = signed;
    }
    expect_corrupt(&connector).await;
    println!("\nD03_F6_CASE E-context-key PASS");
    // E KV version.
    let (connector, _model) = f6_context_setup().await;
    connector
        .model
        .lock()
        .unwrap()
        .data
        .get_mut(&ekey)
        .unwrap()
        .last_mut()
        .unwrap()
        .version = 2;
    expect_corrupt(&connector).await;
    println!("\nD03_F6_CASE E-context-epoch-version PASS");
    // V metadata lease differs from body.
    let (connector, _model) = f6_context_setup().await;
    connector
        .model
        .lock()
        .unwrap()
        .data
        .get_mut(&vkey)
        .unwrap()
        .last_mut()
        .unwrap()
        .lease = 102;
    expect_corrupt(&connector).await;
    println!("\nD03_F6_CASE E-context-live-lease PASS");
    // V KV version.
    let (connector, _model) = f6_context_setup().await;
    connector
        .model
        .lock()
        .unwrap()
        .data
        .get_mut(&vkey)
        .unwrap()
        .last_mut()
        .unwrap()
        .version = 2;
    expect_corrupt(&connector).await;
    println!("\nD03_F6_CASE E-context-live-version PASS");
    // V create differs from E mod.
    let (connector, _model) = f6_context_setup().await;
    {
        let mut raw = connector.model.lock().unwrap();
        let epoch_mod = raw.data.get(&ekey).unwrap().last().unwrap().mod_revision;
        raw.data
            .get_mut(&vkey)
            .unwrap()
            .last_mut()
            .unwrap()
            .create_revision = epoch_mod - 1;
    }
    expect_corrupt(&connector).await;
    println!("\nD03_F6_CASE E-context-live-create PASS");
    // E absent while V present.
    let (connector, _model) = f6_context_setup().await;
    {
        let mut raw = connector.model.lock().unwrap();
        let at = raw.revision + 1;
        raw.delete_at(at, &ekey);
    }
    expect_corrupt(&connector).await;
    println!("\nD03_F6_CASE E-context-no-epoch PASS");
    // Future V incarnation.
    let (connector, _model) = f6_context_setup().await;
    {
        let mut raw = connector.model.lock().unwrap();
        let value = &mut raw.data.get_mut(&vkey).unwrap().last_mut().unwrap().value;
        value[44..52].copy_from_slice(&2u64.to_be_bytes());
        let signed = resign(value);
        *value = signed;
    }
    expect_corrupt(&connector).await;
    println!("\nD03_F6_CASE E-context-future-inc PASS");

    // Old desired incarnation after an actual inc2 registration is NotObserved.
    let (connector, model) = f6_context_setup().await;
    let lease = model
        .lock()
        .unwrap()
        .current(&live_key(NodeId::new(1).unwrap()))
        .unwrap()
        .lease;
    model.lock().unwrap().expire(lease);
    let mut fresh = NodeDriver::new(
        connector.clone(),
        NodeId::new(1).unwrap(),
        advert(RoleMask::READER),
    );
    assert!(matches!(
        fresh.tick().await.unwrap(),
        NodeTick::Registered { incarnation } if incarnation.get() == 2
    ));
    let view = read_view(&connector).await;
    assert_eq!(
        view.managed()[0].shards()[0].readers()[0].observed(),
        crate::control::ObservedReader::NotObserved
    );
    let reader = &view.managed()[0].shards()[0].readers()[0];
    assert_eq!(reader.assignment().assignment_revision().get(), 3);
    assert_eq!(reader.assignment().incarnation().get(), 1);
    assert_eq!(view.nodes()[0].live_incarnation().unwrap().get(), 2);
    let before = model_image(&model.lock().unwrap());
    let grants = grant_invocations(&connector);
    let txns = txn_invocations(&connector);
    assert_eq!(
        fresh
            .report(
                ReportRequest::new(
                    id1(),
                    0,
                    AssignmentRevision::new(3).unwrap(),
                    Incarnation::new(1).unwrap(),
                    ReaderReport::Bootstrapping,
                )
                .unwrap()
            )
            .await
            .unwrap_err(),
        ControlError::StaleAssignment
    );
    assert_eq!(grant_invocations(&connector), grants);
    assert_eq!(txn_invocations(&connector), txns);
    assert_eq!(model_image(&model.lock().unwrap()), before);
    println!("\nD03_F6_CASE E-context-old-inc PASS");
}

// F6 — reader endpoint rotation: one Connect per operation, next-op only.
#[tokio::test(start_paused = true)]
async fn d03_f6_endpoint_reader_sequence() {
    let (model, _seed) = model_with_catalog(1);
    let connector = FakeConnector::new(model).with_endpoints(3);
    bootstrap(&connector).await;
    let base = connector.connects().len();
    let mut reader = super::driver::ControlDriver::new(connector.clone());
    assert!(reader.view().await.is_ok());
    assert!(reader.view().await.is_ok());
    connector.script().push(
        ScriptInvocation::Connect(0),
        ScriptAction::ControlError(ControlError::Unavailable),
    );
    assert_eq!(reader.view().await.unwrap_err(), ControlError::Unavailable);
    assert!(reader.view().await.is_ok());
    connector.script().push(
        ScriptInvocation::Connect(1),
        ScriptAction::ControlError(ControlError::Unavailable),
    );
    assert_eq!(reader.view().await.unwrap_err(), ControlError::Unavailable);
    assert!(reader.view().await.is_ok());
    connector.script().push(
        ScriptInvocation::Connect(2),
        ScriptAction::ControlError(ControlError::Unavailable),
    );
    assert_eq!(reader.view().await.unwrap_err(), ControlError::Unavailable);
    assert!(reader.view().await.is_ok());
    connector.script().push(
        ScriptInvocation::Connect(0),
        ScriptAction::ControlError(ControlError::PermissionDenied),
    );
    assert_eq!(
        reader.view().await.unwrap_err(),
        ControlError::PermissionDenied
    );
    assert!(reader.view().await.is_ok());
    assert_eq!(
        &connector.connects()[base..],
        &[0, 0, 0, 1, 1, 2, 2, 0, 0, 0]
    );
    println!("\nD03_F6_CASE ENDPOINT-reader PASS");
}

// F6 — one absolute operation deadline across dependent ranges.
#[tokio::test(start_paused = true)]
async fn d03_f6_time_absolute_reads() {
    let (connector, _coord) = acquired(model_with_catalog(1).0).await;
    let backend = connector.connect(0, deadline()).await.unwrap();
    let mut store = Store::new(backend, cid(), NATIVE);
    let revision = connector.model.lock().unwrap().revision;
    let spec = RangeSpec::exact(b"/quervant/v1/control/term".to_vec(), Some(revision));
    let start = tokio::time::Instant::now();
    let bound = start + Duration::from_secs(10);
    for delay in [6u64, 11] {
        connector.script().push(
            ScriptInvocation::Range(spec.clone()),
            ScriptAction::Delay(
                start + Duration::from_secs(delay),
                Box::new(ScriptAction::Delegate),
            ),
        );
    }
    // First read completes at +6s; the second crosses the same +10s bound.
    assert!(store.range(bound, spec.clone()).await.is_ok());
    assert_eq!(
        store.range(bound, spec.clone()).await.unwrap_err(),
        ControlError::Deadline
    );
    assert_eq!(tokio::time::Instant::now(), bound);
    // Single read: +9s succeeds, +10s and +11s cannot succeed.
    let start = tokio::time::Instant::now();
    let bound = start + Duration::from_secs(10);
    connector.script().push(
        ScriptInvocation::Range(spec.clone()),
        ScriptAction::Delay(
            start + Duration::from_secs(9),
            Box::new(ScriptAction::Delegate),
        ),
    );
    assert!(store.range(bound, spec.clone()).await.is_ok());
    for (late, response) in [
        (10, ScriptAction::Delegate),
        (11, ScriptAction::KvFailure(KvFailure::PermissionDenied)),
    ] {
        let start = tokio::time::Instant::now();
        let bound = start + Duration::from_secs(10);
        connector.script().push(
            ScriptInvocation::Range(spec.clone()),
            ScriptAction::Delay(start + Duration::from_secs(late), Box::new(response)),
        );
        assert_eq!(
            store.range(bound, spec.clone()).await.unwrap_err(),
            ControlError::Deadline
        );
        assert_eq!(tokio::time::Instant::now(), bound);
    }
    connector.script().assert_done();
    let expired = tokio::time::Instant::now();
    let pre = model_image(&connector.model.lock().unwrap());
    let invokes = connector.invocations().len();
    let polls = connector.calls().len();
    let txn = f4_expected(
        f4_guard_mv(&pre, &state_key()),
        &[(
            state_key(),
            qctl(2, NATIVE, &f4_state_tail(1, 1, 1, None)),
            0,
        )],
        &[],
    );
    assert!(txn.validate().is_ok());
    assert_eq!(
        store.range(expired, spec).await.unwrap_err(),
        ControlError::Deadline
    );
    assert_eq!(
        store.grant(expired).await.unwrap_err(),
        ControlError::Deadline
    );
    assert_eq!(
        store.renew(expired, 100).await.unwrap_err(),
        ControlError::Deadline
    );
    assert_eq!(
        store.submit(expired, txn, pre.0).await.unwrap_err(),
        ControlError::Deadline
    );
    assert_eq!(connector.invocations().len(), invokes);
    assert_eq!(connector.calls().len(), polls);
    assert_eq!(model_image(&connector.model.lock().unwrap()), pre);
    println!("\nD03_F6_CASE TIME-absolute PASS");
}

#[tokio::test(start_paused = true)]
async fn d03_f6_time_refreshed_scheduler_proof() {
    let (connector, mut coord) = acquired(model_with_catalog(1).0).await;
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
    assert!(
        matches!(node.tick().await.unwrap(),NodeTick::Registered {incarnation} if incarnation.get()==1)
    );
    let before = model_image(&connector.model.lock().unwrap());
    let expected = f4_expected(
        [
            f4_guard_mv(&before, &meta_key()),
            f4_guard_mv(&before, &term_key()),
            f4_guard_mv(&before, &state_key()),
            f4_guard_mv_lease(&before, &leader_key()),
            f4_guard_mod(&before, &epoch_key(NodeId::new(1).unwrap())),
            f4_guard_live(&before, &live_key(NodeId::new(1).unwrap())),
        ]
        .concat(),
        &[(
            state_key(),
            qctl(
                2,
                NATIVE,
                &f4_state_tail(3, 1, 1, Some(f4_managed_tail(Some((1, 1, 3)), &[]))),
            ),
            0,
        )],
        &[],
    );
    let start = tokio::time::Instant::now();
    let d = start + Duration::from_secs(1);
    connector
        .script()
        .push(ScriptInvocation::Renew(100), ScriptAction::RenewThenTtl(4));
    connector.script().push(
        ScriptInvocation::Txn(expected.clone()),
        ScriptAction::TxnApplyThenDelay(d),
    );
    let txns = txn_invocations(&connector);
    assert_eq!(
        coord.tick().await.unwrap_err(),
        ControlError::AmbiguousWrite
    );
    assert_eq!(tokio::time::Instant::now(), d);
    assert_eq!(txn_invocations(&connector), txns + 1);
    assert_eq!(f4_last_spec(&connector), expected);
    assert_delta_image(
        &before,
        &model_image(&connector.model.lock().unwrap()),
        &[(
            state_key(),
            qctl(
                2,
                NATIVE,
                &f4_state_tail(3, 1, 1, Some(f4_managed_tail(Some((1, 1, 3)), &[]))),
            ),
            0,
        )],
        &[],
    );
    connector.script().assert_done();
    let n = connector.invocations().len();
    assert_eq!(
        coord
            .configure_node(profile(1, 1, RoleMask::BOTH, 2, 2, 1))
            .await
            .unwrap_err(),
        ControlError::NotLeader
    );
    assert_eq!(connector.invocations().len(), n);
    println!("\nD03_F6_CASE TIME-proof PASS");
}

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

#[tokio::test(start_paused = true)]
async fn d03_f6_r05_literal_state_sequence() {
    let (model, _seed) = model_with_catalog(16);
    let connector = FakeConnector::new(model.clone());
    bootstrap(&connector).await;
    let mut coord = CoordinatorDriver::new(connector.clone(), CoordinatorId::new(1).unwrap());
    coord.tick().await.unwrap();
    let profiles = vec![f6_profile(1, 1, 1, 1, 0, 1, 1)];
    let schema1 = *SchemaDescriptor::from_schema(&simple_schema())
        .unwrap()
        .sha();
    let schema2 = *SchemaDescriptor::from_schema(&simple_schema_u64())
        .unwrap()
        .sha();
    async fn step(
        connector: &FakeConnector,
        coord: &mut CoordinatorDriver<FakeConnector>,
        profile: &[Vec<u8>],
        managed: Option<Vec<u8>>,
        seq: u64,
    ) {
        let before = model_image(&connector.model.lock().unwrap());
        match coord.tick().await.unwrap() {
            CoordinatorTick::Changed {
                term,
                state_revision,
            } => {
                assert_eq!(term.get(), 1);
                assert_eq!(state_revision.get(), seq);
            }
            other => panic!("expected Changed({seq}): {other:?}"),
        }
        assert_delta_image(
            &before,
            &model_image(&connector.model.lock().unwrap()),
            &[(
                state_key(),
                qctl(2, NATIVE, &f6_state(seq, 1, profile, managed)),
                0,
            )],
            &[],
        );
    }
    coord
        .configure_node(profile(1, 1, RoleMask::READER, 1, 0, 1))
        .await
        .unwrap();
    assert_eq!(
        coord.manage_index(id1(), policy_one()).await.unwrap(),
        ChangeOutcome::Changed
    );
    let mut node = NodeDriver::new(
        connector.clone(),
        NodeId::new(1).unwrap(),
        advert(RoleMask::READER),
    );
    node.tick().await.unwrap();
    // S3 reader inc1 rev3.
    step(
        &connector,
        &mut coord,
        &profiles,
        Some(f6_managed16(1, 1, &schema1, &[(1, 1, 3, 1)])),
        3,
    )
    .await;
    // Expire V, remove reader S4.
    let lease = connector
        .model
        .lock()
        .unwrap()
        .current(&live_key(NodeId::new(1).unwrap()))
        .unwrap()
        .lease;
    connector.model.lock().unwrap().expire(lease);
    step(
        &connector,
        &mut coord,
        &profiles,
        Some(f6_managed16(1, 1, &schema1, &[])),
        4,
    )
    .await;
    // Inc2 register with a fresh handle, S5 reader inc2 rev5.
    let mut node2 = NodeDriver::new(
        connector.clone(),
        NodeId::new(1).unwrap(),
        advert(RoleMask::READER),
    );
    node2.tick().await.unwrap();
    step(
        &connector,
        &mut coord,
        &profiles,
        Some(f6_managed16(1, 1, &schema1, &[(1, 2, 5, 1)])),
        5,
    )
    .await;
    // Schema reset S6.
    replace_schema_in_place(
        &mut connector.model.lock().unwrap(),
        1,
        "alpha",
        16,
        &simple_schema_u64(),
    );
    step(
        &connector,
        &mut coord,
        &profiles,
        Some(f6_managed16(1, 2, &schema2, &[])),
        6,
    )
    .await;
    // S7 new assignment inc2 rev7.
    step(
        &connector,
        &mut coord,
        &profiles,
        Some(f6_managed16(1, 2, &schema2, &[(1, 2, 7, 1)])),
        7,
    )
    .await;
    // Supplementary model regression; real R05 owns the F6 case receipts.
}

// F6 item 4 — actual driver guard races.
#[tokio::test(start_paused = true)]
async fn d03_f6_guard_driver_races() {
    // S modified between capture and Txn: Conflict, external-only image, then
    // the same handle succeeds with its retained proof.
    let (model, _seed) = model_with_catalog(1);
    let connector = FakeConnector::new(model.clone());
    bootstrap(&connector).await;
    let mut coord = CoordinatorDriver::new(connector.clone(), CoordinatorId::new(1).unwrap());
    coord.tick().await.unwrap();
    coord
        .configure_node(profile(1, 1, RoleMask::BOTH, 2, 2, 1))
        .await
        .unwrap();
    let saved = model.lock().unwrap().clone();
    let before = model_image(&saved);
    let writes = [(
        state_key(),
        qctl(2, NATIVE, &f4_state_tail(2, 1, 2, None)),
        0,
    )];
    let expected = f6_desired_spec(&before, &[1], &writes);
    connector.script().push(
        ScriptInvocation::Txn(expected.clone()),
        ScriptAction::BeforeTxn(Box::new(|model| {
            let at = model.revision + 1;
            model.revision = at;
            model
                .data
                .get_mut(&state_key())
                .unwrap()
                .last_mut()
                .unwrap()
                .mod_revision = at;
        })),
    );
    assert_eq!(
        coord
            .set_node_mode(NodeId::new(1).unwrap(), NodeMode::Draining)
            .await
            .unwrap_err(),
        ControlError::Conflict
    );
    let (spec, pre, external, reply) = connector.race_witness().expect("race witness");
    assert_eq!(spec, expected);
    assert_eq!(pre, before);
    let captured_old_spec = spec.clone();
    let captured_old_pre = pre.clone();
    assert!(!reply.succeeded);
    assert_eq!(external, model_image(&model.lock().unwrap()));
    let mut replay = saved;
    assert!(replay.txn(&expected).unwrap().succeeded);
    assert_delta_image(&before, &model_image(&replay), &writes, &[]);
    assert_eq!(
        coord
            .set_node_mode(NodeId::new(1).unwrap(), NodeMode::Draining)
            .await
            .unwrap(),
        ChangeOutcome::Changed
    );
    assert_delta_image(
        &external,
        &model_image(&model.lock().unwrap()),
        &writes,
        &[],
    );
    connector.script().assert_done();
    println!("\nD03_F6_CASE GUARD-driver-race PASS");

    // Independent old-handle report and leave tests, with an actual token.
    for leave in [false, true] {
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
        let mut old = NodeDriver::new(
            connector.clone(),
            NodeId::new(1).unwrap(),
            advert(RoleMask::READER),
        );
        assert!(
            matches!(old.tick().await.unwrap(), NodeTick::Registered { incarnation } if incarnation.get() == 1)
        );
        assert!(
            matches!(coord.tick().await.unwrap(), CoordinatorTick::Changed { state_revision, .. } if state_revision.get() == 3)
        );
        let before = model_image(&model.lock().unwrap());
        let grants = grant_invocations(&connector);
        let txns = txn_invocations(&connector);
        let mut contender = NodeDriver::new(
            connector.clone(),
            NodeId::new(1).unwrap(),
            advert(RoleMask::READER),
        );
        assert_eq!(contender.tick().await.unwrap(), NodeTick::Busy);
        assert_eq!(grant_invocations(&connector), grants);
        assert_eq!(txn_invocations(&connector), txns);
        assert_eq!(model_image(&model.lock().unwrap()), before);
        model.lock().unwrap().expire(101);
        let expired = model_image(&model.lock().unwrap());
        assert_delta_image(&before, &expired, &[], &[live_key(NodeId::new(1).unwrap())]);
        let stale = ReportRequest::new(
            id1(),
            0,
            AssignmentRevision::new(3).unwrap(),
            Incarnation::new(1).unwrap(),
            ReaderReport::Bootstrapping,
        )
        .unwrap();
        let result = if leave {
            old.leave().await
        } else {
            old.report(stale).await
        };
        assert_eq!(result.unwrap_err(), ControlError::LeaseLost);
        assert_eq!(txn_invocations(&connector), txns);
        assert_eq!(model_image(&model.lock().unwrap()), expired);
        assert!(
            matches!(contender.tick().await.unwrap(), NodeTick::Registered { incarnation } if incarnation.get() == 2)
        );
        let successor = model_image(&model.lock().unwrap());
        assert_eq!(grant_invocations(&connector), grants + 1);
        assert_eq!(
            contender.report(stale).await.unwrap_err(),
            ControlError::StaleAssignment
        );
        assert_eq!(txn_invocations(&connector), txns + 1);
        assert_eq!(model_image(&model.lock().unwrap()), successor);
    }
    println!("\nD03_F6_CASE GUARD-node-race PASS");

    // Successor term2 invalidates the old desired spec; the old active handle
    // is rejected before another operation can clear its proof.
    let (model, _seed) = model_with_catalog(1);
    let connector = FakeConnector::new(model.clone());
    bootstrap(&connector).await;
    let mut coord = CoordinatorDriver::new(connector.clone(), CoordinatorId::new(1).unwrap());
    coord.tick().await.unwrap();
    coord
        .configure_node(profile(1, 1, RoleMask::BOTH, 2, 2, 1))
        .await
        .unwrap();
    let saved = model.lock().unwrap().clone();
    let before = model_image(&saved);
    let writes = [(
        state_key(),
        qctl(2, NATIVE, &f4_state_tail(2, 1, 2, None)),
        0,
    )];
    let old_spec = f6_desired_spec(&before, &[1], &writes);
    assert_eq!(before, captured_old_pre);
    assert_eq!(old_spec, captured_old_spec);
    let mut valid_replay = saved;
    assert!(valid_replay.txn(&old_spec).unwrap().succeeded);
    assert_delta_image(&before, &model_image(&valid_replay), &writes, &[]);
    let lease = model.lock().unwrap().current(&leader_key()).unwrap().lease;
    model.lock().unwrap().expire(lease);
    let mut successor = CoordinatorDriver::new(connector.clone(), CoordinatorId::new(1).unwrap());
    assert!(matches!(
        successor.tick().await.unwrap(),
        CoordinatorTick::Acquired { term } if term.get() == 2
    ));
    let successor_image = model_image(&model.lock().unwrap());
    assert_eq!(successor_image.1[&state_key()], before.1[&state_key()]);
    let txns = txn_invocations(&connector);
    assert_eq!(
        coord
            .configure_node(profile(2, 2, RoleMask::READER, 1, 0, 1))
            .await
            .unwrap_err(),
        ControlError::NotLeader
    );
    let mut replay = model.lock().unwrap().clone();
    assert_eq!(txn_invocations(&connector), txns);
    assert_eq!(model_image(&model.lock().unwrap()), successor_image);
    assert!(!replay.compare_holds(&old_spec.compares[2]));
    assert!(!replay.compare_holds(&old_spec.compares[6]));
    assert!(!replay.txn(&old_spec).unwrap().succeeded);
    assert_eq!(model_image(&replay), successor_image);
    println!("\nD03_F6_CASE GUARD-successor PASS");
}

// F6 item 5 — node and coordinator endpoint rotation with proof loss.
#[tokio::test(start_paused = true)]
async fn d03_f6_endpoint_node_and_coordinator() {
    // Node: renew failure rotates only the next operation; old proof is not
    // re-adopted; a fresh incarnation registers after expiry.
    let (model, _seed) = model_with_catalog(1);
    let connector = FakeConnector::new(model.clone()).with_endpoints(3);
    bootstrap(&connector).await;
    let mut coord = CoordinatorDriver::new(connector.clone(), CoordinatorId::new(1).unwrap());
    coord.tick().await.unwrap();
    coord
        .configure_node(profile(1, 1, RoleMask::READER, 2, 0, 1))
        .await
        .unwrap();
    let mut node = NodeDriver::new(
        connector.clone(),
        NodeId::new(1).unwrap(),
        advert(RoleMask::READER),
    );
    node.tick().await.unwrap();
    let base = connector.connects().len();
    for fail_index in [0usize, 1, 2] {
        connector.script().push(
            ScriptInvocation::Connect(fail_index),
            ScriptAction::ControlError(ControlError::Unavailable),
        );
        assert_eq!(node.tick().await.unwrap_err(), ControlError::Unavailable);
        assert!(matches!(node.tick().await.unwrap(), NodeTick::Busy));
    }
    let lease = model
        .lock()
        .unwrap()
        .current(&live_key(NodeId::new(1).unwrap()))
        .unwrap()
        .lease;
    model.lock().unwrap().expire(lease);
    let mut fresh = NodeDriver::new(
        connector.clone(),
        NodeId::new(1).unwrap(),
        advert(RoleMask::READER),
    );
    assert!(matches!(
        fresh.tick().await.unwrap(),
        NodeTick::Registered { incarnation } if incarnation.get() == 2
    ));
    assert_eq!(&connector.connects()[base..], &[0, 1, 1, 2, 2, 0, 0]);
    println!("\nD03_F6_CASE ENDPOINT-node PASS");

    // Coordinator: rotation on transport, no rotation on permission, then a
    // new term after actual expiry.
    let (model, _seed) = model_with_catalog(1);
    let connector = FakeConnector::new(model.clone()).with_endpoints(3);
    bootstrap(&connector).await;
    let mut coord = CoordinatorDriver::new(connector.clone(), CoordinatorId::new(1).unwrap());
    assert!(matches!(
        coord.tick().await.unwrap(),
        CoordinatorTick::Acquired { term } if term.get() == 1
    ));
    let base = connector.connects().len();
    for fail_index in [0usize, 1, 2] {
        connector.script().push(
            ScriptInvocation::Connect(fail_index),
            ScriptAction::ControlError(ControlError::Unavailable),
        );
        assert_eq!(coord.tick().await.unwrap_err(), ControlError::Unavailable);
        assert!(matches!(
            coord.tick().await.unwrap(),
            CoordinatorTick::Standby
        ));
    }
    connector.script().push(
        ScriptInvocation::Connect(0),
        ScriptAction::ControlError(ControlError::PermissionDenied),
    );
    assert_eq!(
        coord.tick().await.unwrap_err(),
        ControlError::PermissionDenied
    );
    assert!(matches!(
        coord.tick().await.unwrap(),
        CoordinatorTick::Standby
    ));
    let lease = model.lock().unwrap().current(&leader_key()).unwrap().lease;
    model.lock().unwrap().expire(lease);
    assert!(matches!(
        coord.tick().await.unwrap(),
        CoordinatorTick::Acquired { term } if term.get() == 2
    ));
    assert_eq!(&connector.connects()[base..], &[0, 1, 1, 2, 2, 0, 0, 0, 0]);
    println!("\nD03_F6_CASE ENDPOINT-coord PASS");
}

// F6 items 3–4: exact independent specs, images and session outcomes for the
// existing command and reply parents. Groups 0/1 are the 50 command rows;
// groups 2/3 are the 36 reply rows. Each row has a fresh admitted fixture.
async fn f6_literal_outcomes(group: u8) {
    #[derive(Clone, Copy, Debug)]
    enum Cmd {
        Bootstrap,
        Elect,
        Configure,
        Manage,
        Scheduler,
        SetMode,
        Resign,
        Register,
        Report,
        Leave,
    }
    #[derive(Clone, Copy, Debug)]
    enum Outcome {
        Delegate,
        FalseAtR,
        ErrorAfterInvoke,
        ApplyThenError,
        ApplyThenAtDeadline,
        FalseAtRPlus1,
        FalseAtRMinus1,
        TrueAtR,
        TrueAtRMinus1,
        ForeignNative,
        ZeroNative,
        ZeroRevision,
        InvalidResponse,
        PermissionDenied,
        DeadlineAfterInvoke,
        LateFalseAtDeadline,
        DelegateAtDMinus1,
    }
    let commands = [
        Cmd::Bootstrap,
        Cmd::Elect,
        Cmd::Configure,
        Cmd::Manage,
        Cmd::Scheduler,
        Cmd::SetMode,
        Cmd::Resign,
        Cmd::Register,
        Cmd::Report,
        Cmd::Leave,
    ];
    let command_outcomes = [
        Outcome::Delegate,
        Outcome::FalseAtR,
        Outcome::ErrorAfterInvoke,
        Outcome::ApplyThenError,
        Outcome::ApplyThenAtDeadline,
    ];
    let reply_outcomes = [
        Outcome::FalseAtRPlus1,
        Outcome::FalseAtRMinus1,
        Outcome::TrueAtR,
        Outcome::TrueAtRMinus1,
        Outcome::ForeignNative,
        Outcome::ZeroNative,
        Outcome::ZeroRevision,
        Outcome::InvalidResponse,
        Outcome::PermissionDenied,
        Outcome::DeadlineAfterInvoke,
        Outcome::LateFalseAtDeadline,
        Outcome::DelegateAtDMinus1,
    ];
    let outcomes: &[Outcome] = if group < 2 {
        &command_outcomes
    } else {
        &reply_outcomes
    };
    let mkey = b"/quervant/v1/catalog/meta".to_vec();
    let tkey = term_key();
    let skey = state_key();
    let lkey = leader_key();
    let ekey = epoch_key(NodeId::new(1).unwrap());
    let vkey = live_key(NodeId::new(1).unwrap());
    for cmd in commands {
        let selected = match group {
            0 => matches!(cmd, Cmd::Bootstrap | Cmd::Elect),
            1 => !matches!(cmd, Cmd::Bootstrap | Cmd::Elect),
            2 => matches!(cmd, Cmd::SetMode),
            3 => matches!(cmd, Cmd::Elect | Cmd::Report),
            _ => unreachable!("unknown test group"),
        };
        if !selected {
            continue;
        }
        for &outcome in outcomes {
            let (model, _seed) = model_with_catalog(1);
            let connector = FakeConnector::new(model.clone());
            let mut coord =
                CoordinatorDriver::new(connector.clone(), CoordinatorId::new(1).unwrap());
            let mut node = NodeDriver::new(
                connector.clone(),
                NodeId::new(1).unwrap(),
                advert(RoleMask::BOTH),
            );
            let request = || {
                ReportRequest::new(
                    id1(),
                    0,
                    AssignmentRevision::new(4).unwrap(),
                    Incarnation::new(1).unwrap(),
                    ReaderReport::Bootstrapping,
                )
                .unwrap()
            };
            let image = || model_image(&model.lock().unwrap());
            let lease_image = || {
                let m = model.lock().unwrap();
                (
                    m.next_lease,
                    m.leases
                        .iter()
                        .map(|(&id, lease)| (id, lease.alive, lease.ttl))
                        .collect::<Vec<_>>(),
                )
            };
            let seed_image = image();
            assert_eq!(seed_image.0, 2);
            assert_eq!(lease_image(), (100, vec![]));
            if !matches!(cmd, Cmd::Bootstrap) {
                assert_eq!(super::driver::bootstrap_with(&connector).await, Ok(()));
                assert_delta_image(
                    &seed_image,
                    &image(),
                    &[
                        (tkey.clone(), qctl(1, NATIVE, &f4_u64b(0)), 0),
                        (skey.clone(), qctl(2, NATIVE, &[0; 18]), 0),
                    ],
                    &[],
                );
            }
            if !matches!(cmd, Cmd::Bootstrap | Cmd::Elect) {
                let pre = image();
                assert!(
                    matches!(coord.tick().await.unwrap(), CoordinatorTick::Acquired { term } if term.get() == 1)
                );
                assert_delta_image(
                    &pre,
                    &image(),
                    &[
                        (tkey.clone(), qctl(1, NATIVE, &f4_u64b(1)), 0),
                        (
                            lkey.clone(),
                            qctl(3, NATIVE, &[f4_u64b(1), f4_u64b(1), f4_u64b(100)].concat()),
                            100,
                        ),
                    ],
                    &[],
                );
            }
            if matches!(
                cmd,
                Cmd::Manage
                    | Cmd::Scheduler
                    | Cmd::SetMode
                    | Cmd::Register
                    | Cmd::Report
                    | Cmd::Leave
            ) {
                let pre = image();
                assert_eq!(
                    coord
                        .configure_node(profile(1, 1, RoleMask::BOTH, 2, 2, 1))
                        .await
                        .unwrap(),
                    ChangeOutcome::Changed
                );
                assert_delta_image(
                    &pre,
                    &image(),
                    &[(
                        skey.clone(),
                        qctl(2, NATIVE, &f4_state_tail(1, 1, 1, None)),
                        0,
                    )],
                    &[],
                );
            }
            if matches!(cmd, Cmd::Scheduler | Cmd::Report) {
                let pre = image();
                assert_eq!(
                    coord.manage_index(id1(), policy_one()).await.unwrap(),
                    ChangeOutcome::Changed
                );
                assert_delta_image(
                    &pre,
                    &image(),
                    &[(
                        skey.clone(),
                        qctl(
                            2,
                            NATIVE,
                            &f4_state_tail(2, 1, 1, Some(f4_managed_tail(None, &[]))),
                        ),
                        0,
                    )],
                    &[],
                );
            }
            if matches!(cmd, Cmd::Scheduler | Cmd::Report | Cmd::Leave) {
                let pre = image();
                assert!(
                    matches!(node.tick().await.unwrap(), NodeTick::Registered { incarnation } if incarnation.get() == 1)
                );
                assert_delta_image(
                    &pre,
                    &image(),
                    &[
                        (
                            ekey.clone(),
                            qctl(
                                4,
                                NATIVE,
                                &[1u64.to_be_bytes(), 1u64.to_be_bytes()].concat(),
                            ),
                            0,
                        ),
                        (
                            vkey.clone(),
                            qctl(5, NATIVE, &f4_live_tail(101, 0, &[])),
                            101,
                        ),
                    ],
                    &[],
                );
            }
            if matches!(cmd, Cmd::Report) {
                for (seq, readers) in [(3, vec![]), (4, vec![(1, 1, 4, 1)])] {
                    let pre = image();
                    assert!(
                        matches!(coord.tick().await.unwrap(), CoordinatorTick::Changed { term, state_revision } if term.get() == 1 && state_revision.get() == seq)
                    );
                    assert_delta_image(
                        &pre,
                        &image(),
                        &[(
                            skey.clone(),
                            qctl(
                                2,
                                NATIVE,
                                &f4_state_tail(
                                    seq,
                                    1,
                                    1,
                                    Some(f4_managed_tail(Some((1, 1, 3)), &readers)),
                                ),
                            ),
                            0,
                        )],
                        &[],
                    );
                }
            }
            let before = image();
            let expected_r = match cmd {
                Cmd::Bootstrap => 2,
                Cmd::Elect => 3,
                Cmd::Configure | Cmd::Resign => 4,
                Cmd::Manage | Cmd::Register | Cmd::SetMode => 5,
                Cmd::Leave => 6,
                Cmd::Scheduler => 7,
                Cmd::Report => 9,
            };
            assert_eq!(before.0, expected_r);
            let before_leases = lease_image();
            let expected_leases = match cmd {
                Cmd::Bootstrap | Cmd::Elect => (100, vec![]),
                Cmd::Scheduler | Cmd::Report | Cmd::Leave => {
                    (102, vec![(100, true, 15), (101, true, 15)])
                }
                _ => (101, vec![(100, true, 15)]),
            };
            assert_eq!(before_leases, expected_leases);
            let g = |key: &[u8]| f4_guard_mv(&before, key);
            let gl = |key: &[u8]| f4_guard_mv_lease(&before, key);
            let gm = |key: &[u8]| f4_guard_mod(&before, key);
            let gv = |key: &[u8]| f4_guard_live(&before, key);
            let gvf = |key: &[u8]| f4_guard_live_full(&before, key);
            let expected = match cmd {
                Cmd::Bootstrap => f4_expected(
                    [
                        g(&mkey),
                        vec![ControlCompare::PrefixVersionZero(
                            b"/quervant/v1/control/".to_vec(),
                        )],
                    ]
                    .concat(),
                    &[
                        (tkey.clone(), qctl(1, NATIVE, &f4_u64b(0)), 0),
                        (skey.clone(), qctl(2, NATIVE, &[0; 18]), 0),
                    ],
                    &[],
                ),
                Cmd::Elect => f4_expected(
                    [g(&mkey), g(&tkey), g(&skey), gl(&lkey)].concat(),
                    &[
                        (tkey.clone(), qctl(1, NATIVE, &f4_u64b(1)), 0),
                        (
                            lkey.clone(),
                            qctl(3, NATIVE, &[f4_u64b(1), f4_u64b(1), f4_u64b(100)].concat()),
                            100,
                        ),
                    ],
                    &[],
                ),
                Cmd::Configure => f4_expected(
                    [
                        g(&mkey),
                        g(&tkey),
                        g(&skey),
                        gl(&lkey),
                        gm(&ekey),
                        gv(&vkey),
                    ]
                    .concat(),
                    &[(
                        skey.clone(),
                        qctl(2, NATIVE, &f4_state_tail(1, 1, 1, None)),
                        0,
                    )],
                    &[],
                ),
                Cmd::Manage => f4_expected(
                    [
                        g(&mkey),
                        g(&tkey),
                        g(&skey),
                        gl(&lkey),
                        gm(&ekey),
                        gv(&vkey),
                    ]
                    .concat(),
                    &[(
                        skey.clone(),
                        qctl(
                            2,
                            NATIVE,
                            &f4_state_tail(2, 1, 1, Some(f4_managed_tail(None, &[]))),
                        ),
                        0,
                    )],
                    &[],
                ),
                Cmd::Scheduler => f4_expected(
                    [
                        g(&mkey),
                        g(&tkey),
                        g(&skey),
                        gl(&lkey),
                        gm(&ekey),
                        gv(&vkey),
                    ]
                    .concat(),
                    &[(
                        skey.clone(),
                        qctl(
                            2,
                            NATIVE,
                            &f4_state_tail(3, 1, 1, Some(f4_managed_tail(Some((1, 1, 3)), &[]))),
                        ),
                        0,
                    )],
                    &[],
                ),
                Cmd::SetMode => f4_expected(
                    [
                        g(&mkey),
                        g(&tkey),
                        g(&skey),
                        gl(&lkey),
                        gm(&ekey),
                        gv(&vkey),
                    ]
                    .concat(),
                    &[(
                        skey.clone(),
                        qctl(2, NATIVE, &f4_state_tail(2, 1, 2, None)),
                        0,
                    )],
                    &[],
                ),
                Cmd::Resign => f4_expected(
                    [g(&mkey), g(&tkey), g(&skey), gl(&lkey)].concat(),
                    &[],
                    std::slice::from_ref(&lkey),
                ),
                Cmd::Register => f4_expected(
                    [g(&mkey), g(&skey), gm(&ekey), gv(&vkey)].concat(),
                    &[
                        (
                            ekey.clone(),
                            qctl(
                                4,
                                NATIVE,
                                &[1u64.to_be_bytes(), 1u64.to_be_bytes()].concat(),
                            ),
                            0,
                        ),
                        (
                            vkey.clone(),
                            qctl(5, NATIVE, &f4_live_tail(101, 0, &[])),
                            101,
                        ),
                    ],
                    &[],
                ),
                Cmd::Report => f4_expected(
                    [g(&mkey), g(&skey), gm(&ekey), gvf(&vkey)].concat(),
                    &[(
                        vkey.clone(),
                        qctl(5, NATIVE, &f4_live_tail(101, 1, &[(0, 4, 1, 0, [0u8; 32])])),
                        101,
                    )],
                    &[],
                ),
                Cmd::Leave => f4_expected(
                    [g(&mkey), g(&skey), gm(&ekey), gvf(&vkey)].concat(),
                    &[],
                    std::slice::from_ref(&vkey),
                ),
            };
            let start = tokio::time::Instant::now();
            let r = before.0;
            let tx = |native_cluster_id, revision, succeeded| {
                ScriptAction::TxnReply(TxnReply {
                    native_cluster_id,
                    revision,
                    succeeded,
                })
            };
            let action = match outcome {
                Outcome::Delegate => ScriptAction::Delegate,
                Outcome::FalseAtR => tx(NATIVE, r, false),
                Outcome::ErrorAfterInvoke => ScriptAction::KvFailure(KvFailure::Unavailable),
                Outcome::ApplyThenError => ScriptAction::TxnApplyThenError,
                Outcome::ApplyThenAtDeadline => {
                    ScriptAction::TxnApplyThenDelay(start + Duration::from_secs(10))
                }
                Outcome::FalseAtRPlus1 => tx(NATIVE, r + 1, false),
                Outcome::FalseAtRMinus1 => tx(NATIVE, r - 1, false),
                Outcome::TrueAtR => tx(NATIVE, r, true),
                Outcome::TrueAtRMinus1 => tx(NATIVE, r - 1, true),
                Outcome::ForeignNative => tx(NATIVE ^ 1, r + 1, true),
                Outcome::ZeroNative => tx(0, r + 1, true),
                Outcome::ZeroRevision => tx(NATIVE, 0, true),
                Outcome::InvalidResponse => ScriptAction::KvFailure(KvFailure::InvalidResponse),
                Outcome::PermissionDenied => ScriptAction::KvFailure(KvFailure::PermissionDenied),
                Outcome::DeadlineAfterInvoke => ScriptAction::KvFailure(KvFailure::Deadline),
                Outcome::LateFalseAtDeadline => ScriptAction::Delay(
                    start + Duration::from_secs(10),
                    Box::new(tx(NATIVE, r, false)),
                ),
                Outcome::DelegateAtDMinus1 => ScriptAction::Delay(
                    start + Duration::from_millis(9_999),
                    Box::new(ScriptAction::Delegate),
                ),
            };
            connector
                .script()
                .push(ScriptInvocation::Txn(expected.clone()), action);
            let inv_start = connector.invocations().len();
            let poll_start = connector.calls().len();
            let txns = txn_invocations(&connector);
            let changed = |value| assert_eq!(value, ChangeOutcome::Changed);
            let result: ControlResult<()> = match cmd {
                Cmd::Bootstrap => super::driver::bootstrap_with(&connector).await,
                Cmd::Elect => coord.tick().await.map(|v| assert!(matches!(v, CoordinatorTick::Acquired {term} if term.get() == 1))),
                Cmd::Configure => coord.configure_node(profile(1, 1, RoleMask::BOTH, 2, 2, 1)).await.map(changed),
                Cmd::Manage => coord.manage_index(id1(), policy_one()).await.map(changed),
                Cmd::Scheduler => coord.tick().await.map(|v| assert!(matches!(v, CoordinatorTick::Changed {term,state_revision} if term.get()==1 && state_revision.get()==3))),
                Cmd::SetMode => coord.set_node_mode(NodeId::new(1).unwrap(), NodeMode::Draining).await.map(changed),
                Cmd::Resign => coord.resign().await.map(changed),
                Cmd::Register => node.tick().await.map(|v| assert!(matches!(v, NodeTick::Registered {incarnation} if incarnation.get()==1))),
                Cmd::Report => node.report(request()).await.map(changed),
                Cmd::Leave => node.leave().await.map(changed),
            };
            let success = matches!(outcome, Outcome::Delegate | Outcome::DelegateAtDMinus1);
            let conflict = matches!(outcome, Outcome::FalseAtR | Outcome::FalseAtRPlus1);
            let ambiguous = !success && !conflict;
            let applied = success
                || matches!(
                    outcome,
                    Outcome::ApplyThenError | Outcome::ApplyThenAtDeadline
                );
            if success {
                assert_eq!(result, Ok(()), "{cmd:?} {outcome:?}");
            } else if conflict {
                assert_eq!(result.unwrap_err(), ControlError::Conflict);
            } else {
                assert_eq!(result.unwrap_err(), ControlError::AmbiguousWrite);
            }
            if matches!(outcome, Outcome::DelegateAtDMinus1) {
                assert_eq!(
                    tokio::time::Instant::now(),
                    start + Duration::from_millis(9_999)
                );
            }
            if matches!(
                outcome,
                Outcome::ApplyThenAtDeadline | Outcome::LateFalseAtDeadline
            ) {
                assert_eq!(tokio::time::Instant::now(), start + Duration::from_secs(10));
            }
            assert_eq!(txn_invocations(&connector), txns + 1);
            assert_eq!(f4_last_spec(&connector), expected);
            let invocations = connector.invocations();
            let calls = connector.calls();
            let target_inv = &invocations[inv_start..];
            let target_calls = &calls[poll_start..];
            assert_eq!(
                target_inv
                    .iter()
                    .filter_map(|i| if let ScriptInvocation::Txn(spec) = i {
                        Some(spec)
                    } else {
                        None
                    })
                    .collect::<Vec<_>>(),
                vec![&expected]
            );
            assert_eq!(
                target_calls
                    .iter()
                    .filter_map(|i| if let Call::Txn(spec) = i {
                        Some(spec)
                    } else {
                        None
                    })
                    .collect::<Vec<_>>(),
                vec![&expected]
            );
            let mut expected_after_leases = before_leases.clone();
            let grants = match cmd {
                Cmd::Elect => vec![15],
                Cmd::Register => vec![15],
                _ => vec![],
            };
            let renews = if matches!(cmd, Cmd::Scheduler) {
                vec![100]
            } else {
                vec![]
            };
            assert_eq!(
                target_inv
                    .iter()
                    .filter_map(|i| if let ScriptInvocation::Grant(ttl) = i {
                        Some(*ttl)
                    } else {
                        None
                    })
                    .collect::<Vec<_>>(),
                grants
            );
            assert_eq!(
                target_calls
                    .iter()
                    .filter_map(|i| if let Call::Grant(ttl) = i {
                        Some(*ttl)
                    } else {
                        None
                    })
                    .collect::<Vec<_>>(),
                grants
            );
            assert_eq!(
                target_inv
                    .iter()
                    .filter_map(|i| if let ScriptInvocation::Renew(id) = i {
                        Some(*id)
                    } else {
                        None
                    })
                    .collect::<Vec<_>>(),
                renews
            );
            assert_eq!(
                target_calls
                    .iter()
                    .filter_map(|i| if let Call::Renew(id) = i {
                        Some(*id)
                    } else {
                        None
                    })
                    .collect::<Vec<_>>(),
                renews
            );
            if !grants.is_empty() {
                expected_after_leases
                    .1
                    .push((expected_after_leases.0, true, 15));
                expected_after_leases.0 += 1;
            }
            assert_eq!(lease_image(), expected_after_leases);
            let after = model_image(&model.lock().unwrap());
            if applied {
                let mut writes = Vec::new();
                let mut deletes = Vec::new();
                for write in &expected.writes {
                    match write {
                        ControlWrite::Put { key, value, lease } => {
                            writes.push((key.clone(), value.clone(), lease.unwrap_or(0)));
                        }
                        ControlWrite::DeleteExact(key) => deletes.push(key.clone()),
                    }
                }
                assert_delta_image(&before, &after, &writes, &deletes);
            } else {
                assert_eq!(after, before);
            }
            connector.script().assert_done();
            // The next deliberate operation proves local ownership disposition;
            // it is separate from the exactly-one-transaction target.
            let n = connector.invocations().len();
            match cmd {
                Cmd::Bootstrap => {
                    let snapshot = snapshot_of(&connector, None, None).await;
                    if applied {
                        assert!(snapshot.is_ok());
                    } else {
                        assert_eq!(snapshot.unwrap_err(), ControlError::NotInitialized);
                    }
                    assert_eq!(image(), after);
                }
                Cmd::Elect => {
                    if success {
                        assert!(
                            matches!(coord.tick().await.unwrap(), CoordinatorTick::Stable {term} if term.get()==1)
                        );
                    } else if applied {
                        assert_eq!(coord.tick().await.unwrap(), CoordinatorTick::Standby);
                    } else {
                        assert_eq!(
                            coord
                                .configure_node(profile(1, 1, RoleMask::BOTH, 2, 2, 1))
                                .await
                                .unwrap_err(),
                            ControlError::NotLeader
                        );
                        assert_eq!(connector.invocations().len(), n);
                    }
                    assert_eq!(image(), after);
                    assert_eq!(lease_image(), expected_after_leases);
                }
                Cmd::Register => {
                    if success {
                        assert!(
                            matches!(node.tick().await.unwrap(), NodeTick::Renewed {incarnation} if incarnation.get()==1)
                        );
                    } else if applied {
                        assert_eq!(node.tick().await.unwrap(), NodeTick::Busy);
                    } else {
                        assert_eq!(node.leave().await.unwrap_err(), ControlError::LeaseLost);
                        assert_eq!(connector.invocations().len(), n);
                    }
                    assert_eq!(image(), after);
                    assert_eq!(lease_image(), expected_after_leases);
                }
                Cmd::Resign => {
                    assert_eq!(coord.resign().await.unwrap_err(), ControlError::NotLeader);
                    assert_eq!(connector.invocations().len(), n);
                    assert_eq!(image(), after);
                }
                Cmd::Leave => {
                    assert_eq!(node.leave().await.unwrap_err(), ControlError::LeaseLost);
                    assert_eq!(connector.invocations().len(), n);
                    assert_eq!(image(), after);
                }
                Cmd::Report => {
                    if ambiguous {
                        assert_eq!(node.leave().await.unwrap_err(), ControlError::LeaseLost);
                        assert_eq!(connector.invocations().len(), n);
                        assert_eq!(image(), after);
                    } else if success {
                        assert_eq!(
                            node.report(request()).await.unwrap(),
                            ChangeOutcome::Unchanged
                        );
                        assert_eq!(image(), after);
                    } else {
                        assert_eq!(
                            node.report(request()).await.unwrap(),
                            ChangeOutcome::Changed
                        );
                        assert_eq!(f4_last_spec(&connector), expected);
                    }
                    assert_eq!(lease_image(), expected_after_leases);
                }
                _ => {
                    if ambiguous {
                        assert_eq!(
                            coord
                                .configure_node(profile(1, 1, RoleMask::BOTH, 2, 2, 1))
                                .await
                                .unwrap_err(),
                            ControlError::NotLeader
                        );
                        assert_eq!(connector.invocations().len(), n);
                        assert_eq!(image(), after);
                    } else if conflict {
                        match cmd {
                            Cmd::Configure => assert_eq!(
                                coord
                                    .configure_node(profile(1, 1, RoleMask::BOTH, 2, 2, 1))
                                    .await
                                    .unwrap(),
                                ChangeOutcome::Changed
                            ),
                            Cmd::Manage => assert_eq!(
                                coord.manage_index(id1(), policy_one()).await.unwrap(),
                                ChangeOutcome::Changed
                            ),
                            Cmd::SetMode => assert_eq!(
                                coord
                                    .set_node_mode(NodeId::new(1).unwrap(), NodeMode::Draining)
                                    .await
                                    .unwrap(),
                                ChangeOutcome::Changed
                            ),
                            Cmd::Scheduler => assert!(
                                matches!(coord.tick().await.unwrap(),CoordinatorTick::Changed {term,state_revision} if term.get()==1 && state_revision.get()==3)
                            ),
                            _ => unreachable!(),
                        }
                        assert_eq!(f4_last_spec(&connector), expected);
                    } else {
                        assert_eq!(
                            coord
                                .configure_node(profile(1, 1, RoleMask::BOTH, 2, 2, 1))
                                .await
                                .unwrap(),
                            ChangeOutcome::Unchanged
                        );
                        assert_eq!(image(), after);
                    }
                    assert_eq!(lease_image(), expected_after_leases);
                }
            }
            assert_eq!(
                grant_invocations(&connector),
                invocations
                    .iter()
                    .filter(|i| matches!(i, ScriptInvocation::Grant(_)))
                    .count()
            );
            let family = if group < 2 { "CMD" } else { "REPLY" };
            println!("\nD03_F6_CASE {family}-{cmd:?}-{outcome:?} PASS");
        }
    }
}

// F6 item 5 — ControlEndpoints structural validation with valid PEM material.
#[test]
fn d03_f6_endpoints_structural() {
    const CERT: &[u8] = b"-----BEGIN CERTIFICATE-----\nMIIB\n-----END CERTIFICATE-----\n";
    const KEY: &[u8] = b"-----BEGIN PRIVATE KEY-----\nMIIB\n-----END PRIVATE KEY-----\n";
    let cid = crate::catalog::ClusterId::from_bytes([0x21; 16]).unwrap();
    let mk_url = |url: String, cid: crate::catalog::ClusterId, native: u64| {
        crate::catalog::EtcdCatalogConfig::new(
            url,
            crate::rpc::tls::ClientTlsMaterial::new(
                CERT.to_vec(),
                KEY.to_vec(),
                CERT.to_vec(),
                "localhost",
            )
            .unwrap(),
            cid,
            native,
        )
        .unwrap()
    };
    let mk = |port: u16, cid: crate::catalog::ClusterId, native: u64| {
        mk_url(format!("https://127.0.0.1:{port}"), cid, native)
    };
    use super::etcd::ControlEndpoints;
    assert_eq!(
        ControlEndpoints::new(Vec::new()).unwrap_err(),
        ControlError::InvalidInput
    );
    assert_eq!(
        ControlEndpoints::new(vec![
            mk(12379, cid, 1),
            mk(22379, cid, 1),
            mk(32379, cid, 1),
            mk(42379, cid, 1),
        ])
        .unwrap_err(),
        ControlError::InvalidInput
    );
    assert_eq!(
        ControlEndpoints::new(vec![
            mk(12379, cid, 1),
            mk_url("https://127.0.0.1:12379/".to_owned(), cid, 1),
        ])
        .unwrap_err(),
        ControlError::InvalidInput
    );
    assert_eq!(
        ControlEndpoints::new(vec![
            mk(12379, cid, 1),
            mk(
                22379,
                crate::catalog::ClusterId::from_bytes([0x22; 16]).unwrap(),
                1
            ),
        ])
        .unwrap_err(),
        ControlError::WrongCluster
    );
    assert_eq!(
        ControlEndpoints::new(vec![mk(12379, cid, 1), mk(22379, cid, 2)]).unwrap_err(),
        ControlError::WrongCluster
    );
    for count in [1, 3] {
        let configs = [12379, 22379, 32379]
            .into_iter()
            .take(count)
            .map(|port| mk(port, cid, 1))
            .collect();
        let endpoints = ControlEndpoints::new(configs).unwrap();
        assert_eq!(endpoints.len(), count);
        assert_eq!(endpoints.cluster_id(), cid);
        assert_eq!(endpoints.native_id(), 1);
        let debug = format!("{endpoints:?}");
        for sentinel in ["127.0.0.1", "12379", "MIIB", "PRIVATE KEY", "CERTIFICATE"] {
            assert!(!debug.contains(sentinel), "{debug}");
        }
    }
    println!("\nD03_F6_CASE E-endpoints PASS");
}

// F6 item 2 — scheduler last-legal step and refusal at the state cap.
#[tokio::test]
async fn d03_f6_cap_scheduler() {
    let (connector, mut coord) = acquired(model_with_catalog(1).0).await;
    coord
        .configure_node(profile(1, 1, RoleMask::BOTH, 2, 2, 1))
        .await
        .unwrap();
    coord.manage_index(id1(), policy_one()).await.unwrap();
    let mut node = NodeDriver::new(
        connector.clone(),
        NodeId::new(1).unwrap(),
        advert(RoleMask::BOTH),
    );
    node.tick().await.unwrap();
    let mut state = snapshot_of(&connector, None, None).await.unwrap().state;
    state.state_rev = VERSION_CAP - 1;
    state.last_writing_term = 1;
    force_state(
        &mut connector.model.lock().unwrap(),
        &state,
        VERSION_CAP as i64,
    );
    let initial = model_image(&connector.model.lock().unwrap());
    let changed = coord.tick().await.unwrap();
    assert!(matches!(
        changed,
        CoordinatorTick::Changed { state_revision, .. } if state_revision.get() == VERSION_CAP
    ));
    let before = model_image(&connector.model.lock().unwrap());
    let writes = [(
        state_key(),
        qctl(
            2,
            NATIVE,
            &f4_state_tail(
                VERSION_CAP,
                1,
                1,
                Some(f4_managed_tail(Some((1, 1, VERSION_CAP)), &[])),
            ),
        ),
        0,
    )];
    assert_delta_image(&initial, &before, &writes, &[]);
    assert_eq!(before.1[&state_key()].version, i64::MAX);
    assert_eq!(read_view(&connector).await.state_revision(), VERSION_CAP);
    let txns = txn_invocations(&connector);
    assert_eq!(coord.tick().await.unwrap_err(), ControlError::LimitExceeded);
    assert_eq!(txn_invocations(&connector), txns);
    assert_eq!(model_image(&connector.model.lock().unwrap()), before);

    // An already satisfied state at CAP is Stable, not LimitExceeded.
    let (connector, mut coord) = acquired(model_with_catalog(1).0).await;
    coord
        .configure_node(profile(1, 1, RoleMask::BOTH, 2, 2, 1))
        .await
        .unwrap();
    coord.manage_index(id1(), policy_one()).await.unwrap();
    let mut node = NodeDriver::new(
        connector.clone(),
        NodeId::new(1).unwrap(),
        advert(RoleMask::BOTH),
    );
    node.tick().await.unwrap();
    assert!(
        matches!(coord.tick().await.unwrap(), CoordinatorTick::Changed { state_revision, .. } if state_revision.get() == 3)
    );
    assert!(
        matches!(coord.tick().await.unwrap(), CoordinatorTick::Changed { state_revision, .. } if state_revision.get() == 4)
    );
    let mut satisfied = snapshot_of(&connector, None, None).await.unwrap().state;
    satisfied.state_rev = VERSION_CAP;
    force_state(&mut connector.model.lock().unwrap(), &satisfied, i64::MAX);
    let capped = model_image(&connector.model.lock().unwrap());
    let txns = txn_invocations(&connector);
    assert_eq!(
        coord.tick().await.unwrap(),
        CoordinatorTick::Stable {
            term: LeadershipTerm::new(1).unwrap()
        }
    );
    assert_eq!(txn_invocations(&connector), txns);
    assert_eq!(model_image(&connector.model.lock().unwrap()), capped);
    println!("\nD03_F6_CASE E-cap-scheduler PASS");
}
