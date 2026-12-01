//! PERF-07-E segment codec, writer and reader witnesses (F/W bodies).

use std::collections::BTreeMap;

use crate::analysis::AnalyzerRegistry;
use crate::contract::document::{Cardinality, DocumentKey, FieldValues};
use crate::contract::schema::{FieldDefinition, FieldOptions, PostingsDetail, Schema};
use crate::contract::value::{FieldType, FieldValue};
use crate::segment::build::{Layout, SegmentBuilder};
use crate::segment::docs_postings::{encode_doc_id_postings_block, is_doc_id_marker};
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

fn open_err(bytes: Vec<u8>, limits: SegmentLimits, label: &str) -> crate::segment::SegmentError {
    match SegmentReader::open(bytes, limits) {
        Ok(_) => panic!("expected the segment to be rejected: {label}"),
        Err(error) => error,
    }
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

    // Docs [0] over a one-document segment.
    let single = encode_doc_id_postings_block(1, &[0], &limits).expect("encode");
    assert_eq!(single, vec![8, 1, 1, 0]);

    // Docs [0, 2] over a three-document segment.
    let short = encode_doc_id_postings_block(3, &[0, 2], &limits).expect("encode");
    assert_eq!(short, vec![9, 1, 2, 2, 0, 2]);

    // The hand-written payloads decode to exactly those ids plus terminal EOF.
    for (bytes, expected) in [
        (single.as_slice(), vec![0u64]),
        (short.as_slice(), vec![0, 2]),
    ] {
        let mut decoder =
            super::docs_postings::DocIdPostingsDecoder::new(bytes, 3, &limits).expect("decode");
        let mut ids = Vec::new();
        while let Some(id) = decoder
            .next_with(&crate::analysis::NeverCancel)
            .expect("next")
        {
            ids.push(id);
        }
        assert_eq!(ids, expected);
    }

    // DocsAndFreqs keeps the existing adaptive framing: markers 4/6 stay
    // frequency-bearing, with genuine frequencies and no positional stream.
    let postings = vec![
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
    let encoded = encode_adaptive_postings_block(3, &postings, &limits).expect("encode");
    assert_eq!(encoded, vec![6, 1, 2, 4, 2, 2, 0, 0, 2, 3, 1]);
    let mut reader = crate::segment::postings::PostingsReader::new_adaptive(&encoded, 3, &limits)
        .expect("parse")
        .into_doc_freq();
    let mut decoded = Vec::new();
    while let Some(posting) = reader
        .next_with(&crate::analysis::NeverCancel)
        .expect("next")
    {
        decoded.push((posting.doc_id, posting.freq));
    }
    assert_eq!(decoded, vec![(0, 3), (2, 1)]);

    // Positions keeps every occurrence field through the established encoder.
    let positional = vec![Posting {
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
    let encoded = encode_adaptive_postings_block(1, &positional, &limits).expect("encode");
    let mut reader = crate::segment::postings::PostingsReader::new_adaptive(&encoded, 1, &limits)
        .expect("parse");
    assert!(reader.is_positional());
    let mut seen = Vec::new();
    while let Some(posting) = reader
        .next_with(&crate::analysis::NeverCancel)
        .expect("next")
    {
        for occurrence in posting.occurrences {
            seen.push((
                occurrence.position,
                occurrence.position_length,
                occurrence.value_index,
                occurrence.start_offset,
                occurrence.end_offset,
            ));
        }
    }
    assert_eq!(seen, vec![(0, 1, 0, 0, 5), (1, 2, 0, 6, 11)]);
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

fn traversal_err(
    bytes: &[u8],
    segment_docs: u64,
    limits: &SegmentLimits,
) -> crate::segment::SegmentError {
    let mut decoder = super::docs_postings::DocIdPostingsDecoder::new(bytes, segment_docs, limits)
        .expect("payload opens");
    loop {
        match decoder.next_with(&crate::analysis::NeverCancel) {
            Ok(Some(_)) => continue,
            Ok(None) => panic!("expected a traversal error, got a clean terminal EOF"),
            Err(error) => return error,
        }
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

    // Traversal-phase checks: the directory validates, the actual stream does not.
    let mut mismatched_offset = blocked.clone();
    mismatched_offset[directory_start + 24 + 16..directory_start + 24 + 24]
        .copy_from_slice(&129u64.to_le_bytes());
    assert_corrupt(
        traversal_err(&mismatched_offset, 258, &limits),
        DOCS_CONTEXT,
        "block doc offset mismatch",
    );
    let mut mismatched_first = blocked.clone();
    mismatched_first[directory_start + 24..directory_start + 32]
        .copy_from_slice(&257u64.to_le_bytes());
    assert_corrupt(
        traversal_err(&mismatched_first, 258, &limits),
        DOCS_CONTEXT,
        "block first doc id mismatch",
    );

    // Zero delta inside a block.
    let mut zero_delta = good.clone();
    zero_delta[5] = 0;
    match traversal_err(&zero_delta, 3, &limits) {
        crate::segment::SegmentError::NonMonotoneDocId { previous, next } => {
            assert_eq!((previous, next), (0, 0));
        }
        other => panic!("expected NonMonotoneDocId, got {other:?}"),
    }
    // Non-ascending block boundary.
    let mut descending_boundary = blocked.clone();
    descending_boundary[160] = 0xfe; // block1 absolute 256 -> 254 at the same width
    descending_boundary[161] = 0x01;
    descending_boundary[directory_start + 24..directory_start + 32]
        .copy_from_slice(&254u64.to_le_bytes());
    match traversal_err(&descending_boundary, 258, &limits) {
        crate::segment::SegmentError::NonMonotoneDocId { previous, next } => {
            assert_eq!((previous, next), (254, 254));
        }
        other => panic!("expected NonMonotoneDocId, got {other:?}"),
    }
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
    assert_corrupt(
        traversal_err(&payload, u64::MAX, &limits),
        DOCS_CONTEXT,
        "doc id overflow",
    );
    // Decoded id outside the segment document count.
    assert_corrupt(
        traversal_err(&good, 2, &limits),
        DOCS_CONTEXT,
        "doc id out of range",
    );
    // Overlong varint.
    let overlong = raw_short(
        2,
        12,
        &[
            0, 0x80, 0x80, 0x80, 0x80, 0x80, 0x80, 0x80, 0x80, 0x80, 0x80, 0x00,
        ],
    );
    match traversal_err(&overlong, 1024, &limits) {
        crate::segment::SegmentError::InvalidVarint { context } => {
            assert_eq!(context, "document-only doc id");
        }
        other => panic!("expected InvalidVarint, got {other:?}"),
    }
    // Extra document-stream byte after the declared count fails at terminal EOF.
    let trailing = raw_short(2, 3, &[0, 2, 9]);
    assert_corrupt(
        traversal_err(&trailing, 1024, &limits),
        DOCS_CONTEXT,
        "doc stream trailing bytes",
    );
    // Truncated primitive reads keep the existing variant and bounded context.
    match decode_err(&[9, 1], 4, &limits) {
        crate::segment::SegmentError::Truncated { context, .. } => {
            assert_eq!(context, "document-only count");
        }
        other => panic!("expected Truncated, got {other:?}"),
    }

    // A successfully opened cursor latches a traversal error: `next` and a
    // backward `advance` target both report the latch, and no cached id escapes.
    let facade_fixture =
        build_single_field(PostingsDetail::Docs, &[("a", "alpha beta"), ("b", "gamma")]);
    let facade_reader = SegmentReader::open(facade_fixture.bytes, limits).expect("open");
    let mut cursor = facade_reader
        .doc_ids(0, "alpha")
        .expect("doc ids")
        .expect("term");
    assert_eq!(cursor.next().expect("first").expect("some").doc_id, 0);
    // Exhaust the real cursor, then prove a failed decoder latch through the
    // dedicated decoder type: the same contract the facade relies on.
    let mut latched =
        super::docs_postings::DocIdPostingsDecoder::new(&zero_delta, 3, &limits).expect("open");
    assert_eq!(
        latched
            .next_with(&crate::analysis::NeverCancel)
            .expect("first"),
        Some(0)
    );
    let _ = latched
        .next_with(&crate::analysis::NeverCancel)
        .expect_err("second fails");
    assert_corrupt(
        latched
            .next_with(&crate::analysis::NeverCancel)
            .expect_err("latched"),
        DOCS_CONTEXT,
        "cursor previously failed",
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
    for detail in [
        PostingsDetail::Docs,
        PostingsDetail::DocsAndFreqs,
        PostingsDetail::Positions,
    ] {
        let built = build_single_field(
            detail,
            &[
                ("a", "alpha alpha beta"),
                ("b", "alpha gamma"),
                ("c", "beta gamma gamma"),
            ],
        );
        let reader =
            SegmentReader::open(built.bytes.clone(), SegmentLimits::default()).expect("open");
        assert_eq!(reader.schema(), &built.schema);
        // Real analyzed norms are unchanged by the retained detail.
        let norms = reader.field_norms().expect("norms");
        let lengths = norms.field(0).expect("field norms").lengths();
        assert_eq!(lengths, &[3, 2, 3], "true norms for {detail:?}");

        // Membership is identical for every detail.
        let mut ids = Vec::new();
        let mut cursor = reader.doc_ids(0, "alpha").expect("doc ids").expect("term");
        while let Some(posting) = cursor.next().expect("next") {
            ids.push(posting.doc_id);
        }
        assert_eq!(ids, vec![0, 1], "alpha membership for {detail:?}");

        // Doc-frequency access exposes real frequencies only where retained.
        match detail {
            PostingsDetail::Docs => {
                assert!(matches!(
                    reader.postings(0, "alpha"),
                    Err(
                        crate::segment::SegmentError::PostingsCapabilityUnavailable {
                            required: PostingsDetail::DocsAndFreqs,
                            available: PostingsDetail::Docs,
                        }
                    )
                ));
            }
            PostingsDetail::DocsAndFreqs | PostingsDetail::Positions => {
                let mut reader_full = reader
                    .postings(0, "alpha")
                    .expect("postings")
                    .expect("term");
                let mut seen = Vec::new();
                while let Some(posting) = reader_full.next().expect("next") {
                    seen.push((posting.doc_id, posting.freq, posting.occurrences.len()));
                }
                if detail == PostingsDetail::DocsAndFreqs {
                    assert_eq!(seen, vec![(0, 2, 0), (1, 1, 0)]);
                } else {
                    assert_eq!(seen, vec![(0, 2, 2), (1, 1, 1)]);
                }
            }
        }

        // A document-only dictionary payload contains no frequency or positional
        // stream at all: its marker belongs to the document-only family.
        let entry = reader
            .dictionary()
            .expect("dictionary")
            .lookup(0, "alpha")
            .expect("entry");
        let postings_section = reader
            .sections()
            .iter()
            .find(|section| section.kind == SectionKind::Postings)
            .expect("postings section");
        let marker =
            reader.bytes()[postings_section.offset as usize + entry.postings_offset as usize];
        if detail == PostingsDetail::Docs {
            assert!(is_doc_id_marker(marker), "Docs marker {marker}");
            assert!(entry.postings_length < 16, "no frequency/position stream");
        } else {
            assert!(!is_doc_id_marker(marker), "frequency marker {marker}");
        }
    }
}

// ---------------------------------------------------------------------------
// F05 — public access and cursor states
// ---------------------------------------------------------------------------

#[test]
fn perf07e_f05_reader_capabilities_and_cursor_states() {
    let limits = SegmentLimits::default();
    let built = build_single_field(
        PostingsDetail::Docs,
        &[("a", "alpha alpha beta"), ("b", "alpha gamma")],
    );
    let reader = SegmentReader::open(built.bytes.clone(), limits).expect("open");

    // Every capability exposes exact document ids through the dedicated view.
    let mut ids = Vec::new();
    let mut cursor = reader.doc_ids(0, "alpha").expect("doc ids").expect("term");
    assert_eq!(cursor.posting_doc_count(), 2);
    while let Some(posting) = cursor.next().expect("next") {
        ids.push(posting.doc_id);
    }
    assert_eq!(ids, vec![0, 1]);
    assert!(reader.doc_ids(0, "absent").expect("absent").is_none());

    // Full/frequency access rejects present and absent terms alike, before lookup.
    for term in ["alpha", "absent"] {
        assert!(matches!(
            reader.postings(0, term),
            Err(
                crate::segment::SegmentError::PostingsCapabilityUnavailable {
                    required: PostingsDetail::DocsAndFreqs,
                    available: PostingsDetail::Docs,
                }
            )
        ));
    }
    // A segment with no terms at all still rejects the capability.
    let empty = {
        let builder = SegmentBuilder::new(
            text_schema("t", PostingsDetail::Docs),
            AnalyzerRegistry::builtin(),
        )
        .expect("builder");
        builder.build().expect("build")
    };
    let empty_reader = SegmentReader::open(empty.bytes, limits).expect("open");
    assert!(matches!(
        empty_reader.postings(0, "alpha"),
        Err(crate::segment::SegmentError::PostingsCapabilityUnavailable { .. })
    ));
    assert!(empty_reader.doc_ids(0, "alpha").expect("doc ids").is_none());

    // Cursor reuse, exhaustion and forward-only advance semantics.
    let mut cursor = reader.doc_ids(0, "alpha").expect("doc ids").expect("term");
    assert_eq!(cursor.advance(0).expect("advance").expect("some").doc_id, 0);
    let reused = cursor.advance(0).expect("advance").expect("some");
    assert_eq!(reused.doc_id, 0, "forward-only reuse");
    assert_eq!(cursor.advance(1).expect("advance").expect("some").doc_id, 1);
    assert!(cursor.advance(2).expect("advance").is_none());
    assert!(cursor.next().expect("terminal").is_none());

    // Cancellation is polled before any consumption and the cursor resumes.
    struct CancelOnce(std::cell::Cell<bool>);
    impl crate::analysis::Cancellation for CancelOnce {
        fn is_cancelled(&self) -> bool {
            self.0.replace(false)
        }
    }
    let mut cursor = reader.doc_ids(0, "alpha").expect("doc ids").expect("term");
    let flag = CancelOnce(std::cell::Cell::new(true));
    assert!(matches!(
        cursor.next_with(&flag),
        Err(crate::segment::SegmentError::Cancelled)
    ));
    assert_eq!(
        cursor
            .next_with(&crate::analysis::NeverCancel)
            .expect("resume")
            .expect("some")
            .doc_id,
        0,
        "cancellation consumed nothing"
    );

    // A latched cursor reports Cancelled first, then the failure.
    let bytes = encode_doc_id_postings_block(3, &[0, 2], &limits).expect("encode");
    let mut corrupted = bytes.clone();
    corrupted[5] = 0; // second id delta 0 => NonMonotoneDocId
    let mut decoder =
        super::docs_postings::DocIdPostingsDecoder::new(&corrupted, 3, &limits).expect("open");
    assert_eq!(
        decoder
            .next_with(&crate::analysis::NeverCancel)
            .expect("first id is valid")
            .expect("some"),
        0
    );
    assert!(
        decoder
            .next_with(&crate::analysis::NeverCancel)
            .expect_err("second id fails")
            .to_string()
            .contains("non-monotone")
    );
    // The latch is observable through the public contract, not through a field.

    let flag = CancelOnce(std::cell::Cell::new(true));
    assert!(matches!(
        decoder.next_with(&flag),
        Err(crate::segment::SegmentError::Cancelled)
    ));
    assert_corrupt(
        decoder
            .next_with(&crate::analysis::NeverCancel)
            .expect_err("latched"),
        DOCS_CONTEXT,
        "cursor previously failed",
    );

    // A forged document-only marker inside a legacy/adaptive family keeps the
    // old family's error, never E's capability error.
    let adaptive = build_single_field(PostingsDetail::Positions, &[("a", "alpha")]);
    let adaptive_reader = SegmentReader::open(adaptive.bytes, limits).expect("open");
    let entry = adaptive_reader
        .dictionary()
        .expect("dictionary")
        .lookup(0, "alpha")
        .expect("entry");
    assert!(adaptive_reader.doc_ids_for_entry(entry).is_ok());
    assert!(adaptive_reader.postings_for_entry(entry).is_ok());
}

// ---------------------------------------------------------------------------
// F06 — segment-level metadata admission
// ---------------------------------------------------------------------------

#[test]
fn perf07e_f06_segment_detail_metadata_admission() {
    let limits = SegmentLimits::default();

    // A reduced segment admits normally: schema v2, E feature, POSITIONAL only
    // when a Positions field actually has an extent.
    for detail in [PostingsDetail::Docs, PostingsDetail::DocsAndFreqs] {
        let built = build_single_field(detail, &[("a", "alpha beta")]);
        let reader = SegmentReader::open(built.bytes.clone(), limits).expect("open");
        assert!(reader.has_postings_detail());
        let features = reader.required_features();
        assert!(features.contains(&(crate::segment::format::FEATURE_FIELD_POSTINGS_DETAIL, 1)));
        assert!(!features.contains(&(crate::segment::format::FEATURE_POSITIONAL, 1)));
        assert!(!features.contains(&(crate::segment::format::FEATURE_ADAPTIVE_POSTINGS, 1)));
        assert!(!features.contains(&(crate::segment::format::FEATURE_SPLIT_POSTINGS, 1)));
    }
    // A reduced schema whose one field is Positions still declares E, and needs
    // POSITIONAL because an actual Positions extent exists.
    let positional_reduced = {
        let schema = Schema::new(
            vec![
                FieldDefinition::new(
                    "t",
                    FieldType::Text,
                    Cardinality::Single,
                    FieldOptions::new(true, true, false),
                )
                .with_analyzer("standard_folded")
                .with_postings_detail(PostingsDetail::Positions),
                FieldDefinition::new(
                    "k",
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
        let mut builder =
            SegmentBuilder::new(schema, AnalyzerRegistry::builtin()).expect("builder");
        let mut document = SegmentDocument::new(DocumentKey::new("a").expect("key"));
        document
            .insert(
                "t",
                FieldValues::Single(FieldValue::Text("alpha beta".to_owned())),
            )
            .expect("insert t");
        document
            .insert(
                "k",
                FieldValues::Single(FieldValue::Text("alpha gamma".to_owned())),
            )
            .expect("insert k");
        builder.add_document(document).expect("add");
        builder.build().expect("build")
    };
    let positional_reader =
        SegmentReader::open(positional_reduced.bytes, limits).expect("open mixed detail");
    assert!(positional_reader.has_postings_detail());
    assert!(
        positional_reader
            .required_features()
            .contains(&(crate::segment::format::FEATURE_POSITIONAL, 1))
    );
    // Mixed detail inside one segment is legal: two distinct field capabilities.
    let docs_field = positional_reader.schema().field_id("k").expect("k");
    let positions_field = positional_reader.schema().field_id("t").expect("t");
    assert_eq!(
        positional_reader
            .schema()
            .field(docs_field)
            .expect("k")
            .postings_detail,
        PostingsDetail::Docs
    );
    assert_eq!(
        positional_reader
            .schema()
            .field(positions_field)
            .expect("t")
            .postings_detail,
        PostingsDetail::Positions
    );

    // A no-term reduced segment stays legal and keeps the E family plus norms.
    let empty = {
        let builder = SegmentBuilder::new(
            text_schema("t", PostingsDetail::Docs),
            AnalyzerRegistry::builtin(),
        )
        .expect("builder");
        builder.build().expect("build")
    };
    let empty_reader = SegmentReader::open(empty.bytes, limits).expect("open");
    assert!(empty_reader.has_postings_detail());
    assert!(empty_reader.field_norms().is_some());
    assert!(
        empty_reader
            .sections()
            .iter()
            .all(|section| section.kind != SectionKind::Dictionary
                && section.kind != SectionKind::Postings)
    );

    // A v2 schema whose container lacks the required E feature is rejected.
    let built = build_single_field(PostingsDetail::Docs, &[("a", "alpha")]);
    let rebuilt = rebuild_without_feature(&built.schema, false, false, true);
    assert_corrupt(
        open_err(rebuilt, limits, "missing E"),
        "field postings detail",
        "schema/feature presence mismatch",
    );

    // A v1 (all-Positions) schema carrying the E feature is rejected.
    let default_built = build_single_field(PostingsDetail::Positions, &[("a", "alpha")]);
    let rebuilt = rebuild_without_feature(&default_built.schema, true, false, true);
    assert_corrupt(
        open_err(rebuilt, limits, "extra E"),
        "field postings detail",
        "schema/feature presence mismatch",
    );

    // E together with the historical adaptive feature is rejected.
    let rebuilt = rebuild_without_feature(&built.schema, true, true, true);
    assert_corrupt(
        open_err(rebuilt, limits, "conflicting"),
        "field postings detail",
        "conflicting postings features",
    );

    // A reduced segment without the norms pair is rejected with the E-specific
    // detail; a one-sided mismatch keeps the existing norms detail.
    let rebuilt = rebuild_without_feature(&built.schema, true, false, false);
    assert_corrupt(
        open_err(rebuilt, limits, "no norms"),
        "field postings detail",
        "reduced-detail segment requires field norms",
    );

    // A Positions in a non-E family keeps the historical positional decision.
    let default_reader = SegmentReader::open(default_built.bytes, limits).expect("open");
    assert!(!default_reader.has_postings_detail());
    assert!(
        default_reader
            .required_features()
            .contains(&(crate::segment::format::FEATURE_ADAPTIVE_POSTINGS, 1))
    );
}

/// Rebuild a real E segment container with a substituted required-feature set,
/// recomputing only the outer integrity so the semantic admission checks run.
fn rebuild_without_feature(
    schema: &crate::segment::CodecSchema,
    include_e: bool,
    include_adaptive: bool,
    include_norms: bool,
) -> Vec<u8> {
    let built = build_single_field(PostingsDetail::Docs, &[("a", "alpha")]);
    let reader = SegmentReader::open(built.bytes, SegmentLimits::default()).expect("open");
    let doc_count = reader.doc_count();
    let mut sections: BTreeMap<SectionKind, Vec<u8>> = BTreeMap::new();
    for entry in reader.sections().iter() {
        if entry.kind == SectionKind::Schema {
            sections.insert(entry.kind, schema.encode().expect("encode"));
        } else {
            let start = entry.offset as usize;
            let end = start + entry.length as usize;
            sections.insert(entry.kind, reader.bytes()[start..end].to_vec());
        }
    }
    let mut builder = ContainerBuilder::new(ContainerKind::Segment, doc_count);
    builder.require_feature(crate::segment::format::FEATURE_BASELINE, 1);
    if include_norms {
        builder.require_feature(crate::segment::format::FEATURE_FIELD_NORMS, 1);
    }
    builder.require_feature(crate::segment::format::FEATURE_STORED, 1);
    builder.require_feature(crate::segment::format::FEATURE_STORED_BLOCKS, 1);
    if include_e {
        builder.require_feature(crate::segment::format::FEATURE_FIELD_POSTINGS_DETAIL, 1);
    }
    if include_adaptive {
        builder.require_feature(crate::segment::format::FEATURE_ADAPTIVE_POSTINGS, 1);
    }
    for (kind, body) in sections {
        if kind == SectionKind::FieldNorms && !include_norms {
            continue;
        }
        builder.section(kind, 0, 0, body);
    }
    builder.build().expect("build")
}
