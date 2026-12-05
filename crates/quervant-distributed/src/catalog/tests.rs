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
    CATALOG_PREFIX, Catalog, OPERATION_BUDGET, index_key, meta_key, name_key, op_key, schema_key,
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

fn do_range(inner: &Inner, spec: &RangeSpec) -> Result<RangeReply, KvFailure> {
    let revision = spec.revision.unwrap_or(inner.revision);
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
            let inner = self.inner.lock().unwrap();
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
    let inventory = kv.keys_with_prefix(super::store::CATALOG_PREFIX);
    let revision = kv.revision();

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
    assert_eq!(kv.revision(), revision);
    assert_eq!(kv.keys_with_prefix(super::store::CATALOG_PREFIX), inventory);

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
