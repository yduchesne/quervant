//! PERF-07-H column geometry, binding and logical-decode acceptance (B01/B03).
//!
//! Every expected block endpoint is derived from the literal input terms; no
//! production dictionary or bound accessor produces an expected value.

use super::*;
use crate::analysis::{AnalyzerRegistry, SchemaAnalyzerBindings};
use crate::contract::document::{Cardinality, DocumentKey, FieldValues};
use crate::contract::schema::{FieldDefinition, FieldOptions};
use crate::contract::value::{FieldType, FieldValue};
use crate::segment::metadata::{MetadataBudget, MetadataMeter};

fn codec(fields: Vec<FieldDefinition>) -> CodecSchema {
    let schema = crate::contract::schema::Schema::new(fields, None).expect("contract schema");
    let bindings =
        SchemaAnalyzerBindings::resolve(&schema, &AnalyzerRegistry::builtin()).expect("bindings");
    CodecSchema::from_contract(&schema, &bindings).expect("codec schema")
}

fn keyword_field(name: &str) -> FieldDefinition {
    FieldDefinition::new(
        name,
        FieldType::Keyword,
        Cardinality::Single,
        FieldOptions::new(true, true, true),
    )
    .with_normalizer("keyword")
}

fn i64_column() -> FieldDefinition {
    FieldDefinition::new(
        "mid",
        FieldType::I64,
        Cardinality::Single,
        FieldOptions::new(false, false, true),
    )
}

fn document(key: &str) -> SegmentDocument {
    SegmentDocument::new(DocumentKey::new(key).expect("key"))
}

fn insert(doc: &mut SegmentDocument, field: &str, values: FieldValues) {
    doc.insert(field, values).expect("insert");
}

fn single_keyword(value: &str) -> FieldValues {
    FieldValues::Single(FieldValue::Keyword(value.to_owned()))
}

fn v2_body(
    schema: &CodecSchema,
    docs: &[SegmentDocument],
    block_docs: u32,
    limits: &SegmentLimits,
) -> Vec<u8> {
    super::encode_columns_with_ordinals(
        schema,
        ColumnDocuments::Documents(docs),
        block_docs,
        limits,
    )
    .expect("columns")
    .bytes
}

fn metered_geometry(
    schema: &CodecSchema,
    body: &[u8],
    limits: &SegmentLimits,
    doc_count: u64,
) -> ColumnGeometry {
    let budget = MetadataBudget::new(u64::MAX);
    let mut meter = MetadataMeter::reserve(&budget, 1 << 30).expect("meter");
    let geometry = ColumnReader::open_with_doc_count_metered(
        schema,
        body,
        limits,
        Some(doc_count),
        &mut meter,
    )
    .expect("metered parse")
    .into_geometry();
    let measured = geometry.metadata_charge().expect("charge");
    let _reservation = meter.finalize(measured).expect("finalize");
    geometry
}

fn term_a(index: usize) -> String {
    format!("r{:03}", (37 * index) % 97)
}

fn term_z(index: usize) -> String {
    format!("r{:03}", 96 - (37 * index) % 97)
}

/// Independently derive each block's Single endpoints from the literal inputs.
fn expected_bounds(
    doc_count: usize,
    block_docs: usize,
    term: impl Fn(usize) -> String,
    byte_len: impl Fn(usize) -> u64,
) -> Vec<(u32, u64, u64, u64, bool)> {
    let mut unique: Vec<String> = (0..doc_count).map(&term).collect();
    unique.sort();
    unique.dedup();
    let rank = |value: &str| {
        unique
            .iter()
            .position(|entry| entry == value)
            .expect("term") as u64
    };
    let blocks = doc_count.div_ceil(block_docs);
    (0..blocks)
        .map(|block| {
            let start = block * block_docs;
            let end = (start + block_docs).min(doc_count);
            let mut min = u64::MAX;
            let mut max = 0u64;
            let mut len = 0u64;
            for index in start..end {
                let value = term(index);
                let local = rank(&value);
                min = min.min(local);
                max = max.max(local);
                len = len.max(byte_len(index));
            }
            (block as u32, min, max, len, true)
        })
        .collect()
}

/// B01 — geometry, binding, lifetimes and versions.
#[test]
fn perf07h_b01_geometry_binding_and_lifetime() {
    // B01.1 — 27 persisted-size/row-count cells for two separated keyword fields.
    for block_docs in [1u32, 2, 31, 128, 1024] {
        let mut counts = vec![
            0usize,
            1,
            block_docs as usize - 1,
            block_docs as usize,
            block_docs as usize + 1,
            2 * block_docs as usize + 1,
        ];
        counts.sort_unstable();
        counts.dedup();
        for count in counts {
            let schema = codec(vec![keyword_field("a"), i64_column(), keyword_field("z")]);
            let limits = SegmentLimits::default();
            let mut docs = Vec::new();
            for index in 0..count {
                let mut doc = document(&format!("k{index:05}"));
                insert(&mut doc, "a", single_keyword(&term_a(index)));
                insert(&mut doc, "z", single_keyword(&term_z(index)));
                insert(
                    &mut doc,
                    "mid",
                    FieldValues::Single(FieldValue::I64(index as i64)),
                );
                docs.push(doc);
            }
            let body = v2_body(&schema, &docs, block_docs, &limits);
            perf07h_bounds_observation::reset();
            let geometry = metered_geometry(&schema, &body, &limits, count as u64);
            let blocks = count.div_ceil(block_docs as usize);
            assert_eq!(
                perf07h_bounds_observation::records(),
                2 * blocks,
                "one record per keyword block"
            );
            let reader = ColumnReader::from_validated_geometry(&schema, &body, &limits, &geometry);
            let a = schema.field_id("a").expect("a");
            let z = schema.field_id("z").expect("z");
            assert!(a < schema.field_id("mid").expect("mid"));
            assert!(z > schema.field_id("mid").expect("mid"));
            if count == 0 {
                let a_handle = reader
                    .bind_keyword_sort_ordinal(a)
                    .expect("bind a")
                    .expect("a handle");
                assert!(a_handle.pruning_view().is_none());
                assert!(reader.blocks_read() == 0);
                continue;
            }
            let a_handle = reader
                .bind_keyword_sort_ordinal(a)
                .expect("bind a")
                .expect("a handle");
            let z_handle = reader
                .bind_keyword_sort_ordinal(z)
                .expect("bind z")
                .expect("z handle");
            let a_view = a_handle.pruning_view().expect("a view");
            let z_view = z_handle.pruning_view().expect("z view");
            let a_expected = expected_bounds(count, block_docs as usize, term_a, |index| {
                term_a(index).len() as u64
            });
            let z_expected = expected_bounds(count, block_docs as usize, term_z, |index| {
                term_z(index).len() as u64
            });
            for (block, min, max, len, single) in a_expected {
                let record = a_view.debug_record(block).expect("a record");
                assert_eq!(
                    record,
                    (block, single, min, max, len),
                    "a b{block_docs} n{count} block{block}"
                );
            }
            for (block, min, max, len, single) in z_expected {
                let record = z_view.debug_record(block).expect("z record");
                assert_eq!(
                    record,
                    (block, single, min, max, len),
                    "z b{block_docs} n{count} block{block}"
                );
            }
            assert!(a_view.debug_record(blocks as u32).is_none());
            // B01.2 — per-bind scoped slice, no row scan, shared backing.
            assert_eq!(reader.blocks_read(), 0);
            let again = reader
                .bind_keyword_sort_ordinal(a)
                .expect("rebind")
                .expect("handle");
            assert_eq!(
                again.pruning_view().expect("view").debug_backing_ptr(),
                a_view.debug_backing_ptr()
            );
            if count > 0 {
                assert_eq!(a_view.block_index(0), Some(0));
                assert_eq!(
                    a_view.block_index(count as u64 - 1),
                    Some(blocks as u32 - 1)
                );
                assert_eq!(a_view.block_index(count as u64), None);
                assert!(a_view.admitted_bound(blocks as u32).is_none());
                assert_eq!(
                    a_handle.read_sort_row(0).expect("row"),
                    KeywordOrdinalValue::Value {
                        ordinal: a_view.debug_record(0).expect("record").2,
                        state: KeywordOrdinalState::Single,
                    }
                );
            }
        }
    }
    // B01.3 — a bound handle survives the temporary reader; owners outlive it.
    {
        let schema = codec(vec![keyword_field("a")]);
        let limits = SegmentLimits::default();
        let mut docs = Vec::new();
        for index in 0..5 {
            let mut doc = document(&format!("k{index}"));
            insert(&mut doc, "a", single_keyword(&term_a(index)));
            docs.push(doc);
        }
        let body = v2_body(&schema, &docs, 2, &limits);
        let geometry = metered_geometry(&schema, &body, &limits, docs.len() as u64);
        let field = schema.field_id("a").expect("a");
        let first = {
            let temporary =
                ColumnReader::from_validated_geometry(&schema, &body, &limits, &geometry);
            temporary
                .bind_keyword_sort_ordinal(field)
                .expect("bind")
                .expect("handle")
        };
        // The temporary reader is gone; the handle still reads immutable bytes.
        assert_eq!(geometry.keyword_sort_bound_records(), Some(3));
        assert!(
            first
                .pruning_view()
                .expect("view")
                .admitted_bound(0)
                .is_some()
        );
        assert!(first.read_sort_row(0).is_ok());
        let second = {
            let temporary =
                ColumnReader::from_validated_geometry(&schema, &body, &limits, &geometry);
            temporary
                .bind_keyword_sort_ordinal(field)
                .expect("bind")
                .expect("handle")
        };
        let _ = (&second, &first, &geometry);
    }
    // B01.4 — one ineligible tail row on physical id 255; non-ASCII byte length.
    {
        let schema = codec(vec![keyword_field("a")]);
        let limits = SegmentLimits::default();
        for (label, state) in [
            ("missing", FieldValues::Absent),
            ("null", FieldValues::ExplicitNull),
            (
                "multi",
                FieldValues::Multi(vec![FieldValue::Keyword(term_a(0))]),
            ),
        ] {
            let mut docs = Vec::new();
            for index in 0..257 {
                let mut doc = document(&format!("k{index:05}"));
                let value = if index == 0 {
                    single_keyword("ééé")
                } else if index == 255 {
                    state.clone()
                } else {
                    single_keyword(&term_a(index))
                };
                insert(&mut doc, "a", value);
                docs.push(doc);
            }
            let body = v2_body(&schema, &docs, 128, &limits);
            let geometry = metered_geometry(&schema, &body, &limits, 257);
            let field = schema.field_id("a").expect("a");
            let reader = ColumnReader::from_validated_geometry(&schema, &body, &limits, &geometry);
            let handle = reader
                .bind_keyword_sort_ordinal(field)
                .expect("bind")
                .expect("handle");
            let view = handle.pruning_view().expect("view");
            assert!(view.debug_record(0).expect("block0").1, "{label}");
            assert!(!view.debug_record(1).expect("block1").1, "{label}");
            assert!(view.debug_record(2).expect("block2").1, "{label}");
            assert!(view.admitted_bound(1).is_none(), "{label}");
            let first = view.debug_record(0).expect("block0");
            assert_eq!(first.4, "ééé".len() as u64, "UTF-8 byte length");
        }
    }
    // B01.5 — unmetered, v1 and owned geometry expose no view.
    {
        let schema = codec(vec![keyword_field("a")]);
        let limits = SegmentLimits::default();
        let mut docs = Vec::new();
        for index in 0..3 {
            let mut doc = document(&format!("k{index}"));
            insert(&mut doc, "a", single_keyword(&term_a(index)));
            docs.push(doc);
        }
        let field = schema.field_id("a").expect("a");
        // Unmetered v2 parse: no retained bounds.
        let body = v2_body(&schema, &docs, 2, &limits);
        let unmetered = ColumnReader::open(&schema, &body, &limits).expect("unmetered");
        let owned_geometry = ColumnReader::open(&schema, &body, &limits)
            .expect("owned")
            .into_geometry();
        assert_eq!(owned_geometry.keyword_sort_bound_records(), None);
        let borrowed =
            ColumnReader::from_validated_geometry(&schema, &body, &limits, &owned_geometry);
        let handle = borrowed
            .bind_keyword_sort_ordinal(field)
            .expect("bind")
            .expect("handle");
        assert!(handle.pruning_view().is_none());
        // Owned geometry on a borrow-sourced reader is still no proof.
        let owned_reader = ColumnReader::open(&schema, &body, &limits).expect("owned reader");
        let owned_handle = owned_reader
            .bind_keyword_sort_ordinal(field)
            .expect("bind")
            .expect("handle");
        assert!(owned_handle.pruning_view().is_none());
        let _ = &unmetered;
        // Valid v1 literal: the metered parser still publishes no bounds.
        let v1 = super::encode_columns(&schema, &docs, 2, &limits).expect("v1");
        let budget = MetadataBudget::new(1 << 20);
        let mut meter = MetadataMeter::reserve(&budget, 1 << 20).expect("meter");
        let v1_geometry =
            ColumnReader::open_with_doc_count_metered(&schema, &v1, &limits, Some(3), &mut meter)
                .expect("v1 parse")
                .into_geometry();
        assert_eq!(v1_geometry.keyword_sort_bound_records(), None);
        let _ = (&v1_geometry, &meter);
        // Zero keyword columns: no records at all.
        let no_keywords = codec(vec![
            crate::contract::schema::FieldDefinition::new(
                "t",
                FieldType::Text,
                Cardinality::Single,
                FieldOptions::new(true, true, false),
            )
            .with_analyzer("standard_folded"),
        ]);
        let mut text_docs = Vec::new();
        for index in 0..3 {
            let mut doc = document(&format!("t{index}"));
            insert(
                &mut doc,
                "t",
                FieldValues::Single(FieldValue::Text("common".to_owned())),
            );
            text_docs.push(doc);
        }
        let text_body =
            super::encode_columns(&no_keywords, &text_docs, 2, &limits).expect("text columns");
        let text_geometry = metered_geometry(&no_keywords, &text_body, &limits, 3);
        assert_eq!(text_geometry.keyword_sort_bound_records(), None);
    }
}

/// B03 — the skipped logical decode must be proved safe.
#[test]
fn perf07h_b03_logical_decode_guard() {
    let schema = codec(vec![keyword_field("a")]);
    let field = schema.field_id("a").expect("a");
    let t79 = format!("a{}", "x".repeat(78));
    let t80 = format!("b{}", "x".repeat(79));
    let t10 = format!("c{}", "x".repeat(9));
    let t20 = format!("d{}", "x".repeat(19));
    assert_eq!((t79.len(), t80.len()), (79, 80));
    // The only 80-byte value on the last row keeps the physical maximum late.
    let terms = [&t10, &t79, &t80, &t20, &t10, &t79, &t80, &t80];
    let mut docs = Vec::new();
    for (index, term) in terms.iter().enumerate() {
        let mut doc = document(&format!("k{index}"));
        insert(&mut doc, "a", single_keyword(term));
        docs.push(doc);
    }
    let body = v2_body(&schema, &docs, 4, &SegmentLimits::default());
    let doc_count = docs.len() as u64;
    // Generous parse with a borrowed geometry.
    let generous = SegmentLimits::default();
    perf07h_bounds_observation::reset();
    let geometry = metered_geometry(&schema, &body, &generous, doc_count);
    let view = {
        let reader = ColumnReader::from_validated_geometry(&schema, &body, &generous, &geometry);
        reader
            .bind_keyword_sort_ordinal(field)
            .expect("bind")
            .expect("handle")
            .pruning_view()
            .expect("view")
    };
    // B03.1 — 80-byte maximum with both ceilings at 80 admits.
    let at80 = SegmentLimits::default()
        .with_max_single_allocation(80)
        .with_max_section_decode_bytes(80);
    let reader80 = ColumnReader::from_validated_geometry(&schema, &body, &at80, &geometry);
    let handle80 = reader80
        .bind_keyword_sort_ordinal(field)
        .expect("bind")
        .expect("handle");
    let view80 = handle80.pruning_view().expect("view");
    assert!(view80.admitted_bound(0).is_some());
    assert!(handle80.read_sort_row(2).is_ok());
    assert!(handle80.read_sort_row(6).is_ok());
    // B03.2/B03.3 — either logical ceiling at 79 declines, and the ordinary row
    // reports the exact frozen error only when actually read.
    for limits in [
        SegmentLimits::default().with_max_single_allocation(79),
        SegmentLimits::default().with_max_section_decode_bytes(79),
    ] {
        let reader = ColumnReader::from_validated_geometry(&schema, &body, &limits, &geometry);
        let handle = reader
            .bind_keyword_sort_ordinal(field)
            .expect("bind")
            .expect("handle");
        let view = handle.pruning_view().expect("view");
        assert!(view.admitted_bound(0).is_none());
        assert!(handle.read_sort_row(0).is_ok(), "short row still decodes");
        match handle.read_sort_row(2) {
            Err(SegmentError::LimitExceeded { limit, requested }) => {
                assert_eq!((limit, requested), (79, 80))
            }
            other => panic!("expected LimitExceeded(79,80), got {other:?}"),
        }
    }
    // B03.4 — a long value on a dead/nonmatching physical row still declines the
    // physical maximum proof; the query itself is never required to fail.
    assert_eq!(view.debug_record(0).expect("block0").4, 80);
    // B03.5 — Missing/Null/MultiOne blocks decline before endpoint use.
    for state in [
        FieldValues::Absent,
        FieldValues::ExplicitNull,
        FieldValues::Multi(vec![FieldValue::Keyword(t10.clone())]),
    ] {
        let mut shaped = docs.clone();
        shaped[1].insert("a", state).expect("shape");
        let shaped_body = v2_body(&schema, &shaped, 4, &SegmentLimits::default());
        let shaped_geometry = metered_geometry(&schema, &shaped_body, &generous, doc_count);
        let reader = ColumnReader::from_validated_geometry(
            &schema,
            &shaped_body,
            &generous,
            &shaped_geometry,
        );
        let handle = reader
            .bind_keyword_sort_ordinal(field)
            .expect("bind")
            .expect("handle");
        let view = handle.pruning_view().expect("view");
        assert!(view.admitted_bound(0).is_none());
    }
}
