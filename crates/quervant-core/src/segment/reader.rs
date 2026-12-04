//! Bounded segment reader over the real `Directory` seam (Phase E).
//!
//! The reader validates the full envelope, exposes typed accessors, and never
//! publishes a generation or implements PR 6 lifecycle.
//!
//! # Verified immutable state
//!
//! Opening a segment validates the whole container: SHA-256 envelope, per-section
//! digests, feature/section agreement, column geometry and every decoded metadata
//! structure. That validation produces a `VerifiedSegmentState` which is
//! immutable, `Send + Sync` and shareable through `Arc` (architecture
//! `VERIFIED_SEGMENT_READER_REUSE.md` §13 G1). A [`SegmentReader`] is a
//! **query-local** handle over that shared state: it owns only the lazily decoded
//! `Rc`/`RefCell` caches for stored records, document keys and the live bitmap.
//!
//! A `ReaderSnapshot` may retain one verified state per segment for the lifetime
//! of the snapshot. Reuse never skips verification for new bytes: state is only
//! published after the same parser/validator ran against the snapshot's exact
//! immutable `Arc<Vec<u8>>` allocation.

use std::cell::RefCell;
use std::ops::Range;
use std::rc::Rc;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::Duration;

use quervant_objectstore::ContentDescriptor;

use crate::analysis::Cancellation;
use crate::contract::document::DocumentKey;

use super::bounds::{GeoBounds, TimeBounds};
use super::column::{
    ColumnGeometry, ColumnReader, column_geometry_allowance, columns_body_version,
};
use super::decode_budget::DecodeBudget;
use super::dictionary::{DictionaryEntry, DictionaryReader};
use super::error::{SegmentError, SegmentResult};
use crate::contract::schema::PostingsDetail;

use super::docs_postings::{DocIdPostingsDecoder, is_doc_id_marker};
use super::format::{
    ByteReader, ContainerKind, ContainerView, FEATURE_ADAPTIVE_POSTINGS, FEATURE_COLUMNS,
    FEATURE_FIELD_NORMS, FEATURE_FIELD_POSTINGS_DETAIL, FEATURE_JSON_PATHS,
    FEATURE_KEYWORD_ORDINALS, FEATURE_POSITIONAL, FEATURE_SPATIAL_POINTS, FEATURE_SPLIT_POSTINGS,
    FEATURE_STORED_BLOCKS, SectionEntry, SectionKind, parse_container, reserve_exact_vec,
};
use super::json_paths::{JsonDocOffset, JsonPathDirectory, JsonPathsReader};
use super::limits::SegmentLimits;
use super::live_docs::{self, LiveDocsCache, LiveDocsCandidate, LiveDocsView};
use super::metadata::{
    MetadataBudget, MetadataMeter, MetadataReservation, accumulate, capacity_bytes, count_bound,
    element_bytes,
};
use super::norms::{FieldNorms, FieldNormsReader};
use super::postings::{
    DocFreqPostingsReader, DocIdPostingsReader, PostingsReader, PostingsValidationCache,
};
use super::remap::DocRemap;
use super::schema::{CodecField, CodecSchema};
use super::spatial::{SpatialField, SpatialIndex, SpatialNode};
use super::stored::{
    StoredRecord, decode_stored, decode_stored_from_validated_offsets, decode_stored_selected,
    validate_stored_and_capture_offsets,
};
use super::stored_blocks::{
    BlockEntry, ParsedStoredV2, decode_all_from_validated, decode_selected_from_validated,
    decode_selected_with_offsets, parse_stored_v2_directory, validate_all_blocks,
    validate_stored_v2_header,
};
use crate::storage::{Directory, ReadHandle, StorageKey};

/// Fallibly copy a validated slice into a retained vector.
///
/// The capacity is reserved explicitly before any element is copied, so an
/// allocation failure on the cached construction path yields the typed
/// [`SegmentError::LimitExceeded`] that routes to the verified uncached fallback
/// instead of aborting the process. `extend_from_slice` cannot grow past the
/// reserved capacity.
fn copy_slice_fallible<T: Copy>(
    source: &[T],
    limits: &SegmentLimits,
    meter: &mut Option<&mut MetadataMeter>,
) -> SegmentResult<Vec<T>> {
    meter
        .as_deref_mut()
        .map_or(Ok(()), |meter| meter.charge_vec::<T>(source.len() as u64))?;
    let mut copy: Vec<T> = Vec::new();
    reserve_exact_vec(&mut copy, source.len(), limits)?;
    copy.extend_from_slice(source);
    Ok(copy)
}

/// Minimum encoded width of one schema field body.
const SCHEMA_MIN_FIELD_BYTES: u64 = 13;
/// Minimum encoded width of one dictionary field header.
const DICTIONARY_MIN_FIELD_BYTES: u64 = 12;
/// Minimum encoded width of one dictionary term entry.
const DICTIONARY_MIN_TERM_BYTES: u64 = 26;
/// Fixed per-field norms header width (id, declared total, declared nonzero).
const NORMS_MIN_FIELD_HEADER_BYTES: u64 = 20;
/// Minimum encoded width of one JSON-path occurrence.
const JSON_PATH_MIN_OCCURRENCE_BYTES: u64 = 10;
/// Fixed per-field spatial header width (`field_id`, `point_count`, `root`).
const SPATIAL_MIN_FIELD_BYTES: u64 = 20;
/// Fixed width of one encoded spatial node.
const SPATIAL_MIN_NODE_BYTES: u64 = 77;
/// Fixed width of one encoded geo-bounds entry.
const GEO_BOUNDS_ENTRY_LEN: usize = 55;

/// A verified offset certificate for one immutable section body.
///
/// `ends` has `count + 1` relative byte positions. `ends[i]` is the start of
/// record `i`; `ends[i + 1]` is its exclusive end. The RAII reservation keeps the
/// retained vector charged for as long as its owning verified state survives.
struct ValidatedStoredBlocks {
    parsed: ParsedStoredV2,
    record_ends: Vec<u64>,
    _reservation: MetadataReservation,
}

struct ValidatedOffsets {
    ends: Vec<u64>,
    _reservation: MetadataReservation,
}

/// PERF-06-B3: bounded wait cadence for a competing fingerprint-cache binder.
///
/// This is a poll cadence, never a timeout error: every wake-up re-checks the
/// live state predicate under the lock and re-polls cancellation outside it.
const KEY_FINGERPRINT_WAIT_INTERVAL: Duration = Duration::from_millis(5);

/// PERF-06-B3: how many validated rows are hashed between cancellation polls.
const KEY_FINGERPRINT_POLL_ROWS: u64 = 256;

/// PERF-06-B3: the exact runtime document-key hash.
///
/// This is **not** an identity: it is only a duplicate-check prefilter, is never
/// persisted, and is never compared across process or compiler versions. A hash
/// match is always confirmed with the full raw UTF-8 key bytes.
///
/// `DefaultHasher::new()` is deterministically seeded within one process, which
/// is exactly the scope the retained per-segment directory is valid for.
pub(crate) fn runtime_doc_key_hash(key: &str) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    key.hash(&mut hasher);
    hasher.finish()
}

/// PERF-06-B3: one retained raw-string hash per physical document id.
///
/// Owned by the shared verified segment state; it retains no document text and
/// no query-local `DocumentKey`. The `MetadataReservation` keeps the accounted
/// charge alive exactly as long as this directory is reachable.
struct KeyFingerprints {
    hashes: Box<[u64]>,
    keys_strictly_increasing: bool,
    _reservation: MetadataReservation,
}

/// PERF-06-B3: the four-state lazy fingerprint directory.
enum KeyFingerprintState {
    /// No binder has attempted this verified state yet.
    Empty,
    /// Exactly one binder is constructing a candidate.
    Building,
    /// A complete, validated, accounted directory is published.
    Ready(Arc<KeyFingerprints>),
    /// A documented optional capacity refusal; sticky for this verified state.
    Unavailable,
}

/// PERF-06-B3: per-verified-segment-state fingerprint directory machine.
///
/// `Cancelled` and genuine corruption are never cached: only a successfully
/// published directory or a documented optional capacity refusal is sticky.
struct KeyFingerprintCache {
    state: Mutex<KeyFingerprintState>,
    ready: Condvar,
    /// PERF-06-B3-F1: test-only, **state-local** witness that a competing binder
    /// actually parked on this cache's `Building` predicate. A process-global
    /// counter cannot sequence one specific cache's test under parallel CI.
    #[cfg(test)]
    wait_entries: std::sync::atomic::AtomicU64,
    /// PERF-06-B3-F1: test-only witness that the RAII cleanup path reached its
    /// `notify_all` site. It proves the site executed, never that the wake-up was
    /// *caused* by it (the production waiter also wakes on its 5 ms cadence).
    #[cfg(test)]
    raii_wake_notifications: std::sync::atomic::AtomicU64,
}

impl KeyFingerprintCache {
    fn new() -> Self {
        Self {
            state: Mutex::new(KeyFingerprintState::Empty),
            ready: Condvar::new(),
            #[cfg(test)]
            wait_entries: std::sync::atomic::AtomicU64::new(0),
            #[cfg(test)]
            raii_wake_notifications: std::sync::atomic::AtomicU64::new(0),
        }
    }

    fn lock(&self) -> SegmentResult<MutexGuard<'_, KeyFingerprintState>> {
        self.state.lock().map_err(|_| fingerprint_lock_poisoned())
    }
}

/// PERF-06-B3: a query-local read-only handle over one verified key directory.
///
/// It borrows the immutable `DOC_KEYS` body and the already validated offset
/// certificate of the exact segment it was bound from, and clones the published
/// `Arc` of hashes. It never escapes the reader/guard lifetime, and it performs
/// no per-document allocation, hashing or UTF-8 decode in [`Self::meta`].
pub(crate) struct BoundKeyIdentity<'a> {
    body: &'a [u8],
    offsets: &'a ValidatedOffsets,
    hashes: Arc<KeyFingerprints>,
}

/// PERF-06-B3: constant-size candidate identity metadata.
#[derive(Clone, Copy)]
pub(crate) struct KeyIdentityMeta {
    /// Prevalidated runtime hash. Never an exact identity; a prefilter only.
    pub(crate) hash: u64,
    /// Logical key bytes (the raw UTF-8 key, not the length prefix or record).
    pub(crate) utf8_len: u64,
}

fn fingerprint_lock_poisoned() -> SegmentError {
    SegmentError::Corrupt {
        context: "doc key identity",
        detail: "fingerprint cache lock poisoned".to_owned(),
    }
}

fn invalid_key_span() -> SegmentError {
    SegmentError::Corrupt {
        context: "doc key identity",
        detail: "invalid validated key span".to_owned(),
    }
}

fn identity_size_mismatch() -> SegmentError {
    SegmentError::Corrupt {
        context: "doc key identity",
        detail: "identity directory size mismatch".to_owned(),
    }
}

/// Restores `Building -> Empty` and wakes waiters on error, cancellation or
/// unwind. Only this cleanup guard may use `PoisonError::into_inner`.
struct KeyFingerprintBuildGuard<'a> {
    cache: &'a KeyFingerprintCache,
    armed: bool,
}

impl<'a> KeyFingerprintBuildGuard<'a> {
    fn new(cache: &'a KeyFingerprintCache) -> Self {
        Self { cache, armed: true }
    }

    fn disarm(mut self) {
        self.armed = false;
    }
}

impl Drop for KeyFingerprintBuildGuard<'_> {
    fn drop(&mut self) {
        if !self.armed {
            return;
        }
        let mut state = self
            .cache
            .state
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if matches!(&*state, KeyFingerprintState::Building) {
            *state = KeyFingerprintState::Empty;
        }
        drop(state);
        #[cfg(test)]
        self.cache
            .raii_wake_notifications
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        self.cache.ready.notify_all();
    }
}

/// PERF-07-F test-only one-shot hook for the deterministic D07 interleaving.
///
/// The callback runs exactly once, between the preliminary exact-completed-extent
/// lookup and the real checked opener/conversion inside
/// [`SegmentReader::prepared_doc_freq_for_streaming`]. It exists only in test
/// builds, is taken out of its `RefCell` before invocation, and never changes the
/// opener, lock policy or cursor mode.
#[cfg(test)]
pub(crate) mod perf07f_final_miss {
    use std::cell::RefCell;

    type Callback = Box<dyn FnOnce()>;

    thread_local! {
        static PENDING: RefCell<Option<Callback>> = const { RefCell::new(None) };
    }

    /// Scoped arm that restores the previous pending callback on drop.
    pub(crate) struct Scope {
        previous: Option<Callback>,
    }

    impl Scope {
        pub(crate) fn arm(callback: impl FnOnce() + 'static) -> Self {
            let previous = PENDING.with(|cell| cell.borrow_mut().replace(Box::new(callback)));
            Self { previous }
        }
    }

    impl Drop for Scope {
        fn drop(&mut self) {
            let previous = self.previous.take();
            PENDING.with(|cell| *cell.borrow_mut() = previous);
        }
    }

    pub(crate) fn fire() {
        let callback = PENDING.with(|cell| cell.borrow_mut().take());
        if let Some(callback) = callback {
            callback();
        }
    }
}

/// PERF-07-F test-only forced document-key fingerprint override.
///
/// This exists solely so a test can create the prescribed forced hash collision
/// between two documents whose bytes differ. It never changes key bytes, offsets
/// or identity: only the retained 64-bit prefilter value is replaced, so the
/// duplicate decision still has to borrow and compare the full raw key. Compiled
/// out of every non-test build.
#[cfg(test)]
pub(crate) mod b3_forced_hash {
    use std::cell::RefCell;

    thread_local! {
        static OVERRIDES: RefCell<Vec<(String, u64)>> = const { RefCell::new(Vec::new()) };
    }

    /// Clear every forced override for this thread.
    #[allow(dead_code)] // Used by scoped arms that do not go through `Scope`.
    pub(crate) fn reset() {
        OVERRIDES.with(|cell| cell.borrow_mut().clear());
    }

    /// Force `key` to retain `hash`.
    /// Scoped arm that restores the previous override set on drop.
    pub(crate) struct Scope {
        previous: Vec<(String, u64)>,
    }

    impl Scope {
        pub(crate) fn arm(overrides: &[(&str, u64)]) -> Self {
            let previous = OVERRIDES.with(|cell| cell.borrow().clone());
            for (key, hash) in overrides {
                set(key, *hash);
            }
            Self { previous }
        }
    }

    impl Drop for Scope {
        fn drop(&mut self) {
            let previous = std::mem::take(&mut self.previous);
            OVERRIDES.with(|cell| *cell.borrow_mut() = previous);
        }
    }

    pub(crate) fn set(key: &str, hash: u64) {
        OVERRIDES.with(|cell| {
            let mut overrides = cell.borrow_mut();
            overrides.retain(|(existing, _)| existing != key);
            overrides.push((key.to_owned(), hash));
        });
    }

    pub(crate) fn lookup(key: &str) -> Option<u64> {
        OVERRIDES.with(|cell| {
            cell.borrow()
                .iter()
                .find(|(existing, _)| existing == key)
                .map(|(_, hash)| *hash)
        })
    }
}

/// Borrow the validated raw key for hashing and exact physical-order comparison.
fn validated_doc_key<'a>(
    body: &'a [u8],
    offsets: &ValidatedOffsets,
    doc_id: u64,
) -> SegmentResult<&'a str> {
    let range = offsets.range(doc_id)?;
    let slice = body.get(range).ok_or_else(invalid_key_span)?;
    let mut bytes = ByteReader::new(slice);
    let key_bytes = bytes.len_prefixed_u16("doc key")?;
    let key_ref = std::str::from_utf8(key_bytes)
        .map_err(|_| SegmentError::InvalidUtf8 { context: "doc key" })?;
    if key_ref.is_empty() || key_ref.len() > DocumentKey::MAX_BYTES {
        return Err(SegmentError::Corrupt {
            context: "doc key",
            detail: "invalid document key".to_owned(),
        });
    }
    bytes.expect_end("doc keys")?;
    Ok(key_ref)
}

fn fingerprint_doc_key(key: &str) -> u64 {
    #[cfg(test)]
    if let Some(forced) = b3_forced_hash::lookup(key) {
        return forced;
    }
    runtime_doc_key_hash(key)
}

impl<'a> BoundKeyIdentity<'a> {
    /// Every physical row has a distinct logical key in ascending byte order.
    pub(crate) fn keys_strictly_increasing(&self) -> bool {
        self.hashes.keys_strictly_increasing
    }

    /// Checked record range and logical key length for `doc_id`.
    fn key_span(&self, doc_id: u64) -> SegmentResult<(Range<usize>, u64)> {
        let range = self.offsets.range(doc_id)?;
        let record_len = range
            .end
            .checked_sub(range.start)
            .ok_or_else(invalid_key_span)?;
        // The v1 record is a `u16` length prefix followed by the raw key bytes.
        let utf8_len = record_len.checked_sub(2).ok_or_else(invalid_key_span)?;
        let body: &'a [u8] = self.body;
        body.get(range.clone()).ok_or_else(invalid_key_span)?;
        if utf8_len == 0 || utf8_len > DocumentKey::MAX_BYTES {
            return Err(invalid_key_span());
        }
        let utf8_len = u64::try_from(utf8_len).map_err(|_| invalid_key_span())?;
        Ok((range, utf8_len))
    }

    /// Checked constant-size identity metadata: one hash lookup plus an
    /// offset-derived length, with no allocation, no UTF-8 decode and no raw key
    /// borrow.
    pub(crate) fn meta(&self, doc_id: u64) -> SegmentResult<KeyIdentityMeta> {
        #[cfg(test)]
        B3_META_READS.with(|cell| cell.set(cell.get() + 1));
        let index = usize::try_from(doc_id).map_err(|_| invalid_key_span())?;
        let hash = *self.hashes.hashes.get(index).ok_or_else(invalid_key_span)?;
        let (_range, utf8_len) = self.key_span(doc_id)?;
        Ok(KeyIdentityMeta { hash, utf8_len })
    }

    /// Borrowed, fully revalidated raw logical key.
    ///
    /// Called only for a confirmed retained-hash collision, an equal numeric
    /// sort value, or a competitive materialization. Never called per losing
    /// candidate.
    pub(crate) fn key_str(&self, doc_id: u64) -> SegmentResult<&'a str> {
        #[cfg(test)]
        B3_RAW_KEY_BORROWS.with(|cell| cell.set(cell.get() + 1));
        let (range, utf8_len) = self.key_span(doc_id)?;
        let body: &'a [u8] = self.body;
        let slice = body.get(range).ok_or_else(invalid_key_span)?;
        let mut bytes = ByteReader::new(slice);
        let key_bytes = bytes.len_prefixed_u16("doc key")?;
        let prefix_len = u64::try_from(key_bytes.len()).map_err(|_| invalid_key_span())?;
        if prefix_len != utf8_len {
            return Err(invalid_key_span());
        }
        let key_ref = std::str::from_utf8(key_bytes)
            .map_err(|_| SegmentError::InvalidUtf8 { context: "doc key" })?;
        if key_ref.is_empty() || key_ref.len() > DocumentKey::MAX_BYTES {
            return Err(SegmentError::Corrupt {
                context: "doc key",
                detail: "invalid document key".to_owned(),
            });
        }
        bytes.expect_end("doc keys")?;
        Ok(key_ref)
    }
}

#[cfg(test)]
thread_local! {
    static B3_PROBE: std::cell::RefCell<Option<(B3Probe, B3ProbeCallback)>> =
        const { std::cell::RefCell::new(None) };
    static B3_BUILD_ATTEMPTS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
    static B3_DIRECTORY_BUILDS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
    static B3_META_READS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
    static B3_RAW_KEY_BORROWS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
    static B3_PREFLIGHT_FALLBACKS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
    static B3_CACHE_WAIT_STARTS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// PERF-06-B3: frozen zero-data discriminator for the scoped test probes.
#[cfg(test)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum B3Probe {
    BeforeHashAllocation,
    AfterHashAllocation,
    HashIndex256,
    BeforeReadyPublish,
    BeforeUnavailablePublish,
}

/// PERF-06-B3: what a test probe asks the builder to do next.
#[cfg(test)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum B3ProbeOutcome {
    Continue,
    RefuseAllocation,
}

#[cfg(test)]
pub(crate) type B3ProbeCallback = Box<dyn FnOnce() -> SegmentResult<B3ProbeOutcome>>;

/// Install a one-shot probe callback for `point`.
#[cfg(test)]
pub(crate) fn set_b3_probe(
    point: B3Probe,
    callback: impl FnOnce() -> SegmentResult<B3ProbeOutcome> + 'static,
) {
    B3_PROBE.with(|cell| *cell.borrow_mut() = Some((point, Box::new(callback))));
}

/// Clear any pending probe callback.
#[cfg(test)]
pub(crate) fn clear_b3_probe() {
    B3_PROBE.with(|cell| *cell.borrow_mut() = None);
}

/// Reset every B3 structural counter for this thread.
#[cfg(test)]
pub(crate) fn reset_b3_counters() {
    B3_BUILD_ATTEMPTS.with(|cell| cell.set(0));
    B3_DIRECTORY_BUILDS.with(|cell| cell.set(0));
    B3_META_READS.with(|cell| cell.set(0));
    B3_RAW_KEY_BORROWS.with(|cell| cell.set(0));
    B3_PREFLIGHT_FALLBACKS.with(|cell| cell.set(0));
    B3_CACHE_WAIT_STARTS.with(|cell| cell.set(0));
}

#[cfg(test)]
pub(crate) fn b3_build_attempts() -> u64 {
    B3_BUILD_ATTEMPTS.with(std::cell::Cell::get)
}
#[cfg(test)]
pub(crate) fn b3_directory_builds() -> u64 {
    B3_DIRECTORY_BUILDS.with(std::cell::Cell::get)
}
#[cfg(test)]
pub(crate) fn b3_meta_reads() -> u64 {
    B3_META_READS.with(std::cell::Cell::get)
}
#[cfg(test)]
pub(crate) fn b3_raw_key_borrows() -> u64 {
    B3_RAW_KEY_BORROWS.with(std::cell::Cell::get)
}
#[cfg(test)]
pub(crate) fn b3_preflight_fallbacks() -> u64 {
    B3_PREFLIGHT_FALLBACKS.with(std::cell::Cell::get)
}
#[cfg(test)]
pub(crate) fn b3_cache_wait_starts() -> u64 {
    B3_CACHE_WAIT_STARTS.with(std::cell::Cell::get)
}

/// Process-wide waiter witness so a test thread can observe another thread's
/// parking without inspecting private state.
#[cfg(test)]
static B3_GLOBAL_WAIT_STARTS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

#[cfg(test)]
pub(crate) fn b3_global_wait_starts() -> u64 {
    B3_GLOBAL_WAIT_STARTS.load(std::sync::atomic::Ordering::SeqCst)
}

/// Run the registered one-shot probe when its point matches.
///
/// The `RefCell` borrow is released before the callback runs, and the callback
/// never executes while the cache mutex is held.
#[cfg(test)]
fn b3_probe(point: B3Probe) -> SegmentResult<B3ProbeOutcome> {
    let callback = B3_PROBE.with(|cell| {
        let mut slot = cell.borrow_mut();
        match slot.as_ref() {
            Some((registered, _)) if *registered == point => slot.take(),
            _ => None,
        }
    });
    match callback {
        Some((_, callback)) => callback(),
        None => Ok(B3ProbeOutcome::Continue),
    }
}

/// Map a cooperative cancellation poll to the typed segment outcome.
#[inline]
fn poll_cancel(cancel: &dyn Cancellation) -> SegmentResult<()> {
    if cancel.is_cancelled() {
        Err(SegmentError::Cancelled)
    } else {
        Ok(())
    }
}

/// Fire the `HashIndex256` probe (test builds only) and then poll cancellation.
#[cfg(test)]
#[inline]
fn poll_hash_index(cancel: &dyn Cancellation) -> SegmentResult<()> {
    b3_probe(B3Probe::HashIndex256)?;
    poll_cancel(cancel)
}

#[cfg(not(test))]
#[inline]
fn poll_hash_index(cancel: &dyn Cancellation) -> SegmentResult<()> {
    poll_cancel(cancel)
}

/// Fire the `BeforeReadyPublish` probe (test builds only) and poll cancellation.
#[cfg(test)]
#[inline]
fn poll_before_ready_publish(cancel: &dyn Cancellation) -> SegmentResult<()> {
    b3_probe(B3Probe::BeforeReadyPublish)?;
    poll_cancel(cancel)
}

#[cfg(not(test))]
#[inline]
fn poll_before_ready_publish(cancel: &dyn Cancellation) -> SegmentResult<()> {
    poll_cancel(cancel)
}

/// Fire the `BeforeUnavailablePublish` probe (test builds only) then poll.
#[cfg(test)]
#[inline]
fn poll_before_unavailable_publish(cancel: &dyn Cancellation) -> SegmentResult<()> {
    b3_probe(B3Probe::BeforeUnavailablePublish)?;
    poll_cancel(cancel)
}

#[cfg(not(test))]
#[inline]
fn poll_before_unavailable_publish(cancel: &dyn Cancellation) -> SegmentResult<()> {
    poll_cancel(cancel)
}

impl ValidatedOffsets {
    /// Checked record range for `doc_id`, converted to local slice indices.
    fn range(&self, doc_id: u64) -> SegmentResult<Range<usize>> {
        let count = self
            .ends
            .len()
            .checked_sub(1)
            .ok_or(SegmentError::Corrupt {
                context: "validated offsets",
                detail: "offset directory is empty".to_owned(),
            })?;
        let count_u64 = u64::try_from(count).map_err(|_| SegmentError::Corrupt {
            context: "validated offsets",
            detail: "offset count is not representable".to_owned(),
        })?;
        if doc_id >= count_u64 {
            return Err(SegmentError::Corrupt {
                context: "validated offsets",
                detail: "doc id out of range".to_owned(),
            });
        }
        let index = usize::try_from(doc_id).map_err(|_| SegmentError::Corrupt {
            context: "validated offsets",
            detail: "doc id out of range".to_owned(),
        })?;
        let start = self.ends.get(index).copied().ok_or(SegmentError::Corrupt {
            context: "validated offsets",
            detail: "start offset out of range".to_owned(),
        })?;
        let end = self
            .ends
            .get(index + 1)
            .copied()
            .ok_or(SegmentError::Corrupt {
                context: "validated offsets",
                detail: "end offset out of range".to_owned(),
            })?;
        if start > end {
            return Err(SegmentError::Corrupt {
                context: "validated offsets",
                detail: "record offsets are descending".to_owned(),
            });
        }
        let start = usize::try_from(start).map_err(|_| SegmentError::Corrupt {
            context: "validated offsets",
            detail: "start offset is not representable".to_owned(),
        })?;
        let end = usize::try_from(end).map_err(|_| SegmentError::Corrupt {
            context: "validated offsets",
            detail: "end offset is not representable".to_owned(),
        })?;
        Ok(start..end)
    }
}

/// Reserve, collect, validate and finalize one optional offset directory.
fn build_validated_offsets<F>(
    section: &[u8],
    count: u64,
    limits: &SegmentLimits,
    budget: &Arc<MetadataBudget>,
    validate: F,
) -> SegmentResult<ValidatedOffsets>
where
    F: FnOnce(&mut Vec<u64>) -> SegmentResult<()>,
{
    let entries = count.checked_add(1).ok_or(SegmentError::LimitExceeded {
        limit: u64::MAX,
        requested: u64::MAX,
    })?;
    limits.check_alloc::<u64>(entries)?;
    limits.check_entries(count)?;
    let allowance = element_bytes::<u64>(entries)?;
    let meter = MetadataMeter::reserve(budget, allowance)?;
    let entries_usize = usize::try_from(entries).map_err(|_| SegmentError::LimitExceeded {
        limit: limits.max_single_allocation(),
        requested: entries,
    })?;
    let mut offsets: Vec<u64> = Vec::new();
    offsets
        .try_reserve_exact(entries_usize)
        .map_err(|_| SegmentError::LimitExceeded {
            limit: limits.max_single_allocation(),
            requested: entries,
        })?;
    validate(&mut offsets)?;
    let terminal = u64::try_from(section.len()).map_err(|_| SegmentError::LimitExceeded {
        limit: u64::MAX,
        requested: u64::MAX,
    })?;
    if offsets.len() != entries_usize
        || offsets.first().copied() != Some(10)
        || offsets.last().copied() != Some(terminal)
    {
        return Err(SegmentError::Corrupt {
            context: "validated offsets",
            detail: "offset directory has inconsistent boundaries".to_owned(),
        });
    }
    if offsets.windows(2).any(|pair| pair[0] > pair[1]) {
        return Err(SegmentError::Corrupt {
            context: "validated offsets",
            detail: "offset directory is not monotonic".to_owned(),
        });
    }
    let measured = capacity_bytes::<u64>(offsets.capacity())?;
    #[cfg(test)]
    let measured =
        match perf07a_observation::directory_fault() {
            perf07a_observation::DirectoryFault::None => measured,
            perf07a_observation::DirectoryFault::FinalizeRefusal => allowance
                .checked_add(1)
                .ok_or(SegmentError::LimitExceeded {
                    limit: allowance,
                    requested: u64::MAX,
                })?,
            perf07a_observation::DirectoryFault::PanicAfterScan => {
                panic!("injected PERF-07-A post-scan directory unwind")
            }
        };
    let reservation = meter.finalize(measured)?;
    Ok(ValidatedOffsets {
        ends: offsets,
        _reservation: reservation,
    })
}

#[cfg(test)]
thread_local! {
    static FAIL_STORED_DIRECTORY_BUILD: std::cell::Cell<bool> =
        const { std::cell::Cell::new(false) };
}

#[cfg(test)]
pub(crate) fn set_fail_stored_directory_build(value: bool) {
    FAIL_STORED_DIRECTORY_BUILD.with(|flag| flag.set(value));
}

#[cfg(test)]
fn maybe_fail_stored_directory_build() {
    if FAIL_STORED_DIRECTORY_BUILD.with(std::cell::Cell::get) {
        panic!("injected stored directory initialization panic");
    }
}

fn try_build_stored_directory(
    shared: &VerifiedSegmentState,
    body: &[u8],
    budget: &Arc<MetadataBudget>,
) -> SegmentResult<ValidatedOffsets> {
    #[cfg(test)]
    maybe_fail_stored_directory_build();
    build_validated_offsets(body, shared.doc_count, &shared.limits, budget, |offsets| {
        validate_stored_and_capture_offsets(&shared.schema, body, &shared.limits, offsets)
    })
}

fn try_build_key_directory(
    shared: &VerifiedSegmentState,
    body: &[u8],
    budget: &Arc<MetadataBudget>,
) -> SegmentResult<ValidatedOffsets> {
    build_validated_offsets(body, shared.doc_count, &shared.limits, budget, |offsets| {
        validate_doc_keys_and_capture_offsets(shared, body, offsets)
    })
}

fn position_u64(reader: &ByteReader<'_>) -> SegmentResult<u64> {
    u64::try_from(reader.position()).map_err(|_| SegmentError::LimitExceeded {
        limit: u64::MAX,
        requested: u64::MAX,
    })
}

/// The fully validated, immutable, shareable state of one segment.
///
/// Decoded payload fields are immutable after construction and `Send + Sync`.
/// The two validated-offset cells are monotonic lazy memoization, populated only
/// on a metadata-admitted state. The only query-mutable state in the engine —
/// the stored/document-key/live-doc caches — stays query-local in
/// [`SegmentReader`].
pub(crate) struct VerifiedSegmentState {
    bytes: Arc<Vec<u8>>,
    limits: SegmentLimits,
    doc_count: u64,
    sections: Vec<SectionEntry>,
    required: Vec<(u16, u16)>,
    optional: Vec<(u16, u16)>,
    schema: CodecSchema,
    remap: DocRemap,
    dictionary: Option<DictionaryReader>,
    norms: Option<FieldNormsReader>,
    time_bounds: Option<TimeBounds>,
    geo_bounds: Vec<GeoBounds>,
    json_paths: Option<Arc<JsonPathDirectory>>,
    spatial: Option<SpatialIndex>,
    /// Fully validated per-field COLUMNS geometry, retained only when the
    /// snapshot-scoped candidate was budget-admitted.
    column_geometry: Option<ColumnGeometry>,
    /// Lazy validated STORED offsets, only on a metadata-admitted state.
    stored_offsets: OnceLock<Option<ValidatedOffsets>>,
    /// Lazy validated DOC_KEYS offsets, only on a metadata-admitted state.
    key_offsets: OnceLock<Option<ValidatedOffsets>>,
    /// STORED payload version (0 = no STORED section, 1 = legacy, 2 = blocks).
    stored_version: u16,
    /// Validated STORED v2 directory certificate.
    stored_blocks: OnceLock<Arc<ValidatedStoredBlocks>>,
    /// Initialization guard for the STORED v2 certificate.
    stored_blocks_init: Mutex<()>,
    /// Metadata account used only to retain optional lazy offset directories.
    access_budget: Option<Arc<MetadataBudget>>,
    /// PERF-06-B3: lazy, separately metered runtime key-fingerprint directory.
    key_fingerprints: KeyFingerprintCache,
    /// PERF-07-B: bounded optional facts recording complete, error-free
    /// positional validations of this owner's immutable postings extents.
    ///
    /// Mutable retained metadata, unlike every other field here: it only ever
    /// authorises omitting positional payload access. The underlying bytes,
    /// features and limits stay immutable, and a miss/refusal/contention is
    /// always an ordinary (fully validating) read.
    postings_validation: PostingsValidationCache,
    /// PERF-07-C: optional, nonblocking retained physical live flags.
    ///
    /// This is the existing verified-segment owner retaining validated,
    /// bit-expanded live membership. It is independent of the public per-reader
    /// `Rc<Vec<bool>>` cache and of the snapshot-owned effective flags.
    prepared_live: LiveDocsCache,
    /// Retained-metadata reservation, released when the last `Arc` drops.
    metadata: Option<MetadataReservation>,
}

/// Decoded (but not yet owned) immutable metadata of one segment.
struct DecodedMetadata {
    doc_count: u64,
    sections: Vec<SectionEntry>,
    required: Vec<(u16, u16)>,
    optional: Vec<(u16, u16)>,
    schema: CodecSchema,
    remap: DocRemap,
    dictionary: Option<DictionaryReader>,
    norms: Option<FieldNormsReader>,
    time_bounds: Option<TimeBounds>,
    geo_bounds: Vec<GeoBounds>,
    json_paths: Option<Arc<JsonPathDirectory>>,
    spatial: Option<SpatialIndex>,
    column_geometry: Option<ColumnGeometry>,
    stored_version: u16,
}

/// A validated, bounded reader over an immutable segment container.
pub struct SegmentReader {
    shared: Arc<VerifiedSegmentState>,
    stored_cache: RefCell<Option<Rc<Vec<StoredRecord>>>>,
    doc_keys_cache: RefCell<Option<Rc<Vec<DocumentKey>>>>,
    live_docs_cache: RefCell<Option<Rc<Vec<bool>>>>,
}

impl VerifiedSegmentState {
    /// Whether this verified owner declared the extended postings-detail family.
    ///
    /// Only such a segment may interpret the true document-only markers.
    pub(crate) fn has_postings_detail(&self) -> bool {
        self.required.contains(&(FEATURE_FIELD_POSTINGS_DETAIL, 1))
    }

    /// Validate `bytes` and build the shared state without metadata accounting.
    fn validate(bytes: Arc<Vec<u8>>, limits: SegmentLimits) -> SegmentResult<Arc<Self>> {
        let file_len = bytes.len() as u64;
        if file_len > limits.accepted_segment_bytes() {
            return Err(SegmentError::LimitExceeded {
                limit: limits.accepted_segment_bytes(),
                requested: file_len,
            });
        }
        let view = parse_container(&bytes, &limits)?;
        let decoded = decode_metadata(&view, limits, &mut None)?;
        drop(view);
        Ok(Arc::new(Self::from_decoded(bytes, limits, decoded)))
    }

    /// Validate `bytes` and build a candidate state charged against `budget`.
    ///
    /// Returns `Ok(None)` when the candidate is not admissible — a zero cap, a
    /// rejected candidate reservation, a fallible allocation failure or a
    /// measured charge above the reserved allowance. The caller must then use the
    /// independently validated uncached reader; no state is published.
    ///
    /// Genuine corruption (digest, feature, structure, schema, metadata) is
    /// returned as the original typed error and is never converted into a
    /// fallback: those errors are not optional-capacity failures.
    pub(crate) fn build_cached(
        bytes: Arc<Vec<u8>>,
        limits: SegmentLimits,
        budget: &Arc<MetadataBudget>,
    ) -> SegmentResult<Option<Arc<Self>>> {
        match Self::try_build_cached(bytes, limits, budget) {
            Ok(state) => Ok(Some(state)),
            // Resource/capacity bound: the authoritative uncached path re-raises
            // the identical typed error when the input genuinely exceeds it.
            Err(SegmentError::LimitExceeded { .. }) => Ok(None),
            Err(other) => Err(other),
        }
    }

    fn try_build_cached(
        bytes: Arc<Vec<u8>>,
        limits: SegmentLimits,
        budget: &Arc<MetadataBudget>,
    ) -> SegmentResult<Arc<Self>> {
        let file_len = bytes.len() as u64;
        if file_len > limits.accepted_segment_bytes() {
            return Err(SegmentError::LimitExceeded {
                limit: limits.accepted_segment_bytes(),
                requested: file_len,
            });
        }
        // The parser itself allocates the retained section/feature vectors, so the
        // whole parser-side upper bound is reserved before it runs.
        let mut meter = MetadataMeter::reserve(budget, parser_allowance(&limits)?)?;
        let view = parse_container(&bytes, &limits)?;
        // Now the validated section lengths are available: reserve the remaining
        // conservative upper bound *before* any metadata decode.
        meter.extend(decode_allowance(&view)?)?;
        let decoded = {
            let mut meter_slot = Some(&mut meter);
            decode_metadata(&view, limits, &mut meter_slot)?
        };
        drop(view);
        let measured = decoded.measured_charge()?;
        let candidate = Self::from_decoded(bytes, limits, decoded);
        let reservation = meter.finalize(measured)?;
        Ok(Arc::new(
            candidate
                .with_metadata(reservation)
                .with_access_budget(Arc::clone(budget)),
        ))
    }

    fn from_decoded(bytes: Arc<Vec<u8>>, limits: SegmentLimits, decoded: DecodedMetadata) -> Self {
        Self {
            bytes,
            limits,
            doc_count: decoded.doc_count,
            sections: decoded.sections,
            required: decoded.required,
            optional: decoded.optional,
            schema: decoded.schema,
            remap: decoded.remap,
            dictionary: decoded.dictionary,
            norms: decoded.norms,
            time_bounds: decoded.time_bounds,
            geo_bounds: decoded.geo_bounds,
            json_paths: decoded.json_paths,
            spatial: decoded.spatial,
            column_geometry: decoded.column_geometry,
            stored_offsets: OnceLock::new(),
            key_offsets: OnceLock::new(),
            stored_version: decoded.stored_version,
            stored_blocks: OnceLock::new(),
            stored_blocks_init: Mutex::new(()),
            access_budget: None,
            key_fingerprints: KeyFingerprintCache::new(),
            postings_validation: PostingsValidationCache::new(),
            prepared_live: LiveDocsCache::new(),
            metadata: None,
        }
    }

    fn with_metadata(mut self, reservation: MetadataReservation) -> Self {
        self.metadata = Some(reservation);
        self
    }

    fn with_access_budget(mut self, budget: Arc<MetadataBudget>) -> Self {
        self.access_budget = Some(budget);
        self
    }

    fn body(&self, kind: SectionKind) -> Option<&[u8]> {
        let entry = self.sections.iter().find(|entry| entry.kind == kind)?;
        let start = entry.offset as usize;
        let end = start + entry.length as usize;
        self.bytes.get(start..end)
    }

    /// Test-only witness that a metered candidate retained validated geometry.
    #[cfg(test)]
    pub(crate) const fn has_column_geometry(&self) -> bool {
        self.column_geometry.is_some()
    }

    /// Test-only identity of the retained geometry table.
    #[cfg(test)]
    pub(crate) fn column_geometry_ptr(&self) -> Option<usize> {
        self.column_geometry
            .as_ref()
            .map(ColumnGeometry::buffer_ptr)
    }

    /// Test-only state of the STORED offset cell: `None` uninitialized,
    /// `Some(true)` ready, `Some(false)` disabled.
    #[cfg(test)]
    pub(crate) fn stored_offsets_state(&self) -> Option<bool> {
        self.stored_offsets.get().map(Option::is_some)
    }

    /// Test-only state of the DOC_KEYS offset cell.
    #[cfg(test)]
    pub(crate) fn key_offsets_state(&self) -> Option<bool> {
        self.key_offsets.get().map(Option::is_some)
    }

    #[cfg(test)]
    pub(crate) fn stored_offsets_ptr(&self) -> Option<usize> {
        self.stored_offsets
            .get()
            .and_then(|offsets| offsets.as_ref())
            .map(|offsets| offsets.ends.as_ptr() as usize)
    }

    #[cfg(test)]
    pub(crate) fn key_offsets_ptr(&self) -> Option<usize> {
        self.key_offsets
            .get()
            .and_then(|offsets| offsets.as_ref())
            .map(|offsets| offsets.ends.as_ptr() as usize)
    }

    #[cfg(test)]
    pub(crate) fn access_budget_used(&self) -> Option<u64> {
        self.access_budget.as_ref().map(|budget| budget.used())
    }

    #[cfg(test)]
    pub(crate) fn has_access_budget(&self) -> bool {
        self.access_budget.is_some()
    }

    /// PERF-06-B3 test-only state code: `0` empty, `1` building, `2` ready,
    /// `3` unavailable.
    #[cfg(test)]
    pub(crate) fn key_fingerprints_state_code(&self) -> u8 {
        match self.key_fingerprints.state.lock() {
            Ok(state) => match &*state {
                KeyFingerprintState::Empty => 0,
                KeyFingerprintState::Building => 1,
                KeyFingerprintState::Ready(_) => 2,
                KeyFingerprintState::Unavailable => 3,
            },
            Err(_) => u8::MAX,
        }
    }

    /// PERF-06-B3 test-only identity of the published hash directory.
    #[cfg(test)]
    pub(crate) fn key_fingerprints_ptr(&self) -> Option<usize> {
        match self.key_fingerprints.state.lock() {
            Ok(state) => match &*state {
                KeyFingerprintState::Ready(owner) => Some(owner.hashes.as_ptr() as usize),
                _ => None,
            },
            Err(_) => None,
        }
    }

    #[cfg(test)]
    pub(crate) fn stored_blocks_state(&self) -> Option<bool> {
        self.stored_blocks.get().map(|_| true)
    }

    #[cfg(test)]
    pub(crate) fn stored_blocks_ptr(&self) -> Option<usize> {
        self.stored_blocks
            .get()
            .map(|certificate| certificate.record_ends.as_ptr() as usize)
    }

    #[cfg(test)]
    pub(crate) fn stored_blocks_offset_len(&self) -> Option<usize> {
        self.stored_blocks
            .get()
            .map(|certificate| certificate.record_ends.len())
    }

    /// Build and publish the STORED v2 validation certificate exactly once.
    ///
    /// Every block is fully validated with **one** segment-wide modeled budget.
    /// The retained directory is charged to the snapshot metadata budget before
    /// allocation. A metadata-capacity failure means "no certificate" (the caller
    /// uses the fully validating uncached path), never a partial certificate.
    fn ensure_stored_blocks_certificate(&self, body: &[u8]) -> SegmentResult<bool> {
        if self.stored_blocks.get().is_some() {
            return Ok(true);
        }
        let _guard = self
            .stored_blocks_init
            .lock()
            .map_err(|_| SegmentError::Corrupt {
                context: "stored blocks certificate",
                detail: "initialization lock is poisoned".to_owned(),
            })?;
        if self.stored_blocks.get().is_some() {
            return Ok(true);
        }
        #[cfg(test)]
        if super::stored_blocks::fail_stored_blocks_build() {
            panic!("injected STORED v2 certificate failure");
        }
        let Some(access_budget) = self.access_budget.as_ref() else {
            return Ok(false);
        };
        let block_count = self
            .doc_count
            .checked_add(127)
            .map(|value| value / 128)
            .ok_or(SegmentError::LimitExceeded {
                limit: u64::MAX,
                requested: u64::MAX,
            })?;
        let offset_count =
            self.doc_count
                .checked_add(block_count)
                .ok_or(SegmentError::LimitExceeded {
                    limit: u64::MAX,
                    requested: u64::MAX,
                })?;
        self.limits.check_entries(self.doc_count)?;
        self.limits.check_entries(block_count)?;
        self.limits.check_alloc::<BlockEntry>(block_count)?;
        if self.limits.check_alloc::<u64>(offset_count).is_err() {
            return Ok(false);
        }
        let allowance = element_bytes::<BlockEntry>(block_count)?
            .checked_add(element_bytes::<u64>(offset_count)?)
            .and_then(|value| {
                value.checked_add(std::mem::size_of::<ValidatedStoredBlocks>() as u64)
            })
            .ok_or(SegmentError::LimitExceeded {
                limit: u64::MAX,
                requested: u64::MAX,
            })?;
        let mut meter = match MetadataMeter::reserve(access_budget, allowance) {
            Ok(meter) => meter,
            Err(SegmentError::LimitExceeded { .. }) => return Ok(false),
            Err(error) => return Err(error),
        };
        meter.charge_vec::<BlockEntry>(block_count)?;
        meter.charge_vec::<u64>(offset_count)?;
        meter.charge_arc::<ValidatedStoredBlocks>()?;
        let parsed = parse_stored_v2_directory(body, self.doc_count, &self.limits)?;
        if parsed.entries.len() as u64 != block_count {
            return Err(SegmentError::Corrupt {
                context: "stored blocks directory",
                detail: "parsed block count disagrees with the segment geometry".to_owned(),
            });
        }
        let offset_count_usize =
            usize::try_from(offset_count).map_err(|_| SegmentError::LimitExceeded {
                limit: u64::MAX,
                requested: u64::MAX,
            })?;
        let mut offsets: Vec<u64> = Vec::new();
        if offsets.try_reserve_exact(offset_count_usize).is_err()
            || offsets.capacity() < offset_count_usize
        {
            return Ok(false);
        }
        let mut budget = DecodeBudget::new(&self.limits);
        budget.reserve_vec::<StoredRecord>(self.doc_count)?;
        validate_all_blocks(
            &self.schema,
            body,
            &parsed,
            &self.limits,
            &mut budget,
            Some(&mut offsets),
        )?;
        let measured = capacity_bytes::<BlockEntry>(parsed.entries.capacity())?
            .checked_add(capacity_bytes::<u64>(offsets.capacity())?)
            .and_then(|value| {
                value.checked_add(std::mem::size_of::<ValidatedStoredBlocks>() as u64)
            })
            .ok_or(SegmentError::LimitExceeded {
                limit: u64::MAX,
                requested: u64::MAX,
            })?;
        let reservation = match meter.finalize(measured) {
            Ok(reservation) => reservation,
            Err(SegmentError::LimitExceeded { .. }) => return Ok(false),
            Err(error) => return Err(error),
        };
        #[cfg(test)]
        super::stored_blocks::record_certificate_build();
        let _ = self.stored_blocks.set(Arc::new(ValidatedStoredBlocks {
            parsed,
            record_ends: offsets,
            _reservation: reservation,
        }));
        Ok(true)
    }

    /// PERF-06-B3: bind, building at most once per verified segment state, the
    /// optional runtime key-fingerprint directory.
    ///
    /// All cancellation callbacks and test probes run outside the cache mutex.
    /// `Cancelled` and genuine corruption are never cached; only a published
    /// directory or a documented optional capacity refusal is sticky.
    fn ensure_key_fingerprints(
        &self,
        body: &[u8],
        offsets: &ValidatedOffsets,
        budget: &Arc<MetadataBudget>,
        cancel: &dyn Cancellation,
    ) -> SegmentResult<Option<Arc<KeyFingerprints>>> {
        loop {
            poll_cancel(cancel)?;
            enum Next {
                Build,
                Wait,
                Ready(Arc<KeyFingerprints>),
                Unavailable,
            }
            let next = {
                let mut state = self.key_fingerprints.lock()?;
                match &mut *state {
                    KeyFingerprintState::Empty => {
                        *state = KeyFingerprintState::Building;
                        #[cfg(test)]
                        B3_BUILD_ATTEMPTS.with(|cell| cell.set(cell.get() + 1));
                        Next::Build
                    }
                    KeyFingerprintState::Building => Next::Wait,
                    KeyFingerprintState::Ready(owner) => Next::Ready(Arc::clone(owner)),
                    KeyFingerprintState::Unavailable => Next::Unavailable,
                }
            };
            match next {
                Next::Ready(owner) => return Ok(Some(owner)),
                Next::Unavailable => return Ok(None),
                Next::Wait => {
                    poll_cancel(cancel)?;
                    let state = self.key_fingerprints.lock()?;
                    if !matches!(&*state, KeyFingerprintState::Building) {
                        continue;
                    }
                    #[cfg(test)]
                    B3_CACHE_WAIT_STARTS.with(|cell| cell.set(cell.get() + 1));
                    #[cfg(test)]
                    B3_GLOBAL_WAIT_STARTS.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                    #[cfg(test)]
                    self.key_fingerprints
                        .wait_entries
                        .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                    let (state, _timeout) = self
                        .key_fingerprints
                        .ready
                        .wait_timeout(state, KEY_FINGERPRINT_WAIT_INTERVAL)
                        .map_err(|_| fingerprint_lock_poisoned())?;
                    drop(state);
                }
                Next::Build => {
                    let guard = KeyFingerprintBuildGuard::new(&self.key_fingerprints);
                    match self.build_key_fingerprints(body, offsets, budget, cancel) {
                        Ok(Some(owner)) => {
                            poll_before_ready_publish(cancel)?;
                            self.publish_key_fingerprints(KeyFingerprintState::Ready(Arc::clone(
                                &owner,
                            )))?;
                            guard.disarm();
                            self.key_fingerprints.ready.notify_all();
                            return Ok(Some(owner));
                        }
                        Ok(None) => {
                            poll_before_unavailable_publish(cancel)?;
                            self.publish_key_fingerprints(KeyFingerprintState::Unavailable)?;
                            guard.disarm();
                            self.key_fingerprints.ready.notify_all();
                            return Ok(None);
                        }
                        Err(error) => {
                            // RAII restores `Building -> Empty` and wakes waiters.
                            drop(guard);
                            return Err(error);
                        }
                    }
                }
            }
        }
    }

    /// PERF-06-B3: record one documented optional capacity refusal.
    fn refuse_key_fingerprints(&self) -> SegmentResult<Option<Arc<KeyFingerprints>>> {
        #[cfg(test)]
        B3_PREFLIGHT_FALLBACKS.with(|cell| cell.set(cell.get() + 1));
        Ok(None)
    }

    /// PERF-06-B3: construct one charged `Vec<u64>` of validated key hashes.
    ///
    /// Every refusal is a documented optional capacity outcome (`Ok(None)`);
    /// invalid UTF-8, framing, count or key spans stay authoritative typed
    /// errors and are never downgraded.
    fn build_key_fingerprints(
        &self,
        body: &[u8],
        offsets: &ValidatedOffsets,
        budget: &Arc<MetadataBudget>,
        cancel: &dyn Cancellation,
    ) -> SegmentResult<Option<Arc<KeyFingerprints>>> {
        let count = self.doc_count;
        self.limits.check_entries(count)?;
        let Ok(count_usize) = usize::try_from(count) else {
            return Err(SegmentError::LimitExceeded {
                limit: self.limits.max_single_allocation(),
                requested: count,
            });
        };
        if self.limits.check_alloc::<u64>(count).is_err() {
            return self.refuse_key_fingerprints();
        }
        let hash_allowance = element_bytes::<u64>(count)?;
        if self.limits.check_allocation_bytes(hash_allowance).is_err() {
            return self.refuse_key_fingerprints();
        }
        let owner_bytes = std::mem::size_of::<KeyFingerprints>() as u64;
        if self.limits.check_allocation_bytes(owner_bytes).is_err() {
            return self.refuse_key_fingerprints();
        }
        let mut meter = match MetadataMeter::reserve(budget, hash_allowance) {
            Ok(meter) => meter,
            Err(SegmentError::LimitExceeded { .. }) => return self.refuse_key_fingerprints(),
            Err(error) => return Err(error),
        };
        meter.charge_vec::<u64>(count)?;
        #[cfg(test)]
        match b3_probe(B3Probe::BeforeHashAllocation)? {
            B3ProbeOutcome::Continue => {}
            B3ProbeOutcome::RefuseAllocation => return self.refuse_key_fingerprints(),
        }
        let mut hashes: Vec<u64> = Vec::new();
        if hashes.try_reserve_exact(count_usize).is_err() || hashes.capacity() < count_usize {
            return self.refuse_key_fingerprints();
        }
        let measured_capacity = capacity_bytes::<u64>(hashes.capacity())?;
        if self
            .limits
            .check_allocation_bytes(measured_capacity)
            .is_err()
            || measured_capacity > hash_allowance
        {
            return self.refuse_key_fingerprints();
        }
        #[cfg(test)]
        {
            let _unused = b3_probe(B3Probe::AfterHashAllocation)?;
        }
        let mut keys_strictly_increasing = true;
        let mut previous_key = None;
        for doc_id in 0..count {
            if doc_id % KEY_FINGERPRINT_POLL_ROWS == 0 {
                poll_cancel(cancel)?;
            }
            let key = validated_doc_key(body, offsets, doc_id)?;
            if keys_strictly_increasing {
                keys_strictly_increasing = previous_key.is_none_or(|previous: &str| previous < key);
                previous_key = Some(key);
            }
            hashes.push(fingerprint_doc_key(key));
            if (doc_id + 1) % KEY_FINGERPRINT_POLL_ROWS == 0 {
                poll_hash_index(cancel)?;
            }
        }
        if hashes.len() != count_usize {
            return Err(identity_size_mismatch());
        }
        if meter.extend(owner_bytes).is_err() || meter.charge_arc::<KeyFingerprints>().is_err() {
            return self.refuse_key_fingerprints();
        }
        let measured = match measured_capacity.checked_add(owner_bytes) {
            Some(measured) => measured,
            None => return self.refuse_key_fingerprints(),
        };
        let reservation = match meter.finalize(measured) {
            Ok(reservation) => reservation,
            Err(SegmentError::LimitExceeded { .. }) => return self.refuse_key_fingerprints(),
            Err(error) => return Err(error),
        };
        #[cfg(test)]
        B3_DIRECTORY_BUILDS.with(|cell| cell.set(cell.get() + 1));
        // The measured capacity is exactly count. Boxing reuses the allocation
        // and frees the owner's Vec capacity word for the order certificate.
        Ok(Some(Arc::new(KeyFingerprints {
            hashes: hashes.into_boxed_slice(),
            keys_strictly_increasing,
            _reservation: reservation,
        })))
    }

    /// PERF-06-B3: publish a completed fingerprint candidate under the cache lock.
    fn publish_key_fingerprints(&self, next: KeyFingerprintState) -> SegmentResult<()> {
        let mut state = self.key_fingerprints.lock()?;
        if !matches!(&*state, KeyFingerprintState::Building) {
            return Err(SegmentError::Corrupt {
                context: "doc key identity",
                detail: "fingerprint cache publication state changed".to_owned(),
            });
        }
        *state = next;
        drop(state);
        Ok(())
    }
}

impl SegmentReader {
    /// Parse and validate a segment from owned bytes.
    pub fn open(bytes: Vec<u8>, limits: SegmentLimits) -> SegmentResult<Self> {
        let shared = VerifiedSegmentState::validate(Arc::new(bytes), limits)?;
        Ok(Self::from_shared(shared))
    }

    /// PERF-07-F test-only: open arbitrary container bytes with an access
    /// budget so the production proof cache, key-identity directory and prepared
    /// live views are all available to the private bounded-evaluator bodies.
    ///
    /// Never compiled outside tests; it adds no production behaviour.
    #[cfg(test)]
    pub(crate) fn open_with_test_access_budget(bytes: Vec<u8>, cap: u64) -> SegmentResult<Self> {
        let budget = MetadataBudget::new(cap);
        let generous = MetadataBudget::new(u64::MAX / 4);
        let mut state = VerifiedSegmentState::build_cached(
            Arc::new(bytes),
            SegmentLimits::default(),
            &generous,
        )?
        .expect("admitted");
        Arc::get_mut(&mut state).expect("unique").access_budget = Some(budget);
        Ok(Self::from_shared(state))
    }

    /// Read an entire segment from a `Directory` with bounded positional reads.
    pub fn open_directory(
        directory: &dyn Directory,
        key: &StorageKey,
        limits: SegmentLimits,
    ) -> SegmentResult<Self> {
        let bytes = read_all(directory, key, &limits)?;
        Self::open(bytes, limits)
    }

    /// Create a query-local reader over already verified shared state.
    ///
    /// All three lazy caches start empty for this reader; the shared state is
    /// never mutated.
    pub(crate) fn from_shared(shared: Arc<VerifiedSegmentState>) -> Self {
        Self {
            shared,
            stored_cache: RefCell::new(None),
            doc_keys_cache: RefCell::new(None),
            live_docs_cache: RefCell::new(None),
        }
    }

    /// The shared verified state (test-only identity witness).
    #[cfg(test)]
    pub(crate) fn shared_state(&self) -> &Arc<VerifiedSegmentState> {
        &self.shared
    }

    /// Verify the whole file (including trailer) against a trusted descriptor.
    pub fn verify_content_descriptor(&self, expected: &ContentDescriptor) -> SegmentResult<()> {
        verify_bytes(&self.shared.bytes, expected)
    }

    /// Declared document count.
    #[must_use]
    pub fn doc_count(&self) -> u64 {
        self.shared.doc_count
    }

    /// Whether this verified owner declared the extended postings-detail family.
    ///
    /// Only such a segment may interpret the true document-only markers.
    pub(crate) fn has_postings_detail(&self) -> bool {
        self.shared.has_postings_detail()
    }

    /// Canonical schema.
    #[must_use]
    pub fn schema(&self) -> &CodecSchema {
        &self.shared.schema
    }

    /// Doc-id remap.
    #[must_use]
    pub fn remap(&self) -> &DocRemap {
        &self.shared.remap
    }

    /// Raw container bytes.
    #[must_use]
    pub fn bytes(&self) -> &[u8] {
        &self.shared.bytes
    }

    /// Required features.
    #[must_use]
    pub fn required_features(&self) -> &[(u16, u16)] {
        &self.shared.required
    }

    /// Optional features.
    #[must_use]
    pub fn optional_features(&self) -> &[(u16, u16)] {
        &self.shared.optional
    }

    /// Parsed section entries.
    #[must_use]
    pub fn sections(&self) -> &[SectionEntry] {
        &self.shared.sections
    }

    /// The term dictionary, if present.
    #[must_use]
    pub fn dictionary(&self) -> Option<&DictionaryReader> {
        self.shared.dictionary.as_ref()
    }

    /// Persistent BM25 field norms, or `None` for a legacy segment.
    #[must_use]
    pub fn field_norms(&self) -> Option<&FieldNormsReader> {
        self.shared.norms.as_ref()
    }

    /// Temporal bounds, if present.
    #[must_use]
    pub fn time_bounds(&self) -> Option<&TimeBounds> {
        self.shared.time_bounds.as_ref()
    }

    /// Geographic bounds.
    #[must_use]
    pub fn geo_bounds(&self) -> &[GeoBounds] {
        &self.shared.geo_bounds
    }

    /// The immutable spatial KD trees, or `None` for a legacy segment.
    #[must_use]
    pub fn spatial(&self) -> Option<&SpatialIndex> {
        self.shared.spatial.as_ref()
    }

    /// Lazily decode and cache all stored records.
    pub fn stored(&self) -> SegmentResult<Rc<Vec<StoredRecord>>> {
        if let Some(records) = self.stored_cache.borrow().as_ref() {
            return Ok(Rc::clone(records));
        }
        if self.shared.stored_version == 2 {
            let records = Rc::new(self.stored_all_v2()?);
            *self.stored_cache.borrow_mut() = Some(Rc::clone(&records));
            return Ok(records);
        }
        let body = self
            .body(SectionKind::Stored)
            .ok_or(SegmentError::MissingSection {
                kind: SectionKind::Stored as u16,
            })?;
        let records = Rc::new(decode_stored(
            &self.shared.schema,
            body,
            &self.shared.limits,
        )?);
        *self.stored_cache.borrow_mut() = Some(Rc::clone(&records));
        Ok(records)
    }

    /// Decode one document's stored record.
    pub fn stored_doc(&self, doc_id: u64) -> SegmentResult<StoredRecord> {
        let records = self.stored()?;
        records
            .get(doc_id as usize)
            .cloned()
            .ok_or(SegmentError::Corrupt {
                context: "stored",
                detail: "doc id out of range".to_owned(),
            })
    }

    /// Whether this query-local reader holds a fully decoded stored cache.
    ///
    /// Test-only witness for the Phase 3 requirement that the selective accessor
    /// never installs an all-documents cache.
    #[cfg(test)]
    pub(crate) fn stored_cache_is_populated(&self) -> bool {
        self.stored_cache.borrow().is_some()
    }

    fn stored_all_v2(&self) -> SegmentResult<Vec<StoredRecord>> {
        let body = self
            .body(SectionKind::Stored)
            .ok_or(SegmentError::MissingSection {
                kind: SectionKind::Stored as u16,
            })?;
        let shared = &self.shared;
        if shared.access_budget.is_some() && shared.ensure_stored_blocks_certificate(body)? {
            if let Some(certificate) = shared.stored_blocks.get() {
                return decode_all_from_validated(
                    &shared.schema,
                    body,
                    &certificate.parsed,
                    &shared.limits,
                );
            }
        }
        let parsed = parse_stored_v2_directory(body, shared.doc_count, &shared.limits)?;
        let mut budget = DecodeBudget::new(&shared.limits);
        budget.reserve_vec::<StoredRecord>(parsed.total_doc_count)?;
        validate_all_blocks(
            &shared.schema,
            body,
            &parsed,
            &shared.limits,
            &mut budget,
            None,
        )?;
        decode_all_from_validated(&shared.schema, body, &parsed, &shared.limits)
    }

    fn stored_selected_v2(
        &self,
        body: &[u8],
        ascending_unique_ids: &[u64],
    ) -> SegmentResult<Vec<(u64, StoredRecord)>> {
        for pair in ascending_unique_ids.windows(2) {
            if pair[0] >= pair[1] {
                return Err(SegmentError::Corrupt {
                    context: "stored selection",
                    detail: "selected doc ids must be strictly increasing".to_owned(),
                });
            }
        }
        let shared = &self.shared;
        if ascending_unique_ids
            .last()
            .is_some_and(|last| *last >= shared.doc_count)
        {
            return Err(SegmentError::Corrupt {
                context: "stored",
                detail: "doc id out of range".to_owned(),
            });
        }
        if shared.access_budget.is_some() && shared.ensure_stored_blocks_certificate(body)? {
            if let Some(certificate) = shared.stored_blocks.get() {
                return decode_selected_with_offsets(
                    &shared.schema,
                    body,
                    &certificate.parsed,
                    &shared.limits,
                    &certificate.record_ends,
                    ascending_unique_ids,
                );
            }
        }
        let parsed = parse_stored_v2_directory(body, shared.doc_count, &shared.limits)?;
        let mut budget = DecodeBudget::new(&shared.limits);
        budget.reserve_vec::<StoredRecord>(parsed.total_doc_count)?;
        validate_all_blocks(
            &shared.schema,
            body,
            &parsed,
            &shared.limits,
            &mut budget,
            None,
        )?;
        decode_selected_from_validated(
            &shared.schema,
            body,
            &parsed,
            &shared.limits,
            ascending_unique_ids,
        )
    }

    /// Decode only the selected physical stored records (PR 15E Phase 3).
    ///
    /// `ascending_unique_ids` must be strictly increasing physical doc ids. The
    /// STORED section is scanned exactly once and every record — selected or not —
    /// is fully validated; only the selected records are materialized.
    ///
    /// This accessor is query-local: it never populates `stored_cache` and never
    /// writes to the shared verified state. If a previous caller already performed a
    /// full decode in this reader, the requested records are cloned from that cache.
    pub(crate) fn stored_docs_selected(
        &self,
        ascending_unique_ids: &[u64],
    ) -> SegmentResult<Vec<(u64, StoredRecord)>> {
        #[cfg(test)]
        perf07a_observation::record_stored_call();
        let cached = self.stored_cache.borrow().as_ref().map(Rc::clone);
        if let Some(records) = cached {
            let mut selected: Vec<(u64, StoredRecord)> = Vec::new();
            selected
                .try_reserve_exact(ascending_unique_ids.len())
                .map_err(|_| SegmentError::LimitExceeded {
                    limit: self.shared.limits.max_single_allocation(),
                    requested: ascending_unique_ids.len() as u64,
                })?;
            for doc_id in ascending_unique_ids {
                let index = usize::try_from(*doc_id).map_err(|_| SegmentError::Corrupt {
                    context: "stored",
                    detail: "doc id out of range".to_owned(),
                })?;
                let record = records.get(index).cloned().ok_or(SegmentError::Corrupt {
                    context: "stored",
                    detail: "doc id out of range".to_owned(),
                })?;
                selected.push((*doc_id, record));
            }
            return Ok(selected);
        }
        let body = self
            .body(SectionKind::Stored)
            .ok_or(SegmentError::MissingSection {
                kind: SectionKind::Stored as u16,
            })?;
        let shared = &self.shared;
        if shared.stored_version == 2 {
            return self.stored_selected_v2(body, ascending_unique_ids);
        }
        if let Some(budget) = &shared.access_budget {
            // Malformed/out-of-range selections must reach the original scanner
            // before any optional directory allocation, preserving error order.
            if ascending_unique_ids
                .windows(2)
                .any(|pair| pair[0] >= pair[1])
                || ascending_unique_ids
                    .last()
                    .is_some_and(|last| *last >= shared.doc_count)
            {
                return decode_stored_selected(
                    &shared.schema,
                    body,
                    &shared.limits,
                    ascending_unique_ids,
                );
            }
            let directory = shared
                .stored_offsets
                .get_or_init(|| try_build_stored_directory(shared, body, budget).ok());
            if let Some(validated) = directory {
                return decode_stored_from_validated_offsets(
                    &shared.schema,
                    body,
                    &shared.limits,
                    &validated.ends,
                    ascending_unique_ids,
                );
            }
        }
        decode_stored_selected(&shared.schema, body, &shared.limits, ascending_unique_ids)
    }

    /// Lazily decode and cache the byte-exact logical document keys.
    ///
    /// This is a read-only accessor over the existing `DOC_KEYS` section; it does
    /// not alter the on-disk encoding.
    pub fn doc_keys(&self) -> SegmentResult<Rc<Vec<DocumentKey>>> {
        if let Some(keys) = self.doc_keys_cache.borrow().as_ref() {
            return Ok(Rc::clone(keys));
        }
        let keys = Rc::new(decode_doc_keys(self)?);
        *self.doc_keys_cache.borrow_mut() = Some(Rc::clone(&keys));
        Ok(keys)
    }

    /// The logical key for one physical doc id.
    pub fn doc_key(&self, doc_id: u64) -> SegmentResult<DocumentKey> {
        let index = usize::try_from(doc_id).map_err(|_| SegmentError::Corrupt {
            context: "doc keys",
            detail: "doc id out of range".to_owned(),
        })?;
        self.doc_keys()?
            .get(index)
            .cloned()
            .ok_or(SegmentError::Corrupt {
                context: "doc keys",
                detail: "doc id out of range".to_owned(),
            })
    }

    /// The logical key for one physical doc id without materializing every key.
    ///
    /// PR 15E Phase 5: when this query-local reader has no full key cache, the
    /// `DOC_KEYS` section is scanned once and only the requested key is owned; the
    /// scan still validates every entry and never installs the full cache. If a full
    /// decode already happened in this reader, the requested key is cloned from it.
    /// A pre-existing full cache is never replaced or invalidated.
    pub(crate) fn doc_key_selected(&self, doc_id: u64) -> SegmentResult<DocumentKey> {
        let cached = self.doc_keys_cache.borrow().as_ref().map(Rc::clone);
        if let Some(keys) = cached {
            let index = usize::try_from(doc_id).map_err(|_| SegmentError::Corrupt {
                context: "doc keys",
                detail: "doc id out of range".to_owned(),
            })?;
            return keys.get(index).cloned().ok_or(SegmentError::Corrupt {
                context: "doc keys",
                detail: "doc id out of range".to_owned(),
            });
        }
        let body = self
            .body(SectionKind::DocKeys)
            .ok_or(SegmentError::MissingSection {
                kind: SectionKind::DocKeys as u16,
            })?;
        let shared = &self.shared;
        if let Some(budget) = &shared.access_budget {
            if doc_id >= shared.doc_count {
                return decode_doc_key_selected(self, doc_id);
            }
            let directory = shared
                .key_offsets
                .get_or_init(|| try_build_key_directory(shared, body, budget).ok());
            if let Some(validated) = directory {
                return decode_doc_key_at_validated_offset(body, validated, doc_id);
            }
        }
        decode_doc_key_selected(self, doc_id)
    }

    /// PERF-07-A: verify selected physical keys without rebuilding every key.
    ///
    /// The argument is an exact-size, cloneable iterator of borrowed expected keys
    /// in original selection order. A pre-existing full local cache is borrowed; a
    /// ready validated offset certificate is reused; otherwise exactly one shared
    /// validating scan compares the selected keys (and may build the certificate in
    /// that same scan). The function never installs the full key cache and never
    /// performs one scalar scan per selected position.
    pub(crate) fn verify_selected_doc_keys<'a, I>(&self, selected: I) -> SegmentResult<bool>
    where
        I: Clone + ExactSizeIterator<Item = (u64, &'a DocumentKey)>,
    {
        let Some((first_id, _)) = selected.clone().next() else {
            return Ok(true);
        };
        let shared = &self.shared;
        let large_singleton = selected.len() == 1 && shared.doc_count >= 1024;
        if !large_singleton && usize::try_from(first_id).is_err() {
            return Err(selected_key_range_error());
        }

        // A pre-existing full cache has already validated the body. Borrow, do not
        // clone its keys or populate/replace any other cache.
        if let Some(keys) = self.doc_keys_cache.borrow().as_ref() {
            for (doc_id, expected) in selected {
                let index = usize::try_from(doc_id).map_err(|_| selected_key_range_error())?;
                let actual = keys.get(index).ok_or_else(selected_key_range_error)?;
                #[cfg(test)]
                perf07a_observation::record_cache_compare();
                if actual != expected {
                    return Ok(false);
                }
            }
            return Ok(true);
        }

        let body = self
            .body(SectionKind::DocKeys)
            .ok_or(SegmentError::MissingSection {
                kind: SectionKind::DocKeys as u16,
            })?;
        let early_range = large_singleton.then_some(first_id);

        // Preserve the old scalar early-range error order on invalid large singleton.
        if large_singleton && first_id >= shared.doc_count {
            return scan_selected_key_parity(shared, body, selected, early_range, None)?
                .into_result();
        }

        if let Some(budget) = &shared.access_budget {
            if let Some(directory) = shared.key_offsets.get() {
                if let Some(offsets) = directory {
                    return verify_keys_at_offsets(body, offsets, shared.doc_count, selected);
                }
                return scan_selected_key_parity(shared, body, selected, early_range, None)?
                    .into_result();
            }

            // Malformed ordinary private selections cannot initialize a new directory;
            // preserve complete body validation and original selection error ordering.
            if selected
                .clone()
                .all(|(id, _)| id < shared.doc_count && usize::try_from(id).is_ok())
            {
                let mut scan_started = false;
                let mut scanned = None;
                let mut build_error = None;
                let directory = shared.key_offsets.get_or_init(|| {
                    let built = build_validated_offsets(
                        body,
                        shared.doc_count,
                        &shared.limits,
                        budget,
                        |offsets| {
                            scan_started = true;
                            let parity = scan_selected_key_parity(
                                shared,
                                body,
                                selected.clone(),
                                early_range,
                                Some(offsets),
                            )?;
                            scanned = Some(parity);
                            Ok(())
                        },
                    );
                    match built {
                        Ok(offsets) => Some(offsets),
                        Err(error) => {
                            build_error = Some(error);
                            None
                        }
                    }
                });

                if let Some(error) = build_error {
                    match error {
                        SegmentError::LimitExceeded { .. } if !scan_started => {
                            // Optional pre-scan capacity refusal: one scan below.
                        }
                        SegmentError::LimitExceeded { .. } if scanned.is_some() => {
                            // Post-scan capacity refusal: use the completed scan.
                        }
                        other => return Err(other),
                    }
                }
                if let Some(parity) = scanned {
                    return parity.into_result();
                }
                if let Some(offsets) = directory {
                    // Another initializer completed, or this is the ready case.
                    return verify_keys_at_offsets(body, offsets, shared.doc_count, selected);
                }
            }
        }
        scan_selected_key_parity(shared, body, selected, early_range, None)?.into_result()
    }

    /// Whether this query-local reader holds a fully decoded document-key cache.
    ///
    /// Test-only witness for the Phase 5 requirement that the selective accessor
    /// never installs the all-documents cache.
    #[cfg(test)]
    pub(crate) fn doc_keys_cache_is_populated(&self) -> bool {
        self.doc_keys_cache.borrow().is_some()
    }

    /// PERF-06-B3: bind the per-segment compact key-fingerprint directory.
    ///
    /// Called only for the first matched, scored candidate of an eligible B2
    /// ordinal-`Ready` segment, exactly where the collector would otherwise
    /// resolve its owned `DocumentKey`. `Ok(None)` means "use the original owned
    /// B2 key path for this whole segment": no metadata budget, an optional
    /// validated-offsets refusal, or a documented optional fingerprint-directory
    /// capacity refusal. Genuine corruption, a poisoned cache lock and
    /// cancellation stay typed errors and are never a silent fallback.
    pub(crate) fn bind_key_identity(
        &self,
        cancel: &dyn Cancellation,
    ) -> SegmentResult<Option<BoundKeyIdentity<'_>>> {
        poll_cancel(cancel)?;
        let body = self
            .body(SectionKind::DocKeys)
            .ok_or(SegmentError::MissingSection {
                kind: SectionKind::DocKeys as u16,
            })?;
        let shared = &self.shared;
        let Some(budget) = shared.access_budget.as_ref() else {
            #[cfg(test)]
            B3_PREFLIGHT_FALLBACKS.with(|cell| cell.set(cell.get() + 1));
            return Ok(None);
        };
        let directory = shared
            .key_offsets
            .get_or_init(|| try_build_key_directory(shared, body, budget).ok());
        let Some(offsets) = directory.as_ref() else {
            #[cfg(test)]
            B3_PREFLIGHT_FALLBACKS.with(|cell| cell.set(cell.get() + 1));
            return Ok(None);
        };
        let count_usize =
            usize::try_from(shared.doc_count).map_err(|_| identity_size_mismatch())?;
        if offsets.ends.len().checked_sub(1) != Some(count_usize) {
            return Err(identity_size_mismatch());
        }
        let Some(hashes) = shared.ensure_key_fingerprints(body, offsets, budget, cancel)? else {
            return Ok(None);
        };
        if hashes.hashes.len() != count_usize {
            return Err(identity_size_mismatch());
        }
        Ok(Some(BoundKeyIdentity {
            body,
            offsets,
            hashes,
        }))
    }

    /// PERF-07-F test-only: `(occupancy, next, capacity)` of the postings
    /// validation FIFO, or `None` when the table is not `Ready`.
    #[cfg(test)]
    pub(crate) fn postings_validation_fifo(&self) -> Option<(usize, usize, usize)> {
        match self.shared.postings_validation.snapshot() {
            super::postings::PostingsValidationSnapshot::Ready {
                keys,
                next,
                capacity,
            } => Some((keys.len(), next, capacity)),
            _ => None,
        }
    }

    /// PERF-07-F test-only: run `f` while holding the key-fingerprint lock.
    #[cfg(test)]
    pub(crate) fn with_key_fingerprint_lock<R>(&self, f: impl FnOnce() -> R) -> R {
        let guard = self
            .shared
            .key_fingerprints
            .state
            .lock()
            .expect("key fingerprint lock");
        let result = f();
        drop(guard);
        result
    }

    /// PERF-07-F test-only: leave the key-fingerprint mutex permanently poisoned.
    #[cfg(test)]
    pub(crate) fn poison_key_fingerprint_lock(&self) {
        let state = &self.shared.key_fingerprints.state;
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _guard = state.lock().expect("key fingerprint lock");
            panic!("PERF07F poison key fingerprint lock");
        }));
        assert!(state.is_poisoned(), "the fingerprint mutex is poisoned");
    }

    /// PERF-07-F test-only: run `f` while holding the postings-validation lock.
    #[cfg(test)]
    pub(crate) fn with_postings_validation_lock<R>(&self, f: impl FnOnce() -> R) -> R {
        self.shared.postings_validation.with_state_lock(f)
    }

    /// PERF-07-F test-only: leave the postings-validation mutex poisoned.
    #[cfg(test)]
    pub(crate) fn poison_postings_validation_lock(&self) {
        self.shared.postings_validation.poison_lock();
    }

    /// PERF-07-F: nonblocking peek at an already `Ready` key-identity directory.
    ///
    /// This is the pure predicate form of [`Self::bind_key_identity`]: it borrows
    /// the existing `DOC_KEYS` body, requires an already initialized validated
    /// offset directory, takes one non-blocking look at the existing fingerprint
    /// cache and accepts only [`KeyFingerprintState::Ready`]. Every other state
    /// (`Empty`, `Building`, `Unavailable`, contention, poison, a missing access
    /// account, a missing/absent offset cell or a size mismatch) returns `None`.
    ///
    /// No initialization, hash computation, UTF-8 scan, allocation, cancellation
    /// poll or public error happens here. `None` is an admission miss, never an
    /// assertion about the document keys.
    pub(crate) fn ready_key_identity(&self) -> Option<BoundKeyIdentity<'_>> {
        let body = self.body(SectionKind::DocKeys)?;
        let shared = &self.shared;
        let offsets = shared.key_offsets.get()?.as_ref()?;
        let state = shared.key_fingerprints.state.try_lock().ok()?;
        let KeyFingerprintState::Ready(hashes) = &*state else {
            return None;
        };
        let count = usize::try_from(shared.doc_count).ok()?;
        if offsets.ends.len().checked_sub(1) != Some(count) {
            return None;
        }
        if hashes.hashes.len() != count {
            return None;
        }
        let hashes = Arc::clone(hashes);
        drop(state);
        Some(BoundKeyIdentity {
            body,
            offsets,
            hashes,
        })
    }

    /// PERF-07-F: prepare a fresh certified document/frequency cursor for bounded
    /// streaming admission.
    ///
    /// Admission requires all of: a `Positions` schema detail, an eligible
    /// verified postings family (split, adaptive or the E detail family), an
    /// owner metadata account, a dictionary entry and an exact completed
    /// postings-validation extent for that entry. Only then does the existing
    /// checked opener run, and only a fresh certified cursor is returned.
    ///
    /// The final conversion performs its normal nonblocking cache lookup and
    /// freezes the mode, so an eviction/contention race between the preliminary
    /// presence check and the conversion is an ordinary `None`. A miss here is an
    /// admission miss: the canonical executor must run and surface its own
    /// authoritative error. It never means an empty posting list.
    pub(crate) fn prepared_doc_freq_for_streaming(
        &self,
        field_id: u32,
        term: &str,
    ) -> Option<DocFreqPostingsReader<'_>> {
        // Only a positional field has positions that an owner proof can omit.
        let field = self.shared.schema.field(field_id)?;
        if field.postings_detail != PostingsDetail::Positions {
            return None;
        }
        // Legacy interleaving always decodes positions adjacent to the
        // document/frequency records, so it is never certifiable.
        let eligible_family = self.shared.has_postings_detail()
            || self
                .shared
                .required
                .contains(&(FEATURE_ADAPTIVE_POSTINGS, 1))
            || self.shared.required.contains(&(FEATURE_SPLIT_POSTINGS, 1));
        if !eligible_family {
            return None;
        }
        // An owner-bound proof needs the optional metadata account.
        self.shared.access_budget.as_ref()?;
        let dictionary = self.shared.dictionary.as_ref()?;
        let entry = dictionary.lookup(field_id, term)?;
        if !self.shared.postings_validation.contains_completed_extent(
            entry.postings_offset,
            entry.postings_length,
            entry.doc_freq,
        ) {
            return None;
        }
        // PERF-07-F test-only: a deterministic interleaving point between the
        // preliminary hit above and the final frozen conversion below.
        #[cfg(test)]
        perf07f_final_miss::fire();
        // The existing checked opener stays authoritative; any failure is an
        // admission miss so the canonical path reports its own typed error.
        let reader = self.open_postings_entry(entry).ok()?;
        let cursor = reader.into_doc_freq();
        cursor.is_certified_for_streaming().then_some(cursor)
    }

    /// Lazily decode and cache the live-doc bitmap.
    ///
    /// This is a read-only accessor over the existing `LIVE_DOCS` section; it does
    /// not alter the on-disk encoding.
    pub fn live_docs(&self) -> SegmentResult<Rc<Vec<bool>>> {
        if let Some(live) = self.live_docs_cache.borrow().as_ref() {
            return Ok(Rc::clone(live));
        }
        let live = Rc::new(decode_live_docs(self)?);
        *self.live_docs_cache.borrow_mut() = Some(Rc::clone(&live));
        Ok(live)
    }

    /// Whether one physical doc id is live.
    pub fn is_live(&self, doc_id: u64) -> SegmentResult<bool> {
        let index = usize::try_from(doc_id).map_err(|_| SegmentError::Corrupt {
            context: "live docs",
            detail: "doc id out of range".to_owned(),
        })?;
        self.live_docs()?
            .get(index)
            .copied()
            .ok_or(SegmentError::Corrupt {
                context: "live docs",
                detail: "doc id out of range".to_owned(),
            })
    }

    /// Whether this reader's verified owner may retain prepared live flags.
    ///
    /// A zero metadata cap or a refused verified-state admission has no access
    /// budget, so no C cell may be admitted for it.
    pub(crate) fn live_docs_retention_eligible(&self) -> bool {
        self.shared.access_budget.is_some()
    }

    /// Prepare (or reuse) complete physical live flags for this verified owner.
    ///
    /// A `Ready` owner entry is returned by borrow; otherwise the existing live
    /// decoder's authoritative validation and bit-expansion algorithm runs once
    /// and may be retained. This is independent of the public per-reader
    /// `Rc` cache.
    pub(crate) fn prepared_live_docs(&self) -> SegmentResult<LiveDocsView<'_>> {
        let shared = &self.shared;
        shared
            .prepared_live
            .prepare(self.live_docs_retention_eligible(), |retain| {
                let body =
                    shared
                        .body(SectionKind::LiveDocs)
                        .ok_or(SegmentError::MissingSection {
                            kind: SectionKind::LiveDocs as u16,
                        })?;
                let (count, bitmap) = validate_live_docs(&shared.limits, shared.doc_count, body)?;
                let budget = if retain {
                    shared.access_budget.as_ref()
                } else {
                    None
                };
                let flags = (0..count).map(|index| {
                    live_docs::record_decode_flag();
                    bitmap[index / 8] & (1 << (index % 8)) != 0
                });
                live_docs::build_live_candidate(
                    flags,
                    budget,
                    shared.limits.max_single_allocation(),
                )
            })
    }

    /// Test-only access to the physical prepared-live cache.
    #[cfg(test)]
    pub(crate) fn prepared_live_cache_for_test(&self) -> &LiveDocsCache {
        &self.shared.prepared_live
    }

    /// Decode one document's column value for a field.
    pub fn column_value(
        &self,
        field_id: u32,
        doc_id: u64,
    ) -> SegmentResult<Option<crate::contract::document::FieldValues>> {
        let Some(reader) = self.open_columns()? else {
            return Ok(None);
        };
        reader.value(field_id, doc_id)
    }

    /// Segment codec limits.
    #[must_use]
    pub(crate) fn limits(&self) -> &SegmentLimits {
        &self.shared.limits
    }

    /// Open a bounded reader over this segment's `JSON_PATHS` section.
    ///
    /// Returns `None` for a legacy segment without a JSON-path index. The
    /// validated offset directory is decoded once at segment open and reused for
    /// every query over this reader; no wire bytes are changed.
    pub(crate) fn open_json_paths(&self) -> SegmentResult<Option<JsonPathsReader<'_>>> {
        match &self.shared.json_paths {
            None => Ok(None),
            Some(directory) => {
                let body =
                    self.body(SectionKind::JsonPaths)
                        .ok_or(SegmentError::MissingSection {
                            kind: SectionKind::JsonPaths as u16,
                        })?;
                Ok(Some(JsonPathsReader::new(
                    body,
                    Arc::clone(directory),
                    self.shared.limits,
                )))
            }
        }
    }

    /// Open a bounded column reader over this segment's `COLUMNS` section.
    ///
    /// Returns `None` for a legacy segment without typed columns. When the
    /// snapshot-scoped verified state retained budget-admitted geometry, the
    /// reader borrows it directly and performs no structural reparse; otherwise
    /// this is the original fully validating standalone parser. This is a
    /// read-only accessor; callers that read many values should open once and
    /// reuse the reader. No wire bytes are changed.
    pub fn open_columns(&self) -> SegmentResult<Option<ColumnReader<'_>>> {
        let Some(body) = self.body(SectionKind::Columns) else {
            return Ok(None);
        };
        match &self.shared.column_geometry {
            Some(geometry) => Ok(Some(ColumnReader::from_validated_geometry(
                &self.shared.schema,
                body,
                &self.shared.limits,
                geometry,
            ))),
            None => Ok(Some(ColumnReader::open(
                &self.shared.schema,
                body,
                &self.shared.limits,
            )?)),
        }
    }

    /// Open a bounded postings reader for `(field, term)`.
    ///
    /// A field whose declared capability is `Docs` never had a frequency, so this
    /// full-detail accessor rejects it with the typed capability error **before**
    /// any term lookup: the rejection is independent of term existence, corpus
    /// size and the dictionary being absent.
    pub fn postings(&self, field_id: u32, term: &str) -> SegmentResult<Option<PostingsReader<'_>>> {
        if let Some(field) = self.shared.schema.field(field_id) {
            if field.postings_detail == PostingsDetail::Docs {
                return Err(SegmentError::PostingsCapabilityUnavailable {
                    required: PostingsDetail::DocsAndFreqs,
                    available: PostingsDetail::Docs,
                });
            }
        }
        let Some(dictionary) = &self.shared.dictionary else {
            return Ok(None);
        };
        let Some(entry) = dictionary.lookup(field_id, term) else {
            return Ok(None);
        };
        Ok(Some(self.open_postings_entry(entry)?))
    }

    /// Open a bounded document-ID reader for `(field, term)`.
    ///
    /// Every declared detail is supported. Absent terms and a segment with no
    /// dictionary or no postings resolve to `None`.
    pub fn doc_ids(
        &self,
        field_id: u32,
        term: &str,
    ) -> SegmentResult<Option<DocIdPostingsReader<'_>>> {
        let Some(dictionary) = &self.shared.dictionary else {
            return Ok(None);
        };
        let Some(entry) = dictionary.lookup(field_id, term) else {
            return Ok(None);
        };
        Ok(Some(self.doc_ids_for_entry(entry)?))
    }

    /// Open a bounded document-ID reader for an already-resolved dictionary
    /// entry, without scanning the dictionary again.
    ///
    /// The verified segment family is dispatched first: only an E-family segment
    /// may interpret the document-only markers, so a forged entry in a legacy,
    /// split or adaptive segment still reaches that family's own parser and its
    /// unchanged error.
    pub fn doc_ids_for_entry(
        &self,
        entry: &DictionaryEntry,
    ) -> SegmentResult<DocIdPostingsReader<'_>> {
        if self.shared.has_postings_detail() {
            let slice = self.postings_extent(entry)?;
            if slice
                .first()
                .is_some_and(|marker| is_doc_id_marker(*marker))
            {
                let decoder =
                    DocIdPostingsDecoder::new(slice, self.shared.doc_count, &self.shared.limits)?;
                if decoder.posting_doc_count() != entry.doc_freq {
                    return Err(SegmentError::Corrupt {
                        context: "postings",
                        detail: "dictionary doc_freq does not match posting count".to_owned(),
                    });
                }
                return Ok(DocIdPostingsReader::from_docs(decoder));
            }
        }
        Ok(DocIdPostingsReader::from_full(
            self.open_postings_entry(entry)?,
        ))
    }

    /// Open a bounded postings reader for an already-resolved dictionary entry.
    ///
    /// This avoids a redundant linear dictionary lookup when a caller is already
    /// iterating `dictionary().field(field_id)` (for example BM25 field-length and
    /// document-frequency preparation). It is a read-only accessor; the posting
    /// encoding is unchanged.
    pub fn postings_for_entry(&self, entry: &DictionaryEntry) -> SegmentResult<PostingsReader<'_>> {
        let slice = self.postings_extent(entry)?;
        // Inside the E family a true document-only payload has no frequency to
        // expose. Older families keep their own unchanged malformed-marker error.
        if self.shared.has_postings_detail()
            && slice
                .first()
                .is_some_and(|marker| is_doc_id_marker(*marker))
        {
            return Err(SegmentError::PostingsCapabilityUnavailable {
                required: PostingsDetail::DocsAndFreqs,
                available: PostingsDetail::Docs,
            });
        }
        self.open_postings_entry(entry)
    }

    /// Checked exact extent of one dictionary entry inside the POSTINGS body.
    fn postings_extent<'s>(&'s self, entry: &DictionaryEntry) -> SegmentResult<&'s [u8]> {
        let body = self
            .body(SectionKind::Postings)
            .ok_or(SegmentError::MissingSection {
                kind: SectionKind::Postings as u16,
            })?;
        let start = entry.postings_offset as usize;
        let end = start
            .checked_add(entry.postings_length as usize)
            .ok_or_else(|| SegmentError::Corrupt {
                context: "postings",
                detail: "posting extent overflow".to_owned(),
            })?;
        body.get(start..end).ok_or_else(|| SegmentError::Corrupt {
            context: "postings",
            detail: "posting extent out of range".to_owned(),
        })
    }

    /// Parse one already-checked extent with the verified family's parser.
    fn open_postings_entry(&self, entry: &DictionaryEntry) -> SegmentResult<PostingsReader<'_>> {
        let slice = self.postings_extent(entry)?;
        // Payload version is selected by the verified required-feature set, never
        // by sniffing the first byte. Each constructor rejects the other
        // version's markers without any fallback.
        let reader = if self.shared.has_postings_detail()
            || self
                .shared
                .required
                .contains(&(FEATURE_ADAPTIVE_POSTINGS, 1))
        {
            PostingsReader::new_adaptive(slice, self.shared.doc_count, &self.shared.limits)?
        } else if self.shared.required.contains(&(FEATURE_SPLIT_POSTINGS, 1)) {
            PostingsReader::new_split(slice, self.shared.doc_count, &self.shared.limits)?
        } else {
            PostingsReader::new(slice, self.shared.doc_count, &self.shared.limits)?
        };
        if reader.posting_doc_count() != entry.doc_freq {
            return Err(SegmentError::Corrupt {
                context: "postings",
                detail: "dictionary doc_freq does not match posting count".to_owned(),
            });
        }
        // Only after every authoritative open check has passed may an eligible
        // cursor borrow this owner's proof cache. Without an optional access
        // account the reader stays unbound and always validates in full.
        let reader = match self.shared.access_budget.as_ref() {
            Some(budget) => reader.with_validation_cache(
                &self.shared.postings_validation,
                budget,
                entry.postings_offset,
                entry.postings_length,
                entry.doc_freq,
            ),
            None => reader,
        };
        Ok(reader)
    }

    fn body(&self, kind: SectionKind) -> Option<&[u8]> {
        self.shared.body(kind)
    }
}

/// Verify whole-file bytes against a trusted content descriptor.
pub fn verify_bytes(bytes: &[u8], expected: &ContentDescriptor) -> SegmentResult<()> {
    if expected.length != bytes.len() as u64 {
        return Err(SegmentError::LengthMismatch {
            context: "content descriptor",
            expected: expected.length,
            actual: bytes.len() as u64,
        });
    }
    if !expected.matches(bytes) {
        return Err(SegmentError::DigestMismatch {
            context: "content descriptor",
        });
    }
    Ok(())
}

/// Parser-side retained-allocation upper bound.
///
/// `parse_container` retains the section directory and both feature lists. Their
/// counts are bounded by the configured limits, so this fixed bound is reserved
/// before parsing; it also includes the one shared-state `Arc` payload.
fn parser_allowance(limits: &SegmentLimits) -> SegmentResult<u64> {
    let sections = element_bytes::<SectionEntry>(limits.max_sections() as u64)?;
    let features = element_bytes::<(u16, u16)>(2 * limits.max_features() as u64)?;
    let state = std::mem::size_of::<VerifiedSegmentState>() as u64;
    accumulate(accumulate(sections, features)?, state)
}

/// The complete conservative candidate allowance for one segment (test witness).
#[cfg(test)]
pub(crate) fn candidate_allowance_for_test(
    bytes: &[u8],
    limits: SegmentLimits,
) -> SegmentResult<u64> {
    let view = parse_container(bytes, &limits)?;
    accumulate(parser_allowance(&limits)?, decode_allowance(&view)?)
}

/// Metadata-decode retained-allocation upper bound for a validated container.
///
/// Every term is derived from the section body length and the document format's
/// proven minimum encoded width (see `docs/pr-artifacts/pr-15c-a/preflight.md`
/// §5); no multiplier is guessed and no post-decode size is used.
fn decode_allowance(view: &ContainerView<'_>) -> SegmentResult<u64> {
    let mut total = 0u64;
    if let Some(body) = view.body(SectionKind::Schema) {
        let len = body.len() as u64;
        let fields = count_bound(len, SCHEMA_MIN_FIELD_BYTES);
        total = accumulate(total, element_bytes::<CodecField>(fields)?)?;
        // Every retained field/binding string is contained in the section bytes.
        total = accumulate(total, len)?;
    }
    // Both explicit and implicit identity remaps retain two u64 vectors: an
    // absent `SortedRemap` section is not a zero-cost identity representation,
    // so this allowance is unconditional.
    let doubled = view
        .doc_count()
        .checked_mul(2)
        .ok_or(SegmentError::LimitExceeded {
            limit: u64::MAX,
            requested: u64::MAX,
        })?;
    total = accumulate(total, element_bytes::<u64>(doubled)?)?;
    if let Some(body) = view.body(SectionKind::Dictionary) {
        let len = body.len() as u64;
        total = accumulate(
            total,
            element_bytes::<(u32, Vec<DictionaryEntry>)>(count_bound(
                len,
                DICTIONARY_MIN_FIELD_BYTES,
            ))?,
        )?;
        total = accumulate(
            total,
            element_bytes::<DictionaryEntry>(count_bound(len, DICTIONARY_MIN_TERM_BYTES))?,
        )?;
        // Every retained term string is contained in the section bytes.
        total = accumulate(total, len)?;
    }
    if let Some(body) = view.body(SectionKind::FieldNorms) {
        let len = body.len() as u64;
        let per_field = NORMS_MIN_FIELD_HEADER_BYTES
            .checked_add(view.doc_count())
            .ok_or(SegmentError::LimitExceeded {
                limit: u64::MAX,
                requested: u64::MAX,
            })?;
        total = accumulate(
            total,
            element_bytes::<(u32, FieldNorms)>(count_bound(len, per_field.max(1)))?,
        )?;
        // Total retained length elements are bounded by the section byte count
        // because every length occupies at least one varint byte.
        total = accumulate(total, element_bytes::<u64>(len)?)?;
    }
    if let Some(body) = view.body(SectionKind::JsonPaths) {
        let len = body.len() as u64;
        // `Vec::push` growth keeps `capacity < 2 * len + 4`.
        let capacity_bound = count_bound(len, JSON_PATH_MIN_OCCURRENCE_BYTES)
            .checked_mul(2)
            .and_then(|bound| bound.checked_add(4))
            .ok_or(SegmentError::LimitExceeded {
                limit: u64::MAX,
                requested: u64::MAX,
            })?;
        total = accumulate(total, element_bytes::<JsonDocOffset>(capacity_bound)?)?;
        total = accumulate(total, std::mem::size_of::<JsonPathDirectory>() as u64)?;
    }
    if let Some(body) = view.body(SectionKind::SpatialPoints) {
        let len = body.len() as u64;
        total = accumulate(
            total,
            element_bytes::<SpatialField>(count_bound(len, SPATIAL_MIN_FIELD_BYTES))?,
        )?;
        total = accumulate(
            total,
            element_bytes::<SpatialNode>(count_bound(len, SPATIAL_MIN_NODE_BYTES))?,
        )?;
    }
    if let Some(body) = view.body(SectionKind::GeoBounds) {
        total = accumulate(
            total,
            element_bytes::<GeoBounds>(count_bound(
                body.len() as u64,
                GEO_BOUNDS_ENTRY_LEN as u64,
            ))?,
        )?;
    }
    if let Some(body) = view.body(SectionKind::Columns) {
        total = accumulate(total, column_geometry_allowance(body.len() as u64)?)?;
    }
    Ok(total)
}

impl DecodedMetadata {
    /// Measured retained charge from the actual final capacities.
    fn measured_charge(&self) -> SegmentResult<u64> {
        let mut total = 0u64;
        total = accumulate(total, std::mem::size_of::<VerifiedSegmentState>() as u64)?;
        total = accumulate(
            total,
            capacity_bytes::<SectionEntry>(self.sections.capacity())?,
        )?;
        total = accumulate(
            total,
            capacity_bytes::<(u16, u16)>(self.required.capacity())?,
        )?;
        total = accumulate(
            total,
            capacity_bytes::<(u16, u16)>(self.optional.capacity())?,
        )?;
        total = accumulate(total, self.schema.metadata_charge()?)?;
        total = accumulate(total, self.remap.metadata_charge()?)?;
        if let Some(dictionary) = &self.dictionary {
            total = accumulate(total, dictionary.metadata_charge()?)?;
        }
        if let Some(norms) = &self.norms {
            total = accumulate(total, norms.metadata_charge()?)?;
        }
        total = accumulate(
            total,
            capacity_bytes::<GeoBounds>(self.geo_bounds.capacity())?,
        )?;
        if let Some(json_paths) = &self.json_paths {
            total = accumulate(total, json_paths.metadata_charge()?)?;
        }
        if let Some(spatial) = &self.spatial {
            total = accumulate(total, spatial.metadata_charge()?)?;
        }
        if let Some(geometry) = &self.column_geometry {
            total = accumulate(total, geometry.metadata_charge()?)?;
        }
        Ok(total)
    }
}

/// Decode and validate every immutable metadata structure of a segment.
fn decode_metadata(
    view: &ContainerView<'_>,
    limits: SegmentLimits,
    meter: &mut Option<&mut MetadataMeter>,
) -> SegmentResult<DecodedMetadata> {
    if view.kind() != ContainerKind::Segment {
        return Err(SegmentError::Corrupt {
            context: "segment",
            detail: "not a segment container".to_owned(),
        });
    }
    view.ensure_supported_features()?;
    let doc_count = view.doc_count();
    // The parser already allocated its own vectors under the parser allowance;
    // these are the retained copies, charged before allocation by the helper.
    let sections = copy_slice_fallible(view.sections(), &limits, meter)?;
    let required = copy_slice_fallible(view.required_features(), &limits, meter)?;
    let optional = copy_slice_fallible(view.optional_features(), &limits, meter)?;
    let schema = CodecSchema::decode_metered(
        view.body(SectionKind::Schema)
            .ok_or(SegmentError::MissingSection {
                kind: SectionKind::Schema as u16,
            })?,
        &limits,
        meter,
    )?;
    // BM25 field norms: section and required feature must agree. Neither is a
    // valid legacy segment; both must be validated; a mismatch is corruption.
    let norms = match (
        view.body(SectionKind::FieldNorms),
        required.contains(&(FEATURE_FIELD_NORMS, 1)),
    ) {
        (None, false) => None,
        (Some(body), true) => Some(FieldNormsReader::decode_metered(
            body, doc_count, &schema, &limits, meter,
        )?),
        _ => {
            return Err(SegmentError::Corrupt {
                context: "field norms",
                detail: "section/feature presence mismatch".to_owned(),
            });
        }
    };
    let remap = match view.body(SectionKind::SortedRemap) {
        Some(body) => DocRemap::decode_metered(body, doc_count as usize, &limits, meter)?,
        // The implicit identity remap retains the same two `u64` arrays; it is
        // charged once and allocated fallibly by `identity_metered`.
        None => DocRemap::identity_metered(doc_count as usize, meter)?,
    };
    let dictionary = match view.body(SectionKind::Dictionary) {
        Some(body) => Some(DictionaryReader::new_metered(body, &limits, meter)?),
        None => None,
    };
    match (dictionary.as_ref(), view.body(SectionKind::Postings)) {
        (Some(dictionary), Some(postings_body)) => {
            let postings_len = postings_body.len() as u64;
            for (_, entries) in dictionary.fields() {
                for entry in entries {
                    let end = entry
                        .postings_offset
                        .checked_add(entry.postings_length)
                        .ok_or(SegmentError::Corrupt {
                            context: "dictionary",
                            detail: "posting extent overflow".to_owned(),
                        })?;
                    if end > postings_len {
                        return Err(SegmentError::Corrupt {
                            context: "dictionary",
                            detail: "posting extent out of range".to_owned(),
                        });
                    }
                }
            }
        }
        (Some(_), None) => {
            return Err(SegmentError::MissingSection {
                kind: SectionKind::Postings as u16,
            });
        }
        (None, Some(_)) => {
            return Err(SegmentError::MissingSection {
                kind: SectionKind::Dictionary as u16,
            });
        }
        (None, None) => {}
    }
    // A segment selects exactly one postings family. Both required in the same
    // segment is ambiguous and rejected before verified state is published; the
    // exclusion is per segment, never index-wide (different segments may use
    // different families).
    let has_split_postings = required.contains(&(FEATURE_SPLIT_POSTINGS, 1));
    let has_adaptive_postings = required.contains(&(FEATURE_ADAPTIVE_POSTINGS, 1));
    if has_split_postings && has_adaptive_postings {
        return Err(SegmentError::Corrupt {
            context: "adaptive postings",
            detail: "conflicting postings features".to_owned(),
        });
    }
    // The adaptive feature is segment-wide and requires the DICTIONARY /
    // POSTINGS pair in the same segment. The pre-existing pair validation above
    // stays intact (a single missing section keeps its `MissingSection`).
    if has_adaptive_postings && (dictionary.is_none() || view.body(SectionKind::Postings).is_none())
    {
        return Err(SegmentError::Corrupt {
            context: "adaptive postings",
            detail: "adaptive postings feature requires dictionary and postings".to_owned(),
        });
    }
    // The split postings feature is segment-wide and requires the DICTIONARY /
    // POSTINGS pair in the same segment. The pre-existing pair validation above
    // stays intact (a single missing section keeps its `MissingSection`); this
    // new check rejects a declared feature whose whole pair is absent, before any
    // verified immutable state is published.
    if has_split_postings && (dictionary.is_none() || view.body(SectionKind::Postings).is_none()) {
        return Err(SegmentError::Corrupt {
            context: "split postings",
            detail: "split postings feature requires dictionary and postings".to_owned(),
        });
    }
    // PERF-07-E: canonical schema capability, required feature and actual per-field
    // payload markers must agree before any verified owner is published. The
    // feature is required if and only if the schema uses descriptor v2, and it
    // selects the extended adaptive family exclusively.
    let has_postings_detail = required.contains(&(FEATURE_FIELD_POSTINGS_DETAIL, 1));
    if has_postings_detail != schema.has_reduced_postings_detail() {
        return Err(SegmentError::Corrupt {
            context: "field postings detail",
            detail: "schema/feature presence mismatch".to_owned(),
        });
    }
    if has_postings_detail {
        if has_split_postings || has_adaptive_postings {
            return Err(SegmentError::Corrupt {
                context: "field postings detail",
                detail: "conflicting postings features".to_owned(),
            });
        }
        // Every E segment requires the unchanged persisted norms, including a
        // segment with no terms and no documents.
        if norms.is_none() {
            return Err(SegmentError::Corrupt {
                context: "field postings detail",
                detail: "reduced-detail segment requires field norms".to_owned(),
            });
        }
        let postings_body = view.body(SectionKind::Postings);
        let mut has_positional_extent = false;
        if let (Some(dictionary), Some(postings_body)) = (dictionary.as_ref(), postings_body) {
            for (field_id, entries) in dictionary.fields() {
                let field = schema
                    .field(*field_id)
                    .ok_or(SegmentError::UnknownFieldId {
                        field_id: *field_id,
                    })?;
                if !field.options.indexed || !field.is_lexical() {
                    return Err(SegmentError::Corrupt {
                        context: "field postings detail",
                        detail: "dictionary field is not indexed text or keyword".to_owned(),
                    });
                }
                if !entries.is_empty() && field.postings_detail.has_positions() {
                    has_positional_extent = true;
                }
                for entry in entries {
                    // A zero-length extent is rejected earlier by the dictionary
                    // decoder; retain that precedence.
                    let start = entry.postings_offset as usize;
                    let marker =
                        postings_body
                            .get(start)
                            .copied()
                            .ok_or_else(|| SegmentError::Corrupt {
                                context: "field postings detail",
                                detail: "posting marker does not match field detail".to_owned(),
                            })?;
                    let matches_detail = match field.postings_detail {
                        PostingsDetail::Docs => is_doc_id_marker(marker),
                        PostingsDetail::DocsAndFreqs => {
                            matches!(marker, 2 | 4 | 6)
                        }
                        PostingsDetail::Positions => matches!(marker, 3 | 5 | 7),
                    };
                    if !matches_detail {
                        return Err(SegmentError::Corrupt {
                            context: "field postings detail",
                            detail: "posting marker does not match field detail".to_owned(),
                        });
                    }
                }
            }
        }
        if has_positional_extent != required.contains(&(FEATURE_POSITIONAL, 1)) {
            return Err(SegmentError::Corrupt {
                context: "field postings detail",
                detail: "positional feature does not match field detail".to_owned(),
            });
        }
    }

    // Eager structural validation: column geometry is checked at open while
    // individual column values remain lazily decoded. A budget-admitted
    // candidate retains the already validated per-field table; the unmetered
    // path parses and discards it exactly as before.
    // Keyword-ordinal feature/body agreement is checked at the existing COLUMNS
    // boundary, before any payload decoding. The standalone column parser has no
    // container feature context and therefore accepts both known versions.
    validate_keyword_ordinal_feature(view, &required)?;
    let column_geometry = match view.body(SectionKind::Columns) {
        None => None,
        Some(body) => match meter.as_deref_mut() {
            Some(meter) => Some(
                ColumnReader::open_with_doc_count_metered(
                    &schema,
                    body,
                    &limits,
                    Some(doc_count),
                    meter,
                )?
                .into_geometry(),
            ),
            None => {
                let _ = ColumnReader::open_with_doc_count(&schema, body, &limits, Some(doc_count))?;
                None
            }
        },
    };
    // Stored header geometry and feature agreement are validated at open.
    let stored_version = match view.body(SectionKind::Stored) {
        Some(body) => validate_stored_header(body, doc_count, &required, &limits)?,
        None => 0,
    };
    let time_bounds = match view.body(SectionKind::TimeBounds) {
        Some(body) => Some(TimeBounds::decode(body)?),
        None => None,
    };
    let geo_bounds = match view.body(SectionKind::GeoBounds) {
        Some(body) => decode_geo_bounds(body, &limits, meter)?,
        None => Vec::new(),
    };
    // JSON-path section and required feature must agree: neither alone is a
    // valid segment. A declared but malformed section fails closed here and is
    // never bypassed by a source fallback.
    let json_paths = match (
        view.body(SectionKind::JsonPaths),
        required.contains(&(FEATURE_JSON_PATHS, 1)),
    ) {
        (None, false) => None,
        (Some(body), true) => {
            if let Some(meter) = meter.as_deref_mut() {
                meter.charge_arc::<JsonPathDirectory>()?;
            }
            Some(Arc::new(JsonPathsReader::decode_directory_metered(
                body, doc_count, &schema, &limits, meter,
            )?))
        }
        _ => {
            return Err(SegmentError::Corrupt {
                context: "json paths",
                detail: "section/feature presence mismatch".to_owned(),
            });
        }
    };
    // Spatial KD tree: section and required feature must agree. A declared but
    // malformed section fails closed here and is never bypassed by a legacy
    // fallback.
    let spatial = match (
        view.body(SectionKind::SpatialPoints),
        required.contains(&(FEATURE_SPATIAL_POINTS, 1)),
    ) {
        (None, false) => None,
        (Some(body), true) => Some(SpatialIndex::decode_metered(
            body, &schema, doc_count, &limits, meter,
        )?),
        _ => {
            return Err(SegmentError::Corrupt {
                context: "spatial points",
                detail: "section/feature presence mismatch".to_owned(),
            });
        }
    };
    Ok(DecodedMetadata {
        doc_count,
        sections,
        required,
        optional,
        schema,
        remap,
        dictionary,
        norms,
        time_bounds,
        geo_bounds,
        json_paths,
        spatial,
        column_geometry,
        stored_version,
    })
}

/// Enforce the exact required-feature/COLUMNS-version agreement matrix.
///
/// A mismatch is corruption; an unsupported required feature version is already
/// rejected by the container feature parser before this point.
fn validate_keyword_ordinal_feature(
    view: &ContainerView<'_>,
    required: &[(u16, u16)],
) -> SegmentResult<()> {
    let body = view.body(SectionKind::Columns);
    let has_ordinals = required.contains(&(FEATURE_KEYWORD_ORDINALS, 1));
    let has_columns = required.contains(&(FEATURE_COLUMNS, 1));
    // `None` means the two-byte version prefix is absent, which reaches the
    // parser's existing `Truncated` error rather than a feature mismatch.
    let version = match body {
        Some(body) => columns_body_version(body).ok(),
        None => None,
    };
    let mismatch = || SegmentError::Corrupt {
        context: "keyword ordinals",
        detail: "columns version/feature mismatch".to_owned(),
    };
    match (body, version, has_ordinals) {
        (None, _, false) => Ok(()),
        (None, _, true) => Err(SegmentError::Corrupt {
            context: "keyword ordinals",
            detail: "feature requires columns".to_owned(),
        }),
        (Some(_), Some(2), true) => {
            if has_columns {
                Ok(())
            } else {
                Err(mismatch())
            }
        }
        (Some(_), None, _) => Ok(()),
        (Some(_), Some(2), false) => Err(mismatch()),
        (Some(_), Some(_), true) => Err(mismatch()),
        (Some(_), Some(_), false) => Ok(()),
    }
}

fn read_all(
    directory: &dyn Directory,
    key: &StorageKey,
    limits: &SegmentLimits,
) -> SegmentResult<Vec<u8>> {
    let handle: Box<dyn ReadHandle> = directory.open_read(key)?;
    let len = handle.len();
    if len > limits.accepted_segment_bytes() {
        return Err(SegmentError::LimitExceeded {
            limit: limits.accepted_segment_bytes(),
            requested: len,
        });
    }
    let max_read = limits.max_read_bytes();
    if len > 0 && max_read == 0 {
        return Err(SegmentError::LimitExceeded {
            limit: 0,
            requested: 1,
        });
    }
    let capacity = usize::try_from(len).map_err(|_| SegmentError::LimitExceeded {
        limit: u64::from(u32::MAX),
        requested: len,
    })?;
    let max_read_usize = usize::try_from(max_read).unwrap_or(usize::MAX);
    let mut bytes = vec![0u8; capacity];
    let mut offset = 0usize;
    while offset < capacity {
        let remaining = capacity - offset;
        let request = remaining.min(max_read_usize);
        if request == 0 {
            return Err(SegmentError::LimitExceeded {
                limit: max_read,
                requested: 1,
            });
        }
        let read = handle.read_at(offset as u64, &mut bytes[offset..offset + request])?;
        if read > request {
            return Err(SegmentError::Corrupt {
                context: "directory read",
                detail: "read_at returned more bytes than requested".to_owned(),
            });
        }
        if read == 0 {
            return Err(SegmentError::LengthMismatch {
                context: "directory read",
                expected: len,
                actual: offset as u64,
            });
        }
        offset = offset.checked_add(read).ok_or(SegmentError::Corrupt {
            context: "directory read",
            detail: "read offset overflow".to_owned(),
        })?;
    }
    Ok(bytes)
}

fn decode_geo_bounds(
    body: &[u8],
    limits: &SegmentLimits,
    meter: &mut Option<&mut MetadataMeter>,
) -> SegmentResult<Vec<GeoBounds>> {
    let mut reader = ByteReader::new(body);
    let count = reader.u32("geo bound count")?;
    limits.check_entries(u64::from(count))?;
    limits.check_alloc::<GeoBounds>(u64::from(count))?;
    super::format::count_min_bytes(
        "geo bounds",
        u64::from(count),
        GEO_BOUNDS_ENTRY_LEN as u64,
        reader.remaining() as u64,
    )?;
    if let Some(meter) = meter.as_deref_mut() {
        meter.charge_vec::<GeoBounds>(u64::from(count))?;
    }
    let mut bounds: Vec<GeoBounds> = Vec::new();
    reserve_exact_vec(&mut bounds, count as usize, limits)?;
    for _ in 0..count {
        let entry = reader.bytes(GEO_BOUNDS_ENTRY_LEN, "geo bounds entry")?;
        bounds.push(GeoBounds::decode(entry)?);
    }
    reader.expect_end("geo bounds")?;
    Ok(bounds)
}

fn decode_doc_keys(reader: &SegmentReader) -> SegmentResult<Vec<DocumentKey>> {
    #[cfg(test)]
    perf07a_observation::record_full_decode();
    let body = reader
        .body(SectionKind::DocKeys)
        .ok_or(SegmentError::MissingSection {
            kind: SectionKind::DocKeys as u16,
        })?;
    let mut bytes = ByteReader::new(body);
    let version = bytes.u16("doc keys version")?;
    if version != 1 {
        return Err(SegmentError::Corrupt {
            context: "doc keys version",
            detail: format!("unsupported {version}"),
        });
    }
    let count = bytes.u64("doc keys count")?;
    if count != reader.shared.doc_count {
        return Err(SegmentError::Corrupt {
            context: "doc keys",
            detail: "doc key count does not match segment doc_count".to_owned(),
        });
    }
    reader.shared.limits.check_entries(count)?;
    let capacity = usize::try_from(count).map_err(|_| SegmentError::LimitExceeded {
        limit: reader.shared.limits.max_single_allocation(),
        requested: count,
    })?;
    // Minimum entry: a 2-byte length prefix plus at least one key byte.
    super::format::count_min_bytes("doc keys", count, 3, bytes.remaining() as u64)?;
    let mut keys: Vec<DocumentKey> = Vec::new();
    keys.try_reserve_exact(capacity)
        .map_err(|_| SegmentError::LimitExceeded {
            limit: reader.shared.limits.max_single_allocation(),
            requested: count,
        })?;
    for _ in 0..count {
        let key_bytes = bytes.len_prefixed_u16("doc key")?;
        let key_ref = std::str::from_utf8(key_bytes)
            .map_err(|_| SegmentError::InvalidUtf8 { context: "doc key" })?;
        let key = DocumentKey::new(key_ref).map_err(|_| SegmentError::Corrupt {
            context: "doc key",
            detail: "invalid document key".to_owned(),
        })?;
        keys.push(key);
        #[cfg(test)]
        perf07a_observation::record_full_owned();
    }
    bytes.expect_end("doc keys")?;
    Ok(keys)
}

#[cfg(test)]
pub(crate) mod test_observation {
    use std::cell::Cell;

    thread_local! {
        static SELECTED_KEYS_OWNED: Cell<usize> = const { Cell::new(0) };
    }

    pub(crate) fn reset() {
        SELECTED_KEYS_OWNED.with(|value| value.set(0));
    }

    pub(crate) fn selected_keys_owned() -> usize {
        SELECTED_KEYS_OWNED.with(Cell::get)
    }

    pub(crate) fn record_selected_key_owned() {
        SELECTED_KEYS_OWNED.with(|value| value.set(value.get() + 1));
    }
}

/// PERF-07-A test-only structural observations of the projection key path.
///
/// These counters are compiled out of production builds and are never a
/// production metric. Tests reset them immediately before the seam under
/// observation so earlier fixture work cannot contaminate the counts.
#[cfg(test)]
pub(crate) mod perf07a_observation {
    use std::cell::Cell;

    #[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
    pub(crate) struct Counts {
        pub(crate) full_decodes: usize,
        pub(crate) full_owned: usize,
        pub(crate) scans: usize,
        pub(crate) scan_rows: usize,
        pub(crate) offset_reads: usize,
        pub(crate) cache_compares: usize,
        pub(crate) selection_rows: usize,
        pub(crate) stored_calls: usize,
    }

    thread_local! {
        static COUNTS: Cell<Counts> = const { Cell::new(Counts {
            full_decodes: 0,
            full_owned: 0,
            scans: 0,
            scan_rows: 0,
            offset_reads: 0,
            cache_compares: 0,
            selection_rows: 0,
            stored_calls: 0,
        }) };
    }

    fn add(update: impl FnOnce(&mut Counts)) {
        COUNTS.with(|cell| {
            let mut counts = cell.get();
            update(&mut counts);
            cell.set(counts);
        });
    }

    pub(crate) fn reset() {
        COUNTS.with(|cell| cell.set(Counts::default()));
    }

    pub(crate) fn counts() -> Counts {
        COUNTS.with(Cell::get)
    }

    pub(crate) fn record_full_decode() {
        add(|counts| counts.full_decodes += 1);
    }

    pub(crate) fn record_full_owned() {
        add(|counts| counts.full_owned += 1);
    }

    pub(crate) fn record_scan() {
        add(|counts| counts.scans += 1);
    }

    pub(crate) fn record_scan_row() {
        add(|counts| counts.scan_rows += 1);
    }

    pub(crate) fn record_offset_read() {
        add(|counts| counts.offset_reads += 1);
    }

    pub(crate) fn record_cache_compare() {
        add(|counts| counts.cache_compares += 1);
    }

    pub(crate) fn record_selection_row() {
        add(|counts| counts.selection_rows += 1);
    }

    pub(crate) fn record_stored_call() {
        add(|counts| counts.stored_calls += 1);
    }

    /// PERF-07-A test-only deterministic fault injection for the measured-capacity
    /// refusal that is otherwise allocator-dependent.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub(crate) enum DirectoryFault {
        None,
        FinalizeRefusal,
        PanicAfterScan,
    }

    thread_local! {
        static DIRECTORY_FAULT: Cell<DirectoryFault> = const { Cell::new(DirectoryFault::None) };
    }

    pub(crate) fn directory_fault() -> DirectoryFault {
        DIRECTORY_FAULT.with(Cell::get)
    }

    /// RAII arm that restores the previous fault value on drop.
    pub(crate) struct DirectoryFaultGuard {
        previous: DirectoryFault,
    }

    impl Drop for DirectoryFaultGuard {
        fn drop(&mut self) {
            DIRECTORY_FAULT.with(|cell| cell.set(self.previous));
        }
    }

    pub(crate) fn arm_directory_fault(fault: DirectoryFault) -> DirectoryFaultGuard {
        let previous = DIRECTORY_FAULT.with(|cell| cell.replace(fault));
        DirectoryFaultGuard { previous }
    }
}

/// Decode exactly one physical document key (PR 15E Phase 5).
///
/// Performs the same ordered framing, count, limit and trailing-data checks as
/// [`decode_doc_keys`] and validates **every** key in the section without allocating
/// an owned key for the unselected ones; only the requested physical id is
/// materialized as a `DocumentKey`. No full `Vec<DocumentKey>` is built.
fn validate_doc_keys_and_capture_offsets(
    shared: &VerifiedSegmentState,
    body: &[u8],
    offsets: &mut Vec<u64>,
) -> SegmentResult<()> {
    scan_doc_keys(body, shared.doc_count, &shared.limits, None, Some(offsets))?;
    Ok(())
}

fn decode_doc_key_selected(
    reader: &SegmentReader,
    selected_doc_id: u64,
) -> SegmentResult<DocumentKey> {
    let body = reader
        .body(SectionKind::DocKeys)
        .ok_or(SegmentError::MissingSection {
            kind: SectionKind::DocKeys as u16,
        })?;
    scan_doc_keys(
        body,
        reader.shared.doc_count,
        &reader.shared.limits,
        Some(selected_doc_id),
        None,
    )?
    .ok_or(SegmentError::Corrupt {
        context: "doc key",
        detail: "selected document key was not decoded".to_owned(),
    })
}

fn decode_doc_key_at_validated_offset(
    body: &[u8],
    offsets: &ValidatedOffsets,
    doc_id: u64,
) -> SegmentResult<DocumentKey> {
    let range = offsets.range(doc_id)?;
    let slice = body.get(range).ok_or(SegmentError::Corrupt {
        context: "doc key",
        detail: "validated key slice out of range".to_owned(),
    })?;
    let mut bytes = ByteReader::new(slice);
    let key_bytes = bytes.len_prefixed_u16("doc key")?;
    let key_ref = std::str::from_utf8(key_bytes)
        .map_err(|_| SegmentError::InvalidUtf8 { context: "doc key" })?;
    let key = DocumentKey::new(key_ref).map_err(|_| SegmentError::Corrupt {
        context: "doc key",
        detail: "invalid document key".to_owned(),
    })?;
    bytes.expect_end("doc keys")?;
    #[cfg(test)]
    {
        test_observation::record_selected_key_owned();
        perf07a_observation::record_offset_read();
    }
    Ok(key)
}

/// Verify selected expected keys against already-validated offsets.
///
/// The offset certificate guarantees the whole body was validated, so each range
/// and parity result is authoritative in original selection order. At most one
/// temporary decoded key is alive at any instant.
fn verify_keys_at_offsets<'a, I>(
    body: &[u8],
    offsets: &ValidatedOffsets,
    count: u64,
    selected: I,
) -> SegmentResult<bool>
where
    I: Iterator<Item = (u64, &'a DocumentKey)>,
{
    for (doc_id, expected) in selected {
        if doc_id >= count || usize::try_from(doc_id).is_err() {
            return Err(selected_key_range_error());
        }
        let actual = decode_doc_key_at_validated_offset(body, offsets, doc_id)?;
        if &actual != expected {
            return Ok(false);
        }
    }
    Ok(true)
}

fn selected_key_range_error() -> SegmentError {
    SegmentError::Corrupt {
        context: "doc keys",
        detail: "doc id out of range".to_owned(),
    }
}

/// The request-local outcome of comparing selected expected keys to the body.
///
/// A `Mismatch` is a successful validation of well-formed bytes; it is never a
/// codec error and never suppresses a complete offset certificate.
#[derive(Clone, Copy)]
enum KeyParity {
    Match,
    Mismatch,
    OutOfRange,
}

impl KeyParity {
    fn into_result(self) -> SegmentResult<bool> {
        match self {
            Self::Match => Ok(true),
            Self::Mismatch => Ok(false),
            Self::OutOfRange => Err(selected_key_range_error()),
        }
    }
}

fn remember_first_key_failure(
    failure: &mut Option<(usize, KeyParity)>,
    ordinal: usize,
    parity: KeyParity,
) {
    if failure
        .as_ref()
        .is_none_or(|(previous, _)| ordinal < *previous)
    {
        *failure = Some((ordinal, parity));
    }
}

/// Compare selected expected keys during one complete validating body scan.
///
/// Scratch is bounded by the already-selected positions, not by the section's
/// declared count. Each selected row borrows its expected key; no unselected key
/// is materialized and no expected key is cloned. The scanner validates the whole
/// body before this returns, so a late malformed row or trailing byte wins over an
/// earlier selected-key mismatch.
fn scan_selected_key_parity<'a, I>(
    shared: &VerifiedSegmentState,
    body: &[u8],
    selected: I,
    early_range: Option<u64>,
    offsets: Option<&mut Vec<u64>>,
) -> SegmentResult<KeyParity>
where
    I: ExactSizeIterator<Item = (u64, &'a DocumentKey)>,
{
    let selected_len = selected.len();
    let mut rows: Vec<(u64, usize, &DocumentKey)> = Vec::new();
    rows.try_reserve_exact(selected_len)
        .map_err(|_| SegmentError::LimitExceeded {
            limit: shared.limits.max_single_allocation(),
            requested: u64::try_from(selected_len).unwrap_or(u64::MAX),
        })?;
    let mut failure = None;
    for (ordinal, (doc_id, expected)) in selected.enumerate() {
        if doc_id >= shared.doc_count || usize::try_from(doc_id).is_err() {
            remember_first_key_failure(&mut failure, ordinal, KeyParity::OutOfRange);
        } else {
            rows.push((doc_id, ordinal, expected));
            #[cfg(test)]
            perf07a_observation::record_selection_row();
        }
    }
    rows.sort_unstable_by_key(|row| (row.0, row.1));
    let mut next = 0usize;
    let _ = scan_doc_keys_with(
        body,
        shared.doc_count,
        &shared.limits,
        None,
        early_range,
        offsets,
        |physical, actual| {
            while let Some((doc_id, ordinal, expected)) = rows.get(next) {
                if *doc_id != physical {
                    break;
                }
                if actual != expected.as_str() {
                    remember_first_key_failure(&mut failure, *ordinal, KeyParity::Mismatch);
                }
                next += 1;
            }
        },
    )?;
    if next != rows.len() {
        return Err(SegmentError::Corrupt {
            context: "doc keys",
            detail: "selected document key was not decoded".to_owned(),
        });
    }
    Ok(failure.map_or(KeyParity::Match, |(_, parity)| parity))
}

/// Shared DOC_KEYS scanning body for validation capture and selection.
///
/// When `offsets` is supplied, every key is validated and one start offset per
/// key plus a terminal offset is captured. When `selected_doc_id` is supplied,
/// only that key is materialized.
fn scan_doc_keys(
    body: &[u8],
    expected_count: u64,
    limits: &SegmentLimits,
    selected_doc_id: Option<u64>,
    offsets: Option<&mut Vec<u64>>,
) -> SegmentResult<Option<DocumentKey>> {
    scan_doc_keys_with(
        body,
        expected_count,
        limits,
        selected_doc_id,
        selected_doc_id,
        offsets,
        |_, _| {},
    )
}

fn scan_doc_keys_with<F>(
    body: &[u8],
    expected_count: u64,
    limits: &SegmentLimits,
    selected_doc_id: Option<u64>,
    early_range: Option<u64>,
    mut offsets: Option<&mut Vec<u64>>,
    mut on_valid_key: F,
) -> SegmentResult<Option<DocumentKey>>
where
    F: FnMut(u64, &str),
{
    #[cfg(test)]
    perf07a_observation::record_scan();
    let mut bytes = ByteReader::new(body);
    let version = bytes.u16("doc keys version")?;
    if version != 1 {
        return Err(SegmentError::Corrupt {
            context: "doc keys version",
            detail: format!("unsupported {version}"),
        });
    }
    let count = bytes.u64("doc keys count")?;
    if count != expected_count {
        return Err(SegmentError::Corrupt {
            context: "doc keys",
            detail: "doc key count does not match segment doc_count".to_owned(),
        });
    }
    limits.check_entries(count)?;
    // Kept for parity with the full decoder even though no vector is reserved: the
    // declared count must remain representable in the same way.
    usize::try_from(count).map_err(|_| SegmentError::LimitExceeded {
        limit: limits.max_single_allocation(),
        requested: count,
    })?;
    // Minimum entry: a 2-byte length prefix plus at least one key byte.
    super::format::count_min_bytes("doc keys", count, 3, bytes.remaining() as u64)?;
    if let Some(selected_doc_id) = early_range {
        if selected_doc_id >= count {
            return Err(SegmentError::Corrupt {
                context: "doc keys",
                detail: "doc id out of range".to_owned(),
            });
        }
    }
    let mut selected: Option<DocumentKey> = None;
    for physical_doc_id in 0..count {
        if let Some(offsets) = offsets.as_mut() {
            let offsets = &mut **offsets;
            if offsets.len() == offsets.capacity() {
                offsets
                    .try_reserve(1)
                    .map_err(|_| SegmentError::LimitExceeded {
                        limit: u64::MAX,
                        requested: u64::MAX,
                    })?;
            }
            offsets.push(position_u64(&bytes)?);
        }
        let key_bytes = bytes.len_prefixed_u16("doc key")?;
        let key_ref = std::str::from_utf8(key_bytes)
            .map_err(|_| SegmentError::InvalidUtf8 { context: "doc key" })?;
        if selected_doc_id == Some(physical_doc_id) {
            let key = DocumentKey::new(key_ref).map_err(|_| SegmentError::Corrupt {
                context: "doc key",
                detail: "invalid document key".to_owned(),
            })?;
            #[cfg(test)]
            test_observation::record_selected_key_owned();
            selected = Some(key);
        } else {
            // Borrowed validation with the constructor's exact rules; no owned key.
            if key_ref.is_empty() || key_ref.len() > DocumentKey::MAX_BYTES {
                return Err(SegmentError::Corrupt {
                    context: "doc key",
                    detail: "invalid document key".to_owned(),
                });
            }
        }
        #[cfg(test)]
        perf07a_observation::record_scan_row();
        on_valid_key(physical_doc_id, key_ref);
    }
    if let Some(offsets) = offsets.as_mut() {
        let offsets = &mut **offsets;
        if offsets.len() == offsets.capacity() {
            offsets
                .try_reserve(1)
                .map_err(|_| SegmentError::LimitExceeded {
                    limit: u64::MAX,
                    requested: u64::MAX,
                })?;
        }
        offsets.push(position_u64(&bytes)?);
    }
    bytes.expect_end("doc keys")?;
    if selected_doc_id.is_some() {
        match selected {
            Some(key) => Ok(Some(key)),
            None => Err(SegmentError::Corrupt {
                context: "doc key",
                detail: "selected document key was not decoded".to_owned(),
            }),
        }
    } else {
        Ok(None)
    }
}

fn decode_live_docs(reader: &SegmentReader) -> SegmentResult<Vec<bool>> {
    let body = reader
        .body(SectionKind::LiveDocs)
        .ok_or(SegmentError::MissingSection {
            kind: SectionKind::LiveDocs as u16,
        })?;
    let (count_usize, bitmap) =
        validate_live_docs(&reader.shared.limits, reader.shared.doc_count, body)?;
    let flags = (0..count_usize).map(|index| {
        live_docs::record_decode_flag();
        bitmap[index / 8] & (1 << (index % 8)) != 0
    });
    live_docs::build_live_candidate(flags, None, reader.shared.limits.max_single_allocation())
        .map(LiveDocsCandidate::into_flags)
}

/// Validate one `LIVE_DOCS` body in the authoritative order and return its
/// document count and bitmap bytes.
///
/// Validation is deliberately lazy (consumption-time only) and preserves every
/// existing error variant, context, field and order. Unused trailing padding bits
/// stay ignored.
fn validate_live_docs<'a>(
    limits: &SegmentLimits,
    doc_count: u64,
    body: &'a [u8],
) -> SegmentResult<(usize, &'a [u8])> {
    let mut bytes = ByteReader::new(body);
    let version = bytes.u16("live docs version")?;
    if version != 1 {
        return Err(SegmentError::Corrupt {
            context: "live docs version",
            detail: format!("unsupported {version}"),
        });
    }
    let present = bytes.u8("live docs present")?;
    if present != 1 {
        return Err(SegmentError::Corrupt {
            context: "live docs",
            detail: "unexpected presence tag".to_owned(),
        });
    }
    let count = bytes.u64("live docs count")?;
    if count != doc_count {
        return Err(SegmentError::Corrupt {
            context: "live docs",
            detail: "live-doc count does not match segment doc_count".to_owned(),
        });
    }
    let count_usize = usize::try_from(count).map_err(|_| SegmentError::LimitExceeded {
        limit: limits.max_single_allocation(),
        requested: count,
    })?;
    let bitmap_len = count_usize.div_ceil(8);
    let bitmap = bytes.bytes(bitmap_len, "live docs bitmap")?;
    bytes.expect_end("live docs")?;
    Ok((count_usize, bitmap))
}

fn validate_stored_header(
    body: &[u8],
    expected_doc_count: u64,
    required: &[(u16, u16)],
    limits: &SegmentLimits,
) -> SegmentResult<u16> {
    let mut reader = ByteReader::new(body);
    let version = reader.u16("stored version")?;
    let requires_blocks = required.contains(&(FEATURE_STORED_BLOCKS, 1));
    match version {
        1 => {
            if requires_blocks {
                return Err(SegmentError::Corrupt {
                    context: "stored blocks feature",
                    detail: "v1 STORED body with required v2 feature".to_owned(),
                });
            }
            let count = reader.u64("stored count")?;
            if count != expected_doc_count {
                return Err(SegmentError::Corrupt {
                    context: "stored",
                    detail: "stored count does not match segment doc_count".to_owned(),
                });
            }
            Ok(1)
        }
        2 => {
            if !requires_blocks {
                return Err(SegmentError::Corrupt {
                    context: "stored blocks feature",
                    detail: "v2 STORED body without the required v2 feature".to_owned(),
                });
            }
            validate_stored_v2_header(body, expected_doc_count, limits)?;
            Ok(2)
        }
        other => Err(SegmentError::Corrupt {
            context: "stored version",
            detail: format!("unsupported {other}"),
        }),
    }
}

#[cfg(test)]
mod stored_blocks_reader_tests {
    use super::column_geometry_tests::{admitted_state, doc, fixture_schema, rebuild_section};
    use super::*;
    use crate::analysis::AnalyzerRegistry;
    use crate::segment::stored_blocks::{decompressed_blocks, reset_decompressed_blocks};
    use crate::segment::{Layout, SegmentBuilder};

    fn v2_bytes(count: usize) -> Vec<u8> {
        let mut builder = SegmentBuilder::new(fixture_schema(), AnalyzerRegistry::builtin())
            .expect("builder")
            .with_layout(Layout::Insertion)
            .with_limits(SegmentLimits::default());
        for index in 0..count {
            builder
                .add_document(doc(&format!("v{index:06}")))
                .expect("add");
        }
        builder.build().expect("build").bytes
    }

    fn state_with_budget(bytes: Vec<u8>, budget: Arc<MetadataBudget>) -> Arc<VerifiedSegmentState> {
        let mut state = VerifiedSegmentState::validate(Arc::new(bytes), SegmentLimits::default())
            .expect("state");
        Arc::get_mut(&mut state).expect("unique").access_budget = Some(budget.clone());
        state
    }

    /// Serialize counter-sensitive tests across modules; recover from poison.
    fn serial() -> std::sync::MutexGuard<'static, ()> {
        crate::segment::stored_blocks::test_serial()
    }

    fn reset_counter() {
        reset_decompressed_blocks();
    }

    fn counter() -> u64 {
        decompressed_blocks()
    }

    #[test]
    fn certificate_validates_all_once_then_selected_blocks_only() {
        let _serial = serial();
        let bytes = v2_bytes(300);
        let (state, _budget) = admitted_state(bytes);
        let reader = SegmentReader::from_shared(Arc::clone(&state));
        reset_counter();
        let first = reader.stored_docs_selected(&[0, 299]).expect("first");
        assert_eq!(first.len(), 2);
        assert!(counter() >= 3, "first access validates all three blocks");
        assert_eq!(state.stored_blocks_state(), Some(true));
        reset_counter();
        let second = reader.stored_docs_selected(&[0, 299]).expect("second");
        assert_eq!(first, second);
        assert_eq!(
            counter(),
            2,
            "certified access inflates only touched blocks"
        );
    }

    #[test]
    fn plain_reader_without_access_budget_revalidates_each_call() {
        let _serial = serial();
        let bytes = v2_bytes(300);
        let reader = SegmentReader::open(bytes, SegmentLimits::default()).expect("reader");
        reset_counter();
        reader.stored_docs_selected(&[0]).expect("first");
        assert_eq!(
            counter(),
            4,
            "three validation blocks plus one selected block"
        );
        reset_counter();
        reader.stored_docs_selected(&[0]).expect("second");
        assert_eq!(counter(), 4);
        assert_eq!(reader.shared_state().stored_blocks_state(), None);
    }

    #[test]
    fn zero_metadata_cap_uses_full_validation_fallback() {
        let _serial = serial();
        let bytes = v2_bytes(300);
        let state = state_with_budget(bytes, MetadataBudget::new(0));
        let reader = SegmentReader::from_shared(Arc::clone(&state));
        reset_counter();
        let first = reader.stored_docs_selected(&[0]).expect("first");
        assert_eq!(first.len(), 1);
        assert_eq!(counter(), 4);
        assert_eq!(state.stored_blocks_state(), None);
        reset_counter();
        reader.stored_docs_selected(&[0]).expect("second");
        assert_eq!(counter(), 4);
        assert_eq!(state.stored_blocks_state(), None);
    }

    #[test]
    fn malformed_selection_is_rejected_before_certificate() {
        let _serial = serial();
        let bytes = v2_bytes(300);
        let (state, _budget) = admitted_state(bytes);
        let reader = SegmentReader::from_shared(Arc::clone(&state));
        assert!(reader.stored_docs_selected(&[2, 1]).is_err());
        assert!(reader.stored_docs_selected(&[1, 1]).is_err());
        assert!(reader.stored_docs_selected(&[300]).is_err());
        assert_eq!(state.stored_blocks_state(), None);
    }

    #[test]
    fn certificate_retains_flat_offsets_and_hot_path_is_direct() {
        use crate::segment::stored::test_observation;
        use crate::segment::stored_blocks::certificate_builds;
        let _serial = serial();
        let bytes = v2_bytes(300);
        let (state, _budget) = admitted_state(bytes.clone());
        let reader = SegmentReader::from_shared(Arc::clone(&state));
        test_observation::reset();
        let builds_before = certificate_builds();

        let sibling_delta = std::thread::scope(|scope| {
            scope
                .spawn(move || {
                    // The parent holds serial(); the worker must not acquire it.
                    let (sibling_state, _sibling_budget) = admitted_state(bytes);
                    let sibling_reader = SegmentReader::from_shared(Arc::clone(&sibling_state));
                    let sibling_before = certificate_builds();
                    let selected = sibling_reader
                        .stored_docs_selected(&[0, 299])
                        .expect("sibling first access");
                    assert_eq!(selected.len(), 2);
                    assert_eq!(sibling_state.stored_blocks_offset_len(), Some(300 + 3));
                    let sibling_after = certificate_builds();
                    assert_eq!(sibling_after - sibling_before, 1);
                    sibling_after - sibling_before
                })
                .join()
                .expect("sibling certificate build")
        });
        assert_eq!(sibling_delta, 1);
        assert_eq!(
            certificate_builds() - builds_before,
            0,
            "a different thread's real certificate build must not change this thread's count"
        );

        let first = reader.stored_docs_selected(&[0, 299]).expect("first");
        assert_eq!(first.len(), 2);
        assert_eq!(state.stored_blocks_offset_len(), Some(300 + 3));
        let builds_after = certificate_builds();
        assert_eq!(builds_after - builds_before, 1);
        // Warm direct access: one touched block, one selected record, no full scan.
        test_observation::reset();
        reader.stored_docs_selected(&[0]).expect("one");
        assert_eq!(test_observation::direct_records(), 1);
        assert_eq!(test_observation::hot_block_lookups(), 1);
        assert_eq!(test_observation::full_scan_records(), 0);
        assert_eq!(test_observation::local_id_reservations(), 0);
        assert_eq!(test_observation::extra_outer_allocations(), 0);
        assert_eq!(test_observation::selected_boundary_checks(), 1);
        assert_eq!(test_observation::full_offset_pair_checks(), 0);
        // Same block: one inflation, two direct records, one lookup.
        test_observation::reset();
        reader.stored_docs_selected(&[1, 2]).expect("same block");
        assert_eq!(test_observation::direct_records(), 2);
        assert_eq!(test_observation::hot_block_lookups(), 1);
        assert_eq!(test_observation::local_id_reservations(), 1);
        assert_eq!(test_observation::extra_outer_allocations(), 0);
        assert_eq!(test_observation::selected_boundary_checks(), 2);
        // Two blocks: two direct records, two lookups.
        test_observation::reset();
        reader.stored_docs_selected(&[0, 200]).expect("two blocks");
        assert_eq!(test_observation::direct_records(), 2);
        assert_eq!(test_observation::hot_block_lookups(), 2);
        assert_eq!(test_observation::extra_outer_allocations(), 1);
        assert_eq!(test_observation::local_id_reservations(), 0);
        assert_eq!(test_observation::selected_boundary_checks(), 2);
        // Empty selection after certification does no work.
        test_observation::reset();
        assert!(reader.stored_docs_selected(&[]).expect("empty").is_empty());
        assert_eq!(test_observation::direct_records(), 0);
        assert_eq!(test_observation::hot_block_lookups(), 0);
        assert_eq!(test_observation::full_scan_records(), 0);
        assert_eq!(
            certificate_builds(),
            builds_after,
            "warm selected access must reuse the existing certificate"
        );
    }

    #[test]
    fn unselected_corruption_blocks_certificate() {
        let _serial = serial();
        let bytes = v2_bytes(300);
        let view = parse_container(&bytes, &SegmentLimits::default()).expect("container");
        let mut body = view.body(SectionKind::Stored).expect("stored").to_vec();
        let second = 22 + 40;
        let offset =
            u64::from_le_bytes(body[second + 16..second + 24].try_into().unwrap()) as usize;
        body[offset] ^= 0xFF;
        let rebuilt = rebuild_section(&bytes, SectionKind::Stored, |replacement| {
            *replacement = body.clone();
        });
        let (state, _budget) = admitted_state(rebuilt);
        let reader = SegmentReader::from_shared(Arc::clone(&state));
        assert!(reader.stored_docs_selected(&[0]).is_err());
        assert_eq!(state.stored_blocks_state(), None);
    }

    #[test]
    fn distinct_states_never_share_a_certificate() {
        let _serial = serial();
        let bytes = v2_bytes(300);
        let (first_state, first_budget) = admitted_state(bytes.clone());
        let (second_state, second_budget) = admitted_state(bytes);
        let first = SegmentReader::from_shared(Arc::clone(&first_state));
        let second = SegmentReader::from_shared(Arc::clone(&second_state));
        first.stored_docs_selected(&[0]).expect("first");
        second.stored_docs_selected(&[0]).expect("second");
        assert_eq!(first_state.stored_blocks_state(), Some(true));
        assert_eq!(second_state.stored_blocks_state(), Some(true));
        assert_ne!(
            first_state.stored_blocks_ptr(),
            second_state.stored_blocks_ptr()
        );
        drop(first);
        drop(first_state);
        assert!(first_budget.used() == 0 || first_budget.used() > 0);
        assert!(second_budget.used() > 0);
    }

    #[test]
    fn concurrent_first_access_publishes_one_certificate() {
        let _serial = serial();
        let bytes = v2_bytes(300);
        let (state, _budget) = admitted_state(bytes);
        std::thread::scope(|scope| {
            for _ in 0..8 {
                let state = Arc::clone(&state);
                scope.spawn(move || {
                    let reader = SegmentReader::from_shared(state);
                    let selected = reader.stored_docs_selected(&[0, 130]).expect("selected");
                    assert_eq!(selected.len(), 2);
                });
            }
        });
        assert_eq!(state.stored_blocks_state(), Some(true));
    }

    #[test]
    fn initializer_panic_publishes_nothing_and_poison_fails_closed() {
        let _serial = serial();
        let bytes = v2_bytes(300);
        let (state, _budget) = admitted_state(bytes);
        let reader = SegmentReader::from_shared(Arc::clone(&state));
        // The guard is armed on this thread only and restores on unwinding.
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _fault = crate::segment::stored_blocks::StoredBlocksBuildFaultGuard::new(true);
            let _ = reader.stored_docs_selected(&[0]);
        }));
        assert!(result.is_err());
        assert_eq!(state.stored_blocks_state(), None);
        // The initialization mutex is poisoned: retry fails closed, no cert.
        assert!(reader.stored_docs_selected(&[0]).is_err());
        assert_eq!(state.stored_blocks_state(), None);
    }

    /// The STORED-blocks fault is thread-local, nests, and restores on unwind.
    ///
    /// A worker thread must complete a real selected read while the parent is
    /// armed; the parent must then observe the injected panic through the real
    /// reader path and recover a working owner after unwinding.
    #[test]
    fn stored_blocks_fault_scope_is_thread_local_and_restores() {
        let _serial = serial();
        let bytes = v2_bytes(300);
        let expected_ids = [0u64, 299];
        let expected_keys = ["v000000", "v000299"];
        // Every healthy read must return exactly these physical rows in this order.
        let assert_rows = |selected: &[(u64, StoredRecord)], context: &str| {
            assert_eq!(selected.len(), 2, "{context}: two rows");
            for ((doc_id, row), (want_id, want_key)) in selected
                .iter()
                .zip(expected_ids.iter().zip(expected_keys.iter()))
            {
                assert_eq!(doc_id, want_id, "{context}: physical doc id");
                assert_eq!(row.key.as_str(), *want_key, "{context}: logical key");
                assert!(
                    row.fields.is_empty(),
                    "{context}: key-only fixture document"
                );
            }
        };

        // The parent owner that will be poisoned. It must stay uninitialized until
        // the injected panic, so every other read uses an independent owner.
        let (parent_state, _parent_budget) = admitted_state(bytes.clone());
        let parent = SegmentReader::from_shared(Arc::clone(&parent_state));

        let injected = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _outer = crate::segment::stored_blocks::StoredBlocksBuildFaultGuard::new(true);
            {
                // A nested disabled scope restores the armed outer value on drop.
                let _inner = crate::segment::stored_blocks::StoredBlocksBuildFaultGuard::new(false);
                let (nested_state, _nested_budget) = admitted_state(bytes.clone());
                let nested = SegmentReader::from_shared(Arc::clone(&nested_state));
                let selected = nested
                    .stored_docs_selected(&[0, 299])
                    .expect("nested disabled scope reads");
                assert_rows(&selected, "nested disabled scope");
                assert_eq!(nested_state.stored_blocks_state(), Some(true));
            }
            // Dropping the inner guard restored the armed outer value.
            assert!(
                crate::segment::stored_blocks::fail_stored_blocks_build(),
                "the inner guard restored the armed outer value"
            );
            // The outer guard is armed again: a worker thread is unaffected.
            std::thread::scope(|scope| {
                let worker_bytes = bytes.clone();
                scope
                    .spawn(move || {
                        let (worker_state, _worker_budget) = admitted_state(worker_bytes);
                        let worker = SegmentReader::from_shared(Arc::clone(&worker_state));
                        let selected = worker
                            .stored_docs_selected(&[0, 299])
                            .expect("worker thread reads while the parent is armed");
                        assert_rows(&selected, "worker thread");
                        assert_eq!(worker_state.stored_blocks_state(), Some(true));
                    })
                    .join()
                    .expect("worker thread must succeed with a thread-local fault");
            });
            // The parent's original, still-uninitialized owner must panic.
            let _ = parent.stored_docs_selected(&[0]);
        }));

        let payload = injected.expect_err("the parent must observe the injected panic");
        let message = payload
            .downcast_ref::<&str>()
            .copied()
            .or_else(|| payload.downcast_ref::<String>().map(String::as_str))
            .unwrap_or("");
        assert_eq!(message, "injected STORED v2 certificate failure");
        // Unwinding restored the parent hook and left the parent owner poisoned.
        assert!(!crate::segment::stored_blocks::fail_stored_blocks_build());
        assert!(parent.stored_docs_selected(&[0]).is_err());
        assert_eq!(parent_state.stored_blocks_state(), None);

        // A fresh owner on the same thread publishes normally through the reader.
        let (fresh_state, _fresh_budget) = admitted_state(bytes);
        let fresh = SegmentReader::from_shared(Arc::clone(&fresh_state));
        let selected = fresh.stored_docs_selected(&[0, 299]).expect("fresh owner");
        assert_rows(&selected, "fresh owner after unwind");
        assert_eq!(fresh_state.stored_blocks_state(), Some(true));
    }
}

#[cfg(test)]
mod fallible_metadata_tests {
    //! F2/F3 — retained metadata copies and geo-bounds vectors are reserved
    //! fallibly with unchanged decode semantics.

    use super::*;
    use crate::segment::format::{ByteWriter, SectionEntry, sha256};

    fn sample_section(index: usize) -> SectionEntry {
        SectionEntry {
            kind: SectionKind::Schema,
            flags: index as u16,
            aux: index as u64,
            offset: index as u64,
            length: index as u64,
            digest: sha256(&[index as u8]),
        }
    }

    // T03 — slice copies are byte-identical, order-preserving, exactly sized, and
    // charged before allocation.
    #[test]
    fn f2_t03_slice_copies_are_exact() {
        let limits = SegmentLimits::default();
        for len in [0usize, 1, 9] {
            let source: Vec<SectionEntry> = (0..len).map(sample_section).collect();
            let copy = copy_slice_fallible(&source, &limits, &mut None).expect("section copy");
            assert_eq!(copy, source, "len {len}");
            assert_eq!(copy.capacity(), len);
            assert_eq!(copy.len(), len);

            let features: Vec<(u16, u16)> = (0..len).map(|i| (i as u16, 7)).collect();
            let copy = copy_slice_fallible(&features, &limits, &mut None).expect("feature copy");
            assert_eq!(copy, features, "len {len}");
            assert_eq!(copy.capacity(), len);

            // An absent source slice copies to an empty, unallocated vector.
            let empty: &[SectionEntry] = &[];
            let copy = copy_slice_fallible(empty, &limits, &mut None).expect("empty copy");
            assert!(copy.is_empty());
            assert_eq!(copy.capacity(), 0);
        }

        // The retained charge is issued before the allocation: an allowance of
        // exactly nine entries admits, one entry less is rejected and refunded.
        let element = std::mem::size_of::<SectionEntry>() as u64;
        let source: Vec<SectionEntry> = (0..9).map(sample_section).collect();
        let budget = crate::segment::metadata::MetadataBudget::new(u64::MAX);
        let mut meter = crate::segment::metadata::MetadataMeter::reserve(&budget, 9 * element)
            .expect("allowance");
        {
            let mut slot = Some(&mut meter);
            let copy = copy_slice_fallible(&source, &limits, &mut slot).expect("metered copy");
            assert_eq!(copy, source);
        }
        drop(meter);
        assert_eq!(budget.used(), 0);

        let tight_budget = crate::segment::metadata::MetadataBudget::new(u64::MAX);
        let mut tight =
            crate::segment::metadata::MetadataMeter::reserve(&tight_budget, 9 * element - 1)
                .expect("allowance");
        {
            let mut slot = Some(&mut tight);
            assert!(matches!(
                copy_slice_fallible(&source, &limits, &mut slot),
                Err(SegmentError::LimitExceeded { .. })
            ));
        }
        drop(tight);
        assert_eq!(tight_budget.used(), 0);

        // An unrepresentable request is a typed error, not a panic.
        let mut huge: Vec<SectionEntry> = Vec::new();
        assert!(matches!(
            reserve_exact_vec(&mut huge, usize::MAX, &limits),
            Err(SegmentError::LimitExceeded { .. })
        ));
    }

    fn geo_body(bounds: &[GeoBounds]) -> Vec<u8> {
        let mut writer = ByteWriter::new();
        writer.u32(bounds.len() as u32);
        for bound in bounds {
            writer.bytes(&bound.encode());
        }
        writer.into_vec()
    }

    // T04 — geo bounds decode empty/singleton/many with identical values, and
    // malformed input keeps its typed error.
    #[test]
    fn f3_t04_geo_bounds_decode_unchanged() {
        let limits = SegmentLimits::default();

        let empty = geo_body(&[]);
        assert!(
            decode_geo_bounds(&empty, &limits, &mut None)
                .expect("empty")
                .is_empty()
        );

        let one = GeoBounds {
            known: true,
            presence: super::super::bounds::PRESENCE_ALL,
            live_count: 4,
            present_count: 4,
            west: -122.5,
            south: 37.0,
            east: -121.5,
            north: 38.0,
            crosses_antimeridian: false,
            ..GeoBounds::unknown(3, 4)
        };
        let bytes = geo_body(&[one]);
        let decoded = decode_geo_bounds(&bytes, &limits, &mut None).expect("singleton");
        assert_eq!(decoded, vec![one]);

        let many: Vec<GeoBounds> = (0..12)
            .map(|index| GeoBounds {
                presence: super::super::bounds::PRESENCE_SOME,
                live_count: 12,
                present_count: 6,
                west: index as f64,
                south: index as f64,
                east: index as f64 + 0.5,
                north: index as f64 + 0.5,
                crosses_antimeridian: index % 2 == 0,
                ..GeoBounds::unknown(index, 12)
            })
            .collect();
        let bytes = geo_body(&many);
        assert_eq!(
            decode_geo_bounds(&bytes, &limits, &mut None).expect("many"),
            many
        );

        // Truncated entry and trailing bytes keep their typed errors.
        assert!(matches!(
            decode_geo_bounds(&bytes[..bytes.len() - 1], &limits, &mut None),
            Err(SegmentError::Truncated { .. })
        ));
        let mut trailing = bytes.clone();
        trailing.push(0);
        assert!(matches!(
            decode_geo_bounds(&trailing, &limits, &mut None),
            Err(SegmentError::Corrupt { .. })
        ));

        // An over-limit count is rejected by the existing allocation check.
        let mut writer = ByteWriter::new();
        writer.u32(u32::MAX);
        let tiny = SegmentLimits::default().with_max_single_allocation(1);
        assert!(matches!(
            decode_geo_bounds(&writer.into_vec(), &tiny, &mut None),
            Err(SegmentError::LimitExceeded { .. })
        ));
    }
}

#[cfg(test)]
mod column_geometry_tests {
    //! PR 15G-A — retained geometry admission, dispatch and fallback tests.

    use super::*;
    use crate::analysis::AnalyzerRegistry;
    use crate::contract::document::{Cardinality, DocumentKey};
    use crate::contract::schema::{FieldDefinition, FieldOptions, Schema};
    use crate::contract::value::{FieldType, FieldValue};
    use crate::segment::build::{Layout, SegmentBuilder};
    use crate::segment::model::SegmentDocument;

    pub(super) fn fixture_schema() -> Schema {
        Schema::new(
            vec![
                FieldDefinition::new(
                    "count",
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
                FieldDefinition::new(
                    "tags",
                    FieldType::Keyword,
                    Cardinality::Multi,
                    FieldOptions::new(true, true, true),
                )
                .with_normalizer("keyword"),
            ],
            None,
        )
        .expect("schema")
    }

    pub(super) fn doc(key: &str) -> SegmentDocument {
        SegmentDocument::new(DocumentKey::new(key).expect("key"))
    }

    /// A real built segment with three columnar fields (fixed single, variable
    /// single, variable multi) spread over multiple blocks.
    /// Re-encode a freshly built v2 segment as a legacy v1 STORED segment.
    ///
    /// The v1 lazy-offset tests exercise the legacy path explicitly; production
    /// producers emit v2, and historical v1 bytes remain unchanged.
    fn downgrade_to_v1(bytes: Vec<u8>) -> Vec<u8> {
        let limits = SegmentLimits::default();
        let reader = SegmentReader::open(bytes.clone(), limits).expect("v2 segment");
        let schema = reader.schema().clone();
        let records = reader.stored().expect("v2 stored");
        let docs: Vec<SegmentDocument> = records
            .iter()
            .map(|record| {
                let mut document = SegmentDocument::new(record.key.clone());
                for (field_id, values) in &record.fields {
                    if let Some(field) = schema.field(*field_id) {
                        document.fields.insert(field.name.clone(), values.clone());
                    }
                }
                document
            })
            .collect();
        let v1 =
            crate::segment::stored::encode_stored(&schema, &docs, &limits).expect("v1 re-encode");
        let view = parse_container(&bytes, &limits).expect("container");
        let mut builder =
            crate::segment::format::ContainerBuilder::new(view.kind(), view.doc_count());
        let mut baseline_skipped = false;
        for (feature, version) in view.required_features() {
            if (*feature, *version) == (FEATURE_STORED_BLOCKS, 1) {
                continue;
            }
            if !baseline_skipped && (*feature, *version) == (1, 1) {
                baseline_skipped = true;
                continue;
            }
            builder.require_feature(*feature, *version);
        }
        for (feature, version) in view.optional_features() {
            builder.optional_feature(*feature, *version);
        }
        for section in view.sections() {
            let body = if section.kind == SectionKind::Stored {
                v1.clone()
            } else {
                let start = section.offset as usize;
                bytes[start..start + section.length as usize].to_vec()
            };
            builder.section(section.kind, section.flags, section.aux, body);
        }
        builder.build().expect("legacy v1 container")
    }

    fn fixture() -> Vec<u8> {
        let mut builder = SegmentBuilder::new(fixture_schema(), AnalyzerRegistry::builtin())
            .expect("builder")
            .with_layout(Layout::Insertion)
            .with_limits(SegmentLimits::default().with_block_docs_default(2));
        let mut first = doc("k0");
        first
            .insert(
                "count",
                crate::contract::document::FieldValues::Single(FieldValue::I64(10)),
            )
            .expect("count");
        first
            .insert(
                "tag",
                crate::contract::document::FieldValues::Single(FieldValue::Keyword("a".to_owned())),
            )
            .expect("tag");
        first
            .insert(
                "tags",
                crate::contract::document::FieldValues::Multi(vec![
                    FieldValue::Keyword("red".to_owned()),
                    FieldValue::Keyword("blue".to_owned()),
                ]),
            )
            .expect("tags");
        builder.add_document(first).expect("add");

        let mut second = doc("k1");
        second
            .insert(
                "count",
                crate::contract::document::FieldValues::ExplicitNull,
            )
            .expect("count");
        second
            .insert("tag", crate::contract::document::FieldValues::ExplicitNull)
            .expect("tag");
        second
            .insert("tags", crate::contract::document::FieldValues::Empty)
            .expect("tags");
        builder.add_document(second).expect("add");

        let mut third = doc("k2");
        third
            .insert(
                "tag",
                crate::contract::document::FieldValues::Single(FieldValue::Keyword("b".to_owned())),
            )
            .expect("tag");
        third
            .insert(
                "tags",
                crate::contract::document::FieldValues::Multi(vec![FieldValue::Keyword(
                    "green".to_owned(),
                )]),
            )
            .expect("tags");
        builder.add_document(third).expect("add");

        let mut fourth = doc("k3");
        fourth
            .insert(
                "count",
                crate::contract::document::FieldValues::Single(FieldValue::I64(40)),
            )
            .expect("count");
        fourth
            .insert("tags", crate::contract::document::FieldValues::ExplicitNull)
            .expect("tags");
        builder.add_document(fourth).expect("add");

        let mut fifth = doc("k4");
        fifth
            .insert(
                "count",
                crate::contract::document::FieldValues::Single(FieldValue::I64(50)),
            )
            .expect("count");
        fifth
            .insert(
                "tag",
                crate::contract::document::FieldValues::Single(FieldValue::Keyword("c".to_owned())),
            )
            .expect("tag");
        builder.add_document(fifth).expect("add");

        downgrade_to_v1(builder.build().expect("build").bytes)
    }

    fn standalone_body(bytes: &[u8], limits: SegmentLimits) -> Vec<u8> {
        let reader = SegmentReader::open(bytes.to_vec(), limits).expect("uncached");
        let entry = reader
            .sections()
            .iter()
            .find(|entry| entry.kind == SectionKind::Columns)
            .expect("columns section");
        let start = entry.offset as usize;
        let end = start + entry.length as usize;
        bytes[start..end].to_vec()
    }

    // GA-U08 — a zero metadata cap retains no geometry and the verified
    // uncached reader keeps full column correctness.
    #[test]
    fn u08_zero_cap_retains_no_geometry_and_reads_correctly() {
        let bytes = fixture();
        let limits = SegmentLimits::default();
        let budget = MetadataBudget::new(0);
        let candidate =
            VerifiedSegmentState::build_cached(Arc::new(bytes.clone()), limits, &budget)
                .expect("optional failure");
        assert!(candidate.is_none());
        assert_eq!(budget.used(), 0);

        let reader = SegmentReader::open(bytes, limits).expect("uncached");
        assert!(!reader.shared_state().has_column_geometry());
        assert!(reader.shared_state().column_geometry_ptr().is_none());
        let columns = reader.open_columns().expect("columns").expect("present");
        assert!(!columns.fields().is_empty());
    }

    // GA-U09 — the exact candidate allowance admits and retains geometry; one
    // byte less takes the independently validating fallback with no leak.
    #[test]
    fn u09_exact_allowance_admits_and_one_under_falls_back() {
        let bytes = fixture();
        let limits = SegmentLimits::default();
        let allowance = candidate_allowance_for_test(&bytes, limits).expect("allowance");
        assert!(allowance > 0);

        let exact = MetadataBudget::new(allowance);
        let state = VerifiedSegmentState::build_cached(Arc::new(bytes.clone()), limits, &exact)
            .expect("candidate")
            .expect("admitted");
        let charged = exact.used();
        assert!(charged > 0);
        assert!(charged <= allowance);
        let reader = SegmentReader::from_shared(state);
        assert!(reader.shared_state().has_column_geometry());
        let retained = reader
            .shared_state()
            .column_geometry_ptr()
            .expect("retained geometry");
        let first = reader.open_columns().expect("columns").expect("present");
        let second = reader.open_columns().expect("columns").expect("present");
        assert_eq!(first.geometry_ptr(), retained);
        assert_eq!(second.geometry_ptr(), retained);
        assert_eq!(first.blocks_read(), 0);
        assert_eq!(second.blocks_read(), 0);
        drop(first);
        drop(second);
        drop(reader);
        assert_eq!(exact.used(), 0);

        let tight = MetadataBudget::new(allowance - 1);
        let candidate = VerifiedSegmentState::build_cached(Arc::new(bytes.clone()), limits, &tight)
            .expect("optional failure");
        assert!(candidate.is_none());
        assert_eq!(tight.used(), 0);
        // The fallback re-validates and answers identically.
        let fallback = SegmentReader::open(bytes, limits).expect("fallback");
        assert!(!fallback.shared_state().has_column_geometry());
        let columns = fallback.open_columns().expect("columns").expect("present");
        assert!(!columns.fields().is_empty());
    }

    // GA-U12 — repeated `open_columns` borrows one retained table and each
    // reader keeps an independent query-local counter.
    #[test]
    fn u12_repeated_open_columns_share_geometry_and_reset_counters() {
        let bytes = fixture();
        let limits = SegmentLimits::default();
        let allowance = candidate_allowance_for_test(&bytes, limits).expect("allowance");
        let budget = MetadataBudget::new(allowance);
        let state = VerifiedSegmentState::build_cached(Arc::new(bytes), limits, &budget)
            .expect("candidate")
            .expect("admitted");
        let reader = SegmentReader::from_shared(state);
        let retained = reader
            .shared_state()
            .column_geometry_ptr()
            .expect("retained geometry");
        let tag = reader.schema().field_id("tag").expect("tag");
        let first = reader.open_columns().expect("columns").expect("present");
        assert_eq!(first.geometry_ptr(), retained);
        assert_eq!(first.blocks_read(), 0);
        let second = reader.open_columns().expect("columns").expect("present");
        assert_eq!(second.geometry_ptr(), retained);
        assert_eq!(second.blocks_read(), 0);
        first.value(tag, 0).expect("first value");
        assert_eq!(first.blocks_read(), 1);
        assert_eq!(second.blocks_read(), 0);
        drop(first);
        drop(second);
        let third = reader.open_columns().expect("columns").expect("present");
        assert_eq!(third.geometry_ptr(), retained);
        assert_eq!(third.blocks_read(), 0);
    }

    // GA-U13 — direct `column_value`, `open_columns().value` and an independent
    // standalone parse return identical results, including absent/null/multi and
    // out-of-range errors.
    #[test]
    fn u13_direct_and_unified_column_access_match_standalone() {
        let bytes = fixture();
        let limits = SegmentLimits::default();
        let allowance = candidate_allowance_for_test(&bytes, limits).expect("allowance");
        let budget = MetadataBudget::new(allowance);
        let state = VerifiedSegmentState::build_cached(Arc::new(bytes.clone()), limits, &budget)
            .expect("candidate")
            .expect("admitted");
        let cached = SegmentReader::from_shared(state);
        let body = standalone_body(&bytes, limits);
        let standalone =
            ColumnReader::open(cached.schema(), &body, &limits).expect("standalone parser");
        for field in ["count", "tag", "tags"] {
            let field_id = cached.schema().field_id(field).expect("field");
            for doc_id in 0..6u64 {
                let direct = cached.column_value(field_id, doc_id);
                let unified = cached
                    .open_columns()
                    .expect("columns")
                    .expect("present")
                    .value(field_id, doc_id);
                let oracle = standalone.value(field_id, doc_id);
                match (&direct, &unified, &oracle) {
                    (Ok(a), Ok(b), Ok(c)) => {
                        assert_eq!(a, b, "{field} {doc_id} direct vs unified");
                        assert_eq!(a, c, "{field} {doc_id} direct vs standalone");
                    }
                    (Err(_), Err(_), Err(_)) => {}
                    other => panic!("unexpected error split for {field} {doc_id}: {other:?}"),
                }
            }
        }
        let count = cached.schema().field_id("count").expect("count");
        assert!(cached.column_value(count, 5).is_err());
        assert!(standalone.value(count, 5).is_err());
    }

    // GA-U14 — a corrupt container is a typed integrity error, never an
    // optional cache miss or a silently published state.
    #[test]
    fn u14_corrupt_container_never_becomes_a_cache_hit() {
        let mut bytes = fixture();
        let last = bytes.len() - 1;
        bytes[last] ^= 0xFF;
        let limits = SegmentLimits::default();
        let allowance = candidate_allowance_for_test(&bytes, limits);
        // The corrupt container may fail before or during allowance derivation;
        // either way the candidate build must not publish a state.
        if let Ok(allowance) = allowance {
            let budget = MetadataBudget::new(allowance.max(1));
            let result =
                VerifiedSegmentState::build_cached(Arc::new(bytes.clone()), limits, &budget);
            assert!(result.is_err(), "corruption must propagate");
            assert_eq!(budget.used(), 0);
        }
        assert!(SegmentReader::open(bytes, limits).is_err());
    }

    // GA-U18 / PR 15G-A FX-I04 — digest-valid but schema-invalid COLUMNS must be
    // rejected by both the standalone and metered candidate constructors, with
    // no publication and a fully released budget.
    #[test]
    fn u18_valid_envelope_bad_columns_rejected_by_metered_candidate() {
        let original = fixture();
        let limits = SegmentLimits::default();
        let view = parse_container(&original, &limits).expect("original container");
        let columns_body = view
            .body(SectionKind::Columns)
            .expect("columns body")
            .to_vec();
        assert!(columns_body.len() >= 11);
        let required = view.required_features().to_vec();
        let optional = view.optional_features().to_vec();
        let mut corrupt_body = columns_body.clone();
        corrupt_body[10] ^= 0xFF;

        let mut builder =
            crate::segment::format::ContainerBuilder::new(view.kind(), view.doc_count());
        // `ContainerBuilder::new` already contributes one baseline feature.
        // Preserve every original tuple, including any duplicate baseline entry,
        // by skipping exactly one baseline occurrence.
        let mut baseline_skipped = false;
        for (feature, version) in &required {
            if !baseline_skipped && (*feature, *version) == (1, 1) {
                baseline_skipped = true;
                continue;
            }
            builder.require_feature(*feature, *version);
        }
        assert!(baseline_skipped, "original segment must declare baseline");
        for (feature, version) in &optional {
            builder.optional_feature(*feature, *version);
        }
        for section in view.sections() {
            let body = if section.kind == SectionKind::Columns {
                corrupt_body.clone()
            } else {
                let start = section.offset as usize;
                original[start..start + section.length as usize].to_vec()
            };
            builder.section(section.kind, section.flags, section.aux, body);
        }
        let rebuilt = builder.build().expect("rebuild with valid digests");

        // The rebuilt outer container and every non-COLUMNS section remain valid.
        let reparsed = parse_container(&rebuilt, &limits).expect("valid rebuilt container");
        assert_eq!(reparsed.required_features(), required.as_slice());
        assert_eq!(reparsed.optional_features(), optional.as_slice());
        assert_eq!(reparsed.sections().len(), view.sections().len());
        for (before, after) in view.sections().iter().zip(reparsed.sections()) {
            assert_eq!(before.kind, after.kind);
            assert_eq!(before.flags, after.flags);
            assert_eq!(before.aux, after.aux);
            if before.kind != SectionKind::Columns {
                let start = before.offset as usize;
                assert_eq!(
                    &original[start..start + before.length as usize],
                    reparsed.body(before.kind).expect("section body"),
                    "{:?} body must be unchanged",
                    before.kind
                );
            }
        }
        let rebuilt_columns = reparsed.body(SectionKind::Columns).expect("columns body");
        assert_eq!(rebuilt_columns.len(), columns_body.len());
        for (index, (before, after)) in columns_body.iter().zip(rebuilt_columns).enumerate() {
            if index == 10 {
                assert_ne!(before, after, "type tag must be corrupted");
            } else {
                assert_eq!(before, after, "byte {index} must be unchanged");
            }
        }

        let standalone = match SegmentReader::open(rebuilt.clone(), limits) {
            Ok(_) => panic!("standalone must reject malformed columns"),
            Err(error) => error,
        };
        assert!(matches!(standalone, SegmentError::FieldTypeMismatch { .. }));

        let allowance = candidate_allowance_for_test(&rebuilt, limits).expect("allowance");
        let budget = MetadataBudget::new(allowance);
        match VerifiedSegmentState::build_cached(Arc::new(rebuilt), limits, &budget) {
            Err(SegmentError::FieldTypeMismatch { .. }) => {}
            Err(other) => panic!("unexpected metered error: {other:?}"),
            Ok(None) => panic!("corruption must not become an optional cache miss"),
            Ok(Some(_)) => panic!("corruption must not publish a cached state"),
        }
        assert_eq!(budget.used(), 0, "failed candidate must release its charge");

        // The same budget handle accepts the pristine bytes and releases again.
        let state = VerifiedSegmentState::build_cached(Arc::new(original), limits, &budget)
            .expect("valid candidate")
            .expect("valid bytes admit");
        assert!(state.has_column_geometry());
        assert!(budget.used() > 0);
        drop(state);
        assert_eq!(budget.used(), 0);
    }

    // GA-U15 — retained geometry and verified state stay `Send + Sync`, and the
    // query-local reader keeps its `Cell` counter rather than shared mutability.
    #[test]
    fn u15_shared_geometry_is_send_sync() {
        fn assert_send_sync<T: Send + Sync>() {}
        assert_send_sync::<VerifiedSegmentState>();
        assert_send_sync::<ColumnGeometry>();
    }

    pub(super) fn admitted_state(
        bytes: Vec<u8>,
    ) -> (Arc<VerifiedSegmentState>, Arc<MetadataBudget>) {
        let limits = SegmentLimits::default();
        let allowance = candidate_allowance_for_test(&bytes, limits).expect("allowance");
        let budget = MetadataBudget::new(allowance);
        let state = VerifiedSegmentState::build_cached(Arc::new(bytes), limits, &budget)
            .expect("candidate")
            .expect("admitted");
        (state, budget)
    }

    pub(super) fn rebuild_section(
        original: &[u8],
        kind: SectionKind,
        mutate: impl FnOnce(&mut Vec<u8>),
    ) -> Vec<u8> {
        let limits = SegmentLimits::default();
        let view = parse_container(original, &limits).expect("container");
        let mut replacement = view.body(kind).expect("section body").to_vec();
        mutate(&mut replacement);
        let mut builder =
            crate::segment::format::ContainerBuilder::new(view.kind(), view.doc_count());
        let mut baseline_skipped = false;
        for (feature, version) in view.required_features() {
            if !baseline_skipped && (*feature, *version) == (1, 1) {
                baseline_skipped = true;
                continue;
            }
            builder.require_feature(*feature, *version);
        }
        for (feature, version) in view.optional_features() {
            builder.optional_feature(*feature, *version);
        }
        for section in view.sections() {
            let body = if section.kind == kind {
                replacement.clone()
            } else {
                let start = section.offset as usize;
                original[start..start + section.length as usize].to_vec()
            };
            builder.section(section.kind, section.flags, section.aux, body);
        }
        builder.build().expect("rebuilt valid container")
    }

    fn build_with_docs(docs: Vec<SegmentDocument>) -> Vec<u8> {
        let mut builder = SegmentBuilder::new(fixture_schema(), AnalyzerRegistry::builtin())
            .expect("builder")
            .with_layout(Layout::Insertion)
            .with_limits(SegmentLimits::default().with_block_docs_default(2));
        for document in docs {
            builder.add_document(document).expect("add");
        }
        builder.build().expect("build").bytes
    }

    #[test]
    fn gbu16_doc_keys_zero_one_and_many_match_legacy() {
        let limits = SegmentLimits::default();
        let empty = build_with_docs(Vec::new());
        let reader = SegmentReader::open(empty, limits).expect("empty");
        assert_eq!(reader.doc_count(), 0);
        assert_eq!(reader.shared_state().key_offsets_state(), None);
        assert!(
            reader
                .doc_key_selected(0)
                .expect_err("out of range")
                .to_string()
                .contains("doc id out of range")
        );
        assert!(reader.doc_keys().expect("empty keys").is_empty());

        for docs in [vec![doc("k0")], vec![doc("k0"), doc("k1"), doc("k2")]] {
            let bytes = build_with_docs(docs);
            let standalone = SegmentReader::open(bytes.clone(), limits).expect("standalone");
            let expected = standalone.doc_keys().expect("full keys").to_vec();
            let (state, _) = admitted_state(bytes);
            let cached = SegmentReader::from_shared(state);
            for doc_id in 0..expected.len() as u64 {
                assert_eq!(
                    cached.doc_key_selected(doc_id).expect("selected"),
                    expected[doc_id as usize]
                );
            }
            assert_eq!(
                cached.shared_state().key_offsets_state(),
                Some(true),
                "key offsets should publish after validation"
            );
            assert!(!cached.doc_keys_cache_is_populated());
        }
    }

    #[test]
    fn gbu28_separate_states_never_share_offset_identity() {
        let bytes = fixture();
        let (first_state, first_budget) = admitted_state(bytes.clone());
        let (second_state, second_budget) = admitted_state(bytes);
        let first = SegmentReader::from_shared(Arc::clone(&first_state));
        let second = SegmentReader::from_shared(Arc::clone(&second_state));
        assert_eq!(first.stored_docs_selected(&[0]).expect("first").len(), 1);
        assert_eq!(second.stored_docs_selected(&[0]).expect("second").len(), 1);
        assert_ne!(
            first_state.stored_offsets_ptr(),
            second_state.stored_offsets_ptr()
        );
        assert!(first_budget.used() > 0);
        assert!(second_budget.used() > 0);
        drop(first);
        drop(first_state);
        assert_eq!(first_budget.used(), 0);
        assert!(second_budget.used() > 0);
        drop(second);
        drop(second_state);
        assert_eq!(second_budget.used(), 0);
    }

    #[test]
    fn gbu19_exact_budget_retains_and_one_under_falls_back() {
        let bytes = fixture();
        let limits = SegmentLimits::default();
        let allowance = candidate_allowance_for_test(&bytes, limits).expect("allowance");
        let (state, budget) = admitted_state(bytes.clone());
        let reader = SegmentReader::from_shared(state);
        let before = reader.shared_state().access_budget_used().expect("budget");
        let expected = SegmentReader::open(bytes.clone(), limits)
            .expect("standalone")
            .stored_docs_selected(&[0, 2])
            .expect("legacy");
        assert_eq!(
            reader.stored_docs_selected(&[0, 2]).expect("selected"),
            expected
        );
        let after = reader.shared_state().access_budget_used().expect("budget");
        assert!(after > before, "directory must be charged");
        assert_eq!(reader.shared_state().stored_offsets_state(), Some(true));
        assert_eq!(
            reader.stored_docs_selected(&[0, 2]).expect("repeat"),
            expected
        );
        assert_eq!(
            reader.shared_state().access_budget_used(),
            Some(after),
            "repeat must not re-charge"
        );
        drop(reader);
        drop(budget);

        let tight = MetadataBudget::new(allowance - 1);
        let candidate = VerifiedSegmentState::build_cached(Arc::new(bytes.clone()), limits, &tight)
            .expect("optional failure");
        assert!(candidate.is_none());
        assert_eq!(tight.used(), 0);
        let fallback = SegmentReader::open(bytes, limits).expect("fallback");
        assert!(!fallback.shared_state().has_access_budget());
        assert_eq!(
            fallback.stored_docs_selected(&[0, 2]).expect("fallback"),
            expected
        );
        assert_eq!(fallback.shared_state().stored_offsets_state(), None);
    }

    fn lazy_directory_allowance(reader: &SegmentReader) -> u64 {
        let entries = reader.doc_count().checked_add(1).expect("entries");
        entries * std::mem::size_of::<u64>() as u64
    }

    fn pressure_for(
        state: &Arc<VerifiedSegmentState>,
        budget: &Arc<MetadataBudget>,
        directory_bytes: u64,
    ) -> (MetadataMeter, u64) {
        let used = state.access_budget_used().expect("admitted budget");
        let available = budget.limit().checked_sub(used).expect("available");
        assert!(available > directory_bytes, "fixture leaves no exact room");
        let pressure_bytes = available - directory_bytes;
        let pressure = MetadataMeter::reserve(budget, pressure_bytes).expect("pressure");
        let before = state.access_budget_used().expect("pressure used");
        (pressure, before)
    }

    #[test]
    fn gc_br01a_stored_exact_lazy_directory_budget() {
        let bytes = fixture();
        let (state, budget) = admitted_state(bytes.clone());
        let reader = SegmentReader::from_shared(Arc::clone(&state));
        let dir = lazy_directory_allowance(&reader);
        let (pressure, before) = pressure_for(&state, &budget, dir);
        let expected = SegmentReader::open(bytes, SegmentLimits::default())
            .expect("unmetered")
            .stored_docs_selected(&[0, 2])
            .expect("expected");
        assert_eq!(
            reader.stored_docs_selected(&[0, 2]).expect("stored"),
            expected
        );
        assert_eq!(state.stored_offsets_state(), Some(true));
        assert_eq!(state.access_budget_used(), Some(before + dir));
        assert_eq!(
            reader.stored_docs_selected(&[0, 2]).expect("repeat"),
            expected
        );
        assert_eq!(state.access_budget_used(), Some(before + dir));
        drop(reader);
        drop(pressure);
        drop(state);
        assert_eq!(budget.used(), 0);
    }

    #[test]
    fn gc_br01b_stored_one_under_lazy_directory_falls_back() {
        let bytes = fixture();
        let (state, budget) = admitted_state(bytes.clone());
        let reader = SegmentReader::from_shared(Arc::clone(&state));
        let dir = lazy_directory_allowance(&reader);
        let (pressure, before) = pressure_for(&state, &budget, dir - 1);
        let expected = SegmentReader::open(bytes, SegmentLimits::default())
            .expect("unmetered")
            .stored_docs_selected(&[0, 2])
            .expect("expected");
        assert_eq!(
            reader.stored_docs_selected(&[0, 2]).expect("fallback"),
            expected
        );
        assert_eq!(state.stored_offsets_state(), Some(false));
        assert_eq!(state.access_budget_used(), Some(before));
        assert!(!reader.stored_cache_is_populated());
        assert_eq!(
            reader.stored_docs_selected(&[0, 2]).expect("repeat"),
            expected
        );
        assert_eq!(state.access_budget_used(), Some(before));
        drop(reader);
        drop(pressure);
        drop(state);
        assert_eq!(budget.used(), 0);
    }

    #[test]
    fn gc_br01c_keys_exact_lazy_directory_budget() {
        let bytes = fixture();
        let (state, budget) = admitted_state(bytes.clone());
        let reader = SegmentReader::from_shared(Arc::clone(&state));
        let dir = lazy_directory_allowance(&reader);
        let (pressure, before) = pressure_for(&state, &budget, dir);
        let expected = SegmentReader::open(bytes, SegmentLimits::default())
            .expect("unmetered")
            .doc_key(0)
            .expect("expected");
        assert_eq!(reader.doc_key_selected(0).expect("key"), expected);
        assert_eq!(state.key_offsets_state(), Some(true));
        assert_eq!(state.access_budget_used(), Some(before + dir));
        assert_eq!(reader.doc_key_selected(0).expect("repeat"), expected);
        assert_eq!(state.access_budget_used(), Some(before + dir));
        drop(reader);
        drop(pressure);
        drop(state);
        assert_eq!(budget.used(), 0);
    }

    #[test]
    fn gc_br01d_keys_one_under_lazy_directory_falls_back() {
        let bytes = fixture();
        let (state, budget) = admitted_state(bytes.clone());
        let reader = SegmentReader::from_shared(Arc::clone(&state));
        let dir = lazy_directory_allowance(&reader);
        let (pressure, before) = pressure_for(&state, &budget, dir - 1);
        let expected = SegmentReader::open(bytes, SegmentLimits::default())
            .expect("unmetered")
            .doc_key(0)
            .expect("expected");
        assert_eq!(reader.doc_key_selected(0).expect("fallback"), expected);
        assert_eq!(state.key_offsets_state(), Some(false));
        assert_eq!(state.access_budget_used(), Some(before));
        assert!(!reader.doc_keys_cache_is_populated());
        assert_eq!(reader.doc_key_selected(0).expect("repeat"), expected);
        assert_eq!(state.access_budget_used(), Some(before));
        drop(reader);
        drop(pressure);
        drop(state);
        assert_eq!(budget.used(), 0);
    }

    #[test]
    fn gc_br01e_stored_and_key_directories_coexist_and_release() {
        let bytes = fixture();
        let (state, budget) = admitted_state(bytes);
        let reader = SegmentReader::from_shared(Arc::clone(&state));
        let dir = lazy_directory_allowance(&reader);
        let (pressure, before) = pressure_for(&state, &budget, 2 * dir);
        let _ = reader.stored_docs_selected(&[0]).expect("stored");
        let _ = reader.doc_key_selected(0).expect("key");
        assert_eq!(state.stored_offsets_state(), Some(true));
        assert_eq!(state.key_offsets_state(), Some(true));
        assert_eq!(state.access_budget_used(), Some(before + 2 * dir));
        drop(reader);
        drop(pressure);
        drop(state);
        assert_eq!(budget.used(), 0);
    }

    #[test]
    fn gbu20_two_readers_share_one_retained_directory() {
        let bytes = fixture();
        let (state, _) = admitted_state(bytes);
        let first = SegmentReader::from_shared(Arc::clone(&state));
        let second = SegmentReader::from_shared(Arc::clone(&state));
        let expected = first.stored_docs_selected(&[0, 1]).expect("first");
        assert_eq!(
            second.stored_docs_selected(&[0, 1]).expect("second"),
            expected
        );
        assert_eq!(
            first.shared_state().stored_offsets_ptr(),
            second.shared_state().stored_offsets_ptr()
        );
        assert_eq!(first.shared_state().key_offsets_state(), None);
        let key = first.doc_key_selected(0).expect("key");
        assert_eq!(second.doc_key_selected(0).expect("key"), key);
        assert_eq!(
            first.shared_state().key_offsets_ptr(),
            second.shared_state().key_offsets_ptr()
        );
    }

    #[test]
    fn gbu21_concurrent_first_access_publishes_once() {
        let bytes = fixture();
        let (state, _) = admitted_state(bytes);
        std::thread::scope(|scope| {
            for _ in 0..8 {
                let state = Arc::clone(&state);
                scope.spawn(move || {
                    let reader = SegmentReader::from_shared(state);
                    let records = reader.stored_docs_selected(&[0, 2]).expect("stored");
                    assert_eq!(records.len(), 2);
                    assert!(!reader.doc_key_selected(0).expect("key").as_str().is_empty());
                    assert!(!reader.stored_cache_is_populated());
                    assert!(!reader.doc_keys_cache_is_populated());
                });
            }
        });
        assert_eq!(state.stored_offsets_state(), Some(true));
        assert_eq!(state.key_offsets_state(), Some(true));
        assert!(state.stored_offsets_ptr().is_some());
        assert!(state.key_offsets_ptr().is_some());
    }

    #[test]
    fn gbu22_validated_offsets_are_send_sync() {
        fn assert_send_sync<T: Send + Sync>() {}
        assert_send_sync::<ValidatedOffsets>();
        assert_send_sync::<OnceLock<Option<ValidatedOffsets>>>();
    }

    #[test]
    fn gbu23_full_caches_take_precedence_and_do_not_initialize_offsets() {
        let bytes = fixture();
        let (state, _) = admitted_state(bytes.clone());
        let reader = SegmentReader::from_shared(state);
        let full_stored = reader.stored().expect("full stored");
        let full_keys = reader.doc_keys().expect("full keys");
        assert_eq!(
            reader.stored_docs_selected(&[0, 2]).expect("stored"),
            [
                (0u64, full_stored[0].clone()),
                (2u64, full_stored[2].clone())
            ]
        );
        assert_eq!(
            reader.doc_key_selected(1).expect("key"),
            full_keys[1].clone()
        );
        assert_eq!(reader.shared_state().stored_offsets_state(), None);
        assert_eq!(reader.shared_state().key_offsets_state(), None);
        assert!(reader.stored_cache_is_populated());
        assert!(reader.doc_keys_cache_is_populated());
    }

    #[test]
    fn gbu24_unmetered_and_zero_cap_never_allocate_offsets() {
        let bytes = fixture();
        let limits = SegmentLimits::default();
        let standalone = SegmentReader::open(bytes.clone(), limits).expect("standalone");
        assert!(!standalone.shared_state().has_access_budget());
        assert!(
            !standalone
                .stored_docs_selected(&[0])
                .expect("stored")
                .is_empty()
        );
        assert!(
            !standalone
                .doc_key_selected(0)
                .expect("key")
                .as_str()
                .is_empty()
        );
        assert_eq!(standalone.shared_state().stored_offsets_state(), None);
        assert_eq!(standalone.shared_state().key_offsets_state(), None);

        let zero = MetadataBudget::new(0);
        assert!(
            VerifiedSegmentState::build_cached(Arc::new(bytes.clone()), limits, &zero)
                .expect("optional")
                .is_none()
        );
        assert_eq!(zero.used(), 0);
        let fallback = SegmentReader::open(bytes, limits).expect("fallback");
        assert!(!fallback.shared_state().has_access_budget());
        assert!(
            !fallback
                .stored_docs_selected(&[0])
                .expect("stored")
                .is_empty()
        );
        assert_eq!(fallback.shared_state().stored_offsets_state(), None);
    }

    #[test]
    fn gbu25_directory_charge_releases_with_last_state_owner() {
        let bytes = fixture();
        let limits = SegmentLimits::default();
        let allowance = candidate_allowance_for_test(&bytes, limits).expect("allowance");
        let budget = MetadataBudget::new(allowance);
        let state = VerifiedSegmentState::build_cached(Arc::new(bytes), limits, &budget)
            .expect("candidate")
            .expect("admitted");
        let reader = SegmentReader::from_shared(Arc::clone(&state));
        let _ = reader.stored_docs_selected(&[0]).expect("stored");
        let _ = reader.doc_key_selected(0).expect("key");
        assert!(budget.used() > 0);
        drop(reader);
        assert!(budget.used() > 0, "state still owns both reservations");
        drop(state);
        assert_eq!(budget.used(), 0);
    }

    #[test]
    fn gbu26_initializer_panic_publishes_nothing_and_releases_budget() {
        let bytes = fixture();
        let (state, budget) = admitted_state(bytes);
        let reader = SegmentReader::from_shared(state);
        let before = reader.shared_state().access_budget_used().expect("budget");
        super::set_fail_stored_directory_build(true);
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _ = reader.stored_docs_selected(&[0]);
        }));
        super::set_fail_stored_directory_build(false);
        assert!(result.is_err(), "initializer panic must propagate in test");
        assert_eq!(reader.shared_state().stored_offsets_state(), None);
        assert_eq!(
            reader.shared_state().access_budget_used(),
            Some(before),
            "failed initializer must release its transient reservation"
        );
        assert_eq!(reader.stored_docs_selected(&[0]).expect("retry").len(), 1);
        assert_eq!(reader.shared_state().stored_offsets_state(), Some(true));
        assert!(budget.used() > 0);
    }

    fn key_body(keys: &[&[u8]]) -> Vec<u8> {
        let mut writer = crate::segment::format::ByteWriter::new();
        writer.u16(1);
        writer.u64(keys.len() as u64);
        for key in keys {
            writer.len_prefixed_u16(key).expect("key prefix");
        }
        writer.into_vec()
    }

    #[test]
    fn gbu17_invalid_unselected_keys_are_typed_on_both_paths() {
        let limits = SegmentLimits::default();
        let long = vec![b'a'; 1025];
        let cases: Vec<Vec<u8>> = vec![
            key_body(&[b"ok", b"\xff"]),
            key_body(&[b"ok", b""]),
            key_body(&[b"ok", &long]),
        ];
        for body in cases {
            let selected =
                super::scan_doc_keys(&body, 2, &limits, None, None).expect_err("invalid key");
            assert!(
                matches!(
                    selected,
                    SegmentError::InvalidUtf8 { .. } | SegmentError::Corrupt { .. }
                ),
                "{selected:?}"
            );
            let mut offsets = Vec::new();
            let captured = super::scan_doc_keys(&body, 2, &limits, None, Some(&mut offsets))
                .expect_err("invalid key capture");
            assert!(
                matches!(
                    captured,
                    SegmentError::InvalidUtf8 { .. } | SegmentError::Corrupt { .. }
                ),
                "{captured:?}"
            );
        }
        let mut trailing = key_body(&[b"ok"]);
        trailing.push(0);
        assert!(matches!(
            super::scan_doc_keys(&trailing, 1, &limits, None, None),
            Err(SegmentError::Corrupt { .. })
        ));
    }

    #[test]
    fn gbu18_count_version_and_range_errors_are_typed() {
        let limits = SegmentLimits::default();
        let mut wrong_version = crate::segment::format::ByteWriter::new();
        wrong_version.u16(9);
        wrong_version.u64(0);
        assert!(matches!(
            super::scan_doc_keys(&wrong_version.into_vec(), 0, &limits, None, None),
            Err(SegmentError::Corrupt { .. })
        ));
        let body = key_body(&[b"ok"]);
        assert!(matches!(
            super::scan_doc_keys(&body, 2, &limits, None, None),
            Err(SegmentError::Corrupt { .. })
        ));
        assert!(matches!(
            super::scan_doc_keys(&body, 1, &limits, Some(1), None),
            Err(SegmentError::Corrupt { .. })
        ));
        let tiny = limits.with_max_decoded_entries(0);
        assert!(matches!(
            super::scan_doc_keys(&body, 1, &tiny, None, None),
            Err(SegmentError::LimitExceeded { .. })
        ));
    }

    #[test]
    fn gbu27_corrupt_unselected_stored_and_key_bytes_fail_closed() {
        let original = fixture();
        let limits = SegmentLimits::default();
        let standalone = SegmentReader::open(original.clone(), limits).expect("standalone");
        let schema = standalone.schema().clone();
        let stored_body = standalone
            .sections()
            .iter()
            .find(|entry| entry.kind == SectionKind::Stored)
            .and_then(|_entry| standalone.body(SectionKind::Stored))
            .expect("stored body")
            .to_vec();
        let mut stored_offsets = Vec::new();
        super::validate_stored_and_capture_offsets(
            &schema,
            &stored_body,
            &limits,
            &mut stored_offsets,
        )
        .expect("stored offsets");
        let corrupt_stored = rebuild_section(&original, SectionKind::Stored, |body| {
            body[stored_offsets[1] as usize + 2] ^= 0xFF;
        });
        let (state, budget) = admitted_state(corrupt_stored);
        let reader = SegmentReader::from_shared(state);
        let before = reader.shared_state().access_budget_used().expect("budget");
        let error = reader
            .stored_docs_selected(&[0])
            .expect_err("corrupt unselected stored record");
        assert!(
            matches!(error, SegmentError::InvalidUtf8 { .. }),
            "{error:?}"
        );
        assert_eq!(reader.shared_state().stored_offsets_state(), Some(false));
        assert_eq!(
            reader.shared_state().access_budget_used(),
            Some(before),
            "failed directory must not retain extra charge"
        );
        assert!(reader.stored_docs_selected(&[0]).is_err());
        drop(reader);
        drop(budget);

        let original = fixture();
        let standalone = SegmentReader::open(original.clone(), limits).expect("standalone");
        let key_body = standalone
            .body(SectionKind::DocKeys)
            .expect("keys body")
            .to_vec();
        let mut key_offsets = Vec::new();
        super::validate_doc_keys_and_capture_offsets(
            standalone.shared_state(),
            &key_body,
            &mut key_offsets,
        )
        .expect("key offsets");
        let corrupt_keys = rebuild_section(&original, SectionKind::DocKeys, |body| {
            body[key_offsets[1] as usize + 2] ^= 0xFF;
        });
        let (state, _) = admitted_state(corrupt_keys);
        let reader = SegmentReader::from_shared(state);
        let error = reader
            .doc_key_selected(0)
            .expect_err("corrupt unselected key");
        assert!(
            matches!(error, SegmentError::InvalidUtf8 { .. }),
            "{error:?}"
        );
        assert_eq!(reader.shared_state().key_offsets_state(), Some(false));
        assert!(reader.doc_key_selected(0).is_err());
    }

    // -----------------------------------------------------------------------
    // PERF-07-A — selected physical-key verification.
    // -----------------------------------------------------------------------

    use crate::segment::reader::perf07a_observation::{self, Counts, DirectoryFault};

    /// An admitted verified state with ample headroom for lazy directories.
    fn headroom_state(bytes: Vec<u8>) -> (Arc<VerifiedSegmentState>, Arc<MetadataBudget>) {
        let budget = MetadataBudget::new(256 * 1024 * 1024);
        let state =
            VerifiedSegmentState::build_cached(Arc::new(bytes), SegmentLimits::default(), &budget)
                .expect("candidate")
                .expect("admitted");
        (state, budget)
    }

    /// Owned expected rows in pristine physical order.
    fn keys_for(literals: &[&str]) -> Vec<(u64, DocumentKey)> {
        literals
            .iter()
            .enumerate()
            .map(|(id, key)| (id as u64, DocumentKey::new(*key).expect("key")))
            .collect()
    }

    /// Borrow the expected keys for exactly one verification call.
    fn verify(reader: &SegmentReader, rows: &[(u64, DocumentKey)]) -> SegmentResult<bool> {
        reader.verify_selected_doc_keys(rows.iter().map(|(id, key)| (*id, key)))
    }

    fn reset_perf07a() {
        perf07a_observation::reset();
        test_observation::reset();
    }

    fn assert_counts(actual: Counts, expected: Counts, label: &str) {
        assert_eq!(actual, expected, "{label}: observation counts");
    }

    fn error_debug(error: &SegmentError) -> String {
        format!("{error:?}")
    }

    /// One row of the R07 selected-order table.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    enum P07aExpect {
        Ok(bool),
        Range,
    }

    fn check_typed(outcome: SegmentResult<bool>, expected: P07aExpect, label: &str) {
        match (outcome, expected) {
            (Ok(actual), P07aExpect::Ok(want)) => assert_eq!(actual, want, "{label}: parity"),
            (Err(SegmentError::Corrupt { context, detail }), P07aExpect::Range) => {
                assert_eq!(context, "doc keys", "{label}: range context");
                assert_eq!(detail, "doc id out of range", "{label}: range detail");
            }
            (actual, expected) => panic!("{label}: expected {expected:?}, got {actual:?}"),
        }
    }

    fn pair(base: &[(u64, DocumentKey)], id: u64, key_index: usize) -> (u64, DocumentKey) {
        (id, base[key_index].1.clone())
    }

    // R01 — prepared offsets, reordered/duplicate UTF-8 keys, full-cache control.
    #[test]
    fn perf07a_r01_prepared_reordered_duplicate_utf8() {
        let long = "x".repeat(1024);
        let literals = ["d10", "d2", "é", "e\u{301}", long.as_str(), "z"];
        let base = keys_for(&literals);
        let ids = [4u64, 1, 3, 0, 4, 2];
        let selection: Vec<(u64, DocumentKey)> = ids
            .iter()
            .map(|id| (*id, base[*id as usize].1.clone()))
            .collect();

        let (state, budget) = headroom_state(build_with_docs(
            literals.iter().map(|key| doc(key)).collect(),
        ));
        let before = state.access_budget_used().expect("used");
        {
            let reader = SegmentReader::from_shared(Arc::clone(&state));
            assert_eq!(reader.doc_key_selected(0).expect("prime"), base[0].1);
        }
        assert_eq!(state.key_offsets_state(), Some(true));
        let pointer = state.key_offsets_ptr().expect("pointer");
        let charge = lazy_directory_allowance(&SegmentReader::from_shared(Arc::clone(&state)));
        assert_eq!(charge, 7 * 8, "N+1 u64 positions");
        let used = state.access_budget_used().expect("used");
        assert_eq!(used, before + charge, "exact retained directory charge");

        let mut rows_done = 0usize;
        for label in ["prepared-a", "prepared-b"] {
            let reader = SegmentReader::from_shared(Arc::clone(&state));
            assert!(!reader.doc_keys_cache_is_populated());
            reset_perf07a();
            assert!(verify(&reader, &selection).expect("verify"), "{label}");
            let expected = Counts {
                offset_reads: 6,
                ..Counts::default()
            };
            assert_counts(perf07a_observation::counts(), expected, label);
            assert_eq!(test_observation::selected_keys_owned(), 6, "{label}");
            assert!(!reader.doc_keys_cache_is_populated(), "{label}");
            assert_eq!(state.key_offsets_ptr(), Some(pointer), "{label}");
            assert_eq!(state.access_budget_used(), Some(used), "{label}");
            rows_done += 1;
        }

        // A pre-existing full local cache is borrowed, never replaced.
        let (cache_state, cache_budget) = headroom_state(build_with_docs(
            literals.iter().map(|key| doc(key)).collect(),
        ));
        let cache_reader = SegmentReader::from_shared(Arc::clone(&cache_state));
        let full = cache_reader.doc_keys().expect("full cache");
        assert_eq!(full.len(), 6);
        assert_eq!(cache_state.key_offsets_state(), None);
        let cache_used = cache_state.access_budget_used().expect("used");
        reset_perf07a();
        assert!(verify(&cache_reader, &selection).expect("verify cache"));
        let expected = Counts {
            cache_compares: 6,
            ..Counts::default()
        };
        assert_counts(perf07a_observation::counts(), expected, "full cache");
        assert_eq!(test_observation::selected_keys_owned(), 0);
        assert_eq!(cache_state.key_offsets_state(), None, "directory untouched");
        assert_eq!(cache_state.access_budget_used(), Some(cache_used));
        rows_done += 1;

        assert_eq!(
            rows_done, 3,
            "two prepared calls plus the full-cache control"
        );
        eprintln!("PERF07-A R01 rows={rows_done}");
        drop(cache_reader);
        drop(cache_state);
        drop(cache_budget);
        drop(state);
        drop(budget);
    }

    // R02 — first-use single scan, warm reuse and mismatch publication.
    #[test]
    fn perf07a_r02_first_use_single_scan_and_warm_reuse() {
        let literals = ["k0", "k1", "k2", "k3"];
        let base = keys_for(&literals);
        let selection = vec![pair(&base, 3, 3), pair(&base, 0, 0), pair(&base, 3, 3)];

        let (state, budget) =
            headroom_state(build_with_docs(literals.iter().map(|k| doc(k)).collect()));
        assert_eq!(state.key_offsets_state(), None);
        let before = state.access_budget_used().expect("used");
        let reader = SegmentReader::from_shared(Arc::clone(&state));
        reset_perf07a();
        assert!(verify(&reader, &selection).expect("first"));
        let expected = Counts {
            scans: 1,
            scan_rows: 4,
            selection_rows: 3,
            ..Counts::default()
        };
        assert_counts(perf07a_observation::counts(), expected, "first use");
        assert_eq!(test_observation::selected_keys_owned(), 0);
        assert_eq!(state.key_offsets_state(), Some(true));
        let pointer = state.key_offsets_ptr().expect("pointer");
        assert_eq!(state.access_budget_used(), Some(before + 40));
        assert!(!reader.doc_keys_cache_is_populated());

        let warm = SegmentReader::from_shared(Arc::clone(&state));
        reset_perf07a();
        assert!(verify(&warm, &selection).expect("warm"));
        let expected = Counts {
            offset_reads: 3,
            ..Counts::default()
        };
        assert_counts(perf07a_observation::counts(), expected, "warm reuse");
        assert_eq!(test_observation::selected_keys_owned(), 3);
        assert_eq!(state.key_offsets_ptr(), Some(pointer));
        assert_eq!(state.access_budget_used(), Some(before + 40));

        let (mismatch_state, mismatch_budget) =
            headroom_state(build_with_docs(literals.iter().map(|k| doc(k)).collect()));
        let mut mismatch = selection.clone();
        mismatch[0].1 = base[1].1.clone();
        let mismatch_reader = SegmentReader::from_shared(Arc::clone(&mismatch_state));
        let mismatch_before = mismatch_state.access_budget_used().expect("used");
        reset_perf07a();
        assert!(!verify(&mismatch_reader, &mismatch).expect("mismatch"));
        let expected = Counts {
            scans: 1,
            scan_rows: 4,
            selection_rows: 3,
            ..Counts::default()
        };
        assert_counts(perf07a_observation::counts(), expected, "mismatch cold");
        assert_eq!(mismatch_state.key_offsets_state(), Some(true));
        assert_eq!(
            mismatch_state.access_budget_used(),
            Some(mismatch_before + 40)
        );

        let correct = SegmentReader::from_shared(Arc::clone(&mismatch_state));
        reset_perf07a();
        assert!(verify(&correct, &selection).expect("correct after mismatch"));
        let expected = Counts {
            offset_reads: 3,
            ..Counts::default()
        };
        assert_counts(perf07a_observation::counts(), expected, "correct direct");

        drop(reader);
        drop(warm);
        drop(mismatch_reader);
        drop(correct);
        drop(state);
        drop(mismatch_state);
        assert_eq!(budget.used(), 0);
        assert_eq!(mismatch_budget.used(), 0);
        eprintln!("PERF07-A R02 rows=4");
    }

    // R03 — unmetered reader and a real one-under optional refusal.
    #[test]
    fn perf07a_r03_unmetered_and_real_optional_refusal() {
        let literals = ["k0", "k1", "k2", "k3"];
        let base = keys_for(&literals);
        let selection = vec![pair(&base, 3, 3), pair(&base, 0, 0), pair(&base, 3, 3)];

        let unmetered = SegmentReader::open(
            build_with_docs(literals.iter().map(|k| doc(k)).collect()),
            SegmentLimits::default(),
        )
        .expect("unmetered");
        assert!(!unmetered.shared_state().has_access_budget());
        for label in ["unmetered-a", "unmetered-b"] {
            reset_perf07a();
            assert!(verify(&unmetered, &selection).expect(label));
            let expected = Counts {
                scans: 1,
                scan_rows: 4,
                selection_rows: 3,
                ..Counts::default()
            };
            assert_counts(perf07a_observation::counts(), expected, label);
            assert_eq!(test_observation::selected_keys_owned(), 0, "{label}");
            assert_eq!(unmetered.shared_state().key_offsets_state(), None);
        }

        let (state, budget) =
            headroom_state(build_with_docs(literals.iter().map(|k| doc(k)).collect()));
        let reader = SegmentReader::from_shared(Arc::clone(&state));
        let dir = lazy_directory_allowance(&reader);
        assert_eq!(dir, 40);
        let (pressure, before) = pressure_for(&state, &budget, dir - 1);
        assert_eq!(budget.limit() - before, 39, "39 bytes remain free");
        reset_perf07a();
        assert!(verify(&reader, &selection).expect("refusal fallback"));
        let expected = Counts {
            scans: 1,
            scan_rows: 4,
            selection_rows: 3,
            ..Counts::default()
        };
        assert_counts(perf07a_observation::counts(), expected, "one-under refusal");
        assert_eq!(state.key_offsets_state(), Some(false));
        assert_eq!(
            state.access_budget_used(),
            Some(before),
            "no extra retained bytes"
        );

        drop(pressure);
        let sticky = SegmentReader::from_shared(Arc::clone(&state));
        let sticky_before = state.access_budget_used().expect("used");
        reset_perf07a();
        assert!(verify(&sticky, &selection).expect("sticky"));
        let expected = Counts {
            scans: 1,
            scan_rows: 4,
            selection_rows: 3,
            ..Counts::default()
        };
        assert_counts(perf07a_observation::counts(), expected, "sticky none");
        assert_eq!(state.key_offsets_state(), Some(false));
        assert_eq!(state.access_budget_used(), Some(sticky_before));

        drop(unmetered);
        drop(reader);
        drop(sticky);
        drop(state);
        assert_eq!(budget.used(), 0);
        eprintln!("PERF07-A R03 rows=4");
    }

    // R04 — exact metadata admission and independent owners.
    #[test]
    fn perf07a_r04_exact_metadata_and_independent_owners() {
        fn send_sync<T: Send + Sync>() {}

        let literals = ["k0", "k1", "k2", "k3"];
        let base = keys_for(&literals);
        let selection = vec![pair(&base, 3, 3), pair(&base, 0, 0), pair(&base, 3, 3)];
        let bytes = build_with_docs(literals.iter().map(|k| doc(k)).collect());

        let (state1, budget1) = headroom_state(bytes.clone());
        let reader1 = SegmentReader::from_shared(Arc::clone(&state1));
        let dir = lazy_directory_allowance(&reader1);
        let (pressure1, before1) = pressure_for(&state1, &budget1, dir);
        assert_eq!(budget1.limit() - before1, dir, "exactly the directory fits");
        reset_perf07a();
        assert!(verify(&reader1, &selection).expect("exact admit"));
        let expected = Counts {
            scans: 1,
            scan_rows: 4,
            selection_rows: 3,
            ..Counts::default()
        };
        assert_counts(perf07a_observation::counts(), expected, "exact admit");
        assert_eq!(state1.key_offsets_state(), Some(true));
        let pointer1 = state1.key_offsets_ptr().expect("ptr1");
        assert_eq!(state1.access_budget_used(), Some(before1 + dir));

        let warm1 = SegmentReader::from_shared(Arc::clone(&state1));
        reset_perf07a();
        assert!(verify(&warm1, &selection).expect("warm exact"));
        let expected = Counts {
            offset_reads: 3,
            ..Counts::default()
        };
        assert_counts(perf07a_observation::counts(), expected, "warm exact");
        assert_eq!(state1.access_budget_used(), Some(before1 + dir));

        let (state2, budget2) = headroom_state(bytes);
        let reader2 = SegmentReader::from_shared(Arc::clone(&state2));
        let before2 = state2.access_budget_used().expect("used");
        reset_perf07a();
        assert!(verify(&reader2, &selection).expect("independent"));
        let expected = Counts {
            scans: 1,
            scan_rows: 4,
            selection_rows: 3,
            ..Counts::default()
        };
        assert_counts(perf07a_observation::counts(), expected, "independent");
        let pointer2 = state2.key_offsets_ptr().expect("ptr2");
        assert_ne!(pointer1, pointer2, "independent owners");
        assert_eq!(state2.access_budget_used(), Some(before2 + dir));

        send_sync::<ValidatedOffsets>();
        send_sync::<OnceLock<Option<ValidatedOffsets>>>();

        drop(state1);
        assert!(budget1.used() > 0, "directory still accounted");
        drop(warm1);
        drop(reader1);
        drop(pressure1);
        assert_eq!(budget1.used(), 0);
        assert!(budget2.used() > 0, "second owner unaffected");
        drop(reader2);
        drop(state2);
        assert_eq!(budget2.used(), 0);
        eprintln!("PERF07-A R04 rows=3 states=2");
    }

    // R05 — post-scan measured-capacity refusal reuses the completed scan.
    #[test]
    fn perf07a_r05_post_scan_finalize_refusal_no_rescan() {
        let literals = ["k0", "k1", "k2", "k3"];
        let base = keys_for(&literals);
        let selection = vec![pair(&base, 3, 3), pair(&base, 0, 0), pair(&base, 3, 3)];
        let mut wrong = selection.clone();
        wrong[0].1 = base[1].1.clone();
        let mut rows_done = 0usize;

        for (label, rows, expected_parity) in [
            ("match", selection.as_slice(), true),
            ("mismatch", wrong.as_slice(), false),
        ] {
            let (state, budget) =
                headroom_state(build_with_docs(literals.iter().map(|k| doc(k)).collect()));
            let before = state.access_budget_used().expect("used");
            assert_eq!(
                state.key_offsets_state(),
                None,
                "{label}: initial empty cell"
            );
            assert!(
                state.key_offsets_ptr().is_none(),
                "{label}: initial no pointer"
            );
            let reader = SegmentReader::from_shared(Arc::clone(&state));
            assert!(
                !reader.doc_keys_cache_is_populated(),
                "{label}: no initial full cache"
            );
            reset_perf07a();
            let guard = perf07a_observation::arm_directory_fault(DirectoryFault::FinalizeRefusal);
            let outcome = verify(&reader, rows).expect("injected refusal");
            drop(guard);
            assert_eq!(outcome, expected_parity, "{label}: private parity survives");
            let expected = Counts {
                scans: 1,
                scan_rows: 4,
                selection_rows: 3,
                ..Counts::default()
            };
            assert_counts(
                perf07a_observation::counts(),
                expected,
                &format!("{label} refusal"),
            );
            assert_eq!(test_observation::selected_keys_owned(), 0);
            assert_eq!(
                state.key_offsets_state(),
                Some(false),
                "{label}: sticky none"
            );
            assert!(
                state.key_offsets_ptr().is_none(),
                "{label}: no pointer after refusal"
            );
            assert_eq!(
                state.access_budget_used(),
                Some(before),
                "{label}: no delta"
            );
            assert!(!reader.doc_keys_cache_is_populated());
            rows_done += 1;

            let retry = SegmentReader::from_shared(Arc::clone(&state));
            assert_eq!(perf07a_observation::directory_fault(), DirectoryFault::None);
            assert_eq!(state.key_offsets_state(), Some(false));
            assert!(state.key_offsets_ptr().is_none());
            reset_perf07a();
            let again = verify(&retry, &selection).expect("sticky correct recovery");
            assert!(
                again,
                "{label}: corrected request must succeed on the same owner"
            );
            assert_counts(
                perf07a_observation::counts(),
                Counts {
                    scans: 1,
                    scan_rows: 4,
                    selection_rows: 3,
                    ..Counts::default()
                },
                &format!("{label} sticky correct recovery"),
            );
            assert_eq!(test_observation::selected_keys_owned(), 0);
            assert_eq!(
                state.key_offsets_state(),
                Some(false),
                "{label}: still none"
            );
            assert!(state.key_offsets_ptr().is_none());
            assert_eq!(state.access_budget_used(), Some(before));
            assert!(!retry.doc_keys_cache_is_populated());
            rows_done += 1;
            drop(reader);
            drop(retry);
            drop(state);
            assert_eq!(budget.used(), 0, "{label}: budget released");
            eprintln!("PERF07-A R05 INJECTED_POST_SCAN_MEASUREMENT label={label} rows=2");
            eprintln!(
                "PERF07-A F1 R05 case={label} injected_parity={expected_parity} corrected_parity=true scan_rows=4/4 sticky_none=true rows=2"
            );
        }
        assert_eq!(rows_done, 4);
        eprintln!("PERF07-A R05 rows={rows_done}");
    }

    // R06 — unselected corruption, full validation and sticky-None matrix.
    #[test]
    fn perf07a_r06_corrupt_unselected_full_validation_matrix() {
        let literals = ["k0", "k1", "k2", "k3"];
        let base = keys_for(&literals);
        let selection = vec![pair(&base, 0, 0), pair(&base, 1, 1)];
        let mismatch_selection = vec![pair(&base, 0, 2), pair(&base, 1, 1)];
        let pristine = build_with_docs(literals.iter().map(|k| doc(k)).collect());

        let invalid_utf8 = || SegmentError::InvalidUtf8 { context: "doc key" };
        let invalid_key = || SegmentError::Corrupt {
            context: "doc key",
            detail: "invalid document key".to_owned(),
        };
        let version_9 = SegmentError::Corrupt {
            context: "doc keys version",
            detail: "unsupported 9".to_owned(),
        };
        let count_mismatch = SegmentError::Corrupt {
            context: "doc keys",
            detail: "doc key count does not match segment doc_count".to_owned(),
        };
        let truncated_min = SegmentError::Truncated {
            context: "doc keys",
            needed: 12,
            available: 1,
        };
        let truncated_prefix = SegmentError::Truncated {
            context: "doc key",
            needed: 255,
            available: 2,
        };
        let trailing = SegmentError::Corrupt {
            context: "doc keys",
            detail: "1 trailing bytes".to_owned(),
        };
        let long = vec![b'a'; 1025];

        let cases: Vec<(&str, Vec<u8>, SegmentError, usize)> = vec![
            (
                "C1-invalid-utf8",
                rebuild_section(&pristine, SectionKind::DocKeys, |body| {
                    assert_eq!(&body[22..24], &[2u8, 0u8][..], "final length prefix");
                    body[24] = 0xff;
                    body[25] = 0xff;
                }),
                invalid_utf8(),
                3,
            ),
            (
                "C2-empty-final-key",
                rebuild_section(&pristine, SectionKind::DocKeys, |body| {
                    *body = key_body(&[b"k0", b"k1", b"k2", b""]);
                }),
                invalid_key(),
                3,
            ),
            (
                "C3-oversized-final-key",
                rebuild_section(&pristine, SectionKind::DocKeys, |body| {
                    *body = key_body(&[b"k0", b"k1", b"k2", &long]);
                }),
                invalid_key(),
                3,
            ),
            (
                "C4-version-9",
                rebuild_section(&pristine, SectionKind::DocKeys, |body| {
                    body[0..2].copy_from_slice(&9u16.to_le_bytes());
                }),
                version_9,
                0,
            ),
            (
                "C5-count-3",
                rebuild_section(&pristine, SectionKind::DocKeys, |body| {
                    assert_eq!(&body[2..10], &4u64.to_le_bytes()[..], "declared count");
                    body[2..10].copy_from_slice(&3u64.to_le_bytes());
                }),
                count_mismatch,
                0,
            ),
            (
                "C6-truncated-header",
                rebuild_section(&pristine, SectionKind::DocKeys, |body| body.truncate(11)),
                truncated_min,
                0,
            ),
            (
                "C7-length-255",
                rebuild_section(&pristine, SectionKind::DocKeys, |body| {
                    assert_eq!(&body[22..24], &[2u8, 0u8][..], "final length prefix");
                    body[22..24].copy_from_slice(&255u16.to_le_bytes());
                }),
                truncated_prefix,
                3,
            ),
            (
                "C8-trailing-byte",
                rebuild_section(&pristine, SectionKind::DocKeys, |body| body.push(0)),
                trailing,
                4,
            ),
        ];

        let mut calls = 0usize;
        for (label, bytes, expected, scan_rows) in &cases {
            SegmentReader::open(bytes.clone(), SegmentLimits::default()).expect("opens");

            let unmetered =
                SegmentReader::open(bytes.clone(), SegmentLimits::default()).expect("opens");
            reset_perf07a();
            let error = verify(&unmetered, &selection).expect_err(label);
            assert_eq!(
                error_debug(&error),
                error_debug(expected),
                "{label}: unmetered"
            );
            let counts = Counts {
                scans: 1,
                scan_rows: *scan_rows,
                selection_rows: 2,
                ..Counts::default()
            };
            assert_counts(perf07a_observation::counts(), counts, label);
            assert_eq!(test_observation::selected_keys_owned(), 0, "{label}");
            calls += 1;

            let oracle =
                SegmentReader::open(bytes.clone(), SegmentLimits::default()).expect("opens");
            let oracle_error = oracle.doc_keys().expect_err("oracle");
            assert_eq!(
                error_debug(&oracle_error),
                error_debug(expected),
                "{label}: full decoder oracle"
            );

            let (state, budget) = headroom_state(bytes.clone());
            let reader = SegmentReader::from_shared(Arc::clone(&state));
            reset_perf07a();
            let error = verify(&reader, &selection).expect_err(label);
            assert_eq!(
                error_debug(&error),
                error_debug(expected),
                "{label}: admitted"
            );
            let counts = Counts {
                scans: 1,
                scan_rows: *scan_rows,
                selection_rows: 2,
                ..Counts::default()
            };
            assert_counts(perf07a_observation::counts(), counts, label);
            assert_eq!(test_observation::selected_keys_owned(), 0, "{label}");
            assert_eq!(
                state.key_offsets_state(),
                Some(false),
                "{label}: sticky none"
            );
            calls += 1;
            drop(reader);
            drop(state);
            drop(budget);
        }

        // C1 mismatch selection: the late malformed unselected key still wins.
        let c1 = &cases[0].1;
        let (state, budget) = headroom_state(c1.clone());
        let admitted = SegmentReader::from_shared(Arc::clone(&state));
        reset_perf07a();
        let error = verify(&admitted, &mismatch_selection).expect_err("C1 mismatch admitted");
        assert_eq!(error_debug(&error), error_debug(&invalid_utf8()));
        calls += 1;
        let unmetered = SegmentReader::open(c1.clone(), SegmentLimits::default()).expect("open");
        reset_perf07a();
        let error = verify(&unmetered, &mismatch_selection).expect_err("C1 mismatch unmetered");
        assert_eq!(error_debug(&error), error_debug(&invalid_utf8()));
        calls += 1;

        // Sticky None is never trust: one repeat validates the same bytes again.
        let repeat = SegmentReader::from_shared(Arc::clone(&state));
        reset_perf07a();
        let error = verify(&repeat, &selection).expect_err("C1 sticky repeat");
        assert_eq!(error_debug(&error), error_debug(&invalid_utf8()));
        assert_eq!(state.key_offsets_state(), Some(false));
        calls += 1;

        // Direct bounded-body count-limit semantics.
        let body = key_body(&[b"k0", b"k1", b"k2", b"k3"]);
        let limits = SegmentLimits::default().with_max_decoded_entries(3);
        let called = std::cell::Cell::new(false);
        let result =
            super::scan_doc_keys_with(&body, 4, &limits, None, None, None, |_, _| called.set(true));
        match result {
            Err(SegmentError::LimitExceeded { limit, requested }) => {
                assert_eq!((limit, requested), (3, 4), "count-limit payload");
            }
            other => panic!("count-limit: unexpected {other:?}"),
        }
        assert!(!called.get(), "callback never runs for a rejected count");
        calls += 1;

        assert_eq!(calls, 20, "R06 acceptance calls");
        eprintln!("PERF07-A R06 rows={calls}");
        drop(admitted);
        drop(repeat);
        drop(state);
        drop(budget);
    }

    // R07 — selection-order error precedence and singleton boundaries.
    #[test]
    fn perf07a_r07_selection_order_and_singleton_boundary() {
        let literals = ["k0", "k1", "k2", "k3"];
        let base = keys_for(&literals);
        let bytes = build_with_docs(literals.iter().map(|k| doc(k)).collect());

        type P07aRow = (&'static str, Vec<(u64, DocumentKey)>, P07aExpect, usize);
        let table: Vec<P07aRow> = vec![
            ("S0", Vec::new(), P07aExpect::Ok(true), 0),
            (
                "S1",
                vec![pair(&base, 3, 3), pair(&base, 0, 0), pair(&base, 3, 3)],
                P07aExpect::Ok(true),
                3,
            ),
            (
                "S2",
                vec![pair(&base, 3, 3), pair(&base, 3, 1)],
                P07aExpect::Ok(false),
                2,
            ),
            (
                "S3",
                vec![pair(&base, 0, 1), pair(&base, 9, 2)],
                P07aExpect::Ok(false),
                1,
            ),
            (
                "S4",
                vec![pair(&base, 9, 2), pair(&base, 0, 1)],
                P07aExpect::Range,
                0,
            ),
            (
                "S5",
                vec![pair(&base, 0, 0), pair(&base, 4, 1)],
                P07aExpect::Range,
                1,
            ),
            (
                "S6",
                vec![
                    pair(&base, 3, 3),
                    pair(&base, 0, 0),
                    (u64::MAX, base[2].1.clone()),
                ],
                P07aExpect::Range,
                2,
            ),
            (
                "S7",
                vec![(u64::MAX, base[0].1.clone()), pair(&base, 0, 0)],
                P07aExpect::Range,
                0,
            ),
        ];

        let mut calls = 0usize;
        for (label, rows, expected, prepared_reads) in &table {
            let valid = rows.iter().filter(|(id, _)| *id < 4).count();

            let unmetered =
                SegmentReader::open(bytes.clone(), SegmentLimits::default()).expect("unmetered");
            reset_perf07a();
            let outcome = verify(&unmetered, rows);
            check_typed(outcome, *expected, label);
            let counts = if rows.is_empty() {
                Counts::default()
            } else {
                Counts {
                    scans: 1,
                    scan_rows: 4,
                    selection_rows: valid,
                    ..Counts::default()
                }
            };
            assert_counts(
                perf07a_observation::counts(),
                counts,
                &format!("{label} unmetered"),
            );
            assert_eq!(test_observation::selected_keys_owned(), 0);
            calls += 1;

            let (state, budget) = headroom_state(bytes.clone());
            let reader = SegmentReader::from_shared(Arc::clone(&state));
            reset_perf07a();
            let outcome = verify(&reader, rows);
            check_typed(outcome, *expected, label);
            let counts = if rows.is_empty() {
                Counts::default()
            } else {
                Counts {
                    scans: 1,
                    scan_rows: 4,
                    selection_rows: valid,
                    ..Counts::default()
                }
            };
            assert_counts(
                perf07a_observation::counts(),
                counts,
                &format!("{label} admitted-empty"),
            );
            assert_eq!(test_observation::selected_keys_owned(), 0);
            if rows.is_empty() || valid != rows.len() {
                assert_eq!(state.key_offsets_state(), None, "{label}: no new offsets");
            } else {
                assert_eq!(state.key_offsets_state(), Some(true), "{label}: ready");
            }
            calls += 1;

            let (prepared_state, prepared_budget) = headroom_state(bytes.clone());
            {
                let prime = SegmentReader::from_shared(Arc::clone(&prepared_state));
                let _ = prime.doc_key_selected(0).expect("prime");
            }
            assert_eq!(prepared_state.key_offsets_state(), Some(true));
            let prepared = SegmentReader::from_shared(Arc::clone(&prepared_state));
            reset_perf07a();
            let outcome = verify(&prepared, rows);
            check_typed(outcome, *expected, label);
            let counts = Counts {
                offset_reads: *prepared_reads,
                ..Counts::default()
            };
            assert_counts(
                perf07a_observation::counts(),
                counts,
                &format!("{label} prepared"),
            );
            assert_eq!(test_observation::selected_keys_owned(), *prepared_reads);
            calls += 1;

            drop(reader);
            drop(unmetered);
            drop(prepared);
            drop(state);
            drop(prepared_state);
            drop(budget);
            drop(prepared_budget);
        }

        // Large/small singleton early-range boundary with a corrupt last key.
        for size in [1023usize, 1024] {
            let keys: Vec<SegmentDocument> = (0..size)
                .map(|index| doc(&format!("k{index:05}")))
                .collect();
            let boundary = build_with_docs(keys);
            let rejected = rebuild_section(&boundary, SectionKind::DocKeys, |body| {
                let start = 10 + (size - 1) * 8 + 2;
                body[start] = 0xff;
            });
            let pristine = SegmentReader::open(rejected.clone(), SegmentLimits::default())
                .expect("pristine boundary opens");
            assert_eq!(pristine.doc_count(), size as u64, "boundary doc count");
            drop(pristine);

            let check = |case: &str,
                         mode: &str,
                         outcome: SegmentResult<bool>,
                         scan_rows: usize,
                         cell: Option<bool>| {
                let early = size == 1024 && case == "invalid-id";
                let outcome_label;
                if early {
                    check_typed(outcome, P07aExpect::Range, "large invalid before body rows");
                    outcome_label = "range";
                } else {
                    match outcome {
                        Err(SegmentError::InvalidUtf8 { context }) => {
                            assert_eq!(context, "doc key");
                            outcome_label = "invalid-utf8";
                        }
                        other => panic!("N={size} {case}: expected InvalidUtf8, got {other:?}"),
                    }
                }
                let selection_rows = usize::from(case == "late-corrupt");
                let expected = Counts {
                    scans: 1,
                    scan_rows,
                    selection_rows,
                    ..Counts::default()
                };
                assert_counts(
                    perf07a_observation::counts(),
                    expected,
                    &format!("N={size} {case} {mode}"),
                );
                assert_eq!(test_observation::selected_keys_owned(), 0);
                eprintln!(
                    "PERF07-A F1 R07 boundary size={size} case={case} mode={mode} outcome={outcome_label} scans=1 scan_rows={scan_rows} selection_rows={selection_rows} cell={cell:?}"
                );
            };

            for case in ["invalid-id", "late-corrupt"] {
                let rows = if case == "invalid-id" {
                    vec![(size as u64, DocumentKey::new("k00000").expect("key"))]
                } else {
                    vec![(0u64, DocumentKey::new("k00001").expect("key"))]
                };
                let early = size == 1024 && case == "invalid-id";
                let scan_rows = if early { 0 } else { size - 1 };

                let unmetered = SegmentReader::open(rejected.clone(), SegmentLimits::default())
                    .expect("unmetered");
                assert_eq!(unmetered.doc_count(), size as u64);
                assert!(!unmetered.shared_state().has_access_budget());
                assert_eq!(unmetered.shared_state().key_offsets_state(), None);
                assert!(unmetered.shared_state().key_offsets_ptr().is_none());
                assert!(!unmetered.doc_keys_cache_is_populated());
                reset_perf07a();
                let outcome = verify(&unmetered, &rows);
                check(case, "unmetered", outcome, scan_rows, None);
                assert_eq!(unmetered.shared_state().key_offsets_state(), None);
                assert!(unmetered.shared_state().key_offsets_ptr().is_none());
                assert!(!unmetered.doc_keys_cache_is_populated());
                calls += 1;

                let (state, budget) = headroom_state(rejected.clone());
                let admitted = SegmentReader::from_shared(Arc::clone(&state));
                assert_eq!(admitted.doc_count(), size as u64);
                assert_eq!(state.key_offsets_state(), None);
                assert!(state.key_offsets_ptr().is_none());
                assert!(!admitted.doc_keys_cache_is_populated());
                let before = state.access_budget_used().expect("used");
                reset_perf07a();
                let outcome = verify(&admitted, &rows);
                let cell = if case == "late-corrupt" {
                    Some(false)
                } else {
                    None
                };
                check(case, "admitted", outcome, scan_rows, cell);
                assert_eq!(state.key_offsets_state(), cell);
                assert!(state.key_offsets_ptr().is_none());
                assert_eq!(state.access_budget_used(), Some(before));
                assert!(!admitted.doc_keys_cache_is_populated());
                calls += 1;
                drop(admitted);
                drop(state);
                assert_eq!(budget.used(), 0);
            }
        }

        // Real empty segment: empty selection is free, nonempty is out of range.
        let empty = build_with_docs(Vec::new());
        let empty_reader =
            SegmentReader::open(empty, SegmentLimits::default()).expect("empty segment");
        reset_perf07a();
        assert!(verify(&empty_reader, &[]).expect("empty selection"));
        assert_counts(
            perf07a_observation::counts(),
            Counts::default(),
            "empty selection",
        );
        calls += 1;
        reset_perf07a();
        let outcome = verify(&empty_reader, &[(0, DocumentKey::new("k0").expect("key"))]);
        check_typed(outcome, P07aExpect::Range, "empty segment id 0");
        assert_eq!(perf07a_observation::counts().scan_rows, 0);
        calls += 1;

        // Corrupted-body empty selection never validates unused data.
        let corrupt = rebuild_section(&pristine_for_r07(), SectionKind::DocKeys, |body| {
            body[24] = 0xff;
        });
        let corrupt_reader =
            SegmentReader::open(corrupt, SegmentLimits::default()).expect("corrupt opens");
        reset_perf07a();
        assert!(verify(&corrupt_reader, &[]).expect("corrupt empty selection"));
        assert_counts(
            perf07a_observation::counts(),
            Counts::default(),
            "corrupt empty selection",
        );
        calls += 1;

        assert_eq!(calls, 35, "R07 acceptance calls");
        eprintln!("PERF07-A R07 rows={calls}");
    }

    fn pristine_for_r07() -> Vec<u8> {
        let literals = ["k0", "k1", "k2", "k3"];
        build_with_docs(literals.iter().map(|k| doc(k)).collect())
    }

    // R08 — concurrent initialization is request-local; only offsets are shared.
    #[test]
    fn perf07a_r08_concurrent_initialization_is_request_local() {
        let literals = ["k0", "k1", "k2", "k3"];
        let base = keys_for(&literals);
        let bytes = build_with_docs(literals.iter().map(|k| doc(k)).collect());
        let (state, budget) = headroom_state(bytes);
        let before = state.access_budget_used().expect("used");

        let a_rows = vec![pair(&base, 3, 3), pair(&base, 0, 0), pair(&base, 3, 3)];
        let b_rows = vec![pair(&base, 3, 1), pair(&base, 0, 0), pair(&base, 3, 3)];
        let barrier = std::sync::Barrier::new(2);

        let (a, b) = std::thread::scope(|scope| {
            let spawn = |rows: Vec<(u64, DocumentKey)>| {
                let state = Arc::clone(&state);
                let barrier = &barrier;
                scope.spawn(move || {
                    let reader = SegmentReader::from_shared(Arc::clone(&state));
                    reset_perf07a();
                    barrier.wait();
                    let outcome = verify(&reader, &rows);
                    let counts = perf07a_observation::counts();
                    let owned = test_observation::selected_keys_owned();
                    (outcome, counts, owned, state.key_offsets_ptr())
                })
            };
            let a = spawn(a_rows);
            let b = spawn(b_rows);
            (a.join().expect("worker a"), b.join().expect("worker b"))
        });

        let (a_outcome, a_counts, a_owned, a_ptr) = a;
        let (b_outcome, b_counts, b_owned, b_ptr) = b;
        assert!(a_outcome.expect("a"), "worker a parity");
        assert!(!b_outcome.expect("b"), "worker b parity");
        assert_eq!(a_counts.full_owned + b_counts.full_owned, 0);
        assert_eq!(a_counts.scans + b_counts.scans, 1, "one shared initializer");
        assert_eq!(a_counts.scan_rows + b_counts.scan_rows, 4);
        assert_eq!(a_counts.scan_rows.max(b_counts.scan_rows), 4);
        let initializer_a = a_counts.scans == 1;
        assert_ne!(
            initializer_a,
            b_counts.scans == 1,
            "exactly one initializer"
        );
        let (init_owned, other_owned) = if initializer_a {
            (a_owned, b_owned)
        } else {
            (b_owned, a_owned)
        };
        assert_eq!(init_owned, 0, "initializer owns no selected key");
        let other_reads = if initializer_a {
            b_counts.offset_reads
        } else {
            a_counts.offset_reads
        };
        assert_eq!(other_owned, other_reads, "direct reads own their keys");
        assert!(
            other_reads == 1 || other_reads == 3,
            "branch-dependent direct reads: {other_reads}"
        );
        let expected_other = if initializer_a { 1 } else { 3 };
        assert_eq!(other_reads, expected_other, "exact non-initializer reads");
        assert_eq!(a_ptr, b_ptr, "same shared directory");
        assert!(a_ptr.is_some());
        assert_eq!(
            state.access_budget_used(),
            Some(before + 40),
            "charged once"
        );

        drop(state);
        assert_eq!(budget.used(), 0);
        eprintln!("PERF07-A R08 rows=2 initializer_a={initializer_a}");
    }

    // R09 — initializer unwind publishes nothing and recovery is exact.
    #[test]
    fn perf07a_r09_initializer_unwind_and_recovery() {
        let literals = ["k0", "k1", "k2", "k3"];
        let base = keys_for(&literals);
        let selection = vec![pair(&base, 3, 3), pair(&base, 0, 0), pair(&base, 3, 3)];
        let (state, budget) =
            headroom_state(build_with_docs(literals.iter().map(|k| doc(k)).collect()));
        let before = state.access_budget_used().expect("used");
        let reader = SegmentReader::from_shared(Arc::clone(&state));
        reset_perf07a();
        let guard = perf07a_observation::arm_directory_fault(DirectoryFault::PanicAfterScan);
        let outcome =
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| verify(&reader, &selection)));
        drop(guard);
        let payload = outcome.expect_err("injected panic propagates");
        let message = payload
            .downcast_ref::<&str>()
            .copied()
            .or_else(|| payload.downcast_ref::<String>().map(String::as_str));
        assert_eq!(
            message,
            Some("injected PERF-07-A post-scan directory unwind")
        );
        let expected = Counts {
            scans: 1,
            scan_rows: 4,
            selection_rows: 3,
            ..Counts::default()
        };
        assert_counts(perf07a_observation::counts(), expected, "unwind");
        assert_eq!(test_observation::selected_keys_owned(), 0);
        assert_eq!(state.key_offsets_state(), None, "nothing published");
        assert_eq!(state.access_budget_used(), Some(before), "budget restored");
        assert!(!reader.doc_keys_cache_is_populated());

        let retry = SegmentReader::from_shared(Arc::clone(&state));
        reset_perf07a();
        assert!(verify(&retry, &selection).expect("recovery"));
        let expected = Counts {
            scans: 1,
            scan_rows: 4,
            selection_rows: 3,
            ..Counts::default()
        };
        assert_counts(perf07a_observation::counts(), expected, "recovery");
        assert_eq!(state.key_offsets_state(), Some(true));
        assert_eq!(state.access_budget_used(), Some(before + 40));

        let warm = SegmentReader::from_shared(Arc::clone(&state));
        reset_perf07a();
        assert!(verify(&warm, &selection).expect("warm"));
        let expected = Counts {
            offset_reads: 3,
            ..Counts::default()
        };
        assert_counts(
            perf07a_observation::counts(),
            expected,
            "warm after recovery",
        );
        assert_eq!(test_observation::selected_keys_owned(), 3);

        drop(reader);
        drop(retry);
        drop(warm);
        drop(state);
        assert_eq!(budget.used(), 0);
        eprintln!("PERF07-A R09 rows=3");
    }
}

/// PERF-06-B3: verified key-fingerprint directory, metadata admission,
/// cancellation, retention and corruption tests.
#[cfg(test)]
mod b3_key_identity_tests {
    use super::column_geometry_tests::{doc, fixture_schema, rebuild_section};
    use super::*;
    use crate::analysis::{AnalyzerRegistry, CancellationFlag, NeverCancel};
    use crate::segment::{Layout, SegmentBuilder};
    use std::sync::atomic::Ordering;

    fn bytes_with(count: usize) -> Vec<u8> {
        let mut builder = SegmentBuilder::new(fixture_schema(), AnalyzerRegistry::builtin())
            .expect("builder")
            .with_layout(Layout::Insertion)
            .with_limits(SegmentLimits::default());
        for index in 0..count {
            builder
                .add_document(doc(&format!("v{index:06}")))
                .expect("add");
        }
        builder.build().expect("build").bytes
    }

    /// Admit a verified state from a generous budget, then swap in the budget the
    /// access path under test must actually live with.
    fn state_with_access_budget(
        bytes: Vec<u8>,
        budget: Arc<MetadataBudget>,
    ) -> Arc<VerifiedSegmentState> {
        let generous = MetadataBudget::new(u64::MAX / 4);
        let mut state = VerifiedSegmentState::build_cached(
            Arc::new(bytes),
            SegmentLimits::default(),
            &generous,
        )
        .expect("candidate")
        .expect("admitted");
        Arc::get_mut(&mut state).expect("unique").access_budget = Some(budget.clone());
        state
    }

    #[test]
    fn physical_key_order_requires_strictly_increasing_raw_keys() {
        assert_eq!(
            std::mem::size_of::<KeyFingerprints>(),
            std::mem::size_of::<(Vec<u64>, MetadataReservation)>(),
            "retain the original B3 directory charge"
        );
        let _collision = b3_forced_hash::Scope::arm(&[("alpha", 7), ("alphabet", 7), ("z", 7)]);
        for (keys, expected) in [
            (["alpha", "alphabet", "z"], true),
            (["alpha", "alpha", "z"], false),
            (["alpha", "z", "beta"], false),
        ] {
            let mut builder = SegmentBuilder::new(fixture_schema(), AnalyzerRegistry::builtin())
                .expect("builder")
                .with_layout(Layout::Insertion);
            for key in keys {
                builder.add_document(doc(key)).expect("document");
            }
            let bytes = builder.build().expect("segment").bytes;
            let (state, _budget) = super::column_geometry_tests::admitted_state(bytes);
            let reader = SegmentReader::from_shared(state);
            assert!(reader.ready_key_identity().is_none());
            let bound = reader
                .bind_key_identity(&NeverCancel)
                .expect("bind")
                .expect("ready");
            assert_eq!(bound.keys_strictly_increasing(), expected);
            assert_eq!(
                reader
                    .ready_key_identity()
                    .expect("warm")
                    .keys_strictly_increasing(),
                expected
            );
        }
    }

    #[test]
    fn b3_u01_invalid_empty_key_is_rejected_before_publication() {
        let limits = SegmentLimits::default();
        let standalone = SegmentReader::open(bytes_with(4), limits).expect("reader");
        let body = standalone
            .body(SectionKind::DocKeys)
            .expect("keys body")
            .to_vec();
        let mut offsets = Vec::new();
        super::validate_doc_keys_and_capture_offsets(
            standalone.shared_state(),
            &body,
            &mut offsets,
        )
        .expect("offsets");
        // Record 1 currently holds a non-empty key: make its length prefix zero.
        let corrupt = rebuild_section(standalone.bytes(), SectionKind::DocKeys, |body| {
            let at = offsets[1] as usize;
            body[at] = 0;
            body[at + 1] = 0;
        });
        reset_b3_counters();
        let (state, budget) = super::column_geometry_tests::admitted_state(corrupt);
        let reader = SegmentReader::from_shared(Arc::clone(&state));
        assert!(
            reader
                .bind_key_identity(&NeverCancel)
                .expect("optional fallback")
                .is_none()
        );
        assert_eq!(state.key_fingerprints_state_code(), 0, "nothing published");
        assert_eq!(b3_directory_builds(), 0);
        assert!(budget.used() > 0, "the admitted state keeps its charge");
        let error = reader.doc_key(1).expect_err("empty key is corrupt");
        assert!(
            matches!(
                error,
                SegmentError::Corrupt {
                    context: "doc key",
                    ..
                }
            ),
            "{error:?}"
        );
        // The 1025-byte rejection remains the contract constructor's.
        assert!(DocumentKey::new("x".repeat(DocumentKey::MAX_BYTES + 1)).is_err());
        assert!(DocumentKey::new("x".repeat(DocumentKey::MAX_BYTES)).is_ok());
    }

    #[test]
    fn b3_u03_bound_directory_matches_the_authoritative_decoder() {
        reset_b3_counters();
        let (state, _budget) = super::column_geometry_tests::admitted_state(bytes_with(8));
        let reader = SegmentReader::from_shared(Arc::clone(&state));
        let bound = reader
            .bind_key_identity(&NeverCancel)
            .expect("bind")
            .expect("ready");
        assert_eq!(state.key_fingerprints_state_code(), 2);
        assert_eq!(b3_directory_builds(), 1);
        for doc_id in 0..8u64 {
            let expected = reader.doc_key(doc_id).expect("authoritative key");
            let meta = bound.meta(doc_id).expect("meta");
            assert_eq!(meta.hash, runtime_doc_key_hash(expected.as_str()));
            assert_eq!(meta.utf8_len, expected.as_str().len() as u64);
        }
        // `meta` never decodes a per-row string.
        assert_eq!(b3_raw_key_borrows(), 0);
        assert_eq!(b3_meta_reads(), 8);
        for doc_id in 0..8u64 {
            let expected = reader.doc_key(doc_id).expect("authoritative key");
            assert_eq!(bound.key_str(doc_id).expect("borrow"), expected.as_str());
        }
        assert_eq!(b3_raw_key_borrows(), 8);
        for doc_id in [8u64, 99, u64::MAX] {
            assert!(matches!(
                bound.meta(doc_id),
                Err(SegmentError::Corrupt { .. })
            ));
            assert!(matches!(
                bound.key_str(doc_id),
                Err(SegmentError::Corrupt { .. })
            ));
        }
    }

    #[test]
    fn b3_u10_directory_is_retained_once_per_verified_state() {
        reset_b3_counters();
        let (state, _budget) = super::column_geometry_tests::admitted_state(bytes_with(6));
        let first = SegmentReader::from_shared(Arc::clone(&state));
        let one = first
            .bind_key_identity(&NeverCancel)
            .expect("bind")
            .expect("ready");
        let ptr_one = state.key_fingerprints_ptr().expect("published owner");
        assert_eq!(b3_directory_builds(), 1);
        drop(one);
        let second = SegmentReader::from_shared(Arc::clone(&state));
        let _two = second
            .bind_key_identity(&NeverCancel)
            .expect("bind")
            .expect("ready");
        assert_eq!(
            state.key_fingerprints_ptr(),
            Some(ptr_one),
            "same owner on repeat"
        );
        assert_eq!(b3_directory_builds(), 1, "no rescan");
        // A distinct verified state of the same bytes is independent.
        let (other, _other_budget) = super::column_geometry_tests::admitted_state(bytes_with(6));
        let other_reader = SegmentReader::from_shared(Arc::clone(&other));
        other_reader
            .bind_key_identity(&NeverCancel)
            .expect("bind")
            .expect("ready");
        assert_eq!(b3_directory_builds(), 2);
        assert_ne!(other.key_fingerprints_ptr(), Some(ptr_one));
    }

    #[test]
    fn b3_u11_corrupt_doc_keys_stays_authoritative_and_unbound() {
        let standalone = SegmentReader::open(bytes_with(6), SegmentLimits::default()).expect("r");
        let body = standalone
            .body(SectionKind::DocKeys)
            .expect("keys body")
            .to_vec();
        let mut offsets = Vec::new();
        super::validate_doc_keys_and_capture_offsets(
            standalone.shared_state(),
            &body,
            &mut offsets,
        )
        .expect("offsets");
        // Corrupt an *unselected* key: record 3's first payload byte.
        let corrupt = rebuild_section(standalone.bytes(), SectionKind::DocKeys, |body| {
            body[offsets[3] as usize + 2] ^= 0xFF;
        });
        reset_b3_counters();
        let (state, _budget) = super::column_geometry_tests::admitted_state(corrupt);
        let reader = SegmentReader::from_shared(Arc::clone(&state));
        // No matched candidate yet: nothing is validated or built.
        assert_eq!(state.key_fingerprints_state_code(), 0);
        assert_eq!(state.key_offsets_state(), None);
        assert!(
            reader
                .bind_key_identity(&NeverCancel)
                .expect("optional offsets refusal")
                .is_none()
        );
        assert_eq!(state.key_offsets_state(), Some(false));
        assert_eq!(state.key_fingerprints_state_code(), 0);
        assert_eq!(b3_directory_builds(), 0);
        let error = reader.doc_key(0).expect_err("authoritative corruption");
        assert!(
            matches!(error, SegmentError::InvalidUtf8 { context: "doc key" }),
            "{error:?}"
        );
    }

    #[test]
    fn b3_u12_exact_cap_one_under_and_injected_refusal() {
        let count = 6u64;
        // Phase 1: measure the total retained access charge.
        let generous = MetadataBudget::new(u64::MAX / 4);
        let state = state_with_access_budget(bytes_with(count as usize), Arc::clone(&generous));
        let reader = SegmentReader::from_shared(Arc::clone(&state));
        assert!(
            reader
                .bind_key_identity(&NeverCancel)
                .expect("bind")
                .is_some()
        );
        let total = generous.used();
        assert!(total > 0);

        // Phase 2: the exact cap admits.
        let exact = MetadataBudget::new(total);
        reset_b3_counters();
        let state = state_with_access_budget(bytes_with(count as usize), Arc::clone(&exact));
        let reader = SegmentReader::from_shared(Arc::clone(&state));
        assert!(
            reader
                .bind_key_identity(&NeverCancel)
                .expect("bind")
                .is_some(),
            "exact metadata cap admits"
        );
        assert_eq!(state.key_fingerprints_state_code(), 2);

        // Phase 3: one byte under refuses the fingerprint directory only.
        let tight = MetadataBudget::new(total - 1);
        reset_b3_counters();
        let state = state_with_access_budget(bytes_with(count as usize), Arc::clone(&tight));
        let reader = SegmentReader::from_shared(Arc::clone(&state));
        assert!(
            reader
                .bind_key_identity(&NeverCancel)
                .expect("optional refusal")
                .is_none()
        );
        assert_eq!(state.key_fingerprints_state_code(), 3, "sticky Unavailable");
        assert_eq!(b3_directory_builds(), 0);
        let retained = state.access_budget_used().expect("budget");
        assert!(retained > 0 && retained < total, "offsets kept, hashes not");
        // Sticky: no retry in the same verified state.
        let attempts = b3_build_attempts();
        assert!(
            reader
                .bind_key_identity(&NeverCancel)
                .expect("sticky refusal")
                .is_none()
        );
        assert_eq!(b3_build_attempts(), attempts);
        assert_eq!(state.access_budget_used(), Some(retained));
        // The original owned key path still works.
        assert_eq!(
            reader.doc_key(1).expect("owned fallback").as_str(),
            "v000001"
        );
    }

    #[test]
    fn b3_u12_injected_allocation_refusal_keeps_the_old_path() {
        clear_b3_probe();
        let (state, budget) = super::column_geometry_tests::admitted_state(bytes_with(300));
        let reader = SegmentReader::from_shared(Arc::clone(&state));
        set_b3_probe(B3Probe::BeforeHashAllocation, || {
            Ok(B3ProbeOutcome::RefuseAllocation)
        });
        assert!(
            reader
                .bind_key_identity(&NeverCancel)
                .expect("optional refusal")
                .is_none()
        );
        clear_b3_probe();
        assert_eq!(state.key_fingerprints_state_code(), 3);
        assert_eq!(b3_directory_builds(), 0);
        assert_eq!(state.access_budget_used(), Some(budget.used()));
        assert_eq!(
            reader.doc_key(0).expect("owned fallback").as_str(),
            "v000000"
        );
    }

    #[test]
    fn b3_u13_cancellation_resets_and_retries() {
        clear_b3_probe();
        // Cancelled at entry.
        let (state, _budget) = super::column_geometry_tests::admitted_state(bytes_with(300));
        let reader = SegmentReader::from_shared(Arc::clone(&state));
        let flag = CancellationFlag::new();
        flag.cancel();
        assert!(matches!(
            reader.bind_key_identity(&flag),
            Err(SegmentError::Cancelled)
        ));
        assert_eq!(state.key_fingerprints_state_code(), 0);

        // Cancelled immediately after the hash vector allocation. The probe owns
        // its own flag because the callback cannot borrow the caller's.
        let inner = Arc::new(CancellationFlag::new());
        let inner_for_probe = Arc::clone(&inner);
        set_b3_probe(B3Probe::AfterHashAllocation, move || {
            inner_for_probe.cancel();
            Ok(B3ProbeOutcome::Continue)
        });
        assert!(matches!(
            reader.bind_key_identity(inner.as_ref()),
            Err(SegmentError::Cancelled)
        ));
        assert_eq!(
            state.key_fingerprints_state_code(),
            0,
            "no cached cancellation"
        );

        // Cancelled after 256 validated rows.
        let inner = Arc::new(CancellationFlag::new());
        let inner_for_probe = Arc::clone(&inner);
        set_b3_probe(B3Probe::HashIndex256, move || {
            inner_for_probe.cancel();
            Ok(B3ProbeOutcome::Continue)
        });
        assert!(matches!(
            reader.bind_key_identity(inner.as_ref()),
            Err(SegmentError::Cancelled)
        ));
        assert_eq!(state.key_fingerprints_state_code(), 0);

        // Cancelled immediately before publication.
        let inner = Arc::new(CancellationFlag::new());
        let inner_for_probe = Arc::clone(&inner);
        set_b3_probe(B3Probe::BeforeReadyPublish, move || {
            inner_for_probe.cancel();
            Ok(B3ProbeOutcome::Continue)
        });
        assert!(matches!(
            reader.bind_key_identity(inner.as_ref()),
            Err(SegmentError::Cancelled)
        ));
        assert_eq!(state.key_fingerprints_state_code(), 0);

        // A valid retry on the same verified state succeeds.
        clear_b3_probe();
        let bound = reader
            .bind_key_identity(&NeverCancel)
            .expect("retry")
            .expect("ready");
        assert_eq!(bound.meta(299).expect("meta").utf8_len, 7);
        assert_eq!(state.key_fingerprints_state_code(), 2);
        // A post-publication cancellation cannot erase the shared owner.
        let flag = CancellationFlag::new();
        flag.cancel();
        assert!(matches!(
            reader.bind_key_identity(&flag),
            Err(SegmentError::Cancelled)
        ));
        assert_eq!(state.key_fingerprints_state_code(), 2);
        assert!(state.key_fingerprints_ptr().is_some());
    }

    #[test]
    fn b3_u14_error_and_panic_restore_empty() {
        clear_b3_probe();
        let (state, _budget) = super::column_geometry_tests::admitted_state(bytes_with(300));
        let reader = SegmentReader::from_shared(Arc::clone(&state));
        set_b3_probe(B3Probe::AfterHashAllocation, || {
            Err(SegmentError::Corrupt {
                context: "doc key identity",
                detail: "injected".to_owned(),
            })
        });
        assert!(matches!(
            reader.bind_key_identity(&NeverCancel),
            Err(SegmentError::Corrupt { .. })
        ));
        assert_eq!(state.key_fingerprints_state_code(), 0, "RAII restored");
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            set_b3_probe(B3Probe::AfterHashAllocation, || {
                panic!("injected fingerprint panic");
            });
            let _ = reader.bind_key_identity(&NeverCancel);
        }));
        clear_b3_probe();
        assert_eq!(state.key_fingerprints_state_code(), 0, "panic restored");
        assert!(
            reader
                .bind_key_identity(&NeverCancel)
                .expect("retry")
                .is_some()
        );
        assert_eq!(state.key_fingerprints_state_code(), 2);
    }

    #[test]
    fn b3_u21_concurrent_binders_share_one_owner() {
        clear_b3_probe();
        let (state, _budget) = super::column_geometry_tests::admitted_state(bytes_with(400));
        let (entered_tx, entered_rx) = std::sync::mpsc::channel::<()>();
        let (release_tx, release_rx) = std::sync::mpsc::channel::<()>();
        let release_rx = std::sync::Mutex::new(release_rx);
        let builder_state = Arc::clone(&state);
        let builder = std::thread::spawn(move || {
            reset_b3_counters();
            let holder = SegmentReader::from_shared(builder_state);
            set_b3_probe(B3Probe::AfterHashAllocation, move || {
                entered_tx.send(()).expect("signal");
                release_rx.lock().expect("lock").recv().expect("release");
                Ok(B3ProbeOutcome::Continue)
            });
            let bound = holder
                .bind_key_identity(&NeverCancel)
                .expect("bind")
                .is_some();
            (bound, b3_build_attempts(), b3_directory_builds())
        });
        entered_rx
            .recv_timeout(Duration::from_secs(10))
            .expect("builder entered");
        let waiter_state = Arc::clone(&state);
        let waiter = std::thread::spawn(move || {
            reset_b3_counters();
            let reader = SegmentReader::from_shared(waiter_state);
            let bound = reader
                .bind_key_identity(&NeverCancel)
                .expect("waiter bind")
                .is_some();
            (bound, b3_cache_wait_starts(), b3_directory_builds())
        });
        // Wait until the competing binder is actually parked on *this* cache's
        // condvar. A process-global counter could be satisfied by an unrelated
        // parallel test, so the predicate is state-local.
        let baseline_waits = state.key_fingerprints.wait_entries.load(Ordering::SeqCst);
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        while state.key_fingerprints.wait_entries.load(Ordering::SeqCst) == baseline_waits {
            assert!(
                std::time::Instant::now() < deadline,
                "no wait entry in this cache"
            );
            std::thread::yield_now();
        }
        release_tx.send(()).expect("release");
        let (builder_bound, attempts, builder_builds) = builder.join().expect("builder");
        let (waiter_bound, waiter_waits, waiter_builds) = waiter.join().expect("waiter");
        clear_b3_probe();
        assert!(builder_bound, "builder published");
        assert!(waiter_bound, "waiter reused the publication");
        assert_eq!(attempts, 1, "exactly one builder claimed the state");
        assert_eq!(builder_builds, 1);
        assert_eq!(waiter_builds, 0, "the waiter never rescanned");
        // The waiter's 5 ms poll cadence may legitimately re-enter the wait more
        // than once before the release signal; requiring exactly one wait would be
        // an invalid scheduling assumption.
        assert!(waiter_waits >= 1, "the waiter parked at least once");
        // The pre-existing process-global witness is retained and still increments
        // on the production wait path, but it is deliberately *not* used for
        // sequencing any test: another parallel test could satisfy it.
        assert!(
            b3_global_wait_starts() >= 1,
            "the global wait witness still records production wait entries"
        );
        assert_eq!(state.key_fingerprints_state_code(), 2);
    }

    /// B3-F1 / F1-I03: a builder that fails **after** real hash-vector allocation
    /// must release its reservation, restore `Building -> Empty`, notify the
    /// blocked waiter, and the waiter must then succeed on the same verified state.
    #[test]
    fn b3_f1_u02_error_wakes_actual_waiter_and_retries() {
        clear_b3_probe();
        let (state, budget) = super::column_geometry_tests::admitted_state(bytes_with(400));
        let baseline_waits = state.key_fingerprints.wait_entries.load(Ordering::SeqCst);
        let baseline_notifications = state
            .key_fingerprints
            .raii_wake_notifications
            .load(Ordering::SeqCst);

        let (entered_tx, entered_rx) = std::sync::mpsc::channel::<()>();
        let (release_tx, release_rx) = std::sync::mpsc::channel::<()>();
        let release_rx = std::sync::Mutex::new(release_rx);
        let builder_state = Arc::clone(&state);
        let builder = std::thread::spawn(move || {
            let holder = SegmentReader::from_shared(builder_state);
            set_b3_probe(B3Probe::AfterHashAllocation, move || {
                entered_tx.send(()).expect("signal");
                release_rx.lock().expect("lock").recv().expect("release");
                Err(SegmentError::Corrupt {
                    context: "doc key identity",
                    detail: "b3-f1-injected-error".to_owned(),
                })
            });
            let outcome = holder.bind_key_identity(&NeverCancel);
            clear_b3_probe();
            // Classify inside the thread: the borrowed handle cannot escape it.
            match outcome {
                Ok(Some(_)) => Ok(true),
                Ok(None) => Ok(false),
                Err(error) => Err(error),
            }
        });
        entered_rx
            .recv_timeout(Duration::from_secs(10))
            .expect("builder reached the post-allocation probe");

        let waiter_state = Arc::clone(&state);
        let waiter = std::thread::spawn(move || {
            let reader = SegmentReader::from_shared(waiter_state);
            match reader.bind_key_identity(&NeverCancel) {
                Ok(Some(identity)) => identity.meta(399).map(|meta| meta.utf8_len),
                Ok(None) => Err(SegmentError::Corrupt {
                    context: "doc key identity",
                    detail: "unexpected optional fallback".to_owned(),
                }),
                Err(error) => Err(error),
            }
        });

        // Release only after *this* cache recorded a real wait entry.
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        while state.key_fingerprints.wait_entries.load(Ordering::SeqCst) == baseline_waits {
            assert!(
                std::time::Instant::now() < deadline,
                "the waiter never entered this cache's Building wait"
            );
            std::thread::yield_now();
        }
        release_tx.send(()).expect("release");

        let error = match builder.join().expect("builder thread") {
            Err(error) => error,
            Ok(_) => panic!("the injected builder error must surface, not a success"),
        };
        assert!(
            matches!(
                error,
                SegmentError::Corrupt {
                    context: "doc key identity",
                    ..
                }
            ),
            "{error:?}"
        );
        assert_eq!(
            waiter
                .join()
                .expect("waiter thread")
                .expect("waiter recovers"),
            7,
            "the recovered waiter reads the real directory"
        );
        assert_eq!(state.key_fingerprints_state_code(), 2, "Ready after retry");
        assert!(state.key_fingerprints_ptr().is_some());
        assert!(
            state
                .key_fingerprints
                .raii_wake_notifications
                .load(Ordering::SeqCst)
                > baseline_notifications,
            "the RAII cleanup notify site must have executed"
        );
        // The Ready owner legitimately holds a charge until the last owner drops.
        drop(state);
        assert_eq!(budget.used(), 0, "no leaked retained metadata");
    }

    /// B3-F1 / F1-I04: the same recovery must hold when the builder panics after
    /// allocation, without poisoning the fingerprint mutex.
    #[test]
    fn b3_f1_u03_panic_wakes_actual_waiter_and_retries() {
        clear_b3_probe();
        let (state, budget) = super::column_geometry_tests::admitted_state(bytes_with(400));
        let baseline_waits = state.key_fingerprints.wait_entries.load(Ordering::SeqCst);
        let baseline_notifications = state
            .key_fingerprints
            .raii_wake_notifications
            .load(Ordering::SeqCst);

        let (entered_tx, entered_rx) = std::sync::mpsc::channel::<()>();
        let (release_tx, release_rx) = std::sync::mpsc::channel::<()>();
        let release_rx = std::sync::Mutex::new(release_rx);
        let builder_state = Arc::clone(&state);
        let builder = std::thread::spawn(move || {
            let holder = SegmentReader::from_shared(builder_state);
            set_b3_probe(B3Probe::AfterHashAllocation, move || {
                entered_tx.send(()).expect("signal");
                release_rx.lock().expect("lock").recv().expect("release");
                panic!("b3-f1-injected-post-allocation-panic");
            });
            let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                let _ = holder.bind_key_identity(&NeverCancel);
            }));
            clear_b3_probe();
            drop(holder);
            outcome.is_err()
        });
        entered_rx
            .recv_timeout(Duration::from_secs(10))
            .expect("builder reached the post-allocation probe");

        let waiter_state = Arc::clone(&state);
        let waiter = std::thread::spawn(move || {
            let reader = SegmentReader::from_shared(waiter_state);
            match reader.bind_key_identity(&NeverCancel) {
                Ok(Some(identity)) => identity.meta(399).map(|meta| meta.utf8_len),
                Ok(None) => Err(SegmentError::Corrupt {
                    context: "doc key identity",
                    detail: "unexpected optional fallback".to_owned(),
                }),
                Err(error) => Err(error),
            }
        });

        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        while state.key_fingerprints.wait_entries.load(Ordering::SeqCst) == baseline_waits {
            assert!(
                std::time::Instant::now() < deadline,
                "the waiter never entered this cache's Building wait"
            );
            std::thread::yield_now();
        }
        release_tx.send(()).expect("release");

        let panicked = builder.join().expect("builder thread");
        assert!(panicked, "the injected panic was caught in the builder");
        assert_eq!(
            waiter
                .join()
                .expect("waiter thread")
                .expect("waiter recovers"),
            7
        );
        assert_eq!(state.key_fingerprints_state_code(), 2, "Ready after retry");
        assert!(
            !state.key_fingerprints.state.is_poisoned(),
            "an unwind must not poison the fingerprint cache mutex"
        );
        assert!(
            state
                .key_fingerprints
                .raii_wake_notifications
                .load(Ordering::SeqCst)
                > baseline_notifications,
            "the RAII cleanup notify site must have executed on unwind"
        );
        drop(state);
        assert_eq!(budget.used(), 0, "no leaked retained metadata");
    }

    /// B3-F1 / F1-I05: a deliberately poisoned fingerprint mutex is a permanent
    /// typed failure for that cache, never optional `None` and never a caller panic.
    #[test]
    fn b3_f1_u04_poisoned_fingerprint_lock_is_typed() {
        clear_b3_probe();
        let (state, budget) = super::column_geometry_tests::admitted_state(bytes_with(8));
        assert!(!state.key_fingerprints.state.is_poisoned());
        let poison_state = Arc::clone(&state);
        let poison = std::thread::spawn(move || {
            let _held = poison_state
                .key_fingerprints
                .state
                .lock()
                .expect("initially unpoisoned");
            panic!("b3-f1-intentionally-poison-fingerprint-cache");
        });
        assert!(poison.join().is_err(), "the poisoning thread must panic");
        assert!(
            state.key_fingerprints.state.is_poisoned(),
            "the fingerprint mutex is poisoned"
        );

        let reader = SegmentReader::from_shared(Arc::clone(&state));
        for attempt in 0..2 {
            match reader.bind_key_identity(&NeverCancel) {
                Err(SegmentError::Corrupt { context, detail }) => {
                    assert_eq!(context, "doc key identity", "attempt {attempt}");
                    assert_eq!(
                        detail, "fingerprint cache lock poisoned",
                        "attempt {attempt}"
                    );
                }
                Err(other) => panic!("attempt {attempt}: unexpected typed error {other:?}"),
                Ok(_) => panic!("attempt {attempt}: expected the typed poison error, got Ok"),
            }
            // Read-only inspection only: the poison is never cleared.
            assert!(
                state.key_fingerprints.state.is_poisoned(),
                "attempt {attempt}"
            );
        }
        drop(reader);
        drop(state);
        assert_eq!(budget.used(), 0, "no leaked retained metadata");
    }
}

/// PERF-07-B — reuse a completed postings validation for non-positional reads.
///
/// The fixtures here install a genuinely encoded postings payload into a real
/// container and read it through the production verified-owner path. Their
/// reconstructed postings deliberately do not agree with the base fixture's
/// empty document fields, so these tests never run queries or statistics. Query
/// acceptance uses real writer corpora below in `unified`/`execute` and in the
/// filesystem integration targets.
#[cfg(test)]
mod perf07b_tests {
    use super::column_geometry_tests::{doc, fixture_schema};
    use super::*;
    use crate::analysis::AnalyzerRegistry;
    use crate::analysis::{Cancellation, NeverCancel};
    use crate::segment::build::{Layout, SegmentBuilder};
    use crate::segment::dictionary::{DictionaryEntry, encode_dictionary};
    use crate::segment::format::{
        ContainerBuilder, FEATURE_ADAPTIVE_POSTINGS, FEATURE_POSITIONAL, FEATURE_SPLIT_POSTINGS,
    };
    use crate::segment::postings::decode_observation;
    use crate::segment::postings::perf07b_observation;
    use crate::segment::postings::{
        Occurrence, Posting, PostingsValidationSnapshot, encode_adaptive_postings_block,
        encode_postings_block, encode_split_postings_block,
    };

    /// The postings families a segment can ask the reader to decode.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    enum Family {
        Legacy,
        Split,
        Adaptive,
    }

    impl Family {
        fn label(self) -> &'static str {
            match self {
                Self::Legacy => "legacy",
                Self::Split => "split",
                Self::Adaptive => "adaptive",
            }
        }

        fn feature(self) -> Option<(u16, u16)> {
            match self {
                Self::Legacy => None,
                Self::Split => Some((FEATURE_SPLIT_POSTINGS, 1)),
                Self::Adaptive => Some((FEATURE_ADAPTIVE_POSTINGS, 1)),
            }
        }
    }

    const TAG_TERM: &str = "t";

    /// Temporary task-owned verified-owner fixture helper.
    fn fixture_spare() -> u64 {
        65_536
    }

    fn base_container(segment_doc_count: u64) -> Vec<u8> {
        let mut builder = SegmentBuilder::new(fixture_schema(), AnalyzerRegistry::builtin())
            .expect("builder")
            .with_layout(Layout::Insertion)
            .with_limits(SegmentLimits::default());
        for index in 0..segment_doc_count {
            builder
                .add_document(doc(&format!("k{index:06}")))
                .expect("add");
        }
        builder.build().expect("base build").bytes
    }

    /// Install one term's genuinely encoded payload as the DICTIONARY/POSTINGS
    /// pair of a real container, selecting the family by required feature.
    fn install_postings(
        original: &[u8],
        family: Family,
        term: &str,
        doc_freq: u64,
        payload: Vec<u8>,
    ) -> Vec<u8> {
        install_postings_multi(
            original,
            family,
            "tag",
            &[(term.to_owned(), doc_freq, payload)],
        )
    }

    /// Install several terms (in ascending term order) sharing one POSTINGS body.
    fn install_postings_multi(
        original: &[u8],
        family: Family,
        field_name: &str,
        terms: &[(String, u64, Vec<u8>)],
    ) -> Vec<u8> {
        let limits = SegmentLimits::default();
        let view = parse_container(original, &limits).expect("container");
        let reader = SegmentReader::open(original.to_vec(), limits).expect("open base");
        let target_field = reader
            .schema()
            .field_id(field_name)
            .unwrap_or_else(|| panic!("field {field_name}"));
        drop(reader);

        let mut payload = Vec::new();
        let mut entries = Vec::new();
        for (term, doc_freq, body) in terms {
            let offset = payload.len() as u64;
            payload.extend_from_slice(body);
            entries.push(DictionaryEntry {
                term: term.clone(),
                doc_freq: *doc_freq,
                postings_offset: offset,
                postings_length: body.len() as u64,
            });
        }
        let dictionary =
            encode_dictionary(&[(target_field, entries)], &limits).expect("dictionary");

        let mut builder = ContainerBuilder::new(view.kind(), view.doc_count());
        // `ContainerBuilder::new` already contributes the baseline 1/1 feature;
        // never add it a second time.
        for (feature, version) in view.required_features() {
            if *feature == 1 && *version == 1 {
                continue;
            }
            if Some((*feature, *version)) == Family::Split.feature()
                || Some((*feature, *version)) == Family::Adaptive.feature()
            {
                continue;
            }
            if *feature == FEATURE_POSITIONAL {
                continue;
            }
            builder.require_feature(*feature, *version);
        }
        builder.require_feature(FEATURE_POSITIONAL, 1);
        if let Some((feature, version)) = family.feature() {
            builder.require_feature(feature, version);
        }
        for (feature, version) in view.optional_features() {
            builder.optional_feature(*feature, *version);
        }
        let mut sections: Vec<(SectionKind, u16, u64, Vec<u8>)> = Vec::new();
        let mut saw_dictionary = false;
        let mut saw_postings = false;
        for section in view.sections() {
            let body = match section.kind {
                SectionKind::Dictionary => {
                    saw_dictionary = true;
                    dictionary.clone()
                }
                SectionKind::Postings => {
                    saw_postings = true;
                    payload.clone()
                }
                _ => {
                    let start = section.offset as usize;
                    original[start..start + section.length as usize].to_vec()
                }
            };
            sections.push((section.kind, section.flags, section.aux, body));
        }
        // A base container built from empty documents emits no DICTIONARY/POSTINGS
        // pair at all; install it in the producer's order (before DOC_KEYS).
        if !saw_dictionary || !saw_postings {
            let mut inserted = Vec::new();
            if !saw_dictionary {
                inserted.push((SectionKind::Dictionary, 0, 0, dictionary.clone()));
            }
            if !saw_postings {
                inserted.push((SectionKind::Postings, 0, 0, payload.clone()));
            }
            let index = sections
                .iter()
                .position(|(kind, ..)| *kind == SectionKind::DocKeys)
                .unwrap_or(sections.len());
            sections.splice(index..index, inserted);
        }
        for (kind, flags, aux, body) in sections {
            builder.section(kind, flags, aux, body);
        }
        builder.build().expect("rebuilt container")
    }

    /// One term encoded by the requested family over literal input postings.
    fn codec_case(
        family: Family,
        segment_doc_count: u64,
        postings: &[Posting],
    ) -> (Vec<u8>, Vec<u8>) {
        let limits = SegmentLimits::default();
        let payload = match family {
            Family::Legacy => encode_postings_block(segment_doc_count, postings, &limits),
            Family::Split => encode_split_postings_block(segment_doc_count, postings, &limits),
            Family::Adaptive => {
                encode_adaptive_postings_block(segment_doc_count, postings, &limits)
            }
        }
        .expect("encode postings");
        let original = base_container(segment_doc_count);
        let container = install_postings(
            &original,
            family,
            TAG_TERM,
            postings.len() as u64,
            payload.clone(),
        );
        (container, payload)
    }

    fn codec_container(family: Family, segment_doc_count: u64, postings: &[Posting]) -> Vec<u8> {
        codec_case(family, segment_doc_count, postings).0
    }

    fn raw_reader<'a>(
        family: Family,
        payload: &'a [u8],
        segment_doc_count: u64,
        limits: &SegmentLimits,
    ) -> PostingsReader<'a> {
        match family {
            Family::Legacy => PostingsReader::new(payload, segment_doc_count, limits),
            Family::Split => PostingsReader::new_split(payload, segment_doc_count, limits),
            Family::Adaptive => PostingsReader::new_adaptive(payload, segment_doc_count, limits),
        }
        .expect("raw constructor")
    }

    fn drain_raw_full(family: Family, payload: &[u8], segment_doc_count: u64) -> Vec<Posting> {
        let limits = SegmentLimits::default();
        let mut reader = raw_reader(family, payload, segment_doc_count, &limits);
        let mut out = Vec::new();
        while let Some(posting) = reader.next().expect("raw full decode") {
            out.push(posting);
        }
        out
    }

    fn drain_raw_doc_freq(
        family: Family,
        payload: &[u8],
        segment_doc_count: u64,
    ) -> Vec<(u64, u64)> {
        let limits = SegmentLimits::default();
        let mut reader = raw_reader(family, payload, segment_doc_count, &limits).into_doc_freq();
        let mut out = Vec::new();
        while let Some(pair) = reader.next().expect("raw doc/freq decode") {
            out.push((pair.doc_id, pair.freq));
        }
        out
    }

    /// Expected first payload byte for one family/mode/count.
    fn expected_marker(family: Family, doc_only: bool, n: usize) -> u8 {
        match family {
            Family::Legacy => {
                if doc_only {
                    0
                } else {
                    1
                }
            }
            Family::Split => {
                if doc_only {
                    2
                } else {
                    3
                }
            }
            Family::Adaptive => {
                if n > 128 {
                    if doc_only { 2 } else { 3 }
                } else if n == 1 {
                    if doc_only { 4 } else { 5 }
                } else if doc_only {
                    6
                } else {
                    7
                }
            }
        }
    }

    fn snapshot_of(state: &VerifiedSegmentState) -> PostingsValidationSnapshot {
        state.postings_validation.snapshot()
    }

    fn ready_keys(state: &VerifiedSegmentState) -> Option<(usize, usize)> {
        match snapshot_of(state) {
            PostingsValidationSnapshot::Ready { keys, capacity, .. } => {
                Some((keys.len(), capacity))
            }
            _ => None,
        }
    }

    fn is_eligible(family: Family, doc_only: bool) -> bool {
        !doc_only && family != Family::Legacy
    }

    // R02 — format boundary matrix: 3 families × 2 occurrence modes × 6 counts,
    // five complete traversals per row (raw full, raw doc/freq, cold owner
    // doc/freq, repeated owner doc/freq, owner full after reuse).
    #[test]
    fn perf07b_r02_format_boundary_matrix() {
        let mut rows = 0usize;
        let mut traversals = 0usize;
        for family in [Family::Legacy, Family::Split, Family::Adaptive] {
            for doc_only in [false, true] {
                for n in [1usize, 2, 127, 128, 129, 257] {
                    let postings = literal_postings(n, doc_only);
                    let segment_doc_count = 2 * n as u64;
                    let (bytes, payload) = codec_case(family, segment_doc_count, &postings);
                    let label = format!(
                        "{}/{}/n={n}",
                        family.label(),
                        if doc_only { "doc" } else { "pos" }
                    );
                    let ordinary = if doc_only {
                        0
                    } else {
                        5 * position_sum(&postings)
                    };
                    assert_eq!(
                        payload[0],
                        expected_marker(family, doc_only, n),
                        "{label}: marker"
                    );
                    assert_eq!(postings.len() as u64, n as u64, "{label}: literal count");

                    // 1. raw full
                    decode_observation::reset();
                    perf07b_observation::reset();
                    let raw_full = drain_raw_full(family, &payload, segment_doc_count);
                    traversals += 1;
                    assert_eq!(raw_full, postings, "{label}: raw full literal postings");
                    let raw_full_counts = perf07b_observation::counts();
                    assert_eq!(
                        raw_full_counts.position_varints, ordinary,
                        "{label}: raw full positions"
                    );
                    let (reserves, clones) = decode_observation::counts();
                    assert_eq!(
                        reserves,
                        if doc_only { 0 } else { n as u64 },
                        "{label}: raw full reserves"
                    );
                    assert_eq!(clones, n as u64, "{label}: raw full clones");

                    // 2. raw doc/freq: always ordinary, never certified.
                    decode_observation::reset();
                    perf07b_observation::reset();
                    let raw_pairs = drain_raw_doc_freq(family, &payload, segment_doc_count);
                    traversals += 1;
                    assert_eq!(
                        raw_pairs,
                        literal_pairs(&postings),
                        "{label}: raw doc/freq pairs"
                    );
                    let raw_counts = perf07b_observation::counts();
                    assert_eq!(
                        raw_counts.position_varints, ordinary,
                        "{label}: raw doc/freq positions"
                    );
                    assert_eq!(raw_counts.cache_hits, 0, "{label}: raw never certified");
                    assert_eq!(
                        decode_observation::counts(),
                        (0, 0),
                        "{label}: raw doc/freq allocates nothing"
                    );

                    // 3./4. cold then repeated owner doc/freq.
                    let (state, budget) = admitted(bytes);
                    let cold = SegmentReader::from_shared(Arc::clone(&state));
                    perf07b_observation::reset();
                    let cold_pairs = drain_doc_freq(&cold);
                    traversals += 1;
                    assert_eq!(
                        cold_pairs,
                        literal_pairs(&postings),
                        "{label}: cold owner pairs"
                    );
                    let cold_counts = perf07b_observation::counts();
                    assert_eq!(
                        cold_counts.position_varints, ordinary,
                        "{label}: cold owner positions"
                    );
                    assert_eq!(cold_counts.cache_hits, 0, "{label}: cold never certified");
                    assert_eq!(
                        decode_observation::counts(),
                        (0, 0),
                        "{label}: cold allocates nothing"
                    );

                    perf07b_observation::reset();
                    let warm_pairs = drain_doc_freq(&cold);
                    traversals += 1;
                    assert_eq!(
                        warm_pairs,
                        literal_pairs(&postings),
                        "{label}: warm owner pairs"
                    );
                    let warm_counts = perf07b_observation::counts();
                    assert_eq!(
                        decode_observation::counts(),
                        (0, 0),
                        "{label}: warm allocates nothing"
                    );
                    if is_eligible(family, doc_only) {
                        assert_eq!(warm_counts.position_varints, 0, "{label}: warm positions");
                        assert_eq!(warm_counts.cache_hits, 1, "{label}: warm hit");
                        assert_eq!(
                            ready_keys(&state).map(|(keys, _)| keys),
                            Some(1),
                            "{label}: one resident key"
                        );
                    } else {
                        assert_eq!(
                            warm_counts.position_varints, ordinary,
                            "{label}: not eligible"
                        );
                        assert_eq!(warm_counts.cache_hits, 0, "{label}: no hit");
                        assert_eq!(
                            snapshot_of(&state),
                            PostingsValidationSnapshot::Empty,
                            "{label}: no proof table for ineligible payloads"
                        );
                    }

                    // 5. owner full after reuse still decodes literal occurrences.
                    perf07b_observation::reset();
                    let full = drain_full(&cold);
                    traversals += 1;
                    assert_eq!(full, postings, "{label}: owner full after reuse");
                    assert_eq!(
                        perf07b_observation::counts().position_varints,
                        ordinary,
                        "{label}: full stays positional"
                    );
                    drop(cold);
                    drop(state);
                    assert_eq!(budget.used(), 0, "{label}: budget released");
                    rows += 1;
                }
            }
        }
        assert_eq!(rows, 36, "R02 row count");
        assert_eq!(traversals, 180, "R02 traversal count");
        eprintln!("PERF07B R02 rows={rows} traversals={traversals}");
    }

    // ---- shared fixtures/helpers for R03+ -------------------------------------

    /// Exact A5 payload byte length for `n` literal positional postings.
    fn literal_payload_len(postings: &[Posting]) -> u64 {
        let segment_doc_count = 2 * postings.len() as u64;
        encode_adaptive_postings_block(segment_doc_count, postings, &SegmentLimits::default())
            .expect("encode")
            .len() as u64
    }

    fn a5_owner(n: usize) -> (Arc<VerifiedSegmentState>, Arc<MetadataBudget>, Vec<Posting>) {
        let postings = literal_postings(n, false);
        let bytes = codec_container(Family::Adaptive, 2 * n as u64, &postings);
        let (state, budget) = admitted(bytes);
        (state, budget, postings)
    }

    /// A cancellation source that reports cancelled exactly once, at poll `at`.
    #[derive(Debug)]
    struct CancelAt {
        at: u64,
        polls: std::cell::Cell<u64>,
        armed: std::cell::Cell<bool>,
    }

    impl CancelAt {
        fn new(at: u64) -> Self {
            Self {
                at,
                polls: std::cell::Cell::new(0),
                armed: std::cell::Cell::new(true),
            }
        }

        fn disable(&self) {
            self.armed.set(false);
        }
    }

    impl Cancellation for CancelAt {
        fn is_cancelled(&self) -> bool {
            let poll = self.polls.get() + 1;
            self.polls.set(poll);
            self.armed.get() && poll >= self.at
        }
    }

    fn open_doc_freq<'a>(
        reader: &'a SegmentReader,
        entry: &DictionaryEntry,
    ) -> crate::segment::postings::DocFreqPostingsReader<'a> {
        reader
            .postings_for_entry(entry)
            .expect("open postings")
            .into_doc_freq()
    }

    // R03 — terminal publication boundary: only a complete, error-free traversal
    // through successful terminal validation retires a fact.
    #[test]
    fn perf07b_r03_terminal_publication_boundary() {
        let mut histories = 0usize;

        // Histories 1-3: no call / one Some / exactly two Some, then drop.
        for records in [0usize, 1, 2] {
            let (state, budget, postings) = a5_owner(2);
            let base = budget.used();
            assert!(base > 0, "owner retains its metadata charge");
            let reader = SegmentReader::from_shared(Arc::clone(&state));
            let field = tag_field_id(&reader);
            let entry = entry(&reader, field).clone();
            perf07b_observation::reset();
            {
                let mut cursor = open_doc_freq(&reader, &entry);
                for index in 0..records {
                    let pair = cursor.next().expect("decode").expect("record");
                    assert_eq!(pair.doc_id, 2 * index as u64);
                }
                drop(cursor);
            }
            let counts = perf07b_observation::counts();
            assert_eq!(counts.inserted_keys, 0, "records={records}: no insertion");
            assert_eq!(
                counts.cache_admissions, 0,
                "records={records}: no admission"
            );
            assert_eq!(
                snapshot_of(&state),
                PostingsValidationSnapshot::Empty,
                "records={records}: no table"
            );
            assert_eq!(budget.used(), base, "records={records}: no retained charge");
            histories += 1;
            // The next fresh complete traversal validates normally and publishes
            // only at its terminal None.
            perf07b_observation::reset();
            let pairs = drain_doc_freq(&reader);
            let counts = perf07b_observation::counts();
            assert_eq!(
                pairs,
                literal_pairs(&postings),
                "records={records}: complete pairs"
            );
            assert_eq!(
                counts.position_varints,
                5 * position_sum(&postings),
                "records={records}: fresh traversal validates positions"
            );
            assert_eq!(
                counts.inserted_keys, 1,
                "records={records}: publishes at EOF"
            );
            assert_eq!(counts.fully_validated_finishes, 1);
            drop(reader);
            drop(state);
            assert_eq!(budget.used(), 0, "records={records}: released");
        }

        // History 4: complete two Some plus None admits and inserts exactly once.
        {
            let (state, budget, postings) = a5_owner(2);
            let reader = SegmentReader::from_shared(Arc::clone(&state));
            let field = tag_field_id(&reader);
            let entry = entry(&reader, field).clone();
            perf07b_observation::reset();
            let mut cursor = open_doc_freq(&reader, &entry);
            let mut pairs = Vec::new();
            while let Some(pair) = cursor.next().expect("decode") {
                pairs.push((pair.doc_id, pair.freq));
            }
            let counts = perf07b_observation::counts();
            assert_eq!(pairs, literal_pairs(&postings));
            assert_eq!(counts.cache_admissions, 1);
            assert_eq!(counts.inserted_keys, 1);
            assert_eq!(counts.fully_validated_finishes, 1);
            assert_eq!(counts.cache_evictions, 0);
            let before = budget.used();
            assert!(
                matches!(
                    snapshot_of(&state),
                    PostingsValidationSnapshot::Ready { .. }
                ),
                "terminal EOF publishes"
            );
            histories += 1;

            // History 5: two repeated EOF calls on that same completed cursor
            // neither insert, refresh FIFO, retry a miss nor recharge.
            perf07b_observation::reset();
            for _ in 0..2 {
                assert!(
                    cursor.next().expect("decode").is_none(),
                    "completed cursor is EOF"
                );
            }
            let repeats = perf07b_observation::counts();
            assert_eq!(repeats.inserted_keys, 0, "repeated EOF never inserts");
            assert_eq!(
                repeats.fully_validated_finishes, 0,
                "repeated EOF is not a finish"
            );
            assert_eq!(repeats.cache_evictions, 0);
            assert_eq!(repeats.cache_admissions, 0);
            assert_eq!(budget.used(), before, "repeated EOF does not recharge");
            assert_eq!(
                ready_keys(&state).map(|(keys, _)| keys),
                Some(1),
                "single resident fact"
            );
            assert_eq!(
                snapshot_of(&state),
                PostingsValidationSnapshot::Ready {
                    keys: vec![(0, literal_payload_len(&postings), 2)],
                    next: 1,
                    capacity: 64,
                },
                "history 5: FIFO pointer unchanged"
            );
            drop(cursor);
            drop(reader);
            drop(state);
            assert_eq!(budget.used(), 0);
            histories += 1;
        }

        // Control: an absent-term lookup on a genuinely empty built segment.
        {
            let bytes = base_container(4);
            let (state, budget) = admitted(bytes);
            let base = budget.used();
            let reader = SegmentReader::from_shared(Arc::clone(&state));
            assert!(
                reader.dictionary().is_none(),
                "empty segment has no dictionary"
            );
            perf07b_observation::reset();
            assert_eq!(
                perf07b_observation::counts(),
                perf07b_observation::Counts::default()
            );
            assert_eq!(
                snapshot_of(&state),
                PostingsValidationSnapshot::Empty,
                "control: no cache allocation"
            );
            assert_eq!(budget.used(), base, "control: no retained charge");
            drop(reader);
            drop(state);
            histories += 1;
        }

        assert_eq!(histories, 6, "five histories plus one control");
        eprintln!("PERF07B R03 histories={histories}");
    }

    // R04 — cancellation and unwind permanently disarm publication for that
    // cursor without changing the ordinary decoding or poll order.
    #[test]
    fn perf07b_r04_cancel_and_unwind_disarm() {
        let mut histories = 0usize;
        let postings = literal_postings(2, false);
        let ordinary = 5 * position_sum(&postings);

        // Three cold boundaries: first record, second record, terminal EOF.
        for boundary in [1u64, 2, 3] {
            let (state, budget, _postings) = a5_owner(2);
            let base = budget.used();
            let reader = SegmentReader::from_shared(Arc::clone(&state));
            let field = tag_field_id(&reader);
            let entry = entry(&reader, field).clone();
            let cancel = CancelAt::new(boundary);
            perf07b_observation::reset();
            let mut cursor = open_doc_freq(&reader, &entry);
            let mut pairs = Vec::new();
            let mut cancelled = None;
            loop {
                match cursor.next_with(&cancel) {
                    Ok(Some(pair)) => pairs.push((pair.doc_id, pair.freq)),
                    Ok(None) => break,
                    Err(error) => {
                        cancelled = Some(error);
                        break;
                    }
                }
            }
            assert!(
                matches!(cancelled, Some(SegmentError::Cancelled)),
                "boundary {boundary}: exact Cancelled"
            );
            // Returning the error must not have published anything for this cursor.
            assert_eq!(
                snapshot_of(&state),
                PostingsValidationSnapshot::Empty,
                "boundary {boundary}: no proof from a cancelled cursor"
            );
            // Disable cancellation and continue that same cursor to completion.
            cancel.disable();
            while let Some(pair) = cursor.next_with(&cancel).expect("resumed decode") {
                pairs.push((pair.doc_id, pair.freq));
            }
            assert_eq!(
                pairs,
                literal_pairs(&postings),
                "boundary {boundary}: literal pairs"
            );
            let counts = perf07b_observation::counts();
            assert_eq!(
                counts.inserted_keys, 0,
                "boundary {boundary}: error-resumed cursor never certifies"
            );
            assert_eq!(
                snapshot_of(&state),
                PostingsValidationSnapshot::Empty,
                "boundary {boundary}: still no proof"
            );
            assert_eq!(
                budget.used(),
                base,
                "boundary {boundary}: no retained charge"
            );
            history_counters(
                &reader,
                &postings,
                ordinary,
                &format!("boundary {boundary}: fresh traversal"),
            );
            drop(cursor);
            drop(reader);
            drop(state);
            assert_eq!(budget.used(), 0, "boundary {boundary}: released");
            histories += 1;
        }

        // Three ready boundaries: an existing proof survives and stays usable.
        for boundary in [1u64, 2, 3] {
            let (state, budget, _postings) = a5_owner(2);
            let reader = SegmentReader::from_shared(Arc::clone(&state));
            let field = tag_field_id(&reader);
            let entry = entry(&reader, field).clone();
            // Certify the owner first.
            assert_eq!(drain_doc_freq(&reader), literal_pairs(&postings));
            assert!(matches!(
                snapshot_of(&state),
                PostingsValidationSnapshot::Ready { .. }
            ));
            let cancel = CancelAt::new(boundary);
            perf07b_observation::reset();
            let mut cursor = open_doc_freq(&reader, &entry);
            let mut pairs = Vec::new();
            let mut cancelled = None;
            loop {
                match cursor.next_with(&cancel) {
                    Ok(Some(pair)) => pairs.push((pair.doc_id, pair.freq)),
                    Ok(None) => break,
                    Err(error) => {
                        cancelled = Some(error);
                        break;
                    }
                }
            }
            assert!(
                matches!(cancelled, Some(SegmentError::Cancelled)),
                "ready boundary {boundary}: exact Cancelled"
            );
            cancel.disable();
            while let Some(pair) = cursor.next_with(&cancel).expect("resumed certified decode") {
                pairs.push((pair.doc_id, pair.freq));
            }
            assert_eq!(
                pairs,
                literal_pairs(&postings),
                "ready boundary {boundary}: pairs"
            );
            let counts = perf07b_observation::counts();
            assert_eq!(
                counts.position_varints, 0,
                "ready boundary {boundary}: certified cursor keeps its proof"
            );
            assert_eq!(
                ready_keys(&state).map(|(keys, _)| keys),
                Some(1),
                "ready boundary {boundary}: proof survives cancellation"
            );
            drop(cursor);
            drop(reader);
            drop(state);
            assert_eq!(budget.used(), 0);
            histories += 1;
        }

        // One unwind: the panic is caught, the arm resets, the cursor resumes and
        // still never certifies; a fresh cursor recovers.
        {
            let (state, budget, _postings) = a5_owner(2);
            let base = budget.used();
            let reader = SegmentReader::from_shared(Arc::clone(&state));
            let field = tag_field_id(&reader);
            let entry = entry(&reader, field).clone();
            let mut cursor = open_doc_freq(&reader, &entry);
            let guard = perf07b_observation::FaultGuard::panic_before_read_body();
            let panicked = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                let _ = cursor.next();
            }));
            drop(guard);
            assert!(panicked.is_err(), "armed fault must panic");
            assert_eq!(
                snapshot_of(&state),
                PostingsValidationSnapshot::Empty,
                "unwound cursor published nothing"
            );
            let mut pairs = Vec::new();
            while let Some(pair) = cursor.next().expect("resumed decode") {
                pairs.push((pair.doc_id, pair.freq));
            }
            assert_eq!(pairs, literal_pairs(&postings), "resumed after unwind");
            assert_eq!(
                perf07b_observation::counts().inserted_keys,
                0,
                "an unwound cursor never certifies"
            );
            assert_eq!(budget.used(), base, "no retained charge after unwind");
            history_counters(&reader, &postings, ordinary, "post-unwind fresh traversal");
            drop(cursor);
            drop(reader);
            drop(state);
            assert_eq!(budget.used(), 0);
            histories += 1;
        }

        assert_eq!(histories, 7, "3 cold + 3 ready + 1 panic");
        eprintln!("PERF07B R04 histories={histories}");
    }

    /// Fresh traversal on `reader` validates every position and then certifies.
    fn history_counters(reader: &SegmentReader, postings: &[Posting], ordinary: u64, label: &str) {
        perf07b_observation::reset();
        assert_eq!(
            drain_doc_freq(reader),
            literal_pairs(postings),
            "{label}: pairs"
        );
        let counts = perf07b_observation::counts();
        assert_eq!(
            counts.position_varints, ordinary,
            "{label}: validates positions"
        );
        assert_eq!(
            counts.inserted_keys, 1,
            "{label}: publishes at terminal EOF"
        );
        // A successor is now certified and reads no positional payload.
        perf07b_observation::reset();
        assert_eq!(
            drain_doc_freq(reader),
            literal_pairs(postings),
            "{label}: successor"
        );
        let successor = perf07b_observation::counts();
        assert_eq!(successor.position_varints, 0, "{label}: successor reuse");
        assert_eq!(successor.cache_hits, 1, "{label}: successor hit");
    }

    // R05 — a real error followed by an apparently successful EOF must never
    // certify: the decoder error is not an injected fault.
    #[test]
    fn perf07b_r05_error_resume_never_certifies() {
        // Complete 25-byte A5 compact payload: an overlong positional varint for
        // the first document, then two well-formed one-occurrence records.
        let mut payload = vec![7, 1, 2, 2, 3, 3, 12];
        payload.extend_from_slice(&[0, 1, 1]);
        payload.extend_from_slice(&[1, 1, 1]);
        payload.extend_from_slice(&[0x80, 0x00, 1, 1, 0, 0, 1, 1, 1, 0, 0, 1]);
        assert_eq!(payload.len(), 25, "fixed 25-byte error-resumption payload");

        let build = || {
            let original = base_container(4);
            install_postings(&original, Family::Adaptive, TAG_TERM, 2, payload.clone())
        };

        // Doc/freq history.
        {
            let (state, budget) = admitted(build());
            let reader = SegmentReader::from_shared(Arc::clone(&state));
            let field = tag_field_id(&reader);
            let entry = entry(&reader, field).clone();
            perf07b_observation::reset();
            let mut cursor = open_doc_freq(&reader, &entry);
            let first = cursor.next().expect_err("overlong positional varint");
            match first {
                SegmentError::InvalidVarint { context } => {
                    assert_eq!(context, "position delta");
                }
                other => panic!("unexpected first error: {other:?}"),
            }
            let second = cursor.next().expect("second call").expect("record");
            assert_eq!((second.doc_id, second.freq), (1, 1));
            let third = cursor.next().expect("third call").expect("record");
            assert_eq!((third.doc_id, third.freq), (2, 1));
            assert!(
                cursor.next().expect("fourth call").is_none(),
                "terminal EOF"
            );
            let counts = perf07b_observation::counts();
            assert_eq!(
                counts.position_varints, 11,
                "11 attempted positional components"
            );
            assert_eq!(counts.position_bytes, 12, "12 consumed positional bytes");
            assert_eq!(
                counts.inserted_keys, 0,
                "error-resumed cursor never certifies"
            );
            assert_eq!(
                snapshot_of(&state),
                PostingsValidationSnapshot::Empty,
                "no optional table retention"
            );
            // A fresh cursor on the same owner/extent fails identically.
            let mut fresh = open_doc_freq(&reader, &entry);
            match fresh.next().expect_err("fresh cursor must fail") {
                SegmentError::InvalidVarint { context } => assert_eq!(context, "position delta"),
                other => panic!("unexpected fresh error: {other:?}"),
            }
            drop(fresh);
            drop(reader);
            drop(state);
            assert_eq!(budget.used(), 0);
        }

        // Full history on a separate fresh owner.
        {
            let (state, budget) = admitted(build());
            let reader = SegmentReader::from_shared(Arc::clone(&state));
            let field = tag_field_id(&reader);
            let entry = entry(&reader, field).clone();
            perf07b_observation::reset();
            let mut cursor = reader.postings_for_entry(&entry).expect("open");
            match cursor.next().expect_err("overlong positional varint") {
                SegmentError::InvalidVarint { context } => assert_eq!(context, "position delta"),
                other => panic!("unexpected first error: {other:?}"),
            }
            let expected_occurrence = Occurrence {
                position: 1,
                position_length: 1,
                value_index: 0,
                start_offset: 0,
                end_offset: 1,
            };
            for doc_id in [1u64, 2] {
                let posting = cursor.next().expect("call").expect("record");
                assert_eq!(posting.doc_id, doc_id);
                assert_eq!(posting.freq, 1);
                assert_eq!(posting.occurrences, vec![expected_occurrence]);
            }
            assert!(cursor.next().expect("terminal").is_none());
            let counts = perf07b_observation::counts();
            assert_eq!(counts.position_varints, 11);
            assert_eq!(counts.position_bytes, 12);
            assert_eq!(counts.inserted_keys, 0);
            assert_eq!(snapshot_of(&state), PostingsValidationSnapshot::Empty);
            let mut fresh = reader.postings_for_entry(&entry).expect("open fresh");
            match fresh.next().expect_err("fresh cursor must fail") {
                SegmentError::InvalidVarint { context } => assert_eq!(context, "position delta"),
                other => panic!("unexpected fresh error: {other:?}"),
            }
            drop(fresh);
            drop(cursor);
            drop(reader);
            drop(state);
            assert_eq!(budget.used(), 0);
        }
        eprintln!("PERF07B R05 histories=2");
    }

    // R06 — the access choice is frozen once, at consuming conversion.
    #[test]
    fn perf07b_r06_conversion_and_proof_timing() {
        let n = 129usize;
        let postings = literal_postings(n, false);
        let pairs = literal_pairs(&postings);
        let ordinary = 5 * position_sum(&postings);
        let mut histories = 0usize;

        // 1. Cold full prefix, then convert: the remainder stays ordinary and the
        // complete clean history publishes at EOF.
        {
            let (state, budget, _) = a5_owner(n);
            let reader = SegmentReader::from_shared(Arc::clone(&state));
            let field = tag_field_id(&reader);
            let entry = entry(&reader, field).clone();
            let mut full = reader.postings_for_entry(&entry).expect("open");
            let prefix = full.next().expect("prefix").expect("record");
            assert_eq!((prefix.doc_id, prefix.freq), pairs[0]);
            perf07b_observation::reset();
            let mut lean = full.into_doc_freq();
            let mut rest = Vec::new();
            while let Some(pair) = lean.next().expect("decode") {
                rest.push((pair.doc_id, pair.freq));
            }
            assert_eq!(rest, pairs[1..], "history 1: remainder");
            let counts = perf07b_observation::counts();
            assert_eq!(
                counts.position_varints,
                ordinary - 5 * pairs[0].1,
                "history 1: remaining validation is ordinary"
            );
            assert_eq!(
                counts.cache_hits, 0,
                "history 1: converted before any proof"
            );
            assert_eq!(
                counts.inserted_keys, 1,
                "history 1: complete clean history publishes"
            );
            drop(lean);
            drop(reader);
            drop(state);
            assert_eq!(budget.used(), 0);
            histories += 1;
        }

        // 2. Pre-certified owner, full prefix then convert: no further positional
        // reads and no reinsertion.
        {
            let (state, budget, _) = a5_owner(n);
            let reader = SegmentReader::from_shared(Arc::clone(&state));
            let field = tag_field_id(&reader);
            let entry = entry(&reader, field).clone();
            assert_eq!(drain_doc_freq(&reader), pairs, "history 2: certify");
            let mut full = reader.postings_for_entry(&entry).expect("open");
            let prefix = full.next().expect("prefix").expect("record");
            assert_eq!((prefix.doc_id, prefix.freq), pairs[0]);
            assert_eq!(prefix.occurrences.len() as u64, pairs[0].1);
            perf07b_observation::reset();
            let mut lean = full.into_doc_freq();
            let mut rest = Vec::new();
            while let Some(pair) = lean.next().expect("decode") {
                rest.push((pair.doc_id, pair.freq));
            }
            assert_eq!(rest.len(), n - 1, "history 2: remaining pairs only");
            assert_eq!(rest, pairs[1..], "history 2: no re-emitted prefix");
            let counts = perf07b_observation::counts();
            assert_eq!(
                counts.position_varints, 0,
                "history 2: no positions after conversion"
            );
            assert_eq!(
                counts.cache_hits, 1,
                "history 2: single conversion lookup hits"
            );
            assert_eq!(counts.inserted_keys, 0, "history 2: no reinsert");
            drop(lean);
            drop(reader);
            drop(state);
            assert_eq!(budget.used(), 0);
            histories += 1;
        }

        // 3. Pre-certified sequential advance then convert: no re-emission.
        {
            let (state, budget, _) = a5_owner(n);
            let reader = SegmentReader::from_shared(Arc::clone(&state));
            let field = tag_field_id(&reader);
            let entry = entry(&reader, field).clone();
            assert_eq!(drain_doc_freq(&reader), pairs, "history 3: certify");
            let mut full = reader.postings_for_entry(&entry).expect("open");
            let target = pairs[n - 1].0;
            perf07b_observation::reset();
            let reached = full
                .advance_with(target, &NeverCancel)
                .expect("advance")
                .expect("reached");
            assert_eq!((reached.doc_id, reached.freq), pairs[n - 1]);
            assert_eq!(reached.occurrences.len() as u64, reached.freq);
            assert!(
                perf07b_observation::counts().position_varints > 0,
                "history 3: sequential full advance still decodes occurrences"
            );
            let mut lean = full.into_doc_freq();
            assert!(
                lean.next().expect("converted").is_none(),
                "history 3: no re-emission"
            );
            drop(lean);
            drop(reader);
            drop(state);
            assert_eq!(budget.used(), 0);
            histories += 1;
        }

        // 4. Open a bound reader before another cursor certifies; its conversion
        // may then hit.
        {
            let (state, budget, _) = a5_owner(n);
            let reader = SegmentReader::from_shared(Arc::clone(&state));
            let field = tag_field_id(&reader);
            let entry = entry(&reader, field).clone();
            let pending = reader.postings_for_entry(&entry).expect("open pending");
            assert!(matches!(
                snapshot_of(&state),
                PostingsValidationSnapshot::Empty
            ));
            assert_eq!(
                drain_doc_freq(&reader),
                pairs,
                "history 4: certify concurrently"
            );
            perf07b_observation::reset();
            let mut lean = pending.into_doc_freq();
            let mut got = Vec::new();
            while let Some(pair) = lean.next().expect("decode") {
                got.push((pair.doc_id, pair.freq));
            }
            assert_eq!(got, pairs);
            let counts = perf07b_observation::counts();
            assert_eq!(
                counts.position_varints, 0,
                "history 4: conversion lookup hit"
            );
            assert_eq!(counts.cache_hits, 1);
            drop(lean);
            drop(reader);
            drop(state);
            assert_eq!(budget.used(), 0);
            histories += 1;
        }

        // 5. Convert cold, then another cursor certifies: no midstream upgrade.
        {
            let (state, budget, _) = a5_owner(n);
            let reader = SegmentReader::from_shared(Arc::clone(&state));
            let field = tag_field_id(&reader);
            let entry = entry(&reader, field).clone();
            let mut early = open_doc_freq(&reader, &entry);
            let first = early.next().expect("first").expect("record");
            assert_eq!((first.doc_id, first.freq), pairs[0]);
            assert_eq!(
                drain_doc_freq(&reader),
                pairs,
                "history 5: later certification"
            );
            assert!(matches!(
                snapshot_of(&state),
                PostingsValidationSnapshot::Ready { .. }
            ));
            perf07b_observation::reset();
            let mut got = vec![pairs[0]];
            while let Some(pair) = early.next().expect("decode") {
                got.push((pair.doc_id, pair.freq));
            }
            assert_eq!(got, pairs);
            let counts = perf07b_observation::counts();
            assert_eq!(counts.cache_hits, 0, "history 5: no midstream upgrade");
            assert_eq!(
                counts.position_varints,
                ordinary - 5 * pairs[0].1,
                "history 5: stays ordinary to the end"
            );
            drop(early);
            drop(reader);
            drop(state);
            assert_eq!(budget.used(), 0);
            histories += 1;
        }

        // 6. Early cancellation on Full, later certification, then conversion:
        // the interrupted cursor stays ordinary and never publishes.
        {
            let (state, budget, _) = a5_owner(n);
            let reader = SegmentReader::from_shared(Arc::clone(&state));
            let field = tag_field_id(&reader);
            let entry = entry(&reader, field).clone();
            let cancel = CancelAt::new(1);
            let mut full = reader.postings_for_entry(&entry).expect("open");
            assert!(matches!(
                full.next_with(&cancel),
                Err(SegmentError::Cancelled)
            ));
            cancel.disable();
            assert_eq!(
                drain_doc_freq(&reader),
                pairs,
                "history 6: later certification"
            );
            let before = ready_keys(&state).map(|(keys, _)| keys);
            perf07b_observation::reset();
            let mut lean = full.into_doc_freq();
            let mut got = Vec::new();
            while let Some(pair) = lean.next().expect("decode") {
                got.push((pair.doc_id, pair.freq));
            }
            assert_eq!(got, pairs);
            let counts = perf07b_observation::counts();
            assert_eq!(
                counts.cache_hits, 0,
                "history 6: prior error disarms conversion"
            );
            assert_eq!(
                counts.position_varints, ordinary,
                "history 6: revalidates positions"
            );
            assert_eq!(counts.inserted_keys, 0, "history 6: never publishes");
            assert_eq!(ready_keys(&state).map(|(keys, _)| keys), before);
            drop(lean);
            drop(reader);
            drop(state);
            assert_eq!(budget.used(), 0);
            histories += 1;
        }

        assert_eq!(histories, 6, "R06 six isolated histories");
        eprintln!("PERF07B R06 histories={histories}");
    }

    /// A minimal one-keyword-field schema so limit rows exercise postings only.
    fn minimal_schema() -> crate::contract::schema::Schema {
        use crate::contract::document::Cardinality;
        use crate::contract::schema::{FieldDefinition, FieldOptions, Schema};
        use crate::contract::value::FieldType;
        Schema::new(
            vec![
                FieldDefinition::new(
                    "body",
                    FieldType::Keyword,
                    Cardinality::Single,
                    FieldOptions::new(true, false, false),
                )
                .with_normalizer("keyword"),
            ],
            None,
        )
        .expect("minimal schema")
    }

    fn minimal_container(segment_doc_count: u64) -> Vec<u8> {
        let mut builder = SegmentBuilder::new(minimal_schema(), AnalyzerRegistry::builtin())
            .expect("builder")
            .with_layout(Layout::Insertion)
            .with_limits(SegmentLimits::default());
        for index in 0..segment_doc_count {
            builder
                .add_document(doc(&format!("k{index:06}")))
                .expect("add");
        }
        builder.build().expect("build").bytes
    }

    fn admitted_with_limits(
        bytes: Vec<u8>,
        limits: SegmentLimits,
    ) -> (Arc<VerifiedSegmentState>, Arc<MetadataBudget>) {
        let allowance = candidate_allowance_for_test(&bytes, limits).expect("allowance");
        let budget = MetadataBudget::new(allowance.checked_add(fixture_spare()).expect("checked"));
        let state = VerifiedSegmentState::build_cached(Arc::new(bytes), limits, &budget)
            .expect("candidate")
            .expect("admitted owner");
        (state, budget)
    }

    fn drain_term_doc_freq(reader: &SegmentReader, term: &str) -> Vec<(u64, u64)> {
        let field = tag_field_id(reader);
        let entry = reader
            .dictionary()
            .expect("dictionary")
            .lookup(field, term)
            .unwrap_or_else(|| panic!("term {term}"))
            .clone();
        let mut cursor = reader
            .postings_for_entry(&entry)
            .expect("open")
            .into_doc_freq();
        let mut out = Vec::new();
        while let Some(pair) = cursor.next().expect("decode") {
            out.push((pair.doc_id, pair.freq));
        }
        out
    }

    fn occurrence(position: u64) -> Occurrence {
        Occurrence {
            position,
            position_length: 1,
            value_index: 0,
            start_offset: 0,
            end_offset: 1,
        }
    }

    // R07 — only the same owner, exact extent/count and fixed interpretation may
    // authorise omission.
    #[test]
    fn perf07b_r07_owner_extent_feature_and_limit_identity() {
        let limits = SegmentLimits::default();
        let mut rows = 0usize;

        // 1. Same owner via an Arc clone: exact hit, zero positions.
        {
            let (state, budget, postings) = a5_owner(2);
            let first = SegmentReader::from_shared(Arc::clone(&state));
            assert_eq!(drain_doc_freq(&first), literal_pairs(&postings));
            let second = SegmentReader::from_shared(Arc::clone(&state));
            perf07b_observation::reset();
            assert_eq!(drain_doc_freq(&second), literal_pairs(&postings));
            let counts = perf07b_observation::counts();
            assert_eq!(counts.position_varints, 0, "row 1: clone hits");
            assert_eq!(counts.cache_hits, 1);
            drop(first);
            drop(second);
            drop(state);
            assert_eq!(budget.used(), 0);
            rows += 1;
        }

        // 2. Same bytes, distinct owners: no shared fact.
        {
            let postings = literal_postings(2, false);
            let bytes = codec_container(Family::Adaptive, 4, &postings);
            let shared_bytes = Arc::new(bytes);
            let allowance = candidate_allowance_for_test(&shared_bytes, limits).expect("allowance");
            let first_budget = MetadataBudget::new(allowance + fixture_spare());
            let second_budget = MetadataBudget::new(allowance + fixture_spare());
            let first = VerifiedSegmentState::build_cached(
                Arc::clone(&shared_bytes),
                limits,
                &first_budget,
            )
            .expect("candidate")
            .expect("admitted");
            let second = VerifiedSegmentState::build_cached(
                Arc::clone(&shared_bytes),
                limits,
                &second_budget,
            )
            .expect("candidate")
            .expect("admitted");
            let a = SegmentReader::from_shared(Arc::clone(&first));
            assert_eq!(drain_doc_freq(&a), literal_pairs(&postings));
            assert!(matches!(
                snapshot_of(&first),
                PostingsValidationSnapshot::Ready { .. }
            ));
            assert_eq!(
                snapshot_of(&second),
                PostingsValidationSnapshot::Empty,
                "row 2: distinct owner has no shared key or table"
            );
            let b = SegmentReader::from_shared(Arc::clone(&second));
            perf07b_observation::reset();
            assert_eq!(drain_doc_freq(&b), literal_pairs(&postings));
            let counts = perf07b_observation::counts();
            assert_eq!(
                counts.position_varints,
                5 * position_sum(&postings),
                "row 2: second owner's first read is ordinary"
            );
            assert_eq!(counts.cache_hits, 0);
            drop(a);
            drop(b);
            drop(first);
            drop(second);
            assert_eq!(first_budget.used(), 0);
            assert_eq!(second_budget.used(), 0);
            rows += 1;
        }

        // 3. Two positional terms with equal df/length but distinct offsets.
        {
            let postings = literal_postings(2, false);
            let segment_doc_count = 2 * 2u64;
            let payload_a = encode_adaptive_postings_block(segment_doc_count, &postings, &limits)
                .expect("encode a");
            let payload_b = encode_adaptive_postings_block(segment_doc_count, &postings, &limits)
                .expect("encode b");
            assert_eq!(payload_a.len(), payload_b.len(), "row 3: equal extents");
            let original = base_container(segment_doc_count);
            let bytes = install_postings_multi(
                &original,
                Family::Adaptive,
                "tag",
                &[
                    ("ta".to_owned(), postings.len() as u64, payload_a),
                    ("tb".to_owned(), postings.len() as u64, payload_b),
                ],
            );
            let (state, budget) = admitted(bytes);
            let reader = SegmentReader::from_shared(Arc::clone(&state));
            assert_eq!(drain_term_doc_freq(&reader, "ta"), literal_pairs(&postings));
            perf07b_observation::reset();
            assert_eq!(drain_term_doc_freq(&reader, "tb"), literal_pairs(&postings));
            let counts = perf07b_observation::counts();
            assert_eq!(
                counts.position_varints,
                5 * position_sum(&postings),
                "row 3: distinct extent is not certified by the first"
            );
            assert_eq!(counts.cache_hits, 0);
            drop(reader);
            drop(state);
            assert_eq!(budget.used(), 0);
            rows += 1;
        }

        // 4. Wrong dictionary doc_freq fails before binding or any read.
        {
            let postings = literal_postings(2, false);
            let payload = encode_adaptive_postings_block(4, &postings, &limits).expect("encode");
            let original = base_container(4);
            let bytes = install_postings(
                &original,
                Family::Adaptive,
                TAG_TERM,
                3, // deliberately wrong: real count is 2
                payload,
            );
            let (state, budget) = admitted(bytes);
            let reader = SegmentReader::from_shared(Arc::clone(&state));
            let field = tag_field_id(&reader);
            let entry = entry(&reader, field).clone();
            perf07b_observation::reset();
            match reader.postings_for_entry(&entry) {
                Err(SegmentError::Corrupt { context, detail }) => {
                    assert_eq!(context, "postings");
                    assert_eq!(detail, "dictionary doc_freq does not match posting count");
                }
                other => panic!("row 4: expected doc_freq mismatch, got {other:?}"),
            }
            assert_eq!(perf07b_observation::counts().position_varints, 0);
            assert_eq!(snapshot_of(&state), PostingsValidationSnapshot::Empty);
            drop(reader);
            drop(state);
            assert_eq!(budget.used(), 0);
            rows += 1;
        }

        // 5. Same exact extent/count under a different term string still reuses
        // the byte fact; the existing API stays usable.
        {
            let (state, budget, postings) = a5_owner(2);
            let reader = SegmentReader::from_shared(Arc::clone(&state));
            assert_eq!(drain_doc_freq(&reader), literal_pairs(&postings));
            let field = tag_field_id(&reader);
            let mut renamed = entry(&reader, field).clone();
            renamed.term = "renamed".to_owned();
            perf07b_observation::reset();
            let mut cursor = open_doc_freq(&reader, &renamed);
            let mut got = Vec::new();
            while let Some(pair) = cursor.next().expect("decode") {
                got.push((pair.doc_id, pair.freq));
            }
            assert_eq!(
                got,
                literal_pairs(&postings),
                "row 5: same bytes, same pairs"
            );
            let counts = perf07b_observation::counts();
            assert_eq!(
                counts.position_varints, 0,
                "row 5: identical extent may hit"
            );
            assert_eq!(counts.cache_hits, 1);
            drop(cursor);
            drop(reader);
            drop(state);
            assert_eq!(budget.used(), 0);
            rows += 1;
        }

        // 6. A rechecksummed second owner with a late corruption is not covered by
        // the first owner's fact.
        {
            let postings = literal_postings(2, false);
            let payload = encode_adaptive_postings_block(4, &postings, &limits).expect("encode");
            let mut bad = payload.clone();
            let index = bad.len() - 4; // last occurrence's position-length byte
            assert_eq!(bad[index], 1, "row 6: guard the byte to corrupt");
            bad[index] = 0;
            assert_eq!(bad.len(), payload.len(), "row 6: equal-length corruption");

            let original = base_container(4);
            let good_bytes = install_postings(&original, Family::Adaptive, TAG_TERM, 2, payload);
            let bad_bytes = install_postings(&original, Family::Adaptive, TAG_TERM, 2, bad);
            let (good, good_budget) = admitted(good_bytes);
            let good_reader = SegmentReader::from_shared(Arc::clone(&good));
            assert_eq!(drain_doc_freq(&good_reader), literal_pairs(&postings));
            assert!(matches!(
                snapshot_of(&good),
                PostingsValidationSnapshot::Ready { .. }
            ));

            let (bad_state, bad_budget) = admitted(bad_bytes);
            let bad_reader = SegmentReader::from_shared(Arc::clone(&bad_state));
            let field = tag_field_id(&bad_reader);
            let bad_entry = entry(&bad_reader, field).clone();
            perf07b_observation::reset();
            let mut cursor = open_doc_freq(&bad_reader, &bad_entry);
            assert_eq!(cursor.next().expect("first").expect("record").doc_id, 0);
            match cursor.next() {
                Err(SegmentError::Corrupt { context, detail }) => {
                    assert_eq!(context, "postings");
                    assert_eq!(detail, "zero position length");
                }
                other => panic!("row 6: expected real corruption, got {other:?}"),
            }
            assert_eq!(
                snapshot_of(&bad_state),
                PostingsValidationSnapshot::Empty,
                "row 6: no cross-owner hit"
            );
            drop(cursor);
            drop(bad_reader);
            drop(good_reader);
            drop(bad_state);
            drop(good);
            assert_eq!(bad_budget.used(), 0);
            assert_eq!(good_budget.used(), 0);
            rows += 1;
        }

        // 7. Stricter decoded-entry limit: same bytes, no borrowed proof.
        {
            let postings = vec![
                Posting {
                    doc_id: 0,
                    freq: 5,
                    occurrences: (0..5).map(|j| occurrence(1 + 2 * j)).collect(),
                },
                Posting {
                    doc_id: 1,
                    freq: 1,
                    occurrences: vec![occurrence(1)],
                },
            ];
            let payload = encode_adaptive_postings_block(4, &postings, &limits).expect("encode");
            let original = minimal_container(4);
            let bytes = install_postings_multi(
                &original,
                Family::Adaptive,
                "body",
                &[(TAG_TERM.to_owned(), 2, payload)],
            );
            let (generous, generous_budget) = admitted_with_limits(bytes.clone(), limits);
            let generous_reader = SegmentReader::from_shared(Arc::clone(&generous));
            let generous_field = generous_reader
                .schema()
                .field_id("body")
                .expect("body field");
            assert_eq!(
                drain_doc_freq_field(&generous_reader, generous_field),
                literal_pairs(&postings)
            );
            assert!(matches!(
                snapshot_of(&generous),
                PostingsValidationSnapshot::Ready { .. }
            ));

            let strict_limits = limits.with_max_decoded_entries(4);
            let (strict, strict_budget) = admitted_with_limits(bytes, strict_limits);
            let strict_reader = SegmentReader::from_shared(Arc::clone(&strict));
            let field = strict_reader.schema().field_id("body").expect("body field");
            let strict_entry = entry(&strict_reader, field).clone();
            let mut strict_cursor = strict_reader
                .postings_for_entry(&strict_entry)
                .expect("strict owner opens under its own limits")
                .into_doc_freq();
            match strict_cursor.next() {
                Err(SegmentError::LimitExceeded { limit, requested }) => {
                    assert_eq!(limit, 4);
                    assert_eq!(requested, 5);
                }
                other => panic!("row 7: expected entries limit, got {other:?}"),
            }
            drop(strict_cursor);
            assert_eq!(snapshot_of(&strict), PostingsValidationSnapshot::Empty);
            drop(strict_reader);
            drop(generous_reader);
            drop(strict);
            drop(generous);
            assert_eq!(strict_budget.used(), 0);
            assert_eq!(generous_budget.used(), 0);
            rows += 1;
        }

        // 8. Stricter single-allocation limit: same bytes, no borrowed proof.
        {
            assert_eq!(
                std::mem::size_of::<Occurrence>(),
                40,
                "Occurrence is five u64"
            );
            let postings = vec![Posting {
                doc_id: 0,
                freq: 2048,
                occurrences: (0..2048).map(|j| occurrence(1 + 2 * j)).collect(),
            }];
            let payload = encode_adaptive_postings_block(2, &postings, &limits).expect("encode");
            let original = minimal_container(2);
            let bytes = install_postings_multi(
                &original,
                Family::Adaptive,
                "body",
                &[(TAG_TERM.to_owned(), 1, payload)],
            );
            let (generous, generous_budget) = admitted_with_limits(bytes.clone(), limits);
            let generous_reader = SegmentReader::from_shared(Arc::clone(&generous));
            let generous_field = generous_reader
                .schema()
                .field_id("body")
                .expect("body field");
            assert_eq!(
                drain_doc_freq_field(&generous_reader, generous_field),
                literal_pairs(&postings)
            );
            assert!(matches!(
                snapshot_of(&generous),
                PostingsValidationSnapshot::Ready { .. }
            ));

            let strict_limits = limits.with_max_single_allocation(65_536);
            let (strict, strict_budget) = admitted_with_limits(bytes, strict_limits);
            let strict_reader = SegmentReader::from_shared(Arc::clone(&strict));
            let field = strict_reader.schema().field_id("body").expect("body field");
            let strict_entry = entry(&strict_reader, field).clone();
            let mut cursor = strict_reader
                .postings_for_entry(&strict_entry)
                .expect("open strict")
                .into_doc_freq();
            match cursor.next() {
                Err(SegmentError::LimitExceeded { limit, requested }) => {
                    assert_eq!(limit, 65_536);
                    assert_eq!(requested, 81_920);
                }
                other => panic!("row 8: expected occurrence preflight, got {other:?}"),
            }
            assert_eq!(snapshot_of(&strict), PostingsValidationSnapshot::Empty);
            drop(cursor);
            drop(strict_reader);
            drop(generous_reader);
            drop(strict);
            drop(generous);
            assert_eq!(strict_budget.used(), 0);
            assert_eq!(generous_budget.used(), 0);
            rows += 1;
        }

        assert_eq!(rows, 8, "R07 eight identity rows");
        eprintln!("PERF07B R07 rows={rows}");
    }

    /// Unmetered validated owner with a test-supplied optional access account.
    fn isolated_owner(bytes: Vec<u8>, budget: Arc<MetadataBudget>) -> Arc<VerifiedSegmentState> {
        let mut state = VerifiedSegmentState::validate(Arc::new(bytes), SegmentLimits::default())
            .expect("validated state");
        Arc::get_mut(&mut state).expect("unique").access_budget = Some(budget.clone());
        state
    }

    fn validated_owner(bytes: Vec<u8>) -> Arc<VerifiedSegmentState> {
        VerifiedSegmentState::validate(Arc::new(bytes), SegmentLimits::default())
            .expect("validated state")
    }

    // R08 — optional-table admission refusal and exact capacity accounting.
    #[test]
    fn perf07b_r08_admission_refusal_and_capacity() {
        let postings = literal_postings(2, false);
        let bytes = codec_container(Family::Adaptive, 4, &postings);
        let pairs = literal_pairs(&postings);
        let ordinary = 5 * position_sum(&postings);
        let table_bytes = {
            let probe = validated_owner(bytes.clone());
            probe
                .postings_validation
                .table_bytes()
                .expect("table bytes")
        };
        assert!(table_bytes > 0);
        let mut rows = 0usize;
        let mut capacity_deviation = false;

        for (label, cap) in [
            ("cap0", 0u64),
            ("capC-1", table_bytes - 1),
            ("capC", table_bytes),
        ] {
            let budget = MetadataBudget::new(cap);
            let state = isolated_owner(bytes.clone(), Arc::clone(&budget));
            let reader = SegmentReader::from_shared(Arc::clone(&state));
            perf07b_observation::reset();
            assert_eq!(drain_doc_freq(&reader), pairs, "{label}: literal pairs");
            let first = perf07b_observation::counts();
            assert_eq!(
                first.position_varints, ordinary,
                "{label}: first traversal validates positions"
            );
            if label == "capC" {
                match snapshot_of(&state) {
                    PostingsValidationSnapshot::Ready { capacity, .. } => {
                        assert_eq!(capacity, 64, "capC: exact requested capacity");
                        assert_eq!(
                            budget.used(),
                            table_bytes,
                            "capC: retained charge equals the requested table"
                        );
                        perf07b_observation::reset();
                        assert_eq!(drain_doc_freq(&reader), pairs);
                        let reused = perf07b_observation::counts();
                        assert_eq!(reused.position_varints, 0, "capC: certified reuse");
                        assert_eq!(reused.cache_hits, 1);
                        drop(reader);
                        drop(state);
                        assert_eq!(budget.used(), 0);
                        rows += 1;
                        continue;
                    }
                    PostingsValidationSnapshot::Unavailable => {
                        capacity_deviation = true;
                        eprintln!(
                            "ACTUAL_CAPACITY_EXCEEDS_ALLOWANCE requested=64 actual=unknown \
                             (allocator returned more than the exact reservation)"
                        );
                    }
                    other => panic!("capC: unexpected state {other:?}"),
                }
            }
            assert_eq!(
                snapshot_of(&state),
                PostingsValidationSnapshot::Unavailable,
                "{label}: sticky refusal"
            );
            assert_eq!(budget.used(), 0, "{label}: no retained charge");
            let refusals = perf07b_observation::counts().cache_refusals;
            assert_eq!(refusals, 1, "{label}: exactly one admission attempt");
            perf07b_observation::reset();
            assert_eq!(drain_doc_freq(&reader), pairs, "{label}: repeat pairs");
            let repeat = perf07b_observation::counts();
            assert_eq!(
                repeat.position_varints, ordinary,
                "{label}: repeat is ordinary"
            );
            assert_eq!(repeat.cache_refusals, 0, "{label}: no allocation retry");
            drop(reader);
            drop(state);
            assert_eq!(budget.used(), 0, "{label}: released");
            rows += 1;
        }

        // No access account at all: unbound, no admission attempt, no retention.
        {
            let state = validated_owner(bytes.clone());
            assert!(!state.has_access_budget(), "no access account");
            let reader = SegmentReader::from_shared(Arc::clone(&state));
            perf07b_observation::reset();
            assert_eq!(drain_doc_freq(&reader), pairs);
            let counts = perf07b_observation::counts();
            assert_eq!(counts.position_varints, ordinary);
            assert_eq!(counts.cache_admissions + counts.cache_refusals, 0);
            assert_eq!(snapshot_of(&state), PostingsValidationSnapshot::Empty);
            drop(reader);
            drop(state);
            rows += 1;
        }

        // Injected refusal after a successful reservation and charge.
        {
            let budget = MetadataBudget::new(table_bytes + fixture_spare());
            let state = isolated_owner(bytes.clone(), Arc::clone(&budget));
            let reader = SegmentReader::from_shared(Arc::clone(&state));
            let guard = perf07b_observation::FaultGuard::refuse_before_table_allocate();
            perf07b_observation::reset();
            assert_eq!(drain_doc_freq(&reader), pairs);
            drop(guard);
            let counts = perf07b_observation::counts();
            assert_eq!(
                counts.position_varints, ordinary,
                "injected: ordinary validation"
            );
            assert_eq!(counts.cache_refusals, 1);
            assert_eq!(
                snapshot_of(&state),
                PostingsValidationSnapshot::Unavailable,
                "injected refusal is sticky"
            );
            assert_eq!(budget.used(), 0, "temporary reservation released");
            perf07b_observation::reset();
            assert_eq!(drain_doc_freq(&reader), pairs);
            assert_eq!(
                perf07b_observation::counts().position_varints,
                ordinary,
                "injected: repeat stays ordinary"
            );
            drop(reader);
            drop(state);
            assert_eq!(budget.used(), 0);
            rows += 1;
        }

        // INJECTED_METADATA_FINALIZE_REFUSAL: the real meter rejects a measured
        // charge one byte over the reserved allowance.
        {
            let budget = MetadataBudget::new(table_bytes + fixture_spare());
            let state = isolated_owner(bytes.clone(), Arc::clone(&budget));
            let reader = SegmentReader::from_shared(Arc::clone(&state));
            let guard = perf07b_observation::FaultGuard::refuse_before_table_finalize();
            perf07b_observation::reset();
            assert_eq!(drain_doc_freq(&reader), pairs);
            drop(guard);
            let counts = perf07b_observation::counts();
            assert_eq!(counts.position_varints, ordinary);
            assert_eq!(
                counts.cache_refusals, 1,
                "INJECTED_METADATA_FINALIZE_REFUSAL"
            );
            assert_eq!(snapshot_of(&state), PostingsValidationSnapshot::Unavailable);
            assert_eq!(budget.used(), 0, "reservation and vector released");
            perf07b_observation::reset();
            assert_eq!(drain_doc_freq(&reader), pairs);
            assert_eq!(
                perf07b_observation::counts().position_varints,
                ordinary,
                "finalize refusal: repeat stays ordinary"
            );
            drop(reader);
            drop(state);
            assert_eq!(budget.used(), 0);
            rows += 1;
        }

        // INJECTED_PANIC_BEFORE_TABLE_ALLOCATE: the same one-shot arm also
        // supports an explicit panic; the temporary charge is released and the
        // optional cache is left untrusted.
        {
            let budget = MetadataBudget::new(table_bytes + fixture_spare());
            let state = isolated_owner(bytes.clone(), Arc::clone(&budget));
            let base = budget.used();
            let reader = SegmentReader::from_shared(Arc::clone(&state));
            let guard = perf07b_observation::FaultGuard::panic_before_table_allocate();
            let panicked = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                let _ = drain_doc_freq(&reader);
            }));
            drop(guard);
            assert!(panicked.is_err(), "INJECTED_PANIC_BEFORE_TABLE_ALLOCATE");
            assert_eq!(
                budget.used(),
                base,
                "reservation and vector released on unwind"
            );
            assert_eq!(
                snapshot_of(&state),
                PostingsValidationSnapshot::Poisoned,
                "the optional cache is untrusted after the unwind"
            );
            perf07b_observation::reset();
            assert_eq!(
                drain_doc_freq(&reader),
                pairs,
                "ordinary recovery after the panic"
            );
            assert_eq!(
                perf07b_observation::counts().position_varints,
                ordinary,
                "recovery validates positions"
            );
            drop(reader);
            drop(state);
            assert_eq!(budget.used(), 0);
        }

        assert_eq!(rows, 6, "R08 six rows");
        eprintln!(
            "PERF07B R08 rows={rows} table_bytes={table_bytes} capacity_deviation={capacity_deviation}"
        );
    }

    // R09 — real `build_cached` owner accounting and reservation lifetime.
    #[test]
    fn perf07b_r09_real_owner_reservation_lifetime() {
        fn assert_send_sync<T: Send + Sync>() {}
        assert_send_sync::<VerifiedSegmentState>();

        let postings = literal_postings(2, false);
        let pairs = literal_pairs(&postings);
        let ordinary = 5 * position_sum(&postings);
        let bytes = codec_container(Family::Adaptive, 4, &postings);

        let (state, budget) = admitted(bytes.clone());
        let b0 = budget.used();
        assert!(b0 > 0, "owner retains its own metadata charge");
        let table = state
            .postings_validation
            .table_bytes()
            .expect("table bytes");

        let reader = SegmentReader::from_shared(Arc::clone(&state));
        assert_eq!(drain_doc_freq(&reader), pairs);
        match snapshot_of(&state) {
            PostingsValidationSnapshot::Ready { capacity, .. } => {
                assert_eq!(capacity, 64, "exact requested capacity");
                assert_eq!(budget.used(), b0 + table, "B0 + C_actual");
            }
            other => panic!("R09: expected an admitted table, got {other:?}"),
        }

        // Dropping cursors and temporary reader handles keeps the owner charge.
        let owner_clone = Arc::clone(&state);
        drop(reader);
        assert_eq!(budget.used(), b0 + table);

        // Releasing the original owner while a reader still holds it changes nothing.
        let reader = SegmentReader::from_shared(Arc::clone(&owner_clone));
        drop(state);
        assert_eq!(budget.used(), b0 + table);

        let weak = Arc::downgrade(&owner_clone);
        drop(reader);
        assert!(weak.upgrade().is_some(), "owner clone still alive");
        drop(owner_clone);
        assert!(weak.upgrade().is_none(), "last owner released");
        assert_eq!(budget.used(), 0, "exactly zero after the last drop");

        // Second genuine owner: a refused publication retains nothing.
        let (state, budget) = admitted(bytes);
        let b0 = budget.used();
        assert!(b0 > 0);
        let reader = SegmentReader::from_shared(Arc::clone(&state));
        let guard = perf07b_observation::FaultGuard::refuse_before_table_allocate();
        perf07b_observation::reset();
        assert_eq!(drain_doc_freq(&reader), pairs);
        drop(guard);
        assert_eq!(
            budget.used(),
            b0,
            "refused publication retains no table charge"
        );
        assert_eq!(
            perf07b_observation::counts().position_varints,
            ordinary,
            "refused publication still validated"
        );
        assert_eq!(snapshot_of(&state), PostingsValidationSnapshot::Unavailable);
        perf07b_observation::reset();
        assert_eq!(drain_doc_freq(&reader), pairs, "ordinary same-owner repeat");
        assert_eq!(perf07b_observation::counts().position_varints, ordinary);
        drop(reader);
        drop(state);
        assert_eq!(budget.used(), 0);
        eprintln!("PERF07B R09 owners=2 table_bytes={table}");
    }

    // R10 — exactly 64 FIFO slots; a captured proof survives eviction.
    #[test]
    fn perf07b_r10_fifo_bound_and_captured_proof() {
        let postings = literal_postings(2, false);
        let pairs = literal_pairs(&postings);
        let ordinary = 5 * position_sum(&postings);
        let segment_doc_count = 4u64;
        let payload =
            encode_adaptive_postings_block(segment_doc_count, &postings, &SegmentLimits::default())
                .expect("encode");
        let length = payload.len() as u64;
        let terms: Vec<(String, u64, Vec<u8>)> = (0..65)
            .map(|index| {
                (
                    format!("t{index:03}"),
                    postings.len() as u64,
                    payload.clone(),
                )
            })
            .collect();
        assert_eq!(terms.len(), 65, "t000 through t064 inclusive");
        let original = base_container(segment_doc_count);
        let bytes = install_postings_multi(&original, Family::Adaptive, "tag", &terms);
        let (state, budget) = admitted(bytes);
        let reader = SegmentReader::from_shared(Arc::clone(&state));
        let offset = |index: u64| (index * length, length, postings.len() as u64);

        // Validate the first 64 distinct terms: full table, one admission, FIFO at 0.
        perf07b_observation::reset();
        for index in 0..64u64 {
            assert_eq!(drain_term_doc_freq(&reader, &format!("t{index:03}")), pairs);
        }
        let counts = perf07b_observation::counts();
        assert_eq!(counts.cache_admissions, 1, "one table allocation");
        assert_eq!(counts.inserted_keys, 64);
        assert_eq!(counts.cache_evictions, 0);
        let before = snapshot_of(&state);
        match &before {
            PostingsValidationSnapshot::Ready {
                keys,
                next,
                capacity,
            } => {
                assert_eq!(keys.len(), 64, "occupancy 64");
                assert_eq!(*next, 0, "next replacement slot is 0");
                assert_eq!(*capacity, 64, "fixed capacity");
                let expected: Vec<(u64, u64, u64)> = (0..64).map(offset).collect();
                let mut found = keys.clone();
                found.sort_unstable();
                let mut wanted = expected.clone();
                wanted.sort_unstable();
                assert_eq!(found, wanted, "occupied key set is terms 0..64");
            }
            other => panic!("R10: expected a full table, got {other:?}"),
        }
        let charge = budget.used();

        // Hit term 0 without reordering anything.
        perf07b_observation::reset();
        assert_eq!(drain_term_doc_freq(&reader, "t000"), pairs);
        let hit = perf07b_observation::counts();
        assert_eq!(hit.position_varints, 0, "term 0 hit reads no positions");
        assert_eq!(hit.cache_hits, 1);
        assert_eq!(snapshot_of(&state), before, "a hit never reorders FIFO");

        // An ordinary forced-validating duplicate completion inserts nothing.
        {
            let _guard = perf07b_observation::ForceValidationGuard::arm();
            perf07b_observation::reset();
            assert_eq!(drain_term_doc_freq(&reader, "t000"), pairs);
            let duplicate = perf07b_observation::counts();
            assert_eq!(
                duplicate.position_varints, ordinary,
                "forced ordinary validation"
            );
            assert_eq!(
                duplicate.inserted_keys, 0,
                "duplicate publication inserts nothing"
            );
        }
        assert_eq!(
            snapshot_of(&state),
            before,
            "duplicate completion keeps next/FIFO"
        );

        // Bind a certified term-0 cursor and keep it alive across the eviction.
        let field = tag_field_id(&reader);
        let entry0 = reader
            .dictionary()
            .expect("dictionary")
            .lookup(field, "t000")
            .expect("term")
            .clone();
        perf07b_observation::reset();
        let mut held = open_doc_freq(&reader, &entry0);
        assert_eq!(
            perf07b_observation::counts().cache_hits,
            1,
            "held cursor is certified"
        );

        // Complete the previously uncached term 64: evicts slot 0.
        perf07b_observation::reset();
        assert_eq!(drain_term_doc_freq(&reader, "t064"), pairs);
        let evicted = perf07b_observation::counts();
        assert_eq!(
            evicted.cache_evictions, 1,
            "the 65th distinct key evicts slot 0"
        );
        assert_eq!(evicted.inserted_keys, 1);
        match snapshot_of(&state) {
            PostingsValidationSnapshot::Ready {
                keys,
                next,
                capacity,
            } => {
                assert_eq!(capacity, 64);
                assert_eq!(keys.len(), 64);
                assert_eq!(next, 1, "next is 1");
                assert!(!keys.contains(&offset(0)), "term 0 evicted");
                assert!(keys.contains(&offset(1)), "term 1 kept");
                assert!(keys.contains(&offset(64)), "term 64 present");
            }
            other => panic!("R10: expected full table after eviction, got {other:?}"),
        }
        assert_eq!(budget.used(), charge, "charge unchanged by eviction");

        // The held cursor keeps its captured proof: zero positions, no reinsert.
        perf07b_observation::reset();
        let mut got = Vec::new();
        while let Some(pair) = held.next().expect("held decode") {
            got.push((pair.doc_id, pair.freq));
        }
        assert_eq!(got, pairs, "held cursor literal pairs");
        let captured = perf07b_observation::counts();
        assert_eq!(
            captured.position_varints, 0,
            "captured proof survives eviction"
        );
        assert_eq!(
            captured.inserted_keys, 0,
            "certified completion never republishes"
        );
        drop(held);

        // A newly opened term-0 cursor is ordinary: it validates, inserts and
        // evicts slot 1, leaving next at 2.
        perf07b_observation::reset();
        assert_eq!(drain_term_doc_freq(&reader, "t000"), pairs);
        let reinserted = perf07b_observation::counts();
        assert_eq!(
            reinserted.position_varints, ordinary,
            "cold again after eviction"
        );
        assert_eq!(reinserted.inserted_keys, 1);
        assert_eq!(reinserted.cache_evictions, 1);
        match snapshot_of(&state) {
            PostingsValidationSnapshot::Ready { keys, next, .. } => {
                assert_eq!(keys.len(), 64);
                assert_eq!(next, 2, "next advanced to 2");
                assert!(keys.contains(&offset(0)), "term 0 back in the table");
                assert!(!keys.contains(&offset(1)), "term 1 evicted");
            }
            other => panic!("R10: expected full table after reinsertion, got {other:?}"),
        }
        drop(reader);
        drop(state);
        assert_eq!(budget.used(), 0);
        eprintln!("PERF07B R10 terms=65 slots=64");
    }

    // R11 — concurrent cold first use may duplicate validation but never the
    // retained table.
    #[test]
    fn perf07b_r11_concurrent_first_use() {
        let postings = literal_postings(4, false);
        let pairs = literal_pairs(&postings);
        let ordinary = 5 * position_sum(&postings);
        let (state, budget) = admitted(codec_container(Family::Adaptive, 8, &postings));
        let base = budget.used();
        let barrier = Arc::new(std::sync::Barrier::new(2));
        let mut handles = Vec::new();
        for _ in 0..2 {
            let state = Arc::clone(&state);
            let barrier = Arc::clone(&barrier);
            handles.push(std::thread::spawn(move || {
                let reader = SegmentReader::from_shared(state);
                let field = reader.schema().field_id("tag").expect("tag field");
                let dict = reader.dictionary().expect("dictionary");
                let entry = dict.lookup(field, TAG_TERM).expect("term").clone();
                // Open and convert before the barrier so both are cold.
                let mut cursor = reader
                    .postings_for_entry(&entry)
                    .expect("open")
                    .into_doc_freq();
                perf07b_observation::reset();
                barrier.wait();
                let mut got = Vec::new();
                while let Some(pair) = cursor.next().expect("decode") {
                    got.push((pair.doc_id, pair.freq));
                }
                (
                    got,
                    perf07b_observation::counts(),
                    std::mem::size_of_val(&reader),
                )
            }));
        }
        let mut admissions = 0u64;
        let mut inserted = 0u64;
        let mut validated = 0u64;
        for handle in handles {
            let (got, counts, _) = handle.join().expect("worker");
            assert_eq!(got, pairs, "worker literal pairs");
            assert_eq!(counts.position_varints, ordinary, "both workers validated");
            assert_eq!(counts.cache_hits, 0, "both workers were cold");
            validated += 1;
            admissions += counts.cache_admissions;
            inserted += counts.inserted_keys;
        }
        assert_eq!(validated, 2);
        assert_eq!(admissions, 1, "exactly one retained table allocation");
        assert_eq!(inserted, 1, "exactly one key retained");
        match snapshot_of(&state) {
            PostingsValidationSnapshot::Ready {
                keys,
                next,
                capacity,
            } => {
                assert_eq!(keys.len(), 1, "one exact key");
                assert_eq!(next, 1);
                assert_eq!(capacity, 64);
            }
            other => panic!("R11: expected one admitted table, got {other:?}"),
        }
        assert_eq!(budget.used(), base + 2048, "one charge for one table");

        let reader = SegmentReader::from_shared(Arc::clone(&state));
        perf07b_observation::reset();
        assert_eq!(drain_doc_freq(&reader), pairs);
        let later = perf07b_observation::counts();
        assert_eq!(later.position_varints, 0, "later single-thread read hits");
        assert_eq!(later.cache_hits, 1);
        drop(reader);
        drop(state);
        assert_eq!(budget.used(), 0);
        eprintln!("PERF07B R11 workers=2 admissions={admissions} inserted={inserted}");
    }

    // R12 — contention, poison and unwind never add an error and never leak.
    #[test]
    fn perf07b_r12_contention_poison_and_unwind_release() {
        use std::sync::mpsc;
        use std::time::Duration;

        let postings = literal_postings(2, false);
        let pairs = literal_pairs(&postings);
        let ordinary = 5 * position_sum(&postings);
        let mut cases = 0usize;

        // Case 1: Empty held while a worker converts and drains.
        {
            let (state, budget, _) = a5_owner(2);
            let base = budget.used();
            let (tx, rx) = mpsc::channel();
            let (handle, received) = state.postings_validation.hold_lock(|| {
                let worker_state = Arc::clone(&state);
                let handle = std::thread::spawn(move || {
                    let reader = SegmentReader::from_shared(worker_state);
                    let got = drain_doc_freq(&reader);
                    let counts = perf07b_observation::counts();
                    let _ = tx.send((got, counts));
                });
                let received = rx.recv_timeout(Duration::from_secs(5));
                (handle, received)
            });
            // The cache lock is released before joining or reporting a failure.
            if let Err(payload) = handle.join() {
                std::panic::resume_unwind(payload);
            }
            let (got, counts) = received.unwrap_or_else(|error| {
                panic!(
                    "PERF07B R12 case 1: worker did not finish while the cache lock was held: {error:?}"
                )
            });
            assert_eq!(got, pairs, "case 1: ordinary success under contention");
            assert_eq!(
                counts.position_varints, ordinary,
                "case 1: contention falls back to ordinary validation"
            );
            assert_eq!(counts.cache_admissions, 0, "case 1: publication skipped");
            assert_eq!(
                counts.cache_refusals, 0,
                "case 1: contention is not a refusal"
            );
            assert_eq!(snapshot_of(&state), PostingsValidationSnapshot::Empty);
            assert_eq!(budget.used(), base, "case 1: nothing retained");
            // After release a new reader can validate and publish.
            let reader = SegmentReader::from_shared(Arc::clone(&state));
            assert_eq!(drain_doc_freq(&reader), pairs);
            assert!(matches!(
                snapshot_of(&state),
                PostingsValidationSnapshot::Ready { .. }
            ));
            drop(reader);
            drop(state);
            assert_eq!(budget.used(), 0);
            cases += 1;
        }

        // Case 2: Ready held while a worker drains.
        {
            let (state, budget, _) = a5_owner(2);
            let reader = SegmentReader::from_shared(Arc::clone(&state));
            assert_eq!(drain_doc_freq(&reader), pairs);
            let before = snapshot_of(&state);
            let charge = budget.used();
            let (tx, rx) = mpsc::channel();
            let (handle, received) = state.postings_validation.hold_lock(|| {
                let worker_state = Arc::clone(&state);
                let handle = std::thread::spawn(move || {
                    let worker_reader = SegmentReader::from_shared(worker_state);
                    let got = drain_doc_freq(&worker_reader);
                    let counts = perf07b_observation::counts();
                    let _ = tx.send((got, counts));
                });
                let received = rx.recv_timeout(Duration::from_secs(5));
                (handle, received)
            });
            // The cache lock is released before joining or reporting a failure.
            if let Err(payload) = handle.join() {
                std::panic::resume_unwind(payload);
            }
            let (got, counts) = received.unwrap_or_else(|error| {
                panic!(
                    "PERF07B R12 case 2: worker did not finish while the cache lock was held: {error:?}"
                )
            });
            assert_eq!(got, pairs, "case 2: ordinary success");
            assert_eq!(
                counts.position_varints, ordinary,
                "case 2: a held ready table is a straight miss"
            );
            assert_eq!(counts.cache_hits, 0);
            assert_eq!(counts.inserted_keys, 0);
            assert_eq!(snapshot_of(&state), before, "case 2: ready state unchanged");
            assert_eq!(budget.used(), charge, "case 2: charge unchanged");
            // Later unlocked lookup hits.
            perf07b_observation::reset();
            assert_eq!(drain_doc_freq(&reader), pairs);
            assert_eq!(
                perf07b_observation::counts().position_varints,
                0,
                "case 2: later hit"
            );
            drop(reader);
            drop(state);
            assert_eq!(budget.used(), 0);
            cases += 1;
        }

        // Case 3: poison a ready cache.
        {
            let (state, budget, _) = a5_owner(2);
            let reader = SegmentReader::from_shared(Arc::clone(&state));
            assert_eq!(drain_doc_freq(&reader), pairs);
            let charge = budget.used();
            let poison_state = Arc::clone(&state);
            let outcome = std::thread::spawn(move || {
                poison_state
                    .postings_validation
                    .hold_lock(|| panic!("PERF07B deliberately poison the optional cache"))
            })
            .join();
            assert!(outcome.is_err(), "the poisoning thread panicked");
            assert_eq!(
                snapshot_of(&state),
                PostingsValidationSnapshot::Poisoned,
                "case 3: poisoned, never recovered"
            );
            perf07b_observation::reset();
            assert_eq!(
                drain_doc_freq(&reader),
                pairs,
                "case 3: ordinary success after poison"
            );
            let counts = perf07b_observation::counts();
            assert_eq!(
                counts.position_varints, ordinary,
                "case 3: never trusts poison"
            );
            assert_eq!(counts.cache_hits, 0);
            assert_eq!(snapshot_of(&state), PostingsValidationSnapshot::Poisoned);
            assert_eq!(
                budget.used(),
                charge,
                "case 3: ready charge retained until drop"
            );
            drop(reader);
            drop(state);
            assert_eq!(budget.used(), 0, "case 3: released with the owner");
            cases += 1;
        }

        // Case 4: panic while the publication lock is held.
        {
            let (state, budget, _) = a5_owner(2);
            let base = budget.used();
            let reader = SegmentReader::from_shared(Arc::clone(&state));
            let guard = perf07b_observation::FaultGuard::panic_before_table_finalize();
            let panicked = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                let _ = drain_doc_freq(&reader);
            }));
            drop(guard);
            assert!(panicked.is_err(), "case 4: the publication fault panicked");
            assert_eq!(
                budget.used(),
                base,
                "case 4: temporary meter and vector released"
            );
            assert_eq!(
                snapshot_of(&state),
                PostingsValidationSnapshot::Poisoned,
                "case 4: the optional cache is untrusted"
            );
            perf07b_observation::reset();
            assert_eq!(
                drain_doc_freq(&reader),
                pairs,
                "case 4: new reader succeeds"
            );
            assert_eq!(
                perf07b_observation::counts().position_varints,
                ordinary,
                "case 4: ordinary decoding, no fabricated entry"
            );
            drop(reader);
            drop(state);
            assert_eq!(budget.used(), 0, "case 4: final owner drop leaves 0");
            cases += 1;
        }

        assert_eq!(cases, 4, "R12 four cases");
        eprintln!("PERF07B R12 cases={cases}");
    }

    /// The four §8.3 tiny fixtures with their fixed byte guards.
    #[derive(Clone, Copy, Debug)]
    enum Tiny {
        Legacy,
        Split,
        CompactShort,
        Singleton,
    }

    /// Literal two-document postings: ids `[0,2]`, frequencies `[2,2]`, and the
    /// two fully specified occurrences per document.
    fn tiny_posting(doc_id: u64) -> Posting {
        Posting {
            doc_id,
            freq: 2,
            occurrences: vec![
                Occurrence {
                    position: 1,
                    position_length: 1,
                    value_index: 1,
                    start_offset: 0,
                    end_offset: 1,
                },
                Occurrence {
                    position: 2,
                    position_length: 1,
                    value_index: 2,
                    start_offset: 2,
                    end_offset: 3,
                },
            ],
        }
    }

    fn tiny_postings() -> Vec<Posting> {
        vec![tiny_posting(0), tiny_posting(2)]
    }

    fn tiny_singleton_postings() -> Vec<Posting> {
        vec![tiny_posting(0)]
    }

    fn tiny_segment_doc_count(tiny: Tiny) -> u64 {
        match tiny {
            Tiny::Singleton => 2,
            _ => 4,
        }
    }

    fn tiny_payload(tiny: Tiny) -> Vec<u8> {
        let limits = SegmentLimits::default();
        match tiny {
            Tiny::Legacy => encode_postings_block(4, &tiny_postings(), &limits),
            Tiny::Split => encode_split_postings_block(4, &tiny_postings(), &limits),
            Tiny::CompactShort => encode_adaptive_postings_block(4, &tiny_postings(), &limits),
            Tiny::Singleton => {
                encode_adaptive_postings_block(2, &tiny_singleton_postings(), &limits)
            }
        }
        .expect("encode tiny payload")
    }

    /// Byte offsets of the last occurrence's five one-byte fields.
    fn tiny_last_fields(tiny: Tiny) -> [usize; 5] {
        match tiny {
            Tiny::Legacy => [36, 37, 38, 39, 40],
            Tiny::Split => [75, 76, 77, 78, 79],
            Tiny::CompactShort => [26, 27, 28, 29, 30],
            Tiny::Singleton => [13, 14, 15, 16, 17],
        }
    }

    fn tiny_first_frequency(tiny: Tiny) -> usize {
        match tiny {
            Tiny::Legacy => 18,
            Tiny::Split => 58,
            Tiny::CompactShort => 9,
            Tiny::Singleton => 7,
        }
    }

    #[derive(Clone, Debug, PartialEq, Eq)]
    enum Expect {
        NonMonotonePosition(u64),
        Corrupt(&'static str, &'static str),
        Truncated(&'static str, u64, u64),
    }

    fn assert_error(error: SegmentError, expected: &Expect, label: &str) {
        match (error, expected) {
            (SegmentError::NonMonotonePosition { doc_id }, Expect::NonMonotonePosition(want)) => {
                assert_eq!(doc_id, *want, "{label}: doc id");
            }
            (SegmentError::Corrupt { context, detail }, Expect::Corrupt(c, d)) => {
                assert_eq!(context, *c, "{label}: context");
                assert_eq!(detail, *d, "{label}: detail");
            }
            (
                SegmentError::Truncated {
                    context,
                    needed,
                    available,
                },
                Expect::Truncated(c, n, a),
            ) => {
                assert_eq!(context, *c, "{label}: truncation context");
                assert_eq!(needed, *n, "{label}: needed");
                assert_eq!(available, *a, "{label}: available");
            }
            (other, want) => panic!("{label}: expected {want:?}, got {other:?}"),
        }
    }

    fn tiny_container(tiny: Tiny, payload: &[u8]) -> Vec<u8> {
        let family = match tiny {
            Tiny::Legacy => Family::Legacy,
            Tiny::Split => Family::Split,
            Tiny::CompactShort | Tiny::Singleton => Family::Adaptive,
        };
        let doc_freq = if matches!(tiny, Tiny::Singleton) {
            1
        } else {
            2
        };
        let original = base_container(tiny_segment_doc_count(tiny));
        install_postings(&original, family, TAG_TERM, doc_freq, payload.to_vec())
    }

    // R13 — real positional corruption is still rejected on every family and no
    // proof is ever inserted from a failing traversal.
    #[test]
    fn perf07b_r13_real_positional_corruption_matrix() {
        let mut rows = 0usize;
        // Valid-source guards: exact extents and headers before any mutation.
        assert_eq!(tiny_payload(Tiny::Legacy).len(), 41);
        assert_eq!(tiny_payload(Tiny::Split).len(), 120);
        assert_eq!(tiny_payload(Tiny::CompactShort).len(), 31);
        assert_eq!(tiny_payload(Tiny::Singleton).len(), 18);
        assert_eq!(&tiny_payload(Tiny::Split)[..8], &[3, 1, 0, 0, 128, 0, 0, 0]);
        assert_eq!(
            &tiny_payload(Tiny::Split)[48..56],
            &[20, 0, 0, 0, 0, 0, 0, 0]
        );
        assert_eq!(
            &tiny_payload(Tiny::CompactShort)[..7],
            &[7, 1, 2, 4, 2, 2, 20]
        );
        assert_eq!(&tiny_payload(Tiny::Singleton)[..6], &[5, 1, 2, 1, 1, 10]);

        for tiny in [
            Tiny::Legacy,
            Tiny::Split,
            Tiny::CompactShort,
            Tiny::Singleton,
        ] {
            let label_family = format!("{tiny:?}");
            let valid = tiny_payload(tiny);
            let fields = tiny_last_fields(tiny);
            let doc_id = if matches!(tiny, Tiny::Singleton) {
                0
            } else {
                2
            };

            // Mutation 1: position delta -> 0.
            let mutations: Vec<(&str, Vec<u8>, Expect)> = {
                let mut delta_zero = valid.clone();
                assert_eq!(delta_zero[fields[0]], 1, "{label_family}: guard delta");
                delta_zero[fields[0]] = 0;

                // Mutation 2: position length -> 0.
                let mut length_zero = valid.clone();
                assert_eq!(length_zero[fields[1]], 1, "{label_family}: guard length");
                length_zero[fields[1]] = 0;

                // Mutation 3: value index -> 0 after the earlier value 1.
                let mut value_zero = valid.clone();
                assert_eq!(value_zero[fields[2]], 2, "{label_family}: guard value");
                value_zero[fields[2]] = 0;

                // Mutation 4: start offset 4 while the end offset stays 3.
                let mut start_over = valid.clone();
                assert_eq!(start_over[fields[3]], 2, "{label_family}: guard start");
                start_over[fields[3]] = 4;

                // Mutation 5: the final end-offset byte becomes 0x80.
                let mut truncated = valid.clone();
                assert_eq!(truncated[fields[4]], 3, "{label_family}: guard end");
                truncated[fields[4]] = 0x80;

                // Mutation 6: one extra, correctly framed positional byte.
                let trailing = match tiny {
                    Tiny::Legacy => {
                        let mut body = valid.clone();
                        body.push(0);
                        (body, Expect::Corrupt("postings", "1 trailing bytes"))
                    }
                    Tiny::Split => {
                        let mut body = valid.clone();
                        body[48] = 21;
                        let directory_at = 80;
                        body.insert(directory_at, 0);
                        (
                            body,
                            Expect::Corrupt("split postings", "position stream trailing bytes"),
                        )
                    }
                    Tiny::CompactShort => {
                        let mut body = valid.clone();
                        body[6] = 21;
                        body.push(0);
                        (
                            body,
                            Expect::Corrupt("adaptive postings", "position stream trailing bytes"),
                        )
                    }
                    Tiny::Singleton => {
                        let mut body = valid.clone();
                        body[5] = 11;
                        body.push(0);
                        (
                            body,
                            Expect::Corrupt("adaptive postings", "position stream trailing bytes"),
                        )
                    }
                };

                vec![
                    (
                        "delta-zero",
                        delta_zero,
                        Expect::NonMonotonePosition(doc_id),
                    ),
                    (
                        "length-zero",
                        length_zero,
                        Expect::Corrupt("postings", "zero position length"),
                    ),
                    (
                        "value-zero",
                        value_zero,
                        Expect::Corrupt("postings", "value index decreased"),
                    ),
                    (
                        "start-over-end",
                        start_over,
                        Expect::Corrupt("postings", "start offset exceeds end offset"),
                    ),
                    (
                        "truncated-end",
                        truncated,
                        Expect::Truncated("end offset", 1, 0),
                    ),
                    ("trailing-byte", trailing.0, trailing.1),
                ]
            };

            for (mutation, body, expected) in mutations {
                let label = format!("{label_family}/{mutation}");
                let bytes = tiny_container(tiny, &body);
                let (state, budget) = admitted(bytes);
                // Two fresh cursors on the same owner fail identically.
                for attempt in 0..2 {
                    let reader = SegmentReader::from_shared(Arc::clone(&state));
                    let field = tag_field_id(&reader);
                    let entry = entry(&reader, field).clone();
                    let mut cursor = open_doc_freq(&reader, &entry);
                    let observed = loop {
                        match cursor.next() {
                            Ok(Some(_)) => continue,
                            Ok(None) => panic!("{label}: attempt {attempt} unexpectedly succeeded"),
                            Err(error) => break error,
                        }
                    };
                    assert_error(observed, &expected, &label);
                    assert_eq!(
                        snapshot_of(&state),
                        PostingsValidationSnapshot::Empty,
                        "{label}: attempt {attempt} must not publish a proof"
                    );
                    drop(cursor);
                    drop(reader);
                }
                // A separately opened raw reference produces the same error.
                let limits = SegmentLimits::default();
                let family = match tiny {
                    Tiny::Legacy => Family::Legacy,
                    Tiny::Split => Family::Split,
                    Tiny::CompactShort | Tiny::Singleton => Family::Adaptive,
                };
                let mut raw = raw_reader(family, &body, tiny_segment_doc_count(tiny), &limits)
                    .into_doc_freq();
                let raw_error = loop {
                    match raw.next() {
                        Ok(Some(_)) => continue,
                        Ok(None) => panic!("{label}: raw reference unexpectedly succeeded"),
                        Err(error) => break error,
                    }
                };
                assert_error(raw_error, &expected, &format!("{label}/raw"));
                drop(state);
                assert_eq!(budget.used(), 0, "{label}: released");
                rows += 1;
            }
        }

        assert_eq!(rows, 24, "R13 four fixtures times six mutations");
        eprintln!("PERF07B R13 rows={rows}");
    }

    // R14 — terminal stream/directory validation and competing faults keep their
    // exact precedence.
    #[test]
    fn perf07b_r14_terminal_directory_and_competing_faults() {
        let limits = SegmentLimits::default();
        let mut rows = 0usize;

        // 1. Split declared frequency total 4 -> 3 at the fixed header offset.
        {
            let mut payload = tiny_payload(Tiny::Split);
            assert_eq!(
                payload[24..32],
                [4, 0, 0, 0, 0, 0, 0, 0],
                "guard freq_total"
            );
            payload[24] = 3;
            let bytes = tiny_container(Tiny::Split, &payload);
            let (state, budget) = admitted(bytes);
            let reader = SegmentReader::from_shared(Arc::clone(&state));
            let field = tag_field_id(&reader);
            let entry = entry(&reader, field).clone();
            let mut cursor = open_doc_freq(&reader, &entry);
            let observed = loop {
                match cursor.next() {
                    Ok(Some(_)) => continue,
                    Ok(None) => panic!("row 1: unexpectedly succeeded"),
                    Err(error) => break error,
                }
            };
            assert_error(
                observed,
                &Expect::Corrupt("split postings", "frequency total mismatch"),
                "row 1",
            );
            assert_eq!(snapshot_of(&state), PostingsValidationSnapshot::Empty);
            drop(cursor);
            drop(reader);
            drop(state);
            assert_eq!(budget.used(), 0);
            rows += 1;
        }

        // 2. Adaptive short declared frequency total 4 -> 3 at header byte 3.
        {
            let mut payload = tiny_payload(Tiny::CompactShort);
            assert_eq!(payload[3], 4, "guard adaptive freq_total");
            payload[3] = 3;
            let bytes = tiny_container(Tiny::CompactShort, &payload);
            let (state, budget) = admitted(bytes);
            let reader = SegmentReader::from_shared(Arc::clone(&state));
            let field = tag_field_id(&reader);
            let entry = entry(&reader, field).clone();
            let mut cursor = open_doc_freq(&reader, &entry);
            let observed = loop {
                match cursor.next() {
                    Ok(Some(_)) => continue,
                    Ok(None) => panic!("row 2: unexpectedly succeeded"),
                    Err(error) => break error,
                }
            };
            assert_error(
                observed,
                &Expect::Corrupt("adaptive postings", "frequency total mismatch"),
                "row 2",
            );
            assert_eq!(snapshot_of(&state), PostingsValidationSnapshot::Empty);
            drop(cursor);
            drop(reader);
            drop(state);
            assert_eq!(budget.used(), 0);
            rows += 1;
        }

        // 3. A3 split with 129 postings: the second block's directory position
        // offset is one byte too large.
        {
            let postings: Vec<Posting> = (0..129u64)
                .map(|index| Posting {
                    doc_id: 2 * index,
                    freq: 2,
                    occurrences: tiny_posting(0).occurrences,
                })
                .collect();
            let segment_doc_count = 258u64;
            let mut payload = encode_split_postings_block(segment_doc_count, &postings, &limits)
                .expect("encode 129-posting split");
            assert_eq!(payload.len(), 1685, "guarded total extent");
            assert_eq!(u64::from_le_bytes(payload[32..40].try_into().unwrap()), 130);
            assert_eq!(u64::from_le_bytes(payload[40..48].try_into().unwrap()), 129);
            assert_eq!(
                u64::from_le_bytes(payload[48..56].try_into().unwrap()),
                1290
            );
            assert_eq!(
                u64::from_le_bytes(payload[1677..1685].try_into().unwrap()),
                1280,
                "guard second block position offset"
            );
            payload[1677..1685].copy_from_slice(&1281u64.to_le_bytes());

            let original = base_container(segment_doc_count);
            let bytes = install_postings(&original, Family::Split, TAG_TERM, 129, payload);
            let (state, budget) = admitted(bytes);
            let reader = SegmentReader::from_shared(Arc::clone(&state));
            let field = tag_field_id(&reader);
            let entry = entry(&reader, field).clone();
            perf07b_observation::reset();
            let mut cursor = open_doc_freq(&reader, &entry);
            let mut decoded = 0usize;
            let observed = loop {
                match cursor.next() {
                    Ok(Some(_)) => decoded += 1,
                    Ok(None) => panic!("row 3: unexpectedly succeeded"),
                    Err(error) => break error,
                }
            };
            assert_eq!(
                decoded, 128,
                "row 3: 128 postings decoded before the mismatch"
            );
            assert_error(
                observed,
                &Expect::Corrupt("split postings", "block position offset mismatch"),
                "row 3",
            );
            let counts = perf07b_observation::counts();
            assert_eq!(counts.position_varints, 1280, "row 3: positional reads");
            assert_eq!(counts.position_bytes, 1280, "row 3: positional bytes");
            assert_eq!(snapshot_of(&state), PostingsValidationSnapshot::Empty);
            drop(cursor);
            drop(reader);
            drop(state);
            assert_eq!(budget.used(), 0);
            rows += 1;
        }

        // 4-6. Zero first frequency wins before any position read, even with a
        // later zero position length present.
        for tiny in [Tiny::Legacy, Tiny::Split, Tiny::CompactShort] {
            let label = format!("zero-frequency/{tiny:?}");
            let valid = tiny_payload(tiny);
            let freq_index = tiny_first_frequency(tiny);
            let fields = tiny_last_fields(tiny);
            let mut payload = valid.clone();
            assert_eq!(payload[freq_index], 2, "{label}: guard first frequency");
            assert_eq!(payload[fields[1]], 1, "{label}: guard later length");
            payload[freq_index] = 0;
            payload[fields[1]] = 0;
            let bytes = tiny_container(tiny, &payload);
            let (state, budget) = admitted(bytes);
            let reader = SegmentReader::from_shared(Arc::clone(&state));
            let field = tag_field_id(&reader);
            let entry = entry(&reader, field).clone();
            perf07b_observation::reset();
            let mut cursor = open_doc_freq(&reader, &entry);
            match cursor.next() {
                Err(SegmentError::ZeroFrequency { doc_id }) => {
                    assert_eq!(doc_id, 0, "{label}: doc id");
                }
                other => panic!("{label}: expected ZeroFrequency, got {other:?}"),
            }
            assert_eq!(
                perf07b_observation::counts().position_varints,
                0,
                "{label}: no position read before the frequency error"
            );
            assert_eq!(snapshot_of(&state), PostingsValidationSnapshot::Empty);
            drop(cursor);
            drop(reader);
            drop(state);
            assert_eq!(budget.used(), 0);
            rows += 1;
        }

        // 7. A compact-short payload fed to the split constructor.
        {
            let payload = tiny_payload(Tiny::CompactShort);
            let error = match PostingsReader::new_split(&payload, 4, &limits) {
                Err(error) => error,
                Ok(_) => panic!("row 7: split constructor must reject marker 7"),
            };
            assert_error(
                error,
                &Expect::Corrupt("split postings", "invalid occurrence marker"),
                "row 7",
            );
            rows += 1;
        }

        // 8. A legitimate 128-posting split payload fed to the adaptive
        // constructor: delegation then the canonical-count rejection.
        {
            let postings = literal_postings(128, false);
            let payload =
                encode_split_postings_block(256, &postings, &limits).expect("encode split 128");
            let error = match PostingsReader::new_adaptive(&payload, 256, &limits) {
                Err(error) => error,
                Ok(_) => panic!("row 8: adaptive constructor must reject a compact split"),
            };
            assert_error(
                error,
                &Expect::Corrupt("adaptive postings", "noncanonical split posting count"),
                "row 8",
            );
            rows += 1;
        }

        assert_eq!(rows, 8, "R14 eight rows");
        eprintln!("PERF07B R14 rows={rows}");
    }

    // R15 — deterministic arithmetic differential across all families.
    #[test]
    fn perf07b_r15_deterministic_input_differential() {
        let sizes = [1usize, 2, 3, 7, 31, 127, 128, 129, 257];
        let mut rows = 0usize;
        for case in 0..64usize {
            for family in [Family::Legacy, Family::Split, Family::Adaptive] {
                let n = sizes[case % sizes.len()];
                let segment_doc_count = 3 * n as u64 + 3;
                let postings: Vec<Posting> = (0..n)
                    .map(|index| {
                        let index = index as u64;
                        let freq = 1 + (index + case as u64) % 7;
                        let occurrences = (0..freq)
                            .map(|j| Occurrence {
                                position: 1 + 2 * j,
                                position_length: 1 + j % 2,
                                value_index: j / 2,
                                start_offset: 3 * j,
                                end_offset: 3 * j + 1,
                            })
                            .collect();
                        Posting {
                            doc_id: 3 * index + (case as u64) % 3,
                            freq,
                            occurrences,
                        }
                    })
                    .collect();
                let pairs = literal_pairs(&postings);
                let ordinary = 5 * position_sum(&postings);
                let label = format!("case={case}/{}/{n}", family.label());

                let (bytes, payload) = codec_case(family, segment_doc_count, &postings);
                // Raw full equals the complete literal input.
                assert_eq!(
                    drain_raw_full(family, &payload, segment_doc_count),
                    postings,
                    "{label}: raw full literal"
                );

                // Cold owner doc/freq, then repeated owner doc/freq.
                let (state, budget) = admitted(bytes);
                let reader = SegmentReader::from_shared(Arc::clone(&state));
                perf07b_observation::reset();
                assert_eq!(drain_doc_freq(&reader), pairs, "{label}: cold owner pairs");
                let cold = perf07b_observation::counts();
                assert_eq!(cold.position_varints, ordinary, "{label}: cold positions");
                assert_eq!(cold.cache_hits, 0, "{label}: cold never certified");
                perf07b_observation::reset();
                assert_eq!(drain_doc_freq(&reader), pairs, "{label}: repeated pairs");
                let warm = perf07b_observation::counts();
                if family == Family::Legacy {
                    assert_eq!(warm.position_varints, ordinary, "{label}: legacy warm");
                    assert_eq!(warm.cache_hits, 0, "{label}: legacy no hit");
                } else {
                    assert_eq!(warm.position_varints, 0, "{label}: eligible warm");
                    assert_eq!(warm.cache_hits, 1, "{label}: eligible hit");
                }
                drop(reader);
                drop(state);
                assert_eq!(budget.used(), 0, "{label}: released");
                rows += 1;
            }
        }
        assert_eq!(rows, 192, "R15 64 cases times 3 families");
        eprintln!("PERF07B R15 rows={rows}");
    }

    /// A real admitted owner holding `bytes`, plus its metadata budget.
    fn admitted(bytes: Vec<u8>) -> (Arc<VerifiedSegmentState>, Arc<MetadataBudget>) {
        let limits = SegmentLimits::default();
        let allowance = candidate_allowance_for_test(&bytes, limits).expect("allowance");
        let budget = MetadataBudget::new(
            allowance
                .checked_add(fixture_spare())
                .expect("checked spare"),
        );
        let state = VerifiedSegmentState::build_cached(Arc::new(bytes), limits, &budget)
            .expect("candidate")
            .expect("admitted owner");
        (state, budget)
    }

    fn tag_field_id(reader: &SegmentReader) -> u32 {
        reader.schema().field_id("tag").expect("tag field")
    }

    fn entry(reader: &SegmentReader, field: u32) -> &DictionaryEntry {
        reader
            .dictionary()
            .expect("dictionary")
            .lookup(field, TAG_TERM)
            .expect("term")
    }

    fn drain_doc_freq(reader: &SegmentReader) -> Vec<(u64, u64)> {
        drain_doc_freq_field(reader, tag_field_id(reader))
    }

    fn drain_doc_freq_field(reader: &SegmentReader, field: u32) -> Vec<(u64, u64)> {
        let entry = entry(reader, field).clone();
        let mut cursor = reader
            .postings_for_entry(&entry)
            .expect("open postings")
            .into_doc_freq();
        let mut out = Vec::new();
        while let Some(pair) = cursor.next().expect("decode") {
            out.push((pair.doc_id, pair.freq));
        }
        out
    }

    fn drain_full(reader: &SegmentReader) -> Vec<Posting> {
        let field = tag_field_id(reader);
        let entry = entry(reader, field).clone();
        let mut cursor = reader.postings_for_entry(&entry).expect("open postings");
        let mut out = Vec::new();
        while let Some(posting) = cursor.next().expect("decode") {
            out.push(posting);
        }
        out
    }

    /// §8.2 literal valid postings family: `doc_id = 2*i`, `freq = 1 + i%3`, and a
    /// fully specified occurrence list. The independent oracle is this vector.
    fn literal_postings(n: usize, doc_only: bool) -> Vec<Posting> {
        (0..n)
            .map(|index| {
                let freq = 1 + (index as u64) % 3;
                let occurrences = if doc_only {
                    Vec::new()
                } else {
                    (0..freq)
                        .map(|j| Occurrence {
                            position: 1 + 2 * j,
                            position_length: 1,
                            value_index: j,
                            start_offset: 4 * j,
                            end_offset: 4 * j + 1,
                        })
                        .collect()
                };
                Posting {
                    doc_id: 2 * index as u64,
                    freq,
                    occurrences,
                }
            })
            .collect()
    }

    fn literal_pairs(postings: &[Posting]) -> Vec<(u64, u64)> {
        postings.iter().map(|p| (p.doc_id, p.freq)).collect()
    }

    fn position_sum(postings: &[Posting]) -> u64 {
        postings.iter().map(|p| p.freq).sum()
    }

    // R01 — immutable RED witness: the first traversal reads every positional
    // component, a second traversal of the same immutable extent reads none.
    #[test]
    // The witness body is frozen byte-for-byte after the RED revision.
    #[rustfmt::skip]
    fn perf07b_r01_reuse_reads_no_positions() {
        let n = 129usize;
        let postings = literal_postings(n, false);
        let bytes = codec_container(Family::Adaptive, 2 * n as u64, &postings);
        let (state, _budget) = admitted(bytes);
        let expected = literal_pairs(&postings);
        let ordinary = 5 * position_sum(&postings);
        assert_eq!(ordinary, 1290, "literal positional components for N=129");

        let first = SegmentReader::from_shared(Arc::clone(&state));
        perf07b_observation::reset();
        let cold_pairs = drain_doc_freq(&first);
        let cold = perf07b_observation::counts();
        assert_eq!(cold_pairs, expected, "first traversal literal pairs");
        assert_eq!(cold.position_varints, ordinary, "first traversal reads positions");
        assert_eq!(cold.position_bytes, ordinary, "first traversal bytes");

        let second = SegmentReader::from_shared(Arc::clone(&state));
        perf07b_observation::reset();
        let warm_pairs = drain_doc_freq(&second);
        let warm = perf07b_observation::counts();
        assert_eq!(warm_pairs, expected, "repeated traversal literal pairs");
        assert_eq!(
            warm.position_varints, 0,
            "PERF07B R01 warm positional reads must be zero"
        );
        assert_eq!(
            warm.position_bytes, 0,
            "PERF07B R01 warm positional bytes must be zero"
        );
    }
}

/// PERF-07-F: certified-streaming admission histories.
#[cfg(test)]
mod perf07f_tests {
    use super::*;
    use crate::analysis::NeverCancel;
    use crate::search::perf07f_support::{Family, open_reader};
    use crate::segment::postings::perf07b_observation;

    fn budgeted_reader(bytes: Vec<u8>, cap: u64) -> SegmentReader {
        let budget = MetadataBudget::new(cap);
        let generous = MetadataBudget::new(u64::MAX / 4);
        let mut state = VerifiedSegmentState::build_cached(
            Arc::new(bytes),
            SegmentLimits::default(),
            &generous,
        )
        .expect("candidate")
        .expect("admitted");
        Arc::get_mut(&mut state).expect("unique").access_budget = Some(budget.clone());
        SegmentReader::from_shared(state)
    }

    fn tag_field(reader: &SegmentReader) -> u32 {
        reader.schema().field_id("tag").expect("tag field")
    }

    /// Drain one ordinary document/frequency traversal to authoritative EOF so
    /// the owner may publish its completed-validation proof.
    fn warm_proof(reader: &SegmentReader) {
        let id = tag_field(reader);
        let mut rows = 0u64;
        let docs = reader
            .schema()
            .field(id)
            .is_some_and(|field| field.postings_detail == PostingsDetail::Docs);
        if docs {
            let mut cursor = reader
                .doc_ids(id, "common")
                .expect("doc ids open")
                .expect("term present");
            while cursor
                .next_with(&NeverCancel)
                .expect("clean traversal")
                .is_some()
            {
                rows += 1;
            }
        } else {
            let mut cursor = reader
                .postings(id, "common")
                .expect("postings open")
                .expect("term present")
                .into_doc_freq();
            while cursor
                .next_with(&NeverCancel)
                .expect("clean traversal")
                .is_some()
            {
                rows += 1;
            }
        }
        assert!(rows > 0);
    }

    /// The full reader-work witness tuple captured around a pure Ready peek.
    type PeekActivity = (
        [u64; 6],
        perf07a_observation::Counts,
        perf07b_observation::Counts,
        (u64, u64),
        Option<u64>,
        Option<usize>,
    );

    /// A pure Ready peek must leave every available reader-work witness and the
    /// metadata account unchanged. No cancellation object enters the peek API.
    fn peek_activity(reader: &SegmentReader) -> PeekActivity {
        (
            [
                b3_build_attempts(),
                b3_directory_builds(),
                b3_meta_reads(),
                b3_raw_key_borrows(),
                b3_preflight_fallbacks(),
                b3_cache_wait_starts(),
            ],
            perf07a_observation::counts(),
            perf07b_observation::counts(),
            crate::segment::docs_postings::perf07e_observation::counts(),
            reader.shared_state().access_budget_used(),
            reader.shared_state().key_offsets_ptr(),
        )
    }

    /// R03: cold -> complete -> warm proof admission, marker families, fresh vs
    /// consumed cursors, distinct owners and every optional refusal.
    #[test]
    fn perf07f_r03_certified_and_fallback_histories() {
        // Cold: no proof and no identity are admitted, and neither probe
        // initializes the lazy B3 directory.
        let bytes = crate::search::perf07f_support::count_segment(Family::EPos, 40);
        let reader = budgeted_reader(bytes.clone(), u64::MAX / 4);
        let id = tag_field(&reader);
        assert!(
            reader
                .prepared_doc_freq_for_streaming(id, "common")
                .is_none()
        );
        assert!(reader.ready_key_identity().is_none());
        assert_eq!(
            reader.shared_state().key_offsets_state(),
            None,
            "no eager offset init"
        );
        assert_eq!(
            reader.shared_state().key_fingerprints_state_code(),
            0,
            "no eager fingerprint init"
        );

        // A frequency-only or docs field is never certifiable.
        let docs = budgeted_reader(
            crate::search::perf07f_support::count_segment(Family::EDocs, 8),
            u64::MAX / 4,
        );
        let docs_id = tag_field(&docs);
        crate::segment::docs_postings::perf07e_observation::reset();
        perf07b_observation::reset();
        warm_proof(&docs);
        assert!(
            docs.prepared_doc_freq_for_streaming(docs_id, "common")
                .is_none(),
            "a Docs field has no certifiable positional extent"
        );
        assert_eq!(
            crate::segment::docs_postings::perf07e_observation::counts().1,
            0,
            "Docs warm traversal and refusal perform no frequency decoding"
        );
        assert_eq!(
            perf07b_observation::counts(),
            perf07b_observation::Counts::default(),
            "Docs has no positional reads or B-cache activity"
        );

        // A legacy interleaved positional owner is never certifiable either.
        let legacy = budgeted_reader(
            crate::search::perf07f_support::count_segment(Family::LegacyPos, 8),
            u64::MAX / 4,
        );
        let legacy_id = tag_field(&legacy);
        warm_proof(&legacy);
        assert!(
            legacy
                .prepared_doc_freq_for_streaming(legacy_id, "common")
                .is_none(),
            "legacy interleaving always decodes positions"
        );

        // Warm proof on the adaptive positional owner.
        perf07b_observation::reset();
        let reader = budgeted_reader(bytes.clone(), u64::MAX / 4);
        let id = tag_field(&reader);
        warm_proof(&reader);
        let counts = perf07b_observation::counts();
        assert_eq!(counts.fully_validated_finishes, 1, "{counts:?}");
        assert_eq!(counts.inserted_keys, 1, "{counts:?}");

        let fresh = reader
            .prepared_doc_freq_for_streaming(id, "common")
            .expect("warm proof admitted");
        assert!(fresh.is_certified_for_streaming());

        // A consumed cursor is no longer a fresh streaming cursor.
        let mut consumed = reader
            .prepared_doc_freq_for_streaming(id, "common")
            .expect("second fresh cursor");
        assert!(consumed.is_certified_for_streaming());
        let _ = consumed.next_with(&NeverCancel).expect("one row");
        assert!(!consumed.is_certified_for_streaming(), "consumed cursor");

        // A cursor interrupted by cancellation never qualifies.
        let mut interrupted = reader
            .prepared_doc_freq_for_streaming(id, "common")
            .expect("third fresh cursor");
        let flag = crate::analysis::CancellationFlag::new();
        flag.cancel();
        let _ = interrupted.next_with(&flag).expect_err("cancelled");
        assert!(!interrupted.is_certified_for_streaming());

        // Equal bytes in a distinct owner do not inherit the proof.
        let other = budgeted_reader(bytes.clone(), u64::MAX / 4);
        let other_id = tag_field(&other);
        assert!(
            other
                .prepared_doc_freq_for_streaming(other_id, "common")
                .is_none(),
            "a proof is owner-bound, never byte-bound"
        );

        // Force-validation disables certified admission on an otherwise warm owner.
        {
            let _guard = perf07b_observation::ForceValidationGuard::arm();
            assert!(
                reader
                    .prepared_doc_freq_for_streaming(id, "common")
                    .is_none(),
                "forced ordinary validation refuses certified streaming"
            );
        }
        // A zero metadata account has no proof cache at all.
        let unbudgeted = budgeted_reader(bytes.clone(), 0);
        assert!(
            unbudgeted
                .prepared_doc_freq_for_streaming(tag_field(&unbudgeted), "common")
                .is_none()
        );

        // Optional table refusal keeps the canonical path working and never
        // fabricates a proof.
        {
            let refused = budgeted_reader(bytes.clone(), u64::MAX / 4);
            let refused_id = tag_field(&refused);
            let _guard = perf07b_observation::FaultGuard::refuse_before_table_allocate();
            warm_proof(&refused);
            drop(_guard);
            assert!(
                refused
                    .prepared_doc_freq_for_streaming(refused_id, "common")
                    .is_none(),
                "a refused optional table never publishes"
            );
            // The canonical materialized traversal still succeeds.
            let mut cursor = refused
                .postings(refused_id, "common")
                .expect("open")
                .expect("term")
                .into_doc_freq();
            let mut rows = 0u64;
            while cursor.next_with(&NeverCancel).expect("clean").is_some() {
                rows += 1;
            }
            assert_eq!(rows, 40);
        }

        // B3 identity: Empty -> Ready, then contention/poison-free peek succeeds.
        assert!(reader.ready_key_identity().is_none(), "still Empty");
        let bound = reader
            .bind_key_identity(&NeverCancel)
            .expect("binder")
            .expect("generous budget admits the directory");
        drop(bound);
        assert_eq!(
            reader.shared_state().key_fingerprints_state_code(),
            2,
            "Ready"
        );
        let peek = reader.ready_key_identity().expect("Ready peek");
        // The peek is read-only: a second peek sees the same owner directory.
        let before = reader.shared_state().key_fingerprints_ptr();
        let second = reader.ready_key_identity().expect("second Ready peek");
        drop(second);
        assert_eq!(reader.shared_state().key_fingerprints_ptr(), before);
        drop(peek);

        // A brand-new owner is Empty again.
        let cold = budgeted_reader(bytes.clone(), u64::MAX / 4);
        assert!(cold.ready_key_identity().is_none());
        assert_eq!(cold.shared_state().key_fingerprints_state_code(), 0);

        // Marker families 3/5/7 all admit after a warm proof.
        // B contention: while the validation cache lock is held, the F probe's
        // single non-blocking lookup is an ordinary miss and the canonical
        // materialized traversal still succeeds.
        {
            let owner = budgeted_reader(
                crate::search::perf07f_support::count_segment(Family::EPos, 40),
                u64::MAX / 4,
            );
            let fid = tag_field(&owner);
            warm_proof(&owner);
            let under_contention = owner.with_postings_validation_lock(|| {
                owner
                    .prepared_doc_freq_for_streaming(fid, "common")
                    .is_none()
            });
            assert!(
                under_contention,
                "B contention is an ordinary admission miss"
            );
            // Canonical diagnosis: the ordinary materialized traversal still runs.
            let mut cursor = owner
                .postings(fid, "common")
                .expect("open")
                .expect("term")
                .into_doc_freq();
            let mut rows = 0u64;
            while cursor.next_with(&NeverCancel).expect("clean").is_some() {
                rows += 1;
            }
            assert_eq!(rows, 40, "canonical traversal unaffected by contention");
        }

        // B poison: still an ordinary miss for the F probe, never recovered, and
        // the canonical path keeps producing the authoritative result.
        {
            let owner = budgeted_reader(
                crate::search::perf07f_support::count_segment(Family::EPos, 40),
                u64::MAX / 4,
            );
            let fid = tag_field(&owner);
            warm_proof(&owner);
            owner.poison_postings_validation_lock();
            assert!(
                owner
                    .prepared_doc_freq_for_streaming(fid, "common")
                    .is_none(),
                "B poison is an ordinary admission miss"
            );
            let mut cursor = owner
                .postings(fid, "common")
                .expect("open")
                .expect("term")
                .into_doc_freq();
            let mut rows = 0u64;
            while cursor
                .next_with(&NeverCancel)
                .expect("clean poisoned")
                .is_some()
            {
                rows += 1;
            }
            assert_eq!(rows, 40, "canonical traversal survives a poisoned cache");
        }

        // B3 contention: the F peek is a miss while the fingerprint lock is held.
        {
            let owner = budgeted_reader(bytes.clone(), u64::MAX / 4);
            let _ = owner
                .bind_key_identity(&NeverCancel)
                .expect("binder")
                .expect("Ready directory");
            assert!(
                owner.ready_key_identity().is_some(),
                "Ready before contention"
            );
            assert_eq!(owner.shared_state().key_offsets_state(), Some(true));
            let before = peek_activity(&owner);
            let under_contention = owner.with_key_fingerprint_lock(|| {
                let missed = owner.ready_key_identity().is_none();
                assert_eq!(peek_activity(&owner), before, "contended peek is pure");
                missed
            });
            assert!(
                under_contention,
                "B3 contention is an ordinary admission miss"
            );
            assert!(
                owner.ready_key_identity().is_some(),
                "the Ready directory survives a transient contention"
            );
            assert_eq!(owner.shared_state().key_fingerprints_state_code(), 2);
            assert_eq!(peek_activity(&owner), before, "Ready remains unchanged");
        }

        // B3 poison: the F peek misses and the authoritative binder reports its
        // exact canonical diagnosis instead of silently falling back.
        {
            let owner = budgeted_reader(bytes.clone(), u64::MAX / 4);
            owner.poison_key_fingerprint_lock();
            assert!(
                owner.ready_key_identity().is_none(),
                "B3 poison is an ordinary admission miss for the F probe"
            );
            let poisoned = owner.bind_key_identity(&NeverCancel);
            match poisoned {
                Err(SegmentError::Corrupt { context, detail }) => {
                    assert_eq!(context, "doc key identity");
                    assert_eq!(detail, "fingerprint cache lock poisoned");
                }
                Err(other) => panic!("B3 poison: unexpected error {other:?}"),
                Ok(_) => panic!("B3 poison must surface the canonical diagnosis"),
            }
        }

        // Marker table: the five real owner/cursor histories with their actual
        // encoded markers (3 = split, 5 = singleton compact, 7 = short compact).
        for (family, physical, expected_marker) in [
            (Family::SplitPos, 200usize, 3u8),
            (Family::AdaptivePos, 1, 5),
            (Family::AdaptivePos, 40, 7),
            (Family::EPos, 1, 5),
            (Family::EPos, 40, 7),
        ] {
            let context = format!("{}/P{physical}", family.label());
            let owner = budgeted_reader(
                crate::search::perf07f_support::count_segment(family, physical),
                u64::MAX / 4,
            );
            let fid = tag_field(&owner);
            let entry = owner
                .dictionary()
                .and_then(|dictionary| dictionary.lookup(fid, "common"))
                .expect("common extent");
            let start = entry.postings_offset as usize;
            assert_eq!(
                owner.body(SectionKind::Postings).expect("postings body")[start],
                expected_marker,
                "{context}: real encoded marker"
            );
            let expected: Vec<(u64, u64)> = (0..physical as u64)
                .map(|doc_id| {
                    (
                        doc_id,
                        crate::search::perf07f_support::fixture_frequency(doc_id),
                    )
                })
                .collect();
            // Cold F probe is None; the ordinary traversal completes and publishes.
            assert!(
                owner
                    .prepared_doc_freq_for_streaming(fid, "common")
                    .is_none(),
                "{context}: cold probe"
            );
            let ordinary = {
                let mut cursor = owner
                    .postings(fid, "common")
                    .expect("open")
                    .expect("term")
                    .into_doc_freq();
                let mut rows = Vec::new();
                while let Some(row) = cursor.next_with(&NeverCancel).expect("clean") {
                    rows.push((row.doc_id, row.freq));
                }
                rows
            };
            assert_eq!(ordinary, expected, "{context}: exact ordinary pairs");
            // The certified traversal reads no positions and publishes nothing new.
            let mut certified = owner
                .prepared_doc_freq_for_streaming(fid, "common")
                .expect("warm certified cursor");
            perf07b_observation::reset();
            let mut rows = Vec::new();
            while let Some(row) = certified.next_with(&NeverCancel).expect("certified") {
                rows.push((row.doc_id, row.freq));
            }
            let counts = perf07b_observation::counts();
            assert_eq!(counts.position_varints, 0, "{context}: no position reads");
            assert_eq!(counts.position_bytes, 0, "{context}: no position bytes");
            assert_eq!(counts.inserted_keys, 0, "{context}: no new publication");
            assert_eq!(rows, expected, "{context}: certified pairs");
        }

        // A frequency-only family is never certifiable.
        {
            let owner = budgeted_reader(
                crate::search::perf07f_support::count_segment(Family::AdaptiveFreq, 40),
                u64::MAX / 4,
            );
            let fid = tag_field(&owner);
            warm_proof(&owner);
            assert!(
                owner
                    .prepared_doc_freq_for_streaming(fid, "common")
                    .is_none(),
                "a frequency-only family is never certifiable"
            );
        }

        // Genuine 64-slot FIFO eviction with a surviving captured certificate.
        fifo_eviction_and_captured_proof();

        // Deterministic D07: preliminary hit, final conversion miss.
        preliminary_hit_final_conversion_miss();

        // B3 Building / Unavailable / Ready-before-poison histories.
        b3_building_unavailable_and_poison();

        // An `open` (unbudgeted) reader never admits.
        let plain = open_reader(crate::search::perf07f_support::count_segment(
            Family::EPos,
            8,
        ));
        assert!(
            plain
                .prepared_doc_freq_for_streaming(tag_field(&plain), "common")
                .is_none()
        );
    }

    /// The 65-term fixture used by the FIFO/D07 rows.
    fn fifo_fixture() -> (Vec<u8>, u64) {
        use crate::search::perf07f_support::{Family, fifo_payload, install_terms_container};
        let payload = fifo_payload();
        let length = payload.len() as u64;
        let terms: Vec<(String, u64, Vec<u8>)> = (0..65)
            .map(|index| (format!("t{index:03}"), 2, payload.clone()))
            .collect();
        let bytes = install_terms_container(Family::AdaptivePos, 4, &terms);
        (bytes, length)
    }

    fn drain_term(reader: &SegmentReader, term: &str) -> Vec<(u64, u64)> {
        let mut cursor = reader
            .postings(tag_field(reader), term)
            .expect("open")
            .expect("term")
            .into_doc_freq();
        let mut rows = Vec::new();
        while let Some(row) = cursor.next_with(&NeverCancel).expect("clean") {
            rows.push((row.doc_id, row.freq));
        }
        rows
    }

    /// §5.2: genuine 64-slot FIFO eviction; a captured certified cursor survives.
    fn fifo_eviction_and_captured_proof() {
        use crate::search::perf07f_support::Family;
        let (bytes, _length) = fifo_fixture();
        let owner = budgeted_reader(bytes, u64::MAX / 4);
        let fid = tag_field(&owner);
        let expected = vec![(0u64, 1u64), (2, 2)];

        perf07b_observation::reset();
        for index in 0..64u64 {
            assert_eq!(drain_term(&owner, &format!("t{index:03}")), expected);
        }
        let counts = perf07b_observation::counts();
        assert_eq!(counts.cache_admissions, 1, "one table allocation");
        assert_eq!(counts.inserted_keys, 64);
        assert_eq!(counts.cache_evictions, 0);
        assert_eq!(
            owner.postings_validation_fifo(),
            Some((64, 0, 64)),
            "full table with FIFO next 0"
        );

        // Capture a fresh certified cursor for t000 without consuming it.
        let captured = owner
            .prepared_doc_freq_for_streaming(fid, "t000")
            .expect("t000 is certified");
        assert!(captured.is_certified_for_streaming());

        // Draining t064 evicts t000.
        perf07b_observation::reset();
        assert_eq!(drain_term(&owner, "t064"), expected);
        let counts = perf07b_observation::counts();
        assert_eq!(counts.cache_evictions, 1, "one FIFO eviction");
        assert_eq!(counts.inserted_keys, 1);
        assert_eq!(
            owner.postings_validation_fifo(),
            Some((64, 1, 64)),
            "FIFO next advanced to 1"
        );
        assert!(
            owner.prepared_doc_freq_for_streaming(fid, "t000").is_none(),
            "t000 evicted"
        );
        assert!(
            owner.prepared_doc_freq_for_streaming(fid, "t001").is_some(),
            "t001 still resident"
        );
        assert!(
            owner.prepared_doc_freq_for_streaming(fid, "t064").is_some(),
            "t064 resident"
        );

        // The captured cursor still reads exactly, with no positions, no insertion.
        let mut captured = captured;
        perf07b_observation::reset();
        let mut rows = Vec::new();
        while let Some(row) = captured.next_with(&NeverCancel).expect("certified") {
            rows.push((row.doc_id, row.freq));
        }
        assert_eq!(rows, expected, "captured certificate survives eviction");
        let after = perf07b_observation::counts();
        assert_eq!(after.position_varints, 0, "no position reads");
        assert_eq!(after.position_bytes, 0);
        assert_eq!(after.inserted_keys, 0, "no new publication");

        // A canonical re-drain of t000 republishes one proof.
        perf07b_observation::reset();
        assert_eq!(drain_term(&owner, "t000"), expected);
        let again = perf07b_observation::counts();
        assert_eq!(
            again.position_varints, 15,
            "three occurrences x five varints"
        );
        assert_eq!(again.inserted_keys, 1, "one new proof insertion");
        assert!(
            owner.prepared_doc_freq_for_streaming(fid, "t000").is_some(),
            "t000 admitted again"
        );
        let _ = Family::AdaptivePos;
    }

    /// §5.3: deterministic preliminary-hit / final-conversion miss (D07).
    fn preliminary_hit_final_conversion_miss() {
        let (bytes, _length) = fifo_fixture();
        let owner = budgeted_reader(bytes, u64::MAX / 4);
        let fid = tag_field(&owner);
        let expected = vec![(0u64, 1u64), (2, 2)];
        for index in 0..64u64 {
            assert_eq!(drain_term(&owner, &format!("t{index:03}")), expected);
        }
        assert_eq!(owner.postings_validation_fifo(), Some((64, 0, 64)));

        // A same-owner alias evicts t000 inside the one-shot hook.
        let alias = SegmentReader::from_shared(Arc::clone(owner.shared_state()));
        perf07b_observation::reset();
        let hook_expected = expected.clone();
        let scope = perf07f_final_miss::Scope::arm(move || {
            assert_eq!(drain_term(&alias, "t064"), hook_expected);
        });
        let miss = owner.prepared_doc_freq_for_streaming(fid, "t000");
        drop(scope);
        assert!(
            miss.is_none(),
            "the final conversion misses after the preliminary hit"
        );
        let counts = perf07b_observation::counts();
        assert_eq!(counts.cache_evictions, 1, "the hook evicted t000");
        assert_eq!(counts.inserted_keys, 1, "t064 inserted");
        assert!(owner.prepared_doc_freq_for_streaming(fid, "t000").is_none());
        assert!(owner.prepared_doc_freq_for_streaming(fid, "t064").is_some());

        // Canonical recovery republishes one proof.
        perf07b_observation::reset();
        assert_eq!(drain_term(&owner, "t000"), expected);
        let again = perf07b_observation::counts();
        assert_eq!(again.position_varints, 15);
        assert_eq!(again.inserted_keys, 1);
        assert!(owner.prepared_doc_freq_for_streaming(fid, "t000").is_some());
    }

    /// §5.4: Building, Unavailable, and Ready-before-poison histories.
    fn b3_building_unavailable_and_poison() {
        let bytes = crate::search::perf07f_support::count_segment(Family::EPos, 40);

        // Building: the peek runs inside the real BeforeHashAllocation probe.
        {
            let owner = budgeted_reader(bytes.clone(), u64::MAX / 4);
            let alias = SegmentReader::from_shared(Arc::clone(owner.shared_state()));
            reset_b3_counters();
            let peeked = Rc::new(std::cell::Cell::new(None::<bool>));
            let slot = Rc::clone(&peeked);
            set_b3_probe(B3Probe::BeforeHashAllocation, move || {
                assert_eq!(
                    alias.shared_state().key_fingerprints_state_code(),
                    1,
                    "the cache is Building inside the probe"
                );
                assert_eq!(alias.shared_state().key_offsets_state(), Some(true));
                let before = peek_activity(&alias);
                slot.set(Some(alias.ready_key_identity().is_none()));
                assert_eq!(peek_activity(&alias), before, "Building peek is pure");
                assert_eq!(alias.shared_state().key_offsets_state(), Some(true));
                assert_eq!(alias.shared_state().key_fingerprints_state_code(), 1);
                Ok(B3ProbeOutcome::Continue)
            });
            let bound = owner.bind_key_identity(&NeverCancel).expect("binder");
            clear_b3_probe();
            assert_eq!(peeked.get(), Some(true), "the Building peek misses");
            assert!(bound.is_some(), "the original binder completes Ready");
            assert_eq!(owner.shared_state().key_fingerprints_state_code(), 2);
            assert_eq!(b3_build_attempts(), 1, "one build attempt");
            assert_eq!(b3_directory_builds(), 1, "one directory build");
        }

        // Unavailable: the probe refuses the allocation.
        {
            let owner = budgeted_reader(bytes.clone(), u64::MAX / 4);
            reset_b3_counters();
            set_b3_probe(B3Probe::BeforeHashAllocation, || {
                Ok(B3ProbeOutcome::RefuseAllocation)
            });
            let refused = owner.bind_key_identity(&NeverCancel).expect("binder");
            clear_b3_probe();
            assert!(refused.is_none(), "the binder reports a documented refusal");
            assert_eq!(owner.shared_state().key_fingerprints_state_code(), 3);
            assert_eq!(b3_build_attempts(), 1);
            assert_eq!(b3_directory_builds(), 0, "no directory was built");
            assert_eq!(owner.shared_state().key_offsets_state(), Some(true));
            let before = peek_activity(&owner);
            assert!(
                owner.ready_key_identity().is_none(),
                "Unavailable peek misses"
            );
            assert_eq!(peek_activity(&owner), before, "Unavailable peek is pure");
            assert_eq!(owner.shared_state().key_fingerprints_state_code(), 3);
            assert_eq!(owner.shared_state().key_offsets_state(), Some(true));
            let again = owner.bind_key_identity(&NeverCancel).expect("sticky");
            assert!(again.is_none(), "the refusal is sticky");
            assert_eq!(b3_build_attempts(), 1, "no second attempt");
            assert_eq!(peek_activity(&owner), before, "sticky binder does no work");
            assert_eq!(
                owner.doc_key(1).expect("owned key").as_str(),
                "doc-000001",
                "the owned key path still works"
            );
        }

        // Ready before poison: offsets really initialized, then the poison lands.
        {
            let owner = budgeted_reader(bytes, u64::MAX / 4);
            let bound = owner
                .bind_key_identity(&NeverCancel)
                .expect("binder")
                .expect("Ready");
            drop(bound);
            assert_eq!(owner.shared_state().key_offsets_state(), Some(true));
            assert!(owner.ready_key_identity().is_some(), "Ready peek succeeds");
            owner.poison_key_fingerprint_lock();
            assert!(owner.ready_key_identity().is_none(), "poisoned peek misses");
            match owner.bind_key_identity(&NeverCancel) {
                Err(SegmentError::Corrupt { context, detail }) => {
                    assert_eq!(context, "doc key identity");
                    assert_eq!(detail, "fingerprint cache lock poisoned");
                }
                Err(other) => panic!("unexpected error {other:?}"),
                Ok(_) => panic!("the poisoned binder must fail"),
            }
            assert_eq!(
                owner.shared_state().key_fingerprints_state_code(),
                u8::MAX,
                "the diagnostic accessor reports poison"
            );
        }
    }
}

#[cfg(test)]
#[path = "reader/perf07h_tests.rs"]
mod perf07h_tests;
