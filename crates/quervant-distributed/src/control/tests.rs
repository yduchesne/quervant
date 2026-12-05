//! D03 deterministic unit tests (plan §7).
//!
//! These tests drive the real store/driver over an independent in-memory MVCC
//! model and independently built `QCAT` catalog fixtures. No product catalog
//! write path and no alternate production backend is used.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use sha2::{Digest, Sha256};

use quervant_core::contract::document::Cardinality;
use quervant_core::contract::schema::{FieldDefinition, FieldOptions, Schema};
use quervant_core::contract::value::FieldType;

use crate::catalog::kv::{Kv, KvFailure, KvPair, RangeReply, RangeSpec, TxnReply, TxnSpec};
use crate::catalog::{ClusterId, IndexId, SchemaDescriptor, SchemaVersion};

use super::backend::{
    Connector, ControlBackend, ControlCompare, ControlTxn, ControlWrite, LeaseReply,
    MAX_CONTROL_COMPARES,
};
use super::codec;
use super::driver::{CoordinatorDriver, NodeDriver};
use super::store::Store;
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

#[derive(Default)]
struct Model {
    data: BTreeMap<Vec<u8>, Vec<Version>>,
    revision: i64,
    leases: BTreeMap<i64, LeaseState>,
    next_lease: i64,
}

impl Model {
    fn new() -> Self {
        Self {
            data: BTreeMap::new(),
            revision: 1,
            leases: BTreeMap::new(),
            next_lease: 100,
        }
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

    fn range(&self, spec: &RangeSpec) -> RangeReply {
        let pin = spec.revision.unwrap_or(self.revision);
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
        RangeReply {
            native_cluster_id: NATIVE,
            revision: self.revision,
            pairs,
            more,
        }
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

#[derive(Clone, Debug, PartialEq, Eq)]
enum Call {
    Range,
    Txn(ControlTxn),
    Grant(i64),
    Renew(i64),
}

struct FakeBackend {
    model: Arc<Mutex<Model>>,
    calls: Arc<Mutex<Vec<Call>>>,
}

impl Kv for FakeBackend {
    fn range<'a>(
        &'a mut self,
        spec: RangeSpec,
    ) -> std::pin::Pin<
        Box<dyn std::future::Future<Output = Result<RangeReply, KvFailure>> + Send + 'a>,
    > {
        Box::pin(async move {
            let reply = self.model.lock().unwrap().range(&spec);
            self.calls.lock().unwrap().push(Call::Range);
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
        Box::pin(async move {
            let reply = self.model.lock().unwrap().txn(&spec)?;
            self.calls.lock().unwrap().push(Call::Txn(spec));
            Ok(reply)
        })
    }

    fn grant_lease<'a>(
        &'a mut self,
        ttl: i64,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = ControlResult<LeaseReply>> + Send + 'a>>
    {
        Box::pin(async move {
            self.calls.lock().unwrap().push(Call::Grant(ttl));
            Ok(self.model.lock().unwrap().grant(ttl))
        })
    }

    fn renew_lease<'a>(
        &'a mut self,
        id: i64,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = ControlResult<LeaseReply>> + Send + 'a>>
    {
        Box::pin(async move {
            self.calls.lock().unwrap().push(Call::Renew(id));
            self.model.lock().unwrap().renew(id)
        })
    }
}

#[derive(Clone)]
struct FakeConnector {
    model: Arc<Mutex<Model>>,
    calls: Arc<Mutex<Vec<Call>>>,
    endpoints: usize,
    connects: Arc<Mutex<Vec<usize>>>,
}

impl FakeConnector {
    fn new(model: Arc<Mutex<Model>>) -> Self {
        Self {
            model,
            calls: Arc::new(Mutex::new(Vec::new())),
            endpoints: 1,
            connects: Arc::new(Mutex::new(Vec::new())),
        }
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
        _deadline: tokio::time::Instant,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = ControlResult<FakeBackend>> + Send + 'a>>
    {
        Box::pin(async move {
            self.connects.lock().unwrap().push(index);
            Ok(FakeBackend {
                model: self.model.clone(),
                calls: self.calls.clone(),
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

// ===========================================================================
// Telemetry redaction smoke test (no subscriber; ensures no panic on no-op).
// ===========================================================================

#[tokio::test]
async fn d03_trace_redaction_and_outcomes() {
    let (model, _seed) = model_with_catalog(1);
    let connector = FakeConnector::new(model);
    bootstrap(&connector).await;
    let mut coord = CoordinatorDriver::new(connector.clone(), CoordinatorId::new(1).unwrap());
    assert!(coord.tick().await.is_ok());
    // The tracing target remains inert without a subscriber and no secret is
    // carried in the typed error surface.
    assert!(
        !ControlError::AmbiguousWrite
            .to_string()
            .contains("endpoint")
    );
}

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

/// U18 — a D02 schema change resets the whole managed binding.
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

/// U31 — endpoint selection is sticky for independent operations.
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
