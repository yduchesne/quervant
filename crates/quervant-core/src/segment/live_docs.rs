//! PERF-07-C — prepared effective-live membership.
//!
//! This crate-private module owns the two-level retained representation of live
//! document membership introduced by PERF-07-C:
//!
//! 1. [`PreparedLiveDocs`] — the physical `LIVE_DOCS` bitmap, expanded once into
//!    validated `bool` flags and retained at the existing verified-segment owner.
//! 2. The snapshot's effective flags (physical live bitmask intersected with the
//!    generation mask), retained inline in the requesting snapshot's segment slot.
//!
//! Both levels share one fused builder ([`build_live_candidate`]) and one
//! actual-capacity finalizer ([`finish_live_candidate`]). Retention is strictly
//! optional: every refusal, contention or ineligible owner produces a complete
//! local [`LiveDocsView::Local`] result without publishing partial state.
//!
//! The public per-reader `Rc<Vec<bool>>` cache on [`SegmentReader`] is untouched;
//! this module never reads or fills it.
//!
//! [`SegmentReader`]: super::reader::SegmentReader

use std::rc::Rc;
#[cfg(test)]
use std::sync::PoisonError;
use std::sync::{Arc, Mutex, OnceLock, TryLockError};

use super::error::{SegmentError, SegmentResult};
use super::metadata::{
    MetadataBudget, MetadataMeter, MetadataReservation, capacity_bytes, element_bytes,
};

/// Complete, validated physical live flags retained at a verified-segment owner.
///
/// The `flags` vector is the only variable-size retained allocation. The
/// [`MetadataReservation`] keeps its accounted charge alive for exactly as long
/// as this owner is reachable.
pub(crate) struct PreparedLiveDocs {
    flags: Vec<bool>,
    live_count: u64,
    _reservation: MetadataReservation,
}

/// A borrowed-or-local view over one complete, validated live-flag vector.
///
/// `Retained` is a pure borrow of already charged owner data; obtaining it never
/// copies flags. `Local` is a query-local transient allocation used whenever
/// retention is ineligible, declined, contended or poisoned.
pub(crate) enum LiveDocsView<'a> {
    /// Borrow of prepared data owned by a verified state or snapshot slot.
    Retained(&'a PreparedLiveDocs),
    /// Query-local flags that are not (and will not be) retained by a cache.
    Local {
        flags: Rc<Vec<bool>>,
        live_count: u64,
    },
}

impl LiveDocsView<'_> {
    /// The complete live-flag slice (physical slots in document-id order).
    pub(crate) fn as_slice(&self) -> &[bool] {
        match self {
            Self::Retained(prepared) => &prepared.flags,
            Self::Local { flags, .. } => flags.as_slice(),
        }
    }

    /// Number of physical slots described by this view.
    pub(crate) fn slot_count(&self) -> usize {
        self.as_slice().len()
    }

    /// Exact number of live slots.
    pub(crate) fn live_count(&self) -> u64 {
        match self {
            Self::Retained(prepared) => prepared.live_count,
            Self::Local { live_count, .. } => *live_count,
        }
    }

    /// Whether every described slot is live (`live_count == slot_count`).
    ///
    /// True for the empty view, matching the historical recount predicate.
    pub(crate) fn all_live(&self) -> bool {
        self.live_count() == self.slot_count() as u64
    }

    /// Test-only constructor from an owned `Rc` of flags.
    ///
    /// Retains the original handle and counts its true live flags exactly once,
    /// recording the summary-scan observation at the actual iteration.
    #[cfg(test)]
    pub(crate) fn from_test_flags(flags: Rc<Vec<bool>>) -> Self {
        let mut live_count = 0u64;
        for flag in flags.iter() {
            record_summary_scan();
            if *flag {
                live_count += 1;
            }
        }
        Self::Local { flags, live_count }
    }
}

impl std::ops::Deref for LiveDocsView<'_> {
    type Target = [bool];

    fn deref(&self) -> &[bool] {
        self.as_slice()
    }
}

/// A complete candidate live-flag vector plus its optional retained reservation.
pub(crate) struct LiveDocsCandidate {
    flags: Vec<bool>,
    live_count: u64,
    reservation: Option<MetadataReservation>,
}

impl LiveDocsCandidate {
    /// Extract the complete flags, releasing any reservation.
    pub(crate) fn into_flags(self) -> Vec<bool> {
        self.flags
    }
}

/// Optional, nonblocking three-state cache of prepared live data.
///
/// The three `OnceLock` states map to `Empty` (uninitialized), `Declined`
/// (initialized `None`) and `Ready` (initialized `Some`). `Declined` is sticky
/// for the owner/slot lifetime; there is no reset, invalidation or eviction.
pub(crate) struct LiveDocsCache {
    value: OnceLock<Option<PreparedLiveDocs>>,
    init: Mutex<()>,
}

impl LiveDocsCache {
    /// Create an empty cache.
    pub(crate) fn new() -> Self {
        Self {
            value: OnceLock::new(),
            init: Mutex::new(()),
        }
    }

    /// Prepare (or reuse) complete live flags.
    ///
    /// Each call invokes `build(true)` at most once, while holding this cache's
    /// initializer after rechecking Empty. A complete candidate publishes Ready
    /// or Declined and prevents later retained attempts. A returned build error
    /// leaves Empty, so a later call may retry; an unwind can poison the
    /// initializer, after which an Empty cache uses local fallback.
    /// `build(false)` performs fused local construction.
    ///
    /// A published `Ready` value is returned by borrow, without touching the
    /// initializer mutex, even if that mutex is later held or poisoned.
    pub(crate) fn prepare(
        &self,
        retention_eligible: bool,
        build: impl FnOnce(bool) -> SegmentResult<LiveDocsCandidate>,
    ) -> SegmentResult<LiveDocsView<'_>> {
        #[cfg(test)]
        if force_c_local_active() {
            return Ok(local_view(build(false)?));
        }
        if !retention_eligible {
            return Ok(local_view(build(false)?));
        }
        // Deliberately inspect the published value before the initializer: a
        // complete immutable `Ready` entry never waits on a held/poisoned lock.
        if let Some(value) = self.value.get() {
            return match value {
                Some(prepared) => Ok(LiveDocsView::Retained(prepared)),
                None => Ok(local_view(build(false)?)),
            };
        }
        match self.init.try_lock() {
            // Contention: never wait, never publish.
            Err(TryLockError::WouldBlock) => Ok(local_view(build(false)?)),
            // Poisoned while still `Empty`: fall back; never trust/recover.
            Err(TryLockError::Poisoned(poisoned)) => {
                // Dropping the `PoisonError` also releases its guard.
                drop(poisoned);
                Ok(local_view(build(false)?))
            }
            Ok(guard) => {
                // Recheck under the same initializer.
                match self.value.get() {
                    Some(Some(prepared)) => {
                        drop(guard);
                        Ok(LiveDocsView::Retained(prepared))
                    }
                    Some(None) => {
                        drop(guard);
                        Ok(local_view(build(false)?))
                    }
                    None => {
                        let candidate = build(true)?;
                        let view = self.publish(candidate)?;
                        drop(guard);
                        Ok(view)
                    }
                }
            }
        }
    }

    /// Publish one complete candidate built while holding this cache's
    /// initializer.
    fn publish(&self, candidate: LiveDocsCandidate) -> SegmentResult<LiveDocsView<'_>> {
        let LiveDocsCandidate {
            flags,
            live_count,
            reservation,
        } = candidate;
        match reservation {
            Some(reservation) => {
                let prepared = PreparedLiveDocs {
                    flags,
                    live_count,
                    _reservation: reservation,
                };
                match self.value.get_or_init(|| Some(prepared)) {
                    Some(prepared) => Ok(LiveDocsView::Retained(prepared)),
                    None => Err(SegmentError::Corrupt {
                        context: "prepared live docs",
                        detail: "publication invariant failed".to_owned(),
                    }),
                }
            }
            None => {
                let _ = self.value.set(None);
                Ok(LiveDocsView::Local {
                    flags: Rc::new(flags),
                    live_count,
                })
            }
        }
    }

    /// Test-only observation of the cache state.
    #[cfg(test)]
    pub(crate) fn state_for_test(&self) -> LiveDocsCacheState {
        match self.value.get() {
            None => LiveDocsCacheState::Empty,
            Some(None) => LiveDocsCacheState::Declined,
            Some(Some(_)) => LiveDocsCacheState::Ready,
        }
    }

    /// Test-only observation of the retained payload capacity.
    #[cfg(test)]
    pub(crate) fn retained_capacity_for_test(&self) -> Option<usize> {
        self.value
            .get()
            .and_then(|value| value.as_ref())
            .map(|prepared| prepared.flags.capacity())
    }

    /// Test-only helper that holds the optional initializer while `f` runs.
    ///
    /// The guard is released on return and unwind. This is never production
    /// query code; it exists only to drive contention and poison observations.
    #[cfg(test)]
    pub(crate) fn with_init_lock_for_test<R>(&self, f: impl FnOnce() -> R) -> R {
        let _guard = self.init.lock().unwrap_or_else(PoisonError::into_inner);
        f()
    }
}

fn local_view<'a>(candidate: LiveDocsCandidate) -> LiveDocsView<'a> {
    let LiveDocsCandidate {
        flags, live_count, ..
    } = candidate;
    LiveDocsView::Local {
        flags: Rc::new(flags),
        live_count,
    }
}

/// Build one complete live-flag candidate from an authoritative flag iterator.
///
/// The iterator's exact length is the allocation count. Retention is attempted
/// only when `budget` is `Some`: the allowance is reserved and charged *before*
/// the vector allocation, and the measured actual capacity is reconciled by
/// [`finish_live_candidate`]. Any optional refusal produces a complete, valid,
/// unreserved candidate; only allocation/codec failures that are genuinely
/// mandatory propagate.
pub(crate) fn build_live_candidate<I>(
    flags: I,
    budget: Option<&Arc<MetadataBudget>>,
    allocation_error_limit: u64,
) -> SegmentResult<LiveDocsCandidate>
where
    I: ExactSizeIterator<Item = bool>,
{
    let count = flags.len();
    let mut meter = None;
    let mut allowance = 0u64;
    if let Some(budget) = budget {
        // Optional arithmetic: a refusal degrades to a local result, never an error.
        if let Ok(measured) = element_bytes::<bool>(count as u64) {
            allowance = measured;
            if let Ok(mut candidate) = MetadataMeter::reserve(budget, measured) {
                // On a charge failure `candidate` is dropped, releasing the
                // whole allowance, and `meter` stays `None`.
                if candidate.charge_vec::<bool>(count as u64).is_ok() {
                    meter = Some(candidate);
                }
            }
        }
    }

    #[cfg(test)]
    if injected_panic_after_reservation() {
        panic!("PERF-07-C injected panic after live-doc reservation");
    }

    let mut owned: Vec<bool> = Vec::new();
    let mut reserved_optional = false;
    if meter.is_some() {
        record_optional_allocation();
        if !injected_optional_refusal() {
            reserved_optional = owned.try_reserve_exact(count).is_ok();
        }
    }
    if !reserved_optional {
        // Release the optional meter before the ordinary attempt.
        drop(meter.take());
        record_ordinary_allocation();
        owned
            .try_reserve_exact(count)
            .map_err(|_| SegmentError::LimitExceeded {
                limit: allocation_error_limit,
                requested: count as u64,
            })?;
    }

    let mut live_count = 0u64;
    for flag in flags {
        if flag {
            live_count += 1;
        }
        owned.push(flag);
    }

    Ok(finish_live_candidate(owned, live_count, allowance, meter))
}

/// Reconcile the actual capacity of one complete candidate against its reserved
/// allowance.
///
/// The input flags are already complete and valid; this helper never iterates,
/// clones, recounts or shrinks them. Every optional refusal returns the same
/// flags unreserved, releasing the entire candidate allowance.
pub(crate) fn finish_live_candidate(
    flags: Vec<bool>,
    live_count: u64,
    allowance: u64,
    meter: Option<MetadataMeter>,
) -> LiveDocsCandidate {
    let Some(mut meter) = meter else {
        return LiveDocsCandidate {
            flags,
            live_count,
            reservation: None,
        };
    };
    let measured = match capacity_bytes::<bool>(flags.capacity()) {
        Ok(measured) => measured,
        // Dropping the meter releases the allowance.
        Err(_) => {
            return LiveDocsCandidate {
                flags,
                live_count,
                reservation: None,
            };
        }
    };
    if measured > allowance {
        let extra = measured - allowance;
        if meter.extend(extra).is_err() || meter.charge(extra).is_err() {
            return LiveDocsCandidate {
                flags,
                live_count,
                reservation: None,
            };
        }
    }
    record_finalization();
    if injected_finalization_refusal() {
        return LiveDocsCandidate {
            flags,
            live_count,
            reservation: None,
        };
    }
    match meter.finalize(measured) {
        Ok(reservation) => LiveDocsCandidate {
            flags,
            live_count,
            reservation: Some(reservation),
        },
        Err(_) => LiveDocsCandidate {
            flags,
            live_count,
            reservation: None,
        },
    }
}

// ---------------------------------------------------------------------------
// Test-only observations and controls
// ---------------------------------------------------------------------------

/// Test-only structural work observations.
#[cfg(test)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct LiveWorkCounts {
    /// Physical bit-expansion iterations.
    pub decode_flags: u64,
    /// `base && mask` evaluation iterations.
    pub intersection_flags: u64,
    /// Legacy/test-only live-flag recount iterations.
    pub summary_scan_flags: u64,
}

/// Test-only allocation-attempt observations.
#[cfg(test)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct LiveAllocationCounts {
    /// Optional retained-allocation boundary entries.
    pub optional_allocations: u64,
    /// Ordinary (local) allocation attempts.
    pub ordinary_allocations: u64,
    /// Retained finalization boundary entries.
    pub finalizations: u64,
}

/// Test-only cache state.
#[cfg(test)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum LiveDocsCacheState {
    /// No preparation has published a value.
    Empty,
    /// A documented optional refusal is sticky.
    Declined,
    /// A complete retained value is published.
    Ready,
}

#[cfg(test)]
#[derive(Clone, Copy, Default)]
struct FaultState {
    optional_refusal: bool,
    finalization_refusal: bool,
    panic_after_reservation: bool,
}

#[cfg(test)]
thread_local! {
    static LIVE_WORK: std::cell::Cell<LiveWorkCounts> = const {
        std::cell::Cell::new(LiveWorkCounts {
            decode_flags: 0,
            intersection_flags: 0,
            summary_scan_flags: 0,
        })
    };
}

#[cfg(test)]
thread_local! {
    static LIVE_ALLOCATIONS: std::cell::Cell<LiveAllocationCounts> = const {
        std::cell::Cell::new(LiveAllocationCounts {
            optional_allocations: 0,
            ordinary_allocations: 0,
            finalizations: 0,
        })
    };
}

#[cfg(test)]
thread_local! {
    static FORCE_C_LOCAL: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

#[cfg(test)]
thread_local! {
    static FAULTS: std::cell::Cell<FaultState> = const { std::cell::Cell::new(FaultState {
        optional_refusal: false,
        finalization_refusal: false,
        panic_after_reservation: false,
    }) };
}

#[cfg(test)]
pub(crate) fn reset_work_counts() {
    LIVE_WORK.with(|counts| counts.set(LiveWorkCounts::default()));
}

#[cfg(test)]
pub(crate) fn capture_work_counts() -> LiveWorkCounts {
    LIVE_WORK.with(std::cell::Cell::get)
}

#[cfg(test)]
pub(crate) fn reset_allocation_counts() {
    LIVE_ALLOCATIONS.with(|counts| counts.set(LiveAllocationCounts::default()));
}

#[cfg(test)]
pub(crate) fn capture_allocation_counts() -> LiveAllocationCounts {
    LIVE_ALLOCATIONS.with(std::cell::Cell::get)
}

#[cfg(test)]
fn force_c_local_active() -> bool {
    FORCE_C_LOCAL.with(std::cell::Cell::get)
}

/// Test-only scoped guard forcing complete local C preparation.
#[cfg(test)]
pub(crate) struct ForceCLocal {
    previous: bool,
}

#[cfg(test)]
impl ForceCLocal {
    /// Install the control for the current thread/scope.
    pub(crate) fn install() -> Self {
        let previous = FORCE_C_LOCAL.with(std::cell::Cell::get);
        FORCE_C_LOCAL.with(|active| active.set(true));
        Self { previous }
    }
}

#[cfg(test)]
impl Drop for ForceCLocal {
    fn drop(&mut self) {
        FORCE_C_LOCAL.with(|active| active.set(self.previous));
    }
}

#[cfg(test)]
pub(crate) fn record_decode_flag() {
    LIVE_WORK.with(|counts| {
        let mut value = counts.get();
        value.decode_flags += 1;
        counts.set(value);
    });
}

#[cfg(not(test))]
#[inline(always)]
pub(crate) fn record_decode_flag() {}

#[cfg(test)]
pub(crate) fn record_intersection() {
    LIVE_WORK.with(|counts| {
        let mut value = counts.get();
        value.intersection_flags += 1;
        counts.set(value);
    });
}

#[cfg(not(test))]
#[inline(always)]
pub(crate) fn record_intersection() {}

#[cfg(test)]
fn record_summary_scan() {
    LIVE_WORK.with(|counts| {
        let mut value = counts.get();
        value.summary_scan_flags += 1;
        counts.set(value);
    });
}

#[cfg(test)]
fn record_optional_allocation() {
    LIVE_ALLOCATIONS.with(|counts| {
        let mut value = counts.get();
        value.optional_allocations += 1;
        counts.set(value);
    });
}

#[cfg(not(test))]
#[inline(always)]
fn record_optional_allocation() {}

#[cfg(test)]
fn record_ordinary_allocation() {
    LIVE_ALLOCATIONS.with(|counts| {
        let mut value = counts.get();
        value.ordinary_allocations += 1;
        counts.set(value);
    });
}

#[cfg(not(test))]
#[inline(always)]
fn record_ordinary_allocation() {}

#[cfg(test)]
fn record_finalization() {
    LIVE_ALLOCATIONS.with(|counts| {
        let mut value = counts.get();
        value.finalizations += 1;
        counts.set(value);
    });
}

#[cfg(not(test))]
#[inline(always)]
fn record_finalization() {}

#[cfg(test)]
fn injected_optional_refusal() -> bool {
    FAULTS.with(|faults| faults.get().optional_refusal)
}

#[cfg(not(test))]
#[inline(always)]
fn injected_optional_refusal() -> bool {
    false
}

#[cfg(test)]
fn injected_finalization_refusal() -> bool {
    FAULTS.with(|faults| faults.get().finalization_refusal)
}

#[cfg(not(test))]
#[inline(always)]
fn injected_finalization_refusal() -> bool {
    false
}

#[cfg(test)]
fn injected_panic_after_reservation() -> bool {
    FAULTS.with(|faults| faults.get().panic_after_reservation)
}

#[cfg(test)]
fn install_fault(set: impl FnOnce(&mut FaultState)) -> FaultState {
    let previous = FAULTS.with(std::cell::Cell::get);
    FAULTS.with(|faults| {
        let mut value = faults.get();
        set(&mut value);
        faults.set(value);
    });
    previous
}

/// Test-only scoped guard forcing the next optional allocation to refuse.
#[cfg(test)]
pub(crate) struct OptionalRefusalGuard {
    previous: FaultState,
}

#[cfg(test)]
impl OptionalRefusalGuard {
    /// Install the fault for the current thread/scope.
    pub(crate) fn install() -> Self {
        Self {
            previous: install_fault(|state| state.optional_refusal = true),
        }
    }
}

#[cfg(test)]
impl Drop for OptionalRefusalGuard {
    fn drop(&mut self) {
        FAULTS.with(|faults| faults.set(self.previous));
    }
}

/// Test-only scoped guard forcing the next finalization to refuse.
#[cfg(test)]
pub(crate) struct FinalizationRefusalGuard {
    previous: FaultState,
}

#[cfg(test)]
impl FinalizationRefusalGuard {
    /// Install the fault for the current thread/scope.
    pub(crate) fn install() -> Self {
        Self {
            previous: install_fault(|state| state.finalization_refusal = true),
        }
    }
}

#[cfg(test)]
impl Drop for FinalizationRefusalGuard {
    fn drop(&mut self) {
        FAULTS.with(|faults| faults.set(self.previous));
    }
}

/// Test-only scoped guard forcing a panic after a successful reservation.
#[cfg(test)]
pub(crate) struct PanicAfterReservationGuard {
    previous: FaultState,
}

#[cfg(test)]
impl PanicAfterReservationGuard {
    /// Install the fault for the current thread/scope.
    pub(crate) fn install() -> Self {
        Self {
            previous: install_fault(|state| state.panic_after_reservation = true),
        }
    }
}

#[cfg(test)]
impl Drop for PanicAfterReservationGuard {
    fn drop(&mut self) {
        FAULTS.with(|faults| faults.set(self.previous));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    const P: [bool; 9] = [true, false, true, true, false, true, false, true, true];
    const P_M1: [bool; 9] = [true, false, false, true, false, false, false, false, true];

    fn prepare_with<'a>(
        cache: &'a LiveDocsCache,
        budget: &Arc<MetadataBudget>,
        flags: &[bool],
    ) -> (SegmentResult<LiveDocsView<'a>>, u64) {
        let visits = Cell::new(0u64);
        let result = cache.prepare(true, |retain| {
            let budget = if retain { Some(budget) } else { None };
            let iter = flags
                .iter()
                .inspect(|_| visits.set(visits.get() + 1))
                .copied();
            build_live_candidate(iter, budget, 4096)
        });
        (result, visits.get())
    }

    fn stream_rows(flags: &[bool], live_count: u64) {
        // 1. Optional allocation refusal -> one ordinary retry, sticky decline.
        {
            let budget = MetadataBudget::new(1 << 20);
            let cache = LiveDocsCache::new();
            reset_allocation_counts();
            let (result, visits) = {
                let _guard = OptionalRefusalGuard::install();
                prepare_with(&cache, &budget, flags)
            };
            let view = result.expect("allocation refusal falls back locally");
            assert_eq!(view.as_slice(), flags);
            assert_eq!(view.live_count(), live_count);
            assert!(matches!(view, LiveDocsView::Local { .. }));
            assert_eq!(visits, 9);
            assert_eq!(budget.used(), 0);
            assert_eq!(cache.state_for_test(), LiveDocsCacheState::Declined);
            let counts = capture_allocation_counts();
            assert_eq!(
                (
                    counts.optional_allocations,
                    counts.ordinary_allocations,
                    counts.finalizations
                ),
                (1, 1, 0)
            );
            reset_allocation_counts();
            let (repeat, repeat_visits) = prepare_with(&cache, &budget, flags);
            let repeat = repeat.expect("declined repeat stays local");
            assert_eq!(repeat.as_slice(), flags);
            assert_eq!(repeat_visits, 9);
            assert_eq!(budget.used(), 0);
            let counts = capture_allocation_counts();
            assert_eq!(
                (
                    counts.optional_allocations,
                    counts.ordinary_allocations,
                    counts.finalizations
                ),
                (0, 1, 0)
            );
        }

        // 2. Finalization refusal after complete data -> same Vec local.
        {
            let budget = MetadataBudget::new(1 << 20);
            let cache = LiveDocsCache::new();
            reset_allocation_counts();
            let (result, visits) = {
                let _guard = FinalizationRefusalGuard::install();
                prepare_with(&cache, &budget, flags)
            };
            let view = result.expect("finalization refusal falls back locally");
            assert_eq!(view.as_slice(), flags);
            assert_eq!(view.live_count(), live_count);
            assert!(matches!(view, LiveDocsView::Local { .. }));
            assert_eq!(visits, 9);
            assert_eq!(budget.used(), 0);
            assert_eq!(cache.state_for_test(), LiveDocsCacheState::Declined);
            let counts = capture_allocation_counts();
            assert_eq!(
                (
                    counts.optional_allocations,
                    counts.ordinary_allocations,
                    counts.finalizations
                ),
                (1, 0, 1)
            );
            reset_allocation_counts();
            let (repeat, repeat_visits) = prepare_with(&cache, &budget, flags);
            let repeat = repeat.expect("finalization-refused repeat stays local");
            assert_eq!(repeat.as_slice(), flags);
            assert_eq!(repeat_visits, 9);
            let counts = capture_allocation_counts();
            assert_eq!(
                (
                    counts.optional_allocations,
                    counts.ordinary_allocations,
                    counts.finalizations
                ),
                (0, 1, 0)
            );
        }

        // 3. Panic after reservation -> no publication, zero visits/charge.
        {
            let budget = MetadataBudget::new(1 << 20);
            let cache = LiveDocsCache::new();
            let visits = Cell::new(0u64);
            reset_allocation_counts();
            let panicked = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                let _guard = PanicAfterReservationGuard::install();
                let _ = cache.prepare(true, |retain| {
                    let budget = if retain { Some(&budget) } else { None };
                    let iter = flags
                        .iter()
                        .inspect(|_| visits.set(visits.get() + 1))
                        .copied();
                    build_live_candidate(iter, budget, 4096)
                });
            }));
            assert!(panicked.is_err(), "the injected panic must unwind");
            assert_eq!(visits.get(), 0, "no flag consumed before the panic");
            assert_eq!(budget.used(), 0, "reservation released on unwind");
            assert_eq!(cache.state_for_test(), LiveDocsCacheState::Empty);
            let counts = capture_allocation_counts();
            assert_eq!(
                (
                    counts.optional_allocations,
                    counts.ordinary_allocations,
                    counts.finalizations
                ),
                (0, 0, 0)
            );
            // Poisoned Empty falls back locally without publishing.
            reset_allocation_counts();
            let (recovered, recovered_visits) = prepare_with(&cache, &budget, flags);
            let recovered = recovered.expect("healthy poisoned recovery");
            assert_eq!(recovered.as_slice(), flags);
            assert_eq!(recovered.live_count(), live_count);
            assert_eq!(recovered_visits, 9);
            assert_eq!(budget.used(), 0);
            assert_eq!(cache.state_for_test(), LiveDocsCacheState::Empty);
            let counts = capture_allocation_counts();
            assert_eq!(
                (
                    counts.optional_allocations,
                    counts.ordinary_allocations,
                    counts.finalizations
                ),
                (0, 1, 0)
            );
        }
    }

    // R09 — direct shared-cache allocation and finalization behavior.
    #[test]
    fn perf07c_r09_refusal_capacity_topup_and_unwind() {
        stream_rows(&P, 6);
        stream_rows(&P_M1, 3);

        // Reconciliation-only rows using real overcapacity vectors.
        for (label, limit) in [("topup", 0u64), ("refuse", 1u64)] {
            let mut flags = Vec::new();
            flags.try_reserve_exact(16).expect("reserve 16");
            flags.extend(P);
            let actual = flags.capacity();
            assert!(actual >= 16, "{label}: real overcapacity");
            let c = capacity_bytes::<bool>(actual).expect("capacity charge");
            assert!(c > 9, "{label}: actual capacity exceeds the allowance");
            let budget = MetadataBudget::new(c - limit);
            let mut meter = MetadataMeter::reserve(&budget, 9).expect("allowance");
            meter.charge_vec::<bool>(9).expect("charge");
            let used_before_finalize_bytes = budget.used();
            let candidate = finish_live_candidate(flags, 6, 9, Some(meter));
            let used_after_finalize_bytes = budget.used();
            if limit == 0 {
                let reservation = candidate.reservation.expect("exact top-up succeeds");
                assert_eq!(candidate.live_count, 6);
                assert_eq!(budget.used(), c, "{label}: retained actual capacity");
                drop(reservation);
                assert_eq!(budget.used(), 0);
            } else {
                assert!(candidate.reservation.is_none(), "{label}: top-up refused");
                assert_eq!(candidate.live_count, 6);
                assert_eq!(
                    candidate.flags,
                    P.to_vec(),
                    "{label}: intact vector retained"
                );
                assert_eq!(budget.used(), 0, "{label}: full refund");
            }
            let used_after_release_bytes = budget.used();
            eprintln!(
                "PERF07C_F1_R09_CAPACITY row={label} requested_capacity_slots=16 flag_count=9 actual_capacity_slots={actual} actual_capacity_bytes={c} allowance_bytes=9 budget_limit_bytes={} used_before_finalize_bytes={used_before_finalize_bytes} used_after_finalize_bytes={used_after_finalize_bytes} used_after_release_bytes={used_after_release_bytes}",
                budget.limit()
            );
        }

        // Impossible local capacity fails before consuming any element.
        {
            let cache = LiveDocsCache::new();
            let visits = Cell::new(0u64);
            reset_allocation_counts();
            let result = cache.prepare(false, |_| {
                let iterator = (0..usize::MAX).map(|_| {
                    visits.set(visits.get() + 1);
                    false
                });
                build_live_candidate(iterator, None, 4096)
            });
            match result {
                Err(SegmentError::LimitExceeded { limit, requested }) => {
                    assert_eq!(limit, 4096);
                    assert_eq!(requested, usize::MAX as u64);
                }
                other => panic!(
                    "expected typed allocation failure, got {}",
                    match other {
                        Ok(_) => "a successful candidate",
                        Err(_) => "an unexpected error",
                    }
                ),
            }
            assert_eq!(visits.get(), 0, "no element consumed");
            assert_eq!(cache.state_for_test(), LiveDocsCacheState::Empty);
            let counts = capture_allocation_counts();
            assert_eq!(
                (
                    counts.optional_allocations,
                    counts.ordinary_allocations,
                    counts.finalizations
                ),
                (0, 1, 0)
            );
        }
    }
}
