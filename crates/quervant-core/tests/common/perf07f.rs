//! PERF-07-F shared real-boundary fixture (used only by I01 and RF01).
//!
//! Corpus: `d` Text/Docs, `f` Text/DocsAndFreqs, `p` Text/Positions, all indexed
//! and stored with `standard_folded`, plus a stored+columnar single Keyword
//! `rank` with the `keyword` normalizer.
//!
//! Document `i`: key `doc-{i:04}`, rank `r{512 - i:06}`, and identical text in
//! `d`/`f`/`p` consisting of `common` repeated `1 + i % 3` times. Every expected
//! value below is derived from those literal rules, never from decoded
//! production output.

#![allow(dead_code)]

use quervant_core::analysis::{AnalyzerRegistry, CancellationFlag, NeverCancel};
use quervant_core::contract::budget::Budgets;
use quervant_core::contract::document::{Cardinality, Document, DocumentKey, FieldValues};
use quervant_core::contract::error::{InvalidQueryReason, QueryError};
use quervant_core::contract::query::Query;
use quervant_core::contract::result::{
    Projection, QueryDemand, Sort, SortDirection, SortField, TopK,
};
use quervant_core::contract::schema::{FieldDefinition, FieldOptions, PostingsDetail, Schema};
use quervant_core::contract::value::{FieldType, FieldValue};
use quervant_core::index::ReaderSnapshot;
use quervant_core::search::{
    SearchError, SearchLimits, UnifiedCursor, UnifiedRequest, UnifiedResponse, UnifiedSearcher,
};

/// Total physical documents in the first committed view.
pub const G1_DOCS: u64 = 257;

/// First rank of the ascending-rank order for the first view.
pub const ASC_FIRST_G1: [u64; 10] = [256, 255, 254, 253, 252, 251, 250, 249, 248, 247];

/// First rank of the ascending-rank order for the mutated and compacted views.
pub const ASC_FIRST_G2: [u64; 10] = [257, 254, 253, 252, 251, 250, 249, 248, 247, 246];

/// The fixture schema.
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
        ],
        None,
    )
    .expect("perf07f schema")
}

/// The literal rank for physical document `i`.
pub fn rank_for(i: u64) -> String {
    format!("r{:06}", 512 - i)
}

/// The literal `common` text for physical document `i`.
pub fn text_for(i: u64) -> String {
    vec!["common"; (1 + i % 3) as usize].join(" ")
}

/// The literal term frequency / field length for physical document `i`.
pub fn freq_for(i: u64) -> u64 {
    1 + i % 3
}

fn document_with(key: &str, text: &str, rank: &str) -> Document {
    let mut document = Document::new(DocumentKey::new(key).expect("key"));
    for field in ["d", "f", "p"] {
        document
            .insert(
                field,
                FieldValues::Single(FieldValue::Text(text.to_owned())),
            )
            .expect("text");
    }
    document
        .insert(
            "rank",
            FieldValues::Single(FieldValue::Keyword(rank.to_owned())),
        )
        .expect("rank");
    document
}

/// Fixture document `i` of the first committed view.
pub fn document(i: u64) -> Document {
    document_with(&format!("doc-{i:04}"), &text_for(i), &rank_for(i))
}

/// The one document whose text `G2` replaces with `other` (same rank).
pub fn document_other_zero() -> Document {
    document_with("doc-0000", "other", &rank_for(0))
}

/// The one extra document inserted by `G2`.
pub fn document_257() -> Document {
    document_with("doc-0257", &text_for(257), &rank_for(257))
}

/// Which committed view the oracle describes.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ViewCase {
    /// One segment, 257 live documents, all matching `common`.
    G1,
    /// The mutated view (and, after compaction, the compacted view).
    G2,
}

impl ViewCase {
    /// Total effective-live documents (`N`).
    fn n(self) -> u64 {
        match self {
            Self::G1 => 257,
            Self::G2 => 254,
        }
    }

    /// Exact effective-live document frequency of `common` on one field.
    fn df(self) -> u64 {
        match self {
            Self::G1 => 257,
            Self::G2 => 253,
        }
    }

    /// Total field length over the effective-live documents.
    fn total_length(self) -> u64 {
        match self {
            Self::G1 => 513,
            Self::G2 => 508,
        }
    }

    /// The literal ascending-rank matching key sequence.
    pub fn ascending_keys(self) -> Vec<String> {
        let mut keys = Vec::new();
        match self {
            Self::G1 => {
                for i in (0..=256u64).rev() {
                    keys.push(format!("doc-{i:04}"));
                }
            }
            Self::G2 => {
                keys.push("doc-0257".to_owned());
                for i in (1..=254u64).rev() {
                    if matches!(i, 127 | 128) {
                        continue;
                    }
                    keys.push(format!("doc-{i:04}"));
                }
            }
        }
        keys
    }

    /// The literal field values for one matching key, in requested order.
    pub fn expected_fields(self, key: &str) -> Vec<(String, FieldValues)> {
        let index: u64 = key
            .strip_prefix("doc-")
            .expect("fixture key")
            .parse()
            .expect("fixture key digits");
        let text = if self == Self::G2 && index == 0 {
            "other".to_owned()
        } else {
            text_for(index)
        };
        vec![
            (
                "d".to_owned(),
                FieldValues::Single(FieldValue::Text(text.clone())),
            ),
            (
                "f".to_owned(),
                FieldValues::Single(FieldValue::Text(text.clone())),
            ),
            ("p".to_owned(), FieldValues::Single(FieldValue::Text(text))),
            (
                "rank".to_owned(),
                FieldValues::Single(FieldValue::Keyword(rank_for(index))),
            ),
        ]
    }

    /// The literal term frequency and field length for one key.
    fn tf_dl(self, key: &str) -> (u64, u64) {
        let index: u64 = key
            .strip_prefix("doc-")
            .expect("fixture key")
            .parse()
            .expect("fixture key digits");
        if self == Self::G2 && index == 0 {
            (0, 1)
        } else {
            (freq_for(index), freq_for(index))
        }
    }
}

/// Observed request counters for one bundle.
#[derive(Default, Debug, PartialEq, Eq)]
pub struct FCounts {
    pub successful_searches: u64,
    pub hit_checks: u64,
    pub token_checks: u64,
    pub capability_errors: u64,
    pub stale_errors: u64,
}

/// The independent BM25 expression shared with the E fixture.
pub fn bm25_oracle(tf: u64, dl: u64, df: u64, n: u64, total_length: u64) -> f64 {
    let avgdl = total_length as f64 / n as f64;
    let idf = (1.0_f64 + (n as f64 - df as f64 + 0.5) / (df as f64 + 0.5)).ln();
    let tf = tf as f64;
    let dl = dl as f64;
    0.0_f64 + (idf * (tf * (1.2 + 1.0)) / (tf + 1.2 * (1.0 - 0.75 + 0.75 * dl / avgdl)))
}

fn registry() -> AnalyzerRegistry {
    AnalyzerRegistry::builtin()
}

fn rank_sort() -> Sort {
    Sort::new(vec![SortField::new("rank", SortDirection::Asc)])
}

fn projection() -> Projection {
    Projection::Fields(vec![
        "d".to_owned(),
        "f".to_owned(),
        "p".to_owned(),
        "rank".to_owned(),
    ])
}

fn term(field: &str) -> Query {
    Query::Term {
        field: field.to_owned(),
        value: FieldValue::Text("common".to_owned()),
    }
}

fn search(
    snapshot: &ReaderSnapshot,
    schema: &Schema,
    field: &str,
    demand: QueryDemand,
    limit: usize,
    after: Option<UnifiedCursor>,
) -> Result<UnifiedResponse, SearchError> {
    let registry = registry();
    let searcher = UnifiedSearcher::new(snapshot, schema, &registry, SearchLimits::default());
    searcher.search(
        &UnifiedRequest {
            demand,
            sort: rank_sort(),
            projection: projection(),
            after,
            ..UnifiedRequest::new(term(field), TopK { limit })
        },
        &Budgets::new(),
        &NeverCancel,
    )
}

fn count_only(snapshot: &ReaderSnapshot, schema: &Schema, field: &str) -> UnifiedResponse {
    let registry = registry();
    let searcher = UnifiedSearcher::new(snapshot, schema, &registry, SearchLimits::default());
    let response = searcher
        .search(
            &UnifiedRequest::count_only(term(field)),
            &Budgets::new(),
            &NeverCancel,
        )
        .expect("count request");
    assert!(response.hits.is_empty(), "CountOnly has no hits");
    assert!(response.next_cursor.is_none(), "CountOnly has no cursor");
    assert!(response.aggregation.is_none(), "no aggregation requested");
    response
}

fn assert_metadata(response: &UnifiedResponse, generation: u64) {
    assert_eq!(response.generation, Some(generation));
    assert_eq!(response.view_ordinal, 0);
    assert!(response.aggregation.is_none(), "no aggregation requested");
}

/// Verify one K-limited ordered page: keys, scores and projection.
///
/// `expect_scores` is `Some((field_is_scored, case))` for Legacy demand and
/// `None` for a NoScores demand.
fn assert_page(
    response: &UnifiedResponse,
    case: ViewCase,
    generation: u64,
    expected_keys: &[String],
    scored: bool,
    counts: &mut FCounts,
) {
    assert_metadata(response, generation);
    assert_eq!(response.total_hits, case.df(), "exact total");
    assert_eq!(response.hits.len(), expected_keys.len(), "page size");
    for (hit, key) in response.hits.iter().zip(expected_keys.iter()) {
        assert_eq!(hit.key.as_str(), key, "ordered identity");
        assert_eq!(hit.fields, case.expected_fields(key), "complete projection");
        if scored {
            let (tf, dl) = case.tf_dl(key);
            let expected = bm25_oracle(tf, dl, case.df(), case.n(), case.total_length());
            let score = hit.score.expect("scored hit");
            assert_eq!(score.to_bits(), expected.to_bits(), "{key} score bits");
        } else {
            assert_eq!(hit.score, None, "{key} NoScores keeps None");
        }
        counts.hit_checks += 1;
    }
}

/// Validate one present continuation token against the response that emitted it.
fn assert_token(
    response: &UnifiedResponse,
    snapshot: &ReaderSnapshot,
    case: ViewCase,
    scored: bool,
    counts: &mut FCounts,
) -> UnifiedCursor {
    let cursor = response
        .next_cursor
        .clone()
        .expect("present continuation token");
    assert_eq!(cursor.snapshot_binding(), snapshot.binding_id());
    let last = response.hits.last().expect("non-empty page");
    assert_eq!(cursor.last_key().as_str(), last.key.as_str());
    assert_eq!(
        cursor.last_sort_values(),
        &[quervant_core::search::SortValue::Value(
            FieldValue::Keyword(rank_for(
                last.key
                    .as_str()
                    .strip_prefix("doc-")
                    .expect("key")
                    .parse()
                    .expect("digits")
            ))
        )]
    );
    // The request sorts by `rank`, not by relevance, so the cursor never carries
    // a bound score even when the hits are scored.
    assert_eq!(
        cursor.last_score(),
        None,
        "rank-sorted cursor binds no score"
    );
    let _ = (scored, case);
    counts.token_checks += 1;
    cursor
}

/// Verify one present token without re-deriving the sort value (used for the
/// repeated identical request, where the cursor must be byte-identical).
fn assert_token_equals(token: Option<&UnifiedCursor>, other: Option<&UnifiedCursor>) {
    assert_eq!(
        token.map(UnifiedCursor::snapshot_binding),
        other.map(UnifiedCursor::snapshot_binding)
    );
    assert_eq!(
        token.map(|cursor| cursor.last_key().as_str().to_owned()),
        other.map(|cursor| cursor.last_key().as_str().to_owned())
    );
    assert_eq!(
        token.map(UnifiedCursor::last_sort_values),
        other.map(UnifiedCursor::last_sort_values)
    );
    assert_eq!(
        token
            .map(UnifiedCursor::last_score)
            .map(|score| score.map(f64::to_bits)),
        other
            .map(UnifiedCursor::last_score)
            .map(|score| score.map(f64::to_bits))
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

/// The frozen twelve-request bundle (V01–V12) plus the E01 capability rejection.
///
/// Returns the responses in request order; the caller may replay them to prove a
/// held PIT is unchanged.
pub fn verify_view(
    snapshot: &ReaderSnapshot,
    schema: &Schema,
    case: ViewCase,
    generation: u64,
    counts: &mut FCounts,
) -> Vec<UnifiedResponse> {
    verify_view_with_hook(snapshot, schema, case, generation, counts, |_| {})
}

/// The same frozen bundle with observable phase boundaries.
///
/// The hook is called with `"after_v01"` and `"after_v02"` so the real-boundary
/// suites can measure the production segment provider immediately around the
/// repeated V02 request without splitting the oracle.
pub fn verify_view_with_hook(
    snapshot: &ReaderSnapshot,
    schema: &Schema,
    case: ViewCase,
    generation: u64,
    counts: &mut FCounts,
    mut hook: impl FnMut(&str),
) -> Vec<UnifiedResponse> {
    let keys = case.ascending_keys();
    let mut responses = Vec::new();

    // V01: positional Legacy, ascending rank, K10, full four-field projection.
    let v01 = search(snapshot, schema, "p", QueryDemand::Legacy, 10, None).expect("V01");
    assert_page(&v01, case, generation, &keys[..10], true, counts);
    let v01_token = assert_token(&v01, snapshot, case, true, counts);
    responses.push(v01);
    hook("after_v01");

    // V02: exact repeat; the complete response and the token are identical.
    let v02 = search(snapshot, schema, "p", QueryDemand::Legacy, 10, None).expect("V02");
    assert_page(&v02, case, generation, &keys[..10], true, counts);
    let v02_token = v02.next_cursor.clone().expect("V02 token");
    assert_token_equals(Some(&v02_token), Some(&v01_token));
    counts.token_checks += 1;
    assert_eq!(v02, responses[0], "V02 repeats V01 exactly");
    responses.push(v02);
    hook("after_v02");

    // V03: positional NoScores.
    let v03 = search(snapshot, schema, "p", QueryDemand::NoScores, 10, None).expect("V03");
    assert_page(&v03, case, generation, &keys[..10], false, counts);
    assert_token(&v03, snapshot, case, false, counts);
    responses.push(v03);

    // V04: frequency Legacy with exact score bits.
    let v04 = search(snapshot, schema, "f", QueryDemand::Legacy, 10, None).expect("V04");
    assert_page(&v04, case, generation, &keys[..10], true, counts);
    assert_token(&v04, snapshot, case, true, counts);
    responses.push(v04);

    // V05: frequency NoScores.
    let v05 = search(snapshot, schema, "f", QueryDemand::NoScores, 10, None).expect("V05");
    assert_page(&v05, case, generation, &keys[..10], false, counts);
    assert_token(&v05, snapshot, case, false, counts);
    responses.push(v05);

    // V06: true Docs NoScores keeps the generic Top-K path.
    let v06 = search(snapshot, schema, "d", QueryDemand::NoScores, 10, None).expect("V06");
    assert_page(&v06, case, generation, &keys[..10], false, counts);
    assert_token(&v06, snapshot, case, false, counts);
    responses.push(v06);

    // V07–V09: exact CountOnly totals on p, f and d.
    for field in ["p", "f", "d"] {
        let response = count_only(snapshot, schema, field);
        assert_metadata(&response, generation);
        assert_eq!(response.total_hits, case.df(), "{field} count");
        responses.push(response);
    }
    counts.successful_searches += 9;

    // V10: positional Legacy ascending rank K100 first page.
    let v10 = search(snapshot, schema, "p", QueryDemand::Legacy, 100, None).expect("V10");
    assert_page(&v10, case, generation, &keys[..100], true, counts);
    let v10_token = assert_token(&v10, snapshot, case, true, counts);
    responses.push(v10);

    // V11: the existing generic continuation path, second page.
    let v11 = search(
        snapshot,
        schema,
        "p",
        QueryDemand::Legacy,
        100,
        Some(v10_token),
    )
    .expect("V11");
    assert_page(&v11, case, generation, &keys[100..200], true, counts);
    let v11_token = assert_token(&v11, snapshot, case, true, counts);
    responses.push(v11);

    // V12: the final page (57 for G1, 53 for the mutated/compacted views).
    let v12 = search(
        snapshot,
        schema,
        "p",
        QueryDemand::Legacy,
        100,
        Some(v11_token),
    )
    .expect("V12");
    assert_page(&v12, case, generation, &keys[200..], true, counts);
    assert!(
        v12.next_cursor.is_none(),
        "V12 is terminal: no continuation token"
    );
    responses.push(v12);
    counts.successful_searches += 3;

    // E01: the exact existing Docs Legacy capability error.
    match search(snapshot, schema, "d", QueryDemand::Legacy, 10, None) {
        Err(SearchError::Query(QueryError::InvalidQuery(
            InvalidQueryReason::UnsupportedPostingsDetail {
                field,
                required,
                available,
            },
        ))) => {
            assert_eq!(field, "d");
            assert_eq!(required, PostingsDetail::DocsAndFreqs);
            assert_eq!(available, PostingsDetail::Docs);
            counts.capability_errors += 1;
        }
        other => panic!("E01: expected the Docs Legacy capability error, got {other:?}"),
    }

    assert_eq!(responses.len(), 12, "V01–V12");
    responses
}

/// Apply one saved token to one request and require `CursorPitMismatch`.
pub fn expect_stale_token(
    snapshot: &ReaderSnapshot,
    schema: &Schema,
    token: UnifiedCursor,
    counts: &mut FCounts,
) {
    let registry = registry();
    let searcher = UnifiedSearcher::new(snapshot, schema, &registry, SearchLimits::default());
    let request = UnifiedRequest {
        demand: QueryDemand::Legacy,
        sort: rank_sort(),
        projection: projection(),
        after: Some(token),
        ..UnifiedRequest::new(term("p"), TopK { limit: 10 })
    };
    match searcher.search(&request, &Budgets::new(), &CancellationFlag::new()) {
        Err(SearchError::Query(QueryError::InvalidQuery(
            InvalidQueryReason::CursorPitMismatch,
        ))) => counts.stale_errors += 1,
        other => panic!("stale token must be CursorPitMismatch, got {other:?}"),
    }
}

/// The frozen per-view counters: 12 successes, 317 hit checks (G1) or 313 (G2),
/// 8 token checks and 1 capability error.
pub fn assert_view_counts(case: ViewCase, counts: &FCounts) {
    let (hits, total) = match case {
        ViewCase::G1 => (317u64, 257u64),
        ViewCase::G2 => (313, 253),
    };
    assert_eq!(total, case.df());
    assert_eq!(counts.successful_searches, 12, "{case:?} successes");
    assert_eq!(counts.hit_checks, hits, "{case:?} complete hit checks");
    assert_eq!(counts.token_checks, 8, "{case:?} token checks");
    assert_eq!(counts.capability_errors, 1, "{case:?} capability errors");
}

// The following are `cfg(test)`-free helpers used by the crate-level library
// bodies; they are not referenced by the integration binaries.
