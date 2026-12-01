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

/// The independent BM25 contribution for (tf, dl) with N=6, df=3, total=12.
fn bm25(tf: u64, dl: u64) -> f64 {
    let n = 6.0_f64;
    let df = 3.0_f64;
    let total_length = 12.0_f64;
    let avgdl = total_length / n;
    let idf = (1.0_f64 + (n - df + 0.5) / (df + 0.5)).ln();
    let tf = tf as f64;
    let dl = dl as f64;
    0.0_f64 + (idf * (tf * (1.2 + 1.0)) / (tf + 1.2 * (1.0 - 0.75 + 0.75 * dl / avgdl)))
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
