//! PR15D benchmark-only Quervant adapter.
//!
//! This binary uses **public** `quervant-core` APIs only: `FsDirectory`,
//! `Index`, `IndexWriter::commit`, `Index::open_existing`, and
//! `UnifiedSearcher`. It never touches production source, private modules or
//! `MemoryDirectory`/RustFS.
//!
//! Protocol: one UTF-8 JSON request per stdin line, one JSON response per stdout
//! line. `engine_ns` is measured with `std::time::Instant` around the named
//! public engine operation only; process start, index open, TSV parsing, oracle
//! work and JSON serialization are outside the timer. On the FIRST query after
//! opening a reader, `index_open_ns` separately times index/reader initialization
//! and is not included in `engine_ns`.

use std::fs;
use std::io::{self, BufRead, Write};
use std::path::Path;
use std::sync::Arc;
use std::time::Instant;

use quervant_core::analysis::{AnalyzerRegistry, CancellationFlag};
use quervant_core::contract::budget::Budgets;
use quervant_core::contract::document::{Cardinality, Document, DocumentKey, FieldValues};
use quervant_core::contract::query::Query;
use quervant_core::contract::result::{Projection, Sort, SortDirection, SortField, TopK};
use quervant_core::contract::schema::{FieldDefinition, FieldOptions, Schema};
use quervant_core::contract::value::{FieldType, FieldValue};
use quervant_core::index::{Index, IndexLimits, ReaderSnapshot};
use quervant_core::search::{SearchLimits, UnifiedRequest, UnifiedSearcher};
use quervant_core::storage::{Directory, FsDirectory};
use serde_json::{Value, json};

const SCHEMA: &str = "pr15d-adapter-v1";
const ENGINE: &str = "quervant";
/// Kept in lockstep with `crates/quervant-core/Cargo.toml`. The authoritative
/// identity remains the recorded source SHA and lockfile hash.
const ENGINE_VERSION: &str = "quervant-core 0.1.0";
const ANALYZER: &str = "keyword-exact";
const HEADER: &str = "doc_id\tkey\tgroup\tbody\tpayload";

#[derive(Debug)]
struct AdapterError {
    kind: &'static str,
    message: String,
}

impl AdapterError {
    fn new(kind: &'static str, message: impl Into<String>) -> Self {
        Self {
            kind,
            message: message.into(),
        }
    }
}

impl std::fmt::Display for AdapterError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "{}: {}", self.kind, self.message)
    }
}

fn schema() -> Schema {
    Schema::new(
        vec![
            // Sortable exact identifier: indexed + stored + columnar.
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
            // Stored only: the mandatory lane never searches body or payload.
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
    .expect("frozen adapter schema")
}

fn registry() -> AnalyzerRegistry {
    AnalyzerRegistry::builtin()
}

/// Benchmark-only bounded resource policy. The production defaults cap
/// uncommitted pending documents at 10,000, which is below the frozen 100,000
/// row workload. This raises only operational resource limits; query, term,
/// ordering and scoring semantics are unchanged.
fn benchmark_limits() -> IndexLimits {
    const MAX_BENCHMARK_DOCS: u64 = 1_000_000;
    IndexLimits::new()
        .with_max_pending_docs(MAX_BENCHMARK_DOCS)
        .with_max_pending_bytes(512 * 1024 * 1024)
        .with_max_replay_entries(MAX_BENCHMARK_DOCS)
        .with_max_replay_bytes(512 * 1024 * 1024)
}

fn parse_tsv(path: &Path) -> Result<Vec<Document>, AdapterError> {
    let text = fs::read_to_string(path)
        .map_err(|error| AdapterError::new("corpus_unreadable", error.to_string()))?;
    let mut lines = text.split('\n');
    match lines.next() {
        Some(header) if header == HEADER => {}
        _ => {
            return Err(AdapterError::new("corpus_header", "unexpected TSV header"));
        }
    }
    let mut documents = Vec::new();
    let mut previous: Option<String> = None;
    for (offset, line) in lines.enumerate() {
        if line.is_empty() {
            continue;
        }
        let columns: Vec<&str> = line.split('\t').collect();
        if columns.len() != 5 {
            return Err(AdapterError::new(
                "corpus_row",
                format!("line {}: expected 5 columns", offset + 2),
            ));
        }
        let doc_id = columns[0];
        if previous.as_deref().is_some_and(|value| doc_id <= value) {
            return Err(AdapterError::new(
                "corpus_order",
                format!("line {}: doc_id not strictly increasing", offset + 2),
            ));
        }
        previous = Some(doc_id.to_owned());
        let key = DocumentKey::new(doc_id)
            .map_err(|error| AdapterError::new("corpus_key", error.to_string()))?;
        let mut document = Document::new(key);
        for (name, value) in [
            ("doc_id", columns[0]),
            ("key", columns[1]),
            ("group", columns[2]),
            ("body", columns[3]),
            ("payload", columns[4]),
        ] {
            document
                .insert(
                    name,
                    FieldValues::Single(FieldValue::Keyword(value.to_owned())),
                )
                .map_err(|error| AdapterError::new("corpus_field", error.to_string()))?;
        }
        documents.push(document);
    }
    Ok(documents)
}

fn directory_bytes(path: &Path) -> Result<u64, AdapterError> {
    let mut total = 0u64;
    let mut stack = vec![path.to_path_buf()];
    while let Some(current) = stack.pop() {
        let entries = fs::read_dir(&current)
            .map_err(|error| AdapterError::new("index_unreadable", error.to_string()))?;
        for entry in entries {
            let entry =
                entry.map_err(|error| AdapterError::new("index_unreadable", error.to_string()))?;
            let metadata = entry
                .metadata()
                .map_err(|error| AdapterError::new("index_unreadable", error.to_string()))?;
            if metadata.is_dir() {
                stack.push(entry.path());
            } else if metadata.is_file() {
                total += metadata.len();
            }
        }
    }
    Ok(total)
}

fn handle_build(request: &Value) -> Result<Value, AdapterError> {
    let corpus_path = request
        .get("corpus_path")
        .and_then(Value::as_str)
        .ok_or_else(|| AdapterError::new("request", "build requires corpus_path"))?;
    let index_dir = request
        .get("index_dir")
        .and_then(Value::as_str)
        .ok_or_else(|| AdapterError::new("request", "build requires index_dir"))?;

    // Parse the complete corpus and resolve all documents before the timer.
    let documents = parse_tsv(Path::new(corpus_path))?;
    let expected = documents.len();

    let directory: Arc<dyn Directory> = Arc::new(
        FsDirectory::open(index_dir)
            .map_err(|error| AdapterError::new("index_create", error.to_string()))?,
    );
    let index = Index::create_with_limits(
        Arc::clone(&directory),
        schema(),
        registry(),
        benchmark_limits(),
    )
    .map_err(|error| AdapterError::new("index_create", error.to_string()))?;
    let mut writer = index
        .writer()
        .map_err(|error| AdapterError::new("writer", error.to_string()))?;

    let insert_started = Instant::now();
    for document in documents {
        writer
            .insert(document)
            .map_err(|error| AdapterError::new("insert", error.to_string()))?;
    }
    let index_ns = insert_started.elapsed().as_nanos();

    let commit_started = Instant::now();
    let commit = writer
        .commit()
        .map_err(|error| AdapterError::new("commit", error.to_string()))?;
    let commit_ns = commit_started.elapsed().as_nanos();
    writer
        .close()
        .map_err(|error| AdapterError::new("writer_close", error.to_string()))?;

    let reopen_started = Instant::now();
    let reopened = Index::open_with_limits(
        Arc::clone(&directory),
        schema(),
        registry(),
        benchmark_limits(),
    )
    .map_err(|error| AdapterError::new("reopen", error.to_string()))?;
    let snapshot = reopened.snapshot();
    let reopen_ns = reopen_started.elapsed().as_nanos();

    let verified = snapshot.document_count();
    if verified != expected as u64 || commit.documents != expected as u64 {
        return Err(AdapterError::new(
            "verification",
            format!(
                "reopened {verified} documents, commit {} and parsed {expected}",
                commit.documents
            ),
        ));
    }
    let index_bytes = directory_bytes(Path::new(index_dir))?;

    Ok(json!({
        "documents_indexed": expected,
        "documents_verified": verified,
        "index_ns": positive(index_ns, "index_ns")?,
        "commit_ns": positive(commit_ns, "commit_ns")?,
        "reopen_ns": positive(reopen_ns, "reopen_ns")?,
        "index_bytes": index_bytes,
        "segment_count": snapshot.segment_count(),
    }))
}

fn positive(value: u128, field: &'static str) -> Result<u64, AdapterError> {
    if value == 0 || value > u128::from(u64::MAX) {
        return Err(AdapterError::new(
            "duration",
            format!("{field} is not a positive integer nanosecond count"),
        ));
    }
    Ok(value as u64)
}

fn projected_doc_id(hit: &quervant_core::search::ProjectedHit) -> Option<String> {
    for (name, values) in &hit.fields {
        if name == "doc_id" {
            if let Some(FieldValue::Keyword(value)) = values.values().next() {
                return Some(value.clone());
            }
        }
    }
    None
}

fn search(
    snapshot: &ReaderSnapshot,
    field: &str,
    term: &str,
    k: usize,
) -> Result<(Vec<String>, u64, u64), AdapterError> {
    let request = UnifiedRequest {
        query: Query::Term {
            field: field.to_owned(),
            value: FieldValue::Keyword(term.to_owned()),
        },
        sort: Sort::new(vec![SortField::new("doc_id", SortDirection::Asc)]),
        top_k: TopK::new(k).map_err(|error| AdapterError::new("request", error.to_string()))?,
        projection: Projection::Fields(vec!["doc_id".to_owned()]),
        after: None,
        demand: quervant_core::contract::result::QueryDemand::Legacy,
    };
    let adapter_schema = schema();
    let adapter_registry = registry();
    let searcher = UnifiedSearcher::new(
        snapshot,
        &adapter_schema,
        &adapter_registry,
        SearchLimits::default(),
    );

    let started = Instant::now();
    let response = searcher
        .search(&request, &Budgets::new(), &CancellationFlag::new())
        .map_err(|error| AdapterError::new("search", error.to_string()))?;

    let mut doc_ids = Vec::with_capacity(response.hits.len());
    for hit in &response.hits {
        let doc_id = projected_doc_id(hit).ok_or_else(|| {
            AdapterError::new("projection", "hit is missing the projected doc_id")
        })?;
        if doc_id != hit.key.as_str() {
            return Err(AdapterError::new(
                "projection",
                "projected doc_id differs from the logical document key",
            ));
        }
        doc_ids.push(doc_id);
    }
    // The measured engine operation is the search plus materialising every
    // returned doc_id into an owned collection, matching the Tantivy and Lucene
    // adapters. Ordering and count sanity checks below stay outside the timer.
    let engine_ns = positive(started.elapsed().as_nanos(), "engine_ns")?;
    let sorted = doc_ids.windows(2).all(|pair| pair[0] < pair[1]);
    if !sorted {
        return Err(AdapterError::new(
            "ordering",
            "engine returned doc_ids outside ascending order",
        ));
    }
    Ok((doc_ids, response.total_hits, engine_ns))
}

fn handle_query(snapshot: &ReaderSnapshot, request: &Value) -> Result<Value, AdapterError> {
    let field = request
        .get("field")
        .and_then(Value::as_str)
        .ok_or_else(|| AdapterError::new("request", "query requires field"))?;
    if field != "key" && field != "group" {
        return Err(AdapterError::new(
            "request",
            "mandatory lane only searches key/group",
        ));
    }
    let term = request
        .get("term")
        .and_then(Value::as_str)
        .ok_or_else(|| AdapterError::new("request", "query requires term"))?;
    let k = request
        .get("k")
        .and_then(Value::as_u64)
        .ok_or_else(|| AdapterError::new("request", "query requires positive k"))?;
    let k = usize::try_from(k).map_err(|error| AdapterError::new("request", error.to_string()))?;
    if k == 0 {
        return Err(AdapterError::new("request", "k must be positive"));
    }
    let (doc_ids, total_hits, engine_ns) = search(snapshot, field, term, k)?;
    Ok(json!({
        "doc_ids": doc_ids,
        "total_hits": total_hits,
        "engine_ns": engine_ns,
    }))
}

/// One query session: the state an adapter process holds while it serves queries
/// against a single committed generation.
///
/// It owns exactly **one** [`ReaderSnapshot`] and reuses it for every query, so the
/// snapshot's metadata-cache slots survive for the whole session. A fresh adapter
/// process (which is what `process_cold` samples use) gets its own session and
/// therefore its own snapshot. The snapshot is dropped when the session ends.
struct QuerySession {
    snapshot: Arc<ReaderSnapshot>,
}

impl QuerySession {
    /// Open the committed generation once and take exactly one snapshot.
    fn open(index_dir: &str) -> Result<Self, AdapterError> {
        let opened_index = Index::open_with_limits(
            Arc::new(
                FsDirectory::open(index_dir)
                    .map_err(|error| AdapterError::new("index_open", error.to_string()))?,
            ),
            schema(),
            registry(),
            benchmark_limits(),
        )
        .map_err(|error| AdapterError::new("index_open", error.to_string()))?;
        let snapshot = opened_index.snapshot();
        record_snapshot_acquisition();
        Ok(Self { snapshot })
    }

    /// Answer one exact-term query against the session snapshot.
    fn query(&self, request: &Value) -> Result<Value, AdapterError> {
        handle_query(self.snapshot.as_ref(), request)
    }

    /// The session snapshot, exposed for deterministic behavioural tests.
    #[cfg(test)]
    fn snapshot(&self) -> &Arc<ReaderSnapshot> {
        &self.snapshot
    }
}

/// Per-thread acquisition counter. It is thread-local so that parallel tests
/// cannot observe each other's sessions; production builds have no counter.
#[cfg(test)]
thread_local! {
    static SNAPSHOT_ACQUISITIONS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[cfg(test)]
fn record_snapshot_acquisition() {
    SNAPSHOT_ACQUISITIONS.with(|count| count.set(count.get() + 1));
}

#[cfg(not(test))]
#[inline]
fn record_snapshot_acquisition() {}

/// Open the session only when needed, returning the opening duration on its
/// first successful query. Query-only engine_ns remains independently timed.
fn handle_session_query(
    session: &mut Option<QuerySession>,
    index_dir: &str,
    request: &Value,
) -> Result<Value, AdapterError> {
    let opened_ns = if session.is_none() {
        let started = Instant::now();
        *session = Some(QuerySession::open(index_dir)?);
        Some(positive(started.elapsed().as_nanos(), "index_open_ns")?)
    } else {
        None
    };
    let mut response = session
        .as_ref()
        .expect("session was opened")
        .query(request)?;
    if let Some(duration) = opened_ns {
        response
            .as_object_mut()
            .expect("query response is a JSON object")
            .insert("index_open_ns".to_owned(), json!(duration));
    }
    Ok(response)
}

fn response(request_id: &str, status: &str, mut body: Value) -> Value {
    let object = body
        .as_object_mut()
        .expect("response body must be an object");
    object.insert("schema".into(), json!(SCHEMA));
    object.insert("engine".into(), json!(ENGINE));
    object.insert("request_id".into(), json!(request_id));
    object.insert("status".into(), json!(status));
    body
}

fn main() {
    if let Err(error) = run() {
        eprintln!("pr15d-quervant-adapter: {error}");
        std::process::exit(2);
    }
}

fn run() -> Result<(), AdapterError> {
    let mut index_dir: Option<String> = None;
    let mut arguments = std::env::args().skip(1);
    while let Some(argument) = arguments.next() {
        match argument.as_str() {
            "--index-dir" => {
                index_dir = arguments.next();
                if index_dir.is_none() {
                    return Err(AdapterError::new("cli", "--index-dir requires a value"));
                }
            }
            other => {
                return Err(AdapterError::new(
                    "cli",
                    format!("unknown argument: {other}"),
                ));
            }
        }
    }

    // One query session per process: one reader snapshot per committed
    // generation, reused by every query. This matches the Tantivy reader and the
    // Lucene searcher; building a fresh snapshot per request would add untimed
    // work the other engines do not perform and would make warm lanes incomparable.
    let mut session: Option<QuerySession> = None;
    let mut active_index_dir = index_dir.clone();
    let stdin = io::stdin();
    let mut stdout = io::stdout();
    for line in stdin.lock().lines() {
        let line = line.map_err(|error| AdapterError::new("protocol", error.to_string()))?;
        if line.trim().is_empty() {
            continue;
        }
        let request: Value = serde_json::from_str(&line).map_err(|error| {
            // Malformed JSON is a terminal protocol failure; never a zero-hit success.
            AdapterError::new("protocol", format!("malformed request JSON: {error}"))
        })?;
        let request_id = request
            .get("request_id")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned();
        let op = request.get("op").and_then(Value::as_str).unwrap_or("");

        let result: Result<Value, AdapterError> = match op {
            "build" => {
                let result = handle_build(&request);
                if result.is_ok() {
                    if let Some(dir) = request.get("index_dir").and_then(Value::as_str) {
                        active_index_dir = Some(dir.to_owned());
                    }
                    // A successful build publishes a new committed generation, so a
                    // session opened against an earlier generation must be discarded.
                    session = None;
                }
                result
            }
            "query" => {
                let path = active_index_dir.as_deref().ok_or_else(|| {
                    AdapterError::new("request", "query mode requires --index-dir")
                })?;
                handle_session_query(&mut session, path, &request)
            }
            "metadata" => Ok(json!({
                "engine_version": ENGINE_VERSION,
                "adapter_version": env!("CARGO_PKG_VERSION"),
                "analyzer": ANALYZER,
                "schema": schema().field_count(),
                "index_backend": "FsDirectory",
            })),
            "shutdown" => {
                let reply = response(&request_id, "ok", json!({}));
                writeln!(stdout, "{reply}")
                    .map_err(|error| AdapterError::new("protocol", error.to_string()))?;
                stdout
                    .flush()
                    .map_err(|error| AdapterError::new("protocol", error.to_string()))?;
                return Ok(());
            }
            other => Err(AdapterError::new("request", format!("unknown op: {other}"))),
        };

        let reply = match result {
            Ok(body) => response(&request_id, "ok", body),
            Err(error) => response(
                &request_id,
                "error",
                json!({"error": {"kind": error.kind, "message": error.message}}),
            ),
        };
        writeln!(stdout, "{reply}")
            .map_err(|error| AdapterError::new("protocol", error.to_string()))?;
        stdout
            .flush()
            .map_err(|error| AdapterError::new("protocol", error.to_string()))?;
        if reply.get("status").and_then(Value::as_str) == Some("error") {
            std::process::exit(1);
        }
    }
    Ok(())
}

#[cfg(test)]
mod session_tests {
    use super::*;
    use std::path::PathBuf;
    use std::sync::Weak;

    struct Fixture {
        root: PathBuf,
        index_dir: PathBuf,
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.root);
        }
    }

    fn fixture(tag: &str) -> Fixture {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock")
            .as_nanos();
        let root = std::env::temp_dir().join(format!(
            "pr15d-quervant-{}-{tag}-{nanos}",
            std::process::id()
        ));
        fs::create_dir_all(&root).expect("fixture root");
        let corpus = root.join("corpus.tsv");
        let mut text = String::from(HEADER);
        text.push('\n');
        for index in 0..64usize {
            let key = if index == 0 {
                "singleton"
            } else if index % 2 == 0 {
                "common"
            } else {
                "other"
            };
            let group = if index % 8 == 0 {
                "medium"
            } else {
                "different"
            };
            let body = if index % 2 == 0 {
                "alpha beta"
            } else {
                "gamma delta"
            };
            text.push_str(&format!(
                "d{index:08}\t{key}\t{group}\t{body}\tpayload-{index:08}\n"
            ));
        }
        fs::write(&corpus, text).expect("fixture corpus");
        let index_dir = root.join("index");
        handle_build(&json!({
            "request_id": "build",
            "op": "build",
            "corpus_path": corpus.to_string_lossy(),
            "index_dir": index_dir.to_string_lossy(),
        }))
        .expect("fixture index builds");
        Fixture { root, index_dir }
    }

    fn query_request(term: &str, k: u64) -> Value {
        json!({
            "request_id": "q",
            "op": "query",
            "field": "key",
            "term": term,
            "k": k,
            "mode": "warm",
        })
    }

    fn open(fixture: &Fixture) -> QuerySession {
        QuerySession::open(fixture.index_dir.to_str().expect("utf-8 path")).expect("session opens")
    }

    fn reset_acquisitions() {
        SNAPSHOT_ACQUISITIONS.with(|count| count.set(0));
    }

    fn acquisitions() -> usize {
        SNAPSHOT_ACQUISITIONS.with(std::cell::Cell::get)
    }

    #[test]
    fn first_query_reports_index_open_separately_and_later_queries_do_not() {
        let fixture = fixture("open-timing");
        let path = fixture.index_dir.to_str().expect("utf-8");
        let request = query_request("common", 10);
        let mut session = None;
        let first = handle_session_query(&mut session, path, &request).expect("first query");
        assert!(first["index_open_ns"].as_u64().is_some_and(|n| n > 0));
        assert!(first["engine_ns"].as_u64().is_some_and(|n| n > 0));
        let second = handle_session_query(&mut session, path, &request).expect("second query");
        assert!(second.get("index_open_ns").is_none());
        assert_eq!(first["doc_ids"], second["doc_ids"]);
        session = None;
        let reopened = handle_session_query(&mut session, path, &request).expect("reopened");
        assert!(reopened["index_open_ns"].as_u64().is_some_and(|n| n > 0));
    }

    #[test]
    fn query_session_constructs_exactly_one_snapshot_for_the_whole_session() {
        let fixture = fixture("one");
        reset_acquisitions();
        let session = open(&fixture);
        for _ in 0..10 {
            session.query(&query_request("common", 10)).expect("query");
        }
        assert_eq!(
            acquisitions(),
            1,
            "a query session must construct exactly one ReaderSnapshot"
        );
    }

    #[test]
    fn warm_queries_reuse_one_snapshot_instance_and_its_cache_slots() {
        let fixture = fixture("reuse");
        let session = open(&fixture);
        let before = Arc::as_ptr(session.snapshot());
        for _ in 0..5 {
            session.query(&query_request("common", 10)).expect("query");
        }
        let after = Arc::as_ptr(session.snapshot());
        assert_eq!(
            before, after,
            "every warm query must reuse the same snapshot object"
        );
        // One session owns one snapshot: the same object, hence the same
        // metadata-cache slots, with no per-query duplicate.
        assert_eq!(Arc::strong_count(session.snapshot()), 1);
    }

    #[test]
    fn separate_sessions_get_independent_snapshots() {
        let fixture = fixture("cold");
        reset_acquisitions();
        let warm = open(&fixture);
        let cold = open(&fixture);
        assert!(
            !Arc::ptr_eq(warm.snapshot(), cold.snapshot()),
            "each adapter process must get its own snapshot"
        );
        assert_eq!(acquisitions(), 2);
    }

    #[test]
    fn snapshot_lifetime_ends_with_the_query_session() {
        let fixture = fixture("lifetime");
        let weak: Weak<ReaderSnapshot>;
        {
            let session = open(&fixture);
            session.query(&query_request("common", 10)).expect("query");
            weak = Arc::downgrade(session.snapshot());
            assert!(
                weak.upgrade().is_some(),
                "snapshot must live during the session"
            );
        }
        assert!(
            weak.upgrade().is_none(),
            "snapshot must not outlive the query session"
        );
    }

    #[test]
    fn reused_snapshot_returns_identical_results() {
        let fixture = fixture("identical");
        let session = open(&fixture);
        let first = session.query(&query_request("common", 10)).expect("query");
        for _ in 0..3 {
            let again = session.query(&query_request("common", 10)).expect("query");
            assert_eq!(again["doc_ids"], first["doc_ids"]);
            assert_eq!(again["total_hits"], first["total_hits"]);
        }
        // 0..64 has 32 even indices, but index 0 is the "singleton" row.
        assert_eq!(first["total_hits"], 31);
    }
}
