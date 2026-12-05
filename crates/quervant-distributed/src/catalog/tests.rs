//! D02 catalog unit and contract tests (U01–U31).
//!
//! These tests drive the real production store over an independent in-memory
//! MVCC fake at the narrow `Kv` seam. The fake is a faithful etcd-shaped model
//! (revisions, compares, atomic writes); it never reimplements the catalog
//! mutation algorithm. Expected record bytes, keys, digests and routing values
//! are literal, independently authored fixtures.

use std::collections::{BTreeMap, VecDeque};
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex};

use quervant_core::analysis::AnalyzerRegistry;
use quervant_core::analysis::registry::SchemaAnalyzerBindings;
use quervant_core::contract::document::{Cardinality, DocumentKey};
use quervant_core::contract::schema::{FieldDefinition, FieldOptions, PostingsDetail, Schema};
use quervant_core::contract::value::FieldType;
use tonic::Code;

use super::codec::{IndexRecord, MetaRecord, NameRecord, ReceiptRecord, SchemaRecord};
use super::etcd::{map_error, map_status, range_reply_from, txn_reply_from, validate_endpoint};
use super::kv::{
    CompareSpec, Kv, KvFailure, KvPair, RangeReply, RangeSpec, TxnReply, TxnSpec, WriteSpec,
    prefix_end,
};
use super::schema::SchemaDescriptor;
use super::selection::{CatalogSelection, IndexSelector, IndexSetRequest, MAX_INDEX_SELECTORS};
use super::store::{
    CATALOG_PREFIX, Catalog, NAMESPACE_PREFIX, OPERATION_BUDGET, check_deadline, finish_read,
    index_key, meta_key, name_key, op_key, schema_key, with_deadline,
};
use super::types::{
    CatalogError, CatalogVersion, CatalogView, ClusterId, EntryVersion, IndexId, IndexLifecycle,
    IndexName, OperationId, RoutingTopology, SchemaVersion,
};

// ---------------------------------------------------------------------------
// Literal fixtures (Appendix A).
// ---------------------------------------------------------------------------

const NATIVE: u64 = 0x0102_0304_0506_0708;
const META_HEX: &str = "51434154000101000000002821212121212121212121212121212121010203040506070800000000000000010000000000000000af8a07c050c136c25b355cdc75a084900d6ef310f8f8941e5ee96ae456919f2d";
const META_AFTER_CREATE_HEX: &str = "51434154000101000000002821212121212121212121212121212121010203040506070800000000000000020000000000000001ea95e0be3a6883a72266b005b971c8ed4e6d83d210950fbaed0fa66d64fc8dea";
const INDEX_HEX: &str = "51434154000102000000005d21212121212121212121212121212121000000000000000105616c70686101000000000000000100000000000000010a4f46f5b7d5abfd028468fac4ed2de1d6e18ee6db4f4f674ff0ae9760d84dad0000001000010000000000000001505bd65b55f6bda7a438c9e3934fd593d3b246ff3b039789ec635840f66fd8d6";
const NAME_HEX: &str = "51434154000103000000001e2121212121212121212121212121212105616c7068610000000000000001e2a1ab98ce8502572c2504b3a2b6034f55f2b1088a8557efd4853528188aa44f";
const SCHEMA_HEX: &str = "5143415400010400000000592121212121212121212121212121212100000000000000010000000000000001000000150100010000000000000001006e04000200000000000a4f46f5b7d5abfd028468fac4ed2de1d6e18ee6db4f4f674ff0ae9760d84dad078f86e00e4d2ff9b135365164f6ff41ae22b1278d04d17833f10f69ecab9a53";
const RECEIPT_HEX: &str = "514341540001050000000080212121212121212121212121212121210101010101010101010101010101010101ea7fb084ea7c6766ba803f447d47c4e917b33bc23abe2d5f6b7acd2f228494cc0000000000000001000000000000000105616c7068610100000000000000010a4f46f5b7d5abfd028468fac4ed2de1d6e18ee6db4f4f674ff0ae9760d84dadcf86de1651c399c09c0b9d03ca5de992e71a417fe34f8028054f4edd5a6d41f6";
const CORE_DESCRIPTOR_HEX: &str = "0100010000000000000001006e0400020000000000";
const CORE_DESCRIPTOR_SHA: &str =
    "0a4f46f5b7d5abfd028468fac4ed2de1d6e18ee6db4f4f674ff0ae9760d84dad";
const CREATE_DIGEST: &str = "ea7fb084ea7c6766ba803f447d47c4e917b33bc23abe2d5f6b7acd2f228494cc";

fn hex(text: &str) -> Vec<u8> {
    (0..text.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&text[i..i + 2], 16).unwrap())
        .collect()
}

fn cid() -> ClusterId {
    ClusterId::from_bytes([0x21; 16]).unwrap()
}

fn op(n: u8) -> OperationId {
    OperationId::from_bytes([n; 16]).unwrap()
}

fn name(text: &str) -> IndexName {
    IndexName::new(text).unwrap()
}

fn id1() -> IndexId {
    IndexId::new(1).unwrap()
}

fn schema_a() -> Schema {
    let title = FieldDefinition::new(
        "title",
        FieldType::Text,
        Cardinality::Single,
        FieldOptions::indexed_stored(),
    )
    .with_analyzer("standard");
    let tag = FieldDefinition::new(
        "tag",
        FieldType::Keyword,
        Cardinality::Multi,
        FieldOptions::new(true, false, true),
    )
    .with_normalizer("keyword");
    let ts = FieldDefinition::new(
        "ts",
        FieldType::Timestamp,
        Cardinality::Single,
        FieldOptions::new(true, false, true),
    );
    let n = FieldDefinition::new(
        "n",
        FieldType::I64,
        Cardinality::Single,
        FieldOptions::new(false, true, true),
    );
    Schema::new(vec![title, tag, ts, n], Some("ts".to_owned())).unwrap()
}

fn schema_b() -> Schema {
    let title = FieldDefinition::new(
        "title",
        FieldType::Text,
        Cardinality::Single,
        FieldOptions::indexed_stored(),
    )
    .with_analyzer("standard")
    .with_postings_detail(PostingsDetail::DocsAndFreqs);
    let tag = FieldDefinition::new(
        "tag",
        FieldType::Keyword,
        Cardinality::Multi,
        FieldOptions::new(true, false, true),
    )
    .with_normalizer("keyword");
    let ts = FieldDefinition::new(
        "ts",
        FieldType::Timestamp,
        Cardinality::Single,
        FieldOptions::new(true, false, true),
    );
    let n = FieldDefinition::new(
        "n",
        FieldType::U64,
        Cardinality::Single,
        FieldOptions::new(false, true, true),
    );
    Schema::new(vec![title, tag, ts, n], Some("ts".to_owned())).unwrap()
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

// ---------------------------------------------------------------------------
// Independent in-memory MVCC fake.
// ---------------------------------------------------------------------------

#[derive(Clone)]
struct Version {
    create_rev: i64,
    mod_rev: i64,
    value: Vec<u8>,
    version: i64,
    deleted: bool,
}

#[derive(Clone, Copy, Debug)]
enum TxnBehavior {
    FailBefore(KvFailure),
    ApplyThenFail(KvFailure),
    Override(TxnReply),
}

struct Inner {
    native_id: u64,
    revision: i64,
    compacted_before: i64,
    log: BTreeMap<Vec<u8>, Vec<Version>>,
    txns: Vec<TxnSpec>,
    ranges: Vec<RangeSpec>,
    script: VecDeque<TxnBehavior>,
}

#[derive(Clone)]
struct MemoryKv {
    inner: Arc<Mutex<Inner>>,
}

impl MemoryKv {
    fn new(native_id: u64) -> Self {
        Self {
            inner: Arc::new(Mutex::new(Inner {
                native_id,
                revision: 1,
                compacted_before: 0,
                log: BTreeMap::new(),
                txns: Vec::new(),
                ranges: Vec::new(),
                script: VecDeque::new(),
            })),
        }
    }

    fn seed(&self, key: Vec<u8>, value: Vec<u8>) {
        self.seed_versioned(key, value, 1);
    }

    fn seed_versioned(&self, key: Vec<u8>, value: Vec<u8>, version: i64) {
        let mut inner = self.inner.lock().unwrap();
        inner.revision += 1;
        let rev = inner.revision;
        inner.log.insert(
            key,
            vec![Version {
                create_rev: rev,
                mod_rev: rev,
                value,
                version,
                deleted: false,
            }],
        );
    }

    /// Out-of-band overwrite: append a new version at a later revision,
    /// preserving history (so older views still observe the old bytes).
    fn overwrite(&self, key: Vec<u8>, value: Vec<u8>) {
        let mut inner = self.inner.lock().unwrap();
        inner.revision += 1;
        let rev = inner.revision;
        apply_put(&mut inner, key, value, rev);
    }

    fn raw(&self, key: &[u8]) -> Option<Vec<u8>> {
        let inner = self.inner.lock().unwrap();
        inner
            .log
            .get(key)
            .and_then(|versions| current(versions, inner.revision))
            .map(|version| version.value.clone())
    }

    fn keys_with_prefix(&self, prefix: &[u8]) -> Vec<Vec<u8>> {
        let inner = self.inner.lock().unwrap();
        inner
            .log
            .iter()
            .filter(|(key, versions)| {
                key.starts_with(prefix) && current(versions, inner.revision).is_some()
            })
            .map(|(key, _)| key.clone())
            .collect()
    }

    fn txn_count(&self) -> usize {
        self.inner.lock().unwrap().txns.len()
    }

    /// The exact RangeSpecs recorded at each fake range invocation.
    fn range_log(&self) -> Vec<RangeSpec> {
        self.inner.lock().unwrap().ranges.clone()
    }

    /// Clear only the read-call log (committed data and Txn history are kept).
    fn clear_call_log(&self) {
        self.inner.lock().unwrap().ranges.clear();
    }

    /// Full observable MVCC state (bytes + metadata) at the current revision.
    fn snapshot(&self) -> (i64, BTreeMap<Vec<u8>, RawRecord>) {
        let inner = self.inner.lock().unwrap();
        let revision = inner.revision;
        let mut map = BTreeMap::new();
        for (key, versions) in &inner.log {
            if let Some(version) = current(versions, revision) {
                map.insert(
                    key.clone(),
                    RawRecord {
                        value: version.value.clone(),
                        create_revision: version.create_rev,
                        mod_revision: version.mod_rev,
                        version: version.version,
                        lease: 0,
                    },
                );
            }
        }
        (revision, map)
    }

    /// Apply root-like raw changes atomically at ONE new revision (fixture only).
    fn apply_changes(&self, changes: Vec<RawChange>) {
        let mut inner = self.inner.lock().unwrap();
        inner.revision += 1;
        let rev = inner.revision;
        for change in changes {
            match change {
                RawChange::Put(key, value) => apply_put(&mut inner, key, value, rev),
                RawChange::DeleteExact(key) => apply_delete(&mut inner, key, rev),
            }
        }
    }

    fn last_txn(&self) -> TxnSpec {
        self.inner.lock().unwrap().txns.last().cloned().unwrap()
    }

    fn push_behavior(&self, behavior: TxnBehavior) {
        self.inner.lock().unwrap().script.push_back(behavior);
    }

    fn compact_to(&self, revision: i64) {
        self.inner.lock().unwrap().compacted_before = revision;
    }

    fn revision(&self) -> i64 {
        self.inner.lock().unwrap().revision
    }

    fn rename_txns(&self) -> usize {
        let inner = self.inner.lock().unwrap();
        inner
            .txns
            .iter()
            .filter(|txn| {
                txn.compares.iter().any(
                    |c| matches!(c, CompareSpec::VersionEq(k, 0) if k == &name_key(&name("beta"))),
                )
            })
            .count()
    }
}

fn current(versions: &[Version], revision: i64) -> Option<&Version> {
    let best = versions
        .iter()
        .rev()
        .find(|version| version.mod_rev <= revision)?;
    if best.deleted { None } else { Some(best) }
}

fn eval_compare(inner: &Inner, compare: &CompareSpec) -> bool {
    match compare {
        CompareSpec::VersionEq(key, expected) => {
            inner
                .log
                .get(key)
                .and_then(|versions| current(versions, inner.revision))
                .map_or(0, |version| version.version)
                == *expected
        }
        CompareSpec::ModRevisionEq(key, expected) => {
            inner
                .log
                .get(key)
                .and_then(|versions| current(versions, inner.revision))
                .map_or(0, |version| version.mod_rev)
                == *expected
        }
        CompareSpec::ValueEq(key, expected) => inner
            .log
            .get(key)
            .and_then(|versions| current(versions, inner.revision))
            .is_some_and(|version| &version.value == expected),
        CompareSpec::PrefixVersionZero(prefix) => inner.log.iter().all(|(key, versions)| {
            !key.starts_with(prefix) || current(versions, inner.revision).is_none()
        }),
    }
}

fn apply_put(inner: &mut Inner, key: Vec<u8>, value: Vec<u8>, rev: i64) {
    let versions = inner.log.entry(key).or_default();
    match versions.last().cloned() {
        Some(last) if !last.deleted => versions.push(Version {
            create_rev: last.create_rev,
            mod_rev: rev,
            value,
            version: last.version + 1,
            deleted: false,
        }),
        _ => versions.push(Version {
            create_rev: rev,
            mod_rev: rev,
            value,
            version: 1,
            deleted: false,
        }),
    }
}

fn apply_delete(inner: &mut Inner, key: Vec<u8>, rev: i64) {
    if let Some(versions) = inner.log.get_mut(&key)
        && let Some(last) = versions.last().cloned()
        && !last.deleted
    {
        versions.push(Version {
            create_rev: last.create_rev,
            mod_rev: rev,
            value: Vec::new(),
            version: last.version + 1,
            deleted: true,
        });
    }
}

/// One observable MVCC record in the independent test oracle.
#[derive(Clone, Debug, PartialEq, Eq)]
struct RawRecord {
    value: Vec<u8>,
    create_revision: i64,
    mod_revision: i64,
    version: i64,
    lease: i64,
}

/// A root-like raw mutation used only by the test fixture.
#[derive(Clone, Debug)]
enum RawChange {
    Put(Vec<u8>, Vec<u8>),
    DeleteExact(Vec<u8>),
}

fn do_range(inner: &Inner, spec: &RangeSpec) -> Result<RangeReply, KvFailure> {
    let revision = spec.revision.unwrap_or(inner.revision);
    if revision > inner.revision {
        // A requested future revision is not a valid historical read.
        return Err(KvFailure::InvalidResponse);
    }
    if spec.revision.is_some() && revision < inner.compacted_before {
        return Err(KvFailure::Compacted);
    }
    if revision <= 0 {
        return Err(KvFailure::InvalidResponse);
    }
    let mut pairs: Vec<KvPair> = Vec::new();
    for (key, versions) in &inner.log {
        let in_range = match &spec.end {
            None => key.as_slice() == spec.start.as_slice(),
            Some(end) => key.as_slice() >= spec.start.as_slice() && key.as_slice() < end.as_slice(),
        };
        if !in_range {
            continue;
        }
        if let Some(version) = current(versions, revision) {
            pairs.push(KvPair {
                key: key.clone(),
                value: version.value.clone(),
                create_revision: version.create_rev,
                mod_revision: version.mod_rev,
                version: version.version,
                lease: 0,
            });
        }
    }
    pairs.sort_by(|a, b| a.key.cmp(&b.key));
    let more = pairs.len() as i64 > spec.limit;
    if pairs.len() as i64 > spec.limit {
        pairs.truncate(usize::try_from(spec.limit).unwrap());
    }
    Ok(RangeReply {
        native_cluster_id: inner.native_id,
        revision,
        pairs,
        more,
    })
}

fn do_apply(inner: &mut Inner, spec: &TxnSpec) -> TxnReply {
    if !spec
        .compares
        .iter()
        .all(|compare| eval_compare(inner, compare))
    {
        return TxnReply {
            native_cluster_id: inner.native_id,
            revision: inner.revision,
            succeeded: false,
        };
    }
    inner.revision += 1;
    let rev = inner.revision;
    for write in &spec.success {
        match write {
            WriteSpec::Put(key, value) => apply_put(inner, key.clone(), value.clone(), rev),
            WriteSpec::DeleteExact(key) => apply_delete(inner, key.clone(), rev),
        }
    }
    TxnReply {
        native_cluster_id: inner.native_id,
        revision: rev,
        succeeded: true,
    }
}

impl Kv for MemoryKv {
    fn range<'a>(
        &'a mut self,
        spec: RangeSpec,
    ) -> Pin<Box<dyn Future<Output = Result<RangeReply, KvFailure>> + Send + 'a>> {
        let result = {
            let mut inner = self.inner.lock().unwrap();
            inner.ranges.push(spec.clone());
            do_range(&inner, &spec)
        };
        Box::pin(async move { result })
    }

    fn txn<'a>(
        &'a mut self,
        spec: TxnSpec,
    ) -> Pin<Box<dyn Future<Output = Result<TxnReply, KvFailure>> + Send + 'a>> {
        let result = {
            let mut inner = self.inner.lock().unwrap();
            inner.txns.push(spec.clone());
            match inner.script.pop_front() {
                None => Ok(do_apply(&mut inner, &spec)),
                Some(TxnBehavior::FailBefore(failure)) => Err(failure),
                Some(TxnBehavior::ApplyThenFail(failure)) => {
                    let _ = do_apply(&mut inner, &spec);
                    Err(failure)
                }
                Some(TxnBehavior::Override(reply)) => Ok(reply),
            }
        };
        Box::pin(async move { result })
    }
}

/// A fake that never completes, for strict-deadline tests.
struct NeverKv;

impl Kv for NeverKv {
    fn range<'a>(
        &'a mut self,
        _spec: RangeSpec,
    ) -> Pin<Box<dyn Future<Output = Result<RangeReply, KvFailure>> + Send + 'a>> {
        Box::pin(std::future::pending())
    }

    fn txn<'a>(
        &'a mut self,
        _spec: TxnSpec,
    ) -> Pin<Box<dyn Future<Output = Result<TxnReply, KvFailure>> + Send + 'a>> {
        Box::pin(std::future::pending())
    }
}

async fn bootstrapped() -> (Catalog<MemoryKv>, MemoryKv) {
    let kv = MemoryKv::new(NATIVE);
    let catalog = Catalog::bootstrap_new(kv.clone(), cid(), NATIVE)
        .await
        .expect("bootstrap");
    (catalog, kv)
}

async fn created_alpha() -> (Catalog<MemoryKv>, MemoryKv) {
    let (mut catalog, kv) = bootstrapped().await;
    catalog
        .create(op(1), name("alpha"), &simple_schema(), 16)
        .await
        .expect("create");
    (catalog, kv)
}

// ---------------------------------------------------------------------------
// U01 — identities.
// ---------------------------------------------------------------------------

#[test]
fn d02_u01_identity_parsing_and_order() {
    let c = ClusterId::parse("21212121212121212121212121212121").unwrap();
    assert_eq!(c.to_string(), "21212121212121212121212121212121");
    assert_eq!(c, cid());
    assert!(ClusterId::parse("00000000000000000000000000000000").is_err());
    assert!(ClusterId::parse("2121212121212121212121212121212").is_err());
    assert!(ClusterId::parse("2A212121212121212121212121212121").is_err());
    assert!(ClusterId::parse("zz2121212121212121212121212121zz").is_err());

    let o = OperationId::parse("01010101010101010101010101010101").unwrap();
    assert_eq!(o, op(1));
    assert_eq!(o.to_string(), "01010101010101010101010101010101");
    assert!(OperationId::parse("00000000000000000000000000000000").is_err());
    assert_ne!(o.to_string(), c.to_string());

    assert!(IndexId::new(0).is_err());
    for value in [1u64, 2, 15, 16, 255, 256, u64::MAX] {
        let id = IndexId::new(value).unwrap();
        assert_eq!(id.to_string(), format!("{value:016x}"));
        assert_eq!(IndexId::parse(&format!("{value:016x}")).unwrap(), id);
    }
    assert!(IndexId::parse("0000000000000000").is_err());
    assert!(IndexId::parse("000000000000000A").is_err());

    let mut ids = [
        IndexId::new(256).unwrap(),
        IndexId::new(1).unwrap(),
        IndexId::new(16).unwrap(),
    ];
    ids.sort();
    assert_eq!(
        ids.iter().map(|id| id.get()).collect::<Vec<_>>(),
        vec![1, 16, 256]
    );
}

// ---------------------------------------------------------------------------
// U02 — names and qualified shard identity.
// ---------------------------------------------------------------------------

#[test]
fn d02_u02_names_and_qualified_shards() {
    assert!(IndexName::new("a").is_ok());
    assert!(IndexName::new("a".repeat(63)).is_ok());
    for bad in [
        "", "A", "a/b", "a.b", " a", "a ", "-a", "_a", "\u{00e9}", "a\0b",
    ] {
        assert!(IndexName::new(bad).is_err(), "{bad:?}");
    }
    assert!(IndexName::new("x".repeat(64)).is_err());
    assert!(IndexName::new("Alpha").is_err());

    let topology = RoutingTopology::new(16).unwrap();
    let a = topology.shard(cid(), id1(), 3).unwrap();
    let b = topology.shard(cid(), IndexId::new(2).unwrap(), 3).unwrap();
    assert_ne!(a, b);
    let other = ClusterId::from_bytes([0x22; 16]).unwrap();
    assert_ne!(a, topology.shard(other, id1(), 3).unwrap());
    assert!(topology.shard(cid(), id1(), 16).is_err());
}

// ---------------------------------------------------------------------------
// U03/U04/U05 — routing.
// ---------------------------------------------------------------------------

#[test]
fn d02_u03_routing_literal_table() {
    let cases: &[(&str, [u32; 4])] = &[
        ("a", [0, 1, 10, 458]),
        ("abc", [0, 0, 10, 1002]),
        ("quervant", [0, 0, 8, 504]),
        ("A", [0, 0, 9, 377]),
        (" a ", [0, 2, 12, 636]),
        ("\u{00e9}", [0, 0, 3, 851]),
        ("e\u{0301}", [0, 0, 2, 690]),
    ];
    let id = id1();
    for (key, expected) in cases {
        let document_key = DocumentKey::new(*key).unwrap();
        for (index, count) in [1u32, 3, 16, 1024].into_iter().enumerate() {
            let topology = RoutingTopology::new(count).unwrap();
            let shard = topology.route(cid(), id, &document_key);
            assert_eq!(shard.shard(), expected[index], "{key} n={count}");
            assert_eq!(
                topology.route(cid(), id, &document_key).shard(),
                shard.shard()
            );
        }
    }
    let long = DocumentKey::new("x".repeat(1024)).unwrap();
    for (index, count) in [1u32, 3, 16, 1024].into_iter().enumerate() {
        let topology = RoutingTopology::new(count).unwrap();
        assert_eq!(
            topology.route(cid(), id, &long).shard(),
            [0u32, 1, 0, 576][index]
        );
    }
    let composed = DocumentKey::new("\u{00e9}").unwrap();
    let decomposed = DocumentKey::new("e\u{0301}").unwrap();
    let topology = RoutingTopology::new(16).unwrap();
    assert_ne!(
        topology.route(cid(), id, &composed).shard(),
        topology.route(cid(), id, &decomposed).shard()
    );
    assert!(DocumentKey::new("x".repeat(1025)).is_err());
}

#[test]
fn d02_u04_routing_topology_bounds() {
    assert!(RoutingTopology::new(0).is_err());
    assert!(RoutingTopology::new(1025).is_err());
    assert!(RoutingTopology::new(u32::MAX).is_err());
    assert!(RoutingTopology::decode(16, 2, 1).is_err());
    assert!(RoutingTopology::decode(16, 1, 2).is_err());
    assert_eq!(RoutingTopology::decode(16, 1, 1).unwrap().shard_count(), 16);
    let topology = RoutingTopology::new(4).unwrap();
    assert_eq!(topology.shards().collect::<Vec<_>>(), vec![0, 1, 2, 3]);
    assert!(topology.shard(cid(), id1(), 0).is_ok());
    assert!(topology.shard(cid(), id1(), 3).is_ok());
    assert!(topology.shard(cid(), id1(), 4).is_err());
    assert!(topology.shard(cid(), id1(), u32::MAX).is_err());
}

#[test]
fn d02_u05_cross_index_identity_and_order() {
    let id16 = IndexId::new(16).unwrap();
    let id256 = IndexId::new(256).unwrap();
    assert!(id1() < id16 && id16 < id256);
    let topology = RoutingTopology::new(16).unwrap();
    let key = DocumentKey::new("quervant").unwrap();
    let a = topology.route(cid(), id1(), &key);
    let b = topology.route(cid(), id16, &key);
    assert_eq!(a.shard(), b.shard());
    assert_ne!(a, b);
}

// ---------------------------------------------------------------------------
// U06/U07/U08/U09 — schema descriptors.
// ---------------------------------------------------------------------------

#[test]
fn d02_u06_canonical_descriptor_and_reversed_order() {
    let descriptor = SchemaDescriptor::from_schema(&simple_schema()).unwrap();
    assert_eq!(descriptor.bytes(), hex(CORE_DESCRIPTOR_HEX).as_slice());
    assert_eq!(descriptor.sha(), &hex(CORE_DESCRIPTOR_SHA)[..]);

    let a = SchemaDescriptor::from_schema(&schema_a()).unwrap();
    let reversed = Schema::new(
        vec![
            FieldDefinition::new(
                "n",
                FieldType::I64,
                Cardinality::Single,
                FieldOptions::new(false, true, true),
            ),
            FieldDefinition::new(
                "ts",
                FieldType::Timestamp,
                Cardinality::Single,
                FieldOptions::new(true, false, true),
            ),
            FieldDefinition::new(
                "tag",
                FieldType::Keyword,
                Cardinality::Multi,
                FieldOptions::new(true, false, true),
            )
            .with_normalizer("keyword"),
            FieldDefinition::new(
                "title",
                FieldType::Text,
                Cardinality::Single,
                FieldOptions::indexed_stored(),
            )
            .with_analyzer("standard"),
        ],
        Some("ts".to_owned()),
    )
    .unwrap();
    let b = SchemaDescriptor::from_schema(&reversed).unwrap();
    assert_eq!(a.bytes(), b.bytes());
    assert_eq!(a.sha(), b.sha());

    let c = SchemaDescriptor::from_schema(&schema_b()).unwrap();
    assert_ne!(a.bytes(), c.bytes());
    assert_eq!(&c.bytes()[..2], &[2, 0], "descriptor v2 for reduced detail");
    assert_eq!(
        SchemaDescriptor::decode(a.bytes())
            .unwrap()
            .to_schema()
            .unwrap()
            .primary_timestamp(),
        Some("ts")
    );
}

#[test]
fn d02_u07_schema_admission_rejections() {
    let bare_text = FieldDefinition::new(
        "title",
        FieldType::Text,
        Cardinality::Single,
        FieldOptions::indexed_stored(),
    );
    assert_eq!(
        SchemaDescriptor::from_schema(&Schema::new(vec![bare_text], None).unwrap()).unwrap_err(),
        CatalogError::InvalidInput
    );
    let bare_keyword = FieldDefinition::new(
        "tag",
        FieldType::Keyword,
        Cardinality::Single,
        FieldOptions::new(true, false, false),
    );
    assert_eq!(
        SchemaDescriptor::from_schema(&Schema::new(vec![bare_keyword], None).unwrap()).unwrap_err(),
        CatalogError::InvalidInput
    );
    let unknown = FieldDefinition::new(
        "title",
        FieldType::Text,
        Cardinality::Single,
        FieldOptions::indexed_stored(),
    )
    .with_analyzer("nope");
    assert!(SchemaDescriptor::from_schema(&Schema::new(vec![unknown], None).unwrap()).is_err());
    let wrong_norm = FieldDefinition::new(
        "tag",
        FieldType::Keyword,
        Cardinality::Single,
        FieldOptions::new(true, false, false),
    )
    .with_normalizer("standard");
    assert!(SchemaDescriptor::from_schema(&Schema::new(vec![wrong_norm], None).unwrap()).is_err());

    let long_name = FieldDefinition::new(
        "x".repeat(129),
        FieldType::I64,
        Cardinality::Single,
        FieldOptions::new(false, true, false),
    );
    assert_eq!(
        SchemaDescriptor::from_schema(&Schema::new(vec![long_name], None).unwrap()).unwrap_err(),
        CatalogError::LimitExceeded
    );
    assert_eq!(
        SchemaDescriptor::from_schema(&Schema::new(Vec::new(), None).unwrap()).unwrap_err(),
        CatalogError::InvalidInput
    );
    let too_many: Vec<_> = (0..=super::schema::MAX_FIELDS)
        .map(|i| {
            FieldDefinition::new(
                format!("f{i}"),
                FieldType::I64,
                Cardinality::Single,
                FieldOptions::new(false, true, false),
            )
        })
        .collect();
    assert_eq!(
        SchemaDescriptor::from_schema(&Schema::new(too_many, None).unwrap()).unwrap_err(),
        CatalogError::LimitExceeded
    );
}

#[test]
fn d02_u08_persisted_descriptor_corruption() {
    let descriptor = SchemaDescriptor::from_schema(&simple_schema()).unwrap();
    let bytes = descriptor.bytes().to_vec();
    assert!(SchemaDescriptor::decode(&bytes[..bytes.len() - 1]).is_err());
    let mut extra = bytes.clone();
    extra.push(0);
    assert!(SchemaDescriptor::decode(&extra).is_err());
    let mut bad_version = bytes.clone();
    bad_version[0] = 9;
    assert!(SchemaDescriptor::decode(&bad_version).is_err());
    let mut wrong_sha = *descriptor.sha();
    wrong_sha[0] ^= 0xff;
    assert_eq!(
        SchemaDescriptor::decode_with_sha(&bytes, &wrong_sha).unwrap_err(),
        CatalogError::CorruptMetadata
    );
    assert!(SchemaDescriptor::decode(&[]).is_err());
}

#[test]
fn d02_u09_binding_fingerprint_mismatch_is_incompatible() {
    let a = SchemaDescriptor::from_schema(&schema_a()).unwrap();
    let registry = AnalyzerRegistry::builtin();
    let fingerprint = *registry.get("standard").unwrap().fingerprint().as_bytes();
    let bytes = a.bytes();
    let position = bytes
        .windows(fingerprint.len())
        .position(|window| window == fingerprint)
        .expect("analyzer fingerprint present");
    let mut mutated = bytes.to_vec();
    mutated[position] ^= 0xff;
    assert_eq!(
        SchemaDescriptor::decode(&mutated).unwrap_err(),
        CatalogError::IncompatibleSchema
    );
}

// ---------------------------------------------------------------------------
// U10/U11/U12 — record codec and metadata validation.
// ---------------------------------------------------------------------------

#[test]
fn d02_u10_literal_record_vectors() {
    let descriptor = SchemaDescriptor::from_schema(&simple_schema()).unwrap();
    let meta = MetaRecord {
        cluster_id: cid(),
        native_etcd_id: NATIVE,
        next_index: 1,
        catalog_version: CatalogVersion::new(0),
    };
    assert_eq!(meta.encode().unwrap(), hex(META_HEX));
    assert_eq!(MetaRecord::decode(&hex(META_HEX)).unwrap(), meta);

    let index = IndexRecord {
        cluster_id: cid(),
        index_id: id1(),
        name: name("alpha"),
        lifecycle: IndexLifecycle::Creating,
        entry_version: EntryVersion::new(1).unwrap(),
        schema_version: SchemaVersion::INITIAL,
        schema_sha: *descriptor.sha(),
        routing: RoutingTopology::new(16).unwrap(),
    };
    assert_eq!(index.encode().unwrap(), hex(INDEX_HEX));
    assert_eq!(IndexRecord::decode(&hex(INDEX_HEX)).unwrap(), index);

    let name_record = NameRecord {
        cluster_id: cid(),
        name: name("alpha"),
        index_id: id1(),
    };
    assert_eq!(name_record.encode().unwrap(), hex(NAME_HEX));

    let schema_record = SchemaRecord {
        cluster_id: cid(),
        index_id: id1(),
        schema_version: SchemaVersion::INITIAL,
        descriptor: descriptor.bytes().to_vec(),
        schema_sha: *descriptor.sha(),
    };
    assert_eq!(schema_record.encode().unwrap(), hex(SCHEMA_HEX));

    let receipt = ReceiptRecord {
        cluster_id: cid(),
        operation_id: op(1),
        command_kind: super::types::command_tag::CREATE,
        command_sha: hex(CREATE_DIGEST).try_into().unwrap(),
        catalog_version: CatalogVersion::new(1),
        index_id: id1(),
        resulting_name: name("alpha"),
        resulting_lifecycle: IndexLifecycle::Creating,
        resulting_schema_version: SchemaVersion::INITIAL,
        resulting_schema_sha: *descriptor.sha(),
    };
    assert_eq!(receipt.encode().unwrap(), hex(RECEIPT_HEX));
    assert_eq!(ReceiptRecord::decode(&hex(RECEIPT_HEX)).unwrap(), receipt);

    assert_eq!(meta_key(), b"/quervant/v1/catalog/meta".to_vec());
    assert_eq!(
        index_key(id1()),
        b"/quervant/v1/catalog/indexes/0000000000000001".to_vec()
    );
    assert_eq!(
        name_key(&name("alpha")),
        b"/quervant/v1/catalog/names/alpha".to_vec()
    );
    assert_eq!(
        schema_key(id1(), SchemaVersion::INITIAL),
        b"/quervant/v1/catalog/schemas/0000000000000001/0000000000000001".to_vec()
    );
    assert_eq!(
        op_key(op(1)),
        b"/quervant/v1/catalog/ops/01010101010101010101010101010101".to_vec()
    );
    assert_eq!(
        prefix_end(b"/quervant/v1/catalog/"),
        b"/quervant/v1/catalog0".to_vec()
    );
}

#[test]
fn d02_u11_record_envelope_rejections() {
    let valid = hex(META_HEX);
    for cut in 0..valid.len() {
        assert!(MetaRecord::decode(&valid[..cut]).is_err(), "cut={cut}");
    }
    let mut extra = valid.clone();
    extra.push(0);
    assert!(MetaRecord::decode(&extra).is_err());
    let mut bad = valid.clone();
    bad[0] = b'X';
    assert!(MetaRecord::decode(&bad).is_err());
    let mut version = valid.clone();
    version[5] = 2;
    assert_eq!(
        MetaRecord::decode(&version).unwrap_err(),
        CatalogError::UnsupportedFormat
    );
    let mut reserved = valid.clone();
    reserved[7] = 1;
    assert!(MetaRecord::decode(&reserved).is_err());
    assert!(IndexRecord::decode(&valid).is_err());
    let mut length = valid.clone();
    length[11] = 0xff;
    assert!(MetaRecord::decode(&length).is_err());
    let mut checksum = valid.clone();
    let last = checksum.len() - 1;
    checksum[last] ^= 0xff;
    assert!(MetaRecord::decode(&checksum).is_err());
    // Zero index id in an otherwise well-framed index record.
    let mut zero = IndexRecord {
        cluster_id: cid(),
        index_id: id1(),
        name: name("alpha"),
        lifecycle: IndexLifecycle::Creating,
        entry_version: EntryVersion::new(1).unwrap(),
        schema_version: SchemaVersion::INITIAL,
        schema_sha: *SchemaDescriptor::from_schema(&simple_schema())
            .unwrap()
            .sha(),
        routing: RoutingTopology::new(16).unwrap(),
    };
    let good = zero.encode().unwrap();
    let id_offset = 12 + 16; // header + cid
    zero.index_id = id1();
    let _ = zero;
    let mut tampered = good.clone();
    for byte in &mut tampered[id_offset..id_offset + 8] {
        *byte = 0;
    }
    assert!(IndexRecord::decode(&tampered).is_err());
}

#[tokio::test]
async fn d02_u12_metadata_relation_validation() {
    let mut empty = Catalog::new(MemoryKv::new(NATIVE), cid(), NATIVE);
    assert_eq!(
        empty.view().await.unwrap_err(),
        CatalogError::NotInitialized
    );

    let kv = MemoryKv::new(NATIVE);
    kv.seed(name_key(&name("alpha")), hex(NAME_HEX));
    assert_eq!(
        Catalog::open(kv, cid(), NATIVE).await.unwrap_err(),
        CatalogError::CorruptMetadata
    );

    let kv = MemoryKv::new(NATIVE + 1);
    kv.seed(meta_key(), hex(META_HEX));
    let mut wrong = Catalog::new(kv, cid(), NATIVE);
    assert_eq!(wrong.view().await.unwrap_err(), CatalogError::WrongCluster);

    // Meta record claims catalog_version=1 but the KV version is 1 (=cv+0).
    let kv = MemoryKv::new(NATIVE);
    kv.seed_versioned(meta_key(), hex(META_AFTER_CREATE_HEX), 1);
    let mut bad = Catalog::new(kv, cid(), NATIVE);
    assert_eq!(bad.view().await.unwrap_err(), CatalogError::CorruptMetadata);
}

// ---------------------------------------------------------------------------
// U13/U14 — open and bootstrap.
// ---------------------------------------------------------------------------

#[tokio::test]
async fn d02_u13_open_is_read_only() {
    let kv = MemoryKv::new(NATIVE);
    assert_eq!(
        Catalog::open(kv.clone(), cid(), NATIVE).await.unwrap_err(),
        CatalogError::NotInitialized
    );
    assert_eq!(kv.txn_count(), 0);
    assert_eq!(kv.keys_with_prefix(b"/quervant/v1/"), Vec::<Vec<u8>>::new());

    let (mut catalog, kv) = bootstrapped().await;
    assert_eq!(kv.txn_count(), 1);
    assert_eq!(kv.raw(&meta_key()).unwrap(), hex(META_HEX));
    assert!(catalog.view().await.is_ok());
    assert!(Catalog::open(kv.clone(), cid(), NATIVE).await.is_ok());
    assert_eq!(kv.txn_count(), 1);

    let kv = MemoryKv::new(NATIVE);
    kv.seed(
        b"/quervant/v1/catalog/indexes/orphan".to_vec(),
        b"x".to_vec(),
    );
    assert_eq!(
        Catalog::open(kv, cid(), NATIVE).await.unwrap_err(),
        CatalogError::CorruptMetadata
    );
}

#[tokio::test]
async fn d02_u14_bootstrap_refusals_and_ambiguity() {
    let kv = MemoryKv::new(NATIVE);
    let _ = Catalog::bootstrap_new(kv.clone(), cid(), NATIVE)
        .await
        .unwrap();
    assert_eq!(
        Catalog::bootstrap_new(kv.clone(), cid(), NATIVE)
            .await
            .unwrap_err(),
        CatalogError::AlreadyInitialized
    );
    // A foreign logical identity is rejected as the wrong cluster, never
    // reported as success and never re-bootstrapped.
    let other = ClusterId::from_bytes([0x22; 16]).unwrap();
    assert_eq!(
        Catalog::bootstrap_new(kv.clone(), other, NATIVE)
            .await
            .unwrap_err(),
        CatalogError::WrongCluster
    );

    let kv = MemoryKv::new(NATIVE);
    kv.push_behavior(TxnBehavior::FailBefore(KvFailure::Unavailable));
    assert_eq!(
        Catalog::bootstrap_new(kv.clone(), cid(), NATIVE)
            .await
            .unwrap_err(),
        CatalogError::BootstrapAmbiguous
    );
    assert!(kv.raw(&meta_key()).is_none());

    let kv = MemoryKv::new(NATIVE);
    kv.push_behavior(TxnBehavior::ApplyThenFail(KvFailure::Deadline));
    assert_eq!(
        Catalog::bootstrap_new(kv.clone(), cid(), NATIVE)
            .await
            .unwrap_err(),
        CatalogError::BootstrapAmbiguous
    );
    assert!(kv.raw(&meta_key()).is_some());

    // A compare-false bootstrap is Conflict, never success.
    let kv = MemoryKv::new(NATIVE);
    kv.seed(b"/quervant/v1/other".to_vec(), b"x".to_vec());
    let error = Catalog::bootstrap_new(kv, cid(), NATIVE).await.unwrap_err();
    assert!(matches!(
        error,
        CatalogError::Conflict | CatalogError::CorruptMetadata
    ));
}

// ---------------------------------------------------------------------------
// U15 — create commits all records atomically.
// ---------------------------------------------------------------------------

#[tokio::test]
async fn d02_u15_create_commits_all_records() {
    let (mut catalog, kv) = created_alpha().await;
    // One bootstrap transaction plus one create transaction.
    assert_eq!(kv.txn_count(), 2);
    let txn = kv.last_txn();
    assert_eq!(txn.compares.len(), 6);
    assert_eq!(txn.success.len(), 5);
    assert!(matches!(&txn.compares[0], CompareSpec::ModRevisionEq(k, _) if k == &meta_key()));
    assert_eq!(
        txn.compares[1],
        CompareSpec::ValueEq(meta_key(), hex(META_HEX))
    );
    assert_eq!(txn.compares[2], CompareSpec::VersionEq(op_key(op(1)), 0));
    assert!(
        txn.compares
            .contains(&CompareSpec::VersionEq(name_key(&name("alpha")), 0))
    );
    assert!(matches!(&txn.success[0], WriteSpec::Put(key, _) if key == &meta_key()));
    assert!(matches!(txn.success.last(), Some(WriteSpec::Put(key, _)) if key == &op_key(op(1))));

    assert_eq!(kv.raw(&meta_key()).unwrap(), hex(META_AFTER_CREATE_HEX));
    assert_eq!(kv.raw(&index_key(id1())).unwrap(), hex(INDEX_HEX));
    assert_eq!(kv.raw(&name_key(&name("alpha"))).unwrap(), hex(NAME_HEX));
    assert_eq!(
        kv.raw(&schema_key(id1(), SchemaVersion::INITIAL)).unwrap(),
        hex(SCHEMA_HEX)
    );
    assert_eq!(kv.raw(&op_key(op(1))).unwrap(), hex(RECEIPT_HEX));

    let view = catalog.view().await.unwrap();
    let receipt = catalog.get_receipt(&view, op(1)).await.unwrap().unwrap();
    assert_eq!(receipt.index_id(), id1());
    assert_eq!(receipt.catalog_version().get(), 1);
    assert_eq!(receipt.entry_version().get(), 1);
    assert_eq!(receipt.resulting_name().as_str(), "alpha");
    assert_eq!(receipt.command_sha(), &hex(CREATE_DIGEST)[..]);
    assert_eq!(receipt.resulting_lifecycle(), IndexLifecycle::Creating);
}

// ---------------------------------------------------------------------------
// U16 — allocation conflicts and limits.
// ---------------------------------------------------------------------------

#[tokio::test]
async fn d02_u16_create_conflict_and_allocation_limits() {
    let (mut first, kv) = bootstrapped().await;
    let mut second = Catalog::open(kv.clone(), cid(), NATIVE).await.unwrap();
    assert_eq!(first.view().await.unwrap().catalog_version().get(), 0);
    let _ = second.view().await.unwrap();

    first
        .create(op(1), name("alpha"), &simple_schema(), 16)
        .await
        .unwrap();
    // The second writer's compare evaluates against the newer meta and fails.
    let revision = kv.revision();
    kv.push_behavior(TxnBehavior::Override(TxnReply {
        native_cluster_id: NATIVE,
        revision: revision + 1,
        succeeded: false,
    }));
    let before = kv.txn_count();
    assert_eq!(
        second
            .create(op(2), name("beta"), &simple_schema(), 16)
            .await
            .unwrap_err(),
        CatalogError::Conflict
    );
    // No internal retry.
    assert_eq!(kv.txn_count(), before + 1);

    let mut third = Catalog::open(kv.clone(), cid(), NATIVE).await.unwrap();
    let receipt = third
        .create(op(2), name("beta"), &simple_schema(), 16)
        .await
        .unwrap();
    assert_eq!(receipt.index_id(), IndexId::new(2).unwrap());
    assert_eq!(receipt.catalog_version().get(), 2);

    // Allocation overflow / catalog ceiling refuse before any Txn.
    for (next_index, catalog_version) in [
        (u64::MAX, 0u64),
        (2u64, u64::try_from(i64::MAX - 1).unwrap()),
    ] {
        let kv = MemoryKv::new(NATIVE);
        let meta = MetaRecord {
            cluster_id: cid(),
            native_etcd_id: NATIVE,
            next_index,
            catalog_version: CatalogVersion::new(catalog_version),
        };
        kv.seed_versioned(
            meta_key(),
            meta.encode().unwrap(),
            i64::try_from(catalog_version + 1).unwrap(),
        );
        let mut catalog = Catalog::new(kv.clone(), cid(), NATIVE);
        let before = kv.txn_count();
        let result = catalog
            .create(op(9), name("omega"), &simple_schema(), 4)
            .await;
        assert!(result.is_err(), "{next_index}/{catalog_version}");
        assert_eq!(kv.txn_count(), before);
    }
}

// ---------------------------------------------------------------------------
// U17 — rename.
// ---------------------------------------------------------------------------

#[tokio::test]
async fn d02_u17_rename_transitions() {
    let (mut catalog, kv) = created_alpha().await;
    let view0 = catalog.view().await.unwrap();
    let receipt = catalog
        .rename(op(2), id1(), EntryVersion::new(1).unwrap(), name("beta"))
        .await
        .unwrap();
    assert_eq!(receipt.resulting_name().as_str(), "beta");
    assert_eq!(receipt.catalog_version().get(), 2);
    let txn = kv.last_txn();
    assert!(
        txn.success
            .contains(&WriteSpec::DeleteExact(name_key(&name("alpha"))))
    );
    let beta_record = NameRecord {
        cluster_id: cid(),
        name: name("beta"),
        index_id: id1(),
    };
    assert!(txn.success.contains(&WriteSpec::Put(
        name_key(&name("beta")),
        beta_record.encode().unwrap()
    )));

    let new_view = catalog.view().await.unwrap();
    assert!(
        catalog
            .get_by_name(&view0, &name("alpha"))
            .await
            .unwrap()
            .is_some()
    );
    assert!(
        catalog
            .get_by_name(&new_view, &name("alpha"))
            .await
            .unwrap()
            .is_none()
    );
    assert!(
        catalog
            .get_by_name(&new_view, &name("beta"))
            .await
            .unwrap()
            .is_some()
    );
    let entry = catalog.get_by_id(&new_view, id1()).await.unwrap().unwrap();
    assert_eq!(entry.metadata().routing().shard_count(), 16);
    assert_eq!(entry.metadata().schema_version(), SchemaVersion::INITIAL);

    assert_eq!(
        catalog
            .rename(op(3), id1(), EntryVersion::new(2).unwrap(), name("beta"))
            .await
            .unwrap_err(),
        CatalogError::InvalidInput
    );
    assert_eq!(
        catalog
            .rename(op(4), id1(), EntryVersion::new(1).unwrap(), name("gamma"))
            .await
            .unwrap_err(),
        CatalogError::StaleEntry
    );
    assert_eq!(
        catalog
            .rename(
                op(5),
                IndexId::new(9).unwrap(),
                EntryVersion::new(2).unwrap(),
                name("gamma")
            )
            .await
            .unwrap_err(),
        CatalogError::NotFound
    );
}

// ---------------------------------------------------------------------------
// U18 — metadata-only delete lifecycle.
// ---------------------------------------------------------------------------

#[tokio::test]
async fn d02_u18_delete_lifecycle_is_metadata_only() {
    let (mut catalog, kv) = created_alpha().await;
    let begin = catalog
        .begin_delete_unprovisioned(op(2), id1(), EntryVersion::new(1).unwrap())
        .await
        .unwrap();
    assert_eq!(
        begin.resulting_lifecycle(),
        IndexLifecycle::DeletingUnprovisioned
    );
    let version = begin.entry_version();
    assert!(kv.raw(&name_key(&name("alpha"))).is_some());
    assert_eq!(
        catalog
            .create(op(3), name("alpha"), &simple_schema(), 16)
            .await
            .unwrap_err(),
        CatalogError::NameConflict
    );

    let finish = catalog
        .finish_delete_unprovisioned(op(4), id1(), version)
        .await
        .unwrap();
    assert_eq!(finish.resulting_lifecycle(), IndexLifecycle::Deleted);
    assert!(kv.raw(&name_key(&name("alpha"))).is_none());
    let view = catalog.view().await.unwrap();
    let tombstone = catalog.get_by_id(&view, id1()).await.unwrap().unwrap();
    assert_eq!(tombstone.metadata().lifecycle(), IndexLifecycle::Deleted);
    assert!(
        catalog
            .get_by_name(&view, &name("alpha"))
            .await
            .unwrap()
            .is_none()
    );

    let recreated = catalog
        .create(op(5), name("alpha"), &simple_schema(), 16)
        .await
        .unwrap();
    assert_eq!(recreated.index_id(), IndexId::new(2).unwrap());

    assert_eq!(
        catalog
            .finish_delete_unprovisioned(op(6), id1(), finish.entry_version())
            .await
            .unwrap_err(),
        CatalogError::InvalidLifecycle
    );
}

// ---------------------------------------------------------------------------
// U19 — schema replacement history.
// ---------------------------------------------------------------------------

#[tokio::test]
async fn d02_u19_replace_schema_history() {
    let (mut catalog, kv) = created_alpha().await;
    let receipt = catalog
        .replace_schema(op(2), id1(), EntryVersion::new(1).unwrap(), &schema_a())
        .await
        .unwrap();
    assert_eq!(receipt.resulting_schema_version().get(), 2);
    let view = catalog.view().await.unwrap();
    let v1 = catalog
        .get_schema(&view, id1(), SchemaVersion::INITIAL)
        .await
        .unwrap()
        .unwrap();
    let v2 = catalog
        .get_schema(&view, id1(), SchemaVersion::new(2).unwrap())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(v1.bytes(), hex(CORE_DESCRIPTOR_HEX).as_slice());
    assert_ne!(v1.bytes(), v2.bytes());
    let entry = catalog.get_by_id(&view, id1()).await.unwrap().unwrap();
    assert_eq!(entry.metadata().routing().shard_count(), 16);
    assert_eq!(entry.metadata().schema_version().get(), 2);

    let txn_before = kv.txn_count();
    assert_eq!(
        catalog
            .replace_schema(op(3), id1(), receipt.entry_version(), &schema_a())
            .await
            .unwrap_err(),
        CatalogError::InvalidInput
    );
    assert_eq!(kv.txn_count(), txn_before);
    assert_eq!(
        catalog
            .replace_schema(op(4), id1(), EntryVersion::new(1).unwrap(), &schema_b())
            .await
            .unwrap_err(),
        CatalogError::StaleEntry
    );
}

// ---------------------------------------------------------------------------
// U20 — receipts and replay.
// ---------------------------------------------------------------------------

#[tokio::test]
async fn d02_u20_receipt_replay_and_conflicts() {
    let (mut catalog, kv) = created_alpha().await;
    let receipt = catalog
        .rename(op(2), id1(), EntryVersion::new(1).unwrap(), name("beta"))
        .await
        .unwrap();
    let txn_count = kv.txn_count();

    let replay = catalog
        .rename(op(2), id1(), EntryVersion::new(1).unwrap(), name("beta"))
        .await
        .unwrap();
    assert_eq!(replay, receipt);
    assert_eq!(kv.txn_count(), txn_count);

    assert_eq!(
        catalog
            .rename(op(2), id1(), EntryVersion::new(2).unwrap(), name("gamma"))
            .await
            .unwrap_err(),
        CatalogError::OperationConflict
    );
    assert_eq!(kv.txn_count(), txn_count);

    let begin = catalog
        .begin_delete_unprovisioned(op(3), id1(), receipt.entry_version())
        .await
        .unwrap();
    catalog
        .finish_delete_unprovisioned(op(4), id1(), begin.entry_version())
        .await
        .unwrap();
    let create_replay = catalog
        .create(op(1), name("alpha"), &simple_schema(), 16)
        .await
        .unwrap();
    assert_eq!(create_replay.index_id(), id1());
    assert_eq!(create_replay.catalog_version().get(), 1);
}

// ---------------------------------------------------------------------------
// U21 — verified compare-false leaves no writes.
// ---------------------------------------------------------------------------

#[tokio::test]
async fn d02_u21_compare_false_is_atomic_conflict() {
    let (mut catalog, kv) = created_alpha().await;
    let before_index = kv.raw(&index_key(id1()));
    let before_meta = kv.raw(&meta_key());
    let revision = kv.revision();
    kv.push_behavior(TxnBehavior::Override(TxnReply {
        native_cluster_id: NATIVE,
        revision: revision + 1,
        succeeded: false,
    }));
    let error = catalog
        .rename(op(2), id1(), EntryVersion::new(1).unwrap(), name("beta"))
        .await
        .unwrap_err();
    assert_eq!(error, CatalogError::Conflict);
    assert_eq!(kv.raw(&index_key(id1())), before_index);
    assert_eq!(kv.raw(&meta_key()), before_meta);
    assert!(kv.raw(&name_key(&name("alpha"))).is_some());
    assert!(kv.raw(&name_key(&name("beta"))).is_none());
}

// ---------------------------------------------------------------------------
// U22/U23 — ambiguity classification.
// ---------------------------------------------------------------------------

#[tokio::test]
async fn d02_u22_lost_ack_then_receipt_replay() {
    let (mut catalog, kv) = created_alpha().await;
    kv.push_behavior(TxnBehavior::ApplyThenFail(KvFailure::Deadline));
    assert_eq!(
        catalog
            .rename(op(2), id1(), EntryVersion::new(1).unwrap(), name("beta"))
            .await
            .unwrap_err(),
        CatalogError::AmbiguousWrite(op(2))
    );

    let mut fresh = Catalog::open(kv.clone(), cid(), NATIVE).await.unwrap();
    let view = fresh.view().await.unwrap();
    let receipt = fresh.get_receipt(&view, op(2)).await.unwrap().unwrap();
    assert_eq!(receipt.resulting_name().as_str(), "beta");
    let replayed = fresh
        .rename(op(2), id1(), EntryVersion::new(1).unwrap(), name("beta"))
        .await
        .unwrap();
    assert_eq!(replayed, receipt);

    let (mut catalog, kv) = created_alpha().await;
    kv.push_behavior(TxnBehavior::FailBefore(KvFailure::Unavailable));
    assert_eq!(
        catalog
            .rename(op(2), id1(), EntryVersion::new(1).unwrap(), name("beta"))
            .await
            .unwrap_err(),
        CatalogError::AmbiguousWrite(op(2))
    );
    let committed = catalog
        .rename(op(2), id1(), EntryVersion::new(1).unwrap(), name("beta"))
        .await
        .unwrap();
    assert_eq!(committed.index_id(), id1());
    // Two attempts were submitted; only the second committed.
    assert_eq!(kv.rename_txns(), 2);
    assert!(kv.raw(&name_key(&name("beta"))).is_some());
    assert_eq!(kv.raw(&name_key(&name("alpha"))), None);
}

#[tokio::test]
async fn d02_u23_invalid_replies_and_pre_write_failures() {
    let (mut catalog, kv) = created_alpha().await;
    kv.push_behavior(TxnBehavior::Override(TxnReply {
        native_cluster_id: NATIVE + 1,
        revision: 99,
        succeeded: true,
    }));
    assert_eq!(
        catalog
            .rename(op(2), id1(), EntryVersion::new(1).unwrap(), name("beta"))
            .await
            .unwrap_err(),
        CatalogError::AmbiguousWrite(op(2))
    );

    let (mut catalog, kv) = created_alpha().await;
    let current = kv.revision();
    kv.push_behavior(TxnBehavior::Override(TxnReply {
        native_cluster_id: NATIVE,
        revision: current,
        succeeded: true,
    }));
    assert_eq!(
        catalog
            .rename(op(2), id1(), EntryVersion::new(1).unwrap(), name("beta"))
            .await
            .unwrap_err(),
        CatalogError::AmbiguousWrite(op(2))
    );

    // A verified compare-false during bootstrap is a plain Conflict.
    let kv = MemoryKv::new(NATIVE);
    kv.push_behavior(TxnBehavior::Override(TxnReply {
        native_cluster_id: NATIVE,
        revision: 5,
        succeeded: false,
    }));
    assert_eq!(
        Catalog::bootstrap_new(kv, cid(), NATIVE).await.unwrap_err(),
        CatalogError::Conflict
    );
}

// ---------------------------------------------------------------------------
// U24 — view pinning and compaction.
// ---------------------------------------------------------------------------

#[tokio::test]
async fn d02_u24_view_pinning_and_expiry() {
    let (mut catalog, kv) = created_alpha().await;
    let view = catalog.view().await.unwrap();
    catalog
        .rename(op(2), id1(), EntryVersion::new(1).unwrap(), name("beta"))
        .await
        .unwrap();

    let old = catalog
        .get_by_name(&view, &name("alpha"))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(old.metadata().name().as_str(), "alpha");
    assert!(
        catalog
            .get_by_name(&view, &name("beta"))
            .await
            .unwrap()
            .is_none()
    );
    assert_eq!(
        catalog
            .get_schema(&view, id1(), SchemaVersion::INITIAL)
            .await
            .unwrap()
            .unwrap()
            .bytes(),
        hex(CORE_DESCRIPTOR_HEX).as_slice()
    );

    let foreign = CatalogView::new(
        ClusterId::from_bytes([0x22; 16]).unwrap(),
        NATIVE,
        view.revision(),
        view.catalog_version(),
    )
    .unwrap();
    assert_eq!(
        catalog.get_by_id(&foreign, id1()).await.unwrap_err(),
        CatalogError::WrongCluster
    );

    kv.compact_to(view.revision() + 1);
    assert_eq!(
        catalog
            .get_by_name(&view, &name("alpha"))
            .await
            .unwrap_err(),
        CatalogError::SnapshotExpired
    );
    assert!(catalog.view().await.is_ok());
}

// ---------------------------------------------------------------------------
// U25 — bounded pages.
// ---------------------------------------------------------------------------

#[tokio::test]
async fn d02_u25_paged_enumeration() {
    let (mut catalog, _kv) = bootstrapped().await;
    for (index, label) in ["alpha", "beta", "gamma", "delta", "epsilon"]
        .iter()
        .enumerate()
    {
        catalog
            .create(
                op(u8::try_from(index + 1).unwrap()),
                name(label),
                &simple_schema(),
                8,
            )
            .await
            .unwrap();
    }
    let view = catalog.view().await.unwrap();
    let delta = catalog
        .get_by_name(&view, &name("delta"))
        .await
        .unwrap()
        .unwrap();
    let begin = catalog
        .begin_delete_unprovisioned(
            op(20),
            delta.metadata().index_id(),
            delta.metadata().entry_version(),
        )
        .await
        .unwrap();
    catalog
        .finish_delete_unprovisioned(op(21), delta.metadata().index_id(), begin.entry_version())
        .await
        .unwrap();

    let view = catalog.view().await.unwrap();
    assert_eq!(
        catalog.list_page(&view, None, 0).await.unwrap_err(),
        CatalogError::InvalidInput
    );
    assert_eq!(
        catalog.list_page(&view, None, 33).await.unwrap_err(),
        CatalogError::InvalidInput
    );

    let mut ids = Vec::new();
    let mut after = None;
    loop {
        let page = catalog.list_page(&view, after, 2).await.unwrap();
        for entry in page.entries() {
            ids.push(entry.metadata().index_id().get());
        }
        match page.next_after() {
            Some(cursor) => after = Some(cursor),
            None => break,
        }
    }
    assert_eq!(ids, vec![1, 2, 3, 4, 5]);

    let empty = catalog
        .list_page(&view, Some(IndexId::new(5).unwrap()), 2)
        .await
        .unwrap();
    assert!(empty.entries().is_empty());
    assert!(empty.next_after().is_none());

    // A hole in the contiguous id allocation is corruption, not a short page.
    let kv = MemoryKv::new(NATIVE);
    let meta = MetaRecord {
        cluster_id: cid(),
        native_etcd_id: NATIVE,
        next_index: 3,
        catalog_version: CatalogVersion::new(1),
    };
    kv.seed_versioned(meta_key(), meta.encode().unwrap(), 2);
    let mut holed = Catalog::new(kv, cid(), NATIVE);
    let view = holed.view().await.unwrap();
    assert_eq!(
        holed.list_page(&view, None, 2).await.unwrap_err(),
        CatalogError::CorruptMetadata
    );
}

// ---------------------------------------------------------------------------
// U26/U28/U29 — adapter mapping and config validation.
// ---------------------------------------------------------------------------

#[test]
fn d02_u26_adapter_mapping_and_error_sanitization() {
    assert_eq!(
        map_status(&tonic::Status::new(
            Code::OutOfRange,
            "etcdserver: mvcc: required revision has been compacted"
        )),
        KvFailure::Compacted
    );
    assert_eq!(
        map_status(&tonic::Status::new(
            Code::OutOfRange,
            "etcdserver: mvcc: future revision"
        )),
        KvFailure::InvalidResponse
    );
    assert_eq!(
        map_status(&tonic::Status::new(Code::DeadlineExceeded, "x")),
        KvFailure::Deadline
    );
    assert_eq!(
        map_status(&tonic::Status::new(Code::PermissionDenied, "x")),
        KvFailure::PermissionDenied
    );
    assert_eq!(
        map_status(&tonic::Status::new(Code::Unauthenticated, "x")),
        KvFailure::PermissionDenied
    );
    assert_eq!(
        map_status(&tonic::Status::new(Code::Unknown, "x")),
        KvFailure::Unavailable
    );
    assert_eq!(
        map_error(&etcd_client::Error::GRpcStatus(tonic::Status::new(
            Code::Unavailable,
            "secret-message"
        ))),
        KvFailure::Unavailable
    );
    assert_eq!(
        map_error(&etcd_client::Error::Internal("boom".to_owned())),
        KvFailure::Unavailable
    );
    assert_eq!(
        map_error(&etcd_client::Error::InvalidArgs("bad".to_owned())),
        KvFailure::InvalidResponse
    );

    assert_eq!(
        range_reply_from(None, Vec::new(), false).unwrap_err(),
        KvFailure::InvalidResponse
    );
    assert_eq!(
        range_reply_from(Some((NATIVE, 0)), Vec::new(), false).unwrap_err(),
        KvFailure::InvalidResponse
    );
    assert_eq!(
        range_reply_from(Some((NATIVE, 7)), Vec::new(), false)
            .unwrap()
            .revision,
        7
    );
    assert_eq!(
        txn_reply_from(None, true).unwrap_err(),
        KvFailure::InvalidResponse
    );
    assert!(txn_reply_from(Some((NATIVE, 9)), true).unwrap().succeeded);

    let too_many = TxnSpec {
        compares: (0..17)
            .map(|i| CompareSpec::VersionEq(vec![i as u8], 0))
            .collect(),
        success: vec![WriteSpec::DeleteExact(vec![9])],
    };
    assert!(too_many.validate().is_err());
    let duplicate_writes = TxnSpec {
        compares: Vec::new(),
        success: vec![
            WriteSpec::DeleteExact(vec![1]),
            WriteSpec::DeleteExact(vec![1]),
        ],
    };
    assert!(duplicate_writes.validate().is_err());
    assert!(
        TxnSpec {
            compares: Vec::new(),
            success: Vec::new()
        }
        .validate()
        .is_err()
    );
}

#[test]
fn d02_u28_endpoint_validation_and_redaction() {
    for good in [
        "https://localhost:2379",
        "https://127.0.0.1:2379",
        "https://[::1]:2379",
    ] {
        assert!(validate_endpoint(good).is_ok(), "{good}");
    }
    for bad in [
        "http://localhost:2379",
        "https://localhost",
        "https://localhost:0",
        "https://user:pw@localhost:2379",
        "https://localhost:2379/prefix",
        "https://localhost:2379?x=1",
        "https://localhost:2379#f",
        "https://*.example.com:2379",
        "https://localhost:notaport",
    ] {
        assert!(validate_endpoint(bad).is_err(), "{bad}");
    }
    assert!(validate_endpoint(&format!("https://h:2379/{}", "x".repeat(1200))).is_err());
}

#[test]
fn d02_u29_public_error_display_has_no_payload() {
    // Fixed short messages; never raw backend text or credentials.
    for (error, text) in [
        (CatalogError::Unavailable, "unavailable"),
        (CatalogError::PermissionDenied, "permission denied"),
        (CatalogError::CorruptMetadata, "corrupt metadata"),
        (CatalogError::SnapshotExpired, "snapshot expired"),
        (CatalogError::AmbiguousWrite(op(7)), "ambiguous write"),
    ] {
        assert_eq!(error.to_string(), text);
    }
    let rendered = format!("{:?}", CatalogError::AmbiguousWrite(op(7)));
    assert!(rendered.contains("OperationId"));
}

// ---------------------------------------------------------------------------
// U27 — strict absolute deadline.
// ---------------------------------------------------------------------------

#[tokio::test(start_paused = true)]
async fn d02_u27_deadline_is_absolute_and_strict() {
    let mut catalog = Catalog::new(NeverKv, cid(), NATIVE);
    let started = tokio::time::Instant::now();
    assert_eq!(catalog.view().await.unwrap_err(), CatalogError::Deadline);
    let elapsed = tokio::time::Instant::now() - started;
    assert!(elapsed >= OPERATION_BUDGET, "elapsed {elapsed:?}");
    assert!(elapsed < OPERATION_BUDGET * 2, "elapsed {elapsed:?}");
}

// ---------------------------------------------------------------------------
// U31 — reserved selection seam.
// ---------------------------------------------------------------------------

#[tokio::test]
async fn d02_u31_reserved_selection_seam() {
    let (mut catalog, _kv) = created_alpha().await;
    let view = catalog.view().await.unwrap();
    let entry = catalog.get_by_id(&view, id1()).await.unwrap().unwrap();

    assert!(IndexSetRequest::new(Vec::new()).is_err());
    let selectors: Vec<_> = (1..=MAX_INDEX_SELECTORS)
        .map(|i| IndexSelector::Id(IndexId::new(u64::try_from(i).unwrap()).unwrap()))
        .collect();
    assert!(IndexSetRequest::new(selectors.clone()).is_ok());
    let mut too_many = selectors;
    too_many.push(IndexSelector::Name(name("z")));
    assert!(IndexSetRequest::new(too_many).is_err());
    assert!(
        IndexSetRequest::new(vec![IndexSelector::Id(id1()), IndexSelector::Id(id1())]).is_err()
    );

    let clean = CatalogSelection::new(view, vec![entry.metadata().clone()]).unwrap();
    assert_eq!(clean.entries().len(), 1);
    assert!(CatalogSelection::new(view, Vec::new()).is_err());
    let mut wrong_cluster = entry.metadata().clone();
    wrong_cluster.cluster_id = ClusterId::from_bytes([0x22; 16]).unwrap();
    assert!(CatalogSelection::new(view, vec![wrong_cluster]).is_err());
}

// ---------------------------------------------------------------------------
// Catalog prefix invariants.
// ---------------------------------------------------------------------------

#[tokio::test]
async fn d02_catalog_helper_invariants() {
    let (_catalog, kv) = created_alpha().await;
    // Exactly meta + index + name + schema + receipt; no shard/placement keys.
    assert_eq!(kv.keys_with_prefix(CATALOG_PREFIX).len(), 5);
    assert!(
        kv.keys_with_prefix(b"/quervant/v1/catalog/shards")
            .is_empty()
    );
    assert!(kv.keys_with_prefix(b"/quervant/v1/placement").is_empty());
}

// ===========================================================================
// D02-F1 corrective regression tests (RF01–RF05).
// ===========================================================================

use super::store::{CommitOutcome, classify_txn_reply};

fn pair(key: Vec<u8>, value: Vec<u8>) -> KvPair {
    KvPair {
        key,
        value,
        create_revision: 5,
        mod_revision: 5,
        version: 1,
        lease: 0,
    }
}

// --- F-U01: range request bounds and exact-reply shape ---------------------
#[test]
fn d02_f1_u01_range_request_and_reply_bounds() {
    // Exact reads may only request one record.
    assert!(RangeSpec::exact(b"k".to_vec(), None).validate().is_ok());
    assert!(
        RangeSpec {
            start: b"k".to_vec(),
            end: None,
            revision: None,
            limit: 2
        }
        .validate()
        .is_err()
    );
    // Bounded limits 1..=33 only.
    for bad in [0i64, 34, i64::MAX] {
        assert!(
            RangeSpec {
                start: b"a".to_vec(),
                end: Some(b"b".to_vec()),
                revision: None,
                limit: bad
            }
            .validate()
            .is_err(),
            "limit {bad}"
        );
    }
    // Key length 1..=256; reversed/equal end rejected.
    assert!(
        RangeSpec {
            start: Vec::new(),
            end: None,
            revision: None,
            limit: 1
        }
        .validate()
        .is_err()
    );
    assert!(
        RangeSpec {
            start: vec![b'a'; 257],
            end: None,
            revision: None,
            limit: 1
        }
        .validate()
        .is_err()
    );
    assert!(
        RangeSpec {
            start: b"b".to_vec(),
            end: Some(b"a".to_vec()),
            revision: None,
            limit: 1
        }
        .validate()
        .is_err()
    );
    // Revision must be positive.
    assert!(RangeSpec::exact(b"k".to_vec(), Some(0)).validate().is_err());

    // An exact reply returning a greater key is corruption, not success.
    let catalog = Catalog::new(MemoryKv::new(NATIVE), cid(), NATIVE);
    let mut wrong = meta_key();
    wrong.push(b'x');
    let spec = RangeSpec::exact(meta_key(), Some(10));
    let reply = RangeReply {
        native_cluster_id: NATIVE,
        revision: 10,
        pairs: vec![pair(wrong, hex(META_HEX))],
        more: false,
    };
    assert_eq!(
        catalog.validate_range(&spec, reply).unwrap_err(),
        CatalogError::CorruptMetadata
    );
    // Two pairs for an exact read is corruption.
    let reply = RangeReply {
        native_cluster_id: NATIVE,
        revision: 10,
        pairs: vec![
            pair(meta_key(), hex(META_HEX)),
            pair(meta_key(), hex(META_HEX)),
        ],
        more: false,
    };
    assert_eq!(
        catalog.validate_range(&spec, reply).unwrap_err(),
        CatalogError::CorruptMetadata
    );
    // Valid exact missing is a legitimate empty reply.
    let reply = RangeReply {
        native_cluster_id: NATIVE,
        revision: 10,
        pairs: Vec::new(),
        more: false,
    };
    assert!(catalog.validate_range(&spec, reply).is_ok());

    // Txn shape bounds.
    let none = TxnSpec {
        compares: Vec::new(),
        success: vec![WriteSpec::DeleteExact(vec![1])],
    };
    assert!(none.validate().is_err());
    let neg = TxnSpec {
        compares: vec![CompareSpec::VersionEq(vec![1], -1)],
        success: vec![WriteSpec::DeleteExact(vec![2])],
    };
    assert!(neg.validate().is_err());
    let zero_mod = TxnSpec {
        compares: vec![CompareSpec::ModRevisionEq(vec![1], 0)],
        success: vec![WriteSpec::DeleteExact(vec![2])],
    };
    assert!(zero_mod.validate().is_err());
    let too_many = TxnSpec {
        compares: (0..17)
            .map(|i| CompareSpec::VersionEq(vec![i as u8], 0))
            .collect(),
        success: vec![WriteSpec::DeleteExact(vec![9])],
    };
    assert!(too_many.validate().is_err());
    let dup = TxnSpec {
        compares: vec![CompareSpec::VersionEq(vec![1], 0)],
        success: vec![
            WriteSpec::DeleteExact(vec![1]),
            WriteSpec::DeleteExact(vec![1]),
        ],
    };
    assert!(dup.validate().is_err());
    // Two different compare kinds on the same meta key are intentional.
    let ok = TxnSpec {
        compares: vec![
            CompareSpec::ModRevisionEq(meta_key(), 1),
            CompareSpec::ValueEq(meta_key(), hex(META_HEX)),
        ],
        success: vec![WriteSpec::Put(meta_key(), hex(META_HEX))],
    };
    assert!(ok.validate().is_ok());
    assert_eq!(super::kv::MAX_KEY_BYTES, 256);
}

// --- F-U02: MVCC metadata validation --------------------------------------
#[test]
fn d02_f1_u02_mvcc_metadata_validation() {
    let catalog = Catalog::new(MemoryKv::new(NATIVE), cid(), NATIVE);
    let spec = RangeSpec::exact(meta_key(), Some(10));
    let base = || pair(meta_key(), hex(META_HEX));
    let corrupt = |mutate: &dyn Fn(&mut KvPair)| {
        let mut p = base();
        mutate(&mut p);
        let reply = RangeReply {
            native_cluster_id: NATIVE,
            revision: 10,
            pairs: vec![p],
            more: false,
        };
        catalog.validate_range(&spec, reply).unwrap_err()
    };
    assert_eq!(
        corrupt(&|p| p.create_revision = 0),
        CatalogError::CorruptMetadata
    );
    assert_eq!(
        corrupt(&|p| p.mod_revision = 1),
        CatalogError::CorruptMetadata
    );
    assert_eq!(
        corrupt(&|p| p.mod_revision = 11),
        CatalogError::CorruptMetadata
    );
    assert_eq!(corrupt(&|p| p.version = 0), CatalogError::CorruptMetadata);
    assert_eq!(corrupt(&|p| p.lease = 7), CatalogError::CorruptMetadata);
    // A historical read legitimately returns a newer header revision.
    let reply = RangeReply {
        native_cluster_id: NATIVE,
        revision: 20,
        pairs: vec![base()],
        more: false,
    };
    assert!(catalog.validate_range(&spec, reply).is_ok());
    // Duplicate / unordered keys over a bounded range are rejected.
    let bounded = RangeSpec::bounded(
        b"/quervant/v1/catalog/indexes/".to_vec(),
        b"/quervant/v1/catalog/indexes0".to_vec(),
        Some(10),
        4,
    );
    let dup = RangeReply {
        native_cluster_id: NATIVE,
        revision: 10,
        pairs: vec![
            pair(
                b"/quervant/v1/catalog/indexes/0000000000000001".to_vec(),
                b"a".to_vec(),
            ),
            pair(
                b"/quervant/v1/catalog/indexes/0000000000000001".to_vec(),
                b"b".to_vec(),
            ),
        ],
        more: false,
    };
    assert_eq!(
        catalog.validate_range(&bounded, dup).unwrap_err(),
        CatalogError::CorruptMetadata
    );
}

// --- F-U03: unallocated / future entries are rejected ----------------------
#[tokio::test]
async fn d02_f1_u03_unallocated_and_future_entry_rejected() {
    // Bootstrap + create alpha: C1, next2, id1 allocated.
    let (mut catalog, kv) = created_alpha().await;
    let descriptor = SchemaDescriptor::from_schema(&simple_schema()).unwrap();
    let ghost = IndexRecord {
        cluster_id: cid(),
        index_id: IndexId::new(2).unwrap(),
        name: name("ghost"),
        lifecycle: IndexLifecycle::Creating,
        entry_version: EntryVersion::new(1).unwrap(),
        schema_version: SchemaVersion::INITIAL,
        schema_sha: *descriptor.sha(),
        routing: RoutingTopology::new(8).unwrap(),
    };
    // A well-framed index record at an UNALLOCATED id (2 >= next) must be
    // rejected as corruption even though it is structurally valid.
    kv.seed_versioned(
        index_key(IndexId::new(2).unwrap()),
        ghost.encode().unwrap(),
        1,
    );
    let view = catalog.view().await.unwrap();
    assert_eq!(view.catalog_version().get(), 1);
    assert_eq!(
        catalog
            .get_by_id(&view, IndexId::new(2).unwrap())
            .await
            .unwrap_err(),
        CatalogError::CorruptMetadata
    );
    // Absent unallocated id is a legitimate None.
    assert!(
        catalog
            .get_by_id(&view, IndexId::new(9).unwrap())
            .await
            .unwrap()
            .is_none()
    );

    // A valid-looking entry whose entry_version is AHEAD of the view's C is
    // corrupt, not a successful read.
    let future = IndexRecord {
        entry_version: EntryVersion::new(5).unwrap(),
        ..ghost.clone()
    };
    // Re-seed id1 (allocated) with a future-version body, then admit a view.
    let (mut catalog2, kv2) = created_alpha().await;
    let record = IndexRecord {
        cluster_id: cid(),
        index_id: id1(),
        name: name("alpha"),
        lifecycle: IndexLifecycle::Creating,
        entry_version: EntryVersion::new(5).unwrap(),
        schema_version: SchemaVersion::INITIAL,
        schema_sha: *descriptor.sha(),
        routing: RoutingTopology::new(16).unwrap(),
    };
    kv2.seed_versioned(index_key(id1()), record.encode().unwrap(), 1);
    let view2 = catalog2.view().await.unwrap();
    assert_eq!(
        catalog2.get_by_id(&view2, id1()).await.unwrap_err(),
        CatalogError::CorruptMetadata
    );
    let _ = future;
}

// --- F-U04: immutable schema/receipt versions ------------------------------
#[tokio::test]
async fn d02_f1_u04_immutable_schema_and_receipt_versions() {
    let (mut catalog, kv) = created_alpha().await;
    let view0 = catalog.view().await.unwrap();
    let schema_bytes = hex(SCHEMA_HEX);

    // True out-of-band overwrite with IDENTICAL bytes (KV version becomes 2).
    kv.overwrite(
        schema_key(id1(), SchemaVersion::INITIAL),
        schema_bytes.clone(),
    );
    let view1 = catalog.view().await.unwrap();
    assert_eq!(
        catalog
            .get_schema(&view1, id1(), SchemaVersion::INITIAL)
            .await
            .unwrap_err(),
        CatalogError::CorruptMetadata
    );
    assert_eq!(
        catalog.get_by_id(&view1, id1()).await.unwrap_err(),
        CatalogError::CorruptMetadata
    );
    // A rename on the now-corrupt current schema must not submit a Txn.
    let before = kv.txn_count();
    assert_eq!(
        catalog
            .rename(op(9), id1(), EntryVersion::new(1).unwrap(), name("beta"))
            .await
            .unwrap_err(),
        CatalogError::CorruptMetadata
    );
    assert_eq!(kv.txn_count(), before);
    // The older held view still observes the original immutable record.
    assert!(
        catalog
            .get_schema(&view0, id1(), SchemaVersion::INITIAL)
            .await
            .is_ok()
    );

    // Same invariant for a receipt overwritten with identical bytes.
    let (mut catalog, kv) = created_alpha().await;
    let view0 = catalog.view().await.unwrap();
    kv.overwrite(op_key(op(1)), hex(RECEIPT_HEX));
    let view1 = catalog.view().await.unwrap();
    assert_eq!(
        catalog.get_receipt(&view1, op(1)).await.unwrap_err(),
        CatalogError::CorruptMetadata
    );
    // Exact replay must also refuse rather than report success.
    assert_eq!(
        catalog
            .create(op(1), name("alpha"), &simple_schema(), 16)
            .await
            .unwrap_err(),
        CatalogError::CorruptMetadata
    );
    assert!(catalog.get_receipt(&view0, op(1)).await.is_ok());
}

// --- F-U05: name conflict requires a fully valid live entry ----------------
#[tokio::test]
async fn d02_f1_u05_conflicting_name_requires_valid_entry() {
    // Binding to an allocated-but-missing id is corruption, not a conflict.
    let (mut catalog, kv) = created_alpha().await;
    // Move meta to C2/next3 so id2 is "allocated" but has no index record.
    let meta = MetaRecord {
        cluster_id: cid(),
        native_etcd_id: NATIVE,
        next_index: 3,
        catalog_version: CatalogVersion::new(2),
    };
    kv.seed_versioned(meta_key(), meta.encode().unwrap(), 3);
    let orphan = NameRecord {
        cluster_id: cid(),
        name: name("taken"),
        index_id: IndexId::new(2).unwrap(),
    };
    kv.seed_versioned(name_key(&name("taken")), orphan.encode().unwrap(), 1);
    let view = catalog.view().await.unwrap();
    let before = kv.txn_count();
    assert_eq!(
        catalog
            .create(op(2), name("taken"), &simple_schema(), 8)
            .await
            .unwrap_err(),
        CatalogError::CorruptMetadata
    );
    assert_eq!(
        catalog
            .get_by_name(&view, &name("taken"))
            .await
            .unwrap_err(),
        CatalogError::CorruptMetadata
    );
    assert_eq!(kv.txn_count(), before);

    // Binding whose body name differs from the key is corruption.
    let (mut catalog, kv) = created_alpha().await;
    let wrong_body = NameRecord {
        cluster_id: cid(),
        name: name("other"),
        index_id: id1(),
    };
    kv.seed_versioned(name_key(&name("taken")), wrong_body.encode().unwrap(), 1);
    assert_eq!(
        catalog
            .create(op(3), name("taken"), &simple_schema(), 8)
            .await
            .unwrap_err(),
        CatalogError::CorruptMetadata
    );

    // A legitimate live entry yields NameConflict.
    let (mut catalog, kv) = created_alpha().await;
    let before = kv.txn_count();
    assert_eq!(
        catalog
            .create(op(4), name("alpha"), &simple_schema(), 8)
            .await
            .unwrap_err(),
        CatalogError::NameConflict
    );
    assert_eq!(kv.txn_count(), before);
    // And an unallocated orphan stays untouched.
    assert!(kv.raw(&index_key(IndexId::new(2).unwrap())).is_none());
}

// --- F-U07: pagination exact boundaries -----------------------------------
#[tokio::test]
async fn d02_f1_u07_pagination_exact_boundaries_and_bad_lookahead() {
    let (mut catalog, _kv) = bootstrapped().await;
    let view = catalog.view().await.unwrap();
    // Empty initialized catalog.
    let empty = catalog.list_page(&view, None, 4).await.unwrap();
    assert!(empty.entries().is_empty());
    assert!(empty.next_after().is_none());

    catalog
        .create(op(1), name("a"), &simple_schema(), 2)
        .await
        .unwrap();
    let view = catalog.view().await.unwrap();
    let one = catalog.list_page(&view, None, 4).await.unwrap();
    assert_eq!(one.entries().len(), 1);
    assert!(one.next_after().is_none());

    for (index, label) in ["b", "c", "d"].iter().enumerate() {
        catalog
            .create(
                op(u8::try_from(index + 2).unwrap()),
                name(label),
                &simple_schema(),
                2,
            )
            .await
            .unwrap();
    }
    let view = catalog.view().await.unwrap();
    // Exact full page.
    let full = catalog.list_page(&view, None, 4).await.unwrap();
    assert_eq!(full.entries().len(), 4);
    assert!(full.next_after().is_none());
    // limit+1 with cursor = last RETURNED id (not the lookahead).
    let paged = catalog.list_page(&view, None, 2).await.unwrap();
    assert_eq!(paged.entries().len(), 2);
    assert_eq!(paged.next_after().unwrap().get(), 2);
    // Cursor at/after the last allocated id yields empty, no overflow.
    assert!(
        catalog
            .list_page(&view, Some(IndexId::new(4).unwrap()), 4)
            .await
            .unwrap()
            .entries()
            .is_empty()
    );
    assert!(
        catalog
            .list_page(&view, Some(IndexId::new(u64::MAX).unwrap()), 4)
            .await
            .unwrap()
            .entries()
            .is_empty()
    );
    // Invalid limits fail before I/O.
    assert_eq!(
        catalog.list_page(&view, None, 0).await.unwrap_err(),
        CatalogError::InvalidInput
    );
    assert_eq!(
        catalog.list_page(&view, None, 33).await.unwrap_err(),
        CatalogError::InvalidInput
    );
}

// --- F-U09: schema integrity and format classification --------------------
#[test]
fn d02_f1_u09_schema_integrity_format_compatibility() {
    let good = hex(CORE_DESCRIPTOR_HEX);
    let good_sha = hex(CORE_DESCRIPTOR_SHA);
    let mut good_sha_arr = [0u8; 32];
    good_sha_arr.copy_from_slice(&good_sha);
    assert!(SchemaDescriptor::decode_with_sha(&good, &good_sha_arr).is_ok());

    // Wrong SHA is rejected BEFORE parsing (even with an unsupported version).
    let mut wrong_sha = good_sha_arr;
    wrong_sha[0] ^= 0xff;
    assert_eq!(
        SchemaDescriptor::decode_with_sha(&good, &wrong_sha).unwrap_err(),
        CatalogError::CorruptMetadata
    );
    let mut version3 = good.clone();
    version3[0] = 3;
    version3[1] = 0;
    let version3_sha = {
        use sha2::{Digest, Sha256};
        let digest = Sha256::digest(&version3);
        let mut out = [0u8; 32];
        out.copy_from_slice(&digest);
        out
    };
    // Correct SHA + unsupported version => UnsupportedFormat (not corruption).
    assert_eq!(
        SchemaDescriptor::decode_with_sha(&version3, &version3_sha).unwrap_err(),
        CatalogError::UnsupportedFormat
    );
    // Wrong SHA + unsupported version => corruption (hash precedence).
    assert_eq!(
        SchemaDescriptor::decode_with_sha(&version3, &wrong_sha).unwrap_err(),
        CatalogError::CorruptMetadata
    );
    // Empty / one-byte / oversize descriptors are corruption.
    assert!(SchemaDescriptor::decode(&[]).is_err());
    assert!(SchemaDescriptor::decode(&[0x01]).is_err());
    assert!(SchemaDescriptor::decode(&vec![0u8; 32_769]).is_err());
    // Truncation and extra bytes.
    assert!(SchemaDescriptor::decode(&good[..good.len() - 1]).is_err());
    let mut extra = good.clone();
    extra.push(0);
    assert!(SchemaDescriptor::decode(&extra).is_err());
}

// --- F-U15: transaction response decision table ---------------------------
#[tokio::test(start_paused = true)]
async fn d02_f1_u15_txn_response_decision_table() {
    use std::time::Duration;
    let now = tokio::time::Instant::now();
    let future = now + Duration::from_secs(5);
    let past = now - Duration::from_secs(1);
    let native = NATIVE;
    let r = 10;
    let reply = |native_id: u64, revision: i64, succeeded: bool| TxnReply {
        native_cluster_id: native_id,
        revision,
        succeeded,
    };
    let classify = |reply: TxnReply, deadline| match classify_txn_reply(reply, native, r, deadline)
    {
        CommitOutcome::Committed => "committed",
        CommitOutcome::Conflict => "conflict",
        CommitOutcome::Uncertain => "uncertain",
    };
    // false at/after R: authoritative no-write conflict (even at equality).
    assert_eq!(classify(reply(native, r, false), future), "conflict");
    assert_eq!(classify(reply(native, r + 1, false), future), "conflict");
    // true strictly greater: committed.
    assert_eq!(classify(reply(native, r + 1, true), future), "committed");
    // true at/below R: cannot have committed our write.
    assert_eq!(classify(reply(native, r, true), future), "uncertain");
    assert_eq!(classify(reply(native, r - 1, true), future), "uncertain");
    // false below R is a malformed/regressed header.
    assert_eq!(classify(reply(native, r - 1, false), future), "uncertain");
    // Zero/foreign native identity.
    assert_eq!(classify(reply(0, r + 1, true), future), "uncertain");
    assert_eq!(
        classify(reply(native + 1, r + 1, true), future),
        "uncertain"
    );
    // Expired absolute budget overrides any acknowledged success.
    assert_eq!(classify(reply(native, r + 1, true), past), "uncertain");
    assert_eq!(classify(reply(native, r, false), past), "uncertain");
}

// --- F-U08: persisted descriptor obeys the same admission rules ------------
fn core_canonical(schema: &Schema) -> (Vec<u8>, [u8; 32]) {
    let registry = AnalyzerRegistry::builtin();
    let bindings = SchemaAnalyzerBindings::resolve(schema, &registry).expect("bindings");
    let codec = quervant_core::segment::schema::CodecSchema::from_contract(schema, &bindings)
        .expect("codec schema");
    let bytes = codec.encode().expect("encode");
    use sha2::{Digest, Sha256};
    let digest = Sha256::digest(&bytes);
    let mut sha = [0u8; 32];
    sha.copy_from_slice(&digest);
    (bytes, sha)
}

#[test]
fn d02_f1_u08_persisted_schema_admission_parity() {
    // Empty core schema: valid for core, NOT admitted by D02.
    let (bytes, sha) = core_canonical(&Schema::new(Vec::new(), None).unwrap());
    assert_eq!(
        SchemaDescriptor::decode_with_sha(&bytes, &sha).unwrap_err(),
        CatalogError::CorruptMetadata
    );
    // Indexed Text without an explicit analyzer.
    let bare_text = FieldDefinition::new(
        "t",
        FieldType::Text,
        Cardinality::Single,
        FieldOptions::indexed_stored(),
    );
    let (bytes, sha) = core_canonical(&Schema::new(vec![bare_text], None).unwrap());
    assert_eq!(
        SchemaDescriptor::decode_with_sha(&bytes, &sha).unwrap_err(),
        CatalogError::CorruptMetadata
    );
    // Indexed Keyword without an explicit normalizer.
    let bare_kw = FieldDefinition::new(
        "k",
        FieldType::Keyword,
        Cardinality::Single,
        FieldOptions::new(true, false, false),
    );
    let (bytes, sha) = core_canonical(&Schema::new(vec![bare_kw], None).unwrap());
    assert_eq!(
        SchemaDescriptor::decode_with_sha(&bytes, &sha).unwrap_err(),
        CatalogError::CorruptMetadata
    );
    // A 129-byte field name is core-legal but not D02-admitted.
    let long = FieldDefinition::new(
        "x".repeat(129),
        FieldType::I64,
        Cardinality::Single,
        FieldOptions::new(false, true, false),
    );
    let (bytes, sha) = core_canonical(&Schema::new(vec![long], None).unwrap());
    assert_eq!(
        SchemaDescriptor::decode_with_sha(&bytes, &sha).unwrap_err(),
        CatalogError::CorruptMetadata
    );
    // 129 fields are core-legal but not D02-admitted.
    let many: Vec<_> = (0..=super::schema::MAX_FIELDS)
        .map(|i| {
            FieldDefinition::new(
                format!("f{i}"),
                FieldType::I64,
                Cardinality::Single,
                FieldOptions::new(false, true, false),
            )
        })
        .collect();
    let (bytes, sha) = core_canonical(&Schema::new(many, None).unwrap());
    assert_eq!(
        SchemaDescriptor::decode_with_sha(&bytes, &sha).unwrap_err(),
        CatalogError::CorruptMetadata
    );

    // Positives: non-indexed Text without a binding, and a 128-byte name.
    let plain = FieldDefinition::new(
        "t",
        FieldType::Text,
        Cardinality::Single,
        FieldOptions::new(false, true, false),
    );
    let (bytes, sha) = core_canonical(&Schema::new(vec![plain], None).unwrap());
    let descriptor = SchemaDescriptor::decode_with_sha(&bytes, &sha).expect("admitted plain text");
    assert_eq!(descriptor.to_schema().unwrap().field_count(), 1);
    let max_name = FieldDefinition::new(
        "x".repeat(128),
        FieldType::I64,
        Cardinality::Single,
        FieldOptions::new(false, true, false),
    );
    let (bytes, sha) = core_canonical(&Schema::new(vec![max_name], None).unwrap());
    assert!(SchemaDescriptor::decode_with_sha(&bytes, &sha).is_ok());
}

// --- F-U10: independent literal record body discriminators -----------------
/// Independent QCAT envelope (test oracle only, never production codec).
fn qcat(kind: u8, body: &[u8]) -> Vec<u8> {
    use sha2::{Digest, Sha256};
    let mut frame = Vec::new();
    frame.extend_from_slice(b"QCAT");
    frame.extend_from_slice(&1u16.to_be_bytes());
    frame.push(kind);
    frame.push(0);
    frame.extend_from_slice(&u32::try_from(body.len()).unwrap().to_be_bytes());
    frame.extend_from_slice(body);
    let mut hasher = Sha256::new();
    hasher.update(b"quervant-catalog-record-v1\0");
    hasher.update(&frame);
    let mut out = frame;
    out.extend_from_slice(&hasher.finalize());
    out
}

fn body_of(envelope: &[u8]) -> Vec<u8> {
    envelope[12..envelope.len() - 32].to_vec()
}

#[test]
fn d02_f1_u10_literal_record_error_discriminators() {
    // Index body offsets: cid16 | id u64 | name | lifecycle u8 | ...
    let mut body = body_of(&hex(INDEX_HEX));
    body[16..24].fill(0);
    assert_eq!(
        IndexRecord::decode(&qcat(2, &body)).unwrap_err(),
        CatalogError::CorruptMetadata
    );
    // Unknown lifecycle tag.
    let mut body = body_of(&hex(INDEX_HEX));
    body[30] = 9;
    assert_eq!(
        IndexRecord::decode(&qcat(2, &body)).unwrap_err(),
        CatalogError::CorruptMetadata
    );
    // Unknown routing hash tag => UnsupportedFormat (recognized version).
    let mut body = body_of(&hex(INDEX_HEX));
    body[83..85].copy_from_slice(&2u16.to_be_bytes());
    assert_eq!(
        IndexRecord::decode(&qcat(2, &body)).unwrap_err(),
        CatalogError::UnsupportedFormat
    );
    // Trailing body byte is rejected (exact body remainder).
    let mut body = body_of(&hex(INDEX_HEX));
    body.push(0);
    assert_eq!(
        IndexRecord::decode(&qcat(2, &body)).unwrap_err(),
        CatalogError::CorruptMetadata
    );

    // Receipt body offsets: cid16 | op16 | kind u8 | sha32 | C u64 | id u64 | ...
    let mut body = body_of(&hex(RECEIPT_HEX));
    body[65..73].fill(0); // catalog_version = 0
    assert_eq!(
        ReceiptRecord::decode(&qcat(5, &body)).unwrap_err(),
        CatalogError::CorruptMetadata
    );
    let mut body = body_of(&hex(RECEIPT_HEX));
    body[16..32].fill(0); // zero operation id
    assert_eq!(
        ReceiptRecord::decode(&qcat(5, &body)).unwrap_err(),
        CatalogError::CorruptMetadata
    );
    // A valid re-wrapped baseline still decodes.
    assert!(IndexRecord::decode(&qcat(2, &body_of(&hex(INDEX_HEX)))).is_ok());
    assert!(ReceiptRecord::decode(&qcat(5, &body_of(&hex(RECEIPT_HEX)))).is_ok());
}

// ===========================================================================
// D02-F2 residual-defect regressions (N-U01..N-U03).
// ===========================================================================

/// Independent NameRecord body (cid | u8 len | name | id BE).
fn name_body(text: &str, id: u64) -> Vec<u8> {
    let mut body = Vec::new();
    body.extend_from_slice(cid().as_bytes());
    body.push(u8::try_from(text.len()).unwrap());
    body.extend_from_slice(text.as_bytes());
    body.extend_from_slice(&id.to_be_bytes());
    body
}

async fn two_entries() -> (Catalog<MemoryKv>, MemoryKv) {
    let (mut catalog, kv) = bootstrapped().await;
    let simple = simple_schema();
    catalog
        .create(op(1), name("alpha"), &simple, 16)
        .await
        .unwrap();
    catalog
        .create(op(2), name("beta"), &simple, 16)
        .await
        .unwrap();
    (catalog, kv)
}

// --- N-U01a: the live name binding must reference THIS index id ------------
#[tokio::test]
async fn d02_f2_u01_live_name_binding_points_to_other_allocated_id() {
    let (mut catalog, kv) = two_entries().await;
    let view_good = catalog.view().await.unwrap();
    let id1 = IndexId::new(1).unwrap();
    let id2 = IndexId::new(2).unwrap();
    // alpha (id1, entry_version 1) binding is rewritten to point at id2 while
    // keeping the key/name consistent — a valid envelope, wrong association.
    kv.overwrite(name_key(&name("alpha")), qcat(3, &name_body("alpha", 2)));
    let view = catalog.view().await.unwrap();

    let before = kv.txn_count();
    let snapshot = kv.snapshot();

    assert_eq!(
        catalog.get_by_id(&view, id1).await.unwrap_err(),
        CatalogError::CorruptMetadata
    );
    assert_eq!(
        catalog
            .get_by_name(&view, &name("alpha"))
            .await
            .unwrap_err(),
        CatalogError::CorruptMetadata
    );
    assert_eq!(
        catalog.list_page(&view, None, 2).await.unwrap_err(),
        CatalogError::CorruptMetadata
    );
    assert_eq!(
        catalog
            .rename(op(10), id1, EntryVersion::new(1).unwrap(), name("delta"))
            .await
            .unwrap_err(),
        CatalogError::CorruptMetadata
    );
    assert_eq!(
        catalog
            .replace_schema(op(11), id1, EntryVersion::new(1).unwrap(), &schema_b())
            .await
            .unwrap_err(),
        CatalogError::CorruptMetadata
    );
    assert_eq!(
        catalog
            .begin_delete_unprovisioned(op(12), id1, EntryVersion::new(1).unwrap())
            .await
            .unwrap_err(),
        CatalogError::CorruptMetadata
    );
    // Creating the now-inconsistent name is corruption, not a conflict.
    assert_eq!(
        catalog
            .create(op(13), name("alpha"), &simple_schema(), 8)
            .await
            .unwrap_err(),
        CatalogError::CorruptMetadata
    );
    // No transaction was ever submitted and no bytes/revision changed.
    assert_eq!(kv.txn_count(), before);
    assert_no_write_unchanged(&kv, &snapshot, "N-U01a");

    // The older good view still resolves the original association.
    let good = catalog.get_by_id(&view_good, id1).await.unwrap().unwrap();
    assert_eq!(good.metadata().name().as_str(), "alpha");
    assert!(catalog.get_by_id(&view_good, id2).await.unwrap().is_some());
}

// --- N-U01b: tombstone reuse binding context is not bypassed ---------------
#[tokio::test]
async fn d02_f2_u01_tombstone_binding_context_is_not_bypassed() {
    let (mut catalog, kv) = bootstrapped().await;
    let simple = simple_schema();
    let id1 = IndexId::new(1).unwrap();
    catalog
        .create(op(1), name("alpha"), &simple, 16)
        .await
        .unwrap();
    let begin = catalog
        .begin_delete_unprovisioned(op(2), id1, EntryVersion::new(1).unwrap())
        .await
        .unwrap();
    catalog
        .finish_delete_unprovisioned(op(3), id1, begin.entry_version())
        .await
        .unwrap();
    let recreated = catalog
        .create(op(4), name("alpha"), &simple, 16)
        .await
        .unwrap();
    let id2 = recreated.index_id();
    let view = catalog.view().await.unwrap();
    assert_eq!(id2, IndexId::new(2).unwrap());
    // Valid: tombstone readable, name resolves to the new id.
    assert_eq!(
        catalog
            .get_by_id(&view, id1)
            .await
            .unwrap()
            .unwrap()
            .metadata()
            .lifecycle(),
        IndexLifecycle::Deleted
    );
    assert_eq!(
        catalog
            .get_by_name(&view, &name("alpha"))
            .await
            .unwrap()
            .unwrap()
            .metadata()
            .index_id(),
        id2
    );

    // Reused binding pointing back at the SAME tombstone id is corruption.
    kv.overwrite(name_key(&name("alpha")), qcat(3, &name_body("alpha", 1)));
    let view = catalog.view().await.unwrap();
    let before = kv.txn_count();
    assert_eq!(
        catalog.get_by_id(&view, id1).await.unwrap_err(),
        CatalogError::CorruptMetadata
    );
    assert_eq!(
        catalog
            .get_by_name(&view, &name("alpha"))
            .await
            .unwrap_err(),
        CatalogError::CorruptMetadata
    );
    assert_eq!(kv.txn_count(), before);
}

// --- N-U02: record bounds, digest order and persisted routing errors -------
#[test]
fn d02_f2_u02_record_bounds_digest_and_persisted_routing_errors() {
    let base = body_of(&hex(SCHEMA_HEX));
    // Baseline re-wrap decodes.
    assert!(SchemaRecord::decode(&qcat(4, &base)).is_ok());
    let mutate = |offset: usize, bytes: &[u8]| {
        let mut body = base.clone();
        body[offset..offset + bytes.len()].copy_from_slice(bytes);
        SchemaRecord::decode(&qcat(4, &body)).unwrap_err()
    };
    // descriptor_len lives at [32..36] (cid16+id8+version8).
    assert_eq!(
        mutate(32, &0u32.to_be_bytes()),
        CatalogError::CorruptMetadata
    );
    assert_eq!(
        mutate(32, &32_769u32.to_be_bytes()),
        CatalogError::CorruptMetadata
    );
    // Declared length one less than actual => exact-remainder mismatch.
    assert_eq!(
        mutate(32, &20u32.to_be_bytes()),
        CatalogError::CorruptMetadata
    );
    // Corrupt the embedded SHA, recompute the OUTER checksum: still rejected.
    let mut body = base.clone();
    let sha_offset = 32 + 4 + 21; // descriptor_len + descriptor(21)
    body[sha_offset] ^= 0xff;
    assert_eq!(
        SchemaRecord::decode(&qcat(4, &body)).unwrap_err(),
        CatalogError::CorruptMetadata
    );

    // Persisted routing count out of range is corruption, not caller input.
    assert_eq!(
        RoutingTopology::decode(0, 1, 1).unwrap_err(),
        CatalogError::CorruptMetadata
    );
    assert_eq!(
        RoutingTopology::decode(1025, 1, 1).unwrap_err(),
        CatalogError::CorruptMetadata
    );
    assert_eq!(
        RoutingTopology::decode(u32::MAX, 1, 1).unwrap_err(),
        CatalogError::CorruptMetadata
    );
    // Unknown tag/version keep the recognized-but-unsupported class.
    assert_eq!(
        RoutingTopology::decode(16, 2, 1).unwrap_err(),
        CatalogError::UnsupportedFormat
    );
    assert_eq!(
        RoutingTopology::decode(16, 1, 2).unwrap_err(),
        CatalogError::UnsupportedFormat
    );
    // The caller-facing constructor is unchanged.
    assert_eq!(
        RoutingTopology::new(0).unwrap_err(),
        CatalogError::InvalidInput
    );
    assert_eq!(
        RoutingTopology::new(1025).unwrap_err(),
        CatalogError::InvalidInput
    );
    assert_eq!(RoutingTopology::decode(16, 1, 1).unwrap().shard_count(), 16);
    assert_eq!(
        RoutingTopology::decode(1024, 1, 1).unwrap().shard_count(),
        1024
    );
}

// --- N-U03: endpoint grammar boundaries ------------------------------------
#[test]
fn d02_f2_u03_endpoint_and_strict_publication_boundaries() {
    use super::etcd::validate_endpoint;
    for good in [
        "https://localhost:2379",
        "https://127.0.0.1:2379",
        "https://[::1]:2379",
        "https://etcd.internal:2379",
        "https://localhost:2379/",
    ] {
        assert!(validate_endpoint(good).is_ok(), "{good}");
    }
    for bad in [
        "https://localhost:2379//",
        "https://localhost:2379///",
        "https://localhost:2379/x/",
        "https://[localhost]:2379",
        "https://[127.0.0.1]:2379",
        "https://[fe80::1%25eth0]:2379",
        "https://::1:2379",
        "https://localhost:+2379",
        "https://localhost:0",
        "https://localhost:65536",
        "https://localhost",
        "http://localhost:2379",
        "https://user:pw@localhost:2379",
        "https://localhost:2379?x=1",
        "https://localhost:2379#f",
        "https://local host:2379",
        "https://*.example.com:2379",
        "https://localhost:2379\\",
    ] {
        assert!(validate_endpoint(bad).is_err(), "{bad:?}");
    }

    // Internal invalid TxnSpec is a local invariant failure (never submitted).
    let invalid = TxnSpec {
        compares: Vec::new(),
        success: vec![WriteSpec::DeleteExact(vec![1])],
    };
    assert!(invalid.validate().is_err());
}

// ===========================================================================
// D02-F2 scripted KV wrapper (finite queue, exact spec match, drop witness).
// ===========================================================================

use std::sync::atomic::{AtomicUsize, Ordering};

/// Increments a shared counter exactly once when dropped.
struct DropWitness(Arc<AtomicUsize>);
impl Drop for DropWitness {
    fn drop(&mut self) {
        self.0.fetch_add(1, Ordering::SeqCst);
    }
}

#[derive(Clone, Debug)]
enum RangeAction {
    Delegate,
    DelegateAt(tokio::time::Instant),
    Reply(RangeReply),
    Fail(KvFailure),
    ReadyAt(tokio::time::Instant, Result<RangeReply, KvFailure>),
    CaptureThenApply(Vec<RawChange>),
    Pending,
}

#[derive(Clone, Debug)]
enum TxnAction {
    Delegate,
    DelegateAt(tokio::time::Instant),
    Reply(TxnReply),
    Fail(KvFailure),
    ApplyThenFail(KvFailure),
    ReadyAt(tokio::time::Instant, Result<TxnReply, KvFailure>),
    ApplyChangesThenDelegate(Vec<RawChange>),
    Pending,
}

#[derive(Clone, Debug)]
enum ScriptStep {
    Range {
        expected: RangeSpec,
        action: RangeAction,
    },
    Txn {
        expected: TxnSpec,
        action: TxnAction,
    },
}

#[derive(Clone)]
struct ScriptKv {
    base: MemoryKv,
    steps: Arc<Mutex<VecDeque<ScriptStep>>>,
    calls: Arc<Mutex<Vec<&'static str>>>,
    dropped: Arc<AtomicUsize>,
}

impl ScriptKv {
    fn new(base: MemoryKv, steps: Vec<ScriptStep>) -> Self {
        Self {
            base,
            steps: Arc::new(Mutex::new(steps.into())),
            calls: Arc::new(Mutex::new(Vec::new())),
            dropped: Arc::new(AtomicUsize::new(0)),
        }
    }

    fn assert_script_done(&self) {
        assert!(
            self.steps.lock().unwrap().is_empty(),
            "unconsumed scripted steps"
        );
    }

    fn call_count(&self) -> usize {
        self.calls.lock().unwrap().len()
    }

    fn dropped(&self) -> usize {
        self.dropped.load(Ordering::SeqCst)
    }
}

fn next_step(steps: &Arc<Mutex<VecDeque<ScriptStep>>>) -> ScriptStep {
    steps
        .lock()
        .unwrap()
        .pop_front()
        .expect("unexpected backend call beyond the finite script")
}

impl Kv for ScriptKv {
    fn range<'a>(
        &'a mut self,
        spec: RangeSpec,
    ) -> Pin<Box<dyn Future<Output = Result<RangeReply, KvFailure>> + Send + 'a>> {
        self.calls.lock().unwrap().push("range");
        let step = next_step(&self.steps);
        let ScriptStep::Range { expected, action } = step else {
            panic!("expected a Range script step");
        };
        assert_eq!(expected, spec, "range spec mismatch");
        let base = self.base.clone();
        let dropped = self.dropped.clone();
        Box::pin(async move {
            match action {
                RangeAction::Delegate => {
                    let mut b = base;
                    b.range(spec).await
                }
                RangeAction::DelegateAt(at) => {
                    tokio::time::sleep_until(at).await;
                    let mut b = base;
                    b.range(spec).await
                }
                RangeAction::Reply(reply) => Ok(reply),
                RangeAction::Fail(failure) => Err(failure),
                RangeAction::ReadyAt(at, result) => {
                    tokio::time::sleep_until(at).await;
                    result
                }
                RangeAction::CaptureThenApply(changes) => {
                    let mut b = base.clone();
                    let captured = b.range(spec).await;
                    base.apply_changes(changes);
                    captured
                }
                RangeAction::Pending => {
                    let _witness = DropWitness(dropped);
                    std::future::pending().await
                }
            }
        })
    }

    fn txn<'a>(
        &'a mut self,
        spec: TxnSpec,
    ) -> Pin<Box<dyn Future<Output = Result<TxnReply, KvFailure>> + Send + 'a>> {
        self.calls.lock().unwrap().push("txn");
        let step = next_step(&self.steps);
        let ScriptStep::Txn { expected, action } = step else {
            panic!("expected a Txn script step");
        };
        assert_eq!(expected, spec, "txn spec mismatch");
        let base = self.base.clone();
        let dropped = self.dropped.clone();
        Box::pin(async move {
            match action {
                TxnAction::Delegate => {
                    let mut b = base;
                    b.txn(spec).await
                }
                TxnAction::DelegateAt(at) => {
                    tokio::time::sleep_until(at).await;
                    let mut b = base;
                    b.txn(spec).await
                }
                TxnAction::Reply(reply) => Ok(reply),
                TxnAction::Fail(failure) => Err(failure),
                TxnAction::ApplyThenFail(failure) => {
                    let mut b = base;
                    let _ = b.txn(spec).await;
                    Err(failure)
                }
                TxnAction::ReadyAt(at, result) => {
                    tokio::time::sleep_until(at).await;
                    result
                }
                TxnAction::ApplyChangesThenDelegate(changes) => {
                    base.apply_changes(changes);
                    let mut b = base;
                    b.txn(spec).await
                }
                TxnAction::Pending => {
                    let _witness = DropWitness(dropped);
                    std::future::pending().await
                }
            }
        })
    }
}

// ===========================================================================
// F-U06 — tombstone reused binding and receipt relationships.
// ===========================================================================

fn receipt_body() -> Vec<u8> {
    body_of(&hex(RECEIPT_HEX))
}

/// Build a fresh alpha->tombstone->recreate(alpha id2) catalog at C4/next3.
async fn tombstone_recreated() -> (Catalog<MemoryKv>, MemoryKv) {
    let (mut catalog, kv) = bootstrapped().await;
    let simple = simple_schema();
    let id1 = IndexId::new(1).unwrap();
    catalog
        .create(op(1), name("alpha"), &simple, 16)
        .await
        .unwrap();
    let begin = catalog
        .begin_delete_unprovisioned(op(2), id1, EntryVersion::new(1).unwrap())
        .await
        .unwrap();
    catalog
        .finish_delete_unprovisioned(op(3), id1, begin.entry_version())
        .await
        .unwrap();
    catalog
        .create(op(4), name("alpha"), &simple, 16)
        .await
        .unwrap();
    (catalog, kv)
}

#[tokio::test]
async fn d02_f1_u06_tombstone_reused_binding_and_receipt_relationships() {
    let simple = simple_schema();
    // Positive control: tombstone readable, name resolves to the new id, and
    // the old held view still resolves the original id1.
    let (mut catalog, _kv) = tombstone_recreated().await;
    let view = catalog.view().await.unwrap();
    let id1 = IndexId::new(1).unwrap();
    let id2 = IndexId::new(2).unwrap();
    assert_eq!(
        catalog
            .get_by_id(&view, id1)
            .await
            .unwrap()
            .unwrap()
            .metadata()
            .lifecycle(),
        IndexLifecycle::Deleted
    );
    assert_eq!(
        catalog
            .get_by_name(&view, &name("alpha"))
            .await
            .unwrap()
            .unwrap()
            .metadata()
            .index_id(),
        id2
    );

    // Each corrupt reuse of the name binding, isolated in its own fixture.
    let variants: Vec<(&str, Vec<u8>)> = vec![
        ("wrong-name-body", name_body("beta", 2)),
        ("foreign-cid", {
            let mut b = name_body("alpha", 2);
            b[..16].copy_from_slice(&[0x99; 16]);
            b
        }),
        ("id-at-next", name_body("alpha", 3)),
        ("same-tombstone-id", name_body("alpha", 1)),
    ];
    for (label, body) in variants {
        let (mut catalog, kv) = tombstone_recreated().await;
        let view = catalog.view().await.unwrap();
        kv.overwrite(name_key(&name("alpha")), qcat(3, &body));
        let corrupt = catalog.view().await.unwrap();
        let before = kv.txn_count();
        assert_eq!(
            catalog.get_by_id(&corrupt, id1).await.unwrap_err(),
            CatalogError::CorruptMetadata,
            "{label}"
        );
        assert_eq!(
            catalog
                .get_by_name(&corrupt, &name("alpha"))
                .await
                .unwrap_err(),
            CatalogError::CorruptMetadata,
            "{label}"
        );
        assert_eq!(kv.txn_count(), before, "{label}");
        let _ = view;
    }

    // Receipt with catalog_version 0 is corrupt even if otherwise framed.
    let (mut catalog, kv) = created_alpha().await;
    let mut body = receipt_body();
    body[65..73].fill(0);
    kv.overwrite(op_key(op(9)), qcat(5, &body));
    let view = catalog.view().await.unwrap();
    assert_eq!(
        catalog.get_receipt(&view, op(9)).await.unwrap_err(),
        CatalogError::CorruptMetadata
    );

    // Receipt referencing an unallocated index id is corrupt.
    let (mut catalog, kv) = created_alpha().await;
    let mut body = receipt_body();
    body[73..81].copy_from_slice(&5u64.to_be_bytes());
    kv.overwrite(op_key(op(8)), qcat(5, &body));
    let view = catalog.view().await.unwrap();
    assert_eq!(
        catalog.get_receipt(&view, op(8)).await.unwrap_err(),
        CatalogError::CorruptMetadata
    );

    // Receipt whose catalog version is ahead of the view is corrupt.
    let (mut catalog, kv) = created_alpha().await;
    let mut body = receipt_body();
    body[65..73].copy_from_slice(&9u64.to_be_bytes());
    kv.overwrite(op_key(op(7)), qcat(5, &body));
    let view = catalog.view().await.unwrap();
    assert_eq!(
        catalog.get_receipt(&view, op(7)).await.unwrap_err(),
        CatalogError::CorruptMetadata
    );
    let _ = simple;
}

// ===========================================================================
// F-U11 — open/bootstrap revision races (single pinned observation).
// ===========================================================================

#[tokio::test]
async fn d02_f1_u11_open_bootstrap_revision_races() {
    // (a) meta absent at R, inserted at R+1 before the diagnostic probe.
    let base = MemoryKv::new(NATIVE);
    let r = base.revision();
    let steps = vec![
        ScriptStep::Range {
            expected: RangeSpec::exact(meta_key(), None),
            action: RangeAction::CaptureThenApply(vec![RawChange::Put(meta_key(), hex(META_HEX))]),
        },
        ScriptStep::Range {
            expected: RangeSpec::prefix(CATALOG_PREFIX, Some(r), 1),
            action: RangeAction::Delegate,
        },
    ];
    let scripted = ScriptKv::new(base.clone(), steps);
    assert_eq!(
        Catalog::open(scripted.clone(), cid(), NATIVE)
            .await
            .unwrap_err(),
        CatalogError::NotInitialized
    );
    scripted.assert_script_done();
    assert!(Catalog::open(base.clone(), cid(), NATIVE).await.is_ok());

    // (b) orphan present at R, removed at R+1: still corruption at R.
    let base = MemoryKv::new(NATIVE);
    let orphan = b"/quervant/v1/catalog/indexes/orphan".to_vec();
    base.seed(orphan.clone(), b"x".to_vec());
    let r = base.revision();
    let steps = vec![
        ScriptStep::Range {
            expected: RangeSpec::exact(meta_key(), None),
            action: RangeAction::CaptureThenApply(vec![RawChange::DeleteExact(orphan)]),
        },
        ScriptStep::Range {
            expected: RangeSpec::prefix(CATALOG_PREFIX, Some(r), 1),
            action: RangeAction::Delegate,
        },
    ];
    let scripted = ScriptKv::new(base, steps);
    assert_eq!(
        Catalog::open(scripted.clone(), cid(), NATIVE)
            .await
            .unwrap_err(),
        CatalogError::CorruptMetadata
    );
    scripted.assert_script_done();

    // (c) bootstrap sees a non-empty parent namespace at R, meta appears later.
    let base = MemoryKv::new(NATIVE);
    base.seed(b"/quervant/v1/other/protected".to_vec(), b"x".to_vec());
    let r = base.revision();
    let steps = vec![
        ScriptStep::Range {
            expected: RangeSpec::prefix(NAMESPACE_PREFIX, None, 1),
            action: RangeAction::CaptureThenApply(vec![RawChange::Put(meta_key(), hex(META_HEX))]),
        },
        ScriptStep::Range {
            expected: RangeSpec::exact(meta_key(), Some(r)),
            action: RangeAction::Delegate,
        },
    ];
    let scripted = ScriptKv::new(base, steps);
    assert_eq!(
        Catalog::bootstrap_new(scripted.clone(), cid(), NATIVE)
            .await
            .unwrap_err(),
        CatalogError::CorruptMetadata
    );
    scripted.assert_script_done();

    // (d) empty parent then a concurrent external insert before the CAS.
    let base = MemoryKv::new(NATIVE);
    let record = MetaRecord {
        cluster_id: cid(),
        native_etcd_id: NATIVE,
        next_index: 1,
        catalog_version: CatalogVersion::new(0),
    };
    let expected_txn = TxnSpec {
        compares: vec![CompareSpec::PrefixVersionZero(NAMESPACE_PREFIX.to_vec())],
        success: vec![WriteSpec::Put(meta_key(), record.encode().unwrap())],
    };
    let steps = vec![
        ScriptStep::Range {
            expected: RangeSpec::prefix(NAMESPACE_PREFIX, None, 1),
            action: RangeAction::Delegate,
        },
        ScriptStep::Txn {
            expected: expected_txn,
            action: TxnAction::ApplyChangesThenDelegate(vec![RawChange::Put(
                b"/quervant/v1/other".to_vec(),
                b"x".to_vec(),
            )]),
        },
    ];
    let scripted = ScriptKv::new(base.clone(), steps);
    assert_eq!(
        Catalog::bootstrap_new(scripted.clone(), cid(), NATIVE)
            .await
            .unwrap_err(),
        CatalogError::Conflict
    );
    scripted.assert_script_done();
    // No meta was written by the losing bootstrap.
    assert!(base.raw(&meta_key()).is_none());

    // (e) confirming read fails after an acknowledged successful bootstrap.
    let base = MemoryKv::new(NATIVE);
    let record = MetaRecord {
        cluster_id: cid(),
        native_etcd_id: NATIVE,
        next_index: 1,
        catalog_version: CatalogVersion::new(0),
    };
    let expected_txn = TxnSpec {
        compares: vec![CompareSpec::PrefixVersionZero(NAMESPACE_PREFIX.to_vec())],
        success: vec![WriteSpec::Put(meta_key(), record.encode().unwrap())],
    };
    let steps = vec![
        ScriptStep::Range {
            expected: RangeSpec::prefix(NAMESPACE_PREFIX, None, 1),
            action: RangeAction::Delegate,
        },
        ScriptStep::Txn {
            expected: expected_txn,
            action: TxnAction::Delegate,
        },
        ScriptStep::Range {
            expected: RangeSpec::exact(meta_key(), None),
            action: RangeAction::Fail(KvFailure::Unavailable),
        },
    ];
    let scripted = ScriptKv::new(base.clone(), steps);
    assert_eq!(
        Catalog::bootstrap_new(scripted.clone(), cid(), NATIVE)
            .await
            .unwrap_err(),
        CatalogError::BootstrapAmbiguous
    );
    scripted.assert_script_done();
    // The transaction actually committed before the confirmation failed.
    assert!(base.raw(&meta_key()).is_some());
}

// ===========================================================================
// F-U12 — view and meta admission.
// ===========================================================================

#[tokio::test]
async fn d02_f1_u12_view_and_meta_admission() {
    let (mut catalog, kv) = created_alpha().await;
    let view = catalog.view().await.unwrap();
    let id = id1();

    // Every dependent read is pinned to exactly the admitted revision.
    kv.clear_call_log();
    let _ = catalog.get_by_id(&view, id).await.unwrap();
    let log = kv.range_log();
    assert!(!log.is_empty());
    for spec in &log {
        assert_eq!(
            spec.revision,
            Some(view.revision()),
            "unpinned dependent read"
        );
    }

    // Foreign logical / physical identity.
    let foreign = CatalogView::new(
        ClusterId::from_bytes([0x99; 16]).unwrap(),
        NATIVE,
        view.revision(),
        view.catalog_version(),
    )
    .unwrap();
    assert_eq!(
        catalog.get_by_id(&foreign, id).await.unwrap_err(),
        CatalogError::WrongCluster
    );
    let foreign_native =
        CatalogView::new(cid(), NATIVE + 1, view.revision(), view.catalog_version()).unwrap();
    assert_eq!(
        catalog.get_by_id(&foreign_native, id).await.unwrap_err(),
        CatalogError::WrongCluster
    );

    // Wrong catalog version for the same revision.
    let wrong_c = CatalogView::new(
        cid(),
        NATIVE,
        view.revision(),
        CatalogVersion::new(view.catalog_version().get() + 1),
    )
    .unwrap();
    assert_eq!(
        catalog.get_by_id(&wrong_c, id).await.unwrap_err(),
        CatalogError::CorruptMetadata
    );

    // Compaction expires the pinned view; no latest fallback.
    kv.compact_to(view.revision() + 1);
    assert_eq!(
        catalog.get_by_id(&view, id).await.unwrap_err(),
        CatalogError::SnapshotExpired
    );
    assert!(catalog.view().await.is_ok());
}

// ===========================================================================
// F-U13 — strict absolute deadline helper (equality, no poll on expiry).
// ===========================================================================

#[tokio::test(start_paused = true)]
async fn d02_f1_u13_strict_deadline_helper_equality() {
    use std::pin::Pin as StdPin;
    use std::task::{Context, Poll};

    struct Counted {
        polls: Arc<AtomicUsize>,
        ready: bool,
    }
    impl Future for Counted {
        type Output = Result<u32, KvFailure>;
        fn poll(self: StdPin<&mut Self>, _cx: &mut Context<'_>) -> Poll<Self::Output> {
            self.polls.fetch_add(1, Ordering::SeqCst);
            if self.ready {
                Poll::Ready(Ok(7))
            } else {
                Poll::Pending
            }
        }
    }

    let now = tokio::time::Instant::now();
    // Already at the deadline: rejected without ever polling the inner future.
    let polls = Arc::new(AtomicUsize::new(0));
    let result = with_deadline(
        now,
        Counted {
            polls: polls.clone(),
            ready: true,
        },
    )
    .await;
    assert_eq!(result.unwrap_err(), KvFailure::Deadline);
    assert_eq!(
        polls.load(Ordering::SeqCst),
        0,
        "expired helper must not poll"
    );

    // Ready strictly before the deadline: success, exactly one poll.
    let polls = Arc::new(AtomicUsize::new(0));
    let result = with_deadline(
        now + std::time::Duration::from_secs(5),
        Counted {
            polls: polls.clone(),
            ready: true,
        },
    )
    .await;
    assert_eq!(result.unwrap(), 7);
    assert_eq!(polls.load(Ordering::SeqCst), 1);

    // Becomes ready exactly at the deadline: timeout wins (Deadline).
    let deadline = now + std::time::Duration::from_secs(3);
    let future = async {
        tokio::time::sleep_until(deadline).await;
        Ok::<u32, KvFailure>(9)
    };
    assert_eq!(
        with_deadline(deadline, future).await.unwrap_err(),
        KvFailure::Deadline
    );

    // `finish_read` withholds a ready value at/after the deadline.
    let current = tokio::time::Instant::now();
    assert_eq!(finish_read(current, 5).unwrap_err(), CatalogError::Deadline);
    assert_eq!(
        finish_read(current + std::time::Duration::from_secs(1), 5).unwrap(),
        5
    );
    assert!(check_deadline(current).is_err());
    assert!(check_deadline(current + std::time::Duration::from_secs(1)).is_ok());
}

// ===========================================================================
// F-U14 — one absolute budget across dependent catalog calls.
// ===========================================================================

#[tokio::test(start_paused = true)]
async fn d02_f1_u14_one_budget_across_catalog_calls() {
    use std::time::Duration;
    let (mut catalog, kv) = created_alpha().await;
    let view = catalog.view().await.unwrap();
    let id = id1();
    let meta_rev = Some(view.revision());

    // Pinned dependency arrives at +11s of a 10s budget => Deadline, 2 calls.
    let t0 = tokio::time::Instant::now();
    let steps = vec![
        ScriptStep::Range {
            expected: RangeSpec::exact(meta_key(), meta_rev),
            action: RangeAction::DelegateAt(t0 + Duration::from_secs(6)),
        },
        ScriptStep::Range {
            expected: RangeSpec::exact(index_key(id), meta_rev),
            action: RangeAction::DelegateAt(t0 + Duration::from_secs(11)),
        },
    ];
    let skv = ScriptKv::new(kv.clone(), steps);
    let mut scripted = Catalog::new(skv.clone(), cid(), NATIVE);
    assert_eq!(
        scripted.get_by_id(&view, id).await.unwrap_err(),
        CatalogError::Deadline
    );
    assert_eq!(
        skv.call_count(),
        2,
        "no call beyond the timed-out dependency"
    );
    skv.assert_script_done();

    // Positive control: a live entry load reads meta, index, name and schema.
    // All four pinned dependencies complete before the absolute budget.
    let t0 = tokio::time::Instant::now();
    let steps = vec![
        ScriptStep::Range {
            expected: RangeSpec::exact(meta_key(), meta_rev),
            action: RangeAction::DelegateAt(t0 + Duration::from_secs(1)),
        },
        ScriptStep::Range {
            expected: RangeSpec::exact(index_key(id), meta_rev),
            action: RangeAction::DelegateAt(t0 + Duration::from_secs(2)),
        },
        ScriptStep::Range {
            expected: RangeSpec::exact(name_key(&name("alpha")), meta_rev),
            action: RangeAction::DelegateAt(t0 + Duration::from_secs(3)),
        },
        ScriptStep::Range {
            expected: RangeSpec::exact(schema_key(id, SchemaVersion::INITIAL), meta_rev),
            action: RangeAction::DelegateAt(t0 + Duration::from_secs(4)),
        },
    ];
    let skv = ScriptKv::new(kv.clone(), steps);
    let mut scripted = Catalog::new(skv.clone(), cid(), NATIVE);
    let entry = scripted
        .get_by_id(&view, id)
        .await
        .expect("within budget")
        .expect("present");
    assert_eq!(entry.metadata().index_id(), id);
    assert_eq!(skv.call_count(), 4);
    skv.assert_script_done();

    // A final Range that becomes ready exactly at the deadline must not be
    // published as a success.
    let mut probe = kv.clone();
    let index_reply = probe
        .range(RangeSpec::exact(index_key(id), meta_rev))
        .await
        .expect("index reply");
    let t0 = tokio::time::Instant::now();
    let steps = vec![
        ScriptStep::Range {
            expected: RangeSpec::exact(meta_key(), meta_rev),
            action: RangeAction::Delegate,
        },
        ScriptStep::Range {
            expected: RangeSpec::exact(index_key(id), meta_rev),
            action: RangeAction::ReadyAt(t0 + OPERATION_BUDGET, Ok(index_reply)),
        },
    ];
    let skv = ScriptKv::new(kv.clone(), steps);
    let mut scripted = Catalog::new(skv.clone(), cid(), NATIVE);
    assert_eq!(
        scripted.get_by_id(&view, id).await.unwrap_err(),
        CatalogError::Deadline,
        "ready-at-equality must not be published"
    );
    assert_eq!(skv.call_count(), 2);
    skv.assert_script_done();

    // A submit-after-expiry mutation issues no Txn at all.
    let t0 = tokio::time::Instant::now();
    let steps = vec![
        ScriptStep::Range {
            expected: RangeSpec::exact(meta_key(), None),
            action: RangeAction::DelegateAt(t0 + Duration::from_secs(1)),
        },
        ScriptStep::Range {
            expected: RangeSpec::exact(op_key(op(7)), Some(view.revision())),
            action: RangeAction::Fail(KvFailure::Deadline),
        },
    ];
    let skv = ScriptKv::new(kv.clone(), steps);
    let mut scripted = Catalog::new(skv.clone(), cid(), NATIVE);
    let rename_result = scripted
        .rename(op(7), id, EntryVersion::new(1).unwrap(), name("zeta"))
        .await;
    assert_eq!(rename_result.unwrap_err(), CatalogError::Deadline);
    assert_eq!(skv.call_count(), 2, "no Txn after pre-send expiry");
    skv.assert_script_done();
}

// ===========================================================================
// F-U16 — cancelled pending backend call is owned; exact resubmission.
// ===========================================================================

fn create_txn_literal(meta_rev: i64) -> TxnSpec {
    TxnSpec {
        compares: vec![
            CompareSpec::ModRevisionEq(meta_key(), meta_rev),
            CompareSpec::ValueEq(meta_key(), hex(META_HEX)),
            CompareSpec::VersionEq(op_key(op(1)), 0),
            CompareSpec::VersionEq(name_key(&name("alpha")), 0),
            CompareSpec::VersionEq(index_key(id1()), 0),
            CompareSpec::VersionEq(schema_key(id1(), SchemaVersion::INITIAL), 0),
        ],
        success: vec![
            WriteSpec::Put(meta_key(), hex(META_AFTER_CREATE_HEX)),
            WriteSpec::Put(index_key(id1()), hex(INDEX_HEX)),
            WriteSpec::Put(name_key(&name("alpha")), hex(NAME_HEX)),
            WriteSpec::Put(schema_key(id1(), SchemaVersion::INITIAL), hex(SCHEMA_HEX)),
            WriteSpec::Put(op_key(op(1)), hex(RECEIPT_HEX)),
        ],
    }
}

fn create_steps(base: &MemoryKv, txn_action: TxnAction) -> Vec<ScriptStep> {
    let r = Some(base.revision());
    vec![
        ScriptStep::Range {
            expected: RangeSpec::exact(meta_key(), None),
            action: RangeAction::Delegate,
        },
        ScriptStep::Range {
            expected: RangeSpec::exact(op_key(op(1)), r),
            action: RangeAction::Delegate,
        },
        ScriptStep::Range {
            expected: RangeSpec::exact(name_key(&name("alpha")), r),
            action: RangeAction::Delegate,
        },
        ScriptStep::Range {
            expected: RangeSpec::exact(index_key(id1()), r),
            action: RangeAction::Delegate,
        },
        ScriptStep::Range {
            expected: RangeSpec::exact(schema_key(id1(), SchemaVersion::INITIAL), r),
            action: RangeAction::Delegate,
        },
        ScriptStep::Txn {
            expected: create_txn_literal(base.revision()),
            action: txn_action,
        },
    ]
}

#[tokio::test(start_paused = true)]
async fn d02_f1_u16_cancelled_pending_backend_call_is_owned() {
    use std::time::Duration;
    let (_catalog, kv) = bootstrapped().await;
    let simple = simple_schema();

    // Pending Txn: one invocation, dropped future increments the witness once.
    let skv = ScriptKv::new(kv.clone(), create_steps(&kv, TxnAction::Pending));
    let mut cat = Catalog::new(skv.clone(), cid(), NATIVE);
    {
        let mut fut = Box::pin(cat.create(op(1), name("alpha"), &simple, 16));
        let polled = tokio::time::timeout(Duration::from_secs(1), &mut fut).await;
        assert!(polled.is_err(), "mutation must stay pending");
        assert_eq!(skv.dropped(), 0, "future still owned");
        assert_eq!(skv.call_count(), 6, "five reads plus one pending Txn");
        // Drop the owning boxed future (not a borrowed pin).
        drop(fut);
    }
    assert_eq!(skv.dropped(), 1, "exactly one drop witness");
    let calls = skv.call_count();
    tokio::time::sleep(Duration::from_secs(5)).await;
    assert_eq!(skv.call_count(), calls, "no detached work after drop");
    skv.assert_script_done();
    // The pending Txn never committed anything.
    assert!(kv.raw(&meta_key()).as_deref() == Some(hex(META_HEX).as_slice()));

    // Explicit same-op resubmission on a fresh script commits exactly once.
    let skv = ScriptKv::new(kv.clone(), create_steps(&kv, TxnAction::Delegate));
    let mut cat = Catalog::new(skv.clone(), cid(), NATIVE);
    let receipt = cat
        .create(op(1), name("alpha"), &simple, 16)
        .await
        .expect("commit");
    assert_eq!(receipt.index_id(), id1());
    assert_eq!(kv.txn_count(), 2, "bootstrap + one create");
    skv.assert_script_done();

    // ApplyThenFail: the commit may have happened; exact replay adds no write.
    let (_catalog, kv) = bootstrapped().await;
    let skv = ScriptKv::new(
        kv.clone(),
        create_steps(&kv, TxnAction::ApplyThenFail(KvFailure::Deadline)),
    );
    let mut cat = Catalog::new(skv.clone(), cid(), NATIVE);
    assert_eq!(
        cat.create(op(1), name("alpha"), &simple, 16)
            .await
            .unwrap_err(),
        CatalogError::AmbiguousWrite(op(1))
    );
    skv.assert_script_done();
    let txn_after_uncertain = kv.txn_count();
    let mut replay = Catalog::new(kv.clone(), cid(), NATIVE);
    let replayed = replay
        .create(op(1), name("alpha"), &simple, 16)
        .await
        .expect("replay");
    assert_eq!(replayed.index_id(), id1());
    assert_eq!(
        kv.txn_count(),
        txn_after_uncertain,
        "replay submits no new Txn"
    );

    // A pending Range is likewise owned and dropped once.
    let steps = vec![ScriptStep::Range {
        expected: RangeSpec::exact(meta_key(), None),
        action: RangeAction::Pending,
    }];
    let skv = ScriptKv::new(kv.clone(), steps);
    let mut cat = Catalog::new(skv.clone(), cid(), NATIVE);
    {
        let mut fut = Box::pin(cat.view());
        assert!(
            tokio::time::timeout(Duration::from_secs(1), &mut fut)
                .await
                .is_err()
        );
        assert_eq!(skv.dropped(), 0);
        drop(fut);
    }
    assert_eq!(skv.dropped(), 1);
    assert_eq!(skv.call_count(), 1);
    skv.assert_script_done();
}

/// Compare full observable MVCC state (bytes + metadata + revision).
fn assert_no_write_unchanged(
    kv: &MemoryKv,
    before: &(i64, BTreeMap<Vec<u8>, RawRecord>),
    label: &str,
) {
    assert_eq!(&kv.snapshot(), before, "{label}: raw inventory changed");
}

// ===========================================================================
// F-U15 (integration) — the response decision table through the real store,
// for bootstrap and the shared mutation boundary.
//
// Each case uses a FRESH bootstrapped base so a committed sub-case cannot
// influence the next one.
// ===========================================================================

fn meta_reply(revision: i64) -> RangeReply {
    RangeReply {
        native_cluster_id: NATIVE,
        revision,
        pairs: vec![KvPair {
            key: meta_key(),
            value: hex(META_HEX),
            create_revision: revision,
            mod_revision: revision,
            version: 1,
            lease: 0,
        }],
        more: false,
    }
}

async fn fresh_base() -> MemoryKv {
    let (_catalog, kv) = bootstrapped().await;
    kv
}

/// Create steps whose first (meta) read may be answered by a literal reply.
fn create_steps_with_meta(base: &MemoryKv, meta: RangeAction, txn: TxnAction) -> Vec<ScriptStep> {
    let r = Some(base.revision());
    vec![
        ScriptStep::Range {
            expected: RangeSpec::exact(meta_key(), None),
            action: meta,
        },
        ScriptStep::Range {
            expected: RangeSpec::exact(op_key(op(1)), r),
            action: RangeAction::Delegate,
        },
        ScriptStep::Range {
            expected: RangeSpec::exact(name_key(&name("alpha")), r),
            action: RangeAction::Delegate,
        },
        ScriptStep::Range {
            expected: RangeSpec::exact(index_key(id1()), r),
            action: RangeAction::Delegate,
        },
        ScriptStep::Range {
            expected: RangeSpec::exact(schema_key(id1(), SchemaVersion::INITIAL), r),
            action: RangeAction::Delegate,
        },
        ScriptStep::Txn {
            expected: create_txn_literal(base.revision()),
            action: txn,
        },
    ]
}

async fn run_create(
    base: MemoryKv,
    txn: TxnAction,
) -> Result<super::types::MutationReceipt, CatalogError> {
    let steps = create_steps(&base, txn);
    let skv = ScriptKv::new(base, steps);
    let mut cat = Catalog::new(skv.clone(), cid(), NATIVE);
    let result = cat.create(op(1), name("alpha"), &simple_schema(), 16).await;
    skv.assert_script_done();
    result
}

#[tokio::test(start_paused = true)]
async fn d02_f1_u15b_txn_response_integration() {
    use std::time::Duration;

    // Verified false at R and after R: authoritative no-write Conflict.
    for delta in [0i64, 1] {
        let base = fresh_base().await;
        let r = base.revision();
        let before = base.snapshot();
        let reply = TxnReply {
            native_cluster_id: NATIVE,
            revision: r + delta,
            succeeded: false,
        };
        assert_eq!(
            run_create(base.clone(), TxnAction::Reply(reply))
                .await
                .unwrap_err(),
            CatalogError::Conflict,
            "false at R+{delta}"
        );
        assert_no_write_unchanged(&base, &before, "false compare");
    }

    // true at R / below R / foreign / zero native: all uncertain.
    for (label, native, delta) in [
        ("true-at-R", NATIVE, 0i64),
        ("true-below-R", NATIVE, -1),
        ("foreign-native", NATIVE + 1, 1),
        ("zero-native", 0, 1),
    ] {
        let base = fresh_base().await;
        let r = base.revision();
        let before = base.snapshot();
        let reply = TxnReply {
            native_cluster_id: native,
            revision: r + delta,
            succeeded: true,
        };
        assert_eq!(
            run_create(base.clone(), TxnAction::Reply(reply))
                .await
                .unwrap_err(),
            CatalogError::AmbiguousWrite(op(1)),
            "{label}"
        );
        assert_no_write_unchanged(&base, &before, label);
    }

    // Backend failure after submission is ambiguous and writes nothing.
    let base = fresh_base().await;
    let before = base.snapshot();
    assert_eq!(
        run_create(base.clone(), TxnAction::Fail(KvFailure::Unavailable))
            .await
            .unwrap_err(),
        CatalogError::AmbiguousWrite(op(1))
    );
    assert_no_write_unchanged(&base, &before, "post-submit failure");

    // true strictly greater through a real delegate commits exactly once.
    let base = fresh_base().await;
    let before = base.snapshot();
    let receipt = run_create(base.clone(), TxnAction::Delegate)
        .await
        .expect("commit");
    assert_eq!(receipt.index_id(), id1());
    assert_eq!(base.txn_count(), 2, "bootstrap + create");
    assert_eq!(base.raw(&meta_key()).unwrap(), hex(META_AFTER_CREATE_HEX));
    assert!(base.snapshot() != before, "commit must change state");

    // ReadyAt: a delayed but verified success reply is accepted.
    let base = fresh_base().await;
    let r = base.revision();
    let t0 = tokio::time::Instant::now();
    let reply = TxnReply {
        native_cluster_id: NATIVE,
        revision: r + 1,
        succeeded: true,
    };
    let receipt = run_create(
        base,
        TxnAction::ReadyAt(t0 + Duration::from_secs(1), Ok(reply)),
    )
    .await
    .expect("delayed verified success");
    assert_eq!(receipt.index_id(), id1());

    // DelegateAt: a delayed real commit is accepted.
    let base = fresh_base().await;
    let t0 = tokio::time::Instant::now();
    let receipt = run_create(base, TxnAction::DelegateAt(t0))
        .await
        .expect("delegated commit");
    assert_eq!(receipt.index_id(), id1());

    // A literal meta Range reply is handled exactly like a delegated read.
    let base = fresh_base().await;
    let r = base.revision();
    let skv = ScriptKv::new(
        base.clone(),
        create_steps_with_meta(
            &base,
            RangeAction::Reply(meta_reply(r)),
            TxnAction::Delegate,
        ),
    );
    let mut cat = Catalog::new(skv.clone(), cid(), NATIVE);
    assert_eq!(
        cat.create(op(1), name("alpha"), &simple_schema(), 16)
            .await
            .unwrap()
            .index_id(),
        id1()
    );
    skv.assert_script_done();

    // Bootstrap: verified false at the probe revision is Conflict; true at the
    // probe revision (no advance) is uncertain, never a fabricated success.
    let record = MetaRecord {
        cluster_id: cid(),
        native_etcd_id: NATIVE,
        next_index: 1,
        catalog_version: CatalogVersion::new(0),
    };
    let txn_spec = TxnSpec {
        compares: vec![CompareSpec::PrefixVersionZero(NAMESPACE_PREFIX.to_vec())],
        success: vec![WriteSpec::Put(meta_key(), record.encode().unwrap())],
    };
    for (reply, expected) in [
        (
            TxnReply {
                native_cluster_id: NATIVE,
                revision: 1,
                succeeded: false,
            },
            CatalogError::Conflict,
        ),
        (
            TxnReply {
                native_cluster_id: NATIVE,
                revision: 1,
                succeeded: true,
            },
            CatalogError::BootstrapAmbiguous,
        ),
    ] {
        let empty = MemoryKv::new(NATIVE);
        let steps = vec![
            ScriptStep::Range {
                expected: RangeSpec::prefix(NAMESPACE_PREFIX, None, 1),
                action: RangeAction::Delegate,
            },
            ScriptStep::Txn {
                expected: txn_spec.clone(),
                action: TxnAction::Reply(reply),
            },
        ];
        let skv = ScriptKv::new(empty, steps);
        assert_eq!(
            Catalog::bootstrap_new(skv.clone(), cid(), NATIVE)
                .await
                .unwrap_err(),
            expected
        );
        skv.assert_script_done();
    }
    // Bootstrap post-submit failure is ambiguous and writes nothing.
    let empty = MemoryKv::new(NATIVE);
    let before = empty.snapshot();
    let steps = vec![
        ScriptStep::Range {
            expected: RangeSpec::prefix(NAMESPACE_PREFIX, None, 1),
            action: RangeAction::Delegate,
        },
        ScriptStep::Txn {
            expected: txn_spec,
            action: TxnAction::Fail(KvFailure::PermissionDenied),
        },
    ];
    let skv = ScriptKv::new(empty.clone(), steps);
    assert_eq!(
        Catalog::bootstrap_new(skv.clone(), cid(), NATIVE)
            .await
            .unwrap_err(),
        CatalogError::BootstrapAmbiguous
    );
    skv.assert_script_done();
    assert_no_write_unchanged(&empty, &before, "bootstrap post-submit failure");
}
