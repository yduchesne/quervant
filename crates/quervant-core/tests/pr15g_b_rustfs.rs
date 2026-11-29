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
