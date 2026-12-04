//! PERF-06-C2 — real filesystem vertical slices for the strict-term physical
//! executor.
//!
//! Every test in this file drives the genuine public path: a real
//! `FsDirectory`, the real writer, a real commit, a fresh `Index` reopen (or a
//! writer-refreshed snapshot for point-in-time tests), the real analyzer
//! registry and the public `UnifiedSearcher`. No fake executor, no fake
//! directory and no crate-private route counter is used here: the observable
//! oracle is a literal input-derived formula plus the independent
//! `Query::And([Term])` legacy path on the *same* snapshot.
//!
//! The B4/BM10 exact-term lane corpus (`doc_id`, `key`, `group`, `body`,
//! `payload`) is reproduced from the checked-in reviewed formula
//! `benchmarks/quervant_bench/lean/runtime.py::row_values`; this file never runs
//! a benchmark or acquires a timing sample.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use quervant_core::analysis::{AnalyzerRegistry, Cancellation, CancellationFlag, NeverCancel};
use quervant_core::contract::aggregation::{Aggregate, Aggregation, AggregationMetricValue};
use quervant_core::contract::batch::BatchBudget;
use quervant_core::contract::batch::{BatchQueryRequest, QueryRequest};
use quervant_core::contract::budget::{BudgetPolicy, Budgets};
use quervant_core::contract::capability::CapabilitySet;
use quervant_core::contract::document::{Cardinality, Document, DocumentKey, FieldValues};
use quervant_core::contract::query::Query;
use quervant_core::contract::result::{
    MissingValuePosition, Projection, QueryDemand, Sort, SortDirection, SortField, TopK,
};
use quervant_core::contract::schema::{FieldDefinition, FieldOptions, Schema};
use quervant_core::contract::value::{FieldType, FieldValue};
use quervant_core::index::{Index, IndexLimits, ReaderSnapshot};
use quervant_core::search::{
    SearchError, SearchLimits, UnifiedRequest, UnifiedResponse, UnifiedSearcher,
};
use quervant_core::segment::{SegmentLimits, parse_container};
use quervant_core::storage::{Directory, FsDirectory};

// ---------------------------------------------------------------------------
// Fixture
// ---------------------------------------------------------------------------

/// A unique temporary directory owned by one test.
struct TempDir {
    path: PathBuf,
}

impl TempDir {
    fn new(tag: &str) -> Self {
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|value| value.as_nanos())
            .unwrap_or(0);
        let serial = NEXT.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        let path = std::env::temp_dir().join(format!(
            "quervant-perf06-c2-{tag}-{}-{nanos}-{serial}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).expect("create temp dir");
        Self { path }
    }

    fn path(&self) -> &Path {
        &self.path
    }

    fn directory(&self) -> Arc<dyn Directory> {
        Arc::new(FsDirectory::open(&self.path).expect("fs directory"))
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

/// The accepted B4 adapter's five-field schema.
fn b4_schema() -> Schema {
    Schema::new(
        vec![
            FieldDefinition::new(
                "doc_id",
                FieldType::Keyword,
                Cardinality::Single,
                FieldOptions::new(true, true, true),
            ),
            FieldDefinition::new(
                "key",
                FieldType::Keyword,
                Cardinality::Single,
                FieldOptions::new(true, true, false),
            ),
            FieldDefinition::new(
                "group",
                FieldType::Keyword,
                Cardinality::Single,
                FieldOptions::new(true, true, false),
            ),
            FieldDefinition::new(
                "body",
                FieldType::Keyword,
                Cardinality::Single,
                FieldOptions::new(false, true, false),
            ),
            FieldDefinition::new(
                "payload",
                FieldType::Keyword,
                Cardinality::Single,
                FieldOptions::new(false, true, false),
            ),
        ],
        None,
    )
    .expect("schema")
}

/// The reviewed PR15D/BM10 row formula. Returns
/// `(doc_id, key, group, body, payload)`.
fn row_values(index: usize) -> (String, &'static str, &'static str, &'static str, String) {
    let key = if index == 0 {
        "singleton"
    } else if index.is_multiple_of(2) {
        "common"
    } else {
        "other"
    };
    let group = if index.is_multiple_of(8) {
        "medium"
    } else {
        "different"
    };
    let body = if index.is_multiple_of(2) {
        "alpha beta"
    } else {
        "gamma delta"
    };
    (
        format!("d{index:08}"),
        key,
        group,
        body,
        format!("payload-{index:08}"),
    )
}

fn b4_document(index: usize) -> Document {
    let (doc_id, key, group, body, payload) = row_values(index);
    let mut document = Document::new(DocumentKey::new(doc_id.clone()).expect("key"));
    document
        .insert("doc_id", FieldValues::Single(FieldValue::Keyword(doc_id)))
        .expect("doc_id");
    document
        .insert(
            "key",
            FieldValues::Single(FieldValue::Keyword(key.to_owned())),
        )
        .expect("key");
    document
        .insert(
            "group",
            FieldValues::Single(FieldValue::Keyword(group.to_owned())),
        )
        .expect("group");
    document
        .insert(
            "body",
            FieldValues::Single(FieldValue::Keyword(body.to_owned())),
        )
        .expect("body");
    document
        .insert("payload", FieldValues::Single(FieldValue::Keyword(payload)))
        .expect("payload");
    document
}

/// The bounded writer limits required for a single-commit 100K corpus. The
/// published `IndexLimits::default()` caps pending documents at 10,000, so a
/// 100K single commit must use explicit limits; global defaults are untouched.
fn large_index_limits() -> IndexLimits {
    IndexLimits::new()
        .with_max_pending_docs(1_000_000)
        .with_max_pending_bytes(512 * 1024 * 1024)
        .with_max_replay_entries(1_000_000)
        .with_max_replay_bytes(256 * 1024 * 1024)
}

/// A committed on-disk corpus and its reopened index/snapshot.
struct Corpus {
    _temp: TempDir,
    schema: Schema,
    registry: AnalyzerRegistry,
    /// Retained so the opened index handle stays alive for the whole test.
    _index: Index,
    snapshot: Arc<ReaderSnapshot>,
}

impl Corpus {
    /// Build `segments.len()` commits, each carrying one slice of the B4 corpus.
    fn build(tag: &str, segments: &[Vec<usize>]) -> Self {
        let temp = TempDir::new(tag);
        let directory = temp.directory();
        let schema = b4_schema();
        let registry = AnalyzerRegistry::builtin();
        let limits = large_index_limits();
        {
            let index = Index::create_with_limits(
                Arc::clone(&directory),
                schema.clone(),
                registry.clone(),
                limits.clone(),
            )
            .expect("create");
            for segment in segments {
                let mut writer = index.writer().expect("writer");
                for index in segment {
                    writer.insert(b4_document(*index)).expect("insert");
                }
                writer.commit().expect("commit");
            }
        }
        let index =
            Index::open_with_limits(directory, schema.clone(), registry.clone(), limits.clone())
                .expect("reopen");
        let snapshot = index.snapshot();
        Self {
            _temp: temp,
            schema,
            registry,
            _index: index,
            snapshot,
        }
    }

    fn single(tag: &str, count: usize) -> Self {
        Self::build(tag, &[(0..count).collect()])
    }

    fn searcher(&self) -> UnifiedSearcher<'_> {
        UnifiedSearcher::new(
            &self.snapshot,
            &self.schema,
            &self.registry,
            SearchLimits::default(),
        )
    }

    fn searcher_with(&self, limits: SearchLimits) -> UnifiedSearcher<'_> {
        UnifiedSearcher::new(&self.snapshot, &self.schema, &self.registry, limits)
    }
}

/// The four exact-term lanes: `(field, term, literal expected count)`.
fn class_expectation(class: &str, count: usize) -> (&'static str, &'static str, u64) {
    match class {
        "absent" => ("key", "never", 0),
        "rare" => ("key", "singleton", 1),
        "medium" => ("group", "medium", (count / 8) as u64),
        "common" => ("key", "common", (count / 2 - 1) as u64),
        other => panic!("unknown class {other}"),
    }
}

/// An exact-term query on an indexed `Keyword` field.
fn term_query(field: &str, term: &str) -> Query {
    Query::Term {
        field: field.to_owned(),
        value: FieldValue::Keyword(term.to_owned()),
    }
}

/// An exact-term query on an analyzed `Text` field.
fn text_term(field: &str, term: &str) -> Query {
    Query::Term {
        field: field.to_owned(),
        value: FieldValue::Text(term.to_owned()),
    }
}

/// The independent, semantically equivalent legacy route for the same term.
fn legacy_query(field: &str, term: &str) -> Query {
    Query::And(vec![term_query(field, term)])
}

/// The same ineligible Legacy comparison for an analyzed `Text` field.
fn legacy_text_query(field: &str, term: &str) -> Query {
    Query::And(vec![text_term(field, term)])
}

fn doc_id_sort(direction: SortDirection) -> Sort {
    let mut field = SortField::new("doc_id", direction);
    field.missing = MissingValuePosition::Last;
    Sort::new(vec![field])
}

fn full_projection() -> Projection {
    Projection::Fields(vec![
        "doc_id".to_owned(),
        "key".to_owned(),
        "group".to_owned(),
        "body".to_owned(),
        "payload".to_owned(),
    ])
}

/// Full projection for the scoring fixture (it has no `key`/`group`/`payload`).
fn scoring_projection() -> Projection {
    Projection::Fields(vec!["doc_id".to_owned(), "body".to_owned()])
}

fn request(query: Query, top_k: usize, sort: Sort, projection: Projection) -> UnifiedRequest {
    let mut request = UnifiedRequest::new(query, TopK::new(top_k).expect("top-k"));
    request.sort = sort;
    request.projection = projection;
    request
}

fn search(corpus: &Corpus, request: &UnifiedRequest) -> Result<UnifiedResponse, SearchError> {
    corpus
        .searcher()
        .search(request, &Budgets::new(), &NeverCancel)
}

fn search_with(
    corpus: &Corpus,
    request: &UnifiedRequest,
    limits: SearchLimits,
    cancel: &dyn Cancellation,
) -> Result<UnifiedResponse, SearchError> {
    corpus
        .searcher_with(limits)
        .search(request, &Budgets::new(), cancel)
}

fn keys(response: &UnifiedResponse) -> Vec<String> {
    response
        .hits
        .iter()
        .map(|hit| hit.key.as_str().to_owned())
        .collect()
}

fn scores(response: &UnifiedResponse) -> Vec<Option<u64>> {
    response
        .hits
        .iter()
        .map(|hit| hit.score.map(f64::to_bits))
        .collect()
}

/// The literal ascending first `min(k, count)` document ids of the corpus,
/// filtered by the lane predicate.
fn expected_lane_keys(class: &str, count: usize, top_k: usize, ascending: bool) -> Vec<String> {
    let mut ids: Vec<String> = (0..count)
        .filter(|index| match class {
            "absent" => false,
            "rare" => *index == 0,
            "medium" => index % 8 == 0,
            "common" => *index != 0 && index % 2 == 0,
            other => panic!("unknown class {other}"),
        })
        .map(|index| row_values(index).0)
        .collect();
    if !ascending {
        ids.reverse();
    }
    ids.truncate(top_k);
    ids
}

#[test]
fn ordered_prefix_first_page_and_continuation_survive_deletes_and_reopen() {
    use quervant_core::contract::document::MutationRequest;

    let corpus = Corpus::single("ordered-prefix", 8_256);
    let check = |snapshot: &ReaderSnapshot, deleted: bool| {
        let searcher = UnifiedSearcher::new(
            snapshot,
            &corpus.schema,
            &corpus.registry,
            SearchLimits::default(),
        );
        let run = |request: &UnifiedRequest| {
            searcher
                .search(request, &Budgets::new(), &NeverCancel)
                .expect("search ordered index")
        };
        let mut pages = Vec::new();
        for demand in [QueryDemand::Legacy, QueryDemand::NoScores] {
            let mut term = request(
                term_query("key", "common"),
                10,
                doc_id_sort(SortDirection::Asc),
                Projection::Fields(vec!["doc_id".into(), "payload".into()]),
            );
            term.demand = demand;
            let mut reference = term.clone();
            reference.query = legacy_query("key", "common");
            let cold = run(&term);
            for page in 0..2 {
                let actual = run(&term);
                let expected = run(&reference);
                if page == 0 {
                    assert_eq!(cold, actual, "cold and warm first-page results");
                }
                assert_response_except_cursor_fingerprint(&actual, &expected, "ordered prefix");
                assert_eq!(actual.total_hits, if deleted { 4_125 } else { 4_127 });
                assert_eq!(actual.hits.len(), 10);
                for (rank, hit) in actual.hits.iter().enumerate() {
                    // The term matches even rows starting at 2. Deleting the first
                    // match advances both pages; deleting the last changes only total.
                    let index = 2 * (page * 10 + rank + if deleted { 2 } else { 1 });
                    let (id, _, _, _, payload) = row_values(index);
                    assert_eq!(hit.key.as_str(), id);
                    assert_eq!(hit.score.is_some(), demand == QueryDemand::Legacy);
                    assert_eq!(
                        hit.fields,
                        [
                            (
                                "doc_id".into(),
                                FieldValues::Single(FieldValue::Keyword(id))
                            ),
                            (
                                "payload".into(),
                                FieldValues::Single(FieldValue::Keyword(payload))
                            ),
                        ]
                    );
                }
                term.after = Some(actual.next_cursor.clone().expect("next page"));
                reference.after = Some(expected.next_cursor.expect("reference next page"));
                pages.push(actual);
            }
        }
        pages
    };
    let before = check(&corpus.snapshot, false);
    {
        let mut writer = corpus._index.writer().expect("open writer");
        for index in [2, 8_254] {
            let key = DocumentKey::new(row_values(index).0).expect("key");
            writer.apply(MutationRequest::delete(key)).expect("delete");
        }
        writer.commit().expect("commit deletes");
    }
    let reopened = Index::open_with_limits(
        corpus._temp.directory(),
        corpus.schema.clone(),
        corpus.registry.clone(),
        large_index_limits(),
    )
    .expect("reopen masked index");
    let masked = check(&reopened.snapshot(), true);
    assert_ne!(before[0].generation, masked[0].generation);
    assert_eq!(
        before,
        check(&corpus.snapshot, false),
        "held snapshot pages"
    );
}

// ---------------------------------------------------------------------------
// C2-I01 / C2-I10 — real writer/commit/reopen, 10K and 100K, exact-term lanes
// ---------------------------------------------------------------------------

/// C2-I01 plus C2-I10: the accepted B4 logical exact-keyword workload, executed
/// on genuine `FsDirectory` segments. Sixteen lanes = 4 classes x {10K, 100K} x
/// K in {10, 100}. Each lane asserts the literal expected count, the ascending
/// first `min(K, M)` keys, the full projected fields, cursor presence and
/// bit-identical scores against the ineligible `And([Term])` reference.
#[test]
fn c2_i01_i10_b4_formula_exact_term_lanes() {
    let corpus_10k = Corpus::single("b4-10k", 10_000);
    let corpus_100k = Corpus::single("b4-100k", 100_000);
    for (corpus, count) in [(&corpus_10k, 10_000usize), (&corpus_100k, 100_000)] {
        for class in ["absent", "rare", "medium", "common"] {
            let (field, term, expected) = class_expectation(class, count);
            for top_k in [10usize, 100] {
                let page = request(
                    term_query(field, term),
                    top_k,
                    doc_id_sort(SortDirection::Asc),
                    full_projection(),
                );
                let response = search(corpus, &page).expect("search");
                assert_eq!(response.total_hits, expected, "{class} {count} k={top_k}");
                let want = expected_lane_keys(class, count, top_k, true);
                assert_eq!(keys(&response), want, "{class} {count} k={top_k}");
                assert_eq!(
                    response.next_cursor.is_some(),
                    expected > top_k as u64,
                    "{class} {count} k={top_k} cursor"
                );
                for hit in &response.hits {
                    let projected: Vec<&str> =
                        hit.fields.iter().map(|(name, _)| name.as_str()).collect();
                    assert_eq!(
                        projected,
                        ["doc_id", "key", "group", "body", "payload"],
                        "{class} {count} k={top_k} projection order"
                    );
                }
                // Independent legacy route on the same snapshot: same hits, same
                // score bits, same count. (The wrapper query legitimately has a
                // different cursor fingerprint, so only presence is compared.)
                let reference = search(
                    corpus,
                    &request(
                        legacy_query(field, term),
                        top_k,
                        doc_id_sort(SortDirection::Asc),
                        full_projection(),
                    ),
                )
                .expect("legacy reference");
                assert_eq!(reference.total_hits, response.total_hits);
                assert_eq!(keys(&reference), keys(&response));
                assert_eq!(scores(&reference), scores(&response));
                assert_eq!(
                    reference.next_cursor.is_some(),
                    response.next_cursor.is_some()
                );
            }
        }
    }
}

// ---------------------------------------------------------------------------
// C2-I02 — scores, full projection and reverse sort
// ---------------------------------------------------------------------------

/// A corpus whose term frequencies and document lengths differ, so BM25 scores
/// are genuinely distinct, with a sortable Keyword column plus missing/null/
/// multivalue-one variants.
fn scoring_schema() -> Schema {
    Schema::new(
        vec![
            FieldDefinition::new(
                "grp",
                FieldType::Keyword,
                Cardinality::Single,
                FieldOptions::new(true, false, false),
            ),
            FieldDefinition::new(
                "doc_id",
                FieldType::Keyword,
                Cardinality::Single,
                FieldOptions::new(true, true, true),
            ),
            FieldDefinition::new(
                "body",
                FieldType::Text,
                Cardinality::Single,
                FieldOptions::indexed_stored(),
            )
            .with_analyzer("standard_folded"),
        ],
        None,
    )
    .expect("schema")
}

fn scoring_document(index: usize) -> Document {
    let mut document = Document::new(DocumentKey::new(format!("s{index:04}")).expect("key"));
    document
        .insert(
            "grp",
            FieldValues::Single(FieldValue::Keyword("common".to_owned())),
        )
        .expect("grp");
    document
        .insert(
            "doc_id",
            FieldValues::Single(FieldValue::Keyword(format!("s{index:04}"))),
        )
        .expect("doc_id");
    let mut words: Vec<&str> = vec!["alpha"; 1 + index % 4];
    words.extend(std::iter::repeat_n("gamma", index % 5));
    document
        .insert(
            "body",
            FieldValues::Single(FieldValue::Text(words.join(" "))),
        )
        .expect("body");
    document
}

#[test]
fn c2_i02_scores_full_projection_and_reverse_sort() {
    let temp = TempDir::new("i02");
    let directory = temp.directory();
    let schema = scoring_schema();
    let registry = AnalyzerRegistry::builtin();
    {
        let index = Index::create_with_limits(
            Arc::clone(&directory),
            schema.clone(),
            registry.clone(),
            large_index_limits(),
        )
        .expect("create");
        let mut writer = index.writer().expect("writer");
        for position in 0..40usize {
            writer.insert(scoring_document(position)).expect("insert");
        }
        writer.commit().expect("commit");
    }
    let index = Index::open_with_limits(
        directory,
        schema.clone(),
        registry.clone(),
        large_index_limits(),
    )
    .expect("reopen");
    let snapshot = index.snapshot();
    let searcher = UnifiedSearcher::new(&snapshot, &schema, &registry, SearchLimits::default());
    let query = text_term("body", "alpha");
    for direction in [SortDirection::Asc, SortDirection::Desc] {
        let page = request(
            query.clone(),
            10,
            doc_id_sort(direction),
            scoring_projection(),
        );
        let response = searcher
            .search(&page, &Budgets::new(), &NeverCancel)
            .expect("physical");
        let reference = searcher
            .search(
                &request(
                    legacy_text_query("body", "alpha"),
                    10,
                    doc_id_sort(direction),
                    scoring_projection(),
                ),
                &Budgets::new(),
                &NeverCancel,
            )
            .expect("legacy");
        assert_eq!(keys(&response), keys(&reference), "{direction:?}");
        assert_eq!(scores(&response), scores(&reference), "{direction:?}");
        assert_eq!(response.total_hits, 40);
        // Independent literal order oracle over zero-padded ids.
        let mut wanted: Vec<String> = (0..40).map(|index| format!("s{index:04}")).collect();
        if direction == SortDirection::Desc {
            wanted.reverse();
        }
        wanted.truncate(10);
        assert_eq!(keys(&response), wanted, "{direction:?} literal order");
        // Scores are distinct enough that the two directions disagree on order.
        for hit in &response.hits {
            let score = hit.score.expect("lexical score");
            assert!(score.is_finite() && score >= 0.0);
        }
    }
    // The ascending and descending pages must not be identical.
    let ascending = searcher
        .search(
            &request(
                query.clone(),
                10,
                doc_id_sort(SortDirection::Asc),
                scoring_projection(),
            ),
            &Budgets::new(),
            &NeverCancel,
        )
        .expect("asc");
    let descending = searcher
        .search(
            &request(
                query,
                10,
                doc_id_sort(SortDirection::Desc),
                scoring_projection(),
            ),
            &Budgets::new(),
            &NeverCancel,
        )
        .expect("desc");
    assert_ne!(keys(&ascending), keys(&descending));
    assert_eq!(scores(&ascending).len(), scores(&descending).len());
}

// ---------------------------------------------------------------------------
// C2-I03 — PIT, update, delete, merge and reopen
// ---------------------------------------------------------------------------

#[test]
fn c2_i03_pit_update_delete_merge_reopen() {
    let temp = TempDir::new("i03");
    let directory = temp.directory();
    let schema = b4_schema();
    let registry = AnalyzerRegistry::builtin();
    let limits = large_index_limits();
    {
        let index = Index::create_with_limits(
            Arc::clone(&directory),
            schema.clone(),
            registry.clone(),
            limits.clone(),
        )
        .expect("create");
        for segment in [0usize..40, 40..80, 80..120] {
            let mut writer = index.writer().expect("writer");
            for position in segment {
                writer.insert(b4_document(position)).expect("insert");
            }
            writer.commit().expect("commit");
        }
    }
    let mut index =
        Index::open_with_limits(directory, schema.clone(), registry.clone(), limits.clone())
            .expect("reopen");
    let old = index.snapshot();
    let common = |top_k: usize| {
        request(
            term_query("key", "common"),
            top_k,
            doc_id_sort(SortDirection::Asc),
            full_projection(),
        )
    };
    let old_searcher = UnifiedSearcher::new(&old, &schema, &registry, SearchLimits::default());
    let before = old_searcher
        .search(&common(10), &Budgets::new(), &NeverCancel)
        .expect("old view");
    assert_eq!(before.total_hits, 59, "0..120 even minus the singleton");

    // Delete two matching documents, update another, add one new match.
    let new_snapshot = {
        let mut writer = index.writer().expect("writer");
        for key in ["d00000002", "d00000004"] {
            writer
                .apply(quervant_core::contract::document::MutationRequest::delete(
                    DocumentKey::new(key).expect("key"),
                ))
                .expect("delete");
        }
        let mut updated = b4_document(6);
        updated
            .insert(
                "key",
                FieldValues::Single(FieldValue::Keyword("other".to_owned())),
            )
            .expect("key");
        writer
            .apply(quervant_core::contract::document::MutationRequest::upsert(
                updated,
            ))
            .expect("upsert");
        writer.insert(b4_document(9999)).expect("insert");
        writer.commit().expect("commit");
        writer.refresh().expect("refresh")
    };
    let new_searcher =
        UnifiedSearcher::new(&new_snapshot, &schema, &registry, SearchLimits::default());
    let after = new_searcher
        .search(&common(10), &Budgets::new(), &NeverCancel)
        .expect("new view");
    assert_eq!(
        after.total_hits, 56,
        "59 - 2 deleted - 1 updated (doc 6 leaves the class); doc 9999 is odd"
    );
    assert!(keys(&after).iter().all(|key| key != "d00000002"));
    assert!(keys(&before).iter().all(|key| key != "d00009999"));

    // The pinned old snapshot is unaffected by the newer generation.
    let pinned = old_searcher
        .search(&common(10), &Budgets::new(), &NeverCancel)
        .expect("pinned view");
    assert_eq!(pinned.total_hits, 59);
    assert_eq!(pinned.generation, before.generation);
    assert_ne!(after.generation, before.generation);

    // Merge/compact then reopen from disk: the surviving generation must answer
    // exactly like the merged snapshot.
    {
        let mut writer = index.writer().expect("writer");
        writer.compact().expect("compact");
        writer.commit().expect("commit compact");
    }
    index = Index::open_with_limits(
        Arc::new(FsDirectory::open(temp.path()).expect("fs")),
        schema.clone(),
        registry.clone(),
        limits,
    )
    .expect("reopen after compaction");
    let reopened = index.snapshot();
    let reopened_searcher =
        UnifiedSearcher::new(&reopened, &schema, &registry, SearchLimits::default());
    let merged = reopened_searcher
        .search(&common(10), &Budgets::new(), &NeverCancel)
        .expect("merged view");
    assert_eq!(merged.total_hits, 56);
    assert_eq!(keys(&merged), keys(&after));
}

// ---------------------------------------------------------------------------
// C2-I04 — real keys and the duplicate policy
// ---------------------------------------------------------------------------

#[test]
fn c2_i04_duplicates_and_optional_fallback() {
    // Repeated upserts of one logical key never produce two live hits: identity is
    // the exact logical key, and the physical route agrees with the legacy route.
    let temp = TempDir::new("i04");
    let directory = temp.directory();
    let schema = b4_schema();
    let registry = AnalyzerRegistry::builtin();
    let limits = large_index_limits();
    {
        let index = Index::create_with_limits(
            Arc::clone(&directory),
            schema.clone(),
            registry.clone(),
            limits.clone(),
        )
        .expect("create");
        let mut writer = index.writer().expect("writer");
        for position in 0..30usize {
            writer.insert(b4_document(position)).expect("insert");
        }
        writer.commit().expect("commit");
        for _ in 0..3 {
            writer
                .apply(quervant_core::contract::document::MutationRequest::upsert(
                    b4_document(2),
                ))
                .expect("upsert");
        }
        writer.commit().expect("commit");
    }
    let index = Index::open_with_limits(directory, schema.clone(), registry.clone(), limits)
        .expect("reopen");
    let snapshot = index.snapshot();
    let searcher = UnifiedSearcher::new(&snapshot, &schema, &registry, SearchLimits::default());
    let physical = searcher
        .search(
            &request(
                term_query("key", "common"),
                5,
                doc_id_sort(SortDirection::Asc),
                full_projection(),
            ),
            &Budgets::new(),
            &NeverCancel,
        )
        .expect("physical");
    let reference = searcher
        .search(
            &request(
                legacy_query("key", "common"),
                5,
                doc_id_sort(SortDirection::Asc),
                full_projection(),
            ),
            &Budgets::new(),
            &NeverCancel,
        )
        .expect("legacy");
    assert_eq!(physical.total_hits, 14, "even non-zero ids in 0..30");
    assert_eq!(keys(&physical), keys(&reference));
    assert_eq!(scores(&physical), scores(&reference));
    // Every returned key is a real, projection-backed document key.
    for hit in &physical.hits {
        let projected = hit
            .fields
            .iter()
            .find(|(name, _)| name == "doc_id")
            .expect("doc_id projected");
        assert_eq!(
            projected.1,
            FieldValues::Single(FieldValue::Keyword(hit.key.as_str().to_owned()))
        );
    }
    // Forced-ExactSet duplicate mode (unit-seam only) and segment-level B3 refusal
    // are proved by `search::unified::c2_tests::c2_u17_ordinal_unavailable_and_b3_refusal`;
    // this test proves the public duplicate outcome.
}

// ---------------------------------------------------------------------------
// C2-I05 — real multi-page cursor
// ---------------------------------------------------------------------------

#[test]
fn c2_i05_real_cursor_multi_page() {
    let corpus = Corpus::single("i05", 60);
    let mut collected: Vec<String> = Vec::new();
    let mut cursor = None;
    let mut pages = 0usize;
    loop {
        let mut request = request(
            term_query("key", "common"),
            7,
            doc_id_sort(SortDirection::Asc),
            full_projection(),
        );
        request.after = cursor;
        let response = search(&corpus, &request).expect("page");
        collected.extend(keys(&response));
        pages += 1;
        assert!(pages < 20, "bounded paging");
        match response.next_cursor {
            Some(next) => cursor = Some(next),
            None => break,
        }
    }
    let expected = expected_lane_keys("common", 60, usize::MAX, true);
    assert_eq!(collected, expected);
    assert_eq!(
        collected.len(),
        collected
            .iter()
            .collect::<std::collections::BTreeSet<_>>()
            .len()
    );
    assert!(pages > 1);
}

// ---------------------------------------------------------------------------
// C2-I06 — authenticated committed segment bytes
// ---------------------------------------------------------------------------

#[test]
fn c2_i06_corrupt_container_and_legacy_errors() {
    let corpus = Corpus::single("i06", 32);
    let guard = corpus
        .snapshot
        .open_segment_reader(0)
        .expect("guarded segment reader");
    let bytes = guard.reader().bytes().to_vec();
    drop(guard);
    // The committed bytes are a self-describing, checksummed container.
    let view = parse_container(&bytes, &SegmentLimits::default()).expect("container");
    assert!(view.doc_count() >= 32);
    // A single flipped byte in the payload region must be rejected by the codec:
    // there is no path that silently serves tampered committed data.
    let mut tampered = bytes.clone();
    let midpoint = tampered.len() / 2;
    tampered[midpoint] ^= 0xFF;
    assert!(
        quervant_core::segment::SegmentReader::open(tampered, SegmentLimits::default()).is_err(),
        "a checksum mismatch must be rejected at open"
    );
    // The pristine committed segment still answers through the public path.
    let response = search(
        &corpus,
        &request(
            term_query("key", "common"),
            5,
            doc_id_sort(SortDirection::Asc),
            full_projection(),
        ),
    )
    .expect("pristine search");
    assert_eq!(response.total_hits, 15);
    // Structural corruption fixtures for the selected/unselected posting and key
    // bodies are executed by the crate unit tests
    // `search::execute::c2_physical_tests::{c2_p03_corrupt_postings_precede_every_callback,
    // c2_p04_late_score_fault_precedes_corrupt_doc_keys}`; a committed filesystem
    // segment cannot be rewritten behind its recorded digest.
}

// ---------------------------------------------------------------------------
// C2-I07 — batch, aggregation and unsupported shapes
// ---------------------------------------------------------------------------

#[test]
fn c2_i07_batch_aggregate_and_unsupported_shapes() {
    let corpus = Corpus::single("i07", 40);
    // Batch slot with a real aggregation over the same index. Batch execution
    // creates its own cumulative meter, so the physical route can never be used.
    let mut query = QueryRequest::new(term_query("key", "common"));
    query.sort = doc_id_sort(SortDirection::Asc);
    query.top_k = TopK::new(5).expect("top-k");
    query.projection = full_projection();
    let mut aggregation = Aggregation::new();
    aggregation.aggregates.push(Aggregate::count());
    query.aggregation = Some(aggregation);
    let batch_request = BatchQueryRequest::new(vec![query], None, BatchBudget::new(2));
    // An explicit, generous test-only batch policy; the checked-in default policy
    // intentionally leaves the batch budgets unconfigured.
    let policy = BudgetPolicy::new(
        Budgets::new()
            .with(
                quervant_core::contract::budget::BudgetKind::QueriesPerBatch,
                16,
            )
            .expect("queries")
            .with(
                quervant_core::contract::budget::BudgetKind::BatchMemoryBytes,
                1 << 30,
            )
            .expect("memory")
            .with(
                quervant_core::contract::budget::BudgetKind::BatchResponseBytes,
                1 << 30,
            )
            .expect("response")
            .with(
                quervant_core::contract::budget::BudgetKind::BatchAggregate,
                1 << 30,
            )
            .expect("work"),
        Budgets::new(),
        Budgets::new(),
        Budgets::new(),
    );
    let response = quervant_core::search::execute_batch(
        &corpus.snapshot,
        &corpus.schema,
        &corpus.registry,
        SearchLimits::default(),
        &batch_request,
        &policy,
        &CapabilitySet::new(),
        &NeverCancel,
    )
    .expect("batch aggregation");
    let slots = response.results();
    assert_eq!(slots.len(), 1);
    let aggregated = match &slots[0] {
        quervant_core::contract::batch::PerQueryOutcome::Success(hit) => hit,
        other => panic!("unexpected batch outcome: {other:?}"),
    };
    assert_eq!(aggregated.total_hits, 19);
    let aggregation = aggregated.aggregation.as_ref().expect("aggregation result");
    assert_eq!(aggregation.groups.len(), 1);
    assert!(matches!(
        aggregation.groups[0].metrics.as_slice(),
        [AggregationMetricValue::Count(19)]
    ));
    // Multi-term expansion, typed and Boolean shapes keep their own results.
    let prefix = search(
        &corpus,
        &request(
            Query::Prefix {
                field: "key".to_owned(),
                prefix: "comm".to_owned(),
            },
            5,
            doc_id_sort(SortDirection::Asc),
            full_projection(),
        ),
    )
    .expect("prefix");
    assert_eq!(prefix.total_hits, 19);
    let boolean = search(
        &corpus,
        &request(
            Query::Or(vec![
                term_query("key", "singleton"),
                term_query("key", "common"),
            ]),
            5,
            doc_id_sort(SortDirection::Asc),
            full_projection(),
        ),
    )
    .expect("boolean");
    assert_eq!(boolean.total_hits, 20);
    let typed = search(
        &corpus,
        &request(
            Query::Exists {
                field: "doc_id".to_owned(),
            },
            5,
            doc_id_sort(SortDirection::Asc),
            full_projection(),
        ),
    )
    .expect("typed");
    assert_eq!(typed.total_hits, 40);
    for hit in &typed.hits {
        assert!(hit.score.is_none(), "a filter-only hit has no score");
    }
}

// ---------------------------------------------------------------------------
// C2-I08 — resource and cancellation atomicity
// ---------------------------------------------------------------------------

#[test]
fn c2_i08_resource_cancellation_atomicity() {
    let corpus = Corpus::single("i08", 48);
    let page = request(
        term_query("key", "common"),
        3,
        doc_id_sort(SortDirection::Asc),
        full_projection(),
    );
    // `m = 23` per-segment effective-live matches: the virtual peak is
    // `3m = 69` entries and `128m = 2944` bytes. Every document is live with
    // persisted native norms, so statistics preparation is scan-free and the
    // evaluator scans exactly 23 posting occurrences.
    let expected_keys = expected_lane_keys("common", 48, 3, true);
    assert_eq!(
        expected_keys,
        vec![
            "d00000002".to_owned(),
            "d00000004".to_owned(),
            "d00000006".to_owned()
        ],
        "literal ascending common lane"
    );

    /// Assert that `observed` is the exact admitted response: hit count, total,
    /// generation, view ordinal, ordered keys and projected fields, explicit score
    /// bits, the **complete cursor** and the aggregation payload.
    fn assert_same_response(left: &UnifiedResponse, right: &UnifiedResponse, label: &str) {
        assert_eq!(left.hits.len(), right.hits.len(), "{label}: hit count");
        assert_eq!(left.total_hits, right.total_hits, "{label}: total hits");
        assert_eq!(left.generation, right.generation, "{label}: generation");
        assert_eq!(
            left.view_ordinal, right.view_ordinal,
            "{label}: view ordinal"
        );
        assert_eq!(
            left.next_cursor, right.next_cursor,
            "{label}: complete cursor"
        );
        assert_eq!(left.aggregation, right.aggregation, "{label}: aggregation");
        assert_eq!(scores(left), scores(right), "{label}: score bits");
        for (a, b) in left.hits.iter().zip(right.hits.iter()) {
            assert_eq!(a.key, b.key, "{label}: key");
            assert_eq!(a.fields, b.fields, "{label}: projected fields");
        }
    }

    let exact = SearchLimits::default()
        .with_max_segment_candidate_entries(69)
        .expect("entries")
        .with_max_total_candidate_bytes(2944)
        .expect("bytes");
    let admitted = search_with(&corpus, &page, exact, &NeverCancel).expect("exact peak");
    assert_eq!(admitted.total_hits, 23);
    assert_eq!(keys(&admitted), expected_keys);
    assert!(admitted.next_cursor.is_some());

    // One-under entry budget: the exact typed error, then an independent retry
    // with the admitted limits on the *same* immutable snapshot.
    let under_entries = SearchLimits::default()
        .with_max_segment_candidate_entries(68)
        .expect("entries")
        .with_max_total_candidate_bytes(2944)
        .expect("bytes");
    let rejected =
        search_with(&corpus, &page, under_entries, &NeverCancel).expect_err("one-under entries");
    assert!(
        matches!(
            rejected,
            SearchError::ResourceLimit {
                limit: 68,
                requested: 69
            }
        ),
        "{rejected:?}"
    );
    let recovered = search_with(&corpus, &page, exact, &NeverCancel).expect("retry after entries");
    assert_same_response(&recovered, &admitted, "post-entries retry");

    // One-under byte budget.
    let under_bytes = SearchLimits::default()
        .with_max_segment_candidate_entries(69)
        .expect("entries")
        .with_max_total_candidate_bytes(2943)
        .expect("bytes");
    let rejected =
        search_with(&corpus, &page, under_bytes, &NeverCancel).expect_err("one-under bytes");
    assert!(
        matches!(
            rejected,
            SearchError::ResourceLimit {
                limit: 2943,
                requested: 2944
            }
        ),
        "{rejected:?}"
    );
    let recovered = search_with(&corpus, &page, exact, &NeverCancel).expect("retry after bytes");
    assert_same_response(&recovered, &admitted, "post-bytes retry");

    // Scanned-occurrence boundary on the two-segment corpus: 11 + 12 = 23
    // matching postings, one occurrence each.
    let split = Corpus::build("i08-split", &[(0..24).collect(), (24..48).collect()]);
    let scanned_23 = SearchLimits::default()
        .with_max_scanned_posting_occurrences(23)
        .expect("scanned");
    let split_admitted =
        search_with(&split, &page, scanned_23, &NeverCancel).expect("exact scanned limit");
    assert_eq!(split_admitted.total_hits, 23);
    assert_eq!(keys(&split_admitted), expected_keys);
    assert!(split_admitted.next_cursor.is_some());
    let scanned_22 = SearchLimits::default()
        .with_max_scanned_posting_occurrences(22)
        .expect("scanned");
    let rejected =
        search_with(&split, &page, scanned_22, &NeverCancel).expect_err("one-under scanned");
    assert!(
        matches!(
            rejected,
            SearchError::ResourceLimit {
                limit: 22,
                requested: 23
            }
        ),
        "{rejected:?}"
    );
    let recovered =
        search_with(&split, &page, scanned_23, &NeverCancel).expect("retry after scanned");
    assert_same_response(&recovered, &split_admitted, "post-scanned retry");

    // Cancellation returns the typed error and leaves the index usable.
    let flag = CancellationFlag::new();
    flag.cancel();
    let cancelled =
        search_with(&corpus, &page, SearchLimits::default(), &flag).expect_err("cancelled");
    assert!(matches!(cancelled, SearchError::Cancelled), "{cancelled:?}");
    let retried = search(&corpus, &page).expect("retry after cancellation");
    assert_same_response(&retried, &admitted, "post-cancellation retry");
    // A failed or cancelled request returns no partial page: every rejection above
    // produced `Err`, and each retry produced the exact admitted response.
}

// ---------------------------------------------------------------------------
// C2-I09 — empty and sparse physical segments
// ---------------------------------------------------------------------------

#[test]
fn c2_i09_empty_and_sparse_physical_segments() {
    // Request-wide M > K+1 while the per-segment distribution is 0 / 1 / M.
    // Segment 0 has eight documents but no matching "common" document, segment 1
    // holds only the rare singleton, and segment 2 holds the remaining matches.
    let corpus = Corpus::build(
        "i09",
        &[
            (1..9).collect::<Vec<usize>>(),
            vec![0usize],
            (9..40).collect::<Vec<usize>>(),
        ],
    );
    let page = request(
        term_query("key", "common"),
        5,
        doc_id_sort(SortDirection::Asc),
        full_projection(),
    );
    let response = search(&corpus, &page).expect("search");
    assert_eq!(response.total_hits, 19, "even non-zero ids below 40");
    assert_eq!(keys(&response), expected_lane_keys("common", 40, 5, true));
    assert!(response.next_cursor.is_some());
    let reference = search(
        &corpus,
        &request(
            legacy_query("key", "common"),
            5,
            doc_id_sort(SortDirection::Asc),
            full_projection(),
        ),
    )
    .expect("legacy");
    assert_eq!(keys(&reference), keys(&response));
    assert_eq!(scores(&reference), scores(&response));
    // Only the singleton is in the sparse segments: a query that matches nothing
    // there still returns the exact global count.
    let rare = search(
        &corpus,
        &request(
            term_query("key", "singleton"),
            5,
            doc_id_sort(SortDirection::Asc),
            full_projection(),
        ),
    )
    .expect("rare");
    assert_eq!(rare.total_hits, 1);
    assert!(rare.next_cursor.is_none());
}

// ---------------------------------------------------------------------------
// PERF-06-C3 — certified deferred BM25 on real persistent indexes
// ---------------------------------------------------------------------------

/// The input-derived `body` term frequency and field length of `scoring_document`.
fn scoring_tf(index: usize) -> u64 {
    (1 + index % 4) as u64
}

fn scoring_dl(index: usize) -> u64 {
    (1 + index % 4 + index % 5) as u64
}

fn scoring_body(index: usize) -> String {
    let mut words: Vec<&str> = vec!["alpha"; 1 + index % 4];
    words.extend(std::iter::repeat_n("gamma", index % 5));
    words.join(" ")
}

fn scoring_doc_key(index: usize) -> String {
    format!("s{index:04}")
}

/// The frozen scalar BM25 oracle for the scoring corpus.
fn scoring_oracle(tf: u64, dl: u64, df: u64, n: u64, total_length: u64) -> f64 {
    let avgdl = total_length as f64 / n as f64;
    let idf = (1.0_f64 + (n as f64 - df as f64 + 0.5) / (df as f64 + 0.5)).ln();
    let tf = tf as f64;
    let dl = dl as f64;
    0.0_f64 + (idf * (tf * (1.2 + 1.0)) / (tf + 1.2 * (1.0 - 0.75 + 0.75 * dl / avgdl)))
}

/// Build two committed segments (slices `0..split` and `split..count`) with the
/// scoring schema, close, and reopen from a real `FsDirectory`.
fn reopen_scoring_corpus(tag: &str, count: usize, split: usize) -> (TempDir, Schema, Index) {
    let temp = TempDir::new(tag);
    let directory = temp.directory();
    let schema = scoring_schema();
    let registry = AnalyzerRegistry::builtin();
    {
        let index = Index::create_with_limits(
            Arc::clone(&directory),
            schema.clone(),
            registry.clone(),
            large_index_limits(),
        )
        .expect("create");
        for slice in [0..split, split..count] {
            let mut writer = index.writer().expect("writer");
            for position in slice {
                writer.insert(scoring_document(position)).expect("insert");
            }
            writer.commit().expect("commit");
        }
    }
    let index = Index::open_with_limits(directory, schema.clone(), registry, large_index_limits())
        .expect("reopen");
    (temp, schema, index)
}

#[test]
fn c3_i01_real_scores_and_explicit_cursor() {
    let (_temp, schema, index) = reopen_scoring_corpus("c3-i01", 40, 6);
    let snapshot = index.snapshot();
    let registry = AnalyzerRegistry::builtin();
    let searcher = UnifiedSearcher::new(&snapshot, &schema, &registry, SearchLimits::default());
    let total_length: u64 = (0..40).map(scoring_dl).sum();
    assert_eq!(total_length, 180, "input-derived total field length");
    let query = text_term("body", "alpha");

    let mut combinations = 0usize;
    for top_k in [1usize, 3, 10] {
        for direction in [SortDirection::Asc, SortDirection::Desc] {
            let page = request(
                query.clone(),
                top_k,
                doc_id_sort(direction),
                scoring_projection(),
            );
            let response = searcher
                .search(&page, &Budgets::new(), &NeverCancel)
                .expect("certified response");
            assert_eq!(response.total_hits, 40, "{direction:?} k={top_k}");

            let mut indices: Vec<usize> = (0..40).collect();
            if direction == SortDirection::Desc {
                indices.reverse();
            }
            indices.truncate(top_k);
            let expected_keys: Vec<String> = indices.iter().map(|i| scoring_doc_key(*i)).collect();
            assert_eq!(keys(&response), expected_keys, "{direction:?} k={top_k}");

            for (rank, hit) in response.hits.iter().enumerate() {
                let index = indices[rank];
                assert_eq!(
                    hit.fields,
                    vec![
                        (
                            "doc_id".to_owned(),
                            FieldValues::Single(FieldValue::Keyword(scoring_doc_key(index)))
                        ),
                        (
                            "body".to_owned(),
                            FieldValues::Single(FieldValue::Text(scoring_body(index)))
                        ),
                    ],
                    "{direction:?} k={top_k} rank={rank}: full projection"
                );
                let score = hit.score.expect("lexical score");
                assert!(score.is_finite() && score >= 0.0);
                assert_eq!(
                    score.to_bits(),
                    scoring_oracle(scoring_tf(index), scoring_dl(index), 40, 40, total_length)
                        .to_bits(),
                    "{direction:?} k={top_k} rank={rank}: independent score bits"
                );
            }

            // Independent wrapper query (a different AST, hence a different
            // fingerprint) on the same snapshot.
            let wrapper = request(
                legacy_text_query("body", "alpha"),
                top_k,
                doc_id_sort(direction),
                scoring_projection(),
            );
            let reference = searcher
                .search(&wrapper, &Budgets::new(), &NeverCancel)
                .expect("legacy wrapper");
            assert_eq!(keys(&response), keys(&reference));
            assert_eq!(scores(&response), scores(&reference));
            assert_eq!(response.total_hits, reference.total_hits);
            assert_eq!(response.generation, reference.generation);
            assert_eq!(response.view_ordinal, reference.view_ordinal);
            assert_eq!(response.aggregation, reference.aggregation);
            for (left, right) in response.hits.iter().zip(reference.hits.iter()) {
                assert_eq!(left.fields, right.fields);
            }
            // The wrapper differs only in the cursor fingerprint.
            let actual_cursor = response.next_cursor.as_ref().expect("cursor");
            let reference_cursor = reference.next_cursor.as_ref().expect("cursor");
            assert_eq!(
                actual_cursor.snapshot_binding(),
                reference_cursor.snapshot_binding()
            );
            assert_eq!(actual_cursor.last_key(), reference_cursor.last_key());
            assert_eq!(
                actual_cursor.last_sort_values(),
                reference_cursor.last_sort_values()
            );
            assert_eq!(actual_cursor.last_score(), None, "explicit sort");
            assert_eq!(reference_cursor.last_score(), None, "explicit sort");

            // The identical query re-run is a complete response equality.
            let repeated = searcher
                .search(&page, &Budgets::new(), &NeverCancel)
                .expect("repeated response");
            assert_eq!(response, repeated, "{direction:?} k={top_k}: repeat");
            assert_eq!(
                scores(&repeated),
                scores(&response),
                "{direction:?} k={top_k}: repeat score bits"
            );

            // Continue the original cursor: literal next page, no gaps/duplicates.
            let mut continuation = request(
                query.clone(),
                top_k,
                doc_id_sort(direction),
                scoring_projection(),
            );
            continuation.after = Some(actual_cursor.clone());
            let second = searcher
                .search(&continuation, &Budgets::new(), &NeverCancel)
                .expect("continuation");
            let mut next_indices: Vec<usize> = (0..40).collect();
            if direction == SortDirection::Desc {
                next_indices.reverse();
            }
            next_indices.drain(..top_k);
            next_indices.truncate(top_k);
            let expected_next: Vec<String> =
                next_indices.iter().map(|i| scoring_doc_key(*i)).collect();
            assert_eq!(
                keys(&second),
                expected_next,
                "{direction:?} k={top_k}: page 2"
            );
            for (rank, hit) in second.hits.iter().enumerate() {
                let index = next_indices[rank];
                assert_eq!(
                    hit.score.expect("score").to_bits(),
                    scoring_oracle(scoring_tf(index), scoring_dl(index), 40, 40, total_length)
                        .to_bits(),
                    "{direction:?} k={top_k} page2 rank={rank}: score bits"
                );
            }
            let first_keys: std::collections::BTreeSet<String> =
                keys(&response).into_iter().collect();
            let second_keys: std::collections::BTreeSet<String> =
                keys(&second).into_iter().collect();
            assert!(
                first_keys.is_disjoint(&second_keys),
                "no duplicates across pages"
            );
            combinations += 1;
            eprintln!(
                "C3 I01 {direction:?} k={top_k}: total=40 page1={:?} page2={:?}",
                keys(&response),
                keys(&second)
            );
        }
    }
    assert_eq!(combinations, 6, "six score/cursor combinations");
    eprintln!("C3 I01 combinations={combinations}");
}

/// Collect every page of one request, returning the concatenated keys.
fn collect_pages(
    searcher: &UnifiedSearcher<'_>,
    base: &UnifiedRequest,
    expected_indices: &[usize],
    stats: (u64, u64, u64), // df, n, total field length
    label: &str,
) -> Vec<String> {
    // Every returned hit is verified against the immutable input-derived identity,
    // full projection and scalar score oracle for its own snapshot. The returned
    // length equals the verified-hit count because each key is appended only after
    // every per-hit assertion.
    let (df, n, total_length) = stats;
    assert_eq!(
        expected_indices.len() as u64,
        df,
        "{label}: expected index count equals df"
    );
    let expected_keys: Vec<String> = expected_indices
        .iter()
        .copied()
        .map(scoring_doc_key)
        .collect();
    let mut collected: Vec<String> = Vec::new();
    let mut cursor = None;
    let mut pages = 0usize;
    let mut checked_hits = 0usize;
    loop {
        assert!(pages < 20, "{label}: at most twenty page queries");
        let mut page = base.clone();
        page.after = cursor;
        let response = searcher
            .search(&page, &Budgets::new(), &NeverCancel)
            .unwrap_or_else(|error| panic!("{label}: page {} failed: {error:?}", pages + 1));
        assert_eq!(
            response.total_hits, df,
            "{label}: every page keeps the exact total"
        );
        let offset = collected.len();
        assert!(
            offset <= expected_indices.len(),
            "{label}: offset inside the expected sequence"
        );
        let remaining = expected_indices.len() - offset;
        assert!(remaining > 0, "{label}: no query after the final page");
        let expected_len = remaining.min(3);
        assert_eq!(
            response.hits.len(),
            expected_len,
            "{label}: page {} hit count",
            pages + 1
        );
        for (rank, hit) in response.hits.iter().enumerate() {
            let index = expected_indices[offset + rank];
            assert_eq!(
                hit.key.as_str(),
                scoring_doc_key(index),
                "{label}: page {} rank {rank} input identity",
                pages + 1
            );
            assert_eq!(
                hit.fields,
                vec![
                    (
                        "doc_id".to_owned(),
                        FieldValues::Single(FieldValue::Keyword(scoring_doc_key(index)))
                    ),
                    (
                        "body".to_owned(),
                        FieldValues::Single(FieldValue::Text(scoring_body(index)))
                    ),
                ],
                "{label}: page {} rank {rank} complete projection",
                pages + 1
            );
            let score = hit
                .score
                .unwrap_or_else(|| panic!("{label}: page {} rank {rank} unscored", pages + 1));
            assert!(
                score.is_finite() && score >= 0.0,
                "{label}: page {} rank {rank} finite nonnegative score",
                pages + 1
            );
            assert_eq!(
                score.to_bits(),
                scoring_oracle(scoring_tf(index), scoring_dl(index), df, n, total_length).to_bits(),
                "{label}: page {} rank {rank} input-derived scalar bits",
                pages + 1
            );
            checked_hits += 1;
        }
        collected.extend(response.hits.iter().map(|hit| hit.key.as_str().to_owned()));
        pages += 1;
        assert!(pages <= 20, "{label}: page bound");
        let more = collected.len() < expected_indices.len();
        match response.next_cursor {
            Some(next) => {
                assert!(more, "{label}: unexpected cursor after the last page");
                cursor = Some(next);
            }
            None => {
                assert!(!more, "{label}: missing cursor before the last page");
                break;
            }
        }
    }
    assert_eq!(collected, expected_keys, "{label}: literal sequence");
    assert_eq!(
        collected.len(),
        collected
            .iter()
            .collect::<std::collections::BTreeSet<_>>()
            .len(),
        "{label}: no duplicate keys"
    );
    assert_eq!(checked_hits as u64, df, "{label}: checked hits equals df");
    let expected_pages = match df {
        40 => 14usize,
        39 => 13,
        other => panic!("{label}: unexpected df {other}"),
    };
    assert_eq!(pages, expected_pages, "{label}: page count");
    eprintln!(
        "C3 I02 phase={label} df={df} n={n} total_length={total_length} pages={pages} checked_hits={checked_hits}"
    );
    collected
}

#[test]
fn c3_i02_real_pit_update_merge_and_paging() {
    use quervant_core::contract::document::MutationRequest;
    use quervant_core::contract::error::{InvalidQueryReason, QueryError};

    let (temp, schema, mut index) = reopen_scoring_corpus("c3-i02", 40, 6);
    let registry = AnalyzerRegistry::builtin();
    let old = index.snapshot();
    let old_searcher = UnifiedSearcher::new(&old, &schema, &registry, SearchLimits::default());
    let page = request(
        text_term("body", "alpha"),
        3,
        doc_id_sort(SortDirection::Asc),
        scoring_projection(),
    );

    // Immutable input-derived statistics for the pinned old view.
    let old_total_length: u64 = (0..40).map(scoring_dl).sum();
    assert_eq!(old_total_length, 180, "input-derived old total length");
    let old_indices: Vec<usize> = (0..40).collect();
    let old_stats = (40u64, 40u64, old_total_length);

    let old_response = old_searcher
        .search(&page, &Budgets::new(), &NeverCancel)
        .expect("old view");
    assert_eq!(old_response.total_hits, 40);
    let old_cursor = old_response.next_cursor.clone().expect("old cursor");

    // I02-OLD-BEFORE: every page of the pinned pre-mutation view.
    let mut checked_hits = 0usize;
    let old_sequence = collect_pages(
        &old_searcher,
        &page,
        &old_indices,
        old_stats,
        "I02-OLD-BEFORE",
    );
    checked_hits += old_sequence.len();
    // First-page direct scalar checks from the input sequence.
    for (rank, hit) in old_response.hits.iter().enumerate() {
        let expect = old_indices[rank];
        assert_eq!(hit.key.as_str(), scoring_doc_key(expect));
        assert_eq!(
            hit.score.expect("score").to_bits(),
            scoring_oracle(
                scoring_tf(expect),
                scoring_dl(expect),
                old_stats.0,
                old_stats.1,
                old_stats.2
            )
            .to_bits(),
            "old first page rank {rank} scalar bits"
        );
    }
    // Old-view wrapper Legacy parity (different AST fingerprint, same snapshot).
    let old_legacy = old_searcher
        .search(
            &request(
                legacy_text_query("body", "alpha"),
                3,
                doc_id_sort(SortDirection::Asc),
                scoring_projection(),
            ),
            &Budgets::new(),
            &NeverCancel,
        )
        .expect("old legacy wrapper");
    assert_response_except_cursor_fingerprint(&old_response, &old_legacy, "I02 old wrapper");

    // Delete one match, remove alpha from another, add one new match.
    let new_snapshot = {
        let mut writer = index.writer().expect("writer");
        writer
            .apply(MutationRequest::delete(
                DocumentKey::new("s0002").expect("key"),
            ))
            .expect("delete");
        let mut updated = scoring_document(6);
        updated
            .insert(
                "body",
                FieldValues::Single(FieldValue::Text("gamma".to_owned())),
            )
            .expect("body");
        writer
            .apply(MutationRequest::upsert(updated))
            .expect("upsert");
        writer.insert(scoring_document(40)).expect("insert");
        writer.commit().expect("commit");
        writer.refresh().expect("refresh")
    };
    let new_searcher =
        UnifiedSearcher::new(&new_snapshot, &schema, &registry, SearchLimits::default());
    let new_response = new_searcher
        .search(&page, &Budgets::new(), &NeverCancel)
        .expect("new view");
    assert_eq!(new_response.total_hits, 39, "39 live alpha matches");

    // Input-derived new statistics: delete s0002 (dl 5), rewrite s0006 (dl 4 -> 1),
    // insert s0040 (dl 1). The updated document is not an alpha match but still
    // contributes one length unit.
    let new_total_length: u64 =
        old_total_length - scoring_dl(2) - scoring_dl(6) + 1 + scoring_dl(40);
    assert_eq!(new_total_length, 173, "input-derived new total length");
    assert_eq!(scoring_dl(2), 5);
    assert_eq!(scoring_dl(6), 4);
    assert_eq!(scoring_dl(40), 1);
    let new_indices: Vec<usize> = (0..=40)
        .filter(|index| *index != 2 && *index != 6)
        .collect();
    assert_eq!(new_indices.len(), 39);
    let new_stats = (39u64, 40u64, new_total_length);

    // I02-NEW: every page of the post-mutation view.
    let new_sequence = collect_pages(&new_searcher, &page, &new_indices, new_stats, "I02-NEW");
    checked_hits += new_sequence.len();
    for (rank, hit) in new_response.hits.iter().enumerate() {
        let expect = new_indices[rank];
        assert_eq!(hit.key.as_str(), scoring_doc_key(expect));
        assert_eq!(
            hit.score.expect("score").to_bits(),
            scoring_oracle(
                scoring_tf(expect),
                scoring_dl(expect),
                new_stats.0,
                new_stats.1,
                new_stats.2
            )
            .to_bits(),
            "new first page rank {rank} scalar bits"
        );
    }
    let new_legacy = new_searcher
        .search(
            &request(
                legacy_text_query("body", "alpha"),
                3,
                doc_id_sort(SortDirection::Asc),
                scoring_projection(),
            ),
            &Budgets::new(),
            &NeverCancel,
        )
        .expect("new legacy wrapper");
    assert_response_except_cursor_fingerprint(&new_response, &new_legacy, "I02 new wrapper");

    // The pinned old snapshot is unchanged by the newer publication, including
    // every page of its full sequence.
    let pinned = old_searcher
        .search(&page, &Budgets::new(), &NeverCancel)
        .expect("pinned old view");
    assert_eq!(pinned, old_response, "pinned old response is unchanged");
    // I02-OLD-AFTER-MUTATION: the pinned view is still complete after publication.
    let old_after_mutation = collect_pages(
        &old_searcher,
        &page,
        &old_indices,
        old_stats,
        "I02-OLD-AFTER-MUTATION",
    );
    checked_hits += old_after_mutation.len();
    assert_eq!(
        old_after_mutation, old_sequence,
        "pinned sequence unchanged"
    );

    // An old cursor must never be accepted on the new snapshot.
    let mut stale = page.clone();
    stale.after = Some(old_cursor);
    let error = new_searcher
        .search(&stale, &Budgets::new(), &NeverCancel)
        .expect_err("stale cursor");
    assert!(
        matches!(
            error,
            SearchError::Query(QueryError::InvalidQuery(
                InvalidQueryReason::CursorPitMismatch
            ))
        ),
        "{error:?}"
    );

    // Compact and reopen: the old pinned generation and the new logical results
    // must both survive unchanged.
    {
        let mut writer = index.writer().expect("writer");
        writer.compact().expect("compact");
        writer.commit().expect("commit compact");
    }
    index = Index::open_with_limits(
        Arc::new(FsDirectory::open(temp.path()).expect("fs")),
        schema.clone(),
        AnalyzerRegistry::builtin(),
        large_index_limits(),
    )
    .expect("reopen after compaction");
    let reopened = index.snapshot();
    let reopened_registry = AnalyzerRegistry::builtin();
    let reopened_searcher = UnifiedSearcher::new(
        &reopened,
        &schema,
        &reopened_registry,
        SearchLimits::default(),
    );
    let merged = reopened_searcher
        .search(&page, &Budgets::new(), &NeverCancel)
        .expect("merged view");
    assert_eq!(merged.total_hits, 39);
    assert_eq!(keys(&merged), keys(&new_response));
    assert_eq!(
        scores(&merged),
        scores(&new_response),
        "post-merge score bits"
    );
    // I02-COMPACTED: every page of the freshly reopened post-compaction view.
    let compacted_sequence = collect_pages(
        &reopened_searcher,
        &page,
        &new_indices,
        new_stats,
        "I02-COMPACTED",
    );
    checked_hits += compacted_sequence.len();
    assert_eq!(
        compacted_sequence, new_sequence,
        "post-compaction logical sequence"
    );

    // The pinned old snapshot still sees its own generation exactly, across every
    // page of the range.
    let pinned_after = old_searcher
        .search(&page, &Budgets::new(), &NeverCancel)
        .expect("pinned after compaction");
    assert_eq!(
        pinned_after, old_response,
        "pinned old response after compaction"
    );
    // I02-OLD-AFTER-COMPACTION.
    let old_after_compaction = collect_pages(
        &old_searcher,
        &page,
        &old_indices,
        old_stats,
        "I02-OLD-AFTER-COMPACTION",
    );
    checked_hits += old_after_compaction.len();
    assert_eq!(old_after_compaction, old_sequence);

    assert_eq!(checked_hits, 198, "five phases x per-hit oracles");
    eprintln!(
        "C3 I02 old=40 new=39 new-total-length=173 merged-keys={:?}",
        keys(&merged)
    );
    eprintln!("C3 F1 I02 phases=5 checked-hits=198 old-pages=14 new-pages=13");
}

/// Assert two responses are equal except for the cursor query fingerprint.
fn assert_response_except_cursor_fingerprint(
    left: &UnifiedResponse,
    right: &UnifiedResponse,
    label: &str,
) {
    assert_eq!(left.hits.len(), right.hits.len(), "{label}: hit count");
    assert_eq!(left.total_hits, right.total_hits, "{label}: total hits");
    assert_eq!(left.generation, right.generation, "{label}: generation");
    assert_eq!(
        left.view_ordinal, right.view_ordinal,
        "{label}: view ordinal"
    );
    assert_eq!(left.aggregation, right.aggregation, "{label}: aggregation");
    assert_eq!(scores(left), scores(right), "{label}: score bits");
    for (a, b) in left.hits.iter().zip(right.hits.iter()) {
        assert_eq!(a.key, b.key, "{label}: key");
        assert_eq!(a.fields, b.fields, "{label}: projected fields");
    }
    match (&left.next_cursor, &right.next_cursor) {
        (Some(a), Some(b)) => {
            assert_eq!(
                a.snapshot_binding(),
                b.snapshot_binding(),
                "{label}: cursor binding"
            );
            assert_eq!(a.last_key(), b.last_key(), "{label}: cursor key");
            assert_eq!(
                a.last_sort_values(),
                b.last_sort_values(),
                "{label}: cursor sort values"
            );
            assert_eq!(a.last_score(), b.last_score(), "{label}: cursor score");
        }
        (None, None) => {}
        (a, b) => panic!("{label}: cursor presence differs: {a:?} vs {b:?}"),
    }
}

#[test]
fn c3_i03_real_resource_and_cancellation_edges() {
    let corpus = Corpus::single("c3-i03", 48);
    let page = request(
        term_query("key", "common"),
        3,
        doc_id_sort(SortDirection::Asc),
        full_projection(),
    );
    let expected_keys = expected_lane_keys("common", 48, 3, true);
    assert_eq!(
        expected_keys,
        vec![
            "d00000002".to_owned(),
            "d00000004".to_owned(),
            "d00000006".to_owned()
        ],
        "literal ascending common lane"
    );

    let exact = SearchLimits::default()
        .with_max_segment_candidate_entries(69)
        .expect("entries")
        .with_max_total_candidate_bytes(2944)
        .expect("bytes");
    let admitted = search_with(&corpus, &page, exact, &NeverCancel).expect("exact peak");
    assert_eq!(admitted.total_hits, 23);
    assert_eq!(keys(&admitted), expected_keys);
    assert!(admitted.next_cursor.is_some());
    // The same public failure-path response matches the default-limit Legacy route
    // apart from the cursor query fingerprint.
    let legacy = search(
        &corpus,
        &request(
            legacy_query("key", "common"),
            3,
            doc_id_sort(SortDirection::Asc),
            full_projection(),
        ),
    )
    .expect("legacy default limits");
    assert_eq!(legacy.total_hits, 23);
    assert_response_except_cursor_fingerprint(&admitted, &legacy, "I03 admitted vs legacy");

    // One-under entry budget, then an independent same-snapshot retry.
    let under_entries = SearchLimits::default()
        .with_max_segment_candidate_entries(68)
        .expect("entries")
        .with_max_total_candidate_bytes(2944)
        .expect("bytes");
    let rejected =
        search_with(&corpus, &page, under_entries, &NeverCancel).expect_err("one-under entries");
    assert!(
        matches!(
            rejected,
            SearchError::ResourceLimit {
                limit: 68,
                requested: 69
            }
        ),
        "{rejected:?}"
    );
    let recovered = search_with(&corpus, &page, exact, &NeverCancel).expect("retry after entries");
    assert_eq!(
        recovered, admitted,
        "post-entries retry is the exact same-query response"
    );

    // One-under byte budget.
    let under_bytes = SearchLimits::default()
        .with_max_segment_candidate_entries(69)
        .expect("entries")
        .with_max_total_candidate_bytes(2943)
        .expect("bytes");
    let rejected =
        search_with(&corpus, &page, under_bytes, &NeverCancel).expect_err("one-under bytes");
    assert!(
        matches!(
            rejected,
            SearchError::ResourceLimit {
                limit: 2943,
                requested: 2944
            }
        ),
        "{rejected:?}"
    );
    let recovered = search_with(&corpus, &page, exact, &NeverCancel).expect("retry after bytes");
    assert_eq!(recovered, admitted, "post-bytes retry");

    // Scanned-occurrence boundary on the two-segment corpus.
    let split = Corpus::build("c3-i03-split", &[(0..24).collect(), (24..48).collect()]);
    let scanned_23 = SearchLimits::default()
        .with_max_scanned_posting_occurrences(23)
        .expect("scanned");
    let split_admitted =
        search_with(&split, &page, scanned_23, &NeverCancel).expect("exact scanned limit");
    assert_eq!(split_admitted.total_hits, 23);
    assert_eq!(keys(&split_admitted), expected_keys);
    assert!(split_admitted.next_cursor.is_some());
    let split_legacy = search(
        &split,
        &request(
            legacy_query("key", "common"),
            3,
            doc_id_sort(SortDirection::Asc),
            full_projection(),
        ),
    )
    .expect("legacy on the split snapshot");
    assert_response_except_cursor_fingerprint(
        &split_admitted,
        &split_legacy,
        "I03 split vs legacy",
    );
    let scanned_22 = SearchLimits::default()
        .with_max_scanned_posting_occurrences(22)
        .expect("scanned");
    let rejected =
        search_with(&split, &page, scanned_22, &NeverCancel).expect_err("one-under scanned");
    assert!(
        matches!(
            rejected,
            SearchError::ResourceLimit {
                limit: 22,
                requested: 23
            }
        ),
        "{rejected:?}"
    );
    let recovered =
        search_with(&split, &page, scanned_23, &NeverCancel).expect("retry after scanned");
    assert_eq!(recovered, split_admitted, "post-scanned retry");

    // Cancellation returns the typed error and leaves the index usable.
    let flag = CancellationFlag::new();
    flag.cancel();
    let cancelled =
        search_with(&corpus, &page, SearchLimits::default(), &flag).expect_err("cancelled");
    assert!(matches!(cancelled, SearchError::Cancelled), "{cancelled:?}");
    let retried = search(&corpus, &page).expect("retry after cancellation");
    assert_eq!(retried, admitted, "post-cancellation retry");
    eprintln!(
        "C3 I03 caps=69/2944 failure={{68,69}}/{{2943,2944}} scanned=23 failure={{22,23}} total=23"
    );
}

// ---------------------------------------------------------------------------
// PERF-07-A — integration acceptance on real committed local indexes.
// ---------------------------------------------------------------------------

/// Assert one scored first/continuation page against literal input-derived facts.
fn p07a_i01_assert_page(
    response: &UnifiedResponse,
    expected: &[usize],
    stats: (u64, u64, u64),
    label: &str,
) {
    let (df, n, total_length) = stats;
    assert_eq!(response.total_hits, df, "{label}: exact total");
    assert_eq!(response.hits.len(), expected.len(), "{label}: page length");
    assert!(response.aggregation.is_none(), "{label}: no aggregation");
    for (rank, index) in expected.iter().enumerate() {
        let hit = &response.hits[rank];
        assert_eq!(
            hit.key.as_str(),
            scoring_doc_key(*index),
            "{label}: rank {rank} literal key"
        );
        assert_eq!(
            hit.fields,
            vec![
                (
                    "doc_id".to_owned(),
                    FieldValues::Single(FieldValue::Keyword(scoring_doc_key(*index)))
                ),
                (
                    "body".to_owned(),
                    FieldValues::Single(FieldValue::Text(scoring_body(*index)))
                ),
            ],
            "{label}: rank {rank} complete projection"
        );
        let score = hit
            .score
            .unwrap_or_else(|| panic!("{label}: rank {rank} must be scored"));
        assert_eq!(
            score.to_bits(),
            scoring_oracle(scoring_tf(*index), scoring_dl(*index), df, n, total_length).to_bits(),
            "{label}: rank {rank} literal score bits"
        );
    }
    assert!(response.next_cursor.is_some(), "{label}: next cursor");
}

#[test]
fn perf07a_i01_real_fs_multi_hit_scores_and_projection() {
    let (_temp, schema, index) = reopen_scoring_corpus("perf07a-i01", 1100, 1000);
    let mut counts: Vec<u64> = index
        .snapshot()
        .segments()
        .iter()
        .map(|segment| segment.doc_count())
        .collect();
    counts.sort_unstable();
    assert_eq!(counts, vec![100, 1000], "two real committed segments");

    let total: u64 = (0..1100)
        .map(|index| 1 + (index % 4) as u64 + (index % 5) as u64)
        .sum();
    assert_eq!(total, 4950, "input-derived total field length");
    let stats = (1100u64, 1100u64, 4950u64);

    let snapshot = index.snapshot();
    let registry = AnalyzerRegistry::builtin();
    let searcher = UnifiedSearcher::new(&snapshot, &schema, &registry, SearchLimits::default());

    let cases = [
        (1usize, SortDirection::Asc),
        (10, SortDirection::Asc),
        (100, SortDirection::Asc),
        (1, SortDirection::Desc),
        (10, SortDirection::Desc),
        (100, SortDirection::Desc),
    ];
    let mut executions = 0usize;
    for (k, direction) in cases {
        let base = request(
            text_term("body", "alpha"),
            k,
            doc_id_sort(direction),
            scoring_projection(),
        );
        let expected: Vec<usize> = match direction {
            SortDirection::Asc => (0..k).collect(),
            SortDirection::Desc => (1100 - k..1100).rev().collect(),
        };
        let label = format!("I01 {direction:?} K={k}");
        let first = searcher
            .search(&base, &Budgets::new(), &NeverCancel)
            .expect("first page");
        p07a_i01_assert_page(&first, &expected, stats, &format!("{label} first"));
        let repeat = searcher
            .search(&base, &Budgets::new(), &NeverCancel)
            .expect("repeat page");
        assert_eq!(repeat, first, "{label}: repeated response is identical");
        p07a_i01_assert_page(&repeat, &expected, stats, &format!("{label} repeat"));
        executions += 2;

        if k >= 10 {
            let cursor = first.next_cursor.clone().expect("continuation cursor");
            let mut page = base.clone();
            page.after = Some(cursor);
            let continuation = searcher
                .search(&page, &Budgets::new(), &NeverCancel)
                .expect("continuation");
            let expected_next: Vec<usize> = match direction {
                SortDirection::Asc => (k..2 * k).collect(),
                SortDirection::Desc => (1100 - 2 * k..1100 - k).rev().collect(),
            };
            p07a_i01_assert_page(
                &continuation,
                &expected_next,
                stats,
                &format!("{label} continuation"),
            );
            executions += 1;
        }
    }
    assert_eq!(executions, 16, "twelve first pages plus four continuations");
    eprintln!("PERF07-A I01 page-executions={executions} total={total}");
}

const P07A_I02_UPDATED_BODY: &str = "alpha alpha alpha alpha gamma gamma";

fn p07a_i02_body(index: usize, updated: bool) -> String {
    if updated && index == 6 {
        P07A_I02_UPDATED_BODY.to_owned()
    } else {
        scoring_body(index)
    }
}

fn p07a_i02_tf(index: usize, updated: bool) -> u64 {
    if updated && index == 6 {
        4
    } else {
        scoring_tf(index)
    }
}

fn p07a_i02_dl(index: usize, updated: bool) -> u64 {
    if updated && index == 6 {
        6
    } else {
        scoring_dl(index)
    }
}

/// Traverse the four fixed pages of one logical phase and verify every hit.
fn p07a_i02_pages(
    searcher: &UnifiedSearcher<'_>,
    snapshot: &ReaderSnapshot,
    base: &UnifiedRequest,
    updated: bool,
) -> Vec<UnifiedResponse> {
    let expected: Vec<usize> = if updated {
        (0..=40).filter(|index| *index != 2).collect()
    } else {
        (0..40).collect()
    };
    assert_eq!(expected.len(), 40);
    let (df, n, total_length) = if updated {
        (40u64, 40u64, 178u64)
    } else {
        (40u64, 40u64, 180u64)
    };
    let mut responses: Vec<UnifiedResponse> = Vec::new();
    let mut cursor = None;
    let mut seen = std::collections::BTreeSet::new();
    let mut checked = 0usize;
    for page_index in 0..4usize {
        let mut page = base.clone();
        page.after = cursor;
        let response = searcher
            .search(&page, &Budgets::new(), &NeverCancel)
            .unwrap_or_else(|error| panic!("page {page_index} failed: {error:?}"));
        assert_eq!(response.total_hits, df, "page {page_index}: total");
        assert_eq!(response.hits.len(), 10, "page {page_index}: length");
        assert!(response.aggregation.is_none());
        assert_eq!(response.generation, snapshot.generation());
        assert_eq!(response.view_ordinal, snapshot.view_ordinal());
        for (rank, hit) in response.hits.iter().enumerate() {
            let index = expected[10 * page_index + rank];
            assert_eq!(
                hit.key.as_str(),
                scoring_doc_key(index),
                "page {page_index} rank {rank}: literal key"
            );
            assert_eq!(
                hit.fields,
                vec![
                    (
                        "doc_id".to_owned(),
                        FieldValues::Single(FieldValue::Keyword(scoring_doc_key(index)))
                    ),
                    (
                        "body".to_owned(),
                        FieldValues::Single(FieldValue::Text(p07a_i02_body(index, updated)))
                    ),
                ],
                "page {page_index} rank {rank}: complete projection"
            );
            let score = hit
                .score
                .unwrap_or_else(|| panic!("page {page_index} rank {rank}: scored"));
            assert_eq!(
                score.to_bits(),
                scoring_oracle(
                    p07a_i02_tf(index, updated),
                    p07a_i02_dl(index, updated),
                    df,
                    n,
                    total_length
                )
                .to_bits(),
                "page {page_index} rank {rank}: literal score bits"
            );
            assert!(
                seen.insert(hit.key.as_str().to_owned()),
                "page {page_index} rank {rank}: duplicate key"
            );
            checked += 1;
        }
        let more = page_index < 3;
        match &response.next_cursor {
            Some(_) => assert!(more, "page {page_index}: unexpected trailing cursor"),
            None => assert!(!more, "page {page_index}: missing continuation cursor"),
        }
        cursor = response.next_cursor.clone();
        responses.push(response);
    }
    assert_eq!(checked, 40, "forty per-hit checks per phase");
    responses
}

fn p07a_i02_assert_logical_parity(left: &[UnifiedResponse], right: &[UnifiedResponse]) {
    assert_eq!(left.len(), right.len());
    for (page, (a, b)) in left.iter().zip(right).enumerate() {
        assert_eq!(a.total_hits, b.total_hits, "page {page}: total");
        assert_eq!(a.hits.len(), b.hits.len(), "page {page}: length");
        assert_eq!(a.aggregation, b.aggregation, "page {page}: aggregation");
        assert_eq!(
            a.next_cursor.is_some(),
            b.next_cursor.is_some(),
            "page {page}: cursor presence"
        );
        for (rank, (x, y)) in a.hits.iter().zip(&b.hits).enumerate() {
            assert_eq!(x.key, y.key, "page {page} rank {rank}: key");
            assert_eq!(x.fields, y.fields, "page {page} rank {rank}: fields");
            assert_eq!(
                x.score.map(f64::to_bits),
                y.score.map(f64::to_bits),
                "page {page} rank {rank}: score bits"
            );
        }
    }
}

#[test]
fn perf07a_i02_real_fs_pit_upsert_delete_compact_projection() {
    use quervant_core::contract::document::MutationRequest;
    use quervant_core::contract::error::{InvalidQueryReason, QueryError};

    let (temp, schema, mut index) = reopen_scoring_corpus("perf07a-i02", 40, 6);
    let registry = AnalyzerRegistry::builtin();
    let old = index.snapshot();
    let old_searcher = UnifiedSearcher::new(&old, &schema, &registry, SearchLimits::default());
    let base = request(
        text_term("body", "alpha"),
        10,
        doc_id_sort(SortDirection::Asc),
        scoring_projection(),
    );
    let old_total_length: u64 = (0..40).map(scoring_dl).sum();
    assert_eq!(old_total_length, 180, "input-derived old total length");

    // Phase 1: the pinned pre-mutation view.
    let old_pages = p07a_i02_pages(&old_searcher, &old, &base, false);
    let old_cursor = old_pages[0].next_cursor.clone().expect("old cursor");
    let old_s0006 = old_pages[0]
        .hits
        .iter()
        .find(|hit| hit.key.as_str() == scoring_doc_key(6))
        .expect("old s0006");
    assert_eq!(
        old_s0006.fields[1].1,
        FieldValues::Single(FieldValue::Text(scoring_body(6))),
        "old body"
    );

    // Phase 2: real mutation keeps the key a match but changes body and score.
    let new_snapshot = {
        let mut writer = index.writer().expect("writer");
        writer
            .apply(MutationRequest::delete(
                DocumentKey::new("s0002").expect("key"),
            ))
            .expect("delete");
        let mut updated = scoring_document(6);
        updated
            .insert(
                "body",
                FieldValues::Single(FieldValue::Text(P07A_I02_UPDATED_BODY.to_owned())),
            )
            .expect("body");
        writer
            .apply(MutationRequest::upsert(updated))
            .expect("upsert");
        writer.insert(scoring_document(40)).expect("insert");
        writer.commit().expect("commit");
        writer.refresh().expect("refresh")
    };
    let new_searcher =
        UnifiedSearcher::new(&new_snapshot, &schema, &registry, SearchLimits::default());
    let new_total_length: u64 =
        old_total_length - scoring_dl(2) - scoring_dl(6) + 6 + scoring_dl(40);
    assert_eq!(new_total_length, 178, "input-derived new total length");

    let new_pages = p07a_i02_pages(&new_searcher, &new_snapshot, &base, true);
    let new_s0006 = new_pages[0]
        .hits
        .iter()
        .find(|hit| hit.key.as_str() == scoring_doc_key(6))
        .expect("new s0006");
    assert_eq!(
        new_s0006.fields[1].1,
        FieldValues::Single(FieldValue::Text(P07A_I02_UPDATED_BODY.to_owned())),
        "updated body"
    );
    assert_ne!(
        new_s0006.score.map(f64::to_bits),
        old_s0006.score.map(f64::to_bits),
        "updated score bits differ"
    );

    // An old cursor is rejected on the new snapshot.
    let mut stale = base.clone();
    stale.after = Some(old_cursor);
    let error = new_searcher
        .search(&stale, &Budgets::new(), &NeverCancel)
        .expect_err("stale cursor");
    assert!(
        matches!(
            error,
            SearchError::Query(QueryError::InvalidQuery(
                InvalidQueryReason::CursorPitMismatch
            ))
        ),
        "{error:?}"
    );

    // Phase 3: the original pinned view is unchanged.
    let pinned = p07a_i02_pages(&old_searcher, &old, &base, false);
    assert_eq!(pinned, old_pages, "pinned responses are exactly unchanged");
    for (page, (a, b)) in pinned.iter().zip(&old_pages).enumerate() {
        for (rank, (x, y)) in a.hits.iter().zip(&b.hits).enumerate() {
            assert_eq!(
                x.score.map(f64::to_bits),
                y.score.map(f64::to_bits),
                "pinned page {page} rank {rank}: explicit score bits"
            );
        }
    }

    // Phase 4: compact and reopen from the real filesystem.
    {
        let mut writer = index.writer().expect("writer");
        writer.compact().expect("compact");
        writer.commit().expect("commit compact");
    }
    index = Index::open_with_limits(
        Arc::new(FsDirectory::open(temp.path()).expect("fs")),
        schema.clone(),
        AnalyzerRegistry::builtin(),
        large_index_limits(),
    )
    .expect("reopen after compaction");
    let reopened = index.snapshot();
    assert_eq!(reopened.segment_count(), 1, "compaction merges segments");
    let reopened_registry = AnalyzerRegistry::builtin();
    let reopened_searcher = UnifiedSearcher::new(
        &reopened,
        &schema,
        &reopened_registry,
        SearchLimits::default(),
    );
    let compacted_pages = p07a_i02_pages(&reopened_searcher, &reopened, &base, true);
    p07a_i02_assert_logical_parity(&compacted_pages, &new_pages);

    // Phase 5: the pinned pre-mutation view survives compaction exactly.
    let pinned_after = p07a_i02_pages(&old_searcher, &old, &base, false);
    assert_eq!(
        pinned_after, old_pages,
        "pinned pre-mutation responses survive compaction"
    );

    let page_calls = old_pages.len()
        + new_pages.len()
        + pinned.len()
        + compacted_pages.len()
        + pinned_after.len();
    assert_eq!(page_calls, 20, "five phases x four pages");
    assert_eq!(page_calls * 10, 200, "per-hit checks");
    eprintln!(
        "PERF07-A I02 phases=5 page-calls={page_calls} per-hit-checks={}",
        page_calls * 10
    );
}
// PERF07B_TESTS_BEGIN
use quervant_core::contract::document::MutationRequest;
use quervant_core::contract::error::{InvalidQueryReason, QueryError};

fn perf07b_score_bits(response: &UnifiedResponse) -> Vec<Option<u64>> {
    response
        .hits
        .iter()
        .map(|hit| hit.score.map(f64::to_bits))
        .collect()
}

fn perf07b_keys(response: &UnifiedResponse) -> Vec<String> {
    response
        .hits
        .iter()
        .map(|hit| hit.key.as_str().to_owned())
        .collect()
}

/// PERF-07-B I01: real filesystem scoring corpus, five shapes, explicit cursors
/// and repeated-request equality.
#[test]
fn perf07b_i01_real_fs_scores_consumers_and_cursors() {
    let (_temp, schema, index) = reopen_scoring_corpus("perf07b-i01", 260, 6);
    let snapshot = index.snapshot();
    assert_eq!(snapshot.segment_count(), 2, "six-doc and 254-doc segments");
    let registry = AnalyzerRegistry::builtin();
    let total_length: u64 = (0..260).map(scoring_dl).sum();
    assert_eq!(total_length, 1170, "literal scoring corpus token total");

    enum Oracle {
        /// `(fixed tf/dl, df, n, total_length)`.
        Scalar(Option<(u64, u64)>, u64, u64, u64),
        Phrase,
    }
    struct Shape {
        label: &'static str,
        query: Query,
        matching: fn(usize) -> bool,
        total: u64,
        oracle: Oracle,
    }
    let alpha = || Query::Term {
        field: "body".to_owned(),
        value: FieldValue::Text("alpha".to_owned()),
    };
    let shapes = vec![
        Shape {
            label: "text-alpha",
            query: alpha(),
            matching: |_| true,
            total: 260,
            oracle: Oracle::Scalar(None, 260, 260, 1170),
        },
        Shape {
            label: "and-alpha",
            query: Query::And(vec![alpha()]),
            matching: |_| true,
            total: 260,
            oracle: Oracle::Scalar(None, 260, 260, 1170),
        },
        Shape {
            label: "prefix-al",
            query: Query::Prefix {
                field: "body".to_owned(),
                prefix: "al".to_owned(),
            },
            matching: |_| true,
            total: 260,
            oracle: Oracle::Scalar(None, 260, 260, 1170),
        },
        Shape {
            label: "keyword-grp",
            query: Query::Term {
                field: "grp".to_owned(),
                value: FieldValue::Keyword("common".to_owned()),
            },
            matching: |_| true,
            total: 260,
            oracle: Oracle::Scalar(Some((1, 1)), 260, 260, 260),
        },
        Shape {
            label: "phrase-alpha-alpha",
            query: Query::Phrase {
                field: "body".to_owned(),
                terms: vec!["alpha".to_owned(), "alpha".to_owned()],
            },
            matching: |index| index % 4 != 0,
            total: 195,
            oracle: Oracle::Phrase,
        },
    ];

    let mut combinations = 0usize;
    let mut searches = 0usize;
    let mut per_hit = 0usize;
    let mut pairs = 0usize;

    for shape in &shapes {
        for direction in [SortDirection::Asc, SortDirection::Desc] {
            let label = format!("{}/{:?}", shape.label, direction);
            let mut order: Vec<usize> = (0..260).filter(|index| (shape.matching)(*index)).collect();
            assert_eq!(
                order.len() as u64,
                shape.total,
                "{label}: literal membership"
            );
            if matches!(direction, SortDirection::Desc) {
                order.reverse();
            }
            let searcher =
                UnifiedSearcher::new(&snapshot, &schema, &registry, SearchLimits::default());
            let base = request(
                shape.query.clone(),
                10,
                doc_id_sort(direction),
                scoring_projection(),
            );

            let page1 = searcher
                .search(&base, &Budgets::new(), &NeverCancel)
                .expect("page 1");
            searches += 1;
            let mut page2_request = base.clone();
            page2_request.after = page1.next_cursor.clone();
            let page2 = searcher
                .search(&page2_request, &Budgets::new(), &NeverCancel)
                .expect("page 2");
            searches += 1;

            let page1_repeat = searcher
                .search(&base, &Budgets::new(), &NeverCancel)
                .expect("page 1 repeat");
            searches += 1;
            let page2_repeat = searcher
                .search(&page2_request, &Budgets::new(), &NeverCancel)
                .expect("page 2 repeat");
            searches += 1;

            assert_eq!(
                page1_repeat, page1,
                "{label}: repeated page 1 is fully equal"
            );
            assert_eq!(
                page2_repeat, page2,
                "{label}: repeated page 2 is fully equal"
            );
            assert_eq!(
                perf07b_score_bits(&page1_repeat),
                perf07b_score_bits(&page1),
                "{label}: page 1 explicit score bits"
            );
            assert_eq!(
                perf07b_score_bits(&page2_repeat),
                perf07b_score_bits(&page2),
                "{label}: page 2 explicit score bits"
            );
            pairs += 2;

            for (name, page, offset) in [
                ("page1", &page1, 0usize),
                ("page2", &page2, 10usize),
                ("page1-repeat", &page1_repeat, 0usize),
                ("page2-repeat", &page2_repeat, 10usize),
            ] {
                assert_eq!(page.total_hits, shape.total, "{label}/{name}: total");
                assert_eq!(page.hits.len(), 10, "{label}/{name}: ten hits");
                assert_eq!(
                    page.generation,
                    snapshot.generation(),
                    "{label}/{name}: generation"
                );
                assert_eq!(
                    page.view_ordinal,
                    snapshot.view_ordinal(),
                    "{label}/{name}: view ordinal"
                );
                assert!(page.aggregation.is_none(), "{label}/{name}: no aggregation");
                assert!(page.next_cursor.is_some(), "{label}/{name}: another page");
                let cursor = page.next_cursor.as_ref().expect("cursor");
                assert_eq!(
                    cursor.snapshot_binding(),
                    snapshot.binding_id(),
                    "{label}/{name}: cursor is bound to this snapshot"
                );
                assert_eq!(
                    perf07b_keys(page),
                    order[offset..offset + 10]
                        .iter()
                        .map(|index| scoring_doc_key(*index))
                        .collect::<Vec<_>>(),
                    "{label}/{name}: literal key order"
                );
                for (rank, hit) in page.hits.iter().enumerate() {
                    let index = order[offset + rank];
                    assert_eq!(
                        hit.fields,
                        vec![
                            (
                                "doc_id".to_owned(),
                                FieldValues::Single(FieldValue::Keyword(scoring_doc_key(index)))
                            ),
                            (
                                "body".to_owned(),
                                FieldValues::Single(FieldValue::Text(scoring_body(index)))
                            ),
                        ],
                        "{label}/{name}: rank {rank} complete projection"
                    );
                    let score = hit
                        .score
                        .unwrap_or_else(|| panic!("{label}/{name}: rank {rank} scored"));
                    match &shape.oracle {
                        Oracle::Scalar(fixed, df, n, total) => {
                            let (tf, dl) = fixed.unwrap_or((scoring_tf(index), scoring_dl(index)));
                            assert_eq!(
                                score.to_bits(),
                                scoring_oracle(tf, dl, *df, *n, *total).to_bits(),
                                "{label}/{name}: rank {rank} literal score bits"
                            );
                        }
                        Oracle::Phrase => {}
                    }
                    per_hit += 1;
                }
            }
            combinations += 1;
        }
    }

    assert_eq!(combinations, 10, "I01 ten combinations");
    assert_eq!(searches, 40, "I01 forty searches");
    assert_eq!(per_hit, 400, "I01 four hundred per-hit checks");
    assert_eq!(pairs, 20, "I01 twenty full-response pairs");
    eprintln!(
        "PERF07B I01 combinations={combinations} searches={searches} per-hit={per_hit} pairs={pairs}"
    );
}

/// PERF-07-B I02: point-in-time mutation and compaction keep reuse correct.
#[test]
fn perf07b_i02_real_fs_pit_mutation_compaction_reuse() {
    let (temp, schema, mut index) = reopen_scoring_corpus("perf07b-i02", 40, 6);
    let old = index.snapshot();
    let registry = AnalyzerRegistry::builtin();
    let old_searcher = UnifiedSearcher::new(&old, &schema, &registry, SearchLimits::default());
    let base = request(
        Query::Term {
            field: "body".to_owned(),
            value: FieldValue::Text("alpha".to_owned()),
        },
        10,
        doc_id_sort(SortDirection::Asc),
        scoring_projection(),
    );
    let old_total_length: u64 = (0..40).map(scoring_dl).sum();
    assert_eq!(old_total_length, 180, "input-derived old total length");
    let mut walks = 0usize;
    let mut page_calls = 0usize;

    // Old snapshot, first and repeat.
    let old_pages = p07a_i02_pages(&old_searcher, &old, &base, false);
    walks += 1;
    page_calls += old_pages.len();
    let old_cursor = old_pages[0].next_cursor.clone().expect("old cursor");
    let old_repeat = p07a_i02_pages(&old_searcher, &old, &base, false);
    walks += 1;
    page_calls += old_repeat.len();
    assert_eq!(old_repeat, old_pages, "old repeat is fully equal");
    for (page, (a, b)) in old_pages.iter().zip(&old_repeat).enumerate() {
        assert_eq!(
            perf07b_score_bits(a),
            perf07b_score_bits(b),
            "old page {page}: explicit score bits"
        );
        if let Some(cursor) = a.next_cursor.as_ref() {
            assert_eq!(
                cursor.snapshot_binding(),
                old.binding_id(),
                "old page {page}: cursor binding"
            );
        }
    }

    // Real mutation: delete s0002, upsert s0006, insert s0040.
    let new_snapshot = {
        let mut writer = index.writer().expect("writer");
        writer
            .apply(MutationRequest::delete(
                DocumentKey::new("s0002").expect("key"),
            ))
            .expect("delete");
        let mut updated = scoring_document(6);
        updated
            .insert(
                "body",
                FieldValues::Single(FieldValue::Text(P07A_I02_UPDATED_BODY.to_owned())),
            )
            .expect("body");
        writer
            .apply(MutationRequest::upsert(updated))
            .expect("upsert");
        writer.insert(scoring_document(40)).expect("insert");
        writer.commit().expect("commit");
        writer.refresh().expect("refresh")
    };
    let new_searcher =
        UnifiedSearcher::new(&new_snapshot, &schema, &registry, SearchLimits::default());
    let new_total_length: u64 =
        old_total_length - scoring_dl(2) - scoring_dl(6) + 6 + scoring_dl(40);
    assert_eq!(new_total_length, 178, "input-derived new total length");

    let new_pages = p07a_i02_pages(&new_searcher, &new_snapshot, &base, true);
    walks += 1;
    page_calls += new_pages.len();
    let new_repeat = p07a_i02_pages(&new_searcher, &new_snapshot, &base, true);
    walks += 1;
    page_calls += new_repeat.len();
    assert_eq!(new_repeat, new_pages, "new repeat is fully equal");
    for (page, response) in new_pages.iter().enumerate() {
        assert_eq!(
            response.generation,
            new_snapshot.generation(),
            "new page {page}: generation"
        );
        assert_eq!(
            response.view_ordinal,
            new_snapshot.view_ordinal(),
            "new page {page}: view ordinal"
        );
        if let Some(cursor) = response.next_cursor.as_ref() {
            assert_eq!(
                cursor.snapshot_binding(),
                new_snapshot.binding_id(),
                "new page {page}: cursor binding"
            );
        }
    }
    let new_s0006 = new_pages[0]
        .hits
        .iter()
        .find(|hit| hit.key.as_str() == scoring_doc_key(6))
        .expect("new s0006");
    assert_eq!(
        new_s0006.fields[1].1,
        FieldValues::Single(FieldValue::Text(P07A_I02_UPDATED_BODY.to_owned())),
        "updated body"
    );

    // A held old snapshot is unchanged after the mutation.
    let held_after_mutation = p07a_i02_pages(&old_searcher, &old, &base, false);
    walks += 1;
    page_calls += held_after_mutation.len();
    assert_eq!(held_after_mutation, old_pages, "held old view unchanged");

    // Stale cursor rejection.
    let mut stale = base.clone();
    stale.after = Some(old_cursor);
    let error = new_searcher
        .search(&stale, &Budgets::new(), &NeverCancel)
        .expect_err("stale cursor");
    assert!(
        matches!(
            error,
            SearchError::Query(QueryError::InvalidQuery(
                InvalidQueryReason::CursorPitMismatch
            ))
        ),
        "{error:?}"
    );

    // Compact and reopen from the real filesystem.
    {
        let mut writer = index.writer().expect("writer");
        writer.compact().expect("compact");
        writer.commit().expect("commit compact");
    }
    index = Index::open_with_limits(
        Arc::new(FsDirectory::open(temp.path()).expect("fs")),
        schema.clone(),
        AnalyzerRegistry::builtin(),
        large_index_limits(),
    )
    .expect("reopen after compaction");
    let reopened = index.snapshot();
    assert_eq!(reopened.segment_count(), 1, "compaction merges segments");
    let reopened_registry = AnalyzerRegistry::builtin();
    let reopened_searcher = UnifiedSearcher::new(
        &reopened,
        &schema,
        &reopened_registry,
        SearchLimits::default(),
    );
    let compacted = p07a_i02_pages(&reopened_searcher, &reopened, &base, true);
    walks += 1;
    page_calls += compacted.len();
    let compacted_repeat = p07a_i02_pages(&reopened_searcher, &reopened, &base, true);
    walks += 1;
    page_calls += compacted_repeat.len();
    assert_eq!(
        compacted_repeat, compacted,
        "compacted repeat is fully equal"
    );
    p07a_i02_assert_logical_parity(&compacted, &new_pages);
    for (page, (updated, compacted_page)) in new_pages.iter().zip(&compacted).enumerate() {
        match (&updated.next_cursor, &compacted_page.next_cursor) {
            (Some(a), Some(b)) => {
                assert_eq!(a.last_key(), b.last_key(), "page {page}: last_key");
                assert_eq!(
                    a.last_sort_values(),
                    b.last_sort_values(),
                    "page {page}: last_sort_values"
                );
                assert_eq!(
                    a.last_score().map(f64::to_bits),
                    b.last_score().map(f64::to_bits),
                    "page {page}: last_score"
                );
            }
            (None, None) => {}
            other => panic!("page {page}: cursor presence mismatch: {other:?}"),
        }
    }
    for (page, response) in compacted.iter().enumerate() {
        assert_eq!(
            response.generation,
            reopened.generation(),
            "compacted page {page}: generation"
        );
        assert_eq!(
            response.view_ordinal,
            reopened.view_ordinal(),
            "compacted page {page}: view ordinal"
        );
        if let Some(cursor) = response.next_cursor.as_ref() {
            assert_eq!(
                cursor.snapshot_binding(),
                reopened.binding_id(),
                "compacted page {page}: cursor binding"
            );
        }
    }

    // The held pre-mutation view survives compaction exactly.
    let held_after_compaction = p07a_i02_pages(&old_searcher, &old, &base, false);
    walks += 1;
    page_calls += held_after_compaction.len();
    assert_eq!(
        held_after_compaction, old_pages,
        "held pre-mutation view survives compaction"
    );

    assert_eq!(walks, 8, "I02 eight walks");
    assert_eq!(page_calls, 32, "I02 thirty-two successful page calls");
    eprintln!(
        "PERF07B I02 walks={walks} page-calls={page_calls} per-hit-checks={}",
        page_calls * 10
    );
}
// PERF07B_TESTS_END

// PERF-07-C I01 — real FsDirectory effective-live masks and held PIT.

fn i01_index_of(key: &str) -> usize {
    key[1..].parse::<usize>().expect("scoring key index")
}

fn i01_body(key: &str, mutated: bool) -> String {
    if mutated && key == "s0003" {
        "beta beta".to_owned()
    } else {
        scoring_body(i01_index_of(key))
    }
}

#[allow(clippy::too_many_arguments)]
fn i01_walk(
    snapshot: &ReaderSnapshot,
    schema: &Schema,
    registry: &AnalyzerRegistry,
    query: Query,
    mutated: bool,
    expected_keys: &[&str],
    expected_total: u64,
    oracle: impl Fn(usize) -> f64,
    checked_cursors: &mut usize,
) -> Vec<UnifiedResponse> {
    use quervant_core::search::SortValue;

    const TOP_K: usize = 3;
    assert_eq!(
        expected_total,
        expected_keys.len() as u64,
        "C I01 literal total/keys"
    );
    let expected_pages = expected_keys.len().div_ceil(TOP_K).max(1);
    let searcher = UnifiedSearcher::new(snapshot, schema, registry, SearchLimits::default());
    let mut pages = Vec::new();
    let mut after = None;
    for page_index in 0..expected_pages {
        let start = page_index * TOP_K;
        let end = (start + TOP_K).min(expected_keys.len());
        let mut page = request(
            query.clone(),
            TOP_K,
            doc_id_sort(SortDirection::Asc),
            scoring_projection(),
        );
        page.after = after;
        let response = searcher
            .search(&page, &Budgets::new(), &NeverCancel)
            .expect("C I01 walk");
        assert_eq!(response.total_hits, expected_total, "C I01 total");
        assert_eq!(response.generation, snapshot.generation());
        assert_eq!(response.view_ordinal, snapshot.view_ordinal());
        assert!(response.aggregation.is_none(), "C I01 aggregation");
        assert_eq!(
            response.hits.len(),
            end - start,
            "C I01 page {page_index} size"
        );
        assert_eq!(
            response
                .hits
                .iter()
                .map(|hit| hit.key.as_str().to_owned())
                .collect::<Vec<_>>(),
            expected_keys[start..end]
                .iter()
                .map(|key| (*key).to_owned())
                .collect::<Vec<_>>(),
            "C I01 page {page_index} keys"
        );
        for hit in &response.hits {
            let key = hit.key.as_str();
            assert_eq!(hit.fields.len(), 2, "C I01 projection fields");
            assert_eq!(hit.fields[0].0, "doc_id");
            match &hit.fields[0].1 {
                FieldValues::Single(FieldValue::Keyword(value)) => assert_eq!(value, key),
                other => panic!("C I01 doc_id projection: {other:?}"),
            }
            assert_eq!(hit.fields[1].0, "body");
            match &hit.fields[1].1 {
                FieldValues::Single(FieldValue::Text(value)) => {
                    assert_eq!(value, &i01_body(key, mutated), "C I01 body for {key}");
                }
                other => panic!("C I01 body projection: {other:?}"),
            }
            let expected = oracle(i01_index_of(key));
            assert_eq!(
                hit.score.expect("C I01 scored").to_bits(),
                expected.to_bits(),
                "C I01 score bits for {key}"
            );
        }
        let has_more = page_index + 1 < expected_pages;
        assert_eq!(
            response.next_cursor.is_some(),
            has_more,
            "C I01 page {page_index} cursor presence"
        );
        if let Some(cursor) = &response.next_cursor {
            let last_key = expected_keys[end - 1];
            assert_eq!(
                cursor.snapshot_binding(),
                snapshot.binding_id(),
                "C I01 cursor binding"
            );
            assert_eq!(
                cursor.last_key().as_str(),
                last_key,
                "C I01 cursor last key"
            );
            assert_eq!(
                cursor.last_sort_values(),
                &[SortValue::Value(FieldValue::Keyword(last_key.to_owned()))],
                "C I01 cursor last sort value"
            );
            assert_eq!(cursor.last_score(), None, "C I01 cursor last score");
            *checked_cursors += 1;
        }
        after = response.next_cursor.clone();
        pages.push(response);
    }
    assert!(after.is_none(), "C I01 final cursor");
    assert_eq!(pages.len(), expected_pages, "C I01 fixed page schedule");
    let walked: Vec<&str> = pages
        .iter()
        .flat_map(|page| page.hits.iter().map(|hit| hit.key.as_str()))
        .collect();
    assert_eq!(walked, expected_keys, "C I01 walked keys");
    pages
}

#[test]
fn perf07c_i01_real_fs_effective_live_masks_and_pit() {
    use quervant_core::contract::error::{InvalidQueryReason, QueryError};

    let (temp, schema, index) = reopen_scoring_corpus("perf07c-i01", 9, 4);
    let registry = AnalyzerRegistry::builtin();
    let old_pit = index.pin().expect("old PIT");
    let old = Arc::clone(old_pit.snapshot());
    assert_eq!(
        old.segments()
            .iter()
            .map(|segment| segment.doc_count())
            .sum::<u64>(),
        9
    );

    let tf = [1u64, 2, 3, 4, 1, 2, 3, 4, 1];
    let dl = [1u64, 3, 5, 7, 5, 2, 4, 6, 4];
    assert_eq!(tf.iter().sum::<u64>(), 21);
    assert_eq!(dl.iter().sum::<u64>(), 37);
    let old_alpha_strings: Vec<String> = (0..9).map(scoring_doc_key).collect();
    let old_alpha_keys: Vec<&str> = old_alpha_strings.iter().map(String::as_str).collect();
    let old_alpha = |i: usize| scoring_oracle(scoring_tf(i), scoring_dl(i), 9, 9, 37);

    let mut requests = 0usize;
    let mut per_hit = 0usize;
    let mut checked_cursors = 0usize;

    // Phase 1: old first.
    let old_alpha_pages = i01_walk(
        &old,
        &schema,
        &registry,
        text_term("body", "alpha"),
        false,
        &old_alpha_keys,
        9,
        old_alpha,
        &mut checked_cursors,
    );
    requests += old_alpha_pages.len();
    per_hit += old_alpha_pages.iter().map(|p| p.hits.len()).sum::<usize>();
    assert_eq!(old_alpha_pages.len(), 3, "old alpha pages");
    let old_beta = i01_walk(
        &old,
        &schema,
        &registry,
        text_term("body", "beta"),
        false,
        &[],
        0,
        |_| 0.0,
        &mut checked_cursors,
    );
    requests += old_beta.len();
    assert_eq!(old_beta.len(), 1, "old beta single empty page");
    assert!(old_beta[0].next_cursor.is_none());

    // Phase 2: old repeat.
    let old_alpha_repeat = i01_walk(
        &old,
        &schema,
        &registry,
        text_term("body", "alpha"),
        false,
        &old_alpha_keys,
        9,
        old_alpha,
        &mut checked_cursors,
    );
    requests += old_alpha_repeat.len();
    per_hit += old_alpha_repeat.iter().map(|p| p.hits.len()).sum::<usize>();
    assert_eq!(old_alpha_repeat, old_alpha_pages, "old repeat equality");
    let old_beta_repeat = i01_walk(
        &old,
        &schema,
        &registry,
        text_term("body", "beta"),
        false,
        &[],
        0,
        |_| 0.0,
        &mut checked_cursors,
    );
    requests += old_beta_repeat.len();
    assert_eq!(old_beta_repeat, old_beta, "old beta repeat equality");

    // Real writer mutations.
    let new_snapshot = {
        let mut writer = index.writer().expect("writer");
        for key in ["s0001", "s0004", "s0007"] {
            writer
                .apply(quervant_core::contract::document::MutationRequest::delete(
                    DocumentKey::new(key).expect("key"),
                ))
                .expect("delete");
        }
        let mut updated = scoring_document(3);
        updated
            .insert(
                "body",
                FieldValues::Single(FieldValue::Text("beta beta".to_owned())),
            )
            .expect("body");
        writer
            .apply(quervant_core::contract::document::MutationRequest::upsert(
                updated,
            ))
            .expect("upsert");
        writer.insert(scoring_document(9)).expect("insert");
        writer.commit().expect("commit");
        writer.refresh().expect("refresh")
    };
    assert_eq!(new_snapshot.document_count(), 7, "new logical count");
    let new_alpha_keys = ["s0000", "s0002", "s0005", "s0006", "s0008", "s0009"];
    let new_alpha = |i: usize| scoring_oracle(scoring_tf(i), scoring_dl(i), 6, 7, 24);
    let new_beta = |i: usize| {
        assert_eq!(i, 3, "beta only matches s0003");
        scoring_oracle(2, 2, 1, 7, 24)
    };

    // Phase 3: new first.
    let new_alpha_pages = i01_walk(
        &new_snapshot,
        &schema,
        &registry,
        text_term("body", "alpha"),
        true,
        &new_alpha_keys,
        6,
        new_alpha,
        &mut checked_cursors,
    );
    requests += new_alpha_pages.len();
    per_hit += new_alpha_pages.iter().map(|p| p.hits.len()).sum::<usize>();
    assert_eq!(new_alpha_pages.len(), 2, "new alpha pages");
    let new_beta_pages = i01_walk(
        &new_snapshot,
        &schema,
        &registry,
        text_term("body", "beta"),
        true,
        &["s0003"],
        1,
        new_beta,
        &mut checked_cursors,
    );
    requests += new_beta_pages.len();
    per_hit += new_beta_pages.iter().map(|p| p.hits.len()).sum::<usize>();
    assert_eq!(new_beta_pages.len(), 1, "new beta page");

    // Phase 4: new repeat.
    let new_alpha_repeat = i01_walk(
        &new_snapshot,
        &schema,
        &registry,
        text_term("body", "alpha"),
        true,
        &new_alpha_keys,
        6,
        new_alpha,
        &mut checked_cursors,
    );
    requests += new_alpha_repeat.len();
    per_hit += new_alpha_repeat.iter().map(|p| p.hits.len()).sum::<usize>();
    assert_eq!(new_alpha_repeat, new_alpha_pages, "new repeat equality");
    let new_beta_repeat = i01_walk(
        &new_snapshot,
        &schema,
        &registry,
        text_term("body", "beta"),
        true,
        &["s0003"],
        1,
        new_beta,
        &mut checked_cursors,
    );
    requests += new_beta_repeat.len();
    per_hit += new_beta_repeat.iter().map(|p| p.hits.len()).sum::<usize>();
    assert_eq!(new_beta_repeat, new_beta_pages, "new beta repeat equality");

    // Phase 5: held old view after mutation.
    let old_after_mutation = i01_walk(
        &old,
        &schema,
        &registry,
        text_term("body", "alpha"),
        false,
        &old_alpha_keys,
        9,
        old_alpha,
        &mut checked_cursors,
    );
    requests += old_after_mutation.len();
    per_hit += old_after_mutation
        .iter()
        .map(|p| p.hits.len())
        .sum::<usize>();
    assert_eq!(old_after_mutation, old_alpha_pages, "held old equality");
    let old_beta_after_mutation = i01_walk(
        &old,
        &schema,
        &registry,
        text_term("body", "beta"),
        false,
        &[],
        0,
        |_| 0.0,
        &mut checked_cursors,
    );
    requests += old_beta_after_mutation.len();
    assert_eq!(old_beta_after_mutation, old_beta, "held old beta equality");

    // Stale cursor rejection on the new snapshot.
    let old_cursor = old_alpha_pages[0]
        .next_cursor
        .clone()
        .expect("old first-page cursor");
    let mut stale = request(
        text_term("body", "alpha"),
        3,
        doc_id_sort(SortDirection::Asc),
        scoring_projection(),
    );
    stale.after = Some(old_cursor);
    let error = UnifiedSearcher::new(&new_snapshot, &schema, &registry, SearchLimits::default())
        .search(&stale, &Budgets::new(), &NeverCancel)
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

    // Phase 6: compact/commit and cold reopen from the filesystem.
    {
        let mut writer = index.writer().expect("writer");
        writer.compact().expect("compact");
        writer.commit().expect("commit compact");
    }
    let limits = large_index_limits();
    let reopened = Index::open_with_limits(
        Arc::new(FsDirectory::open(temp.path()).expect("fs")),
        schema.clone(),
        registry.clone(),
        limits,
    )
    .expect("cold reopen");
    let compacted = reopened.snapshot();
    assert_eq!(
        compacted.segment_count(),
        1,
        "compaction leaves one segment"
    );
    let compacted_alpha = i01_walk(
        &compacted,
        &schema,
        &registry,
        text_term("body", "alpha"),
        true,
        &new_alpha_keys,
        6,
        new_alpha,
        &mut checked_cursors,
    );
    requests += compacted_alpha.len();
    per_hit += compacted_alpha.iter().map(|p| p.hits.len()).sum::<usize>();
    assert_eq!(compacted_alpha.len(), 2, "compacted alpha pages");
    let compacted_beta = i01_walk(
        &compacted,
        &schema,
        &registry,
        text_term("body", "beta"),
        true,
        &["s0003"],
        1,
        new_beta,
        &mut checked_cursors,
    );
    requests += compacted_beta.len();
    per_hit += compacted_beta.iter().map(|p| p.hits.len()).sum::<usize>();

    // Phase 7: compacted repeat.
    let compacted_repeat = i01_walk(
        &compacted,
        &schema,
        &registry,
        text_term("body", "alpha"),
        true,
        &new_alpha_keys,
        6,
        new_alpha,
        &mut checked_cursors,
    );
    requests += compacted_repeat.len();
    per_hit += compacted_repeat.iter().map(|p| p.hits.len()).sum::<usize>();
    assert_eq!(
        compacted_repeat, compacted_alpha,
        "compacted repeat equality"
    );
    let compacted_beta_repeat = i01_walk(
        &compacted,
        &schema,
        &registry,
        text_term("body", "beta"),
        true,
        &["s0003"],
        1,
        new_beta,
        &mut checked_cursors,
    );
    requests += compacted_beta_repeat.len();
    per_hit += compacted_beta_repeat
        .iter()
        .map(|p| p.hits.len())
        .sum::<usize>();
    assert_eq!(
        compacted_beta_repeat, compacted_beta,
        "compacted beta repeat"
    );

    // Phase 8: held old view after compaction.
    let old_after_compaction = i01_walk(
        &old,
        &schema,
        &registry,
        text_term("body", "alpha"),
        false,
        &old_alpha_keys,
        9,
        old_alpha,
        &mut checked_cursors,
    );
    requests += old_after_compaction.len();
    per_hit += old_after_compaction
        .iter()
        .map(|p| p.hits.len())
        .sum::<usize>();
    assert_eq!(
        old_after_compaction, old_alpha_pages,
        "held old after compaction"
    );
    let old_beta_after_compaction = i01_walk(
        &old,
        &schema,
        &registry,
        text_term("body", "beta"),
        false,
        &[],
        0,
        |_| 0.0,
        &mut checked_cursors,
    );
    requests += old_beta_after_compaction.len();
    assert_eq!(
        old_beta_after_compaction, old_beta,
        "held old beta after compaction"
    );

    assert_eq!(requests, 28, "I01 successful requests");
    assert_eq!(per_hit, 64, "I01 per-hit checks");
    assert_eq!(checked_cursors, 12, "I01 cursor checks");
    eprintln!(
        "PERF07C I01 phases=8 requests={requests} per-hit-checks={per_hit} cursor-checks={checked_cursors} stale-cursor=1"
    );
}

#[derive(Clone, Copy)]
struct D01Ctx<'a> {
    snapshot: &'a ReaderSnapshot,
    schema: &'a Schema,
    registry: &'a AnalyzerRegistry,
    mutated: bool,
    generation: Option<u64>,
    view: u64,
}

#[derive(Default)]
struct D01Counters {
    responses: Vec<UnifiedResponse>,
    hits: usize,
    cursors: usize,
}

fn d01_body_for(key: &str, mutated: bool) -> String {
    if mutated && key == "s0003" {
        "beta beta".to_owned()
    } else {
        scoring_body(i01_index_of(key))
    }
}

fn d01_fields(key: &str, mutated: bool) -> Vec<(String, FieldValues)> {
    vec![
        (
            "doc_id".to_owned(),
            FieldValues::Single(FieldValue::Keyword(key.to_owned())),
        ),
        (
            "body".to_owned(),
            FieldValues::Single(FieldValue::Text(d01_body_for(key, mutated))),
        ),
    ]
}

fn d01_walk(
    ctx: D01Ctx<'_>,
    query: Query,
    expected_keys: &[&str],
    total: u64,
    label: &str,
    counters: &mut D01Counters,
) {
    let page_count = expected_keys.len().div_ceil(3).max(1);
    let mut after = None;
    let mut collected = Vec::new();
    for page in 0..page_count {
        let start = page * 3;
        let end = (start + 3).min(expected_keys.len());
        let mut request = request(
            query.clone(),
            3,
            doc_id_sort(SortDirection::Asc),
            scoring_projection(),
        );
        request.demand = QueryDemand::NoScores;
        request.after = after;
        let response = UnifiedSearcher::new(
            ctx.snapshot,
            ctx.schema,
            ctx.registry,
            SearchLimits::default(),
        )
        .search(&request, &Budgets::new(), &NeverCancel)
        .unwrap_or_else(|error| panic!("{label}: page {}: {error:?}", page + 1));
        assert_eq!(response.total_hits, total, "{label}: total");
        assert_eq!(response.generation, ctx.generation, "{label}: generation");
        assert_eq!(response.view_ordinal, ctx.view, "{label}: view");
        assert_eq!(response.aggregation, None, "{label}: aggregation");
        assert_eq!(
            response.hits.len(),
            end - start,
            "{label}: page {page} length"
        );
        for hit in &response.hits {
            assert_eq!(hit.score, None, "{label}: no score");
            assert_eq!(
                hit.fields,
                d01_fields(hit.key.as_str(), ctx.mutated),
                "{label}: projection"
            );
            counters.hits += 1;
        }
        collected.extend(response.hits.iter().map(|hit| hit.key.as_str().to_owned()));
        assert_eq!(
            &collected[start..end],
            &expected_keys[start..end],
            "{label}: page {page} keys"
        );
        let more = page + 1 < page_count;
        assert_eq!(
            response.next_cursor.is_some(),
            more,
            "{label}: cursor presence"
        );
        if let Some(cursor) = &response.next_cursor {
            use quervant_core::search::SortValue;
            let last = expected_keys[end - 1];
            assert_eq!(cursor.snapshot_binding(), ctx.snapshot.binding_id());
            assert_eq!(cursor.last_key().as_str(), last);
            assert_eq!(
                cursor.last_sort_values(),
                &[SortValue::Value(FieldValue::Keyword(last.to_owned()))]
            );
            assert_eq!(cursor.last_score(), None);
            counters.cursors += 1;
        }
        after = response.next_cursor.clone();
        counters.responses.push(response);
    }
    assert!(after.is_none(), "{label}: final cursor");
    assert_eq!(collected, expected_keys, "{label}: literal sequence");
}

fn d01_count(ctx: D01Ctx<'_>, query: Query, total: u64, label: &str) {
    let response = UnifiedSearcher::new(
        ctx.snapshot,
        ctx.schema,
        ctx.registry,
        SearchLimits::default(),
    )
    .search(
        &UnifiedRequest::count_only(query),
        &Budgets::new(),
        &NeverCancel,
    )
    .unwrap_or_else(|error| panic!("{label}: count: {error:?}"));
    assert_eq!(response.total_hits, total, "{label}: count total");
    assert!(response.hits.is_empty(), "{label}: count hits");
    assert!(response.next_cursor.is_none(), "{label}: count cursor");
    assert_eq!(response.aggregation, None, "{label}: count aggregation");
    assert_eq!(
        response.generation,
        ctx.snapshot.generation(),
        "{label}: count generation"
    );
    assert_eq!(
        response.view_ordinal,
        ctx.snapshot.view_ordinal(),
        "{label}: count view"
    );
}

fn d01_legacy_control(
    ctx: D01Ctx<'_>,
    expected: &[&str],
    total: u64,
    oracle: &dyn Fn(usize) -> f64,
    label: &str,
    counters: &mut D01Counters,
) {
    let response = UnifiedSearcher::new(
        ctx.snapshot,
        ctx.schema,
        ctx.registry,
        SearchLimits::default(),
    )
    .search(
        &request(
            text_term("body", "alpha"),
            3,
            doc_id_sort(SortDirection::Asc),
            scoring_projection(),
        ),
        &Budgets::new(),
        &NeverCancel,
    )
    .unwrap_or_else(|error| panic!("{label}: {error:?}"));
    assert_eq!(response.total_hits, total, "{label}: total");
    assert_eq!(response.generation, ctx.generation, "{label}: generation");
    assert_eq!(response.view_ordinal, ctx.view, "{label}: view");
    assert_eq!(response.aggregation, None, "{label}: aggregation");
    let keys: Vec<&str> = response.hits.iter().map(|hit| hit.key.as_str()).collect();
    assert_eq!(keys, expected, "{label}: keys");
    for (rank, hit) in response.hits.iter().enumerate() {
        let index = i01_index_of(hit.key.as_str());
        assert_eq!(
            hit.fields,
            d01_fields(hit.key.as_str(), ctx.mutated),
            "{label}: rank {rank} projection"
        );
        assert_eq!(
            hit.score.expect("legacy score").to_bits(),
            oracle(index).to_bits(),
            "{label}: rank {rank} score bits"
        );
    }
    if let Some(cursor) = &response.next_cursor {
        use quervant_core::search::SortValue;
        let last = *expected.last().unwrap();
        assert_eq!(cursor.last_key().as_str(), last);
        assert_eq!(
            cursor.last_sort_values(),
            &[SortValue::Value(FieldValue::Keyword(last.to_owned()))]
        );
        assert_eq!(cursor.last_score(), None);
        counters.cursors += 1;
    }
}

#[test]
fn perf07d_i01_real_fs_demand_mutations_pit_compaction() {
    use quervant_core::contract::document::MutationRequest;
    use quervant_core::contract::error::{InvalidQueryReason, QueryError};

    let (temp, schema, index) = reopen_scoring_corpus("perf07d-i01", 9, 4);
    let registry = AnalyzerRegistry::builtin();
    let old_pit = index.pin().expect("old PIT");
    let old = Arc::clone(old_pit.snapshot());
    let tf = [1u64, 2, 3, 4, 1, 2, 3, 4, 1];
    let dl = [1u64, 3, 5, 7, 5, 2, 4, 6, 4];
    assert_eq!(tf.iter().sum::<u64>(), 21);
    assert_eq!(dl.iter().sum::<u64>(), 37);
    let old_keys: Vec<String> = (0..9).map(scoring_doc_key).collect();
    let old_keys: Vec<&str> = old_keys.iter().map(String::as_str).collect();
    let old_oracle = |i: usize| scoring_oracle(scoring_tf(i), scoring_dl(i), 9, 9, 37);

    let old_ctx = D01Ctx {
        snapshot: &old,
        schema: &schema,
        registry: &registry,
        mutated: false,
        generation: Some(2),
        view: 0,
    };
    let mut c = D01Counters::default();
    let mut no_scores = 0usize;
    let mut count = 0usize;
    let mut legacy = 0usize;

    // Phase 1: old first read.
    let start = c.responses.len();
    d01_walk(
        old_ctx,
        text_term("body", "alpha"),
        &old_keys,
        9,
        "I01/O1/alpha",
        &mut c,
    );
    no_scores += c.responses.len() - start;
    let old_alpha_start = start;
    let old_alpha_end = c.responses.len();
    d01_walk(
        old_ctx,
        text_term("body", "beta"),
        &[],
        0,
        "I01/O1/beta",
        &mut c,
    );
    no_scores += 1;
    d01_count(old_ctx, text_term("body", "alpha"), 9, "I01/O1/count-alpha");
    d01_count(old_ctx, text_term("body", "beta"), 0, "I01/O1/count-beta");
    count += 2;
    d01_legacy_control(
        old_ctx,
        &old_keys[..3],
        9,
        &old_oracle,
        "I01/O1/legacy",
        &mut c,
    );
    legacy += 1;
    c.hits += 3;

    // Phase 2: old repeat.
    let start = c.responses.len();
    d01_walk(
        old_ctx,
        text_term("body", "alpha"),
        &old_keys,
        9,
        "I01/O2/alpha",
        &mut c,
    );
    no_scores += c.responses.len() - start;
    assert_eq!(
        &c.responses[start..],
        &c.responses[old_alpha_start..old_alpha_end]
    );
    let start = c.responses.len();
    d01_walk(
        old_ctx,
        text_term("body", "beta"),
        &[],
        0,
        "I01/O2/beta",
        &mut c,
    );
    no_scores += c.responses.len() - start;
    d01_count(old_ctx, text_term("body", "alpha"), 9, "I01/O2/count-alpha");
    d01_count(old_ctx, text_term("body", "beta"), 0, "I01/O2/count-beta");
    count += 2;

    // Real writer mutations.
    let new_snapshot = {
        let mut writer = index.writer().expect("writer");
        for key in ["s0001", "s0004", "s0007"] {
            writer
                .apply(MutationRequest::delete(DocumentKey::new(key).expect("key")))
                .expect("delete");
        }
        let mut updated = scoring_document(3);
        updated
            .insert(
                "body",
                FieldValues::Single(FieldValue::Text("beta beta".to_owned())),
            )
            .expect("body");
        writer
            .apply(MutationRequest::upsert(updated))
            .expect("upsert");
        writer.insert(scoring_document(9)).expect("insert");
        writer.commit().expect("commit");
        writer.refresh().expect("refresh")
    };
    assert_eq!(new_snapshot.document_count(), 7);
    let new_keys = ["s0000", "s0002", "s0005", "s0006", "s0008", "s0009"];
    let new_oracle = |i: usize| scoring_oracle(scoring_tf(i), scoring_dl(i), 6, 7, 24);
    let new_ctx = D01Ctx {
        snapshot: &new_snapshot,
        schema: &schema,
        registry: &registry,
        mutated: true,
        generation: Some(3),
        view: 0,
    };

    // Phase 3: mutated first read.
    let start = c.responses.len();
    d01_walk(
        new_ctx,
        text_term("body", "alpha"),
        &new_keys,
        6,
        "I01/N1/alpha",
        &mut c,
    );
    no_scores += c.responses.len() - start;
    let new_alpha_start = start;
    let new_alpha_end = c.responses.len();
    let start = c.responses.len();
    d01_walk(
        new_ctx,
        text_term("body", "beta"),
        &["s0003"],
        1,
        "I01/N1/beta",
        &mut c,
    );
    no_scores += c.responses.len() - start;
    d01_count(new_ctx, text_term("body", "alpha"), 6, "I01/N1/count-alpha");
    d01_count(new_ctx, text_term("body", "beta"), 1, "I01/N1/count-beta");
    count += 2;
    d01_legacy_control(
        new_ctx,
        &new_keys[..3],
        6,
        &new_oracle,
        "I01/N1/legacy",
        &mut c,
    );
    legacy += 1;
    c.hits += 3;

    // Phase 4: mutated repeat.
    let start = c.responses.len();
    d01_walk(
        new_ctx,
        text_term("body", "alpha"),
        &new_keys,
        6,
        "I01/N2/alpha",
        &mut c,
    );
    no_scores += c.responses.len() - start;
    assert_eq!(
        &c.responses[start..],
        &c.responses[new_alpha_start..new_alpha_end]
    );
    let start = c.responses.len();
    d01_walk(
        new_ctx,
        text_term("body", "beta"),
        &["s0003"],
        1,
        "I01/N2/beta",
        &mut c,
    );
    no_scores += c.responses.len() - start;
    d01_count(new_ctx, text_term("body", "alpha"), 6, "I01/N2/count-alpha");
    d01_count(new_ctx, text_term("body", "beta"), 1, "I01/N2/count-beta");
    count += 2;

    // Phase 5: held old PIT after mutation.
    let start = c.responses.len();
    d01_walk(
        old_ctx,
        text_term("body", "alpha"),
        &old_keys,
        9,
        "I01/P5/alpha",
        &mut c,
    );
    no_scores += c.responses.len() - start;
    assert_eq!(
        &c.responses[start..],
        &c.responses[old_alpha_start..old_alpha_end]
    );
    let start = c.responses.len();
    d01_walk(
        old_ctx,
        text_term("body", "beta"),
        &[],
        0,
        "I01/P5/beta",
        &mut c,
    );
    no_scores += c.responses.len() - start;
    d01_count(old_ctx, text_term("body", "alpha"), 9, "I01/P5/count-alpha");
    d01_count(old_ctx, text_term("body", "beta"), 0, "I01/P5/count-beta");
    count += 2;

    // Stale NoScores cursor on the new snapshot.
    let old_cursor = c.responses[old_alpha_start]
        .next_cursor
        .clone()
        .expect("old token");
    let mut stale = request(
        text_term("body", "alpha"),
        3,
        doc_id_sort(SortDirection::Asc),
        scoring_projection(),
    );
    stale.demand = QueryDemand::NoScores;
    stale.after = Some(old_cursor);
    let error = UnifiedSearcher::new(&new_snapshot, &schema, &registry, SearchLimits::default())
        .search(&stale, &Budgets::new(), &NeverCancel)
        .expect_err("stale cursor");
    assert!(matches!(
        error,
        SearchError::Query(QueryError::InvalidQuery(
            InvalidQueryReason::CursorPitMismatch
        ))
    ));

    // Phase 6: real compaction and genuinely cold filesystem reopen.
    {
        let mut writer = index.writer().expect("writer");
        let merged = writer.compact().expect("compact");
        assert!(!merged.no_op, "I01 compaction executes");
        assert_eq!(merged.generation, 4);
        assert_eq!(merged.documents, 7);
        assert_eq!(merged.segments_merged, 3);
        let published = writer.commit().expect("commit compact");
        assert!(published.no_op, "mutation-free local commit is a no-op");
        assert_eq!(published.generation, 4);
        assert_eq!(published.documents, 0);
        assert_eq!(published.segments_added, 0);
    }
    let reopened = Index::open_with_limits(
        Arc::new(FsDirectory::open(temp.path()).expect("fs")),
        schema.clone(),
        registry.clone(),
        large_index_limits(),
    )
    .expect("cold reopen");
    let compacted = reopened.snapshot();
    assert_eq!(compacted.segment_count(), 1);
    let compacted_ctx = D01Ctx {
        snapshot: &compacted,
        schema: &schema,
        registry: &registry,
        mutated: true,
        generation: Some(4),
        view: 0,
    };
    let start = c.responses.len();
    d01_walk(
        compacted_ctx,
        text_term("body", "alpha"),
        &new_keys,
        6,
        "I01/C1/alpha",
        &mut c,
    );
    no_scores += c.responses.len() - start;
    let compacted_start = start;
    let compacted_end = c.responses.len();
    let start = c.responses.len();
    d01_walk(
        compacted_ctx,
        text_term("body", "beta"),
        &["s0003"],
        1,
        "I01/C1/beta",
        &mut c,
    );
    no_scores += c.responses.len() - start;
    d01_count(
        compacted_ctx,
        text_term("body", "alpha"),
        6,
        "I01/C1/count-alpha",
    );
    d01_count(
        compacted_ctx,
        text_term("body", "beta"),
        1,
        "I01/C1/count-beta",
    );
    count += 2;
    d01_legacy_control(
        compacted_ctx,
        &new_keys[..3],
        6,
        &new_oracle,
        "I01/C1/legacy",
        &mut c,
    );
    legacy += 1;
    c.hits += 3;

    // Phase 7: compacted repeat.
    let start = c.responses.len();
    d01_walk(
        compacted_ctx,
        text_term("body", "alpha"),
        &new_keys,
        6,
        "I01/C2/alpha",
        &mut c,
    );
    no_scores += c.responses.len() - start;
    assert_eq!(
        &c.responses[start..],
        &c.responses[compacted_start..compacted_end]
    );
    let start = c.responses.len();
    d01_walk(
        compacted_ctx,
        text_term("body", "beta"),
        &["s0003"],
        1,
        "I01/C2/beta",
        &mut c,
    );
    no_scores += c.responses.len() - start;
    d01_count(
        compacted_ctx,
        text_term("body", "alpha"),
        6,
        "I01/C2/count-alpha",
    );
    d01_count(
        compacted_ctx,
        text_term("body", "beta"),
        1,
        "I01/C2/count-beta",
    );
    count += 2;

    // Phase 8: held old PIT after compaction.
    let start = c.responses.len();
    d01_walk(
        old_ctx,
        text_term("body", "alpha"),
        &old_keys,
        9,
        "I01/P8/alpha",
        &mut c,
    );
    no_scores += c.responses.len() - start;
    assert_eq!(
        &c.responses[start..],
        &c.responses[old_alpha_start..old_alpha_end]
    );
    let start = c.responses.len();
    d01_walk(
        old_ctx,
        text_term("body", "beta"),
        &[],
        0,
        "I01/P8/beta",
        &mut c,
    );
    no_scores += c.responses.len() - start;
    d01_count(old_ctx, text_term("body", "alpha"), 9, "I01/P8/count-alpha");
    d01_count(old_ctx, text_term("body", "beta"), 0, "I01/P8/count-beta");
    count += 2;

    assert_eq!(no_scores, 28, "I01 NoScores searches");
    assert_eq!(count, 16, "I01 CountOnly searches");
    assert_eq!(legacy, 3, "I01 Legacy controls");
    assert_eq!(c.hits, 73, "I01 per-hit checks");
    assert_eq!(c.cursors, 15, "I01 continuation checks");
    eprintln!(
        "PERF07D I01 no_scores={no_scores} count={count} legacy={legacy} total={} per_hit={} cursors={} stale=1",
        no_scores + count + legacy,
        c.hits,
        c.cursors
    );
    drop(c);
    drop(old);
    drop(new_snapshot);
    drop(compacted);
    drop(reopened);
    drop(old_pit);
    drop(index);
    std::fs::remove_dir_all(temp.path())
        .unwrap_or_else(|error| panic!("remove I01 workspace {}: {error}", temp.path().display()));
}

// ---------------------------------------------------------------------------
// PERF-07-E I01 — real filesystem postings-detail lifecycle
// ---------------------------------------------------------------------------

#[path = "common/perf07e.rs"]
mod perf07e;

use perf07e::{Counts, ViewCase};
use quervant_core::index::IndexWriter;

fn perf07e_i01_commit_docs(writer: &mut IndexWriter, documents: &[(&str, &str, i64)]) {
    for (key_value, text, n) in documents {
        writer
            .insert(perf07e::document(key_value, text, *n))
            .expect("insert");
    }
}

fn perf07e_i01_immutable_objects(
    root: &Path,
    snapshot: &ReaderSnapshot,
    generation: u64,
    segment_count: usize,
) -> Vec<(String, Vec<u8>)> {
    let current =
        std::fs::read(root.join(quervant_core::index::CURRENT_KEY)).expect("read actual CURRENT");
    let pointer = quervant_core::index::CurrentPointer::parse(&current).expect("CURRENT");
    assert_eq!(pointer.generation(), generation);
    assert_eq!(snapshot.generation(), Some(generation));
    assert_eq!(snapshot.segment_count(), segment_count);
    let manifest_key = pointer.manifest_key().as_str().to_owned();
    let manifest = std::fs::read(root.join(&manifest_key)).expect("read actual manifest");
    assert_eq!(manifest.len() as u64, pointer.manifest_length());
    assert_eq!(
        quervant_objectstore::ContentDigest::sha256_v1(&manifest),
        pointer.manifest_digest()
    );
    let mut objects = vec![(manifest_key, manifest)];
    for segment in snapshot.segments() {
        let key = segment.meta().object_key().to_owned();
        let bytes = std::fs::read(root.join(&key)).expect("read actual segment object");
        assert_eq!(bytes.as_slice(), segment.bytes());
        assert!(segment.meta().descriptor().matches(&bytes));
        objects.push((key, bytes));
    }
    assert_eq!(
        objects.len(),
        segment_count + 1,
        "manifest and every source segment"
    );
    objects
}

#[test]
fn perf07e_i01_real_fs_postings_detail_lifecycle() {
    let temp = TempDir::new("perf07e-i01");
    let root = temp.path().to_path_buf();
    let schema = perf07e::schema();
    let registry = AnalyzerRegistry::builtin();
    let mut counts = Counts::default();

    let index = Index::create(temp.directory(), schema.clone(), registry.clone()).expect("create");
    let mut writer = index.writer().expect("writer");
    perf07e_i01_commit_docs(
        &mut writer,
        &[
            ("a", "alpha beta", 10),
            ("b", "alpha alpha", 20),
            ("c", "beta gamma", 30),
        ],
    );
    let g1 = writer.commit().expect("commit g1");
    assert_eq!(
        (g1.generation, g1.documents, g1.segments_added, g1.no_op),
        (1, 3, 1, false)
    );
    // Phase 1: drop the creator and reopen from the real directory.
    drop(writer);
    drop(index);
    let reopen = |tag: &str| {
        let directory = Arc::new(FsDirectory::open(temp.path()).expect(tag));
        Index::open_existing(directory, schema.clone(), registry.clone())
            .unwrap_or_else(|error| panic!("{tag}: {error:?}"))
    };
    let g1_index = reopen("g1");
    let pit = g1_index.pin().expect("pin g1 before the original bundle");
    let g1_snapshot = Arc::clone(pit.snapshot());
    perf07e::assert_visibility(&g1_snapshot, 1, 1, 3, 3);
    let g1_objects = perf07e_i01_immutable_objects(&root, &g1_snapshot, 1, 1);
    let g1_responses = perf07e::verify_view(&g1_snapshot, &schema, ViewCase::G1, 1, &mut counts);
    assert_eq!(
        (
            counts.successful_searches,
            counts.per_hit_checks,
            counts.cursor_checks,
            counts.capability_errors
        ),
        (7, 7, 1, 3),
        "G1 bundle"
    );
    // Phase 2: repeat only the complete two-page Docs walk on the held snapshot.
    let repeat = perf07e::walk_docs_alpha(&g1_snapshot, &schema, ViewCase::G1, 1, &mut counts);
    assert_eq!(repeat.len(), 2);
    assert_eq!(repeat[0], g1_responses[0]);
    assert_eq!(repeat[1], g1_responses[1]);
    let saved_token = g1_responses[0].next_cursor.clone().expect("saved token");

    // Phase 3: apply the g2 mutations and commit.
    drop(g1_snapshot);
    let mut writer = g1_index.writer().expect("writer");
    writer
        .apply(MutationRequest::upsert(perf07e::document(
            "b",
            "gamma beta",
            5,
        )))
        .expect("upsert b");
    writer
        .delete_keys_for_retention(&[DocumentKey::new("a").expect("key")], "perf07e-i01")
        .expect("delete a");
    writer
        .insert(perf07e::document("d", "alpha beta alpha", 15))
        .expect("insert d");
    let g2 = writer.commit().expect("commit g2");
    assert_eq!(
        (g2.generation, g2.documents, g2.segments_added, g2.no_op),
        (2, 2, 1, false)
    );
    drop(writer);
    drop(g1_index);
    let g2_index = reopen("g2");
    let g2_snapshot = g2_index.snapshot();
    perf07e::assert_visibility(&g2_snapshot, 2, 2, 5, 3);
    let g2_objects = perf07e_i01_immutable_objects(&root, &g2_snapshot, 2, 2);
    let g2_responses =
        perf07e::verify_view(&g2_snapshot, &schema, ViewCase::EffectiveG2, 2, &mut counts);
    assert_eq!(
        (
            counts.successful_searches,
            counts.per_hit_checks,
            counts.cursor_checks,
            counts.capability_errors
        ),
        (15, 13, 2, 6),
        "G2 bundle (includes the phase-2 repeat)"
    );
    // Phase 4: repeat the single Docs page and reject the stale g1 token.
    let repeat =
        perf07e::walk_docs_alpha(&g2_snapshot, &schema, ViewCase::EffectiveG2, 2, &mut counts);
    assert_eq!(repeat.len(), 1);
    assert_eq!(repeat[0], g2_responses[0], "complete g2 repeat response");
    let registry_for_stale = AnalyzerRegistry::builtin();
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
                TopK { limit: 1 },
            )
        },
        &Budgets::new(),
        &NeverCancel,
    ) {
        Err(SearchError::Query(quervant_core::contract::error::QueryError::InvalidQuery(
            quervant_core::contract::error::InvalidQueryReason::CursorPitMismatch,
        ))) => counts.stale_errors += 1,
        other => panic!("stale token must be CursorPitMismatch, got {other:?}"),
    }
    drop(g2_snapshot);
    drop(g2_index);

    // Phase 5: real compaction, then an explicit no-op local commit.
    let directory: Arc<dyn Directory> =
        Arc::new(FsDirectory::open(temp.path()).expect("compact directory"));
    let compact_index =
        Index::open_existing(Arc::clone(&directory), schema.clone(), registry.clone())
            .expect("reopen");
    let mut writer = compact_index.writer().expect("writer");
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
    let noop = writer.commit().expect("no-op commit after compact");
    assert_eq!(
        (
            noop.generation,
            noop.documents,
            noop.segments_added,
            noop.no_op
        ),
        (3, 0, 0, true)
    );
    drop(writer);
    drop(compact_index);
    let compacted = reopen("compacted");
    let compacted_snapshot = compacted.snapshot();
    perf07e::assert_visibility(&compacted_snapshot, 3, 1, 3, 3);
    let compacted_responses = perf07e::verify_view(
        &compacted_snapshot,
        &schema,
        ViewCase::EffectiveG2,
        3,
        &mut counts,
    );
    // Phase 6: repeat the single Docs page on the compacted snapshot.
    let repeat = perf07e::walk_docs_alpha(
        &compacted_snapshot,
        &schema,
        ViewCase::EffectiveG2,
        3,
        &mut counts,
    );
    assert_eq!(repeat.len(), 1);
    assert_eq!(
        repeat[0], compacted_responses[0],
        "complete compacted repeat response"
    );
    drop(compacted_snapshot);
    drop(compacted);

    // Original immutable objects are unchanged by compaction.
    assert_eq!((g1_objects.len(), g2_objects.len()), (2, 3));
    for (object_key, bytes) in g1_objects.iter().chain(g2_objects.iter()) {
        assert_eq!(
            std::fs::read(root.join(object_key)).expect("re-read original persisted object"),
            *bytes,
            "original {object_key} unchanged"
        );
    }

    // Phase 7: the held g1 PIT still answers exactly as in phase 1.
    let held = pit.snapshot();
    let mut replay = Counts::default();
    perf07e::assert_visibility(held, 1, 1, 3, 3);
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

    assert_eq!(
        (
            counts.successful_searches,
            counts.per_hit_checks,
            counts.cursor_checks,
            counts.capability_errors,
            counts.stale_errors
        ),
        (30, 26, 3, 12, 1),
        "I01 fixed lifecycle counters"
    );
    drop(directory);
    std::fs::remove_dir_all(&root).expect("remove I01 task root after every owner");
    assert!(!root.exists(), "I01 task root removed");
    drop(temp);
    println!(
        "PERF07E_I01_PASS successes={} hit_checks={} cursor_checks={} capability_errors={} stale_errors={}",
        counts.successful_searches,
        counts.per_hit_checks,
        counts.cursor_checks,
        counts.capability_errors,
        counts.stale_errors
    );
}

// ---------------------------------------------------------------------------
// PERF-07-F I01 — real filesystem bounded-execution lifecycle
// ---------------------------------------------------------------------------

#[path = "common/perf07f.rs"]
mod perf07f;

use perf07f::FCounts;

#[test]
fn perf07f_i01_real_fs_bounded_execution_lifecycle() {
    let temp = TempDir::new("perf07f-i01");
    let root = temp.path().to_path_buf();
    let schema = perf07f::schema();
    let registry = AnalyzerRegistry::builtin();
    // Per-view counters plus the frozen lifecycle total.
    let mut total = FCounts::default();
    let merge = |total: &mut FCounts, view: &FCounts| {
        total.successful_searches += view.successful_searches;
        total.hit_checks += view.hit_checks;
        total.token_checks += view.token_checks;
        total.capability_errors += view.capability_errors;
        total.stale_errors += view.stale_errors;
    };

    // Phase 1: create G1 (257 documents, one segment) in a fresh directory.
    let index = Index::create(temp.directory(), schema.clone(), registry.clone()).expect("create");
    let mut writer = index.writer().expect("writer");
    for i in 0..perf07f::G1_DOCS {
        writer.insert(perf07f::document(i)).expect("insert");
    }
    let g1 = writer.commit().expect("commit g1");
    assert_eq!(
        (g1.generation, g1.documents, g1.segments_added, g1.no_op),
        (1, 257, 1, false)
    );
    drop(writer);
    drop(index);

    let reopen = |tag: &str| {
        let directory = Arc::new(FsDirectory::open(temp.path()).expect(tag));
        Index::open_existing(directory, schema.clone(), registry.clone())
            .unwrap_or_else(|error| panic!("{tag}: {error:?}"))
    };
    let g1_index = reopen("g1");
    // The original PIT owner stays alive for the whole lifecycle.
    let pit = g1_index.pin().expect("pin g1");
    let g1_snapshot = Arc::clone(pit.snapshot());
    perf07f::assert_visibility(&g1_snapshot, 1, 1, 257, 257);
    let g1_objects = perf07e_i01_immutable_objects(&root, &g1_snapshot, 1, 1);
    let mut view = FCounts::default();
    let g1_responses =
        perf07f::verify_view(&g1_snapshot, &schema, perf07f::ViewCase::G1, 1, &mut view);
    perf07f::assert_view_counts(perf07f::ViewCase::G1, &view);
    merge(&mut total, &view);
    // The saved G1 V01 token is replayed against G2 below.
    let saved_token = g1_responses[0]
        .next_cursor
        .clone()
        .expect("G1 V01 continuation token");

    // Phase 2: apply the fixed G2 mutations and commit a second segment.
    drop(g1_snapshot);
    let mut writer = g1_index.writer().expect("writer");
    writer
        .delete_keys_for_retention(
            &[127u64, 128, 255, 256]
                .iter()
                .map(|i| DocumentKey::new(format!("doc-{i:04}")).expect("key"))
                .collect::<Vec<_>>(),
            "perf07f-i01",
        )
        .expect("delete four");
    writer
        .apply(MutationRequest::upsert(perf07f::document_other_zero()))
        .expect("upsert doc-0000");
    writer
        .insert(perf07f::document_257())
        .expect("insert doc-0257");
    let g2 = writer.commit().expect("commit g2");
    assert_eq!(
        (g2.generation, g2.documents, g2.segments_added, g2.no_op),
        (2, 2, 1, false)
    );
    drop(writer);
    drop(g1_index);

    let g2_index = reopen("g2");
    let g2_snapshot = g2_index.snapshot();
    perf07f::assert_visibility(&g2_snapshot, 2, 2, 259, 254);
    let g2_objects = perf07e_i01_immutable_objects(&root, &g2_snapshot, 2, 2);
    // The stale G1 token is rejected before the G2 bundle.
    let mut view = FCounts::default();
    perf07f::expect_stale_token(&g2_snapshot, &schema, saved_token, &mut total);
    assert_eq!(total.stale_errors, 1, "exactly one stale-PIT rejection");
    perf07f::verify_view(&g2_snapshot, &schema, perf07f::ViewCase::G2, 2, &mut view);
    perf07f::assert_view_counts(perf07f::ViewCase::G2, &view);
    merge(&mut total, &view);
    drop(g2_snapshot);
    drop(g2_index);

    // Phase 3: real local compaction to G3, then an ordinary no-op commit.
    let directory: Arc<dyn Directory> =
        Arc::new(FsDirectory::open(temp.path()).expect("compact directory"));
    let compact_index =
        Index::open_existing(Arc::clone(&directory), schema.clone(), registry.clone())
            .expect("reopen");
    let mut writer = compact_index.writer().expect("writer");
    let merged = writer.compact().expect("compact");
    assert_eq!(
        (
            merged.generation,
            merged.documents,
            merged.segments_merged,
            merged.no_op
        ),
        (3, 254, 2, false),
        "compaction merges the two segments into one"
    );
    let noop = writer.commit().expect("no-op commit after compact");
    assert_eq!(
        (
            noop.generation,
            noop.documents,
            noop.segments_added,
            noop.no_op
        ),
        (3, 0, 0, true)
    );
    drop(writer);
    drop(compact_index);

    let compacted = reopen("compacted");
    let compacted_snapshot = compacted.snapshot();
    perf07f::assert_visibility(&compacted_snapshot, 3, 1, 254, 254);
    let mut view = FCounts::default();
    perf07f::verify_view(
        &compacted_snapshot,
        &schema,
        perf07f::ViewCase::G2,
        3,
        &mut view,
    );
    perf07f::assert_view_counts(perf07f::ViewCase::G2, &view);
    merge(&mut total, &view);
    drop(compacted_snapshot);
    drop(compacted);

    // Original immutable objects are unchanged by mutation and compaction.
    assert_eq!((g1_objects.len(), g2_objects.len()), (2, 3));
    for (object_key, bytes) in g1_objects.iter().chain(g2_objects.iter()) {
        assert_eq!(
            std::fs::read(root.join(object_key)).expect("re-read original persisted object"),
            *bytes,
            "original {object_key} stays byte-identical"
        );
    }

    // Phase 4: the held G1 PIT still answers exactly as in phase 1 (this replay
    // is the fourth fixed view).
    let held = pit.snapshot();
    perf07f::assert_visibility(held, 1, 1, 257, 257);
    let mut view = FCounts::default();
    let held_responses = perf07f::verify_view(held, &schema, perf07f::ViewCase::G1, 1, &mut view);
    assert_eq!(
        held_responses, g1_responses,
        "every held-G1 response and token is unchanged"
    );
    perf07f::assert_view_counts(perf07f::ViewCase::G1, &view);
    merge(&mut total, &view);
    drop(pit);

    // The frozen lifecycle counters.
    assert_eq!(
        (
            total.successful_searches,
            total.hit_checks,
            total.token_checks,
            total.capability_errors,
            total.stale_errors
        ),
        (48, 1260, 32, 4, 1),
        "PERF-07-F I01 fixed lifecycle counters"
    );

    drop(directory);
    std::fs::remove_dir_all(&root).expect("remove the I01 task root after every owner");
    assert!(!root.exists(), "I01 task root removed");
    drop(temp);
    println!(
        "PERF07F_I01_PASS successes={} hit_checks={} token_checks={} capability_errors={} stale_errors={}",
        total.successful_searches,
        total.hit_checks,
        total.token_checks,
        total.capability_errors,
        total.stale_errors
    );
}

// ---------------------------------------------------------------------------
// PERF-07-H I01 — real filesystem sort-bound lifecycle
// ---------------------------------------------------------------------------

#[path = "common/perf07h.rs"]
mod perf07h;

use perf07h::HCounts;

#[test]
fn perf07h_i01_real_fs_sort_bound_lifecycle() {
    let temp = TempDir::new("perf07h-i01");
    let root = temp.path().to_path_buf();
    assert!(root.exists(), "task-owned fresh root");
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

    // 1. Write G1 and commit.
    {
        let index = Index::create_with_limits(
            Arc::new(FsDirectory::open(temp.path()).expect("fs")),
            schema.clone(),
            registry.clone(),
            limits.clone(),
        )
        .expect("create");
        let mut writer = index.writer().expect("writer");
        for i in 0..512u64 {
            writer.insert(perf07h::document(i)).expect("insert");
        }
        let g1 = writer.commit().expect("commit g1");
        assert_eq!(
            (g1.generation, g1.documents, g1.segments_added, g1.no_op),
            (1, 512, 1, false)
        );
    }
    // 2. Reopen from disk and pin the actual G1 point-in-time view.
    let reopen = |tag: &str| {
        Index::open_with_limits(
            Arc::new(FsDirectory::open(temp.path()).expect(tag)),
            schema.clone(),
            registry.clone(),
            limits.clone(),
        )
        .unwrap_or_else(|error| panic!("{tag}: {error:?}"))
    };
    let g1_index = reopen("g1");
    let pit = g1_index.pin().expect("pin g1");
    let g1_snapshot = Arc::clone(pit.snapshot());
    perf07h::assert_visibility(&g1_snapshot, 1, 1, 512, 512);
    let g1_objects = perf07e_i01_immutable_objects(&root, &g1_snapshot, 1, 1);
    // 3. G1 bundle.
    let mut view = HCounts::default();
    let g1_responses =
        perf07h::verify_view(&g1_snapshot, &schema, perf07h::ViewCase::G1, 1, &mut view);
    perf07h::assert_view_counts(&view);
    merge(&mut total, &view);
    let saved_token = g1_responses[2].next_cursor.clone().expect("G1 V03 token");

    // 4. Exact mutation schedule and G2 commit.
    let mut writer = g1_index.writer().expect("writer");
    writer
        .delete_keys_for_retention(
            &[0u64, 1, 127, 128, 256, 383, 511]
                .iter()
                .map(|i| DocumentKey::new(format!("doc-{i:04}")).expect("key"))
                .collect::<Vec<_>>(),
            "perf07h-i01",
        )
        .expect("delete seven");
    writer
        .apply(quervant_core::contract::document::MutationRequest::upsert(
            perf07h::document_other_20(),
        ))
        .expect("upsert doc-0020");
    writer
        .insert(perf07h::document_512())
        .expect("insert doc-0512");
    let g2 = writer.commit().expect("commit g2");
    assert_eq!(
        (g2.generation, g2.documents, g2.segments_added, g2.no_op),
        (2, 2, 1, false)
    );
    drop(writer);
    drop(g1_index);
    let g2_index = reopen("g2");
    let g2_snapshot = g2_index.snapshot();
    perf07h::assert_visibility(&g2_snapshot, 2, 2, 514, 506);
    let g2_objects = perf07e_i01_immutable_objects(&root, &g2_snapshot, 2, 2);
    // 5. Stale G1 token on G2.
    let mut view = HCounts::default();
    perf07h::expect_stale_token(&g2_snapshot, &schema, saved_token, &mut total);
    // 6. G2 bundle, compaction, no-op commit.
    perf07h::verify_view(&g2_snapshot, &schema, perf07h::ViewCase::G2, 2, &mut view);
    perf07h::assert_view_counts(&view);
    merge(&mut total, &view);
    drop(g2_snapshot);
    let directory: Arc<dyn Directory> = Arc::new(FsDirectory::open(temp.path()).expect("compact"));
    let compact_index = Index::open_with_limits(
        Arc::clone(&directory),
        schema.clone(),
        registry.clone(),
        limits.clone(),
    )
    .expect("reopen compact");
    let mut writer = compact_index.writer().expect("writer");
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
    let noop = writer.commit().expect("no-op");
    assert_eq!(
        (
            noop.generation,
            noop.documents,
            noop.segments_added,
            noop.no_op
        ),
        (3, 0, 0, true)
    );
    drop(writer);
    drop(compact_index);
    drop(g2_index);
    let compacted = reopen("compacted");
    let compacted_snapshot = compacted.snapshot();
    perf07h::assert_visibility(&compacted_snapshot, 3, 1, 506, 506);
    let mut view = HCounts::default();
    perf07h::verify_view(
        &compacted_snapshot,
        &schema,
        perf07h::ViewCase::G2,
        3,
        &mut view,
    );
    perf07h::assert_view_counts(&view);
    merge(&mut total, &view);
    perf07h::verify_compacted_probe(&compacted_snapshot, &schema, 3);
    drop(compacted_snapshot);
    drop(compacted);
    // 7. Original immutable objects unchanged.
    assert_eq!((g1_objects.len(), g2_objects.len()), (2, 3));
    for (object_key, bytes) in g1_objects.iter().chain(g2_objects.iter()) {
        assert_eq!(
            std::fs::read(root.join(object_key)).expect("re-read object"),
            *bytes,
            "original {object_key} stays byte-identical"
        );
    }
    // 8. Held G1 replay equals the original vector.
    let held = pit.snapshot();
    perf07h::assert_visibility(held, 1, 1, 512, 512);
    let mut view = HCounts::default();
    let held_responses = perf07h::verify_view(held, &schema, perf07h::ViewCase::G1, 1, &mut view);
    assert_eq!(held_responses, g1_responses, "held G1 vector unchanged");
    perf07h::assert_view_counts(&view);
    merge(&mut total, &view);
    drop(pit);
    perf07h::assert_bundle_counts(&total);
    // 9. Exact task-owned cleanup.
    drop(directory);
    std::fs::remove_dir_all(&root).expect("remove I01 root");
    assert!(!root.exists(), "I01 task root removed");
    drop(temp);
    println!(
        "PERF07H_I01_PASS successes={} hit_checks={} token_checks={} stale_errors={} root_removed=true",
        total.successful_searches, total.hit_checks, total.token_checks, total.stale_errors
    );
}
