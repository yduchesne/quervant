//! PERF-07-F shared `cfg(test)`-only fixture builders.
//!
//! These helpers build genuinely encoded immutable segments in each persisted
//! postings family the bounded producers must support. They are compiled out of
//! every non-test build, expose no public API and never change production
//! behaviour. Document ids, frequencies and live masks are all derived from
//! literal inputs here, never from a production decoder.

use crate::analysis::AnalyzerRegistry;
use crate::contract::document::{Cardinality, Document, DocumentKey, FieldValues};
use crate::contract::schema::{FieldDefinition, FieldOptions, PostingsDetail, Schema};
use crate::contract::value::{FieldType, FieldValue};
use crate::segment::build::{Layout, SegmentBuilder};
use crate::segment::dictionary::{DictionaryEntry, encode_dictionary};
use crate::segment::docs_postings::encode_doc_id_postings_block;
use crate::segment::format::{
    ContainerBuilder, FEATURE_ADAPTIVE_POSTINGS, FEATURE_FIELD_POSTINGS_DETAIL, FEATURE_POSITIONAL,
    FEATURE_SPLIT_POSTINGS, SectionKind, parse_container,
};
use crate::segment::model::SegmentDocument;
use crate::segment::postings::{
    Occurrence, Posting, encode_adaptive_postings_block, encode_postings_block,
    encode_split_postings_block,
};
use crate::segment::{SegmentLimits, SegmentReader};

use std::sync::Arc;

use crate::contract::schema::Schema as ContractSchema;
use crate::contract::{
    Budgets, Projection, Query, QueryDemand, Sort, SortDirection, SortField, TopK,
};
use crate::index::Index;
use crate::search::{SearchLimits, UnifiedRequest};
use crate::storage::{Directory, MemoryDirectory};

/// One shared negative mechanism assertion. Materialized builders, refusal
/// reasons and generic collector/candidate activity are legitimate fallbacks.
pub(crate) fn assert_no_bounded_execution(label: &str) {
    use crate::search::execute::perf07f_observation;
    let observed = perf07f_observation::snapshot();
    assert_eq!(
        (
            observed.count_admissions,
            observed.topk_admissions,
            observed.key_probe_attempts,
            observed.postings_probe_attempts,
            observed.decoder_creations,
            observed.decoder_next_calls,
            observed.physical_rows
        ),
        (0, 0, 0, 0, 0, 0, 0),
        "{label}: no bounded admission, probe, or decoder"
    );
    assert!(observed.blocks.is_empty(), "{label}: no bounded blocks");
    assert!(
        observed.block_contents.is_empty(),
        "{label}: no retained bounded contents"
    );
    assert!(observed.held_tail.is_none(), "{label}: no held tail");
    assert_eq!(
        (
            observed.held_tail_physical,
            observed.max_live_block_rows,
            observed.max_live_prefix_rows,
            observed.terminal_eofs,
            observed.provisional_attempts,
            observed.provisional_callbacks,
            observed.tail_callbacks,
            observed.primary_barriers,
            observed.completed_segments,
            observed.committed_matches
        ),
        (0, 0, 0, 0, 0, 0, 0, 0, 0, 0),
        "{label}: no bounded execution/completion"
    );
    assert!(
        observed.completed_matches.is_empty(),
        "{label}: no completed owner matches"
    );
    assert!(
        !observed.candidate_error_saved,
        "{label}: no bounded pending error"
    );
}

/// The nine persisted postings payload families PERF-07-F must handle.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Family {
    /// Legacy interleaved framing, frequency only (no positions).
    LegacyFreq,
    /// Legacy interleaved framing with positional occurrences.
    LegacyPos,
    /// Split framing, frequency only.
    SplitFreq,
    /// Split framing with positional occurrences.
    SplitPos,
    /// Adaptive framing selecting compact/split by size, frequency only.
    AdaptiveFreq,
    /// Adaptive framing selecting compact/split by size, positions.
    AdaptivePos,
    /// The E postings-detail family with a true document-only payload.
    EDocs,
    /// The E family with an adaptive/split frequency payload.
    EFreq,
    /// The E family with an adaptive/split positional payload.
    EPos,
}

impl Family {
    /// All nine families in the fixed plan order.
    pub(crate) const ALL: [Self; 9] = [
        Self::LegacyFreq,
        Self::LegacyPos,
        Self::SplitFreq,
        Self::SplitPos,
        Self::AdaptiveFreq,
        Self::AdaptivePos,
        Self::EDocs,
        Self::EFreq,
        Self::EPos,
    ];

    /// A stable label used in assertion messages.
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::LegacyFreq => "legacy-frequency",
            Self::LegacyPos => "legacy-positional",
            Self::SplitFreq => "split-frequency",
            Self::SplitPos => "split-positional",
            Self::AdaptiveFreq => "adaptive-frequency",
            Self::AdaptivePos => "adaptive-positional",
            Self::EDocs => "e-docs",
            Self::EFreq => "e-frequency",
            Self::EPos => "e-positional",
        }
    }

    /// Whether the payload carries positional occurrences.
    pub(crate) fn positional(self) -> bool {
        matches!(
            self,
            Self::LegacyPos | Self::SplitPos | Self::AdaptivePos | Self::EPos
        )
    }

    /// Whether the payload is a true document-only presence stream.
    pub(crate) fn docs_only(self) -> bool {
        matches!(self, Self::EDocs)
    }

    /// Whether this family requires the E postings-detail feature.
    fn detail_family(self) -> bool {
        matches!(self, Self::EDocs | Self::EFreq | Self::EPos)
    }

    fn frame(self) -> Option<(u16, u16)> {
        match self {
            Self::SplitFreq | Self::SplitPos => Some((FEATURE_SPLIT_POSTINGS, 1)),
            Self::AdaptiveFreq | Self::AdaptivePos => Some((FEATURE_ADAPTIVE_POSTINGS, 1)),
            // The E family selects adaptive framing by document count.
            _ => None,
        }
    }
}

/// Literal frequency for one physical document id in the fixture corpus.
pub(crate) fn fixture_frequency(doc_id: u64) -> u64 {
    1 + doc_id % 3
}

/// The literal input-derived posting sequence for `physical_rows` documents.
///
/// Ascending physical ids `0..physical_rows` with frequency
/// [`fixture_frequency`] (frequency/positional families) or presence only
/// (`EDocs`).
pub(crate) fn fixture_postings(family: Family, physical_rows: usize) -> Vec<Posting> {
    (0..physical_rows as u64)
        .map(|doc_id| {
            let freq = if family.docs_only() {
                0
            } else {
                fixture_frequency(doc_id)
            };
            let occurrences = if family.positional() {
                (0..freq)
                    .map(|position| Occurrence {
                        position,
                        position_length: 1,
                        value_index: 0,
                        start_offset: 0,
                        end_offset: 0,
                    })
                    .collect()
            } else {
                Vec::new()
            };
            Posting {
                doc_id,
                freq: if family.docs_only() { 0 } else { freq },
                occurrences,
            }
        })
        .collect()
}

/// The count fixture schema for one family.
///
/// A reduced-detail field is present for the E family so the segment genuinely
/// declares `FEATURE_FIELD_POSTINGS_DETAIL`; the target `tag` field keeps the
/// family's own declared detail.
pub(crate) fn count_schema(family: Family) -> Schema {
    let tag_detail = match family {
        Family::EDocs => PostingsDetail::Docs,
        Family::EFreq => PostingsDetail::DocsAndFreqs,
        _ => PostingsDetail::Positions,
    };
    let mut fields = vec![
        FieldDefinition::new(
            "tag",
            FieldType::Keyword,
            Cardinality::Single,
            FieldOptions::new(true, false, false),
        )
        .with_normalizer("keyword")
        .with_postings_detail(tag_detail),
    ];
    if family.detail_family() {
        fields.push(
            FieldDefinition::new(
                "extra",
                FieldType::Keyword,
                Cardinality::Single,
                FieldOptions::new(true, false, false),
            )
            .with_normalizer("keyword")
            .with_postings_detail(PostingsDetail::Docs),
        );
    }
    Schema::new(fields, None).expect("count schema")
}

/// One fixture document whose `tag` carries the shared term.
pub(crate) fn count_document(index: u64, family: Family) -> SegmentDocument {
    let mut document = SegmentDocument::new(
        DocumentKey::new(format!("doc-{index:06}")).expect("fixture document key"),
    );
    document.fields.insert(
        "tag".to_owned(),
        FieldValues::Single(FieldValue::Keyword("common".to_owned())),
    );
    if family.detail_family() {
        document.fields.insert(
            "extra".to_owned(),
            FieldValues::Single(FieldValue::Keyword("x".to_owned())),
        );
    }
    document
}

/// Encode one term's payload with the family's real encoder.
fn encode_payload(family: Family, physical_rows: usize, postings: &[Posting]) -> Vec<u8> {
    let limits = SegmentLimits::default();
    let doc_count = physical_rows as u64;
    match family {
        Family::LegacyFreq | Family::LegacyPos => {
            encode_postings_block(doc_count, postings, &limits).expect("legacy encode")
        }
        Family::SplitFreq | Family::SplitPos => {
            encode_split_postings_block(doc_count, postings, &limits).expect("split encode")
        }
        Family::AdaptiveFreq | Family::AdaptivePos | Family::EFreq | Family::EPos => {
            encode_adaptive_postings_block(doc_count, postings, &limits).expect("adaptive encode")
        }
        Family::EDocs => {
            let doc_ids: Vec<u64> = postings.iter().map(|posting| posting.doc_id).collect();
            encode_doc_id_postings_block(doc_count, &doc_ids, &limits).expect("docs encode")
        }
    }
}

/// Rebuild one built container's `DICTIONARY`/`POSTINGS` pair for `tag`.
///
/// The required-feature set is rewritten to exactly this family: the E detail
/// feature is kept only for the E families, and the split/adaptive framing
/// features are set from the family alone.
fn install_tag_postings(
    original: &[u8],
    family: Family,
    posting_doc_count: u64,
    payload: &[u8],
) -> Vec<u8> {
    let limits = SegmentLimits::default();
    let view = parse_container(original, &limits).expect("fixture container");
    let reader = SegmentReader::open(original.to_vec(), limits).expect("open fixture base");
    let target_field = reader
        .schema()
        .field_id("tag")
        .expect("fixture schema has the tag field");
    drop(reader);

    let entry = DictionaryEntry {
        term: "common".to_owned(),
        doc_freq: posting_doc_count,
        postings_offset: 0,
        postings_length: payload.len() as u64,
    };
    let dictionary =
        encode_dictionary(&[(target_field, vec![entry])], &limits).expect("fixture dictionary");

    let mut builder = ContainerBuilder::new(view.kind(), view.doc_count());
    for (feature, version) in view.required_features() {
        if *feature == 1 && *version == 1 {
            continue;
        }
        if *feature == FEATURE_POSITIONAL
            || *feature == FEATURE_SPLIT_POSTINGS
            || *feature == FEATURE_ADAPTIVE_POSTINGS
            || *feature == FEATURE_FIELD_POSTINGS_DETAIL
        {
            continue;
        }
        builder.require_feature(*feature, *version);
    }
    for (feature, version) in view.optional_features() {
        builder.optional_feature(*feature, *version);
    }
    if family.detail_family() {
        builder.require_feature(FEATURE_FIELD_POSTINGS_DETAIL, 1);
    }
    if family.positional() || family.frame().is_some() {
        builder.require_feature(FEATURE_POSITIONAL, 1);
    }
    if let Some((feature, version)) = family.frame() {
        builder.require_feature(feature, version);
    }

    let mut sections: Vec<(SectionKind, u16, u64, Vec<u8>)> = Vec::new();
    let mut replaced = false;
    for section in view.sections() {
        let body = match section.kind {
            SectionKind::Dictionary => dictionary.clone(),
            SectionKind::Postings => {
                replaced = true;
                payload.to_vec()
            }
            _ => {
                let start = section.offset as usize;
                original[start..start + section.length as usize].to_vec()
            }
        };
        sections.push((section.kind, section.flags, section.aux, body));
    }
    if !replaced {
        let index = sections
            .iter()
            .position(|(kind, ..)| *kind == SectionKind::DocKeys)
            .unwrap_or(sections.len());
        sections.splice(
            index..index,
            [
                (SectionKind::Dictionary, 0, 0, dictionary),
                (SectionKind::Postings, 0, 0, payload.to_vec()),
            ],
        );
    }
    for (kind, flags, aux, body) in sections {
        builder.section(kind, flags, aux, body);
    }
    builder.build().expect("rebuilt fixture container")
}

/// Build one genuinely encoded immutable segment for `family` over
/// `physical_rows` documents whose single `common` term carries `postings`.
pub(crate) fn segment_with_postings(
    family: Family,
    physical_rows: usize,
    postings: &[Posting],
) -> Vec<u8> {
    let mut builder = SegmentBuilder::new(count_schema(family), AnalyzerRegistry::builtin())
        .expect("fixture builder")
        .with_layout(Layout::Insertion)
        .with_limits(SegmentLimits::default());
    for index in 0..physical_rows as u64 {
        builder
            .add_document(count_document(index, family))
            .expect("fixture add");
    }
    let base = builder.build().expect("fixture base build").bytes;
    if physical_rows == 0 {
        // A P=0 fixture uses the same valid owner with a genuinely absent term.
        return base;
    }
    let payload = encode_payload(family, physical_rows, postings);
    install_tag_postings(&base, family, postings.len() as u64, &payload)
}

/// Build one genuinely encoded immutable segment for `family` over
/// `physical_rows` documents whose single term is `common` with the fixed
/// `1 + i % 3` frequency table.
pub(crate) fn count_segment(family: Family, physical_rows: usize) -> Vec<u8> {
    segment_with_postings(
        family,
        physical_rows,
        &fixture_postings(family, physical_rows),
    )
}

/// Literal frequency-one postings for exactly `ids`, in ascending id order.
pub(crate) fn unit_postings(ids: &[u64]) -> Vec<Posting> {
    ids.iter()
        .map(|doc_id| Posting {
            doc_id: *doc_id,
            freq: 1,
            occurrences: vec![Occurrence {
                position: 0,
                position_length: 1,
                value_index: 0,
                start_offset: 0,
                end_offset: 0,
            }],
        })
        .collect()
}

/// The positional family used by the private strict-evaluator budget fixtures.
pub(crate) const STRICT_FAMILY: Family = Family::AdaptivePos;

/// Literal frequency-one postings for the small budget fixture.
pub(crate) fn unit_frequency_postings(family: Family, physical_rows: usize) -> Vec<Posting> {
    (0..physical_rows as u64)
        .map(|doc_id| Posting {
            doc_id,
            freq: if family.docs_only() { 0 } else { 1 },
            occurrences: if family.positional() {
                vec![Occurrence {
                    position: 0,
                    position_length: 1,
                    value_index: 0,
                    start_offset: 0,
                    end_offset: 0,
                }]
            } else {
                Vec::new()
            },
        })
        .collect()
}

/// Open a built fixture container as a reader.
pub(crate) fn open_reader(bytes: Vec<u8>) -> SegmentReader {
    SegmentReader::open(bytes, SegmentLimits::default()).expect("open fixture segment")
}

/// Build the all-live mask.
pub(crate) fn live_all(physical_rows: usize) -> Vec<bool> {
    vec![true; physical_rows]
}

/// Apply the plan's fixed deletion mask `{127, 128, 255, 256}`.
pub(crate) fn masked_live(physical_rows: usize) -> Vec<bool> {
    (0..physical_rows as u64)
        .map(|doc_id| !matches!(doc_id, 127 | 128 | 255 | 256))
        .collect()
}

/// The literal number of effective-live matches for a mask over the fixture.
pub(crate) fn expected_matched(live: &[bool]) -> u64 {
    live.iter().filter(|flag| **flag).count() as u64
}

/// Literal `(physical, live)` block geometry for the fixture corpus.
pub(crate) fn expected_block_geometry(physical_rows: usize, live: &[bool]) -> Vec<(u64, u64)> {
    let mut blocks = Vec::new();
    let mut remaining = physical_rows;
    let mut offset = 0usize;
    while remaining > 0 {
        let physical = remaining.min(128);
        let live_rows = live[offset..offset + physical]
            .iter()
            .filter(|flag| **flag)
            .count() as u64;
        blocks.push((physical as u64, live_rows));
        remaining -= physical;
        offset += physical;
    }
    blocks
}

/// The literal frequency total for the frequency/positional families.
#[allow(dead_code)] // Documents the literal frequency total used by the budget fixtures.
pub(crate) fn expected_frequency_total(physical_rows: usize) -> u64 {
    (0..physical_rows as u64).map(fixture_frequency).sum()
}

/// How to corrupt one term payload while still producing a checksum-valid
/// container envelope.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CorruptMode {
    /// Append one stray byte after the otherwise complete payload.
    TrailingByte,
    /// Truncate the payload to `len` bytes.
    Truncate(usize),
}

/// Rebuild `segment` with a corrupted `common` payload for the `tag` field.
///
/// The container is re-emitted with a freshly computed digest, so the failure
/// under test is the postings decoding error itself, never a checksum mismatch.
pub(crate) fn corrupt_tag_postings(segment: &[u8], mode: CorruptMode) -> Vec<u8> {
    let limits = SegmentLimits::default();
    let view = parse_container(segment, &limits).expect("fixture container");
    let reader = SegmentReader::open(segment.to_vec(), limits).expect("open fixture base");
    let target_field = reader
        .schema()
        .field_id("tag")
        .expect("fixture schema has the tag field");
    let entry = reader
        .dictionary()
        .and_then(|dictionary| dictionary.lookup(target_field, "common"))
        .cloned()
        .expect("fixture dictionary entry");
    drop(reader);
    let body = view.body(SectionKind::Postings).expect("postings body");
    let start = entry.postings_offset as usize;
    let end = start + entry.postings_length as usize;
    let mut payload = body[start..end].to_vec();
    match mode {
        CorruptMode::TrailingByte => payload.push(0x7f),
        CorruptMode::Truncate(len) => payload.truncate(len.min(payload.len())),
    }
    rebuild_with_payload(segment, &view, target_field, entry.doc_freq, &payload)
}

/// Re-emit `segment` with `payload` installed as the `common` extent and a fresh
/// container digest.
fn rebuild_with_payload(
    segment: &[u8],
    view: &crate::segment::format::ContainerView<'_>,
    target_field: u32,
    doc_freq: u64,
    payload: &[u8],
) -> Vec<u8> {
    let limits = SegmentLimits::default();
    let entry = DictionaryEntry {
        term: "common".to_owned(),
        doc_freq,
        postings_offset: 0,
        postings_length: payload.len() as u64,
    };
    let dictionary =
        encode_dictionary(&[(target_field, vec![entry])], &limits).expect("fixture dictionary");
    let mut builder = ContainerBuilder::new(view.kind(), view.doc_count());
    for (feature, version) in view.required_features() {
        if *feature == 1 && *version == 1 {
            continue;
        }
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
    builder.build().expect("rebuilt corrupt fixture container")
}

/// The shared streaming corpus schema: `d` Docs, `f` DocsAndFreqs, `p`
/// Positions and a columnar `rank` Keyword sort field.
pub(crate) fn stream_schema() -> ContractSchema {
    ContractSchema::new(
        vec![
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
                "rank",
                FieldType::Keyword,
                Cardinality::Single,
                FieldOptions::new(true, true, true),
            )
            .with_normalizer("keyword"),
        ],
        None,
    )
    .expect("stream schema")
}

/// Literal streaming document `index`: identical `d`/`f`/`p` text of `common`
/// repeated `1 + index % 3` times, rank `r{512 - index:06}`.
pub(crate) fn stream_document(index: usize) -> Document {
    let text = vec!["common"; 1 + index % 3].join(" ");
    let mut document = Document::new(DocumentKey::new(format!("doc-{index:04}")).expect("key"));
    for field in ["d", "f", "p"] {
        document
            .insert(field, FieldValues::Single(FieldValue::Text(text.clone())))
            .expect("text");
    }
    document
        .insert(
            "rank",
            FieldValues::Single(FieldValue::Keyword(format!("r{:06}", 512 - index))),
        )
        .expect("rank");
    document
}

/// Build a real single-segment index over the streaming corpus.
pub(crate) fn stream_index(count: usize) -> (Index, Arc<crate::index::ReaderSnapshot>) {
    let directory: Arc<dyn Directory> = Arc::new(MemoryDirectory::new());
    let schema = stream_schema();
    let registry = AnalyzerRegistry::builtin();
    let limits = crate::index::IndexLimits::new()
        .with_max_pending_docs(100_000)
        .with_max_pending_bytes(64 * 1024 * 1024);
    {
        let index = Index::create_with_limits(
            Arc::clone(&directory),
            schema.clone(),
            registry.clone(),
            limits.clone(),
        )
        .expect("create");
        let mut writer = index.writer().expect("writer");
        for position in 0..count {
            writer.insert(stream_document(position)).expect("insert");
        }
        writer.commit().expect("commit");
    }
    let index = Index::open_with_limits(directory, schema, registry, limits).expect("reopen");
    let snapshot = index.snapshot();
    (index, snapshot)
}

/// One streaming request for `field` at `demand` with `k` requested hits.
pub(crate) fn stream_request(field: &str, demand: QueryDemand, k: usize) -> UnifiedRequest {
    UnifiedRequest {
        demand,
        sort: Sort::new(vec![SortField::new("rank", SortDirection::Asc)]),
        projection: Projection::Fields(vec!["d".to_owned(), "f".to_owned(), "p".to_owned()]),
        ..UnifiedRequest::new(
            Query::Term {
                field: field.to_owned(),
                value: FieldValue::Text("common".to_owned()),
            },
            TopK { limit: k },
        )
    }
}

/// Run one streaming request against the bound snapshot.
pub(crate) fn run_stream(
    snapshot: &crate::index::ReaderSnapshot,
    schema: &ContractSchema,
    request: &UnifiedRequest,
) -> crate::search::SearchResult<crate::search::UnifiedResponse> {
    let registry = AnalyzerRegistry::builtin();
    let searcher =
        crate::search::UnifiedSearcher::new(snapshot, schema, &registry, SearchLimits::default());
    searcher.search(request, &Budgets::new(), &crate::analysis::NeverCancel)
}

/// One independently measured cancellation-parity receipt.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct CancelParity {
    /// The healthy cancellation-callback count `P` (identical for both arms).
    pub(crate) polls: u64,
    /// How many cancellation ordinals were compared.
    pub(crate) swept: u64,
}

/// Counting cancellation adapter: `is_cancelled` records the poll and fires at
/// exactly `target`.
pub(crate) struct CountingCancel {
    polls: std::cell::Cell<u64>,
    target: u64,
    fired: std::cell::RefCell<
        Option<(
            crate::search::execute::perf07f_phase::Phase,
            crate::search::execute::perf07f_observation::Counts,
        )>,
    >,
}

impl CountingCancel {
    /// A new adapter that cancels at `target` (`u64::MAX` never cancels).
    pub(crate) fn new(target: u64) -> Self {
        Self {
            polls: std::cell::Cell::new(0),
            target,
            fired: std::cell::RefCell::new(None),
        }
    }

    /// Polls observed so far.
    pub(crate) fn polls(&self) -> u64 {
        self.polls.get()
    }
}

impl crate::analysis::Cancellation for CountingCancel {
    fn is_cancelled(&self) -> bool {
        let next = self.polls.get() + 1;
        self.polls.set(next);
        if next == self.target {
            *self.fired.borrow_mut() = Some((
                crate::search::execute::perf07f_phase::current(),
                crate::search::execute::perf07f_observation::snapshot(),
            ));
            true
        } else {
            false
        }
    }
}

fn run_with(
    snapshot: &crate::index::ReaderSnapshot,
    schema: &ContractSchema,
    request: &UnifiedRequest,
    cancel: &dyn crate::analysis::Cancellation,
) -> crate::search::SearchResult<crate::search::UnifiedResponse> {
    let registry = AnalyzerRegistry::builtin();
    let searcher =
        crate::search::UnifiedSearcher::new(snapshot, schema, &registry, SearchLimits::default());
    searcher.search(request, &Budgets::new(), cancel)
}

fn run_materialized_with(
    snapshot: &crate::index::ReaderSnapshot,
    schema: &ContractSchema,
    request: &UnifiedRequest,
    cancel: &dyn crate::analysis::Cancellation,
) -> crate::search::SearchResult<crate::search::UnifiedResponse> {
    let _guard = crate::search::execute::perf07f_observation::ForceMaterializedGuard::arm();
    run_with(snapshot, schema, request, cancel)
}

fn assert_healthy_parity_route(
    observed: &crate::search::execute::perf07f_observation::Counts,
    physical_rows: u64,
    count_kind: bool,
    label: &str,
) {
    assert_eq!(
        (observed.count_admissions, observed.topk_admissions),
        if count_kind { (1, 0) } else { (0, 1) },
        "{label}: exact admitted producer"
    );
    assert_eq!(
        (
            observed.key_probe_attempts,
            observed.postings_probe_attempts
        ),
        if count_kind { (0, 0) } else { (1, 1) },
        "{label}: exact eligibility probes"
    );
    assert_eq!(
        (
            observed.physical_rows,
            observed.decoder_next_calls,
            observed.terminal_eofs,
            observed.primary_barriers,
            observed.completed_segments,
            observed.materialized_leaf_entries
        ),
        (
            physical_rows,
            physical_rows + 1,
            1,
            u64::from(!count_kind),
            1,
            0
        ),
        "{label}: fixed physical corpus and actual completed bounded route"
    );
}

fn assert_cancelled_phase(
    counter: &CountingCancel,
    observed: &crate::search::execute::perf07f_observation::Counts,
    physical_rows: u64,
    count_kind: bool,
    label: &str,
) {
    use crate::search::execute::perf07f_phase::Phase;
    let fired = counter.fired.borrow();
    let (phase, at_cancel) = fired
        .as_ref()
        .expect("the armed poll actually returned true");
    // A cancellation after segment success belongs to response finalization;
    // otherwise no subsequent request-local work may fabricate a committed owner.
    assert_eq!(
        observed.completed_segments, at_cancel.completed_segments,
        "{label}: completed owners are unchanged after cancellation at {phase:?}"
    );
    assert_eq!(
        observed.completed_matches, at_cancel.completed_matches,
        "{label}: owner receipts are unchanged after cancellation"
    );
    assert_eq!(
        observed.committed_matches, at_cancel.committed_matches,
        "{label}: committed matches are unchanged after cancellation"
    );
    if at_cancel.completed_segments == 0 {
        assert_eq!(
            observed.committed_matches, 0,
            "{label}: failed execution commits nothing"
        );
        assert!(
            observed.completed_matches.is_empty(),
            "{label}: no successful owner receipt"
        );
    } else {
        assert_eq!(
            *phase,
            Phase::Other,
            "{label}: late cancellation is finalization"
        );
        assert_healthy_parity_route(observed, physical_rows, count_kind, label);
    }
    match phase {
        Phase::Decoder(_) => {
            assert_eq!(
                (observed.physical_rows, observed.decoder_next_calls),
                (at_cancel.physical_rows, at_cancel.decoder_next_calls),
                "{label}: decoder cancellation advances no more physical input"
            );
            assert_eq!(
                (observed.terminal_eofs, observed.primary_barriers),
                (0, 0),
                "{label}: cancelled decoder has no primary completion"
            );
        }
        Phase::ReadyBinder => {
            assert!(!count_kind, "CountOnly never binds an identity");
            assert_eq!(
                (
                    observed.physical_rows,
                    observed.decoder_next_calls,
                    observed.terminal_eofs,
                    observed.primary_barriers,
                    observed.completed_segments
                ),
                (physical_rows, physical_rows + 1, 1, 1, 0),
                "{label}: binder follows primary barrier"
            );
        }
        Phase::Other => {}
    }
}

/// Independently measure both real routes, then compare every cancellation poll.
pub(crate) fn cancel_parity(
    snapshot: &crate::index::ReaderSnapshot,
    schema: &ContractSchema,
    request: &UnifiedRequest,
    label: &str,
    count_kind: bool,
    physical_rows: u64,
) -> CancelParity {
    use crate::search::SearchError;
    use crate::search::execute::{perf07f_observation as fobs, perf07f_phase};
    let reset = || {
        fobs::reset();
        perf07f_phase::reset();
    };
    reset();
    let bounded = CountingCancel::new(u64::MAX);
    let bounded_healthy = run_with(snapshot, schema, request, &bounded)
        .unwrap_or_else(|error| panic!("{label}: healthy bounded request: {error:?}"));
    let polls = bounded.polls();
    let bounded_observed = fobs::snapshot();
    assert_healthy_parity_route(&bounded_observed, physical_rows, count_kind, label);

    reset();
    let control = CountingCancel::new(u64::MAX);
    let materialized_healthy = run_materialized_with(snapshot, schema, request, &control)
        .unwrap_or_else(|error| panic!("{label}: healthy materialized request: {error:?}"));
    let materialized_polls = control.polls();
    assert_no_bounded_execution(label);
    assert_eq!(
        fobs::snapshot().materialized_leaf_entries,
        1,
        "{label}: real materialized builder"
    );
    assert_eq!(
        polls, materialized_polls,
        "{label}: independently measured poll parity"
    );
    assert!(
        polls > 0 && polls <= 4096,
        "{label}: measured poll bound {polls}"
    );
    assert_eq!(
        bounded_healthy, materialized_healthy,
        "{label}: complete healthy response parity"
    );

    let pre = crate::analysis::CancellationFlag::new();
    pre.cancel();
    reset();
    assert!(matches!(
        run_with(snapshot, schema, request, &pre),
        Err(SearchError::Cancelled)
    ));
    assert_no_bounded_execution("pre-cancel bounded");
    reset();
    assert!(matches!(
        run_materialized_with(snapshot, schema, request, &pre),
        Err(SearchError::Cancelled)
    ));
    assert_no_bounded_execution("pre-cancel materialized");

    for ordinal in 1..=polls {
        reset();
        let bounded = CountingCancel::new(ordinal);
        let bounded_outcome = run_with(snapshot, schema, request, &bounded);
        let bounded_observed = fobs::snapshot();
        assert_eq!(
            bounded.polls(),
            ordinal,
            "{label}: bounded cancellation ordinal {ordinal}"
        );
        assert!(
            matches!(bounded_outcome, Err(SearchError::Cancelled)),
            "{label}: bounded ordinal {ordinal}: {bounded_outcome:?}"
        );
        assert_cancelled_phase(
            &bounded,
            &bounded_observed,
            physical_rows,
            count_kind,
            label,
        );
        // Preserve and assert this arm before the control can reset its witnesses.
        reset();
        let materialized = CountingCancel::new(ordinal);
        let materialized_outcome = run_materialized_with(snapshot, schema, request, &materialized);
        assert_eq!(
            materialized.polls(),
            ordinal,
            "{label}: control cancellation ordinal {ordinal}"
        );
        assert!(
            matches!(materialized_outcome, Err(SearchError::Cancelled)),
            "{label}: control ordinal {ordinal}: {materialized_outcome:?}"
        );
        assert_no_bounded_execution(label);
        assert_eq!(
            format!("{bounded_outcome:?}"),
            format!("{materialized_outcome:?}"),
            "{label}: exact typed outcome at ordinal {ordinal}"
        );
    }

    reset();
    let past = CountingCancel::new(polls + 1);
    let past_response = run_with(snapshot, schema, request, &past).expect("bounded P+1 succeeds");
    assert_healthy_parity_route(&fobs::snapshot(), physical_rows, count_kind, label);
    assert_eq!(past.polls(), polls);
    reset();
    let past_control = CountingCancel::new(polls + 1);
    let past_reference = run_materialized_with(snapshot, schema, request, &past_control)
        .expect("materialized P+1 succeeds");
    assert_no_bounded_execution(label);
    assert_eq!(past_control.polls(), polls);
    assert_eq!(
        past_response, past_reference,
        "{label}: P+1 complete response parity"
    );

    reset();
    let refusing = CountingCancel::new(polls / 2);
    let refused = run_with(snapshot, schema, request, &refusing);
    assert!(
        matches!(refused, Err(SearchError::Cancelled)),
        "{label}: recovery setup is cancellation"
    );
    assert_cancelled_phase(
        &refusing,
        &fobs::snapshot(),
        physical_rows,
        count_kind,
        label,
    );
    reset();
    let recovered = run_with(snapshot, schema, request, &crate::analysis::NeverCancel)
        .expect("same-owner unarmed recovery succeeds");
    assert_healthy_parity_route(&fobs::snapshot(), physical_rows, count_kind, label);
    assert_eq!(
        recovered, bounded_healthy,
        "{label}: full same-owner recovery response"
    );
    println!("PERF07F_CANCEL_PARITY {label} polls={polls} ordinals_compared={polls}");
    CancelParity {
        polls,
        swept: polls,
    }
}

/// The X04 Top-K arm: a full multi-block corpus and a single partial-tail corpus.
pub(crate) fn topk_cancel_parity() -> Vec<CancelParity> {
    let mut receipts = Vec::new();
    for (count, label) in [
        (257usize, "topk-full-block-257"),
        (20, "topk-partial-tail-20"),
    ] {
        let (_index, snapshot) = stream_index(count);
        let schema = stream_schema();
        // Warm the owner with the same request family so both proofs are ready.
        let _ = run_stream(
            &snapshot,
            &schema,
            &stream_request("p", QueryDemand::Legacy, 10),
        )
        .unwrap_or_else(|error| panic!("{label}: warm failed: {error:?}"));
        let request = stream_request("p", QueryDemand::NoScores, 10);
        receipts.push(cancel_parity(
            &snapshot,
            &schema,
            &request,
            label,
            false,
            count as u64,
        ));
    }
    // The masked `N != M` case: 13 matches over 30 live documents.
    {
        let (_index, snapshot) = n_ne_m_index();
        let schema = stream_schema();
        let _ = run_stream(
            &snapshot,
            &schema,
            &stream_request("p", QueryDemand::Legacy, 10),
        )
        .unwrap_or_else(|error| panic!("topk-masked-n-ne-m: warm failed: {error:?}"));
        let request = stream_request("p", QueryDemand::NoScores, 10);
        receipts.push(cancel_parity(
            &snapshot,
            &schema,
            &request,
            "topk-masked-n-ne-m",
            false,
            20,
        ));
    }
    receipts
}

/// The X04 CountOnly arm: all three reduced/full details over three geometries.
pub(crate) fn count_cancel_parity() -> Vec<CancelParity> {
    let mut receipts = Vec::new();
    // (field, label) for the three persisted details of the stream schema.
    let details = [("d", "docs"), ("f", "frequency"), ("p", "positional")];
    for (field, detail) in details {
        for geometry in ["full257", "partial20", "n-ne-m"] {
            let snapshot;
            let schema = stream_schema();
            let (_keep_full, _keep_partial);
            match geometry {
                "full257" => {
                    let (index, snap) = stream_index(257);
                    _keep_full = Some(index);
                    snapshot = snap;
                }
                "partial20" => {
                    let (index, snap) = stream_index(20);
                    _keep_partial = Some(index);
                    snapshot = snap;
                }
                _ => {
                    let (index, snap) = n_ne_m_index();
                    _keep_full = Some(index);
                    snapshot = snap;
                }
            }
            let label = format!("count-{detail}-{geometry}");
            let request =
                UnifiedRequest::count_only(stream_request(field, QueryDemand::CountOnly, 0).query);
            // Warm successfully with this exact CountOnly request and same owner.
            run_stream(&snapshot, &schema, &request).unwrap_or_else(|error| {
                panic!("{label}: exact CountOnly warmup failed: {error:?}")
            });
            let physical_rows = if geometry == "full257" { 257 } else { 20 };
            receipts.push(cancel_parity(
                &snapshot,
                &schema,
                &request,
                &label,
                true,
                physical_rows,
            ));
        }
    }
    receipts
}

/// Install several terms sharing one POSTINGS body (ascending term order).
pub(crate) fn install_terms_container(
    family: Family,
    segment_doc_count: usize,
    terms: &[(String, u64, Vec<u8>)],
) -> Vec<u8> {
    let limits = SegmentLimits::default();
    let mut builder = SegmentBuilder::new(count_schema(family), AnalyzerRegistry::builtin())
        .expect("fixture builder")
        .with_layout(Layout::Insertion)
        .with_limits(limits);
    for index in 0..segment_doc_count as u64 {
        builder
            .add_document(count_document(index, family))
            .expect("fixture add");
    }
    let base = builder.build().expect("fixture base build").bytes;

    let view = parse_container(&base, &limits).expect("fixture container");
    let reader = SegmentReader::open(base.clone(), limits).expect("open fixture base");
    let target_field = reader.schema().field_id("tag").expect("tag field");
    drop(reader);

    let mut payload = Vec::new();
    let mut entries = Vec::new();
    for (term, doc_freq, body) in terms {
        let offset = payload.len() as u64;
        payload.extend_from_slice(body);
        entries.push(DictionaryEntry {
            term: term.clone(),
            doc_freq: *doc_freq,
            postings_offset: offset,
            postings_length: body.len() as u64,
        });
    }
    let dictionary =
        encode_dictionary(&[(target_field, entries)], &limits).expect("fixture dictionary");

    let mut out = ContainerBuilder::new(view.kind(), view.doc_count());
    for (feature, version) in view.required_features() {
        if *feature == 1 && *version == 1 {
            continue;
        }
        out.require_feature(*feature, *version);
    }
    for (feature, version) in view.optional_features() {
        out.optional_feature(*feature, *version);
    }
    let mut sections: Vec<(SectionKind, u16, u64, Vec<u8>)> = Vec::new();
    let mut replaced = false;
    for section in view.sections() {
        let body = match section.kind {
            SectionKind::Dictionary => dictionary.clone(),
            SectionKind::Postings => {
                replaced = true;
                payload.clone()
            }
            _ => {
                let start = section.offset as usize;
                base[start..start + section.length as usize].to_vec()
            }
        };
        sections.push((section.kind, section.flags, section.aux, body));
    }
    if !replaced {
        let index = sections
            .iter()
            .position(|(kind, ..)| *kind == SectionKind::DocKeys)
            .unwrap_or(sections.len());
        sections.splice(
            index..index,
            [
                (SectionKind::Dictionary, 0, 0, dictionary),
                (SectionKind::Postings, 0, 0, payload),
            ],
        );
    }
    for (kind, flags, aux, body) in sections {
        out.section(kind, flags, aux, body);
    }
    out.build().expect("rebuilt multi-term container")
}

/// The literal `[(0,1),(2,2)]` postings for the FIFO fixture over four documents.
pub(crate) fn fifo_pairs_postings() -> Vec<Posting> {
    vec![
        Posting {
            doc_id: 0,
            freq: 1,
            occurrences: vec![Occurrence {
                position: 1,
                position_length: 1,
                value_index: 0,
                start_offset: 0,
                end_offset: 1,
            }],
        },
        Posting {
            doc_id: 2,
            freq: 2,
            occurrences: vec![
                Occurrence {
                    position: 1,
                    position_length: 1,
                    value_index: 0,
                    start_offset: 0,
                    end_offset: 1,
                },
                Occurrence {
                    position: 3,
                    position_length: 1,
                    value_index: 1,
                    start_offset: 4,
                    end_offset: 5,
                },
            ],
        },
    ]
}

/// Encode the FIFO fixture's adaptive positional payload (marker 7).
pub(crate) fn fifo_payload() -> Vec<u8> {
    let limits = SegmentLimits::default();
    let payload = encode_adaptive_postings_block(4, &fifo_pairs_postings(), &limits)
        .expect("fifo payload encode");
    assert_eq!(payload[0], 7, "short positional marker");
    payload
}

/// Literal uniform document `index`: identical `d`/`f`/`p` text `common` once
/// (tf == dl == 1) and rank `r{512 - index:06}`.
pub(crate) fn uniform_document(index: usize) -> Document {
    let mut document = Document::new(DocumentKey::new(format!("doc-{index:04}")).expect("key"));
    for field in ["d", "f", "p"] {
        document
            .insert(
                field,
                FieldValues::Single(FieldValue::Text("common".to_owned())),
            )
            .expect("text");
    }
    document
        .insert(
            "rank",
            FieldValues::Single(FieldValue::Keyword(format!("r{:06}", 512 - index))),
        )
        .expect("rank");
    document
}

/// Build a real single-segment index over the uniform tf==1 corpus.
pub(crate) fn uniform_index(count: usize) -> (Index, Arc<crate::index::ReaderSnapshot>) {
    let directory: Arc<dyn Directory> = Arc::new(MemoryDirectory::new());
    let schema = stream_schema();
    let registry = AnalyzerRegistry::builtin();
    let limits = crate::index::IndexLimits::new()
        .with_max_pending_docs(100_000)
        .with_max_pending_bytes(64 * 1024 * 1024);
    {
        let index = Index::create_with_limits(
            Arc::clone(&directory),
            schema.clone(),
            registry.clone(),
            limits.clone(),
        )
        .expect("create");
        let mut writer = index.writer().expect("writer");
        for position in 0..count {
            writer.insert(uniform_document(position)).expect("insert");
        }
        writer.commit().expect("commit");
    }
    let index = Index::open_with_limits(directory, schema, registry, limits).expect("reopen");
    let snapshot = index.snapshot();
    (index, snapshot)
}

/// A document whose logical key is exactly 1024 bytes.
pub(crate) fn long_key_document(index: usize) -> Document {
    let mut key = "x".repeat(1020);
    key.push_str(&format!("{index:04}"));
    assert_eq!(key.len(), 1024);
    let mut document = Document::new(DocumentKey::new(key).expect("long key"));
    for field in ["d", "f", "p"] {
        document
            .insert(
                field,
                FieldValues::Single(FieldValue::Text("common".to_owned())),
            )
            .expect("text");
    }
    document
        .insert(
            "rank",
            FieldValues::Single(FieldValue::Keyword(format!("r{:06}", 512 - index))),
        )
        .expect("rank");
    document
}

/// Build a real single-segment index over the 1024-byte-key tf==1 corpus.
pub(crate) fn long_key_index(count: usize) -> (Index, Arc<crate::index::ReaderSnapshot>) {
    let directory: Arc<dyn Directory> = Arc::new(MemoryDirectory::new());
    let schema = stream_schema();
    let registry = AnalyzerRegistry::builtin();
    let limits = crate::index::IndexLimits::new()
        .with_max_pending_docs(100_000)
        .with_max_pending_bytes(128 * 1024 * 1024);
    {
        let index = Index::create_with_limits(
            Arc::clone(&directory),
            schema.clone(),
            registry.clone(),
            limits.clone(),
        )
        .expect("create");
        let mut writer = index.writer().expect("writer");
        for position in 0..count {
            writer.insert(long_key_document(position)).expect("insert");
        }
        writer.commit().expect("commit");
    }
    let index = Index::open_with_limits(directory, schema, registry, limits).expect("reopen");
    let snapshot = index.snapshot();
    (index, snapshot)
}

/// A document whose `d`/`f`/`p` text is `other` (it does not match `common`).
pub(crate) fn other_document(index: usize) -> Document {
    let mut document = Document::new(DocumentKey::new(format!("doc-{index:04}")).expect("key"));
    for field in ["d", "f", "p"] {
        document
            .insert(
                field,
                FieldValues::Single(FieldValue::Text("other".to_owned())),
            )
            .expect("text");
    }
    document
        .insert(
            "rank",
            FieldValues::Single(FieldValue::Keyword(format!("r{:06}", 512 - index))),
        )
        .expect("rank");
    document
}

/// The masked `N != M` corpus: 40 slots, `common` on `0..20`, ten deletions.
pub(crate) fn n_ne_m_index() -> (Index, Arc<crate::index::ReaderSnapshot>) {
    let directory: Arc<dyn Directory> = Arc::new(MemoryDirectory::new());
    let schema = stream_schema();
    let registry = AnalyzerRegistry::builtin();
    let limits = crate::index::IndexLimits::new()
        .with_max_pending_docs(100_000)
        .with_max_pending_bytes(64 * 1024 * 1024);
    {
        let index = Index::create_with_limits(
            Arc::clone(&directory),
            schema.clone(),
            registry.clone(),
            limits.clone(),
        )
        .expect("create");
        let mut writer = index.writer().expect("writer");
        for position in 0..40usize {
            let document = if position < 20 {
                uniform_document(position)
            } else {
                other_document(position)
            };
            writer.insert(document).expect("insert");
        }
        writer.commit().expect("commit corpus");
    }
    let index = Index::open_with_limits(
        Arc::clone(&directory),
        schema.clone(),
        registry.clone(),
        limits.clone(),
    )
    .expect("reopen");
    {
        let keys: Vec<DocumentKey> = [0usize, 3, 6, 9, 12, 15, 18, 20, 21, 22]
            .iter()
            .map(|id| DocumentKey::new(format!("doc-{id:04}")).expect("key"))
            .collect();
        let mut writer = index.writer().expect("writer");
        writer
            .delete_keys_for_retention(&keys, "perf07f-n-ne-m")
            .expect("delete");
        writer.commit().expect("commit deletes");
    }
    let reopened =
        Index::open_with_limits(directory, schema, registry, limits).expect("reopen deletes");
    let snapshot = reopened.snapshot();
    (reopened, snapshot)
}

/// Build a fixture container for `family` and install an arbitrary payload.
pub(crate) fn fixture_container(
    family: Family,
    physical_rows: usize,
    posting_doc_count: u64,
    payload: &[u8],
) -> Vec<u8> {
    let limits = SegmentLimits::default();
    let mut builder = SegmentBuilder::new(count_schema(family), AnalyzerRegistry::builtin())
        .expect("fixture builder")
        .with_layout(Layout::Insertion)
        .with_limits(limits);
    for index in 0..physical_rows as u64 {
        builder
            .add_document(count_document(index, family))
            .expect("fixture add");
    }
    let base = builder.build().expect("fixture base build").bytes;
    install_tag_postings(&base, family, posting_doc_count, payload)
}

/// The compact positional EPos payload for `rows` in `1..=128`, tf1.
pub(crate) fn compact_epos_payload(rows: usize) -> Vec<u8> {
    let limits = SegmentLimits::default();
    encode_adaptive_postings_block(
        rows as u64,
        &unit_frequency_postings(Family::EPos, rows),
        &limits,
    )
    .expect("compact positional encode")
}

/// Guard and then corrupt a compact positional payload's declared position
/// length, appending one trailing byte.
pub(crate) fn mutate_compact_trailing_positions(payload: Vec<u8>) -> Vec<u8> {
    let mut payload = payload;
    match payload[0] {
        7 => {
            assert_eq!(payload[1], 1, "compact version");
            assert_eq!(&payload[2..4], &[0x80, 1], "posting_doc_count 128");
            assert_eq!(&payload[4..6], &[0x80, 1], "freq_total 128");
            assert_eq!(&payload[6..8], &[0x80, 1], "doc stream 128");
            assert_eq!(&payload[8..10], &[0x80, 1], "freq stream 128");
            assert_eq!(&payload[10..12], &[0x80, 5], "position stream 640");
            assert_eq!(payload.len(), 12 + 128 + 128 + 640, "complete extent 908");
            payload[10..12].copy_from_slice(&[0x81, 5]);
            payload.push(0);
            assert_eq!(payload.len(), 909);
        }
        5 => {
            assert_eq!(payload[1], 1, "compact version");
            assert_eq!(&payload[2..3], &[1], "freq_total 1");
            assert_eq!(&payload[3..4], &[1], "doc stream 1");
            assert_eq!(&payload[4..5], &[1], "freq stream 1");
            assert_eq!(&payload[5..6], &[5], "position stream 5");
            assert_eq!(payload.len(), 13, "complete extent 13");
            payload[5] = 6;
            payload.push(0);
            assert_eq!(payload.len(), 14);
        }
        other => panic!("unexpected compact positional marker {other}"),
    }
    payload
}

/// The true document-only payload for ids `0..rows`.
pub(crate) fn docs_payload(rows: usize) -> Vec<u8> {
    let limits = SegmentLimits::default();
    let ids: Vec<u64> = (0..rows as u64).collect();
    encode_doc_id_postings_block(rows as u64, &ids, &limits).expect("docs encode")
}

/// Guard and corrupt a blocked document-only payload's declared stream length.
pub(crate) fn mutate_docs_terminal(payload: Vec<u8>) -> Vec<u8> {
    let mut payload = payload;
    assert_eq!(payload[0], 10, "blocked document-only marker");
    assert_eq!(payload[1], 1, "docs version");
    assert_eq!(payload.len(), 363, "complete extent 363");
    assert_eq!(
        u32::from_le_bytes(payload[8..12].try_into().unwrap()),
        3,
        "blocks"
    );
    assert_eq!(
        u64::from_le_bytes(payload[16..24].try_into().unwrap()),
        257,
        "posting_doc_count"
    );
    assert_eq!(
        u64::from_le_bytes(payload[24..32].try_into().unwrap()),
        259,
        "doc stream length"
    );
    payload[24..32].copy_from_slice(&260u64.to_le_bytes());
    payload.insert(291, 0);
    assert_eq!(payload.len(), 364);
    payload
}

/// Guard and corrupt a short document-only payload so the second delta repeats.
pub(crate) fn mutate_docs_latch(payload: Vec<u8>) -> Vec<u8> {
    let mut payload = payload;
    assert_eq!(payload, vec![9, 1, 3, 3, 0, 1, 1], "short docs layout");
    payload[6] = 0;
    payload
}

/// A valid-framing mutation of the canonical split EPos P257/tf1 payload.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum EposMutation {
    /// Replace the frequency byte of physical row `r` with zero.
    ZeroFrequencyAt(usize),
    /// Replace the position-length byte of physical row `r` with zero.
    ZeroPositionLengthAt(usize),
    /// Declare a one-byte-longer position stream and insert a trailing byte.
    TrailingPositionByte,
}

/// Literal framing facts of the canonical split EPos P257/tf1 fixture.
pub(crate) struct EposFraming {
    pub(crate) payload: Vec<u8>,
}

impl EposFraming {
    /// Encode and guard the canonical payload.
    pub(crate) fn canonical() -> Self {
        let postings = unit_frequency_postings(Family::EPos, 257);
        let payload = encode_payload(Family::EPos, 257, &postings);
        let framing = Self { payload };
        assert_eq!(framing.payload[0], 3, "split positional marker");
        assert_eq!(framing.payload[1], 1, "payload version");
        assert_eq!(framing.payload.len(), 1977, "complete extent length");
        assert_eq!(
            u32::from_le_bytes(framing.payload[4..8].try_into().unwrap()),
            128,
            "block_docs"
        );
        assert_eq!(
            u32::from_le_bytes(framing.payload[8..12].try_into().unwrap()),
            3,
            "block_count"
        );
        assert_eq!(
            u64::from_le_bytes(framing.payload[16..24].try_into().unwrap()),
            257,
            "P"
        );
        assert_eq!(
            u64::from_le_bytes(framing.payload[24..32].try_into().unwrap()),
            257,
            "freq_total"
        );
        assert_eq!(
            u64::from_le_bytes(framing.payload[32..40].try_into().unwrap()),
            259,
            "doc stream"
        );
        assert_eq!(
            u64::from_le_bytes(framing.payload[40..48].try_into().unwrap()),
            257,
            "freq stream"
        );
        assert_eq!(
            u64::from_le_bytes(framing.payload[48..56].try_into().unwrap()),
            1285,
            "position stream"
        );
        framing
    }

    /// Apply one mutation, guarding the exact source facts first.
    pub(crate) fn mutated(mut self, mutation: EposMutation) -> Vec<u8> {
        match mutation {
            EposMutation::ZeroFrequencyAt(row) => {
                assert!(row < 257);
                let offset = 315 + row;
                assert_eq!(self.payload[offset], 1, "frequency byte at {row}");
                self.payload[offset] = 0;
            }
            EposMutation::ZeroPositionLengthAt(row) => {
                assert!(row < 257);
                let offset = 573 + 5 * row;
                assert_eq!(self.payload[offset], 1, "position length byte at {row}");
                self.payload[offset] = 0;
            }
            EposMutation::TrailingPositionByte => {
                self.payload[48..56].copy_from_slice(&1286u64.to_le_bytes());
                self.payload.insert(1857, 0);
                assert_eq!(self.payload.len(), 1978, "extent grows by one");
            }
        }
        self.payload
    }
}

/// Install the EPos payload as the `common` term of a fresh valid container.
pub(crate) fn epos_container(payload: Vec<u8>) -> Vec<u8> {
    fixture_container(Family::EPos, 257, 257, &payload)
}

/// Convenience: the canonical EPos P257 fixture container.
pub(crate) fn epos_canonical_container() -> Vec<u8> {
    epos_container(EposFraming::canonical().payload.clone())
}

/// A real single-segment stream corpus with the four fixed deletions applied.
pub(crate) fn stream_deleted_index() -> (Index, Arc<crate::index::ReaderSnapshot>) {
    let directory: Arc<dyn Directory> = Arc::new(MemoryDirectory::new());
    let schema = stream_schema();
    let registry = AnalyzerRegistry::builtin();
    let limits = crate::index::IndexLimits::new()
        .with_max_pending_docs(100_000)
        .with_max_pending_bytes(64 * 1024 * 1024);
    {
        let index = Index::create_with_limits(
            Arc::clone(&directory),
            schema.clone(),
            registry.clone(),
            limits.clone(),
        )
        .expect("create");
        let mut writer = index.writer().expect("writer");
        for position in 0..257usize {
            writer.insert(stream_document(position)).expect("insert");
        }
        writer.commit().expect("commit");
    }
    let index = Index::open_with_limits(
        Arc::clone(&directory),
        schema.clone(),
        registry.clone(),
        limits.clone(),
    )
    .expect("reopen");
    {
        let keys: Vec<DocumentKey> = [127usize, 128, 255, 256]
            .iter()
            .map(|id| DocumentKey::new(format!("doc-{id:04}")).expect("key"))
            .collect();
        let mut writer = index.writer().expect("writer");
        writer
            .delete_keys_for_retention(&keys, "perf07f-stream-deleted")
            .expect("delete");
        writer.commit().expect("commit deletes");
    }
    let reopened =
        Index::open_with_limits(directory, schema, registry, limits).expect("reopen deletes");
    let snapshot = reopened.snapshot();
    (reopened, snapshot)
}

/// The independent BM25 expression used by the Q02/Q05 oracles.
pub(crate) fn bm25_oracle(tf: u64, dl: u64, df: u64, n: u64, total_length: u64) -> f64 {
    let avgdl = total_length as f64 / n as f64;
    let idf = (1.0_f64 + (n as f64 - df as f64 + 0.5) / (df as f64 + 0.5)).ln();
    let tf = tf as f64;
    let dl = dl as f64;
    0.0_f64 + (idf * (tf * (1.2 + 1.0)) / (tf + 1.2 * (1.0 - 0.75 + 0.75 * dl / avgdl)))
}

/// The eight-document tied/missing/null/MultiOne rank corpus.
///
/// Rank shapes by id: 0=`b`, 1=Absent, 2=`a`, 3=ExplicitNull, 4=`b`, 5=`c`,
/// 6=Multi[`a`], 7=`b`. Text in d/f/p is `common` repeated `1 + i % 3`.
pub(crate) fn rank_shape_index() -> (Index, Arc<crate::index::ReaderSnapshot>) {
    let directory: Arc<dyn Directory> = Arc::new(MemoryDirectory::new());
    let schema = stream_schema();
    let registry = AnalyzerRegistry::builtin();
    let limits = crate::index::IndexLimits::new()
        .with_max_pending_docs(100_000)
        .with_max_pending_bytes(64 * 1024 * 1024);
    {
        let index = Index::create_with_limits(
            Arc::clone(&directory),
            schema.clone(),
            registry.clone(),
            limits.clone(),
        )
        .expect("create");
        let mut writer = index.writer().expect("writer");
        for id in 0..8usize {
            let mut document = stream_document(id);
            let state = match id {
                0 | 4 | 7 => FieldValues::Single(FieldValue::Keyword("b".to_owned())),
                1 => FieldValues::Absent,
                2 => FieldValues::Single(FieldValue::Keyword("a".to_owned())),
                3 => FieldValues::ExplicitNull,
                5 => FieldValues::Single(FieldValue::Keyword("c".to_owned())),
                6 => FieldValues::Multi(vec![FieldValue::Keyword("a".to_owned())]),
                other => panic!("unexpected id {other}"),
            };
            document.insert("rank", state).expect("rank");
            writer.insert(document).expect("insert");
        }
        writer.commit().expect("commit");
    }
    let index = Index::open_with_limits(directory, schema, registry, limits).expect("reopen");
    let snapshot = index.snapshot();
    (index, snapshot)
}
