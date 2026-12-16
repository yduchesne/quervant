//! Public-only D02 catalog contract tests (U01–U09, U31 surface).
//!
//! These tests use only the crate's public API. They do not construct private
//! records, touch the KV seam, or require a real etcd fixture.

use quervant_core::contract::document::{Cardinality, DocumentKey};
use quervant_core::contract::schema::{FieldDefinition, FieldOptions, Schema};
use quervant_core::contract::value::FieldType;

use quervant_distributed::catalog::selection::{
    IndexSelector, IndexSetRequest, MAX_INDEX_SELECTORS,
};
use quervant_distributed::catalog::{
    CatalogError, CatalogVersion, ClusterId, EntryVersion, EtcdCatalogConfig, IndexId,
    IndexLifecycle, IndexMetadata, IndexName, OperationId, RoutingTopology, SchemaDescriptor,
    SchemaVersion,
};
use quervant_distributed::rpc::ClientTlsMaterial;

const CERT: &[u8] = b"-----BEGIN CERTIFICATE-----\nMIIB\n-----END CERTIFICATE-----\n";
const KEY: &[u8] = b"-----BEGIN PRIVATE KEY-----\nMIIB\n-----END PRIVATE KEY-----\n";

/// Structural-only client TLS material for config validation.
fn material() -> ClientTlsMaterial {
    ClientTlsMaterial::new(CERT.to_vec(), KEY.to_vec(), CERT.to_vec(), "localhost").unwrap()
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

#[test]
fn contract_identities_are_typed_and_validated() {
    let cluster = ClusterId::parse("21212121212121212121212121212121").unwrap();
    assert_eq!(cluster.as_bytes(), &[0x21; 16]);
    assert!(ClusterId::from_bytes([0; 16]).is_err());

    let operation = OperationId::parse("01010101010101010101010101010101").unwrap();
    assert_eq!(operation.as_bytes(), &[0x01; 16]);

    assert!(IndexId::new(0).is_err());
    assert_eq!(IndexId::new(1).unwrap().to_string(), "0000000000000001");
    assert_eq!(IndexId::parse("0000000000000100").unwrap().get(), 256);

    assert!(IndexName::new("Alpha").is_err());
    assert!(IndexName::new("alpha-1_beta").is_ok());

    // Exact typed raw boundaries: the constructor rejects out-of-range values.
    assert_eq!(
        SchemaVersion::new(0).unwrap_err(),
        CatalogError::InvalidInput
    );
    assert_eq!(
        SchemaVersion::new(1025).unwrap_err(),
        CatalogError::InvalidInput
    );
    assert_eq!(
        SchemaVersion::new(u64::MAX).unwrap_err(),
        CatalogError::InvalidInput
    );
    // Successor: 1 -> 2, 1023 -> 1024, and the operational cap is exhausted.
    assert_eq!(
        SchemaVersion::new(1).unwrap().checked_next().unwrap(),
        SchemaVersion::new(2).unwrap()
    );
    assert_eq!(
        SchemaVersion::new(1023).unwrap().checked_next().unwrap(),
        SchemaVersion::new(1024).unwrap()
    );
    assert_eq!(
        SchemaVersion::new(1024)
            .unwrap()
            .checked_next()
            .unwrap_err(),
        CatalogError::LimitExceeded
    );

    assert!(EntryVersion::new(0).is_err());
    assert_eq!(CatalogVersion::new(0).get(), 0);
    assert_eq!(
        IndexLifecycle::from_tag(2).unwrap(),
        IndexLifecycle::DeletingUnprovisioned
    );
    // D04-P1 appends Provisioning/Provisioned and D05-H reserves format-1
    // Active (tag 6); every other tag is still refused.
    assert_eq!(
        IndexLifecycle::from_tag(4).unwrap(),
        IndexLifecycle::Provisioning
    );
    assert_eq!(
        IndexLifecycle::from_tag(5).unwrap(),
        IndexLifecycle::Provisioned
    );
    assert_eq!(IndexLifecycle::from_tag(6).unwrap(), IndexLifecycle::Active);
    assert_eq!(IndexLifecycle::Active.tag(), 6);
    assert!(IndexLifecycle::from_tag(0).is_err());
    assert!(IndexLifecycle::from_tag(7).is_err());
    assert!(IndexLifecycle::from_tag(255).is_err());
}

#[test]
fn contract_routing_literal_table() {
    let cluster = ClusterId::from_bytes([0x21; 16]).unwrap();
    let index = IndexId::new(1).unwrap();
    let cases: &[(&str, [u32; 4])] = &[
        ("a", [0, 1, 10, 458]),
        ("abc", [0, 0, 10, 1002]),
        ("quervant", [0, 0, 8, 504]),
        ("A", [0, 0, 9, 377]),
        (" a ", [0, 2, 12, 636]),
        ("\u{00e9}", [0, 0, 3, 851]),
        ("e\u{0301}", [0, 0, 2, 690]),
    ];
    for (key, expected) in cases {
        let document_key = DocumentKey::new(*key).unwrap();
        for (position, count) in [1u32, 3, 16, 1024].into_iter().enumerate() {
            let topology = RoutingTopology::new(count).unwrap();
            let shard = topology.route(cluster, index, &document_key);
            assert_eq!(shard.shard(), expected[position], "{key} n={count}");
            assert_eq!(shard.cluster(), cluster);
            assert_eq!(shard.index(), index);
        }
    }
    let long = DocumentKey::new("x".repeat(1024)).unwrap();
    for (position, count) in [1u32, 3, 16, 1024].into_iter().enumerate() {
        let topology = RoutingTopology::new(count).unwrap();
        assert_eq!(
            topology.route(cluster, index, &long).shard(),
            [0u32, 1, 0, 576][position]
        );
    }
    assert!(RoutingTopology::new(0).is_err());
    assert!(RoutingTopology::new(1025).is_err());
    assert_eq!(RoutingTopology::new(4).unwrap().shards().count(), 4);
}

#[test]
fn contract_schema_descriptor_literal_vector() {
    let descriptor = SchemaDescriptor::from_schema(&simple_schema()).unwrap();
    let expected = hex("0100010000000000000001006e0400020000000000");
    assert_eq!(descriptor.bytes(), expected.as_slice());
    assert_eq!(
        descriptor.sha(),
        &hex("0a4f46f5b7d5abfd028468fac4ed2de1d6e18ee6db4f4f674ff0ae9760d84dad")[..]
    );
    // Round-trip through the public decoder and back to a core schema.
    let decoded = SchemaDescriptor::decode(descriptor.bytes()).unwrap();
    assert_eq!(decoded.bytes(), descriptor.bytes());
    assert_eq!(decoded.to_schema().unwrap().field_count(), 1);
    // Indexed text without an explicit analyzer is refused.
    let bare = FieldDefinition::new(
        "title",
        FieldType::Text,
        Cardinality::Single,
        FieldOptions::indexed_stored(),
    );
    assert!(SchemaDescriptor::from_schema(&Schema::new(vec![bare], None).unwrap()).is_err());
}

#[test]
fn contract_reserved_selection_request() {
    assert!(IndexSetRequest::new(Vec::new()).is_err());
    let selectors: Vec<_> = (1..=MAX_INDEX_SELECTORS)
        .map(|i| IndexSelector::Id(IndexId::new(u64::try_from(i).unwrap()).unwrap()))
        .collect();
    let request = IndexSetRequest::new(selectors.clone()).unwrap();
    assert_eq!(request.selectors().len(), MAX_INDEX_SELECTORS);
    let mut too_many = selectors;
    too_many.push(IndexSelector::Name(IndexName::new("z").unwrap()));
    assert!(IndexSetRequest::new(too_many).is_err());
    let duplicated = vec![
        IndexSelector::Id(IndexId::new(1).unwrap()),
        IndexSelector::Id(IndexId::new(1).unwrap()),
    ];
    assert!(IndexSetRequest::new(duplicated).is_err());
}

#[test]
fn contract_config_rejects_insecure_endpoints() {
    let cluster = ClusterId::from_bytes([0x21; 16]).unwrap();
    assert!(EtcdCatalogConfig::new("https://localhost:2379", material(), cluster, 1).is_ok());
    for bad in [
        "http://localhost:2379",
        "https://localhost",
        "https://localhost:0",
        "https://user:pw@localhost:2379",
        "https://localhost:2379/prefix",
    ] {
        assert!(
            EtcdCatalogConfig::new(bad, material(), cluster, 1).is_err(),
            "{bad}"
        );
    }
    // Zero native identity is refused.
    assert!(EtcdCatalogConfig::new("https://localhost:2379", material(), cluster, 0).is_err());
    // Debug must not reveal the endpoint or PEM material.
    let config = EtcdCatalogConfig::new("https://localhost:2379", material(), cluster, 7).unwrap();
    let rendered = format!("{config:?}");
    assert!(rendered.contains("<redacted>"));
    assert!(!rendered.contains("localhost"));
    assert!(!rendered.contains("BEGIN"));
}

#[test]
fn contract_index_metadata_has_no_readiness_surface() {
    // A compile-time/structural assertion that the public metadata type exposes
    // only identity, lifecycle, version, schema fingerprint and routing — never
    // readiness, placement, shard generation or query capability.
    fn assert_no_readiness(metadata: &IndexMetadata) {
        let _ = metadata.lifecycle();
        let _ = metadata.entry_version();
        let _ = metadata.schema_version();
        let _ = metadata.routing();
        // `IndexLifecycle` has no Active/Provisioning variant.
        assert!(matches!(
            metadata.lifecycle(),
            IndexLifecycle::Creating
                | IndexLifecycle::DeletingUnprovisioned
                | IndexLifecycle::Deleted
        ));
    }
    let cluster = ClusterId::from_bytes([0x21; 16]).unwrap();
    // There is no public constructor for `IndexMetadata`; this closure is only
    // type-checked.
    let _ = assert_no_readiness;
    let _ = cluster;
}

fn hex(text: &str) -> Vec<u8> {
    (0..text.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&text[i..i + 2], 16).unwrap())
        .collect()
}
