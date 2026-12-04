//! PERF-07-H library acceptance.
//!
//! Every expected identifier, rank string, count and mechanism witness below is
//! derived from the literal input formulas in the PERF-07-H plan, never from a
//! production comparator, decoder or counter.

use super::perf07f_tests::{PhaseTrace, PreparedStrict, pf_limits, phase_of, with_prepared_strict};
use super::*;
use crate::analysis::{AnalyzerRegistry, NeverCancel};
use crate::contract::document::{Cardinality, Document, DocumentKey, FieldValues};
use crate::contract::schema::{FieldDefinition, FieldOptions, PostingsDetail};
use crate::contract::value::{FieldType, FieldValue};
use crate::contract::{MissingValuePosition, QueryDemand, SortDirection, SortField};
use crate::index::Index;
use crate::segment::SegmentLimits;

#[path = "perf07h_tests/review_cases.rs"]
mod review_cases;

const COMMON: &str = "common";

fn h_limits_with(block_docs: u32) -> crate::index::IndexLimits {
    crate::index::IndexLimits::default()
        .with_max_pending_docs(100_000)
        .with_max_pending_bytes(256 * 1024 * 1024)
        .with_segment_limits(SegmentLimits::default().with_block_docs_default(block_docs))
}

fn h_limits() -> crate::index::IndexLimits {
    h_limits_with(128)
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

fn text_field(name: &str, detail: PostingsDetail) -> FieldDefinition {
    FieldDefinition::new(
        name,
        FieldType::Text,
        Cardinality::Multi,
        FieldOptions::new(true, true, false),
    )
    .with_analyzer("standard_folded")
    .with_postings_detail(detail)
}

fn h_schema() -> Schema {
    Schema::new(
        vec![
            text_field("d", PostingsDetail::Docs),
            text_field("f", PostingsDetail::DocsAndFreqs),
            text_field("p", PostingsDetail::Positions),
            keyword_field("rank"),
            keyword_field("rank_rev"),
        ],
        None,
    )
    .expect("h schema")
}

fn common_text(times: usize) -> FieldValues {
    FieldValues::Single(FieldValue::Text(vec![COMMON; times].join(" ")))
}

/// Literal numeric `rank` assignment for the H512 corpus.
fn h_rank_value(index: usize) -> Option<i64> {
    match index {
        0..=127 => Some(127 - index as i64),
        128..=255 => Some(1000 + 255 - index as i64),
        256..=265 => Some(index as i64 - 256),
        266..=383 => Some(2000 + index as i64 - 266),
        _ => None,
    }
}

fn h_rank_state(index: usize) -> FieldValues {
    match h_rank_value(index) {
        Some(value) => FieldValues::Single(FieldValue::Keyword(format!("r{value:04}"))),
        None if index % 2 == 0 => FieldValues::Absent,
        None => FieldValues::ExplicitNull,
    }
}

fn reverse_rank_value(value: i64) -> String {
    format!("r{:04}", 4095 - value)
}

fn h_document(index: usize) -> Document {
    let mut document = Document::new(DocumentKey::new(format!("doc-{index:04}")).expect("key"));
    let text = common_text(1 + index % 3);
    for field in ["d", "f", "p"] {
        document.insert(field, text.clone()).expect("text");
    }
    let rank = h_rank_state(index);
    let reverse = match h_rank_value(index) {
        Some(value) => FieldValues::Single(FieldValue::Keyword(reverse_rank_value(value))),
        None => rank.clone(),
    };
    document.insert("rank", rank).expect("rank");
    document.insert("rank_rev", reverse).expect("rank_rev");
    document
}

fn h_segment_document(index: usize) -> crate::segment::SegmentDocument {
    let mut document = crate::segment::SegmentDocument::new(
        DocumentKey::new(format!("doc-{index:04}")).expect("key"),
    );
    let text = common_text(1 + index % 3);
    for field in ["d", "f", "p"] {
        document.insert(field, text.clone()).expect("text");
    }
    let rank = h_rank_state(index);
    let reverse = match h_rank_value(index) {
        Some(value) => FieldValues::Single(FieldValue::Keyword(reverse_rank_value(value))),
        None => rank.clone(),
    };
    document.insert("rank", rank).expect("rank");
    document.insert("rank_rev", reverse).expect("rank_rev");
    document
}

fn sparse_segment_document(index: usize) -> crate::segment::SegmentDocument {
    let mut document = h_segment_document(index);
    if index % 2 == 1 {
        let other = FieldValues::Single(FieldValue::Text(vec!["other"; 1 + index % 3].join(" ")));
        for field in ["d", "f", "p"] {
            document.insert(field, other.clone()).expect("other");
        }
    }
    document
}

fn u257_segment_document(index: usize, long_key: bool) -> crate::segment::SegmentDocument {
    let key = if long_key {
        let mut key = "x".repeat(1016);
        key.push_str(&format!("doc-{index:04}"));
        assert_eq!(key.len(), 1024);
        key
    } else {
        format!("doc-{index:04}")
    };
    let mut document = crate::segment::SegmentDocument::new(DocumentKey::new(key).expect("key"));
    for field in ["d", "f", "p"] {
        document
            .insert(
                field,
                FieldValues::Single(FieldValue::Text(COMMON.to_owned())),
            )
            .expect("text");
    }
    let value = match index {
        0..=127 => 127 - index as i64,
        128..=255 => 1000 + index as i64 - 128,
        _ => 2000,
    };
    document
        .insert(
            "rank",
            FieldValues::Single(FieldValue::Keyword(format!("r{value:06}"))),
        )
        .expect("rank");
    document
}

fn build_segment_bytes(
    segment_limits: SegmentLimits,
    build: impl Fn(usize) -> crate::segment::SegmentDocument,
    count: usize,
) -> (Vec<u8>, u64) {
    let mut builder = crate::segment::SegmentBuilder::new(h_schema(), AnalyzerRegistry::builtin())
        .expect("builder")
        .with_limits(segment_limits)
        .with_block_docs(segment_limits.block_docs_default());
    for index in 0..count {
        builder.add_document(build(index)).expect("add document");
    }
    let built = builder.build().expect("build segment");
    (built.bytes, count as u64)
}

fn snapshot_of_parts(
    parts: Vec<(Vec<u8>, u64)>,
    segment_limits: SegmentLimits,
) -> std::sync::Arc<crate::index::ReaderSnapshot> {
    use crate::index::{SegmentMeta, SegmentSnapshot};
    let segments = parts
        .into_iter()
        .enumerate()
        .map(|(index, (bytes, doc_count))| {
            let bytes = std::sync::Arc::new(bytes);
            let meta = SegmentMeta::new(
                format!("s-{index}"),
                format!("index/segments/s-{index}.seg"),
                quervant_objectstore::ContentDescriptor::of(&bytes),
                Vec::new(),
                Vec::new(),
                None,
            );
            SegmentSnapshot::new(meta, std::sync::Arc::clone(&bytes), doc_count)
        })
        .collect();
    std::sync::Arc::new(crate::index::ReaderSnapshot::for_test(
        segments,
        segment_limits,
        1 << 28,
        1 << 28,
    ))
}

fn segment_limits(block_docs: u32) -> SegmentLimits {
    SegmentLimits::default().with_block_docs_default(block_docs)
}

fn h512_with(block_docs: u32) -> std::sync::Arc<crate::index::ReaderSnapshot> {
    let limits = segment_limits(block_docs);
    let part = build_segment_bytes(limits, h_segment_document, 512);
    snapshot_of_parts(vec![part], limits)
}

fn h512() -> std::sync::Arc<crate::index::ReaderSnapshot> {
    h512_with(128)
}

fn sparse512_with(block_docs: u32) -> std::sync::Arc<crate::index::ReaderSnapshot> {
    let limits = segment_limits(block_docs);
    let part = build_segment_bytes(limits, sparse_segment_document, 512);
    snapshot_of_parts(vec![part], limits)
}

fn sparse512() -> std::sync::Arc<crate::index::ReaderSnapshot> {
    sparse512_with(128)
}

fn u257(long_key: bool) -> std::sync::Arc<crate::index::ReaderSnapshot> {
    let limits = segment_limits(128);
    let part = build_segment_bytes(
        limits,
        move |index| u257_segment_document(index, long_key),
        257,
    );
    snapshot_of_parts(vec![part], limits)
}

fn keyword_request(
    field: &str,
    sort_field: &str,
    direction: SortDirection,
    missing: MissingValuePosition,
    demand: QueryDemand,
    k: usize,
) -> UnifiedRequest {
    let mut sort = SortField::new(sort_field, direction);
    sort.missing = missing;
    UnifiedRequest {
        demand,
        sort: Sort::new(vec![sort]),
        projection: Projection::Fields(vec![
            "p".to_owned(),
            "rank".to_owned(),
            "rank_rev".to_owned(),
        ]),
        ..UnifiedRequest::new(
            Query::Term {
                field: field.to_owned(),
                value: FieldValue::Text(COMMON.to_owned()),
            },
            TopK { limit: k },
        )
    }
}

fn positive_request(
    sort_field: &str,
    direction: SortDirection,
    demand: QueryDemand,
    k: usize,
) -> UnifiedRequest {
    keyword_request(
        "p",
        sort_field,
        direction,
        MissingValuePosition::Last,
        demand,
        k,
    )
}

/// One private strict collection over shared prepared inputs.
struct HRun {
    result: SearchResult<()>,
    work: u64,
    scanned: u64,
    total_hits: u64,
    retained_global_bytes: u64,
    heap_len: usize,
    observations: perf07f_observation::Counts,
    ledger_receipts: Vec<(
        execute::perf07f_ledger_witness::Snapshot,
        execute::perf07f_ledger_witness::Snapshot,
    )>,
    heap_docs: Vec<u64>,
    h_block_decisions: usize,
    h_rejected_blocks: usize,
    h_pruned_rows: usize,
    h_preparations: usize,
    h_proven_loser_attempts: usize,
    h_pruned_doc_ids: Vec<u64>,
}

fn collect_h(
    prepared: &PreparedStrict<'_>,
    demand: QueryDemand,
    limits: SearchLimits,
    cancel: &dyn Cancellation,
) -> HRun {
    collect_h_with(prepared, demand, limits, cancel, None, 0)
}

fn collect_h_with(
    prepared: &PreparedStrict<'_>,
    demand: QueryDemand,
    limits: SearchLimits,
    cancel: &dyn Cancellation,
    kind: Option<(d3c::Kind, d3c::Profile)>,
    precharge_global: u64,
) -> HRun {
    let plan = prepared.plan;
    let mut budget = CandidateBudget::new(&limits);
    if precharge_global > 0 {
        budget
            .reserve_global_bytes(precharge_global)
            .expect("incoming global reservation");
    }
    let mut meter = MixedWorkMeter::new(
        limits.max_total_work_units(),
        limits.max_typed_work_units(),
        limits.max_scanned_posting_occurrences(),
        cancel,
    );
    let mut scope: Option<SlotMemoryScope<'_>> = None;
    let mut heap: BinaryHeap<MixedEntry<'_>> = BinaryHeap::new();
    let mut ordinal_heap_audit = Some(OrdinalHeapAudit::new());
    let mut compact_hash_audit = CompactHashAudit::new();
    let mut experiment = match kind {
        Some((kind, profile)) => {
            super::d3c::State::for_test(kind, profile, prepared.request.top_k.limit)
        }
        None => super::d3c::State::for_request(
            prepared.request.top_k.limit,
            TopKDuplicateConfig::default(),
            &mut budget,
            &mut scope,
        )
        .expect("production duplicate mode"),
    };
    let mut total_hits = 0u64;
    perf07f_observation::reset();
    perf07h_observation::reset();
    execute::perf07f_phase::reset();
    let _ledger = execute::perf07f_ledger_witness::Scope::arm();
    let result = match demand {
        QueryDemand::NoScores => collect_strict_term_ordinal_body::<false, false>(
            plan,
            prepared.request,
            prepared.readers,
            prepared.guards,
            prepared.live,
            prepared.expansion,
            None,
            prepared.live_summary,
            prepared.map,
            prepared.ordinal_field,
            false,
            &limits,
            &mut meter,
            &mut budget,
            &mut scope,
            &mut heap,
            &mut ordinal_heap_audit,
            &mut compact_hash_audit,
            &mut experiment,
            &mut total_hits,
            None,
            cancel,
        ),
        QueryDemand::Legacy => collect_strict_term_ordinal_body::<true, true>(
            plan,
            prepared.request,
            prepared.readers,
            prepared.guards,
            prepared.live,
            prepared.expansion,
            prepared.stats,
            prepared.live_summary,
            prepared.map,
            prepared.ordinal_field,
            false,
            &limits,
            &mut meter,
            &mut budget,
            &mut scope,
            &mut heap,
            &mut ordinal_heap_audit,
            &mut compact_hash_audit,
            &mut experiment,
            &mut total_hits,
            prepared.certificate.as_ref(),
            cancel,
        ),
        other => panic!("unplanned private demand {other:?}"),
    };
    let run = HRun {
        result,
        work: meter.total_used(),
        scanned: meter.scanned_used(),
        total_hits,
        retained_global_bytes: budget.global_bytes(),
        heap_len: heap.len(),
        observations: perf07f_observation::snapshot(),
        ledger_receipts: execute::perf07f_ledger_witness::receipts(),
        heap_docs: heap.iter().map(|entry| entry.hit.doc_id).collect(),
        h_block_decisions: perf07h_observation::block_decisions(),
        h_rejected_blocks: perf07h_observation::rejected_blocks(),
        h_pruned_rows: perf07h_observation::pruned_rows(),
        h_preparations: perf07h_observation::ordinary_preparations(),
        h_proven_loser_attempts: perf07h_observation::proven_loser_attempts(),
        h_pruned_doc_ids: perf07h_observation::pruned_doc_ids(),
    };
    if precharge_global > 0 {
        // The observer above captures the real post-collection heap and fork ledger.
        // The harness owns both the heap charges and the independent incoming bytes.
        for entry in heap.drain() {
            budget
                .release_global_bytes(entry.charge)
                .expect("release retained candidate");
        }
        assert_eq!(
            budget.global_bytes(),
            precharge_global,
            "only incoming bytes remain"
        );
        budget
            .release_global_bytes(precharge_global)
            .expect("release incoming reservation");
        assert_eq!(
            (
                budget.segment_entries(),
                budget.segment_bytes(),
                budget.global_bytes()
            ),
            (0, 0, 0),
            "all owned reservations released"
        );
    }
    run
}

fn paid_ids(response: &UnifiedResponse) -> Vec<usize> {
    response
        .hits
        .iter()
        .map(|hit| {
            hit.key
                .as_str()
                .strip_prefix("doc-")
                .expect("doc key")
                .parse::<usize>()
                .expect("numeric id")
        })
        .collect()
}

fn oracle_projection(index: usize) -> Vec<(String, FieldValues)> {
    let document = h_document(index);
    ["p", "rank", "rank_rev"]
        .into_iter()
        .map(|field| (field.to_owned(), document.get(field)))
        .collect()
}

fn assert_page(
    response: &UnifiedResponse,
    snapshot: &crate::index::ReaderSnapshot,
    generation: Option<u64>,
    total: u64,
    expected: &[usize],
) {
    assert_eq!(response.total_hits, total, "exact live total");
    assert_eq!(response.generation, generation);
    assert_eq!(response.view_ordinal, 0);
    assert!(response.aggregation.is_none());
    assert_eq!(paid_ids(response), expected, "literal winner order");
    for (offset, hit) in response.hits.iter().enumerate() {
        assert_eq!(hit.fields, oracle_projection(expected[offset]));
    }
    assert_eq!(response.next_cursor.is_some(), !expected.is_empty());
    if let Some(token) = &response.next_cursor {
        assert_eq!(token.snapshot_binding(), snapshot.binding_id());
        assert_eq!(
            token.last_key(),
            &response.hits.last().expect("last hit").key
        );
        assert_eq!(token.last_score(), None);
    }
}

#[test]
fn perf07h_q01_pruning_and_complete_response_parity() {
    let snapshot = h512();
    let schema = h_schema();
    let first_eleven = [127usize, 256, 126, 257, 125, 258, 124, 259, 123, 260, 122];
    let reverse_eleven = [383usize, 382, 381, 380, 379, 378, 377, 376, 375, 374, 373];
    for k in [10usize, 100] {
        for (sort_field, direction, literal) in [
            ("rank", SortDirection::Asc, &first_eleven),
            ("rank_rev", SortDirection::Desc, &first_eleven),
        ] {
            for demand in [QueryDemand::NoScores, QueryDemand::Legacy] {
                let request = positive_request(sort_field, direction, demand, k);
                let generous = pf_limits(u64::MAX, u64::MAX, u64::MAX, u64::MAX);
                with_prepared_strict(&snapshot, &schema, &request, generous, |prepared| {
                    let on = collect_h(prepared, demand, generous, &NeverCancel);
                    let on_translations = perf07h_observation::endpoint_translations();
                    assert!(on.result.is_ok(), "{sort_field} {demand:?} K{k}");
                    let off = {
                        let _disabled = perf07h_observation::DisableGuard::arm();
                        collect_h(prepared, demand, generous, &NeverCancel)
                    };
                    assert!(off.result.is_ok());
                    assert_eq!(on.total_hits, 512);
                    assert_eq!((on.work, on.scanned), (2047, 1023));
                    assert_eq!(on.observations.physical_rows, 512);
                    assert_eq!(on.observations.decoder_next_calls, 513);
                    assert_eq!(on.observations.terminal_eofs, 1);
                    assert_eq!(on.h_block_decisions, 4);
                    assert_eq!(
                        on.observations.primary_preflight_bytes.iter().max(),
                        Some(&65536)
                    );
                    assert_eq!(on.ledger_receipts, off.ledger_receipts);
                    assert_eq!(
                        (on.work, on.scanned, on.total_hits),
                        (off.work, off.scanned, off.total_hits)
                    );
                    assert_eq!(on.h_pruned_rows, 128, "positive prunes");
                    assert_eq!(on.h_rejected_blocks, 1, "one strictly losing block");
                    assert_eq!(on.h_preparations, 512 - 128);
                    assert!(
                        on_translations > 0,
                        "the rejected block attempted an endpoint translation"
                    );
                    assert_eq!(off.h_pruned_rows, 0);
                    assert_eq!(off.h_block_decisions, 0);
                    assert_eq!(off.h_preparations, 512);
                    assert_eq!(
                        on.observations.shared_candidate_attempts, 512,
                        "every candidate still enters the shared handler"
                    );
                    assert_eq!(on.observations.shared_candidate_callbacks, 512);
                    assert_eq!(
                        on.observations.completed_matches,
                        off.observations.completed_matches
                    );
                    assert_eq!(on.retained_global_bytes, off.retained_global_bytes);
                    assert_eq!(on.heap_docs.len(), off.heap_docs.len());
                    let ids = on
                        .heap_docs
                        .iter()
                        .map(|id| *id as usize)
                        .collect::<std::collections::BTreeSet<_>>();
                    let expected = literal
                        .iter()
                        .copied()
                        .collect::<std::collections::BTreeSet<_>>();
                    let retained_expected: std::collections::BTreeSet<usize> = if k == 10 {
                        expected
                    } else {
                        (37..=127).chain(256..=265).collect()
                    };
                    assert_eq!(ids, retained_expected, "retained K+1 identities");
                    assert!(
                        on.h_pruned_doc_ids
                            .iter()
                            .all(|id| (128..=255).contains(id))
                    );
                    // H-off on the identical request remains an admitted F route.
                    assert_eq!(off.observations.topk_admissions, 1);
                });
            }
        }
    }
    // Plain descending rank is not a sort-aligned physical order: zero rejects.
    let request = positive_request("rank", SortDirection::Desc, QueryDemand::NoScores, 10);
    let generous = pf_limits(u64::MAX, u64::MAX, u64::MAX, u64::MAX);
    with_prepared_strict(&snapshot, &schema, &request, generous, |prepared| {
        let run = collect_h(prepared, QueryDemand::NoScores, generous, &NeverCancel);
        assert!(run.result.is_ok());
        assert_eq!(run.h_rejected_blocks, 0);
        assert_eq!(run.h_pruned_rows, 0);
        assert_eq!(
            run.heap_docs
                .iter()
                .map(|id| *id as usize)
                .collect::<std::collections::BTreeSet<_>>(),
            reverse_eleven.iter().copied().collect()
        );
    });
    review_cases::positive_pages(&snapshot, &schema);
}

fn snapshot_with_masks(
    parts: Vec<(Vec<u8>, u64)>,
    masks: Vec<Option<std::sync::Arc<Vec<bool>>>>,
    segment_limits: SegmentLimits,
) -> std::sync::Arc<crate::index::ReaderSnapshot> {
    use crate::index::{SegmentMeta, SegmentSnapshot};
    let segments = parts
        .into_iter()
        .enumerate()
        .map(|(index, (bytes, doc_count))| {
            let bytes = std::sync::Arc::new(bytes);
            let meta = SegmentMeta::new(
                format!("s-{index}"),
                format!("index/segments/s-{index}.seg"),
                quervant_objectstore::ContentDescriptor::of(&bytes),
                Vec::new(),
                Vec::new(),
                None,
            );
            SegmentSnapshot::new(meta, bytes, doc_count)
        })
        .collect();
    std::sync::Arc::new(
        crate::index::ReaderSnapshot::for_test_with_masks(
            segments,
            masks,
            segment_limits,
            1 << 28,
            1 << 28,
        )
        .expect("masked snapshot"),
    )
}

/// Literal state of the U257 sortable row at a chosen physical id.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RankShape {
    Missing,
    Null,
    MultiOne,
}

fn u257_shaped_document(
    index: usize,
    long_key: bool,
    shaped_at: Option<(usize, RankShape)>,
) -> crate::segment::SegmentDocument {
    let mut document = u257_segment_document(index, long_key);
    if let Some((target, shape)) = shaped_at {
        if index == target {
            let state = match shape {
                RankShape::Missing => FieldValues::Absent,
                RankShape::Null => FieldValues::ExplicitNull,
                RankShape::MultiOne => {
                    FieldValues::Multi(vec![FieldValue::Keyword("r000000".to_owned())])
                }
            };
            document.insert("rank", state).expect("shaped rank");
        }
    }
    document
}

fn u257_shaped(
    long_key: bool,
    shaped_at: Option<(usize, RankShape)>,
    live: Option<usize>,
) -> std::sync::Arc<crate::index::ReaderSnapshot> {
    let limits = segment_limits(128);
    let part = build_segment_bytes(
        limits,
        move |index| u257_shaped_document(index, long_key, shaped_at),
        257,
    );
    match live {
        None => snapshot_of_parts(vec![part], limits),
        Some(dead) => {
            let mut mask = vec![true; 257];
            mask[dead] = false;
            snapshot_with_masks(vec![part], vec![Some(std::sync::Arc::new(mask))], limits)
        }
    }
}

/// A no-common-text variant of the U257 row, used to keep a physical bound
/// ineligible while the row never becomes a candidate.
fn u257_nonmatching_at(
    target: usize,
    shape: RankShape,
) -> std::sync::Arc<crate::index::ReaderSnapshot> {
    let limits = segment_limits(128);
    let part = build_segment_bytes(
        limits,
        move |index| {
            let mut document = u257_shaped_document(index, false, Some((target, shape)));
            if index == target {
                let other = FieldValues::Single(FieldValue::Text("other".to_owned()));
                for field in ["d", "f", "p"] {
                    document.insert(field, other.clone()).expect("other");
                }
            }
            document
        },
        257,
    );
    snapshot_of_parts(vec![part], limits)
}

/// One custom document for the small two-segment fixtures.
fn custom_segment_document(
    key: &str,
    rank: FieldValues,
    field: &str,
) -> crate::segment::SegmentDocument {
    let mut document = crate::segment::SegmentDocument::new(DocumentKey::new(key).expect("key"));
    for name in ["d", "f", "p"] {
        document
            .insert(
                name,
                FieldValues::Single(FieldValue::Text(field.to_owned())),
            )
            .expect("text");
    }
    document.insert("rank", rank).expect("rank");
    document
}

fn custom_parts(entries: &[(String, FieldValues)], block_docs: u32, field: &str) -> (Vec<u8>, u64) {
    let limits = segment_limits(block_docs);
    let mut builder = crate::segment::SegmentBuilder::new(h_schema(), AnalyzerRegistry::builtin())
        .expect("builder")
        .with_limits(limits)
        .with_block_docs(block_docs);
    for (key, rank) in entries {
        builder
            .add_document(custom_segment_document(key, rank.clone(), field))
            .expect("add");
    }
    let built = builder.build().expect("build");
    (built.bytes, entries.len() as u64)
}

fn keyword(value: &str) -> FieldValues {
    FieldValues::Single(FieldValue::Keyword(value.to_owned()))
}

/// Q02: threshold, equality and state fallbacks.
#[test]
fn perf07h_q02_threshold_ties_and_state_fallbacks() {
    // Q02.1 — K/K+1 boundary on the positive H512 corpus.
    {
        let snapshot = h512();
        let schema = h_schema();
        let generous = pf_limits(u64::MAX, u64::MAX, u64::MAX, u64::MAX);
        for (k, prunes, rejects) in [(1usize, 128usize, 1usize), (127, 128, 1), (128, 0, 0)] {
            let request = positive_request("rank", SortDirection::Asc, QueryDemand::NoScores, k);
            with_prepared_strict(&snapshot, &schema, &request, generous, |prepared| {
                let run = collect_h(prepared, QueryDemand::NoScores, generous, &NeverCancel);
                assert!(run.result.is_ok(), "K{k}");
                assert_eq!(run.h_pruned_rows, prunes, "K{k} prunes");
                assert_eq!(run.h_rejected_blocks, rejects, "K{k} rejects");
            });
        }
        // M <= K+1 admits no bounded Top-K (and therefore no H) on the public route.
        let registry = AnalyzerRegistry::builtin();
        let searcher = UnifiedSearcher::new(&snapshot, &schema, &registry, SearchLimits::default());
        for k in [511usize, 512] {
            let request = positive_request("rank", SortDirection::Asc, QueryDemand::NoScores, k);
            perf07f_observation::reset();
            perf07h_observation::reset();
            let response = searcher
                .search(&request, &Budgets::new(), &NeverCancel)
                .expect("materialized route");
            assert_eq!(response.total_hits, 512, "K{k}");
            assert_eq!(
                perf07f_observation::snapshot().topk_admissions,
                0,
                "K{k} materialized"
            );
            assert_eq!(perf07h_observation::block_decisions(), 0);
        }
    }
    // Q02.2 — equal block endpoint and the ascending raw-key tie-break.
    {
        let limits = segment_limits(128);
        let mut a_entries = Vec::new();
        for index in 0..2 {
            a_entries.push((format!("zz-{index:05}"), keyword("r000005")));
        }
        let mut b_entries = Vec::new();
        for index in 0..129 {
            b_entries.push((format!("aa-{index:05}"), keyword("r000005")));
        }
        let a = custom_parts(&a_entries, 128, "common");
        let b = custom_parts(&b_entries, 128, "common");
        let snapshot = snapshot_of_parts(vec![a, b], limits);
        let schema = h_schema();
        let generous = pf_limits(u64::MAX, u64::MAX, u64::MAX, u64::MAX);
        for direction in [SortDirection::Asc, SortDirection::Desc] {
            let request = positive_request("rank", direction, QueryDemand::NoScores, 1);
            with_prepared_strict(&snapshot, &schema, &request, generous, |prepared| {
                let run = collect_h(prepared, QueryDemand::NoScores, generous, &NeverCancel);
                assert!(run.result.is_ok());
                assert_eq!(run.h_pruned_rows, 0, "equal endpoint must not prune");
                assert_eq!(run.observations.shared_candidate_attempts, 131);
            });
            let registry = AnalyzerRegistry::builtin();
            let searcher =
                UnifiedSearcher::new(&snapshot, &schema, &registry, SearchLimits::default());
            review_cases::assert_first_and_next(&searcher, &request, "aa-00000", "aa-00001", 131);
        }
    }
    // Q02.3 — literal MissingFirst/MissingLast orders; Null is distinct.
    {
        let snapshot = h512();
        let schema = h_schema();
        let first_eleven = [127usize, 256, 126, 257, 125, 258, 124, 259, 123, 260, 122];
        let reverse_eleven = [383usize, 382, 381, 380, 379, 378, 377, 376, 375, 374, 373];
        let missing_first = [384usize, 386, 388, 390, 392, 394, 396, 398, 400, 402];
        let registry = AnalyzerRegistry::builtin();
        let searcher = UnifiedSearcher::new(&snapshot, &schema, &registry, SearchLimits::default());
        for position in [MissingValuePosition::Last, MissingValuePosition::First] {
            for (field, direction) in [
                ("rank", SortDirection::Asc),
                ("rank", SortDirection::Desc),
                ("rank_rev", SortDirection::Asc),
                ("rank_rev", SortDirection::Desc),
            ] {
                let request =
                    keyword_request("p", field, direction, position, QueryDemand::NoScores, 10);
                let response = searcher
                    .search(&request, &Budgets::new(), &NeverCancel)
                    .expect("state rows");
                let expected: &[usize] = if position == MissingValuePosition::First {
                    &missing_first
                } else if (field == "rank") == (direction == SortDirection::Asc) {
                    &first_eleven[..10]
                } else {
                    &reverse_eleven[..10]
                };
                assert_eq!(
                    paid_ids(&response),
                    expected,
                    "{field} {direction:?} {position:?}"
                );
            }
        }
        // MissingFirst keeps the absent class before null, independent of direction.
        let absent = &missing_first[..10];
        assert!(absent.iter().all(|id| id % 2 == 0));
    }
    // Q02.4 — one ineligible row makes the whole physical block ordinary.
    {
        for shape in [RankShape::Missing, RankShape::Null, RankShape::MultiOne] {
            for variant in 0..3 {
                let snapshot = match variant {
                    0 => u257_shaped(false, Some((255, shape)), None),
                    1 => u257_nonmatching_at(255, shape),
                    _ => u257_shaped(false, Some((255, shape)), Some(255)),
                };
                let schema = h_schema();
                let request =
                    positive_request("rank", SortDirection::Asc, QueryDemand::NoScores, 10);
                let generous = pf_limits(u64::MAX, u64::MAX, u64::MAX, u64::MAX);
                with_prepared_strict(&snapshot, &schema, &request, generous, |prepared| {
                    let run = collect_h(prepared, QueryDemand::NoScores, generous, &NeverCancel);
                    assert!(run.result.is_ok(), "{shape:?} variant {variant}");
                    assert_eq!(run.h_rejected_blocks, 1, "{shape:?} block2 only");
                    assert_eq!(run.h_pruned_rows, 1, "{shape:?} block1 is ordinary");
                });
            }
        }
        // Unmodified control prunes both losing blocks.
        let snapshot = u257(false);
        let schema = h_schema();
        let request = positive_request("rank", SortDirection::Asc, QueryDemand::NoScores, 10);
        let generous = pf_limits(u64::MAX, u64::MAX, u64::MAX, u64::MAX);
        with_prepared_strict(&snapshot, &schema, &request, generous, |prepared| {
            let run = collect_h(prepared, QueryDemand::NoScores, generous, &NeverCancel);
            assert_eq!(run.h_rejected_blocks, 2);
            assert_eq!(run.h_pruned_rows, 129);
        });
    }
    // Q02.5 — Missing/Null/Value class ordering across two real segments.
    {
        for a_state in [FieldValues::Absent, FieldValues::ExplicitNull, keyword("m")] {
            let limits = segment_limits(128);
            let a_entries = vec![
                ("aa-00000".to_owned(), a_state.clone()),
                ("aa-00001".to_owned(), a_state.clone()),
            ];
            let mut b_entries = Vec::new();
            for index in 0..129 {
                b_entries.push((format!("bb-{index:05}"), keyword("z")));
            }
            let a = custom_parts(&a_entries, 128, "common");
            let b = custom_parts(&b_entries, 128, "common");
            let snapshot = snapshot_of_parts(vec![a, b], limits);
            let schema = h_schema();
            for position in [MissingValuePosition::Last, MissingValuePosition::First] {
                for direction in [SortDirection::Asc, SortDirection::Desc] {
                    let request =
                        keyword_request("p", "rank", direction, position, QueryDemand::NoScores, 1);
                    let a_is_best = match &a_state {
                        FieldValues::Single(_) => direction == SortDirection::Asc,
                        _ => position == MissingValuePosition::First,
                    };
                    let generous = pf_limits(u64::MAX, u64::MAX, u64::MAX, u64::MAX);
                    with_prepared_strict(&snapshot, &schema, &request, generous, |prepared| {
                        let run =
                            collect_h(prepared, QueryDemand::NoScores, generous, &NeverCancel);
                        assert!(run.result.is_ok());
                        assert_eq!(run.h_pruned_rows, if a_is_best { 129 } else { 0 });
                    });
                    let registry = AnalyzerRegistry::builtin();
                    let searcher = UnifiedSearcher::new(
                        &snapshot,
                        &schema,
                        &registry,
                        SearchLimits::default(),
                    );
                    let (first, next) = if a_is_best {
                        ("aa-00000", "aa-00001")
                    } else {
                        ("bb-00000", "bb-00001")
                    };
                    review_cases::assert_first_and_next(&searcher, &request, first, next, 131);
                }
            }
        }
    }
    review_cases::losing_decode_errors();
}

#[test]
fn perf07h_q03_sparse_geometry_and_masks() {
    let sparse_eleven = [256usize, 126, 258, 124, 260, 122, 262, 120, 264, 118, 116];
    let sparse_ten = &sparse_eleven[..10];
    // Positive sparse corpus.
    {
        let snapshot = sparse512();
        let schema = h_schema();
        let generous = pf_limits(u64::MAX, u64::MAX, u64::MAX, u64::MAX);
        for demand in [QueryDemand::NoScores, QueryDemand::Legacy] {
            let request = positive_request("rank", SortDirection::Asc, demand, 10);
            with_prepared_strict(&snapshot, &schema, &request, generous, |prepared| {
                let on = collect_h(prepared, demand, generous, &NeverCancel);
                assert!(on.result.is_ok());
                assert_eq!(on.total_hits, 256);
                assert_eq!(on.scanned, 511, "decoded frequency sum");
                assert_eq!(on.work, 1279, "private execution work");
                assert_eq!(on.h_preparations, 192);
                assert_eq!(on.h_pruned_rows, 64);
                assert_eq!(on.h_rejected_blocks, 1);
                assert_eq!(on.h_block_decisions, 4);
                assert!(
                    on.h_pruned_doc_ids
                        .iter()
                        .all(|id| id % 2 == 0 && (128..=254).contains(id))
                );
                // The first F posting block spans physical documents 0..254.
                assert_eq!(on.observations.blocks.first(), Some(&(128, 128)));
                // First F block crosses two H blocks: one decision per block.
                assert!(on.h_block_decisions >= 2);
                let off = {
                    let _disabled = perf07h_observation::DisableGuard::arm();
                    collect_h(prepared, demand, generous, &NeverCancel)
                };
                assert_eq!(off.h_preparations, 256);
                assert_eq!(off.h_pruned_rows, 0);
                assert_eq!(
                    (off.work, off.scanned, off.total_hits),
                    (on.work, on.scanned, on.total_hits)
                );
                assert_eq!(off.heap_docs.len(), on.heap_docs.len());
            });
            let registry = AnalyzerRegistry::builtin();
            let searcher =
                UnifiedSearcher::new(&snapshot, &schema, &registry, SearchLimits::default());
            let response = searcher
                .search(&request, &Budgets::new(), &NeverCancel)
                .expect("sparse public");
            assert_page(&response, &snapshot, None, 256, sparse_ten);
            review_cases::public_parity(&searcher, &request, &response);
            let materialized = {
                let _control = execute::perf07f_observation::ForceMaterializedGuard::arm();
                searcher
                    .search(&request, &Budgets::new(), &NeverCancel)
                    .expect("sparse materialized")
            };
            assert_eq!(response, materialized);
        }
    }
    // Q03.1 / Q03.2 — committed masks.
    for (dead, total, work, prunes) in [
        (
            (128..=254).step_by(2).collect::<Vec<_>>(),
            192u64,
            1215u64,
            0usize,
        ),
        (vec![128usize, 130], 254, 1277, 62),
    ] {
        let snapshot = review_cases::committed_mask(true, &dead);
        let schema = h_schema();
        let request = positive_request("rank", SortDirection::Asc, QueryDemand::NoScores, 10);
        let generous = pf_limits(u64::MAX, u64::MAX, u64::MAX, u64::MAX);
        with_prepared_strict(&snapshot, &schema, &request, generous, |prepared| {
            let run = collect_h(prepared, QueryDemand::NoScores, generous, &NeverCancel);
            assert!(run.result.is_ok());
            assert_eq!(run.total_hits, total);
            assert_eq!(run.scanned, 511, "all physical frequencies still decode");
            assert_eq!(run.work, work);
            assert_eq!(run.h_pruned_rows, prunes);
            assert_eq!(run.h_preparations, total as usize - prunes);
            review_cases::mask_accounting(prepared, &run, 256, total);
        });
        let registry = AnalyzerRegistry::builtin();
        let searcher = UnifiedSearcher::new(&snapshot, &schema, &registry, SearchLimits::default());
        let response = searcher
            .search(&request, &Budgets::new(), &NeverCancel)
            .expect("masked sparse");
        assert_page(
            &response,
            &snapshot,
            snapshot.generation(),
            total,
            sparse_ten,
        );
        review_cases::public_parity(&searcher, &request, &response);
    }
    // Q03.3 — H512 masked best-valued id: bounds are not tightened.
    {
        let snapshot = review_cases::committed_mask(false, &[256]);
        let schema = h_schema();
        let request = positive_request("rank", SortDirection::Asc, QueryDemand::NoScores, 10);
        let generous = pf_limits(u64::MAX, u64::MAX, u64::MAX, u64::MAX);
        with_prepared_strict(&snapshot, &schema, &request, generous, |prepared| {
            let run = collect_h(prepared, QueryDemand::NoScores, generous, &NeverCancel);
            assert!(run.result.is_ok());
            assert_eq!(run.total_hits, 511);
            assert_eq!(run.work, 2046);
            assert_eq!(run.h_pruned_rows, 128);
            assert_eq!(run.h_preparations, 383);
            review_cases::mask_accounting(prepared, &run, 512, 511);
        });
        let registry = AnalyzerRegistry::builtin();
        let searcher = UnifiedSearcher::new(&snapshot, &schema, &registry, SearchLimits::default());
        let response = searcher
            .search(&request, &Budgets::new(), &NeverCancel)
            .expect("masked H512");
        review_cases::public_parity(&searcher, &request, &response);
        assert_page(
            &response,
            &snapshot,
            snapshot.generation(),
            511,
            &[127usize, 126, 257, 125, 258, 124, 259, 123, 260, 122],
        );
    }
    // Q03.4 — a dead/nonmatching ineligible row keeps a would-be-losing block ordinary.
    {
        for shape in [RankShape::Missing, RankShape::Null, RankShape::MultiOne] {
            let limits = segment_limits(128);
            let part = build_segment_bytes(
                limits,
                move |index| {
                    let mut document = sparse_segment_document(index);
                    if index == 129 {
                        let state = match shape {
                            RankShape::Missing => FieldValues::Absent,
                            RankShape::Null => FieldValues::ExplicitNull,
                            RankShape::MultiOne => {
                                FieldValues::Multi(vec![FieldValue::Keyword("r000000".to_owned())])
                            }
                        };
                        document.insert("rank", state).expect("shape");
                    }
                    document
                },
                512,
            );
            let snapshot = snapshot_of_parts(vec![part], limits);
            let schema = h_schema();
            let request = positive_request("rank", SortDirection::Asc, QueryDemand::NoScores, 10);
            let generous = pf_limits(u64::MAX, u64::MAX, u64::MAX, u64::MAX);
            with_prepared_strict(&snapshot, &schema, &request, generous, |prepared| {
                let run = collect_h(prepared, QueryDemand::NoScores, generous, &NeverCancel);
                assert!(run.result.is_ok(), "{shape:?}");
                assert_eq!(
                    run.h_pruned_rows, 0,
                    "{shape:?}: losing block is ineligible"
                );
                assert_eq!(run.total_hits, 256);
            });
            let registry = AnalyzerRegistry::builtin();
            let searcher =
                UnifiedSearcher::new(&snapshot, &schema, &registry, SearchLimits::default());
            let unmatched = searcher
                .search(&request, &Budgets::new(), &NeverCancel)
                .expect("unmatched state");
            assert_page(&unmatched, &snapshot, None, 256, sparse_ten);
            review_cases::public_parity(&searcher, &request, &unmatched);

            let masked = review_cases::committed_shaped_mask(true, &[128], Some((128, shape)));
            with_prepared_strict(&masked, &schema, &request, generous, |prepared| {
                let run = collect_h(prepared, QueryDemand::NoScores, generous, &NeverCancel);
                assert!(run.result.is_ok());
                assert_eq!((run.h_pruned_rows, run.h_preparations), (0, 255));
                assert_eq!(run.total_hits, 255);
            });
            let searcher =
                UnifiedSearcher::new(&masked, &schema, &registry, SearchLimits::default());
            let page = searcher
                .search(&request, &Budgets::new(), &NeverCancel)
                .expect("dead state");
            assert_page(&page, &masked, masked.generation(), 255, sparse_ten);
            review_cases::public_parity(&searcher, &request, &page);
        }
    }
    // Q03.5 — persisted block sizes 31 and 1024.
    {
        let snapshot = sparse512_with(31);
        let schema = h_schema();
        let request = positive_request("rank", SortDirection::Asc, QueryDemand::NoScores, 10);
        let generous = pf_limits(u64::MAX, u64::MAX, u64::MAX, u64::MAX);
        with_prepared_strict(&snapshot, &schema, &request, generous, |prepared| {
            let run = collect_h(prepared, QueryDemand::NoScores, generous, &NeverCancel);
            assert!(run.result.is_ok());
            assert_eq!(run.h_block_decisions, 17);
            assert_eq!(run.h_rejected_blocks, 6);
            assert_eq!(run.h_pruned_rows, 92);
            assert_eq!(run.h_preparations, 164);
            let rejected: Vec<_> = (0u64..512)
                .step_by(2)
                .filter(|id| [5, 6, 7, 9, 10, 11].contains(&(id / 31)))
                .collect();
            assert_eq!(run.h_pruned_doc_ids, rejected);
        });
        let registry = AnalyzerRegistry::builtin();
        let searcher = UnifiedSearcher::new(&snapshot, &schema, &registry, SearchLimits::default());
        let response = searcher
            .search(&request, &Budgets::new(), &NeverCancel)
            .expect("size31");
        assert_page(&response, &snapshot, None, 256, sparse_ten);
        review_cases::public_parity(&searcher, &request, &response);
        let snapshot = sparse512_with(1024);
        with_prepared_strict(&snapshot, &schema, &request, generous, |prepared| {
            let run = collect_h(prepared, QueryDemand::NoScores, generous, &NeverCancel);
            assert!(run.result.is_ok());
            assert_eq!(run.h_block_decisions, 1);
            assert_eq!(run.h_rejected_blocks, 0);
            assert_eq!(run.h_pruned_rows, 0);
            assert_eq!(run.h_preparations, 256);
        });
        let searcher = UnifiedSearcher::new(&snapshot, &schema, &registry, SearchLimits::default());
        let response = searcher
            .search(&request, &Budgets::new(), &NeverCancel)
            .expect("size1024");
        assert_page(&response, &snapshot, None, 256, sparse_ten);
        review_cases::public_parity(&searcher, &request, &response);
    }
}

fn custom_text_parts(
    entries: &[(String, FieldValues, &'static str)],
    block_docs: u32,
) -> (Vec<u8>, u64) {
    let limits = segment_limits(block_docs);
    let mut builder = crate::segment::SegmentBuilder::new(h_schema(), AnalyzerRegistry::builtin())
        .expect("builder")
        .with_limits(limits)
        .with_block_docs(block_docs);
    for (key, rank, text) in entries {
        let mut document =
            crate::segment::SegmentDocument::new(DocumentKey::new(key).expect("key"));
        for name in ["d", "f", "p"] {
            document
                .insert(
                    name,
                    FieldValues::Single(FieldValue::Text((*text).to_owned())),
                )
                .expect("text");
        }
        document.insert("rank", rank.clone()).expect("rank");
        builder.add_document(document).expect("add");
    }
    let built = builder.build().expect("build");
    (built.bytes, entries.len() as u64)
}

fn assert_h_release(run: &HRun, entries: u64, bytes: u64, label: &str) {
    use execute::perf07f_ledger_witness::Snapshot;
    assert_eq!(run.ledger_receipts.len(), 1, "{label}: one primary Drop");
    assert_eq!(
        run.ledger_receipts[0],
        (
            Snapshot {
                segment_entries: entries,
                segment_bytes: bytes,
                outstanding_entries: entries,
                outstanding_bytes: bytes,
                global_bytes: 0
            },
            Snapshot::default(),
        ),
        "{label}: exact balances before and after Drop"
    );
}

fn assert_two_segment_release(run: &HRun, incoming_global: u64, label: &str) {
    assert_eq!(run.ledger_receipts.len(), 2, "{label}: two primary Drops");
    assert_eq!(
        run.ledger_receipts[0].0.global_bytes, 0,
        "{label}: A incoming"
    );
    assert_eq!(
        run.ledger_receipts[1].0.global_bytes, incoming_global,
        "{label}: B preserves incoming global"
    );
    for (index, (before, after)) in run.ledger_receipts.iter().enumerate() {
        let expected_global = if index == 0 { 0 } else { incoming_global };
        assert_eq!(
            (
                before.global_bytes,
                after.segment_entries,
                after.segment_bytes,
                after.outstanding_entries,
                after.outstanding_bytes,
                after.global_bytes
            ),
            (
                expected_global,
                0,
                0,
                0,
                0,
                if index == 0 { 0 } else { incoming_global }
            ),
            "{label}: receipt {index} before/after Drop"
        );
    }
}

fn duplicate_error(run: &HRun) -> String {
    match &run.result {
        Err(SearchError::CorruptIndex { detail }) => detail.clone(),
        other => panic!("expected duplicate CorruptIndex, got {other:?}"),
    }
}

/// Q04: duplicate obligation and rank-space identity.
#[test]
fn perf07h_q04_duplicate_and_rank_space_preservation() {
    // Q04.1 — a losing range still runs the exact duplicate policy.
    {
        let limits = segment_limits(128);
        let a_entries = vec![
            ("aa-dup00".to_owned(), keyword("r000000")),
            ("ab-keep0".to_owned(), keyword("r000001")),
        ];
        let mut b_entries = vec![("aa-dup00".to_owned(), keyword("r001000"))];
        for index in 1..129 {
            b_entries.push((
                format!("zz-{index:05}"),
                keyword(&format!("r{:06}", 1000 + index)),
            ));
        }
        let a = custom_parts(&a_entries, 128, "common");
        let b = custom_parts(&b_entries, 128, "common");
        let snapshot = snapshot_of_parts(vec![a, b], limits);
        let schema = h_schema();
        let request = positive_request("rank", SortDirection::Asc, QueryDemand::NoScores, 1);
        let generous = pf_limits(u64::MAX, u64::MAX, u64::MAX, u64::MAX);
        with_prepared_strict(&snapshot, &schema, &request, generous, |prepared| {
            let run = collect_h(prepared, QueryDemand::NoScores, generous, &NeverCancel);
            assert_eq!(
                duplicate_error(&run),
                "duplicate live document key across segments"
            );
            assert_eq!(run.h_proven_loser_attempts, 1);
            assert_eq!(run.h_pruned_rows, 0, "no successful prune before the error");
            assert_eq!((run.work, run.scanned), (393, 131));
            assert_eq!(run.observations.physical_rows, 131);
            assert_eq!(run.observations.decoder_next_calls, 133);
            assert_eq!(run.observations.terminal_eofs, 2);
            assert_eq!(run.observations.primary_barriers, 2);
            assert_eq!(run.observations.completed_segments, 1);
            assert_eq!(
                (
                    run.observations.shared_candidate_attempts,
                    run.observations.shared_candidate_callbacks
                ),
                (3, 2)
            );
            assert_eq!(
                (
                    run.observations.provisional_attempts,
                    run.observations.provisional_callbacks
                ),
                (1, 0)
            );
            assert_eq!(run.observations.tail_callbacks, 2, "A's tail only");
            assert_eq!(run.total_hits, 3);
            assert_eq!((run.heap_len, run.retained_global_bytes), (2, 230));
            assert_eq!(
                run.observations.primary_preflight_bytes.iter().max(),
                Some(&16742)
            );
            assert_two_segment_release(&run, 230, "duplicate release");
            review_cases::duplicate_controls(prepared, generous, &run);
            // ExactSet refuses compact admission; H never decides and the
            // ordinary duplicate behavior is preserved.
            let exact = collect_h_with(
                prepared,
                QueryDemand::NoScores,
                generous,
                &NeverCancel,
                Some((d3c::Kind::ExactSet, d3c::Profile::P0)),
                0,
            );
            assert_eq!(
                duplicate_error(&exact),
                "duplicate live document key across segments"
            );
            assert_eq!(exact.h_block_decisions, 0);
            assert_eq!(exact.observations.topk_admissions, 0);
        });
    }
    // Q04.2 — Prefilter K100, 101 retained A entries then the same exact error.
    {
        let limits = segment_limits(128);
        let mut a_entries = Vec::new();
        for index in 0..101 {
            a_entries.push((format!("aa-{index:05}"), keyword(&format!("r{index:06}"))));
        }
        let mut b_entries = vec![("aa-00000".to_owned(), keyword("r001000"))];
        for index in 1..129 {
            b_entries.push((
                format!("zz-{index:05}"),
                keyword(&format!("r{:06}", 1000 + index)),
            ));
        }
        let a = custom_parts(&a_entries, 128, "common");
        let b = custom_parts(&b_entries, 128, "common");
        let snapshot = snapshot_of_parts(vec![a, b], limits);
        let schema = h_schema();
        let request = positive_request("rank", SortDirection::Asc, QueryDemand::NoScores, 100);
        let generous = pf_limits(u64::MAX, u64::MAX, u64::MAX, u64::MAX);
        with_prepared_strict(&snapshot, &schema, &request, generous, |prepared| {
            let run = collect_h(prepared, QueryDemand::NoScores, generous, &NeverCancel);
            assert_eq!(
                duplicate_error(&run),
                "duplicate live document key across segments"
            );
            assert_eq!(run.h_proven_loser_attempts, 1);
            assert_eq!(run.h_pruned_rows, 0);
            assert_eq!(run.total_hits, 102);
            assert_eq!((run.heap_len, run.retained_global_bytes), (101, 11615));
            assert_two_segment_release(&run, 11615, "prefilter duplicate release");
            review_cases::duplicate_controls(prepared, generous, &run);
        });
    }
    // Q04.3 — a forced fingerprint collision still compares the exact bytes.
    {
        let limits = segment_limits(128);
        let mut a_entries = Vec::new();
        for index in 0..101 {
            a_entries.push((format!("aa-{index:05}"), keyword(&format!("r{index:06}"))));
        }
        let mut b_entries = Vec::new();
        for index in 0..129 {
            b_entries.push((
                format!("zz-{index:05}"),
                keyword(&format!("r{:06}", 1000 + index)),
            ));
        }
        let a = custom_parts(&a_entries, 128, "common");
        let b = custom_parts(&b_entries, 128, "common");
        let snapshot = snapshot_of_parts(vec![a, b], limits);
        let schema = h_schema();
        let colliding = crate::segment::reader::runtime_doc_key_hash("aa-00000");
        let _scope = crate::segment::reader::b3_forced_hash::Scope::arm(&[("zz-00000", colliding)]);
        for k in [1usize, 100] {
            let request = positive_request("rank", SortDirection::Asc, QueryDemand::NoScores, k);
            let generous = pf_limits(u64::MAX, u64::MAX, u64::MAX, u64::MAX);
            with_prepared_strict(&snapshot, &schema, &request, generous, |prepared| {
                let run = collect_h(prepared, QueryDemand::NoScores, generous, &NeverCancel);
                assert!(run.result.is_ok(), "collision is not a duplicate at K{k}");
                assert_eq!(run.h_pruned_rows, 129);
                assert_eq!(run.total_hits, 230);
            });
            let registry = AnalyzerRegistry::builtin();
            let searcher =
                UnifiedSearcher::new(&snapshot, &schema, &registry, SearchLimits::default());
            let response = searcher
                .search(&request, &Budgets::new(), &NeverCancel)
                .expect("collision response");
            assert_eq!(response.total_hits, 230);
            assert_eq!(response.hits.len(), k);
            for (id, hit) in response.hits.iter().enumerate() {
                assert_eq!(hit.key.as_str(), format!("aa-{id:05}"));
                assert_eq!(hit.score, None);
                assert_eq!(
                    hit.fields,
                    vec![
                        ("p".to_owned(), common_text(1)),
                        ("rank".to_owned(), keyword(&format!("r{id:06}"))),
                        ("rank_rev".to_owned(), FieldValues::Absent),
                    ]
                );
            }
            review_cases::public_parity(&searcher, &request, &response);
            let mut next = request.clone();
            next.after = response.next_cursor;
            assert!(next.after.is_some());
            let next_page = searcher
                .search(&next, &Budgets::new(), &NeverCancel)
                .expect("collision lookahead");
            assert_eq!(next_page.hits[0].key.as_str(), format!("aa-{k:05}"));
        }
    }
    // Controls restored: a new healthy owner admits compact identity again.
    {
        let clean = h512();
        let schema = h_schema();
        let request = positive_request("rank", SortDirection::Asc, QueryDemand::NoScores, 10);
        let generous = pf_limits(u64::MAX, u64::MAX, u64::MAX, u64::MAX);
        with_prepared_strict(&clean, &schema, &request, generous, |prepared| {
            let run = collect_h(prepared, QueryDemand::NoScores, generous, &NeverCancel);
            assert!(run.result.is_ok());
            assert_eq!(run.h_pruned_rows, 128);
        });
    }
    // Q04.4 — a segment-local ordinal 0 must be translated to shared rank 3.
    {
        let limits = segment_limits(128);
        let a_entries = vec![
            ("a-000000".to_owned(), keyword("a"), "other"),
            ("a-000001".to_owned(), keyword("m"), "common"),
            ("a-000002".to_owned(), keyword("n"), "common"),
        ];
        let a = custom_text_parts(&a_entries, 128);
        let mut b_entries = Vec::new();
        for index in 0..129 {
            b_entries.push((format!("b-{index:06}"), keyword("z"), "common"));
        }
        let b = custom_text_parts(&b_entries, 128);
        let snapshot = snapshot_of_parts(vec![a, b], limits);
        let schema = h_schema();
        let generous = pf_limits(u64::MAX, u64::MAX, u64::MAX, u64::MAX);
        for direction in [SortDirection::Asc, SortDirection::Desc] {
            let request = positive_request("rank", direction, QueryDemand::NoScores, 1);
            with_prepared_strict(&snapshot, &schema, &request, generous, |prepared| {
                let run = collect_h(prepared, QueryDemand::NoScores, generous, &NeverCancel);
                assert!(run.result.is_ok());
                if direction == SortDirection::Asc {
                    assert_eq!(run.h_pruned_rows, 129);
                    assert_eq!(run.h_preparations, 2);
                } else {
                    assert_eq!(run.h_pruned_rows, 0);
                    assert_eq!(run.h_preparations, 131);
                }
            });
            let registry = AnalyzerRegistry::builtin();
            let searcher =
                UnifiedSearcher::new(&snapshot, &schema, &registry, SearchLimits::default());
            let (first, next) = if direction == SortDirection::Asc {
                ("a-000001", "a-000002")
            } else {
                ("b-000000", "b-000001")
            };
            review_cases::assert_first_and_next(&searcher, &request, first, next, 131);
        }
    }
}

fn expect_resource_limit(result: &SearchResult<()>, limit: u64, requested: u64, label: &str) {
    match result {
        Err(SearchError::ResourceLimit {
            limit: actual_limit,
            requested: actual_requested,
        }) => assert_eq!(
            (*actual_limit, *actual_requested),
            (limit, requested),
            "{label}"
        ),
        other => panic!("{label}: expected ResourceLimit({limit},{requested}), got {other:?}"),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ResourceRoute {
    Bounded,
    PruningDisabled,
    Materialized,
}

impl ResourceRoute {
    const ALL: [Self; 3] = [Self::Bounded, Self::PruningDisabled, Self::Materialized];

    fn run<T>(self, body: impl FnOnce() -> T) -> T {
        let _disable = (self == Self::PruningDisabled).then(perf07h_observation::DisableGuard::arm);
        let _materialize = (self == Self::Materialized)
            .then(execute::perf07f_observation::ForceMaterializedGuard::arm);
        body()
    }
}

fn assert_resource_ledger(run: &HRun, entries: u64, bytes: u64, global: u64) {
    use execute::perf07f_ledger_witness::Snapshot;
    let after = Snapshot {
        global_bytes: global,
        ..Snapshot::default()
    };
    let before = Snapshot {
        segment_entries: entries,
        segment_bytes: bytes,
        outstanding_entries: entries,
        outstanding_bytes: bytes,
        global_bytes: global,
    };
    assert_eq!(run.ledger_receipts, vec![(before, after)]);
}

fn assert_u257_public(
    response: &UnifiedResponse,
    snapshot: &crate::index::ReaderSnapshot,
    demand: QueryDemand,
    k: usize,
) {
    let prefix = if k == 100 {
        "x".repeat(1016)
    } else {
        String::new()
    };
    let key = |id: usize| format!("{prefix}doc-{id:04}");
    let score = (demand == QueryDemand::Legacy)
        .then(|| crate::search::perf07f_support::bm25_oracle(1, 1, 257, 257, 257).to_bits());
    assert_eq!(
        (
            response.total_hits,
            response.generation,
            response.view_ordinal
        ),
        (257, None, 0)
    );
    assert!(response.aggregation.is_none());
    assert_eq!(response.hits.len(), k);
    for (offset, hit) in response.hits.iter().enumerate() {
        assert_eq!(hit.key.as_str(), key(127 - offset));
        assert_eq!(hit.score.map(f64::to_bits), score);
        assert_eq!(
            hit.fields,
            vec![
                (
                    "p".to_owned(),
                    FieldValues::Single(FieldValue::Text("common".to_owned()))
                ),
                (
                    "rank".to_owned(),
                    FieldValues::Single(FieldValue::Keyword(format!("r{offset:06}")))
                ),
                ("rank_rev".to_owned(), FieldValues::Absent),
            ]
        );
    }
    let cursor = response
        .next_cursor
        .as_ref()
        .expect("one retained lookahead");
    assert_eq!(cursor.snapshot_binding(), snapshot.binding_id());
    assert_eq!(cursor.last_key().as_str(), key(128 - k));
    assert_eq!(
        cursor.last_sort_values(),
        &[SortValue::Value(FieldValue::Keyword(format!(
            "r{:06}",
            k - 1
        )))]
    );
    assert_eq!(cursor.last_score(), None);
}

fn assert_u257_private(run: &HRun, k: usize, global: u64) {
    assert!(
        run.result.is_ok(),
        "healthy U257 collection: {:?}",
        run.result
    );
    assert_eq!((run.work, run.scanned, run.total_hits), (771, 257, 257));
    let (heap, bytes) = if k == 100 { (101, 114231) } else { (11, 1265) };
    assert_eq!(
        (run.heap_len, run.retained_global_bytes),
        (heap, global + bytes)
    );
    let mut ids = run.heap_docs.clone();
    ids.sort_unstable();
    assert_eq!(ids, ((127 - k as u64)..=127).collect::<Vec<_>>());
    assert_resource_ledger(run, 0, 0, global);
    let o = &run.observations;
    assert_eq!(
        o.primary_preflight_bytes.iter().copied().max(),
        Some(global + 32896)
    );
    assert_eq!((o.topk_admissions, o.materialized_leaf_entries), (1, 0));
    assert_eq!(
        (o.shared_candidate_attempts, o.shared_candidate_callbacks),
        (257, 257)
    );
    assert_eq!(
        (
            o.physical_rows,
            o.decoder_next_calls,
            o.terminal_eofs,
            o.primary_barriers
        ),
        (257, 258, 1, 1)
    );
    assert_eq!(
        (
            o.provisional_attempts,
            o.provisional_callbacks,
            o.tail_callbacks
        ),
        (256, 256, 1)
    );
    assert_eq!((o.completed_segments, o.candidate_faults), (1, 0));
    assert_eq!((run.h_preparations, run.h_pruned_rows), (128, 129));
    assert_eq!((run.h_block_decisions, run.h_rejected_blocks), (3, 2));
}

// Each failure leaves its scopes before calling this closure. The private arm reuses
// the same immutable prepared inputs. The public entry point uses that same snapshot.
fn with_u257_recovery(
    snapshot: &crate::index::ReaderSnapshot,
    schema: &Schema,
    request: &UnifiedRequest,
    body: impl FnOnce(&PreparedStrict<'_>, &dyn Fn(u64)),
) {
    let max_bytes = if request.top_k.limit == 100 {
        1_000_000
    } else {
        u64::MAX
    };
    let generous = pf_limits(u64::MAX, max_bytes, u64::MAX, u64::MAX);
    let registry = AnalyzerRegistry::builtin();
    let searcher = UnifiedSearcher::new(snapshot, schema, &registry, generous);
    with_prepared_strict(snapshot, schema, request, generous, |prepared| {
        let public = || {
            searcher
                .search(request, &Budgets::new(), &NeverCancel)
                .expect("public U257")
        };
        perf07f_observation::reset();
        perf07h_observation::reset();
        let reference = ResourceRoute::Materialized.run(public);
        let materialized = perf07f_observation::snapshot();
        assert_eq!(
            (
                materialized.topk_admissions,
                materialized.materialized_leaf_entries
            ),
            (0, 1)
        );
        assert_eq!(
            (
                materialized.shared_candidate_attempts,
                materialized.shared_candidate_callbacks
            ),
            (257, 257)
        );
        assert_eq!(perf07h_observation::pruned_rows(), 0);
        assert_u257_public(&reference, snapshot, request.demand, request.top_k.limit);
        let recover = |global| {
            let run = collect_h_with(
                prepared,
                request.demand,
                generous,
                &NeverCancel,
                None,
                global,
            );
            assert_u257_private(&run, request.top_k.limit, global);
            perf07f_observation::reset();
            perf07h_observation::reset();
            let response = public();
            let bounded = perf07f_observation::snapshot();
            assert_eq!(
                (bounded.topk_admissions, bounded.materialized_leaf_entries),
                (1, 0)
            );
            assert_eq!(
                (
                    bounded.candidate_faults,
                    bounded.tail_callbacks,
                    bounded.completed_segments
                ),
                (0, 1, 1)
            );
            assert_eq!(perf07h_observation::pruned_rows(), 129);
            assert_u257_public(&response, snapshot, request.demand, request.top_k.limit);
            assert_eq!(response, reference, "whole response including fingerprint");
        };
        body(prepared, &recover);
    });
}

#[derive(Clone, Copy)]
struct PrimaryRefusal {
    id: &'static str,
    limits: SearchLimits,
    error: (u64, u64),
    meter: (u64, u64),
    before: (u64, u64),
    next_eof: (u64, u64),
}

impl PrimaryRefusal {
    fn check(self, run: &HRun, route: ResourceRoute, global: u64) {
        expect_resource_limit(&run.result, self.error.0, self.error.1, self.id);
        assert_eq!((run.work, run.scanned), self.meter, "{} {route:?}", self.id);
        assert_resource_ledger(run, self.before.0, self.before.1, global);
        let o = &run.observations;
        assert_eq!((o.tail_callbacks, o.completed_segments), (0, 0));
        if route == ResourceRoute::Materialized {
            assert_eq!((o.topk_admissions, o.materialized_leaf_entries), (0, 1));
            assert_eq!(
                (
                    o.shared_candidate_attempts,
                    o.shared_candidate_callbacks,
                    o.candidate_faults
                ),
                (0, 0, 0)
            );
        } else {
            assert_eq!((o.topk_admissions, o.materialized_leaf_entries), (1, 0));
            assert_eq!(o.physical_rows, 257);
            assert_eq!((o.decoder_next_calls, o.terminal_eofs), self.next_eof);
        }
    }
}

/// Q05: exact limits, saved-failure precedence and complete same-owner recovery.
#[test]
fn perf07h_q05_resource_precedence_and_recovery() {
    let short = u257(false);
    let long = u257(true);
    let schema = h_schema();
    let max = u64::MAX;
    let primary = [
        (
            "L01",
            pf_limits(256, max, max, max),
            (256, 257),
            (514, 257),
            (256, 4096),
            (257, 0),
        ),
        (
            "L02",
            pf_limits(513, max, max, max),
            (513, 514),
            (771, 257),
            (257, 4112),
            (258, 1),
        ),
        (
            "L03",
            pf_limits(770, max, max, max),
            (770, 771),
            (771, 257),
            (514, 16448),
            (258, 1),
        ),
        (
            "L04",
            pf_limits(max, 4111, max, max),
            (4111, 4112),
            (514, 257),
            (256, 4096),
            (257, 0),
        ),
        (
            "L05",
            pf_limits(max, 16447, max, max),
            (16447, 16448),
            (771, 257),
            (257, 4112),
            (258, 1),
        ),
        (
            "L06",
            pf_limits(max, 32895, max, max),
            (32895, 32896),
            (771, 257),
            (514, 16448),
            (258, 1),
        ),
        (
            "L07",
            pf_limits(max, max, 256, max),
            (256, 257),
            (512, 256),
            (256, 4096),
            (257, 0),
        ),
        (
            "L08",
            pf_limits(max, max, max, 770),
            (770, 771),
            (514, 257),
            (257, 4112),
            (258, 1),
        ),
    ]
    .map(
        |(id, limits, error, meter, before, next_eof)| PrimaryRefusal {
            id,
            limits,
            error,
            meter,
            before,
            next_eof,
        },
    );
    for demand in [QueryDemand::NoScores, QueryDemand::Legacy] {
        let request = positive_request("rank", SortDirection::Asc, demand, 10);
        with_u257_recovery(&short, &schema, &request, |prepared, recover| {
            for row in primary {
                for route in ResourceRoute::ALL {
                    for paired in [false, true] {
                        let run = route.run(|| {
                            let _fault = paired.then(|| {
                                execute::perf07f_observation::CandidateFaultGuard::arm(128)
                            });
                            collect_h(prepared, demand, row.limits, &NeverCancel)
                        });
                        row.check(&run, route, 0);
                        if paired && route != ResourceRoute::Materialized {
                            let o = &run.observations;
                            assert_eq!(
                                (
                                    o.shared_candidate_attempts,
                                    o.shared_candidate_callbacks,
                                    o.candidate_faults
                                ),
                                (129, 128, 1)
                            );
                            assert_eq!(
                                (o.provisional_attempts, o.provisional_callbacks),
                                (129, 128)
                            );
                            assert!(o.candidate_error_saved);
                        }
                        recover(0);
                    }
                }
            }
            // With no later primary refusal, the exact saved error must surface.
            for route in ResourceRoute::ALL {
                let run = route.run(|| {
                    let _fault = execute::perf07f_observation::CandidateFaultGuard::arm(128);
                    collect_h(
                        prepared,
                        demand,
                        pf_limits(max, max, max, max),
                        &NeverCancel,
                    )
                });
                assert_candidate_fault(&run);
                assert_eq!((run.work, run.scanned), (771, 257));
                assert_eq!(
                    (
                        run.observations.shared_candidate_attempts,
                        run.observations.shared_candidate_callbacks,
                        run.observations.candidate_faults
                    ),
                    (129, 128, 1)
                );
                assert_resource_ledger(&run, 0, 0, 0);
                recover(0);
            }
            for (base, cap) in [(3, 4411), (4, 16747), (5, 33195)] {
                let row = PrimaryRefusal {
                    id: "L09",
                    limits: pf_limits(max, cap, max, max),
                    error: (cap, cap + 1),
                    ..primary[base]
                };
                for route in ResourceRoute::ALL {
                    let run = route.run(|| {
                        collect_h_with(prepared, demand, row.limits, &NeverCancel, None, 300)
                    });
                    row.check(&run, route, 300);
                    recover(300);
                }
            }
            for (limits, global) in [
                (pf_limits(771, max, max, max), 0),
                (pf_limits(max, 32896, max, max), 0),
                (pf_limits(max, max, 257, max), 0),
                (pf_limits(max, max, max, 771), 0),
                (pf_limits(max, 33196, max, max), 300),
            ] {
                for route in ResourceRoute::ALL {
                    let run = route.run(|| {
                        collect_h_with(prepared, demand, limits, &NeverCancel, None, global)
                    });
                    assert!(run.result.is_ok(), "{route:?}: {:?}", run.result);
                    assert_eq!((run.work, run.scanned, run.total_hits), (771, 257, 257));
                    assert_resource_ledger(&run, 0, 0, global);
                    if route == ResourceRoute::Bounded {
                        assert_u257_private(&run, 10, global);
                    }
                }
            }
        });
        let request = positive_request("rank", SortDirection::Asc, demand, 100);
        with_u257_recovery(&long, &schema, &request, |prepared, recover| {
            for (cap, scanned, earlier) in [
                (32896, max, None),
                (32896, 256, Some(primary[6])),
                (32895, max, Some(primary[5])),
            ] {
                for route in ResourceRoute::ALL {
                    let run = route.run(|| {
                        collect_h(
                            prepared,
                            demand,
                            pf_limits(max, cap, scanned, max),
                            &NeverCancel,
                        )
                    });
                    let o = &run.observations;
                    if let Some(primary) = earlier {
                        primary.check(&run, route, 0);
                    } else {
                        expect_resource_limit(&run.result, 32896, 33930, "L11");
                        assert_eq!((run.work, run.scanned), (771, 257));
                        assert_resource_ledger(&run, 0, 0, 0);
                        assert_eq!((o.tail_callbacks, o.completed_segments), (0, 0));
                    }
                    if earlier.is_none() || route != ResourceRoute::Materialized {
                        assert_eq!(
                            (o.shared_candidate_attempts, o.shared_candidate_callbacks),
                            (30, 29)
                        );
                        assert_eq!(o.candidate_preflight_bytes.last(), Some(&33930));
                        assert_eq!((run.heap_len, run.retained_global_bytes), (29, 32799));
                        assert_eq!(run.h_pruned_rows, 0);
                    }
                    recover(0);
                }
            }
        });
    }
}

fn traced_arm(
    prepared: &PreparedStrict<'_>,
    demand: QueryDemand,
    limits: SearchLimits,
    target: u64,
) -> (HRun, Vec<(u64, execute::perf07f_phase::Phase)>) {
    let trace = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    let cancel = PhaseTrace {
        polls: std::cell::Cell::new(0),
        target,
        trace: std::rc::Rc::clone(&trace),
    };
    let run = collect_h(prepared, demand, limits, &cancel);
    (run, phase_of(&trace))
}

fn assert_candidate_fault(run: &HRun) {
    assert!(
        matches!(&run.result, Err(SearchError::CorruptIndex { detail })
        if detail == execute::perf07f_observation::INJECTED_CANDIDATE_DETAIL)
    );
}

fn assert_phase_completion(run: &HRun, reached_binder: bool) {
    let o = &run.observations;
    let binders = o
        .segment_events
        .iter()
        .filter(|event| **event == (257, perf07f_observation::SegmentEvent::BinderRan))
        .count();
    assert_eq!(binders, usize::from(reached_binder));
    assert_eq!((o.tail_callbacks, o.completed_segments), (0, 0));
    if reached_binder {
        assert_eq!(
            (
                o.physical_rows,
                o.decoder_next_calls,
                o.terminal_eofs,
                o.primary_barriers
            ),
            (257, 258, 1, 1)
        );
        assert_eq!((run.work, run.scanned), (771, 257));
        assert_h_release(run, 0, 0, "complete primary");
    } else {
        assert_eq!(
            (
                o.physical_rows,
                o.decoder_next_calls,
                o.terminal_eofs,
                o.primary_barriers
            ),
            (256, 257, 0, 0)
        );
        assert_eq!((run.work, run.scanned), (512, 256));
        assert_h_release(run, 256, 4096, "before Decoder257");
    }
}

// This is a schedule derived from the fixture, independent of the observed phase,
// decoded-row counters, ledger or healthy trace. Each charged row costs two work
// units. The 256-unit meter polls between the scan charge and leaf reservation.
fn assert_u257_cancel_point(run: &HRun, target: u64, phase: execute::perf07f_phase::Phase) {
    use execute::perf07f_phase::Phase;
    if target == 1 {
        assert_eq!(phase, Phase::Other);
        assert!(
            run.ledger_receipts.is_empty(),
            "geo setup precedes the primary ledger"
        );
        assert_eq!(
            (run.work, run.scanned, run.observations.topk_admissions),
            (0, 0, 0)
        );
        return;
    }
    let (expected_phase, entries, work, scanned) = match target {
        2 => (Phase::Other, 0, 0, 0),
        3..=130 => {
            let rows = target - 3;
            (Phase::Decoder(rows + 1), rows, 2 * rows, rows)
        }
        131 => (Phase::Other, 127, 256, 128),
        132..=259 => {
            let rows = target - 4;
            (Phase::Decoder(rows + 1), rows, 2 * rows, rows)
        }
        260 => (Phase::Other, 255, 512, 256),
        261 => (Phase::Decoder(257), 256, 512, 256),
        262 => (Phase::Decoder(258), 257, 514, 257),
        // The verified 257-row live slice is one examination chunk (three polls).
        263..=265 => (Phase::Other, 257, 514, 257),
        // N is charged before the next meter poll, then the M membership loop runs.
        266..=524 => (Phase::Other, 257, 771, 257),
        // Target 527 is never reached. Its last observed poll is binder poll 526.
        525..=527 => (Phase::ReadyBinder, 0, 771, 257),
        _ => panic!("unplanned U257 target {target}"),
    };
    assert_eq!(phase, expected_phase, "target {target}");
    assert_eq!((run.work, run.scanned), (work, scanned), "target {target}");
    assert_h_release(run, entries, entries * 16, "C04");
}

/// Q06: precise cancellation, binder and held-tail ordering.
#[test]
fn perf07h_q06_cancellation_binder_and_tail() {
    let snapshot = u257(false);
    let schema = h_schema();
    let generous = pf_limits(u64::MAX, u64::MAX, u64::MAX, u64::MAX);
    for demand in [QueryDemand::NoScores, QueryDemand::Legacy] {
        let request = positive_request("rank", SortDirection::Asc, demand, 10);
        with_u257_recovery(&snapshot, &schema, &request, |prepared, recover| {
            let (healthy, baseline) = traced_arm(prepared, demand, generous, u64::MAX);
            assert_u257_private(&healthy, 10, 0);
            let (healthy_off, off_trace) = ResourceRoute::PruningDisabled
                .run(|| traced_arm(prepared, demand, generous, u64::MAX));
            assert!(healthy_off.result.is_ok());
            assert_eq!(off_trace, baseline);
            assert_eq!(baseline.len(), 526);
            let ordinals = |phase| {
                baseline
                    .iter()
                    .filter_map(|&(n, p)| (p == phase).then_some(n))
                    .collect::<Vec<_>>()
            };
            use execute::perf07f_phase::Phase;
            assert_eq!(ordinals(Phase::Decoder(257)), [261]);
            assert_eq!(ordinals(Phase::ReadyBinder), [525, 526]);

            let arm = |route: ResourceRoute, doc, target| {
                route.run(|| {
                    let _fault = execute::perf07f_observation::CandidateFaultGuard::arm(doc);
                    traced_arm(prepared, demand, generous, target)
                })
            };
            // C01–C03 and C05–C06 run on both bounded controls. Each recovery
            // executes after the injection and route guards have both dropped.
            for (doc, target) in [
                (128, u64::MAX),
                (128, 261),
                (128, 525),
                (128, 526),
                (256, u64::MAX),
                (256, 525),
                (256, 526),
            ] {
                for route in [ResourceRoute::Bounded, ResourceRoute::PruningDisabled] {
                    let (run, trace) = arm(route, doc, target);
                    let reached_binder = target != 261;
                    assert_phase_completion(&run, reached_binder);
                    let o = &run.observations;
                    let length = target.min(526) as usize;
                    assert_eq!(trace, baseline[..length]);
                    if target == u64::MAX {
                        assert_candidate_fault(&run);
                    } else {
                        assert!(matches!(run.result, Err(SearchError::Cancelled)));
                    }
                    let (attempts, callbacks, faults, provisional_attempts, provisional_callbacks) =
                        if doc == 128 {
                            (129, 128, 1, 129, 128)
                        } else if target == u64::MAX {
                            (257, 256, 1, 256, 256)
                        } else {
                            (256, 256, 0, 256, 256)
                        };
                    assert_eq!(
                        (
                            o.shared_candidate_attempts,
                            o.shared_candidate_callbacks,
                            o.candidate_faults
                        ),
                        (attempts, callbacks, faults)
                    );
                    assert_eq!(
                        (o.provisional_attempts, o.provisional_callbacks),
                        (provisional_attempts, provisional_callbacks)
                    );
                    assert_eq!(run.total_hits, attempts);
                    assert_eq!(o.candidate_error_saved, doc == 128);
                    if doc == 256 && route == ResourceRoute::Bounded {
                        assert_eq!((run.h_preparations, run.h_pruned_rows), (128, 128));
                    }
                    recover(0);
                }
            }

            // C04. Keep the complete receipt from each independent arm. Check
            // it immediately, recover on the very same owners, then compare.
            for target in 1..=527 {
                let measured = |route| {
                    let (run, trace) = arm(route, 128, target);
                    let length = target.min(526) as usize;
                    assert_eq!(trace, baseline[..length], "target {target}");
                    if target <= 526 {
                        assert!(matches!(run.result, Err(SearchError::Cancelled)));
                    } else {
                        assert_candidate_fault(&run);
                    }
                    let o = &run.observations;
                    assert_eq!((o.tail_callbacks, o.completed_segments), (0, 0));
                    assert_u257_cancel_point(&run, target, trace.last().expect("observed poll").1);
                    recover(0);
                    (run, trace)
                };
                let (on, on_trace) = measured(ResourceRoute::Bounded);
                let (off, off_trace) = measured(ResourceRoute::PruningDisabled);
                assert_eq!(on_trace, off_trace, "target {target}");
                assert_eq!(
                    (on.work, on.scanned),
                    (off.work, off.scanned),
                    "target {target}"
                );
                assert_eq!(
                    on.ledger_receipts, off.ledger_receipts,
                    "target {target}: all real Drop receipts"
                );
            }

            // C07. Keep the parent's original guard armed throughout the worker
            // visit and inner unwind, observing restoration at each scope edge.
            let outside = perf07h_observation::h_disabled();
            assert!(!outside);
            let outer_unwind = std::panic::catch_unwind(|| {
                let _outer = perf07h_observation::DisableGuard::arm();
                assert!(perf07h_observation::h_disabled());
                let worker = std::thread::spawn(|| {
                    assert!(!perf07h_observation::h_disabled());
                    {
                        let _worker_guard = perf07h_observation::DisableGuard::arm();
                        assert!(perf07h_observation::h_disabled());
                    }
                    assert!(!perf07h_observation::h_disabled());
                });
                worker.join().expect("worker control scope");
                assert!(perf07h_observation::h_disabled());
                let unwind = std::panic::catch_unwind(|| {
                    let _inner = perf07h_observation::DisableGuard::arm();
                    assert!(perf07h_observation::h_disabled());
                    panic!("unwind through inner H guard");
                });
                assert!(unwind.is_err());
                assert!(
                    perf07h_observation::h_disabled(),
                    "inner unwind restores the armed parent"
                );
                panic!("unwind through outer H guard");
            });
            assert!(outer_unwind.is_err());
            assert_eq!(perf07h_observation::h_disabled(), outside);
            recover(0);
        });
    }
}

fn snapshot_of_parts_with_cap(
    parts: Vec<(Vec<u8>, u64)>,
    segment_limits: SegmentLimits,
    cap: u64,
) -> std::sync::Arc<crate::index::ReaderSnapshot> {
    use crate::index::{SegmentMeta, SegmentSnapshot};
    let segments = parts
        .into_iter()
        .enumerate()
        .map(|(index, (bytes, doc_count))| {
            let bytes = std::sync::Arc::new(bytes);
            let meta = SegmentMeta::new(
                format!("s-{index}"),
                format!("index/segments/s-{index}.seg"),
                quervant_objectstore::ContentDescriptor::of(&bytes),
                Vec::new(),
                Vec::new(),
                None,
            );
            SegmentSnapshot::new(meta, bytes, doc_count)
        })
        .collect();
    std::sync::Arc::new(crate::index::ReaderSnapshot::for_test(
        segments,
        segment_limits,
        1 << 28,
        cap,
    ))
}

/// Q07: dispatch, optional-proof refusals and siblings.
#[test]
fn perf07h_q07_dispatch_refusals_and_siblings() {
    let snapshot = h512();
    let schema = h_schema();
    let registry = AnalyzerRegistry::builtin();
    let request = positive_request("rank", SortDirection::Asc, QueryDemand::NoScores, 10);
    // D01 — cold owner falls back; the warmed owner reaches H.
    {
        let owner = snapshot.open_segment_reader(0).expect("cold owner");
        let reader = owner.reader();
        let fid = reader.schema().field_id("p").expect("p");
        assert!(reader.ready_key_identity().is_none());
        assert!(
            reader
                .prepared_doc_freq_for_streaming(fid, COMMON)
                .is_none()
        );
        perf07f_observation::reset();
        perf07h_observation::reset();
        let searcher = UnifiedSearcher::new(&snapshot, &schema, &registry, SearchLimits::default());
        let cold = searcher
            .search(&request, &Budgets::new(), &NeverCancel)
            .expect("cold fallback");
        assert_eq!(perf07f_observation::snapshot().topk_admissions, 0);
        assert_eq!(perf07h_observation::block_decisions(), 0);
        let generous = pf_limits(u64::MAX, u64::MAX, u64::MAX, u64::MAX);
        with_prepared_strict(&snapshot, &schema, &request, generous, |_prepared| {});
        perf07f_observation::reset();
        perf07h_observation::reset();
        let warm = searcher
            .search(&request, &Budgets::new(), &NeverCancel)
            .expect("warm H");
        assert_eq!(perf07f_observation::snapshot().topk_admissions, 1);
        assert_eq!(perf07h_observation::pruned_rows(), 128);
        assert_eq!(cold, warm);
    }
    // D02 — base owner without H stays on F with identical responses.
    {
        let limits = segment_limits(128);
        let part = build_segment_bytes(limits, h_segment_document, 512);
        let allowance =
            crate::segment::reader::candidate_allowance_for_test(&part.0, limits).expect("A");
        let base_only = snapshot_of_parts_with_cap(vec![part.clone()], limits, allowance);
        let generous = pf_limits(u64::MAX, u64::MAX, u64::MAX, u64::MAX);
        let reference = {
            with_prepared_strict(&snapshot, &schema, &request, generous, |prepared| {
                collect_h(prepared, QueryDemand::NoScores, generous, &NeverCancel)
            })
        };
        with_prepared_strict(&base_only, &schema, &request, generous, |prepared| {
            let run = collect_h(prepared, QueryDemand::NoScores, generous, &NeverCancel);
            assert!(run.result.is_ok());
            assert_eq!(run.h_block_decisions, 0);
            assert_eq!(run.h_pruned_rows, 0);
            assert_eq!(run.h_preparations, 512);
            assert_eq!((run.work, run.scanned), (reference.work, reference.scanned));
            assert_eq!(run.total_hits, reference.total_hits);
        });
        review_cases::base_only_page(&base_only, &schema, &request);
        // Both one-shot faults decline only H.
        for fault in [
            crate::segment::column::perf07h_controls::BoundsFault::Allocate,
            crate::segment::column::perf07h_controls::BoundsFault::Retain,
        ] {
            let fresh = snapshot_of_parts(vec![part.clone()], limits);
            let _fault = crate::segment::column::perf07h_controls::BoundsFaultGuard::arm(fault);
            let searcher =
                UnifiedSearcher::new(&fresh, &schema, &registry, SearchLimits::default());
            let _ = searcher
                .search(&request, &Budgets::new(), &NeverCancel)
                .expect("fault response");
            assert!(!crate::segment::column::perf07h_controls::is_armed(fault));
            review_cases::base_only_page(&fresh, &schema, &request);
        }
    }
    review_cases::proof_refusals();
    // D04 — each family counts physical postings without seeking.
    for field in ["d", "f", "p"] {
        let before = crate::segment::postings::perf07g_observation::counts();
        perf07f_observation::reset();
        perf07h_observation::reset();
        let count = UnifiedRequest::count_only(Query::Term {
            field: field.to_owned(),
            value: FieldValue::Text(COMMON.to_owned()),
        });
        let searcher = UnifiedSearcher::new(&snapshot, &schema, &registry, SearchLimits::default());
        let response = searcher
            .search(&count, &Budgets::new(), &NeverCancel)
            .expect("count");
        assert_eq!(response.total_hits, 512);
        assert!(
            response.hits.is_empty()
                && response.next_cursor.is_none()
                && response.aggregation.is_none()
        );
        assert_eq!(perf07h_observation::block_decisions(), 0);
        assert_eq!(perf07f_observation::snapshot().count_admissions, 1);
        let after = crate::segment::postings::perf07g_observation::counts();
        assert_eq!(before.committed_jumps, after.committed_jumps);
        assert_eq!(before.seek_directory_probes, after.seek_directory_probes);
    }
    review_cases::legacy_interleaved();
    // D05 — non-positional d/f Top-K stays on the materialized route.
    for field in ["d", "f"] {
        perf07f_observation::reset();
        perf07h_observation::reset();
        let sibling = keyword_request(
            field,
            "rank",
            SortDirection::Asc,
            MissingValuePosition::Last,
            QueryDemand::NoScores,
            10,
        );
        let searcher = UnifiedSearcher::new(&snapshot, &schema, &registry, SearchLimits::default());
        let response = searcher
            .search(&sibling, &Budgets::new(), &NeverCancel)
            .expect("non-positional");
        assert_eq!(response.total_hits, 512);
        assert_eq!(perf07f_observation::snapshot().topk_admissions, 0);
        assert_eq!(perf07h_observation::block_decisions(), 0);
        assert_page(
            &response,
            &snapshot,
            None,
            512,
            &[127, 256, 126, 257, 125, 258, 124, 259, 123, 260],
        );
        review_cases::public_parity(&searcher, &sibling, &response);
    }
    {
        let searcher = UnifiedSearcher::new(&snapshot, &schema, &registry, SearchLimits::default());
        let docs = keyword_request(
            "d",
            "rank",
            SortDirection::Asc,
            MissingValuePosition::Last,
            QueryDemand::Legacy,
            10,
        );
        perf07h_observation::reset();
        assert!(
            matches!(searcher.search(&docs, &Budgets::new(), &NeverCancel),
            Err(SearchError::Query(QueryError::InvalidQuery(InvalidQueryReason::UnsupportedPostingsDetail {
                field, required: PostingsDetail::DocsAndFreqs, available: PostingsDetail::Docs
            }))) if field == "d")
        );
        assert_eq!(perf07h_observation::block_decisions(), 0);
    }
    {
        let searcher = UnifiedSearcher::new(&snapshot, &schema, &registry, SearchLimits::default())
            .with_topk_duplicate_config(TopKDuplicateConfig::new(
                std::num::NonZeroUsize::new(1).expect("nonzero"),
                TopKDuplicateStrategy::ExactSet,
            ));
        perf07h_observation::reset();
        perf07f_observation::reset();
        let page = searcher
            .search(&request, &Budgets::new(), &NeverCancel)
            .expect("ExactSet refusal");
        assert_eq!(page.total_hits, 512);
        assert_eq!(perf07h_observation::block_decisions(), 0);
        assert_eq!(perf07f_observation::snapshot().topk_admissions, 0);
        review_cases::public_parity(&searcher, &request, &page);
    }
    // D06 — forced eager score and forced materialized F both keep H off.
    {
        perf07h_observation::reset();
        c3_observation::reset();
        let _eager = c3_observation::ForceEager::apply();
        let legacy = positive_request("rank", SortDirection::Asc, QueryDemand::Legacy, 10);
        let searcher = UnifiedSearcher::new(&snapshot, &schema, &registry, SearchLimits::default());
        let _ = searcher
            .search(&legacy, &Budgets::new(), &NeverCancel)
            .expect("eager");
        assert_eq!(c3_observation::eager_strict_routes(), 1);
        assert_eq!(perf07h_observation::block_decisions(), 0);
    }
    {
        perf07f_observation::reset();
        perf07h_observation::reset();
        let _materialized = execute::perf07f_observation::ForceMaterializedGuard::arm();
        let searcher = UnifiedSearcher::new(&snapshot, &schema, &registry, SearchLimits::default());
        let _ = searcher
            .search(&request, &Budgets::new(), &NeverCancel)
            .expect("materialized");
        assert_eq!(perf07f_observation::snapshot().materialized_leaf_entries, 1);
        assert_eq!(perf07h_observation::block_decisions(), 0);
    }
    // D07 — cursor continuation and stale-token rejection.
    {
        let searcher = UnifiedSearcher::new(&snapshot, &schema, &registry, SearchLimits::default());
        let first = searcher
            .search(&request, &Budgets::new(), &NeverCancel)
            .expect("first page");
        let mut second_request = request.clone();
        second_request.after = Some(first.next_cursor.clone().expect("token"));
        perf07h_observation::reset();
        let second = searcher
            .search(&second_request, &Budgets::new(), &NeverCancel)
            .expect("second page");
        assert_eq!(perf07h_observation::block_decisions(), 0);
        assert_eq!(
            paid_ids(&second),
            vec![122usize, 261, 121, 262, 120, 263, 119, 264, 118, 265]
        );
        let empty = {
            use crate::storage::{Directory, MemoryDirectory};
            let directory: std::sync::Arc<dyn Directory> =
                std::sync::Arc::new(MemoryDirectory::new());
            let limits = h_limits();
            let index = Index::create_with_limits(
                directory,
                schema.clone(),
                registry.clone(),
                limits.clone(),
            )
            .expect("empty create");
            index.snapshot()
        };
        let mut stale = request.clone();
        stale.after = first.next_cursor.clone();
        let searcher = UnifiedSearcher::new(&empty, &schema, &registry, SearchLimits::default());
        match searcher.search(&stale, &Budgets::new(), &NeverCancel) {
            Err(SearchError::Query(QueryError::InvalidQuery(reason))) => {
                assert!(matches!(reason, InvalidQueryReason::CursorPitMismatch))
            }
            other => panic!("expected CursorPitMismatch, got {other:?}"),
        }
    }
    // D08 — sibling query/sort shapes never enter the strict route.
    {
        let searcher = UnifiedSearcher::new(&snapshot, &schema, &registry, SearchLimits::default());
        let term = Query::Term {
            field: "p".to_owned(),
            value: FieldValue::Text(COMMON.to_owned()),
        };
        let mut requests = Vec::new();
        requests.push(UnifiedRequest {
            demand: QueryDemand::Legacy,
            sort: Sort::new(vec![SortField::new("rank", SortDirection::Asc)]),
            ..UnifiedRequest::new(Query::And(vec![term.clone()]), TopK { limit: 10 })
        });
        requests.push(UnifiedRequest {
            demand: QueryDemand::NoScores,
            sort: Sort::new(vec![SortField::new("rank", SortDirection::Asc)]),
            ..UnifiedRequest::new(
                Query::And(vec![
                    term.clone(),
                    Query::Term {
                        field: "f".to_owned(),
                        value: FieldValue::Text(COMMON.to_owned()),
                    },
                ]),
                TopK { limit: 10 },
            )
        });
        requests.push(UnifiedRequest {
            demand: QueryDemand::NoScores,
            sort: Sort::new(vec![SortField::new("rank", SortDirection::Asc)]),
            ..UnifiedRequest::new(
                Query::Phrase {
                    field: "p".to_owned(),
                    terms: vec![COMMON.to_owned(), COMMON.to_owned()],
                },
                TopK { limit: 10 },
            )
        });
        requests.push(UnifiedRequest {
            demand: QueryDemand::Legacy,
            sort: Sort::new(Vec::new()),
            ..UnifiedRequest::new(term.clone(), TopK { limit: 10 })
        });
        requests.push(UnifiedRequest {
            demand: QueryDemand::NoScores,
            sort: Sort::new(vec![
                SortField::new("rank", SortDirection::Asc),
                SortField::new("rank_rev", SortDirection::Asc),
            ]),
            ..UnifiedRequest::new(term, TopK { limit: 10 })
        });
        for (idx, sibling) in requests.into_iter().enumerate() {
            perf07h_observation::reset();
            let response = searcher
                .search(&sibling, &Budgets::new(), &NeverCancel)
                .expect("sibling request");
            assert_eq!(perf07h_observation::block_decisions(), 0);
            assert_eq!(response.total_hits, if idx == 2 { 341 } else { 512 });
            assert_eq!(response.hits.len(), 10);
            review_cases::public_parity(&searcher, &sibling, &response);
        }
    }
    // D09 — empty and singleton indexes.
    {
        let schema_one = h_schema();
        let one_snapshot = {
            let limits = segment_limits(128);
            let part = build_segment_bytes(limits, h_segment_document, 1);
            snapshot_of_parts(vec![part], limits)
        };
        let searcher = UnifiedSearcher::new(
            &one_snapshot,
            &schema_one,
            &registry,
            SearchLimits::default(),
        );
        perf07h_observation::reset();
        let response = searcher
            .search(&request, &Budgets::new(), &NeverCancel)
            .expect("singleton");
        assert_eq!(response.total_hits, 1);
        assert_eq!(paid_ids(&response), [0]);
        assert!(response.next_cursor.is_none());
        assert_eq!(perf07h_observation::block_decisions(), 0);
        let count = UnifiedRequest::count_only(Query::Term {
            field: "p".to_owned(),
            value: FieldValue::Text(COMMON.to_owned()),
        });
        let empty = {
            use crate::storage::{Directory, MemoryDirectory};
            let directory: std::sync::Arc<dyn Directory> =
                std::sync::Arc::new(MemoryDirectory::new());
            let index =
                Index::create_with_limits(directory, schema.clone(), registry.clone(), h_limits())
                    .expect("empty");
            index.snapshot()
        };
        let searcher = UnifiedSearcher::new(&empty, &schema, &registry, SearchLimits::default());
        let response = searcher
            .search(&count, &Budgets::new(), &NeverCancel)
            .expect("empty count");
        assert_eq!(response.total_hits, 0);
        assert!(response.hits.is_empty());
    }
    review_cases::demand_and_batch(&snapshot, &schema);
}

fn other20_document() -> Document {
    let mut document = h_document(20);
    let other = FieldValues::Single(FieldValue::Text("other".to_owned()));
    for field in ["d", "f", "p"] {
        document.insert(field, other.clone()).expect("other");
    }
    document
}

fn document_512() -> Document {
    let mut document = Document::new(DocumentKey::new("doc-0512").expect("key"));
    let common = FieldValues::Single(FieldValue::Text("common common common".to_owned()));
    for field in ["d", "f", "p"] {
        document.insert(field, common.clone()).expect("common");
    }
    document.insert("rank", keyword("r0000")).expect("rank");
    document
        .insert("rank_rev", keyword("r4095"))
        .expect("rank_rev");
    document
}

fn bundle_requests() -> Vec<UnifiedRequest> {
    let mut requests = Vec::new();
    let legacy = positive_request("rank", SortDirection::Asc, QueryDemand::Legacy, 10);
    requests.push(legacy.clone());
    requests.push(legacy.clone());
    let noscores = positive_request("rank", SortDirection::Asc, QueryDemand::NoScores, 10);
    requests.push(noscores.clone());
    requests.push(positive_request(
        "rank_rev",
        SortDirection::Desc,
        QueryDemand::Legacy,
        10,
    ));
    requests.push(positive_request(
        "rank_rev",
        SortDirection::Desc,
        QueryDemand::NoScores,
        10,
    ));
    requests.push(keyword_request(
        "p",
        "rank",
        SortDirection::Asc,
        MissingValuePosition::First,
        QueryDemand::NoScores,
        10,
    ));
    requests.push(keyword_request(
        "p",
        "rank_rev",
        SortDirection::Desc,
        MissingValuePosition::First,
        QueryDemand::NoScores,
        10,
    ));
    requests.push(UnifiedRequest::count_only(Query::Term {
        field: "p".to_owned(),
        value: FieldValue::Text(COMMON.to_owned()),
    }));
    requests.push(UnifiedRequest {
        demand: QueryDemand::NoScores,
        sort: Sort::new(vec![SortField::new("rank", SortDirection::Asc)]),
        projection: Projection::Fields(vec![
            "p".to_owned(),
            "rank".to_owned(),
            "rank_rev".to_owned(),
        ]),
        ..UnifiedRequest::new(
            Query::And(vec![Query::Term {
                field: "p".to_owned(),
                value: FieldValue::Text(COMMON.to_owned()),
            }]),
            TopK { limit: 10 },
        )
    });
    // V10 — the same request identity as V03, continued from V03's token.
    requests.push(noscores.clone());
    requests
}

fn run_bundle(
    snapshot: &crate::index::ReaderSnapshot,
    schema: &Schema,
    token_source: &mut Option<UnifiedCursor>,
) -> Vec<UnifiedResponse> {
    let registry = AnalyzerRegistry::builtin();
    let searcher = UnifiedSearcher::new(snapshot, schema, &registry, SearchLimits::default());
    let mut requests = bundle_requests();
    let mut responses = Vec::new();
    for (index, request) in requests.iter_mut().enumerate() {
        if index == 9 {
            request.after = Some(token_source.clone().expect("V03 token"));
        }
        let response = searcher
            .search(request, &Budgets::new(), &NeverCancel)
            .expect("bundle request");
        if index == 2 {
            *token_source = response.next_cursor.clone();
        }
        responses.push(response);
    }
    responses
}

fn bundle_page_ids(responses: &[UnifiedResponse]) -> Vec<Vec<usize>> {
    responses
        .iter()
        .map(|response| {
            if response.hits.is_empty() {
                Vec::new()
            } else {
                paid_ids(response)
            }
        })
        .collect()
}

// Compare each captured page to the corpus before using it as a differential oracle.
fn verify_lifecycle_pages(
    snapshot: &ReaderSnapshot,
    responses: &[UnifiedResponse],
    generation: u64,
) {
    let original = generation == 1;
    let (n, df, length) = if original {
        (512_u64, 512, 1023)
    } else {
        (506, 505, 1009)
    };
    let positive = if original {
        [127, 256, 126, 257, 125, 258, 124, 259, 123, 260]
    } else {
        [512, 126, 257, 125, 258, 124, 259, 123, 260, 122]
    };
    let second = if original {
        [122, 261, 121, 262, 120, 263, 119, 264, 118, 265]
    } else {
        [261, 121, 262, 120, 263, 119, 264, 118, 265, 117]
    };
    let missing = [384, 386, 388, 390, 392, 394, 396, 398, 400, 402];
    assert_eq!(responses.len(), 10);
    for (slot, page) in responses.iter().enumerate() {
        assert_eq!(
            (page.total_hits, page.generation, page.view_ordinal),
            (df, Some(generation), 0)
        );
        assert!(page.aggregation.is_none());
        if slot == 7 {
            assert!(page.hits.is_empty() && page.next_cursor.is_none());
            continue;
        }
        let ids = match slot {
            5 | 6 => &missing,
            9 => &second,
            _ => &positive,
        };
        assert_eq!(paid_ids(page), ids.to_vec());
        for (hit, &id) in page.hits.iter().zip(ids) {
            let fields = if id == 512 {
                vec![
                    ("p".to_owned(), common_text(3)),
                    ("rank".to_owned(), keyword("r0000")),
                    ("rank_rev".to_owned(), keyword("r4095")),
                ]
            } else {
                oracle_projection(id)
            };
            assert_eq!(hit.fields, fields);
            let scored = matches!(slot, 0 | 1 | 3);
            let expected = scored.then(|| {
                let tf = if id == 512 { 3.0 } else { (1 + id % 3) as f64 };
                let idf = (1.0 + (n as f64 - df as f64 + 0.5) / (df as f64 + 0.5)).ln();
                let avg = length as f64 / n as f64;
                ((idf * (tf * (1.2 + 1.0)) / (tf + 1.2 * (1.0 - 0.75 + 0.75 * tf / avg))) + 0.0)
                    .to_bits()
            });
            assert_eq!(hit.score.map(f64::to_bits), expected);
        }
        let token = page.next_cursor.as_ref().expect("page cursor");
        let last = *ids.last().expect("nonempty");
        let sort = if matches!(slot, 5 | 6) {
            SortValue::Missing
        } else {
            let rank = h_rank_value(last).expect("numeric final row");
            let value = if matches!(slot, 3 | 4) {
                reverse_rank_value(rank)
            } else {
                format!("r{rank:04}")
            };
            SortValue::Value(FieldValue::Keyword(value))
        };
        assert_eq!(token.snapshot_binding(), snapshot.binding_id());
        assert_eq!(token.last_key().as_str(), format!("doc-{last:04}"));
        assert_eq!(token.last_sort_values(), &[sort]);
        assert_eq!(token.last_score(), None);
    }
}

fn lifecycle_backings(snapshot: &ReaderSnapshot) -> Vec<(usize, usize, usize)> {
    (0..snapshot.segment_count())
        .map(|index| {
            let guard = snapshot.open_segment_reader(index).expect("segment");
            let reader = guard.reader();
            let columns = reader
                .open_columns()
                .expect("validated columns")
                .expect("present");
            let id = reader.schema().field_id("rank").expect("rank");
            let bound = columns
                .bind_keyword_sort_ordinal(id)
                .expect("bind")
                .expect("ordinal column");
            (
                Arc::as_ptr(reader.shared_state()) as usize,
                reader
                    .shared_state()
                    .column_geometry_ptr()
                    .expect("geometry"),
                bound
                    .pruning_view()
                    .expect("owned bounds")
                    .debug_backing_ptr(),
            )
        })
        .collect()
}

fn verify_lifecycle_replay(
    snapshot: &ReaderSnapshot,
    schema: &Schema,
    generation: u64,
    first: &[UnifiedResponse],
) {
    let owners = lifecycle_backings(snapshot);
    let builds = crate::segment::column::perf07h_bounds_observation::construction_attempts();
    verify_lifecycle_pages(snapshot, first, generation);
    let warm = run_bundle(snapshot, schema, &mut None);
    assert_eq!(warm, first);
    let disabled = {
        let _disabled = perf07h_observation::DisableGuard::arm();
        run_bundle(snapshot, schema, &mut None)
    };
    assert_eq!(
        disabled, warm,
        "all ten complete responses and opaque tokens"
    );
    assert_eq!(
        lifecycle_backings(snapshot),
        owners,
        "same views retain owners and field backing"
    );
    assert_eq!(
        crate::segment::column::perf07h_bounds_observation::construction_attempts(),
        builds
    );
}

fn verify_compacted_pruning(snapshot: &ReaderSnapshot, schema: &Schema) {
    let registry = AnalyzerRegistry::builtin();
    let searcher = UnifiedSearcher::new(snapshot, schema, &registry, SearchLimits::default());
    let mut request = positive_request("rank", SortDirection::Desc, QueryDemand::NoScores, 1);
    for (id, rank, first) in [(382, "r2116", true), (381, "r2115", false)] {
        perf07h_observation::reset();
        let on = searcher
            .search(&request, &Budgets::new(), &NeverCancel)
            .expect("compacted H-on");
        assert_eq!(
            perf07h_observation::pruned_rows(),
            if first { 128 } else { 0 }
        );
        if first {
            assert_eq!(perf07h_observation::ordinary_preparations(), 377);
            assert_eq!(
                perf07h_observation::pruned_doc_ids(),
                (128..256).collect::<Vec<u64>>()
            );
        }
        let off = {
            let _disabled = perf07h_observation::DisableGuard::arm();
            perf07h_observation::reset();
            searcher
                .search(&request, &Budgets::new(), &NeverCancel)
                .expect("compacted H-off")
        };
        assert_eq!(perf07h_observation::pruned_rows(), 0);
        if first {
            assert_eq!(perf07h_observation::ordinary_preparations(), 505);
        }
        assert_eq!(on, off);
        assert_eq!(
            (on.total_hits, on.generation, on.view_ordinal),
            (505, Some(3), 0)
        );
        assert!(on.aggregation.is_none());
        assert_eq!(paid_ids(&on), [id]);
        assert_eq!(on.hits[0].fields, oracle_projection(id));
        assert_eq!(on.hits[0].score, None);
        let token = on.next_cursor.expect("K1 continuation");
        assert_eq!(
            token.last_sort_values(),
            &[SortValue::Value(FieldValue::Keyword(rank.to_owned()))]
        );
        assert_eq!(token.last_key(), &on.hits[0].key);
        assert_eq!(token.snapshot_binding(), snapshot.binding_id());
        assert_eq!(token.last_score(), None);
        request.after = Some(token);
    }
    println!("PERF07H_Q08_COMPACTED_PASS pruned=128 ordinary_on=377 ordinary_off=505 total=505");
}

fn verify_lifecycle_siblings(
    snapshot: &ReaderSnapshot,
    schema: &Schema,
    pages: &[UnifiedResponse],
) {
    use crate::contract::aggregation::{Aggregate, AggregationMetricValue};
    use crate::contract::batch::{BatchBudget, BatchQueryRequest, PerQueryOutcome, QueryRequest};
    use crate::contract::budget::{BudgetKind, BudgetPolicy};
    use crate::contract::capability::CapabilitySet;
    let registry = AnalyzerRegistry::builtin();
    let requests = bundle_requests();
    let slots = [0, 2, 7];
    let queries = slots
        .iter()
        .map(|&id| {
            let r = &requests[id];
            let mut q = QueryRequest::new(r.query.clone());
            q.demand = r.demand;
            q.top_k = r.top_k;
            q.sort = r.sort.clone();
            q.projection = r.projection.clone();
            q
        })
        .collect();
    let limits = Budgets::new()
        .with(BudgetKind::QueriesPerBatch, 3)
        .expect("three slots")
        .with(BudgetKind::BatchAggregate, 1_000_000_000)
        .expect("work")
        .with(BudgetKind::BatchMemoryBytes, 1_000_000_000)
        .expect("memory")
        .with(BudgetKind::BatchResponseBytes, 1_000_000_000)
        .expect("output");
    let policy = BudgetPolicy::new(
        limits.clone(),
        Budgets::new(),
        Budgets::new(),
        Budgets::new(),
    );
    let request = BatchQueryRequest::new(queries, None, BatchBudget::new(3).with_limits(limits));
    perf07h_observation::reset();
    let result = crate::search::batch::execute_batch(
        snapshot,
        schema,
        &registry,
        SearchLimits::default(),
        &request,
        &policy,
        &CapabilitySet::new(),
        &NeverCancel,
    )
    .expect("batch");
    assert_eq!(
        (
            perf07h_observation::block_decisions(),
            perf07h_observation::pruned_rows()
        ),
        (0, 0)
    );
    assert_eq!(result.results().len(), 3);
    for (outcome, slot) in result.results().iter().zip(slots) {
        let PerQueryOutcome::Success(actual) = outcome else {
            panic!("slot {slot}: {outcome:?}")
        };
        let expected = &pages[slot];
        assert_eq!(actual.total_hits, expected.total_hits);
        assert!(actual.aggregation.is_none() && actual.next_cursor.is_none());
        assert_eq!(actual.hits.len(), expected.hits.len());
        for (a, e) in actual.hits.iter().zip(&expected.hits) {
            assert_eq!(a.key, e.key);
            assert_eq!(a.fields, e.fields);
            assert_eq!(
                a.score.map(f32::to_bits),
                e.score.map(|v| (v as f32).to_bits())
            );
        }
    }
    let mut invalid = request.clone();
    invalid.queries[1].top_k.limit = 0;
    let supported = CapabilitySet::new();
    let run_batch = |cancel: &dyn Cancellation| {
        perf07h_observation::reset();
        let output = crate::search::batch::execute_batch(
            snapshot,
            schema,
            &registry,
            SearchLimits::default(),
            &invalid,
            &policy,
            &supported,
            cancel,
        )
        .expect("valid envelope");
        assert_eq!(perf07h_observation::block_decisions(), 0);
        assert_eq!(output.results().len(), 3);
        output
    };
    let partial = run_batch(&NeverCancel);
    assert_eq!(partial.results()[0], result.results()[0]);
    assert_eq!(partial.results()[2], result.results()[2]);
    assert_eq!(
        partial.results()[1],
        PerQueryOutcome::Failure(QueryError::InvalidQuery(
            InvalidQueryReason::InvalidDemandCombination {
                reason: "no-scores requires a positive result window"
            }
        ))
    );
    let cancelled = crate::analysis::CancellationFlag::new();
    cancelled.cancel();
    for slot in run_batch(&cancelled).results() {
        assert_eq!(
            slot,
            &PerQueryOutcome::Failure(QueryError::Cancelled {
                reason: crate::contract::error::CancelReason::ClientCancellation
            })
        );
    }
    let aggregate = Aggregation {
        aggregates: vec![Aggregate::count()],
        ..Aggregation::default()
    };
    let searcher = UnifiedSearcher::new(snapshot, schema, &registry, SearchLimits::default());
    let mut meter = BatchExecutionMeter::new(1_000_000_000, 1_000_000_000, 1_000_000_000);
    perf07h_observation::reset();
    let (page, retained) = searcher
        .search_with_batch_aggregation_retained(
            &requests[7],
            Some(&aggregate),
            &Budgets::new(),
            &NeverCancel,
            &mut meter,
        )
        .expect("count aggregation");
    assert_eq!(
        (
            perf07h_observation::block_decisions(),
            perf07h_observation::pruned_rows()
        ),
        (0, 0)
    );
    assert_eq!(
        (page.total_hits, page.generation, page.view_ordinal),
        (
            pages[7].total_hits,
            pages[7].generation,
            pages[7].view_ordinal
        )
    );
    assert!(page.hits.is_empty() && page.next_cursor.is_none());
    let groups = page.aggregation.expect("aggregation").groups;
    assert_eq!(groups.len(), 1);
    assert_eq!(groups[0].key, vec![0]);
    assert!(groups[0].components.is_empty() && groups[0].frequencies.is_none());
    assert_eq!(
        groups[0].metrics,
        vec![AggregationMetricValue::Count(page.total_hits)]
    );
    assert!(retained > 0);
    meter.memory.release_memory(retained).expect("release");
    assert_eq!(meter.memory.current(), 0);
}

/// Q08: generation, owner reuse, and held point-in-time visibility.
#[test]
fn perf07h_q08_snapshot_lifecycle_and_owner_reuse() {
    use crate::contract::document::MutationRequest;
    use crate::index::Index;
    use crate::storage::{Directory, MemoryDirectory};
    let directory: std::sync::Arc<dyn Directory> = std::sync::Arc::new(MemoryDirectory::new());
    let schema = h_schema();
    let registry = AnalyzerRegistry::builtin();
    let limits = h_limits();
    {
        let index = Index::create_with_limits(
            std::sync::Arc::clone(&directory),
            schema.clone(),
            registry.clone(),
            limits.clone(),
        )
        .expect("create");
        let mut writer = index.writer().expect("writer");
        for position in 0..512 {
            writer
                .insert(h_document(position as usize))
                .expect("insert");
        }
        let outcome = writer.commit().expect("commit G1");
        assert_eq!(
            (
                outcome.generation,
                outcome.documents,
                outcome.segments_added,
                outcome.no_op
            ),
            (1, 512, 1, false)
        );
    }
    let index = Index::open_with_limits(
        std::sync::Arc::clone(&directory),
        schema.clone(),
        registry.clone(),
        limits.clone(),
    )
    .expect("reopen G1");
    let g1 = index.snapshot();
    let original_bytes: Vec<Vec<u8>> = g1
        .segments()
        .iter()
        .map(|segment| segment.bytes().to_vec())
        .collect();
    let mut token = None;
    let g1_responses = run_bundle(&g1, &schema, &mut token);
    let g1_pages = bundle_page_ids(&g1_responses);
    let g1_first = vec![127usize, 256, 126, 257, 125, 258, 124, 259, 123, 260];
    for page in &g1_pages[..3] {
        assert_eq!(page, &g1_first);
    }
    for page in &g1_pages[3..5] {
        assert_eq!(page, &g1_first);
    }
    assert_eq!(
        g1_pages[5],
        vec![384usize, 386, 388, 390, 392, 394, 396, 398, 400, 402]
    );
    assert_eq!(g1_pages[6], g1_pages[5]);
    assert!(g1_pages[7].is_empty());
    assert_eq!(g1_pages[8], g1_first);
    assert_eq!(
        g1_pages[9],
        vec![122usize, 261, 121, 262, 120, 263, 119, 264, 118, 265]
    );
    assert_eq!(g1_responses[0], g1_responses[1], "V01 == V02");
    assert_eq!(g1_responses[7].total_hits, 512);
    verify_lifecycle_replay(&g1, &schema, 1, &g1_responses);
    let original_backings = lifecycle_backings(&g1);
    // G2 mutation schedule.
    {
        let mut writer = index.writer().expect("writer");
        for key in [
            "doc-0000", "doc-0001", "doc-0127", "doc-0128", "doc-0256", "doc-0383", "doc-0511",
        ] {
            writer
                .apply(MutationRequest::delete(DocumentKey::new(key).expect("key")))
                .expect("delete");
        }
        writer
            .apply(MutationRequest::upsert(other20_document()))
            .expect("upsert");
        writer.insert(document_512()).expect("insert 512");
        let outcome = writer.commit().expect("commit G2");
        assert_eq!(
            (
                outcome.generation,
                outcome.documents,
                outcome.segments_added,
                outcome.no_op
            ),
            (2, 2, 1, false)
        );
    }
    let index = Index::open_with_limits(
        std::sync::Arc::clone(&directory),
        schema.clone(),
        registry.clone(),
        limits.clone(),
    )
    .expect("reopen G2");
    let g2 = index.snapshot();
    assert_eq!(g2.segment_count(), 2);
    assert_eq!(g2.document_count(), 506);
    let mut token2 = Some(
        g1_responses[0]
            .next_cursor
            .clone()
            .expect("G1 Legacy token"),
    );
    let stale = {
        let registry = AnalyzerRegistry::builtin();
        let searcher = UnifiedSearcher::new(&g2, &schema, &registry, SearchLimits::default());
        let mut request = positive_request("rank", SortDirection::Asc, QueryDemand::Legacy, 10);
        request.after = token2.take();
        searcher.search(&request, &Budgets::new(), &NeverCancel)
    };
    assert!(matches!(
        stale,
        Err(SearchError::Query(QueryError::InvalidQuery(
            InvalidQueryReason::CursorPitMismatch
        )))
    ));
    let mut token2 = None;
    let g2_responses = run_bundle(&g2, &schema, &mut token2);
    verify_lifecycle_replay(&g2, &schema, 2, &g2_responses);
    let g2_pages = bundle_page_ids(&g2_responses);
    let g2_first = vec![512usize, 126, 257, 125, 258, 124, 259, 123, 260, 122];
    for page in &g2_pages[..3] {
        assert_eq!(page, &g2_first);
    }
    assert_eq!(g2_responses[7].total_hits, 505);
    assert_eq!(
        g2_pages[9],
        vec![261usize, 121, 262, 120, 263, 119, 264, 118, 265, 117]
    );
    // Compaction to generation 3.
    {
        let mut writer = index.writer().expect("writer");
        let outcome = writer.compact().expect("compact");
        assert_eq!(
            (
                outcome.generation,
                outcome.documents,
                outcome.segments_merged
            ),
            (3, 506, 2)
        );
        let noop = writer.commit().expect("no-op commit");
        assert_eq!(
            (noop.generation, noop.documents, noop.segments_added),
            (3, 0, 0)
        );
        assert!(noop.no_op);
    }
    let index = Index::open_with_limits(
        std::sync::Arc::clone(&directory),
        schema.clone(),
        registry.clone(),
        limits.clone(),
    )
    .expect("reopen G3");
    let g3 = index.snapshot();
    assert_eq!(g3.segment_count(), 1);
    assert_eq!(g3.document_count(), 506);
    let mut token3 = None;
    let g3_responses = run_bundle(&g3, &schema, &mut token3);
    verify_lifecycle_replay(&g3, &schema, 3, &g3_responses);
    assert_ne!(lifecycle_backings(&g3)[0].0, original_backings[0].0);
    verify_compacted_pruning(&g3, &schema);
    verify_lifecycle_siblings(&g3, &schema, &g3_responses);
    let g3_pages = bundle_page_ids(&g3_responses);
    for page in &g3_pages[..3] {
        assert_eq!(page, &g2_first);
    }
    assert_eq!(g3_pages[9], g2_pages[9]);
    // Held G1 replay equals the original vector exactly.
    let mut held_token = None;
    let held = run_bundle(&g1, &schema, &mut held_token);
    verify_lifecycle_replay(&g1, &schema, 1, &held);
    verify_lifecycle_siblings(&g1, &schema, &held);
    assert_eq!(lifecycle_backings(&g1), original_backings);
    assert_eq!(held, g1_responses, "held G1 response vector");
    assert_eq!(held_token, token, "held G1 token");
    // Original immutable bytes are unchanged.
    for (segment, original) in g1.segments().iter().zip(&original_bytes) {
        assert_eq!(segment.bytes(), original.as_slice());
    }
}
