//! PERF-07-E segment codec, writer and reader witnesses (F/W bodies).

use crate::analysis::AnalyzerRegistry;
use crate::contract::document::{Cardinality, DocumentKey, FieldValues};
use crate::contract::schema::{FieldDefinition, FieldOptions, PostingsDetail, Schema};
use crate::contract::value::{FieldType, FieldValue};
use crate::segment::build::{Layout, SegmentBuilder};
use crate::segment::docs_postings::encode_doc_id_postings_block;
use crate::segment::format::{ContainerBuilder, ContainerKind, SectionKind};
use crate::segment::limits::SegmentLimits;
use crate::segment::model::SegmentDocument;
use crate::segment::postings::{Occurrence, Posting, encode_adaptive_postings_block};
use crate::segment::reader::SegmentReader;

const DOCS_CONTEXT: &str = "document-only postings";

/// Default single stored/indexed Text field schema.
fn text_schema(name: &str, detail: PostingsDetail) -> Schema {
    let field = FieldDefinition::new(
        name,
        FieldType::Text,
        Cardinality::Single,
        FieldOptions::new(true, true, false),
    )
    .with_analyzer("standard_folded")
    .with_postings_detail(detail);
    Schema::new(vec![field], None).expect("schema")
}

fn text_document(key: &str, text: &str) -> SegmentDocument {
    let mut document = SegmentDocument::new(DocumentKey::new(key).expect("key"));
    document
        .insert("t", FieldValues::Single(FieldValue::Text(text.to_owned())))
        .expect("insert");
    document
}

fn build_single_field(
    detail: PostingsDetail,
    documents: &[(&str, &str)],
) -> crate::segment::build::BuiltSegment {
    let mut builder = SegmentBuilder::new(text_schema("t", detail), AnalyzerRegistry::builtin())
        .expect("builder")
        .with_layout(Layout::Insertion);
    for (key, text) in documents {
        builder.add_document(text_document(key, text)).expect("add");
    }
    builder.build().expect("build")
}

fn assert_corrupt(error: crate::segment::SegmentError, context: &str, detail: &str) {
    match error {
        crate::segment::SegmentError::Corrupt {
            context: actual_context,
            detail: actual_detail,
        } => {
            assert_eq!(actual_context, context);
            assert_eq!(actual_detail, detail);
        }
        other => panic!("expected Corrupt({context}, {detail}), got {other:?}"),
    }
}

// ---------------------------------------------------------------------------
// F01 — canonical descriptor versions and default bytes
// ---------------------------------------------------------------------------

#[test]
fn perf07e_f01_schema_versions_and_default_bytes() {
    // Declared Positions (implicit and explicit) encodes descriptor v1 and is
    // byte-identical to the pre-E capture.
    let implicit = text_schema("t", PostingsDetail::default());
    let explicit = text_schema("t", PostingsDetail::Positions);
    assert_eq!(implicit, explicit);
    let registry = AnalyzerRegistry::builtin();
    let bindings =
        crate::analysis::SchemaAnalyzerBindings::resolve(&implicit, &registry).expect("bindings");
    let implicit_codec =
        crate::segment::CodecSchema::from_contract(&implicit, &bindings).expect("codec");
    let explicit_codec =
        crate::segment::CodecSchema::from_contract(&explicit, &bindings).expect("codec");
    assert_eq!(implicit_codec, explicit_codec);
    let encoded = implicit_codec.encode().expect("encode");
    assert_eq!(&encoded[..2], &[1, 0], "descriptor version 1");

    // The frozen pre-E fixture pair is byte-identical.
    let fixture_root =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/perf07e");
    let schema_bytes = std::fs::read(fixture_root.join("default-text.schema")).expect("schema fix");
    let segment_bytes =
        std::fs::read(fixture_root.join("default-text.segment")).expect("segment fix");
    let fixture_schema = {
        let field = FieldDefinition::new(
            "text",
            FieldType::Text,
            Cardinality::Single,
            FieldOptions::new(true, true, false),
        )
        .with_analyzer("standard_folded");
        Schema::new(vec![field], None).expect("schema")
    };
    let fixture_bindings =
        crate::analysis::SchemaAnalyzerBindings::resolve(&fixture_schema, &registry)
            .expect("bindings");
    let fixture_codec =
        crate::segment::CodecSchema::from_contract(&fixture_schema, &fixture_bindings)
            .expect("codec");
    assert_eq!(fixture_codec.encode().expect("encode"), schema_bytes);

    let mut builder = SegmentBuilder::new(fixture_schema, AnalyzerRegistry::builtin())
        .expect("builder")
        .with_layout(Layout::Insertion);
    let mut first = SegmentDocument::new(DocumentKey::new("a").expect("key"));
    first
        .insert(
            "text",
            FieldValues::Single(FieldValue::Text("alpha alpha beta".to_owned())),
        )
        .expect("insert");
    builder.add_document(first).expect("add");
    let mut second = SegmentDocument::new(DocumentKey::new("b").expect("key"));
    second
        .insert(
            "text",
            FieldValues::Single(FieldValue::Text("beta".to_owned())),
        )
        .expect("insert");
    builder.add_document(second).expect("add");
    let built = builder.build().expect("build");
    assert_eq!(
        built.bytes, segment_bytes,
        "default segment bytes unchanged"
    );

    // A reduced schema encodes descriptor v2 with the per-field detail byte in the
    // prescribed position, and decodes back to the same canonical schema.
    for (detail, tag) in [
        (PostingsDetail::Docs, 0u8),
        (PostingsDetail::DocsAndFreqs, 1),
        (PostingsDetail::Positions, 2),
    ] {
        let schema = text_schema("t", detail);
        if detail == PostingsDetail::Positions {
            continue;
        }
        let bindings =
            crate::analysis::SchemaAnalyzerBindings::resolve(&schema, &registry).expect("bindings");
        let codec = crate::segment::CodecSchema::from_contract(&schema, &bindings).expect("codec");
        let bytes = codec.encode().expect("encode");
        assert_eq!(&bytes[..2], &[2, 0], "descriptor version 2");
        // id(4) + name_len(2) + name(1) + type(1) + cardinality(1) + options(1)
        let detail_offset = 2 + 4 + 4 + 2 + 1 + 1 + 1 + 1;
        assert_eq!(bytes[detail_offset], tag, "stable wire tag for {detail:?}");
        let decoded =
            crate::segment::CodecSchema::decode(&bytes, &SegmentLimits::default()).expect("decode");
        assert_eq!(decoded, codec);
        assert_eq!(decoded.encode().expect("reencode"), bytes);
    }

    // Canonical encoding is independent of declaration order.
    let ordered = Schema::new(
        vec![
            FieldDefinition::new(
                "a",
                FieldType::Text,
                Cardinality::Single,
                FieldOptions::new(true, true, false),
            )
            .with_analyzer("standard_folded")
            .with_postings_detail(PostingsDetail::Docs),
            FieldDefinition::new(
                "b",
                FieldType::Keyword,
                Cardinality::Single,
                FieldOptions::new(true, true, false),
            )
            .with_normalizer("keyword")
            .with_postings_detail(PostingsDetail::DocsAndFreqs),
        ],
        None,
    )
    .expect("schema");
    let reversed = Schema::new(
        vec![
            FieldDefinition::new(
                "b",
                FieldType::Keyword,
                Cardinality::Single,
                FieldOptions::new(true, true, false),
            )
            .with_normalizer("keyword")
            .with_postings_detail(PostingsDetail::DocsAndFreqs),
            FieldDefinition::new(
                "a",
                FieldType::Text,
                Cardinality::Single,
                FieldOptions::new(true, true, false),
            )
            .with_analyzer("standard_folded")
            .with_postings_detail(PostingsDetail::Docs),
        ],
        None,
    )
    .expect("schema");
    let ordered_bindings =
        crate::analysis::SchemaAnalyzerBindings::resolve(&ordered, &registry).expect("bindings");
    let ordered_codec =
        crate::segment::CodecSchema::from_contract(&ordered, &ordered_bindings).expect("codec");
    let reversed_bindings =
        crate::analysis::SchemaAnalyzerBindings::resolve(&reversed, &registry).expect("bindings");
    let reversed_codec =
        crate::segment::CodecSchema::from_contract(&reversed, &reversed_bindings).expect("codec");
    assert_eq!(
        ordered_codec.encode().expect("encode"),
        reversed_codec.encode().expect("encode")
    );

    // A redundant all-Positions descriptor v2 is rejected.
    let all_positions_v2 = {
        let mut writer = crate::segment::format::ByteWriter::new();
        writer.u16(2);
        writer.u32(1);
        writer.u32(0);
        writer.len_prefixed_u16(b"t").expect("name");
        writer.u8(super::schema::field_type_tag(FieldType::Text));
        writer.u8(0);
        writer.u8(0b001 | 0b010);
        writer.u8(2); // Positions
        writer.u8(0); // no analyzer
        writer.u8(0); // no normalizer
        writer.u16(0);
        writer.u8(0);
        writer.into_vec()
    };
    assert_corrupt(
        crate::segment::CodecSchema::decode(&all_positions_v2, &SegmentLimits::default())
            .expect_err("v2 must require reduced detail"),
        "schema postings detail",
        "version 2 requires reduced detail",
    );

    // An unknown detail tag is a typed corruption.
    // Re-encode as v2 and patch the detail byte.
    let mut writer = crate::segment::format::ByteWriter::new();
    writer.u16(2);
    writer.u32(1);
    writer.u32(0);
    writer.len_prefixed_u16(b"t").expect("name");
    writer.u8(super::schema::field_type_tag(FieldType::Text));
    writer.u8(0);
    writer.u8(0b001 | 0b010);
    writer.u8(3); // unknown detail tag
    writer.u8(0);
    writer.u8(0);
    writer.u16(0);
    writer.u8(0);
    let unknown_tag = writer.into_vec();
    assert_corrupt(
        crate::segment::CodecSchema::decode(&unknown_tag, &SegmentLimits::default())
            .expect_err("unknown tag"),
        "schema postings detail",
        "unknown detail tag",
    );
}

// ---------------------------------------------------------------------------
// F02 — handwritten Docs and frequency payload bytes
// ---------------------------------------------------------------------------

#[test]
fn perf07e_f02_literal_docs_and_frequency_bytes() {
    let limits = SegmentLimits::default();

    // Independent literal payloads are decoded first; the encoder is compared
    // against them afterwards. Occurrence tuples are
    // (position, position_length, value_index, start_offset, end_offset).
    const DOCS_SINGLETON: [u8; 4] = [8, 1, 1, 0];
    const DOCS_SHORT: [u8; 6] = [9, 1, 2, 2, 0, 2];
    const DF_SHORT: [u8; 11] = [6, 1, 2, 4, 2, 2, 0, 0, 2, 3, 1];
    const POSITIONAL_SINGLETON: [u8; 13] = [5, 1, 1, 1, 1, 5, 0, 1, 0, 1, 0, 0, 1];
    const POSITIONAL_PAIR: [u8; 18] = [5, 1, 2, 1, 1, 10, 0, 2, 0, 1, 0, 0, 5, 1, 2, 0, 6, 11];

    let mut ids = Vec::new();
    let mut decoder = super::docs_postings::DocIdPostingsDecoder::new(&DOCS_SINGLETON, 1, &limits)
        .expect("singleton");
    while let Some(id) = decoder
        .next_with(&crate::analysis::NeverCancel)
        .expect("singleton next")
    {
        ids.push(id);
    }
    assert_eq!(ids, vec![0]);
    assert!(
        decoder
            .next_with(&crate::analysis::NeverCancel)
            .expect("singleton eof")
            .is_none()
    );

    let mut ids = Vec::new();
    let mut decoder =
        super::docs_postings::DocIdPostingsDecoder::new(&DOCS_SHORT, 3, &limits).expect("short");
    while let Some(id) = decoder
        .next_with(&crate::analysis::NeverCancel)
        .expect("short next")
    {
        ids.push(id);
    }
    assert_eq!(ids, vec![0, 2]);
    assert!(
        decoder
            .next_with(&crate::analysis::NeverCancel)
            .expect("short eof")
            .is_none()
    );

    let mut reader = crate::segment::postings::PostingsReader::new_adaptive(&DF_SHORT, 3, &limits)
        .expect("df literal")
        .into_doc_freq();
    let mut decoded = Vec::new();
    while let Some(posting) = reader
        .next_with(&crate::analysis::NeverCancel)
        .expect("df next")
    {
        decoded.push((posting.doc_id, posting.freq));
    }
    assert_eq!(decoded, vec![(0, 3), (2, 1)]);
    assert!(
        reader
            .next_with(&crate::analysis::NeverCancel)
            .expect("df eof")
            .is_none()
    );

    let mut reader =
        crate::segment::postings::PostingsReader::new_adaptive(&POSITIONAL_SINGLETON, 1, &limits)
            .expect("positional singleton literal");
    let posting = reader
        .next_with(&crate::analysis::NeverCancel)
        .expect("positional next")
        .expect("some posting");
    assert_eq!((posting.doc_id, posting.freq), (0, 1));
    assert_eq!(
        posting
            .occurrences
            .iter()
            .map(|occurrence| (
                occurrence.position,
                occurrence.position_length,
                occurrence.value_index,
                occurrence.start_offset,
                occurrence.end_offset,
            ))
            .collect::<Vec<_>>(),
        vec![(0, 1, 0, 0, 1)]
    );
    assert!(
        reader
            .next_with(&crate::analysis::NeverCancel)
            .expect("positional eof")
            .is_none()
    );

    let mut reader =
        crate::segment::postings::PostingsReader::new_adaptive(&POSITIONAL_PAIR, 1, &limits)
            .expect("positional pair literal");
    let posting = reader
        .next_with(&crate::analysis::NeverCancel)
        .expect("pair next")
        .expect("some posting");
    assert_eq!((posting.doc_id, posting.freq), (0, 2));
    assert_eq!(
        posting
            .occurrences
            .iter()
            .map(|occurrence| (
                occurrence.position,
                occurrence.position_length,
                occurrence.value_index,
                occurrence.start_offset,
                occurrence.end_offset,
            ))
            .collect::<Vec<_>>(),
        vec![(0, 1, 0, 0, 5), (1, 2, 0, 6, 11)]
    );
    assert!(
        reader
            .next_with(&crate::analysis::NeverCancel)
            .expect("pair eof")
            .is_none()
    );

    // The same literal through the FULL posting view: complete `Posting` values
    // with empty occurrence vectors, then terminal EOF. The lean traversal above
    // remains as the independent sibling accessor check.
    let mut full_reader =
        crate::segment::postings::PostingsReader::new_adaptive(&DF_SHORT, 3, &limits)
            .expect("df full literal");
    let mut full_values = Vec::new();
    while let Some(posting) = full_reader
        .next_with(&crate::analysis::NeverCancel)
        .expect("df full next")
    {
        full_values.push(posting);
    }
    assert_eq!(
        full_values,
        vec![
            Posting {
                doc_id: 0,
                freq: 3,
                occurrences: Vec::new(),
            },
            Posting {
                doc_id: 2,
                freq: 1,
                occurrences: Vec::new(),
            },
        ]
    );
    assert!(
        full_reader
            .next_with(&crate::analysis::NeverCancel)
            .expect("df full eof")
            .is_none()
    );

    // Genuine source values encode exactly to those literals.
    assert_eq!(
        encode_doc_id_postings_block(1, &[0], &limits).expect("singleton encode"),
        DOCS_SINGLETON.to_vec()
    );
    assert_eq!(
        encode_doc_id_postings_block(3, &[0, 2], &limits).expect("short encode"),
        DOCS_SHORT.to_vec()
    );
    let df_source = vec![
        Posting {
            doc_id: 0,
            freq: 3,
            occurrences: Vec::new(),
        },
        Posting {
            doc_id: 2,
            freq: 1,
            occurrences: Vec::new(),
        },
    ];
    assert_eq!(
        encode_adaptive_postings_block(3, &df_source, &limits).expect("df encode"),
        DF_SHORT.to_vec()
    );
    let positional_singleton = vec![Posting {
        doc_id: 0,
        freq: 1,
        occurrences: vec![Occurrence {
            position: 0,
            position_length: 1,
            value_index: 0,
            start_offset: 0,
            end_offset: 1,
        }],
    }];
    assert_eq!(
        encode_adaptive_postings_block(1, &positional_singleton, &limits).expect("pos single"),
        POSITIONAL_SINGLETON.to_vec()
    );
    let positional_pair = vec![Posting {
        doc_id: 0,
        freq: 2,
        occurrences: vec![
            Occurrence {
                position: 0,
                position_length: 1,
                value_index: 0,
                start_offset: 0,
                end_offset: 5,
            },
            Occurrence {
                position: 1,
                position_length: 2,
                value_index: 0,
                start_offset: 6,
                end_offset: 11,
            },
        ],
    }];
    assert_eq!(
        encode_adaptive_postings_block(1, &positional_pair, &limits).expect("pos pair"),
        POSITIONAL_PAIR.to_vec()
    );
}

// ---------------------------------------------------------------------------
// F03 — document-only framing boundaries
// ---------------------------------------------------------------------------

#[test]
fn perf07e_f03_docs_framing_boundaries() {
    let limits = SegmentLimits::default();
    let expectations: [(usize, u8, usize); 8] = [
        (1, 8, 4),
        (2, 9, 6),
        (127, 9, 131),
        (128, 9, 134),
        (129, 10, 210),
        (255, 10, 336),
        (256, 10, 337),
        (257, 10, 363),
    ];
    for (count, marker, length) in expectations {
        let ids: Vec<u64> = (0..count as u64).map(|index| index * 2).collect();
        let segment_docs = count as u64 * 2;
        let bytes = encode_doc_id_postings_block(segment_docs, &ids, &limits).expect("encode");
        assert_eq!(bytes[0], marker, "marker for {count}");
        assert_eq!(bytes.len(), length, "encoded length for {count}");
        let mut decoder =
            super::docs_postings::DocIdPostingsDecoder::new(&bytes, segment_docs, &limits)
                .expect("decode");
        let mut decoded = Vec::new();
        while let Some(id) = decoder
            .next_with(&crate::analysis::NeverCancel)
            .expect("next")
        {
            decoded.push(id);
        }
        assert_eq!(decoded, ids, "decoded ids for {count}");
        assert!(
            decoder
                .next_with(&crate::analysis::NeverCancel)
                .expect("terminal eof")
                .is_none()
        );
    }

    // Directory geometry at the two boundaries whose entries are pinned.
    let ids: Vec<u64> = (0..129u64).map(|index| index * 2).collect();
    let bytes = encode_doc_id_postings_block(258, &ids, &limits).expect("encode");
    let directory_start = bytes.len() - 2 * 24;
    let entry = |index: usize| {
        let base = directory_start + index * 24;
        let read = |offset: usize| {
            let mut raw = [0u8; 8];
            raw.copy_from_slice(&bytes[base + offset..base + offset + 8]);
            u64::from_le_bytes(raw)
        };
        (read(0), read(8), read(16))
    };
    assert_eq!(entry(1), (256, 128, 128));
    // Declared document stream length is the header field at offset 24.
    let mut raw = [0u8; 8];
    raw.copy_from_slice(&bytes[24..32]);
    assert_eq!(u64::from_le_bytes(raw), 130);

    let ids: Vec<u64> = (0..257u64).map(|index| index * 2).collect();
    let bytes = encode_doc_id_postings_block(514, &ids, &limits).expect("encode");
    let directory_start = bytes.len() - 3 * 24;
    let entry = |index: usize| {
        let base = directory_start + index * 24;
        let read = |offset: usize| {
            let mut raw = [0u8; 8];
            raw.copy_from_slice(&bytes[base + offset..base + offset + 8]);
            u64::from_le_bytes(raw)
        };
        (read(0), read(8), read(16))
    };
    assert_eq!(entry(0), (0, 0, 0));
    assert_eq!(entry(1), (256, 128, 128));
    assert_eq!(entry(2), (512, 256, 257));
    let mut raw = [0u8; 8];
    raw.copy_from_slice(&bytes[24..32]);
    assert_eq!(u64::from_le_bytes(raw), 259);

    // Encoder rejections: no partial output, and input is never sorted/repaired.
    assert_corrupt(
        encode_doc_id_postings_block(4, &[], &limits).expect_err("empty"),
        DOCS_CONTEXT,
        "empty term postings",
    );
    match encode_doc_id_postings_block(4, &[0, 0], &limits).expect_err("duplicate") {
        crate::segment::SegmentError::NonMonotoneDocId { previous, next } => {
            assert_eq!((previous, next), (0, 0));
        }
        other => panic!("expected NonMonotoneDocId, got {other:?}"),
    }
    match encode_doc_id_postings_block(4, &[2, 1], &limits).expect_err("decreasing") {
        crate::segment::SegmentError::NonMonotoneDocId { previous, next } => {
            assert_eq!((previous, next), (2, 1));
        }
        other => panic!("expected NonMonotoneDocId, got {other:?}"),
    }
    assert_corrupt(
        encode_doc_id_postings_block(2, &[2], &limits).expect_err("out of range"),
        "document-only postings",
        "doc id out of range",
    );
    assert_corrupt(
        encode_doc_id_postings_block(1, &[0, 1], &limits).expect_err("count above N"),
        "document-only postings",
        "posting count exceeds segment doc count",
    );

    // Global strict ordering at every block restart. A healthy b+1 list encodes
    // and round-trips; each mutation is a fresh copy of that healthy vector.
    for boundary in [128usize, 256] {
        let ids: Vec<u64> = (0..=boundary as u64).collect();
        let segment_docs = boundary as u64 + 1;
        let healthy = encode_doc_id_postings_block(segment_docs, &ids, &limits)
            .unwrap_or_else(|error| panic!("healthy boundary {boundary}: {error:?}"));
        let mut decoder =
            super::docs_postings::DocIdPostingsDecoder::new(&healthy, segment_docs, &limits)
                .expect("healthy decode");
        let mut decoded = Vec::new();
        while let Some(id) = decoder
            .next_with(&crate::analysis::NeverCancel)
            .expect("healthy next")
        {
            decoded.push(id);
        }
        assert_eq!(decoded, ids);
        assert!(
            decoder
                .next_with(&crate::analysis::NeverCancel)
                .expect("healthy eof")
                .is_none()
        );

        for (label, replacement, previous) in [
            ("equal", ids[boundary - 1], ids[boundary - 1]),
            ("lower", ids[boundary - 1] - 1, ids[boundary - 1]),
        ] {
            let mut mutated = ids.clone();
            mutated[boundary] = replacement;
            match encode_doc_id_postings_block(segment_docs, &mutated, &limits) {
                Err(crate::segment::SegmentError::NonMonotoneDocId {
                    previous: actual_previous,
                    next,
                }) => {
                    assert_eq!(
                        (actual_previous, next),
                        (previous, replacement),
                        "ordinal {boundary} {label}"
                    );
                }
                other => {
                    panic!("ordinal {boundary} {label}: expected NonMonotoneDocId, got {other:?}")
                }
            }
        }
    }

    // Bounded checked-size-overflow witness: a raw blocked header with an
    // impossible stream length, no appended body.
    let overflow_header = raw_blocked(129, 2, u64::MAX, &[], &[], 0, 128, 0);
    assert_corrupt(
        super::docs_postings::DocIdPostingsDecoder::new(&overflow_header, 129, &limits)
            .expect_err("length overflow"),
        DOCS_CONTEXT,
        "length overflow",
    );

    // Short/blocked count canonicality and blocked geometry are rejected at open.
    let short = encode_doc_id_postings_block(3, &[0, 2], &limits).expect("encode");
    let mut noncanonical_short = short.clone();
    noncanonical_short[2] = 1; // declared count 1 under marker 9
    assert_corrupt(
        super::docs_postings::DocIdPostingsDecoder::new(&noncanonical_short, 3, &limits)
            .expect_err("noncanonical short"),
        DOCS_CONTEXT,
        "noncanonical compact posting count",
    );
    // Marker 9 count 1 and count 129 are noncanonical independently of N.
    assert_compact_open(&[9, 1, 1, 0], 129, "noncanonical compact posting count");
    let mut count_129 = vec![9u8, 1];
    count_129.push(0x81);
    count_129.push(0x01);
    count_129.push(0);
    assert_compact_open(&count_129, 129, "noncanonical compact posting count");
    let blocked = encode_doc_id_postings_block(258, &ids_for(129), &limits).expect("encode");
    let mut noncanonical_blocked = blocked.clone();
    noncanonical_blocked[16..24].copy_from_slice(&128u64.to_le_bytes());
    noncanonical_blocked[8..12].copy_from_slice(&1u32.to_le_bytes());
    assert_corrupt(
        super::docs_postings::DocIdPostingsDecoder::new(&noncanonical_blocked, 258, &limits)
            .expect_err("noncanonical blocked"),
        DOCS_CONTEXT,
        "noncanonical blocked posting count",
    );
}

/// Raw compact payload with the exact supplied bytes and no body.
fn assert_compact_open(bytes: &[u8], segment_docs: u64, detail: &str) {
    assert_corrupt(
        super::docs_postings::DocIdPostingsDecoder::new(
            bytes,
            segment_docs,
            &SegmentLimits::default(),
        )
        .expect_err(detail),
        DOCS_CONTEXT,
        detail,
    );
}

fn ids_for(count: usize) -> Vec<u64> {
    (0..count as u64).map(|index| index * 2).collect()
}

// ---------------------------------------------------------------------------
// F04 — exact document-only corruption table
// ---------------------------------------------------------------------------

/// Build a raw blocked payload with fully caller-controlled header fields.
#[allow(clippy::too_many_arguments)]
fn raw_blocked(
    count: u64,
    block_count: u32,
    stream_len: u64,
    stream: &[u8],
    directory: &[u8],
    flags: u16,
    block_docs: u32,
    reserved: u32,
) -> Vec<u8> {
    let mut out = Vec::new();
    out.push(10);
    out.push(1);
    out.extend_from_slice(&flags.to_le_bytes());
    out.extend_from_slice(&block_docs.to_le_bytes());
    out.extend_from_slice(&block_count.to_le_bytes());
    out.extend_from_slice(&reserved.to_le_bytes());
    out.extend_from_slice(&count.to_le_bytes());
    out.extend_from_slice(&stream_len.to_le_bytes());
    out.extend_from_slice(stream);
    out.extend_from_slice(directory);
    out
}

fn raw_short(count: u64, stream_len: u64, stream: &[u8]) -> Vec<u8> {
    let mut out = vec![9, 1];
    // Canonical unsigned LEB128 for the two declared counts.
    let write_varint = |out: &mut Vec<u8>, mut value: u64| {
        loop {
            let byte = (value & 0x7f) as u8;
            value >>= 7;
            if value == 0 {
                out.push(byte);
                return;
            }
            out.push(byte | 0x80);
        }
    };
    write_varint(&mut out, count);
    write_varint(&mut out, stream_len);
    out.extend_from_slice(stream);
    out
}

fn decode_err(
    bytes: &[u8],
    segment_docs: u64,
    limits: &SegmentLimits,
) -> crate::segment::SegmentError {
    match super::docs_postings::DocIdPostingsDecoder::new(bytes, segment_docs, limits) {
        Ok(_) => panic!("expected the payload to be rejected"),
        Err(error) => error,
    }
}

#[test]
fn perf07e_f04_docs_corruption_and_terminal_validation() {
    let limits = SegmentLimits::default();

    // Open-phase checks, each with exactly one altered condition.
    assert_corrupt(
        decode_err(&[7, 1, 1, 0], 4, &limits),
        DOCS_CONTEXT,
        "invalid occurrence marker",
    );
    let good = encode_doc_id_postings_block(3, &[0, 2], &limits).expect("encode");
    let mut bad_version = good.clone();
    bad_version[1] = 2;
    assert_corrupt(
        decode_err(&bad_version, 3, &limits),
        DOCS_CONTEXT,
        "unsupported payload version",
    );
    let mut short_count_low = good.clone();
    short_count_low[2] = 1;
    assert_corrupt(
        decode_err(&short_count_low, 3, &limits),
        DOCS_CONTEXT,
        "noncanonical compact posting count",
    );

    let blocked_ids: Vec<u64> = (0..129u64).map(|index| index * 2).collect();
    let blocked = encode_doc_id_postings_block(258, &blocked_ids, &limits).expect("encode");
    let blocked_stream = &blocked[32..162];
    let blocked_directory = &blocked[162..];

    // Nonzero flags.
    let payload = raw_blocked(129, 2, 130, blocked_stream, blocked_directory, 1, 128, 0);
    match decode_err(&payload, 258, &limits) {
        crate::segment::SegmentError::UnknownFlags { context, flags } => {
            assert_eq!(context, DOCS_CONTEXT);
            assert_eq!(flags, 1);
        }
        other => panic!("expected UnknownFlags, got {other:?}"),
    }
    // Nonzero reserved.
    let payload = raw_blocked(129, 2, 130, blocked_stream, blocked_directory, 0, 128, 1);
    assert_corrupt(
        decode_err(&payload, 258, &limits),
        DOCS_CONTEXT,
        "reserved field nonzero",
    );
    // Wrong block_docs.
    let payload = raw_blocked(129, 2, 130, blocked_stream, blocked_directory, 0, 64, 0);
    assert_corrupt(
        decode_err(&payload, 258, &limits),
        DOCS_CONTEXT,
        "invalid block_docs",
    );
    // Blocked count at or below the short maximum.
    let payload = raw_blocked(128, 2, 130, blocked_stream, blocked_directory, 0, 128, 0);
    assert_corrupt(
        decode_err(&payload, 258, &limits),
        DOCS_CONTEXT,
        "noncanonical blocked posting count",
    );
    // Count above the fixed per-term maximum, with N equal to the requested count.
    let requested = (1u64 << 32) + 1;
    let payload = raw_blocked(requested, 1, 0, &[], &[], 0, 128, 0);
    match decode_err(&payload, requested, &limits) {
        crate::segment::SegmentError::LimitExceeded { limit, requested } => {
            assert_eq!(limit, 1u64 << 32);
            assert_eq!(requested, (1u64 << 32) + 1);
        }
        other => panic!("expected LimitExceeded, got {other:?}"),
    }
    // Count above the segment document count.
    let payload = raw_blocked(129, 2, 130, blocked_stream, blocked_directory, 0, 128, 0);
    assert_corrupt(
        decode_err(&payload, 64, &limits),
        DOCS_CONTEXT,
        "posting count exceeds segment doc count",
    );
    // Wrong block count.
    let payload = raw_blocked(129, 1, 130, blocked_stream, blocked_directory, 0, 128, 0);
    assert_corrupt(
        decode_err(&payload, 258, &limits),
        DOCS_CONTEXT,
        "block count mismatch",
    );
    // Declared stream shorter than one byte per posting.
    let payload = raw_blocked(129, 2, 1, &[0], blocked_directory, 0, 128, 0);
    assert_corrupt(
        decode_err(&payload, 258, &limits),
        DOCS_CONTEXT,
        "doc stream too short",
    );
    // Checked length overflow.
    let payload = raw_blocked(
        129,
        2,
        u64::MAX,
        blocked_stream,
        blocked_directory,
        0,
        128,
        0,
    );
    assert_corrupt(
        decode_err(&payload, 258, &limits),
        DOCS_CONTEXT,
        "length overflow",
    );
    // Declared extent differs from the exact supplied slice.
    let mut extra = blocked.clone();
    extra.push(0);
    assert_corrupt(
        decode_err(&extra, 258, &limits),
        DOCS_CONTEXT,
        "extent length mismatch",
    );

    // Directory checks on the pristine n=129 fixture.
    let directory_start = blocked.len() - 48;
    let mutate_directory = |entry: usize, field: usize, value: u64| {
        let mut bytes = blocked.clone();
        let base = directory_start + entry * 24 + field * 8;
        bytes[base..base + 8].copy_from_slice(&value.to_le_bytes());
        bytes
    };
    assert_corrupt(
        decode_err(&mutate_directory(0, 1, 1), 258, &limits),
        DOCS_CONTEXT,
        "block ordinal mismatch",
    );
    assert_corrupt(
        decode_err(&mutate_directory(1, 0, 300), 258, &limits),
        DOCS_CONTEXT,
        "block first doc id out of range",
    );
    assert_corrupt(
        decode_err(&mutate_directory(0, 2, 1), 258, &limits),
        DOCS_CONTEXT,
        "block doc offset not canonical",
    );
    assert_corrupt(
        decode_err(&mutate_directory(1, 0, 0), 258, &limits),
        DOCS_CONTEXT,
        "block first doc id not ascending",
    );
    assert_corrupt(
        decode_err(&mutate_directory(1, 2, 0), 258, &limits),
        DOCS_CONTEXT,
        "block doc offset not ascending",
    );
    assert_corrupt(
        decode_err(&mutate_directory(1, 2, 130), 258, &limits),
        DOCS_CONTEXT,
        "block doc offset out of range",
    );

    // Traversal-phase checks: the directory validates, the actual stream does
    // not. Every row runs through the real public document-ID facade so the
    // first error, the cleared current id and the latch schedule are all pinned
    // on the accessor a caller actually uses.
    let step2_prefix = ids_prefix_step2(128);
    let mut mismatched_offset = blocked.clone();
    mismatched_offset[directory_start + 24 + 16..directory_start + 24 + 24]
        .copy_from_slice(&129u64.to_le_bytes());
    assert_facade_latch(
        &mismatched_offset,
        258,
        &limits,
        &step2_prefix,
        Expect::Corrupt("block doc offset mismatch"),
        255,
    );
    let mut mismatched_first = blocked.clone();
    mismatched_first[directory_start + 24..directory_start + 32]
        .copy_from_slice(&257u64.to_le_bytes());
    assert_facade_latch(
        &mismatched_first,
        258,
        &limits,
        &step2_prefix,
        Expect::Corrupt("block first doc id mismatch"),
        255,
    );

    // Zero delta inside a block.
    let mut zero_delta = good.clone();
    zero_delta[5] = 0;
    assert_facade_latch(&zero_delta, 3, &limits, &[0], Expect::NonMonotone(0, 0), 1);
    // Non-ascending block boundary.
    let mut descending_boundary = blocked.clone();
    descending_boundary[160] = 0xfe; // block1 absolute 256 -> 254 at the same width
    descending_boundary[161] = 0x01;
    descending_boundary[directory_start + 24..directory_start + 32]
        .copy_from_slice(&254u64.to_le_bytes());
    assert_facade_latch(
        &descending_boundary,
        258,
        &limits,
        &step2_prefix,
        Expect::NonMonotone(254, 254),
        255,
    );
    // Checked doc-id overflow.
    let overflow_stream = {
        let mut stream = Vec::new();
        let write = |mut value: u64, out: &mut Vec<u8>| loop {
            let byte = (value & 0x7f) as u8;
            value >>= 7;
            if value == 0 {
                out.push(byte);
                return;
            }
            out.push(byte | 0x80);
        };
        write(u64::MAX - 1, &mut stream);
        write(10, &mut stream);
        stream
    };
    let payload = raw_short(2, overflow_stream.len() as u64, &overflow_stream);
    assert_facade_latch(
        &payload,
        u64::MAX,
        &limits,
        &[u64::MAX - 1],
        Expect::Corrupt("doc id overflow"),
        u64::MAX,
    );
    // Decoded id outside the segment document count.
    assert_facade_latch(
        &good,
        2,
        &limits,
        &[0],
        Expect::Corrupt("doc id out of range"),
        1,
    );
    // Overlong varint.
    let overlong = raw_short(
        2,
        12,
        &[
            0, 0x80, 0x80, 0x80, 0x80, 0x80, 0x80, 0x80, 0x80, 0x80, 0x80, 0x00,
        ],
    );
    assert_facade_latch(
        &overlong,
        1024,
        &limits,
        &[0],
        Expect::InvalidVarint("document-only doc id"),
        1,
    );
    // Extra document-stream byte after the declared count fails at terminal EOF.
    let trailing = raw_short(2, 3, &[0, 2, 9]);
    assert_facade_latch(
        &trailing,
        1024,
        &limits,
        &[0, 2],
        Expect::Corrupt("doc stream trailing bytes"),
        3,
    );
    // Truncated primitive reads keep the existing variant and bounded context.
    match decode_err(&[9, 1], 4, &limits) {
        crate::segment::SegmentError::Truncated { context, .. } => {
            assert_eq!(context, "document-only count");
        }
        other => panic!("expected Truncated, got {other:?}"),
    }

    // ---------------------------------------------------------------------
    // Bounded paired-fault headers: the semantic decision precedes extent
    // validation, so header-only bytes are intentional.
    // ---------------------------------------------------------------------
    #[allow(clippy::type_complexity)]
    let paired: [(u64, u16, u32, u32, u32, u64, u64, &str); 4] = [
        (
            128,
            1,
            64,
            0,
            1,
            0,
            128,
            "noncanonical blocked posting count",
        ),
        (
            129,
            1,
            64,
            0,
            1,
            0,
            128,
            "posting count exceeds segment doc count",
        ),
        (129, 0, 64, 0, 1, 0, 129, "reserved field nonzero"),
        (129, 0, 128, 1, 0, u64::MAX, 129, "block count mismatch"),
    ];
    for (count, flags, block_docs, block_count, reserved, stream_len, n, detail) in paired {
        let payload = raw_blocked(
            count,
            block_count,
            stream_len,
            &[],
            &[],
            flags,
            block_docs,
            reserved,
        );
        assert_corrupt(decode_err(&payload, n, &limits), DOCS_CONTEXT, detail);
    }
    // Fixed per-term maximum precedes every blocked-header field check.
    let requested = (1u64 << 32) + 1;
    let payload = raw_blocked(requested, 0, 0, &[], &[], 1, 64, 1);
    match decode_err(&payload, requested, &limits) {
        crate::segment::SegmentError::LimitExceeded {
            limit,
            requested: got,
        } => {
            assert_eq!(limit, 1u64 << 32);
            assert_eq!(got, (1u64 << 32) + 1);
        }
        other => panic!("PF02: expected LimitExceeded, got {other:?}"),
    }
    // PF04: nonzero flags paired with nonzero reserved and invalid block_docs; the
    // semantic order must report flags first even though the extent is absent.
    let payload = raw_blocked(129, 0, 0, &[], &[], 1, 64, 1);
    match decode_err(&payload, 129, &limits) {
        crate::segment::SegmentError::UnknownFlags { context, flags } => {
            assert_eq!(context, DOCS_CONTEXT);
            assert_eq!(flags, 1);
        }
        other => panic!("PF04: expected UnknownFlags, got {other:?}"),
    }
    // PF06: valid flags/reserved with an invalid block_docs and block_count 0, so
    // a validator that checked block count first would not pass this row.
    let payload = raw_blocked(129, 0, 0, &[], &[], 0, 64, 0);
    assert_corrupt(
        decode_err(&payload, 129, &limits),
        DOCS_CONTEXT,
        "invalid block_docs",
    );
    // PF09: block count is correct but the declared stream length would overflow
    // the checked total, so the arithmetic check must precede the minimum-stream
    // comparison.
    let payload = raw_blocked(129, 2, u64::MAX, &[], &[], 0, 128, 0);
    assert_corrupt(
        decode_err(&payload, 129, &limits),
        DOCS_CONTEXT,
        "length overflow",
    );
    // Paired single-fault siblings preserved: a populated payload with only bad
    // flags, and one with only a wrong block_docs.
    let payload = raw_blocked(129, 2, 130, blocked_stream, blocked_directory, 1, 128, 0);
    match decode_err(&payload, 129, &limits) {
        crate::segment::SegmentError::UnknownFlags { context, flags } => {
            assert_eq!(context, DOCS_CONTEXT);
            assert_eq!(flags, 1);
        }
        other => panic!("flags-only control: expected UnknownFlags, got {other:?}"),
    }
    let payload = raw_blocked(129, 2, 130, blocked_stream, blocked_directory, 0, 64, 0);
    assert_corrupt(
        decode_err(&payload, 129, &limits),
        DOCS_CONTEXT,
        "invalid block_docs",
    );
    // Declared total 5 versus supplied 4 precedes the minimum-stream check.
    assert_compact_open(&[9, 1, 2, 1], 2, "extent length mismatch");
    // Exact extent with a one-byte stream reaches the minimum-stream check.
    let mut one_byte_stream = vec![0u8];
    one_byte_stream.extend_from_slice(&[0u8; 48]);
    let payload = raw_blocked(129, 2, 1, &[0], &one_byte_stream[1..], 0, 128, 0);
    assert_corrupt(
        decode_err(&payload, 129, &limits),
        DOCS_CONTEXT,
        "doc stream too short",
    );
    // Marker canonicality precedes the segment-count check.
    assert_compact_open(&[9, 1, 1, 0], 0, "noncanonical compact posting count");
    let overlong_count = (1u64 << 32) + 1;
    let payload = raw_short(overlong_count, 0, &[]);
    assert_corrupt(
        decode_err(&payload, overlong_count, &limits),
        DOCS_CONTEXT,
        "noncanonical compact posting count",
    );

    // ---------------------------------------------------------------------
    // Truncated primitive reads keep their bounded contexts.
    // ---------------------------------------------------------------------
    let assert_truncated =
        |bytes: &[u8], n: u64, context: &str, needed: u64, available: u64| match decode_err(
            bytes, n, &limits,
        ) {
            crate::segment::SegmentError::Truncated {
                context: actual_context,
                needed: actual_needed,
                available: actual_available,
            } => {
                assert_eq!(actual_context, context);
                assert_eq!(actual_needed, needed);
                assert_eq!(actual_available, available);
            }
            other => panic!("expected Truncated({context}), got {other:?}"),
        };
    assert_truncated(&[], 1, "document-only marker", 1, 0);
    assert_truncated(&[8], 1, "document-only version", 1, 0);
    assert_truncated(&[10, 1, 0], 129, "document-only header", 2, 1);
    assert_truncated(&[9, 1], 2, "document-only count", 1, 0);
    assert_truncated(&blocked[..16], 129, "document-only count", 8, 0);
    assert_truncated(&[9, 1, 2], 2, "document-only stream length", 1, 0);
    assert_truncated(&blocked[..24], 129, "document-only stream length", 8, 0);

    // ---------------------------------------------------------------------
    // Original blocked stream controls on the pristine n=129 even-ID fixture.
    // ---------------------------------------------------------------------
    assert_eq!(blocked.len(), 210);
    assert_eq!(blocked_stream.len(), 130);

    // C-block-order: the final delta of block 0 becomes 4, so block 1 restarts at
    // 256 after a previous value of 256.
    let mut block_order = blocked.clone();
    block_order[159] = 4;
    assert_facade_latch(
        &block_order,
        258,
        &limits,
        &ids_prefix_step2(127)
            .into_iter()
            .chain([256])
            .collect::<Vec<_>>(),
        Expect::NonMonotone(256, 256),
        257,
    );

    // C-block-first: block 1's absolute id becomes 257 while the directory still
    // declares 256.
    let mut block_first = blocked.clone();
    block_first[160] = 0x81;
    block_first[161] = 0x02;
    assert_facade_latch(
        &block_first,
        258,
        &limits,
        &ids_prefix_step2(128),
        Expect::Corrupt("block first doc id mismatch"),
        256,
    );

    // C-block-offset: block 0's final delta widens to 128 (two bytes), the
    // declared stream grows to 131, and the directory keeps its 128 offset.
    let mut block_offset = Vec::new();
    block_offset.extend_from_slice(&blocked[..159]);
    block_offset.push(0x80);
    block_offset.push(0x01);
    block_offset.extend_from_slice(&blocked[160..]);
    block_offset[24..32].copy_from_slice(&131u64.to_le_bytes());
    assert_facade_latch(
        &block_offset,
        512,
        &limits,
        &ids_prefix_step2(127)
            .into_iter()
            .chain([380])
            .collect::<Vec<_>>(),
        Expect::Corrupt("block doc offset mismatch"),
        381,
    );

    // ---------------------------------------------------------------------
    // Required public-facade failure and post-error schedule.
    // ---------------------------------------------------------------------
    let entry_limits = SegmentLimits::default().with_max_decoded_entries(1);
    assert_facade_latch(
        &[9, 1, 2, 2, 0, 0],
        3,
        &limits,
        &[0],
        Expect::NonMonotone(0, 0),
        1,
    );
    assert_facade_latch(
        &[9, 1, 2, 2, 0, 2],
        3,
        &entry_limits,
        &[0],
        Expect::LimitExceeded(1, 2),
        1,
    );
    assert_facade_latch(
        &[9, 1, 2, 3, 0, 2, 9],
        3,
        &limits,
        &[0, 2],
        Expect::Corrupt("doc stream trailing bytes"),
        3,
    );
}

// ---------------------------------------------------------------------------
// F07 — manifest feature correspondence
// ---------------------------------------------------------------------------

fn reduced_codec() -> crate::segment::CodecSchema {
    let registry = AnalyzerRegistry::builtin();
    let schema = text_schema("t", PostingsDetail::Docs);
    let bindings =
        crate::analysis::SchemaAnalyzerBindings::resolve(&schema, &registry).expect("bindings");
    crate::segment::CodecSchema::from_contract(&schema, &bindings).expect("codec")
}

fn default_codec() -> crate::segment::CodecSchema {
    let registry = AnalyzerRegistry::builtin();
    let schema = text_schema("t", PostingsDetail::Positions);
    let bindings =
        crate::analysis::SchemaAnalyzerBindings::resolve(&schema, &registry).expect("bindings");
    crate::segment::CodecSchema::from_contract(&schema, &bindings).expect("codec")
}

fn encode_features(out: &mut Vec<u8>, features: &[(u16, u16)]) {
    out.extend_from_slice(&(features.len() as u32).to_le_bytes());
    for (id, version) in features {
        out.extend_from_slice(&id.to_le_bytes());
        out.extend_from_slice(&version.to_le_bytes());
    }
}

/// Hand-build a manifest payload with fully caller-controlled feature lists.
fn manifest_payload(
    schema: &crate::segment::CodecSchema,
    required: &[(u16, u16)],
    optional: &[(u16, u16)],
    references: &[Vec<u8>],
) -> Vec<u8> {
    let schema_bytes = schema.encode().expect("schema encode");
    let mut payload = Vec::new();
    payload.extend_from_slice(&1u16.to_le_bytes());
    payload.extend_from_slice(&(schema_bytes.len() as u32).to_le_bytes());
    payload.extend_from_slice(&schema_bytes);
    payload.extend_from_slice(&(references.len() as u32).to_le_bytes());
    for reference in references {
        payload.extend_from_slice(reference);
    }
    encode_features(&mut payload, required);
    encode_features(&mut payload, optional);
    payload
}

/// Hand-build one segment reference with caller-controlled required features.
fn manifest_reference(required: &[(u16, u16)]) -> Vec<u8> {
    let mut out = Vec::new();
    let push_str = |out: &mut Vec<u8>, value: &str| {
        out.extend_from_slice(&(value.len() as u16).to_le_bytes());
        out.extend_from_slice(value.as_bytes());
    };
    push_str(&mut out, "seg-0001");
    push_str(&mut out, "segments/seg-0001.qseg");
    out.push(0); // content algorithm
    out.extend_from_slice(&64u64.to_le_bytes());
    out.extend_from_slice(&[7u8; 32]);
    out.push(0); // no time bounds
    encode_features(&mut out, required);
    encode_features(&mut out, &[]);
    out
}

fn manifest_container(
    outer_required: &[(u16, u16)],
    outer_optional: &[(u16, u16)],
    payload: Vec<u8>,
) -> Vec<u8> {
    let mut builder = ContainerBuilder::new(ContainerKind::Manifest, 0);
    for (id, version) in outer_required {
        builder.require_feature(*id, *version);
    }
    for (id, version) in outer_optional {
        builder.optional_feature(*id, *version);
    }
    builder.section(SectionKind::Manifest, 0, 0, payload);
    builder.build().expect("manifest container")
}

fn manifest_err(bytes: &[u8]) -> crate::segment::SegmentError {
    match crate::segment::Manifest::decode(bytes, &SegmentLimits::default()) {
        Ok(_) => panic!("expected the manifest to be rejected"),
        Err(error) => error,
    }
}

fn assert_invalid_manifest_detail(error: crate::segment::SegmentError, detail: &str) {
    match error {
        crate::segment::SegmentError::InvalidManifest { detail: actual } => {
            assert_eq!(actual, detail);
        }
        other => panic!("expected InvalidManifest({detail}), got {other:?}"),
    }
}

#[test]
fn perf07e_f07_manifest_feature_correspondence() {
    const E: u16 = crate::segment::format::FEATURE_FIELD_POSTINGS_DETAIL;
    const STATE: u16 = crate::segment::format::FEATURE_MUTATION_STATE;

    // A valid default manifest keeps payload version 1 and its exact bytes.
    let default = crate::segment::Manifest {
        schema: default_codec(),
        segments: Vec::new(),
        required_features: vec![(STATE, 1)],
        optional_features: Vec::new(),
        mutation_state: Some(crate::segment::MutationStateRef {
            object_key: "state/x.qms".to_owned(),
            content_length: 8,
            content_digest: [3u8; 32],
        }),
    };
    let encoded = default.encode().expect("default manifest");
    let decoded = crate::segment::Manifest::decode(&encoded, &SegmentLimits::default())
        .expect("default decode");
    assert_eq!(decoded.schema, default.schema);
    assert_eq!(decoded.required_features, default.required_features);
    assert!(!decoded.required_features.iter().any(|(id, _)| *id == E));

    // A reduced manifest declares E and round-trips, including zero segments.
    let reduced = crate::segment::Manifest {
        schema: reduced_codec(),
        segments: Vec::new(),
        required_features: vec![(STATE, 1), (E, 1)],
        optional_features: Vec::new(),
        mutation_state: Some(crate::segment::MutationStateRef {
            object_key: "state/y.qms".to_owned(),
            content_length: 8,
            content_digest: [4u8; 32],
        }),
    };
    let encoded = reduced.encode().expect("reduced manifest");
    let decoded = crate::segment::Manifest::decode(&encoded, &SegmentLimits::default())
        .expect("reduced decode");
    assert_eq!(decoded.required_features, reduced.required_features);

    // Encode rejects a schema/feature disagreement in both directions.
    let mut missing = reduced.clone();
    missing.required_features = vec![(STATE, 1)];
    assert_invalid_manifest_detail(
        missing.encode().expect_err("schema/feature disagreement"),
        "schema and postings-detail feature disagree",
    );
    let mut extra = default.clone();
    extra.required_features = vec![(STATE, 1), (E, 1)];
    assert_invalid_manifest_detail(
        extra.encode().expect_err("default schema with E"),
        "schema and postings-detail feature disagree",
    );

    // Encode and decode reject a segment reference whose E bit disagrees.
    let mut reference = manifest_reference(&[]);
    let reference_bytes = std::mem::take(&mut reference);
    let with_bad_ref = crate::segment::Manifest {
        schema: reduced_codec(),
        segments: vec![crate::segment::ManifestSegmentRef {
            segment_id: "seg-0001".to_owned(),
            object_key: "segments/seg-0001.qseg".to_owned(),
            content_algorithm: 0,
            content_length: 64,
            content_digest: [7u8; 32],
            time_bounds: None,
            required_features: Vec::new(),
            optional_features: Vec::new(),
        }],
        required_features: vec![(STATE, 1), (E, 1)],
        optional_features: Vec::new(),
        mutation_state: Some(crate::segment::MutationStateRef {
            object_key: "state/z.qms".to_owned(),
            content_length: 8,
            content_digest: [5u8; 32],
        }),
    };
    assert_invalid_manifest_detail(
        with_bad_ref.encode().expect_err("reference missing E"),
        "segment reference postings-detail feature disagrees with schema",
    );

    // Decode: the outer container copy is checked against the decoded schema.
    let payload = manifest_payload(
        &reduced_codec(),
        &[(E, 1)],
        &[],
        std::slice::from_ref(&reference_bytes),
    );
    let bytes = manifest_container(&[(E, 1)], &[], payload.clone());
    assert_invalid_manifest_detail(
        manifest_err(&bytes),
        "segment reference postings-detail feature disagrees with schema",
    );

    // Decode: reduced schema, payload carries E, outer copy does not.
    let payload = manifest_payload(&reduced_codec(), &[(E, 1)], &[], &[]);
    let bytes = manifest_container(&[], &[], payload);
    assert_invalid_manifest_detail(
        manifest_err(&bytes),
        "schema and postings-detail feature disagree",
    );
    // Decode: outer copy carries E, embedded copy does not. Both copies are
    // independently required, so neither substitutes for the other.
    let payload = manifest_payload(&reduced_codec(), &[], &[], &[]);
    let bytes = manifest_container(&[(E, 1)], &[], payload);
    assert_invalid_manifest_detail(
        manifest_err(&bytes),
        "schema and postings-detail feature disagree",
    );
    // Decode: E declared only as an optional feature.
    let payload = manifest_payload(&reduced_codec(), &[], &[(E, 1)], &[]);
    let bytes = manifest_container(&[], &[(E, 1)], payload);
    assert_invalid_manifest_detail(
        manifest_err(&bytes),
        "schema and postings-detail feature disagree",
    );
    // Decode: a default schema with E required by the outer copy.
    let payload = manifest_payload(&default_codec(), &[], &[], &[]);
    let bytes = manifest_container(&[(E, 1)], &[], payload);
    assert_invalid_manifest_detail(
        manifest_err(&bytes),
        "schema and postings-detail feature disagree",
    );
    // Decode: an unknown required E version is rejected by feature negotiation
    // before payload interpretation.
    let payload = manifest_payload(&reduced_codec(), &[(E, 2)], &[], &[]);
    let bytes = manifest_container(&[(E, 2)], &[], payload);
    match manifest_err(&bytes) {
        crate::segment::SegmentError::UnsupportedFeature {
            feature_id,
            version,
        } => {
            assert_eq!(feature_id, E);
            assert_eq!(version, 2);
        }
        other => panic!("expected UnsupportedFeature, got {other:?}"),
    }
}

// ---------------------------------------------------------------------------
// W01 — writer omission, true norms and complete values
// ---------------------------------------------------------------------------

#[test]
fn perf07e_w01_writer_omission_norms_and_values() {
    let limits = SegmentLimits::default();

    // ---- Text Multi corpus U. ----
    /// `(doc_id, occurrence tuples)`.
    type OccurrenceRows = Vec<(u64, Vec<(u64, u64, u64, u64, u64)>)>;
    struct Corpus {
        label: &'static str,
        values: Vec<FieldValues>,
        alpha_occurrences: OccurrenceRows,
        beta_occurrences: OccurrenceRows,
        gamma_occurrences: OccurrenceRows,
    }
    let text_corpus = Corpus {
        label: "text",
        values: vec![
            FieldValues::Multi(vec![FieldValue::Text("alpha alpha beta".to_owned())]),
            FieldValues::Multi(vec![FieldValue::Text("alpha gamma".to_owned())]),
            FieldValues::Multi(vec![FieldValue::Text("beta gamma gamma".to_owned())]),
            FieldValues::Multi(vec![
                FieldValue::Text("alpha beta".to_owned()),
                FieldValue::Text("gamma alpha".to_owned()),
            ]),
            FieldValues::Absent,
            FieldValues::Empty,
        ],
        alpha_occurrences: vec![
            (0, vec![(0, 1, 0, 0, 5), (1, 1, 0, 6, 11)]),
            (1, vec![(0, 1, 0, 0, 5)]),
            (3, vec![(0, 1, 0, 0, 5), (102, 1, 1, 6, 11)]),
        ],
        beta_occurrences: vec![
            (0, vec![(2, 1, 0, 12, 16)]),
            (2, vec![(0, 1, 0, 0, 4)]),
            (3, vec![(1, 1, 0, 6, 10)]),
        ],
        gamma_occurrences: vec![
            (1, vec![(1, 1, 0, 6, 11)]),
            (2, vec![(1, 1, 0, 5, 10), (2, 1, 0, 11, 16)]),
            (3, vec![(101, 1, 1, 0, 5)]),
        ],
    };
    let keyword_corpus = Corpus {
        label: "keyword",
        values: vec![
            FieldValues::Multi(vec![
                FieldValue::Keyword("alpha".to_owned()),
                FieldValue::Keyword("alpha".to_owned()),
                FieldValue::Keyword("beta".to_owned()),
            ]),
            FieldValues::Multi(vec![
                FieldValue::Keyword("alpha".to_owned()),
                FieldValue::Keyword("gamma".to_owned()),
            ]),
            FieldValues::Multi(vec![
                FieldValue::Keyword("beta".to_owned()),
                FieldValue::Keyword("gamma".to_owned()),
                FieldValue::Keyword("gamma".to_owned()),
            ]),
            FieldValues::Multi(vec![
                FieldValue::Keyword("alpha".to_owned()),
                FieldValue::Keyword("beta".to_owned()),
                FieldValue::Keyword("gamma".to_owned()),
                FieldValue::Keyword("alpha".to_owned()),
            ]),
            FieldValues::Absent,
            FieldValues::Empty,
        ],
        alpha_occurrences: vec![
            (0, vec![(0, 1, 0, 0, 5), (100, 1, 1, 0, 5)]),
            (1, vec![(0, 1, 0, 0, 5)]),
            (3, vec![(0, 1, 0, 0, 5), (300, 1, 3, 0, 5)]),
        ],
        beta_occurrences: vec![
            (0, vec![(200, 1, 2, 0, 4)]),
            (2, vec![(0, 1, 0, 0, 4)]),
            (3, vec![(100, 1, 1, 0, 4)]),
        ],
        gamma_occurrences: vec![
            (1, vec![(100, 1, 1, 0, 5)]),
            (2, vec![(100, 1, 1, 0, 5), (200, 1, 2, 0, 5)]),
            (3, vec![(200, 1, 2, 0, 5)]),
        ],
    };
    for corpus in [&text_corpus, &keyword_corpus] {
        for detail in [
            PostingsDetail::Docs,
            PostingsDetail::DocsAndFreqs,
            PostingsDetail::Positions,
        ] {
            let built = build_corpus(corpus.label, corpus.values.clone(), detail);
            let reader = SegmentReader::open(built.bytes, limits).expect("open");
            // Stored values and both projection views for the six-document corpus.
            let contract = if corpus.label == "keyword" {
                keyword_schema(detail)
            } else {
                unit_schema_with(detail)
            };
            let fields_plan = crate::search::ProjectionPlan::compile(
                &crate::contract::Projection::Fields(vec![
                    "d".to_owned(),
                    "f".to_owned(),
                    "n".to_owned(),
                    "p".to_owned(),
                ]),
                &contract,
            )
            .expect("fields projection");
            let source_plan = crate::search::ProjectionPlan::compile(
                &crate::contract::Projection::Source,
                &contract,
            )
            .expect("source projection");
            let d_id = reader.schema().field_id("d").expect("d");
            let f_id = reader.schema().field_id("f").expect("f");
            let n_id = reader.schema().field_id("n").expect("n");
            let p_id = reader.schema().field_id("p").expect("p");
            for (index, state) in corpus.values.iter().enumerate() {
                let record = reader.stored_doc(index as u64).expect("stored record");
                let expected_key =
                    DocumentKey::new(format!("{}", (b'a' + index as u8) as char)).expect("key");
                assert_eq!(record.key, expected_key, "{} stored key", corpus.label);
                assert_eq!(record.get(d_id), state.clone(), "{} stored d", corpus.label);
                assert_eq!(record.get(f_id), state.clone(), "{} stored f", corpus.label);
                assert_eq!(record.get(p_id), state.clone(), "{} stored p", corpus.label);
                let numeric = FieldValues::Single(FieldValue::I64([30, 10, 20, 10, 40, 50][index]));
                assert_eq!(record.get(n_id), numeric, "{} stored n", corpus.label);
                // Whole stored field map: e keeps only n; f keeps Empty entries.
                let expected_map_len = if state.is_absent() { 1 } else { 4 };
                assert_eq!(
                    record.fields.len(),
                    expected_map_len,
                    "{} stored map at {index}",
                    corpus.label
                );
                // Complete ordered Fields projection, including Absent entries.
                let expected_fields = vec![
                    ("d".to_owned(), state.clone()),
                    ("f".to_owned(), state.clone()),
                    ("n".to_owned(), numeric.clone()),
                    ("p".to_owned(), state.clone()),
                ];
                assert_eq!(
                    fields_plan.project(&record),
                    expected_fields,
                    "{} Fields projection at {index}",
                    corpus.label
                );
                // Complete ordered Source projection: only Absent is omitted.
                let expected_source = if state.is_absent() {
                    vec![("n".to_owned(), numeric.clone())]
                } else {
                    expected_fields
                };
                assert_eq!(
                    source_plan.project(&record),
                    expected_source,
                    "{} Source projection at {index}",
                    corpus.label
                );
            }

            // Real analyzed norms are identical for every declared detail.
            let norms = reader.field_norms().expect("norms");
            for name in ["d", "f", "p"] {
                let field_id = reader.schema().field_id(name).expect("field id");
                assert_eq!(
                    norms.field(field_id).expect("field norms").lengths(),
                    &[3, 2, 3, 4, 0, 0],
                    "{} {detail:?} field {name}",
                    corpus.label
                );
            }
            // Membership is identical for every detail.
            for (term, expected) in [
                ("alpha", vec![0u64, 1, 3]),
                ("beta", vec![0, 2, 3]),
                ("gamma", vec![1, 2, 3]),
            ] {
                let mut cursor = reader.doc_ids(0, term).expect("doc ids").expect("term");
                let mut ids = Vec::new();
                while let Some(posting) = cursor.next().expect("next") {
                    ids.push(posting.doc_id);
                }
                assert_eq!(ids, expected, "{} {detail:?} {term}", corpus.label);
            }
            // Frequency is present only for the frequency-capable details.
            for name in ["d", "f", "p"] {
                let field_id = reader.schema().field_id(name).expect("field id");
                let observable = match (
                    reader.schema().field(field_id).map(|f| f.postings_detail),
                    detail,
                ) {
                    (Some(declared), _) => declared,
                    (None, _) => detail,
                };
                match observable {
                    PostingsDetail::Docs => {
                        assert!(matches!(
                            reader.postings(field_id, "alpha"),
                            Err(crate::segment::SegmentError::PostingsCapabilityUnavailable { .. })
                        ));
                    }
                    PostingsDetail::DocsAndFreqs => {
                        for (term, expected) in [
                            ("alpha", vec![(0u64, 2u64), (1, 1), (3, 2)]),
                            ("beta", vec![(0, 1), (2, 1), (3, 1)]),
                            ("gamma", vec![(1, 1), (2, 2), (3, 1)]),
                        ] {
                            let mut cursor = reader
                                .postings(field_id, term)
                                .expect("postings")
                                .expect("term");
                            let mut seen = Vec::new();
                            while let Some(posting) = cursor.next().expect("next") {
                                // DF never retains positions.
                                assert!(
                                    posting.occurrences.is_empty(),
                                    "{} {term} DF occurrence",
                                    corpus.label
                                );
                                seen.push((posting.doc_id, posting.freq));
                            }
                            assert_eq!(seen, expected, "{} {detail:?} {term}", corpus.label);
                        }
                    }
                    PostingsDetail::Positions => {
                        for (term, expected, expected_frequencies) in [
                            (
                                "alpha",
                                &corpus.alpha_occurrences,
                                vec![(0u64, 2u64), (1, 1), (3, 2)],
                            ),
                            (
                                "beta",
                                &corpus.beta_occurrences,
                                vec![(0, 1), (2, 1), (3, 1)],
                            ),
                            (
                                "gamma",
                                &corpus.gamma_occurrences,
                                vec![(1, 1), (2, 2), (3, 1)],
                            ),
                        ] {
                            let mut cursor = reader
                                .postings(field_id, term)
                                .expect("postings")
                                .expect("term");
                            let mut seen = Vec::new();
                            let mut frequencies = Vec::new();
                            while let Some(posting) = cursor.next().expect("next") {
                                frequencies.push((posting.doc_id, posting.freq));
                                seen.push((
                                    posting.doc_id,
                                    posting
                                        .occurrences
                                        .iter()
                                        .map(|occurrence| {
                                            (
                                                occurrence.position,
                                                occurrence.position_length,
                                                occurrence.value_index,
                                                occurrence.start_offset,
                                                occurrence.end_offset,
                                            )
                                        })
                                        .collect::<Vec<_>>(),
                                ));
                            }
                            assert_eq!(&seen, expected, "{} {detail:?} {term}", corpus.label);
                            assert_eq!(
                                frequencies, expected_frequencies,
                                "{} {detail:?} field {name} {term} true frequencies",
                                corpus.label
                            );
                        }
                    }
                }
            }
            // Complete short Docs payloads for every field actually declared Docs.
            for name in ["d", "f", "p"] {
                let field_id = reader.schema().field_id(name).expect("field id");
                if reader
                    .schema()
                    .field(field_id)
                    .map(|field| field.postings_detail)
                    != Some(PostingsDetail::Docs)
                {
                    continue;
                }
                for (term, literal) in [
                    ("alpha", vec![9u8, 1, 3, 3, 0, 1, 2]),
                    ("beta", vec![9, 1, 3, 3, 0, 2, 1]),
                    ("gamma", vec![9, 1, 3, 3, 1, 1, 1]),
                ] {
                    let entry = reader
                        .dictionary()
                        .expect("dictionary")
                        .lookup(field_id, term)
                        .expect("entry")
                        .clone();
                    assert_eq!(entry.doc_freq, 3, "{} {name} {term}", corpus.label);
                    let postings_section = reader
                        .sections()
                        .iter()
                        .find(|section| section.kind == SectionKind::Postings)
                        .expect("postings section");
                    let start = postings_section.offset as usize + entry.postings_offset as usize;
                    let end = start + entry.postings_length as usize;
                    assert_eq!(
                        &reader.bytes()[start..end],
                        literal.as_slice(),
                        "{} {name} {term} complete Docs payload",
                        corpus.label
                    );
                }
            }

            // Physical omission: a Docs payload has no frequency or positional
            // stream, and the full DF payload carries no occurrences.
            let detail_of_d = reader.schema().field(0).expect("d").postings_detail;
            let marker = first_marker(&reader, 0, "alpha");
            if detail_of_d == PostingsDetail::Docs {
                assert!(
                    (8..=10).contains(&marker),
                    "{} Docs marker {marker}",
                    corpus.label
                );
                let entry = reader
                    .dictionary()
                    .expect("dictionary")
                    .lookup(0, "alpha")
                    .expect("entry");
                // A true Docs payload is only the bounded header plus one encoded
                // id per posting: 4 + doc_freq bytes for the short framing.
                assert!(entry.doc_freq <= 128, "fixture uses short framing");
                assert_eq!(
                    entry.postings_length,
                    4 + entry.doc_freq,
                    "{} Docs payload carries no frequency or positional stream",
                    corpus.label
                );
            } else if detail_of_d == PostingsDetail::DocsAndFreqs {
                assert!(
                    matches!(marker, 4 | 6),
                    "{} DF marker {marker}",
                    corpus.label
                );
            } else {
                assert!(
                    matches!(marker, 5 | 7),
                    "{} P marker {marker}",
                    corpus.label
                );
            }
        }
    }

    // ---- Five-state boundary fixture. ----
    let states = [
        FieldValues::Absent,
        FieldValues::ExplicitNull,
        FieldValues::Empty,
        FieldValues::Single(FieldValue::Text("alpha".to_owned())),
        FieldValues::Multi(vec![
            FieldValue::Text("alpha".to_owned()),
            FieldValue::Text("beta".to_owned()),
        ]),
    ];
    for detail in [
        PostingsDetail::Docs,
        PostingsDetail::DocsAndFreqs,
        PostingsDetail::Positions,
    ] {
        let schema = boundary_schema(detail);
        let mut builder = SegmentBuilder::new(schema.clone(), AnalyzerRegistry::builtin())
            .expect("builder")
            .with_layout(Layout::Insertion);
        for (index, state) in states.iter().enumerate() {
            let mut document =
                SegmentDocument::new(DocumentKey::new(format!("b{index}")).expect("key"));
            for field in ["d", "f", "p"] {
                document.insert(field, state.clone()).expect("insert state");
            }
            document
                .insert("n", FieldValues::Single(FieldValue::I64(index as i64)))
                .expect("insert n");
            builder.add_document(document).expect("add");
        }
        let built = builder.build().expect("build");
        let reader = SegmentReader::open(built.bytes, limits).expect("open");
        let norms = reader.field_norms().expect("norms");
        for name in ["d", "f", "p"] {
            let field_id = reader.schema().field_id(name).expect("field id");
            assert_eq!(
                norms.field(field_id).expect("field norms").lengths(),
                &[0, 0, 0, 1, 2],
                "{detail:?} field {name}"
            );
        }
        let mut alpha = reader.doc_ids(0, "alpha").expect("doc ids").expect("alpha");
        let mut alpha_ids = Vec::new();
        while let Some(posting) = alpha.next().expect("next") {
            alpha_ids.push(posting.doc_id);
        }
        assert_eq!(alpha_ids, vec![3, 4], "{detail:?}");
        let mut beta = reader.doc_ids(0, "beta").expect("doc ids").expect("beta");
        let mut beta_ids = Vec::new();
        while let Some(posting) = beta.next().expect("next") {
            beta_ids.push(posting.doc_id);
        }
        assert_eq!(beta_ids, vec![4], "{detail:?}");

        // Stored states and both projection views.
        let fields_plan = crate::search::ProjectionPlan::compile(
            &crate::contract::Projection::Fields(vec![
                "d".to_owned(),
                "f".to_owned(),
                "n".to_owned(),
                "p".to_owned(),
            ]),
            &schema,
        )
        .expect("fields projection");
        let source_plan =
            crate::search::ProjectionPlan::compile(&crate::contract::Projection::Source, &schema)
                .expect("source projection");
        let expected_fields = |index: usize| match index {
            0 => vec![
                ("d".to_owned(), FieldValues::Absent),
                ("f".to_owned(), FieldValues::Absent),
                ("n".to_owned(), FieldValues::Single(FieldValue::I64(0))),
                ("p".to_owned(), FieldValues::Absent),
            ],
            1 => vec![
                ("d".to_owned(), FieldValues::ExplicitNull),
                ("f".to_owned(), FieldValues::ExplicitNull),
                ("n".to_owned(), FieldValues::Single(FieldValue::I64(1))),
                ("p".to_owned(), FieldValues::ExplicitNull),
            ],
            2 => vec![
                ("d".to_owned(), FieldValues::Empty),
                ("f".to_owned(), FieldValues::Empty),
                ("n".to_owned(), FieldValues::Single(FieldValue::I64(2))),
                ("p".to_owned(), FieldValues::Empty),
            ],
            3 => vec![
                (
                    "d".to_owned(),
                    FieldValues::Single(FieldValue::Text("alpha".to_owned())),
                ),
                (
                    "f".to_owned(),
                    FieldValues::Single(FieldValue::Text("alpha".to_owned())),
                ),
                ("n".to_owned(), FieldValues::Single(FieldValue::I64(3))),
                (
                    "p".to_owned(),
                    FieldValues::Single(FieldValue::Text("alpha".to_owned())),
                ),
            ],
            _ => vec![
                (
                    "d".to_owned(),
                    FieldValues::Multi(vec![
                        FieldValue::Text("alpha".to_owned()),
                        FieldValue::Text("beta".to_owned()),
                    ]),
                ),
                (
                    "f".to_owned(),
                    FieldValues::Multi(vec![
                        FieldValue::Text("alpha".to_owned()),
                        FieldValue::Text("beta".to_owned()),
                    ]),
                ),
                ("n".to_owned(), FieldValues::Single(FieldValue::I64(4))),
                (
                    "p".to_owned(),
                    FieldValues::Multi(vec![
                        FieldValue::Text("alpha".to_owned()),
                        FieldValue::Text("beta".to_owned()),
                    ]),
                ),
            ],
        };
        for index in 0..5u64 {
            let record = reader.stored_doc(index).expect("stored record");
            assert_eq!(
                record.key,
                DocumentKey::new(format!("b{index}")).expect("key")
            );
            assert_eq!(
                fields_plan.project(&record),
                expected_fields(index as usize)
            );
            let source = source_plan.project(&record);
            let lexical = states[index as usize].clone();
            let numeric = FieldValues::Single(FieldValue::I64(index as i64));
            // Complete ordered Source result: only Absent is omitted; ExplicitNull
            // and Empty remain distinct and present.
            let expected_source = if index == 0 {
                vec![("n".to_owned(), numeric.clone())]
            } else {
                vec![
                    ("d".to_owned(), lexical.clone()),
                    ("f".to_owned(), lexical.clone()),
                    ("n".to_owned(), numeric.clone()),
                    ("p".to_owned(), lexical.clone()),
                ]
            };
            assert_eq!(source, expected_source, "b{index} Source projection");
            assert_eq!(record.get(2), numeric, "b{index} stored n");
        }
        // Source omits only Absent: compare against the first document.
        let first = reader.stored_doc(0).expect("stored record");
        assert!(
            source_plan
                .project(&first)
                .iter()
                .all(|(name, values)| name == "n" || !values.is_absent())
        );
    }

    // ---- No-document and absent-only controls on the mixed U schema. ----
    for (label, documents) in [("no-documents", Vec::new()), ("absent-only", vec!["e"])] {
        let schema = unit_schema();
        let mut builder = SegmentBuilder::new(schema.clone(), AnalyzerRegistry::builtin())
            .expect("builder")
            .with_layout(Layout::Insertion);
        for key in documents {
            let mut document = SegmentDocument::new(DocumentKey::new(key).expect("key"));
            if label == "absent-only" {
                document
                    .insert("n", FieldValues::Single(FieldValue::I64(40)))
                    .expect("insert n");
            }
            builder.add_document(document).expect("add");
        }
        let built = builder.build().expect("build");
        let reader = SegmentReader::open(built.bytes, limits).expect(label);
        assert_eq!(
            reader.doc_count(),
            if label == "no-documents" { 0 } else { 1 }
        );
        assert!(reader.has_postings_detail());
        assert!(
            reader
                .required_features()
                .contains(&(crate::segment::format::FEATURE_FIELD_POSTINGS_DETAIL, 1))
        );
        assert!(
            reader
                .required_features()
                .contains(&(crate::segment::format::FEATURE_FIELD_NORMS, 1))
        );
        for feature in [
            crate::segment::format::FEATURE_POSITIONAL,
            crate::segment::format::FEATURE_ADAPTIVE_POSTINGS,
            crate::segment::format::FEATURE_SPLIT_POSTINGS,
        ] {
            assert!(
                !reader.required_features().contains(&(feature, 1)),
                "{label} {feature:#06x}"
            );
        }
        assert!(reader.sections().iter().all(|section| {
            section.kind != SectionKind::Dictionary && section.kind != SectionKind::Postings
        }));
        let expected: &[u64] = if label == "no-documents" { &[] } else { &[0] };
        let norms = reader.field_norms().expect("norms");
        for name in ["d", "f", "p"] {
            let field_id = reader.schema().field_id(name).expect("field id");
            assert_eq!(
                norms.field(field_id).expect("field norms").lengths(),
                expected,
                "{label} {name}"
            );
            assert!(
                reader
                    .doc_ids(field_id, "alpha")
                    .expect("doc ids")
                    .is_none()
            );
        }
        if label == "absent-only" {
            let record = reader.stored_doc(0).expect("stored record");
            assert_eq!(record.key, DocumentKey::new("e").expect("key"));
            let d_id = reader.schema().field_id("d").expect("d");
            let f_id = reader.schema().field_id("f").expect("f");
            let n_id = reader.schema().field_id("n").expect("n");
            let p_id = reader.schema().field_id("p").expect("p");
            for field_id in [d_id, f_id, p_id] {
                assert_eq!(record.get(field_id), FieldValues::Absent);
            }
            let numeric = FieldValues::Single(FieldValue::I64(40));
            assert_eq!(record.get(n_id), numeric);
            assert_eq!(record.fields.len(), 1, "stored map holds only n");
            let fields_plan = crate::search::ProjectionPlan::compile(
                &crate::contract::Projection::Fields(vec![
                    "d".to_owned(),
                    "f".to_owned(),
                    "n".to_owned(),
                    "p".to_owned(),
                ]),
                &schema,
            )
            .expect("fields projection");
            assert_eq!(
                fields_plan.project(&record),
                vec![
                    ("d".to_owned(), FieldValues::Absent),
                    ("f".to_owned(), FieldValues::Absent),
                    ("n".to_owned(), numeric.clone()),
                    ("p".to_owned(), FieldValues::Absent),
                ]
            );
            let plan = crate::search::ProjectionPlan::compile(
                &crate::contract::Projection::Source,
                &schema,
            )
            .expect("source projection");
            assert_eq!(plan.project(&record), vec![("n".to_owned(), numeric)]);
        }
    }
}

// ---------------------------------------------------------------------------
// F05 — public access and cursor states
// ---------------------------------------------------------------------------

#[test]
fn perf07e_f05_reader_capabilities_and_cursor_states() {
    let limits = SegmentLimits::default();
    let fixture_docs = [("a", "alpha alpha beta"), ("b", "gamma"), ("c", "alpha")];

    // ---- Every mode exposes exact document ids through the dedicated view. ----
    for detail in [
        PostingsDetail::Docs,
        PostingsDetail::DocsAndFreqs,
        PostingsDetail::Positions,
    ] {
        let built = build_single_field(detail, &fixture_docs);
        let reader = SegmentReader::open(built.bytes.clone(), limits).expect("open");
        let mut cursor = reader
            .doc_ids(0, "alpha")
            .expect("doc ids")
            .expect("present term");
        assert_eq!(cursor.posting_doc_count(), 2, "{detail:?}");
        assert_eq!(cursor.next().expect("next").expect("some").doc_id, 0);
        assert_eq!(cursor.next().expect("next").expect("some").doc_id, 2);
        assert!(cursor.next().expect("eof").is_none(), "{detail:?}");
        assert!(reader.doc_ids(0, "absent").expect("absent").is_none());
        // Unknown field ids keep the existing lookup behavior.
        assert!(reader.doc_ids(1, "alpha").expect("unknown field").is_none());
        assert!(
            reader
                .postings(1, "alpha")
                .expect("unknown field")
                .is_none()
        );

        // Full access exposes only genuinely retained detail.
        match detail {
            PostingsDetail::Docs => {
                for term in ["alpha", "absent"] {
                    match reader.postings(0, term) {
                        Err(crate::segment::SegmentError::PostingsCapabilityUnavailable {
                            required,
                            available,
                        }) => {
                            assert_eq!(required, PostingsDetail::DocsAndFreqs);
                            assert_eq!(available, PostingsDetail::Docs);
                        }
                        other => panic!("expected the Docs capability error, got {other:?}"),
                    }
                }
            }
            PostingsDetail::DocsAndFreqs => {
                let mut full = reader
                    .postings(0, "alpha")
                    .expect("postings")
                    .expect("present term");
                let mut seen = Vec::new();
                while let Some(posting) = full.next().expect("next") {
                    seen.push((posting.doc_id, posting.freq, posting.occurrences));
                }
                assert_eq!(seen.len(), 2);
                assert_eq!((seen[0].0, seen[0].1), (0, 2));
                assert!(seen[0].2.is_empty());
                assert_eq!((seen[1].0, seen[1].1), (2, 1));
                assert!(seen[1].2.is_empty());
            }
            PostingsDetail::Positions => {
                let mut full = reader
                    .postings(0, "alpha")
                    .expect("postings")
                    .expect("present term");
                let mut seen = Vec::new();
                while let Some(posting) = full.next().expect("next") {
                    seen.push((posting.doc_id, posting.freq, posting.occurrences));
                }
                let tuples = |occurrences: &[Occurrence]| {
                    occurrences
                        .iter()
                        .map(|occurrence| {
                            (
                                occurrence.position,
                                occurrence.position_length,
                                occurrence.value_index,
                                occurrence.start_offset,
                                occurrence.end_offset,
                            )
                        })
                        .collect::<Vec<_>>()
                };
                assert_eq!(seen.len(), 2);
                assert_eq!((seen[0].0, seen[0].1), (0, 2));
                assert_eq!(tuples(&seen[0].2), vec![(0, 1, 0, 0, 5), (1, 1, 0, 6, 11)]);
                assert_eq!((seen[1].0, seen[1].1), (2, 1));
                assert_eq!(tuples(&seen[1].2), vec![(0, 1, 0, 0, 5)]);
            }
        }
    }

    // A no-document Docs segment still rejects the frequency capability.
    let empty = {
        let builder = SegmentBuilder::new(
            text_schema("t", PostingsDetail::Docs),
            AnalyzerRegistry::builtin(),
        )
        .expect("builder");
        builder.build().expect("build")
    };
    let empty_reader = SegmentReader::open(empty.bytes, limits).expect("open");
    match empty_reader.postings(0, "alpha") {
        Err(crate::segment::SegmentError::PostingsCapabilityUnavailable {
            required,
            available,
        }) => {
            assert_eq!(required, PostingsDetail::DocsAndFreqs);
            assert_eq!(available, PostingsDetail::Docs);
        }
        other => panic!("expected the Docs capability error, got {other:?}"),
    }
    assert!(empty_reader.doc_ids(0, "alpha").expect("doc ids").is_none());

    // ---- Forged dictionary entries inside a verified E owner. ----
    let docs_built = build_single_field(PostingsDetail::Docs, &fixture_docs);
    let docs_reader = SegmentReader::open(docs_built.bytes.clone(), limits).expect("open");
    let docs_entry = docs_reader
        .dictionary()
        .expect("dictionary")
        .lookup(0, "alpha")
        .expect("entry")
        .clone();
    let df_built = build_single_field(PostingsDetail::DocsAndFreqs, &fixture_docs);
    let df_reader = SegmentReader::open(df_built.bytes.clone(), limits).expect("open");
    let df_entry = df_reader
        .dictionary()
        .expect("dictionary")
        .lookup(0, "alpha")
        .expect("entry")
        .clone();
    let positions_built = build_single_field(PostingsDetail::Positions, &fixture_docs);
    let positions_reader =
        SegmentReader::open(positions_built.bytes.clone(), limits).expect("open");
    let positions_entry = positions_reader
        .dictionary()
        .expect("dictionary")
        .lookup(0, "alpha")
        .expect("entry")
        .clone();
    let postings_body_len = |reader: &SegmentReader| {
        reader
            .sections()
            .iter()
            .find(|section| section.kind == SectionKind::Postings)
            .map(|section| section.length)
            .expect("postings section")
    };

    // Out-of-range and overflowing extents keep the existing typed errors.
    for (reader, entry) in [
        (&docs_reader, &docs_entry),
        (&df_reader, &df_entry),
        (&positions_reader, &positions_entry),
    ] {
        // Malformed extents are rejected by BOTH entry accessors before any Docs
        // capability rejection can mask them.
        let mut range_entry = entry.clone();
        range_entry.postings_offset = postings_body_len(reader);
        range_entry.postings_length = 1;
        assert_corrupt(
            reader.doc_ids_for_entry(&range_entry).unwrap_err(),
            "postings",
            "posting extent out of range",
        );
        assert_corrupt(
            reader.postings_for_entry(&range_entry).unwrap_err(),
            "postings",
            "posting extent out of range",
        );
        let mut overflow_entry = entry.clone();
        overflow_entry.postings_offset = usize::MAX as u64;
        overflow_entry.postings_length = 1;
        assert_corrupt(
            reader.doc_ids_for_entry(&overflow_entry).unwrap_err(),
            "postings",
            "posting extent overflow",
        );
        assert_corrupt(
            reader.postings_for_entry(&overflow_entry).unwrap_err(),
            "postings",
            "posting extent overflow",
        );
    }

    // A wrong dictionary count is rejected before any cache binding.
    let mut docs_count_entry = docs_entry.clone();
    docs_count_entry.doc_freq = 3;
    assert_corrupt(
        docs_reader
            .doc_ids_for_entry(&docs_count_entry)
            .unwrap_err(),
        "postings",
        "dictionary doc_freq does not match posting count",
    );
    // Full access on a Docs field keeps the capability error, not a count error.
    match docs_reader.postings_for_entry(&docs_count_entry) {
        Err(crate::segment::SegmentError::PostingsCapabilityUnavailable {
            required,
            available,
        }) => {
            assert_eq!(required, PostingsDetail::DocsAndFreqs);
            assert_eq!(available, PostingsDetail::Docs);
        }
        other => panic!("expected the Docs capability error, got {other:?}"),
    }
    for (reader, entry) in [
        (&df_reader, &df_entry),
        (&positions_reader, &positions_entry),
    ] {
        let mut count_entry = entry.clone();
        count_entry.doc_freq = 3;
        assert_corrupt(
            reader.postings_for_entry(&count_entry).unwrap_err(),
            "postings",
            "dictionary doc_freq does not match posting count",
        );
        assert_corrupt(
            reader.doc_ids_for_entry(&count_entry).unwrap_err(),
            "postings",
            "dictionary doc_freq does not match posting count",
        );
    }

    // ---- Real forged-adaptive byte 8 control (feature-first dispatch). ----
    {
        let mut builder = SegmentBuilder::new(
            text_schema("t", PostingsDetail::Positions),
            AnalyzerRegistry::builtin(),
        )
        .expect("builder")
        .with_layout(Layout::Insertion);
        for index in 0..10u32 {
            let text = if index == 8 { "alpha" } else { "beta" };
            builder
                .add_document(text_document(&format!("{index:02}"), text))
                .expect("add");
        }
        let built = builder.build().expect("build");
        let reader = SegmentReader::open(built.bytes.clone(), limits).expect("open");
        let features = reader.required_features();
        assert!(features.contains(&(crate::segment::format::FEATURE_ADAPTIVE_POSTINGS, 1)));
        assert!(!features.contains(&(crate::segment::format::FEATURE_FIELD_POSTINGS_DETAIL, 1)));
        let entry = reader
            .dictionary()
            .expect("dictionary")
            .lookup(0, "alpha")
            .expect("entry")
            .clone();
        assert_eq!(entry.doc_freq, 1);
        let section = reader
            .sections()
            .iter()
            .find(|section| section.kind == SectionKind::Postings)
            .copied()
            .expect("postings section");
        let start = section.offset as usize + entry.postings_offset as usize;
        let payload = &reader.bytes()[start..start + entry.postings_length as usize];
        assert_eq!(payload, &[5, 1, 1, 1, 1, 5, 8, 1, 0, 1, 0, 0, 5]);
        let mut forged = entry.clone();
        forged.postings_offset += 6;
        forged.postings_length = 1;
        forged.doc_freq = 1;
        let forged_start = section.offset as usize + forged.postings_offset as usize;
        assert_eq!(&reader.bytes()[forged_start..forged_start + 1], &[8]);
        for result in [
            reader.postings_for_entry(&forged).map(|_| ()),
            reader.doc_ids_for_entry(&forged).map(|_| ()),
        ] {
            match result {
                Err(crate::segment::SegmentError::Corrupt { context, detail }) => {
                    assert_eq!(context, "adaptive postings");
                    assert_eq!(detail, "invalid occurrence marker");
                }
                other => panic!("forged adaptive byte 8 must keep the old error: {other:?}"),
            }
        }
        // The real dictionary entry is unchanged and still decodes normally.
        assert_eq!(
            reader
                .dictionary()
                .expect("dictionary")
                .lookup(0, "alpha")
                .expect("entry"),
            &entry
        );
        let mut cursor = reader.doc_ids_for_entry(&entry).expect("entry view");
        assert_eq!(cursor.next().expect("next").expect("some").doc_id, 8);
        assert!(cursor.next().expect("eof").is_none());
        // Normal FULL access on the unchanged original entry: real frequency and
        // the complete occurrence, independent of the ID-only view.
        let mut full = reader.postings_for_entry(&entry).expect("full entry view");
        let posting = full.next().expect("full next").expect("some posting");
        assert_eq!((posting.doc_id, posting.freq), (8, 1));
        assert_eq!(posting.occurrences.len(), 1);
        let occurrence = posting.occurrences[0];
        assert_eq!(
            (
                occurrence.position,
                occurrence.position_length,
                occurrence.value_index,
                occurrence.start_offset,
                occurrence.end_offset
            ),
            (0, 1, 0, 0, 5)
        );
        assert!(full.next().expect("full eof").is_none());
    }

    // ---- Cancellation at all four cursor phases. ----
    let docs_built = build_single_field(PostingsDetail::Docs, &fixture_docs);
    let docs_reader = SegmentReader::open(docs_built.bytes, limits).expect("open");
    let mut next_cursor = docs_reader
        .doc_ids(0, "alpha")
        .expect("doc ids")
        .expect("term");
    let mut advance_cursor = docs_reader
        .doc_ids(0, "alpha")
        .expect("doc ids")
        .expect("term");
    // Before first.
    let once = CancelOnce::new();
    assert!(matches!(
        next_cursor.next_with(&once),
        Err(crate::segment::SegmentError::Cancelled)
    ));
    assert_eq!(
        next_cursor
            .next_with(&crate::analysis::NeverCancel)
            .expect("resume")
            .expect("some")
            .doc_id,
        0
    );
    let once = CancelOnce::new();
    assert!(matches!(
        advance_cursor.advance_with(0, &once),
        Err(crate::segment::SegmentError::Cancelled)
    ));
    assert_eq!(
        advance_cursor
            .advance_with(0, &crate::analysis::NeverCancel)
            .expect("resume")
            .expect("some")
            .doc_id,
        0
    );
    // Middle.
    let once = CancelOnce::new();
    assert!(matches!(
        next_cursor.next_with(&once),
        Err(crate::segment::SegmentError::Cancelled)
    ));
    assert_eq!(
        next_cursor
            .next_with(&crate::analysis::NeverCancel)
            .expect("resume")
            .expect("some")
            .doc_id,
        2
    );
    let once = CancelOnce::new();
    assert!(matches!(
        advance_cursor.advance_with(2, &once),
        Err(crate::segment::SegmentError::Cancelled)
    ));
    assert_eq!(
        advance_cursor
            .advance_with(2, &crate::analysis::NeverCancel)
            .expect("resume")
            .expect("some")
            .doc_id,
        2
    );
    // Before terminal EOF.
    let once = CancelOnce::new();
    assert!(matches!(
        next_cursor.next_with(&once),
        Err(crate::segment::SegmentError::Cancelled)
    ));
    assert!(
        next_cursor
            .next_with(&crate::analysis::NeverCancel)
            .expect("resume eof")
            .is_none()
    );
    let once = CancelOnce::new();
    assert!(matches!(
        advance_cursor.advance_with(3, &once),
        Err(crate::segment::SegmentError::Cancelled)
    ));
    assert!(
        advance_cursor
            .advance_with(3, &crate::analysis::NeverCancel)
            .expect("resume eof")
            .is_none()
    );
    // After terminal EOF, on the SAME two cursors whose earlier phases ran above.
    let once = CancelOnce::new();
    assert!(matches!(
        next_cursor.next_with(&once),
        Err(crate::segment::SegmentError::Cancelled)
    ));
    assert!(
        next_cursor
            .next_with(&crate::analysis::NeverCancel)
            .expect("post-eof resume")
            .is_none()
    );
    let once = CancelOnce::new();
    assert!(matches!(
        advance_cursor.advance_with(3, &once),
        Err(crate::segment::SegmentError::Cancelled)
    ));
    assert!(
        advance_cursor
            .advance_with(3, &crate::analysis::NeverCancel)
            .expect("post-eof resume")
            .is_none()
    );

    // Cached-current advance returns the current id without polling cancellation.
    let mut cached = docs_reader
        .doc_ids(0, "alpha")
        .expect("doc ids")
        .expect("term");
    assert_eq!(cached.next().expect("first").expect("some").doc_id, 0);
    let counted = CountedCancelled::new();
    assert_eq!(
        cached
            .advance_with(0, &counted)
            .expect("cached advance")
            .expect("some")
            .doc_id,
        0
    );
    assert_eq!(counted.polls(), 0, "cached current must not poll");

    // ---- Real-segment failed-current control. ----
    let real = build_single_field(PostingsDetail::Docs, &fixture_docs);
    let reader = SegmentReader::open(real.bytes.clone(), limits).expect("open");
    let entry = reader
        .dictionary()
        .expect("dictionary")
        .lookup(0, "alpha")
        .expect("entry")
        .clone();
    assert_eq!(entry.postings_length, 6);
    let section = reader
        .sections()
        .iter()
        .find(|section| section.kind == SectionKind::Postings)
        .copied()
        .expect("postings section");
    let start = section.offset as usize + entry.postings_offset as usize;
    // The pristine alpha payload is pinned before the single-condition mutation.
    assert_eq!(
        &reader.bytes()[start..start + entry.postings_length as usize],
        &[9, 1, 2, 2, 0, 2]
    );
    let corrupted = rebuild_preserving(&reader, |sections| {
        let postings = sections
            .iter_mut()
            .find(|(kind, _, _, _)| *kind == SectionKind::Postings)
            .expect("postings section");
        postings.3[start - section.offset as usize + 5] = 0;
    });
    let corrupted_reader =
        SegmentReader::open(corrupted, limits).expect("late corruption is not admission");
    let mut cursor = corrupted_reader
        .doc_ids(0, "alpha")
        .expect("doc ids")
        .expect("term");
    assert_eq!(cursor.next().expect("first").expect("some").doc_id, 0);
    match cursor.next() {
        Err(crate::segment::SegmentError::NonMonotoneDocId { previous, next }) => {
            assert_eq!((previous, next), (0, 0));
        }
        other => panic!("expected NonMonotoneDocId, got {other:?}"),
    }
    // Full post-error schedule on this same real-entry cursor: the cleared
    // current id cannot bypass cancellation, and cancellation cannot clear the
    // latch.
    assert_post_error_schedule(&mut cursor, 0);
}

// ---------------------------------------------------------------------------
// F06 — segment-level metadata admission
// ---------------------------------------------------------------------------

#[test]
fn perf07e_f06_segment_detail_metadata_admission() {
    let limits = SegmentLimits::default();
    let control = control_fixture();
    let reader = SegmentReader::open(control.clone(), limits).expect("control opens");

    // ---- Healthy control assertions (schema C). ----
    assert_eq!(
        reader
            .schema()
            .fields()
            .iter()
            .map(|field| field.postings_detail)
            .collect::<Vec<_>>(),
        vec![
            PostingsDetail::Docs,
            PostingsDetail::DocsAndFreqs,
            PostingsDetail::Positions,
            PostingsDetail::Positions,
            PostingsDetail::Positions,
        ]
    );
    let features = reader.required_features();
    for feature in [
        crate::segment::format::FEATURE_FIELD_POSTINGS_DETAIL,
        crate::segment::format::FEATURE_FIELD_NORMS,
        crate::segment::format::FEATURE_POSITIONAL,
    ] {
        assert!(features.contains(&(feature, 1)), "required {feature:#06x}");
    }
    for feature in [
        crate::segment::format::FEATURE_ADAPTIVE_POSTINGS,
        crate::segment::format::FEATURE_SPLIT_POSTINGS,
    ] {
        assert!(!features.contains(&(feature, 1)), "absent {feature:#06x}");
    }
    assert_eq!(
        reader
            .dictionary()
            .expect("dictionary")
            .fields()
            .iter()
            .map(|(field_id, entries)| {
                (
                    *field_id,
                    entries
                        .iter()
                        .map(|entry| (entry.term.clone(), entry.doc_freq))
                        .collect::<Vec<_>>(),
                )
            })
            .collect::<Vec<_>>(),
        vec![
            (0u32, vec![("alpha".to_owned(), 1u64)]),
            (1, vec![("alpha".to_owned(), 1)]),
            (3, vec![("alpha".to_owned(), 1)]),
        ]
    );
    assert_eq!(first_marker(&reader, 0, "alpha"), 8);
    assert_eq!(first_marker(&reader, 1, "alpha"), 4);
    assert_eq!(first_marker(&reader, 3, "alpha"), 5);
    let norms = reader.field_norms().expect("norms");
    for field_id in [0u32, 1, 3] {
        assert_eq!(norms.field(field_id).expect("field norms").lengths(), &[1]);
    }
    for (field_id, term) in [(0u32, "alpha"), (1, "alpha"), (3, "alpha")] {
        let mut cursor = reader
            .doc_ids(field_id, term)
            .expect("doc ids")
            .expect("term");
        assert_eq!(cursor.next().expect("next").expect("some").doc_id, 0);
        assert!(cursor.next().expect("eof").is_none());
    }
    // Restore every row from this pristine owner.
    let reopen = |bytes: Vec<u8>| open_err_or_reader(bytes, limits);

    // ---- S01..S21 exact negative rows. ----
    let offsets = schema_offsets(&reader);
    let detail_field = |name: &str| {
        offsets
            .iter()
            .find(|field| field.name == name)
            .unwrap_or_else(|| panic!("field {name}"))
    };

    // S01: d detail tag 0 -> 3.
    let mutated = rebuild_preserving(&reader, |sections| {
        let schema = schema_body_mut(sections);
        schema[detail_field("d").detail_at] = 3;
    });
    assert_corrupt(
        reopen(mutated).expect_err("S01"),
        "schema postings detail",
        "unknown detail tag",
    );

    // S02: d options 0b011 -> 0b010 (stored only, not indexed).
    let mutated = rebuild_preserving(&reader, |sections| {
        let schema = schema_body_mut(sections);
        schema[detail_field("d").options_at] = 0b010;
    });
    assert_corrupt(
        reopen(mutated).expect_err("S02"),
        "schema postings detail",
        "reduced detail requires indexed text or keyword",
    );

    // S03: d becomes U64 and loses its analyzer binding; reduced detail remains.
    let mutated = rebuild_preserving(&reader, |sections| {
        let schema = schema_body_mut(sections);
        let field = detail_field("d");
        schema[field.type_at] = super::schema::field_type_tag(FieldType::U64);
        // Replace the analyzer presence with 0 and remove only its binding bytes,
        // so both presence slots and the reserved field stay aligned.
        let (presence, binding_end) = field.analyzer_presence_and_binding;
        assert_eq!(schema[presence], 1, "control d has an analyzer binding");
        schema[presence] = 0;
        schema.drain(presence + 1..binding_end);
    });
    assert_corrupt(
        reopen(mutated).expect_err("S03"),
        "schema postings detail",
        "reduced detail requires indexed text or keyword",
    );

    // S04: d/f both Positions while the descriptor stays v2.
    let mutated = rebuild_preserving(&reader, |sections| {
        let schema = schema_body_mut(sections);
        let d = detail_field("d").detail_at;
        let f = detail_field("f").detail_at;
        schema[d] = 2;
        schema[f] = 2;
    });
    assert_corrupt(
        reopen(mutated).expect_err("S04"),
        "schema postings detail",
        "version 2 requires reduced detail",
    );

    // S05: remove required E.
    let mutated = rebuild_preserving(&reader, |sections| {
        let _ = sections;
    });
    let mutated = with_required_features(&mutated, |features| {
        features.retain(|(id, _)| *id != crate::segment::format::FEATURE_FIELD_POSTINGS_DETAIL);
    });
    assert_corrupt(
        reopen(mutated).expect_err("S05"),
        "field postings detail",
        "schema/feature presence mismatch",
    );

    // S06: a real all-Positions counterpart with v1 descriptor, E replacing the
    // adaptive feature.
    let default_control = build_control(ControlDetail::DefaultPositions);
    let mutated = with_required_features(&default_control, |features| {
        features.retain(|(id, _)| *id != crate::segment::format::FEATURE_ADAPTIVE_POSTINGS);
        features.push((crate::segment::format::FEATURE_FIELD_POSTINGS_DETAIL, 1));
    });
    assert_corrupt(
        reopen(mutated).expect_err("S06"),
        "field postings detail",
        "schema/feature presence mismatch",
    );

    // S07: E declared only as an optional feature.
    let mutated = without_required(
        &control,
        crate::segment::format::FEATURE_FIELD_POSTINGS_DETAIL,
    );
    let mutated = with_optional_features(&mutated, |features| {
        features.push((crate::segment::format::FEATURE_FIELD_POSTINGS_DETAIL, 1));
    });
    assert_corrupt(
        reopen(mutated).expect_err("S07"),
        "field postings detail",
        "schema/feature presence mismatch",
    );

    // S08: unknown required E version.
    let mutated = with_required_features(&control, |features| {
        for feature in features.iter_mut() {
            if feature.0 == crate::segment::format::FEATURE_FIELD_POSTINGS_DETAIL {
                feature.1 = 2;
            }
        }
    });
    match reopen(mutated).expect_err("S08") {
        crate::segment::SegmentError::UnsupportedFeature {
            feature_id,
            version,
        } => {
            assert_eq!(
                feature_id,
                crate::segment::format::FEATURE_FIELD_POSTINGS_DETAIL
            );
            assert_eq!(version, 2);
        }
        other => panic!("S08: expected UnsupportedFeature, got {other:?}"),
    }

    // S09/S10: E together with the older adaptive/split family features.
    for feature in [
        crate::segment::format::FEATURE_ADAPTIVE_POSTINGS,
        crate::segment::format::FEATURE_SPLIT_POSTINGS,
    ] {
        let mutated = with_required_features(&control, |features| features.push((feature, 1)));
        assert_corrupt(
            reopen(mutated).expect_err("E plus old family"),
            "field postings detail",
            "conflicting postings features",
        );
    }

    // S11/S12/S13: dictionary field-id disagreements.
    for (from, to, expected) in [
        (0u32, 5u32, None),
        (
            0,
            2,
            Some("dictionary field is not indexed text or keyword"),
        ),
        (
            0,
            4,
            Some("dictionary field is not indexed text or keyword"),
        ),
    ] {
        let mutated = rebuild_preserving(&reader, |sections| {
            let dictionary = dictionary_body_mut(sections);
            let mut fields = crate::segment::DictionaryReader::new(dictionary, &limits)
                .expect("dictionary")
                .fields()
                .to_vec();
            for (field_id, _) in fields.iter_mut() {
                if *field_id == from {
                    *field_id = to;
                }
            }
            fields.sort_by_key(|(field_id, _)| *field_id);
            let body = crate::segment::dictionary::encode_dictionary(&fields, &limits)
                .expect("encode dictionary");
            *dictionary = body;
        });
        let error = reopen(mutated).expect_err("dictionary field disagreement");
        match expected {
            None => match error {
                crate::segment::SegmentError::UnknownFieldId { field_id } => {
                    assert_eq!(field_id, to)
                }
                other => panic!("S11: expected UnknownFieldId, got {other:?}"),
            },
            Some(detail) => assert_corrupt(error, "field postings detail", detail),
        }
    }

    // S14: d/alpha postings_length 4 -> 0, no payload bytes changed.
    let dictionary_offset = reader
        .sections()
        .iter()
        .find(|section| section.kind == SectionKind::Dictionary)
        .map(|section| section.offset)
        .expect("dictionary section");
    let mut length_bytes = [0u8; 8];
    let entry = reader
        .dictionary()
        .expect("dictionary")
        .lookup(0, "alpha")
        .expect("entry")
        .clone();
    assert_eq!(entry.postings_length, 4);
    length_bytes.copy_from_slice(
        &control[dictionary_offset as usize + 41..dictionary_offset as usize + 49],
    );
    assert_eq!(u64::from_le_bytes(length_bytes), 4);
    let mutated = rebuild_preserving(&reader, |sections| {
        let dictionary = dictionary_body_mut(sections);
        dictionary[41..49].copy_from_slice(&0u64.to_le_bytes());
    });
    assert_corrupt(
        reopen(mutated).expect_err("S14"),
        "dictionary",
        "zero doc_freq or posting length",
    );

    // S15/S16/S17: norms section/feature disagreement.
    let mutated = rebuild_preserving(&reader, |sections| {
        sections.retain(|(kind, _, _, _)| *kind != SectionKind::FieldNorms);
    });
    assert_corrupt(
        reopen(mutated).expect_err("S15"),
        "field norms",
        "section/feature presence mismatch",
    );
    let mutated = without_required(&control, crate::segment::format::FEATURE_FIELD_NORMS);
    assert_corrupt(
        reopen(mutated).expect_err("S16"),
        "field norms",
        "section/feature presence mismatch",
    );
    let mutated = rebuild_preserving(&reader, |sections| {
        sections.retain(|(kind, _, _, _)| *kind != SectionKind::FieldNorms);
    });
    let mutated = without_required(&mutated, crate::segment::format::FEATURE_FIELD_NORMS);
    assert_corrupt(
        reopen(mutated).expect_err("S17"),
        "field postings detail",
        "reduced-detail segment requires field norms",
    );

    // S18: positional feature removed while p keeps its extent.
    let mutated = without_required(&control, crate::segment::format::FEATURE_POSITIONAL);
    assert_corrupt(
        reopen(mutated).expect_err("S18"),
        "field postings detail",
        "positional feature does not match field detail",
    );

    // S19: a one-field Docs segment with an extra required positional feature.
    let docs_only = build_single_field(PostingsDetail::Docs, &[("a", "alpha")]);
    let mutated = with_required_features(&docs_only.bytes, |features| {
        features.push((crate::segment::format::FEATURE_POSITIONAL, 1));
    });
    assert_corrupt(
        reopen(mutated).expect_err("S19"),
        "field postings detail",
        "positional feature does not match field detail",
    );

    // S20/S21: one-sided dictionary/postings removal.
    for kind in [SectionKind::Dictionary, SectionKind::Postings] {
        let mutated = rebuild_preserving(&reader, |sections| {
            sections.retain(|(section_kind, _, _, _)| *section_kind != kind);
        });
        match reopen(mutated).expect_err("one-sided pair") {
            crate::segment::SegmentError::MissingSection { kind: actual } => {
                assert_eq!(actual, kind as u16)
            }
            other => panic!("expected MissingSection({kind:?}), got {other:?}"),
        }
    }

    // ---- All twelve marker-family rejections. ----
    let marker_rows: [(&str, u8, [u8; 4]); 3] = [
        ("d", 8, [4, 5, 0, 1]),
        ("f", 4, [8, 5, 0, 1]),
        ("p", 5, [8, 4, 0, 1]),
    ];
    for (name, original, replacements) in marker_rows {
        let field_id = reader.schema().field_id(name).expect("field id");
        assert_eq!(first_marker(&reader, field_id, "alpha"), original, "{name}");
        for replacement in replacements {
            let mutated = rebuild_preserving(&reader, |sections| {
                let entry = reader
                    .dictionary()
                    .expect("dictionary")
                    .lookup(field_id, "alpha")
                    .expect("entry")
                    .clone();
                let postings = postings_body_mut(sections);
                postings[entry.postings_offset as usize] = replacement;
            });
            assert_corrupt(
                reopen(mutated).expect_err("marker family"),
                "field postings detail",
                "posting marker does not match field detail",
            );
        }
    }

    // ---- Legal no-term controls on schema C. ----
    for (label, documents) in [("empty", Vec::new()), ("absent-only", vec!["a"])] {
        let bytes = build_control_documents(ControlDetail::Reduced, &documents);
        let reader = SegmentReader::open(bytes, limits).expect(label);
        assert_eq!(schema_descriptor_version(&reader), 2, "{label} descriptor");
        assert_eq!(
            reader.doc_count(),
            if label == "empty" { 0 } else { 1 },
            "{label} document count"
        );
        assert!(reader.has_postings_detail(), "{label}");
        assert!(
            reader
                .required_features()
                .contains(&(crate::segment::format::FEATURE_FIELD_POSTINGS_DETAIL, 1)),
            "{label}"
        );
        assert!(
            reader
                .required_features()
                .contains(&(crate::segment::format::FEATURE_FIELD_NORMS, 1)),
            "{label}"
        );
        assert!(
            !reader
                .required_features()
                .contains(&(crate::segment::format::FEATURE_POSITIONAL, 1)),
            "{label}"
        );
        assert!(
            reader
                .sections()
                .iter()
                .all(|section| section.kind != SectionKind::Dictionary
                    && section.kind != SectionKind::Postings),
            "{label}"
        );
        let norms = reader.field_norms().expect("norms");
        let expected: &[u64] = if label == "empty" { &[] } else { &[0] };
        for field_id in [0u32, 1, 3] {
            assert_eq!(
                norms.field(field_id).expect("field norms").lengths(),
                expected,
                "{label} field {field_id}"
            );
        }
    }
    // The historical default control keeps descriptor v1 and no E feature.
    let default_reader =
        SegmentReader::open(build_control(ControlDetail::DefaultPositions), limits)
            .expect("default control");
    assert!(!default_reader.has_postings_detail());
    assert!(
        default_reader
            .required_features()
            .contains(&(crate::segment::format::FEATURE_ADAPTIVE_POSTINGS, 1))
    );
    assert_eq!(schema_descriptor_version(&default_reader), 1);
    assert_eq!(schema_descriptor_version(&reader), 2);
}

/// Expected first cursor error for the public-facade latch schedule.
#[derive(Clone, Copy)]
enum Expect {
    Corrupt(&'static str),
    NonMonotone(u64, u64),
    LimitExceeded(u64, u64),
    InvalidVarint(&'static str),
}

fn ids_prefix_step2(count: usize) -> Vec<u64> {
    (0..count as u64).map(|index| index * 2).collect()
}

fn assert_expected_error(error: crate::segment::SegmentError, expect: Expect) {
    match (expect, error) {
        (
            Expect::Corrupt(detail),
            crate::segment::SegmentError::Corrupt {
                context,
                detail: actual,
            },
        ) => {
            assert_eq!(context, DOCS_CONTEXT);
            assert_eq!(actual, detail);
        }
        (
            Expect::NonMonotone(previous, next),
            crate::segment::SegmentError::NonMonotoneDocId {
                previous: actual_previous,
                next: actual_next,
            },
        ) => {
            assert_eq!((actual_previous, actual_next), (previous, next));
        }
        (
            Expect::LimitExceeded(limit, requested),
            crate::segment::SegmentError::LimitExceeded {
                limit: actual_limit,
                requested: actual_requested,
            },
        ) => {
            assert_eq!((actual_limit, actual_requested), (limit, requested));
        }
        (
            Expect::InvalidVarint(context),
            crate::segment::SegmentError::InvalidVarint {
                context: actual_context,
            },
        ) => {
            assert_eq!(actual_context, context);
        }
        (expect, other) => panic!(
            "expected {:?}, got {other:?}",
            match expect {
                Expect::Corrupt(detail) => format!("Corrupt({detail})"),
                Expect::NonMonotone(previous, next) => {
                    format!("NonMonotoneDocId({previous},{next})")
                }
                Expect::LimitExceeded(limit, requested) => {
                    format!("LimitExceeded({limit},{requested})")
                }
                Expect::InvalidVarint(context) => format!("InvalidVarint({context})"),
            }
        ),
    }
}

/// An always-cancelled test cancellation source.
struct AlwaysCancelled;

impl crate::analysis::Cancellation for AlwaysCancelled {
    fn is_cancelled(&self) -> bool {
        true
    }
}

fn latch_error(error: crate::segment::SegmentError) {
    match error {
        crate::segment::SegmentError::Corrupt { context, detail } => {
            assert_eq!(context, DOCS_CONTEXT);
            assert_eq!(detail, "cursor previously failed");
        }
        other => panic!("expected the latched cursor error, got {other:?}"),
    }
}

/// Open a real public document-ID facade over `bytes`, assert the literal prefix,
/// trigger the intended error, then prove the latch/current/cancellation schedule.
fn assert_facade_latch(
    bytes: &[u8],
    segment_docs: u64,
    limits: &SegmentLimits,
    prefix: &[u64],
    expect: Expect,
    advance_target: u64,
) {
    use crate::segment::postings::DocIdPostingsReader;
    let decoder = super::docs_postings::DocIdPostingsDecoder::new(bytes, segment_docs, limits)
        .expect("facade fixture opens");
    let mut cursor = DocIdPostingsReader::from_docs(decoder);
    let mut current = None;
    for expected in prefix {
        let posting = cursor.next().expect("prefix posting").expect("some prefix");
        assert_eq!(posting.doc_id, *expected, "accepted prefix");
        current = Some(posting.doc_id);
    }
    // First error on `next`.
    assert_expected_error(cursor.next().expect_err("next must fail"), expect);
    assert_post_error_schedule(&mut cursor, current.unwrap_or(0));

    // Second fresh cursor: the same first error through `advance`, followed by the
    // identical post-error schedule on that same cursor.
    let decoder = super::docs_postings::DocIdPostingsDecoder::new(bytes, segment_docs, limits)
        .expect("facade fixture reopens");
    let mut cursor = DocIdPostingsReader::from_docs(decoder);
    let mut last = 0;
    for expected in prefix {
        assert_eq!(
            cursor
                .advance(*expected)
                .expect("prefix advance")
                .expect("some")
                .doc_id,
            *expected
        );
        last = *expected;
    }
    assert_expected_error(
        cursor
            .advance(advance_target)
            .expect_err("advance must fail"),
        expect,
    );
    assert_post_error_schedule(&mut cursor, last);
}

/// The prescribed post-error contract on the exact cursor that already failed:
/// a formerly successful id may never escape, cancellation is polled first and
/// cannot clear the latch, and the latch persists afterwards.
fn assert_post_error_schedule(
    cursor: &mut crate::segment::postings::DocIdPostingsReader<'_>,
    old: u64,
) {
    latch_error(
        cursor
            .advance(old)
            .expect_err("advance must report the latch"),
    );
    latch_error(cursor.next().expect_err("next must report the latch"));
    assert!(matches!(
        cursor.next_with(&AlwaysCancelled),
        Err(crate::segment::SegmentError::Cancelled)
    ));
    assert!(matches!(
        cursor.advance_with(old, &AlwaysCancelled),
        Err(crate::segment::SegmentError::Cancelled)
    ));
    latch_error(
        cursor
            .next_with(&crate::analysis::NeverCancel)
            .expect_err("still latched"),
    );
    latch_error(
        cursor
            .advance(old)
            .expect_err("still latched after advance"),
    );
}

/// Cancelled exactly once, then clear.
struct CancelOnce(std::cell::Cell<bool>);

impl CancelOnce {
    fn new() -> Self {
        Self(std::cell::Cell::new(true))
    }
}

impl crate::analysis::Cancellation for CancelOnce {
    fn is_cancelled(&self) -> bool {
        self.0.replace(false)
    }
}

/// Always cancelled and counts polls.
struct CountedCancelled(std::cell::Cell<u64>);

impl CountedCancelled {
    fn new() -> Self {
        Self(std::cell::Cell::new(0))
    }

    fn polls(&self) -> u64 {
        self.0.get()
    }
}

impl crate::analysis::Cancellation for CountedCancelled {
    fn is_cancelled(&self) -> bool {
        self.0.set(self.0.get() + 1);
        true
    }
}

/// Rebuild a real segment container with mutated section bodies, preserving every
/// feature and each section's flags/aux, so only the intended semantic change is
/// new and outer integrity is recomputed.
fn rebuild_preserving(
    reader: &SegmentReader,
    mutate: impl FnOnce(&mut Vec<(SectionKind, u16, u64, Vec<u8>)>),
) -> Vec<u8> {
    let mut sections: Vec<(SectionKind, u16, u64, Vec<u8>)> = reader
        .sections()
        .iter()
        .map(|section| {
            let start = section.offset as usize;
            let end = start + section.length as usize;
            (
                section.kind,
                section.flags,
                section.aux,
                reader.bytes()[start..end].to_vec(),
            )
        })
        .collect();
    mutate(&mut sections);
    let mut builder = ContainerBuilder::new(ContainerKind::Segment, reader.doc_count());
    for (id, version) in reader.required_features() {
        builder.require_feature(*id, *version);
    }
    for (id, version) in reader.optional_features() {
        builder.optional_feature(*id, *version);
    }
    for (kind, flags, aux, body) in sections {
        builder.section(kind, flags, aux, body);
    }
    builder.build().expect("rebuild")
}

// ---------------------------------------------------------------------------
// F06 control fixture, schema locator and integrity-preserving mutations
// ---------------------------------------------------------------------------

/// Which capability mix the five-field control fixture uses.
#[derive(Clone, Copy, PartialEq, Eq)]
enum ControlDetail {
    /// d=Docs, f=DocsAndFreqs, p=Positions (descriptor v2 + required E).
    Reduced,
    /// All lexical fields Positions (descriptor v1 + adaptive family).
    DefaultPositions,
}

fn control_schema(detail: ControlDetail) -> Schema {
    let (d, f) = match detail {
        ControlDetail::Reduced => (PostingsDetail::Docs, PostingsDetail::DocsAndFreqs),
        ControlDetail::DefaultPositions => (PostingsDetail::Positions, PostingsDetail::Positions),
    };
    let text = |name: &str, options: FieldOptions, detail: PostingsDetail| {
        FieldDefinition::new(name, FieldType::Text, Cardinality::Single, options)
            .with_analyzer("standard_folded")
            .with_postings_detail(detail)
    };
    Schema::new(
        vec![
            text("d", FieldOptions::new(true, true, false), d),
            text("f", FieldOptions::new(true, true, false), f),
            FieldDefinition::new(
                "n",
                FieldType::U64,
                Cardinality::Single,
                FieldOptions::new(false, true, false),
            ),
            text(
                "p",
                FieldOptions::new(true, true, false),
                PostingsDetail::Positions,
            ),
            FieldDefinition::new(
                "u",
                FieldType::Text,
                Cardinality::Single,
                FieldOptions::new(false, true, false),
            ),
        ],
        None,
    )
    .expect("control schema")
}

fn control_document() -> SegmentDocument {
    let mut document = SegmentDocument::new(DocumentKey::new("a").expect("key"));
    for field in ["d", "f", "p"] {
        document
            .insert(
                field,
                FieldValues::Single(FieldValue::Text("alpha".to_owned())),
            )
            .expect("insert text");
    }
    document
        .insert("n", FieldValues::Single(FieldValue::U64(7)))
        .expect("insert n");
    document
        .insert(
            "u",
            FieldValues::Single(FieldValue::Text("omega".to_owned())),
        )
        .expect("insert u");
    document
}

fn build_control(detail: ControlDetail) -> Vec<u8> {
    let mut builder = SegmentBuilder::new(control_schema(detail), AnalyzerRegistry::builtin())
        .expect("builder")
        .with_layout(Layout::Insertion);
    builder.add_document(control_document()).expect("add");
    builder.build().expect("build").bytes
}

fn build_control_documents(detail: ControlDetail, keys: &[&str]) -> Vec<u8> {
    let mut builder = SegmentBuilder::new(control_schema(detail), AnalyzerRegistry::builtin())
        .expect("builder")
        .with_layout(Layout::Insertion);
    for key in keys {
        builder
            .add_document(SegmentDocument::new(DocumentKey::new(*key).expect("key")))
            .expect("add");
    }
    builder.build().expect("build").bytes
}

fn control_fixture() -> Vec<u8> {
    build_control(ControlDetail::Reduced)
}

/// Preliminary outer-integrity check, then the ordinary reader. Feature support is
/// deliberately *not* negotiated here so an unknown required version still reaches
/// the reader's normal `UnsupportedFeature` path.
fn open_err_or_reader(
    bytes: Vec<u8>,
    limits: SegmentLimits,
) -> Result<(), crate::segment::SegmentError> {
    crate::segment::format::parse_container(&bytes, &limits).expect("outer integrity");
    SegmentReader::open(bytes, limits).map(|_| ())
}

/// Locate the fields of a canonical descriptor-v2 schema body without searching
/// for byte values.
struct FieldOffsets {
    name: String,
    type_at: usize,
    options_at: usize,
    detail_at: usize,
    analyzer_presence_and_binding: (usize, usize),
}

fn read_u16(bytes: &[u8], at: usize) -> u16 {
    u16::from_le_bytes([bytes[at], bytes[at + 1]])
}

fn schema_offsets(reader: &SegmentReader) -> Vec<FieldOffsets> {
    use crate::segment::format::ByteReader;
    let body = schema_body(reader);
    let mut at = ByteReader::new(body);
    assert_eq!(at.u16("schema version").expect("version"), 2);
    let count = at.u32("schema field count").expect("count");
    assert_eq!(count, 5, "control C has five fields");
    // Exact canonical ID/name/detail-byte triples for control C.
    let expected: [(u32, &str, u8); 5] = [
        (0, "d", 0),
        (1, "f", 1),
        (2, "n", 2),
        (3, "p", 2),
        (4, "u", 2),
    ];
    let mut fields = Vec::with_capacity(expected.len());
    for (expected_id, expected_name, expected_detail) in expected {
        let id = at.u32("field id").expect("field id");
        assert_eq!(id, expected_id, "canonical field id");
        let name_bytes = at.len_prefixed_u16("field name").expect("field name");
        let name = std::str::from_utf8(name_bytes)
            .expect("utf8 name")
            .to_owned();
        assert_eq!(name, expected_name, "canonical field name");
        let type_at = at.position();
        at.u8("field type tag").expect("type");
        at.u8("cardinality").expect("cardinality");
        let options_at = at.position();
        at.u8("field options").expect("options");
        let detail_at = at.position();
        assert_eq!(
            at.u8("postings detail").expect("detail"),
            expected_detail,
            "canonical detail tag for {name}"
        );
        let analysis_start = at.position();
        let analyzer_present = at.u8("binding presence").expect("binding presence");
        if analyzer_present == 1 {
            at.len_prefixed_u16("analyzer id").expect("analyzer id");
            at.len_prefixed_u16("analyzer version")
                .expect("analyzer version");
            at.bytes(32, "analyzer fingerprint")
                .expect("analyzer fingerprint");
        }
        let analysis_end = at.position();
        // The control fixture has no normalizer binding.
        assert_eq!(
            at.u8("binding presence").expect("normalizer presence"),
            0,
            "control C has no normalizer binding"
        );
        assert_eq!(at.u16("field reserved").expect("reserved"), 0);
        fields.push(FieldOffsets {
            name,
            type_at,
            options_at,
            detail_at,
            analyzer_presence_and_binding: (analysis_start, analysis_end),
        });
    }
    assert_eq!(
        at.u8("primary timestamp present")
            .expect("primary timestamp"),
        0
    );
    at.expect_end("schema").expect("exact schema end");
    fields
}

fn schema_body(reader: &SegmentReader) -> &[u8] {
    let entry = reader
        .sections()
        .iter()
        .find(|section| section.kind == SectionKind::Schema)
        .expect("schema section");
    let start = entry.offset as usize;
    &reader.bytes()[start..start + entry.length as usize]
}

fn schema_descriptor_version(reader: &SegmentReader) -> u16 {
    read_u16(schema_body(reader), 0)
}

fn section_body_mut(
    sections: &mut [(SectionKind, u16, u64, Vec<u8>)],
    kind: SectionKind,
) -> &mut Vec<u8> {
    &mut sections
        .iter_mut()
        .find(|(section_kind, _, _, _)| *section_kind == kind)
        .unwrap_or_else(|| panic!("missing {kind:?} section"))
        .3
}

fn schema_body_mut(sections: &mut [(SectionKind, u16, u64, Vec<u8>)]) -> &mut Vec<u8> {
    section_body_mut(sections, SectionKind::Schema)
}

fn dictionary_body_mut(sections: &mut [(SectionKind, u16, u64, Vec<u8>)]) -> &mut Vec<u8> {
    section_body_mut(sections, SectionKind::Dictionary)
}

fn postings_body_mut(sections: &mut [(SectionKind, u16, u64, Vec<u8>)]) -> &mut Vec<u8> {
    section_body_mut(sections, SectionKind::Postings)
}

fn first_marker(reader: &SegmentReader, field_id: u32, term: &str) -> u8 {
    let entry = reader
        .dictionary()
        .expect("dictionary")
        .lookup(field_id, term)
        .expect("entry");
    let postings = reader
        .sections()
        .iter()
        .find(|section| section.kind == SectionKind::Postings)
        .expect("postings section");
    reader.bytes()[postings.offset as usize + entry.postings_offset as usize]
}

/// Full container parts, parsed without feature-support negotiation so a row may
/// deliberately declare an unsupported required version.
#[allow(clippy::type_complexity)]
fn container_parts(
    bytes: &[u8],
) -> (
    u64,
    Vec<(u16, u16)>,
    Vec<(u16, u16)>,
    Vec<(SectionKind, u16, u64, Vec<u8>)>,
) {
    let limits = SegmentLimits::default();
    let view = crate::segment::format::parse_container(bytes, &limits).expect("parse container");
    let sections = view
        .sections()
        .iter()
        .map(|section| {
            let start = section.offset as usize;
            let end = start + section.length as usize;
            (
                section.kind,
                section.flags,
                section.aux,
                bytes[start..end].to_vec(),
            )
        })
        .collect();
    (
        view.doc_count(),
        view.required_features().to_vec(),
        view.optional_features().to_vec(),
        sections,
    )
}

fn rebuild_container(
    doc_count: u64,
    required: &[(u16, u16)],
    optional: &[(u16, u16)],
    sections: Vec<(SectionKind, u16, u64, Vec<u8>)>,
) -> Vec<u8> {
    let mut builder = ContainerBuilder::new(ContainerKind::Segment, doc_count);
    for (id, version) in required {
        builder.require_feature(*id, *version);
    }
    for (id, version) in optional {
        builder.optional_feature(*id, *version);
    }
    for (kind, flags, aux, body) in sections {
        builder.section(kind, flags, aux, body);
    }
    builder.build().expect("rebuild container")
}

fn with_required_features(bytes: &[u8], mutate: impl FnOnce(&mut Vec<(u16, u16)>)) -> Vec<u8> {
    let (doc_count, mut required, optional, sections) = container_parts(bytes);
    mutate(&mut required);
    rebuild_container(doc_count, &required, &optional, sections)
}

fn without_required(bytes: &[u8], feature: u16) -> Vec<u8> {
    with_required_features(bytes, |required| required.retain(|(id, _)| *id != feature))
}

fn with_optional_features(bytes: &[u8], mutate: impl FnOnce(&mut Vec<(u16, u16)>)) -> Vec<u8> {
    let (doc_count, required, mut optional, sections) = container_parts(bytes);
    mutate(&mut optional);
    rebuild_container(doc_count, &required, &optional, sections)
}

// ---------------------------------------------------------------------------
// F08 — quantitative reader, resource and cache closure
// ---------------------------------------------------------------------------

/// Two documents with genuine frequencies 3 and 1 for `alpha`, giving 4
/// occurrences and therefore exactly 20 positional components.
fn frequency_fixture(detail: PostingsDetail) -> Vec<u8> {
    build_single_field(detail, &[("a", "alpha alpha alpha"), ("b", "alpha")]).bytes
}

#[test]
fn perf07e_f08_detail_limits_certificates_and_owners() {
    use crate::segment::metadata::MetadataBudget;

    let limits = SegmentLimits::default();
    let capacity = 256 * 1024 * 1024;

    // ---- Docs document-ID views on one admitted owner. ----
    {
        let budget = MetadataBudget::new(capacity);
        assert_eq!(budget.used(), 0);
        let (reader, _state) = admit(frequency_fixture(PostingsDetail::Docs), limits, &budget);
        let baseline = budget.used();
        for attempt in 0..2 {
            reset_observations();
            let mut cursor = reader.doc_ids(0, "alpha").expect("doc ids").expect("term");
            assert_eq!(drain_cursor(&mut cursor), vec![0, 1]);
            assert_eq!(e_observations(), (2, 0), "Docs {attempt}");
            assert_eq!(b_observations(), (0, 0, 0, 0, 0, 0, 0, 0), "Docs {attempt}");
            assert_eq!(occurrence_observations(), (0, 0), "Docs {attempt}");
            assert_eq!(budget.used(), baseline, "Docs {attempt} keeps baseline");
            drop(cursor);
            assert_eq!(budget.used(), baseline, "Docs {attempt} cursor released");
        }
        drop(reader);
        drop(_state);
        assert_eq!(budget.used(), 0, "Docs owner released");
    }

    // ---- DocsAndFreqs document-ID views read frequencies only. ----
    {
        let budget = MetadataBudget::new(capacity);
        let (reader, _state) = admit(
            frequency_fixture(PostingsDetail::DocsAndFreqs),
            limits,
            &budget,
        );
        let baseline = budget.used();
        for attempt in 0..2 {
            reset_observations();
            let mut cursor = reader.doc_ids(0, "alpha").expect("doc ids").expect("term");
            assert_eq!(drain_cursor(&mut cursor), vec![0, 1]);
            assert_eq!(e_observations(), (0, 2), "DF {attempt}");
            assert_eq!(
                b_observations(),
                (0, 0, 0, 1, 0, 0, 0, 0),
                "DF {attempt} ordinary finish but no positional fact"
            );
            assert_eq!(occurrence_observations(), (0, 0), "DF {attempt}");
            assert_eq!(budget.used(), baseline, "DF {attempt} keeps baseline");
            drop(cursor);
            assert_eq!(budget.used(), baseline, "DF {attempt} cursor released");
        }
        drop(reader);
        drop(_state);
        assert_eq!(budget.used(), 0, "DF owner released");
    }

    // ---- Healthy Positions owner: first traversal, warm repeat, full read. ----
    {
        let budget = MetadataBudget::new(capacity);
        let (reader, _state) = admit(
            frequency_fixture(PostingsDetail::Positions),
            limits,
            &budget,
        );
        let baseline = budget.used();

        reset_observations();
        let mut cursor = reader.doc_ids(0, "alpha").expect("doc ids").expect("term");
        assert_eq!(drain_cursor(&mut cursor), vec![0, 1]);
        assert_eq!(e_observations(), (0, 2), "P first frequency validation");
        assert_eq!(b_observations(), (20, 20, 0, 1, 1, 1, 0, 0), "P first");
        assert_eq!(
            occurrence_observations(),
            (0, 0),
            "P first allocates no occurrences"
        );
        drop(cursor);
        let with_table = budget.used();
        assert!(with_table > baseline, "P first retains one charged table");

        reset_observations();
        let mut cursor = reader.doc_ids(0, "alpha").expect("doc ids").expect("term");
        assert_eq!(drain_cursor(&mut cursor), vec![0, 1]);
        assert_eq!(e_observations(), (0, 2), "P repeat keeps frequency work");
        assert_eq!(b_observations(), (0, 0, 1, 0, 0, 0, 0, 0), "P repeat");
        assert_eq!(occurrence_observations(), (0, 0), "P repeat");
        assert_eq!(budget.used(), with_table, "P repeat reuses the table");
        drop(cursor);

        reset_observations();
        let mut full = reader
            .postings(0, "alpha")
            .expect("postings")
            .expect("term");
        let mut components = 0;
        while let Some(posting) = full.next().expect("next") {
            components += posting.occurrences.len() * 5;
        }
        assert_eq!(components, 20, "full read keeps every position");
        assert_eq!(e_observations(), (0, 2), "full read frequencies");
        assert_eq!(b_observations(), (20, 20, 0, 1, 0, 0, 0, 0), "full read");
        drop(full);
        assert_eq!(
            budget.used(),
            with_table,
            "full read retains the same table"
        );
        drop(reader);
        drop(_state);
        assert_eq!(budget.used(), 0, "healthy P owner released");
    }

    // ---- Partial, no-EOF and cancellation histories, each on a fresh owner. ----
    let histories: [(&str, History); 3] = [
        ("partial-drop", History::PartialDrop),
        ("all-postings-no-eof", History::AllPostingsNoEof),
        ("cancel-resume", History::CancelResume),
    ];
    for (label, history) in histories {
        let budget = MetadataBudget::new(capacity);
        let (reader, _state) = admit(
            frequency_fixture(PostingsDetail::Positions),
            limits,
            &budget,
        );
        let baseline = budget.used();
        reset_observations();
        let mut cursor = reader.doc_ids(0, "alpha").expect("doc ids").expect("term");
        match history {
            History::PartialDrop => {
                assert_eq!(cursor.next().expect("first").expect("some").doc_id, 0);
                assert_eq!(e_observations(), (0, 1), "{label}");
                assert_eq!(b_observations(), (15, 15, 0, 0, 0, 0, 0, 0), "{label}");
            }
            History::AllPostingsNoEof => {
                assert_eq!(cursor.next().expect("first").expect("some").doc_id, 0);
                assert_eq!(cursor.next().expect("second").expect("some").doc_id, 1);
                assert_eq!(e_observations(), (0, 2), "{label}");
                assert_eq!(b_observations(), (20, 20, 0, 0, 0, 0, 0, 0), "{label}");
            }
            History::CancelResume => {
                assert_eq!(cursor.next().expect("first").expect("some").doc_id, 0);
                assert!(matches!(
                    cursor.next_with(&AlwaysCancelled),
                    Err(crate::segment::SegmentError::Cancelled)
                ));
                assert_eq!(e_observations(), (0, 1), "{label} after cancellation");
                assert_eq!(
                    b_observations(),
                    (15, 15, 0, 0, 0, 0, 0, 0),
                    "{label} after cancellation"
                );
                assert_eq!(occurrence_observations(), (0, 0), "{label} cancelled");
                assert_eq!(budget.used(), baseline, "{label} cancelled baseline");
                assert_eq!(
                    cursor
                        .next_with(&crate::analysis::NeverCancel)
                        .expect("resume")
                        .expect("some")
                        .doc_id,
                    1
                );
                assert!(
                    cursor
                        .next_with(&crate::analysis::NeverCancel)
                        .expect("resumed eof")
                        .is_none()
                );
                // A cancelled cursor never regains clean-finish publication.
                assert_eq!(e_observations(), (0, 2), "{label} after resumed EOF");
                assert_eq!(
                    b_observations(),
                    (20, 20, 0, 0, 0, 0, 0, 0),
                    "{label} after resumed EOF"
                );
            }
        }
        assert_eq!(occurrence_observations(), (0, 0), "{label} before recovery");
        assert_eq!(budget.used(), baseline, "{label} unpublished baseline");
        drop(cursor);
        assert_eq!(
            budget.used(),
            baseline,
            "{label} interrupted cursor released"
        );

        // Fresh cursor on the same owner must revalidate from cold.
        reset_observations();
        let mut fresh = reader.doc_ids(0, "alpha").expect("doc ids").expect("term");
        assert_eq!(drain_cursor(&mut fresh), vec![0, 1]);
        assert_eq!(e_observations(), (0, 2), "{label} recovery frequencies");
        assert_eq!(
            b_observations(),
            (20, 20, 0, 1, 1, 1, 0, 0),
            "{label} recovery revalidates and publishes"
        );
        assert_eq!(occurrence_observations(), (0, 0), "{label} recovery");
        drop(fresh);
        drop(reader);
        drop(_state);
        assert_eq!(budget.used(), 0, "{label} owner released after recovery");
    }

    // ---- Real late error on the adaptive Positions payload. ----
    const P_ALPHA: [u8; 31] = [
        7, 1, 2, 4, 2, 2, 20, 0, 1, 3, 1, 0, 1, 0, 0, 5, 1, 1, 0, 6, 11, 1, 1, 0, 12, 17, 0, 1, 0,
        0, 5,
    ];
    let pristine = frequency_fixture(PostingsDetail::Positions);
    let pristine_reader = SegmentReader::open(pristine.clone(), limits).expect("pristine");
    let entry = pristine_reader
        .dictionary()
        .expect("dictionary")
        .lookup(0, "alpha")
        .expect("entry")
        .clone();
    assert_eq!(entry.doc_freq, 2);
    assert_eq!(entry.postings_length, 31);
    let postings_section = pristine_reader
        .sections()
        .iter()
        .find(|section| section.kind == SectionKind::Postings)
        .copied()
        .expect("postings section");
    let alpha_start = postings_section.offset as usize + entry.postings_offset as usize;
    assert_eq!(
        &pristine_reader.bytes()[alpha_start..alpha_start + 31],
        &P_ALPHA,
        "independent 31-byte Positions payload"
    );
    let corrupted = rebuild_preserving(&pristine_reader, |sections| {
        let postings = postings_body_mut(sections);
        assert_eq!(postings[entry.postings_offset as usize + 10], 1);
        postings[entry.postings_offset as usize + 10] = 0;
    });
    drop(pristine_reader);
    crate::segment::format::parse_container(&corrupted, &limits).expect("outer integrity");
    {
        let budget = MetadataBudget::new(capacity);
        let (reader, _state) = admit(corrupted.clone(), limits, &budget);
        let baseline = budget.used();
        reset_observations();
        let mut cursor = reader.doc_ids(0, "alpha").expect("doc ids").expect("term");
        assert_eq!(cursor.next().expect("first").expect("some").doc_id, 0);
        assert_eq!(e_observations(), (0, 1), "error history first");
        assert_eq!(b_observations(), (15, 15, 0, 0, 0, 0, 0, 0));
        assert_eq!(occurrence_observations(), (0, 0));
        assert_eq!(budget.used(), baseline, "error history accepted prefix");
        match cursor.next() {
            Err(crate::segment::SegmentError::ZeroFrequency { doc_id }) => {
                assert_eq!(doc_id, 1);
            }
            other => panic!("expected ZeroFrequency(1), got {other:?}"),
        }
        assert_eq!(e_observations(), (0, 2), "error history");
        assert_eq!(b_observations(), (15, 15, 0, 0, 0, 0, 0, 0));
        assert_eq!(occurrence_observations(), (0, 0));
        assert_eq!(budget.used(), baseline, "ZeroFrequency leaves baseline");
        match cursor.next() {
            Err(crate::segment::SegmentError::Truncated {
                context,
                needed,
                available,
            }) => {
                assert_eq!(context, "doc id delta");
                assert_eq!((needed, available), (1, 0));
            }
            other => panic!("expected the truncated doc delta, got {other:?}"),
        }
        assert_eq!(
            e_observations(),
            (0, 2),
            "truncated retry changes no counters"
        );
        assert_eq!(b_observations(), (15, 15, 0, 0, 0, 0, 0, 0));
        assert_eq!(occurrence_observations(), (0, 0));
        assert_eq!(budget.used(), baseline, "Truncated leaves baseline");
        drop(cursor);
        assert_eq!(budget.used(), baseline, "failed cursor released");

        // A retry on the same corrupted owner repeats the same failure and still
        // publishes nothing.
        reset_observations();
        let mut retry = reader.doc_ids(0, "alpha").expect("doc ids").expect("term");
        assert_eq!(retry.next().expect("first").expect("some").doc_id, 0);
        match retry.next() {
            Err(crate::segment::SegmentError::ZeroFrequency { doc_id }) => {
                assert_eq!(doc_id, 1);
            }
            other => panic!("expected ZeroFrequency(1) on retry, got {other:?}"),
        }
        assert_eq!(e_observations(), (0, 2), "retry");
        assert_eq!(b_observations(), (15, 15, 0, 0, 0, 0, 0, 0), "retry");
        assert_eq!(occurrence_observations(), (0, 0), "retry");
        assert_eq!(budget.used(), baseline, "failed same-owner retry baseline");
        drop(retry);
        assert_eq!(budget.used(), baseline, "retry cursor released");
        drop(reader);
        drop(_state);
        assert_eq!(budget.used(), 0, "corrupted owner released");
    }
    {
        // A separate healthy owner recovers fully.
        let budget = MetadataBudget::new(capacity);
        let (reader, _state) = admit(
            frequency_fixture(PostingsDetail::Positions),
            limits,
            &budget,
        );
        reset_observations();
        let mut cursor = reader.doc_ids(0, "alpha").expect("doc ids").expect("term");
        assert_eq!(drain_cursor(&mut cursor), vec![0, 1]);
        assert_eq!(e_observations(), (0, 2));
        assert_eq!(b_observations(), (20, 20, 0, 1, 1, 1, 0, 0));
        assert_eq!(occurrence_observations(), (0, 0));
        drop(cursor);
        drop(reader);
        drop(_state);
        assert_eq!(budget.used(), 0, "separate healthy recovery owner released");
    }

    // ---- Sibling Fields, independent identical-bytes owner, last-owner release. ----
    let mixed = mixed_field_fixture();
    let budget_a = MetadataBudget::new(capacity);
    let budget_b = MetadataBudget::new(capacity);
    assert_eq!(budget_a.used(), 0);
    assert_eq!(budget_b.used(), 0);
    let (reader_a, state_a) = admit(mixed.clone(), limits, &budget_a);
    let baseline_a = budget_a.used();
    assert!(baseline_a > 0);
    // Docs field never certifies a Positions fact.
    reset_observations();
    let mut docs_cursor = reader_a
        .doc_ids(0, "alpha")
        .expect("doc ids")
        .expect("term");
    assert_eq!(drain_cursor(&mut docs_cursor), vec![0, 1]);
    assert_eq!(e_observations(), (2, 0), "A.d");
    assert_eq!(b_observations(), (0, 0, 0, 0, 0, 0, 0, 0), "A.d");
    assert_eq!(occurrence_observations(), (0, 0));
    assert_eq!(budget_a.used(), baseline_a, "A.d leaves the baseline");
    // DF validates frequencies but publishes no positional fact.
    reset_observations();
    let mut df_cursor = reader_a
        .doc_ids(1, "alpha")
        .expect("doc ids")
        .expect("term");
    assert_eq!(drain_cursor(&mut df_cursor), vec![0, 1]);
    assert_eq!(e_observations(), (0, 2), "A.f");
    assert_eq!(b_observations(), (0, 0, 0, 1, 0, 0, 0, 0), "A.f");
    assert_eq!(occurrence_observations(), (0, 0));
    assert_eq!(budget_a.used(), baseline_a, "A.f leaves the baseline");
    // Positions field is a different real extent and starts cold.
    reset_observations();
    let mut p_cursor = reader_a
        .doc_ids(3, "alpha")
        .expect("doc ids")
        .expect("term");
    assert_eq!(drain_cursor(&mut p_cursor), vec![0, 1]);
    assert_eq!(e_observations(), (0, 2), "A.p first");
    assert_eq!(b_observations(), (20, 20, 0, 1, 1, 1, 0, 0), "A.p first");
    assert_eq!(occurrence_observations(), (0, 0));
    // Repeat establishes an actually warm fact.
    reset_observations();
    let mut p_repeat = reader_a
        .doc_ids(3, "alpha")
        .expect("doc ids")
        .expect("term");
    assert_eq!(drain_cursor(&mut p_repeat), vec![0, 1]);
    assert_eq!(e_observations(), (0, 2), "A.p repeat");
    assert_eq!(b_observations(), (0, 0, 1, 0, 0, 0, 0, 0), "A.p repeat");
    assert_eq!(occurrence_observations(), (0, 0), "A.p repeat");
    // An independently admitted owner from identical bytes cannot borrow the fact.
    let (reader_b, state_b) = admit(mixed.clone(), limits, &budget_b);
    reset_observations();
    let mut b_cursor = reader_b
        .doc_ids(3, "alpha")
        .expect("doc ids")
        .expect("term");
    assert_eq!(drain_cursor(&mut b_cursor), vec![0, 1]);
    assert_eq!(e_observations(), (0, 2), "B.p first");
    assert_eq!(b_observations(), (20, 20, 0, 1, 1, 1, 0, 0), "B.p first");
    assert_eq!(occurrence_observations(), (0, 0));
    drop(docs_cursor);
    drop(df_cursor);
    drop(p_cursor);
    drop(p_repeat);
    drop(b_cursor);
    drop(reader_a);
    drop(state_a);
    assert_eq!(budget_a.used(), 0, "owner A releases while B lives");
    drop(reader_b);
    drop(state_b);
    assert_eq!(budget_b.used(), 0, "owner B releases");

    // ---- Last-owner release with two readers over one retained state. ----
    {
        let budget = MetadataBudget::new(capacity);
        assert_eq!(budget.used(), 0);
        let bytes = frequency_fixture(PostingsDetail::Positions);
        let state = super::reader::VerifiedSegmentState::build_cached(
            std::sync::Arc::new(bytes),
            limits,
            &budget,
        )
        .expect("cache build")
        .expect("admitted");
        let first = SegmentReader::from_shared(std::sync::Arc::clone(&state));
        let second = SegmentReader::from_shared(std::sync::Arc::clone(&state));
        let admitted_charge = budget.used();
        assert!(admitted_charge > 0);
        reset_observations();
        let mut cursor = first.doc_ids(0, "alpha").expect("doc ids").expect("term");
        assert_eq!(drain_cursor(&mut cursor), vec![0, 1]);
        assert_eq!(e_observations(), (0, 2), "first reader");
        assert_eq!(b_observations(), (20, 20, 0, 1, 1, 1, 0, 0), "first reader");
        assert_eq!(occurrence_observations(), (0, 0), "first reader");
        drop(cursor);
        let with_table = budget.used();
        assert!(with_table > admitted_charge, "one table admission charged");
        drop(first);
        assert_eq!(
            budget.used(),
            with_table,
            "second reader retains the charge"
        );
        drop(state);
        assert_eq!(
            budget.used(),
            with_table,
            "only the second reader retains the owner"
        );
        reset_observations();
        let mut cursor = second.doc_ids(0, "alpha").expect("doc ids").expect("term");
        assert_eq!(drain_cursor(&mut cursor), vec![0, 1]);
        assert_eq!(e_observations(), (0, 2));
        assert_eq!(
            b_observations(),
            (0, 0, 1, 0, 0, 0, 0, 0),
            "second reader warm"
        );
        assert_eq!(occurrence_observations(), (0, 0), "second reader warm");
        drop(cursor);
        assert_eq!(budget.used(), with_table);
        drop(second);
        assert_eq!(budget.used(), 0, "last owner releases everything");
    }

    // ---- Optional-table refusal and its sticky repeat. ----
    {
        let budget = MetadataBudget::new(capacity);
        let (reader, _state) = admit(
            frequency_fixture(PostingsDetail::Positions),
            limits,
            &budget,
        );
        let baseline = budget.used();
        {
            let _guard = crate::segment::postings::perf07b_observation::FaultGuard::
                refuse_before_table_allocate();
            reset_observations();
            let mut cursor = reader.doc_ids(0, "alpha").expect("doc ids").expect("term");
            assert_eq!(drain_cursor(&mut cursor), vec![0, 1]);
            assert_eq!(e_observations(), (0, 2), "refusal frequencies");
            assert_eq!(b_observations(), (20, 20, 0, 1, 0, 0, 1, 0), "refusal");
            assert_eq!(occurrence_observations(), (0, 0), "refusal");
            assert_eq!(budget.used(), baseline, "refusal leaves baseline");
        }
        assert_eq!(budget.used(), baseline, "refused cursor released");
        reset_observations();
        let mut cursor = reader.doc_ids(0, "alpha").expect("doc ids").expect("term");
        assert_eq!(drain_cursor(&mut cursor), vec![0, 1]);
        assert_eq!(e_observations(), (0, 2), "sticky frequencies");
        assert_eq!(b_observations(), (20, 20, 0, 1, 0, 0, 0, 0), "sticky");
        assert_eq!(occurrence_observations(), (0, 0), "sticky");
        assert_eq!(budget.used(), baseline, "sticky refusal leaves baseline");
        drop(cursor);
        assert_eq!(budget.used(), baseline, "sticky cursor released");
        drop(reader);
        drop(_state);
        assert_eq!(budget.used(), 0, "refused owner released");
    }

    // ---- Decoded-entry limits on the public Docs facade. ----
    let docs_payload = [9u8, 1, 2, 2, 0, 1];
    {
        let limits2 = limits.with_max_decoded_entries(2);
        reset_observations();
        let decoder = super::docs_postings::DocIdPostingsDecoder::new(&docs_payload, 2, &limits2)
            .expect("open");
        let mut cursor = crate::segment::postings::DocIdPostingsReader::from_docs(decoder);
        assert_eq!(drain_cursor(&mut cursor), vec![0, 1]);
        assert_eq!(e_observations(), (2, 0), "limit2");
    }
    {
        let limits1 = limits.with_max_decoded_entries(1);
        reset_observations();
        let decoder = super::docs_postings::DocIdPostingsDecoder::new(&docs_payload, 2, &limits1)
            .expect("open");
        let mut cursor = crate::segment::postings::DocIdPostingsReader::from_docs(decoder);
        assert_eq!(cursor.next().expect("first").expect("some").doc_id, 0);
        match cursor.next() {
            Err(crate::segment::SegmentError::LimitExceeded { limit, requested }) => {
                assert_eq!((limit, requested), (1, 2));
            }
            other => panic!("expected the decoded-entry limit, got {other:?}"),
        }
        assert_eq!(e_observations(), (1, 0), "limit1 decodes one id varint");
    }

    // ---- Encoder allocation and fixed per-term maximum. ----
    let encoded = encode_doc_id_postings_block(2, &[0, 1], &limits).expect("encode");
    let total = encoded.len() as u64;
    assert_eq!(
        encode_doc_id_postings_block(2, &[0, 1], &limits.with_max_single_allocation(total))
            .expect("exact allocation"),
        encoded
    );
    match encode_doc_id_postings_block(2, &[0, 1], &limits.with_max_single_allocation(total - 1)) {
        Err(crate::segment::SegmentError::LimitExceeded { limit, requested }) => {
            assert_eq!((limit, requested), (total - 1, total));
        }
        other => panic!("expected the allocation limit, got {other:?}"),
    }
    let requested = (1u64 << 32) + 1;
    let payload = raw_blocked(requested, 0, 0, &[], &[], 0, 128, 0);
    match super::docs_postings::DocIdPostingsDecoder::new(&payload, requested, &limits) {
        Err(crate::segment::SegmentError::LimitExceeded {
            limit,
            requested: got,
        }) => {
            assert_eq!(limit, 1u64 << 32);
            assert_eq!(got, requested);
        }
        other => panic!("expected the per-term limit, got {other:?}"),
    }

    // ---- DF/P preflights through the real facade constructor. ----
    let df_payload = encode_adaptive_postings_block(
        2,
        &[
            Posting {
                doc_id: 0,
                freq: 3,
                occurrences: Vec::new(),
            },
            Posting {
                doc_id: 1,
                freq: 1,
                occurrences: Vec::new(),
            },
        ],
        &limits,
    )
    .expect("encode df");
    let tight = limits.with_max_decoded_entries(2);
    reset_observations();
    let full = crate::segment::postings::PostingsReader::new_adaptive(&df_payload, 2, &tight)
        .expect("df parse");
    let mut lean = crate::segment::postings::DocIdPostingsReader::from_full(full);
    match lean.next() {
        Err(crate::segment::SegmentError::LimitExceeded { limit, requested }) => {
            assert_eq!((limit, requested), (2, 3));
        }
        other => panic!("expected the DF frequency preflight, got {other:?}"),
    }
    assert_eq!(e_observations(), (0, 1), "DF preflight reads one frequency");
    assert_eq!(b_observations(), (0, 0, 0, 0, 0, 0, 0, 0));
    assert_eq!(occurrence_observations(), (0, 0));

    let positional_payload = encode_adaptive_postings_block(
        1,
        &[Posting {
            doc_id: 0,
            freq: 3,
            occurrences: vec![
                Occurrence {
                    position: 0,
                    position_length: 1,
                    value_index: 0,
                    start_offset: 0,
                    end_offset: 5,
                },
                Occurrence {
                    position: 1,
                    position_length: 1,
                    value_index: 0,
                    start_offset: 6,
                    end_offset: 11,
                },
                Occurrence {
                    position: 2,
                    position_length: 1,
                    value_index: 0,
                    start_offset: 12,
                    end_offset: 17,
                },
            ],
        }],
        &limits,
    )
    .expect("encode positional");
    let occurrence_bytes =
        crate::segment::metadata::element_bytes::<Occurrence>(3).expect("occurrence bytes");
    let tight_alloc = limits.with_max_single_allocation(occurrence_bytes - 1);
    reset_observations();
    let full = crate::segment::postings::PostingsReader::new_adaptive(
        &positional_payload,
        1,
        &tight_alloc,
    )
    .expect("positional parse");
    let mut lean = crate::segment::postings::DocIdPostingsReader::from_full(full);
    match lean.next() {
        Err(crate::segment::SegmentError::LimitExceeded { limit, requested }) => {
            assert_eq!(limit, occurrence_bytes - 1);
            assert_eq!(requested, occurrence_bytes);
        }
        other => panic!("expected the occurrence preflight, got {other:?}"),
    }
    assert_eq!(e_observations(), (0, 1), "P preflight reads one frequency");
    assert_eq!(b_observations(), (0, 0, 0, 0, 0, 0, 0, 0));
    assert_eq!(occurrence_observations(), (0, 0));
}

// ---------------------------------------------------------------------------
// W01 fixtures: corpus builders and the mixed reduced U schema
// ---------------------------------------------------------------------------

/// Build the six-document corpus for one lexical family.
fn build_corpus(
    label: &str,
    values: Vec<FieldValues>,
    detail: PostingsDetail,
) -> crate::segment::build::BuiltSegment {
    let schema = if label == "keyword" {
        keyword_schema(detail)
    } else {
        unit_schema_with(detail)
    };
    let mut builder = SegmentBuilder::new(schema, AnalyzerRegistry::builtin())
        .expect("builder")
        .with_layout(Layout::Insertion);
    // Fixed numeric values for keys a..f, shared by both lexical corpora.
    const NUMERIC: [i64; 6] = [30, 10, 20, 10, 40, 50];
    for (index, state) in values.into_iter().enumerate() {
        let mut document = SegmentDocument::new(
            DocumentKey::new(format!("{}", (b'a' + index as u8) as char)).expect("key"),
        );
        for field in ["d", "f", "p"] {
            document.insert(field, state.clone()).expect("insert state");
        }
        document
            .insert("n", FieldValues::Single(FieldValue::I64(NUMERIC[index])))
            .expect("insert n");
        builder.add_document(document).expect("add");
    }
    builder.build().expect("build")
}

/// d/f/p Text Multi with the selected detail and the unit `n` columnar field.
fn unit_schema_with(detail: PostingsDetail) -> Schema {
    let details = if detail == PostingsDetail::Positions {
        [
            PostingsDetail::Docs,
            PostingsDetail::DocsAndFreqs,
            PostingsDetail::Positions,
        ]
    } else {
        [detail, detail, detail]
    };
    let mut fields: Vec<FieldDefinition> = ["d", "f", "p"]
        .iter()
        .zip(details)
        .map(|(name, detail)| {
            FieldDefinition::new(
                *name,
                FieldType::Text,
                Cardinality::Multi,
                FieldOptions::new(true, true, false),
            )
            .with_analyzer("standard_folded")
            .with_postings_detail(detail)
        })
        .collect();
    fields.push(FieldDefinition::new(
        "n",
        FieldType::I64,
        Cardinality::Single,
        FieldOptions::new(false, true, true),
    ));
    Schema::new(fields, None).expect("unit schema")
}

/// The prescribed mixed reduced U schema: d Docs, f DocsAndFreqs, p Positions.
fn unit_schema() -> Schema {
    let fields = vec![
        FieldDefinition::new(
            "d",
            FieldType::Text,
            Cardinality::Multi,
            FieldOptions::new(true, true, false),
        )
        .with_analyzer("standard_folded")
        .with_postings_detail(PostingsDetail::Docs),
        FieldDefinition::new(
            "f",
            FieldType::Text,
            Cardinality::Multi,
            FieldOptions::new(true, true, false),
        )
        .with_analyzer("standard_folded")
        .with_postings_detail(PostingsDetail::DocsAndFreqs),
        FieldDefinition::new(
            "p",
            FieldType::Text,
            Cardinality::Multi,
            FieldOptions::new(true, true, false),
        )
        .with_analyzer("standard_folded")
        .with_postings_detail(PostingsDetail::Positions),
        FieldDefinition::new(
            "n",
            FieldType::I64,
            Cardinality::Single,
            FieldOptions::new(false, true, true),
        ),
    ];
    Schema::new(fields, None).expect("U schema")
}

/// Keyword counterpart of the U corpus.
fn keyword_schema(detail: PostingsDetail) -> Schema {
    let details = if detail == PostingsDetail::Positions {
        [
            PostingsDetail::Docs,
            PostingsDetail::DocsAndFreqs,
            PostingsDetail::Positions,
        ]
    } else {
        [detail, detail, detail]
    };
    let mut fields: Vec<FieldDefinition> = ["d", "f", "p"]
        .iter()
        .zip(details)
        .map(|(name, detail)| {
            FieldDefinition::new(
                *name,
                FieldType::Keyword,
                Cardinality::Multi,
                FieldOptions::new(true, true, false),
            )
            .with_normalizer("keyword")
            .with_postings_detail(detail)
        })
        .collect();
    // The same numeric column as the Text schema, so both corpora share the
    // canonical ids d0/f1/n2/p3 and one projection oracle.
    fields.push(FieldDefinition::new(
        "n",
        FieldType::I64,
        Cardinality::Single,
        FieldOptions::new(false, true, true),
    ));
    Schema::new(fields, None).expect("keyword schema")
}

/// Five-state boundary schema: d/f/p Multi Text (all five states are valid
/// under the existing Multi contract) with the selected detail.
fn boundary_schema(detail: PostingsDetail) -> Schema {
    let details = if detail == PostingsDetail::Positions {
        [
            PostingsDetail::Docs,
            PostingsDetail::DocsAndFreqs,
            PostingsDetail::Positions,
        ]
    } else {
        [detail, detail, detail]
    };
    let mut fields: Vec<FieldDefinition> = ["d", "f", "p"]
        .iter()
        .zip(details)
        .map(|(name, detail)| {
            FieldDefinition::new(
                *name,
                FieldType::Text,
                Cardinality::Multi,
                FieldOptions::new(true, true, false),
            )
            .with_analyzer("standard_folded")
            .with_postings_detail(detail)
        })
        .collect();
    fields.push(FieldDefinition::new(
        "n",
        FieldType::I64,
        Cardinality::Single,
        FieldOptions::new(false, true, true),
    ));
    Schema::new(fields, None).expect("boundary schema")
}

// ---------------------------------------------------------------------------
// F08 measurement helpers
// ---------------------------------------------------------------------------

/// One interrupted-traversal history.
#[derive(Clone, Copy)]
enum History {
    PartialDrop,
    AllPostingsNoEof,
    CancelResume,
}

fn reset_observations() {
    crate::segment::postings::perf07b_observation::reset();
    super::docs_postings::perf07e_observation::reset();
    crate::segment::postings::decode_observation::reset();
}

/// `(document_id_varints, frequency_calls)`.
fn e_observations() -> (u64, u64) {
    super::docs_postings::perf07e_observation::counts()
}

/// The frozen PERF-07-B counters in declaration order.
#[allow(clippy::type_complexity)]
fn b_observations() -> (u64, u64, u64, u64, u64, u64, u64, u64) {
    let counts = crate::segment::postings::perf07b_observation::counts();
    (
        counts.position_varints,
        counts.position_bytes,
        counts.cache_hits,
        counts.fully_validated_finishes,
        counts.inserted_keys,
        counts.cache_admissions,
        counts.cache_refusals,
        counts.cache_evictions,
    )
}

/// `(positional_vector_reserves, cached_posting_clones)`.
fn occurrence_observations() -> (u64, u64) {
    crate::segment::postings::decode_observation::counts()
}

/// Admit a real owner and keep both its reader and retained shared state so a row
/// can control drop order and observe the metadata charge.
fn admit(
    bytes: Vec<u8>,
    limits: SegmentLimits,
    budget: &std::sync::Arc<crate::segment::metadata::MetadataBudget>,
) -> (
    SegmentReader,
    std::sync::Arc<super::reader::VerifiedSegmentState>,
) {
    assert_eq!(budget.used(), 0, "fresh owner starts with an empty budget");
    let state = super::reader::VerifiedSegmentState::build_cached(
        std::sync::Arc::new(bytes),
        limits,
        budget,
    )
    .expect("cache build")
    .expect("budget admits the owner");
    assert!(budget.used() > 0, "admitted owner baseline is charged");
    let reader = SegmentReader::from_shared(std::sync::Arc::clone(&state));
    (reader, state)
}

/// Drain a document-ID cursor to terminal EOF.
fn drain_cursor(cursor: &mut crate::segment::postings::DocIdPostingsReader<'_>) -> Vec<u64> {
    let mut ids = Vec::new();
    while let Some(posting) = cursor.next().expect("next") {
        ids.push(posting.doc_id);
    }
    ids
}

/// Two documents in d(Docs 0), f(DF 1) and p(Positions 3) with the same text.
fn mixed_field_fixture() -> Vec<u8> {
    let mut builder = SegmentBuilder::new(
        control_schema(ControlDetail::Reduced),
        AnalyzerRegistry::builtin(),
    )
    .expect("builder")
    .with_layout(Layout::Insertion);
    for (key, text) in [("a", "alpha alpha alpha"), ("b", "alpha")] {
        let mut document = SegmentDocument::new(DocumentKey::new(key).expect("key"));
        for field in ["d", "f", "p"] {
            document
                .insert(
                    field,
                    FieldValues::Single(FieldValue::Text(text.to_owned())),
                )
                .expect("insert");
        }
        builder.add_document(document).expect("add");
    }
    builder.build().expect("build").bytes
}
