//! PERF-07-E shared real-boundary fixture (used only by I01 and RF01).
//!
//! Fixture V: three lexical fields with different declared postings detail and
//! one stored+columnar numeric field used for explicit ordering. Every helper
//! here is a literal oracle: memberships, totals, positions and scores come from
//! the fixed tables below, never from decoded production output.

#![allow(dead_code)]

use quervant_core::analysis::{AnalyzerRegistry, NeverCancel};
use quervant_core::contract::budget::Budgets;
use quervant_core::contract::document::{Cardinality, Document, DocumentKey, FieldValues};
use quervant_core::contract::result::{
    Projection, QueryDemand, Sort, SortDirection, SortField, TopK,
};
use quervant_core::contract::schema::{FieldDefinition, FieldOptions, PostingsDetail, Schema};
use quervant_core::contract::value::{FieldType, FieldValue};
use quervant_core::index::ReaderSnapshot;
use quervant_core::search::{
    SearchError, SearchLimits, UnifiedRequest, UnifiedResponse, UnifiedSearcher,
};

/// The fixture-V schema: d=Docs, f=DocsAndFreqs, p=Positions, n stored+columnar.
pub fn schema() -> Schema {
    Schema::new(
        vec![
            FieldDefinition::new(
                "d",
                FieldType::Text,
                Cardinality::Single,
                FieldOptions::new(true, true, false),
            )
            .with_analyzer("standard_folded")
            .with_postings_detail(PostingsDetail::Docs),
            FieldDefinition::new(
                "f",
                FieldType::Text,
                Cardinality::Single,
                FieldOptions::new(true, true, false),
            )
            .with_analyzer("standard_folded")
            .with_postings_detail(PostingsDetail::DocsAndFreqs),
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
                FieldOptions::new(false, true, true),
            ),
        ],
        None,
    )
    .expect("fixture V schema")
}

/// One fixture-V document with identical text in d/f/p and a numeric value.
pub fn document(key_value: &str, text: &str, n: i64) -> Document {
    let mut document = Document::new(DocumentKey::new(key_value).expect("key"));
    for field in ["d", "f", "p"] {
        document
            .insert(
                field,
                FieldValues::Single(FieldValue::Text(text.to_owned())),
            )
            .expect("lexical");
    }
    document
        .insert("n", FieldValues::Single(FieldValue::I64(n)))
        .expect("n");
    document
}

/// Which committed view the oracle describes.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ViewCase {
    G1,
    EffectiveG2,
}

/// Observed request counters for one bundle.
#[derive(Default, Debug, PartialEq, Eq)]
pub struct Counts {
    pub successful_searches: u64,
    pub per_hit_checks: u64,
    pub cursor_checks: u64,
    pub capability_errors: u64,
    pub stale_errors: u64,
}

/// The independent BM25 expression (same order as the reviewed formula).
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

fn numeric_sort() -> Sort {
    Sort::new(vec![SortField::new("n", SortDirection::Asc)])
}

fn projection() -> Projection {
    Projection::Fields(vec![
        "d".to_owned(),
        "f".to_owned(),
        "p".to_owned(),
        "n".to_owned(),
    ])
}

fn search(
    snapshot: &ReaderSnapshot,
    schema: &Schema,
    query: quervant_core::contract::query::Query,
    demand: QueryDemand,
    limit: usize,
    after: Option<quervant_core::search::UnifiedCursor>,
) -> Result<UnifiedResponse, SearchError> {
    let registry = registry();
    let searcher = UnifiedSearcher::new(snapshot, schema, &registry, SearchLimits::default());
    searcher.search(
        &UnifiedRequest {
            demand,
            sort: numeric_sort(),
            projection: projection(),
            after,
            ..UnifiedRequest::new(query, TopK { limit })
        },
        &Budgets::new(),
        &NeverCancel,
    )
}

fn term(field: &str, value: &str) -> quervant_core::contract::query::Query {
    quervant_core::contract::query::Query::Term {
        field: field.to_owned(),
        value: FieldValue::Text(value.to_owned()),
    }
}

fn expected_text_row(text: &str, n: i64) -> Vec<(String, FieldValues)> {
    vec![
        (
            "d".to_owned(),
            FieldValues::Single(FieldValue::Text(text.to_owned())),
        ),
        (
            "f".to_owned(),
            FieldValues::Single(FieldValue::Text(text.to_owned())),
        ),
        (
            "p".to_owned(),
            FieldValues::Single(FieldValue::Text(text.to_owned())),
        ),
        ("n".to_owned(), FieldValues::Single(FieldValue::I64(n))),
    ]
}

/// Literal per-key fixture values.
fn literal_row(key: &str, case: ViewCase) -> (String, i64) {
    match (case, key) {
        (ViewCase::G1, "a") => ("alpha beta".to_owned(), 10),
        (ViewCase::G1, "b") => ("alpha alpha".to_owned(), 20),
        (ViewCase::G1, "c") => ("beta gamma".to_owned(), 30),
        (ViewCase::EffectiveG2, "b") => ("gamma beta".to_owned(), 5),
        (ViewCase::EffectiveG2, "c") => ("beta gamma".to_owned(), 30),
        (ViewCase::EffectiveG2, "d") => ("alpha beta alpha".to_owned(), 15),
        _ => panic!("no literal row for {key} in {case:?}"),
    }
}

/// The complete Docs alpha walk for one view (K1 until no continuation token).
///
/// Returns the responses in request order; each response is one successful
/// search, each hit is one complete hit check and each returned token is one
/// cursor check.
pub fn walk_docs_alpha(
    snapshot: &ReaderSnapshot,
    schema: &Schema,
    case: ViewCase,
    expected_generation: u64,
    counts: &mut Counts,
) -> Vec<UnifiedResponse> {
    let expected: Vec<&str> = match case {
        ViewCase::G1 => vec!["a", "b"],
        ViewCase::EffectiveG2 => vec!["d"],
    };
    let mut responses = Vec::new();
    let mut after = None;
    for (index, expected_key) in expected.iter().enumerate() {
        let response = search(
            snapshot,
            schema,
            term("d", "alpha"),
            QueryDemand::NoScores,
            1,
            after.take(),
        )
        .expect("docs alpha page");
        assert_response_metadata(&response, expected_generation);
        counts.successful_searches += 1;
        assert_eq!(response.total_hits, expected.len() as u64, "walk total");
        assert_eq!(response.hits.len(), 1, "one hit per page");
        let hit = &response.hits[0];
        assert_eq!(hit.key.as_str(), *expected_key, "walk key {index}");
        assert_eq!(hit.score, None, "NoScores hit keeps None");
        let (text, n) = literal_row(expected_key, case);
        assert_eq!(hit.fields, expected_text_row(&text, n));
        counts.per_hit_checks += 1;
        if let Some(cursor) = response.next_cursor.clone() {
            assert!(index + 1 < expected.len(), "no token on the final page");
            assert_eq!(cursor.snapshot_binding(), snapshot.binding_id());
            assert_eq!(cursor.last_key().as_str(), *expected_key);
            assert_eq!(
                cursor.last_sort_values(),
                &[quervant_core::search::SortValue::Value(FieldValue::I64(n))]
            );
            assert_eq!(cursor.last_score(), None);
            counts.cursor_checks += 1;
            after = Some(cursor);
        } else {
            assert_eq!(index + 1, expected.len(), "missing continuation token");
        }
        responses.push(response);
    }
    responses
}

fn count_only(
    snapshot: &ReaderSnapshot,
    schema: &Schema,
    query: quervant_core::contract::query::Query,
    expected_generation: u64,
) -> UnifiedResponse {
    let registry = registry();
    let searcher = UnifiedSearcher::new(snapshot, schema, &registry, SearchLimits::default());
    let response = searcher
        .search(
            &UnifiedRequest::count_only(query),
            &Budgets::new(),
            &NeverCancel,
        )
        .expect("count request");
    assert!(response.hits.is_empty(), "CountOnly has no hits");
    assert!(response.next_cursor.is_none(), "CountOnly has no cursor");
    assert!(response.aggregation.is_none(), "no aggregation requested");
    assert_response_metadata(&response, expected_generation);
    response
}

fn assert_response_metadata(response: &UnifiedResponse, expected_generation: u64) {
    assert_eq!(response.generation, Some(expected_generation));
    assert_eq!(response.view_ordinal, 0);
    assert!(response.aggregation.is_none(), "no aggregation requested");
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

/// One capability error with the exact expected field/requirement pair.
fn expect_capability_error(
    result: Result<UnifiedResponse, SearchError>,
    field: &str,
    required: PostingsDetail,
    available: PostingsDetail,
    counts: &mut Counts,
) {
    match result {
        Err(SearchError::Query(quervant_core::contract::error::QueryError::InvalidQuery(
            quervant_core::contract::error::InvalidQueryReason::UnsupportedPostingsDetail {
                field: actual_field,
                required: actual_required,
                available: actual_available,
            },
        ))) => {
            assert_eq!(actual_field, field, "capability field");
            assert_eq!(actual_required, required, "capability requirement");
            assert_eq!(actual_available, available, "capability availability");
            counts.capability_errors += 1;
        }
        other => panic!("{field}: expected the capability error, got {other:?}"),
    }
}

/// The fixed V1–V9 bundle for one committed view.
pub fn verify_view(
    snapshot: &ReaderSnapshot,
    schema: &Schema,
    case: ViewCase,
    expected_generation: u64,
    counts: &mut Counts,
) -> Vec<UnifiedResponse> {
    assert_eq!(snapshot.generation(), Some(expected_generation));
    assert_eq!(snapshot.view_ordinal(), 0);
    let mut responses = Vec::new();
    // V1: the Docs alpha membership walk.
    responses.extend(walk_docs_alpha(
        snapshot,
        schema,
        case,
        expected_generation,
        counts,
    ));
    // V2/V3: canonical count requests.
    let (alpha_total, beta_total) = match case {
        ViewCase::G1 => (2u64, 2),
        ViewCase::EffectiveG2 => (1, 3),
    };
    let alpha = count_only(snapshot, schema, term("d", "alpha"), expected_generation);
    assert_eq!(alpha.total_hits, alpha_total);
    responses.push(alpha);
    let beta = count_only(snapshot, schema, term("d", "beta"), expected_generation);
    assert_eq!(beta.total_hits, beta_total);
    responses.push(beta);
    counts.successful_searches += 2;
    // V4/V5: legacy scored frequency and positional fields.
    let (n_count, total_length, alpha_df) = match case {
        ViewCase::G1 => (3u64, 6u64, 2u64),
        ViewCase::EffectiveG2 => (3, 7, 1),
    };
    let scored_rows: Vec<(&str, u64, u64)> = match case {
        ViewCase::G1 => vec![("a", 1, 2), ("b", 2, 2)],
        ViewCase::EffectiveG2 => vec![("d", 2, 3)],
    };
    let mut f_bits = Vec::new();
    for field in ["f", "p"] {
        let response = search(
            snapshot,
            schema,
            term(field, "alpha"),
            QueryDemand::Legacy,
            2,
            None,
        )
        .expect("legacy scored");
        assert_response_metadata(&response, expected_generation);
        assert!(response.next_cursor.is_none());
        counts.successful_searches += 1;
        assert_eq!(response.total_hits, alpha_df, "{field} alpha df");
        assert_eq!(response.hits.len(), scored_rows.len(), "{field} hits");
        for (hit, (expected_key, tf, dl)) in response.hits.iter().zip(scored_rows.iter()) {
            assert_eq!(hit.key.as_str(), *expected_key, "{field} order");
            let (text, n) = literal_row(expected_key, case);
            assert_eq!(hit.fields, expected_text_row(&text, n));
            let expected = bm25_oracle(*tf, *dl, alpha_df, n_count, total_length);
            let score = hit.score.expect("scored hit");
            assert_eq!(score.to_bits(), expected.to_bits(), "{field} score bits");
            if field == "f" {
                f_bits.push(score.to_bits());
            } else {
                assert_eq!(
                    score.to_bits(),
                    f_bits[response.hits.iter().position(|h| h.key == hit.key).unwrap()],
                    "f/p score bit equality"
                );
            }
            counts.per_hit_checks += 1;
        }
        responses.push(response);
    }
    // V6: positional phrase membership.
    let phrase = quervant_core::contract::query::Query::Phrase {
        field: "p".to_owned(),
        terms: vec!["alpha".to_owned(), "beta".to_owned()],
    };
    let response = search(snapshot, schema, phrase, QueryDemand::NoScores, 2, None)
        .expect("phrase membership");
    counts.successful_searches += 1;
    let expected_phrase: &str = match case {
        ViewCase::G1 => "a",
        ViewCase::EffectiveG2 => "d",
    };
    assert_response_metadata(&response, expected_generation);
    assert!(response.next_cursor.is_none());
    assert_eq!(response.total_hits, 1, "phrase total");
    assert_eq!(response.hits.len(), 1, "complete phrase hit vector");
    assert_eq!(response.hits[0].key.as_str(), expected_phrase);
    let (text, n) = literal_row(expected_phrase, case);
    assert_eq!(response.hits[0].fields, expected_text_row(&text, n));
    assert_eq!(response.hits[0].score, None);
    counts.per_hit_checks += 1;
    responses.push(response);
    // V7–V9: exact capability errors.
    expect_capability_error(
        search(
            snapshot,
            schema,
            term("d", "alpha"),
            QueryDemand::Legacy,
            2,
            None,
        ),
        "d",
        PostingsDetail::DocsAndFreqs,
        PostingsDetail::Docs,
        counts,
    );
    for field in ["f", "d"] {
        let available = if field == "f" {
            PostingsDetail::DocsAndFreqs
        } else {
            PostingsDetail::Docs
        };
        expect_capability_error(
            search(
                snapshot,
                schema,
                quervant_core::contract::query::Query::Phrase {
                    field: field.to_owned(),
                    terms: vec!["alpha".to_owned(), "beta".to_owned()],
                },
                QueryDemand::NoScores,
                2,
                None,
            ),
            field,
            PostingsDetail::Positions,
            available,
            counts,
        );
    }
    assert_eq!(responses.len(), if case == ViewCase::G1 { 7 } else { 6 });
    responses
}
