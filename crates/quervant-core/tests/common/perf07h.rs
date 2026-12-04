//! PERF-07-H shared real-boundary fixture (I01 and RF01 only).
//!
//! Every expected key, projected value, score and token component is derived
//! from the literal input rules below, never from decoded production output.

#![allow(dead_code)]

use quervant_core::analysis::{AnalyzerRegistry, CancellationFlag, NeverCancel};
use quervant_core::contract::budget::Budgets;
use quervant_core::contract::document::{Cardinality, Document, DocumentKey, FieldValues};
use quervant_core::contract::error::{InvalidQueryReason, QueryError};
use quervant_core::contract::query::Query;
use quervant_core::contract::result::{
    MissingValuePosition, Projection, QueryDemand, Sort, SortDirection, SortField, TopK,
};
use quervant_core::contract::schema::{FieldDefinition, FieldOptions, PostingsDetail, Schema};
use quervant_core::contract::value::{FieldType, FieldValue};
use quervant_core::index::{IndexLimits, ReaderSnapshot};
use quervant_core::search::{
    SearchError, SearchLimits, SortValue, UnifiedCursor, UnifiedRequest, UnifiedResponse,
    UnifiedSearcher,
};
use quervant_core::segment::SegmentLimits;

/// Fixture schema with the two keyword sort fields.
pub fn schema() -> Schema {
    Schema::new(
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
            FieldDefinition::new(
                "rank_rev",
                FieldType::Keyword,
                Cardinality::Single,
                FieldOptions::new(true, true, true),
            )
            .with_normalizer("keyword"),
        ],
        None,
    )
    .expect("perf07h schema")
}

/// The fixed `IndexLimits` used at every create/open.
pub fn limits() -> IndexLimits {
    IndexLimits::default()
        .with_max_pending_docs(100_000)
        .with_max_pending_bytes(256 * 1024 * 1024)
        .with_segment_limits(SegmentLimits::default().with_block_docs_default(128))
}

/// Literal numeric rank value for physical document `i`.
pub fn rank_value(i: u64) -> Option<i64> {
    match i {
        0..=127 => Some(127 - i as i64),
        128..=255 => Some(1000 + 255 - i as i64),
        256..=265 => Some(i as i64 - 256),
        266..=383 => Some(2000 + i as i64 - 266),
        _ => None,
    }
}

/// Literal `rank` keyword for physical document `i`.
pub fn rank_for(i: u64) -> Option<String> {
    rank_value(i).map(|value| format!("r{value:04}"))
}

/// Literal `rank_rev` keyword for physical document `i`.
pub fn rank_rev_for(i: u64) -> Option<String> {
    rank_value(i).map(|value| format!("r{:04}", 4095 - value))
}

/// Literal text for physical document `i`.
pub fn text_for(i: u64) -> String {
    vec!["common"; 1 + i as usize % 3].join(" ")
}

fn rank_state(i: u64) -> FieldValues {
    match rank_for(i) {
        Some(value) => FieldValues::Single(FieldValue::Keyword(value)),
        None if i.is_multiple_of(2) => FieldValues::Absent,
        None => FieldValues::ExplicitNull,
    }
}

fn reverse_state(i: u64) -> FieldValues {
    match rank_rev_for(i) {
        Some(value) => FieldValues::Single(FieldValue::Keyword(value)),
        None if i.is_multiple_of(2) => FieldValues::Absent,
        None => FieldValues::ExplicitNull,
    }
}

/// Fixture document `i` of G1.
pub fn document(i: u64) -> Document {
    let mut document = Document::new(DocumentKey::new(format!("doc-{i:04}")).expect("key"));
    let text = FieldValues::Single(FieldValue::Text(text_for(i)));
    for field in ["d", "f", "p"] {
        document.insert(field, text.clone()).expect("text");
    }
    document.insert("rank", rank_state(i)).expect("rank");
    document
        .insert("rank_rev", reverse_state(i))
        .expect("rank_rev");
    document
}

/// The G2 replacement for `doc-0020` (same ranks, one `other` token).
pub fn document_other_20() -> Document {
    let mut document = document(20);
    let other = FieldValues::Single(FieldValue::Text("other".to_owned()));
    for field in ["d", "f", "p"] {
        document.insert(field, other.clone()).expect("other");
    }
    document
}

/// The G2 inserted document `doc-0512`.
pub fn document_512() -> Document {
    let mut document = Document::new(DocumentKey::new("doc-0512").expect("key"));
    let common = FieldValues::Single(FieldValue::Text("common common common".to_owned()));
    for field in ["d", "f", "p"] {
        document.insert(field, common.clone()).expect("common");
    }
    document
        .insert(
            "rank",
            FieldValues::Single(FieldValue::Keyword("r0000".to_owned())),
        )
        .expect("rank");
    document
        .insert(
            "rank_rev",
            FieldValues::Single(FieldValue::Keyword("r4095".to_owned())),
        )
        .expect("rank_rev");
    document
}

/// Which committed view the oracle describes.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ViewCase {
    /// One segment, 512 live documents, all matching `common`.
    G1,
    /// The mutated (and compacted) view.
    G2,
}

impl ViewCase {
    /// Total effective-live documents.
    pub fn n(self) -> u64 {
        match self {
            Self::G1 => 512,
            Self::G2 => 506,
        }
    }

    /// Exact effective-live `common` frequency.
    pub fn df(self) -> u64 {
        match self {
            Self::G1 => 512,
            Self::G2 => 505,
        }
    }

    /// Total effective-live field length.
    pub fn total_length(self) -> u64 {
        match self {
            Self::G1 => 1023,
            Self::G2 => 1009,
        }
    }

    /// First page for positive `rank` ascending / `rank_rev` descending.
    pub fn positive_first(self) -> Vec<String> {
        match self {
            Self::G1 => [127u64, 256, 126, 257, 125, 258, 124, 259, 123, 260]
                .into_iter()
                .map(key)
                .collect(),
            Self::G2 => [512u64, 126, 257, 125, 258, 124, 259, 123, 260, 122]
                .into_iter()
                .map(key)
                .collect(),
        }
    }

    /// MissingFirst page (Absent class before Null before Value).
    pub fn missing_first(self) -> Vec<String> {
        [384u64, 386, 388, 390, 392, 394, 396, 398, 400, 402]
            .into_iter()
            .map(key)
            .collect()
    }

    /// Second page after the V03 token.
    pub fn second_page(self) -> Vec<String> {
        match self {
            Self::G1 => [122u64, 261, 121, 262, 120, 263, 119, 264, 118, 265]
                .into_iter()
                .map(key)
                .collect(),
            Self::G2 => [261u64, 121, 262, 120, 263, 119, 264, 118, 265, 117]
                .into_iter()
                .map(key)
                .collect(),
        }
    }

    /// Literal projection for one key, in requested order.
    pub fn expected_fields(self, logical: &str) -> Vec<(String, FieldValues)> {
        let index: u64 = logical
            .strip_prefix("doc-")
            .expect("fixture key")
            .parse()
            .expect("digits");
        if logical == "doc-0512" {
            return vec![
                (
                    "p".to_owned(),
                    FieldValues::Single(FieldValue::Text("common common common".to_owned())),
                ),
                (
                    "rank".to_owned(),
                    FieldValues::Single(FieldValue::Keyword("r0000".to_owned())),
                ),
                (
                    "rank_rev".to_owned(),
                    FieldValues::Single(FieldValue::Keyword("r4095".to_owned())),
                ),
            ];
        }
        let text = if self == Self::G2 && index == 20 {
            "other".to_owned()
        } else {
            text_for(index)
        };
        let rank = if self == Self::G2 && index == 20 {
            rank_state(20)
        } else {
            rank_state(index)
        };
        let reverse = if self == Self::G2 && index == 20 {
            reverse_state(20)
        } else {
            reverse_state(index)
        };
        vec![
            ("p".to_owned(), FieldValues::Single(FieldValue::Text(text))),
            ("rank".to_owned(), rank),
            ("rank_rev".to_owned(), reverse),
        ]
    }

    /// Literal `(tf, dl)` for the BM25 oracle.
    pub fn tf_dl(self, logical: &str) -> (u64, u64) {
        let index: u64 = logical
            .strip_prefix("doc-")
            .expect("fixture key")
            .parse()
            .expect("digits");
        if logical == "doc-0512" {
            return (3, 3);
        }
        if self == Self::G2 && index == 20 {
            return (1, 1);
        }
        (1 + index % 3, 1 + index % 3)
    }
}

fn key(index: u64) -> String {
    format!("doc-{index:04}")
}

/// Independent BM25 expression (input counts only).
pub fn bm25_oracle(tf: u64, dl: u64, df: u64, n: u64, total_length: u64) -> f64 {
    let avgdl = total_length as f64 / n as f64;
    let idf = (1.0_f64 + (n as f64 - df as f64 + 0.5) / (df as f64 + 0.5)).ln();
    let tf = tf as f64;
    let dl = dl as f64;
    (idf * (tf * (1.2 + 1.0)) / (tf + 1.2 * (1.0 - 0.75 + 0.75 * dl / avgdl))) + 0.0
}

/// Observed request counters for one bundle.
#[derive(Default, Debug, PartialEq, Eq)]
pub struct HCounts {
    pub successful_searches: u64,
    pub hit_checks: u64,
    pub token_checks: u64,
    pub stale_errors: u64,
}

fn registry() -> AnalyzerRegistry {
    AnalyzerRegistry::builtin()
}

fn sort_field(field: &str, direction: SortDirection, missing: MissingValuePosition) -> SortField {
    let mut sort = SortField::new(field, direction);
    sort.missing = missing;
    sort
}

fn projection() -> Projection {
    Projection::Fields(vec![
        "p".to_owned(),
        "rank".to_owned(),
        "rank_rev".to_owned(),
    ])
}

fn term() -> Query {
    Query::Term {
        field: "p".to_owned(),
        value: FieldValue::Text("common".to_owned()),
    }
}

#[allow(clippy::too_many_arguments)]
fn search(
    snapshot: &ReaderSnapshot,
    schema: &Schema,
    demand: QueryDemand,
    sort_field_name: &str,
    direction: SortDirection,
    missing: MissingValuePosition,
    limit: usize,
    after: Option<UnifiedCursor>,
) -> Result<UnifiedResponse, SearchError> {
    let analyzer_registry = registry();
    let searcher = UnifiedSearcher::new(
        snapshot,
        schema,
        &analyzer_registry,
        SearchLimits::default(),
    );
    searcher.search(
        &UnifiedRequest {
            demand,
            sort: Sort::new(vec![sort_field(sort_field_name, direction, missing)]),
            projection: projection(),
            after,
            ..UnifiedRequest::new(term(), TopK { limit })
        },
        &Budgets::new(),
        &NeverCancel,
    )
}

fn assert_metadata(response: &UnifiedResponse, generation: u64) {
    assert_eq!(response.generation, Some(generation));
    assert_eq!(response.view_ordinal, 0);
    assert!(response.aggregation.is_none());
}

fn assert_page(
    response: &UnifiedResponse,
    case: ViewCase,
    generation: u64,
    expected: &[String],
    scored: bool,
    counts: &mut HCounts,
) {
    assert_metadata(response, generation);
    assert_eq!(response.total_hits, case.df(), "exact total");
    assert_eq!(response.hits.len(), expected.len(), "page size");
    for (hit, logical) in response.hits.iter().zip(expected) {
        assert_eq!(hit.key.as_str(), logical, "ordered identity");
        assert_eq!(hit.fields, case.expected_fields(logical), "projection");
        if scored {
            let (tf, dl) = case.tf_dl(logical);
            let expected = bm25_oracle(tf, dl, case.df(), case.n(), case.total_length());
            let score = hit.score.expect("scored hit");
            assert_eq!(score.to_bits(), expected.to_bits(), "{logical} score bits");
        } else {
            assert_eq!(hit.score, None, "{logical} NoScores keeps None");
        }
        counts.hit_checks += 1;
    }
}

fn expected_sort(
    case: ViewCase,
    logical: &str,
    field: &str,
    direction: SortDirection,
) -> SortValue {
    let index: u64 = logical
        .strip_prefix("doc-")
        .expect("key")
        .parse()
        .expect("digits");
    if logical == "doc-0512" {
        return SortValue::Value(FieldValue::Keyword(if field == "rank" {
            "r0000".to_owned()
        } else {
            "r4095".to_owned()
        }));
    }
    let (rank, reverse) = if case == ViewCase::G2 && index == 20 {
        (rank_state(20), reverse_state(20))
    } else {
        (rank_state(index), reverse_state(index))
    };
    let state = if field == "rank" { rank } else { reverse };
    let _ = direction;
    match state {
        FieldValues::Absent | FieldValues::Empty => SortValue::Missing,
        FieldValues::ExplicitNull => SortValue::Null,
        FieldValues::Single(value) => SortValue::Value(value),
        FieldValues::Multi(values) => SortValue::Value(values[0].clone()),
    }
}

fn assert_token(
    response: &UnifiedResponse,
    snapshot: &ReaderSnapshot,
    case: ViewCase,
    field: &str,
    direction: SortDirection,
    counts: &mut HCounts,
) {
    let cursor = response
        .next_cursor
        .clone()
        .expect("present continuation token");
    assert_eq!(cursor.snapshot_binding(), snapshot.binding_id());
    let last = response.hits.last().expect("non-empty page");
    assert_eq!(cursor.last_key().as_str(), last.key.as_str());
    assert_eq!(
        cursor.last_sort_values(),
        &[expected_sort(case, last.key.as_str(), field, direction)]
    );
    assert_eq!(
        cursor.last_score(),
        None,
        "rank-sorted cursor binds no score"
    );
    counts.token_checks += 1;
}

fn assert_token_equals(one: Option<&UnifiedCursor>, other: Option<&UnifiedCursor>) {
    assert_eq!(
        one.map(UnifiedCursor::snapshot_binding),
        other.map(UnifiedCursor::snapshot_binding)
    );
    assert_eq!(
        one.map(|cursor| cursor.last_key().as_str().to_owned()),
        other.map(|cursor| cursor.last_key().as_str().to_owned())
    );
    assert_eq!(
        one.map(UnifiedCursor::last_sort_values),
        other.map(UnifiedCursor::last_sort_values)
    );
}

/// Exact physical/live shape of the actual lifecycle snapshot.
pub fn assert_visibility(
    snapshot: &ReaderSnapshot,
    generation: u64,
    segments: usize,
    physical: u64,
    live: u64,
) {
    assert_eq!(snapshot.generation(), Some(generation));
    assert_eq!(snapshot.view_ordinal(), 0);
    assert_eq!(snapshot.segment_count(), segments);
    assert_eq!(
        snapshot
            .segments()
            .iter()
            .map(|segment| segment.doc_count())
            .sum::<u64>(),
        physical
    );
    assert_eq!(snapshot.document_count(), live);
}

/// The frozen ten-request bundle (V01–V10).
pub fn verify_view(
    snapshot: &ReaderSnapshot,
    schema: &Schema,
    case: ViewCase,
    generation: u64,
    counts: &mut HCounts,
) -> Vec<UnifiedResponse> {
    verify_view_with_hook(snapshot, schema, case, generation, counts, |_| {})
}

/// The same bundle with provider-observation hooks after V01 and V02.
pub fn verify_view_with_hook(
    snapshot: &ReaderSnapshot,
    schema: &Schema,
    case: ViewCase,
    generation: u64,
    counts: &mut HCounts,
    mut hook: impl FnMut(&str),
) -> Vec<UnifiedResponse> {
    let positive = case.positive_first();
    let missing = case.missing_first();
    let mut responses = Vec::new();

    // V01: positional Legacy, rank ascending, MissingLast.
    let v01 = search(
        snapshot,
        schema,
        QueryDemand::Legacy,
        "rank",
        SortDirection::Asc,
        MissingValuePosition::Last,
        10,
        None,
    )
    .expect("V01");
    assert_page(&v01, case, generation, &positive, true, counts);
    let v01_token = v01.next_cursor.clone().expect("V01 token");
    assert_token(&v01, snapshot, case, "rank", SortDirection::Asc, counts);
    responses.push(v01);
    hook("after_v01");

    // V02: exact repeat.
    let v02 = search(
        snapshot,
        schema,
        QueryDemand::Legacy,
        "rank",
        SortDirection::Asc,
        MissingValuePosition::Last,
        10,
        None,
    )
    .expect("V02");
    assert_page(&v02, case, generation, &positive, true, counts);
    let v02_token = v02.next_cursor.clone().expect("V02 token");
    assert_token_equals(Some(&v02_token), Some(&v01_token));
    counts.token_checks += 1;
    assert_eq!(v02, responses[0], "V02 repeats V01 exactly");
    responses.push(v02);
    hook("after_v02");

    // V03: positional NoScores.
    let v03 = search(
        snapshot,
        schema,
        QueryDemand::NoScores,
        "rank",
        SortDirection::Asc,
        MissingValuePosition::Last,
        10,
        None,
    )
    .expect("V03");
    assert_page(&v03, case, generation, &positive, false, counts);
    let v03_token = v03.next_cursor.clone().expect("V03 token");
    assert_token(&v03, snapshot, case, "rank", SortDirection::Asc, counts);
    responses.push(v03);

    // V04: reverse Legacy descending.
    let v04 = search(
        snapshot,
        schema,
        QueryDemand::Legacy,
        "rank_rev",
        SortDirection::Desc,
        MissingValuePosition::Last,
        10,
        None,
    )
    .expect("V04");
    assert_page(&v04, case, generation, &positive, true, counts);
    assert_token(
        &v04,
        snapshot,
        case,
        "rank_rev",
        SortDirection::Desc,
        counts,
    );
    responses.push(v04);

    // V05: reverse NoScores descending.
    let v05 = search(
        snapshot,
        schema,
        QueryDemand::NoScores,
        "rank_rev",
        SortDirection::Desc,
        MissingValuePosition::Last,
        10,
        None,
    )
    .expect("V05");
    assert_page(&v05, case, generation, &positive, false, counts);
    assert_token(
        &v05,
        snapshot,
        case,
        "rank_rev",
        SortDirection::Desc,
        counts,
    );
    responses.push(v05);

    // V06: rank ascending MissingFirst.
    let v06 = search(
        snapshot,
        schema,
        QueryDemand::NoScores,
        "rank",
        SortDirection::Asc,
        MissingValuePosition::First,
        10,
        None,
    )
    .expect("V06");
    assert_page(&v06, case, generation, &missing, false, counts);
    assert_token(&v06, snapshot, case, "rank", SortDirection::Asc, counts);
    responses.push(v06);

    // V07: reverse descending MissingFirst.
    let v07 = search(
        snapshot,
        schema,
        QueryDemand::NoScores,
        "rank_rev",
        SortDirection::Desc,
        MissingValuePosition::First,
        10,
        None,
    )
    .expect("V07");
    assert_page(&v07, case, generation, &missing, false, counts);
    assert_token(
        &v07,
        snapshot,
        case,
        "rank_rev",
        SortDirection::Desc,
        counts,
    );
    responses.push(v07);

    // V08: canonical CountOnly.
    let analyzer_registry = registry();
    let searcher = UnifiedSearcher::new(
        snapshot,
        schema,
        &analyzer_registry,
        SearchLimits::default(),
    );
    let count = searcher
        .search(
            &UnifiedRequest::count_only(term()),
            &Budgets::new(),
            &NeverCancel,
        )
        .expect("V08");
    assert_metadata(&count, generation);
    assert_eq!(count.total_hits, case.df());
    assert!(count.hits.is_empty());
    assert!(count.next_cursor.is_none());
    assert!(count.aggregation.is_none());
    responses.push(count);

    // V09: And([Term]) NoScores; same hits/metadata, distinct request identity.
    let analyzer_registry = registry();
    let searcher = UnifiedSearcher::new(
        snapshot,
        schema,
        &analyzer_registry,
        SearchLimits::default(),
    );
    let v09 = searcher
        .search(
            &UnifiedRequest {
                demand: QueryDemand::NoScores,
                sort: Sort::new(vec![sort_field(
                    "rank",
                    SortDirection::Asc,
                    MissingValuePosition::Last,
                )]),
                projection: projection(),
                after: None,
                ..UnifiedRequest::new(Query::And(vec![term()]), TopK { limit: 10 })
            },
            &Budgets::new(),
            &NeverCancel,
        )
        .expect("V09");
    assert_page(&v09, case, generation, &positive, false, counts);
    assert_token(&v09, snapshot, case, "rank", SortDirection::Asc, counts);
    responses.push(v09);

    // V10: the same request identity as V03, continued from V03's token.
    let second = case.second_page();
    let v10 = search(
        snapshot,
        schema,
        QueryDemand::NoScores,
        "rank",
        SortDirection::Asc,
        MissingValuePosition::Last,
        10,
        Some(v03_token),
    )
    .expect("V10");
    assert_page(&v10, case, generation, &second, false, counts);
    assert_token(&v10, snapshot, case, "rank", SortDirection::Asc, counts);
    responses.push(v10);

    counts.successful_searches += 10;
    assert_eq!(responses.len(), 10, "V01–V10");
    responses
}

/// Exercise the compacted 128-row geometry with a second, paginated query.
pub fn verify_compacted_probe(snapshot: &ReaderSnapshot, schema: &Schema, generation: u64) {
    let mut after = None;
    let mut counts = HCounts::default();
    for (key, sort) in [("doc-0382", "r2116"), ("doc-0381", "r2115")] {
        let page = search(
            snapshot,
            schema,
            QueryDemand::NoScores,
            "rank",
            SortDirection::Desc,
            MissingValuePosition::Last,
            1,
            after,
        )
        .expect("compacted descending page");
        assert_page(
            &page,
            ViewCase::G2,
            generation,
            &[key.to_owned()],
            false,
            &mut counts,
        );
        assert_token(
            &page,
            snapshot,
            ViewCase::G2,
            "rank",
            SortDirection::Desc,
            &mut counts,
        );
        let token = page.next_cursor.expect("compacted continuation");
        assert_eq!(
            token.last_sort_values(),
            &[SortValue::Value(FieldValue::Keyword(sort.to_owned()))]
        );
        after = Some(token);
    }
    assert_eq!((counts.hit_checks, counts.token_checks), (2, 2));
    println!(
        "PERF07H_COMPACTED_PROBE_PASS generation={generation} total=505 first=doc-0382:r2116 next=doc-0381:r2115"
    );
}

/// Apply one saved token to the same request and require `CursorPitMismatch`.
pub fn expect_stale_token(
    snapshot: &ReaderSnapshot,
    schema: &Schema,
    token: UnifiedCursor,
    counts: &mut HCounts,
) {
    let analyzer_registry = registry();
    let searcher = UnifiedSearcher::new(
        snapshot,
        schema,
        &analyzer_registry,
        SearchLimits::default(),
    );
    let request = UnifiedRequest {
        demand: QueryDemand::Legacy,
        sort: Sort::new(vec![sort_field(
            "rank",
            SortDirection::Asc,
            MissingValuePosition::Last,
        )]),
        projection: projection(),
        after: Some(token),
        ..UnifiedRequest::new(term(), TopK { limit: 10 })
    };
    match searcher.search(&request, &Budgets::new(), &CancellationFlag::new()) {
        Err(SearchError::Query(QueryError::InvalidQuery(
            InvalidQueryReason::CursorPitMismatch,
        ))) => counts.stale_errors += 1,
        other => panic!("stale token must be CursorPitMismatch, got {other:?}"),
    }
}

/// Frozen per-view counts.
pub fn assert_view_counts(counts: &HCounts) {
    assert_eq!(counts.successful_searches, 10);
    assert_eq!(counts.hit_checks, 90);
    assert_eq!(counts.token_checks, 9);
}

/// Frozen total counts for four views plus one stale rejection.
pub fn assert_bundle_counts(counts: &HCounts) {
    assert_eq!(counts.successful_searches, 40);
    assert_eq!(counts.hit_checks, 360);
    assert_eq!(counts.token_checks, 36);
    assert_eq!(counts.stale_errors, 1);
}
