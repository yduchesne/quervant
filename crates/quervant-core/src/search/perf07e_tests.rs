//! PERF-07-E public query-matrix bodies (Q01, Q02, Q05, Q07, Q08).

use std::sync::Arc;

use crate::analysis::{AnalyzerRegistry, NeverCancel};
use crate::contract::document::{Cardinality, Document, DocumentKey, FieldValues};
use crate::contract::schema::{FieldDefinition, FieldOptions, PostingsDetail, Schema};
use crate::contract::value::{FieldType, FieldValue};
use crate::contract::{
    Budgets, Projection, Query, QueryDemand, Sort, SortDirection, SortField, TopK,
};
use crate::index::{Index, IndexWriter};
use crate::search::{SearchLimits, UnifiedRequest, UnifiedResponse, UnifiedSearcher};
use crate::storage::{Directory, MemoryDirectory};

/// Canonical field order for the unit corpus: d0, f1, n2, p3.
fn unit_schema() -> Schema {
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
                "n",
                FieldType::I64,
                Cardinality::Single,
                FieldOptions::new(false, true, true),
            ),
            FieldDefinition::new(
                "p",
                FieldType::Text,
                Cardinality::Multi,
                FieldOptions::new(true, true, false),
            )
            .with_analyzer("standard_folded")
            .with_postings_detail(PostingsDetail::Positions),
        ],
        None,
    )
    .expect("unit schema")
}

fn registry() -> AnalyzerRegistry {
    AnalyzerRegistry::builtin()
}

fn key(value: &str) -> DocumentKey {
    DocumentKey::new(value).expect("key")
}

/// One unit-corpus document; `None` means Absent and `Some(&[])` means Empty.
fn unit_document(key_value: &str, values: Option<&[&str]>, n: i64) -> Document {
    let mut document = Document::new(key(key_value));
    for field in ["d", "f", "p"] {
        let state = match values {
            None => FieldValues::Absent,
            Some([]) => FieldValues::Empty,
            Some(items) => FieldValues::Multi(
                items
                    .iter()
                    .map(|item| FieldValue::Text((*item).to_owned()))
                    .collect(),
            ),
        };
        document.insert(field, state).expect("lexical");
    }
    document
        .insert("n", FieldValues::Single(FieldValue::I64(n)))
        .expect("n");
    document
}

/// Build and commit the six-document unit corpus.
fn unit_index() -> (Arc<dyn Directory>, IndexWriter) {
    let directory: Arc<dyn Directory> = Arc::new(MemoryDirectory::new());
    let index = Index::create(Arc::clone(&directory), unit_schema(), registry()).expect("create");
    let mut writer = index.writer().expect("writer");
    for document in [
        unit_document("a", Some(&["alpha alpha beta"]), 30),
        unit_document("b", Some(&["alpha gamma"]), 10),
        unit_document("c", Some(&["beta gamma gamma"]), 20),
        unit_document("d", Some(&["alpha beta", "gamma alpha"]), 10),
        unit_document("e", None, 40),
        unit_document("f", Some(&[]), 50),
    ] {
        writer.insert(document).expect("insert");
    }
    let outcome = writer.commit().expect("commit");
    assert_eq!((outcome.generation, outcome.documents), (1, 6));
    (directory, writer)
}

fn numeric_sort() -> Sort {
    Sort::new(vec![SortField::new("n", SortDirection::Asc)])
}

fn fields_projection() -> Projection {
    Projection::Fields(vec![
        "d".to_owned(),
        "f".to_owned(),
        "n".to_owned(),
        "p".to_owned(),
    ])
}

/// The independent BM25 contribution for explicit corpus statistics.
fn bm25_with(tf: u64, dl: u64, n: u64, df: u64, total_length: u64) -> f64 {
    let n = n as f64;
    let df = df as f64;
    let total_length = total_length as f64;
    let avgdl = total_length / n;
    let idf = (1.0_f64 + (n - df + 0.5) / (df + 0.5)).ln();
    let tf = tf as f64;
    let dl = dl as f64;
    0.0_f64 + (idf * (tf * (1.2 + 1.0)) / (tf + 1.2 * (1.0 - 0.75 + 0.75 * dl / avgdl)))
}

/// The independent BM25 contribution for the six-document unit corpus.
fn bm25(tf: u64, dl: u64) -> f64 {
    bm25_with(tf, dl, 6, 3, 12)
}

fn search(
    snapshot: &crate::index::ReaderSnapshot,
    request: UnifiedRequest,
) -> crate::search::SearchResult<UnifiedResponse> {
    let registry = registry();
    let schema = unit_schema();
    let searcher = UnifiedSearcher::new(snapshot, &schema, &registry, SearchLimits::default());
    observed_search(&searcher, &request)
}

fn reset_score_activity() {
    crate::search::score::perf07d_observation::reset();
    crate::search::score::idf_observation::reset();
    crate::search::score::c3_score_observation::reset();
    crate::search::execute::test_observation::reset_scorer_calls();
}

fn assert_no_score_activity() {
    assert_eq!(
        crate::search::score::perf07d_observation::score_activity(),
        (0, 0, 0, 0, 0, 0, 0)
    );
    assert_eq!(
        crate::search::execute::test_observation::generic_scorer_calls(),
        0
    );
    assert_eq!(
        crate::search::execute::test_observation::single_term_scorer_calls(),
        0
    );
}

/// Reset after fixture construction, and observe the real request before any
/// helper performs another request or prepares an expected score.
fn observed_search(
    searcher: &UnifiedSearcher<'_>,
    request: &UnifiedRequest,
) -> crate::search::SearchResult<UnifiedResponse> {
    let _scope = crate::search::score::perf07d_observation::Scope::new();
    reset_score_activity();
    let result = searcher.search(request, &Budgets::new(), &NeverCancel);
    if request.demand != QueryDemand::Legacy {
        assert_no_score_activity();
    }
    result
}

fn unit_request(query: Query, demand: QueryDemand) -> UnifiedRequest {
    if demand == QueryDemand::CountOnly {
        UnifiedRequest::count_only(query)
    } else {
        UnifiedRequest {
            demand,
            sort: numeric_sort(),
            projection: fields_projection(),
            ..UnifiedRequest::new(query, TopK { limit: 10 })
        }
    }
}

/// Literal originals, independent of every search, reader and encoder result.
fn unit_fields(key_value: &str, n_override: Option<i64>) -> Vec<(String, FieldValues)> {
    let (lexical, n) = match key_value {
        "a" => (
            FieldValues::Multi(vec![FieldValue::Text("alpha alpha beta".to_owned())]),
            30,
        ),
        "b" => (
            FieldValues::Multi(vec![FieldValue::Text("alpha gamma".to_owned())]),
            10,
        ),
        "c" => (
            FieldValues::Multi(vec![FieldValue::Text("beta gamma gamma".to_owned())]),
            20,
        ),
        "d" => (
            FieldValues::Multi(vec![
                FieldValue::Text("alpha beta".to_owned()),
                FieldValue::Text("gamma alpha".to_owned()),
            ]),
            10,
        ),
        "e" => (FieldValues::Absent, 40),
        "f" => (FieldValues::Empty, 50),
        other => panic!("unexpected unit key {other}"),
    };
    vec![
        ("d".to_owned(), lexical.clone()),
        ("f".to_owned(), lexical.clone()),
        (
            "n".to_owned(),
            FieldValues::Single(FieldValue::I64(n_override.unwrap_or(n))),
        ),
        ("p".to_owned(), lexical),
    ]
}

fn assert_response_metadata(
    response: &UnifiedResponse,
    total: u64,
    generation: Option<u64>,
    view: u64,
) {
    assert_eq!(response.total_hits, total);
    assert_eq!(response.generation, generation);
    assert_eq!(response.view_ordinal, view);
    assert!(response.aggregation.is_none());
}

fn assert_unit_hits(response: &UnifiedResponse, keys: &[&str], scores: &[Option<f64>]) {
    assert_eq!(hit_keys(response), keys);
    assert_eq!(response.hits.len(), scores.len());
    for ((hit, key_value), score) in response.hits.iter().zip(keys).zip(scores) {
        assert_eq!(
            hit.fields,
            unit_fields(key_value, None),
            "{key_value} fields"
        );
        assert_eq!(
            hit.score.map(f64::to_bits),
            score.map(f64::to_bits),
            "{key_value} score"
        );
    }
}

fn assert_unit_response(
    response: &UnifiedResponse,
    keys: &[&str],
    scores: &[Option<f64>],
    total: u64,
    generation: Option<u64>,
    view: u64,
) {
    assert_response_metadata(response, total, generation, view);
    assert_unit_hits(response, keys, scores);
    assert!(response.next_cursor.is_none());
}

fn assert_count_response(
    response: &UnifiedResponse,
    total: u64,
    generation: Option<u64>,
    view: u64,
) {
    assert_response_metadata(response, total, generation, view);
    assert!(response.hits.is_empty());
    assert!(response.next_cursor.is_none());
}

fn hit_keys(response: &UnifiedResponse) -> Vec<&str> {
    response.hits.iter().map(|hit| hit.key.as_str()).collect()
}

#[test]
fn perf07e_q01_request_operator_detail_matrix() {
    let (_directory, writer) = unit_index();
    let snapshot = writer.reader();
    assert_eq!(
        (snapshot.generation(), snapshot.view_ordinal()),
        (Some(1), 0)
    );

    // Exactly the five prescribed operators, three fields and three demands.
    let operators = [
        Query::Term {
            field: String::new(),
            value: FieldValue::Text("alpha".to_owned()),
        },
        Query::Prefix {
            field: String::new(),
            prefix: "al".to_owned(),
        },
        Query::Glob {
            field: String::new(),
            pattern: "a*ha".to_owned(),
        },
        Query::Regex {
            field: String::new(),
            pattern: "a(lpha)".to_owned(),
        },
        Query::Fuzzy {
            field: String::new(),
            value: "alphi".to_owned(),
            max_edits: 1,
            transpositions: false,
        },
    ];
    for template in operators {
        for field in ["d", "f", "p"] {
            let mut query = template.clone();
            match &mut query {
                Query::Term { field: target, .. }
                | Query::Prefix { field: target, .. }
                | Query::Glob { field: target, .. }
                | Query::Regex { field: target, .. }
                | Query::Fuzzy { field: target, .. } => *target = field.to_owned(),
                _ => unreachable!(),
            }
            for demand in [
                QueryDemand::Legacy,
                QueryDemand::NoScores,
                QueryDemand::CountOnly,
            ] {
                let result = search(&snapshot, unit_request(query.clone(), demand));
                if field == "d" && demand == QueryDemand::Legacy {
                    expect_detail_rejection(
                        result,
                        "d",
                        PostingsDetail::DocsAndFreqs,
                        PostingsDetail::Docs,
                    );
                } else {
                    let response =
                        result.unwrap_or_else(|error| panic!("{query:?}/{demand:?}: {error:?}"));
                    if demand == QueryDemand::CountOnly {
                        assert_count_response(&response, 3, Some(1), 0);
                    } else {
                        let scores = if demand == QueryDemand::Legacy {
                            [Some(bm25(1, 2)), Some(bm25(2, 4)), Some(bm25(2, 3))]
                        } else {
                            [None, None, None]
                        };
                        assert_unit_response(&response, &["b", "d", "a"], &scores, 3, Some(1), 0);
                    }
                }
            }
        }
    }

    // Absent Terms retain the declaration requirement, including Legacy Docs.
    assert_empty_term_matrix(&snapshot, &unit_schema(), "absent", Some(1));

    // Every populated phrase executes all three demands; both reduced fields
    // reject the same literal phrase before data-dependent evaluation.
    for (terms, keys, scores) in [
        (
            vec!["alpha", "beta"],
            vec!["d", "a"],
            vec![bm25(2, 4) + bm25(1, 4), bm25(2, 3) + bm25(1, 3)],
        ),
        (
            vec!["beta", "gamma"],
            vec!["c"],
            vec![bm25(1, 3) + bm25(2, 3)],
        ),
        (vec!["alpha", "alpha"], vec!["a"], vec![bm25(2, 3)]),
        (
            vec!["alpha"],
            vec!["b", "d", "a"],
            vec![bm25(1, 2), bm25(2, 4), bm25(2, 3)],
        ),
    ] {
        for field in ["d", "f", "p"] {
            let query = Query::Phrase {
                field: field.to_owned(),
                terms: terms.iter().map(|term| (*term).to_owned()).collect(),
            };
            for demand in [
                QueryDemand::Legacy,
                QueryDemand::NoScores,
                QueryDemand::CountOnly,
            ] {
                let result = search(&snapshot, unit_request(query.clone(), demand));
                if field != "p" {
                    expect_detail_rejection(
                        result,
                        field,
                        PostingsDetail::Positions,
                        detail_for(field),
                    );
                } else {
                    let response = result.expect("supported Positions phrase");
                    if demand == QueryDemand::CountOnly {
                        assert_count_response(&response, keys.len() as u64, Some(1), 0);
                    } else {
                        let expected_scores: Vec<Option<f64>> = scores
                            .iter()
                            .map(|score| {
                                if demand == QueryDemand::Legacy {
                                    Some(*score)
                                } else {
                                    None
                                }
                            })
                            .collect();
                        assert_unit_response(
                            &response,
                            &keys,
                            &expected_scores,
                            keys.len() as u64,
                            Some(1),
                            0,
                        );
                    }
                }
            }
        }
    }

    let empty_directory: Arc<dyn Directory> = Arc::new(MemoryDirectory::new());
    let empty_index = Index::create(Arc::clone(&empty_directory), unit_schema(), registry())
        .expect("empty index");
    let empty_snapshot = empty_index.snapshot();
    assert_eq!(
        (
            empty_snapshot.segment_count(),
            empty_snapshot.generation(),
            empty_snapshot.view_ordinal()
        ),
        (0, None, 0)
    );
    assert_empty_term_matrix(&empty_snapshot, &unit_schema(), "alpha", None);
    assert_empty_phrase_matrix(&empty_snapshot, &unit_schema(), &["alpha", "beta"], None);

    assert_zero_token_leaf();
    assert_deleted_matches_matrix();
}

fn detail_for(field: &str) -> PostingsDetail {
    match field {
        "d" => PostingsDetail::Docs,
        "f" => PostingsDetail::DocsAndFreqs,
        "p" => PostingsDetail::Positions,
        other => panic!("unexpected detail field {other}"),
    }
}

/// The same complete nine-row declaration/data-independent Term matrix is used
/// for absent, genuinely empty, zero-analyzed-token and deleted-match states.
fn assert_empty_term_matrix(
    snapshot: &crate::index::ReaderSnapshot,
    schema: &Schema,
    value: &str,
    generation: Option<u64>,
) {
    let registry = registry();
    let searcher = UnifiedSearcher::new(snapshot, schema, &registry, SearchLimits::default());
    for field in ["d", "f", "p"] {
        for demand in [
            QueryDemand::Legacy,
            QueryDemand::NoScores,
            QueryDemand::CountOnly,
        ] {
            let result = observed_search(&searcher, &unit_request(term(field, value), demand));
            if field == "d" && demand == QueryDemand::Legacy {
                expect_detail_rejection(
                    result,
                    "d",
                    PostingsDetail::DocsAndFreqs,
                    PostingsDetail::Docs,
                );
            } else {
                assert_count_response(&result.expect("empty Term result"), 0, generation, 0);
            }
        }
    }
}

fn assert_empty_phrase_matrix(
    snapshot: &crate::index::ReaderSnapshot,
    schema: &Schema,
    terms: &[&str],
    generation: Option<u64>,
) {
    let registry = registry();
    let searcher = UnifiedSearcher::new(snapshot, schema, &registry, SearchLimits::default());
    for field in ["d", "f", "p"] {
        let query = Query::Phrase {
            field: field.to_owned(),
            terms: terms.iter().map(|term| (*term).to_owned()).collect(),
        };
        for demand in [
            QueryDemand::Legacy,
            QueryDemand::NoScores,
            QueryDemand::CountOnly,
        ] {
            let result = observed_search(&searcher, &unit_request(query.clone(), demand));
            if field != "p" {
                expect_detail_rejection(
                    result,
                    field,
                    PostingsDetail::Positions,
                    detail_for(field),
                );
            } else {
                assert_count_response(
                    &result.expect("empty Positions phrase result"),
                    0,
                    generation,
                    0,
                );
            }
        }
    }
}

/// The english analyzer removes "the" while retaining its explicit field id.
fn assert_zero_token_leaf() {
    let schema = Schema::new(
        vec![
            FieldDefinition::new(
                "d",
                FieldType::Text,
                Cardinality::Multi,
                FieldOptions::new(true, true, false),
            )
            .with_analyzer("english")
            .with_postings_detail(PostingsDetail::Docs),
            FieldDefinition::new(
                "f",
                FieldType::Text,
                Cardinality::Multi,
                FieldOptions::new(true, true, false),
            )
            .with_analyzer("english")
            .with_postings_detail(PostingsDetail::DocsAndFreqs),
            FieldDefinition::new(
                "n",
                FieldType::I64,
                Cardinality::Single,
                FieldOptions::new(false, true, true),
            ),
            FieldDefinition::new(
                "p",
                FieldType::Text,
                Cardinality::Multi,
                FieldOptions::new(true, true, false),
            )
            .with_analyzer("english")
            .with_postings_detail(PostingsDetail::Positions),
        ],
        None,
    )
    .expect("english schema");
    let directory: Arc<dyn Directory> = Arc::new(MemoryDirectory::new());
    let index = Index::create(Arc::clone(&directory), schema.clone(), registry()).expect("create");
    let mut writer = index.writer().expect("writer");
    writer
        .insert(unit_document("a", Some(&["the quick brown"]), 1))
        .expect("insert");
    writer.commit().expect("commit");
    let snapshot = writer.reader();
    for (field, field_id) in [("d", 0), ("f", 1), ("p", 3)] {
        for query in [
            term(field, "the"),
            Query::Phrase {
                field: field.to_owned(),
                terms: vec!["the".to_owned()],
            },
        ] {
            let compiled = crate::search::plan::compile(
                &query,
                &schema,
                &registry(),
                &SearchLimits::default(),
                &crate::analysis::AnalysisLimits::default(),
                &NeverCancel,
            )
            .expect("real english compilation");
            assert_eq!(compiled.leaves.len(), 1);
            match (&query, &compiled.leaves[0]) {
                (
                    Query::Term { .. },
                    crate::search::plan::CompiledLeaf::Term {
                        field_id: actual,
                        terms,
                    },
                ) => {
                    assert_eq!(*actual, field_id);
                    assert!(
                        terms.is_empty(),
                        "english Term retains an empty analyzed leaf"
                    );
                }
                (
                    Query::Phrase { .. },
                    crate::search::plan::CompiledLeaf::Phrase {
                        field_id: actual,
                        tokens,
                    },
                ) => {
                    assert_eq!(*actual, field_id);
                    assert!(
                        tokens.is_empty(),
                        "english Phrase retains an empty analyzed leaf"
                    );
                }
                other => panic!("unexpected zero-token compilation {other:?}"),
            }
        }
    }
    assert_empty_term_matrix(&snapshot, &schema, "the", Some(1));
    assert_empty_phrase_matrix(&snapshot, &schema, &["the"], Some(1));
}

fn assert_deleted_matches_matrix() {
    let (_directory, mut writer) = unit_index();
    writer
        .delete_keys_for_retention(&[key("a"), key("b"), key("d")], "perf07e-q01")
        .expect("delete alpha matches");
    assert_eq!(writer.commit().expect("commit deletes").generation, 2);
    let snapshot = writer.reader();
    assert_eq!(snapshot.segment_count(), 1, "physical source retained");
    assert_eq!(snapshot.document_count(), 3, "c/e/f remain");
    assert_empty_term_matrix(&snapshot, &unit_schema(), "alpha", Some(2));
    assert_empty_phrase_matrix(&snapshot, &unit_schema(), &["alpha", "beta"], Some(2));
}

// ---------------------------------------------------------------------------
// Q02 — Boolean polarity and typed siblings
// ---------------------------------------------------------------------------

fn term(field: &str, value: &str) -> Query {
    Query::Term {
        field: field.to_owned(),
        value: FieldValue::Text(value.to_owned()),
    }
}

fn keyword_term(field: &str, value: &str) -> Query {
    Query::Term {
        field: field.to_owned(),
        value: FieldValue::Keyword(value.to_owned()),
    }
}

fn run_matrix(
    snapshot: &crate::index::ReaderSnapshot,
    query: Query,
) -> (
    crate::search::SearchResult<UnifiedResponse>,
    crate::search::SearchResult<UnifiedResponse>,
    crate::search::SearchResult<UnifiedResponse>,
) {
    let legacy = search(
        snapshot,
        UnifiedRequest {
            sort: numeric_sort(),
            projection: fields_projection(),
            ..UnifiedRequest::new(query.clone(), TopK { limit: 10 })
        },
    );
    let no_scores = search(
        snapshot,
        UnifiedRequest {
            demand: QueryDemand::NoScores,
            sort: numeric_sort(),
            projection: fields_projection(),
            ..UnifiedRequest::new(query.clone(), TopK { limit: 10 })
        },
    );
    let count = search(snapshot, UnifiedRequest::count_only(query));
    (legacy, no_scores, count)
}

fn expect_detail_rejection(
    result: crate::search::SearchResult<UnifiedResponse>,
    field: &str,
    required: PostingsDetail,
    available: PostingsDetail,
) {
    match result {
        Err(crate::search::SearchError::Query(
            crate::contract::error::QueryError::InvalidQuery(
                crate::contract::error::InvalidQueryReason::UnsupportedPostingsDetail {
                    field: rejected,
                    required: actual_required,
                    available: actual_available,
                },
            ),
        )) => {
            assert_eq!(rejected, field);
            assert_eq!(actual_required, required);
            assert_eq!(actual_available, available);
        }
        other => panic!("{field}: expected a capability rejection, got {other:?}"),
    }
}

#[test]
fn perf07e_q02_boolean_polarity_and_typed_siblings() {
    let (_directory, writer) = unit_index();
    let snapshot = writer.reader();
    // None denotes the exact scored-Docs rejection; Some contains literal
    // Legacy scores, including the distinct None and numeric +0.0 conventions.
    let cases = [
        (
            Query::And(vec![
                term("f", "alpha"),
                Query::Not(Box::new(term("d", "gamma"))),
            ]),
            vec!["a"],
            Some(vec![Some(bm25(2, 3))]),
        ),
        (
            Query::Not(Box::new(term("d", "alpha"))),
            vec!["c", "e", "f"],
            Some(vec![None, None, None]),
        ),
        (
            Query::Or(vec![
                term("p", "beta"),
                Query::Not(Box::new(term("d", "alpha"))),
            ]),
            vec!["d", "c", "a", "e", "f"],
            Some(vec![
                Some(bm25(1, 4)),
                Some(bm25(1, 3)),
                Some(bm25(1, 3)),
                Some(0.0),
                Some(0.0),
            ]),
        ),
        (
            Query::Not(Box::new(Query::Not(Box::new(term("d", "alpha"))))),
            vec!["b", "d", "a"],
            None,
        ),
        (
            Query::Or(vec![Query::MatchAll, term("d", "absent")]),
            vec!["b", "d", "c", "a", "e", "f"],
            None,
        ),
        (
            Query::And(vec![
                term("d", "alpha"),
                Query::Range {
                    field: "n".to_owned(),
                    lower: crate::contract::Bound::Included(FieldValue::I64(10)),
                    upper: crate::contract::Bound::Included(FieldValue::I64(20)),
                },
            ]),
            vec!["b", "d"],
            None,
        ),
    ];
    for (query, keys, legacy_scores) in cases {
        let (legacy, no_scores, count) = run_matrix(&snapshot, query);
        if let Some(scores) = legacy_scores {
            assert_unit_response(
                &legacy.expect("Legacy Boolean"),
                &keys,
                &scores,
                keys.len() as u64,
                Some(1),
                0,
            );
        } else {
            expect_detail_rejection(
                legacy,
                "d",
                PostingsDetail::DocsAndFreqs,
                PostingsDetail::Docs,
            );
        }
        assert_unit_response(
            &no_scores.expect("NoScores Boolean"),
            &keys,
            &vec![None; keys.len()],
            keys.len() as u64,
            Some(1),
            0,
        );
        assert_count_response(
            &count.expect("CountOnly Boolean"),
            keys.len() as u64,
            Some(1),
            0,
        );
    }

    // The direct typed sibling has no lexical scoring, projection, or BM25 API.
    let typed_schema = unit_schema();
    let typed =
        crate::search::TypedSearcher::new(&snapshot, &typed_schema, SearchLimits::default());
    let typed_request = crate::search::TypedSearchRequest {
        query: Query::Range {
            field: "n".to_owned(),
            lower: crate::contract::Bound::Included(FieldValue::I64(10)),
            upper: crate::contract::Bound::Included(FieldValue::I64(20)),
        },
        sort: numeric_sort(),
        top_k: TopK { limit: 10 },
        after: None,
        primary_time_field: None,
    };
    reset_score_activity();
    let typed_response = typed
        .search(&typed_request, &Budgets::new(), &NeverCancel)
        .expect("typed range");
    assert_no_score_activity();
    assert_eq!(
        typed_response
            .hits
            .iter()
            .map(|hit| hit.key.as_str())
            .collect::<Vec<_>>(),
        vec!["b", "d", "c"]
    );
    assert_eq!(typed_response.total_hits, 3);
    assert_eq!(
        (typed_response.generation, typed_response.view_ordinal),
        (Some(1), 0)
    );
    assert!(typed_response.next_cursor.is_none());
    for (hit, n) in typed_response.hits.iter().zip([10, 10, 20]) {
        assert_eq!(
            hit.sort_values,
            vec![crate::search::SortValue::Value(FieldValue::I64(n))]
        );
    }

    let keyword_schema = Schema::new(
        vec![
            FieldDefinition::new(
                "k",
                FieldType::Keyword,
                Cardinality::Single,
                FieldOptions::new(true, true, true),
            )
            .with_normalizer("keyword")
            .with_postings_detail(PostingsDetail::Docs),
            FieldDefinition::new(
                "n",
                FieldType::I64,
                Cardinality::Single,
                FieldOptions::new(false, true, true),
            ),
        ],
        None,
    )
    .expect("keyword schema");
    let directory: Arc<dyn Directory> = Arc::new(MemoryDirectory::new());
    let index =
        Index::create(Arc::clone(&directory), keyword_schema.clone(), registry()).expect("create");
    let mut keyword_writer = index.writer().expect("writer");
    for (key_value, keyword) in [("a", "blue"), ("b", "red"), ("c", "blue")] {
        let mut document = Document::new(key(key_value));
        document
            .insert(
                "k",
                FieldValues::Single(FieldValue::Keyword(keyword.to_owned())),
            )
            .expect("k");
        document
            .insert("n", FieldValues::Single(FieldValue::I64(1)))
            .expect("n");
        keyword_writer.insert(document).expect("insert");
    }
    keyword_writer.commit().expect("commit");
    let keyword_snapshot = keyword_writer.reader();
    let keyword_registry = registry();
    let searcher = UnifiedSearcher::new(
        &keyword_snapshot,
        &keyword_schema,
        &keyword_registry,
        SearchLimits::default(),
    );
    let keyword_request = |query, demand| UnifiedRequest {
        demand,
        sort: Sort::new(vec![SortField::new("k", SortDirection::Asc)]),
        projection: Projection::Fields(vec!["k".to_owned(), "n".to_owned()]),
        ..UnifiedRequest::new(query, TopK { limit: 10 })
    };
    let assert_keyword = |response: &UnifiedResponse, keys: &[&str], value: &str| {
        assert_response_metadata(response, keys.len() as u64, Some(1), 0);
        assert_eq!(hit_keys(response), keys);
        assert!(response.next_cursor.is_none());
        for hit in &response.hits {
            assert_eq!(hit.score, None);
            assert_eq!(
                hit.fields,
                vec![
                    (
                        "k".to_owned(),
                        FieldValues::Single(FieldValue::Keyword(value.to_owned()))
                    ),
                    ("n".to_owned(), FieldValues::Single(FieldValue::I64(1))),
                ]
            );
        }
    };
    for (query, keys, value) in [
        (
            Query::In {
                field: "k".to_owned(),
                values: vec![FieldValue::Keyword("blue".to_owned())],
            },
            vec!["a", "c"],
            "blue",
        ),
        (
            Query::NotIn {
                field: "k".to_owned(),
                values: vec![FieldValue::Keyword("blue".to_owned())],
            },
            vec!["b"],
            "red",
        ),
    ] {
        let response = observed_search(&searcher, &keyword_request(query, QueryDemand::NoScores))
            .expect("typed Keyword membership");
        assert_keyword(&response, &keys, value);
    }

    // One real grouped typed aggregation; per-value searches cannot substitute
    // for exercising grouping. Canonical keys carry tuple/type/state/u16 length.
    let typed_keyword = crate::search::TypedSearcher::new(
        &keyword_snapshot,
        &keyword_schema,
        SearchLimits::default(),
    );
    reset_score_activity();
    let grouped = typed_keyword
        .aggregate(
            &crate::search::AggregateRequest {
                query: Query::MatchAll,
                group_fields: vec!["k".to_owned()],
                time_bucket: None,
                metrics: vec![crate::search::AggregateMetric::Count],
                frequency_top_k: None,
                primary_time_field: None,
            },
            &Budgets::new(),
            &NeverCancel,
        )
        .expect("grouped Keyword count");
    assert_no_score_activity();
    assert_eq!((grouped.generation, grouped.view_ordinal), (Some(1), 0));
    assert_eq!(grouped.groups.len(), 2);
    for (group, value, count, encoded) in [
        (
            &grouped.groups[0],
            "red",
            1,
            vec![1, 2, 2, 3, 0, b'r', b'e', b'd'],
        ),
        (
            &grouped.groups[1],
            "blue",
            2,
            vec![1, 2, 2, 4, 0, b'b', b'l', b'u', b'e'],
        ),
    ] {
        assert_eq!(group.key, encoded);
        assert_eq!(
            group.components,
            vec![crate::search::GroupValue::Value(FieldValue::Keyword(
                value.to_owned()
            ))]
        );
        assert_eq!(
            group.metrics,
            vec![crate::search::MetricValue::Count(count)]
        );
        assert!(group.frequencies.is_none());
    }

    expect_detail_rejection(
        observed_search(
            &searcher,
            &keyword_request(keyword_term("k", "blue"), QueryDemand::Legacy),
        ),
        "k",
        PostingsDetail::DocsAndFreqs,
        PostingsDetail::Docs,
    );
    let lexical = observed_search(
        &searcher,
        &keyword_request(keyword_term("k", "blue"), QueryDemand::NoScores),
    )
    .expect("Keyword lexical membership");
    assert_keyword(&lexical, &["a", "c"], "blue");
    let lexical_count = observed_search(
        &searcher,
        &UnifiedRequest::count_only(keyword_term("k", "blue")),
    )
    .expect("Keyword lexical count");
    assert_count_response(&lexical_count, 2, Some(1), 0);
}

// ---------------------------------------------------------------------------
// Q07 — detail pagination and snapshot binding
// ---------------------------------------------------------------------------

#[test]
fn perf07e_q07_detail_pagination_and_binding() {
    let (directory, writer) = unit_index();
    let snapshot = writer.reader();
    let page = |after: Option<crate::search::UnifiedCursor>, demand: QueryDemand| UnifiedRequest {
        demand,
        sort: numeric_sort(),
        projection: fields_projection(),
        after,
        ..UnifiedRequest::new(term("d", "alpha"), TopK { limit: 1 })
    };
    let assert_page = |response: &UnifiedResponse, expected_key: &str, has_next: bool| {
        assert_response_metadata(response, 3, Some(1), 0);
        assert_unit_hits(response, &[expected_key], &[None]);
        assert_eq!(response.next_cursor.is_some(), has_next);
    };
    let assert_token = |token: &crate::search::UnifiedCursor, binding: u64, expected_key: &str| {
        assert_eq!(token.snapshot_binding(), binding);
        assert_eq!(token.last_key().as_str(), expected_key);
        assert_eq!(
            token.last_sort_values(),
            &[crate::search::SortValue::Value(FieldValue::I64(10))]
        );
        assert_eq!(token.last_score(), None);
    };
    let first = search(&snapshot, page(None, QueryDemand::NoScores)).expect("page1");
    assert_page(&first, "b", true);
    let token1 = first
        .next_cursor
        .clone()
        .expect("first token retained for every negative control");
    assert_token(&token1, snapshot.binding_id(), "b");
    let second =
        search(&snapshot, page(Some(token1.clone()), QueryDemand::NoScores)).expect("page2");
    assert_page(&second, "d", true);
    let token2 = second.next_cursor.clone().expect("second token");
    assert_token(&token2, snapshot.binding_id(), "d");
    let third = search(&snapshot, page(Some(token2), QueryDemand::NoScores)).expect("page3");
    assert_page(&third, "a", false);

    match search(&snapshot, page(Some(token1.clone()), QueryDemand::Legacy)) {
        Err(crate::search::SearchError::Query(
            crate::contract::error::QueryError::InvalidQuery(
                crate::contract::error::InvalidQueryReason::CursorSortMismatch,
            ),
        )) => {}
        other => panic!("wrong demand must be CursorSortMismatch, got {other:?}"),
    }
    let recovered = search(&snapshot, page(Some(token1.clone()), QueryDemand::NoScores))
        .expect("same-PIT recovery after wrong demand");
    assert_page(&recovered, "d", true);
    assert_token(
        recovered.next_cursor.as_ref().expect("recovery token"),
        snapshot.binding_id(),
        "d",
    );

    // Only d's supplied schema declaration changes; the owner/request stay fixed.
    let alternate = Schema::new(
        vec![
            FieldDefinition::new(
                "d",
                FieldType::Text,
                Cardinality::Multi,
                FieldOptions::new(true, true, false),
            )
            .with_analyzer("standard_folded")
            .with_postings_detail(PostingsDetail::DocsAndFreqs),
            FieldDefinition::new(
                "f",
                FieldType::Text,
                Cardinality::Multi,
                FieldOptions::new(true, true, false),
            )
            .with_analyzer("standard_folded")
            .with_postings_detail(PostingsDetail::DocsAndFreqs),
            FieldDefinition::new(
                "n",
                FieldType::I64,
                Cardinality::Single,
                FieldOptions::new(false, true, true),
            ),
            FieldDefinition::new(
                "p",
                FieldType::Text,
                Cardinality::Multi,
                FieldOptions::new(true, true, false),
            )
            .with_analyzer("standard_folded")
            .with_postings_detail(PostingsDetail::Positions),
        ],
        None,
    )
    .expect("alternate schema");
    let alternate_registry = registry();
    let alternate_searcher = UnifiedSearcher::new(
        &snapshot,
        &alternate,
        &alternate_registry,
        SearchLimits::default(),
    );
    match observed_search(
        &alternate_searcher,
        &page(Some(token1.clone()), QueryDemand::NoScores),
    ) {
        Err(crate::search::SearchError::Query(
            crate::contract::error::QueryError::InvalidQuery(
                crate::contract::error::InvalidQueryReason::CursorSortMismatch,
            ),
        )) => {}
        other => panic!("alternate capability must be CursorSortMismatch, got {other:?}"),
    }

    // Keep the first owner alive. Only the bound snapshot changes for this
    // control, and the saved first token must be rejected by the new owner.
    let reopened =
        Index::open_existing(Arc::clone(&directory), unit_schema(), registry()).expect("reopen");
    let new_snapshot = reopened.snapshot();
    assert_ne!(new_snapshot.binding_id(), snapshot.binding_id());
    match search(
        &new_snapshot,
        page(Some(token1.clone()), QueryDemand::NoScores),
    ) {
        Err(crate::search::SearchError::Query(
            crate::contract::error::QueryError::InvalidQuery(
                crate::contract::error::InvalidQueryReason::CursorPitMismatch,
            ),
        )) => {}
        other => panic!("old token on new PIT must be CursorPitMismatch, got {other:?}"),
    }
    let recovered = search(&snapshot, page(Some(token1), QueryDemand::NoScores))
        .expect("unchanged old-PIT token after both negatives");
    assert_page(&recovered, "d", true);
    assert_token(
        recovered
            .next_cursor
            .as_ref()
            .expect("old-PIT recovery token"),
        snapshot.binding_id(),
        "d",
    );
    let new_first =
        search(&new_snapshot, page(None, QueryDemand::NoScores)).expect("new-PIT page1");
    assert_page(&new_first, "b", true);
    let new_token = new_first.next_cursor.clone().expect("new-PIT token");
    assert_token(&new_token, new_snapshot.binding_id(), "b");
    let new_second =
        search(&new_snapshot, page(Some(new_token), QueryDemand::NoScores)).expect("new-PIT page2");
    assert_page(&new_second, "d", true);
    assert_token(
        new_second
            .next_cursor
            .as_ref()
            .expect("new-PIT second token"),
        new_snapshot.binding_id(),
        "d",
    );
}

// ---------------------------------------------------------------------------
// Q05 — query-mutation selection
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug)]
enum SelectorRejection {
    Limit(u64, u64),
    Detail {
        field: &'static str,
        required: PostingsDetail,
        available: PostingsDetail,
    },
}

fn expect_selector_rejection(
    result: crate::index::IndexResult<crate::contract::mutation::MutationBatchResponse>,
    expected: SelectorRejection,
) {
    match (expected, result) {
        (
            SelectorRejection::Limit(limit, matched),
            Err(crate::index::IndexError::MutationRejected {
                rejection:
                    crate::contract::mutation::MutationRejection::MatchLimitExceeded {
                        limit: actual_limit,
                        matched: actual_matched,
                    },
            }),
        ) => assert_eq!((actual_limit, actual_matched), (limit, matched)),
        (
            SelectorRejection::Detail {
                field,
                required,
                available,
            },
            Err(crate::index::IndexError::Contract(
                crate::contract::error::QueryError::InvalidQuery(
                    crate::contract::error::InvalidQueryReason::UnsupportedPostingsDetail {
                        field: actual_field,
                        required: actual_required,
                        available: actual_available,
                    },
                ),
            )),
        ) => {
            assert_eq!(actual_field, field);
            assert_eq!(actual_required, required);
            assert_eq!(actual_available, available);
        }
        (expected, other) => panic!("expected {expected:?}, got {other:?}"),
    }
}

/// Complete literal U state, including Absent/Empty and multivalue order.
fn assert_mutation_view(
    snapshot: &crate::index::ReaderSnapshot,
    patched: bool,
    generation: Option<u64>,
    view: u64,
) {
    let response = search(
        snapshot,
        unit_request(Query::MatchAll, QueryDemand::NoScores),
    )
    .expect("complete mutation view");
    assert_response_metadata(&response, 6, generation, view);
    let expected_keys: &[&str] = if patched {
        &["a", "b", "d", "c", "e", "f"]
    } else {
        &["b", "d", "c", "a", "e", "f"]
    };
    assert_eq!(hit_keys(&response), expected_keys);
    assert!(response.next_cursor.is_none());
    for hit in &response.hits {
        let override_n = if patched && matches!(hit.key.as_str(), "a" | "b" | "d") {
            Some(7)
        } else {
            None
        };
        assert_eq!(hit.fields, unit_fields(hit.key.as_str(), override_n));
        assert_eq!(hit.score, None);
    }
    assert_eq!(snapshot.document_count(), 6);
    assert_eq!(
        (snapshot.generation(), snapshot.view_ordinal()),
        (generation, view)
    );
    // Both the original source and the update segment keep every declaration.
    for segment in 0..snapshot.segment_count() {
        let guard = snapshot
            .open_segment_reader(segment)
            .expect("detail reader");
        let schema = guard.reader().schema();
        assert_eq!(schema.fields().len(), 4);
        for (field, expected) in [
            ("d", PostingsDetail::Docs),
            ("f", PostingsDetail::DocsAndFreqs),
            ("p", PostingsDetail::Positions),
        ] {
            let id = schema.field_id(field).expect("field id");
            assert_eq!(schema.field(id).expect("field").postings_detail, expected);
        }
    }
}

fn assert_mutation_revisions(writer: &IndexWriter, expected: [u64; 6]) {
    let state = writer
        .committed_state_arc()
        .expect("committed mutation state");
    assert_eq!(state.rows().len(), 6);
    for (key_value, revision) in ["a", "b", "c", "d", "e", "f"].into_iter().zip(expected) {
        let document_key = key(key_value);
        let row = state
            .row(&document_key)
            .expect("literal key has a state row");
        assert_eq!(row.key, document_key);
        assert_eq!(row.revision, revision, "{key_value} revision");
        assert!(state.is_live(&document_key), "{key_value} stays live");
    }
}

fn assert_mutation_outcome(
    response: &crate::contract::mutation::MutationBatchResponse,
    replayed: bool,
) {
    use crate::contract::mutation::{
        MutationBatchResponse, MutationCommandOutcome, MutationKeyOutcome,
    };
    assert_eq!(
        response,
        &MutationBatchResponse {
            outcomes: vec![MutationCommandOutcome {
                command_index: 0,
                matched: 3,
                keys: ["a", "b", "d"]
                    .into_iter()
                    .map(|key_value| MutationKeyOutcome {
                        key: key(key_value),
                        intent: crate::contract::MutationIntent::Upsert,
                        revision: Some(2),
                        replayed,
                    })
                    .collect(),
            }],
            replayed,
        }
    );
}

#[test]
fn perf07e_q05_query_mutation_selection() {
    use crate::contract::mutation::{
        DocumentPatch, MutationAction, MutationBatch, MutationCommand, MutationTarget,
        PatchOperation, QueryMutationSelector,
    };

    let (directory, mut writer) = unit_index();
    let before = writer.reader();
    assert_eq!(before.segment_count(), 1);
    assert_mutation_revisions(&writer, [1; 6]);
    assert_mutation_view(&before, false, Some(1), 0);
    let patch = DocumentPatch {
        operations: vec![PatchOperation::Set {
            field: "n".to_owned(),
            values: FieldValues::Single(FieldValue::I64(7)),
        }],
    };
    let alpha = term("d", "alpha");
    let rejections = [
        (alpha.clone(), 2u64, SelectorRejection::Limit(2, 3)),
        (
            Query::Phrase {
                field: "d".to_owned(),
                terms: vec!["alpha".to_owned(), "beta".to_owned()],
            },
            3,
            SelectorRejection::Detail {
                field: "d",
                required: PostingsDetail::Positions,
                available: PostingsDetail::Docs,
            },
        ),
        (
            Query::Phrase {
                field: "f".to_owned(),
                terms: vec!["alpha".to_owned(), "beta".to_owned()],
            },
            3,
            SelectorRejection::Detail {
                field: "f",
                required: PostingsDetail::Positions,
                available: PostingsDetail::DocsAndFreqs,
            },
        ),
    ];
    for (query, max_matches, expected) in rejections {
        let batch = MutationBatch::new(vec![MutationCommand::new(
            MutationTarget::Query(QueryMutationSelector {
                query,
                max_matches,
                expected_generation: Some(1),
            }),
            MutationAction::Update(patch.clone()),
        )]);
        let state_before = writer.state_snapshot();
        let committed_before = writer.committed_state_arc().expect("committed state");
        expect_selector_rejection(writer.apply_batch(&batch, &NeverCancel), expected);
        // The real mutable-state seam catches staged documents, revisions,
        // replay entries and overlays which the published reader cannot expose.
        assert_eq!(
            writer.state_snapshot(),
            state_before,
            "{expected:?} is atomic"
        );
        assert!(Arc::ptr_eq(
            &committed_before,
            &writer.committed_state_arc().expect("same committed owner")
        ));
        assert_eq!(
            (
                writer.pending_documents(),
                writer.pending_mutations(),
                writer.flushed_segments()
            ),
            (0, 0, 0)
        );
        assert_mutation_revisions(&writer, [1; 6]);
        assert_mutation_view(&writer.reader(), false, Some(1), 0);
    }

    let response = writer
        .update_by_query(
            QueryMutationSelector {
                query: alpha,
                max_matches: 3,
                expected_generation: Some(1),
            },
            patch.clone(),
            &NeverCancel,
        )
        .expect("update by query");
    assert_mutation_outcome(&response, false);
    assert_eq!(
        (
            writer.pending_documents(),
            writer.pending_mutations(),
            writer.flushed_segments()
        ),
        (3, 3, 0)
    );
    assert_eq!(writer.admitted_entry_count(), 3);
    // The accepted overlay has not replaced the committed state or held PIT.
    assert_mutation_revisions(&writer, [1; 6]);
    assert_mutation_view(&before, false, Some(1), 0);

    let refreshed = writer.refresh().expect("publish update overlay");
    assert_eq!(refreshed.segment_count(), 2);
    assert_mutation_view(&refreshed, true, Some(1), 0);
    assert_mutation_view(&before, false, Some(1), 0);
    let committed = writer.commit().expect("commit update");
    assert_eq!(
        committed,
        crate::index::CommitOutcome {
            generation: 2,
            documents: 3,
            segments_added: 1,
            no_op: false,
        }
    );
    assert_eq!(
        (
            writer.pending_documents(),
            writer.pending_mutations(),
            writer.flushed_segments()
        ),
        (0, 0, 0)
    );
    assert_mutation_revisions(&writer, [2, 2, 1, 2, 1, 1]);
    let updated = writer.reader();
    assert_eq!(updated.segment_count(), 2);
    assert_mutation_view(&updated, true, Some(2), 1);
    assert_mutation_view(&refreshed, true, Some(1), 0);
    assert_mutation_view(&before, false, Some(1), 0);

    let reopened =
        Index::open_existing(Arc::clone(&directory), unit_schema(), registry()).expect("reopen");
    let reopened_snapshot = reopened.snapshot();
    assert_eq!(reopened_snapshot.segment_count(), 2);
    assert_mutation_view(&reopened_snapshot, true, Some(2), 0);
    assert_mutation_view(&before, false, Some(1), 0);
    // Release the first writer before independently opening a second writer on
    // the committed generation to check durable revisions as well as values.
    drop(writer);
    let reopened_writer = reopened.writer().expect("reopened writer");
    assert_mutation_revisions(&reopened_writer, [2, 2, 1, 2, 1, 1]);
    drop(reopened_writer);
    drop(reopened_snapshot);
    drop(reopened);
    drop(updated);
    drop(refreshed);
    drop(before);
    drop(directory);

    // A second fresh U: the same real query batch is replayed with its original
    // expected generation; no response-derived revision vector is an oracle.
    let (fresh_directory, mut fresh_writer) = unit_index();
    assert_mutation_revisions(&fresh_writer, [1; 6]);
    let token = crate::contract::IdempotencyKey::new("perf07e-q05-replay").expect("token");
    let batch = MutationBatch::new(vec![MutationCommand::new(
        MutationTarget::Query(QueryMutationSelector {
            query: term("d", "alpha"),
            max_matches: 3,
            expected_generation: Some(1),
        }),
        MutationAction::Update(patch),
    )])
    .with_idempotency_key(token);
    let first_run = fresh_writer
        .apply_batch(&batch, &NeverCancel)
        .expect("idempotent batch");
    assert_mutation_outcome(&first_run, false);
    assert_eq!(
        (
            fresh_writer.pending_documents(),
            fresh_writer.pending_mutations()
        ),
        (3, 3)
    );
    let first_view = fresh_writer.refresh().expect("first accepted replay view");
    assert_mutation_view(&first_view, true, Some(1), 0);
    let state_after_first = fresh_writer.state_snapshot();
    let replay = fresh_writer
        .apply_batch(&batch, &NeverCancel)
        .expect("replayed batch");
    assert_mutation_outcome(&replay, true);
    assert_eq!(
        fresh_writer.state_snapshot(),
        state_after_first,
        "replay installs no state or revision"
    );
    assert_mutation_view(&fresh_writer.reader(), true, Some(1), 0);
    assert_eq!(
        fresh_writer.commit().expect("commit replay fixture"),
        crate::index::CommitOutcome {
            generation: 2,
            documents: 3,
            segments_added: 1,
            no_op: false,
        }
    );
    assert_mutation_revisions(&fresh_writer, [2, 2, 1, 2, 1, 1]);
    assert_mutation_view(&fresh_writer.reader(), true, Some(2), 1);
    assert_mutation_view(&first_view, true, Some(1), 0);
    drop(first_view);
    drop(fresh_writer);
    drop(fresh_directory);
}

// ---------------------------------------------------------------------------
// Q08 — legacy lexical API and route preservation
// ---------------------------------------------------------------------------

/// Twenty-four single-term documents with a distinct sortable keyword per key.
fn route_fixture() -> (Arc<dyn Directory>, IndexWriter) {
    let schema = Schema::new(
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
                "s",
                FieldType::Keyword,
                Cardinality::Single,
                FieldOptions::new(false, true, true),
            )
            .with_normalizer("keyword"),
        ],
        None,
    )
    .expect("route schema");
    let directory: Arc<dyn Directory> = Arc::new(MemoryDirectory::new());
    let index = Index::create(Arc::clone(&directory), schema, registry()).expect("create");
    let mut writer = index.writer().expect("writer");
    for ordinal in 0..24u32 {
        let key_value = format!("k{ordinal:02}");
        let mut document = Document::new(key(&key_value));
        for field in ["d", "f", "p"] {
            document
                .insert(
                    field,
                    FieldValues::Single(FieldValue::Text("alpha".to_owned())),
                )
                .expect("lexical");
        }
        document
            .insert(
                "s",
                FieldValues::Single(FieldValue::Keyword(key_value.clone())),
            )
            .expect("s");
        writer.insert(document).expect("insert");
    }
    writer.commit().expect("commit");
    (directory, writer)
}

fn route_schema() -> Schema {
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
                "s",
                FieldType::Keyword,
                Cardinality::Single,
                FieldOptions::new(false, true, true),
            )
            .with_normalizer("keyword"),
        ],
        None,
    )
    .expect("route schema")
}

#[test]
fn perf07e_q08_lexical_api_and_route_preservation() {
    use crate::search::execute::test_observation;
    use crate::search::unified::{c2_observation, c3_observation};

    let _score_scope = crate::search::score::perf07d_observation::Scope::new();
    // ---- Direct legacy LexicalSearcher behaviour. ----
    let (directory, writer) = unit_index();
    let snapshot = writer.reader();
    let legacy_schema = unit_schema();
    let legacy_registry = registry();
    let legacy = crate::search::LexicalSearcher::new(
        &snapshot,
        &legacy_schema,
        &legacy_registry,
        SearchLimits::default(),
    );
    // Positive Docs term rejects.
    match legacy.search(
        &term("d", "alpha"),
        TopK { limit: 10 },
        &Budgets::new(),
        &NeverCancel,
    ) {
        Err(crate::search::SearchError::Query(
            crate::contract::error::QueryError::InvalidQuery(
                crate::contract::error::InvalidQueryReason::UnsupportedPostingsDetail {
                    field,
                    required,
                    available,
                },
            ),
        )) => {
            assert_eq!(field, "d");
            assert_eq!(required, PostingsDetail::DocsAndFreqs);
            assert_eq!(available, PostingsDetail::Docs);
        }
        other => panic!("legacy Docs term must reject, got {other:?}"),
    }
    // Odd-negative Docs membership keeps the numeric zero convention.
    let negated = Query::Not(Box::new(term("d", "alpha")));
    let response = legacy
        .search(&negated, TopK { limit: 10 }, &Budgets::new(), &NeverCancel)
        .expect("legacy negation");
    assert_eq!(
        response
            .hits
            .iter()
            .map(|hit| hit.key.as_str())
            .collect::<Vec<_>>(),
        vec!["c", "e", "f"]
    );
    assert_eq!(
        (
            response.total_hits,
            response.generation,
            response.view_ordinal
        ),
        (3, Some(1), 0)
    );
    for hit in &response.hits {
        assert_eq!(
            hit.score.to_bits(),
            0.0_f64.to_bits(),
            "legacy negative score is numeric +0.0"
        );
    }
    // Frequency and positional fields score from the independent oracle.
    for (field, expected) in [
        ("f", [bm25(2, 3), bm25(2, 4), bm25(1, 2)]),
        ("p", [bm25(2, 3), bm25(2, 4), bm25(1, 2)]),
    ] {
        let scored = legacy
            .search(
                &term(field, "alpha"),
                TopK { limit: 10 },
                &Budgets::new(),
                &NeverCancel,
            )
            .expect("legacy scored");
        assert_eq!(
            scored
                .hits
                .iter()
                .map(|hit| hit.key.as_str())
                .collect::<Vec<_>>(),
            vec!["a", "d", "b"],
            "legacy relevance order"
        );
        assert_eq!(
            (scored.total_hits, scored.generation, scored.view_ordinal),
            (3, Some(1), 0)
        );
        for (hit, expected) in scored.hits.iter().zip(expected) {
            assert_eq!(hit.score.to_bits(), expected.to_bits(), "{field}");
        }
    }
    // Both reduced phrase families retain their complete typed rejections.
    for (field, available) in [
        ("d", PostingsDetail::Docs),
        ("f", PostingsDetail::DocsAndFreqs),
    ] {
        match legacy.search(
            &Query::Phrase {
                field: field.to_owned(),
                terms: vec!["alpha".to_owned(), "beta".to_owned()],
            },
            TopK { limit: 10 },
            &Budgets::new(),
            &NeverCancel,
        ) {
            Err(crate::search::SearchError::Query(
                crate::contract::error::QueryError::InvalidQuery(
                    crate::contract::error::InvalidQueryReason::UnsupportedPostingsDetail {
                        field: actual_field,
                        required,
                        available: actual_available,
                    },
                ),
            )) => {
                assert_eq!(actual_field, field);
                assert_eq!(required, PostingsDetail::Positions);
                assert_eq!(actual_available, available);
            }
            other => panic!("{field}: exact legacy phrase rejection required, got {other:?}"),
        }
    }
    drop(snapshot);
    drop(writer);
    drop(directory);

    // ---- Route preservation on the 24-document keyword-sort fixture. ----
    let (route_directory, route_writer) = route_fixture();
    let route_snapshot = route_writer.reader();
    let schema = route_schema();
    let registry = registry();
    let searcher =
        UnifiedSearcher::new(&route_snapshot, &schema, &registry, SearchLimits::default());
    let sort = Sort::new(vec![SortField::new("s", SortDirection::Asc)]);
    let projection = Projection::Fields(vec![
        "d".to_owned(),
        "f".to_owned(),
        "p".to_owned(),
        "s".to_owned(),
    ]);
    let run = |field: &str, demand: QueryDemand| {
        test_observation::reset();
        test_observation::reset_predicate_calls();
        reset_score_activity();
        test_observation::reset_postings_handoff();
        c2_observation::reset();
        c3_observation::reset();
        let response = searcher
            .search(
                &UnifiedRequest {
                    demand,
                    sort: sort.clone(),
                    projection: projection.clone(),
                    ..UnifiedRequest::new(term(field, "alpha"), TopK { limit: 2 })
                },
                &Budgets::new(),
                &NeverCancel,
            )
            .expect("route request");
        assert_response_metadata(&response, 24, Some(1), 0);
        assert_eq!(hit_keys(&response), vec!["k00", "k01"]);
        // Every hit keeps its complete projection.
        for (index, hit) in response.hits.iter().enumerate() {
            let key_value = format!("k{index:02}");
            assert_eq!(hit.key.as_str(), key_value);
            let expected = vec![
                (
                    "d".to_owned(),
                    FieldValues::Single(FieldValue::Text("alpha".to_owned())),
                ),
                (
                    "f".to_owned(),
                    FieldValues::Single(FieldValue::Text("alpha".to_owned())),
                ),
                (
                    "p".to_owned(),
                    FieldValues::Single(FieldValue::Text("alpha".to_owned())),
                ),
                (
                    "s".to_owned(),
                    FieldValues::Single(FieldValue::Keyword(key_value)),
                ),
            ];
            assert_eq!(hit.fields, expected, "{field}/{demand:?}");
        }
        let token = response.next_cursor.clone().expect("continuation token");
        assert_eq!(token.snapshot_binding(), route_snapshot.binding_id());
        assert_eq!(token.last_key().as_str(), "k01");
        assert_eq!(
            token.last_sort_values(),
            &[crate::search::SortValue::Value(FieldValue::Keyword(
                "k01".to_owned()
            ))]
        );
        assert_eq!(token.last_score(), None);
        response
    };
    // DF/Positions Legacy: strict single-term route with two final scores.
    for field in ["f", "p"] {
        let response = run(field, QueryDemand::Legacy);
        assert_eq!(c2_observation::strict_routes(), 1, "{field} Legacy strict");
        assert_eq!(
            c3_observation::deferred_routes(),
            1,
            "{field} Legacy defers scores"
        );
        assert_eq!(
            crate::search::score::c3_score_observation::calls(),
            2,
            "only the two returned hits are scored"
        );
        assert_eq!(
            c3_observation::final_scores().len(),
            2,
            "{field} final scores"
        );
        for hit in &response.hits {
            assert_eq!(
                hit.score.expect("scored").to_bits(),
                bm25_with(1, 1, 24, 24, 24).to_bits(),
                "{field} score"
            );
        }
    }
    // DF/Positions NoScores: strict membership with no score activity.
    for field in ["f", "p"] {
        let response = run(field, QueryDemand::NoScores);
        assert_eq!(
            c2_observation::strict_routes(),
            1,
            "{field} NoScores strict"
        );
        assert_no_score_activity();
        assert_eq!(c3_observation::deferred_routes(), 0);
        assert!(c3_observation::final_scores().is_empty());
        assert!(response.hits.iter().all(|hit| hit.score.is_none()));
    }
    // Docs NoScores: generic membership, no strict route, no postings move.
    {
        let response = run("d", QueryDemand::NoScores);
        assert_eq!(c2_observation::strict_routes(), 0, "Docs declines strict");
        assert_eq!(
            c2_observation::legacy_routes(),
            1,
            "Docs uses the legacy route"
        );
        assert_eq!(test_observation::postings_moves(), 0, "no pair-vector move");
        assert_no_score_activity();
        assert_eq!(c3_observation::deferred_routes(), 0);
        assert!(c3_observation::final_scores().is_empty());
        assert!(response.hits.iter().all(|hit| hit.score.is_none()));
    }
    drop(route_snapshot);
    drop(route_writer);
    drop(route_directory);
}
