//! D04-F external publication preparation acceptance.
//!
//! Service-free cases exercise the real `IndexWriter`, immutable segment and
//! manifest codecs, `FsDirectory`, the verified segment cache and a thin
//! operation-recording/fault-injecting `ObjectStore` wrapper over the
//! deterministic `FakeObjectStore`. The wrapper only delays or corrupts
//! external I/O; it never fakes indexing, codecs or decoding.
//!
//! Expected document keys, literal remote key strings and raw pointer bytes are
//! independent oracles: they are derived from the fixture input and the
//! documented addressing convention, never by calling the writer or verifier
//! under test.
//!
//! Real RustFS cases are `#[ignore]`d and require the documented environment; a
//! skipped run is not provider acceptance evidence.

use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll, Waker};

use quervant_core::analysis::{AnalyzerRegistry, CancellationFlag};
use quervant_core::contract::budget::Budgets;
use quervant_core::contract::document::{
    Cardinality, Document, DocumentKey, FieldValues, IdempotencyKey, MutationRequest,
};
use quervant_core::contract::mutation::{
    DocumentPatch, MutationAction, MutationBatch, MutationCommand, MutationTarget, PatchOperation,
    QueryMutationSelector,
};
use quervant_core::contract::query::Query;
use quervant_core::contract::result::TopK;
use quervant_core::contract::schema::{FieldDefinition, FieldOptions, Schema};
use quervant_core::contract::value::{FieldType, FieldValue};
use quervant_core::index::{
    CURRENT_MAX_BYTES, IndexError, IndexLimits, ReaderSnapshot, segment_key_for_hex,
};
use quervant_core::remote::{
    ExternalGenerationReader, ExternalPublicationWriter, PreparationOutcome, PreparedGeneration,
    RemoteBaseGeneration, RemoteConfig, RemoteGeneration, RemoteIndex, RemoteKeyPrefix,
    RemoteTransferConfig, verify_remote_generation,
};
use quervant_core::search::{LexicalSearcher, SearchLimits};
use quervant_core::segment::{Manifest, SegmentLimits};
use quervant_core::storage::{CacheConfig, StorageError};
use quervant_objectstore::{
    ContentDescriptor, ContentDigest, FakeObjectStore, FaultKind, ObjectKey, ObjectMetadata,
    ObjectStore, ObjectStoreCapabilities, ObjectStoreError, PutOutcome, PutPrecondition,
    TransferLimits,
};

// ---------------------------------------------------------------------------
// Fixtures
// ---------------------------------------------------------------------------

static DIRS: AtomicU64 = AtomicU64::new(0);

fn temp_workspace(name: &str) -> PathBuf {
    let n = DIRS.fetch_add(1, Ordering::SeqCst);
    std::env::temp_dir().join(format!("quervant-d04f-{}-{name}-{n}", std::process::id()))
}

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
        ],
        None,
    )
    .expect("schema")
}

fn document_schema() -> Schema {
    Schema::new(
        vec![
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
    .expect("secondary schema")
}

fn registry() -> AnalyzerRegistry {
    AnalyzerRegistry::builtin()
}

fn document(key: &str, title: &str) -> Document {
    let mut document = Document::new(DocumentKey::new(key).expect("key"));
    document
        .insert(
            "title",
            FieldValues::Single(FieldValue::Text(title.to_owned())),
        )
        .expect("field");
    document
}

fn document_schema_doc(key: &str, body: &str) -> Document {
    let mut document = Document::new(DocumentKey::new(key).expect("key"));
    document
        .insert(
            "body",
            FieldValues::Single(FieldValue::Text(body.to_owned())),
        )
        .expect("field");
    document
}

fn document_key(key: &str) -> DocumentKey {
    DocumentKey::new(key).expect("key")
}

fn transfer_config() -> RemoteTransferConfig {
    RemoteTransferConfig::default()
        .with_range_threshold(256 * 1024)
        .with_chunk_size(32 * 1024)
        .with_max_aggregate_response_bytes(2 * 1024 * 1024)
        .with_max_total_http_requests(64)
        .with_max_concurrent_ranges(16)
        .with_max_concurrent_segment_fills(4)
}

fn config(name: &str) -> RemoteConfig {
    RemoteConfig::new(
        RemoteKeyPrefix::parse(format!("d04f/{name}")).expect("prefix"),
        temp_workspace(name),
    )
    .with_transfer(transfer_config())
}

fn config_with_prefix(prefix: &RemoteKeyPrefix, name: &str) -> RemoteConfig {
    RemoteConfig::new(prefix.clone(), temp_workspace(name)).with_transfer(transfer_config())
}

fn block_on<F: Future>(future: F) -> F::Output {
    futures::executor::block_on(future)
}

fn query(snapshot: &ReaderSnapshot, value: &str) -> Vec<String> {
    let schema = schema();
    let registry = registry();
    let cancel = CancellationFlag::new();
    let mut keys: Vec<String> =
        LexicalSearcher::new(snapshot, &schema, &registry, SearchLimits::default())
            .search(
                &Query::Term {
                    field: "title".to_owned(),
                    value: FieldValue::Text(value.to_owned()),
                },
                TopK::new(20).expect("topk"),
                &Budgets::new(),
                &cancel,
            )
            .expect("search")
            .hits
            .into_iter()
            .map(|hit| hit.key.as_str().to_owned())
            .collect();
    keys.sort();
    keys
}

fn expect_prepared(outcome: PreparationOutcome) -> PreparedGeneration {
    match outcome {
        PreparationOutcome::Prepared(prepared) => prepared,
        PreparationOutcome::NoChange => panic!("expected a prepared candidate, got NoChange"),
    }
}

// ---------------------------------------------------------------------------
// Operation-recording / fault-injecting ObjectStore wrapper
// ---------------------------------------------------------------------------

/// A deterministic poll gate used to stop one external I/O operation at a
/// controlled await.
#[derive(Default)]
struct IoGate {
    entered: AtomicBool,
    released: AtomicBool,
    waker: Mutex<Option<Waker>>,
    observer: Mutex<Option<Waker>>,
}

impl IoGate {
    fn pass(&self) -> impl Future<Output = ()> + Send + '_ {
        std::future::poll_fn(move |cx: &mut Context<'_>| {
            self.entered.store(true, Ordering::SeqCst);
            if let Some(observer) = self
                .observer
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .take()
            {
                observer.wake();
            }
            if self.released.load(Ordering::SeqCst) {
                return Poll::Ready(());
            }
            *self.waker.lock().unwrap_or_else(|p| p.into_inner()) = Some(cx.waker().clone());
            Poll::Pending
        })
    }

    fn entered(&self) -> bool {
        self.entered.load(Ordering::SeqCst)
    }

    fn watch(&self, waker: &Waker) {
        *self.observer.lock().unwrap_or_else(|p| p.into_inner()) = Some(waker.clone());
    }

    fn release(&self) {
        self.released.store(true, Ordering::SeqCst);
        if let Some(waker) = self.waker.lock().unwrap_or_else(|p| p.into_inner()).take() {
            waker.wake();
        }
    }
}

/// Poll `future` until it parks at `gate`, using only wakers: the gate wakes the
/// observer when the awaited operation is entered, and the future's own waker
/// drives any genuinely pending work (such as offloaded filesystem staging).
fn drive_until_gate<F: Future>(future: &mut Pin<Box<F>>, gate: &IoGate) {
    block_on(std::future::poll_fn(|cx: &mut Context<'_>| {
        if gate.entered() {
            return Poll::Ready(());
        }
        gate.watch(cx.waker());
        match future.as_mut().poll(cx) {
            Poll::Ready(_) => panic!("future completed before it reached the gate"),
            Poll::Pending => {
                if gate.entered() {
                    Poll::Ready(())
                } else {
                    Poll::Pending
                }
            }
        }
    }));
}

/// A one-shot read-back fault injected after the real store accepted writes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum GetFault {
    /// Fail the request with a typed backend storage error.
    Fail,
    /// Return the stored bytes minus their final byte.
    Truncate,
}

#[derive(Default)]
struct ProbeStats {
    gets: AtomicU64,
    heads: AtomicU64,
    puts: AtomicU64,
    deletes: AtomicU64,
    get_keys: Mutex<Vec<String>>,
    put_keys: Mutex<Vec<String>>,
}

struct Probe {
    inner: Arc<FakeObjectStore>,
    capabilities: ObjectStoreCapabilities,
    stats: ProbeStats,
    truncate: Mutex<Option<ObjectKey>>,
    gate: Mutex<Option<Arc<IoGate>>>,
    get_gate: Mutex<Option<(String, Arc<IoGate>)>>,
    get_faults: Mutex<Vec<(String, GetFault)>>,
}

impl Probe {
    fn with_capabilities(capabilities: ObjectStoreCapabilities) -> Self {
        Self {
            inner: Arc::new(FakeObjectStore::new(capabilities)),
            capabilities,
            stats: ProbeStats::default(),
            truncate: Mutex::new(None),
            gate: Mutex::new(None),
            get_gate: Mutex::new(None),
            get_faults: Mutex::new(Vec::new()),
        }
    }

    fn fake(&self) -> &FakeObjectStore {
        self.inner.as_ref()
    }

    fn gets(&self) -> u64 {
        self.stats.gets.load(Ordering::SeqCst)
    }

    fn heads(&self) -> u64 {
        self.stats.heads.load(Ordering::SeqCst)
    }

    fn puts(&self) -> u64 {
        self.stats.puts.load(Ordering::SeqCst)
    }

    fn deletes(&self) -> u64 {
        self.stats.deletes.load(Ordering::SeqCst)
    }

    fn get_keys(&self) -> Vec<String> {
        self.stats
            .get_keys
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
    }

    fn put_keys(&self) -> Vec<String> {
        self.stats
            .put_keys
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
    }

    fn reset(&self) {
        self.stats.gets.store(0, Ordering::SeqCst);
        self.stats.heads.store(0, Ordering::SeqCst);
        self.stats.puts.store(0, Ordering::SeqCst);
        self.stats.deletes.store(0, Ordering::SeqCst);
        self.stats
            .get_keys
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clear();
        self.stats
            .put_keys
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clear();
    }

    fn set_truncate(&self, key: Option<ObjectKey>) {
        *self.truncate.lock().unwrap_or_else(|p| p.into_inner()) = key;
    }

    fn set_gate(&self, gate: Arc<IoGate>) {
        *self.gate.lock().unwrap_or_else(|p| p.into_inner()) = Some(gate);
    }

    fn clear_gate(&self) {
        *self.gate.lock().unwrap_or_else(|p| p.into_inner()) = None;
    }

    /// Park any `get` whose physical key contains `needle`.
    fn set_get_gate(&self, needle: &str, gate: Arc<IoGate>) {
        *self.get_gate.lock().unwrap_or_else(|p| p.into_inner()) = Some((needle.to_owned(), gate));
    }

    fn clear_get_gate(&self) {
        *self.get_gate.lock().unwrap_or_else(|p| p.into_inner()) = None;
    }

    /// Inject one read fault on the first `get` whose physical key contains
    /// `needle`; the rule is consumed when it fires.
    fn fault_get(&self, needle: &str, fault: GetFault) {
        self.get_faults
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .push((needle.to_owned(), fault));
    }
}

impl ObjectStore for Probe {
    fn capabilities(&self) -> ObjectStoreCapabilities {
        self.capabilities
    }

    async fn put(
        &self,
        key: &ObjectKey,
        expected: &ContentDescriptor,
        body: &[u8],
        precondition: PutPrecondition,
        limits: &TransferLimits,
    ) -> Result<PutOutcome, ObjectStoreError> {
        self.stats.puts.fetch_add(1, Ordering::SeqCst);
        self.stats
            .put_keys
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .push(key.as_str().to_owned());
        let gate = self.gate.lock().unwrap_or_else(|p| p.into_inner()).clone();
        if let Some(gate) = gate {
            gate.pass().await;
        }
        self.inner
            .put(key, expected, body, precondition, limits)
            .await
    }

    async fn get(
        &self,
        key: &ObjectKey,
        range: Option<quervant_objectstore::ByteRange>,
        limits: &TransferLimits,
    ) -> Result<Vec<u8>, ObjectStoreError> {
        self.stats.gets.fetch_add(1, Ordering::SeqCst);
        self.stats
            .get_keys
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .push(key.as_str().to_owned());
        let physical = key.as_str();
        let gate = {
            let guard = self.get_gate.lock().unwrap_or_else(|p| p.into_inner());
            guard
                .as_ref()
                .filter(|(needle, _)| physical.contains(needle.as_str()))
                .map(|(_, gate)| Arc::clone(gate))
        };
        if let Some(gate) = gate {
            gate.pass().await;
        }
        let fault = {
            let mut guard = self.get_faults.lock().unwrap_or_else(|p| p.into_inner());
            guard
                .iter()
                .position(|(needle, _)| physical.contains(needle.as_str()))
                .map(|index| guard.remove(index).1)
        };
        if fault == Some(GetFault::Fail) {
            return Err(ObjectStoreError::Backend {
                detail: "injected read-back failure".to_owned(),
            });
        }
        let mut bytes = self.inner.get(key, range, limits).await?;
        let truncate = self
            .truncate
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone();
        if (truncate.as_ref() == Some(key) || fault == Some(GetFault::Truncate))
            && !bytes.is_empty()
        {
            bytes.truncate(bytes.len() - 1);
        }
        Ok(bytes)
    }

    async fn head(&self, key: &ObjectKey) -> Result<ObjectMetadata, ObjectStoreError> {
        self.stats.heads.fetch_add(1, Ordering::SeqCst);
        self.inner.head(key).await
    }

    async fn delete(&self, key: &ObjectKey) -> Result<(), ObjectStoreError> {
        self.stats.deletes.fetch_add(1, Ordering::SeqCst);
        self.inner.delete(key).await
    }
}

/// A fake store advertising the qualified remote capability set plus ranges.
fn probe() -> Arc<Probe> {
    Arc::new(Probe::with_capabilities(
        ObjectStoreCapabilities::IMMUTABLE_BASELINE.with_conditional_replace(true),
    ))
}

// ---------------------------------------------------------------------------
// Independent key/object oracles
// ---------------------------------------------------------------------------

fn physical(prefix: &RemoteKeyPrefix, logical: &str) -> ObjectKey {
    prefix.object_key(logical).expect("physical key")
}

/// Literal external manifest key: generation plus manifest digest.
fn literal_manifest_key(generation: u64, digest: ContentDigest) -> String {
    format!(
        "index/manifests/g-{generation:016x}-{}.manifest",
        digest.to_hex()
    )
}

fn literal_state_key(bytes: &[u8]) -> String {
    format!(
        "index/state/{}.state",
        ContentDigest::sha256_v1(bytes).to_hex()
    )
}

fn raw(store: &FakeObjectStore, prefix: &RemoteKeyPrefix, logical: &str) -> Vec<u8> {
    store
        .object(&physical(prefix, logical))
        .unwrap_or_else(|| panic!("missing remote object {logical}"))
}

fn seed(
    store: &FakeObjectStore,
    prefix: &RemoteKeyPrefix,
    logical: &str,
    bytes: &[u8],
) -> ContentDescriptor {
    store.insert_raw(&physical(prefix, logical), bytes)
}

fn exists(store: &FakeObjectStore, prefix: &RemoteKeyPrefix, logical: &str) -> bool {
    store.contains(&physical(prefix, logical))
}

fn decode_manifest(bytes: &[u8]) -> Manifest {
    Manifest::decode(bytes, &SegmentLimits::default()).expect("manifest decodes")
}

fn upload_manifest(
    store: &FakeObjectStore,
    prefix: &RemoteKeyPrefix,
    generation: u64,
    bytes: &[u8],
) -> RemoteGeneration {
    let logical = literal_manifest_key(generation, ContentDigest::sha256_v1(bytes));
    let descriptor = seed(store, prefix, &logical, bytes);
    RemoteGeneration::new(generation, descriptor).expect("remote generation")
}

/// Prepare one generation from an explicit `Empty` base and close the writer.
fn prepare_empty_generation(
    name: &str,
    documents: &[(&str, &str)],
) -> (Arc<Probe>, RemoteConfig, PreparedGeneration) {
    let store = probe();
    let config = config(name);
    let mut writer = block_on(ExternalPublicationWriter::open_from_base(
        Arc::clone(&store),
        config.clone(),
        schema(),
        registry(),
        IndexLimits::default(),
        RemoteBaseGeneration::Empty,
    ))
    .expect("open empty base");
    for (key, title) in documents {
        writer.insert(document(key, title)).expect("insert");
    }
    let prepared = expect_prepared(block_on(writer.prepare_commit()).expect("prepare"));
    writer.close().expect("close");
    (store, config, prepared)
}

fn assert_no_pointer_or_authority_write(store: &Probe, prefix: &RemoteKeyPrefix) {
    let authority = physical(prefix, "authority/CURRENT");
    let current = physical(prefix, "index/CURRENT");
    for key in store.put_keys() {
        assert_ne!(
            key,
            authority.as_str(),
            "external mode wrote authority/CURRENT"
        );
        assert_ne!(key, current.as_str(), "external mode wrote index/CURRENT");
        assert!(
            !key.contains("/authority/"),
            "external mode wrote an authority-prefixed key: {key}"
        );
    }
    assert_eq!(store.deletes(), 0, "external mode must never delete");
    assert_eq!(store.heads(), 0, "external mode must never issue HEAD");
}

/// Recursively collect regular files under `root`.
fn walk_files(root: &Path) -> Vec<PathBuf> {
    let mut files = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(directory) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&directory) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
            } else {
                files.push(path);
            }
        }
    }
    files
}

fn external_workspaces(config: &RemoteConfig, label: &str) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(config.workspace_root()) else {
        return Vec::new();
    };
    let mut matches: Vec<PathBuf> = entries
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| {
            path.file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.starts_with(label))
        })
        .collect();
    matches.sort();
    matches
}

fn only_external_workspace(config: &RemoteConfig, label: &str) -> PathBuf {
    let mut matches = external_workspaces(config, label);
    assert_eq!(matches.len(), 1, "expected exactly one {label} workspace");
    matches.pop().expect("workspace")
}

// ---------------------------------------------------------------------------
// T1: explicit base is never inferred, and selection is exact.
// ---------------------------------------------------------------------------

#[test]
fn t1_explicit_base_has_no_implicit_generation_and_no_substitution() {
    let store = probe();
    let config = config("t1");
    let workspace = config.workspace_root().to_path_buf();
    let prefix = config.prefix().clone();

    // Empty performs no remote read at all and invents no generation.
    let mut writer = block_on(ExternalPublicationWriter::open_from_base(
        Arc::clone(&store),
        config.clone(),
        schema(),
        registry(),
        IndexLimits::default(),
        RemoteBaseGeneration::Empty,
    ))
    .expect("open empty");
    assert_eq!(store.gets(), 0, "Empty base must not read remote state");
    assert_eq!(store.heads(), 0, "Empty base must not probe remote state");
    assert_eq!(writer.confirmed_base(), &RemoteBaseGeneration::Empty);
    assert!(matches!(
        block_on(writer.prepare_commit()).expect("no-op prepare"),
        PreparationOutcome::NoChange
    ));
    writer.insert(document("a", "alpha")).expect("insert");
    let prepared = expect_prepared(block_on(writer.prepare_commit()).expect("prepare"));
    assert_eq!(prepared.base(), &RemoteBaseGeneration::Empty);
    assert_eq!(
        prepared.candidate().generation(),
        1,
        "the untouched Empty base must not have consumed a generation"
    );
    writer.confirm_publication(&prepared).expect("confirm");
    let g1 = match writer.confirmed_base() {
        RemoteBaseGeneration::Committed(generation) => generation.clone(),
        base => panic!("expected a committed base, got {base:?}"),
    };
    writer.close().expect("close");

    // A real later generation exists, so substitution would be observable.
    let mut second = block_on(ExternalPublicationWriter::open_from_base(
        Arc::clone(&store),
        config.clone(),
        schema(),
        registry(),
        IndexLimits::default(),
        RemoteBaseGeneration::Committed(g1.clone()),
    ))
    .expect("open committed");
    assert!(
        store.gets() > 0,
        "a committed base must hydrate exactly its descriptor"
    );
    second.insert(document("b", "beta")).expect("insert");
    let g2 = expect_prepared(block_on(second.prepare_commit()).expect("prepare"));
    assert_eq!(g2.base(), &RemoteBaseGeneration::Committed(g1.clone()));
    assert_eq!(g2.candidate().generation(), 2);
    second.confirm_publication(&g2).expect("confirm");
    second.close().expect("close");

    // Exact committed base hydrates exactly its descriptor: generation 1 is
    // the alpha document only, even though generation 2 exists remotely.
    let reader = block_on(ExternalGenerationReader::open_exact(
        Arc::clone(&store),
        config.clone(),
        schema(),
        registry(),
        IndexLimits::default(),
        g1.clone(),
    ))
    .expect("open exact g1");
    assert_eq!(reader.generation(), 1);
    assert_eq!(query(&reader.snapshot(), "alpha"), vec!["a".to_owned()]);
    assert!(query(&reader.snapshot(), "beta").is_empty());
    drop(reader);

    // A wrong manifest length for the same generation fails without
    // substitution.
    let wrong_length = RemoteGeneration::new(
        1,
        ContentDescriptor::new(g1.manifest().length + 1, g1.manifest().digest),
    )
    .expect("valid identity");
    assert!(
        block_on(ExternalGenerationReader::open_exact(
            Arc::clone(&store),
            config.clone(),
            schema(),
            registry(),
            IndexLimits::default(),
            wrong_length,
        ))
        .is_err()
    );

    // A wrong digest addresses an absent object; an available later generation
    // is never substituted.
    let wrong_digest = RemoteGeneration::new(
        1,
        ContentDescriptor::new(
            g1.manifest().length,
            ContentDigest::sha256_v1(b"not a manifest"),
        ),
    )
    .expect("valid identity");
    let error = block_on(ExternalGenerationReader::open_exact(
        Arc::clone(&store),
        config.clone(),
        schema(),
        registry(),
        IndexLimits::default(),
        wrong_digest.clone(),
    ))
    .expect_err("wrong digest must fail");
    assert!(
        matches!(error, IndexError::Storage(StorageError::NotFound { .. })),
        "expected a typed absence, got {error:?}"
    );
    assert!(
        block_on(verify_remote_generation(
            Arc::clone(&store),
            config.clone(),
            schema(),
            registry(),
            IndexLimits::default(),
            wrong_digest,
        ))
        .is_err(),
        "independent verification of an absent descriptor must fail"
    );

    // Selecting a generation-2 descriptor that does not exist fails even while
    // the real generation 2 is available.
    let absent_generation = RemoteGeneration::new(2, g1.manifest()).expect("valid identity");
    assert!(
        block_on(ExternalGenerationReader::open_exact(
            Arc::clone(&store),
            config.clone(),
            schema(),
            registry(),
            IndexLimits::default(),
            absent_generation,
        ))
        .is_err()
    );

    assert_no_pointer_or_authority_write(&store, &prefix);
    let _ = std::fs::remove_dir_all(&workspace);
}

#[test]
fn t1_generation_space_exhaustion_is_typed() {
    let (store, config, prepared) = prepare_empty_generation("t1-max", &[("a", "alpha")]);
    let prefix = config.prefix().clone();
    let workspace = config.workspace_root().to_path_buf();
    let manifest_bytes = raw(
        store.fake(),
        &prefix,
        &literal_manifest_key(1, prepared.candidate().manifest().digest),
    );

    // Stage the same valid bytes as generation u64::MAX so the checked
    // successor overflow is observable.
    let last_logical = literal_manifest_key(u64::MAX, ContentDigest::sha256_v1(&manifest_bytes));
    let descriptor = seed(store.fake(), &prefix, &last_logical, &manifest_bytes);
    let last = RemoteGeneration::new(u64::MAX, descriptor).expect("valid identity");
    block_on(verify_remote_generation(
        Arc::clone(&store),
        config.clone(),
        schema(),
        registry(),
        IndexLimits::default(),
        last.clone(),
    ))
    .expect("the exact final generation verifies");

    let mut writer = block_on(ExternalPublicationWriter::open_from_base(
        Arc::clone(&store),
        config.clone(),
        schema(),
        registry(),
        IndexLimits::default(),
        RemoteBaseGeneration::Committed(last),
    ))
    .expect("open the final generation");
    writer.insert(document("b", "beta")).expect("insert");
    let error = block_on(writer.prepare_commit()).expect_err("the successor must overflow");
    assert!(
        matches!(error, IndexError::GenerationOverflow),
        "expected a typed generation overflow, got {error:?}"
    );
    assert!(matches!(
        writer.insert(document("c", "charlie")),
        Err(IndexError::RecoveryRequired { .. })
    ));
    writer.close().expect("close");
    assert_no_pointer_or_authority_write(&store, &prefix);
    let _ = std::fs::remove_dir_all(&workspace);
}

#[test]
fn t2_local_commit_failure_requires_recovery() {
    let store = probe();
    let config = config("t2-commit-failure");
    let workspace = config.workspace_root().to_path_buf();
    // A zero per-commit segment bound makes the local commit itself fail after
    // admission, before any object is uploaded.
    let limits = IndexLimits::default().with_max_segments_per_commit(0);
    let mut writer = block_on(ExternalPublicationWriter::open_from_base(
        Arc::clone(&store),
        config.clone(),
        schema(),
        registry(),
        limits,
        RemoteBaseGeneration::Empty,
    ))
    .expect("open empty");
    writer.insert(document("a", "alpha")).expect("insert");
    let error = block_on(writer.prepare_commit()).expect_err("local commit must fail");
    assert!(matches!(error, IndexError::ResourceLimit { .. }));
    assert_eq!(store.puts(), 0, "a failed local commit uploads nothing");
    assert!(matches!(
        writer.insert(document("b", "beta")),
        Err(IndexError::RecoveryRequired { .. })
    ));
    writer.close().expect("close");
    let _ = std::fs::remove_dir_all(&workspace);
}

#[test]
fn external_guarded_operations_delegate_before_preparation() {
    let store = probe();
    let config = config("guarded-operations");
    let workspace = config.workspace_root().to_path_buf();

    let mut writer = block_on(ExternalPublicationWriter::open_from_base(
        Arc::clone(&store),
        config.clone(),
        schema(),
        registry(),
        IndexLimits::default(),
        RemoteBaseGeneration::Empty,
    ))
    .expect("open empty");
    writer.insert(document("a", "alpha")).expect("insert");
    writer.insert(document("b", "beta")).expect("insert");
    writer.insert(document("c", "gamma")).expect("insert");
    let first = expect_prepared(block_on(writer.prepare_commit()).expect("prepare"));
    writer.confirm_publication(&first).expect("confirm");
    assert!(!format!("{writer:?}").is_empty());

    let cancel = CancellationFlag::new();
    let selector = |value: &str| QueryMutationSelector {
        query: Query::Term {
            field: "title".to_owned(),
            value: FieldValue::Text(value.to_owned()),
        },
        max_matches: 10,
        expected_generation: Some(1),
    };

    // Batch admission, flush, refresh, reader and pin are ordinary operations
    // while the writer is usable.
    let batch = MutationBatch::new(vec![MutationCommand::new(
        MutationTarget::Key(document_key("d")),
        MutationAction::Insert(document("d", "delta")),
    )]);
    let admitted = writer.apply_batch(&batch, &cancel).expect("batch");
    assert_eq!(admitted.outcomes[0].matched, 1);
    assert_eq!(writer.flush().expect("flush").segments_flushed, 1);
    let refreshed = writer.refresh().expect("refresh");
    assert_eq!(query(&refreshed, "delta"), vec!["d".to_owned()]);
    let observed = writer.reader().expect("reader");
    assert_eq!(query(&observed, "alpha"), vec!["a".to_owned()]);
    let pinned = writer.pin().expect("pin");
    drop(pinned);

    // Query-target mutations delegate to the committed-snapshot planner.
    let deleted = writer
        .delete_by_query(selector("beta"), &cancel)
        .expect("delete by query");
    assert_eq!(deleted.outcomes[0].matched, 1);
    let patched = writer
        .update_by_query(
            selector("alpha"),
            DocumentPatch {
                operations: vec![PatchOperation::Set {
                    field: "title".to_owned(),
                    values: FieldValues::Single(FieldValue::Text("alphabet".to_owned())),
                }],
            },
            &cancel,
        )
        .expect("update by query");
    assert_eq!(patched.outcomes[0].matched, 1);
    let replaced = writer
        .replace_by_query(selector("gamma"), document("template", "replaced"), &cancel)
        .expect("replace by query");
    assert_eq!(replaced.outcomes[0].matched, 1);
    let upserted = writer
        .upsert_by_query(
            selector("absentterm"),
            document("replacement", "replacement"),
            document("e", "fallback"),
            &cancel,
        )
        .expect("upsert by query");
    assert_eq!(upserted.outcomes[0].matched, 0);
    assert_eq!(
        upserted.outcomes[0].keys[0].intent,
        quervant_core::contract::document::MutationIntent::Insert
    );

    let second = expect_prepared(block_on(writer.prepare_commit()).expect("prepare"));
    assert_eq!(second.candidate().generation(), 2);
    writer.confirm_publication(&second).expect("confirm");
    writer.close().expect("close");

    // The published generation materializes to the literal expected live keys.
    let selected = second.candidate().clone();
    block_on(verify_remote_generation(
        Arc::clone(&store),
        config.clone(),
        schema(),
        registry(),
        IndexLimits::default(),
        selected.clone(),
    ))
    .expect("verify the second generation");
    std::fs::remove_dir_all(&workspace).expect("remove disposable workspace");
    let reader = block_on(ExternalGenerationReader::open_exact(
        Arc::clone(&store),
        config.clone(),
        schema(),
        registry(),
        IndexLimits::default(),
        selected,
    ))
    .expect("open the second generation");
    assert_eq!(reader.generation(), 2);
    // "a" was patched to the single indexed term "alphabet".
    assert!(query(&reader.snapshot(), "alpha").is_empty());
    assert_eq!(query(&reader.snapshot(), "alphabet"), vec!["a".to_owned()]);
    assert_eq!(query(&reader.snapshot(), "replaced"), vec!["c".to_owned()]);
    assert_eq!(query(&reader.snapshot(), "delta"), vec!["d".to_owned()]);
    assert_eq!(query(&reader.snapshot(), "fallback"), vec!["e".to_owned()]);
    assert!(query(&reader.snapshot(), "beta").is_empty());
    assert!(query(&reader.snapshot(), "gamma").is_empty());
    drop(reader);
    let _ = std::fs::remove_dir_all(&workspace);
}

// ---------------------------------------------------------------------------
// T2: NoChange performs no local commit, no upload and no pointer action.
// ---------------------------------------------------------------------------

#[test]
fn t2_no_change_does_not_commit_upload_or_mutate_remote() {
    let store = probe();
    let config = config("t2");
    let workspace = config.workspace_root().to_path_buf();
    let prefix = config.prefix().clone();

    let mut writer = block_on(ExternalPublicationWriter::open_from_base(
        Arc::clone(&store),
        config.clone(),
        schema(),
        registry(),
        IndexLimits::default(),
        RemoteBaseGeneration::Empty,
    ))
    .expect("open empty");
    for _ in 0..3 {
        assert!(matches!(
            block_on(writer.prepare_commit()).expect("no-op prepare"),
            PreparationOutcome::NoChange
        ));
    }
    assert_eq!(store.puts(), 0, "NoChange must not write remote objects");
    assert_eq!(store.gets(), 0, "NoChange must not read remote objects");

    // If any of those no-ops had committed locally, the first real commit would
    // be generation 2 rather than generation 1.
    writer.insert(document("a", "alpha")).expect("insert");
    let prepared = expect_prepared(block_on(writer.prepare_commit()).expect("prepare"));
    assert_eq!(prepared.candidate().generation(), 1);
    assert_eq!(store.puts(), 3, "one segment, one sidecar and one manifest");
    writer.confirm_publication(&prepared).expect("confirm");

    // A committed no-op writer performs no local commit and no remote request.
    let puts = store.puts();
    let gets = store.gets();
    for _ in 0..3 {
        assert!(matches!(
            block_on(writer.prepare_commit()).expect("no-op prepare"),
            PreparationOutcome::NoChange
        ));
    }
    assert_eq!(store.puts(), puts);
    assert_eq!(store.gets(), gets);

    // Accepted replay semantics are unchanged: replaying an already committed
    // request allocates no revision and produces no new candidate.
    let request = |token: &str| {
        MutationRequest::insert(document("r", "replay"))
            .with_idempotency_key(IdempotencyKey::new(token).expect("token"))
    };
    let first = writer
        .apply(request("idem-d04f-t2"))
        .expect("first idempotent apply");
    assert!(!first.replayed);
    let prepared = expect_prepared(block_on(writer.prepare_commit()).expect("prepare"));
    assert_eq!(prepared.candidate().generation(), 2);
    writer.confirm_publication(&prepared).expect("confirm");
    let replay = writer
        .apply(request("idem-d04f-t2"))
        .expect("replayed apply");
    assert!(replay.replayed);
    assert_eq!(replay.revision, first.revision);
    let puts = store.puts();
    assert!(matches!(
        block_on(writer.prepare_commit()).expect("replay prepare"),
        PreparationOutcome::NoChange
    ));
    assert_eq!(store.puts(), puts, "replay must not upload anything");

    writer.close().expect("close");
    assert_no_pointer_or_authority_write(&store, &prefix);
    let _ = std::fs::remove_dir_all(&workspace);
}

// ---------------------------------------------------------------------------
// T3: one pending candidate blocks all local work until exact confirmation.
// ---------------------------------------------------------------------------

#[test]
fn t3_pending_candidate_blocks_work_and_wrong_confirmation_poisons() {
    let store = probe();
    let config = config("t3");
    let workspace = config.workspace_root().to_path_buf();

    let mut writer = block_on(ExternalPublicationWriter::open_from_base(
        Arc::clone(&store),
        config.clone(),
        schema(),
        registry(),
        IndexLimits::default(),
        RemoteBaseGeneration::Empty,
    ))
    .expect("open empty");
    writer.insert(document("a", "alpha")).expect("insert");
    let prepared = expect_prepared(block_on(writer.prepare_commit()).expect("prepare"));

    // Every local operation that could advance or reuse the pending base is
    // rejected with the specific pending error.
    assert!(matches!(
        writer.insert(document("b", "beta")),
        Err(IndexError::PublicationPending)
    ));
    assert!(matches!(
        writer.apply(MutationRequest::delete(document_key("a"))),
        Err(IndexError::PublicationPending)
    ));
    let batch = MutationBatch::new(vec![MutationCommand::new(
        MutationTarget::Key(document_key("d")),
        MutationAction::Insert(document("d", "delta")),
    )]);
    let cancel = CancellationFlag::new();
    assert!(matches!(
        writer.apply_batch(&batch, &cancel),
        Err(IndexError::PublicationPending)
    ));
    let selector = || QueryMutationSelector {
        query: Query::Term {
            field: "title".to_owned(),
            value: FieldValue::Text("alpha".to_owned()),
        },
        max_matches: 10,
        expected_generation: Some(1),
    };
    assert!(matches!(
        writer.delete_by_query(selector(), &cancel),
        Err(IndexError::PublicationPending)
    ));
    let patch = DocumentPatch {
        operations: vec![PatchOperation::Set {
            field: "title".to_owned(),
            values: FieldValues::Single(FieldValue::Text("patched".to_owned())),
        }],
    };
    assert!(matches!(
        writer.update_by_query(selector(), patch, &cancel),
        Err(IndexError::PublicationPending)
    ));
    assert!(matches!(
        writer.replace_by_query(selector(), document("template", "template"), &cancel),
        Err(IndexError::PublicationPending)
    ));
    assert!(matches!(
        writer.upsert_by_query(
            selector(),
            document("template", "template"),
            document("fallback", "fallback"),
            &cancel,
        ),
        Err(IndexError::PublicationPending)
    ));
    assert!(matches!(
        writer.flush(),
        Err(IndexError::PublicationPending)
    ));
    assert!(matches!(
        writer.refresh(),
        Err(IndexError::PublicationPending)
    ));
    assert!(matches!(
        writer.reader(),
        Err(IndexError::PublicationPending)
    ));
    assert!(matches!(writer.pin(), Err(IndexError::PublicationPending)));
    assert!(matches!(
        block_on(writer.prepare_commit()),
        Err(IndexError::PublicationPending)
    ));

    // A different candidate never confirms this writer's pending candidate.
    let mut other = block_on(ExternalPublicationWriter::open_from_base(
        Arc::clone(&store),
        config.clone(),
        schema(),
        registry(),
        IndexLimits::default(),
        RemoteBaseGeneration::Empty,
    ))
    .expect("second empty writer");
    other.insert(document("z", "zulu")).expect("insert");
    let other_prepared = expect_prepared(block_on(other.prepare_commit()).expect("prepare"));
    assert_ne!(&other_prepared, &prepared);
    let error = writer
        .confirm_publication(&other_prepared)
        .expect_err("mismatched confirmation must fail");
    assert!(matches!(error, IndexError::RemoteConflict { .. }));
    // Mismatch poisons rather than rebasing.
    assert!(matches!(
        writer.insert(document("c", "charlie")),
        Err(IndexError::RecoveryRequired { .. })
    ));
    assert!(matches!(
        writer.confirm_publication(&prepared),
        Err(IndexError::RecoveryRequired { .. })
    ));
    writer.close().expect("close poisoned");
    other.close().expect("close other");

    // A fresh writer from the still-empty base reuses generation 1, and an
    // exact confirmation permits the next generation.
    let mut fresh = block_on(ExternalPublicationWriter::open_from_base(
        Arc::clone(&store),
        config.clone(),
        schema(),
        registry(),
        IndexLimits::default(),
        RemoteBaseGeneration::Empty,
    ))
    .expect("fresh writer");
    fresh.insert(document("a", "alpha")).expect("insert");
    let first = expect_prepared(block_on(fresh.prepare_commit()).expect("prepare"));
    assert_eq!(first.candidate().generation(), 1);
    fresh
        .confirm_publication(&first)
        .expect("exact confirmation resumes");
    assert_eq!(
        fresh.confirmed_base(),
        &RemoteBaseGeneration::Committed(first.candidate().clone())
    );
    fresh.insert(document("b", "beta")).expect("insert");
    let second = expect_prepared(block_on(fresh.prepare_commit()).expect("prepare"));
    assert_eq!(second.candidate().generation(), 2);
    assert_eq!(
        second.base(),
        &RemoteBaseGeneration::Committed(first.candidate().clone())
    );
    fresh.close().expect("close");

    let _ = std::fs::remove_dir_all(&workspace);
}

// ---------------------------------------------------------------------------
// T4: cancellation-safe poisoning and failure recovery.
// ---------------------------------------------------------------------------

#[test]
fn t4_dropped_upload_future_after_local_commit_requires_recovery() {
    let store = probe();
    let gate = Arc::new(IoGate::default());
    store.set_gate(Arc::clone(&gate));
    let config = config("t4-drop");
    let workspace = config.workspace_root().to_path_buf();

    let mut writer = block_on(ExternalPublicationWriter::open_from_base(
        Arc::clone(&store),
        config.clone(),
        schema(),
        registry(),
        IndexLimits::default(),
        RemoteBaseGeneration::Empty,
    ))
    .expect("open empty");

    // Dropping before the first poll does not advance anything.
    {
        let future = writer.prepare_commit();
        drop(future);
    }
    writer
        .insert(document("a", "alpha"))
        .expect("insert after drop");
    assert_eq!(store.puts(), 0);

    {
        let mut future = Box::pin(writer.prepare_commit());
        let mut context = Context::from_waker(Waker::noop());
        assert!(future.as_mut().poll(&mut context).is_pending());
        assert!(gate.entered(), "the first upload must be in flight");
        // The local commit advanced before the gated upload.
        drop(future);
    }
    // Releasing the abandoned upload proves it never reached the store.
    gate.release();
    assert_eq!(store.fake().put_calls(), 0);
    assert_eq!(store.put_keys().len(), 1);

    // The advanced local writer is never reusable.
    assert!(matches!(
        writer.insert(document("b", "beta")),
        Err(IndexError::RecoveryRequired { .. })
    ));
    assert!(matches!(
        block_on(writer.prepare_commit()),
        Err(IndexError::RecoveryRequired { .. })
    ));
    writer.close().expect("close");

    // An upload error after the local commit also requires recovery.
    store.clear_gate();
    store.fake().set_put_fault(FaultKind::BeforeWrite);
    let mut failing = block_on(ExternalPublicationWriter::open_from_base(
        Arc::clone(&store),
        config.clone(),
        schema(),
        registry(),
        IndexLimits::default(),
        RemoteBaseGeneration::Empty,
    ))
    .expect("open empty");
    failing.insert(document("a", "alpha")).expect("insert");
    let error = block_on(failing.prepare_commit()).expect_err("upload must fail");
    assert!(matches!(error, IndexError::Storage(_)));
    assert!(matches!(
        failing.insert(document("b", "beta")),
        Err(IndexError::RecoveryRequired { .. })
    ));
    failing.close().expect("close");

    // A rejected/unresolved candidate is discarded: a fresh writer from the
    // same still-empty base reuses generation 1 and can complete.
    store.reset();
    let mut recovered = block_on(ExternalPublicationWriter::open_from_base(
        Arc::clone(&store),
        config.clone(),
        schema(),
        registry(),
        IndexLimits::default(),
        RemoteBaseGeneration::Empty,
    ))
    .expect("open recovered");
    recovered.insert(document("a", "alpha")).expect("insert");
    let prepared = expect_prepared(block_on(recovered.prepare_commit()).expect("prepare"));
    assert_eq!(prepared.candidate().generation(), 1);
    recovered.close().expect("close unresolved candidate");

    let _ = std::fs::remove_dir_all(&workspace);
}

#[test]
fn t4_conflicting_occupied_candidate_key_requires_recovery() {
    let store = probe();
    let config = config("t4-conflict");
    let workspace = config.workspace_root().to_path_buf();
    let prefix = config.prefix().clone();

    // Prepare one candidate so its exact immutable key is known.
    let mut writer = block_on(ExternalPublicationWriter::open_from_base(
        Arc::clone(&store),
        config.clone(),
        schema(),
        registry(),
        IndexLimits::default(),
        RemoteBaseGeneration::Empty,
    ))
    .expect("open empty");
    writer.insert(document("a", "alpha")).expect("insert");
    let prepared = expect_prepared(block_on(writer.prepare_commit()).expect("prepare"));
    writer.close().expect("close");

    // Occupy the exact manifest key with different bytes (a hostile create-only
    // writer can do this; it must fail closed, never overwrite).
    let manifest_key = literal_manifest_key(1, prepared.candidate().manifest().digest);
    seed(
        store.fake(),
        &prefix,
        &manifest_key,
        b"hostile manifest bytes",
    );

    let mut conflict = block_on(ExternalPublicationWriter::open_from_base(
        Arc::clone(&store),
        config.clone(),
        schema(),
        registry(),
        IndexLimits::default(),
        RemoteBaseGeneration::Empty,
    ))
    .expect("open empty");
    conflict.insert(document("a", "alpha")).expect("insert");
    let error = block_on(conflict.prepare_commit()).expect_err("conflict must fail closed");
    assert!(
        matches!(error, IndexError::RemoteConflict { .. }),
        "expected a typed remote conflict, got {error:?}"
    );
    // The occupied bytes are retained unchanged.
    assert_eq!(
        raw(store.fake(), &prefix, &manifest_key),
        b"hostile manifest bytes"
    );
    assert!(matches!(
        conflict.insert(document("b", "beta")),
        Err(IndexError::RecoveryRequired { .. })
    ));
    conflict.close().expect("close");
    assert_no_pointer_or_authority_write(&store, &prefix);
    let _ = std::fs::remove_dir_all(&workspace);
}

#[test]
fn t4_corrupt_local_candidate_bytes_require_recovery() {
    let store = probe();
    let config = config("t4-corrupt");
    let workspace = config.workspace_root().to_path_buf();

    let mut writer = block_on(ExternalPublicationWriter::open_from_base(
        Arc::clone(&store),
        config.clone(),
        schema(),
        registry(),
        IndexLimits::default(),
        RemoteBaseGeneration::Empty,
    ))
    .expect("open empty");
    writer.insert(document("a", "alpha")).expect("insert");
    let first = expect_prepared(block_on(writer.prepare_commit()).expect("prepare"));
    writer.confirm_publication(&first).expect("confirm");

    // Corrupt one already committed local segment file. The local writer uses
    // its in-memory committed bytes, so the next commit still succeeds; the
    // candidate preflight/upload must detect the corrupted local bytes.
    let writer_workspace = only_external_workspace(&config, "external-writer");
    let segments: Vec<PathBuf> = walk_files(&writer_workspace)
        .into_iter()
        .filter(|path| path.to_string_lossy().contains("index/segments/"))
        .collect();
    assert_eq!(segments.len(), 1, "one immutable segment is expected");
    let mut bytes = std::fs::read(&segments[0]).expect("read segment");
    let last = bytes.len() - 1;
    bytes[last] ^= 0xff;
    std::fs::write(&segments[0], &bytes).expect("corrupt segment");

    writer.insert(document("b", "beta")).expect("insert");
    let error = block_on(writer.prepare_commit()).expect_err("corrupt local bytes must fail");
    assert!(
        matches!(
            error,
            IndexError::CorruptCommittedState { .. } | IndexError::Storage(_)
        ),
        "expected a typed corrupt/storage failure, got {error:?}"
    );
    assert!(matches!(
        writer.insert(document("c", "charlie")),
        Err(IndexError::RecoveryRequired { .. })
    ));
    writer.close().expect("close");
    let _ = std::fs::remove_dir_all(&workspace);
}

// ---------------------------------------------------------------------------
// T5: independent verification, cold open and materialization validation.
// ---------------------------------------------------------------------------

#[test]
fn t5_verification_and_cold_open_expose_literal_expected_keys() {
    let store = probe();
    let config = config("t5");
    let workspace = config.workspace_root().to_path_buf();
    let prefix = config.prefix().clone();

    let mut writer = block_on(ExternalPublicationWriter::open_from_base(
        Arc::clone(&store),
        config.clone(),
        schema(),
        registry(),
        IndexLimits::default(),
        RemoteBaseGeneration::Empty,
    ))
    .expect("open empty");
    writer.insert(document("a", "alpha")).expect("insert");
    writer.insert(document("b", "beta")).expect("insert");
    writer.insert(document("c", "alpha beta")).expect("insert");
    writer
        .apply(MutationRequest::delete(document_key("b")))
        .expect("delete b");
    writer
        .apply(
            MutationRequest::upsert(document("a", "alpha gamma"))
                .with_idempotency_key(IdempotencyKey::new("idem-d04f-t5").expect("token")),
        )
        .expect("update a");
    let prepared = expect_prepared(block_on(writer.prepare_commit()).expect("prepare"));
    assert_eq!(prepared.candidate().generation(), 1);

    // The manifest is exactly the literal digest-addressed data key, and the
    // sidecar is present under its literal content-addressed key.
    let manifest_bytes = raw(
        store.fake(),
        &prefix,
        &literal_manifest_key(1, prepared.candidate().manifest().digest),
    );
    assert_eq!(
        ContentDescriptor::of(&manifest_bytes),
        prepared.candidate().manifest()
    );
    let manifest = decode_manifest(&manifest_bytes);
    let state = manifest.mutation_state.as_ref().expect("sidecar present");
    let state_bytes = raw(store.fake(), &prefix, &state.object_key);
    assert_eq!(state.object_key, literal_state_key(&state_bytes));
    for reference in &manifest.segments {
        assert_eq!(
            reference.object_key,
            segment_key_for_hex(
                &ContentDigest::from_sha256_v1_bytes(reference.content_digest).to_hex()
            )
        );
    }
    writer.confirm_publication(&prepared).expect("confirm");
    writer.close().expect("close");

    let selected = prepared.candidate().clone();
    block_on(verify_remote_generation(
        Arc::clone(&store),
        config.clone(),
        schema(),
        registry(),
        IndexLimits::default(),
        selected.clone(),
    ))
    .expect("independent verification");

    // Cold reader: every disposable local byte is gone.
    std::fs::remove_dir_all(&workspace).expect("remove disposable workspace");
    let reader = block_on(ExternalGenerationReader::open_exact(
        Arc::clone(&store),
        config.clone(),
        schema(),
        registry(),
        IndexLimits::default(),
        selected.clone(),
    ))
    .expect("cold exact open");
    assert_eq!(reader.generation(), 1);
    assert_eq!(reader.selected(), &selected);
    assert!(reader.transfer_stats().requests() > 0);
    assert!(!format!("{reader:?}").is_empty());
    let pinned = reader.pin().expect("pin the verified generation");
    assert_eq!(
        query(&reader.snapshot(), "alpha"),
        vec!["a".to_owned(), "c".to_owned()]
    );
    assert_eq!(query(&reader.snapshot(), "beta"), vec!["c".to_owned()]);
    assert_eq!(query(&reader.snapshot(), "gamma"), vec!["a".to_owned()]);
    drop(pinned);
    drop(reader);

    assert_no_pointer_or_authority_write(&store, &prefix);
    let _ = std::fs::remove_dir_all(&workspace);
}

#[test]
fn t5_malformed_manifest_variants_fail_closed() {
    let (store, config, prepared) = prepare_empty_generation("t5-negative", &[("a", "alpha")]);
    let prefix = config.prefix().clone();
    let workspace = config.workspace_root().to_path_buf();
    let manifest_bytes = raw(
        store.fake(),
        &prefix,
        &literal_manifest_key(1, prepared.candidate().manifest().digest),
    );

    // Truncated manifest bytes stored under their own exact identity.
    let truncated = &manifest_bytes[..manifest_bytes.len() / 2];
    let truncated_selected = upload_manifest(store.fake(), &prefix, 1, truncated);
    store.reset();
    let error = block_on(ExternalGenerationReader::open_exact(
        Arc::clone(&store),
        config.clone(),
        schema(),
        registry(),
        IndexLimits::default(),
        truncated_selected,
    ))
    .expect_err("truncated manifest must fail");
    assert!(matches!(error, IndexError::Segment(_)));
    assert_eq!(store.gets(), 1, "only the manifest may be fetched");

    // Unsupported required feature.
    let mut manifest = decode_manifest(&manifest_bytes);
    manifest.required_features.push((0xfff0, 1));
    let unsupported = manifest.encode().expect("encode unsupported feature");
    let unsupported_selected = upload_manifest(store.fake(), &prefix, 1, &unsupported);
    store.reset();
    let error = block_on(ExternalGenerationReader::open_exact(
        Arc::clone(&store),
        config.clone(),
        schema(),
        registry(),
        IndexLimits::default(),
        unsupported_selected,
    ))
    .expect_err("unsupported feature must fail");
    assert!(matches!(error, IndexError::Segment(_)));

    // Malformed schema: the same prefix holds a generation built from a
    // different contract schema.
    let other_config = config_with_prefix(&prefix, "t5-schema-b");
    let mut other = block_on(ExternalPublicationWriter::open_from_base(
        Arc::clone(&store),
        other_config.clone(),
        document_schema(),
        registry(),
        IndexLimits::default(),
        RemoteBaseGeneration::Empty,
    ))
    .expect("open schema-b writer");
    other
        .insert(document_schema_doc("b", "beta"))
        .expect("insert");
    let other_prepared = expect_prepared(block_on(other.prepare_commit()).expect("prepare"));
    other.close().expect("close");
    let other_manifest_bytes = raw(
        store.fake(),
        &prefix,
        &literal_manifest_key(1, other_prepared.candidate().manifest().digest),
    );
    store.reset();
    let error = block_on(ExternalGenerationReader::open_exact(
        Arc::clone(&store),
        config.clone(),
        schema(),
        registry(),
        IndexLimits::default(),
        other_prepared.candidate().clone(),
    ))
    .expect_err("schema mismatch must fail");
    assert!(matches!(error, IndexError::SchemaMismatch { .. }));
    assert_eq!(store.gets(), 1, "no dependency may be fetched");

    // Segment metadata mismatch: a manifest binding schema A that references a
    // segment actually written under schema B. The outer schema check passes,
    // and `Index::open_with_limits` rejects the segment/schema disagreement.
    let other_manifest = decode_manifest(&other_manifest_bytes);
    let mut mixed = decode_manifest(&manifest_bytes);
    mixed.segments = other_manifest.segments.clone();
    let mixed_bytes = mixed.encode().expect("encode mixed manifest");
    let mixed_selected = upload_manifest(store.fake(), &prefix, 1, &mixed_bytes);
    store.reset();
    let error = block_on(ExternalGenerationReader::open_exact(
        Arc::clone(&store),
        config.clone(),
        schema(),
        registry(),
        IndexLimits::default(),
        mixed_selected,
    ))
    .expect_err("segment schema mismatch must fail");
    match error {
        IndexError::SchemaMismatch { detail } => {
            assert!(
                detail.contains("segment schema"),
                "expected the segment-level schema check, got {detail}"
            );
        }
        other => panic!("expected a segment-level schema mismatch, got {other:?}"),
    }

    // Corrupt sidecar bytes that still match their declared descriptor.
    let mut manifest = decode_manifest(&manifest_bytes);
    let state = manifest.mutation_state.as_ref().expect("sidecar");
    let mut corrupt_state = raw(store.fake(), &prefix, &state.object_key);
    let index = corrupt_state.len() / 2;
    corrupt_state[index] ^= 0xff;
    let new_state_key = literal_state_key(&corrupt_state);
    let descriptor = seed(store.fake(), &prefix, &new_state_key, &corrupt_state);
    manifest.mutation_state = Some(quervant_core::segment::MutationStateRef {
        object_key: new_state_key,
        content_length: descriptor.length,
        content_digest: *descriptor.digest.as_bytes(),
    });
    let corrupt_bytes = manifest.encode().expect("encode corrupt state manifest");
    let corrupt_selected = upload_manifest(store.fake(), &prefix, 1, &corrupt_bytes);
    store.reset();
    let error = block_on(ExternalGenerationReader::open_exact(
        Arc::clone(&store),
        config.clone(),
        schema(),
        registry(),
        IndexLimits::default(),
        corrupt_selected,
    ))
    .expect_err("corrupt sidecar must fail");
    assert!(
        matches!(
            error,
            IndexError::Segment(_) | IndexError::CorruptCommittedState { .. }
        ),
        "expected a typed corrupt sidecar failure, got {error:?}"
    );

    assert_no_pointer_or_authority_write(&store, &prefix);
    let _ = std::fs::remove_dir_all(&workspace);
}

// ---------------------------------------------------------------------------
// T6: reference canonicality, integrity and resource admission.
// ---------------------------------------------------------------------------

#[test]
fn t6_noncanonical_dependency_references_are_rejected_before_fetch() {
    let (store, config, prepared) = prepare_empty_generation("t6-refs", &[("a", "alpha")]);
    let prefix = config.prefix().clone();
    let workspace = config.workspace_root().to_path_buf();
    let manifest_bytes = raw(
        store.fake(),
        &prefix,
        &literal_manifest_key(1, prepared.candidate().manifest().digest),
    );
    let base = decode_manifest(&manifest_bytes);

    let variants: Vec<(&str, Manifest)> = {
        let other_digest = ContentDigest::sha256_v1(b"some other segment");
        let mut wrong_digest = base.clone();
        wrong_digest.segments[0].object_key =
            format!("index/segments/{}.seg", other_digest.to_hex());

        let mut current_reference = base.clone();
        current_reference.segments[0].object_key = "index/CURRENT".to_owned();

        let mut uppercase = base.clone();
        uppercase.segments[0].object_key = format!(
            "index/segments/{}.seg",
            ContentDigest::from_sha256_v1_bytes(uppercase.segments[0].content_digest)
                .to_hex()
                .to_uppercase()
        );

        let mut sidecar = base.clone();
        if let Some(state) = sidecar.mutation_state.as_mut() {
            state.object_key = format!(
                "index/state/{}.state",
                ContentDigest::sha256_v1(b"another sidecar").to_hex()
            );
        }
        vec![
            ("wrong digest", wrong_digest),
            ("index/CURRENT", current_reference),
            ("uppercase digest", uppercase),
            ("noncanonical sidecar", sidecar),
        ]
    };

    for (label, variant) in variants {
        let bytes = variant.encode().expect("encode variant");
        let selected = upload_manifest(store.fake(), &prefix, 1, &bytes);
        store.reset();
        let error = block_on(ExternalGenerationReader::open_exact(
            Arc::clone(&store),
            config.clone(),
            schema(),
            registry(),
            IndexLimits::default(),
            selected,
        ))
        .expect_err("noncanonical reference must fail");
        assert!(
            matches!(error, IndexError::CorruptCommittedState { .. }),
            "{label}: expected typed corruption, got {error:?}"
        );
        assert_eq!(
            store.gets(),
            1,
            "{label}: no dependency may be fetched before rejection"
        );
        assert!(
            !store
                .get_keys()
                .iter()
                .any(|key| key.ends_with("index/CURRENT")),
            "{label}: index/CURRENT must never be fetched as a dependency"
        );
    }

    assert_no_pointer_or_authority_write(&store, &prefix);
    let _ = std::fs::remove_dir_all(&workspace);
}

#[test]
fn t6_integrity_and_resource_budget_failures_are_typed() {
    let (store, config, prepared) = prepare_empty_generation("t6-budgets", &[("a", "alpha")]);
    let prefix = config.prefix().clone();
    let workspace = config.workspace_root().to_path_buf();
    let manifest_logical = literal_manifest_key(1, prepared.candidate().manifest().digest);
    let manifest_bytes = raw(store.fake(), &prefix, &manifest_logical);
    let manifest = decode_manifest(&manifest_bytes);
    let segment_logical = manifest.segments[0].object_key.clone();
    let segment_descriptor = ContentDescriptor::new(
        manifest.segments[0].content_length,
        ContentDigest::from_sha256_v1_bytes(manifest.segments[0].content_digest),
    );
    let state_length = manifest
        .mutation_state
        .as_ref()
        .map_or(0, |state| state.content_length);

    // An object at the canonical key with different bytes is typed corruption,
    // never accepted by identity alone.
    let mut corrupted_manifest = manifest_bytes.clone();
    corrupted_manifest[0] ^= 0xff;
    seed(
        store.fake(),
        &prefix,
        &manifest_logical,
        &corrupted_manifest,
    );
    let error = block_on(ExternalGenerationReader::open_exact(
        Arc::clone(&store),
        config.clone(),
        schema(),
        registry(),
        IndexLimits::default(),
        prepared.candidate().clone(),
    ))
    .expect_err("corrupt object must fail");
    assert!(matches!(
        error,
        IndexError::Storage(
            StorageError::IntegrityMismatch { .. } | StorageError::LengthMismatch { .. }
        )
    ));
    // Restore the exact manifest bytes for the remaining cases.
    seed(store.fake(), &prefix, &manifest_logical, &manifest_bytes);

    // Over-budget manifest: rejected before any transfer.
    store.reset();
    let error = block_on(ExternalGenerationReader::open_exact(
        Arc::clone(&store),
        config.clone(),
        schema(),
        registry(),
        IndexLimits::default().with_max_manifest_bytes(manifest_bytes.len() as u64 - 1),
        prepared.candidate().clone(),
    ))
    .expect_err("over-budget manifest must fail");
    assert!(matches!(error, IndexError::ResourceLimit { .. }));
    assert_eq!(store.gets(), 0);

    // Over-budget sidecar: the manifest is fetched, no segment is.
    assert!(state_length > 0, "fixture has a sidecar");
    store.reset();
    let error = block_on(ExternalGenerationReader::open_exact(
        Arc::clone(&store),
        config.clone(),
        schema(),
        registry(),
        IndexLimits::default().with_max_mutation_state_bytes(state_length - 1),
        prepared.candidate().clone(),
    ))
    .expect_err("over-budget sidecar must fail");
    assert!(matches!(error, IndexError::ResourceLimit { .. }));
    assert_eq!(store.gets(), 1);

    // Over-budget segment: rejected before the segment transfer.
    store.reset();
    let segment_limit = manifest.segments[0].content_length - 1;
    let error = block_on(ExternalGenerationReader::open_exact(
        Arc::clone(&store),
        config.clone(),
        schema(),
        registry(),
        IndexLimits::default().with_segment_limits(
            SegmentLimits::default().with_accepted_segment_bytes(segment_limit),
        ),
        prepared.candidate().clone(),
    ))
    .expect_err("over-budget segment must fail");
    assert!(matches!(error, IndexError::ResourceLimit { .. }));
    assert_eq!(store.gets(), 1);

    // Over-budget aggregate snapshot.
    let total: u64 = manifest
        .segments
        .iter()
        .map(|reference| reference.content_length)
        .sum();
    store.reset();
    let error = block_on(ExternalGenerationReader::open_exact(
        Arc::clone(&store),
        config.clone(),
        schema(),
        registry(),
        IndexLimits::default().with_max_snapshot_bytes(total - 1),
        prepared.candidate().clone(),
    ))
    .expect_err("over-budget snapshot must fail");
    assert!(matches!(error, IndexError::ResourceLimit { .. }));
    assert_eq!(store.gets(), 1);

    // A missing dependency is a typed absence with no partial reader.
    block_on(store.fake().delete(&physical(&prefix, &segment_logical)))
        .expect("delete seeded segment");
    let error = block_on(ExternalGenerationReader::open_exact(
        Arc::clone(&store),
        config.clone(),
        schema(),
        registry(),
        IndexLimits::default(),
        prepared.candidate().clone(),
    ))
    .expect_err("missing segment must fail");
    assert!(matches!(
        error,
        IndexError::Storage(StorageError::NotFound { .. })
    ));
    // Restore the exact segment so the partial-response case is observable.
    let segment_bytes = block_on(store.fake().get(
        &physical(&prefix, &segment_logical),
        None,
        &TransferLimits::new(segment_descriptor.length),
    ));
    assert!(segment_bytes.is_err(), "segment was deleted");

    assert_no_pointer_or_authority_write(&store, &prefix);
    let _ = std::fs::remove_dir_all(&workspace);
}

#[test]
fn t6_partial_dependency_response_is_typed() {
    let (store, config, prepared) = prepare_empty_generation("t6-partial", &[("a", "alpha")]);
    let prefix = config.prefix().clone();
    let workspace = config.workspace_root().to_path_buf();
    let manifest_bytes = raw(
        store.fake(),
        &prefix,
        &literal_manifest_key(1, prepared.candidate().manifest().digest),
    );
    let manifest = decode_manifest(&manifest_bytes);
    let segment_key = physical(&prefix, &manifest.segments[0].object_key);
    store.set_truncate(Some(segment_key.clone()));
    store.reset();
    let error = block_on(ExternalGenerationReader::open_exact(
        Arc::clone(&store),
        config.clone(),
        schema(),
        registry(),
        IndexLimits::default(),
        prepared.candidate().clone(),
    ))
    .expect_err("a partial response must fail");
    assert!(
        matches!(
            error,
            IndexError::Storage(StorageError::LengthMismatch { .. })
        ),
        "expected a typed length mismatch, got {error:?}"
    );
    assert!(
        store
            .get_keys()
            .iter()
            .any(|key| key == segment_key.as_str()),
        "the segment transfer must have been attempted"
    );

    // The interrupted fetch published no usable cache entry: an exact retry
    // refetches the segment and succeeds.
    store.set_truncate(None);
    store.reset();
    let reader = block_on(ExternalGenerationReader::open_exact(
        Arc::clone(&store),
        config.clone(),
        schema(),
        registry(),
        IndexLimits::default(),
        prepared.candidate().clone(),
    ))
    .expect("exact retry succeeds");
    assert_eq!(query(&reader.snapshot(), "alpha"), vec!["a".to_owned()]);
    assert!(
        store
            .get_keys()
            .iter()
            .any(|key| key == segment_key.as_str()),
        "the exact retry must refetch the segment"
    );
    drop(reader);
    let _ = std::fs::remove_dir_all(&workspace);
}

#[test]
fn t6_cache_capacity_bounds_pinned_segment_bytes() {
    let (store, config, prepared) = prepare_empty_generation("t6-cache", &[("a", "alpha")]);
    let prefix = config.prefix().clone();
    let workspace = config.workspace_root().to_path_buf();
    let manifest_bytes = raw(
        store.fake(),
        &prefix,
        &literal_manifest_key(1, prepared.candidate().manifest().digest),
    );
    let manifest = decode_manifest(&manifest_bytes);
    let total: u64 = manifest
        .segments
        .iter()
        .map(|reference| reference.content_length)
        .sum();
    let cache = CacheConfig::new(total - 1, 4, 1024 * 1024);
    store.reset();
    let error = block_on(ExternalGenerationReader::open_exact(
        Arc::clone(&store),
        config.clone().with_cache(cache),
        schema(),
        registry(),
        IndexLimits::default(),
        prepared.candidate().clone(),
    ))
    .expect_err("pinned bytes above the cache capacity must fail");
    assert!(
        matches!(
            error,
            IndexError::ResourceLimit {
                limit,
                ..
            } if limit == total - 1
        ),
        "expected a cache-capacity resource limit, got {error:?}"
    );
    assert_eq!(store.gets(), 1, "no dependency may be transferred");
    let _ = std::fs::remove_dir_all(&workspace);
}

// ---------------------------------------------------------------------------
// T7: exact configured boundaries, overflow and the no-range ceiling.
// ---------------------------------------------------------------------------

fn boundary_limits(manifest: &Manifest) -> IndexLimits {
    let max_segment = manifest
        .segments
        .iter()
        .map(|reference| reference.content_length)
        .max()
        .expect("at least one segment");
    let total: u64 = manifest
        .segments
        .iter()
        .map(|reference| reference.content_length)
        .sum();
    IndexLimits::default()
        .with_max_snapshot_bytes(total)
        .with_segment_limits(SegmentLimits::default().with_accepted_segment_bytes(max_segment))
}

#[test]
fn t7_exact_boundaries_pass_and_one_over_fails_before_transfer() {
    let (store, config, prepared) = prepare_empty_generation("t7-bounds", &[("a", "alpha")]);
    let prefix = config.prefix().clone();
    let workspace = config.workspace_root().to_path_buf();
    let manifest_bytes = raw(
        store.fake(),
        &prefix,
        &literal_manifest_key(1, prepared.candidate().manifest().digest),
    );
    let manifest = decode_manifest(&manifest_bytes);
    let manifest_length = manifest_bytes.len() as u64;
    let state_length = manifest
        .mutation_state
        .as_ref()
        .map_or(0, |state| state.content_length);
    let total: u64 = manifest
        .segments
        .iter()
        .map(|reference| reference.content_length)
        .sum();
    let max_segment = manifest
        .segments
        .iter()
        .map(|reference| reference.content_length)
        .max()
        .expect("segment");
    let materialized = total + manifest_length + state_length + CURRENT_MAX_BYTES as u64;

    let exact = boundary_limits(&manifest)
        .with_max_manifest_bytes(manifest_length)
        .with_max_mutation_state_bytes(state_length);
    let exact_transfer = transfer_config().with_max_temp_disk_bytes(materialized);
    store.reset();
    let reader = block_on(ExternalGenerationReader::open_exact(
        Arc::clone(&store),
        config.clone().with_transfer(exact_transfer),
        schema(),
        registry(),
        exact.clone(),
        prepared.candidate().clone(),
    ))
    .expect("exact configured boundaries must pass");
    assert_eq!(reader.generation(), 1);
    drop(reader);

    // One over each bound fails closed.
    let one_over_cases: Vec<(&str, IndexLimits, u64)> = vec![
        (
            "manifest",
            exact.clone().with_max_manifest_bytes(manifest_length - 1),
            0,
        ),
        (
            "sidecar",
            exact
                .clone()
                .with_max_mutation_state_bytes(state_length - 1),
            1,
        ),
        (
            "segment",
            exact.clone().with_segment_limits(
                SegmentLimits::default().with_accepted_segment_bytes(max_segment - 1),
            ),
            1,
        ),
        (
            "snapshot",
            exact.clone().with_max_snapshot_bytes(total - 1),
            1,
        ),
    ];
    for (label, limits, expected_gets) in one_over_cases {
        store.reset();
        let error = block_on(ExternalGenerationReader::open_exact(
            Arc::clone(&store),
            config.clone(),
            schema(),
            registry(),
            limits,
            prepared.candidate().clone(),
        ))
        .expect_err("one-over limit must fail");
        assert!(
            matches!(error, IndexError::ResourceLimit { .. }),
            "{label}: expected a resource limit, got {error:?}"
        );
        assert_eq!(
            store.gets(),
            expected_gets,
            "{label}: admission must precede unbounded transfer"
        );
    }

    // Temporary-disk ceiling includes the manifest, sidecar and local CURRENT.
    store.reset();
    let error = block_on(ExternalGenerationReader::open_exact(
        Arc::clone(&store),
        config
            .clone()
            .with_transfer(transfer_config().with_max_temp_disk_bytes(materialized - 1)),
        schema(),
        registry(),
        exact.clone(),
        prepared.candidate().clone(),
    ))
    .expect_err("one-over disk budget must fail");
    assert!(matches!(error, IndexError::ResourceLimit { .. }));
    assert_eq!(store.gets(), 1, "no segment may be transferred");

    assert_no_pointer_or_authority_write(&store, &prefix);
    let _ = std::fs::remove_dir_all(&workspace);
}

#[test]
fn t7_checked_add_overflow_fails_before_dependency_transfer() {
    let (store, config, prepared) = prepare_empty_generation("t7-overflow", &[("a", "alpha")]);
    let prefix = config.prefix().clone();
    let workspace = config.workspace_root().to_path_buf();
    let manifest_bytes = raw(
        store.fake(),
        &prefix,
        &literal_manifest_key(1, prepared.candidate().manifest().digest),
    );
    let mut manifest = decode_manifest(&manifest_bytes);
    let template = manifest.segments[0].clone();

    let mut huge = template.clone();
    huge.segment_id = format!("s-{:064x}", 1u64);
    let huge_digest = ContentDigest::sha256_v1(b"overflow-a");
    huge.object_key = format!("index/segments/{}.seg", huge_digest.to_hex());
    huge.content_digest = *huge_digest.as_bytes();
    // The declared segment total is exactly `u64::MAX`, so the checked-add of
    // the manifest/sidecar disk budget is what must overflow.
    huge.content_length = u64::MAX - 1;

    let mut one = template;
    one.segment_id = format!("s-{:064x}", 2u64);
    let one_digest = ContentDigest::sha256_v1(b"overflow-b");
    one.object_key = format!("index/segments/{}.seg", one_digest.to_hex());
    one.content_digest = *one_digest.as_bytes();
    one.content_length = 1;

    manifest.segments = vec![huge, one];
    let bytes = manifest.encode().expect("encode overflow manifest");
    let selected = upload_manifest(store.fake(), &prefix, 1, &bytes);
    let limits = IndexLimits::default()
        .with_max_snapshot_bytes(u64::MAX)
        .with_segment_limits(SegmentLimits::default().with_accepted_segment_bytes(u64::MAX));
    store.reset();
    let error = block_on(ExternalGenerationReader::open_exact(
        Arc::clone(&store),
        config.clone(),
        schema(),
        registry(),
        limits,
        selected,
    ))
    .expect_err("checked-add overflow must fail");
    assert!(
        matches!(
            error,
            IndexError::ResourceLimit {
                requested: u64::MAX,
                ..
            }
        ),
        "expected a checked overflow resource limit, got {error:?}"
    );
    assert_eq!(store.gets(), 1, "no dependency may be transferred");
    let _ = std::fs::remove_dir_all(&workspace);
}

#[test]
fn t7_no_range_oversize_dependency_is_rejected_before_transfer() {
    let (store, config, prepared) = prepare_empty_generation("t7-norange", &[("a", "alpha")]);
    let prefix = config.prefix().clone();
    let workspace = config.workspace_root().to_path_buf();
    let manifest_bytes = raw(
        store.fake(),
        &prefix,
        &literal_manifest_key(1, prepared.candidate().manifest().digest),
    );
    let manifest = decode_manifest(&manifest_bytes);
    let state_length = manifest
        .mutation_state
        .as_ref()
        .map_or(0, |state| state.content_length);
    assert!(state_length > 0, "fixture has a sidecar");
    let segment = &manifest.segments[0];
    assert!(
        segment.content_length > state_length.max(manifest_bytes.len() as u64),
        "the segment must exceed the aggregate ceiling"
    );
    let aggregate = state_length.max(manifest_bytes.len() as u64);

    let no_ranges = Arc::new(Probe::with_capabilities(
        ObjectStoreCapabilities::IMMUTABLE_BASELINE.with_range_read(false),
    ));
    // Move the fixture objects into the non-range-capable store.
    for reference in &manifest.segments {
        let bytes = raw(store.fake(), &prefix, &reference.object_key);
        seed(no_ranges.fake(), &prefix, &reference.object_key, &bytes);
    }
    if let Some(state) = &manifest.mutation_state {
        let bytes = raw(store.fake(), &prefix, &state.object_key);
        seed(no_ranges.fake(), &prefix, &state.object_key, &bytes);
    }
    seed(
        no_ranges.fake(),
        &prefix,
        &literal_manifest_key(1, prepared.candidate().manifest().digest),
        &manifest_bytes,
    );

    let transfer = RemoteTransferConfig::default()
        .with_chunk_size(aggregate)
        .with_range_threshold(aggregate)
        .with_max_aggregate_response_bytes(aggregate)
        .with_max_total_http_requests(16)
        .with_max_concurrent_ranges(4)
        .with_max_concurrent_segment_fills(4);
    transfer.validate().expect("valid transfer config");
    let error = block_on(ExternalGenerationReader::open_exact(
        no_ranges.clone(),
        config.clone().with_transfer(transfer),
        schema(),
        registry(),
        IndexLimits::default(),
        prepared.candidate().clone(),
    ))
    .expect_err("oversize without range support must fail");
    assert!(
        matches!(
            error,
            IndexError::Storage(StorageError::LimitExceeded { .. })
        ),
        "expected a typed pre-transfer limit, got {error:?}"
    );
    let segment_physical = physical(&prefix, &segment.object_key);
    assert!(
        !no_ranges
            .get_keys()
            .iter()
            .any(|key| key == segment_physical.as_str()),
        "the oversize segment must never be requested"
    );
    assert_no_pointer_or_authority_write(&no_ranges, &prefix);
    let _ = std::fs::remove_dir_all(&workspace);
}

// ---------------------------------------------------------------------------
// F1: the complete preparation budget is enforced before the first PUT.
// ---------------------------------------------------------------------------

/// Build a deterministic candidate with two real writer-produced segments and a
/// real mutation-state sidecar.
fn open_two_segment_writer(
    store: Arc<Probe>,
    config: RemoteConfig,
    limits: IndexLimits,
) -> ExternalPublicationWriter<Probe> {
    let mut writer = block_on(ExternalPublicationWriter::open_from_base(
        Arc::clone(&store),
        config,
        schema(),
        registry(),
        limits,
        RemoteBaseGeneration::Empty,
    ))
    .expect("open empty two-segment writer");
    writer.insert(document("a", "alpha")).expect("insert a");
    writer.insert(document("b", "beta")).expect("insert b");
    assert_eq!(
        writer
            .flush()
            .expect("flush the first segment")
            .segments_flushed,
        1
    );
    writer.insert(document("c", "gamma")).expect("insert c");
    writer
        .apply(MutationRequest::delete(document_key("b")))
        .expect("delete b");
    writer
}

/// Read the writer's locally committed generation-1 manifest and independently
/// derive `(S, M, L)` from it: segment bytes, sidecar bytes and manifest bytes.
fn local_fixture_sizes(config: &RemoteConfig) -> (u64, u64, u64) {
    let workspace = only_external_workspace(config, "external-writer");
    let bytes = std::fs::read(
        workspace
            .join("index")
            .join("manifests")
            .join("g-0000000000000001.manifest"),
    )
    .expect("locally committed manifest");
    let manifest = decode_manifest(&bytes);
    let segments = manifest
        .segments
        .iter()
        .try_fold(0u64, |total, reference| {
            total.checked_add(reference.content_length)
        })
        .expect("checked segment total");
    let sidecar = manifest
        .mutation_state
        .as_ref()
        .map_or(0, |reference| reference.content_length);
    (segments, sidecar, bytes.len() as u64)
}

/// Read the locally committed generation-1 manifest and return the declared
/// per-segment lengths in order, the sidecar length and the manifest length.
fn local_fixture_object_lengths(config: &RemoteConfig) -> (Vec<u64>, u64, u64) {
    let workspace = only_external_workspace(config, "external-writer");
    let bytes = std::fs::read(
        workspace
            .join("index")
            .join("manifests")
            .join("g-0000000000000001.manifest"),
    )
    .expect("locally committed manifest");
    let manifest = decode_manifest(&bytes);
    let segments = manifest
        .segments
        .iter()
        .map(|reference| reference.content_length)
        .collect();
    let sidecar = manifest
        .mutation_state
        .as_ref()
        .map_or(0, |reference| reference.content_length);
    (segments, sidecar, bytes.len() as u64)
}

/// Establish a real writer fixture and return its literal object lengths.
fn writer_fixture_object_lengths(
    name: &str,
    build: impl FnOnce(Arc<Probe>, RemoteConfig) -> ExternalPublicationWriter<Probe>,
) -> (Vec<u64>, u64, u64) {
    let store = probe();
    let config = config(name);
    let root = config.workspace_root().to_path_buf();
    let mut writer = build(Arc::clone(&store), config.clone());
    let prepared = expect_prepared(block_on(writer.prepare_commit()).expect("baseline prepare"));
    assert_eq!(prepared.candidate().generation(), 1);
    let sizes = local_fixture_object_lengths(&config);
    writer.close().expect("close baseline writer");
    let _ = std::fs::remove_dir_all(&root);
    sizes
}

/// Establish the literal `(S, M, L, D)` fixture sizes with default limits.
fn boundary_fixture(name: &str) -> (u64, u64, u64, u64) {
    let store = probe();
    let config = config(name);
    let root = config.workspace_root().to_path_buf();
    let mut writer =
        open_two_segment_writer(Arc::clone(&store), config.clone(), IndexLimits::default());
    let prepared = expect_prepared(block_on(writer.prepare_commit()).expect("baseline prepare"));
    assert_eq!(prepared.candidate().generation(), 1);

    let (segments, sidecar, manifest_length) = local_fixture_sizes(&config);
    let remote_manifest = raw(
        store.fake(),
        config.prefix(),
        &literal_manifest_key(1, prepared.candidate().manifest().digest),
    );
    assert_eq!(remote_manifest.len() as u64, manifest_length);
    let manifest = decode_manifest(&remote_manifest);
    assert_eq!(manifest.segments.len(), 2, "fixture has two real segments");
    assert!(sidecar > 0, "fixture has a real mutation-state sidecar");
    assert_eq!(prepared.candidate().manifest().length, manifest_length);

    let disk = segments
        .checked_add(sidecar)
        .and_then(|total| total.checked_add(manifest_length))
        .and_then(|total| total.checked_add(CURRENT_MAX_BYTES as u64))
        .expect("checked temporary-disk total");
    writer.close().expect("close baseline writer");
    let _ = std::fs::remove_dir_all(&root);
    (segments, sidecar, manifest_length, disk)
}

#[test]
fn f1_preparation_budget_is_checked_before_the_first_put() {
    let (segments, sidecar, manifest_length, disk) = boundary_fixture("f1-budget-fixture");
    assert!(disk > segments && disk > sidecar && disk > manifest_length);

    // One byte short on the temporary-disk total.
    let disk_config = config_with_prefix(
        &RemoteKeyPrefix::parse("d04f/f1-disk-short").expect("prefix"),
        "f1-disk-short",
    )
    .with_transfer(transfer_config().with_max_temp_disk_bytes(disk - 1));
    let store = probe();
    let prefix = disk_config.prefix().clone();
    let root = disk_config.workspace_root().to_path_buf();
    let sentinel = b"d04f-f1-authority-sentinel";
    seed(store.fake(), &prefix, "authority/CURRENT", sentinel);
    let mut writer = open_two_segment_writer(
        Arc::clone(&store),
        disk_config.clone(),
        IndexLimits::default(),
    );
    let error = block_on(writer.prepare_commit()).expect_err("over-budget disk must fail");
    assert!(
        matches!(
            error,
            IndexError::ResourceLimit { limit, requested }
                if limit == disk - 1 && requested == disk
        ),
        "expected the exact typed disk bound, got {error:?}"
    );
    assert_eq!(store.puts(), 0, "no immutable object may be uploaded");
    assert_eq!(store.gets(), 0, "no remote object may be read");
    assert_eq!(store.heads(), 0, "no remote HEAD may be issued");
    assert_eq!(store.deletes(), 0, "external mode must never delete");
    assert_eq!(
        raw(store.fake(), &prefix, "authority/CURRENT"),
        sentinel,
        "the authority pointer sentinel must be preserved"
    );
    assert!(
        !exists(store.fake(), &prefix, "index/CURRENT"),
        "no remote index pointer may be created"
    );
    assert_eq!(
        local_fixture_sizes(&disk_config),
        (segments, sidecar, manifest_length),
        "the failed candidate is the same fixture"
    );
    assert_poisoned(&mut writer);
    writer.close().expect("close poisoned writer");
    assert_no_pointer_or_authority_write(&store, &prefix);
    let _ = std::fs::remove_dir_all(&root);

    // One byte short on the pinned-segment cache capacity.
    let cache_config = config_with_prefix(
        &RemoteKeyPrefix::parse("d04f/f1-cache-short").expect("prefix"),
        "f1-cache-short",
    )
    .with_cache(CacheConfig::new(segments - 1, 4, 1024 * 1024));
    let store = probe();
    let prefix = cache_config.prefix().clone();
    let root = cache_config.workspace_root().to_path_buf();
    let sentinel = b"d04f-f1-authority-sentinel";
    seed(store.fake(), &prefix, "authority/CURRENT", sentinel);
    let mut writer = open_two_segment_writer(
        Arc::clone(&store),
        cache_config.clone(),
        IndexLimits::default(),
    );
    let error = block_on(writer.prepare_commit()).expect_err("over-budget cache must fail");
    assert!(
        matches!(
            error,
            IndexError::ResourceLimit { limit, requested }
                if limit == segments - 1 && requested == segments
        ),
        "expected the exact typed cache bound, got {error:?}"
    );
    assert_eq!(store.puts(), 0, "no immutable object may be uploaded");
    assert_eq!(store.gets(), 0, "no remote object may be read");
    assert_eq!(store.heads(), 0, "no remote HEAD may be issued");
    assert_eq!(store.deletes(), 0, "external mode must never delete");
    assert_eq!(
        raw(store.fake(), &prefix, "authority/CURRENT"),
        sentinel,
        "the authority pointer sentinel must be preserved"
    );
    assert!(
        !exists(store.fake(), &prefix, "index/CURRENT"),
        "no remote index pointer may be created"
    );
    assert_eq!(
        local_fixture_sizes(&cache_config),
        (segments, sidecar, manifest_length),
        "the failed candidate is the same fixture"
    );
    assert_poisoned(&mut writer);
    writer.close().expect("close poisoned writer");
    assert_no_pointer_or_authority_write(&store, &prefix);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn f1_exact_preparation_budget_reaches_prepared_after_read_back() {
    let (segments, _sidecar, manifest_length, disk) = boundary_fixture("f1-exact-fixture");

    let config = config_with_prefix(
        &RemoteKeyPrefix::parse("d04f/f1-exact").expect("prefix"),
        "f1-exact",
    )
    .with_transfer(transfer_config().with_max_temp_disk_bytes(disk))
    .with_cache(CacheConfig::new(segments, 4, 1024 * 1024));
    let store = probe();
    let prefix = config.prefix().clone();
    let root = config.workspace_root().to_path_buf();
    let mut writer =
        open_two_segment_writer(Arc::clone(&store), config.clone(), IndexLimits::default());
    assert_eq!(store.gets(), 0, "an Empty base performs no remote read");
    store.reset();
    let prepared = expect_prepared(block_on(writer.prepare_commit()).expect("exact limits pass"));
    assert_eq!(prepared.candidate().generation(), 1);

    // The exact read-back covers the literal digest-addressed manifest, the
    // declared sidecar and both declared segments.
    let manifest_key = literal_manifest_key(1, prepared.candidate().manifest().digest);
    let manifest_physical = physical(&prefix, &manifest_key);
    let manifest_bytes = raw(store.fake(), &prefix, &manifest_key);
    assert_eq!(manifest_bytes.len() as u64, manifest_length);
    assert_eq!(
        ContentDescriptor::of(&manifest_bytes),
        prepared.candidate().manifest()
    );
    let manifest = decode_manifest(&manifest_bytes);
    assert_eq!(manifest.segments.len(), 2);
    let state = manifest.mutation_state.as_ref().expect("sidecar present");
    let mut expected = vec![
        manifest_physical.as_str().to_owned(),
        physical(&prefix, &state.object_key).as_str().to_owned(),
    ];
    for reference in &manifest.segments {
        expected.push(physical(&prefix, &reference.object_key).as_str().to_owned());
    }
    assert_eq!(
        store.get_keys(),
        expected,
        "read-back must fetch the exact manifest, sidecar and segments"
    );
    assert_eq!(
        store.puts(),
        4,
        "two segments, one sidecar and one manifest"
    );
    assert_no_pointer_or_authority_write(&store, &prefix);

    writer.confirm_publication(&prepared).expect("confirm");
    writer.close().expect("close writer");

    // A fresh exact reader returns the literal expected live/deleted keys.
    let reader = block_on(ExternalGenerationReader::open_exact(
        Arc::clone(&store),
        config.clone(),
        schema(),
        registry(),
        IndexLimits::default(),
        prepared.candidate().clone(),
    ))
    .expect("fresh exact reader");
    assert_eq!(reader.generation(), 1);
    assert_eq!(query(&reader.snapshot(), "alpha"), vec!["a".to_owned()]);
    assert!(
        query(&reader.snapshot(), "beta").is_empty(),
        "the deleted document must not be observable"
    );
    assert_eq!(query(&reader.snapshot(), "gamma"), vec!["c".to_owned()]);
    drop(reader);

    assert_no_pointer_or_authority_write(&store, &prefix);
    let _ = std::fs::remove_dir_all(&root);
}

/// A deterministic single-segment fixture whose mutation-state sidecar is larger
/// than its manifest, so a no-range sidecar ceiling can be tested independently.
fn open_sidecar_heavy_writer(
    store: Arc<Probe>,
    config: RemoteConfig,
) -> ExternalPublicationWriter<Probe> {
    let mut writer = block_on(ExternalPublicationWriter::open_from_base(
        Arc::clone(&store),
        config,
        schema(),
        registry(),
        IndexLimits::default(),
        RemoteBaseGeneration::Empty,
    ))
    .expect("open empty sidecar-heavy writer");
    for index in 0..256u32 {
        writer
            .insert(document(
                &format!("doc-{index:03}"),
                &format!("sidecar token {index}"),
            ))
            .expect("insert sidecar document");
    }
    assert_eq!(
        writer
            .flush()
            .expect("flush the single sidecar-heavy segment")
            .segments_flushed,
        1,
        "the sidecar-heavy fixture must have exactly one segment"
    );
    writer
}

/// A no-range transfer policy whose per-request and per-chunk bounds both fit
/// exactly the supplied aggregate response ceiling.
fn no_range_transfer(aggregate: u64) -> RemoteTransferConfig {
    let transfer = RemoteTransferConfig::default()
        .with_chunk_size(aggregate)
        .with_range_threshold(aggregate)
        .with_max_aggregate_response_bytes(aggregate)
        .with_max_total_http_requests(16)
        .with_max_concurrent_ranges(4)
        .with_max_concurrent_segment_fills(4);
    transfer.validate().expect("valid no-range transfer config");
    transfer
}

fn no_range_probe() -> Arc<Probe> {
    Arc::new(Probe::with_capabilities(
        ObjectStoreCapabilities::IMMUTABLE_BASELINE.with_range_read(false),
    ))
}

/// Prove one external preparation rejection happens before any remote operation.
fn assert_no_range_preparation_rejection(
    name: &str,
    aggregate: u64,
    expected_limit: u64,
    expected_requested: u64,
    expected_sizes: &(Vec<u64>, u64, u64),
    build: impl FnOnce(Arc<Probe>, RemoteConfig) -> ExternalPublicationWriter<Probe>,
) {
    let config = config_with_prefix(
        &RemoteKeyPrefix::parse(format!("d04f/{name}")).expect("prefix"),
        name,
    )
    .with_transfer(no_range_transfer(aggregate));
    let store = no_range_probe();
    let prefix = config.prefix().clone();
    let root = config.workspace_root().to_path_buf();
    let sentinel = b"d04f-f1-no-range-authority-sentinel";
    seed(store.fake(), &prefix, "authority/CURRENT", sentinel);
    let mut writer = build(Arc::clone(&store), config.clone());
    store.reset();
    let error = block_on(writer.prepare_commit()).expect_err("over-ceiling object must fail");
    assert!(
        matches!(
            error,
            IndexError::ResourceLimit { limit, requested }
                if limit == expected_limit && requested == expected_requested
        ),
        "{name}: expected ResourceLimit {{ limit: {expected_limit}, requested: \
         {expected_requested} }}, got {error:?}"
    );
    assert_eq!(
        store.puts(),
        0,
        "{name}: no immutable object may be uploaded"
    );
    assert_eq!(store.gets(), 0, "{name}: no remote object may be read");
    assert_eq!(store.heads(), 0, "{name}: no remote HEAD may be issued");
    assert_eq!(
        store.deletes(),
        0,
        "{name}: external mode must never delete"
    );
    assert!(store.get_keys().is_empty(), "{name}: no GET key recorded");
    assert!(store.put_keys().is_empty(), "{name}: no PUT key recorded");
    assert_eq!(
        raw(store.fake(), &prefix, "authority/CURRENT"),
        sentinel,
        "{name}: the authority pointer sentinel must be preserved"
    );
    assert!(
        !exists(store.fake(), &prefix, "index/CURRENT"),
        "{name}: no remote index pointer may be created"
    );
    assert_eq!(
        &local_fixture_object_lengths(&config),
        expected_sizes,
        "{name}: the failed candidate is the same fixture"
    );
    assert_poisoned(&mut writer);
    writer.close().expect("close poisoned writer");
    assert_no_pointer_or_authority_write(&store, &prefix);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn f1_cache_response_limit_is_checked_before_the_first_put() {
    let (segment_lengths, sidecar, manifest_length) =
        writer_fixture_object_lengths("f1-response-fixture", |store, config| {
            open_two_segment_writer(store, config, IndexLimits::default())
        });
    assert_eq!(segment_lengths.len(), 2, "fixture has two real segments");
    let segments: u64 = segment_lengths.iter().sum();
    let largest = *segment_lengths.iter().max().expect("largest segment");

    // One byte below the largest declared segment in the verified cache's
    // per-object response ceiling. All other bounds admit the candidate.
    let response_config = config_with_prefix(
        &RemoteKeyPrefix::parse("d04f/f1-response-short").expect("prefix"),
        "f1-response-short",
    )
    .with_cache(CacheConfig::new(segments, 4, largest - 1));
    let store = probe();
    let prefix = response_config.prefix().clone();
    let root = response_config.workspace_root().to_path_buf();
    let sentinel = b"d04f-f1-response-authority-sentinel";
    seed(store.fake(), &prefix, "authority/CURRENT", sentinel);
    let mut writer = open_two_segment_writer(
        Arc::clone(&store),
        response_config.clone(),
        IndexLimits::default(),
    );
    store.reset();
    let error = block_on(writer.prepare_commit()).expect_err("over-response segment must fail");
    assert!(
        matches!(
            error,
            IndexError::ResourceLimit { limit, requested }
                if limit == largest - 1 && requested == largest
        ),
        "expected the exact cache response bound, got {error:?}"
    );
    assert_eq!(store.puts(), 0, "no immutable object may be uploaded");
    assert_eq!(store.gets(), 0, "no remote object may be read");
    assert_eq!(store.heads(), 0, "no remote HEAD may be issued");
    assert_eq!(store.deletes(), 0, "external mode must never delete");
    assert_eq!(
        raw(store.fake(), &prefix, "authority/CURRENT"),
        sentinel,
        "the authority pointer sentinel must be preserved"
    );
    assert!(
        !exists(store.fake(), &prefix, "index/CURRENT"),
        "no remote index pointer may be created"
    );
    assert_eq!(
        local_fixture_object_lengths(&response_config),
        (segment_lengths.clone(), sidecar, manifest_length),
        "the failed candidate is the same fixture"
    );
    assert_poisoned(&mut writer);
    writer.close().expect("close poisoned writer");
    assert_no_pointer_or_authority_write(&store, &prefix);
    let _ = std::fs::remove_dir_all(&root);

    // Equality is admitted and still requires the exact independent read-back.
    let exact_config = config_with_prefix(
        &RemoteKeyPrefix::parse("d04f/f1-response-exact").expect("prefix"),
        "f1-response-exact",
    )
    .with_cache(CacheConfig::new(segments, 4, largest));
    let store = probe();
    let prefix = exact_config.prefix().clone();
    let root = exact_config.workspace_root().to_path_buf();
    let mut writer = open_two_segment_writer(
        Arc::clone(&store),
        exact_config.clone(),
        IndexLimits::default(),
    );
    store.reset();
    let prepared =
        expect_prepared(block_on(writer.prepare_commit()).expect("exact response limit passes"));
    let manifest_key = literal_manifest_key(1, prepared.candidate().manifest().digest);
    let manifest_bytes = raw(store.fake(), &prefix, &manifest_key);
    assert_eq!(manifest_bytes.len() as u64, manifest_length);
    let manifest = decode_manifest(&manifest_bytes);
    let state = manifest.mutation_state.as_ref().expect("sidecar present");
    let mut expected = vec![
        physical(&prefix, &manifest_key).as_str().to_owned(),
        physical(&prefix, &state.object_key).as_str().to_owned(),
    ];
    for reference in &manifest.segments {
        expected.push(physical(&prefix, &reference.object_key).as_str().to_owned());
    }
    assert_eq!(
        store.get_keys(),
        expected,
        "read-back must fetch the exact manifest, sidecar and segments"
    );
    assert_eq!(
        store.puts(),
        4,
        "two segments, one sidecar and one manifest"
    );
    assert_no_pointer_or_authority_write(&store, &prefix);
    writer.confirm_publication(&prepared).expect("confirm");
    writer.close().expect("close writer");

    let reader = block_on(ExternalGenerationReader::open_exact(
        Arc::clone(&store),
        exact_config.clone(),
        schema(),
        registry(),
        IndexLimits::default(),
        prepared.candidate().clone(),
    ))
    .expect("fresh exact reader");
    assert_eq!(query(&reader.snapshot(), "alpha"), vec!["a".to_owned()]);
    assert!(query(&reader.snapshot(), "beta").is_empty());
    assert_eq!(query(&reader.snapshot(), "gamma"), vec!["c".to_owned()]);
    drop(reader);
    assert_no_pointer_or_authority_write(&store, &prefix);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn f1_no_range_per_object_limit_is_checked_before_the_first_put() {
    let fixture = writer_fixture_object_lengths("f1-norange-fixture", |store, config| {
        open_two_segment_writer(store, config, IndexLimits::default())
    });
    let (segment_lengths, sidecar, manifest_length) = fixture.clone();
    let largest_segment = *segment_lengths.iter().max().expect("largest segment");
    assert!(
        manifest_length < largest_segment && sidecar < largest_segment,
        "the segment fixture must exceed its metadata objects"
    );

    // One over the manifest's own whole-object ceiling.
    assert_no_range_preparation_rejection(
        "f1-norange-manifest",
        manifest_length - 1,
        manifest_length - 1,
        manifest_length,
        &fixture,
        |store, config| open_two_segment_writer(store, config, IndexLimits::default()),
    );

    // One over the segment's own whole-object ceiling. The manifest and sidecar
    // both fit the ceiling, so the segment is the first excess.
    assert_no_range_preparation_rejection(
        "f1-norange-segment",
        largest_segment - 1,
        largest_segment - 1,
        largest_segment,
        &fixture,
        |store, config| open_two_segment_writer(store, config, IndexLimits::default()),
    );

    // One over the sidecar's own whole-object ceiling, using a deterministic
    // single-segment fixture whose sidecar exceeds its manifest.
    let sidecar_fixture =
        writer_fixture_object_lengths("f1-norange-sidecar-fixture", |store, config| {
            open_sidecar_heavy_writer(store, config)
        });
    let (sidecar_segments, sidecar_length, sidecar_manifest) = sidecar_fixture.clone();
    assert_eq!(sidecar_segments.len(), 1, "sidecar fixture has one segment");
    assert!(
        sidecar_length > sidecar_manifest,
        "the sidecar must exceed the manifest for this fixture"
    );
    assert_no_range_preparation_rejection(
        "f1-norange-sidecar",
        sidecar_length - 1,
        sidecar_length - 1,
        sidecar_length,
        &sidecar_fixture,
        open_sidecar_heavy_writer,
    );
}

#[test]
fn f1_no_range_exact_object_ceiling_is_admitted_after_read_back() {
    let (segment_lengths, sidecar, manifest_length) =
        writer_fixture_object_lengths("f1-norange-exact-fixture", |store, config| {
            open_two_segment_writer(store, config, IndexLimits::default())
        });
    let aggregate = segment_lengths
        .iter()
        .copied()
        .chain(std::iter::once(sidecar))
        .chain(std::iter::once(manifest_length))
        .max()
        .expect("declared object lengths");
    let config = config_with_prefix(
        &RemoteKeyPrefix::parse("d04f/f1-norange-exact").expect("prefix"),
        "f1-norange-exact",
    )
    .with_transfer(no_range_transfer(aggregate));
    let store = no_range_probe();
    let prefix = config.prefix().clone();
    let root = config.workspace_root().to_path_buf();
    let sentinel = b"d04f-f1-norange-exact-authority-sentinel";
    seed(store.fake(), &prefix, "authority/CURRENT", sentinel);
    let mut writer =
        open_two_segment_writer(Arc::clone(&store), config.clone(), IndexLimits::default());
    store.reset();
    let prepared =
        expect_prepared(block_on(writer.prepare_commit()).expect("exact no-range ceiling passes"));

    let manifest_key = literal_manifest_key(1, prepared.candidate().manifest().digest);
    let manifest_bytes = raw(store.fake(), &prefix, &manifest_key);
    let manifest = decode_manifest(&manifest_bytes);
    let state = manifest.mutation_state.as_ref().expect("sidecar present");
    let mut expected = vec![
        physical(&prefix, &manifest_key).as_str().to_owned(),
        physical(&prefix, &state.object_key).as_str().to_owned(),
    ];
    for reference in &manifest.segments {
        expected.push(physical(&prefix, &reference.object_key).as_str().to_owned());
    }
    assert_eq!(
        store.get_keys(),
        expected,
        "read-back must fetch the exact manifest, sidecar and segments"
    );
    assert_eq!(
        store.puts(),
        4,
        "two segments, one sidecar and one manifest"
    );
    assert_eq!(
        raw(store.fake(), &prefix, "authority/CURRENT"),
        sentinel,
        "the authority pointer sentinel must be preserved"
    );
    assert!(!exists(store.fake(), &prefix, "index/CURRENT"));
    writer.confirm_publication(&prepared).expect("confirm");
    writer.close().expect("close writer");

    // A fresh cold reader on the same no-range capability re-materializes the
    // exact generation with equality-at-ceiling whole GETs.
    let reader = block_on(ExternalGenerationReader::open_exact(
        Arc::clone(&store),
        config.clone(),
        schema(),
        registry(),
        IndexLimits::default(),
        prepared.candidate().clone(),
    ))
    .expect("fresh no-range exact reader");
    assert_eq!(query(&reader.snapshot(), "alpha"), vec!["a".to_owned()]);
    assert!(query(&reader.snapshot(), "beta").is_empty());
    assert_eq!(query(&reader.snapshot(), "gamma"), vec!["c".to_owned()]);
    drop(reader);
    assert_no_pointer_or_authority_write(&store, &prefix);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn f1_range_capable_store_admits_over_aggregate_segment_in_bounded_chunks() {
    let (segment_lengths, sidecar, manifest_length) =
        writer_fixture_object_lengths("f1-range-fixture", |store, config| {
            open_two_segment_writer(store, config, IndexLimits::default())
        });
    let largest_segment = *segment_lengths.iter().max().expect("largest segment");
    // The aggregate response ceiling is one byte below the largest segment, so
    // only bounded ranged chunks may transfer it.
    let aggregate = largest_segment - 1;
    let chunk = (aggregate / 4).max(1);
    let transfer = RemoteTransferConfig::default()
        .with_chunk_size(chunk)
        .with_range_threshold(chunk)
        .with_max_aggregate_response_bytes(aggregate)
        .with_max_total_http_requests(32)
        .with_max_concurrent_ranges(4)
        .with_max_concurrent_segment_fills(4);
    transfer.validate().expect("valid range transfer config");

    let config = config_with_prefix(
        &RemoteKeyPrefix::parse("d04f/f1-range-over-ceiling").expect("prefix"),
        "f1-range-over-ceiling",
    )
    .with_transfer(transfer);
    let store = probe();
    let prefix = config.prefix().clone();
    let root = config.workspace_root().to_path_buf();
    let mut writer =
        open_two_segment_writer(Arc::clone(&store), config.clone(), IndexLimits::default());
    store.reset();
    let prepared =
        expect_prepared(block_on(writer.prepare_commit()).expect("ranged read-back passes"));

    let manifest_key = literal_manifest_key(1, prepared.candidate().manifest().digest);
    let manifest_bytes = raw(store.fake(), &prefix, &manifest_key);
    let manifest = decode_manifest(&manifest_bytes);
    let state = manifest.mutation_state.as_ref().expect("sidecar present");
    let mut expected = vec![
        physical(&prefix, &manifest_key).as_str().to_owned(),
        physical(&prefix, &state.object_key).as_str().to_owned(),
    ];
    for reference in &manifest.segments {
        expected.push(physical(&prefix, &reference.object_key).as_str().to_owned());
    }
    let mut observed = store.get_keys();
    observed.sort();
    observed.dedup();
    let mut expected_sorted = expected;
    expected_sorted.sort();
    assert_eq!(
        observed, expected_sorted,
        "read-back must fetch the exact manifest, sidecar and segments"
    );
    assert_eq!(
        store.puts(),
        4,
        "two segments, one sidecar and one manifest"
    );

    // The over-ceiling segment was transferred as multiple bounded ranges, not
    // as one whole GET.
    let over = manifest
        .segments
        .iter()
        .find(|reference| reference.content_length > aggregate)
        .expect("fixture has an over-ceiling segment");
    let over_physical = physical(&prefix, &over.object_key).as_str().to_owned();
    assert!(
        store
            .get_keys()
            .iter()
            .filter(|key| **key == over_physical)
            .count()
            >= 2,
        "the over-ceiling segment must use bounded ranges"
    );
    assert!(sidecar > 0, "fixture has a real sidecar");
    assert!(manifest_length > 0 && largest_segment > aggregate);
    writer.confirm_publication(&prepared).expect("confirm");
    writer.close().expect("close writer");

    let reader = block_on(ExternalGenerationReader::open_exact(
        Arc::clone(&store),
        config.clone(),
        schema(),
        registry(),
        IndexLimits::default(),
        prepared.candidate().clone(),
    ))
    .expect("fresh ranged exact reader");
    assert_eq!(query(&reader.snapshot(), "alpha"), vec!["a".to_owned()]);
    assert!(query(&reader.snapshot(), "beta").is_empty());
    assert_eq!(query(&reader.snapshot(), "gamma"), vec!["c".to_owned()]);
    drop(reader);
    assert_no_pointer_or_authority_write(&store, &prefix);
    let _ = std::fs::remove_dir_all(&root);
}

// ---------------------------------------------------------------------------
// T8: competing same-generation candidates occupy distinct immutable keys.
// ---------------------------------------------------------------------------

#[test]
fn t8_competing_candidates_are_distinct_and_do_not_touch_the_pointer() {
    let store = probe();
    let config = config("t8");
    let workspace = config.workspace_root().to_path_buf();
    let prefix = config.prefix().clone();

    // Independently seeded authority sentinel and no remote index/CURRENT.
    let sentinel = b"d04f-authority-sentinel";
    seed(store.fake(), &prefix, "authority/CURRENT", sentinel);
    assert!(!exists(store.fake(), &prefix, "index/CURRENT"));

    let mut left = block_on(ExternalPublicationWriter::open_from_base(
        Arc::clone(&store),
        config.clone(),
        schema(),
        registry(),
        IndexLimits::default(),
        RemoteBaseGeneration::Empty,
    ))
    .expect("left writer");
    left.insert(document("l", "left only")).expect("insert");
    let left_prepared = expect_prepared(block_on(left.prepare_commit()).expect("prepare"));
    left.close().expect("close");

    let mut right = block_on(ExternalPublicationWriter::open_from_base(
        Arc::clone(&store),
        config.clone(),
        schema(),
        registry(),
        IndexLimits::default(),
        RemoteBaseGeneration::Empty,
    ))
    .expect("right writer");
    right.insert(document("r", "right only")).expect("insert");
    let right_prepared = expect_prepared(block_on(right.prepare_commit()).expect("prepare"));
    right.close().expect("close");

    assert_eq!(left_prepared.candidate().generation(), 1);
    assert_eq!(right_prepared.candidate().generation(), 1);
    assert_ne!(
        left_prepared.candidate().manifest(),
        right_prepared.candidate().manifest()
    );
    let left_key = literal_manifest_key(1, left_prepared.candidate().manifest().digest);
    let right_key = literal_manifest_key(1, right_prepared.candidate().manifest().digest);
    assert_ne!(left_key, right_key);
    let left_bytes = raw(store.fake(), &prefix, &left_key);
    let right_bytes = raw(store.fake(), &prefix, &right_key);
    assert_eq!(
        ContentDescriptor::of(&left_bytes),
        left_prepared.candidate().manifest()
    );
    assert_eq!(
        ContentDescriptor::of(&right_bytes),
        right_prepared.candidate().manifest()
    );

    // Identical bytes reuse the same immutable key idempotently.
    let mut twin = block_on(ExternalPublicationWriter::open_from_base(
        Arc::clone(&store),
        config.clone(),
        schema(),
        registry(),
        IndexLimits::default(),
        RemoteBaseGeneration::Empty,
    ))
    .expect("twin writer");
    twin.insert(document("l", "left only")).expect("insert");
    let twin_prepared = expect_prepared(block_on(twin.prepare_commit()).expect("prepare"));
    twin.close().expect("close");
    assert_eq!(
        twin_prepared.candidate().manifest(),
        left_prepared.candidate().manifest()
    );
    assert_eq!(raw(store.fake(), &prefix, &left_key), left_bytes);

    // The authority sentinel and the remote index/CURRENT are untouched.
    assert_eq!(raw(store.fake(), &prefix, "authority/CURRENT"), sentinel);
    assert!(!exists(store.fake(), &prefix, "index/CURRENT"));
    assert_no_pointer_or_authority_write(&store, &prefix);
    let _ = std::fs::remove_dir_all(&workspace);
}

// ---------------------------------------------------------------------------
// T9: standalone remote writer regression, including literal CURRENT v1 bytes.
// ---------------------------------------------------------------------------

#[test]
fn t9_standalone_writer_preserves_current_v1_bytes_and_reopen() {
    let store = probe();
    let config = config("t9");
    let workspace = config.workspace_root().to_path_buf();
    let prefix = config.prefix().clone();

    let index = block_on(RemoteIndex::create(
        Arc::clone(&store),
        config.clone(),
        schema(),
        registry(),
        IndexLimits::default(),
    ))
    .expect("create");
    let mut writer = block_on(index.writer()).expect("writer");
    writer.insert(document("a", "alpha")).expect("insert");
    let first = block_on(writer.commit()).expect("first commit");
    assert_eq!(first.generation, 1);
    assert!(!first.no_op);

    // The local CURRENT is byte-for-byte the strict v1 encoding of the exact
    // remote generation-only manifest.
    let manifest_logical = "index/manifests/g-0000000000000001.manifest";
    let manifest_bytes = raw(store.fake(), &prefix, manifest_logical);
    let descriptor = ContentDescriptor::of(&manifest_bytes);
    let expected_current = format!(
        "QUERVANT-CURRENT 1\ngeneration=0000000000000001\nmanifest={manifest_logical}\nlength={}\nsha256={}\n",
        descriptor.length,
        descriptor.digest.to_hex()
    );
    let writer_workspace = only_external_workspace(&config, "writer-");
    let local_current =
        std::fs::read(writer_workspace.join("index/CURRENT")).expect("local CURRENT");
    assert_eq!(local_current, expected_current.as_bytes());
    assert_eq!(
        quervant_core::index::CurrentPointer::parse(&local_current)
            .expect("valid CURRENT")
            .encode()
            .expect("re-encode"),
        local_current
    );

    // Second commit advances; a third, empty commit is a no-op.
    writer.insert(document("b", "beta")).expect("insert");
    let second = block_on(writer.commit()).expect("second commit");
    assert_eq!(second.generation, 2);
    let puts = store.puts();
    let no_op = block_on(writer.commit()).expect("no-op commit");
    assert!(no_op.no_op);
    assert_eq!(no_op.generation, 2);
    assert_eq!(store.puts(), puts);
    drop(writer);

    // Two cooperating writers hydrate the same base; the loser gets a typed
    // conflict and never mutates the pointer.
    let mut stale = block_on(index.writer()).expect("stale writer");
    let mut winner = block_on(index.writer()).expect("winner");
    stale.insert(document("c", "charlie")).expect("insert");
    winner.insert(document("d", "delta")).expect("insert");
    assert_eq!(
        block_on(winner.commit()).expect("winner commit").generation,
        3
    );
    let conflict = block_on(stale.commit()).expect_err("stale commit must conflict");
    assert!(matches!(conflict, IndexError::RemoteConflict { .. }));
    assert!(matches!(
        stale.insert(document("e", "echo")),
        Err(IndexError::RemoteConflict { .. })
    ));

    // Cold reopen from the remote store observes the winner's generation.
    drop(index);
    std::fs::remove_dir_all(&workspace).expect("remove disposable workspace");
    let reopened = block_on(RemoteIndex::open_existing(
        Arc::clone(&store),
        config.clone(),
        schema(),
        registry(),
        IndexLimits::default(),
    ))
    .expect("cold reopen");
    assert_eq!(reopened.generation(), Some(3));
    assert_eq!(query(&reopened.snapshot(), "alpha"), vec!["a".to_owned()]);
    assert_eq!(query(&reopened.snapshot(), "delta"), vec!["d".to_owned()]);
    let _ = std::fs::remove_dir_all(&workspace);
}

// ---------------------------------------------------------------------------
// F1: every exclusive workspace is owned until its handles finish.
// ---------------------------------------------------------------------------

#[test]
fn f1a_owned_workspaces_release_and_preexisting_paths_survive() {
    let (store, config, prepared) =
        prepare_empty_generation("f1a", &[("a", "alpha"), ("b", "beta")]);
    let root = config.workspace_root().to_path_buf();
    let sentinel = root.join("sibling-sentinel.bin");
    std::fs::write(&sentinel, b"sibling sentinel bytes").expect("sentinel");
    let selected = prepared.candidate().clone();

    // A successful exact reader owns its child and releases it on ordinary drop;
    // a retained snapshot still answers the in-memory committed documents.
    let reader = block_on(ExternalGenerationReader::open_exact(
        Arc::clone(&store),
        config.clone(),
        schema(),
        registry(),
        IndexLimits::default(),
        selected.clone(),
    ))
    .expect("open exact reader");
    let reader_workspace = only_external_workspace(&config, "external-reader");
    assert!(reader_workspace.is_dir(), "the reader must own its child");
    let snapshot = reader.snapshot();
    assert_eq!(query(&snapshot, "alpha"), vec!["a".to_owned()]);
    drop(reader);
    assert!(
        !reader_workspace.exists(),
        "ordinary reader drop must remove its owned child"
    );
    assert_eq!(query(&snapshot, "alpha"), vec!["a".to_owned()]);
    assert_eq!(query(&snapshot, "beta"), vec!["b".to_owned()]);
    assert!(
        sentinel.is_file(),
        "a sibling file must survive reader drop"
    );

    // A deliberately pre-existing directory under the exact previously owned
    // name is never reused or removed, and the new owned child is still
    // removed on drop.
    std::fs::create_dir(&reader_workspace).expect("pre-existing collision directory");
    let keep = reader_workspace.join("keep.bin");
    std::fs::write(&keep, b"pre-existing bytes").expect("keep file");
    let second = block_on(ExternalGenerationReader::open_exact(
        Arc::clone(&store),
        config.clone(),
        schema(),
        registry(),
        IndexLimits::default(),
        selected.clone(),
    ))
    .expect("open exact reader again");
    let workspaces = external_workspaces(&config, "external-reader");
    assert_eq!(
        workspaces.len(),
        2,
        "the pre-existing collision directory and the new owned child both exist"
    );
    let second_workspace = workspaces
        .into_iter()
        .find(|path| *path != reader_workspace)
        .expect("new owned child");
    assert!(second_workspace.is_dir());
    drop(second);
    assert!(!second_workspace.exists(), "the new owned child is removed");
    assert!(
        reader_workspace.is_dir(),
        "a pre-existing collision directory is never deleted"
    );
    assert_eq!(
        std::fs::read(&keep).expect("pre-existing file survives"),
        b"pre-existing bytes"
    );
    std::fs::remove_dir_all(&reader_workspace).expect("remove collision fixture");

    // An ordinary writer drop without `close` in a usable state.
    let usable = block_on(ExternalPublicationWriter::open_from_base(
        Arc::clone(&store),
        config.clone(),
        schema(),
        registry(),
        IndexLimits::default(),
        RemoteBaseGeneration::Empty,
    ))
    .expect("open usable writer to drop");
    let usable_workspace = only_external_workspace(&config, "external-writer");
    assert!(usable_workspace.is_dir());
    drop(usable);
    assert!(
        !usable_workspace.exists(),
        "ordinary writer drop must remove its owned child"
    );

    // `close` in a usable state.
    let usable = block_on(ExternalPublicationWriter::open_from_base(
        Arc::clone(&store),
        config.clone(),
        schema(),
        registry(),
        IndexLimits::default(),
        RemoteBaseGeneration::Empty,
    ))
    .expect("open usable writer to close");
    let usable_workspace = only_external_workspace(&config, "external-writer");
    usable.close().expect("close usable writer");
    assert!(
        !usable_workspace.exists(),
        "close must remove the owned child"
    );

    // `close` in a pending state.
    let mut pending = block_on(ExternalPublicationWriter::open_from_base(
        Arc::clone(&store),
        config.clone(),
        schema(),
        registry(),
        IndexLimits::default(),
        RemoteBaseGeneration::Empty,
    ))
    .expect("open pending writer");
    pending
        .insert(document("p", "pending alpha"))
        .expect("insert");
    let prepared_pending = expect_prepared(block_on(pending.prepare_commit()).expect("prepare"));
    assert_eq!(prepared_pending.candidate().generation(), 1);
    let pending_workspace = only_external_workspace(&config, "external-writer");
    assert!(pending_workspace.is_dir());
    pending.close().expect("close pending writer");
    assert!(
        !pending_workspace.exists(),
        "close must remove the owned child"
    );

    // Ordinary drop in a pending state.
    let mut dropped = block_on(ExternalPublicationWriter::open_from_base(
        Arc::clone(&store),
        config.clone(),
        schema(),
        registry(),
        IndexLimits::default(),
        RemoteBaseGeneration::Empty,
    ))
    .expect("open writer to drop while pending");
    dropped
        .insert(document("q", "dropped beta"))
        .expect("insert");
    expect_prepared(block_on(dropped.prepare_commit()).expect("prepare"));
    let dropped_workspace = only_external_workspace(&config, "external-writer");
    assert!(dropped_workspace.is_dir());
    drop(dropped);
    assert!(
        !dropped_workspace.exists(),
        "ordinary drop must remove the pending writer child"
    );

    assert_eq!(
        std::fs::read(&sentinel).expect("sibling sentinel survives"),
        b"sibling sentinel bytes"
    );
    assert_no_pointer_or_authority_write(&store, config.prefix());
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn f1b_cancelled_and_failed_opens_release_only_their_own_child() {
    let (store, config, prepared) =
        prepare_empty_generation("f1b", &[("a", "alpha"), ("b", "beta")]);
    let root = config.workspace_root().to_path_buf();
    let sentinel = root.join("sibling-sentinel.bin");
    std::fs::write(&sentinel, b"sibling sentinel bytes").expect("sentinel");
    let selected = prepared.candidate().clone();

    // A future dropped before its first poll creates no child at all.
    drop(ExternalPublicationWriter::open_from_base(
        Arc::clone(&store),
        config.clone(),
        schema(),
        registry(),
        IndexLimits::default(),
        RemoteBaseGeneration::Committed(selected.clone()),
    ));
    drop(ExternalGenerationReader::open_exact(
        Arc::clone(&store),
        config.clone(),
        schema(),
        registry(),
        IndexLimits::default(),
        selected.clone(),
    ));
    drop(verify_remote_generation(
        Arc::clone(&store),
        config.clone(),
        schema(),
        registry(),
        IndexLimits::default(),
        selected.clone(),
    ));
    for label in ["external-writer", "external-reader", "external-verify"] {
        assert!(
            external_workspaces(&config, label).is_empty(),
            "an unpolled {label} future must create no child"
        );
    }

    // `open_from_base` parked at the manifest GET after creating its child.
    let gate = Arc::new(IoGate::default());
    store.set_get_gate("index/manifests/", Arc::clone(&gate));
    {
        let mut future = Box::pin(ExternalPublicationWriter::open_from_base(
            Arc::clone(&store),
            config.clone(),
            schema(),
            registry(),
            IndexLimits::default(),
            RemoteBaseGeneration::Committed(selected.clone()),
        ));
        drive_until_gate(&mut future, &gate);
        assert_eq!(
            external_workspaces(&config, "external-writer").len(),
            1,
            "the writer child exists while its manifest GET is parked"
        );
        drop(future);
    }
    store.clear_get_gate();
    assert!(
        external_workspaces(&config, "external-writer").is_empty(),
        "a cancelled open_from_base must remove its owned child"
    );

    // `open_exact` parked at the manifest GET.
    let gate = Arc::new(IoGate::default());
    store.set_get_gate("index/manifests/", Arc::clone(&gate));
    {
        let mut future = Box::pin(ExternalGenerationReader::open_exact(
            Arc::clone(&store),
            config.clone(),
            schema(),
            registry(),
            IndexLimits::default(),
            selected.clone(),
        ));
        drive_until_gate(&mut future, &gate);
        assert_eq!(external_workspaces(&config, "external-reader").len(), 1);
        drop(future);
    }
    store.clear_get_gate();
    assert!(
        external_workspaces(&config, "external-reader").is_empty(),
        "a cancelled open_exact must remove its owned child"
    );

    // `verify_remote_generation` parked at the manifest GET.
    let gate = Arc::new(IoGate::default());
    store.set_get_gate("index/manifests/", Arc::clone(&gate));
    {
        let mut future = Box::pin(verify_remote_generation(
            Arc::clone(&store),
            config.clone(),
            schema(),
            registry(),
            IndexLimits::default(),
            selected.clone(),
        ));
        drive_until_gate(&mut future, &gate);
        assert_eq!(external_workspaces(&config, "external-verify").len(), 1);
        drop(future);
    }
    store.clear_get_gate();
    assert!(
        external_workspaces(&config, "external-verify").is_empty(),
        "a cancelled verification must remove its owned child"
    );

    // An exact read parked during a staged segment GET: the child exists and is
    // already partially materialized when the future is dropped.
    let gate = Arc::new(IoGate::default());
    store.set_get_gate("index/segments/", Arc::clone(&gate));
    {
        let mut future = Box::pin(ExternalGenerationReader::open_exact(
            Arc::clone(&store),
            config.clone(),
            schema(),
            registry(),
            IndexLimits::default(),
            selected.clone(),
        ));
        drive_until_gate(&mut future, &gate);
        let children = external_workspaces(&config, "external-reader");
        assert_eq!(children.len(), 1);
        assert!(
            !walk_files(&children[0]).is_empty(),
            "the parked read already staged local files"
        );
        drop(future);
    }
    store.clear_get_gate();
    assert!(
        external_workspaces(&config, "external-reader").is_empty(),
        "a cancelled partially materialized read must remove its child"
    );

    // An initial-open error removes its owned child.
    let wrong_digest = RemoteGeneration::new(
        1,
        ContentDescriptor::new(
            selected.manifest().length,
            ContentDigest::sha256_v1(b"absent manifest bytes"),
        ),
    )
    .expect("valid identity");
    let error = block_on(ExternalGenerationReader::open_exact(
        Arc::clone(&store),
        config.clone(),
        schema(),
        registry(),
        IndexLimits::default(),
        wrong_digest,
    ))
    .expect_err("an absent manifest must fail");
    assert!(
        matches!(error, IndexError::Storage(StorageError::NotFound { .. })),
        "expected a typed absence, got {error:?}"
    );
    assert!(
        external_workspaces(&config, "external-reader").is_empty(),
        "an initial-open error must remove its owned child"
    );

    // A successful verification removes its own child before returning.
    block_on(verify_remote_generation(
        Arc::clone(&store),
        config.clone(),
        schema(),
        registry(),
        IndexLimits::default(),
        selected.clone(),
    ))
    .expect("verification succeeds");
    assert!(
        external_workspaces(&config, "external-verify").is_empty(),
        "a successful verification must remove its owned child"
    );
    assert!(sentinel.is_file());
    let _ = std::fs::remove_dir_all(&root);
}

// ---------------------------------------------------------------------------
// F2: preparation independently reads the exact candidate back from storage.
// ---------------------------------------------------------------------------

#[test]
fn f2a_preparation_reads_back_exactly_the_uploaded_candidate() {
    let store = probe();
    let config = config("f2a");
    let root = config.workspace_root().to_path_buf();
    let prefix = config.prefix().clone();

    let mut writer = block_on(ExternalPublicationWriter::open_from_base(
        Arc::clone(&store),
        config.clone(),
        schema(),
        registry(),
        IndexLimits::default(),
        RemoteBaseGeneration::Empty,
    ))
    .expect("open empty");
    writer.insert(document("a", "alpha")).expect("insert a");
    writer.insert(document("b", "beta")).expect("insert b");
    writer
        .apply(MutationRequest::delete(document_key("b")))
        .expect("delete b");
    assert_eq!(store.gets(), 0, "an Empty base performs no remote read");
    store.reset();
    let prepared = expect_prepared(block_on(writer.prepare_commit()).expect("prepare"));
    assert_eq!(prepared.candidate().generation(), 1);

    // The exact uploaded manifest is the last immutable PUT and is re-read.
    let manifest_key = literal_manifest_key(1, prepared.candidate().manifest().digest);
    let manifest_physical = physical(&prefix, &manifest_key);
    let manifest_bytes = raw(store.fake(), &prefix, &manifest_key);
    assert_eq!(
        ContentDescriptor::of(&manifest_bytes),
        prepared.candidate().manifest()
    );
    let puts = store.put_keys();
    assert_eq!(
        puts.last().map(String::as_str),
        Some(manifest_physical.as_str()),
        "the manifest is uploaded last, before the read-back"
    );

    // Read-back covers exactly the manifest, the sidecar and every declared
    // segment, each under its literal canonical key.
    let manifest = decode_manifest(&manifest_bytes);
    let state = manifest.mutation_state.as_ref().expect("sidecar present");
    let state_physical = physical(&prefix, &state.object_key);
    let mut expected = vec![
        manifest_physical.as_str().to_owned(),
        state_physical.as_str().to_owned(),
    ];
    for reference in &manifest.segments {
        expected.push(physical(&prefix, &reference.object_key).as_str().to_owned());
    }
    assert_eq!(
        store.get_keys(),
        expected,
        "preparation must read back the exact manifest, sidecar and segments"
    );
    assert_no_pointer_or_authority_write(&store, &prefix);

    // The read-back candidate is independently re-openable and exact.
    let reader = block_on(ExternalGenerationReader::open_exact(
        Arc::clone(&store),
        config.clone(),
        schema(),
        registry(),
        IndexLimits::default(),
        prepared.candidate().clone(),
    ))
    .expect("fresh exact reader");
    assert_eq!(query(&reader.snapshot(), "alpha"), vec!["a".to_owned()]);
    assert!(
        query(&reader.snapshot(), "beta").is_empty(),
        "the deleted document must not be observable"
    );
    drop(reader);

    writer.confirm_publication(&prepared).expect("confirm");
    writer.close().expect("close");
    assert_no_pointer_or_authority_write(&store, &prefix);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn f2b_failed_read_back_after_successful_puts_requires_recovery() {
    let store = probe();
    let config = config("f2b");
    let root = config.workspace_root().to_path_buf();
    let prefix = config.prefix().clone();

    // A manifest read fault after every immutable PUT succeeded.
    store.fault_get("index/manifests/", GetFault::Fail);
    let mut poisoned = block_on(ExternalPublicationWriter::open_from_base(
        Arc::clone(&store),
        config.clone(),
        schema(),
        registry(),
        IndexLimits::default(),
        RemoteBaseGeneration::Empty,
    ))
    .expect("open empty");
    poisoned.insert(document("a", "alpha")).expect("insert");
    poisoned
        .apply(MutationRequest::delete(document_key("a")))
        .expect("delete");
    let error = block_on(poisoned.prepare_commit()).expect_err("read-back must fail");
    assert!(
        matches!(error, IndexError::Storage(_)),
        "expected a typed storage failure, got {error:?}"
    );
    assert_eq!(
        store.puts(),
        3,
        "one segment, one sidecar and one manifest uploaded"
    );
    let puts = store.put_keys();
    assert!(
        puts.iter()
            .any(|key| key.contains("/index/manifests/g-0000000000000001-")),
        "the exact manifest PUT preceded the failed read-back"
    );
    assert_no_pointer_or_authority_write(&store, &prefix);
    assert_poisoned(&mut poisoned);
    poisoned.close().expect("close poisoned writer");

    // The one-shot fault is consumed: an independent verifier now succeeds on
    // the exact bytes the failed preparation uploaded.
    let manifest_physical = puts
        .iter()
        .find(|key| key.contains("/index/manifests/g-0000000000000001-"))
        .expect("manifest key")
        .clone();
    let manifest_bytes = store
        .fake()
        .object(&ObjectKey::parse(manifest_physical).expect("physical key"))
        .expect("stored manifest bytes");
    let selected = RemoteGeneration::new(1, ContentDescriptor::of(&manifest_bytes))
        .expect("uploaded manifest identity");
    block_on(verify_remote_generation(
        Arc::clone(&store),
        config.clone(),
        schema(),
        registry(),
        IndexLimits::default(),
        selected.clone(),
    ))
    .expect("the uploaded candidate is independently valid");

    // The poisoned writer still requires a newly externally validated base.
    store.reset();
    let mut recovered = block_on(ExternalPublicationWriter::open_from_base(
        Arc::clone(&store),
        config.clone(),
        schema(),
        registry(),
        IndexLimits::default(),
        RemoteBaseGeneration::Committed(selected),
    ))
    .expect("open from the newly validated base");
    recovered.insert(document("b", "beta")).expect("insert");
    let next = expect_prepared(block_on(recovered.prepare_commit()).expect("prepare"));
    assert_eq!(next.candidate().generation(), 2);
    recovered.close().expect("close recovered writer");

    // A truncated segment after every PUT succeeded.
    store.reset();
    store.fault_get("index/segments/", GetFault::Truncate);
    let mut segment_poisoned = block_on(ExternalPublicationWriter::open_from_base(
        Arc::clone(&store),
        config.clone(),
        schema(),
        registry(),
        IndexLimits::default(),
        RemoteBaseGeneration::Empty,
    ))
    .expect("open empty");
    segment_poisoned
        .insert(document("c", "gamma"))
        .expect("insert");
    segment_poisoned
        .apply(MutationRequest::delete(document_key("c")))
        .expect("delete");
    let error = block_on(segment_poisoned.prepare_commit()).expect_err("truncated segment");
    assert!(
        matches!(error, IndexError::Storage(_)),
        "expected a typed integrity failure, got {error:?}"
    );
    assert_eq!(store.puts(), 3);
    assert_no_pointer_or_authority_write(&store, &prefix);
    assert_poisoned(&mut segment_poisoned);
    segment_poisoned.close().expect("close poisoned writer");

    // A truncated sidecar after every PUT succeeded.
    store.reset();
    store.fault_get("index/state/", GetFault::Truncate);
    let mut state_poisoned = block_on(ExternalPublicationWriter::open_from_base(
        Arc::clone(&store),
        config.clone(),
        schema(),
        registry(),
        IndexLimits::default(),
        RemoteBaseGeneration::Empty,
    ))
    .expect("open empty");
    state_poisoned
        .insert(document("d", "delta"))
        .expect("insert");
    state_poisoned
        .apply(MutationRequest::delete(document_key("d")))
        .expect("delete");
    let error = block_on(state_poisoned.prepare_commit()).expect_err("truncated sidecar");
    assert!(
        matches!(error, IndexError::Storage(_)),
        "expected a typed integrity failure, got {error:?}"
    );
    assert_eq!(store.puts(), 3);
    assert_no_pointer_or_authority_write(&store, &prefix);
    assert_poisoned(&mut state_poisoned);
    state_poisoned.close().expect("close poisoned writer");

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn f2c_cancelled_read_back_after_upload_requires_recovery() {
    let store = probe();
    let config = config("f2c");
    let root = config.workspace_root().to_path_buf();
    let prefix = config.prefix().clone();

    let mut writer = block_on(ExternalPublicationWriter::open_from_base(
        Arc::clone(&store),
        config.clone(),
        schema(),
        registry(),
        IndexLimits::default(),
        RemoteBaseGeneration::Empty,
    ))
    .expect("open empty");
    writer.insert(document("a", "alpha")).expect("insert");

    let gate = Arc::new(IoGate::default());
    store.set_get_gate("index/manifests/", Arc::clone(&gate));
    {
        let mut future = Box::pin(writer.prepare_commit());
        drive_until_gate(&mut future, &gate);
        // Every immutable PUT is recorded before the read-back GET is parked.
        assert_eq!(store.puts(), 3, "the manifest read-back follows all PUTs");
        let puts = store.put_keys();
        assert!(
            puts.iter()
                .any(|key| key.contains("/index/manifests/g-0000000000000001-")),
            "the exact candidate manifest was uploaded"
        );
        assert_eq!(
            external_workspaces(&config, "external-verify").len(),
            1,
            "the read-back owns its own verification child"
        );
        drop(future);
    }
    store.clear_get_gate();
    gate.release();

    assert!(
        external_workspaces(&config, "external-verify").is_empty(),
        "cancelled read-back must remove its owned child"
    );
    assert_no_pointer_or_authority_write(&store, &prefix);
    assert_poisoned(&mut writer);
    writer.close().expect("close");
    let _ = std::fs::remove_dir_all(&root);
}

/// A writer that advanced locally is never reusable after any failure.
fn assert_poisoned<S: ObjectStore + 'static>(writer: &mut ExternalPublicationWriter<S>) {
    assert!(matches!(
        writer.insert(document("z", "zulu")),
        Err(IndexError::RecoveryRequired { .. })
    ));
    assert!(matches!(
        writer.reader(),
        Err(IndexError::RecoveryRequired { .. })
    ));
    assert!(matches!(
        block_on(writer.prepare_commit()),
        Err(IndexError::RecoveryRequired { .. })
    ));
}

// ---------------------------------------------------------------------------
// Real RustFS acceptance (ignored by default).
// ---------------------------------------------------------------------------

#[cfg(feature = "s3")]
mod real {
    use super::*;
    use quervant_objectstore::{S3Config, S3ObjectStore};

    fn require_env() -> (String, String, String, String, String) {
        let endpoint = std::env::var("QUERVANT_RUSTFS_ENDPOINT")
            .expect("QUERVANT_RUSTFS_ENDPOINT must be set for real RustFS acceptance");
        let bucket = std::env::var("QUERVANT_RUSTFS_BUCKET")
            .expect("QUERVANT_RUSTFS_BUCKET must be set for real RustFS acceptance");
        let access = std::env::var("QUERVANT_RUSTFS_ACCESS_KEY")
            .expect("QUERVANT_RUSTFS_ACCESS_KEY must be set for real RustFS acceptance");
        let secret = std::env::var("QUERVANT_RUSTFS_SECRET_KEY")
            .expect("QUERVANT_RUSTFS_SECRET_KEY must be set for real RustFS acceptance");
        let region =
            std::env::var("QUERVANT_RUSTFS_REGION").unwrap_or_else(|_| "us-east-1".to_owned());
        assert!(!endpoint.trim().is_empty());
        assert!(!bucket.trim().is_empty());
        assert!(!access.trim().is_empty());
        assert!(!secret.trim().is_empty());
        assert!(endpoint.starts_with("http://"));
        (endpoint, bucket, access, secret, region)
    }

    /// A per-process run identifier so repeated runs against a persistent
    /// RustFS instance never reuse prefixes.
    fn run_id() -> u128 {
        static RUN: std::sync::OnceLock<u128> = std::sync::OnceLock::new();
        *RUN.get_or_init(|| {
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|duration| duration.as_nanos())
                .unwrap_or(0)
        })
    }

    fn real_config(name: &str) -> RemoteConfig {
        RemoteConfig::new(
            RemoteKeyPrefix::parse(format!("d04f/{name}-{}-{}", std::process::id(), run_id()))
                .expect("prefix"),
            temp_workspace(name),
        )
        .with_transfer(transfer_config())
    }

    async fn real_store() -> Arc<S3ObjectStore> {
        let (endpoint, bucket, access, secret, region) = require_env();
        let store = Arc::new(
            S3ObjectStore::new(S3Config::rustfs(endpoint, region, bucket, access, secret))
                .expect("valid config"),
        );
        store.create_bucket_if_absent().await.expect("bucket");
        store
    }

    /// Run one real-service body on a dedicated large-stack current-thread
    /// Tokio runtime; the AWS SDK request futures are large.
    fn run<F>(body: F)
    where
        F: Future<Output = ()> + Send + 'static,
    {
        let handle = std::thread::Builder::new()
            .name("d04f-rustfs".to_owned())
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

    async fn read_remote(store: &S3ObjectStore, key: &ObjectKey) -> Vec<u8> {
        store
            .get(key, None, &TransferLimits::new(4 * 1024 * 1024))
            .await
            .unwrap_or_else(|error| panic!("GET {} failed: {error:?}", key.as_str()))
    }

    #[test]
    #[ignore = "requires a running pinned RustFS instance"]
    fn r01_verification_and_exact_reopen_on_real_services() {
        run(async {
            let store = real_store().await;
            let config = real_config("r01");
            let workspace = config.workspace_root().to_path_buf();

            let mut writer = ExternalPublicationWriter::open_from_base(
                Arc::clone(&store),
                config.clone(),
                schema(),
                registry(),
                IndexLimits::default(),
                RemoteBaseGeneration::Empty,
            )
            .await
            .expect("open empty");
            writer.insert(document("a", "alpha beta")).expect("insert");
            writer.insert(document("b", "beta gamma")).expect("insert");
            writer
                .apply(MutationRequest::delete(document_key("b")))
                .expect("delete b");
            let prepared = expect_prepared(
                writer
                    .prepare_commit()
                    .await
                    .expect("prepare against real RustFS"),
            );
            let selected = prepared.candidate().clone();
            writer.confirm_publication(&prepared).expect("confirm");
            writer.close().expect("close");

            verify_remote_generation(
                Arc::clone(&store),
                config.clone(),
                schema(),
                registry(),
                IndexLimits::default(),
                selected.clone(),
            )
            .await
            .expect("independent verification");

            // Delete only disposable local bytes, then cold-open the exact
            // generation.
            let _ = std::fs::remove_dir_all(&workspace);
            let reader = ExternalGenerationReader::open_exact(
                Arc::clone(&store),
                config.clone(),
                schema(),
                registry(),
                IndexLimits::default(),
                selected.clone(),
            )
            .await
            .expect("exact cold open");
            assert_eq!(reader.generation(), 1);
            assert_eq!(query(&reader.snapshot(), "alpha"), vec!["a".to_owned()]);
            // The deleted document is invisible: the sidecar was materialized.
            assert_eq!(query(&reader.snapshot(), "beta"), vec!["a".to_owned()]);
            assert!(query(&reader.snapshot(), "gamma").is_empty());
            drop(reader);

            // A wrong selected descriptor fails even though the good generation
            // is available.
            let wrong = RemoteGeneration::new(
                1,
                ContentDescriptor::new(selected.manifest().length + 1, selected.manifest().digest),
            )
            .expect("valid identity");
            assert!(
                ExternalGenerationReader::open_exact(
                    Arc::clone(&store),
                    config.clone(),
                    schema(),
                    registry(),
                    IndexLimits::default(),
                    wrong,
                )
                .await
                .is_err()
            );
            let _ = std::fs::remove_dir_all(&workspace);
        });
    }

    #[test]
    #[ignore = "requires a running pinned RustFS instance"]
    fn r02_two_candidates_are_distinct_and_authority_untouched_on_real_services() {
        run(async {
            let store = real_store().await;
            let config = real_config("r02");
            let workspace = config.workspace_root().to_path_buf();
            let prefix = config.prefix().clone();

            // Independently seeded authority sentinel.
            let sentinel = b"d04f-authority-sentinel-r02";
            let sentinel_key = physical(&prefix, "authority/CURRENT");
            store
                .put(
                    &sentinel_key,
                    &ContentDescriptor::of(sentinel),
                    sentinel,
                    PutPrecondition::IfAbsent,
                    &TransferLimits::new(1024),
                )
                .await
                .expect("seed authority sentinel");

            let mut left = ExternalPublicationWriter::open_from_base(
                Arc::clone(&store),
                config.clone(),
                schema(),
                registry(),
                IndexLimits::default(),
                RemoteBaseGeneration::Empty,
            )
            .await
            .expect("left writer");
            left.insert(document("l", "left only")).expect("insert");
            let left_prepared = expect_prepared(left.prepare_commit().await.expect("prepare"));
            left.close().expect("close");

            let mut right = ExternalPublicationWriter::open_from_base(
                Arc::clone(&store),
                config.clone(),
                schema(),
                registry(),
                IndexLimits::default(),
                RemoteBaseGeneration::Empty,
            )
            .await
            .expect("right writer");
            right.insert(document("r", "right only")).expect("insert");
            let right_prepared = expect_prepared(right.prepare_commit().await.expect("prepare"));
            right.close().expect("close");

            assert_eq!(left_prepared.candidate().generation(), 1);
            assert_eq!(right_prepared.candidate().generation(), 1);
            assert_ne!(
                left_prepared.candidate().manifest(),
                right_prepared.candidate().manifest()
            );
            let left_logical = literal_manifest_key(1, left_prepared.candidate().manifest().digest);
            let right_logical =
                literal_manifest_key(1, right_prepared.candidate().manifest().digest);
            assert_ne!(left_logical, right_logical);
            let left_bytes = read_remote(&store, &physical(&prefix, &left_logical)).await;
            let right_bytes = read_remote(&store, &physical(&prefix, &right_logical)).await;
            assert_eq!(
                ContentDescriptor::of(&left_bytes),
                left_prepared.candidate().manifest()
            );
            assert_eq!(
                ContentDescriptor::of(&right_bytes),
                right_prepared.candidate().manifest()
            );

            // The authority sentinel was not changed and no remote
            // index/CURRENT was created.
            let observed = read_remote(&store, &sentinel_key).await;
            assert_eq!(observed, sentinel);
            let current = store
                .get(
                    &physical(&prefix, "index/CURRENT"),
                    None,
                    &TransferLimits::new(CURRENT_MAX_BYTES as u64),
                )
                .await;
            assert!(matches!(current, Err(ObjectStoreError::NotFound { .. })));
            let _ = std::fs::remove_dir_all(&workspace);
        });
    }
}
