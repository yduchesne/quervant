//! PERF-07-G shared `cfg(test)`-only sparse fixtures and literal oracles.
//!
//! Every expected document id, frequency, occurrence, framing literal, block
//! tuple and count in this module is derived from the plan's input formulas and
//! the selected encoder's documented layout. Nothing here is derived from a
//! decoder, a candidate seek helper or another `advance` call, and the module is
//! compiled out of every non-test build.

use crate::contract::document::{Cardinality, Document, DocumentKey, FieldValues};
use crate::contract::schema::{FieldDefinition, FieldOptions, PostingsDetail, Schema};
use crate::contract::value::{FieldType, FieldValue};
use crate::search::perf07f_support::{self, Family};
use crate::segment::postings::{Occurrence, Posting};

/// Number of physical document slots in the sparse corpus (`0..=770`).
pub(crate) const SPARSE_N: u64 = 771;
/// Number of physical term postings in the sparse corpus.
pub(crate) const SPARSE_P: u64 = 257;

/// Fixed per-term split header length (PERF-06-A3 payload version 1).
pub(crate) const SPLIT_HEADER_BYTES: usize = 56;
/// Fixed split block-directory entry length.
pub(crate) const SPLIT_DIRECTORY_ENTRY_BYTES: usize = 40;
/// Fixed documents per split block.
pub(crate) const SPLIT_BLOCK_DOCS: u64 = 128;

/// Literal physical document id of posting ordinal `q`: `3*q + 1`.
pub(crate) const fn sparse_doc_id(ordinal: u64) -> u64 {
    3 * ordinal + 1
}

/// Literal frequency of posting ordinal `q`: `1 + (q % 3)`.
pub(crate) const fn sparse_freq(ordinal: u64) -> u64 {
    1 + ordinal % 3
}

/// Literal occurrence list of one posting with the given frequency.
///
/// Every component fits in a one-byte varint, which the framing table relies on.
pub(crate) fn sparse_occurrences(freq: u64) -> Vec<Occurrence> {
    (0..freq)
        .map(|k| Occurrence {
            position: k,
            position_length: 1,
            value_index: 0,
            start_offset: k,
            end_offset: k + 1,
        })
        .collect()
}

/// The literal input postings for `postings` physical term postings.
///
/// Positional families receive the occurrence formula; frequency-only families
/// receive no occurrence records (the real encoder infers positional framing from
/// the supplied occurrences, never from a label).
pub(crate) fn sparse_postings(family: Family, postings: u64) -> Vec<Posting> {
    (0..postings)
        .map(|ordinal| {
            let freq = sparse_freq(ordinal);
            Posting {
                doc_id: sparse_doc_id(ordinal),
                freq,
                occurrences: if family.positional() {
                    sparse_occurrences(freq)
                } else {
                    Vec::new()
                },
            }
        })
        .collect()
}

/// A genuinely encoded sparse owner for one persisted postings family.
///
/// `physical_slots` must exceed the largest literal document id.
pub(crate) fn sparse_segment(family: Family, physical_slots: u64, postings: u64) -> Vec<u8> {
    assert!(
        postings == 0 || physical_slots > sparse_doc_id(postings - 1),
        "physical slots must contain every literal document id"
    );
    perf07f_support::segment_with_postings(
        family,
        physical_slots as usize,
        &sparse_postings(family, postings),
    )
}

/// The plan's fixed sparse corpus: 771 physical slots, 257 physical postings.
pub(crate) fn sparse_corpus(family: Family) -> Vec<u8> {
    sparse_segment(family, SPARSE_N, SPARSE_P)
}

/// Exact split framing derived from the input formula alone.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct SplitFraming {
    /// Per-term header length.
    pub header_bytes: u64,
    /// Document-id stream length.
    pub doc_bytes: u64,
    /// Frequency stream length.
    pub freq_bytes: u64,
    /// Positional stream length.
    pub pos_bytes: u64,
    /// Block-directory length.
    pub directory_bytes: u64,
    /// Complete payload length.
    pub payload_bytes: u64,
    /// Header frequency total.
    pub freq_total: u64,
    /// Posting count.
    pub posting_count: u64,
    /// Block count.
    pub block_count: u32,
    /// `(first_doc_id, first_posting_ordinal, doc_offset, freq_offset, pos_offset)`.
    pub blocks: Vec<(u64, u64, u64, u64, u64)>,
    /// Sum of literal frequencies per physical block.
    pub block_freq_totals: Vec<u64>,
}

/// Canonical LEB128 width of `value` for this corpus (values stay tiny).
fn varint_len(value: u64) -> u64 {
    u64::from((u64::BITS - (value | 1).leading_zeros()).div_ceil(7))
}

/// The literal split framing for `postings` sparse postings with positions.
pub(crate) fn literal_split_framing(postings: u64) -> SplitFraming {
    assert!(postings > 0, "the framing table describes a non-empty term");
    let block_count = postings.div_ceil(SPLIT_BLOCK_DOCS) as u32;
    let mut doc_bytes = 0u64;
    let mut freq_bytes = 0u64;
    let mut pos_bytes = 0u64;
    let mut freq_total = 0u64;
    let mut blocks = Vec::new();
    let mut block_freq_totals = Vec::new();
    for ordinal in 0..postings {
        let doc_id = sparse_doc_id(ordinal);
        let freq = sparse_freq(ordinal);
        let at_block_start = ordinal % SPLIT_BLOCK_DOCS == 0;
        if at_block_start {
            // Block starts are exactly the postings at `k * SPLIT_BLOCK_DOCS`, so
            // the absolute document id is the literal `3 * ordinal + 1`.
            blocks.push((doc_id, ordinal, doc_bytes, freq_bytes, pos_bytes));
            block_freq_totals.push(0);
        }
        let width = if at_block_start {
            varint_len(doc_id)
        } else {
            varint_len(doc_id - sparse_doc_id(ordinal - 1))
        };
        doc_bytes += width;
        freq_bytes += varint_len(freq);
        // Five one-byte components per occurrence for this corpus.
        pos_bytes += 5 * freq;
        freq_total += freq;
        if let Some(total) = block_freq_totals.last_mut() {
            *total += freq;
        }
    }
    let directory_bytes = u64::from(block_count) * SPLIT_DIRECTORY_ENTRY_BYTES as u64;
    SplitFraming {
        header_bytes: SPLIT_HEADER_BYTES as u64,
        doc_bytes,
        freq_bytes,
        pos_bytes,
        directory_bytes,
        payload_bytes: SPLIT_HEADER_BYTES as u64
            + doc_bytes
            + freq_bytes
            + pos_bytes
            + directory_bytes,
        freq_total,
        posting_count: postings,
        block_count,
        blocks,
        block_freq_totals,
    }
}

fn read_u32_le(bytes: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes(
        bytes[offset..offset + 4]
            .try_into()
            .expect("four bytes at a fixed offset"),
    )
}

fn read_u64_le(bytes: &[u8], offset: usize) -> u64 {
    u64::from_le_bytes(
        bytes[offset..offset + 8]
            .try_into()
            .expect("eight bytes at a fixed offset"),
    )
}

/// Assert one encoded split payload against the literal framing table using fixed
/// byte offsets only.
pub(crate) fn assert_split_framing(payload: &[u8], framing: &SplitFraming) {
    assert_eq!(
        payload.len() as u64,
        framing.payload_bytes,
        "payload length"
    );
    assert_eq!(read_u32_le(payload, 8), framing.block_count, "block count");
    assert_eq!(
        read_u64_le(payload, 16),
        framing.posting_count,
        "posting count"
    );
    assert_eq!(read_u64_le(payload, 24), framing.freq_total, "freq total");
    assert_eq!(
        read_u64_le(payload, 32),
        framing.doc_bytes,
        "doc stream length"
    );
    assert_eq!(
        read_u64_le(payload, 40),
        framing.freq_bytes,
        "frequency stream length"
    );
    assert_eq!(
        read_u64_le(payload, 48),
        framing.pos_bytes,
        "position stream length"
    );
    let directory_start =
        (framing.header_bytes + framing.doc_bytes + framing.freq_bytes + framing.pos_bytes)
            as usize;
    assert_eq!(
        directory_start.checked_add(framing.directory_bytes as usize),
        Some(payload.len()),
        "directory ends the payload"
    );
    for (index, expected) in framing.blocks.iter().enumerate() {
        let base = directory_start + index * SPLIT_DIRECTORY_ENTRY_BYTES;
        let actual = (
            read_u64_le(payload, base),
            read_u64_le(payload, base + 8),
            read_u64_le(payload, base + 16),
            read_u64_le(payload, base + 24),
            read_u64_le(payload, base + 32),
        );
        assert_eq!(&actual, expected, "block {index} directory tuple");
    }
}

/// Exact stream starts of the plan's P=257 split payload.
pub(crate) const SPARSE_DOC_START: usize = 56;
/// Exact frequency stream start of the plan's P=257 split payload.
pub(crate) const SPARSE_FREQ_START: usize = 315;
/// Exact positional stream start of the plan's P=257 split payload.
pub(crate) const SPARSE_POS_START: usize = 572;
/// Exact block-directory start of the plan's P=257 split payload.
pub(crate) const SPARSE_DIRECTORY_START: usize = 3137;

/// The plan's fixed masked view: these physical ids are removed.
pub(crate) const SPARSE_DEAD_IDS: [u64; 7] = [0, 1, 382, 385, 766, 769, 770];
/// The five dead posting ordinals among those ids.
pub(crate) const SPARSE_DEAD_ORDINALS: [u64; 5] = [0, 127, 128, 255, 256];

/// All-live flags over `physical_slots` documents.
pub(crate) fn live_all(physical_slots: u64) -> Vec<bool> {
    vec![true; physical_slots as usize]
}

/// The plan's masked flags over 771 physical slots.
pub(crate) fn sparse_masked_live() -> Vec<bool> {
    (0..SPARSE_N)
        .map(|doc_id| !SPARSE_DEAD_IDS.contains(&doc_id))
        .collect()
}

/// Literal live term matches inside one physical block.
pub(crate) fn live_matches_per_block(first_ordinal: u64, rows: u64, live: &[bool]) -> u64 {
    (first_ordinal..first_ordinal + rows)
        .filter(|ordinal| live[sparse_doc_id(*ordinal) as usize])
        .count() as u64
}

/// Literal sparse schema for the real-writer vertical slice.
///
/// `p` is a positional, stored text field analyzed with `standard_folded`; `n` is
/// an indexed/stored columnar `I64` carrying the physical insertion ordinal.
pub(crate) fn real_schema() -> Schema {
    Schema::new(
        vec![
            FieldDefinition::new(
                "p",
                FieldType::Text,
                Cardinality::Single,
                FieldOptions::new(true, true, false),
            )
            .with_analyzer("standard_folded")
            .with_postings_detail(PostingsDetail::Positions),
            FieldDefinition::new(
                "n",
                FieldType::I64,
                Cardinality::Single,
                FieldOptions::new(true, true, true),
            ),
        ],
        None,
    )
    .expect("PERF-07-G real schema")
}

/// The literal real-writer document for physical insertion ordinal `index`.
pub(crate) fn real_document(index: u64) -> Document {
    let mut document = Document::new(DocumentKey::new(format!("doc-{index:04}")).expect("key"));
    let text = if index % 3 == 1 {
        let ordinal = (index - 1) / 3;
        vec!["common"; sparse_freq(ordinal) as usize].join(" ")
    } else {
        "other".to_owned()
    };
    document
        .insert("p", FieldValues::Single(FieldValue::Text(text)))
        .expect("insert p");
    document
        .insert("n", FieldValues::Single(FieldValue::I64(index as i64)))
        .expect("insert n");
    document
}

/// Assert every literal framing/oracle table in this plan section.
///
/// Uses the real selected encoder and fixed byte offsets only; no seek helper and
/// no decoder participates. Called by the S01 body before the optimized path is
/// exercised so a wrong table cannot silently agree with production output.
pub(crate) fn assert_literal_framing_tables() {
    let framing = literal_split_framing(SPARSE_P);
    assert_eq!(framing.header_bytes, 56, "header bytes");
    assert_eq!(framing.doc_bytes, 259, "document bytes");
    assert_eq!(framing.freq_bytes, 257, "frequency bytes");
    assert_eq!(framing.pos_bytes, 2565, "position bytes");
    assert_eq!(framing.directory_bytes, 120, "directory bytes");
    assert_eq!(framing.payload_bytes, 3257, "payload bytes");
    assert_eq!(framing.freq_total, 513, "header frequency total");
    assert_eq!(framing.block_count, 3, "block count");
    assert_eq!(
        framing.blocks,
        vec![
            (1, 0, 0, 0, 0),
            (385, 128, 128, 128, 1275),
            (769, 256, 257, 256, 2555),
        ],
        "directory tuples"
    );
    assert_eq!(
        framing.block_freq_totals,
        vec![255, 256, 2],
        "frequency totals by physical block"
    );
    let canonical_starts = (
        SPLIT_HEADER_BYTES,
        SPLIT_HEADER_BYTES + 259,
        SPLIT_HEADER_BYTES + 259 + 257,
        SPLIT_HEADER_BYTES + 259 + 257 + 2565,
    );
    assert_eq!(
        canonical_starts,
        (
            SPARSE_DOC_START,
            SPARSE_FREQ_START,
            SPARSE_POS_START,
            SPARSE_DIRECTORY_START
        ),
        "canonical stream starts"
    );
    let limits = crate::segment::SegmentLimits::default();
    let positional = sparse_postings(Family::SplitPos, SPARSE_P);
    let payload =
        crate::segment::postings::encode_split_postings_block(SPARSE_N, &positional, &limits)
            .expect("encode the literal sparse split payload");
    assert_split_framing(&payload, &framing);
    assert_eq!(payload[0], 3, "positional split marker");
    let adaptive = crate::segment::postings::encode_adaptive_postings_block(
        SPARSE_N,
        &sparse_postings(Family::AdaptivePos, SPARSE_P),
        &limits,
    )
    .expect("encode the literal adaptive payload");
    assert_eq!(
        adaptive, payload,
        "adaptive positional at 257 reuses the split payload byte for byte"
    );
    // Visibility and count literals for the fixed masked view.
    let masked = sparse_masked_live();
    assert_eq!(masked.len(), SPARSE_N as usize, "physical slots");
    assert_eq!(
        masked.iter().filter(|flag| **flag).count(),
        764,
        "effective-live slots"
    );
    assert_eq!(
        (0..SPARSE_P)
            .filter(|ordinal| masked[sparse_doc_id(*ordinal) as usize])
            .count(),
        252,
        "exact visible term matches"
    );
    assert_eq!(
        (0..SPARSE_DEAD_ORDINALS.len() as u64)
            .map(|index| SPARSE_DEAD_ORDINALS[index as usize])
            .filter(|ordinal| masked[sparse_doc_id(*ordinal) as usize])
            .count(),
        0,
        "every literal dead ordinal is masked"
    );
    assert_eq!(
        [
            live_matches_per_block(0, 128, &masked),
            live_matches_per_block(128, 128, &masked),
            live_matches_per_block(256, 1, &masked),
        ],
        [126, 126, 0],
        "masked live matches per physical block"
    );
    assert_eq!(
        [
            live_matches_per_block(0, 128, &live_all(SPARSE_N)),
            live_matches_per_block(128, 128, &live_all(SPARSE_N)),
            live_matches_per_block(256, 1, &live_all(SPARSE_N)),
        ],
        [128, 128, 1],
        "all-live matches per physical block"
    );
}

/// Canonical split payload for the sparse corpus, as the selected encoder emits it.
pub(crate) fn sparse_split_payload(postings: u64) -> Vec<u8> {
    crate::segment::postings::encode_split_postings_block(
        crate::search::perf07g_support::SPARSE_N.min(3 * postings),
        &sparse_postings(Family::SplitPos, postings),
        &crate::segment::SegmentLimits::default(),
    )
    .expect("encode sparse split payload")
}

/// Canonical adaptive payload for the sparse corpus.
pub(crate) fn sparse_adaptive_payload(postings: u64) -> Vec<u8> {
    crate::segment::postings::encode_adaptive_postings_block(
        3 * postings,
        &sparse_postings(Family::AdaptivePos, postings),
        &crate::segment::SegmentLimits::default(),
    )
    .expect("encode sparse adaptive payload")
}

/// Rebuild a sparse container with a mutated `common` extent and a fresh digest.
///
/// The envelope integrity is recomputed, so the failure under test is always the
/// lazy postings decode itself, never an outer checksum mismatch.
pub(crate) fn rebuild_sparse_payload(segment: &[u8], payload: &[u8]) -> Vec<u8> {
    use crate::segment::dictionary::DictionaryEntry;
    use crate::segment::dictionary::encode_dictionary;
    use crate::segment::format::{ContainerBuilder, SectionKind, parse_container};
    let limits = crate::segment::SegmentLimits::default();
    let view = parse_container(segment, &limits).expect("fixture container view");
    let reader = crate::segment::SegmentReader::open(segment.to_vec(), limits).expect("open base");
    let field = reader.schema().field_id("tag").expect("tag field");
    let doc_freq = reader
        .dictionary()
        .and_then(|dictionary| dictionary.lookup(field, "common"))
        .map(|entry| entry.doc_freq)
        .expect("sparse fixture entry");
    drop(reader);
    let entry = DictionaryEntry {
        term: "common".to_owned(),
        doc_freq,
        postings_offset: 0,
        postings_length: payload.len() as u64,
    };
    let dictionary = encode_dictionary(&[(field, vec![entry])], &limits).expect("dictionary");
    let mut builder = ContainerBuilder::new(view.kind(), view.doc_count());
    for (feature, version) in view.required_features() {
        builder.require_feature(*feature, *version);
    }
    for (feature, version) in view.optional_features() {
        builder.optional_feature(*feature, *version);
    }
    let mut sections: Vec<(SectionKind, u16, u64, Vec<u8>)> = Vec::new();
    for section in view.sections() {
        let body = match section.kind {
            SectionKind::Dictionary => dictionary.clone(),
            SectionKind::Postings => payload.to_vec(),
            _ => {
                let start = section.offset as usize;
                segment[start..start + section.length as usize].to_vec()
            }
        };
        sections.push((section.kind, section.flags, section.aux, body));
    }
    for (kind, flags, aux, body) in sections {
        builder.section(kind, flags, aux, body);
    }
    builder.build().expect("rebuilt sparse container")
}

/// The `common` extent bytes of a built sparse container.
pub(crate) fn sparse_payload_of(segment: &[u8]) -> Vec<u8> {
    use crate::segment::format::{SectionKind, parse_container};
    let limits = crate::segment::SegmentLimits::default();
    let view = parse_container(segment, &limits).expect("fixture container view");
    let reader = crate::segment::SegmentReader::open(segment.to_vec(), limits).expect("open base");
    let field = reader.schema().field_id("tag").expect("tag field");
    let entry = reader
        .dictionary()
        .and_then(|dictionary| dictionary.lookup(field, "common"))
        .expect("sparse fixture entry")
        .clone();
    drop(reader);
    let body = view.body(SectionKind::Postings).expect("postings body");
    body[entry.postings_offset as usize..(entry.postings_offset + entry.postings_length) as usize]
        .to_vec()
}

/// Literal sparse postings shifted by `shift` (a different extent, same widths).
pub(crate) fn sparse_shifted_postings(postings: u64, shift: u64) -> Vec<Posting> {
    (0..postings)
        .map(|ordinal| {
            let freq = sparse_freq(ordinal);
            Posting {
                doc_id: sparse_doc_id(ordinal) + shift,
                freq,
                occurrences: sparse_occurrences(freq),
            }
        })
        .collect()
}

/// A split positional payload for the shifted sparse extent.
pub(crate) fn sparse_shifted_payload(postings: u64, shift: u64) -> Vec<u8> {
    crate::segment::postings::encode_split_postings_block(
        3 * postings,
        &sparse_shifted_postings(postings, shift),
        &crate::segment::SegmentLimits::default(),
    )
    .expect("encode shifted sparse payload")
}
