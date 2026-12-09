//! PR 15G-B GB-R01 — real RustFS cold bootstrap with selective stored/key access.
//!
//! Ignored by default; the hosted pinned RustFS job must execute it.

#![cfg(feature = "s3")]

use std::sync::Arc;
use std::sync::OnceLock;

use quervant_core::analysis::{AnalyzerRegistry, CancellationFlag};
use quervant_core::contract::budget::Budgets;
use quervant_core::contract::document::{Cardinality, Document, DocumentKey, FieldValues};
use quervant_core::contract::query::Query;
use quervant_core::contract::result::QueryDemand;
use quervant_core::contract::result::{Projection, Sort, SortDirection, SortField, TopK};
use quervant_core::contract::schema::{FieldDefinition, FieldOptions, Schema};
use quervant_core::contract::value::{FieldType, FieldValue};
use quervant_core::index::IndexLimits;
use quervant_core::remote::{RemoteConfig, RemoteIndex, RemoteKeyPrefix};
use quervant_core::search::{SearchLimits, UnifiedRequest, UnifiedResponse, UnifiedSearcher};
use quervant_objectstore::{S3Config, S3ObjectStore};

fn schema() -> Schema {
    Schema::new(
        vec![
            FieldDefinition::new(
                "title",
                FieldType::Text,
                Cardinality::Single,
                FieldOptions::indexed_stored(),
            )
            .with_analyzer("standard_folded"),
            FieldDefinition::new(
                "n",
                FieldType::I64,
                Cardinality::Single,
                FieldOptions::new(false, true, true),
            ),
            FieldDefinition::new(
                "tag",
                FieldType::Keyword,
                Cardinality::Single,
                FieldOptions::new(true, true, true),
            )
            .with_normalizer("keyword"),
        ],
        None,
    )
    .expect("schema")
}

fn registry() -> AnalyzerRegistry {
    AnalyzerRegistry::builtin()
}

fn document(key: &str, title: &str, n: i64) -> Document {
    let mut document = Document::new(DocumentKey::new(key).expect("key"));
    document
        .insert(
            "title",
            FieldValues::Single(FieldValue::Text(title.to_owned())),
        )
        .expect("title");
    document
        .insert("n", FieldValues::Single(FieldValue::I64(n)))
        .expect("n");
    document
        .insert(
            "tag",
            FieldValues::Single(FieldValue::Keyword(format!("t{n}"))),
        )
        .expect("tag");
    document
}

fn run_id() -> u128 {
    static RUN: OnceLock<u128> = OnceLock::new();
    *RUN.get_or_init(|| {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or(0)
    })
}

fn remote_config() -> RemoteConfig {
    let workspace = std::env::temp_dir().join(format!(
        "quervant-pr15g-b-r01-{}-{}",
        std::process::id(),
        run_id()
    ));
    RemoteConfig::new(
        RemoteKeyPrefix::parse(format!(
            "pr15g-b/gb-r01-{}-{}",
            std::process::id(),
            run_id()
        ))
        .expect("prefix"),
        workspace,
    )
}

fn require_env() -> (String, String, String, String, String) {
    let endpoint =
        std::env::var("QUERVANT_RUSTFS_ENDPOINT").expect("QUERVANT_RUSTFS_ENDPOINT must be set");
    let bucket = std::env::var("QUERVANT_RUSTFS_BUCKET").expect("QUERVANT_RUSTFS_BUCKET");
    let access = std::env::var("QUERVANT_RUSTFS_ACCESS_KEY").expect("QUERVANT_RUSTFS_ACCESS_KEY");
    let secret = std::env::var("QUERVANT_RUSTFS_SECRET_KEY").expect("QUERVANT_RUSTFS_SECRET_KEY");
    let region = std::env::var("QUERVANT_RUSTFS_REGION").unwrap_or_else(|_| "us-east-1".to_owned());
    assert!(!endpoint.trim().is_empty());
    assert!(!bucket.trim().is_empty());
    assert!(!access.trim().is_empty());
    assert!(!secret.trim().is_empty());
    assert!(endpoint.starts_with("http://"));
    (endpoint, bucket, access, secret, region)
}

fn run(body: impl std::future::Future<Output = ()> + Send + 'static) {
    let handle = std::thread::Builder::new()
        .name("pr15g-b-rustfs".to_owned())
        .stack_size(32 * 1024 * 1024)
        .spawn(move || {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .expect("tokio runtime");
            runtime.block_on(body);
        })
        .expect("spawn");
    handle.join().expect("real RustFS test panicked");
}

fn request(query: Query, sort: Sort, top_k: usize) -> UnifiedRequest {
    let mut request = UnifiedRequest::new(query, TopK::new(top_k).expect("top-k"));
    request.sort = sort;
    request.projection =
        Projection::Fields(vec!["title".to_owned(), "n".to_owned(), "tag".to_owned()]);
    request
}

fn search(
    snapshot: &quervant_core::index::ReaderSnapshot,
    request: &UnifiedRequest,
) -> UnifiedResponse {
    UnifiedSearcher::new(snapshot, &schema(), &registry(), SearchLimits::default())
        .search(request, &Budgets::new(), &CancellationFlag::new())
        .expect("unified search")
}

fn keys(response: &UnifiedResponse) -> Vec<String> {
    response
        .hits
        .iter()
        .map(|hit| hit.key.as_str().to_owned())
        .collect()
}

#[test]
#[ignore = "requires a running pinned RustFS instance"]
fn gb_r01_real_rustfs_cold_bootstrap_selected_access() {
    run(async {
        let (endpoint, bucket, access, secret, region) = require_env();
        let store = Arc::new(
            S3ObjectStore::new(S3Config::rustfs(endpoint, region, bucket, access, secret))
                .expect("config"),
        );
        store.create_bucket_if_absent().await.expect("bucket");
        let config = remote_config();
        let workspace = config.workspace_root().to_path_buf();

        let index = RemoteIndex::create(
            Arc::clone(&store),
            config.clone(),
            schema(),
            registry(),
            IndexLimits::default(),
        )
        .await
        .expect("create");
        {
            let mut writer = index.writer().await.expect("writer");
            for i in 0..20i64 {
                let title = if i == 0 { "rare" } else { "common" };
                writer
                    .insert(document(&format!("d{i:02}"), title, i))
                    .expect("insert");
            }
            assert_eq!(writer.commit().await.expect("commit").generation, 1);
        }
        std::fs::remove_dir_all(&workspace).expect("remove disposable workspace");
        let reopened = RemoteIndex::open_existing(
            Arc::clone(&store),
            config.clone(),
            schema(),
            registry(),
            IndexLimits::default(),
        )
        .await
        .expect("cold reopen");
        assert_eq!(reopened.generation(), Some(1));
        let snapshot = reopened.snapshot();

        let rare_request = request(
            Query::Term {
                field: "title".into(),
                value: FieldValue::Text("rare".into()),
            },
            Sort::default(),
            10,
        );
        let rare = search(&snapshot, &rare_request);
        assert_eq!(rare.total_hits, 1);
        assert_eq!(keys(&rare), vec!["d00"]);
        assert_eq!(
            rare.hits[0].fields,
            vec![
                (
                    "title".to_owned(),
                    FieldValues::Single(FieldValue::Text("rare".into()))
                ),
                ("n".to_owned(), FieldValues::Single(FieldValue::I64(0))),
                (
                    "tag".to_owned(),
                    FieldValues::Single(FieldValue::Keyword("t0".into()))
                ),
            ]
        );

        let sorted_request = request(
            Query::MatchAll,
            Sort::new(vec![SortField::new("n", SortDirection::Asc)]),
            20,
        );
        let sorted = search(&snapshot, &sorted_request);
        assert_eq!(sorted.total_hits, 20);
        assert_eq!(
            keys(&sorted),
            (0..20).map(|i| format!("d{i:02}")).collect::<Vec<_>>()
        );
        assert_eq!(
            sorted.hits[3].fields,
            vec![
                (
                    "title".to_owned(),
                    FieldValues::Single(FieldValue::Text("common".into()))
                ),
                ("n".to_owned(), FieldValues::Single(FieldValue::I64(3))),
                (
                    "tag".to_owned(),
                    FieldValues::Single(FieldValue::Keyword("t3".into()))
                ),
            ]
        );

        let before = reopened.transfer_stats().requests();
        let rare_again = search(&snapshot, &rare_request);
        let sorted_again = search(&snapshot, &sorted_request);
        assert_eq!(keys(&rare_again), vec!["d00"]);
        assert_eq!(keys(&sorted_again), keys(&sorted));
        assert_eq!(
            reopened.transfer_stats().requests(),
            before,
            "warm selective reread must not add provider GETs"
        );

        drop(snapshot);
        drop(reopened);
        let _ = std::fs::remove_dir_all(&workspace);
    });
}

/// PERF-07-A RF01 — real RustFS cold multi-hit projection and warm reread.
#[test]
#[ignore = "requires a running pinned RustFS instance"]
fn perf07a_rf01_real_rustfs_multi_hit_cold_and_warm_projection() {
    run(async {
        let (endpoint, bucket, access, secret, region) = require_env();
        let store = Arc::new(
            S3ObjectStore::new(S3Config::rustfs(endpoint, region, bucket, access, secret))
                .expect("config"),
        );
        store.create_bucket_if_absent().await.expect("bucket");

        let workspace = std::env::temp_dir().join(format!(
            "quervant-perf07a-rf01-{}-{}",
            std::process::id(),
            run_id()
        ));
        assert!(!workspace.exists(), "unique disposable workspace");
        let config = RemoteConfig::new(
            RemoteKeyPrefix::parse(format!("perf07-a/rf01-{}-{}", std::process::id(), run_id()))
                .expect("prefix"),
            workspace.clone(),
        );

        let index = RemoteIndex::create(
            Arc::clone(&store),
            config.clone(),
            schema(),
            registry(),
            IndexLimits::default(),
        )
        .await
        .expect("create");
        {
            let mut writer = index.writer().await.expect("writer");
            for i in 0..1100i64 {
                writer
                    .insert(document(&format!("d{i:05}"), "common", i))
                    .expect("insert");
            }
            assert_eq!(writer.commit().await.expect("commit").generation, 1);
        }
        drop(index);
        std::fs::remove_dir_all(&workspace).expect("remove disposable workspace");

        let reopened = RemoteIndex::open_existing(
            Arc::clone(&store),
            config.clone(),
            schema(),
            registry(),
            IndexLimits::default(),
        )
        .await
        .expect("cold reopen");
        assert_eq!(reopened.generation(), Some(1));
        let snapshot = reopened.snapshot();
        assert_eq!(snapshot.segment_count(), 1, "one committed segment");
        assert_eq!(snapshot.segments()[0].doc_count(), 1100);

        let mut checks = 0usize;
        let mut provider_baseline = None;
        let mut cold_responses: Vec<UnifiedResponse> = Vec::with_capacity(4);
        let mut requests = 0usize;
        let mut parity_pairs = 0usize;
        for pass in 0..2usize {
            for direction in [SortDirection::Asc, SortDirection::Desc] {
                for k in [10usize, 100] {
                    let expected: Vec<usize> = match direction {
                        SortDirection::Asc => (0..k).collect(),
                        SortDirection::Desc => (1100 - k..1100).rev().collect(),
                    };
                    let request = request(
                        Query::MatchAll,
                        Sort::new(vec![SortField::new("n", direction)]),
                        k,
                    );
                    let response = search(&snapshot, &request);
                    assert_eq!(response.total_hits, 1100, "pass {pass} {direction:?} K={k}");
                    assert_eq!(response.hits.len(), k);
                    assert!(response.aggregation.is_none());
                    assert!(response.next_cursor.is_some());
                    assert_eq!(response.generation, snapshot.generation());
                    assert_eq!(response.view_ordinal, snapshot.view_ordinal());
                    let expected_keys: Vec<String> =
                        expected.iter().map(|i| format!("d{i:05}")).collect();
                    assert_eq!(keys(&response), expected_keys, "literal keys");
                    for (rank, index) in expected.iter().enumerate() {
                        let hit = &response.hits[rank];
                        assert_eq!(hit.key.as_str(), format!("d{index:05}"));
                        assert_eq!(
                            hit.fields,
                            vec![
                                (
                                    "title".to_owned(),
                                    FieldValues::Single(FieldValue::Text("common".into()))
                                ),
                                (
                                    "n".to_owned(),
                                    FieldValues::Single(FieldValue::I64(*index as i64))
                                ),
                                (
                                    "tag".to_owned(),
                                    FieldValues::Single(FieldValue::Keyword(format!("t{index}")))
                                ),
                            ],
                            "complete ordered projection"
                        );
                        assert!(hit.score.is_none(), "typed-neutral MatchAll is unscored");
                        checks += 1;
                    }
                    let case_index = match direction {
                        SortDirection::Asc => 0usize,
                        SortDirection::Desc => 2usize,
                    } + if k == 10 { 0 } else { 1 };
                    if pass == 0 {
                        assert_eq!(cold_responses.len(), case_index);
                        cold_responses.push(response);
                    } else {
                        let cold = &cold_responses[case_index];
                        assert_eq!(
                            &response, cold,
                            "{direction:?} K={k}: complete cold/warm response parity"
                        );
                        parity_pairs += 1;
                        eprintln!(
                            "PERF07-A F1 RF01 pair={case_index} direction={direction:?} K={k} full_response_equal=true"
                        );
                    }
                    requests += 1;
                }
            }
            if pass == 0 {
                provider_baseline = Some(reopened.transfer_stats().requests());
            }
        }
        assert_eq!(checks, 440, "two passes over K=10/100 in both directions");
        assert_eq!(cold_responses.len(), 4, "four cold responses retained");
        assert_eq!(requests, 8, "four cases in each of two passes");
        assert_eq!(parity_pairs, 4, "four complete cold/warm response pairs");
        let provider_after = reopened.transfer_stats().requests();
        assert_eq!(
            provider_after,
            provider_baseline.expect("baseline"),
            "warm reread must not add provider requests"
        );

        drop(snapshot);
        drop(reopened);
        let _ = std::fs::remove_dir_all(&workspace);
        eprintln!(
            "PERF07-A RF01 checks={checks} segment-docs=1100 requests={requests} parity_pairs={parity_pairs} provider_before={} provider_after={provider_after}",
            provider_baseline.expect("baseline")
        );
    });
}
// PERF07B_TESTS_BEGIN
/// The frozen scalar BM25 expression used by the real-service corpus.
fn perf07b_oracle(tf: u64, dl: u64, df: u64, n: u64, total_length: u64) -> f64 {
    let avgdl = total_length as f64 / n as f64;
    let idf = (1.0_f64 + (n as f64 - df as f64 + 0.5) / (df as f64 + 0.5)).ln();
    let tf = tf as f64;
    let dl = dl as f64;
    0.0_f64 + (idf * (tf * (1.2 + 1.0)) / (tf + 1.2 * (1.0 - 0.75 + 0.75 * dl / avgdl)))
}

fn perf07b_n_sort(direction: SortDirection) -> Sort {
    let mut field = SortField::new("n", direction);
    field.missing = quervant_core::contract::result::MissingValuePosition::Last;
    Sort::new(vec![field])
}

fn perf07b_title(index: usize) -> String {
    let mut words: Vec<&str> = vec!["alpha"; 1 + index % 4];
    words.extend(std::iter::repeat_n("gamma", index % 5));
    words.join(" ")
}

fn perf07b_doc_key(index: usize) -> String {
    format!("d{index:05}")
}

fn perf07b_doc(index: usize) -> Document {
    document(&perf07b_doc_key(index), &perf07b_title(index), index as i64)
}

/// PERF-07-B RF01: real RustFS cold bootstrap plus warm non-positional reuse.
#[test]
#[ignore = "requires a running pinned RustFS instance"]
fn perf07b_rf01_real_rustfs_lexical_cold_and_warm() {
    run(async {
        let (endpoint, bucket, access, secret, region) = require_env();
        let store = Arc::new(
            S3ObjectStore::new(S3Config::rustfs(endpoint, region, bucket, access, secret))
                .expect("config"),
        );
        store.create_bucket_if_absent().await.expect("bucket");
        let run_id = run_id();
        let config = RemoteConfig::new(
            RemoteKeyPrefix::parse(format!("perf07-b/rf01-{}-{}", std::process::id(), run_id))
                .expect("prefix"),
            std::env::temp_dir().join(format!(
                "quervant-perf07b-rf01-{}-{}",
                std::process::id(),
                run_id
            )),
        );
        let workspace = config.workspace_root().to_path_buf();

        let index = RemoteIndex::create(
            Arc::clone(&store),
            config.clone(),
            schema(),
            registry(),
            IndexLimits::default(),
        )
        .await
        .expect("create");
        {
            let mut writer = index.writer().await.expect("writer");
            for position in 0..260usize {
                writer.insert(perf07b_doc(position)).expect("insert");
            }
            assert_eq!(writer.commit().await.expect("commit").generation, 1);
        }
        drop(index);
        std::fs::remove_dir_all(&workspace).expect("remove disposable workspace");

        let reopened = RemoteIndex::open_existing(
            Arc::clone(&store),
            config.clone(),
            schema(),
            registry(),
            IndexLimits::default(),
        )
        .await
        .expect("cold reopen");
        assert_eq!(reopened.generation(), Some(1));
        let snapshot = reopened.snapshot();
        assert_eq!(snapshot.segment_count(), 1, "one committed segment");
        assert_eq!(snapshot.document_count(), 260, "260 committed documents");

        let total_length: u64 = (0..260)
            .map(|index| (1 + index % 4 + index % 5) as u64)
            .sum();
        assert_eq!(total_length, 1170, "literal token total");

        let term = || Query::Term {
            field: "title".into(),
            value: FieldValue::Text("alpha".into()),
        };
        let prefix = || Query::Prefix {
            field: "title".into(),
            prefix: "al".into(),
        };
        let phrase = || Query::Phrase {
            field: "title".into(),
            terms: vec!["alpha".into(), "alpha".into()],
        };

        struct Shape {
            label: &'static str,
            query: Query,
            total: u64,
            phrase: bool,
        }
        let shapes = vec![
            Shape {
                label: "term-alpha",
                query: term(),
                total: 260,
                phrase: false,
            },
            Shape {
                label: "prefix-al",
                query: prefix(),
                total: 260,
                phrase: false,
            },
            Shape {
                label: "phrase-alpha-alpha",
                query: phrase(),
                total: 195,
                phrase: true,
            },
        ];

        // Every exact first-pass request, kept so the repeat pass is identical.
        let mut requests_done: Vec<(String, UnifiedRequest, UnifiedResponse)> = Vec::new();
        let mut per_hit = 0usize;

        for shape in &shapes {
            for direction in [SortDirection::Asc, SortDirection::Desc] {
                let mut order: Vec<usize> = (0..260)
                    .filter(|index| !shape.phrase || index % 4 != 0)
                    .collect();
                assert_eq!(order.len() as u64, shape.total, "literal membership");
                if matches!(direction, SortDirection::Desc) {
                    order.reverse();
                }
                let base = request(shape.query.clone(), perf07b_n_sort(direction), 10);
                let page1 = search(&snapshot, &base);
                let mut page2_request = base.clone();
                page2_request.after = page1.next_cursor.clone();
                let page2 = search(&snapshot, &page2_request);
                for (name, page, offset, exact) in [
                    ("page1", &page1, 0usize, base.clone()),
                    ("page2", &page2, 10usize, page2_request.clone()),
                ] {
                    let label = format!("{}/{direction:?}/{name}", shape.label);
                    assert_eq!(page.total_hits, shape.total, "{label}: total");
                    assert_eq!(page.hits.len(), 10, "{label}: ten hits");
                    assert_eq!(
                        page.generation,
                        snapshot.generation(),
                        "{label}: generation"
                    );
                    assert_eq!(
                        page.view_ordinal,
                        snapshot.view_ordinal(),
                        "{label}: view ordinal"
                    );
                    assert!(page.aggregation.is_none(), "{label}: no aggregation");
                    assert!(page.next_cursor.is_some(), "{label}: another page");
                    assert_eq!(
                        keys(page),
                        order[offset..offset + 10]
                            .iter()
                            .map(|index| perf07b_doc_key(*index))
                            .collect::<Vec<_>>(),
                        "{label}: literal key order"
                    );
                    for (rank, hit) in page.hits.iter().enumerate() {
                        let index = order[offset + rank];
                        assert_eq!(
                            hit.fields,
                            vec![
                                (
                                    "title".to_owned(),
                                    FieldValues::Single(FieldValue::Text(perf07b_title(index)))
                                ),
                                (
                                    "n".to_owned(),
                                    FieldValues::Single(FieldValue::I64(index as i64))
                                ),
                                (
                                    "tag".to_owned(),
                                    FieldValues::Single(FieldValue::Keyword(format!("t{index}")))
                                ),
                            ],
                            "{label}: rank {rank} complete fields"
                        );
                        let score = hit
                            .score
                            .unwrap_or_else(|| panic!("{label}: rank {rank} scored"));
                        if !shape.phrase {
                            assert_eq!(
                                score.to_bits(),
                                perf07b_oracle(
                                    (1 + index % 4) as u64,
                                    (1 + index % 4 + index % 5) as u64,
                                    260,
                                    260,
                                    total_length,
                                )
                                .to_bits(),
                                "{label}: rank {rank} literal score bits"
                            );
                        }
                        per_hit += 1;
                    }
                    requests_done.push((label, exact, page.clone()));
                }
            }
        }

        // Singleton keyword hit: its own literal oracle.
        let singleton_request = request(
            Query::Term {
                field: "tag".into(),
                value: FieldValue::Keyword("t7".into()),
            },
            perf07b_n_sort(SortDirection::Asc),
            10,
        );
        let singleton = search(&snapshot, &singleton_request);
        assert_eq!(singleton.total_hits, 1, "singleton total");
        assert_eq!(keys(&singleton), vec!["d00007"], "singleton key");
        assert!(singleton.next_cursor.is_none(), "singleton: no cursor");
        assert_eq!(
            singleton.hits[0].score.map(f64::to_bits),
            Some(perf07b_oracle(1, 1, 1, 260, 260).to_bits()),
            "singleton: literal score bits"
        );
        assert_eq!(
            singleton.generation,
            snapshot.generation(),
            "singleton: generation"
        );
        assert_eq!(
            singleton.view_ordinal,
            snapshot.view_ordinal(),
            "singleton: view ordinal"
        );
        assert!(singleton.aggregation.is_none(), "singleton: no aggregation");
        assert_eq!(
            singleton.hits[0].fields,
            vec![
                (
                    "title".to_owned(),
                    FieldValues::Single(FieldValue::Text(
                        "alpha alpha alpha alpha gamma gamma".to_owned()
                    ))
                ),
                ("n".to_owned(), FieldValues::Single(FieldValue::I64(7))),
                (
                    "tag".to_owned(),
                    FieldValues::Single(FieldValue::Keyword("t7".to_owned()))
                ),
            ],
            "singleton: complete literal projection"
        );
        per_hit += 1;
        requests_done.push(("singleton".to_owned(), singleton_request, singleton));

        // Absent term.
        let absent_request = request(
            Query::Term {
                field: "title".into(),
                value: FieldValue::Text("never".into()),
            },
            perf07b_n_sort(SortDirection::Asc),
            10,
        );
        let absent = search(&snapshot, &absent_request);
        assert_eq!(absent.total_hits, 0, "absent: total");
        assert!(absent.hits.is_empty(), "absent: empty page");
        assert!(absent.next_cursor.is_none(), "absent: no cursor");
        assert_eq!(
            absent.generation,
            snapshot.generation(),
            "absent: generation"
        );
        assert_eq!(
            absent.view_ordinal,
            snapshot.view_ordinal(),
            "absent: view ordinal"
        );
        assert!(absent.aggregation.is_none(), "absent: no aggregation");
        requests_done.push(("absent".to_owned(), absent_request, absent));

        assert_eq!(requests_done.len(), 14, "RF01 fourteen first-pass requests");
        let provider_before = reopened.transfer_stats().requests();

        // Repeat every exact request (including its `after` cursor).
        for (label, exact, first) in &requests_done {
            let repeated = search(&snapshot, exact);
            assert_eq!(
                repeated, *first,
                "{label}: repeated response is fully equal"
            );
            let bits = |response: &UnifiedResponse| -> Vec<Option<u64>> {
                response
                    .hits
                    .iter()
                    .map(|hit| hit.score.map(f64::to_bits))
                    .collect()
            };
            assert_eq!(
                bits(&repeated),
                bits(first),
                "{label}: explicit score-bit comparison"
            );
        }
        let provider_after = reopened.transfer_stats().requests();
        assert_eq!(
            provider_after, provider_before,
            "warm repeats add no provider requests"
        );

        drop(snapshot);
        drop(reopened);
        drop(store);
        let _ = std::fs::remove_dir_all(&workspace);
        assert_eq!(requests_done.len() * 2, 28, "28 successful requests");
        assert_eq!(per_hit, 121, "121 per-hit checks per pass");
        eprintln!(
            "PERF07B RF01 requests=28 pairs=14 per-hit={} provider_before={provider_before} provider_after={provider_after}",
            per_hit * 2
        );
    });
}
// PERF07B_TESTS_END

// PERF-07-C RF01 — real pinned RustFS effective-live PIT and mutations.

fn perf07c_rf01_fields(title: &str, n: i64) -> Vec<(String, FieldValues)> {
    vec![
        (
            "title".to_owned(),
            FieldValues::Single(FieldValue::Text(title.to_owned())),
        ),
        ("n".to_owned(), FieldValues::Single(FieldValue::I64(n))),
        (
            "tag".to_owned(),
            FieldValues::Single(FieldValue::Keyword(format!("t{n}"))),
        ),
    ]
}

fn perf07c_rf01_walk(
    snapshot: &quervant_core::index::ReaderSnapshot,
    query: Query,
    top_k: usize,
    expected: &[(&str, &str, i64, f64)],
    checked_cursors: &mut usize,
) -> Vec<UnifiedResponse> {
    use quervant_core::search::SortValue;

    assert!(top_k > 0, "RF01 top_k must be positive");
    let expected_pages = expected.len().div_ceil(top_k).max(1);
    let mut pages = Vec::new();
    let mut after = None;
    for page_index in 0..expected_pages {
        let start = page_index * top_k;
        let end = (start + top_k).min(expected.len());
        let mut page = request(query.clone(), perf07b_n_sort(SortDirection::Asc), top_k);
        page.after = after;
        let response = search(snapshot, &page);
        assert_eq!(response.total_hits, expected.len() as u64, "RF01 total");
        assert_eq!(
            response.generation,
            snapshot.generation(),
            "RF01 generation"
        );
        assert_eq!(
            response.view_ordinal,
            snapshot.view_ordinal(),
            "RF01 view ordinal"
        );
        assert!(response.aggregation.is_none(), "RF01 aggregation");
        assert_eq!(
            response.hits.len(),
            end - start,
            "RF01 page {page_index} size"
        );
        assert_eq!(
            response
                .hits
                .iter()
                .map(|hit| hit.key.as_str().to_owned())
                .collect::<Vec<_>>(),
            expected[start..end]
                .iter()
                .map(|(key, _, _, _)| (*key).to_owned())
                .collect::<Vec<_>>(),
            "RF01 page {page_index} keys"
        );
        for (rank, hit) in (start..).zip(response.hits.iter()) {
            let (key, title, n, score) = expected[rank];
            assert_eq!(hit.key.as_str(), key, "RF01 key");
            assert_eq!(
                hit.fields,
                perf07c_rf01_fields(title, n),
                "RF01 projection for {key}"
            );
            assert_eq!(
                hit.score.expect("RF01 scored").to_bits(),
                score.to_bits(),
                "RF01 score bits for {key}"
            );
        }
        let has_more = page_index + 1 < expected_pages;
        assert_eq!(
            response.next_cursor.is_some(),
            has_more,
            "RF01 page {page_index} cursor presence"
        );
        if let Some(cursor) = &response.next_cursor {
            let (last_key, _, last_n, _) = expected[end - 1];
            assert_eq!(
                cursor.snapshot_binding(),
                snapshot.binding_id(),
                "RF01 cursor binding"
            );
            assert_eq!(cursor.last_key().as_str(), last_key, "RF01 cursor last key");
            assert_eq!(
                cursor.last_sort_values(),
                &[SortValue::Value(FieldValue::I64(last_n))],
                "RF01 cursor last sort value"
            );
            assert_eq!(cursor.last_score(), None, "RF01 cursor last score");
            *checked_cursors += 1;
        }
        after = response.next_cursor.clone();
        pages.push(response);
    }
    assert!(after.is_none(), "RF01 final cursor");
    assert_eq!(pages.len(), expected_pages, "RF01 fixed page schedule");
    let walked: Vec<String> = pages
        .iter()
        .flat_map(|page| page.hits.iter().map(|hit| hit.key.as_str().to_owned()))
        .collect();
    assert_eq!(
        walked,
        expected
            .iter()
            .map(|(key, _, _, _)| (*key).to_owned())
            .collect::<Vec<_>>(),
        "RF01 walked keys"
    );
    pages
}

#[test]
#[ignore = "requires a running pinned RustFS instance"]
fn perf07c_rf01_real_rustfs_effective_live_pit_mutations() {
    run(async {
        use quervant_core::contract::document::{MutationIntent, MutationRequest};
        use quervant_core::contract::error::{InvalidQueryReason, QueryError};
        use quervant_core::search::SearchError;

        let (endpoint, bucket, access, secret, region) = require_env();
        let store = Arc::new(
            S3ObjectStore::new(S3Config::rustfs(endpoint, region, bucket, access, secret))
                .expect("config"),
        );
        store.create_bucket_if_absent().await.expect("bucket");
        let run = run_id();
        let prefix = format!("perf07c/rf01-{}-{}", std::process::id(), run);
        let workspace_for = |suffix: &str| {
            std::env::temp_dir().join(format!(
                "quervant-perf07c-rf01-{}-{run}-{suffix}",
                std::process::id()
            ))
        };
        let config_for = |suffix: &str| {
            RemoteConfig::new(
                RemoteKeyPrefix::parse(prefix.clone()).expect("prefix"),
                workspace_for(suffix),
            )
        };

        // g1: a(alpha,1), b(alpha alpha,2), c(beta,3).
        {
            let config = config_for("initial");
            let workspace = config.workspace_root().to_path_buf();
            let index = RemoteIndex::create(
                Arc::clone(&store),
                config.clone(),
                schema(),
                registry(),
                IndexLimits::default(),
            )
            .await
            .expect("create");
            {
                let mut writer = index.writer().await.expect("writer");
                writer.insert(document("a", "alpha", 1)).expect("insert a");
                writer
                    .insert(document("b", "alpha alpha", 2))
                    .expect("insert b");
                writer.insert(document("c", "beta", 3)).expect("insert c");
                assert_eq!(writer.commit().await.expect("commit").generation, 1);
            }
            drop(index);
            std::fs::remove_dir_all(&workspace).expect("remove initial workspace");
        }

        // Cold open g1 from an empty disposable workspace.
        let g1_config = config_for("g1");
        let g1_workspace = g1_config.workspace_root().to_path_buf();
        let reopened = RemoteIndex::open_existing(
            Arc::clone(&store),
            g1_config.clone(),
            schema(),
            registry(),
            IndexLimits::default(),
        )
        .await
        .expect("cold reopen g1");
        assert_eq!(reopened.generation(), Some(1));
        assert_eq!(reopened.snapshot().document_count(), 3);
        let old_pit = reopened.pin().expect("old PIT");
        let old = Arc::clone(old_pit.snapshot());

        let alpha = || Query::Term {
            field: "title".into(),
            value: FieldValue::Text("alpha".into()),
        };
        let beta = || Query::Term {
            field: "title".into(),
            value: FieldValue::Text("beta".into()),
        };
        let old_alpha_expect = [
            ("a", "alpha", 1, perf07b_oracle(1, 1, 2, 3, 4)),
            ("b", "alpha alpha", 2, perf07b_oracle(2, 2, 2, 3, 4)),
        ];
        let old_beta_expect = [("c", "beta", 3, perf07b_oracle(1, 1, 1, 3, 4))];

        let mut requests = 0usize;
        let mut per_hit = 0usize;
        let mut comparisons = 0usize;
        let mut checked_cursors = 0usize;

        // Phase 1: old first.
        let old_alpha =
            perf07c_rf01_walk(&old, alpha(), 1, &old_alpha_expect, &mut checked_cursors);
        requests += old_alpha.len();
        per_hit += old_alpha.iter().map(|p| p.hits.len()).sum::<usize>();
        let old_beta = perf07c_rf01_walk(&old, beta(), 3, &old_beta_expect, &mut checked_cursors);
        requests += old_beta.len();
        per_hit += old_beta.iter().map(|p| p.hits.len()).sum::<usize>();
        let provider_p1 = reopened.transfer_stats().requests();

        // Phase 2: old repeat.
        let old_alpha_repeat =
            perf07c_rf01_walk(&old, alpha(), 1, &old_alpha_expect, &mut checked_cursors);
        requests += old_alpha_repeat.len();
        per_hit += old_alpha_repeat.iter().map(|p| p.hits.len()).sum::<usize>();
        let old_beta_repeat =
            perf07c_rf01_walk(&old, beta(), 3, &old_beta_expect, &mut checked_cursors);
        requests += old_beta_repeat.len();
        per_hit += old_beta_repeat.iter().map(|p| p.hits.len()).sum::<usize>();
        assert_eq!(old_alpha_repeat, old_alpha, "old alpha repeat equality");
        assert_eq!(old_beta_repeat, old_beta, "old beta repeat equality");
        let provider_p2 = reopened.transfer_stats().requests();
        assert_eq!(provider_p2, provider_p1, "old repeat provider requests");
        comparisons += 1;

        // Mutate to g2: a -> beta beta, delete b, insert d.
        {
            let mut writer = reopened.writer().await.expect("writer");
            writer
                .apply(MutationRequest::upsert(document("a", "beta beta", 1)))
                .expect("upsert a");
            writer
                .apply(MutationRequest::delete(DocumentKey::new("b").expect("key")))
                .expect("delete b");
            writer
                .insert(document("d", "alpha alpha alpha", 4))
                .expect("insert d");
            let outcome = writer.commit().await.expect("commit g2");
            assert_eq!(outcome.generation, 2);
        }

        // Cold open g2 from a separate empty workspace.
        let g2_config = config_for("g2");
        let g2_workspace = g2_config.workspace_root().to_path_buf();
        let g2 = RemoteIndex::open_existing(
            Arc::clone(&store),
            g2_config.clone(),
            schema(),
            registry(),
            IndexLimits::default(),
        )
        .await
        .expect("cold reopen g2");
        assert_eq!(g2.generation(), Some(2));
        let new_snapshot = g2.snapshot();
        assert_eq!(new_snapshot.document_count(), 3);

        let new_alpha_expect = [("d", "alpha alpha alpha", 4, perf07b_oracle(3, 3, 1, 3, 6))];
        let new_beta_expect = [
            ("a", "beta beta", 1, perf07b_oracle(2, 2, 2, 3, 6)),
            ("c", "beta", 3, perf07b_oracle(1, 1, 2, 3, 6)),
        ];

        // Phase 3: new first.
        let new_alpha = perf07c_rf01_walk(
            &new_snapshot,
            alpha(),
            1,
            &new_alpha_expect,
            &mut checked_cursors,
        );
        requests += new_alpha.len();
        per_hit += new_alpha.iter().map(|p| p.hits.len()).sum::<usize>();
        let new_beta = perf07c_rf01_walk(
            &new_snapshot,
            beta(),
            3,
            &new_beta_expect,
            &mut checked_cursors,
        );
        requests += new_beta.len();
        per_hit += new_beta.iter().map(|p| p.hits.len()).sum::<usize>();
        assert_eq!(new_alpha.len(), 1, "new alpha single page");
        assert!(new_alpha[0].next_cursor.is_none());
        let provider_p3 = g2.transfer_stats().requests();

        // Phase 4: new repeat.
        let new_alpha_repeat = perf07c_rf01_walk(
            &new_snapshot,
            alpha(),
            1,
            &new_alpha_expect,
            &mut checked_cursors,
        );
        requests += new_alpha_repeat.len();
        per_hit += new_alpha_repeat.iter().map(|p| p.hits.len()).sum::<usize>();
        let new_beta_repeat = perf07c_rf01_walk(
            &new_snapshot,
            beta(),
            3,
            &new_beta_expect,
            &mut checked_cursors,
        );
        requests += new_beta_repeat.len();
        per_hit += new_beta_repeat.iter().map(|p| p.hits.len()).sum::<usize>();
        assert_eq!(new_alpha_repeat, new_alpha, "new alpha repeat equality");
        assert_eq!(new_beta_repeat, new_beta, "new beta repeat equality");
        let provider_p4 = g2.transfer_stats().requests();
        assert_eq!(provider_p4, provider_p3, "new repeat provider requests");
        comparisons += 1;

        // Phase 5: held old view after mutation.
        let old_alpha_after_mutation =
            perf07c_rf01_walk(&old, alpha(), 1, &old_alpha_expect, &mut checked_cursors);
        requests += old_alpha_after_mutation.len();
        per_hit += old_alpha_after_mutation
            .iter()
            .map(|p| p.hits.len())
            .sum::<usize>();
        let old_beta_after_mutation =
            perf07c_rf01_walk(&old, beta(), 3, &old_beta_expect, &mut checked_cursors);
        requests += old_beta_after_mutation.len();
        per_hit += old_beta_after_mutation
            .iter()
            .map(|p| p.hits.len())
            .sum::<usize>();
        assert_eq!(old_alpha_after_mutation, old_alpha, "held old alpha");
        assert_eq!(old_beta_after_mutation, old_beta, "held old beta");

        // Stale cursor from old alpha page 1 on g2.
        let old_cursor = old_alpha[0].next_cursor.clone().expect("old cursor");
        let mut stale = request(alpha(), perf07b_n_sort(SortDirection::Asc), 1);
        stale.after = Some(old_cursor);
        let error = UnifiedSearcher::new(
            &new_snapshot,
            &schema(),
            &registry(),
            SearchLimits::default(),
        )
        .search(&stale, &Budgets::new(), &CancellationFlag::new())
        .expect_err("stale cursor");
        assert!(
            matches!(
                error,
                SearchError::Query(QueryError::InvalidQuery(
                    InvalidQueryReason::CursorPitMismatch
                ))
            ),
            "stale cursor error: {error:?}"
        );

        // Real compaction followed by a tombstone-only remote publication.
        {
            let mut writer = g2.writer().await.expect("compaction writer");
            assert_eq!(writer.generation(), Some(2));
            assert_eq!(writer.reader().segment_count(), 2);
            assert_eq!(writer.reader().document_count(), 3);

            let merged = writer.compact().expect("real local compaction");
            assert!(!merged.no_op, "RF01 compaction must execute");
            assert_eq!(merged.generation, 3);
            assert_eq!(merged.documents, 3);
            assert_eq!(merged.segments_merged, 2);
            assert_eq!(writer.reader().segment_count(), 1);
            assert_eq!(writer.reader().document_count(), 3);

            let sentinel_key =
                DocumentKey::new("perf07c-rf01-absent-publish").expect("sentinel key");
            let deleted = writer
                .apply(MutationRequest::delete(sentinel_key.clone()))
                .expect("admit absent-key publication tombstone");
            assert_eq!(deleted.key, sentinel_key);
            assert_eq!(deleted.intent, MutationIntent::Delete);
            assert_eq!(deleted.revision, Some(1));
            assert!(!deleted.replayed);

            let published = writer.commit().await.expect("publish compacted segment");
            assert!(!published.no_op, "RF01 remote publication must execute");
            assert_eq!(published.generation, 4);
            assert_eq!(published.documents, 0);
            assert_eq!(published.segments_added, 0);
            assert_eq!(writer.reader().segment_count(), 1);
            assert_eq!(writer.reader().document_count(), 3);
        }

        let compacted_config = config_for("compacted");
        let compacted_workspace = compacted_config.workspace_root().to_path_buf();
        assert!(
            !compacted_workspace.exists(),
            "RF01 compacted workspace must be absent before cold open"
        );
        let compacted = RemoteIndex::open_existing(
            Arc::clone(&store),
            compacted_config.clone(),
            schema(),
            registry(),
            IndexLimits::default(),
        )
        .await
        .expect("cold reopen published compacted generation");
        assert_eq!(compacted.generation(), Some(4));
        let compacted_snapshot = compacted.snapshot();
        assert_eq!(compacted_snapshot.generation(), Some(4));
        assert_eq!(compacted_snapshot.segment_count(), 1);
        assert_eq!(compacted_snapshot.document_count(), 3);

        // Phase 6: compacted first.
        let compacted_alpha = perf07c_rf01_walk(
            &compacted_snapshot,
            alpha(),
            1,
            &new_alpha_expect,
            &mut checked_cursors,
        );
        requests += compacted_alpha.len();
        per_hit += compacted_alpha.iter().map(|p| p.hits.len()).sum::<usize>();
        let compacted_beta = perf07c_rf01_walk(
            &compacted_snapshot,
            beta(),
            3,
            &new_beta_expect,
            &mut checked_cursors,
        );
        requests += compacted_beta.len();
        per_hit += compacted_beta.iter().map(|p| p.hits.len()).sum::<usize>();
        let provider_p6 = compacted.transfer_stats().requests();

        // Phase 7: compacted repeat.
        let compacted_alpha_repeat = perf07c_rf01_walk(
            &compacted_snapshot,
            alpha(),
            1,
            &new_alpha_expect,
            &mut checked_cursors,
        );
        requests += compacted_alpha_repeat.len();
        per_hit += compacted_alpha_repeat
            .iter()
            .map(|p| p.hits.len())
            .sum::<usize>();
        let compacted_beta_repeat = perf07c_rf01_walk(
            &compacted_snapshot,
            beta(),
            3,
            &new_beta_expect,
            &mut checked_cursors,
        );
        requests += compacted_beta_repeat.len();
        per_hit += compacted_beta_repeat
            .iter()
            .map(|p| p.hits.len())
            .sum::<usize>();
        assert_eq!(compacted_alpha_repeat, compacted_alpha, "compacted alpha");
        assert_eq!(compacted_beta_repeat, compacted_beta, "compacted beta");
        let provider_p7 = compacted.transfer_stats().requests();
        assert_eq!(
            provider_p7, provider_p6,
            "compacted repeat provider requests"
        );
        comparisons += 1;

        // Phase 8: held old view after compaction.
        let old_alpha_after_compaction =
            perf07c_rf01_walk(&old, alpha(), 1, &old_alpha_expect, &mut checked_cursors);
        requests += old_alpha_after_compaction.len();
        per_hit += old_alpha_after_compaction
            .iter()
            .map(|p| p.hits.len())
            .sum::<usize>();
        let old_beta_after_compaction =
            perf07c_rf01_walk(&old, beta(), 3, &old_beta_expect, &mut checked_cursors);
        requests += old_beta_after_compaction.len();
        per_hit += old_beta_after_compaction
            .iter()
            .map(|p| p.hits.len())
            .sum::<usize>();
        assert_eq!(
            old_alpha_after_compaction, old_alpha,
            "held old alpha after compaction"
        );
        assert_eq!(
            old_beta_after_compaction, old_beta,
            "held old beta after compaction"
        );

        assert_eq!(requests, 20, "RF01 successful requests");
        assert_eq!(per_hit, 24, "RF01 per-hit checks");
        assert_eq!(comparisons, 3, "RF01 provider-repeat comparisons");
        assert_eq!(checked_cursors, 4, "RF01 cursor checks");
        eprintln!(
            "PERF07C RF01 phases=8 requests={requests} per-hit-checks={per_hit} cursor-checks={checked_cursors} provider-pairs=3 provider-old={provider_p1}->{provider_p2} provider-new={provider_p3}->{provider_p4} provider-compacted={provider_p6}->{provider_p7} stale-cursor=1"
        );

        drop(old);
        drop(old_pit);
        drop(reopened);
        drop(new_snapshot);
        drop(g2);
        drop(compacted_snapshot);
        drop(compacted);
        drop(store);
        std::fs::remove_dir_all(&g1_workspace).unwrap_or_else(|error| {
            panic!("remove g1 workspace {}: {error}", g1_workspace.display())
        });
        std::fs::remove_dir_all(&g2_workspace).unwrap_or_else(|error| {
            panic!("remove g2 workspace {}: {error}", g2_workspace.display())
        });
        std::fs::remove_dir_all(&compacted_workspace).unwrap_or_else(|error| {
            panic!(
                "remove compacted workspace {}: {error}",
                compacted_workspace.display()
            )
        });
    });
}

fn perf07d_rf01_walk(
    snapshot: &quervant_core::index::ReaderSnapshot,
    query: Query,
    top_k: usize,
    expected: &[(&str, &str, i64, f64)],
    cursors: &mut usize,
    responses: &mut Vec<UnifiedResponse>,
    hits: &mut usize,
) {
    use quervant_core::search::SortValue;
    let pages = expected.len().div_ceil(top_k).max(1);
    let mut after = None;
    for page in 0..pages {
        let start = page * top_k;
        let end = (start + top_k).min(expected.len());
        let mut request = request(query.clone(), perf07b_n_sort(SortDirection::Asc), top_k);
        request.demand = QueryDemand::NoScores;
        request.after = after;
        let response = search(snapshot, &request);
        assert_eq!(response.total_hits, expected.len() as u64);
        assert_eq!(response.generation, snapshot.generation());
        assert_eq!(response.view_ordinal, snapshot.view_ordinal());
        assert!(response.aggregation.is_none());
        assert_eq!(
            response
                .hits
                .iter()
                .map(|hit| hit.key.as_str())
                .collect::<Vec<_>>(),
            expected[start..end]
                .iter()
                .map(|(key, _, _, _)| *key)
                .collect::<Vec<_>>()
        );
        for (rank, hit) in (start..).zip(response.hits.iter()) {
            let (key, title, n, _) = expected[rank];
            assert_eq!(hit.key.as_str(), key);
            assert_eq!(hit.fields, perf07c_rf01_fields(title, n));
            assert_eq!(hit.score, None, "RF01 NoScores {key}");
            *hits += 1;
        }
        if let Some(cursor) = &response.next_cursor {
            let (last_key, _, last_n, _) = expected[end - 1];
            assert_eq!(cursor.snapshot_binding(), snapshot.binding_id());
            assert_eq!(cursor.last_key().as_str(), last_key);
            assert_eq!(
                cursor.last_sort_values(),
                &[SortValue::Value(FieldValue::I64(last_n))]
            );
            assert_eq!(cursor.last_score(), None);
            *cursors += 1;
        }
        after = response.next_cursor.clone();
        responses.push(response);
    }
    assert!(after.is_none());
}

fn perf07d_rf01_count(snapshot: &quervant_core::index::ReaderSnapshot, query: Query, total: u64) {
    let response = search(snapshot, &UnifiedRequest::count_only(query));
    assert_eq!(response.total_hits, total);
    assert!(response.hits.is_empty());
    assert!(response.next_cursor.is_none());
    assert!(response.aggregation.is_none());
    assert_eq!(response.generation, snapshot.generation());
    assert_eq!(response.view_ordinal, snapshot.view_ordinal());
}
#[test]
#[ignore = "requires a running pinned RustFS instance"]
fn perf07d_rf01_real_rustfs_demand_cold_and_pit() {
    run(async {
        use quervant_core::contract::document::{MutationIntent, MutationRequest};
        use quervant_core::contract::error::{InvalidQueryReason, QueryError};
        use quervant_core::search::SearchError;

        let (endpoint, bucket, access, secret, region) = require_env();
        let store = Arc::new(
            S3ObjectStore::new(S3Config::rustfs(endpoint, region, bucket, access, secret))
                .expect("config"),
        );
        store.create_bucket_if_absent().await.expect("bucket");
        let run = run_id();
        let prefix = format!("perf07d/rf01-{}-{}", std::process::id(), run);
        let workspace_for = |suffix: &str| {
            std::env::temp_dir().join(format!(
                "quervant-perf07d-rf01-{}-{run}-{suffix}",
                std::process::id()
            ))
        };
        let config_for = |suffix: &str| {
            RemoteConfig::new(
                RemoteKeyPrefix::parse(prefix.clone()).expect("prefix"),
                workspace_for(suffix),
            )
        };
        {
            let config = config_for("initial");
            let workspace = config.workspace_root().to_path_buf();
            let index = RemoteIndex::create(
                Arc::clone(&store),
                config.clone(),
                schema(),
                registry(),
                IndexLimits::default(),
            )
            .await
            .expect("create");
            {
                let mut writer = index.writer().await.expect("writer");
                writer.insert(document("a", "alpha", 1)).expect("a");
                writer.insert(document("b", "alpha alpha", 2)).expect("b");
                writer.insert(document("c", "beta", 3)).expect("c");
                assert_eq!(writer.commit().await.expect("commit").generation, 1);
            }
            drop(index);
            std::fs::remove_dir_all(&workspace).expect("remove initial workspace");
        }
        let g1_config = config_for("g1");
        let g1_workspace = g1_config.workspace_root().to_path_buf();
        let reopened = RemoteIndex::open_existing(
            Arc::clone(&store),
            g1_config,
            schema(),
            registry(),
            IndexLimits::default(),
        )
        .await
        .expect("cold reopen g1");
        assert_eq!(reopened.generation(), Some(1));
        let old_pit = reopened.pin().expect("old PIT");
        let old = Arc::clone(old_pit.snapshot());
        let alpha = || Query::Term {
            field: "title".into(),
            value: FieldValue::Text("alpha".into()),
        };
        let beta = || Query::Term {
            field: "title".into(),
            value: FieldValue::Text("beta".into()),
        };
        let old_alpha_expect = [
            ("a", "alpha", 1, perf07b_oracle(1, 1, 2, 3, 4)),
            ("b", "alpha alpha", 2, perf07b_oracle(2, 2, 2, 3, 4)),
        ];
        let old_beta_expect = [("c", "beta", 3, perf07b_oracle(1, 1, 1, 3, 4))];

        let mut no_scores = 0usize;
        let mut count = 0usize;
        let mut legacy = 0usize;
        let mut per_hit = 0usize;
        let mut cursors = 0usize;
        let mut old_alpha = Vec::new();
        perf07d_rf01_walk(
            &old,
            alpha(),
            1,
            &old_alpha_expect,
            &mut cursors,
            &mut old_alpha,
            &mut per_hit,
        );
        no_scores += old_alpha.len();
        let mut old_beta = Vec::new();
        perf07d_rf01_walk(
            &old,
            beta(),
            3,
            &old_beta_expect,
            &mut cursors,
            &mut old_beta,
            &mut per_hit,
        );
        no_scores += old_beta.len();
        perf07d_rf01_count(&old, alpha(), 2);
        perf07d_rf01_count(&old, beta(), 1);
        count += 2;
        let control = search(&old, &{
            let mut request = request(alpha(), perf07b_n_sort(SortDirection::Asc), 1);
            request.demand = QueryDemand::Legacy;
            request
        });
        assert_eq!(control.total_hits, 2);
        assert_eq!(control.generation, Some(1));
        assert_eq!(control.view_ordinal, 0);
        assert!(control.aggregation.is_none());
        assert_eq!(control.hits[0].key.as_str(), "a");
        assert_eq!(control.hits[0].fields, perf07c_rf01_fields("alpha", 1));
        assert_eq!(
            control.hits[0].score.expect("legacy").to_bits(),
            old_alpha_expect[0].3.to_bits()
        );
        let token = control.next_cursor.as_ref().expect("old legacy token");
        assert_eq!(token.last_key().as_str(), "a");
        assert_eq!(
            token.last_sort_values(),
            &[quervant_core::search::SortValue::Value(FieldValue::I64(1))]
        );
        assert_eq!(token.last_score(), None);
        cursors += 1;
        per_hit += control.hits.len();
        legacy += 1;
        let provider_p1 = reopened.transfer_stats().requests();

        let mut old_alpha_repeat = Vec::new();
        perf07d_rf01_walk(
            &old,
            alpha(),
            1,
            &old_alpha_expect,
            &mut cursors,
            &mut old_alpha_repeat,
            &mut per_hit,
        );
        no_scores += old_alpha_repeat.len();
        let mut old_beta_repeat = Vec::new();
        perf07d_rf01_walk(
            &old,
            beta(),
            3,
            &old_beta_expect,
            &mut cursors,
            &mut old_beta_repeat,
            &mut per_hit,
        );
        no_scores += old_beta_repeat.len();
        assert_eq!(old_alpha_repeat, old_alpha);
        assert_eq!(old_beta_repeat, old_beta);
        perf07d_rf01_count(&old, alpha(), 2);
        perf07d_rf01_count(&old, beta(), 1);
        count += 2;
        let provider_p2 = reopened.transfer_stats().requests();
        assert_eq!(provider_p2, provider_p1);

        {
            let mut writer = reopened.writer().await.expect("writer");
            writer
                .apply(MutationRequest::upsert(document("a", "beta beta", 1)))
                .expect("upsert a");
            writer
                .apply(MutationRequest::delete(DocumentKey::new("b").expect("key")))
                .expect("delete b");
            writer
                .insert(document("d", "alpha alpha alpha", 4))
                .expect("d");
            assert_eq!(writer.commit().await.expect("commit g2").generation, 2);
        }
        let g2_config = config_for("g2");
        let g2_workspace = g2_config.workspace_root().to_path_buf();
        let g2 = RemoteIndex::open_existing(
            Arc::clone(&store),
            g2_config,
            schema(),
            registry(),
            IndexLimits::default(),
        )
        .await
        .expect("cold reopen g2");
        let new_snapshot = g2.snapshot();
        let new_alpha_expect = [("d", "alpha alpha alpha", 4, perf07b_oracle(3, 3, 1, 3, 6))];
        let new_beta_expect = [
            ("a", "beta beta", 1, perf07b_oracle(2, 2, 2, 3, 6)),
            ("c", "beta", 3, perf07b_oracle(1, 1, 2, 3, 6)),
        ];
        let mut new_alpha = Vec::new();
        perf07d_rf01_walk(
            &new_snapshot,
            alpha(),
            1,
            &new_alpha_expect,
            &mut cursors,
            &mut new_alpha,
            &mut per_hit,
        );
        no_scores += new_alpha.len();
        let mut new_beta = Vec::new();
        perf07d_rf01_walk(
            &new_snapshot,
            beta(),
            3,
            &new_beta_expect,
            &mut cursors,
            &mut new_beta,
            &mut per_hit,
        );
        no_scores += new_beta.len();
        perf07d_rf01_count(&new_snapshot, alpha(), 1);
        perf07d_rf01_count(&new_snapshot, beta(), 2);
        count += 2;
        let control = search(&new_snapshot, &{
            let mut request = request(alpha(), perf07b_n_sort(SortDirection::Asc), 1);
            request.demand = QueryDemand::Legacy;
            request
        });
        assert_eq!(control.total_hits, 1);
        assert_eq!(control.generation, Some(2));
        assert_eq!(control.view_ordinal, 0);
        assert!(control.aggregation.is_none());
        assert_eq!(control.hits[0].key.as_str(), "d");
        assert_eq!(
            control.hits[0].fields,
            perf07c_rf01_fields("alpha alpha alpha", 4)
        );
        assert_eq!(
            control.hits[0].score.expect("legacy").to_bits(),
            new_alpha_expect[0].3.to_bits()
        );
        assert!(control.next_cursor.is_none());
        per_hit += control.hits.len();
        legacy += 1;
        let provider_p3 = g2.transfer_stats().requests();

        let mut new_alpha_repeat = Vec::new();
        perf07d_rf01_walk(
            &new_snapshot,
            alpha(),
            1,
            &new_alpha_expect,
            &mut cursors,
            &mut new_alpha_repeat,
            &mut per_hit,
        );
        no_scores += new_alpha_repeat.len();
        let mut new_beta_repeat = Vec::new();
        perf07d_rf01_walk(
            &new_snapshot,
            beta(),
            3,
            &new_beta_expect,
            &mut cursors,
            &mut new_beta_repeat,
            &mut per_hit,
        );
        no_scores += new_beta_repeat.len();
        assert_eq!(new_alpha_repeat, new_alpha);
        assert_eq!(new_beta_repeat, new_beta);
        perf07d_rf01_count(&new_snapshot, alpha(), 1);
        perf07d_rf01_count(&new_snapshot, beta(), 2);
        count += 2;
        let provider_p4 = g2.transfer_stats().requests();
        assert_eq!(provider_p4, provider_p3);

        let mut held_alpha = Vec::new();
        perf07d_rf01_walk(
            &old,
            alpha(),
            1,
            &old_alpha_expect,
            &mut cursors,
            &mut held_alpha,
            &mut per_hit,
        );
        no_scores += held_alpha.len();
        assert_eq!(held_alpha, old_alpha);
        let mut held_beta = Vec::new();
        perf07d_rf01_walk(
            &old,
            beta(),
            3,
            &old_beta_expect,
            &mut cursors,
            &mut held_beta,
            &mut per_hit,
        );
        no_scores += held_beta.len();
        assert_eq!(held_beta, old_beta);
        perf07d_rf01_count(&old, alpha(), 2);
        perf07d_rf01_count(&old, beta(), 1);
        count += 2;

        let old_cursor = old_alpha[0].next_cursor.clone().expect("old token");
        let mut stale = request(alpha(), perf07b_n_sort(SortDirection::Asc), 1);
        stale.demand = QueryDemand::NoScores;
        stale.after = Some(old_cursor);
        let error = UnifiedSearcher::new(
            &new_snapshot,
            &schema(),
            &registry(),
            SearchLimits::default(),
        )
        .search(&stale, &Budgets::new(), &CancellationFlag::new())
        .expect_err("stale cursor");
        assert!(matches!(
            error,
            SearchError::Query(QueryError::InvalidQuery(
                InvalidQueryReason::CursorPitMismatch
            ))
        ));

        {
            let mut writer = g2.writer().await.expect("compaction writer");
            assert_eq!(writer.generation(), Some(2));
            let merged = writer.compact().expect("real local compaction");
            assert!(!merged.no_op);
            assert_eq!(merged.generation, 3);
            assert_eq!(merged.documents, 3);
            assert_eq!(merged.segments_merged, 2);
            assert_eq!(writer.reader().segment_count(), 1);
            let sentinel = DocumentKey::new("perf07d-rf01-absent-publish").expect("sentinel");
            let deleted = writer
                .apply(MutationRequest::delete(sentinel.clone()))
                .expect("tombstone");
            assert_eq!(deleted.key, sentinel);
            assert_eq!(deleted.intent, MutationIntent::Delete);
            assert_eq!(deleted.revision, Some(1));
            assert!(!deleted.replayed);
            let published = writer.commit().await.expect("publish compacted");
            assert!(!published.no_op);
            assert_eq!(published.generation, 4);
            assert_eq!(published.documents, 0);
            assert_eq!(published.segments_added, 0);
            assert_eq!(writer.reader().segment_count(), 1);
            assert_eq!(writer.reader().document_count(), 3);
        }
        let compacted_config = config_for("compacted");
        let compacted_workspace = compacted_config.workspace_root().to_path_buf();
        assert!(!compacted_workspace.exists());
        let compacted = RemoteIndex::open_existing(
            Arc::clone(&store),
            compacted_config,
            schema(),
            registry(),
            IndexLimits::default(),
        )
        .await
        .expect("cold reopen compacted");
        assert_eq!(compacted.generation(), Some(4));
        let compacted_snapshot = compacted.snapshot();
        assert_eq!(compacted_snapshot.segment_count(), 1);
        assert_eq!(compacted_snapshot.document_count(), 3);

        let mut compacted_alpha = Vec::new();
        perf07d_rf01_walk(
            &compacted_snapshot,
            alpha(),
            1,
            &new_alpha_expect,
            &mut cursors,
            &mut compacted_alpha,
            &mut per_hit,
        );
        no_scores += compacted_alpha.len();
        let mut compacted_beta = Vec::new();
        perf07d_rf01_walk(
            &compacted_snapshot,
            beta(),
            3,
            &new_beta_expect,
            &mut cursors,
            &mut compacted_beta,
            &mut per_hit,
        );
        no_scores += compacted_beta.len();
        perf07d_rf01_count(&compacted_snapshot, alpha(), 1);
        perf07d_rf01_count(&compacted_snapshot, beta(), 2);
        count += 2;
        let control = search(&compacted_snapshot, &{
            let mut request = request(alpha(), perf07b_n_sort(SortDirection::Asc), 1);
            request.demand = QueryDemand::Legacy;
            request
        });
        assert_eq!(control.total_hits, 1);
        assert_eq!(control.generation, Some(4));
        assert_eq!(control.view_ordinal, 0);
        assert!(control.aggregation.is_none());
        assert_eq!(control.hits[0].key.as_str(), "d");
        assert_eq!(
            control.hits[0].fields,
            perf07c_rf01_fields("alpha alpha alpha", 4)
        );
        assert_eq!(
            control.hits[0].score.expect("legacy").to_bits(),
            new_alpha_expect[0].3.to_bits()
        );
        assert!(control.next_cursor.is_none());
        per_hit += control.hits.len();
        legacy += 1;
        let provider_p6 = compacted.transfer_stats().requests();

        let mut compacted_alpha_repeat = Vec::new();
        perf07d_rf01_walk(
            &compacted_snapshot,
            alpha(),
            1,
            &new_alpha_expect,
            &mut cursors,
            &mut compacted_alpha_repeat,
            &mut per_hit,
        );
        no_scores += compacted_alpha_repeat.len();
        let mut compacted_beta_repeat = Vec::new();
        perf07d_rf01_walk(
            &compacted_snapshot,
            beta(),
            3,
            &new_beta_expect,
            &mut cursors,
            &mut compacted_beta_repeat,
            &mut per_hit,
        );
        no_scores += compacted_beta_repeat.len();
        assert_eq!(compacted_alpha_repeat, compacted_alpha);
        assert_eq!(compacted_beta_repeat, compacted_beta);
        perf07d_rf01_count(&compacted_snapshot, alpha(), 1);
        perf07d_rf01_count(&compacted_snapshot, beta(), 2);
        count += 2;
        let provider_p7 = compacted.transfer_stats().requests();
        assert_eq!(provider_p7, provider_p6);

        let mut old_after = Vec::new();
        perf07d_rf01_walk(
            &old,
            alpha(),
            1,
            &old_alpha_expect,
            &mut cursors,
            &mut old_after,
            &mut per_hit,
        );
        no_scores += old_after.len();
        assert_eq!(old_after, old_alpha);
        let mut old_after_beta = Vec::new();
        perf07d_rf01_walk(
            &old,
            beta(),
            3,
            &old_beta_expect,
            &mut cursors,
            &mut old_after_beta,
            &mut per_hit,
        );
        no_scores += old_after_beta.len();
        assert_eq!(old_after_beta, old_beta);
        perf07d_rf01_count(&old, alpha(), 2);
        perf07d_rf01_count(&old, beta(), 1);
        count += 2;

        assert_eq!(no_scores, 20, "RF01 NoScores searches");
        assert_eq!(count, 16, "RF01 CountOnly searches");
        assert_eq!(legacy, 3, "RF01 Legacy controls");
        assert_eq!(per_hit, 27, "RF01 per-hit checks");
        assert_eq!(cursors, 5, "RF01 continuation checks");
        eprintln!(
            "PERF07D RF01 no_scores={no_scores} count={count} legacy={legacy} total={} per_hit={per_hit} cursors={cursors} provider-old={provider_p1}->{provider_p2} provider-new={provider_p3}->{provider_p4} provider-compacted={provider_p6}->{provider_p7} stale=1",
            no_scores + count + legacy
        );
        drop(old);
        drop(old_pit);
        drop(reopened);
        drop(new_snapshot);
        drop(g2);
        drop(compacted_snapshot);
        drop(compacted);
        drop(store);
        for workspace in [g1_workspace, g2_workspace, compacted_workspace] {
            std::fs::remove_dir_all(&workspace).unwrap_or_else(|error| {
                panic!("remove workspace {}: {error}", workspace.display())
            });
        }
    });
}

// ---------------------------------------------------------------------------
// PERF-07-E RF01 — real RustFS postings-detail lifecycle
// ---------------------------------------------------------------------------

#[path = "common/perf07e.rs"]
mod perf07e;

#[test]
#[ignore = "requires a running pinned RustFS instance"]
fn perf07e_rf01_real_rustfs_postings_detail_lifecycle() {
    use perf07e::{Counts, ViewCase};

    run(async {
        let (endpoint, bucket, access, secret, region) = require_env();
        let store = Arc::new(
            S3ObjectStore::new(S3Config::rustfs(endpoint, region, bucket, access, secret))
                .expect("config"),
        );
        store.create_bucket_if_absent().await.expect("bucket");
        let run_tag = format!("{}-{}", std::process::id(), run_id());
        let prefix = format!("perf07e/rf01-{run_tag}");
        let workspace = |suffix: &str| {
            std::env::temp_dir().join(format!("quervant-perf07e-rf01-{run_tag}-{suffix}"))
        };
        // One remote prefix for the whole lifecycle; only the local workspace
        // differs per reopen, and each must be genuinely absent beforehand.
        let config = |suffix: &str| {
            RemoteConfig::new(
                RemoteKeyPrefix::parse(prefix.clone()).expect("prefix"),
                workspace(suffix),
            )
        };
        let schema = perf07e::schema();
        let reg2 = registry();
        let registry = reg2.clone();
        let mut counts = Counts::default();

        // Phase 1: create and commit g1 in a fresh workspace.
        let initial = config("initial");
        assert!(
            !initial.workspace_root().exists(),
            "initial workspace absent"
        );
        let index = RemoteIndex::create(
            Arc::clone(&store),
            initial.clone(),
            schema.clone(),
            registry.clone(),
            IndexLimits::default(),
        )
        .await
        .expect("create");
        {
            let mut writer = index.writer().await.expect("writer");
            for (key_value, text, n) in [
                ("a", "alpha beta", 10),
                ("b", "alpha alpha", 20),
                ("c", "beta gamma", 30),
            ] {
                writer
                    .apply(quervant_core::contract::document::MutationRequest::insert(
                        perf07e::document(key_value, text, n),
                    ))
                    .expect("insert");
            }
            let outcome = writer.commit().await.expect("commit g1");
            assert_eq!(
                (
                    outcome.generation,
                    outcome.documents,
                    outcome.segments_added,
                    outcome.no_op
                ),
                (1, 3, 1, false)
            );
        }
        drop(index);
        std::fs::remove_dir_all(initial.workspace_root()).expect("remove initial writer workspace");
        assert!(
            !initial.workspace_root().exists(),
            "initial writer workspace removed"
        );

        // Phase 1 (cold): a genuinely absent workspace bootstraps g1 from RustFS.
        let g1_config = config("g1");
        assert!(!g1_config.workspace_root().exists(), "g1 workspace absent");
        let g1_index = RemoteIndex::open_existing(
            Arc::clone(&store),
            g1_config.clone(),
            schema.clone(),
            registry.clone(),
            IndexLimits::default(),
        )
        .await
        .expect("cold g1");
        assert_eq!(g1_index.generation(), Some(1));
        let pit = g1_index.pin().expect("pin g1 before the original bundle");
        let g1_snapshot = Arc::clone(pit.snapshot());
        perf07e::assert_visibility(&g1_snapshot, 1, 1, 3, 3);
        let g1_responses =
            perf07e::verify_view(&g1_snapshot, &schema, ViewCase::G1, 1, &mut counts);
        assert_eq!(
            (
                counts.successful_searches,
                counts.per_hit_checks,
                counts.cursor_checks,
                counts.capability_errors
            ),
            (7, 7, 1, 3)
        );
        let saved_token = g1_responses[0].next_cursor.clone().expect("saved token");

        // Phase 2: repeat the walk; the total budgeted transfer GETs stay
        // 3 -> 3 because the cold open already fetched one manifest, one
        // mutation-state sidecar and one segment, and the repeat adds none.
        let before = g1_index.transfer_stats().requests();
        let repeat = perf07e::walk_docs_alpha(&g1_snapshot, &schema, ViewCase::G1, 1, &mut counts);
        assert_eq!(repeat.len(), 2);
        assert_eq!(repeat[0], g1_responses[0]);
        assert_eq!(repeat[1], g1_responses[1]);
        let pair_g1 = (before, g1_index.transfer_stats().requests());
        assert_eq!(pair_g1, (3, 3), "phase2 provider pair");
        drop(g1_snapshot);

        // Phase 3: publish g2 through the retained g1 owner. Its workspace
        // stays alive with the old PIT; the g2 reopen below has no local state.
        {
            let mut writer = g1_index.writer().await.expect("writer");
            writer
                .apply(quervant_core::contract::document::MutationRequest::upsert(
                    perf07e::document("b", "gamma beta", 5),
                ))
                .expect("upsert b");
            writer
                .apply(quervant_core::contract::document::MutationRequest::delete(
                    DocumentKey::new("a").expect("key"),
                ))
                .expect("delete a");
            writer
                .apply(quervant_core::contract::document::MutationRequest::insert(
                    perf07e::document("d", "alpha beta alpha", 15),
                ))
                .expect("insert d");
            let outcome = writer.commit().await.expect("commit g2");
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
        drop(g1_index);
        let g2_config = config("g2");
        assert!(
            !g2_config.workspace_root().exists(),
            "g2 workspace absent before first open"
        );
        let g2_index = RemoteIndex::open_existing(
            Arc::clone(&store),
            g2_config.clone(),
            schema.clone(),
            registry.clone(),
            IndexLimits::default(),
        )
        .await
        .expect("cold g2");
        let g2_snapshot = g2_index.snapshot();
        perf07e::assert_visibility(&g2_snapshot, 2, 2, 5, 3);
        let g2_responses =
            perf07e::verify_view(&g2_snapshot, &schema, ViewCase::EffectiveG2, 2, &mut counts);

        // Phase 4: repeat the single Docs page; the total budgeted transfer
        // GETs stay 4 -> 4 (manifest, sidecar and two cold segments).
        let before = g2_index.transfer_stats().requests();
        let repeat =
            perf07e::walk_docs_alpha(&g2_snapshot, &schema, ViewCase::EffectiveG2, 2, &mut counts);
        assert_eq!(repeat.len(), 1);
        assert_eq!(repeat[0], g2_responses[0], "complete g2 repeat response");
        let pair_g2 = (before, g2_index.transfer_stats().requests());
        assert_eq!(pair_g2, (4, 4), "phase4 provider pair");
        // Stale g1 token on the g2 PIT.
        let registry_for_stale = reg2;
        let searcher = UnifiedSearcher::new(
            &g2_snapshot,
            &schema,
            &registry_for_stale,
            SearchLimits::default(),
        );
        match searcher.search(
            &UnifiedRequest {
                demand: QueryDemand::NoScores,
                sort: Sort::new(vec![SortField::new("n", SortDirection::Asc)]),
                after: Some(saved_token),
                ..UnifiedRequest::new(
                    Query::Term {
                        field: "d".to_owned(),
                        value: FieldValue::Text("alpha".to_owned()),
                    },
                    TopK::new(1).expect("top-k"),
                )
            },
            &Budgets::new(),
            &CancellationFlag::new(),
        ) {
            Err(quervant_core::search::SearchError::Query(
                quervant_core::contract::error::QueryError::InvalidQuery(
                    quervant_core::contract::error::InvalidQueryReason::CursorPitMismatch,
                ),
            )) => counts.stale_errors += 1,
            other => panic!("stale token must be CursorPitMismatch, got {other:?}"),
        }
        drop(g2_snapshot);

        // Phase 5: real local compact g2 -> g3, then the prescribed absent-key
        // tombstone publication.
        let merged = {
            let mut writer = g2_index.writer().await.expect("writer");
            let merged = writer.compact().expect("compact");
            assert_eq!(
                (
                    merged.generation,
                    merged.documents,
                    merged.segments_merged,
                    merged.no_op
                ),
                (3, 3, 2, false)
            );
            let sentinel = DocumentKey::new("perf07e-rf01-absent-publish").expect("key");
            let response = writer
                .apply(quervant_core::contract::document::MutationRequest::delete(
                    sentinel.clone(),
                ))
                .expect("tombstone");
            assert_eq!(response.key, sentinel);
            assert_eq!(
                response.intent,
                quervant_core::contract::MutationIntent::Delete
            );
            assert_eq!(response.revision, Some(1));
            assert!(!response.replayed);
            let outcome = writer.commit().await.expect("publish g4");
            assert_eq!(
                (
                    outcome.generation,
                    outcome.documents,
                    outcome.segments_added,
                    outcome.no_op
                ),
                (4, 0, 0, false)
            );
            merged
        };
        assert_eq!(merged.generation, 3);
        drop(g2_index);

        // Cold g4 reopen observes the compacted state.
        let compacted_config = config("compacted");
        assert!(
            !compacted_config.workspace_root().exists(),
            "compacted workspace absent"
        );
        let compacted = RemoteIndex::open_existing(
            Arc::clone(&store),
            compacted_config.clone(),
            schema.clone(),
            registry.clone(),
            IndexLimits::default(),
        )
        .await
        .expect("cold g4");
        assert_eq!(compacted.generation(), Some(4));
        let compacted_snapshot = compacted.snapshot();
        perf07e::assert_visibility(&compacted_snapshot, 4, 1, 3, 3);
        let compacted_responses = perf07e::verify_view(
            &compacted_snapshot,
            &schema,
            ViewCase::EffectiveG2,
            4,
            &mut counts,
        );
        // Phase 6: repeat the single Docs page; the total budgeted transfer
        // GETs stay 3 -> 3 (manifest, sidecar and the one compacted segment).
        let before = compacted.transfer_stats().requests();
        let repeat = perf07e::walk_docs_alpha(
            &compacted_snapshot,
            &schema,
            ViewCase::EffectiveG2,
            4,
            &mut counts,
        );
        assert_eq!(repeat.len(), 1);
        assert_eq!(
            repeat[0], compacted_responses[0],
            "complete compacted repeat response"
        );
        let pair_compacted = (before, compacted.transfer_stats().requests());
        assert_eq!(pair_compacted, (3, 3), "phase6 provider pair");
        drop(compacted_snapshot);

        // Phase 7: the held g1 PIT is unchanged.
        let held = pit.snapshot();
        perf07e::assert_visibility(held, 1, 1, 3, 3);
        let mut replay = Counts::default();
        let held_responses = perf07e::verify_view(held, &schema, ViewCase::G1, 1, &mut replay);
        assert_eq!(
            held_responses, g1_responses,
            "all seven held g1 responses and tokens"
        );
        assert_eq!(
            (
                replay.successful_searches,
                replay.per_hit_checks,
                replay.cursor_checks,
                replay.capability_errors
            ),
            (7, 7, 1, 3)
        );
        counts.successful_searches += replay.successful_searches;
        counts.per_hit_checks += replay.per_hit_checks;
        counts.cursor_checks += replay.cursor_checks;
        counts.capability_errors += replay.capability_errors;
        drop(pit);
        drop(compacted);
        drop(store);

        assert_eq!(
            (
                counts.successful_searches,
                counts.per_hit_checks,
                counts.cursor_checks,
                counts.capability_errors,
                counts.stale_errors
            ),
            (30, 26, 3, 12, 1),
            "RF01 fixed lifecycle counters"
        );
        // Scoped teardown: drop every owner, then remove the task workspaces.
        for suffix in ["initial", "g1", "g2", "compacted"] {
            let path = workspace(suffix);
            if path.exists() {
                std::fs::remove_dir_all(&path).expect("remove workspace");
            }
            assert!(!path.exists(), "{suffix} workspace removed");
        }
        println!(
            "PERF07E_RF01_PASS successes={} hit_checks={} cursor_checks={} capability_errors={} stale_errors={} pairs={pair_g1:?},{pair_g2:?},{pair_compacted:?}",
            counts.successful_searches,
            counts.per_hit_checks,
            counts.cursor_checks,
            counts.capability_errors,
            counts.stale_errors
        );
    });
}

// ---------------------------------------------------------------------------
// PERF-07-F RF01 — real RustFS bounded-execution lifecycle
// ---------------------------------------------------------------------------

#[path = "common/perf07f.rs"]
mod perf07f;

use perf07f::FCounts;

#[test]
#[ignore = "requires a running pinned RustFS instance"]
fn perf07f_rf01_real_rustfs_bounded_execution_lifecycle() {
    run(async {
        let (endpoint, bucket, access, secret, region) = require_env();
        let store = Arc::new(
            S3ObjectStore::new(S3Config::rustfs(endpoint, region, bucket, access, secret))
                .expect("config"),
        );
        store.create_bucket_if_absent().await.expect("bucket");
        let run_tag = format!("{}-{}", std::process::id(), run_id());
        let prefix = format!("perf07f/rf01-{run_tag}");
        let workspace = |suffix: &str| {
            std::env::temp_dir().join(format!("quervant-perf07f-rf01-{run_tag}-{suffix}"))
        };
        let config = |suffix: &str| {
            RemoteConfig::new(
                RemoteKeyPrefix::parse(prefix.clone()).expect("prefix"),
                workspace(suffix),
            )
        };
        let schema = perf07f::schema();
        let registry = AnalyzerRegistry::builtin();

        let mut total = FCounts::default();
        let merge = |total: &mut FCounts, view: &FCounts| {
            total.successful_searches += view.successful_searches;
            total.hit_checks += view.hit_checks;
            total.token_checks += view.token_checks;
            total.capability_errors += view.capability_errors;
            total.stale_errors += view.stale_errors;
        };

        // Phase 1: create and publish G1 through a workspace that is then removed.
        let initial = config("initial");
        assert!(
            !initial.workspace_root().exists(),
            "initial workspace absent before its first open"
        );
        let index = RemoteIndex::create(
            Arc::clone(&store),
            initial.clone(),
            schema.clone(),
            registry.clone(),
            IndexLimits::default(),
        )
        .await
        .expect("create");
        {
            let mut writer = index.writer().await.expect("writer");
            for i in 0..perf07f::G1_DOCS {
                writer
                    .apply(quervant_core::contract::document::MutationRequest::insert(
                        perf07f::document(i),
                    ))
                    .expect("insert");
            }
            let outcome = writer.commit().await.expect("commit g1");
            assert_eq!(
                (
                    outcome.generation,
                    outcome.documents,
                    outcome.segments_added,
                    outcome.no_op
                ),
                (1, 257, 1, false)
            );
        }
        drop(index);
        std::fs::remove_dir_all(initial.workspace_root()).expect("remove initial workspace");
        assert!(
            !initial.workspace_root().exists(),
            "initial workspace removed"
        );

        // Phase 2: a genuinely absent workspace bootstraps G1 from RustFS.
        let g1_config = config("g1");
        assert!(!g1_config.workspace_root().exists(), "g1 workspace absent");
        let g1_index = RemoteIndex::open_existing(
            Arc::clone(&store),
            g1_config.clone(),
            schema.clone(),
            registry.clone(),
            IndexLimits::default(),
        )
        .await
        .expect("cold g1");
        assert_eq!(g1_index.generation(), Some(1));
        let pit = g1_index.pin().expect("pin g1 before the original bundle");
        let g1_snapshot = Arc::clone(pit.snapshot());
        perf07f::assert_visibility(&g1_snapshot, 1, 1, 257, 257);
        let mut before = 0u64;
        let mut after = 0u64;
        let mut view = FCounts::default();
        let g1_responses = perf07f::verify_view_with_hook(
            &g1_snapshot,
            &schema,
            perf07f::ViewCase::G1,
            1,
            &mut view,
            |phase| match phase {
                "after_v01" => before = g1_index.transfer_stats().requests(),
                "after_v02" => after = g1_index.transfer_stats().requests(),
                _ => {}
            },
        );
        perf07f::assert_view_counts(perf07f::ViewCase::G1, &view);
        merge(&mut total, &view);
        let pair_g1 = (before, after);
        // Total budgeted transfer GETs at cold open: one manifest, one
        // mutation-state sidecar and one segment; V02 adds none.
        assert_eq!(pair_g1, (3, 3), "G1 V02 provider segment-request pair");
        let saved_token = g1_responses[0]
            .next_cursor
            .clone()
            .expect("G1 V01 continuation token");
        drop(g1_snapshot);

        // Phase 3: publish G2 through the retained G1 owner, then cold-open it.
        {
            let mut writer = g1_index.writer().await.expect("writer");
            for i in [127u64, 128, 255, 256] {
                writer
                    .apply(quervant_core::contract::document::MutationRequest::delete(
                        DocumentKey::new(format!("doc-{i:04}")).expect("key"),
                    ))
                    .expect("delete");
            }
            writer
                .apply(quervant_core::contract::document::MutationRequest::upsert(
                    perf07f::document_other_zero(),
                ))
                .expect("upsert doc-0000");
            writer
                .apply(quervant_core::contract::document::MutationRequest::insert(
                    perf07f::document_257(),
                ))
                .expect("insert doc-0257");
            let outcome = writer.commit().await.expect("commit g2");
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
        drop(g1_index);
        let g2_config = config("g2");
        assert!(
            !g2_config.workspace_root().exists(),
            "g2 workspace absent before its first open"
        );
        let g2_index = RemoteIndex::open_existing(
            Arc::clone(&store),
            g2_config.clone(),
            schema.clone(),
            registry.clone(),
            IndexLimits::default(),
        )
        .await
        .expect("cold g2");
        assert_eq!(g2_index.generation(), Some(2));
        let g2_snapshot = g2_index.snapshot();
        perf07f::assert_visibility(&g2_snapshot, 2, 2, 259, 254);
        // The stale G1 token is rejected before the G2 bundle, and the rejection
        // performs no segment-provider request at all.
        let requests_before_stale = g2_index.transfer_stats().requests();
        perf07f::expect_stale_token(&g2_snapshot, &schema, saved_token, &mut total);
        assert_eq!(
            g2_index.transfer_stats().requests(),
            requests_before_stale,
            "stale G1 token is rejected before any G2 segment-provider request"
        );
        assert_eq!(total.stale_errors, 1, "exactly one stale-PIT rejection");
        let mut before = 0u64;
        let mut after = 0u64;
        let mut view = FCounts::default();
        perf07f::verify_view_with_hook(
            &g2_snapshot,
            &schema,
            perf07f::ViewCase::G2,
            2,
            &mut view,
            |phase| match phase {
                "after_v01" => before = g2_index.transfer_stats().requests(),
                "after_v02" => after = g2_index.transfer_stats().requests(),
                _ => {}
            },
        );
        perf07f::assert_view_counts(perf07f::ViewCase::G2, &view);
        merge(&mut total, &view);
        let pair_g2 = (before, after);
        // Two cold segments plus the manifest and sidecar; V02 adds none.
        assert_eq!(pair_g2, (4, 4), "G2 V02 provider segment-request pair");
        drop(g2_snapshot);

        // Phase 4: real local compaction, published by the prescribed absent-key
        // tombstone path.
        {
            let mut writer = g2_index.writer().await.expect("writer");
            let merged = writer.compact().expect("compact");
            assert_eq!(
                (
                    merged.generation,
                    merged.documents,
                    merged.segments_merged,
                    merged.no_op
                ),
                (3, 254, 2, false)
            );
            let sentinel = DocumentKey::new("perf07f-rf01-absent-publish").expect("key");
            let response = writer
                .apply(quervant_core::contract::document::MutationRequest::delete(
                    sentinel.clone(),
                ))
                .expect("tombstone");
            assert_eq!(response.key, sentinel);
            assert_eq!(
                response.intent,
                quervant_core::contract::MutationIntent::Delete
            );
            assert_eq!(response.revision, Some(1));
            assert!(!response.replayed);
            let outcome = writer.commit().await.expect("publish g4");
            assert_eq!(
                (
                    outcome.generation,
                    outcome.documents,
                    outcome.segments_added,
                    outcome.no_op
                ),
                (4, 0, 0, false)
            );
        }
        drop(g2_index);

        // Phase 5: cold-open the published compacted state, then its bundle.
        let compacted_config = config("compacted");
        assert!(
            !compacted_config.workspace_root().exists(),
            "compacted workspace absent before its first open"
        );
        let compacted = RemoteIndex::open_existing(
            Arc::clone(&store),
            compacted_config.clone(),
            schema.clone(),
            registry.clone(),
            IndexLimits::default(),
        )
        .await
        .expect("cold g4");
        assert_eq!(compacted.generation(), Some(4));
        let compacted_snapshot = compacted.snapshot();
        perf07f::assert_visibility(&compacted_snapshot, 4, 1, 254, 254);
        let mut before = 0u64;
        let mut after = 0u64;
        let mut view = FCounts::default();
        perf07f::verify_view_with_hook(
            &compacted_snapshot,
            &schema,
            perf07f::ViewCase::G2,
            4,
            &mut view,
            |phase| match phase {
                "after_v01" => before = compacted.transfer_stats().requests(),
                "after_v02" => after = compacted.transfer_stats().requests(),
                _ => {}
            },
        );
        perf07f::assert_view_counts(perf07f::ViewCase::G2, &view);
        merge(&mut total, &view);
        let pair_compacted = (before, after);
        // One compacted segment plus the manifest and sidecar; V02 adds none.
        assert_eq!(
            pair_compacted,
            (3, 3),
            "compacted V02 provider segment-request pair"
        );
        drop(compacted_snapshot);
        drop(compacted);

        // Phase 6: replay the held G1 bundle without changing its owner/binding.
        let held = pit.snapshot();
        perf07f::assert_visibility(held, 1, 1, 257, 257);
        let mut view = FCounts::default();
        let held_responses =
            perf07f::verify_view(held, &schema, perf07f::ViewCase::G1, 1, &mut view);
        assert_eq!(
            held_responses, g1_responses,
            "every held-G1 response and token is unchanged"
        );
        perf07f::assert_view_counts(perf07f::ViewCase::G1, &view);
        merge(&mut total, &view);
        drop(pit);

        // The frozen lifecycle counters and provider pairs.
        assert_eq!(
            (
                total.successful_searches,
                total.hit_checks,
                total.token_checks,
                total.capability_errors,
                total.stale_errors
            ),
            (48, 1260, 32, 4, 1),
            "PERF-07-F RF01 fixed lifecycle counters"
        );
        assert_eq!(
            (pair_g1, pair_g2, pair_compacted),
            ((3, 3), (4, 4), (3, 3)),
            "PERF-07-F RF01 provider segment-request pairs"
        );

        drop(store);
        // Scoped teardown: every owner is dropped before the exact task workspaces.
        for suffix in ["initial", "g1", "g2", "compacted"] {
            let path = workspace(suffix);
            if path.exists() {
                std::fs::remove_dir_all(&path).expect("remove workspace");
            }
            assert!(!path.exists(), "{suffix} workspace removed");
        }
        println!(
            "PERF07F_RF01_PASS successes={} hit_checks={} token_checks={} capability_errors={} stale_errors={} pairs={pair_g1:?},{pair_g2:?},{pair_compacted:?}",
            total.successful_searches,
            total.hit_checks,
            total.token_checks,
            total.capability_errors,
            total.stale_errors
        );
    });
}

// ---------------------------------------------------------------------------
// PERF-07-H RF01 — real RustFS sort-bound cold lifecycle
// ---------------------------------------------------------------------------

#[path = "common/perf07h.rs"]
mod perf07h;

use perf07h::HCounts;

#[test]
#[ignore = "requires a running pinned RustFS instance"]
fn perf07h_rf01_real_rustfs_sort_bound_lifecycle() {
    run(async {
        use quervant_objectstore::ObjectStore;
        let (endpoint, bucket, access, secret, region) = require_env();
        let store = Arc::new(
            S3ObjectStore::new(S3Config::rustfs(endpoint, region, bucket, access, secret))
                .expect("config"),
        );
        store.create_bucket_if_absent().await.expect("bucket");
        let run_tag = format!("{}-{}", std::process::id(), run_id());
        let prefix = format!("perf07h/rf01-{run_tag}");
        let workspace = |suffix: &str| {
            std::env::temp_dir().join(format!("quervant-perf07h-rf01-{run_tag}-{suffix}"))
        };
        let config = |suffix: &str| {
            RemoteConfig::new(
                RemoteKeyPrefix::parse(prefix.clone()).expect("prefix"),
                workspace(suffix),
            )
        };
        let schema = perf07h::schema();
        let registry = AnalyzerRegistry::builtin();
        let limits = perf07h::limits();
        let mut total = HCounts::default();
        let merge = |total: &mut HCounts, view: &HCounts| {
            total.successful_searches += view.successful_searches;
            total.hit_checks += view.hit_checks;
            total.token_checks += view.token_checks;
            total.stale_errors += view.stale_errors;
        };

        // 1. Publish G1 from an initial workspace that is then removed.
        let initial = config("initial");
        assert!(!initial.workspace_root().exists());
        let index = RemoteIndex::create(
            Arc::clone(&store),
            initial.clone(),
            schema.clone(),
            registry.clone(),
            limits.clone(),
        )
        .await
        .expect("create");
        {
            let mut writer = index.writer().await.expect("writer");
            for i in 0..512u64 {
                writer
                    .apply(quervant_core::contract::document::MutationRequest::insert(
                        perf07h::document(i),
                    ))
                    .expect("insert");
            }
            let outcome = writer.commit().await.expect("commit g1");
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
        drop(index);
        std::fs::remove_dir_all(initial.workspace_root()).expect("remove initial");
        assert!(!initial.workspace_root().exists());

        // 2. Cold G1 bootstrap from RustFS.
        let g1_config = config("g1");
        assert!(!g1_config.workspace_root().exists());
        let g1_index = RemoteIndex::open_existing(
            Arc::clone(&store),
            g1_config.clone(),
            schema.clone(),
            registry.clone(),
            limits.clone(),
        )
        .await
        .expect("cold g1");
        assert_eq!(g1_index.generation(), Some(1));
        let pit = g1_index.pin().expect("pin g1");
        let g1_snapshot = Arc::clone(pit.snapshot());
        perf07h::assert_visibility(&g1_snapshot, 1, 1, 512, 512);
        let mut before = 0u64;
        let mut after = 0u64;
        let mut view = HCounts::default();
        let g1_responses = perf07h::verify_view_with_hook(
            &g1_snapshot,
            &schema,
            perf07h::ViewCase::G1,
            1,
            &mut view,
            |phase| match phase {
                "after_v01" => before = g1_index.transfer_stats().requests(),
                "after_v02" => after = g1_index.transfer_stats().requests(),
                _ => {}
            },
        );
        perf07h::assert_view_counts(&view);
        merge(&mut total, &view);
        let pair_g1 = (before, after);
        // Total budgeted transfer GETs at cold open: one manifest, one
        // mutation-state sidecar and one segment; V02 adds none.
        assert_eq!(pair_g1, (3, 3), "G1 V02 provider pair");
        let saved_token = g1_responses[2].next_cursor.clone().expect("G1 V03 token");
        // Original immutable remote segment bytes.
        let mut originals = Vec::new();
        for segment in g1_snapshot.segments() {
            let key = g1_config
                .prefix()
                .object_key(segment.meta().object_key())
                .expect("object key");
            let bytes = ObjectStore::get(
                store.as_ref(),
                &key,
                None,
                &quervant_objectstore::TransferLimits::new(segment.meta().descriptor().length),
            )
            .await
            .expect("get original");
            assert!(segment.meta().descriptor().matches(&bytes));
            originals.push((key, segment.meta().descriptor(), bytes));
        }
        assert!(!originals.is_empty());
        drop(g1_snapshot);

        // 3. Publish G2 through the retained G1 owner, then cold-open it.
        {
            let mut writer = g1_index.writer().await.expect("writer");
            for i in [0u64, 1, 127, 128, 256, 383, 511] {
                writer
                    .apply(quervant_core::contract::document::MutationRequest::delete(
                        DocumentKey::new(format!("doc-{i:04}")).expect("key"),
                    ))
                    .expect("delete");
            }
            writer
                .apply(quervant_core::contract::document::MutationRequest::upsert(
                    perf07h::document_other_20(),
                ))
                .expect("upsert");
            writer
                .apply(quervant_core::contract::document::MutationRequest::insert(
                    perf07h::document_512(),
                ))
                .expect("insert");
            let outcome = writer.commit().await.expect("commit g2");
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
        drop(g1_index);
        let g2_config = config("g2");
        assert!(!g2_config.workspace_root().exists());
        let g2_index = RemoteIndex::open_existing(
            Arc::clone(&store),
            g2_config.clone(),
            schema.clone(),
            registry.clone(),
            limits.clone(),
        )
        .await
        .expect("cold g2");
        assert_eq!(g2_index.generation(), Some(2));
        let g2_snapshot = g2_index.snapshot();
        perf07h::assert_visibility(&g2_snapshot, 2, 2, 514, 506);
        let requests_before_stale = g2_index.transfer_stats().requests();
        perf07h::expect_stale_token(&g2_snapshot, &schema, saved_token, &mut total);
        assert_eq!(
            g2_index.transfer_stats().requests(),
            requests_before_stale,
            "stale token performs no provider request"
        );
        let mut before = 0u64;
        let mut after = 0u64;
        let mut view = HCounts::default();
        perf07h::verify_view_with_hook(
            &g2_snapshot,
            &schema,
            perf07h::ViewCase::G2,
            2,
            &mut view,
            |phase| match phase {
                "after_v01" => before = g2_index.transfer_stats().requests(),
                "after_v02" => after = g2_index.transfer_stats().requests(),
                _ => {}
            },
        );
        perf07h::assert_view_counts(&view);
        merge(&mut total, &view);
        let pair_g2 = (before, after);
        // Two cold segments plus the manifest and sidecar; V02 adds none.
        assert_eq!(pair_g2, (4, 4), "G2 V02 provider pair");
        drop(g2_snapshot);

        // 4. Local compaction published with the existing absent-key tombstone.
        {
            let mut writer = g2_index.writer().await.expect("writer");
            let merged = writer.compact().expect("compact");
            assert_eq!(
                (
                    merged.generation,
                    merged.documents,
                    merged.segments_merged,
                    merged.no_op
                ),
                (3, 506, 2, false)
            );
            let sentinel = DocumentKey::new("perf07h-rf01-absent-publish").expect("key");
            writer
                .apply(quervant_core::contract::document::MutationRequest::delete(
                    sentinel,
                ))
                .expect("tombstone");
            let outcome = writer.commit().await.expect("publish g4");
            assert_eq!(
                (
                    outcome.generation,
                    outcome.documents,
                    outcome.segments_added,
                    outcome.no_op
                ),
                (4, 0, 0, false)
            );
        }
        drop(g2_index);

        // 5. Cold-open the published compacted generation 4.
        let compacted_config = config("compacted");
        assert!(!compacted_config.workspace_root().exists());
        let compacted = RemoteIndex::open_existing(
            Arc::clone(&store),
            compacted_config.clone(),
            schema.clone(),
            registry.clone(),
            limits.clone(),
        )
        .await
        .expect("cold g4");
        assert_eq!(compacted.generation(), Some(4));
        let compacted_snapshot = compacted.snapshot();
        perf07h::assert_visibility(&compacted_snapshot, 4, 1, 506, 506);
        let mut before = 0u64;
        let mut after = 0u64;
        let mut view = HCounts::default();
        perf07h::verify_view_with_hook(
            &compacted_snapshot,
            &schema,
            perf07h::ViewCase::G2,
            4,
            &mut view,
            |phase| match phase {
                "after_v01" => before = compacted.transfer_stats().requests(),
                "after_v02" => after = compacted.transfer_stats().requests(),
                _ => {}
            },
        );
        perf07h::assert_view_counts(&view);
        merge(&mut total, &view);
        let pair_compacted = (before, after);
        // One compacted segment plus the manifest and sidecar; V02 adds none.
        assert_eq!(pair_compacted, (3, 3), "compacted V02 provider pair");
        perf07h::verify_compacted_probe(&compacted_snapshot, &schema, 4);
        drop(compacted_snapshot);
        drop(compacted);

        // 6. Held G1 replay and unchanged original remote bytes.
        let held = pit.snapshot();
        perf07h::assert_visibility(held, 1, 1, 512, 512);
        let mut view = HCounts::default();
        let held_responses =
            perf07h::verify_view(held, &schema, perf07h::ViewCase::G1, 1, &mut view);
        assert_eq!(held_responses, g1_responses, "held G1 vector unchanged");
        perf07h::assert_view_counts(&view);
        merge(&mut total, &view);
        drop(pit);
        for (key, descriptor, bytes) in &originals {
            let reread = ObjectStore::get(
                store.as_ref(),
                key,
                None,
                &quervant_objectstore::TransferLimits::new(descriptor.length),
            )
            .await
            .expect("re-read original");
            assert!(descriptor.matches(&reread));
            assert_eq!(&reread, bytes, "original remote object unchanged");
        }
        perf07h::assert_bundle_counts(&total);
        assert_eq!((pair_g1, pair_g2, pair_compacted), ((3, 3), (4, 4), (3, 3)));
        drop(store);
        for suffix in ["initial", "g1", "g2", "compacted"] {
            let path = workspace(suffix);
            if path.exists() {
                std::fs::remove_dir_all(&path).expect("remove workspace");
            }
            assert!(!path.exists(), "{suffix} workspace removed");
        }
        println!(
            "PERF07H_RF01_PASS successes={} hit_checks={} token_checks={} stale_errors={} pairs={pair_g1:?},{pair_g2:?},{pair_compacted:?}",
            total.successful_searches, total.hit_checks, total.token_checks, total.stale_errors
        );
    });
}
