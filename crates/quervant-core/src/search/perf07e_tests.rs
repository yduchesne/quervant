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
    searcher.search(&request, &Budgets::new(), &NeverCancel)
}

fn hit_keys(response: &UnifiedResponse) -> Vec<&str> {
    response.hits.iter().map(|hit| hit.key.as_str()).collect()
}

fn count_only(snapshot: &crate::index::ReaderSnapshot, query: Query) -> u64 {
    search(snapshot, UnifiedRequest::count_only(query))
        .expect("count")
        .total_hits
}

#[test]
fn perf07e_q01_request_operator_detail_matrix() {
    let (_directory, writer) = unit_index();
    let snapshot = writer.reader();
    assert_eq!(snapshot.generation(), Some(1));

    // ---- The 45-case main operator matrix: 5 operators x 3 fields x 3 demands. ----
    let operators: [(&str, Query); 5] = [
        (
            "term",
            Query::Term {
                field: String::new(),
                value: FieldValue::Text("alpha".to_owned()),
            },
        ),
        (
            "prefix",
            Query::Prefix {
                field: String::new(),
                prefix: "al".to_owned(),
            },
        ),
        (
            "glob",
            Query::Glob {
                field: String::new(),
                pattern: "a*ha".to_owned(),
            },
        ),
        (
            "regex",
            Query::Regex {
                field: String::new(),
                pattern: "a(lpha)".to_owned(),
            },
        ),
        (
            "fuzzy",
            Query::Fuzzy {
                field: String::new(),
                value: "alphi".to_owned(),
                max_edits: 1,
                transpositions: false,
            },
        ),
    ];
    for (operator_name, template) in &operators {
        for field in ["d", "f", "p"] {
            let with_field = |template: &Query| -> Query {
                let mut query = template.clone();
                match &mut query {
                    Query::Term { field: target, .. }
                    | Query::Prefix { field: target, .. }
                    | Query::Glob { field: target, .. }
                    | Query::Regex { field: target, .. }
                    | Query::Fuzzy { field: target, .. } => *target = field.to_owned(),
                    _ => unreachable!(),
                }
                query
            };
            for demand in [QueryDemand::NoScores, QueryDemand::CountOnly] {
                let query = with_field(template);
                let request = if demand == QueryDemand::CountOnly {
                    UnifiedRequest::count_only(query)
                } else {
                    UnifiedRequest {
                        demand,
                        sort: numeric_sort(),
                        projection: fields_projection(),
                        ..UnifiedRequest::new(query, TopK { limit: 10 })
                    }
                };
                let response = search(&snapshot, request).unwrap_or_else(|error| {
                    panic!("{operator_name}/{field}/{demand:?}: {error:?}")
                });
                assert_eq!(response.total_hits, 3, "{operator_name}/{field}/{demand:?}");
                if demand == QueryDemand::CountOnly {
                    assert!(response.hits.is_empty());
                    continue;
                }
                assert_eq!(
                    hit_keys(&response),
                    vec!["b", "d", "a"],
                    "{operator_name}/{field}"
                );
                assert!(response.hits.iter().all(|hit| hit.score.is_none()));
                // Complete projection, literal values.
                let expected_b = vec![
                    (
                        "d".to_owned(),
                        FieldValues::Multi(vec![FieldValue::Text("alpha gamma".to_owned())]),
                    ),
                    (
                        "f".to_owned(),
                        FieldValues::Multi(vec![FieldValue::Text("alpha gamma".to_owned())]),
                    ),
                    ("n".to_owned(), FieldValues::Single(FieldValue::I64(10))),
                    (
                        "p".to_owned(),
                        FieldValues::Multi(vec![FieldValue::Text("alpha gamma".to_owned())]),
                    ),
                ];
                assert_eq!(
                    response.hits[0].fields, expected_b,
                    "{operator_name}/{field}"
                );
            }
            // Legacy: Docs rejects; the frequency-capable fields score.
            let query = with_field(template);
            let legacy = UnifiedRequest {
                sort: numeric_sort(),
                projection: fields_projection(),
                ..UnifiedRequest::new(query.clone(), TopK { limit: 10 })
            };
            match search(&snapshot, legacy) {
                Err(crate::search::SearchError::Query(
                    crate::contract::error::QueryError::InvalidQuery(
                        crate::contract::error::InvalidQueryReason::UnsupportedPostingsDetail {
                            field: rejected,
                            required,
                            available,
                        },
                    ),
                )) if field == "d" => {
                    assert_eq!(rejected, "d");
                    assert_eq!(required, PostingsDetail::DocsAndFreqs);
                    assert_eq!(available, PostingsDetail::Docs);
                }
                Ok(response) if field != "d" => {
                    assert_eq!(
                        hit_keys(&response),
                        vec!["b", "d", "a"],
                        "{operator_name}/{field}"
                    );
                    // b=(tf1,dl2), d=(tf2,dl4), a=(tf2,dl3); alpha contributes once.
                    let expected = [bm25(1, 2), bm25(2, 4), bm25(2, 3)];
                    for (hit, expected) in response.hits.iter().zip(expected) {
                        let score = hit.score.expect("scored");
                        assert_eq!(
                            score.to_bits(),
                            expected.to_bits(),
                            "{operator_name}/{field} key {}",
                            hit.key.as_str()
                        );
                    }
                }
                other => panic!("{operator_name}/{field}: unexpected {other:?}"),
            }
        }
    }

    // ---- Absent term in every field and demand. ----
    for field in ["d", "f", "p"] {
        let query = Query::Term {
            field: field.to_owned(),
            value: FieldValue::Text("absent".to_owned()),
        };
        for demand in [QueryDemand::NoScores, QueryDemand::CountOnly] {
            let request = if demand == QueryDemand::CountOnly {
                UnifiedRequest::count_only(query.clone())
            } else {
                UnifiedRequest {
                    demand,
                    sort: numeric_sort(),
                    projection: fields_projection(),
                    ..UnifiedRequest::new(query.clone(), TopK { limit: 10 })
                }
            };
            let response = search(&snapshot, request).expect("absent");
            assert_eq!(response.total_hits, 0, "{field}/{demand:?}");
            assert!(response.hits.is_empty());
            assert!(response.next_cursor.is_none());
        }
        let legacy = UnifiedRequest {
            sort: numeric_sort(),
            ..UnifiedRequest::new(query, TopK { limit: 10 })
        };
        match search(&snapshot, legacy) {
            Err(_) if field == "d" => {}
            Ok(response) if field != "d" => assert_eq!(response.total_hits, 0),
            other => panic!("{field}: absent-term legacy result {other:?}"),
        }
    }

    // ---- Populated phrases on the Positions field. ----
    for (terms, expected_keys, expected_scores) in [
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
        let query = Query::Phrase {
            field: "p".to_owned(),
            terms: terms.iter().map(|term| (*term).to_owned()).collect(),
        };
        let response = search(
            &snapshot,
            UnifiedRequest {
                sort: numeric_sort(),
                projection: fields_projection(),
                ..UnifiedRequest::new(query.clone(), TopK { limit: 10 })
            },
        )
        .expect("phrase");
        assert_eq!(hit_keys(&response), expected_keys, "phrase {terms:?}");
        for (hit, expected) in response.hits.iter().zip(expected_scores) {
            assert_eq!(
                hit.score.expect("scored").to_bits(),
                expected.to_bits(),
                "phrase {terms:?} key {}",
                hit.key.as_str()
            );
        }
        // Reduced fields reject the same phrase in every demand.
        for field in ["d", "f"] {
            let rejected = Query::Phrase {
                field: field.to_owned(),
                terms: terms.iter().map(|term| (*term).to_owned()).collect(),
            };
            for demand in [
                QueryDemand::Legacy,
                QueryDemand::NoScores,
                QueryDemand::CountOnly,
            ] {
                let request = if demand == QueryDemand::CountOnly {
                    UnifiedRequest::count_only(rejected.clone())
                } else {
                    UnifiedRequest {
                        demand,
                        sort: numeric_sort(),
                        projection: fields_projection(),
                        ..UnifiedRequest::new(rejected.clone(), TopK { limit: 10 })
                    }
                };
                match search(&snapshot, request) {
                    Err(crate::search::SearchError::Query(
                        crate::contract::error::QueryError::InvalidQuery(
                            crate::contract::error::InvalidQueryReason::UnsupportedPostingsDetail {
                                field: rejected_field,
                                required,
                                available: _,
                            },
                        ),
                    )) => {
                        assert_eq!(rejected_field, field);
                        assert_eq!(required, PostingsDetail::Positions);
                    }
                    other => panic!(
                        "{field}/{demand:?}: expected the Positions requirement, got {other:?}"
                    ),
                }
            }
        }
    }
    drop(snapshot);

    // ---- Genuinely empty snapshot. ----
    let empty_directory: Arc<dyn Directory> = Arc::new(MemoryDirectory::new());
    let empty_index =
        Index::create(Arc::clone(&empty_directory), unit_schema(), registry()).expect("create");
    let empty_snapshot = empty_index.snapshot();
    assert_eq!(empty_snapshot.segment_count(), 0);
    assert_eq!(empty_snapshot.generation(), None);
    assert_eq!(empty_snapshot.view_ordinal(), 0);
    for field in ["d", "f", "p"] {
        for demand in [QueryDemand::NoScores, QueryDemand::CountOnly] {
            let term = Query::Term {
                field: field.to_owned(),
                value: FieldValue::Text("alpha".to_owned()),
            };
            let request = if demand == QueryDemand::CountOnly {
                UnifiedRequest::count_only(term)
            } else {
                UnifiedRequest {
                    demand,
                    sort: numeric_sort(),
                    projection: fields_projection(),
                    ..UnifiedRequest::new(term, TopK { limit: 10 })
                }
            };
            let response = search(&empty_snapshot, request)
                .unwrap_or_else(|error| panic!("empty {field}/{demand:?}: {error:?}"));
            assert_eq!(response.total_hits, 0, "empty {field}/{demand:?}");
        }
        // A phrase on a reduced field rejects on declaration, not on data.
        let phrase = Query::Phrase {
            field: field.to_owned(),
            terms: vec!["alpha".to_owned(), "beta".to_owned()],
        };
        for demand in [QueryDemand::NoScores, QueryDemand::CountOnly] {
            let request = if demand == QueryDemand::CountOnly {
                UnifiedRequest::count_only(phrase.clone())
            } else {
                UnifiedRequest {
                    demand,
                    sort: numeric_sort(),
                    projection: fields_projection(),
                    ..UnifiedRequest::new(phrase.clone(), TopK { limit: 10 })
                }
            };
            match search(&empty_snapshot, request) {
                Ok(response) if field == "p" => assert_eq!(response.total_hits, 0),
                Err(crate::search::SearchError::Query(
                    crate::contract::error::QueryError::InvalidQuery(
                        crate::contract::error::InvalidQueryReason::UnsupportedPostingsDetail {
                            required,
                            ..
                        },
                    ),
                )) if field != "p" => assert_eq!(required, PostingsDetail::Positions),
                other => panic!("empty phrase {field}/{demand:?}: {other:?}"),
            }
        }
    }
    // Declaration-based rejection survives an empty index.
    match search(
        &empty_snapshot,
        UnifiedRequest {
            sort: numeric_sort(),
            ..UnifiedRequest::new(
                Query::Term {
                    field: "d".to_owned(),
                    value: FieldValue::Text("alpha".to_owned()),
                },
                TopK { limit: 10 },
            )
        },
    ) {
        Err(crate::search::SearchError::Query(
            crate::contract::error::QueryError::InvalidQuery(
                crate::contract::error::InvalidQueryReason::UnsupportedPostingsDetail { .. },
            ),
        )) => {}
        other => panic!("empty Docs Legacy must reject, got {other:?}"),
    }

    // Zero-analyzed-token subrow: the english analyzer removes "the", so the
    // compiled leaf is empty while its explicit field id still drives capability.
    assert_zero_token_leaf();
    // All alpha matches deleted.
    assert_deleted_matches_matrix();
}

/// Zero-analyzed-token rows on an otherwise identical english-analyzed schema.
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
                "p",
                FieldType::Text,
                Cardinality::Multi,
                FieldOptions::new(true, true, false),
            )
            .with_analyzer("english")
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
    .expect("english schema");
    let directory: Arc<dyn Directory> = Arc::new(MemoryDirectory::new());
    let index = Index::create(Arc::clone(&directory), schema.clone(), registry()).expect("create");
    let mut writer = index.writer().expect("writer");
    let mut document = Document::new(key("a"));
    for field in ["d", "f", "p"] {
        document
            .insert(
                field,
                FieldValues::Multi(vec![FieldValue::Text("the quick brown".to_owned())]),
            )
            .expect("insert");
    }
    document
        .insert("n", FieldValues::Single(FieldValue::I64(1)))
        .expect("n");
    writer.insert(document).expect("insert");
    writer.commit().expect("commit");
    let snapshot = writer.reader();
    let registry = registry();
    let searcher = UnifiedSearcher::new(&snapshot, &schema, &registry, SearchLimits::default());
    for field in ["d", "f", "p"] {
        for demand in [QueryDemand::NoScores, QueryDemand::CountOnly] {
            let term = Query::Term {
                field: field.to_owned(),
                value: FieldValue::Text("the".to_owned()),
            };
            let request = if demand == QueryDemand::CountOnly {
                UnifiedRequest::count_only(term)
            } else {
                UnifiedRequest {
                    demand,
                    sort: numeric_sort(),
                    projection: Projection::Source,
                    ..UnifiedRequest::new(term, TopK { limit: 10 })
                }
            };
            let response = searcher
                .search(&request, &Budgets::new(), &NeverCancel)
                .unwrap_or_else(|error| panic!("zero-token {field}/{demand:?}: {error:?}"));
            assert_eq!(response.total_hits, 0, "zero-token {field}/{demand:?}");
        }
        // The phrase keeps the Positions requirement in every demand.
        let phrase = Query::Phrase {
            field: field.to_owned(),
            terms: vec!["the".to_owned()],
        };
        for demand in [QueryDemand::Legacy, QueryDemand::NoScores] {
            let request = UnifiedRequest {
                demand,
                sort: numeric_sort(),
                projection: Projection::Source,
                ..UnifiedRequest::new(phrase.clone(), TopK { limit: 10 })
            };
            match searcher.search(&request, &Budgets::new(), &NeverCancel) {
                Err(crate::search::SearchError::Query(
                    crate::contract::error::QueryError::InvalidQuery(
                        crate::contract::error::InvalidQueryReason::UnsupportedPostingsDetail {
                            required,
                            ..
                        },
                    ),
                )) if field != "p" => assert_eq!(required, PostingsDetail::Positions),
                Ok(response) if field == "p" => assert_eq!(response.total_hits, 0),
                other => panic!("zero-token phrase {field}/{demand:?}: {other:?}"),
            }
        }
    }
    // A scored Docs term still rejects even though analysis produced no terms.
    assert!(matches!(
        searcher.search(
            &UnifiedRequest {
                sort: numeric_sort(),
                ..UnifiedRequest::new(
                    Query::Term {
                        field: "d".to_owned(),
                        value: FieldValue::Text("the".to_owned()),
                    },
                    TopK { limit: 10 },
                )
            },
            &Budgets::new(),
            &NeverCancel,
        ),
        Err(crate::search::SearchError::Query(
            crate::contract::error::QueryError::InvalidQuery(
                crate::contract::error::InvalidQueryReason::UnsupportedPostingsDetail { .. }
            )
        ))
    ));
}

/// Deleted-match subrow of Q01: capability errors are declaration-based even when
/// every matching document has been deleted.
fn assert_deleted_matches_matrix() {
    let (directory, mut writer) = unit_index();
    writer
        .delete_keys_for_retention(&[key("a"), key("b"), key("d")], "perf07e-q01")
        .expect("delete alpha matches");
    let outcome = writer.commit().expect("commit deletes");
    assert_eq!(outcome.generation, 2);
    let snapshot = writer.reader();
    assert_eq!(snapshot.segment_count(), 1, "physical source retained");
    assert_eq!(snapshot.document_count(), 3, "c/e/f remain");
    for field in ["d", "f", "p"] {
        for demand in [QueryDemand::NoScores, QueryDemand::CountOnly] {
            let query = Query::Term {
                field: field.to_owned(),
                value: FieldValue::Text("alpha".to_owned()),
            };
            let request = if demand == QueryDemand::CountOnly {
                UnifiedRequest::count_only(query)
            } else {
                UnifiedRequest {
                    demand,
                    sort: numeric_sort(),
                    projection: fields_projection(),
                    ..UnifiedRequest::new(query, TopK { limit: 10 })
                }
            };
            let response = search(&snapshot, request).expect("deleted matrix");
            assert_eq!(response.total_hits, 0, "{field}/{demand:?}");
        }
        // Capability errors stay declaration-based with every match deleted.
        let phrase = Query::Phrase {
            field: field.to_owned(),
            terms: vec!["alpha".to_owned(), "beta".to_owned()],
        };
        if field == "p" {
            assert_eq!(count_only(&snapshot, phrase), 0);
        } else {
            assert!(matches!(
                search(
                    &snapshot,
                    UnifiedRequest {
                        sort: numeric_sort(),
                        ..UnifiedRequest::new(phrase, TopK { limit: 10 })
                    }
                ),
                Err(crate::search::SearchError::Query(
                    crate::contract::error::QueryError::InvalidQuery(
                        crate::contract::error::InvalidQueryReason::UnsupportedPostingsDetail { .. }
                    )
                ))
            ));
        }
    }
    match search(
        &snapshot,
        UnifiedRequest {
            sort: numeric_sort(),
            ..UnifiedRequest::new(
                Query::Term {
                    field: "d".to_owned(),
                    value: FieldValue::Text("alpha".to_owned()),
                },
                TopK { limit: 10 },
            )
        },
    ) {
        Err(crate::search::SearchError::Query(
            crate::contract::error::QueryError::InvalidQuery(
                crate::contract::error::InvalidQueryReason::UnsupportedPostingsDetail { .. },
            ),
        )) => {}
        other => panic!("deleted Docs Legacy must reject, got {other:?}"),
    }
    drop(snapshot);
    drop(writer);
    drop(directory);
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

/// Every live document's `n` value, ordered by key.
fn all_numeric(snapshot: &crate::index::ReaderSnapshot) -> Vec<(String, i64)> {
    let registry = registry();
    let schema = unit_schema();
    let searcher = UnifiedSearcher::new(snapshot, &schema, &registry, SearchLimits::default());
    let request = UnifiedRequest {
        projection: Projection::Fields(vec!["n".to_owned()]),
        ..UnifiedRequest::new(Query::MatchAll, TopK { limit: 100 })
    };
    let response = searcher
        .search(&request, &Budgets::new(), &NeverCancel)
        .expect("numeric view");
    let mut rows: Vec<(String, i64)> = response
        .hits
        .iter()
        .map(|hit| match &hit.fields[0].1 {
            FieldValues::Single(FieldValue::I64(value)) => (hit.key.as_str().to_owned(), *value),
            other => panic!("unexpected n state {other:?}"),
        })
        .collect();
    rows.sort();
    rows
}

fn field_of<'a>(fields: &'a [(String, FieldValues)], name: &str) -> &'a FieldValues {
    &fields
        .iter()
        .find(|(field, _)| field == name)
        .unwrap_or_else(|| panic!("missing field {name}"))
        .1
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

    // And(f:alpha, Not(d:gamma)) => a; Legacy scores only f's contribution.
    {
        let query = Query::And(vec![
            term("f", "alpha"),
            Query::Not(Box::new(term("d", "gamma"))),
        ]);
        let (legacy, no_scores, count) = run_matrix(&snapshot, query);
        let legacy = legacy.expect("legacy And");
        assert_eq!(hit_keys(&legacy), vec!["a"]);
        assert_eq!(
            legacy.hits[0].score.expect("scored").to_bits(),
            bm25(2, 3).to_bits()
        );
        let no_scores = no_scores.expect("no-scores And");
        assert_eq!(hit_keys(&no_scores), vec!["a"]);
        assert!(no_scores.hits.iter().all(|hit| hit.score.is_none()));
        assert_eq!(count.expect("count").total_hits, 1);
    }
    // Not(d:alpha) => c,e,f with the unified score-absence convention.
    {
        let query = Query::Not(Box::new(term("d", "alpha")));
        let (legacy, no_scores, count) = run_matrix(&snapshot, query);
        let legacy = legacy.expect("legacy Not");
        assert_eq!(hit_keys(&legacy), vec!["c", "e", "f"]);
        assert!(
            legacy.hits.iter().all(|hit| hit.score.is_none()),
            "no positive lexical leaf scores"
        );
        let no_scores = no_scores.expect("no-scores Not");
        assert_eq!(hit_keys(&no_scores), vec!["c", "e", "f"]);
        assert_eq!(count.expect("count").total_hits, 3);
    }
    // Or(p:beta, Not(d:alpha)) => d,c,a,e,f with p scoring d/c/a only.
    {
        let query = Query::Or(vec![
            term("p", "beta"),
            Query::Not(Box::new(term("d", "alpha"))),
        ]);
        let (legacy, no_scores, count) = run_matrix(&snapshot, query);
        let legacy = legacy.expect("legacy Or");
        assert_eq!(hit_keys(&legacy), vec!["d", "c", "a", "e", "f"]);
        assert_eq!(
            legacy.hits[0].score.expect("scored").to_bits(),
            bm25(1, 4).to_bits()
        );
        assert_eq!(
            legacy.hits[1].score.expect("scored").to_bits(),
            bm25(1, 3).to_bits()
        );
        assert_eq!(
            legacy.hits[2].score.expect("scored").to_bits(),
            bm25(1, 3).to_bits()
        );
        assert_eq!(
            legacy.hits[3].score.expect("zero").to_bits(),
            0.0_f64.to_bits()
        );
        assert_eq!(
            legacy.hits[4].score.expect("zero").to_bits(),
            0.0_f64.to_bits()
        );
        let no_scores = no_scores.expect("no-scores Or");
        assert_eq!(hit_keys(&no_scores), vec!["d", "c", "a", "e", "f"]);
        assert_eq!(count.expect("count").total_hits, 5);
    }
    // Not(Not(d:alpha)) => b,d,a; Legacy needs a frequency.
    {
        let query = Query::Not(Box::new(Query::Not(Box::new(term("d", "alpha")))));
        let (legacy, no_scores, count) = run_matrix(&snapshot, query);
        expect_detail_rejection(
            legacy,
            "d",
            PostingsDetail::DocsAndFreqs,
            PostingsDetail::Docs,
        );
        let no_scores = no_scores.expect("no-scores double Not");
        assert_eq!(hit_keys(&no_scores), vec!["b", "d", "a"]);
        assert_eq!(count.expect("count").total_hits, 3);
    }
    // Or(MatchAll, d:absent) still rejects a scored Docs leaf.
    {
        let query = Query::Or(vec![Query::MatchAll, term("d", "absent")]);
        let (legacy, no_scores, count) = run_matrix(&snapshot, query);
        expect_detail_rejection(
            legacy,
            "d",
            PostingsDetail::DocsAndFreqs,
            PostingsDetail::Docs,
        );
        let no_scores = no_scores.expect("no-scores MatchAll Or");
        assert_eq!(hit_keys(&no_scores), vec!["b", "d", "c", "a", "e", "f"]);
        assert_eq!(count.expect("count").total_hits, 6);
    }
    // And(d:alpha, n in [10,20]) => b,d.
    {
        let query = Query::And(vec![
            term("d", "alpha"),
            Query::In {
                field: "n".to_owned(),
                values: vec![FieldValue::I64(10), FieldValue::I64(20)],
            },
        ]);
        let (legacy, no_scores, count) = run_matrix(&snapshot, query);
        expect_detail_rejection(
            legacy,
            "d",
            PostingsDetail::DocsAndFreqs,
            PostingsDetail::Docs,
        );
        let no_scores = no_scores.expect("no-scores And typed");
        assert_eq!(hit_keys(&no_scores), vec!["b", "d"]);
        assert_eq!(count.expect("count").total_hits, 2);
    }

    // Direct TypedSearcher numeric range keeps its own order.
    {
        let typed_schema = unit_schema();
        let typed =
            crate::search::TypedSearcher::new(&snapshot, &typed_schema, SearchLimits::default());
        let request = crate::search::TypedSearchRequest {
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
        let response = typed
            .search(&request, &Budgets::new(), &NeverCancel)
            .expect("typed range");
        assert_eq!(
            response
                .hits
                .iter()
                .map(|hit| hit.key.as_str())
                .collect::<Vec<_>>(),
            vec!["b", "d", "c"]
        );
    }
    drop(snapshot);
    drop(writer);

    // ---- Typed Keyword siblings on their own three-document fixture. ----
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
    let mut writer = index.writer().expect("writer");
    for (value, keyword) in [("a", "blue"), ("b", "red"), ("c", "blue")] {
        let mut document = Document::new(key(value));
        document
            .insert(
                "k",
                FieldValues::Single(FieldValue::Keyword(keyword.to_owned())),
            )
            .expect("k");
        document
            .insert("n", FieldValues::Single(FieldValue::I64(1)))
            .expect("n");
        writer.insert(document).expect("insert");
    }
    writer.commit().expect("commit");
    let snapshot = writer.reader();
    let registry = registry();
    let searcher = UnifiedSearcher::new(
        &snapshot,
        &keyword_schema,
        &registry,
        SearchLimits::default(),
    );
    let keyword_sort = Sort::new(vec![SortField::new("k", SortDirection::Asc)]);
    let keyword_projection = Projection::Fields(vec!["k".to_owned(), "n".to_owned()]);
    let run = |query: Query, demand: QueryDemand| {
        searcher
            .search(
                &UnifiedRequest {
                    demand,
                    sort: keyword_sort.clone(),
                    projection: keyword_projection.clone(),
                    ..UnifiedRequest::new(query, TopK { limit: 10 })
                },
                &Budgets::new(),
                &NeverCancel,
            )
            .expect("keyword request")
    };
    let in_blue = run(
        Query::In {
            field: "k".to_owned(),
            values: vec![FieldValue::Keyword("blue".to_owned())],
        },
        QueryDemand::NoScores,
    );
    assert_eq!(hit_keys(&in_blue), vec!["a", "c"]);
    assert_eq!(
        in_blue.hits[0].fields[0].1,
        FieldValues::Single(FieldValue::Keyword("blue".to_owned()))
    );
    let not_in_blue = run(
        Query::NotIn {
            field: "k".to_owned(),
            values: vec![FieldValue::Keyword("blue".to_owned())],
        },
        QueryDemand::NoScores,
    );
    assert_eq!(hit_keys(&not_in_blue), vec!["b"]);
    assert_eq!(
        not_in_blue.hits[0].fields[0].1,
        FieldValues::Single(FieldValue::Keyword("red".to_owned()))
    );
    // Per-value counts: blue 2 / red 1. The grouped-aggregation form is covered by
    // Q06, which owns the aggregation-bearing batch path.
    for (value, expected) in [("blue", 2u64), ("red", 1)] {
        let counted = searcher
            .search(
                &UnifiedRequest::count_only(Query::In {
                    field: "k".to_owned(),
                    values: vec![FieldValue::Keyword(value.to_owned())],
                }),
                &Budgets::new(),
                &NeverCancel,
            )
            .expect("typed value count");
        assert_eq!(counted.total_hits, expected, "typed {value} count");
    }
    // Lexical Keyword term: Legacy rejects (Docs), NoScores returns a/c.
    expect_detail_rejection(
        searcher.search(
            &UnifiedRequest {
                sort: keyword_sort.clone(),
                projection: keyword_projection.clone(),
                ..UnifiedRequest::new(keyword_term("k", "blue"), TopK { limit: 10 })
            },
            &Budgets::new(),
            &NeverCancel,
        ),
        "k",
        PostingsDetail::DocsAndFreqs,
        PostingsDetail::Docs,
    );
    let lexical = run(keyword_term("k", "blue"), QueryDemand::NoScores);
    assert_eq!(hit_keys(&lexical), vec!["a", "c"]);
    assert!(lexical.hits.iter().all(|hit| hit.score.is_none()));
    let lexical_count = searcher
        .search(
            &UnifiedRequest::count_only(keyword_term("k", "blue")),
            &Budgets::new(),
            &NeverCancel,
        )
        .expect("keyword count");
    assert_eq!(lexical_count.total_hits, 2);
    drop(snapshot);
    drop(writer);
    drop(directory);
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

    // Three K1 pages: b, d, a.
    let first = search(&snapshot, page(None, QueryDemand::NoScores)).expect("page1");
    assert_eq!(hit_keys(&first), vec!["b"]);
    assert_eq!(first.total_hits, 3);
    assert_eq!(first.generation, Some(1));
    assert_eq!(first.view_ordinal, 0);
    let token1 = first.next_cursor.clone().expect("page1 token");
    assert_eq!(token1.snapshot_binding(), snapshot.binding_id());
    assert_eq!(token1.last_key().as_str(), "b");
    assert_eq!(
        token1.last_sort_values(),
        &[crate::search::SortValue::Value(FieldValue::I64(10))]
    );
    assert_eq!(token1.last_score(), None);

    let second =
        search(&snapshot, page(Some(token1.clone()), QueryDemand::NoScores)).expect("page2");
    assert_eq!(hit_keys(&second), vec!["d"]);
    assert_eq!(second.total_hits, 3);
    let token2 = second.next_cursor.clone().expect("page2 token");
    assert_eq!(token2.last_key().as_str(), "d");
    assert_eq!(
        token2.last_sort_values(),
        &[crate::search::SortValue::Value(FieldValue::I64(10))]
    );
    assert_eq!(token2.last_score(), None);

    let third = search(&snapshot, page(Some(token2), QueryDemand::NoScores)).expect("page3");
    assert_eq!(hit_keys(&third), vec!["a"]);
    assert_eq!(third.total_hits, 3);
    assert!(third.next_cursor.is_none(), "final page has no token");

    // Wrong demand keeps sort/K/projection valid but changes the identity.
    match search(&snapshot, page(Some(token1.clone()), QueryDemand::Legacy)) {
        Err(crate::search::SearchError::Query(
            crate::contract::error::QueryError::InvalidQuery(
                crate::contract::error::InvalidQueryReason::CursorSortMismatch,
            ),
        )) => {}
        other => panic!("wrong demand must be CursorSortMismatch, got {other:?}"),
    }
    // Same-PIT token still resolves.
    assert_eq!(
        hit_keys(
            &search(&snapshot, page(Some(token1.clone()), QueryDemand::NoScores))
                .expect("same-PIT token")
        ),
        vec!["d"]
    );

    // Alternate capability on the same PIT: only d's declared detail changes.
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
    match alternate_searcher.search(
        &UnifiedRequest {
            demand: QueryDemand::NoScores,
            sort: numeric_sort(),
            projection: fields_projection(),
            after: Some(token1),
            ..UnifiedRequest::new(term("d", "alpha"), TopK { limit: 1 })
        },
        &Budgets::new(),
        &NeverCancel,
    ) {
        Err(crate::search::SearchError::Query(
            crate::contract::error::QueryError::InvalidQuery(
                crate::contract::error::InvalidQueryReason::CursorSortMismatch,
            ),
        )) => {}
        other => panic!("alternate capability must be CursorSortMismatch, got {other:?}"),
    }
    drop(snapshot);
    drop(writer);

    // New PIT: a fresh snapshot has its own binding; its own token works.
    let reopened =
        Index::open_existing(Arc::clone(&directory), unit_schema(), registry()).expect("reopen");
    let new_snapshot = reopened.snapshot();
    let new_first = search(
        &new_snapshot,
        UnifiedRequest {
            demand: QueryDemand::NoScores,
            sort: numeric_sort(),
            projection: fields_projection(),
            ..UnifiedRequest::new(term("d", "alpha"), TopK { limit: 1 })
        },
    )
    .expect("new snapshot page1");
    assert_eq!(hit_keys(&new_first), vec!["b"]);
    let new_token = new_first.next_cursor.clone().expect("new token");
    assert_eq!(new_token.snapshot_binding(), new_snapshot.binding_id());
    assert_eq!(
        hit_keys(
            &search(
                &new_snapshot,
                UnifiedRequest {
                    demand: QueryDemand::NoScores,
                    sort: numeric_sort(),
                    projection: fields_projection(),
                    after: Some(new_token),
                    ..UnifiedRequest::new(term("d", "alpha"), TopK { limit: 1 })
                }
            )
            .expect("new-PIT token")
        ),
        vec!["d"]
    );
    drop(new_snapshot);
    drop(reopened);
    drop(directory);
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

#[test]
fn perf07e_q05_query_mutation_selection() {
    use crate::contract::mutation::{
        DocumentPatch, MutationAction, MutationBatch, MutationCommand, MutationTarget,
        PatchOperation, QueryMutationSelector,
    };

    let (directory, mut writer) = unit_index();
    let before = writer.reader();
    let patch = DocumentPatch {
        operations: vec![PatchOperation::Set {
            field: "n".to_owned(),
            values: FieldValues::Single(FieldValue::I64(7)),
        }],
    };
    let alpha = term("d", "alpha");
    let phrase_d = Query::Phrase {
        field: "d".to_owned(),
        terms: vec!["alpha".to_owned(), "beta".to_owned()],
    };
    let phrase_f = Query::Phrase {
        field: "f".to_owned(),
        terms: vec!["alpha".to_owned(), "beta".to_owned()],
    };
    let rejections = [
        (alpha.clone(), 2u64, SelectorRejection::Limit(2, 3)),
        (
            phrase_d,
            3,
            SelectorRejection::Detail {
                field: "d",
                required: PostingsDetail::Positions,
                available: PostingsDetail::Docs,
            },
        ),
        (
            phrase_f,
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
        let result = writer.apply_batch(&batch, &NeverCancel);
        expect_selector_rejection(result, expected);
        // Rejected: generation, view and every value are unchanged.
        let current = writer.reader();
        assert_eq!(current.generation(), Some(1), "{expected:?}");
        assert_eq!(current.view_ordinal(), before.view_ordinal());
        assert_eq!(all_numeric(&current), all_numeric(&before), "{expected:?}");
        drop(current);
    }

    // The supported update matches a, b and d by ascending key.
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
    assert_eq!(response.outcomes.len(), 1);
    let outcome = &response.outcomes[0];
    assert_eq!(outcome.command_index, 0);
    assert_eq!(outcome.matched, 3);
    assert_eq!(
        outcome
            .keys
            .iter()
            .map(|key| key.key.as_str())
            .collect::<Vec<_>>(),
        vec!["a", "b", "d"]
    );
    for key in &outcome.keys {
        assert_eq!(key.intent, crate::contract::MutationIntent::Upsert);
        assert_eq!(key.revision, Some(2));
        assert!(!key.replayed);
    }
    assert!(!response.replayed);
    let committed = writer.commit().expect("commit update");
    assert_eq!(committed.generation, 2);
    let updated = writer.reader();
    let numeric = all_numeric(&updated);
    let value_of = |key_value: &str| {
        numeric
            .iter()
            .find(|(key, _)| key == key_value)
            .unwrap_or_else(|| panic!("missing {key_value}"))
            .1
    };
    for value in ["a", "b", "d"] {
        assert_eq!(value_of(value), 7, "{value} patched");
    }
    for (value, n) in [("c", 20i64), ("e", 40), ("f", 50)] {
        assert_eq!(value_of(value), n, "{value} unchanged");
    }
    // Lexical originals are preserved.
    let request = UnifiedRequest {
        sort: numeric_sort(),
        projection: fields_projection(),
        ..UnifiedRequest::new(Query::MatchAll, TopK { limit: 10 })
    };
    let all = search(&updated, request).expect("all docs");
    let a_fields = all
        .hits
        .iter()
        .find(|hit| hit.key.as_str() == "a")
        .expect("a")
        .fields
        .clone();
    assert_eq!(
        field_of(&a_fields, "d"),
        &FieldValues::Multi(vec![FieldValue::Text("alpha alpha beta".to_owned())]),
        "lexical originals preserved"
    );
    // The held pre-update snapshot keeps the original value.
    let held_numeric = all_numeric(&before);
    assert_eq!(
        held_numeric
            .iter()
            .find(|(key, _)| key == "a")
            .expect("a")
            .1,
        30,
        "old snapshot keeps the original"
    );
    drop(updated);
    drop(before);

    // Reopen: the patched values and declared capability persist.
    let reopened =
        Index::open_existing(Arc::clone(&directory), unit_schema(), registry()).expect("reopen");
    let reopened_snapshot = reopened.snapshot();
    assert_eq!(reopened_snapshot.generation(), Some(2));
    {
        let guard = reopened_snapshot.open_segment_reader(0).expect("guard");
        let reader = guard.reader();
        let d_id = reader.schema().field_id("d").expect("d");
        assert_eq!(
            reader.schema().field(d_id).expect("d").postings_detail,
            PostingsDetail::Docs
        );
    }
    assert_eq!(
        all_numeric(&reopened_snapshot)
            .iter()
            .find(|(key, _)| key == "a")
            .expect("a")
            .1,
        7,
        "patched value persists"
    );
    drop(reopened_snapshot);
    drop(reopened);

    // A fresh index: idempotency-keyed batch plus an exact replay.
    let fresh_directory: Arc<dyn Directory> = Arc::new(MemoryDirectory::new());
    let fresh =
        Index::create(Arc::clone(&fresh_directory), unit_schema(), registry()).expect("create");
    let mut fresh_writer = fresh.writer().expect("writer");
    for document in [
        unit_document("a", Some(&["alpha alpha beta"]), 30),
        unit_document("b", Some(&["alpha gamma"]), 10),
        unit_document("c", Some(&["beta gamma gamma"]), 20),
        unit_document("d", Some(&["alpha beta", "gamma alpha"]), 10),
        unit_document("e", None, 40),
        unit_document("f", Some(&[]), 50),
    ] {
        fresh_writer.insert(document).expect("insert");
    }
    fresh_writer.commit().expect("commit fresh");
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
    assert!(!first_run.replayed);
    let first_revisions: Vec<Option<u64>> = first_run.outcomes[0]
        .keys
        .iter()
        .map(|key| key.revision)
        .collect();
    let replay = fresh_writer
        .apply_batch(&batch, &NeverCancel)
        .expect("replayed batch");
    assert!(replay.replayed, "the identical request is a replay");
    assert_eq!(
        replay.outcomes[0]
            .keys
            .iter()
            .map(|key| key.revision)
            .collect::<Vec<_>>(),
        first_revisions,
        "replay allocates no new revision"
    );
    drop(fresh_writer);
    drop(fresh);
    drop(fresh_directory);
    drop(writer);
    drop(directory);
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
            .collect::<Vec<_>>()
            .len(),
        3,
        "c/e/f"
    );
    assert!(response.hits.iter().all(|hit| hit.score == 0.0));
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
        for (hit, expected) in scored.hits.iter().zip(expected) {
            assert_eq!(hit.score.to_bits(), expected.to_bits(), "{field}");
        }
    }
    // Reduced phrase rejects.
    assert!(matches!(
        legacy.search(
            &Query::Phrase {
                field: "f".to_owned(),
                terms: vec!["alpha".to_owned(), "beta".to_owned()],
            },
            TopK { limit: 10 },
            &Budgets::new(),
            &NeverCancel,
        ),
        Err(crate::search::SearchError::Query(
            crate::contract::error::QueryError::InvalidQuery(
                crate::contract::error::InvalidQueryReason::UnsupportedPostingsDetail { .. }
            )
        ))
    ));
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
        test_observation::reset_scorer_calls();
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
        assert_eq!(response.total_hits, 24);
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
        assert_eq!(test_observation::generic_scorer_calls(), 0);
        assert_eq!(test_observation::single_term_scorer_calls(), 0);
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
        assert_eq!(test_observation::generic_scorer_calls(), 0);
        assert!(response.hits.iter().all(|hit| hit.score.is_none()));
    }
    drop(route_snapshot);
    drop(route_writer);
    drop(route_directory);
}
