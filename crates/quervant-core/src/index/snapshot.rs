//! Immutable reader snapshots over committed or volatile segment bytes (PR 6).
//!
//! A `ReaderSnapshot` owns immutable segment descriptors and `Arc`-held segment
//! bytes. It is `Send + Sync` and remains valid across writer refresh, commit
//! and close. The existing [`crate::segment::SegmentReader`] internally uses
//! `Rc<RefCell<..>>` and is **not** shared across threads; callers construct an
//! independent reader from the snapshot's shared bytes when they need one.
//!
//! Managed reader materialization is bounded: [`ReaderSnapshot::open_segment_reader`]
//! reserves the encoded segment length against a snapshot-shared byte budget
//! **before** cloning the bytes, and returns a [`GuardedSegmentReader`] whose
//! RAII reservation is released on drop. The reservation bounds cloned encoded
//! bytes only — not decoder allocations, process RSS, or raw user clones of
//! [`SegmentSnapshot::bytes`].

use std::collections::BTreeSet;
#[cfg(test)]
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};

use quervant_objectstore::ContentDescriptor;

use crate::contract::document::DocumentKey;
use crate::segment::live_docs::{self, LiveDocsCache, LiveDocsView};
use crate::segment::metadata::MetadataBudget;
use crate::segment::reader::VerifiedSegmentState;
use crate::segment::{SegmentLimits, SegmentReader, TimeBounds};

use super::error::{IndexError, IndexResult};
use super::keyword_ordinals::{KeywordOrdinalCache, KeywordOrdinalPreparation};
use super::pit::PinCounter;

/// Process-wide monotonic allocator for snapshot identity bindings.
static NEXT_SNAPSHOT_BINDING: AtomicU64 = AtomicU64::new(1);

/// Reserve one nonzero, never-reused snapshot identity.
/// `u64::MAX` is a permanent exhaustion sentinel, never an issued ID.
///
/// Newer toolchains deprecate `AtomicU64::fetch_update` in favour of
/// `AtomicU64::try_update`, but `try_update` is not available on the workspace
/// MSRV (Rust 1.85.0). `fetch_update` is therefore retained with a narrowly
/// scoped allowance; the checked compare-and-swap semantics and all allocator
/// invariants are unchanged.
#[allow(deprecated)]
fn allocate_snapshot_binding(counter: &AtomicU64) -> u64 {
    counter
        .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |current| {
            if current == 0 || current == u64::MAX {
                None
            } else {
                current.checked_add(1)
            }
        })
        .unwrap_or_else(|_| panic!("snapshot binding identifier space exhausted"))
}

/// The immutable identity and declared features of one segment.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SegmentMeta {
    segment_id: String,
    object_key: String,
    descriptor: ContentDescriptor,
    required_features: Vec<(u16, u16)>,
    optional_features: Vec<(u16, u16)>,
    time_bounds: Option<TimeBounds>,
}

impl SegmentMeta {
    /// Construct a segment descriptor.
    #[must_use]
    pub fn new(
        segment_id: impl Into<String>,
        object_key: impl Into<String>,
        descriptor: ContentDescriptor,
        required_features: Vec<(u16, u16)>,
        optional_features: Vec<(u16, u16)>,
        time_bounds: Option<TimeBounds>,
    ) -> Self {
        Self {
            segment_id: segment_id.into(),
            object_key: object_key.into(),
            descriptor,
            required_features,
            optional_features,
            time_bounds,
        }
    }

    /// Logical segment id.
    #[must_use]
    pub fn segment_id(&self) -> &str {
        &self.segment_id
    }

    /// Authoritative object key.
    #[must_use]
    pub fn object_key(&self) -> &str {
        &self.object_key
    }

    /// Content identity (exact length plus SHA-256).
    #[must_use]
    pub const fn descriptor(&self) -> ContentDescriptor {
        self.descriptor
    }

    /// Required segment features.
    #[must_use]
    pub fn required_features(&self) -> &[(u16, u16)] {
        &self.required_features
    }

    /// Optional segment features.
    #[must_use]
    pub fn optional_features(&self) -> &[(u16, u16)] {
        &self.optional_features
    }

    /// Temporal bounds, if any.
    #[must_use]
    pub const fn time_bounds(&self) -> Option<&TimeBounds> {
        self.time_bounds.as_ref()
    }
}

/// One immutable segment held by a snapshot.
#[derive(Clone)]
pub struct SegmentSnapshot {
    meta: SegmentMeta,
    bytes: Arc<Vec<u8>>,
    doc_count: u64,
}

impl SegmentSnapshot {
    /// Construct a segment snapshot from verified or freshly built bytes.
    #[must_use]
    pub fn new(meta: SegmentMeta, bytes: Arc<Vec<u8>>, doc_count: u64) -> Self {
        Self {
            meta,
            bytes,
            doc_count,
        }
    }

    /// The segment descriptor.
    #[must_use]
    pub const fn meta(&self) -> &SegmentMeta {
        &self.meta
    }

    /// The immutable segment bytes.
    #[must_use]
    pub fn bytes(&self) -> &[u8] {
        self.bytes.as_slice()
    }

    /// Shared immutable segment bytes.
    #[must_use]
    pub const fn shared_bytes(&self) -> &Arc<Vec<u8>> {
        &self.bytes
    }

    /// Number of physical (live) documents in this segment.
    #[must_use]
    pub const fn doc_count(&self) -> u64 {
        self.doc_count
    }

    /// Open an independent bounded reader over this segment's shared bytes.
    pub(crate) fn open_reader(&self, limits: SegmentLimits) -> IndexResult<SegmentReader> {
        Ok(SegmentReader::open(self.bytes.as_ref().clone(), limits)?)
    }
}

impl std::fmt::Debug for SegmentSnapshot {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SegmentSnapshot")
            .field("segment_id", &self.meta.segment_id)
            .field("doc_count", &self.doc_count)
            .field("bytes", &self.bytes.len())
            .finish()
    }
}

/// A snapshot-shared budget for simultaneous managed reader byte copies.
#[derive(Debug)]
struct ReaderByteBudget {
    used: AtomicU64,
    limit: u64,
}

impl ReaderByteBudget {
    fn new(limit: u64) -> Arc<Self> {
        Arc::new(Self {
            used: AtomicU64::new(0),
            limit,
        })
    }

    /// Reserve `bytes` before a clone, using checked arithmetic and CAS.
    fn try_reserve(&self, bytes: u64) -> IndexResult<()> {
        loop {
            let current = self.used.load(Ordering::Acquire);
            let projected = current
                .checked_add(bytes)
                .ok_or(IndexError::ResourceLimit {
                    limit: self.limit,
                    requested: u64::MAX,
                })?;
            if projected > self.limit {
                return Err(IndexError::ResourceLimit {
                    limit: self.limit,
                    requested: projected,
                });
            }
            if self
                .used
                .compare_exchange_weak(current, projected, Ordering::AcqRel, Ordering::Acquire)
                .is_ok()
            {
                return Ok(());
            }
        }
    }

    fn release(&self, bytes: u64) {
        // Paired with exactly one successful `try_reserve`.
        self.used.fetch_sub(bytes, Ordering::AcqRel);
    }

    #[cfg(test)]
    fn used(&self) -> u64 {
        self.used.load(Ordering::Acquire)
    }
}

/// RAII release of a managed reader copy reservation.
struct ReaderReservation {
    budget: Arc<ReaderByteBudget>,
    bytes: u64,
}

impl Drop for ReaderReservation {
    fn drop(&mut self) {
        self.budget.release(self.bytes);
    }
}

/// A `SegmentReader` whose encoded-byte copy is charged against a snapshot
/// budget until the guard is dropped.
///
/// The guard is deliberately **not** `Clone` and does not transfer or deref to
/// the owned reader; callers borrow it through [`GuardedSegmentReader::reader`].
pub struct GuardedSegmentReader {
    reader: SegmentReader,
    _reservation: ReaderReservation,
    /// Identity of the snapshot that admitted this guard (never persisted).
    snapshot_binding: u64,
    /// Canonical position of this segment inside that snapshot.
    segment_index: usize,
}

impl GuardedSegmentReader {
    /// Borrow the guarded reader.
    #[must_use]
    pub const fn reader(&self) -> &SegmentReader {
        &self.reader
    }

    /// Process-local identity of the admitting snapshot.
    pub(super) const fn snapshot_binding(&self) -> u64 {
        self.snapshot_binding
    }

    /// Canonical segment position inside the admitting snapshot.
    pub(super) const fn segment_index(&self) -> usize {
        self.segment_index
    }
}

impl std::fmt::Debug for GuardedSegmentReader {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GuardedSegmentReader").finish()
    }
}

/// Publication state of one snapshot-scoped segment cache slot.
enum SlotState {
    /// No verified state yet.
    Empty,
    /// One caller is validating and constructing the candidate state.
    Building,
    /// A fully validated immutable state is published.
    Ready(Arc<VerifiedSegmentState>),
}

/// One segment's verified immutable state slot.
///
/// The mutex guards only the state transition; hashing, decoding, allocation and
/// query execution always happen outside it.
struct SegmentCacheSlot {
    state: Mutex<SlotState>,
    ready: Condvar,
    /// PERF-07-C: optional, nonblocking retained effective live flags for this
    /// exact snapshot segment. The inline control fields are part of the
    /// snapshot's fixed per-segment slot array and are not charged to the
    /// retained-payload account; only the retained `bool` payload is metered.
    effective_live: LiveDocsCache,
}

impl SegmentCacheSlot {
    fn new() -> Self {
        Self {
            state: Mutex::new(SlotState::Empty),
            ready: Condvar::new(),
            effective_live: LiveDocsCache::new(),
        }
    }
}

/// Deterministic fail-closed error for a poisoned slot lock.
///
/// Adding a new public error variant would change the public error contract, so
/// the existing typed internal-state variant is used; the slot is never trusted
/// after poisoning.
fn cache_poisoned() -> IndexError {
    IndexError::CorruptCommittedState {
        detail: "segment reader cache lock poisoned".to_owned(),
    }
}

fn lock_slot(slot: &SegmentCacheSlot) -> IndexResult<MutexGuard<'_, SlotState>> {
    slot.state.lock().map_err(|_| cache_poisoned())
}

/// Restores `Building -> Empty` and wakes all waiters on error or unwind.
///
/// A poisoned lock is recovered here only to perform the cleanup transition; it
/// never publishes or serves any state.
struct SlotBuildGuard<'a> {
    slot: &'a SegmentCacheSlot,
    armed: bool,
}

impl<'a> SlotBuildGuard<'a> {
    fn new(slot: &'a SegmentCacheSlot) -> Self {
        Self { slot, armed: true }
    }

    /// Publication succeeded: no reset is required.
    fn disarm(mut self) {
        self.armed = false;
    }
}

impl Drop for SlotBuildGuard<'_> {
    fn drop(&mut self) {
        if !self.armed {
            return;
        }
        let mut state = self
            .slot
            .state
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if matches!(&*state, SlotState::Building) {
            *state = SlotState::Empty;
            drop(state);
            self.slot.ready.notify_all();
        }
    }
}

/// Test-only deterministic build fault injection.
#[cfg(test)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum BuildFault {
    /// No fault.
    None,
    /// Fail verification with a typed error.
    Fail,
    /// Panic during verification (unwind cleanup path).
    Panic,
}

/// An immutable, thread-safe view of one generation or volatile refresh.
pub struct ReaderSnapshot {
    generation: Option<u64>,
    view_ordinal: u64,
    binding_id: u64,
    segments: Vec<SegmentSnapshot>,
    masks: Vec<Option<Arc<Vec<bool>>>>,
    document_count: u64,
    resident_bytes: u64,
    segment_limits: SegmentLimits,
    pins: Arc<PinCounter>,
    reader_budget: Arc<ReaderByteBudget>,
    metadata_budget: Arc<MetadataBudget>,
    slots: Vec<SegmentCacheSlot>,
    keyword_ordinals: KeywordOrdinalCache,
    #[cfg(test)]
    verifications: AtomicU64,
    #[cfg(test)]
    build_fault: AtomicU64,
}

impl ReaderSnapshot {
    #[allow(dead_code)]
    pub(crate) fn new(
        generation: Option<u64>,
        view_ordinal: u64,
        segments: Vec<SegmentSnapshot>,
        segment_limits: SegmentLimits,
        pins: Arc<PinCounter>,
        reader_copy_limit: u64,
    ) -> Self {
        let masks = vec![None; segments.len()];
        Self::build(
            generation,
            view_ordinal,
            segments,
            masks,
            segment_limits,
            pins,
            reader_copy_limit,
        )
    }

    /// Construct a snapshot with generation-specific effective live masks.
    ///
    /// A `Some(mask)` for a segment must be exactly `doc_count` long; a physical
    /// document is live iff both the segment's own live bitmap and the mask are
    /// true. Mask lengths are validated before publication.
    pub(crate) fn new_with_masks(
        generation: Option<u64>,
        view_ordinal: u64,
        segments: Vec<SegmentSnapshot>,
        masks: Vec<Option<Arc<Vec<bool>>>>,
        segment_limits: SegmentLimits,
        pins: Arc<PinCounter>,
        reader_copy_limit: u64,
    ) -> IndexResult<Self> {
        if masks.len() != segments.len() {
            return Err(IndexError::CorruptCommittedState {
                detail: "snapshot mask count does not match segment count".to_owned(),
            });
        }
        for (segment, mask) in segments.iter().zip(&masks) {
            if let Some(mask) = mask {
                if mask.len() as u64 != segment.doc_count() {
                    return Err(IndexError::CorruptCommittedState {
                        detail: "snapshot mask length does not match segment doc count".to_owned(),
                    });
                }
            }
        }
        Ok(Self::build(
            generation,
            view_ordinal,
            segments,
            masks,
            segment_limits,
            pins,
            reader_copy_limit,
        ))
    }

    fn build(
        generation: Option<u64>,
        view_ordinal: u64,
        segments: Vec<SegmentSnapshot>,
        masks: Vec<Option<Arc<Vec<bool>>>>,
        segment_limits: SegmentLimits,
        pins: Arc<PinCounter>,
        reader_copy_limit: u64,
    ) -> Self {
        // G2-01: the retained-metadata cap is exactly the reader-copy limit.
        Self::build_with_metadata_cap(
            generation,
            view_ordinal,
            segments,
            masks,
            segment_limits,
            pins,
            reader_copy_limit,
            reader_copy_limit,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn build_with_metadata_cap(
        generation: Option<u64>,
        view_ordinal: u64,
        segments: Vec<SegmentSnapshot>,
        masks: Vec<Option<Arc<Vec<bool>>>>,
        segment_limits: SegmentLimits,
        pins: Arc<PinCounter>,
        reader_copy_limit: u64,
        metadata_cap: u64,
    ) -> Self {
        let document_count = segments
            .iter()
            .zip(&masks)
            .map(|(segment, mask)| match mask {
                Some(mask) => mask.iter().filter(|flag| **flag).count() as u64,
                None => segment.doc_count(),
            })
            .sum();
        let resident_bytes = segments
            .iter()
            .map(|segment| segment.bytes.len() as u64)
            .sum();
        let slots = (0..segments.len())
            .map(|_| SegmentCacheSlot::new())
            .collect();
        Self {
            generation,
            view_ordinal,
            binding_id: allocate_snapshot_binding(&NEXT_SNAPSHOT_BINDING),
            segments,
            masks,
            document_count,
            resident_bytes,
            segment_limits,
            pins,
            reader_budget: ReaderByteBudget::new(reader_copy_limit),
            metadata_budget: MetadataBudget::new(metadata_cap),
            slots,
            keyword_ordinals: KeywordOrdinalCache::new(),
            #[cfg(test)]
            verifications: AtomicU64::new(0),
            #[cfg(test)]
            build_fault: AtomicU64::new(0),
        }
    }

    /// The generation-specific effective live mask for `index`, if any.
    #[must_use]
    pub(crate) fn live_mask(&self, index: usize) -> Option<&Arc<Vec<bool>>> {
        self.masks.get(index).and_then(|mask| mask.as_ref())
    }

    /// The committed generation, or `None` for a volatile pre-commit view.
    #[must_use]
    pub const fn generation(&self) -> Option<u64> {
        self.generation
    }

    /// Process-local monotonic view ordinal.
    #[must_use]
    pub const fn view_ordinal(&self) -> u64 {
        self.view_ordinal
    }

    /// Process-wide unique identity for this snapshot instance.
    ///
    /// All `Arc` clones of one snapshot share the same binding. It is used by
    /// typed search cursors to reject continuation against a different
    /// snapshot; it is not persisted and never leaves the process.
    #[must_use]
    pub const fn binding_id(&self) -> u64 {
        self.binding_id
    }

    /// Number of segments in this view.
    #[must_use]
    pub fn segment_count(&self) -> usize {
        self.segments.len()
    }

    /// Total live documents in this view.
    #[must_use]
    pub const fn document_count(&self) -> u64 {
        self.document_count
    }

    /// Total resident segment bytes in this view.
    #[must_use]
    pub const fn resident_bytes(&self) -> u64 {
        self.resident_bytes
    }

    /// The segments in canonical order.
    #[must_use]
    pub fn segments(&self) -> &[SegmentSnapshot] {
        &self.segments
    }

    /// Segment codec limits used by this snapshot.
    #[must_use]
    pub const fn segment_limits(&self) -> &SegmentLimits {
        &self.segment_limits
    }

    /// Open a budgeted, RAII-guarded reader over the segment at `index`.
    ///
    /// The encoded byte length is reserved **before** any reader is acquired; a
    /// cache hit does not remove or reduce that active-reader admission charge.
    /// On any failure the reservation is released by the guard's drop.
    pub fn open_segment_reader(&self, index: usize) -> IndexResult<GuardedSegmentReader> {
        let segment = self
            .segments
            .get(index)
            .ok_or(IndexError::SegmentOutOfRange {
                index,
                count: self.segments.len(),
            })?;
        let bytes = segment.bytes.len() as u64;
        self.reader_budget.try_reserve(bytes)?;
        let reservation = ReaderReservation {
            budget: Arc::clone(&self.reader_budget),
            bytes,
        };
        let reader = self.acquire_reader(index, segment)?;
        Ok(GuardedSegmentReader {
            reader,
            _reservation: reservation,
            snapshot_binding: self.binding_id,
            segment_index: index,
        })
    }

    /// Prepare (or reuse) the snapshot-wide numeric keyword ordinal map for one
    /// eligible columnar single-valued `Keyword` field.
    ///
    /// `guards` must contain exactly one guard per snapshot segment, in
    /// canonical segment order, all acquired from **this** snapshot. The
    /// returned map is ready at most once per `(snapshot, field)`; every
    /// successful request returns the same shared owner.
    ///
    /// Availability is optional acceleration. Mixed legacy/new snapshots and
    /// resource-bounded cases return a sticky
    /// [`KeywordOrdinalUnavailable`](super::KeywordOrdinalUnavailable) result;
    /// codec corruption, schema disagreement, a foreign guard, cancellation and
    /// a poisoned cache are typed errors.
    ///
    /// # Errors
    ///
    /// [`IndexError::Cancelled`], [`IndexError::CorruptCommittedState`],
    /// [`IndexError::SchemaMismatch`] or [`IndexError::Segment`] with the
    /// authoritative codec error.
    pub fn prepare_keyword_ordinals(
        &self,
        field_id: u32,
        guards: &[GuardedSegmentReader],
        cancellation: &dyn crate::analysis::Cancellation,
    ) -> IndexResult<KeywordOrdinalPreparation> {
        self.keyword_ordinals.prepare(
            self.binding_id,
            &self.metadata_budget,
            self.segment_limits,
            self.segments.len(),
            field_id,
            guards,
            cancellation,
        )
    }

    /// Acquire a query-local reader, reusing the snapshot-scoped verified state
    /// when it has been admitted and published.
    fn acquire_reader(
        &self,
        index: usize,
        segment: &SegmentSnapshot,
    ) -> IndexResult<SegmentReader> {
        // `metadata_cap == 0` disables reuse and always takes the independently
        // verified uncached path.
        if self.metadata_budget.limit() == 0 {
            return Ok(SegmentReader::open(
                segment.bytes.as_ref().clone(),
                self.segment_limits,
            )?);
        }
        let slot = &self.slots[index];
        loop {
            let mut state = lock_slot(slot)?;
            if let SlotState::Ready(shared) = &*state {
                let shared = Arc::clone(shared);
                drop(state);
                return Ok(SegmentReader::from_shared(shared));
            }
            if matches!(&*state, SlotState::Building) {
                // Spurious wakeups are allowed: the predicate is rechecked.
                let state = slot.ready.wait(state).map_err(|_| cache_poisoned())?;
                drop(state);
                continue;
            }
            *state = SlotState::Building;
            drop(state);
            break;
        }

        // Construction runs with no slot lock held. The RAII guard restores
        // `Empty` and wakes waiters on error, panic or unwind.
        let build_guard = SlotBuildGuard::new(slot);
        match self.build_verified_state(segment) {
            Ok(Some(shared)) => {
                let published = Arc::clone(&shared);
                let mut state = lock_slot(slot)?;
                *state = SlotState::Ready(shared);
                drop(state);
                slot.ready.notify_all();
                build_guard.disarm();
                #[cfg(test)]
                self.verifications.fetch_add(1, Ordering::AcqRel);
                Ok(SegmentReader::from_shared(published))
            }
            Ok(None) => {
                // Optional cache-capacity or allocation failure: release all
                // charges, wake waiters and use the verified uncached reader.
                drop(build_guard);
                Ok(SegmentReader::open(
                    segment.bytes.as_ref().clone(),
                    self.segment_limits,
                )?)
            }
            Err(error) => {
                // True corruption: propagate the original typed error.
                drop(build_guard);
                Err(error)
            }
        }
    }

    /// Build a charged candidate state outside any slot lock.
    fn build_verified_state(
        &self,
        segment: &SegmentSnapshot,
    ) -> IndexResult<Option<Arc<VerifiedSegmentState>>> {
        #[cfg(test)]
        match self.build_fault() {
            BuildFault::None => {}
            BuildFault::Fail => {
                return Err(IndexError::CorruptCommittedState {
                    detail: "injected segment verification failure".to_owned(),
                });
            }
            BuildFault::Panic => panic!("injected segment verification panic"),
        }
        Ok(VerifiedSegmentState::build_cached(
            Arc::clone(segment.shared_bytes()),
            self.segment_limits,
            &self.metadata_budget,
        )?)
    }

    /// The prepared effective live flags for one segment: the segment's own live
    /// bitmap intersected with the generation mask, if present.
    ///
    /// Both validation of the supplied guard's binding/index and the optional
    /// effective retention live in this exact snapshot. A `Ready` effective entry
    /// is returned by borrow with **zero** flag decoding, intersection or recount.
    ///
    /// # Errors
    ///
    /// [`IndexError::SegmentOutOfRange`], [`IndexError::CorruptCommittedState`] for
    /// a foreign guard, or the authoritative codec/metadata error.
    pub(crate) fn prepared_effective_live_docs<'a>(
        &'a self,
        index: usize,
        guard: &'a GuardedSegmentReader,
    ) -> IndexResult<LiveDocsView<'a>> {
        if index >= self.segments.len() {
            return Err(IndexError::SegmentOutOfRange {
                index,
                count: self.segments.len(),
            });
        }
        // Binding validation precedes any cache lookup (and the test-only bypass).
        if guard.snapshot_binding() != self.binding_id || guard.segment_index() != index {
            return Err(IndexError::CorruptCommittedState {
                detail: "effective live reader does not match snapshot".to_owned(),
            });
        }
        let reader = guard.reader();
        let Some(mask) = self.live_mask(index) else {
            // No mask: the physical prepared view is already exactly effective and
            // the effective cell stays Empty.
            return Ok(reader.prepared_live_docs()?);
        };
        let slot = &self.slots[index];
        let retention_eligible = reader.live_docs_retention_eligible();
        slot.effective_live
            .prepare(retention_eligible, |retain| {
                // Obtain successful physical preparation first.
                let base = reader.prepared_live_docs()?;
                let budget = if retain {
                    Some(&self.metadata_budget)
                } else {
                    None
                };
                let flags = base.iter().zip(mask.iter()).map(|(live, masked)| {
                    live_docs::record_intersection();
                    *live && *masked
                });
                live_docs::build_live_candidate(
                    flags,
                    budget,
                    self.segment_limits.max_single_allocation(),
                )
            })
            .map_err(IndexError::from)
    }

    /// Test-only access to one segment's effective prepared-live cache.
    #[cfg(test)]
    pub(crate) fn effective_live_cache_for_test(&self, index: usize) -> &LiveDocsCache {
        &self.slots[index].effective_live
    }

    /// Test-only legacy reference: the pre-PERF-07-C decode/zip implementation.
    ///
    /// This is never a production query path; it exists only to preserve the
    /// historical membership/count oracle and its observations for old tests.
    #[cfg(test)]
    pub(crate) fn effective_live_docs(
        &self,
        index: usize,
        reader: &SegmentReader,
    ) -> IndexResult<Rc<Vec<bool>>> {
        if index >= self.segments.len() {
            return Err(IndexError::SegmentOutOfRange {
                index,
                count: self.segments.len(),
            });
        }
        let base = reader.live_docs()?;
        match self.live_mask(index) {
            Some(mask) => {
                let combined: Vec<bool> = base
                    .iter()
                    .zip(mask.iter())
                    .map(|(live, masked)| {
                        live_docs::record_intersection();
                        *live && *masked
                    })
                    .collect();
                Ok(Rc::new(combined))
            }
            None => Ok(base),
        }
    }

    /// All stored logical document keys, in segment-then-physical order.
    pub fn stored_keys(&self) -> IndexResult<Vec<DocumentKey>> {
        let mut keys: Vec<DocumentKey> = Vec::new();
        keys.try_reserve(usize::try_from(self.document_count).unwrap_or(usize::MAX))
            .map_err(|_| IndexError::ResourceLimit {
                limit: self.document_count,
                requested: self.document_count,
            })?;
        for index in 0..self.segments.len() {
            let guard = self.open_segment_reader(index)?;
            for record in guard.reader().stored()?.iter() {
                keys.push(record.key.clone());
            }
        }
        Ok(keys)
    }

    /// The distinct set of stored logical document keys.
    pub fn stored_key_set(&self) -> IndexResult<BTreeSet<DocumentKey>> {
        Ok(self.stored_keys()?.into_iter().collect())
    }

    /// Whether the snapshot contains `key`.
    pub fn contains_key(&self, key: &DocumentKey) -> IndexResult<bool> {
        for index in 0..self.segments.len() {
            let guard = self.open_segment_reader(index)?;
            for record in guard.reader().stored()?.iter() {
                if &record.key == key {
                    return Ok(true);
                }
            }
        }
        Ok(false)
    }

    /// Currently reserved managed reader-copy bytes.
    #[cfg(test)]
    #[must_use]
    pub(crate) fn reader_copy_used(&self) -> u64 {
        self.reader_budget.used()
    }

    /// Build a snapshot with independently chosen admission and metadata caps.
    ///
    /// Test-only: production construction always sets
    /// `metadata_cap = reader_copy_limit`.
    #[cfg(test)]
    pub(crate) fn for_test(
        segments: Vec<SegmentSnapshot>,
        segment_limits: SegmentLimits,
        reader_copy_limit: u64,
        metadata_cap: u64,
    ) -> Self {
        let masks = vec![None; segments.len()];
        Self::build_with_metadata_cap(
            None,
            0,
            segments,
            masks,
            segment_limits,
            PinCounter::new(1).expect("pin counter"),
            reader_copy_limit,
            metadata_cap,
        )
    }

    /// Build a snapshot with generation-specific masks and an independent
    /// retained-metadata cap.
    ///
    /// Test-only: production masked construction always sets
    /// `metadata_cap = reader_copy_limit`. This goes through the real
    /// [`ReaderSnapshot::new_with_masks`] validation and replaces the empty
    /// retained-metadata budget before any reader is acquired.
    #[cfg(test)]
    pub(crate) fn for_test_with_masks(
        segments: Vec<SegmentSnapshot>,
        masks: Vec<Option<Arc<Vec<bool>>>>,
        segment_limits: SegmentLimits,
        reader_copy_limit: u64,
        metadata_cap: u64,
    ) -> IndexResult<Self> {
        let mut snapshot = Self::new_with_masks(
            None,
            0,
            segments,
            masks,
            segment_limits,
            PinCounter::new(1).expect("pin counter"),
            reader_copy_limit,
        )?;
        snapshot.metadata_budget = MetadataBudget::new(metadata_cap);
        Ok(snapshot)
    }

    /// Currently reserved retained-metadata bytes.
    #[cfg(test)]
    #[must_use]
    pub(crate) fn metadata_used(&self) -> u64 {
        self.metadata_budget.used()
    }

    /// The retained-metadata budget handle (survives snapshot drop).
    #[cfg(test)]
    pub(crate) fn metadata_budget_handle(&self) -> Arc<MetadataBudget> {
        Arc::clone(&self.metadata_budget)
    }

    /// Number of successful verifications published by this snapshot.
    #[cfg(test)]
    pub(crate) fn verification_count(&self) -> u64 {
        self.verifications.load(Ordering::Acquire)
    }

    /// Install a deterministic test-only build fault.
    #[cfg(test)]
    pub(crate) fn set_build_fault(&self, fault: BuildFault) {
        let raw = match fault {
            BuildFault::None => 0,
            BuildFault::Fail => 1,
            BuildFault::Panic => 2,
        };
        self.build_fault.store(raw, Ordering::Release);
    }

    #[cfg(test)]
    fn build_fault(&self) -> BuildFault {
        match self.build_fault.load(Ordering::Acquire) {
            1 => BuildFault::Fail,
            2 => BuildFault::Panic,
            _ => BuildFault::None,
        }
    }

    /// Whether the segment slot currently holds a published verified state.
    #[cfg(test)]
    pub(crate) fn slot_is_ready(&self, index: usize) -> bool {
        self.slots
            .get(index)
            .and_then(|slot| slot.state.lock().ok())
            .map(|state| matches!(&*state, SlotState::Ready(_)))
            .unwrap_or(false)
    }

    /// Whether the slot lock is free (no execution/initialization lock held).
    #[cfg(test)]
    pub(crate) fn slot_is_unlocked(&self, index: usize) -> bool {
        self.slots
            .get(index)
            .map(|slot| slot.state.try_lock().is_ok())
            .unwrap_or(false)
    }

    /// The snapshot-wide ordinal cache (test-only inspection).
    #[cfg(test)]
    pub(crate) fn ordinal_cache(&self) -> &KeywordOrdinalCache {
        &self.keyword_ordinals
    }

    /// Poison the ordinal cache lock deterministically.
    #[cfg(test)]
    pub(crate) fn poison_ordinal_cache(&self) {
        self.keyword_ordinals.poison_lock();
    }

    /// Poison one slot's lock deterministically.
    #[cfg(test)]
    pub(crate) fn poison_slot(&self, index: usize) {
        let slot = &self.slots[index];
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _guard = slot.state.lock().expect("slot lock");
            panic!("poison slot lock");
        }));
    }

    pub(crate) fn release_pin(&self) {
        self.pins.release();
    }

    pub(crate) fn try_pin(&self) -> IndexResult<Option<String>> {
        self.pins.try_pin()
    }

    pub(crate) fn pin_limit(&self) -> u64 {
        u64::try_from(self.pins.max()).unwrap_or(u64::MAX)
    }
}

impl std::fmt::Debug for ReaderSnapshot {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ReaderSnapshot")
            .field("generation", &self.generation)
            .field("view_ordinal", &self.view_ordinal)
            .field("segments", &self.segments.len())
            .field("document_count", &self.document_count)
            .finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn invalid_segment(len: usize) -> SegmentSnapshot {
        let bytes = Arc::new(vec![0u8; len]);
        let meta = SegmentMeta::new(
            "s-test",
            "index/segments/test.seg",
            ContentDescriptor::of(&bytes),
            Vec::new(),
            Vec::new(),
            None,
        );
        SegmentSnapshot::new(meta, bytes, 0)
    }

    fn pins() -> Arc<PinCounter> {
        PinCounter::new(1).unwrap()
    }

    #[test]
    fn reader_budget_exact_and_one_over() {
        let budget = ReaderByteBudget::new(100);
        budget.try_reserve(100).unwrap();
        assert_eq!(budget.used(), 100);
        assert!(matches!(
            budget.try_reserve(1),
            Err(IndexError::ResourceLimit { .. })
        ));
        budget.release(100);
        assert_eq!(budget.used(), 0);
        budget.try_reserve(100).unwrap();
    }

    #[test]
    fn reader_budget_overflow_fails_closed() {
        let budget = ReaderByteBudget::new(u64::MAX);
        budget.try_reserve(u64::MAX).unwrap();
        let error = budget.try_reserve(1).unwrap_err();
        assert!(matches!(error, IndexError::ResourceLimit { .. }));
    }

    #[test]
    fn decoder_failure_releases_reservation() {
        let snapshot = ReaderSnapshot::new(
            None,
            0,
            vec![invalid_segment(64)],
            SegmentLimits::default(),
            pins(),
            1024,
        );
        assert!(matches!(
            snapshot.open_segment_reader(0),
            Err(IndexError::Segment(_))
        ));
        assert_eq!(snapshot.reader_copy_used(), 0);
    }

    #[test]
    fn out_of_range_index_is_typed() {
        let snapshot =
            ReaderSnapshot::new(None, 0, Vec::new(), SegmentLimits::default(), pins(), 1024);
        assert!(matches!(
            snapshot.open_segment_reader(0),
            Err(IndexError::SegmentOutOfRange { index: 0, count: 0 })
        ));
    }

    #[test]
    fn reservation_is_released_on_guard_drop() {
        // A valid reader cannot be built from zeros, so exercise the budget and
        // guard directly through the budget API.
        let budget = ReaderByteBudget::new(64);
        budget.try_reserve(64).unwrap();
        {
            let _reservation = ReaderReservation {
                budget: Arc::clone(&budget),
                bytes: 64,
            };
            assert_eq!(budget.used(), 64);
        }
        assert_eq!(budget.used(), 0);
    }

    const EXHAUSTED_MESSAGE: &str = "snapshot binding identifier space exhausted";

    fn panic_text(result: std::thread::Result<u64>) -> String {
        match result {
            Ok(id) => panic!("expected exhaustion panic, got id {id}"),
            Err(payload) => {
                if let Some(text) = payload.downcast_ref::<&str>() {
                    (*text).to_owned()
                } else if let Some(text) = payload.downcast_ref::<String>() {
                    text.clone()
                } else {
                    panic!("unexpected panic payload type")
                }
            }
        }
    }

    // A1-T01 — sequential allocation is strictly increasing and nonzero.
    #[test]
    fn snapshot_binding_allocates_monotonically() {
        let counter = AtomicU64::new(1);
        assert_eq!(allocate_snapshot_binding(&counter), 1);
        assert_eq!(allocate_snapshot_binding(&counter), 2);
        assert_eq!(allocate_snapshot_binding(&counter), 3);
        assert_eq!(counter.load(Ordering::Relaxed), 4);
    }

    // A1-T02 — near-exhaustion issues MAX-2 then MAX-1, leaving the sentinel.
    #[test]
    fn snapshot_binding_near_exhaustion() {
        let counter = AtomicU64::new(u64::MAX - 2);
        assert_eq!(allocate_snapshot_binding(&counter), u64::MAX - 2);
        assert_eq!(allocate_snapshot_binding(&counter), u64::MAX - 1);
        assert_eq!(counter.load(Ordering::Relaxed), u64::MAX);
    }

    // A1-T03 — MAX-1 is the last success; the next call panics and leaves the sentinel.
    #[test]
    fn snapshot_binding_exhaustion_after_last_success() {
        let counter = AtomicU64::new(u64::MAX - 1);
        assert_eq!(allocate_snapshot_binding(&counter), u64::MAX - 1);
        assert_eq!(counter.load(Ordering::Relaxed), u64::MAX);
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            allocate_snapshot_binding(&counter)
        }));
        assert_eq!(panic_text(result), EXHAUSTED_MESSAGE);
        assert_eq!(counter.load(Ordering::Relaxed), u64::MAX);
    }

    // A1-T04 — reserved `0` and the exhausted sentinel are rejected without change.
    #[test]
    fn snapshot_binding_rejects_reserved_and_exhausted() {
        let zero = AtomicU64::new(0);
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            allocate_snapshot_binding(&zero)
        }));
        assert_eq!(panic_text(result), EXHAUSTED_MESSAGE);
        assert_eq!(zero.load(Ordering::Relaxed), 0);

        let exhausted = AtomicU64::new(u64::MAX);
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            allocate_snapshot_binding(&exhausted)
        }));
        assert_eq!(panic_text(result), EXHAUSTED_MESSAGE);
        assert_eq!(exhausted.load(Ordering::Relaxed), u64::MAX);
    }

    // A1-T05 — concurrent allocation cannot duplicate IDs.
    #[test]
    fn snapshot_binding_concurrent_uniqueness() {
        let counter = Arc::new(AtomicU64::new(1));
        let mut handles = Vec::new();
        for _ in 0..8 {
            let counter = Arc::clone(&counter);
            handles.push(std::thread::spawn(move || {
                let mut ids = Vec::with_capacity(1_000);
                for _ in 0..1_000 {
                    ids.push(allocate_snapshot_binding(&counter));
                }
                ids
            }));
        }
        let mut all = Vec::new();
        for handle in handles {
            all.extend(handle.join().expect("worker thread"));
        }
        all.sort_unstable();
        let expected: Vec<u64> = (1..=8_000).collect();
        assert_eq!(all, expected);
        assert_eq!(counter.load(Ordering::Relaxed), 8_001);
    }

    // A1-T05b — racing contenders at the boundary get exactly the remaining
    // IDs; the rest panic and the sentinel is unchanged.
    #[test]
    fn snapshot_binding_concurrent_near_exhaustion() {
        let counter = Arc::new(AtomicU64::new(u64::MAX - 4));
        let barrier = Arc::new(std::sync::Barrier::new(8));
        let mut handles = Vec::new();
        for _ in 0..8 {
            let counter = Arc::clone(&counter);
            let barrier = Arc::clone(&barrier);
            handles.push(std::thread::spawn(move || {
                barrier.wait();
                std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    allocate_snapshot_binding(&counter)
                }))
            }));
        }
        let mut successes = Vec::new();
        let mut panics = 0usize;
        for handle in handles {
            match handle.join().expect("worker thread") {
                Ok(id) => successes.push(id),
                Err(payload) => {
                    panics += 1;
                    let text = if let Some(text) = payload.downcast_ref::<&str>() {
                        (*text).to_owned()
                    } else if let Some(text) = payload.downcast_ref::<String>() {
                        text.clone()
                    } else {
                        panic!("unexpected panic payload type")
                    };
                    assert_eq!(text, EXHAUSTED_MESSAGE);
                }
            }
        }
        successes.sort_unstable();
        assert_eq!(
            successes,
            vec![u64::MAX - 4, u64::MAX - 3, u64::MAX - 2, u64::MAX - 1]
        );
        assert_eq!(panics, 4);
        assert_eq!(counter.load(Ordering::Relaxed), u64::MAX);
    }

    // A1-T06 — distinct snapshots receive distinct nonzero bindings even with
    // identical generation and view ordinal.
    #[test]
    fn snapshot_binding_distinct_snapshot_identity() {
        let first =
            ReaderSnapshot::new(None, 7, Vec::new(), SegmentLimits::default(), pins(), 1024);
        let second =
            ReaderSnapshot::new(None, 7, Vec::new(), SegmentLimits::default(), pins(), 1024);
        assert_ne!(first.binding_id(), 0);
        assert_ne!(second.binding_id(), 0);
        assert_ne!(first.binding_id(), second.binding_id());
        assert_eq!(first.generation(), second.generation());
        assert_eq!(first.view_ordinal(), second.view_ordinal());
    }

    // A1-T07 — an `Arc` clone shares the binding and allocates no new ID.
    #[test]
    fn snapshot_binding_arc_clone_identity() {
        let snapshot = Arc::new(ReaderSnapshot::new(
            None,
            0,
            Vec::new(),
            SegmentLimits::default(),
            pins(),
            1024,
        ));
        let before = NEXT_SNAPSHOT_BINDING.load(Ordering::Relaxed);
        let clone = Arc::clone(&snapshot);
        assert_eq!(clone.binding_id(), snapshot.binding_id());
        let after = NEXT_SNAPSHOT_BINDING.load(Ordering::Relaxed);
        assert_eq!(before, after);
    }
}

#[cfg(test)]
mod verified_state_cache {
    //! PR 15C-A — snapshot-scoped verified immutable segment-state reuse.
    //!
    //! Covers G1 (field split and traits), G2 (accounted retained metadata and
    //! fallback), G3 (integrity provenance and snapshot isolation) and G4 (slot
    //! initialization, failure, poison and unwind).

    use std::sync::{Arc, Barrier};

    use super::*;
    use crate::analysis::AnalyzerRegistry;
    use crate::contract::document::{Cardinality, Document, DocumentKey, FieldValues};
    use crate::contract::schema::{FieldDefinition, FieldOptions, Schema};
    use crate::contract::value::{
        FieldType, FieldValue, GeoPoint, JsonNumber, JsonValue, Timestamp,
    };
    use crate::index::{Index, IndexLimits};
    use crate::segment::dictionary::DictionaryEntry;
    use crate::segment::format::{
        ContainerBuilder, ContainerKind, FEATURE_REMAP, SectionEntry, SectionKind, parse_container,
        sha256,
    };
    use crate::segment::json_paths::JsonPathDirectory;
    use crate::segment::remap::DocRemap;
    use crate::segment::schema::{CodecField, CodecSchema};
    use crate::segment::spatial::SpatialNode;
    use crate::segment::{Layout, SegmentBuilder, SegmentDocument, SegmentLimits};
    use crate::storage::{Directory, MemoryDirectory, StorageKey};

    /// Compile-time `Send + Sync` probe (G1-01).
    fn assert_send_sync<T: Send + Sync>() {}

    fn fixture_schema() -> Schema {
        Schema::new(
            vec![
                FieldDefinition::new(
                    "body",
                    FieldType::Text,
                    Cardinality::Single,
                    FieldOptions::indexed_stored(),
                )
                .with_analyzer("standard"),
                FieldDefinition::new(
                    "host",
                    FieldType::Keyword,
                    Cardinality::Single,
                    FieldOptions::indexed_stored(),
                )
                .with_normalizer("keyword"),
                FieldDefinition::new(
                    "meta",
                    FieldType::Json,
                    Cardinality::Single,
                    FieldOptions::indexed_stored(),
                ),
                FieldDefinition::new(
                    "loc",
                    FieldType::GeoPoint,
                    Cardinality::Single,
                    FieldOptions::indexed_stored(),
                ),
                FieldDefinition::new(
                    "when",
                    FieldType::Timestamp,
                    Cardinality::Single,
                    FieldOptions::indexed_stored(),
                ),
                FieldDefinition::new(
                    "count",
                    FieldType::I64,
                    Cardinality::Single,
                    FieldOptions::new(false, true, true),
                ),
            ],
            Some("when".to_owned()),
        )
        .expect("fixture schema")
    }

    fn json_doc(severity: i64) -> JsonValue {
        JsonValue::Object(vec![
            (
                "severity".to_owned(),
                JsonValue::Number(JsonNumber::I64(severity)),
            ),
            (
                "tags".to_owned(),
                JsonValue::Array(vec![
                    JsonValue::String("red".to_owned()),
                    JsonValue::String("blue".to_owned()),
                ]),
            ),
        ])
    }

    /// A segment exercising every decoded immutable metadata type: schema with
    /// analyzer/normalizer bindings, dictionary terms, BM25 norms, doc remap,
    /// JSON-path directory, spatial KD trees, geo and temporal bounds.
    fn fixture_segment() -> (Vec<u8>, u64) {
        let mut builder = SegmentBuilder::new(fixture_schema(), AnalyzerRegistry::builtin())
            .expect("builder")
            .with_layout(Layout::Insertion);
        for (index, key) in ["alpha", "beta", "gamma"].iter().enumerate() {
            let mut doc = SegmentDocument::new(DocumentKey::new(*key).expect("key"));
            doc.insert(
                "body",
                FieldValues::Single(FieldValue::Text("alpha beta gamma".to_owned())),
            )
            .expect("body");
            doc.insert(
                "host",
                FieldValues::Single(FieldValue::Keyword(format!("h{index}"))),
            )
            .expect("host");
            doc.insert(
                "meta",
                FieldValues::Single(FieldValue::Json(json_doc(index as i64))),
            )
            .expect("meta");
            doc.insert(
                "loc",
                FieldValues::Single(FieldValue::GeoPoint(
                    GeoPoint::new(-122.4 + index as f64, 37.8 + index as f64).expect("geo"),
                )),
            )
            .expect("loc");
            doc.insert(
                "when",
                FieldValues::Single(FieldValue::Timestamp(Timestamp::from_micros(
                    1_000 + index as i64,
                ))),
            )
            .expect("when");
            doc.insert(
                "count",
                FieldValues::Single(FieldValue::I64(index as i64 * 7)),
            )
            .expect("count");
            builder.add_document(doc).expect("add");
        }
        let built = builder.build().expect("build");
        (built.bytes, 3)
    }

    /// A legacy-shaped segment: no scoring fields, no JSON, no geo, no bounds.
    fn legacy_segment() -> (Vec<u8>, u64) {
        let schema = Schema::new(
            vec![FieldDefinition::new(
                "n",
                FieldType::I64,
                Cardinality::Single,
                FieldOptions::new(false, true, true),
            )],
            None,
        )
        .expect("legacy schema");
        let mut builder = SegmentBuilder::new(schema, AnalyzerRegistry::builtin())
            .expect("builder")
            .with_layout(Layout::Insertion);
        let mut doc = SegmentDocument::new(DocumentKey::new("only").expect("key"));
        doc.insert("n", FieldValues::Single(FieldValue::I64(7)))
            .expect("n");
        builder.add_document(doc).expect("add");
        let built = builder.build().expect("build");
        (built.bytes, 1)
    }

    fn segment_snapshot(bytes: Vec<u8>, doc_count: u64, id: &str) -> SegmentSnapshot {
        let bytes = Arc::new(bytes);
        let meta = SegmentMeta::new(
            id,
            format!("index/segments/{id}.seg"),
            ContentDescriptor::of(&bytes),
            Vec::new(),
            Vec::new(),
            None,
        );
        SegmentSnapshot::new(meta, bytes, doc_count)
    }

    fn snapshot_of(
        bytes: Vec<u8>,
        doc_count: u64,
        admission: u64,
        metadata_cap: u64,
    ) -> ReaderSnapshot {
        ReaderSnapshot::for_test(
            vec![segment_snapshot(bytes, doc_count, "s-test")],
            SegmentLimits::default(),
            admission,
            metadata_cap,
        )
    }

    fn cached_snapshot() -> (ReaderSnapshot, Vec<u8>, u64) {
        let (bytes, doc_count) = fixture_segment();
        (
            snapshot_of(bytes.clone(), doc_count, 1 << 22, 1 << 22),
            bytes,
            doc_count,
        )
    }

    // -----------------------------------------------------------------------
    // G1 — extraction, traits, query-local caches, compatibility
    // -----------------------------------------------------------------------

    // G1-01 / VSR-I04 — compile-time thread-safety proof for shared state.
    #[test]
    fn g1_01_verified_state_and_snapshot_are_send_sync() {
        assert_send_sync::<VerifiedSegmentState>();
        assert_send_sync::<ReaderSnapshot>();
        assert_send_sync::<Arc<VerifiedSegmentState>>();
    }

    // G1-02 — every acquired reader owns independent query-local caches.
    #[test]
    fn g1_02_query_local_caches_are_per_reader() {
        let (snapshot, _, _) = cached_snapshot();
        let first = snapshot.open_segment_reader(0).expect("first");
        let second = snapshot.open_segment_reader(0).expect("second");
        let first_stored = first.reader().stored().expect("stored");
        let first_stored_again = first.reader().stored().expect("stored again");
        let second_stored = second.reader().stored().expect("stored");
        // Within one reader the Rc is reused …
        assert!(Rc::ptr_eq(&first_stored, &first_stored_again));
        // … but never shared with another reader.
        assert!(!Rc::ptr_eq(&first_stored, &second_stored));
        assert_eq!(*first_stored, *second_stored);
        let first_keys = first.reader().doc_keys().expect("keys");
        let second_keys = second.reader().doc_keys().expect("keys");
        assert!(!Rc::ptr_eq(&first_keys, &second_keys));
        assert_eq!(*first_keys, *second_keys);
        let first_live = first.reader().live_docs().expect("live");
        let second_live = second.reader().live_docs().expect("live");
        assert!(!Rc::ptr_eq(&first_live, &second_live));
        assert_eq!(*first_live, *second_live);
        // The shared immutable state is reused.
        assert!(Arc::ptr_eq(
            first.reader().shared_state(),
            second.reader().shared_state()
        ));
    }

    // G1-03 — standalone constructor and `open_directory` stay fully validating.
    #[test]
    fn g1_03_standalone_and_directory_open_unchanged() {
        let (snapshot, bytes, doc_count) = cached_snapshot();
        let cached = snapshot.open_segment_reader(0).expect("cached");
        let standalone =
            SegmentReader::open(bytes.clone(), SegmentLimits::default()).expect("standalone");
        assert_eq!(standalone.doc_count(), doc_count);
        assert_eq!(standalone.doc_count(), cached.reader().doc_count());
        assert_eq!(
            *standalone.doc_keys().expect("keys"),
            *cached.reader().doc_keys().expect("keys")
        );
        assert_eq!(
            standalone.required_features(),
            cached.reader().required_features()
        );
        assert_eq!(
            standalone.sections().len(),
            cached.reader().sections().len()
        );
        assert_eq!(standalone.schema(), cached.reader().schema());

        let directory = MemoryDirectory::new();
        let key = StorageKey::parse("index/segments/s-test.seg").expect("key");
        directory
            .atomic_write(&key, &bytes)
            .expect("write fixture segment");
        let from_directory =
            SegmentReader::open_directory(&directory, &key, SegmentLimits::default())
                .expect("open_directory");
        assert_eq!(from_directory.doc_count(), doc_count);
        assert_eq!(
            standalone
                .postings(0, "alpha")
                .expect("standalone postings")
                .is_some(),
            from_directory
                .postings(0, "alpha")
                .expect("directory postings")
                .is_some()
        );
        // Repository `Directory` object: unused variable guard for the trait import.
        let _: &dyn Directory = &directory;
    }

    // G1-04 — legacy/historical segment shapes are unchanged.
    #[test]
    fn g1_04_legacy_segment_features_unchanged() {
        // A builder-produced segment without JSON paths, spatial trees, bounds or
        // a dictionary: every optional accessor must report absence.
        let (bytes, doc_count) = legacy_segment();
        let snapshot = snapshot_of(bytes.clone(), doc_count, 1 << 22, 1 << 22);
        let guard = snapshot.open_segment_reader(0).expect("reader");
        let reader = guard.reader();
        assert_eq!(
            reader.field_norms().map(|norms| norms.field_ids().count()),
            Some(0)
        );
        assert!(reader.dictionary().is_none());
        assert!(reader.spatial().is_none());
        assert!(reader.time_bounds().is_none());
        assert!(reader.geo_bounds().is_empty());
        assert!(reader.open_json_paths().expect("json paths").is_none());
        assert!(reader.open_columns().expect("columns").is_some());
        let standalone =
            SegmentReader::open(bytes.clone(), SegmentLimits::default()).expect("standalone");
        assert_eq!(
            *reader.doc_keys().expect("keys"),
            *standalone.doc_keys().expect("keys")
        );

        // The frozen legacy golden fixture predates BM25 norms: the cached and
        // uncached paths must both report the absence.
        const LEGACY_GOLDEN: &[u8] = include_bytes!("../../tests/fixtures/segment/golden.seg");
        let legacy = SegmentReader::open(LEGACY_GOLDEN.to_vec(), SegmentLimits::default())
            .expect("legacy golden");
        assert!(legacy.field_norms().is_none());
        let golden_count = legacy.doc_count();
        let golden = snapshot_of(LEGACY_GOLDEN.to_vec(), golden_count, 1 << 22, 1 << 22);
        let golden_guard = golden.open_segment_reader(0).expect("cached legacy golden");
        assert!(golden_guard.reader().field_norms().is_none());
        assert_eq!(golden_guard.reader().doc_count(), golden_count);
        assert_eq!(golden.verification_count(), 1);
    }

    // G1-05 — the zero-cap (independently verified, uncached) reader and the
    // cached reader expose byte-for-byte identical immutable metadata, keys,
    // stored records, liveness, norms, dictionary postings, spatial trees and
    // typed columns.
    #[test]
    fn g1_05_zero_cap_and_cached_readers_are_equivalent() {
        let (bytes, doc_count) = fixture_segment();
        let uncached_snapshot = snapshot_of(bytes.clone(), doc_count, 1 << 22, 0);
        let cached_snapshot = snapshot_of(bytes, doc_count, 1 << 22, 1 << 22);
        let uncached = uncached_snapshot.open_segment_reader(0).expect("uncached");
        let cached = cached_snapshot.open_segment_reader(0).expect("cached");
        assert!(!uncached_snapshot.slot_is_ready(0));
        assert!(cached_snapshot.slot_is_ready(0));
        let (a, b) = (uncached.reader(), cached.reader());

        assert_eq!(a.doc_count(), b.doc_count());
        assert_eq!(a.schema(), b.schema());
        assert_eq!(a.remap(), b.remap());
        assert_eq!(a.required_features(), b.required_features());
        assert_eq!(a.optional_features(), b.optional_features());
        assert_eq!(a.sections(), b.sections());
        assert_eq!(a.geo_bounds(), b.geo_bounds());
        assert_eq!(a.time_bounds(), b.time_bounds());
        assert_eq!(*a.doc_keys().expect("keys"), *b.doc_keys().expect("keys"));
        assert_eq!(*a.stored().expect("stored"), *b.stored().expect("stored"));
        assert_eq!(*a.live_docs().expect("live"), *b.live_docs().expect("live"));

        let norms_a = a.field_norms().expect("norms");
        let norms_b = b.field_norms().expect("norms");
        assert_eq!(
            norms_a.field_ids().collect::<Vec<_>>(),
            norms_b.field_ids().collect::<Vec<_>>()
        );
        for field_id in norms_a.field_ids() {
            assert_eq!(
                norms_a.field(field_id).expect("a").lengths(),
                norms_b.field(field_id).expect("b").lengths()
            );
        }

        let dictionary_a = a.dictionary().expect("dictionary");
        let dictionary_b = b.dictionary().expect("dictionary");
        for (field_id, entries) in dictionary_a.fields() {
            let other = dictionary_b.field(*field_id).expect("field");
            assert_eq!(entries.len(), other.len());
            for (left, right) in entries.iter().zip(other) {
                assert_eq!(left.term, right.term);
                assert_eq!(left.doc_freq, right.doc_freq);
                assert_eq!(left.postings_offset, right.postings_offset);
                assert_eq!(left.postings_length, right.postings_length);
                let postings_left = a.postings_for_entry(left).expect("a postings");
                let postings_right = b.postings_for_entry(right).expect("b postings");
                assert_eq!(
                    postings_left.posting_doc_count(),
                    postings_right.posting_doc_count()
                );
            }
        }

        let spatial_a = a.spatial().expect("spatial");
        let spatial_b = b.spatial().expect("spatial");
        assert_eq!(spatial_a.fields(), spatial_b.fields());

        let count_field = a.schema().field_id("count").expect("count field");
        for doc_id in 0..doc_count {
            assert_eq!(
                a.column_value(count_field, doc_id).expect("a column"),
                b.column_value(count_field, doc_id).expect("b column"),
                "typed column value must match for doc {doc_id}"
            );
        }
        // The uncached path never charges retained metadata.
        assert_eq!(uncached_snapshot.metadata_used(), 0);
        assert!(cached_snapshot.metadata_used() > 0);
    }

    // G5 / PR 15G-A I04 — retained column geometry follows the exact same
    // admission, zero-cap and one-under-cap fallback lifecycle as the rest of
    // the verified metadata.
    #[test]
    fn g5_01_column_geometry_retention_follows_metadata_admission() {
        let (bytes, doc_count) = fixture_segment();
        let limits = SegmentLimits::default();
        let allowance = crate::segment::reader::candidate_allowance_for_test(&bytes, limits)
            .expect("allowance");
        assert!(allowance > 0);
        let field = SegmentReader::open(bytes.clone(), limits)
            .expect("standalone")
            .schema()
            .field_id("count")
            .expect("count field");
        let uncached_values: Vec<_> = (0..doc_count)
            .map(|doc_id| {
                SegmentReader::open(bytes.clone(), limits)
                    .expect("standalone")
                    .column_value(field, doc_id)
                    .expect("value")
            })
            .collect();

        for (cap, retained) in [(0, false), (allowance, true), (allowance - 1, false)] {
            let snapshot = snapshot_of(bytes.clone(), doc_count, 1 << 24, cap);
            let guard = snapshot.open_segment_reader(0).expect("reader");
            assert_eq!(
                guard.reader().shared_state().has_column_geometry(),
                retained,
                "cap {cap} geometry retention"
            );
            for (doc_id, expected) in uncached_values.iter().enumerate() {
                assert_eq!(
                    &guard
                        .reader()
                        .column_value(field, doc_id as u64)
                        .expect("cached value"),
                    expected,
                    "cap {cap} doc {doc_id}"
                );
                assert_eq!(
                    &guard
                        .reader()
                        .open_columns()
                        .expect("columns")
                        .expect("present")
                        .value(field, doc_id as u64)
                        .expect("reader value"),
                    expected,
                    "cap {cap} reader doc {doc_id}"
                );
            }
            drop(guard);
            assert_eq!(snapshot.reader_copy_used(), 0);
        }
    }

    // G5 / PR 15G-A FX-I02 — private observable fallback witness: zero, exact
    // and one-under candidate allowances, four repeated one-under rounds, slot
    // state, verification counts, budget releases and value parity.
    #[test]
    fn g5_02_private_zero_exact_and_one_under_observable_fallback() {
        let (bytes, doc_count) = fixture_segment();
        let limits = SegmentLimits::default();
        let allowance = crate::segment::reader::candidate_allowance_for_test(&bytes, limits)
            .expect("allowance");
        assert!(allowance > 1, "allowance must leave a valid one-under cap");
        let standalone = SegmentReader::open(bytes.clone(), limits).expect("standalone");
        let field = standalone.schema().field_id("count").expect("count field");
        let expected: Vec<_> = (0..doc_count)
            .map(|doc_id| standalone.column_value(field, doc_id).expect("value"))
            .collect();
        assert_eq!(expected.len(), doc_count as usize);

        // cap = 0: usable verified reader, no geometry, no charge, no Ready slot.
        let zero = snapshot_of(bytes.clone(), doc_count, 1 << 24, 0);
        let guard = zero.open_segment_reader(0).expect("zero-cap reader");
        assert!(!guard.reader().shared_state().has_column_geometry());
        assert_eq!(zero.metadata_used(), 0);
        assert!(!zero.slot_is_ready(0));
        assert_eq!(zero.verification_count(), 0);
        for (doc_id, expected) in expected.iter().enumerate() {
            assert_eq!(
                &guard
                    .reader()
                    .column_value(field, doc_id as u64)
                    .expect("value"),
                expected
            );
        }
        drop(guard);
        assert_eq!(zero.reader_copy_used(), 0);

        // cap = allowance: one admitted state, one retained geometry identity and
        // independent query-local counters.
        let exact = snapshot_of(bytes.clone(), doc_count, 1 << 24, allowance);
        let first = exact.open_segment_reader(0).expect("exact reader");
        assert!(first.reader().shared_state().has_column_geometry());
        assert!(exact.metadata_used() > 0);
        assert!(exact.slot_is_ready(0));
        assert_eq!(exact.verification_count(), 1);
        let retained = first
            .reader()
            .shared_state()
            .column_geometry_ptr()
            .expect("retained geometry");
        let second = exact.open_segment_reader(0).expect("second exact reader");
        assert_eq!(
            second
                .reader()
                .shared_state()
                .column_geometry_ptr()
                .expect("same geometry"),
            retained
        );
        let columns_a = first
            .reader()
            .open_columns()
            .expect("columns")
            .expect("present");
        let columns_b = second
            .reader()
            .open_columns()
            .expect("columns")
            .expect("present");
        assert_eq!(columns_a.geometry_ptr(), retained);
        assert_eq!(columns_b.geometry_ptr(), retained);
        assert_eq!(columns_a.blocks_read(), 0);
        assert_eq!(columns_b.blocks_read(), 0);
        for (doc_id, expected) in expected.iter().enumerate() {
            assert_eq!(
                &first
                    .reader()
                    .column_value(field, doc_id as u64)
                    .expect("value"),
                expected
            );
        }
        let budget = exact.metadata_budget_handle();
        drop(columns_a);
        drop(columns_b);
        drop(first);
        drop(second);
        drop(exact);
        assert_eq!(
            budget.used(),
            0,
            "retained charge releases with the last owner"
        );

        // cap = allowance - 1: fallback every time, no publication and no leak.
        let tight = snapshot_of(bytes.clone(), doc_count, 1 << 24, allowance - 1);
        for round in 0..4 {
            let guard = tight.open_segment_reader(0).expect("fallback reader");
            assert!(
                !guard.reader().shared_state().has_column_geometry(),
                "round {round}: fallback must not retain geometry"
            );
            assert_eq!(tight.metadata_used(), 0, "round {round}");
            assert!(!tight.slot_is_ready(0), "round {round}");
            assert_eq!(tight.verification_count(), 0, "round {round}");
            for (doc_id, expected) in expected.iter().enumerate() {
                assert_eq!(
                    &guard
                        .reader()
                        .column_value(field, doc_id as u64)
                        .expect("value"),
                    expected,
                    "round {round} doc {doc_id}"
                );
            }
            drop(guard);
            assert_eq!(tight.reader_copy_used(), 0, "round {round}");
        }
    }

    // G5 / PR 15G-A FX-I02 — decisive public Index writer→commit→reopen path with
    // an exact encoded-resident cap that must take the observable fallback.
    #[test]
    fn g5_03_reopened_index_with_exact_resident_cap_uses_fallback() {
        let directory: Arc<dyn Directory> = Arc::new(MemoryDirectory::new());
        let schema = Schema::new(
            vec![FieldDefinition::new(
                "n",
                FieldType::I64,
                Cardinality::Single,
                FieldOptions::new(false, true, true),
            )],
            None,
        )
        .expect("schema");
        let registry = AnalyzerRegistry::builtin();
        let index = Index::create_with_limits(
            Arc::clone(&directory),
            schema.clone(),
            registry.clone(),
            IndexLimits::default(),
        )
        .expect("create index");
        {
            let mut writer = index.writer().expect("writer");
            let mut document = Document::new(DocumentKey::new("only").expect("key"));
            document
                .insert("n", FieldValues::Single(FieldValue::I64(7)))
                .expect("n");
            writer.insert(document).expect("insert");
            writer.commit().expect("commit");
        }
        // The created handle is pinned to its empty opening view; reopen with
        // default limits to observe the committed generation before measuring
        // the exact resident cap.
        let committed = Index::open_with_limits(
            Arc::clone(&directory),
            schema.clone(),
            registry.clone(),
            IndexLimits::default(),
        )
        .expect("reopen committed generation");
        let first_snapshot = committed.snapshot();
        assert_eq!(first_snapshot.segment_count(), 1);
        let encoded_resident = first_snapshot.resident_bytes();
        assert!(encoded_resident > 0);
        let segment_bytes = first_snapshot.segments()[0].bytes().to_vec();
        let allowance = crate::segment::reader::candidate_allowance_for_test(
            &segment_bytes,
            SegmentLimits::default(),
        )
        .expect("allowance");
        assert!(
            allowance > encoded_resident,
            "candidate allowance {allowance} must exceed encoded resident {encoded_resident}"
        );

        let limits = IndexLimits::default().with_max_snapshot_bytes(encoded_resident);
        let reopened = Index::open_with_limits(Arc::clone(&directory), schema, registry, limits)
            .expect("reopen with exact resident cap");
        let snapshot = reopened.snapshot();
        assert_eq!(snapshot.resident_bytes(), encoded_resident);
        assert_eq!(snapshot.segment_count(), 1);
        for round in 0..4 {
            let guard = snapshot.open_segment_reader(0).expect("reader");
            assert_eq!(guard.reader().doc_count(), 1);
            let field = guard.reader().schema().field_id("n").expect("n");
            assert_eq!(
                guard.reader().column_value(field, 0).expect("value"),
                Some(FieldValues::Single(FieldValue::I64(7)))
            );
            assert!(
                !guard.reader().shared_state().has_column_geometry(),
                "round {round}: reduced cap must use fallback"
            );
            assert_eq!(snapshot.metadata_used(), 0, "round {round}");
            assert!(!snapshot.slot_is_ready(0), "round {round}");
            assert_eq!(snapshot.verification_count(), 0, "round {round}");
            drop(guard);
            assert_eq!(snapshot.reader_copy_used(), 0, "round {round}");
        }
    }

    // -----------------------------------------------------------------------
    // G2 — accounted retained metadata, cap boundaries and fallback
    // -----------------------------------------------------------------------

    // G2-01 / VSR-I10 — zero metadata cap always uses the verified uncached path.
    #[test]
    fn g2_01_zero_metadata_cap_uses_uncached_reader() {
        let (bytes, doc_count) = fixture_segment();
        let snapshot = snapshot_of(bytes, doc_count, 1 << 22, 0);
        let guard = snapshot.open_segment_reader(0).expect("reader");
        assert_eq!(guard.reader().doc_count(), doc_count);
        assert_eq!(snapshot.metadata_used(), 0);
        assert_eq!(snapshot.verification_count(), 0);
        assert!(!snapshot.slot_is_ready(0));
        drop(guard);
        assert_eq!(snapshot.reader_copy_used(), 0);
    }

    // G2-02 / G2-03 / X41 — exact candidate allowance admits; one byte over
    // falls back, and the measured charge never exceeds the allowance.
    #[test]
    fn g2_02_exact_allowance_admits_and_one_byte_over_falls_back() {
        let (bytes, doc_count) = fixture_segment();
        let allowance =
            crate::segment::reader::candidate_allowance_for_test(&bytes, SegmentLimits::default())
                .expect("allowance");
        assert!(allowance > 0);
        let probe = snapshot_of(bytes.clone(), doc_count, 1 << 24, allowance);
        drop(probe.open_segment_reader(0).expect("probe"));
        let measured = probe.metadata_used();
        assert!(measured > 0, "verified state must be charged");
        assert!(
            measured <= allowance,
            "measured retained charge must fit the pre-reserved allowance"
        );
        assert!(probe.slot_is_ready(0));
        drop(probe);

        // Exact allowance: admitted and charged the measured amount.
        let exact = snapshot_of(bytes.clone(), doc_count, 1 << 24, allowance);
        drop(exact.open_segment_reader(0).expect("exact"));
        assert_eq!(exact.metadata_used(), measured);
        assert_eq!(exact.verification_count(), 1);
        assert!(exact.slot_is_ready(0));
        drop(exact);

        // One byte over the allowance: optional failure, verified fallback.
        let tight = snapshot_of(bytes.clone(), doc_count, 1 << 24, allowance - 1);
        let guard = tight.open_segment_reader(0).expect("fallback reader");
        assert_eq!(guard.reader().doc_count(), doc_count);
        assert_eq!(tight.metadata_used(), 0);
        assert_eq!(tight.verification_count(), 0);
        assert!(!tight.slot_is_ready(0));
        drop(guard);
        assert_eq!(tight.reader_copy_used(), 0);
    }

    // G2-04 / G2-17 — repeated optional-cap failures never leak a reservation.
    #[test]
    fn g2_04_repeated_failed_candidates_do_not_leak() {
        let (bytes, doc_count) = fixture_segment();
        let snapshot = snapshot_of(bytes, doc_count, 1 << 22, 1);
        for _ in 0..4 {
            let guard = snapshot.open_segment_reader(0).expect("fallback");
            assert_eq!(guard.reader().doc_count(), doc_count);
            drop(guard);
            assert_eq!(snapshot.metadata_used(), 0);
            assert_eq!(snapshot.reader_copy_used(), 0);
        }
        assert_eq!(snapshot.verification_count(), 0);
    }

    // G2-05 — a very large cap is still measured exactly, not accumulated twice.
    #[test]
    fn g2_05_single_state_is_charged_once_under_a_large_cap() {
        let (bytes, doc_count) = fixture_segment();
        let snapshot = snapshot_of(bytes, doc_count, 1 << 22, u64::MAX);
        let first = snapshot.open_segment_reader(0).expect("first");
        let charged = snapshot.metadata_used();
        let second = snapshot.open_segment_reader(0).expect("second");
        assert_eq!(snapshot.metadata_used(), charged);
        assert_eq!(snapshot.verification_count(), 1);
        assert!(Arc::ptr_eq(
            first.reader().shared_state(),
            second.reader().shared_state()
        ));
    }

    // G2-06 / G2-07 / G2-08 / G2-09 — every nested metadata class is charged.
    #[test]
    fn g2_06_to_09_nested_classes_are_accounted() {
        let (snapshot, _, _) = cached_snapshot();
        let guard = snapshot.open_segment_reader(0).expect("reader");
        let reader = guard.reader();
        let charged = snapshot.metadata_used();
        assert!(charged > 0);

        // Dictionary terms and entry vectors.
        let dictionary = reader.dictionary().expect("dictionary");
        let mut term_bytes = 0u64;
        for (_, entries) in dictionary.fields() {
            term_bytes += (entries.capacity() * std::mem::size_of::<DictionaryEntry>()) as u64;
            for entry in entries {
                term_bytes += entry.term.capacity() as u64;
            }
        }
        assert!(term_bytes > 0);
        assert!(charged >= term_bytes, "dictionary payload must be charged");

        // Schema field names and analyzer/normalizer binding payloads.
        let schema = reader.schema();
        let mut string_bytes = 0u64;
        for field in schema.fields() {
            string_bytes += field.name.capacity() as u64;
            for binding in [field.analyzer.as_ref(), field.normalizer.as_ref()]
                .into_iter()
                .flatten()
            {
                string_bytes += binding.id.capacity() as u64 + binding.version.capacity() as u64;
            }
        }
        assert!(string_bytes > 0, "bindings must retain strings");
        assert!(charged >= string_bytes, "schema strings must be charged");

        // Norms length vectors.
        let norms = reader.field_norms().expect("norms");
        let mut norms_bytes = 0u64;
        for field_id in norms.field_ids() {
            let lengths = norms.field(field_id).expect("norms field");
            norms_bytes += std::mem::size_of_val(lengths.lengths()) as u64;
        }
        assert!(norms_bytes > 0);
        assert!(charged >= norms_bytes, "norms lengths must be charged");

        // JSON-path directory payload and its offset vector.
        let directory_size = std::mem::size_of::<JsonPathDirectory>() as u64;
        assert!(charged >= directory_size);
        assert!(reader.open_json_paths().expect("json paths").is_some());

        // Spatial nested node vectors.
        let spatial = reader.spatial().expect("spatial");
        let mut node_bytes = 0u64;
        for field in spatial.fields() {
            node_bytes += (field.nodes.capacity() * std::mem::size_of::<SpatialNode>()) as u64;
        }
        assert!(node_bytes > 0);
        assert!(charged >= node_bytes, "spatial nodes must be charged");

        // Geo bounds and section directory retention.
        let geo_bytes = std::mem::size_of_val(reader.geo_bounds()) as u64;
        assert!(charged >= geo_bytes);
    }

    // G2-10 / VSR-I09 — the reservation releases on the last `Arc`, not on
    // snapshot drop, and a guard may outlive its snapshot.
    #[test]
    fn g2_10_reservation_releases_on_last_arc_after_snapshot_drop() {
        let (snapshot, _, doc_count) = cached_snapshot();
        let budget = Arc::clone(&snapshot.metadata_budget_handle());
        let guard = snapshot.open_segment_reader(0).expect("reader");
        let charged = snapshot.metadata_used();
        assert!(charged > 0);
        let snapshot = Arc::new(snapshot);
        let cloned = Arc::clone(&snapshot);
        drop(snapshot);
        drop(cloned);
        // The guard still keeps the immutable state (and its charge) alive.
        assert_eq!(budget.used(), charged);
        assert_eq!(guard.reader().doc_count(), doc_count);
        assert_eq!(
            guard.reader().doc_keys().expect("keys").len(),
            doc_count as usize
        );
        drop(guard);
        assert_eq!(budget.used(), 0);
    }

    // G2-11 / VSR-I05 — cache hits still charge the full active-reader admission.
    #[test]
    fn g2_11_cache_hits_keep_full_admission_charge() {
        let (snapshot, bytes, doc_count) = cached_snapshot();
        let snapshot = Arc::new(snapshot);
        let encoded = bytes.len() as u64;
        let first = snapshot.open_segment_reader(0).expect("first");
        let charged_metadata = snapshot.metadata_used();
        assert!(charged_metadata > 0);
        assert_eq!(snapshot.reader_copy_used(), encoded);
        let threads = 7;
        let barrier = Arc::new(Barrier::new(threads + 1));
        let mut handles = Vec::new();
        for _ in 0..threads {
            let snapshot = Arc::clone(&snapshot);
            let barrier = Arc::clone(&barrier);
            handles.push(std::thread::spawn(move || {
                barrier.wait();
                let guard = snapshot.open_segment_reader(0).expect("concurrent reader");
                // Hold the guard so its reservation stays outstanding.
                barrier.wait();
                guard.reader().doc_count()
            }));
        }
        barrier.wait();
        // All threads hold a guard: admission is charged per guard, metadata once.
        barrier.wait();
        for handle in handles {
            assert_eq!(handle.join().expect("thread"), doc_count);
        }
        // Guards are dropped inside the worker; the held `first` guard remains.
        assert_eq!(snapshot.reader_copy_used(), encoded);
        assert_eq!(snapshot.metadata_used(), charged_metadata);
        drop(first);
        assert_eq!(snapshot.reader_copy_used(), 0);
    }

    // G2-12 / X17 / X19 — a genuinely over-limit input is reported with its own
    // authoritative typed error after the optional cache path declines to publish.
    #[test]
    fn g2_12_over_limit_input_reports_authoritative_error() {
        let (bytes, _) = fixture_segment();
        let limits = SegmentLimits::default().with_accepted_segment_bytes(16);
        let snapshot = ReaderSnapshot::for_test(
            vec![segment_snapshot(bytes, 3, "s-limit")],
            limits,
            1 << 22,
            1 << 22,
        );
        let error = open_error(&snapshot);
        assert!(matches!(
            error,
            IndexError::Segment(crate::segment::SegmentError::LimitExceeded { .. })
        ));
        assert_eq!(snapshot.metadata_used(), 0);
        assert!(!snapshot.slot_is_ready(0));
    }

    // -----------------------------------------------------------------------
    // G3 — integrity provenance and snapshot isolation
    // -----------------------------------------------------------------------

    // G3-01 / VSR-I01 — repeated reads reuse the exact same verified state.
    #[test]
    fn g3_01_repeated_reads_reuse_same_verified_state() {
        let (snapshot, _, _) = cached_snapshot();
        let first = snapshot.open_segment_reader(0).expect("first");
        let first_ptr = Arc::as_ptr(first.reader().shared_state());
        for _ in 0..3 {
            let guard = snapshot.open_segment_reader(0).expect("repeat");
            assert_eq!(Arc::as_ptr(guard.reader().shared_state()), first_ptr);
            assert_eq!(
                *guard.reader().doc_keys().expect("keys"),
                *first.reader().doc_keys().expect("keys")
            );
        }
        assert_eq!(snapshot.verification_count(), 1);
    }

    /// Locate `(body_offset, body_len, digest_offset)` of one section by walking
    /// the fixed-width footer directory from the trailer.
    fn section_extents(bytes: &[u8], kind: SectionKind) -> (usize, usize, usize) {
        let trailer_offset = bytes.len() - 64;
        let section_count = u32::from_le_bytes(
            bytes[trailer_offset + 24..trailer_offset + 28]
                .try_into()
                .expect("count"),
        ) as usize;
        let directory_start = trailer_offset - section_count * 60;
        for index in 0..section_count {
            let entry = directory_start + index * 60;
            let raw = u16::from_le_bytes(bytes[entry..entry + 2].try_into().expect("kind"));
            if raw != kind as u16 {
                continue;
            }
            let offset =
                u64::from_le_bytes(bytes[entry + 12..entry + 20].try_into().expect("offset"))
                    as usize;
            let length =
                u64::from_le_bytes(bytes[entry + 20..entry + 28].try_into().expect("length"))
                    as usize;
            return (offset, length, entry + 28);
        }
        panic!("section not found");
    }

    /// Rewrite a section body, re-seal its digest and re-seal the envelope.
    fn retamper(bytes: &mut [u8], kind: SectionKind, mutate: impl Fn(&mut [u8])) {
        let (offset, length, digest_offset) = section_extents(bytes, kind);
        mutate(&mut bytes[offset..offset + length]);
        let digest = sha256(&bytes[offset..offset + length]);
        bytes[digest_offset..digest_offset + 32].copy_from_slice(&digest);
        let trailer_offset = bytes.len() - 64;
        let envelope = sha256(&bytes[..trailer_offset]);
        bytes[trailer_offset + 32..trailer_offset + 64].copy_from_slice(&envelope);
    }

    fn open_error(snapshot: &ReaderSnapshot) -> IndexError {
        snapshot.open_segment_reader(0).expect_err("must fail")
    }

    // G3-02 — envelope (whole-container) corruption fails closed, no fallback.
    #[test]
    fn g3_02_envelope_corruption_fails_closed() {
        let (bytes, doc_count) = fixture_segment();
        let mut corrupt = bytes;
        let last = corrupt.len() - 1;
        corrupt[last] ^= 0xFF;
        let snapshot = snapshot_of(corrupt, doc_count, 1 << 22, 1 << 22);
        let error = open_error(&snapshot);
        assert!(matches!(
            error,
            IndexError::Segment(crate::segment::SegmentError::DigestMismatch { .. })
        ));
        assert_eq!(snapshot.metadata_used(), 0);
        assert!(!snapshot.slot_is_ready(0));
        assert_eq!(snapshot.reader_copy_used(), 0);
        // A failed verification is never cached as a hit.
        assert!(matches!(
            open_error(&snapshot),
            IndexError::Segment(crate::segment::SegmentError::DigestMismatch { .. })
        ));
        assert!(!snapshot.slot_is_ready(0));
    }

    // G3-03 — a section digest mismatch fails closed even with a valid envelope.
    #[test]
    fn g3_03_section_digest_corruption_fails_closed() {
        let (bytes, doc_count) = fixture_segment();
        let mut corrupt = bytes;
        {
            let (offset, length, digest_offset) =
                section_extents(&corrupt, SectionKind::Dictionary);
            let mut body = corrupt[offset..offset + length].to_vec();
            body[0] ^= 0xFF;
            corrupt[offset..offset + length].copy_from_slice(&body);
            let trailer_offset = corrupt.len() - 64;
            let envelope = sha256(&corrupt[..trailer_offset]);
            corrupt[trailer_offset + 32..trailer_offset + 64].copy_from_slice(&envelope);
            let _ = digest_offset;
        }
        let snapshot = snapshot_of(corrupt, doc_count, 1 << 22, 1 << 22);
        assert!(matches!(
            open_error(&snapshot),
            IndexError::Segment(crate::segment::SegmentError::DigestMismatch { .. })
        ));
        assert_eq!(snapshot.metadata_used(), 0);
        assert!(!snapshot.slot_is_ready(0));
    }

    // G3-04 — malformed metadata (valid digests) still fails closed.
    #[test]
    fn g3_04_malformed_metadata_fails_closed() {
        let (bytes, doc_count) = fixture_segment();
        let mut corrupt = bytes;
        // Break the BM25 norms payload: declared doc count no longer matches.
        retamper(&mut corrupt, SectionKind::FieldNorms, |body| {
            body[2..10].copy_from_slice(&99u64.to_le_bytes());
        });
        let snapshot = snapshot_of(corrupt, doc_count, 1 << 22, 1 << 22);
        assert!(matches!(
            open_error(&snapshot),
            IndexError::Segment(crate::segment::SegmentError::Corrupt { .. })
        ));
        assert_eq!(snapshot.metadata_used(), 0);
        assert!(!snapshot.slot_is_ready(0));
    }

    // G3-04b — a malformed JSON-path directory also fails closed.
    #[test]
    fn g3_04b_malformed_json_paths_fail_closed() {
        let (bytes, doc_count) = fixture_segment();
        let mut corrupt = bytes;
        retamper(&mut corrupt, SectionKind::JsonPaths, |body| {
            body[0] = 9; // unsupported payload version
        });
        let snapshot = snapshot_of(corrupt, doc_count, 1 << 22, 1 << 22);
        assert!(matches!(
            open_error(&snapshot),
            IndexError::Segment(crate::segment::SegmentError::Corrupt { .. })
        ));
        assert_eq!(snapshot.metadata_used(), 0);
        assert!(!snapshot.slot_is_ready(0));
    }

    // G3-05 — descriptor verification stays authoritative on cached readers.
    #[test]
    fn g3_05_descriptor_verification_unchanged() {
        let (snapshot, bytes, _) = cached_snapshot();
        let guard = snapshot.open_segment_reader(0).expect("reader");
        let good = ContentDescriptor::of(&bytes);
        guard
            .reader()
            .verify_content_descriptor(&good)
            .expect("matching descriptor");
        let mut wrong_bytes = bytes.clone();
        wrong_bytes.push(0);
        let wrong = ContentDescriptor::of(&wrong_bytes);
        assert!(guard.reader().verify_content_descriptor(&wrong).is_err());
    }

    // G3-06 / X43 — identical ids with different bytes are never trusted.
    #[test]
    fn g3_06_same_ids_different_bytes_are_never_trusted() {
        let (bytes, doc_count) = fixture_segment();
        let (legacy_bytes, legacy_docs) = legacy_segment();
        let first = ReaderSnapshot::for_test(
            vec![segment_snapshot(bytes.clone(), doc_count, "s-same")],
            SegmentLimits::default(),
            1 << 22,
            1 << 22,
        );
        let second = ReaderSnapshot::for_test(
            vec![segment_snapshot(legacy_bytes, legacy_docs, "s-same")],
            SegmentLimits::default(),
            1 << 22,
            1 << 22,
        );
        let first_guard = first.open_segment_reader(0).expect("first");
        let second_guard = second.open_segment_reader(0).expect("second");
        assert_eq!(first_guard.reader().doc_count(), doc_count);
        assert_eq!(second_guard.reader().doc_count(), legacy_docs);
        assert!(!Arc::ptr_eq(
            first_guard.reader().shared_state(),
            second_guard.reader().shared_state()
        ));
        assert_eq!(first.verification_count(), 1);
        assert_eq!(second.verification_count(), 1);

        // Corrupt bytes under the same identifiers must not inherit state.
        let mut corrupt = bytes;
        let last = corrupt.len() - 1;
        corrupt[last] ^= 0x01;
        let third = ReaderSnapshot::for_test(
            vec![segment_snapshot(corrupt, doc_count, "s-same")],
            SegmentLimits::default(),
            1 << 22,
            1 << 22,
        );
        assert!(matches!(open_error(&third), IndexError::Segment(_)));
        assert_eq!(third.metadata_used(), 0);
    }

    // G3-07 / VSR-I03 — snapshot masks are never captured by cached state.
    #[test]
    fn g3_07_effective_masks_remain_snapshot_owned() {
        let (bytes, doc_count) = fixture_segment();
        let segment = segment_snapshot(bytes, doc_count, "s-mask");
        let limits = SegmentLimits::default();
        let pins = PinCounter::new(4).expect("pins");
        let all_live = ReaderSnapshot::new_with_masks(
            Some(1),
            1,
            vec![segment.clone()],
            vec![None],
            limits,
            Arc::clone(&pins),
            1 << 22,
        )
        .expect("all live");
        let masked = ReaderSnapshot::new_with_masks(
            Some(2),
            2,
            vec![segment],
            vec![Some(Arc::new(vec![true, false, true]))],
            limits,
            pins,
            1 << 22,
        )
        .expect("masked");
        let all_guard = all_live.open_segment_reader(0).expect("all");
        let masked_guard = masked.open_segment_reader(0).expect("masked");
        let all_live_flags = all_live
            .effective_live_docs(0, all_guard.reader())
            .expect("all flags");
        let masked_flags = masked
            .effective_live_docs(0, masked_guard.reader())
            .expect("masked flags");
        assert_eq!(*all_live_flags, vec![true, true, true]);
        assert_eq!(*masked_flags, vec![true, false, true]);
        // The immutable segment state (and its own live bitmap) is identical.
        assert_eq!(
            *all_guard.reader().live_docs().expect("live"),
            *masked_guard.reader().live_docs().expect("live")
        );
        assert_eq!(all_live.document_count(), 3);
        assert_eq!(masked.document_count(), 2);
    }

    // -----------------------------------------------------------------------
    // G4 — slot state machine, concurrency, failure and unwind
    // -----------------------------------------------------------------------

    fn race_first_open(threads: usize) {
        let (bytes, doc_count) = fixture_segment();
        let snapshot = Arc::new(snapshot_of(bytes, doc_count, 1 << 24, 1 << 22));
        let barrier = Arc::new(Barrier::new(threads));
        let mut handles = Vec::new();
        for _ in 0..threads {
            let snapshot = Arc::clone(&snapshot);
            let barrier = Arc::clone(&barrier);
            handles.push(std::thread::spawn(move || {
                barrier.wait();
                let guard = snapshot.open_segment_reader(0).expect("racing reader");
                let keys = guard.reader().doc_keys().expect("keys");
                (
                    guard.reader().doc_count(),
                    keys.as_ref().clone(),
                    Arc::as_ptr(guard.reader().shared_state()) as usize,
                )
            }));
        }
        let mut results = Vec::new();
        for handle in handles {
            results.push(handle.join().expect("thread"));
        }
        let reference = results.remove(0);
        for result in &results {
            assert_eq!(result.0, reference.0);
            assert_eq!(result.1, reference.1);
            assert_eq!(result.2, reference.2, "all threads must share one state");
        }
        assert_eq!(snapshot.verification_count(), 1, "exactly one verification");
        assert_eq!(snapshot.reader_copy_used(), 0, "all guards released");
    }

    // G4-01..G4-03 / VSR-I04 — racing first opens verify exactly once.
    #[test]
    fn g4_01_racing_first_opens_verify_once() {
        race_first_open(2);
        race_first_open(8);
        race_first_open(32);
    }

    // G4-04 — a failed validation wakes waiters and publishes nothing.
    #[test]
    fn g4_04_failed_validation_wakes_waiters() {
        let (bytes, doc_count) = fixture_segment();
        let mut corrupt = bytes;
        let last = corrupt.len() - 1;
        corrupt[last] ^= 0xFF;
        let snapshot = Arc::new(snapshot_of(corrupt, doc_count, 1 << 24, 1 << 22));
        let barrier = Arc::new(Barrier::new(8));
        let mut handles = Vec::new();
        for _ in 0..8 {
            let snapshot = Arc::clone(&snapshot);
            let barrier = Arc::clone(&barrier);
            handles.push(std::thread::spawn(move || {
                barrier.wait();
                snapshot.open_segment_reader(0).is_err()
            }));
        }
        for handle in handles {
            assert!(handle.join().expect("thread"), "every caller must fail");
        }
        assert_eq!(snapshot.metadata_used(), 0);
        assert_eq!(snapshot.reader_copy_used(), 0);
        assert!(!snapshot.slot_is_ready(0));
        assert_eq!(snapshot.verification_count(), 0);
    }

    // G4-05 / X23 — an injected build error propagates and leaves the slot empty.
    #[test]
    fn g4_05_artificial_build_failure_recovers() {
        let (snapshot, _, _) = cached_snapshot();
        snapshot.set_build_fault(BuildFault::Fail);
        let error = open_error(&snapshot);
        assert!(matches!(error, IndexError::CorruptCommittedState { .. }));
        assert!(!snapshot.slot_is_ready(0));
        assert_eq!(snapshot.metadata_used(), 0);
        assert_eq!(snapshot.reader_copy_used(), 0);
        snapshot.set_build_fault(BuildFault::None);
        drop(snapshot.open_segment_reader(0).expect("retry succeeds"));
        assert_eq!(snapshot.verification_count(), 1);
        assert!(snapshot.slot_is_ready(0));
    }

    // G4-06 / X24 — a poisoned slot lock fails closed without leaking.
    #[test]
    fn g4_06_poisoned_slot_fails_closed() {
        let (snapshot, _, _) = cached_snapshot();
        snapshot.poison_slot(0);
        let error = open_error(&snapshot);
        assert!(matches!(error, IndexError::CorruptCommittedState { .. }));
        assert_eq!(snapshot.metadata_used(), 0);
        assert_eq!(snapshot.reader_copy_used(), 0);
        assert!(!snapshot.slot_is_ready(0));
    }

    // G4-07 — a panic during verification unwinds with slot and budget cleanup.
    #[test]
    fn g4_07_panic_during_build_restores_slot() {
        let (snapshot, _, _) = cached_snapshot();
        snapshot.set_build_fault(BuildFault::Panic);
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _ = snapshot.open_segment_reader(0);
        }));
        assert!(result.is_err(), "injected panic must unwind");
        assert!(!snapshot.slot_is_ready(0));
        assert_eq!(snapshot.metadata_used(), 0);
        assert_eq!(snapshot.reader_copy_used(), 0);
        snapshot.set_build_fault(BuildFault::None);
        drop(snapshot.open_segment_reader(0).expect("retry succeeds"));
        assert_eq!(snapshot.verification_count(), 1);
    }

    // G4-08 — the snapshot may be dropped while a guard is in use.
    #[test]
    fn g4_08_guard_outlives_snapshot() {
        let (snapshot, _, doc_count) = cached_snapshot();
        let snapshot = Arc::new(snapshot);
        let guard = snapshot.open_segment_reader(0).expect("reader");
        drop(snapshot);
        assert_eq!(guard.reader().doc_count(), doc_count);
        assert_eq!(
            guard.reader().stored().expect("stored").len(),
            doc_count as usize
        );
        assert_eq!(
            guard.reader().doc_keys().expect("keys").len(),
            doc_count as usize
        );
    }

    // G4-09 / VSR-I06 — no slot lock is held during or after acquisition.
    #[test]
    fn g4_09_no_lock_held_across_query() {
        let (snapshot, _, _) = cached_snapshot();
        let guard = snapshot.open_segment_reader(0).expect("reader");
        assert!(snapshot.slot_is_unlocked(0));
        let _ = guard.reader().stored().expect("stored");
        let _ = guard.reader().doc_keys().expect("keys");
        let _ = guard.reader().postings(0, "alpha").expect("postings");
        assert!(snapshot.slot_is_unlocked(0));
        // Concurrent acquisition still progresses while guards are held.
        let second = snapshot.open_segment_reader(0).expect("second");
        assert!(snapshot.slot_is_unlocked(0));
        drop(second);
        drop(guard);
    }

    // G4-10 — out-of-range indices remain typed and charge nothing.
    #[test]
    fn g4_10_out_of_range_index_is_typed() {
        let (snapshot, _, _) = cached_snapshot();
        assert!(matches!(
            snapshot.open_segment_reader(3),
            Err(IndexError::SegmentOutOfRange { index: 3, count: 1 })
        ));
        assert_eq!(snapshot.reader_copy_used(), 0);
        assert_eq!(snapshot.metadata_used(), 0);
    }

    // -----------------------------------------------------------------------
    // C15A-01 — implicit identity remap must be included in the candidate
    // allowance (fixup on the PR 15C-A verified-state cache).
    //
    // Both an explicit `SortedRemap` section and an absent one produce a
    // `DocRemap` holding two `doc_count`-long `u64` vectors; the section only
    // decides where the values come from. The allowance is therefore
    // unconditional.
    // -----------------------------------------------------------------------

    /// A minimal codec schema used by the controlled allowance fixtures.
    fn c15a01_minimal_schema() -> CodecSchema {
        let contract = Schema::new(
            vec![FieldDefinition::new(
                "k",
                FieldType::Keyword,
                Cardinality::Single,
                FieldOptions::indexed_stored(),
            )],
            None,
        )
        .expect("minimal contract schema");
        let bindings = crate::analysis::SchemaAnalyzerBindings::resolve(
            &contract,
            &AnalyzerRegistry::builtin(),
        )
        .expect("bindings");
        CodecSchema::from_contract(&contract, &bindings).expect("codec schema")
    }

    /// A controlled, structurally valid segment with only a schema section and,
    /// optionally, an explicit non-identity `SortedRemap` section. All other
    /// optional sections are absent, so the allowance formula is fully known.
    fn c15a01_minimal_segment(doc_count: u64, remap_order: Option<Vec<u64>>) -> Vec<u8> {
        let schema = c15a01_minimal_schema();
        let body = schema.encode().expect("schema body");
        let mut builder = ContainerBuilder::new(ContainerKind::Segment, doc_count);
        builder.section(SectionKind::Schema, 0, 0, body);
        if let Some(order) = remap_order {
            let remap = DocRemap::from_order(order).expect("valid permutation");
            assert!(
                !remap.is_identity(),
                "the explicit fixture must be a real remap"
            );
            builder.require_feature(FEATURE_REMAP, 1);
            builder.section(SectionKind::SortedRemap, 0, 0, remap.encode());
        }
        builder.build().expect("minimal segment container")
    }

    /// Prove section presence/absence from the parsed container directory.
    fn c15a01_has_section(bytes: &[u8], kind: SectionKind) -> bool {
        parse_container(bytes, &SegmentLimits::default())
            .expect("fixture parses")
            .sections()
            .iter()
            .any(|entry| entry.kind == kind)
    }

    /// Independent checked-arithmetic oracle for the controlled fixture's
    /// complete candidate allowance. It never calls `decode_allowance`.
    fn c15a01_expected_minimal_allowance(doc_count: u64, schema_len: u64) -> u64 {
        let limits = SegmentLimits::default();
        let sections = (limits.max_sections() as u64)
            .checked_mul(std::mem::size_of::<SectionEntry>() as u64)
            .expect("sections bound");
        let features = 2u64
            .checked_mul(limits.max_features() as u64)
            .and_then(|count| count.checked_mul(std::mem::size_of::<(u16, u16)>() as u64))
            .expect("features bound");
        let state = std::mem::size_of::<VerifiedSegmentState>() as u64;
        let parser = sections
            .checked_add(features)
            .and_then(|total| total.checked_add(state))
            .expect("parser allowance");
        let schema = (schema_len / 13)
            .checked_mul(std::mem::size_of::<CodecField>() as u64)
            .and_then(|bound| bound.checked_add(schema_len))
            .expect("schema allowance");
        let remap = c15a01_remap_term(doc_count);
        parser
            .checked_add(schema)
            .and_then(|total| total.checked_add(remap))
            .expect("total allowance")
    }

    /// The retained payload of the two doc-id remap vectors, checked.
    fn c15a01_remap_term(doc_count: u64) -> u64 {
        doc_count
            .checked_mul(2)
            .and_then(|doubled| doubled.checked_mul(std::mem::size_of::<u64>() as u64))
            .expect("remap allowance")
    }

    fn c15a01_allowance(bytes: &[u8]) -> u64 {
        crate::segment::reader::candidate_allowance_for_test(bytes, SegmentLimits::default())
            .expect("candidate allowance")
    }

    // FX-T01 / FX-T02 / FX-I01 — the allowance equals the independent oracle,
    // which contains the two-vector remap payload, for both remap encodings.
    #[test]
    fn c15a01_t01_implicit_identity_remap_allowance_is_exact() {
        let schema_len = c15a01_minimal_schema().encode().expect("schema body").len() as u64;
        let bytes = c15a01_minimal_segment(3, None);
        assert!(
            !c15a01_has_section(&bytes, SectionKind::SortedRemap),
            "the implicit fixture must not carry a SortedRemap section"
        );
        let expected = c15a01_expected_minimal_allowance(3, schema_len);
        assert_eq!(c15a01_remap_term(3), 48);
        assert_eq!(c15a01_allowance(&bytes), expected);
    }

    #[test]
    fn c15a01_t02_explicit_sorted_remap_allowance_is_exact() {
        let schema_len = c15a01_minimal_schema().encode().expect("schema body").len() as u64;
        let bytes = c15a01_minimal_segment(3, Some(vec![2, 0, 1]));
        assert!(
            c15a01_has_section(&bytes, SectionKind::SortedRemap),
            "the explicit fixture must carry a SortedRemap section"
        );
        assert_eq!(
            c15a01_allowance(&bytes),
            c15a01_expected_minimal_allowance(3, schema_len)
        );
    }

    // FX-T03 — zero/singleton/multi-doc boundaries; the remap term is exactly
    // `2 * doc_count * size_of::<u64>()` and the doc-count differential is
    // slop-free.
    #[test]
    fn c15a01_t03_remap_allowance_scales_with_doc_count() {
        let schema_len = c15a01_minimal_schema().encode().expect("schema body").len() as u64;
        let mut allowance_by_docs = Vec::new();
        for doc_count in [0u64, 1, 5] {
            let bytes = c15a01_minimal_segment(doc_count, None);
            assert!(!c15a01_has_section(&bytes, SectionKind::SortedRemap));
            let allowance = c15a01_allowance(&bytes);
            assert_eq!(
                allowance,
                c15a01_expected_minimal_allowance(doc_count, schema_len)
            );
            allowance_by_docs.push((doc_count, allowance));
        }
        assert_eq!(
            allowance_by_docs[0].1,
            c15a01_expected_minimal_allowance(0, schema_len)
        );
        // Identical non-remap structure: only the remap term can differ.
        let (one_doc, one_allowance) = allowance_by_docs[1];
        let (five_docs, five_allowance) = allowance_by_docs[2];
        assert_eq!(one_doc, 1);
        assert_eq!(five_docs, 5);
        assert_eq!(
            five_allowance - one_allowance,
            c15a01_remap_term(5) - c15a01_remap_term(1),
            "the doc-count differential must be exactly the remap payload"
        );
    }

    // FX-T04 / FX-I02 — regression killer: the two fixtures are structurally
    // identical apart from the remap section, so their allowances must match.
    // The pre-fix conditional implementation omitted `2 * doc_count * 8` for the
    // absent-section fixture and therefore produced a smaller total.
    #[test]
    fn c15a01_t04_absent_and_present_remap_allowances_match() {
        let absent = c15a01_minimal_segment(4, None);
        let present = c15a01_minimal_segment(4, Some(vec![3, 1, 0, 2]));
        assert!(!c15a01_has_section(&absent, SectionKind::SortedRemap));
        assert!(c15a01_has_section(&present, SectionKind::SortedRemap));
        let absent_allowance = c15a01_allowance(&absent);
        let present_allowance = c15a01_allowance(&present);
        assert_eq!(
            absent_allowance, present_allowance,
            "an implicit identity remap is not cheaper than an explicit section"
        );
        assert!(absent_allowance > c15a01_remap_term(4));
    }

    // FX-T05 / FX-I03 / FX-I04 — a real absent-remap production fixture is
    // admitted at exactly its candidate allowance, verifies once and is reused
    // while two acquisitions overlap.
    #[test]
    fn c15a01_t05_absent_remap_segment_is_cached_and_reused() {
        let (bytes, doc_count) = fixture_segment();
        assert!(
            !c15a01_has_section(&bytes, SectionKind::SortedRemap),
            "the cached-path fixture must exercise the implicit identity remap"
        );
        let allowance = c15a01_allowance(&bytes);
        assert!(allowance > c15a01_remap_term(doc_count));
        let snapshot = snapshot_of(bytes.clone(), doc_count, 1 << 22, allowance);
        assert_eq!(snapshot.metadata_used(), 0);

        let first = snapshot.open_segment_reader(0).expect("first reader");
        assert!(snapshot.slot_is_ready(0), "the admitted state must publish");
        assert_eq!(snapshot.verification_count(), 1);
        let charged = snapshot.metadata_used();
        assert!(charged > 0, "a cached state must retain a charge");
        assert!(
            charged <= allowance,
            "measured charge must fit the allowance"
        );
        assert_eq!(first.reader().doc_count(), doc_count);
        let encoded = bytes.len() as u64;
        assert_eq!(snapshot.reader_copy_used(), encoded);

        let second = snapshot.open_segment_reader(0).expect("second reader");
        assert!(Arc::ptr_eq(
            first.reader().shared_state(),
            second.reader().shared_state()
        ));
        assert_eq!(snapshot.verification_count(), 1, "no second verification");
        assert_eq!(snapshot.metadata_used(), charged, "no second charge");
        assert_eq!(second.reader().doc_count(), doc_count);
        assert_eq!(
            *second.reader().doc_keys().expect("keys"),
            *first.reader().doc_keys().expect("keys")
        );
        // Independent, fully validating reader over the same bytes agrees.
        let standalone =
            SegmentReader::open(bytes.clone(), SegmentLimits::default()).expect("standalone");
        assert_eq!(
            *standalone.doc_keys().expect("keys"),
            *first.reader().doc_keys().expect("keys")
        );
        assert_eq!(standalone.schema(), first.reader().schema());
        assert_eq!(snapshot.reader_copy_used(), 2 * encoded);

        drop(second);
        drop(first);
        assert_eq!(snapshot.reader_copy_used(), 0);

        let third = snapshot.open_segment_reader(0).expect("third reader");
        assert_eq!(snapshot.verification_count(), 1);
        assert_eq!(snapshot.metadata_used(), charged);
        assert_eq!(third.reader().doc_count(), doc_count);
        drop(third);
        assert_eq!(snapshot.reader_copy_used(), 0);
    }

    // FX-T06 / FX-I06 — one byte below the candidate allowance rejects the
    // candidate and takes the independently verified uncached path.
    #[test]
    fn c15a01_t06_absent_remap_falls_back_one_under_allowance() {
        let (bytes, doc_count) = fixture_segment();
        assert!(!c15a01_has_section(&bytes, SectionKind::SortedRemap));
        let allowance = c15a01_allowance(&bytes);
        assert!(allowance > 1);
        let snapshot = snapshot_of(bytes.clone(), doc_count, 1 << 22, allowance - 1);
        let guard = snapshot.open_segment_reader(0).expect("verified fallback");
        assert_eq!(guard.reader().doc_count(), doc_count);
        assert!(!snapshot.slot_is_ready(0), "no candidate may be published");
        assert_eq!(snapshot.verification_count(), 0);
        assert_eq!(snapshot.metadata_used(), 0);
        assert_eq!(snapshot.reader_copy_used(), bytes.len() as u64);
        drop(guard);
        assert_eq!(snapshot.reader_copy_used(), 0);
        assert_eq!(snapshot.metadata_used(), 0);
    }

    // FX-T08 (reader level) — an explicit `SortedRemap` state-0 payload and an
    // absent section produce the same mapping through the cached path, and both
    // are admitted and reused.
    #[test]
    fn c15a03_t08b_state_zero_and_absent_section_agree_through_snapshot() {
        let schema = c15a01_minimal_schema();
        let body = schema.encode().expect("schema body");
        let mut builder = ContainerBuilder::new(ContainerKind::Segment, 3);
        builder.section(SectionKind::Schema, 0, 0, body);
        builder.require_feature(FEATURE_REMAP, 1);
        // `DocRemap::encode()` writes the identity marker for an identity remap.
        builder.section(
            SectionKind::SortedRemap,
            0,
            0,
            DocRemap::identity(3).encode(),
        );
        let explicit = builder.build().expect("state-0 container");
        let absent = c15a01_minimal_segment(3, None);
        assert!(
            c15a01_has_section(&explicit, SectionKind::SortedRemap),
            "the explicit fixture must carry a SortedRemap section"
        );
        assert!(!c15a01_has_section(&absent, SectionKind::SortedRemap));

        let explicit_snapshot =
            snapshot_of(explicit.clone(), 3, 1 << 20, c15a01_allowance(&explicit));
        let absent_snapshot = snapshot_of(absent.clone(), 3, 1 << 20, c15a01_allowance(&absent));
        let explicit_guard = explicit_snapshot.open_segment_reader(0).expect("explicit");
        let absent_guard = absent_snapshot.open_segment_reader(0).expect("absent");
        assert!(explicit_snapshot.slot_is_ready(0));
        assert!(absent_snapshot.slot_is_ready(0));
        assert_eq!(
            explicit_guard.reader().remap(),
            absent_guard.reader().remap()
        );
        assert!(explicit_guard.reader().remap().is_identity());
        assert_eq!(explicit_guard.reader().remap().doc_count(), 3);
        for doc_id in 0..3u64 {
            assert_eq!(
                explicit_guard
                    .reader()
                    .remap()
                    .physical_to_original(doc_id)
                    .expect("explicit mapping"),
                doc_id
            );
            assert_eq!(
                absent_guard
                    .reader()
                    .remap()
                    .original_to_physical(doc_id)
                    .expect("absent mapping"),
                doc_id
            );
        }
        // Uncached (fully validating) readers agree.
        let explicit_uncached =
            SegmentReader::open(explicit, SegmentLimits::default()).expect("standalone explicit");
        let absent_uncached =
            SegmentReader::open(absent, SegmentLimits::default()).expect("standalone absent");
        assert_eq!(explicit_uncached.remap(), explicit_guard.reader().remap());
        assert_eq!(absent_uncached.remap(), absent_guard.reader().remap());
        assert_eq!(explicit_snapshot.verification_count(), 1);
        assert_eq!(absent_snapshot.verification_count(), 1);
    }

    // FX-T09 / FX-I06 — corruption of an absent-remap segment still fails closed
    // with the original typed error and leaves no reservation behind.
    #[test]
    fn c15a01_t09_absent_remap_corruption_still_fails_closed() {
        let (bytes, doc_count) = fixture_segment();
        assert!(!c15a01_has_section(&bytes, SectionKind::SortedRemap));
        let allowance = c15a01_allowance(&bytes);
        let mut corrupt = bytes;
        let last = corrupt.len() - 1;
        corrupt[last] ^= 0xFF;
        let snapshot = snapshot_of(corrupt, doc_count, 1 << 22, allowance);
        assert!(matches!(
            open_error(&snapshot),
            IndexError::Segment(crate::segment::SegmentError::DigestMismatch { .. })
        ));
        assert!(!snapshot.slot_is_ready(0));
        assert_eq!(snapshot.verification_count(), 0);
        assert_eq!(snapshot.metadata_used(), 0);
        assert_eq!(snapshot.reader_copy_used(), 0);
    }

    // S4 — a cache hit still fails when the active-reader admission budget is
    // exhausted (X28: no cache bypass).
    #[test]
    fn g4_11_cache_hit_still_obeys_admission_budget() {
        let (bytes, doc_count) = fixture_segment();
        let encoded = bytes.len() as u64;
        let snapshot = snapshot_of(bytes, doc_count, encoded, 1 << 22);
        let guard = snapshot.open_segment_reader(0).expect("first");
        assert!(snapshot.slot_is_ready(0));
        assert!(matches!(
            snapshot.open_segment_reader(0),
            Err(IndexError::ResourceLimit { .. })
        ));
        drop(guard);
        assert_eq!(snapshot.reader_copy_used(), 0);
        assert!(snapshot.metadata_used() > 0);
    }

    // -----------------------------------------------------------------------
    // PERF-07-C — snapshot-prepared effective-live membership
    // -----------------------------------------------------------------------

    use crate::segment::SegmentError;
    use crate::segment::live_docs::{
        self, ForceCLocal, LiveDocsCacheState, LiveWorkCounts, capture_work_counts,
        reset_work_counts,
    };

    /// The literal nine-slot physical fixture flags (physical id order).
    const P: [bool; 9] = [true, false, true, true, false, true, false, true, true];
    const M1: [bool; 9] = [true, true, false, true, true, false, true, false, true];
    const M2: [bool; 9] = [false, false, true, false, true, true, false, true, false];
    const P_M1: [bool; 9] = [true, false, false, true, false, false, false, false, true];
    const P_M2: [bool; 9] = [false, false, true, false, false, true, false, true, false];
    const NINE_TRUE: [bool; 9] = [true; 9];
    const NINE_FALSE: [bool; 9] = [false; 9];
    const EIGHT_TRUE: [bool; 8] = [true; 8];

    fn live_segment(flags: &[bool]) -> (Vec<u8>, u64) {
        let mut builder = SegmentBuilder::new(fixture_schema(), AnalyzerRegistry::builtin())
            .expect("builder")
            .with_layout(Layout::Insertion);
        for (index, live) in flags.iter().enumerate() {
            let mut doc =
                SegmentDocument::new(DocumentKey::new(format!("pc{index:06}")).expect("key"))
                    .with_live(*live);
            doc.insert(
                "body",
                FieldValues::Single(FieldValue::Text("alpha beta gamma".to_owned())),
            )
            .expect("body");
            builder.add_document(doc).expect("add");
        }
        let built = builder.build().expect("build");
        (built.bytes, flags.len() as u64)
    }

    fn masked_snapshot(
        bytes: Vec<u8>,
        doc_count: u64,
        mask: Option<Vec<bool>>,
        metadata_cap: u64,
    ) -> ReaderSnapshot {
        ReaderSnapshot::for_test_with_masks(
            vec![segment_snapshot(bytes, doc_count, "c-live")],
            vec![mask.map(Arc::new)],
            SegmentLimits::default(),
            1 << 22,
            metadata_cap,
        )
        .expect("masked snapshot")
    }

    /// PERF-07-C RED bridge. `RED_C` uses the legacy effective accessor; after
    /// implementation this single helper switches to the prepared accessor. The
    /// marked R01 body is never edited.
    fn perf07c_probe(snapshot: &ReaderSnapshot, index: usize) -> Vec<bool> {
        let guard = snapshot.open_segment_reader(index).expect("probe guard");
        let view = snapshot
            .prepared_effective_live_docs(index, &guard)
            .expect("prepared live");
        view.as_slice().to_vec()
    }

    /// One prepared-view observation for the structural matrix rows.
    struct ViewProbe {
        flags: Vec<bool>,
        ptr: usize,
        count: u64,
        slots: usize,
        all_live: bool,
        work: LiveWorkCounts,
    }

    fn probe_view(snapshot: &ReaderSnapshot, index: usize, force: bool) -> ViewProbe {
        let guard = snapshot.open_segment_reader(index).expect("probe guard");
        let view = {
            let _forced = force.then(ForceCLocal::install);
            snapshot
                .prepared_effective_live_docs(index, &guard)
                .expect("prepared live")
        };
        let probe = ViewProbe {
            flags: view.as_slice().to_vec(),
            ptr: view.as_slice().as_ptr() as usize,
            count: view.live_count(),
            slots: view.slot_count(),
            all_live: view.all_live(),
            work: capture_work_counts(),
        };
        drop(view);
        probe
    }

    fn assert_work(counts: LiveWorkCounts, expected: (u64, u64, u64), label: &str) {
        assert_eq!(
            (
                counts.decode_flags,
                counts.intersection_flags,
                counts.summary_scan_flags
            ),
            expected,
            "{label}: observed slot work"
        );
    }

    // PERF07C_RED_WITNESS_BEGIN
    #[test]
    fn perf07c_r01_warm_effective_preparation_elides_slot_work() {
        let (bytes, doc_count) = live_segment(&P);
        let snapshot = masked_snapshot(bytes, doc_count, Some(M1.to_vec()), 1 << 22);

        reset_work_counts();
        let first = perf07c_probe(&snapshot, 0);
        let first_work = capture_work_counts();
        assert_eq!(first, P_M1.to_vec());
        assert_work(first_work, (9, 9, 0), "first");

        reset_work_counts();
        let repeat = perf07c_probe(&snapshot, 0);
        let repeat_work = capture_work_counts();
        assert_eq!(repeat, P_M1.to_vec());
        assert_work(repeat_work, (0, 0, 0), "warm repeat");
    }
    // PERF07C_RED_WITNESS_END

    type R02Row = (&'static [bool], Option<&'static [bool]>, &'static [bool]);

    // R02 — literal membership/count/all-live matrix and pointer reuse.
    #[test]
    fn perf07c_r02_literal_membership_and_summary_matrix() {
        let rows: [R02Row; 10] = [
            (&[], None, &[]),
            (&[true], None, &[true]),
            (&[false], None, &[false]),
            (&EIGHT_TRUE, None, &EIGHT_TRUE),
            (&NINE_TRUE, None, &NINE_TRUE),
            (&P, None, &P),
            (&P, Some(&M1), &P_M1),
            (&P, Some(&M2), &P_M2),
            (&P, Some(&NINE_FALSE), &NINE_FALSE),
            (&NINE_TRUE, Some(&NINE_TRUE), &NINE_TRUE),
        ];
        let mut decode_total = 0u64;
        let mut intersection_total = 0u64;
        for (row_index, (physical, mask, expected)) in rows.iter().enumerate() {
            let slots = physical.len();
            let count = expected.iter().filter(|flag| **flag).count() as u64;
            let all_live = count == slots as u64;
            let (bytes, doc_count) = live_segment(physical);
            let snapshot = masked_snapshot(bytes, doc_count, mask.map(|m| m.to_vec()), 1 << 22);
            let masked = mask.is_some();
            let expected_first = (slots as u64, if masked { slots as u64 } else { 0 }, 0u64);

            reset_work_counts();
            let first = probe_view(&snapshot, 0, false);
            assert_eq!(first.flags, *expected, "row {row_index}: first flags");
            assert_eq!(first.slots, slots, "row {row_index}: slots");
            assert_eq!(first.count, count, "row {row_index}: count");
            assert_eq!(first.all_live, all_live, "row {row_index}: all live");
            assert_work(
                first.work,
                expected_first,
                &format!("row {row_index} first"),
            );
            decode_total += first.work.decode_flags;
            intersection_total += first.work.intersection_flags;
            let charge_after_first = snapshot.metadata_used();
            let state = snapshot.effective_live_cache_for_test(0).state_for_test();
            assert_eq!(
                state,
                if masked {
                    LiveDocsCacheState::Ready
                } else {
                    LiveDocsCacheState::Empty
                },
                "row {row_index}: effective cache state"
            );

            reset_work_counts();
            let repeat = probe_view(&snapshot, 0, false);
            assert_eq!(repeat.flags, *expected, "row {row_index}: repeat flags");
            assert_eq!(repeat.count, count, "row {row_index}: repeat count");
            assert_eq!(repeat.slots, slots, "row {row_index}: repeat slots");
            assert_eq!(
                repeat.all_live, all_live,
                "row {row_index}: repeat all live"
            );
            assert_work(repeat.work, (0, 0, 0), &format!("row {row_index} repeat"));
            assert_eq!(
                snapshot.metadata_used(),
                charge_after_first,
                "row {row_index}: warm reuse adds no charge"
            );
            if masked && slots > 0 {
                assert_eq!(
                    repeat.ptr, first.ptr,
                    "row {row_index}: retained pointer reuse"
                );
            }

            reset_work_counts();
            let forced = probe_view(&snapshot, 0, true);
            assert_eq!(forced.flags, *expected, "row {row_index}: forced flags");
            assert_eq!(forced.count, count, "row {row_index}: forced count");
            assert_eq!(
                forced.all_live, all_live,
                "row {row_index}: forced all live"
            );
            assert_work(
                forced.work,
                expected_first,
                &format!("row {row_index} forced"),
            );
            decode_total += forced.work.decode_flags;
            intersection_total += forced.work.intersection_flags;
            assert_eq!(
                snapshot.metadata_used(),
                charge_after_first,
                "row {row_index}: forced control leaves charge unchanged"
            );
            assert_eq!(
                snapshot.effective_live_cache_for_test(0).state_for_test(),
                if masked {
                    LiveDocsCacheState::Ready
                } else {
                    LiveDocsCacheState::Empty
                },
                "row {row_index}: forced control leaves state unchanged"
            );
            if masked && slots > 0 {
                assert_ne!(
                    forced.ptr, first.ptr,
                    "row {row_index}: forced result is local"
                );
            }
        }
        assert_eq!((decode_total, intersection_total, 0u64), (128, 72, 0));

        // Separately counted legacy-reference comparison (not part of the 30 calls).
        let (bytes, doc_count) = live_segment(&P);
        let snapshot = masked_snapshot(bytes, doc_count, Some(M1.to_vec()), 1 << 22);
        reset_work_counts();
        let guard = snapshot.open_segment_reader(0).expect("legacy guard");
        let legacy = snapshot
            .effective_live_docs(0, guard.reader())
            .expect("legacy flags");
        let legacy_view = live_docs::LiveDocsView::from_test_flags(legacy);
        let legacy_work = capture_work_counts();
        assert_eq!(legacy_view.as_slice(), &P_M1);
        assert_eq!(legacy_view.live_count(), 3);
        assert_work(legacy_work, (9, 9, 9), "legacy reference");
    }

    fn snapshot_with_identity(
        bytes: Vec<u8>,
        doc_count: u64,
        segment_id: &str,
        generation: u64,
        view: u64,
        mask: Option<Vec<bool>>,
    ) -> ReaderSnapshot {
        ReaderSnapshot::new_with_masks(
            Some(generation),
            view,
            vec![segment_snapshot(bytes, doc_count, segment_id)],
            vec![mask.map(Arc::new)],
            SegmentLimits::default(),
            PinCounter::new(1).expect("pins"),
            1 << 22,
        )
        .expect("snapshot")
    }

    fn cold_prepare(snapshot: &ReaderSnapshot, index: usize) -> ViewProbe {
        reset_work_counts();
        probe_view(snapshot, index, false)
    }

    fn physical_state(snapshot: &ReaderSnapshot) -> LiveDocsCacheState {
        let guard = snapshot.open_segment_reader(0).expect("state guard");
        guard
            .reader()
            .prepared_live_cache_for_test()
            .state_for_test()
    }

    // R03 — identities, masks, owners and binding validation.
    #[test]
    fn perf07c_r03_owner_binding_and_mask_validation() {
        let (p_bytes, p_docs) = live_segment(&P);
        let (d_bytes, d_docs) = live_segment(&NINE_TRUE);
        let a = Arc::new(snapshot_with_identity(
            p_bytes.clone(),
            p_docs,
            "c-shared",
            1,
            1,
            Some(M1.to_vec()),
        ));
        let b = Arc::new(snapshot_with_identity(
            p_bytes.clone(),
            p_docs,
            "c-shared",
            2,
            2,
            Some(M2.to_vec()),
        ));
        let c = Arc::new(snapshot_with_identity(
            p_bytes.clone(),
            p_docs,
            "c-shared",
            1,
            1,
            Some(M2.to_vec()),
        ));
        let d = Arc::new(snapshot_with_identity(
            d_bytes,
            d_docs,
            "c-shared",
            1,
            1,
            Some(M1.to_vec()),
        ));

        let mut cold = (0u64, 0u64, 0u64);
        let mut repeat_total = (0u64, 0u64, 0u64);
        let mut ptrs = Vec::new();
        for (label, snapshot, expected) in [
            ("A", &a, &P_M1),
            ("B", &b, &P_M2),
            ("C", &c, &P_M2),
            (
                "D",
                &d,
                &[true, true, false, true, true, false, true, false, true],
            ),
        ] {
            let first = cold_prepare(snapshot, 0);
            assert_eq!(&first.flags, expected, "{label}: first flags");
            assert_work(first.work, (9, 9, 0), &format!("{label}: cold preparation"));
            cold.0 += first.work.decode_flags;
            cold.1 += first.work.intersection_flags;
            cold.2 += first.work.summary_scan_flags;
            let second = cold_prepare(snapshot, 0);
            assert_eq!(&second.flags, expected, "{label}: repeat flags");
            assert_work(second.work, (0, 0, 0), &format!("{label}: repeat"));
            assert_eq!(second.ptr, first.ptr, "{label}: same-owner pointer reuse");
            repeat_total.0 += second.work.decode_flags;
            repeat_total.1 += second.work.intersection_flags;
            repeat_total.2 += second.work.summary_scan_flags;
            ptrs.push(first.ptr);
        }
        // A prepared once more through an Arc clone (the fifth repeat).
        let a_clone = Arc::clone(&a);
        let again = cold_prepare(&a_clone, 0);
        assert_eq!(&again.flags, &P_M1, "A clone: flags");
        assert_work(again.work, (0, 0, 0), "A clone: repeat");
        repeat_total.0 += again.work.decode_flags;
        repeat_total.1 += again.work.intersection_flags;
        repeat_total.2 += again.work.summary_scan_flags;
        assert_eq!(cold, (36, 36, 0), "four cold preparations: D/I/S");
        assert_eq!(repeat_total, (0, 0, 0), "five repeats: no slot work");
        ptrs.sort_unstable();
        ptrs.dedup();
        assert_eq!(ptrs.len(), 4, "distinct owners retain distinct payloads");

        // Constructor validation.
        let seg = segment_snapshot(p_bytes.clone(), p_docs, "c-err");
        let limits = SegmentLimits::default();
        let make = |masks: Vec<Option<Arc<Vec<bool>>>>| {
            ReaderSnapshot::new_with_masks(
                None,
                0,
                vec![seg.clone()],
                masks,
                limits,
                PinCounter::new(1).expect("pins"),
                1 << 22,
            )
        };
        for masks in [vec![], vec![None, None]] {
            match make(masks) {
                Err(IndexError::CorruptCommittedState { detail }) => {
                    assert_eq!(detail, "snapshot mask count does not match segment count")
                }
                other => panic!("expected mask-count rejection, got {other:?}"),
            }
        }
        for length in [8usize, 10usize] {
            match make(vec![Some(Arc::new(vec![true; length]))]) {
                Err(IndexError::CorruptCommittedState { detail }) => assert_eq!(
                    detail,
                    "snapshot mask length does not match segment doc count"
                ),
                other => panic!("expected mask-length rejection, got {other:?}"),
            }
        }

        // Foreign guard, wrong slot, and out-of-range precedence.
        let two = ReaderSnapshot::new_with_masks(
            None,
            0,
            vec![
                segment_snapshot(p_bytes.clone(), p_docs, "c-two-a"),
                segment_snapshot(p_bytes.clone(), p_docs, "c-two-b"),
            ],
            vec![Some(Arc::new(M1.to_vec())), Some(Arc::new(M1.to_vec()))],
            SegmentLimits::default(),
            PinCounter::new(1).expect("pins"),
            1 << 22,
        )
        .expect("two-segment snapshot");
        let a_guard = a.open_segment_reader(0).expect("A guard");
        let two_guard = two.open_segment_reader(0).expect("two-slot guard");
        let single_guard = c.open_segment_reader(0).expect("single guard");
        // Warm the target cells so a lookup-before-binding bug would hit Ready.
        let _ = cold_prepare(&b, 0);
        let _ = cold_prepare(&two, 1);
        let _ = cold_prepare(&c, 0);

        for force in [false, true] {
            // 1. Guard admitted by A passed to B/index0.
            reset_work_counts();
            let foreign_metadata_before = b.metadata_used();
            let error = {
                let _forced = force.then(ForceCLocal::install);
                match b.prepared_effective_live_docs(0, &a_guard) {
                    Ok(_) => panic!("foreign guard unexpectedly accepted"),
                    Err(error) => error,
                }
            };
            assert_mismatch(&error);
            assert_work(capture_work_counts(), (0, 0, 0), "foreign guard");
            assert_eq!(
                b.metadata_used(),
                foreign_metadata_before,
                "foreign guard force={force}: metadata usage changed"
            );

            // 2. Guard for slot0 passed to index1 in one two-segment snapshot.
            reset_work_counts();
            let wrong_slot_metadata_before = two.metadata_used();
            let error = {
                let _forced = force.then(ForceCLocal::install);
                match two.prepared_effective_live_docs(1, &two_guard) {
                    Ok(_) => panic!("wrong slot unexpectedly accepted"),
                    Err(error) => error,
                }
            };
            assert_mismatch(&error);
            assert_work(capture_work_counts(), (0, 0, 0), "wrong slot");
            assert_eq!(
                two.metadata_used(),
                wrong_slot_metadata_before,
                "wrong slot force={force}: metadata usage changed"
            );

            // 3. Out-of-range index precedes binding rejection.
            reset_work_counts();
            let out_of_range_metadata_before = c.metadata_used();
            let error = {
                let _forced = force.then(ForceCLocal::install);
                match c.prepared_effective_live_docs(1, &single_guard) {
                    Ok(_) => panic!("out-of-range index unexpectedly accepted"),
                    Err(error) => error,
                }
            };
            assert!(matches!(
                error,
                IndexError::SegmentOutOfRange { index: 1, count: 1 }
            ));
            assert_work(capture_work_counts(), (0, 0, 0), "out of range");
            assert_eq!(
                c.metadata_used(),
                out_of_range_metadata_before,
                "out of range force={force}: metadata usage changed"
            );
        }

        // Resealed replacement bytes under A's identifiers never inherit state.
        let mut corrupt = p_bytes.clone();
        retamper(&mut corrupt, SectionKind::LiveDocs, |body| {
            body[0..2].copy_from_slice(&2u16.to_le_bytes());
        });
        let replacement = snapshot_with_identity(corrupt, p_docs, "c-shared", 1, 1, None);
        reset_work_counts();
        let guard = replacement
            .open_segment_reader(0)
            .expect("replacement guard should open lazily");
        match replacement.prepared_effective_live_docs(0, &guard) {
            Ok(_) => panic!("expected live-version corruption"),
            Err(IndexError::Segment(SegmentError::Corrupt { context, detail })) => {
                assert_eq!(context, "live docs version");
                assert_eq!(detail, "unsupported 2");
            }
            Err(other) => panic!("expected live-version corruption, got {other:?}"),
        }
        assert_work(capture_work_counts(), (0, 0, 0), "corrupt replacement");
        assert_eq!(physical_state(&replacement), LiveDocsCacheState::Empty);
        assert_eq!(
            replacement
                .effective_live_cache_for_test(0)
                .state_for_test(),
            LiveDocsCacheState::Empty
        );

        // A's warm snapshot still serves its own validated flags.
        let warm = cold_prepare(&a, 0);
        assert_eq!(&warm.flags, &P_M1, "A remains correct");
        assert_work(warm.work, (0, 0, 0), "A remains warm");
    }

    fn assert_mismatch(error: &IndexError) {
        match error {
            IndexError::CorruptCommittedState { detail } => {
                assert_eq!(detail, "effective live reader does not match snapshot")
            }
            other => panic!("expected binding mismatch, got {other:?}"),
        }
    }

    // R04 — real retained-metadata pressure and sticky refusal.
    #[test]
    fn perf07c_r04_metadata_admission_and_sticky_refusal() {
        use crate::segment::metadata::{MetadataMeter, capacity_bytes};

        const ROOMY: u64 = 1 << 22;

        // One roomy setup probe measures the physical/effective payload charges.
        let (bytes, doc_count) = live_segment(&P);
        let setup = masked_snapshot(bytes, doc_count, Some(M1.to_vec()), ROOMY);
        let capacity = {
            let guard = setup.open_segment_reader(0).expect("setup guard");
            let owner_bytes = setup.metadata_used();
            let view = setup
                .prepared_effective_live_docs(0, &guard)
                .expect("setup view");
            let physical = guard
                .reader()
                .prepared_live_cache_for_test()
                .retained_capacity_for_test()
                .expect("physical capacity");
            let effective = setup
                .effective_live_cache_for_test(0)
                .retained_capacity_for_test()
                .expect("effective capacity");
            drop(view);
            assert_eq!(physical, effective, "equal physical/effective capacities");
            let charge = capacity_bytes::<bool>(physical).expect("charge");
            assert!(charge >= 9, "payload charge {charge} must be at least nine");
            let effective_payload_bytes =
                capacity_bytes::<bool>(effective).expect("effective charge");
            let used_after_prepare_bytes = setup.metadata_used();
            assert_eq!(
                used_after_prepare_bytes,
                owner_bytes + charge + effective_payload_bytes,
                "R04 setup: measured owner and payload charges"
            );
            eprintln!(
                "PERF07C_F1_R04_SETUP owner_bytes={owner_bytes} physical_capacity_slots={physical} effective_capacity_slots={effective} physical_payload_bytes={charge} effective_payload_bytes={effective_payload_bytes} used_after_prepare_bytes={used_after_prepare_bytes}"
            );
            charge
        };
        drop(setup);
        let c = capacity;

        let mut decode = 0u64;
        let mut intersection = 0u64;

        // B0 — whole metadata cap zero: no owner admission, no pressure, no cells.
        {
            let (bytes, doc_count) = live_segment(&P);
            let snapshot = masked_snapshot(bytes, doc_count, Some(M1.to_vec()), 0);
            let budget = snapshot.metadata_budget_handle();
            for call in 0..3 {
                let probe = cold_prepare(&snapshot, 0);
                assert_eq!(&probe.flags, &P_M1, "B0 call {call}");
                assert_eq!(probe.count, 3);
                assert_eq!(probe.slots, 9);
                assert!(!probe.all_live);
                assert_work(probe.work, (9, 9, 0), &format!("B0 call {call}"));
                decode += probe.work.decode_flags;
                intersection += probe.work.intersection_flags;
                assert_eq!(
                    physical_state(&snapshot),
                    LiveDocsCacheState::Empty,
                    "B0 physical cell must stay empty"
                );
                assert_eq!(
                    snapshot.effective_live_cache_for_test(0).state_for_test(),
                    LiveDocsCacheState::Empty,
                    "B0 effective cell must stay empty"
                );
                assert_eq!(snapshot.metadata_used(), 0, "B0 ineligible owner");
            }
            let used_before_drop_bytes = snapshot.metadata_used();
            drop(snapshot);
            let used_after_drop_bytes = budget.used();
            assert_eq!(
                used_after_drop_bytes, 0,
                "B0: metadata released after snapshot drop"
            );
            eprintln!(
                "PERF07C_F1_R04_ROW row=B0 preparations=3 metadata_limit_bytes=0 used_before_drop_bytes={used_before_drop_bytes} used_after_drop_bytes={used_after_drop_bytes}"
            );
        }

        struct PressureRow {
            label: &'static str,
            residual: u64,
            first: (LiveDocsCacheState, LiveDocsCacheState),
            repeat: (u64, u64, u64),
            third: (u64, u64, u64),
            retained: u64,
        }
        let rows = [
            PressureRow {
                label: "B1",
                residual: c - 1,
                first: (LiveDocsCacheState::Declined, LiveDocsCacheState::Declined),
                repeat: (9, 9, 0),
                third: (9, 9, 0),
                retained: 0,
            },
            PressureRow {
                label: "B2",
                residual: c,
                first: (LiveDocsCacheState::Ready, LiveDocsCacheState::Declined),
                repeat: (0, 9, 0),
                third: (0, 9, 0),
                retained: c,
            },
            PressureRow {
                label: "B3",
                residual: 2 * c - 1,
                first: (LiveDocsCacheState::Ready, LiveDocsCacheState::Declined),
                repeat: (0, 9, 0),
                third: (0, 9, 0),
                retained: c,
            },
            PressureRow {
                label: "B4",
                residual: 2 * c,
                first: (LiveDocsCacheState::Ready, LiveDocsCacheState::Ready),
                repeat: (0, 0, 0),
                third: (0, 0, 0),
                retained: 2 * c,
            },
        ];
        for row in rows {
            let (bytes, doc_count) = live_segment(&P);
            let snapshot = masked_snapshot(bytes, doc_count, Some(M1.to_vec()), ROOMY);
            // Admit the verified owner with roomy capacity and record its charge.
            let owner = snapshot.open_segment_reader(0).expect("owner guard");
            let owner_charge = snapshot.metadata_used();
            drop(owner);
            assert!(owner_charge > 0, "{}: admitted owner charge", row.label);
            assert_eq!(
                physical_state(&snapshot),
                LiveDocsCacheState::Empty,
                "{}: physical cell starts empty",
                row.label
            );
            let budget = snapshot.metadata_budget_handle();
            let pressure = ROOMY - owner_charge - row.residual;
            let hold = MetadataMeter::reserve(&budget, pressure).expect("pressure reserve");

            let first = cold_prepare(&snapshot, 0);
            assert_eq!(&first.flags, &P_M1, "{}: first flags", row.label);
            assert_eq!((first.count, first.slots, first.all_live), (3, 9, false));
            assert_work(first.work, (9, 9, 0), &format!("{}: first", row.label));
            decode += first.work.decode_flags;
            intersection += first.work.intersection_flags;
            assert_eq!(
                physical_state(&snapshot),
                row.first.0,
                "{}: physical cell after first",
                row.label
            );
            assert_eq!(
                snapshot.effective_live_cache_for_test(0).state_for_test(),
                row.first.1,
                "{}: effective cell after first",
                row.label
            );
            let used_after_first_bytes = snapshot.metadata_used();

            let repeat = cold_prepare(&snapshot, 0);
            assert_eq!(&repeat.flags, &P_M1, "{}: repeat flags", row.label);
            assert_work(repeat.work, row.repeat, &format!("{}: repeat", row.label));
            decode += repeat.work.decode_flags;
            intersection += repeat.work.intersection_flags;
            assert_eq!(
                snapshot.effective_live_cache_for_test(0).state_for_test(),
                row.first.1,
                "{}: effective cell remains sticky",
                row.label
            );
            let used_after_repeat_bytes = snapshot.metadata_used();

            // Release the pressure only at the third call.
            drop(hold);
            let third = cold_prepare(&snapshot, 0);
            assert_eq!(&third.flags, &P_M1, "{}: third flags", row.label);
            assert_work(third.work, row.third, &format!("{}: third", row.label));
            decode += third.work.decode_flags;
            intersection += third.work.intersection_flags;
            let used_after_pressure_release_bytes = snapshot.metadata_used();
            assert_eq!(
                used_after_pressure_release_bytes,
                owner_charge + row.retained,
                "{}: retained charge",
                row.label
            );
            drop(snapshot);
            let used_after_drop_bytes = budget.used();
            assert_eq!(
                used_after_drop_bytes, 0,
                "{}: metadata released after snapshot drop",
                row.label
            );
            eprintln!(
                "PERF07C_F1_R04_ROW row={} preparations=3 metadata_limit_bytes={ROOMY} owner_bytes={owner_charge} residual_bytes={} pressure_bytes={pressure} used_after_first_bytes={used_after_first_bytes} used_after_repeat_bytes={used_after_repeat_bytes} used_after_pressure_release_bytes={used_after_pressure_release_bytes} expected_retained_payload_bytes={} used_after_drop_bytes={used_after_drop_bytes}",
                row.label, row.residual, row.retained
            );
        }
        assert_eq!((decode, intersection), (81, 117), "R04 measured totals");
    }

    // R05 — physical/effective lifetimes and unchanged reader admission.
    #[test]
    fn perf07c_r05_lifetime_and_reader_admission() {
        use crate::segment::live_docs::{LiveDocsCache, PreparedLiveDocs};
        use crate::segment::metadata::capacity_bytes;

        assert_send_sync::<PreparedLiveDocs>();
        assert_send_sync::<LiveDocsCache>();
        assert_send_sync::<VerifiedSegmentState>();
        assert_send_sync::<ReaderSnapshot>();

        // 1. Physical prepared data survives snapshot drop through the guard.
        {
            let (bytes, doc_count) = live_segment(&P);
            let snapshot = Arc::new(masked_snapshot(bytes, doc_count, None, 1 << 22));
            let guard = snapshot.open_segment_reader(0).expect("physical guard");
            let owner_charge = snapshot.metadata_used();
            let view = snapshot
                .prepared_effective_live_docs(0, &guard)
                .expect("physical view");
            let capacity = guard
                .reader()
                .prepared_live_cache_for_test()
                .retained_capacity_for_test()
                .expect("physical capacity");
            let payload = capacity_bytes::<bool>(capacity).expect("physical charge");
            drop(view);
            assert_eq!(snapshot.metadata_used(), owner_charge + payload);
            let budget = snapshot.metadata_budget_handle();
            drop(snapshot);
            assert_eq!(budget.used(), owner_charge + payload);
            reset_work_counts();
            let retained = guard
                .reader()
                .prepared_live_docs()
                .expect("retained physical view");
            assert_eq!(retained.as_slice(), &P);
            drop(retained);
            assert_work(
                capture_work_counts(),
                (0, 0, 0),
                "physical after snapshot drop",
            );
            drop(guard);
            assert_eq!(budget.used(), 0);
        }

        // 2. Effective prepared data is tied to the snapshot lifetime.
        {
            let (bytes, doc_count) = live_segment(&P);
            let snapshot = Arc::new(masked_snapshot(
                bytes,
                doc_count,
                Some(M1.to_vec()),
                1 << 22,
            ));
            let budget = snapshot.metadata_budget_handle();
            let guard = snapshot.open_segment_reader(0).expect("effective guard");
            let owner_charge = snapshot.metadata_used();
            let view = snapshot
                .prepared_effective_live_docs(0, &guard)
                .expect("effective view");
            let effective = snapshot
                .effective_live_cache_for_test(0)
                .retained_capacity_for_test()
                .expect("effective capacity");
            let payload = capacity_bytes::<bool>(effective).expect("effective charge");
            drop(view);
            drop(guard);
            let expected = owner_charge + 2 * payload;
            assert_eq!(snapshot.metadata_used(), expected);
            let second = Arc::clone(&snapshot);
            drop(snapshot);
            assert_eq!(
                budget.used(),
                expected,
                "one snapshot owner drop keeps charge"
            );
            let fresh = second.open_segment_reader(0).expect("fresh guard");
            reset_work_counts();
            let warm = second
                .prepared_effective_live_docs(0, &fresh)
                .expect("warm effective view");
            assert_eq!(warm.as_slice(), &P_M1);
            assert_eq!(warm.live_count(), 3);
            drop(warm);
            assert_work(
                capture_work_counts(),
                (0, 0, 0),
                "effective warm across Arc",
            );
            drop(fresh);
            drop(second);
            assert_eq!(budget.used(), 0);
        }

        // 3. Reader admission is unchanged even with a ready payload.
        {
            let (bytes, doc_count) = live_segment(&P);
            let encoded = bytes.len() as u64;
            let reader_limit = encoded
                .checked_mul(2)
                .and_then(|v| v.checked_sub(1))
                .expect("reader limit");
            let segments = vec![segment_snapshot(bytes, doc_count, "c-adm")];
            let snapshot = ReaderSnapshot::for_test_with_masks(
                segments,
                vec![None],
                SegmentLimits::default(),
                reader_limit,
                1 << 22,
            )
            .expect("admission snapshot");
            let guard = snapshot.open_segment_reader(0).expect("first admission");
            let _warm = snapshot
                .prepared_effective_live_docs(0, &guard)
                .expect("warm physical");
            assert_eq!(snapshot.reader_copy_used(), encoded);
            match snapshot.open_segment_reader(0) {
                Err(IndexError::ResourceLimit { limit, requested }) => {
                    assert_eq!(limit, reader_limit);
                    assert_eq!(requested, 2 * encoded);
                    eprintln!(
                        "PERF07C_F1_R05_ADMISSION encoded_reader_bytes={encoded} reader_limit_bytes={limit} refused_requested_reader_bytes={requested} reader_used_with_first_guard_bytes={}",
                        snapshot.reader_copy_used()
                    );
                }
                other => panic!("expected admission refusal, got {other:?}"),
            }
            drop(guard);
            assert_eq!(snapshot.reader_copy_used(), 0);
            let guard = snapshot.open_segment_reader(0).expect("second admission");
            reset_work_counts();
            let warm = snapshot
                .prepared_effective_live_docs(0, &guard)
                .expect("warm after admission");
            assert_eq!(warm.as_slice(), &P);
            drop(warm);
            assert_work(capture_work_counts(), (0, 0, 0), "warm after admission");
        }
    }

    /// A rebuildable, checksum-valid copy of one segment container.
    struct RawContainer {
        doc_count: u64,
        required: Vec<(u16, u16)>,
        optional: Vec<(u16, u16)>,
        sections: Vec<(SectionKind, u16, u64, Option<Vec<u8>>)>,
    }

    impl RawContainer {
        fn parse(bytes: &[u8]) -> Self {
            let view = parse_container(bytes, &SegmentLimits::default()).expect("container");
            Self {
                doc_count: view.doc_count(),
                required: view.required_features().to_vec(),
                optional: view.optional_features().to_vec(),
                sections: view
                    .sections()
                    .iter()
                    .map(|entry| {
                        (
                            entry.kind,
                            entry.flags,
                            entry.aux,
                            view.body(entry.kind).map(|body| body.to_vec()),
                        )
                    })
                    .collect(),
            }
        }

        fn set_body(&mut self, kind: SectionKind, body: Option<Vec<u8>>) {
            let slot = self
                .sections
                .iter_mut()
                .find(|(section, _, _, _)| *section == kind)
                .expect("section present");
            slot.3 = body;
        }

        fn body(&self, kind: SectionKind) -> Vec<u8> {
            self.sections
                .iter()
                .find(|(section, _, _, _)| *section == kind)
                .and_then(|(_, _, _, body)| body.clone())
                .expect("section body")
        }

        fn rebuild(&self) -> Vec<u8> {
            let mut builder = ContainerBuilder::new(ContainerKind::Segment, self.doc_count);
            for (id, version) in &self.required {
                builder.require_feature(*id, *version);
            }
            for (id, version) in &self.optional {
                builder.optional_feature(*id, *version);
            }
            for (kind, flags, aux, body) in &self.sections {
                if let Some(body) = body {
                    builder.section(*kind, *flags, *aux, body.clone());
                }
            }
            builder.build().expect("checksum-valid rebuild")
        }
    }

    fn r06_access(snapshot: &ReaderSnapshot, force: bool) -> Result<Vec<bool>, IndexError> {
        let guard = snapshot
            .open_segment_reader(0)
            .expect("semantic rows must open lazily");
        let result = {
            let _forced = force.then(ForceCLocal::install);
            snapshot.prepared_effective_live_docs(0, &guard)
        };
        result.map(|view| view.as_slice().to_vec())
    }

    // R06 — exact semantic codec error parity and padding compatibility.
    #[test]
    fn perf07c_r06_live_codec_error_parity() {
        let (bytes, doc_count) = live_segment(&P);
        assert_eq!(doc_count, 9);
        let raw = RawContainer::parse(&bytes);
        let valid = raw.body(SectionKind::LiveDocs);
        assert_eq!(valid.len(), 13, "version+present+count+two bitmap bytes");

        #[derive(Clone, Copy)]
        enum Expected {
            Missing,
            Truncated(&'static str, u64, u64),
            Corrupt(&'static str, &'static str),
            Success,
        }

        let rows: Vec<(&str, Vec<u8>, Expected)> = {
            let mut rows = Vec::new();
            {
                let mut with_body =
                    |label: &'static str, body: Option<Vec<u8>>, expected: Expected| {
                        let mut copy = RawContainer::parse(&bytes);
                        copy.set_body(SectionKind::LiveDocs, body);
                        rows.push((label, copy.rebuild(), expected));
                    };

                with_body("C1", None, Expected::Missing);
                with_body(
                    "C2",
                    Some(Vec::new()),
                    Expected::Truncated("live docs version", 2, 0),
                );
                let mut version2 = valid.clone();
                version2[0..2].copy_from_slice(&2u16.to_le_bytes());
                with_body(
                    "C3",
                    Some(version2),
                    Expected::Corrupt("live docs version", "unsupported 2"),
                );
                with_body(
                    "C4",
                    Some(vec![1, 0]),
                    Expected::Truncated("live docs present", 1, 0),
                );
                let mut presence0 = valid.clone();
                presence0[2] = 0;
                with_body(
                    "C5",
                    Some(presence0),
                    Expected::Corrupt("live docs", "unexpected presence tag"),
                );
                with_body(
                    "C6",
                    Some(vec![1, 0, 1]),
                    Expected::Truncated("live docs count", 8, 0),
                );
                let mut count8 = valid.clone();
                count8[3..11].copy_from_slice(&8u64.to_le_bytes());
                with_body(
                    "C7",
                    Some(count8),
                    Expected::Corrupt(
                        "live docs",
                        "live-doc count does not match segment doc_count",
                    ),
                );
                with_body(
                    "C8",
                    Some(valid[..12].to_vec()),
                    Expected::Truncated("live docs bitmap", 2, 1),
                );
                let mut trailing = valid.clone();
                trailing.push(0);
                with_body(
                    "C9",
                    Some(trailing),
                    Expected::Corrupt("live docs", "1 trailing bytes"),
                );
                let mut padded = valid.clone();
                padded[11] = 0xFF;
                padded[12] = 0xFF;
                with_body("C10", Some(padded), Expected::Success);
            }
            rows
        };

        let mut errors = 0usize;
        let mut successes = 0usize;
        let mut decode = 0u64;
        let mut intersection = 0u64;
        for (label, bytes, expected) in rows {
            let normal = Arc::new(masked_snapshot(bytes.clone(), doc_count, None, 1 << 22));
            let forced = Arc::new(masked_snapshot(bytes, doc_count, None, 1 << 22));
            for (regime, snapshot, force) in [("normal", &normal, false), ("forced", &forced, true)]
            {
                for pass in 0..2 {
                    reset_work_counts();
                    let result = r06_access(snapshot, force);
                    let work = capture_work_counts();
                    match expected {
                        Expected::Success => {
                            let flags = result.expect("padding-compatible success");
                            assert_eq!(flags, NINE_TRUE.to_vec(), "{label} {regime} {pass}");
                            successes += 1;
                            decode += work.decode_flags;
                            intersection += work.intersection_flags;
                        }
                        Expected::Missing => {
                            assert!(
                                matches!(
                                    result,
                                    Err(IndexError::Segment(SegmentError::MissingSection {
                                        kind: 6
                                    }))
                                ),
                                "{label} {regime} {pass}"
                            );
                            assert_work(work, (0, 0, 0), &format!("{label} {regime} {pass}"));
                            errors += 1;
                        }
                        Expected::Truncated(context, needed, available) => {
                            match result {
                                Err(IndexError::Segment(SegmentError::Truncated {
                                    context: actual_context,
                                    needed: actual_needed,
                                    available: actual_available,
                                })) => {
                                    assert_eq!(actual_context, context, "{label} {regime} {pass}");
                                    assert_eq!(actual_needed, needed, "{label} {regime} {pass}");
                                    assert_eq!(
                                        actual_available, available,
                                        "{label} {regime} {pass}"
                                    );
                                }
                                other => panic!("{label} {regime} {pass}: got {other:?}"),
                            }
                            assert_work(work, (0, 0, 0), &format!("{label} {regime} {pass}"));
                            errors += 1;
                        }
                        Expected::Corrupt(context, detail) => match result {
                            Err(IndexError::Segment(SegmentError::Corrupt {
                                context: actual_context,
                                detail: actual_detail,
                            })) => {
                                assert_eq!(actual_context, context, "{label} {regime} {pass}");
                                assert_eq!(actual_detail, detail, "{label} {regime} {pass}");
                            }
                            other => panic!("{label} {regime} {pass}: got {other:?}"),
                        },
                    }
                    if matches!(expected, Expected::Corrupt(_, _)) {
                        assert_work(work, (0, 0, 0), &format!("{label} {regime} {pass}"));
                        errors += 1;
                    }
                }
            }
        }
        assert_eq!(errors, 36, "R06 semantic errors");
        assert_eq!(successes, 4, "R06 padding-compatible successes");
        assert_eq!((decode, intersection), (27, 0), "R06 aggregate work");
    }

    // R07 — concurrent first preparation publishes at most one retained value.
    #[test]
    fn perf07c_r07_concurrent_first_preparation() {
        use crate::segment::metadata::capacity_bytes;
        use std::sync::mpsc;

        let (bytes, doc_count) = live_segment(&P);
        let snapshot = Arc::new(masked_snapshot(
            bytes,
            doc_count,
            Some(M1.to_vec()),
            1 << 22,
        ));
        let owner_charge = {
            let guard = snapshot.open_segment_reader(0).expect("admit owner");
            drop(guard);
            snapshot.metadata_used()
        };
        {
            let guard = snapshot.open_segment_reader(0).expect("state guard");
            assert_eq!(
                guard
                    .reader()
                    .prepared_live_cache_for_test()
                    .state_for_test(),
                LiveDocsCacheState::Empty
            );
        }
        assert_eq!(
            snapshot.effective_live_cache_for_test(0).state_for_test(),
            LiveDocsCacheState::Empty
        );

        let barrier = Arc::new(Barrier::new(2));
        let (tx, rx) = mpsc::channel();
        let mut handles = Vec::new();
        for _ in 0..2 {
            let snapshot = Arc::clone(&snapshot);
            let barrier = Arc::clone(&barrier);
            let tx = tx.clone();
            handles.push(std::thread::spawn(move || {
                barrier.wait();
                reset_work_counts();
                let probe = probe_view(&snapshot, 0, false);
                let _ = tx.send(probe);
            }));
        }
        drop(tx);
        for _ in 0..2 {
            let probe = rx
                .recv_timeout(std::time::Duration::from_secs(5))
                .expect("worker observation");
            assert_eq!(probe.flags, P_M1.to_vec());
            assert_eq!((probe.count, probe.slots, probe.all_live), (3, 9, false));
        }
        for handle in handles {
            handle.join().expect("worker join");
        }
        let physical_capacity = {
            let guard = snapshot.open_segment_reader(0).expect("post guard");
            assert_eq!(
                guard
                    .reader()
                    .prepared_live_cache_for_test()
                    .state_for_test(),
                LiveDocsCacheState::Ready
            );
            guard
                .reader()
                .prepared_live_cache_for_test()
                .retained_capacity_for_test()
                .expect("physical capacity")
        };
        let effective_capacity = snapshot
            .effective_live_cache_for_test(0)
            .retained_capacity_for_test()
            .expect("effective capacity");
        assert_eq!(physical_capacity, effective_capacity);
        let payload = capacity_bytes::<bool>(physical_capacity).expect("payload charge");
        assert_eq!(
            snapshot.metadata_used(),
            owner_charge + 2 * payload,
            "exactly one physical and one effective publication"
        );
        assert_eq!(snapshot.reader_copy_used(), 0, "worker guards released");
        let warm = cold_prepare(&snapshot, 0);
        assert_eq!(warm.flags, P_M1.to_vec());
        assert_work(warm.work, (0, 0, 0), "main warm after concurrency");
    }

    fn spawn_probe_worker(
        snapshot: &Arc<ReaderSnapshot>,
    ) -> (
        std::thread::JoinHandle<()>,
        std::sync::mpsc::Receiver<ViewProbe>,
    ) {
        let (tx, rx) = std::sync::mpsc::channel();
        let snapshot = Arc::clone(snapshot);
        let handle = std::thread::spawn(move || {
            reset_work_counts();
            let probe = probe_view(&snapshot, 0, false);
            let _ = tx.send(probe);
        });
        (handle, rx)
    }

    fn held_worker(
        snapshot: &Arc<ReaderSnapshot>,
        cache: &crate::segment::live_docs::LiveDocsCache,
        case: &str,
    ) -> ViewProbe {
        let mut handle = None;
        let mut received = None;
        cache.with_init_lock_for_test(|| {
            let (worker, rx) = spawn_probe_worker(snapshot);
            handle = Some(worker);
            received = Some(rx.recv_timeout(std::time::Duration::from_secs(5)));
        });
        let handle = handle.expect("worker spawned");
        match received.expect("receive slot") {
            Ok(probe) => {
                handle.join().expect("worker join");
                probe
            }
            Err(error) => {
                handle.join().expect("worker join");
                panic!(
                    "PERF07C R08 {case}: worker did not finish while the cache lock was held: {error:?}"
                );
            }
        }
    }

    fn poison_cache(cache: &crate::segment::live_docs::LiveDocsCache) {
        let poisoned = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            cache.with_init_lock_for_test(|| panic!("PERF-07-C poison initializer"));
        }));
        assert!(poisoned.is_err(), "initializer must have panicked");
    }

    // R08 — held/poisoned initializers and nonblocking fallbacks.
    #[test]
    fn perf07c_r08_contention_and_poison_fallbacks() {
        // 1. Empty physical held: worker falls back locally, then main publishes.
        {
            let (bytes, doc_count) = live_segment(&P);
            let snapshot = Arc::new(masked_snapshot(bytes, doc_count, None, 1 << 22));
            {
                let guard = snapshot.open_segment_reader(0).expect("admit");
                drop(guard);
            }
            let holder = snapshot.open_segment_reader(0).expect("holder");
            let cache = holder.reader().prepared_live_cache_for_test();
            let worker = held_worker(&snapshot, cache, "physical-empty-held");
            assert_eq!(worker.flags, P.to_vec(), "physical-empty-held worker flags");
            assert_work(worker.work, (9, 0, 0), "physical-empty-held worker");
            assert_eq!(cache.state_for_test(), LiveDocsCacheState::Empty);
            let first = cold_prepare(&snapshot, 0);
            assert_work(first.work, (9, 0, 0), "physical-empty-held main first");
            let warm = cold_prepare(&snapshot, 0);
            assert_work(warm.work, (0, 0, 0), "physical-empty-held main warm");
            drop(holder);
        }

        // 2. Empty effective held: physical is ready, effective falls back.
        {
            let (bytes, doc_count) = live_segment(&P);
            let snapshot = Arc::new(masked_snapshot(
                bytes,
                doc_count,
                Some(M1.to_vec()),
                1 << 22,
            ));
            {
                let guard = snapshot.open_segment_reader(0).expect("physical setup");
                let _ = guard.reader().prepared_live_docs().expect("physical ready");
            }
            let cache = snapshot.effective_live_cache_for_test(0);
            let worker = held_worker(&snapshot, cache, "effective-empty-held");
            assert_eq!(
                worker.flags,
                P_M1.to_vec(),
                "effective-empty-held worker flags"
            );
            assert_work(worker.work, (0, 9, 0), "effective-empty-held worker");
            assert_eq!(cache.state_for_test(), LiveDocsCacheState::Empty);
            let first = cold_prepare(&snapshot, 0);
            assert_work(first.work, (0, 9, 0), "effective-empty-held main first");
            let warm = cold_prepare(&snapshot, 0);
            assert_work(warm.work, (0, 0, 0), "effective-empty-held main warm");
        }

        // 3. Empty physical poisoned: two local calls, cell stays empty.
        {
            let (bytes, doc_count) = live_segment(&P);
            let snapshot = Arc::new(masked_snapshot(bytes, doc_count, None, 1 << 22));
            let holder = snapshot.open_segment_reader(0).expect("holder");
            let cache = holder.reader().prepared_live_cache_for_test();
            poison_cache(cache);
            for call in 0..2 {
                let probe = cold_prepare(&snapshot, 0);
                assert_eq!(probe.flags, P.to_vec(), "physical-empty-poisoned {call}");
                assert_work(
                    probe.work,
                    (9, 0, 0),
                    &format!("physical-empty-poisoned {call}"),
                );
            }
            assert_eq!(cache.state_for_test(), LiveDocsCacheState::Empty);
            drop(holder);
        }

        // 4. Empty effective poisoned: physical ready, effective stays empty.
        {
            let (bytes, doc_count) = live_segment(&P);
            let snapshot = Arc::new(masked_snapshot(
                bytes,
                doc_count,
                Some(M1.to_vec()),
                1 << 22,
            ));
            {
                let guard = snapshot.open_segment_reader(0).expect("physical setup");
                let _ = guard.reader().prepared_live_docs().expect("physical ready");
            }
            let cache = snapshot.effective_live_cache_for_test(0);
            poison_cache(cache);
            for call in 0..2 {
                let probe = cold_prepare(&snapshot, 0);
                assert_eq!(
                    probe.flags,
                    P_M1.to_vec(),
                    "effective-empty-poisoned {call}"
                );
                assert_work(
                    probe.work,
                    (0, 9, 0),
                    &format!("effective-empty-poisoned {call}"),
                );
            }
            assert_eq!(cache.state_for_test(), LiveDocsCacheState::Empty);
        }

        // 5. Ready physical held: worker returns the retained borrow without waiting.
        {
            let (bytes, doc_count) = live_segment(&P);
            let snapshot = Arc::new(masked_snapshot(bytes, doc_count, None, 1 << 22));
            let holder = snapshot.open_segment_reader(0).expect("holder");
            let cache = holder.reader().prepared_live_cache_for_test();
            {
                let guard = snapshot.open_segment_reader(0).expect("ready setup");
                let _ = guard.reader().prepared_live_docs().expect("physical ready");
            }
            let worker = held_worker(&snapshot, cache, "physical-ready-held");
            assert_work(worker.work, (0, 0, 0), "physical-ready-held worker");
            assert_eq!(cache.state_for_test(), LiveDocsCacheState::Ready);
            let main = cold_prepare(&snapshot, 0);
            assert_work(main.work, (0, 0, 0), "physical-ready-held main");
            assert_eq!(main.ptr, worker.ptr, "physical-ready-held same pointer");
            drop(holder);
        }

        // 6. Ready physical poisoned: retained value remains usable.
        {
            let (bytes, doc_count) = live_segment(&P);
            let snapshot = Arc::new(masked_snapshot(bytes, doc_count, None, 1 << 22));
            let holder = snapshot.open_segment_reader(0).expect("holder");
            let cache = holder.reader().prepared_live_cache_for_test();
            {
                let guard = snapshot.open_segment_reader(0).expect("ready setup");
                let _ = guard.reader().prepared_live_docs().expect("physical ready");
            }
            poison_cache(cache);
            let first = cold_prepare(&snapshot, 0);
            let second = cold_prepare(&snapshot, 0);
            assert_work(first.work, (0, 0, 0), "physical-ready-poisoned first");
            assert_work(second.work, (0, 0, 0), "physical-ready-poisoned second");
            assert_eq!(
                first.ptr, second.ptr,
                "physical-ready-poisoned same pointer"
            );
            drop(holder);
        }

        // 7. Ready effective held: retained borrow is served without the lock.
        {
            let (bytes, doc_count) = live_segment(&P);
            let snapshot = Arc::new(masked_snapshot(
                bytes,
                doc_count,
                Some(M1.to_vec()),
                1 << 22,
            ));
            let _ = cold_prepare(&snapshot, 0);
            let cache = snapshot.effective_live_cache_for_test(0);
            let worker = held_worker(&snapshot, cache, "effective-ready-held");
            assert_work(worker.work, (0, 0, 0), "effective-ready-held worker");
            let main = cold_prepare(&snapshot, 0);
            assert_work(main.work, (0, 0, 0), "effective-ready-held main");
            assert_eq!(main.ptr, worker.ptr, "effective-ready-held same pointer");
            assert_eq!(cache.state_for_test(), LiveDocsCacheState::Ready);
        }

        // 8. Ready effective poisoned: retained value remains usable.
        {
            let (bytes, doc_count) = live_segment(&P);
            let snapshot = Arc::new(masked_snapshot(
                bytes,
                doc_count,
                Some(M1.to_vec()),
                1 << 22,
            ));
            let _ = cold_prepare(&snapshot, 0);
            let cache = snapshot.effective_live_cache_for_test(0);
            poison_cache(cache);
            let first = cold_prepare(&snapshot, 0);
            let second = cold_prepare(&snapshot, 0);
            assert_work(first.work, (0, 0, 0), "effective-ready-poisoned first");
            assert_work(second.work, (0, 0, 0), "effective-ready-poisoned second");
            assert_eq!(
                first.ptr, second.ptr,
                "effective-ready-poisoned same pointer"
            );
        }
    }

    // Q04 — validation, cancellation, live corruption and typed pruning.
    fn q04_schema() -> Schema {
        Schema::new(
            vec![
                FieldDefinition::new(
                    "body",
                    FieldType::Text,
                    Cardinality::Single,
                    FieldOptions::indexed_stored(),
                )
                .with_analyzer("standard"),
                FieldDefinition::new(
                    "when",
                    FieldType::Timestamp,
                    Cardinality::Single,
                    FieldOptions::new(true, true, true),
                ),
            ],
            Some("when".to_owned()),
        )
        .expect("q04 schema")
    }

    fn q04_pristine() -> (Vec<u8>, crate::segment::TimeBounds) {
        let mut builder = SegmentBuilder::new(q04_schema(), AnalyzerRegistry::builtin())
            .expect("builder")
            .with_layout(Layout::Insertion);
        for (index, key) in ["a", "b", "c"].iter().enumerate() {
            let mut doc = SegmentDocument::new(DocumentKey::new(*key).expect("key"));
            doc.insert(
                "body",
                FieldValues::Single(FieldValue::Text("alpha".to_owned())),
            )
            .expect("body");
            doc.insert(
                "when",
                FieldValues::Single(FieldValue::Timestamp(Timestamp::from_micros(
                    1_000 + index as i64,
                ))),
            )
            .expect("when");
            builder.add_document(doc).expect("add");
        }
        let built = builder.build().expect("build");
        let reader = SegmentReader::open(built.bytes.clone(), SegmentLimits::default())
            .expect("pristine reader");
        let bounds = *reader.time_bounds().expect("time bounds present");
        assert!(bounds.known, "known time bounds");
        assert_eq!(bounds.presence, crate::segment::bounds::PRESENCE_ALL);
        assert_eq!(bounds.live_count, 3);
        assert_eq!(bounds.present_count, 3);
        assert_eq!((bounds.min_micros, bounds.max_micros), (1_000, 1_002));
        let when_id = reader.schema().field_id("when").expect("when field");
        assert_eq!(bounds.field_id, when_id);
        (built.bytes, bounds)
    }

    fn q04_snapshot(bytes: Vec<u8>, bounds: crate::segment::TimeBounds) -> ReaderSnapshot {
        let bytes = Arc::new(bytes);
        let meta = SegmentMeta::new(
            "c-q04",
            "test/c-q04",
            ContentDescriptor::of(&bytes),
            Vec::new(),
            Vec::new(),
            Some(bounds),
        );
        let segment = SegmentSnapshot::new(meta, Arc::clone(&bytes), 3);
        ReaderSnapshot::for_test_with_masks(
            vec![segment],
            vec![None],
            SegmentLimits::default(),
            1 << 22,
            1 << 22,
        )
        .expect("q04 snapshot")
    }

    fn q04_bad_bytes(pristine: &[u8]) -> Vec<u8> {
        let mut raw = RawContainer::parse(pristine);
        let mut body = raw.body(SectionKind::LiveDocs);
        body[0..2].copy_from_slice(&2u16.to_le_bytes());
        raw.set_body(SectionKind::LiveDocs, Some(body));
        raw.rebuild()
    }

    #[test]
    fn perf07c_q04_validation_precedence_and_pruning() {
        use crate::analysis::{CancellationFlag, NeverCancel};
        use crate::contract::budget::Budgets;
        use crate::contract::error::{InvalidQueryReason, QueryError};
        use crate::contract::query::Query;
        use crate::contract::result::{Sort, TopK};
        use crate::search::{
            SearchError, SearchLimits, TypedSearchRequest, TypedSearcher, UnifiedRequest,
            UnifiedSearcher,
        };

        let (pristine, bounds) = q04_pristine();
        let bad = q04_bad_bytes(&pristine);
        let schema = q04_schema();
        let registry = AnalyzerRegistry::builtin();
        let missing_query = Query::Term {
            field: "missing".to_owned(),
            value: FieldValue::Keyword("x".to_owned()),
        };
        let valid_query = Query::Term {
            field: "body".to_owned(),
            value: FieldValue::Text("alpha".to_owned()),
        };
        let time_query = Query::TimeRange {
            field: "when".to_owned(),
            start: Timestamp::from_micros(2_000),
            end: Timestamp::from_micros(2_001),
        };

        let mut typed_errors = 0usize;
        let mut empty_successes = 0usize;
        for force in [false, true] {
            // P1: bad live + unknown field.
            {
                let snapshot = q04_snapshot(bad.clone(), bounds);
                let request = UnifiedRequest::new(missing_query.clone(), TopK::new(3).expect("k"));
                let searcher =
                    UnifiedSearcher::new(&snapshot, &schema, &registry, SearchLimits::default());
                reset_work_counts();
                let result = {
                    let _forced = force.then(ForceCLocal::install);
                    searcher.search(&request, &Budgets::new(), &NeverCancel)
                };
                assert_work(capture_work_counts(), (0, 0, 0), "P1");
                match result {
                    Err(SearchError::Query(QueryError::InvalidQuery(
                        InvalidQueryReason::UnknownField { field },
                    ))) => assert_eq!(field, "missing"),
                    other => panic!("P1 unexpected result: {other:?}"),
                }
                typed_errors += 1;
            }

            // P2: bad live + already cancelled.
            {
                let snapshot = q04_snapshot(bad.clone(), bounds);
                let request = UnifiedRequest::new(valid_query.clone(), TopK::new(3).expect("k"));
                let cancelled = CancellationFlag::new();
                cancelled.cancel();
                let searcher =
                    UnifiedSearcher::new(&snapshot, &schema, &registry, SearchLimits::default());
                reset_work_counts();
                let result = {
                    let _forced = force.then(ForceCLocal::install);
                    searcher.search(&request, &Budgets::new(), &cancelled)
                };
                assert_work(capture_work_counts(), (0, 0, 0), "P2");
                assert!(matches!(result, Err(SearchError::Cancelled)), "P2");
                typed_errors += 1;
            }

            // P3: bad live + healthy valid request.
            {
                let snapshot = q04_snapshot(bad.clone(), bounds);
                let request = UnifiedRequest::new(valid_query.clone(), TopK::new(3).expect("k"));
                let searcher =
                    UnifiedSearcher::new(&snapshot, &schema, &registry, SearchLimits::default());
                reset_work_counts();
                let result = {
                    let _forced = force.then(ForceCLocal::install);
                    searcher.search(&request, &Budgets::new(), &NeverCancel)
                };
                assert_work(capture_work_counts(), (0, 0, 0), "P3");
                match result {
                    Err(SearchError::Index(IndexError::Segment(SegmentError::Corrupt {
                        context,
                        detail,
                    }))) => {
                        assert_eq!(context, "live docs version");
                        assert_eq!(detail, "unsupported 2");
                    }
                    other => panic!("P3 unexpected result: {other:?}"),
                }
                typed_errors += 1;
            }

            // P4: bad live + typed time range that the bounds prune.
            {
                let snapshot = q04_snapshot(bad.clone(), bounds);
                let request = TypedSearchRequest {
                    query: time_query.clone(),
                    sort: Sort::default(),
                    top_k: TopK::new(3).expect("k"),
                    after: None,
                    primary_time_field: None,
                };
                let searcher = TypedSearcher::new(&snapshot, &schema, SearchLimits::default());
                reset_work_counts();
                let result = {
                    let _forced = force.then(ForceCLocal::install);
                    searcher.search(&request, &Budgets::new(), &NeverCancel)
                };
                assert_work(capture_work_counts(), (0, 0, 0), "P4");
                let response = result.expect("P4 pruned success");
                assert_eq!(response.total_hits, 0);
                assert!(response.hits.is_empty(), "P4 empty hits");
                assert_eq!(response.generation, None, "P4 generation");
                assert_eq!(response.view_ordinal, 0, "P4 view");
                assert!(response.next_cursor.is_none());
                assert_eq!(
                    (
                        response.diagnostics.segments_considered,
                        response.diagnostics.segments_skipped_by_time,
                        response.diagnostics.live_documents_examined,
                        response.diagnostics.matching_documents
                    ),
                    (1, 1, 0, 0)
                );
                assert_eq!(snapshot.verification_count(), 0, "P4 never verifies");
                empty_successes += 1;
            }

            // P5: same typed range with pruning disabled.
            {
                let snapshot = q04_snapshot(bad.clone(), bounds);
                let request = TypedSearchRequest {
                    query: time_query.clone(),
                    sort: Sort::default(),
                    top_k: TopK::new(3).expect("k"),
                    after: None,
                    primary_time_field: None,
                };
                let searcher = TypedSearcher::new(&snapshot, &schema, SearchLimits::default())
                    .with_pruning_disabled(true);
                reset_work_counts();
                let result = {
                    let _forced = force.then(ForceCLocal::install);
                    searcher.search(&request, &Budgets::new(), &NeverCancel)
                };
                assert_work(capture_work_counts(), (0, 0, 0), "P5");
                match result {
                    Err(SearchError::Index(IndexError::Segment(SegmentError::Corrupt {
                        context,
                        detail,
                    }))) => {
                        assert_eq!(context, "live docs version");
                        assert_eq!(detail, "unsupported 2");
                    }
                    other => panic!("P5 unexpected result: {other:?}"),
                }
                typed_errors += 1;
            }

            // P6: pristine, C-warm, unknown field.
            {
                let snapshot = q04_snapshot(pristine.clone(), bounds);
                {
                    let guard = snapshot.open_segment_reader(0).expect("P6 warm guard");
                    let view = snapshot
                        .prepared_effective_live_docs(0, &guard)
                        .expect("P6 warm view");
                    drop(view);
                }
                let request = UnifiedRequest::new(missing_query.clone(), TopK::new(3).expect("k"));
                let searcher =
                    UnifiedSearcher::new(&snapshot, &schema, &registry, SearchLimits::default());
                reset_work_counts();
                let result = {
                    let _forced = force.then(ForceCLocal::install);
                    searcher.search(&request, &Budgets::new(), &NeverCancel)
                };
                assert_work(capture_work_counts(), (0, 0, 0), "P6");
                match result {
                    Err(SearchError::Query(QueryError::InvalidQuery(
                        InvalidQueryReason::UnknownField { field },
                    ))) => assert_eq!(field, "missing"),
                    other => panic!("P6 unexpected result: {other:?}"),
                }
                typed_errors += 1;
            }

            // P7: pristine, C-warm, already cancelled.
            {
                let snapshot = q04_snapshot(pristine.clone(), bounds);
                {
                    let guard = snapshot.open_segment_reader(0).expect("P7 warm guard");
                    let view = snapshot
                        .prepared_effective_live_docs(0, &guard)
                        .expect("P7 warm view");
                    drop(view);
                }
                let request = UnifiedRequest::new(valid_query.clone(), TopK::new(3).expect("k"));
                let cancelled = CancellationFlag::new();
                cancelled.cancel();
                let searcher =
                    UnifiedSearcher::new(&snapshot, &schema, &registry, SearchLimits::default());
                reset_work_counts();
                let result = {
                    let _forced = force.then(ForceCLocal::install);
                    searcher.search(&request, &Budgets::new(), &cancelled)
                };
                assert_work(capture_work_counts(), (0, 0, 0), "P7");
                assert!(matches!(result, Err(SearchError::Cancelled)), "P7");
                typed_errors += 1;
            }
        }
        assert_eq!(typed_errors, 12, "Q04 twelve typed errors");
        assert_eq!(empty_successes, 2, "Q04 two pruned empty successes");
    }
}
