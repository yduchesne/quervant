//! Snapshot-bound lexical execution (PR 7, D07-03; Amendment 01).
//!
//! Evaluation is deliberately two-phase and materialized: snapshot-wide BM25
//! statistics are computed first (from **positive/scoring-eligible** leaves only),
//! then each segment is evaluated into a bounded per-segment doc-id/score map.
//! Results are merged by logical `DocumentKey` across segments. This is the simple,
//! correct v1 baseline; it does not claim streaming or WAND execution.
//!
//! Resource accounting is split into three independent contracts:
//!
//! * **Cumulative work / scanned occurrences** — monotonic for the whole request
//!   (`SearchWork`).
//! * **Per-segment logical candidate entries** — the peak concurrently
//!   materialized entries for the segment currently being evaluated
//!   (`CandidateBudget::segment_entries`), reset per segment.
//! * **Search-wide logical candidate bytes** — simultaneously retained global
//!   result bytes plus the current segment's temporary bytes.
//!
//! The byte figures are conservative logical accounting units, not process RSS.

use std::collections::{BTreeMap, BTreeSet};
#[cfg(test)]
use std::rc::Rc;

use crate::analysis::Cancellation;
use crate::analysis::limits::CANCELLATION_POLL_INTERVAL;
use crate::contract::document::DocumentKey;
use crate::contract::result::TopK;
use crate::contract::schema::PostingsDetail;
use crate::index::ReaderSnapshot;
use crate::segment::live_docs::LiveDocsView;
use crate::segment::{Occurrence, SegmentReader};

use super::error::{SearchError, SearchResult};
use super::expand::{Expansion, expand_query};
use super::limits::SearchLimits;
use super::phrase::{PhraseMatch, PhraseTermData, match_phrase};
use super::plan::{CompiledLeaf, CompiledNode, CompiledQuery, PhraseToken};
use super::score::{DeferredBm25, SnapshotLiveSummary, SnapshotStats, compute_stats};
use super::topk::TopKSelector;
use super::{SearchHit, SearchResponse};

// Conservative logical accounting units (bytes), including a tree/hash node
// overhead allowance. They are deterministic and overflow-checked.
const LIVE_SET_BYTES_PER_ENTRY: u64 = 48;
const SET_BYTES_PER_ENTRY: u64 = 48;
const TERM_POSTING_BYTES: u64 = 16;
const SCORED_MAP_BYTES_PER_ENTRY: u64 = 64;
const PHRASE_DOC_BYTES: u64 = 16;
const PHRASE_MATCH_BYTES: u64 = 64;
const PHRASE_MATCH_TERM_BYTES: u64 = 32;
const GLOBAL_ENTRY_OVERHEAD: u64 = 96;

// Bounded phrase-verification scratch accounting units. These cover the internal
// vectors in `phrase.rs` that are not retained output; the retained phrase-match
// output (`term_freqs`, matches) is covered by the caller's `PHRASE_MATCH*`
// reservation and is deliberately **not** charged a second time here.
// Visible to the sibling `phrase` module's bounded verification code.
pub(super) const PHRASE_SCRATCH_REF_BYTES: u64 = 16;
pub(super) const PHRASE_SCRATCH_DOC_BYTES: u64 = 16;
pub(super) const PHRASE_SCRATCH_OCC_SLICE_BYTES: u64 = 16;
#[allow(dead_code)]
const PHRASE_SCRATCH_FREQ_BYTES: u64 = 48;
// The retained-output unit must be at least the caller's phrase-match term unit.
const _: () = assert!(PHRASE_SCRATCH_FREQ_BYTES >= PHRASE_MATCH_TERM_BYTES);

fn phrase_occurrence_bytes() -> u64 {
    std::mem::size_of::<Occurrence>() as u64 + 32
}

/// Exact bytes for `entries` items of `bytes_each`, using checked arithmetic.
fn bytes_for_count(entries: u64, bytes_each: u64) -> SearchResult<u64> {
    entries
        .checked_mul(bytes_each)
        .ok_or(SearchError::ResourceLimit {
            limit: u64::MAX,
            requested: u64::MAX,
        })
}

/// Logical bytes charged for retaining one logical document key.
fn bytes_for_key(key: &DocumentKey) -> SearchResult<u64> {
    let len = u64::try_from(key.as_str().len()).map_err(|_| SearchError::ResourceLimit {
        limit: u64::MAX,
        requested: u64::MAX,
    })?;
    GLOBAL_ENTRY_OVERHEAD
        .checked_add(len)
        .ok_or(SearchError::ResourceLimit {
            limit: u64::MAX,
            requested: u64::MAX,
        })
}

/// A pair of live logical candidate reservations (entries and bytes).
///
/// These are metadata records only: each has exactly one owner and one
/// release/transfer site in the segment execution flow.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct Charges {
    entries: u64,
    bytes: u64,
}

impl Charges {
    const ZERO: Self = Self {
        entries: 0,
        bytes: 0,
    };

    fn add(self, entries: u64, bytes: u64) -> SearchResult<Self> {
        Ok(Self {
            entries: self
                .entries
                .checked_add(entries)
                .ok_or(SearchError::ResourceLimit {
                    limit: u64::MAX,
                    requested: u64::MAX,
                })?,
            bytes: self
                .bytes
                .checked_add(bytes)
                .ok_or(SearchError::ResourceLimit {
                    limit: u64::MAX,
                    requested: u64::MAX,
                })?,
        })
    }
}

/// A segment's matched keys and scores whose logical bytes have already been
/// transferred to global ownership. The caller must not reserve them again.
struct SegmentResults {
    entries: Vec<(DocumentKey, f64)>,
    reserved_bytes: u64,
}

use super::memory::MemoryCharge;
use super::work::MixedWorkMeter;

/// A checked deterministic work/candidate budget for one search.
///
/// In `Owned` mode it is the standalone lexical meter. In `Shared` mode it
/// forwards every charge to the single mixed-query meter; it owns no counter.
pub(crate) struct SearchWork<'a> {
    inner: SearchWorkInner<'a>,
}

enum SearchWorkInner<'a> {
    Owned {
        limit: u64,
        consumed: u64,
        next_poll: u64,
        scanned: u64,
        scanned_limit: u64,
        cancel: &'a dyn Cancellation,
    },
    Shared(&'a mut dyn super::work::WorkBudget),
}

impl<'a> SearchWork<'a> {
    /// Create a work budget that polls `cancel` at fixed intervals.
    pub(crate) fn new(limit: u64, cancel: &'a dyn Cancellation) -> Self {
        Self {
            inner: SearchWorkInner::Owned {
                limit,
                consumed: 0,
                next_poll: CANCELLATION_POLL_INTERVAL,
                scanned: 0,
                scanned_limit: u64::MAX,
                cancel,
            },
        }
    }

    /// Bind lexical execution to the shared mixed-query meter. The borrow must
    /// be scoped so it never overlaps a typed meter borrow.
    pub(crate) fn shared(work: &'a mut dyn super::work::WorkBudget) -> Self {
        Self {
            inner: SearchWorkInner::Shared(work),
        }
    }

    /// Bound cumulative scanned posting occurrences independently of total work.
    pub(crate) fn with_scanned_limit(mut self, limit: u64) -> Self {
        if let SearchWorkInner::Owned { scanned_limit, .. } = &mut self.inner {
            *scanned_limit = limit;
        }
        self
    }

    /// Poll cancellation explicitly (boundaries and no-match paths).
    pub(crate) fn check_cancelled(&self) -> SearchResult<()> {
        match &self.inner {
            SearchWorkInner::Shared(work) => work.check_cancelled(),
            SearchWorkInner::Owned { cancel, .. } => {
                if cancel.is_cancelled() {
                    Err(SearchError::Cancelled)
                } else {
                    Ok(())
                }
            }
        }
    }

    /// Work units still available under this budget.
    pub(crate) fn remaining(&self) -> u64 {
        match &self.inner {
            SearchWorkInner::Shared(work) => work.remaining(),
            SearchWorkInner::Owned {
                limit, consumed, ..
            } => limit.saturating_sub(*consumed),
        }
    }

    /// Charge deterministic work units and poll cancellation at fixed boundaries.
    pub(crate) fn charge(&mut self, units: u64) -> SearchResult<()> {
        match &mut self.inner {
            SearchWorkInner::Shared(work) => work.charge(units),
            SearchWorkInner::Owned {
                limit,
                consumed,
                next_poll,
                cancel,
                ..
            } => {
                *consumed = consumed
                    .checked_add(units)
                    .ok_or(SearchError::ResourceLimit {
                        limit: *limit,
                        requested: u64::MAX,
                    })?;
                if *consumed > *limit {
                    return Err(SearchError::ResourceLimit {
                        limit: *limit,
                        requested: *consumed,
                    });
                }
                if *consumed >= *next_poll {
                    *next_poll = consumed.saturating_add(CANCELLATION_POLL_INTERVAL);
                    if cancel.is_cancelled() {
                        return Err(SearchError::Cancelled);
                    }
                }
                Ok(())
            }
        }
    }

    /// Charge `freq` scanned occurrences (checked, one-over rejected) and the
    /// corresponding deterministic work (`1 + freq`).
    pub(crate) fn charge_scanned(&mut self, freq: u64) -> SearchResult<()> {
        match &mut self.inner {
            SearchWorkInner::Shared(work) => work.charge_scanned(freq),
            SearchWorkInner::Owned {
                scanned,
                scanned_limit,
                ..
            } => {
                *scanned = scanned
                    .checked_add(freq)
                    .ok_or(SearchError::ResourceLimit {
                        limit: *scanned_limit,
                        requested: u64::MAX,
                    })?;
                if *scanned > *scanned_limit {
                    return Err(SearchError::ResourceLimit {
                        limit: *scanned_limit,
                        requested: *scanned,
                    });
                }
                self.charge(freq.saturating_add(1))
            }
        }
    }
}

/// Logical per-segment and search-wide candidate byte accounting.
///
/// `segment_entries`/`segment_bytes` bound the **currently evaluated segment** and
/// reset between segments. `global_bytes` bounds simultaneously retained global
/// result map entries. `reserve_global` checks the combined total so a segment's
/// live temporaries and the global map cannot jointly exceed the byte budget.
pub(crate) struct CandidateBudget {
    max_segment_entries: u64,
    max_total_bytes: u64,
    global_bytes: u64,
    segment_entries: u64,
    segment_bytes: u64,
}

impl CandidateBudget {
    pub(crate) fn new(limits: &SearchLimits) -> Self {
        Self {
            max_segment_entries: limits.max_segment_candidate_entries(),
            max_total_bytes: limits.max_total_candidate_bytes(),
            global_bytes: 0,
            segment_entries: 0,
            segment_bytes: 0,
        }
    }

    fn begin_segment(&mut self) -> SearchResult<()> {
        if self.segment_entries != 0 || self.segment_bytes != 0 {
            return Err(SearchError::CorruptIndex {
                detail: "candidate ledger was not released before a new segment".to_owned(),
            });
        }
        Ok(())
    }

    /// PERF-07-F: a request-local accounting copy for the bounded strict primary
    /// phase.
    ///
    /// The copy keeps the exact configured limits and this entry's incoming
    /// `global_bytes = G_entry` (the already-retained global candidate bytes),
    /// and requires zero live segment reservations at entry. It models only the
    /// accepted primary-phase peak (`G_entry + leaf/matched/scored`); the actual
    /// request budget still funds the real `K+1` heap with zero segment counters,
    /// exactly as the accepted sequential executor did after segment release.
    ///
    /// This is deliberately narrow: it is not a general `Clone`, never copies a
    /// batch memory sink and never creates a second work meter.
    #[allow(dead_code)] // Consumed by the bounded strict evaluator in PERF-07-F.
    fn fork_for_bounded_segment_accounting(&self) -> SearchResult<Self> {
        if self.segment_entries != 0 || self.segment_bytes != 0 {
            return Err(SearchError::CorruptIndex {
                detail: "candidate ledger was not released before a new segment".to_owned(),
            });
        }
        Ok(Self {
            max_segment_entries: self.max_segment_entries,
            max_total_bytes: self.max_total_bytes,
            global_bytes: self.global_bytes,
            segment_entries: 0,
            segment_bytes: 0,
        })
    }

    /// Checked, non-mutating segment admission. Checks every addition and both
    /// local ceilings without changing any counter.
    #[allow(dead_code)] // Wired into the segment ledger in Phase C2.
    fn preflight_segment(&self, entries: u64, bytes: u64) -> SearchResult<()> {
        let new_entries =
            self.segment_entries
                .checked_add(entries)
                .ok_or(SearchError::ResourceLimit {
                    limit: self.max_segment_entries,
                    requested: u64::MAX,
                })?;
        let new_segment_bytes =
            self.segment_bytes
                .checked_add(bytes)
                .ok_or(SearchError::ResourceLimit {
                    limit: self.max_total_bytes,
                    requested: u64::MAX,
                })?;
        let new_total =
            self.global_bytes
                .checked_add(new_segment_bytes)
                .ok_or(SearchError::ResourceLimit {
                    limit: self.max_total_bytes,
                    requested: u64::MAX,
                })?;
        if new_entries > self.max_segment_entries {
            return Err(SearchError::ResourceLimit {
                limit: self.max_segment_entries,
                requested: new_entries,
            });
        }
        if new_total > self.max_total_bytes {
            return Err(SearchError::ResourceLimit {
                limit: self.max_total_bytes,
                requested: new_total,
            });
        }
        Ok(())
    }

    /// Infallible-after-preflight segment commit. Panics only on an internal
    /// contract breach (commit without a matching preflight).
    #[allow(dead_code)] // Wired into the segment ledger in Phase C2.
    fn commit_segment(&mut self, entries: u64, bytes: u64) {
        self.segment_entries = self
            .segment_entries
            .checked_add(entries)
            .expect("segment commit requires a prior preflight");
        self.segment_bytes = self
            .segment_bytes
            .checked_add(bytes)
            .expect("segment commit requires a prior preflight");
    }

    /// Atomically reserve segment entries/bytes. Neither counter changes if either
    /// bound would be exceeded or on arithmetic overflow.
    #[cfg(test)]
    fn reserve_segment(&mut self, entries: u64, bytes: u64) -> SearchResult<()> {
        self.preflight_segment(entries, bytes)?;
        self.commit_segment(entries, bytes);
        Ok(())
    }

    fn release_segment(&mut self, entries: u64, bytes: u64) -> SearchResult<()> {
        // Validate both subtractions into locals before mutating either field, so a
        // mixed-validity release cannot leave a half-updated segment.
        let new_entries =
            self.segment_entries
                .checked_sub(entries)
                .ok_or_else(|| SearchError::CorruptIndex {
                    detail: "candidate entry ledger underflow".to_owned(),
                })?;
        let new_bytes =
            self.segment_bytes
                .checked_sub(bytes)
                .ok_or_else(|| SearchError::CorruptIndex {
                    detail: "candidate byte ledger underflow".to_owned(),
                })?;
        self.segment_entries = new_entries;
        self.segment_bytes = new_bytes;
        Ok(())
    }

    /// PERF-07-F test-only: retained global candidate bytes.
    #[cfg(test)]
    pub(crate) fn global_bytes(&self) -> u64 {
        self.global_bytes
    }

    /// PERF-07-F test-only: the live per-segment entry balance.
    #[cfg(test)]
    pub(crate) fn segment_entries(&self) -> u64 {
        self.segment_entries
    }

    /// PERF-07-F test-only: the live per-segment byte balance.
    #[cfg(test)]
    pub(crate) fn segment_bytes(&self) -> u64 {
        self.segment_bytes
    }

    /// Checked, non-mutating global admission.
    pub(crate) fn preflight_global_bytes(&self, bytes: u64) -> SearchResult<()> {
        let new_global =
            self.global_bytes
                .checked_add(bytes)
                .ok_or(SearchError::ResourceLimit {
                    limit: self.max_total_bytes,
                    requested: u64::MAX,
                })?;
        let total =
            new_global
                .checked_add(self.segment_bytes)
                .ok_or(SearchError::ResourceLimit {
                    limit: self.max_total_bytes,
                    requested: u64::MAX,
                })?;
        if total > self.max_total_bytes {
            return Err(SearchError::ResourceLimit {
                limit: self.max_total_bytes,
                requested: total,
            });
        }
        Ok(())
    }

    /// Infallible-after-preflight global commit.
    pub(crate) fn commit_global_bytes(&mut self, bytes: u64) {
        self.global_bytes = self
            .global_bytes
            .checked_add(bytes)
            .expect("global commit requires a prior preflight");
    }

    /// Reserve global-only bytes (production: retained top-K candidates).
    ///
    /// The combined `global_bytes + segment_bytes` peak is checked so retained
    /// candidates and live segment scratch cannot jointly exceed the budget.
    #[cfg(test)]
    pub(crate) fn reserve_global_bytes(&mut self, bytes: u64) -> SearchResult<()> {
        self.preflight_global_bytes(bytes)?;
        self.commit_global_bytes(bytes);
        Ok(())
    }

    /// Release global-only bytes exactly once (e.g. on candidate eviction).
    /// Validate that `bytes` can be released from the global candidate ledger
    /// without mutating it.
    pub(crate) fn preflight_release_global_bytes(&self, bytes: u64) -> SearchResult<()> {
        self.global_bytes
            .checked_sub(bytes)
            .ok_or_else(|| SearchError::CorruptIndex {
                detail: "global candidate byte ledger underflow".to_owned(),
            })?;
        Ok(())
    }

    pub(crate) fn release_global_bytes(&mut self, bytes: u64) -> SearchResult<()> {
        self.preflight_release_global_bytes(bytes)?;
        self.global_bytes -= bytes;
        Ok(())
    }

    /// Reserve global-only bytes (test fixture for the combined segment/global
    /// byte invariant; production transfers with [`Self::transfer_segment_to_global`]).
    #[cfg(test)]
    fn reserve_global(&mut self, bytes: u64) -> SearchResult<()> {
        let new_global =
            self.global_bytes
                .checked_add(bytes)
                .ok_or(SearchError::ResourceLimit {
                    limit: self.max_total_bytes,
                    requested: u64::MAX,
                })?;
        let total =
            new_global
                .checked_add(self.segment_bytes)
                .ok_or(SearchError::ResourceLimit {
                    limit: self.max_total_bytes,
                    requested: u64::MAX,
                })?;
        if total > self.max_total_bytes {
            return Err(SearchError::ResourceLimit {
                limit: self.max_total_bytes,
                requested: total,
            });
        }
        self.global_bytes = new_global;
        Ok(())
    }

    /// Atomically move `entries`/`bytes` from segment to global ownership.
    ///
    /// The total (`segment_bytes + global_bytes`) is preserved. All checks run
    /// before any counter mutation, so a rejected transfer leaves every counter
    /// unchanged. Test-only: production transfers through the ledger transition.
    #[cfg(test)]
    fn transfer_segment_to_global(&mut self, entries: u64, bytes: u64) -> SearchResult<()> {
        if entries > self.segment_entries {
            return Err(SearchError::CorruptIndex {
                detail: "transfer entries exceed the live segment reservation".to_owned(),
            });
        }
        if bytes > self.segment_bytes {
            return Err(SearchError::CorruptIndex {
                detail: "transfer bytes exceed the live segment reservation".to_owned(),
            });
        }
        let new_global =
            self.global_bytes
                .checked_add(bytes)
                .ok_or(SearchError::ResourceLimit {
                    limit: self.max_total_bytes,
                    requested: u64::MAX,
                })?;
        let new_segment_bytes = self.segment_bytes - bytes;
        let total =
            new_global
                .checked_add(new_segment_bytes)
                .ok_or(SearchError::ResourceLimit {
                    limit: self.max_total_bytes,
                    requested: u64::MAX,
                })?;
        if total > self.max_total_bytes {
            return Err(SearchError::ResourceLimit {
                limit: self.max_total_bytes,
                requested: total,
            });
        }
        // All checks passed: commit atomically.
        self.segment_entries -= entries;
        self.segment_bytes = new_segment_bytes;
        self.global_bytes = new_global;
        Ok(())
    }

    fn end_segment(&self) -> SearchResult<()> {
        if self.segment_entries != 0 || self.segment_bytes != 0 {
            return Err(SearchError::CorruptIndex {
                detail: "candidate ledger was not zeroed at segment end".to_owned(),
            });
        }
        Ok(())
    }
}

/// A complete, checked snapshot of the segment ledger and its owning budget.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct LedgerState {
    global_bytes: u64,
    segment_entries: u64,
    segment_bytes: u64,
    outstanding_entries: u64,
    outstanding_bytes: u64,
}

/// RAII tracking of the outstanding segment reservations made during one segment.
///
/// Reservations are released explicitly as temporary collections are dropped and,
/// on any early return, by [`Drop`]. The ledger never owns a collection, so it can
/// be dropped independently of them.
struct SegmentCandidateLedger<'a> {
    budget: &'a mut CandidateBudget,
    outstanding_entries: u64,
    outstanding_bytes: u64,
}

impl<'a> SegmentCandidateLedger<'a> {
    fn new(budget: &'a mut CandidateBudget) -> SearchResult<Self> {
        budget.begin_segment()?;
        Ok(Self {
            budget,
            outstanding_entries: 0,
            outstanding_bytes: 0,
        })
    }

    fn snapshot(&self) -> LedgerState {
        LedgerState {
            global_bytes: self.budget.global_bytes,
            segment_entries: self.budget.segment_entries,
            segment_bytes: self.budget.segment_bytes,
            outstanding_entries: self.outstanding_entries,
            outstanding_bytes: self.outstanding_bytes,
        }
    }

    /// Commit a fully validated transition. Assignment only; cannot fail.
    fn commit(&mut self, next: LedgerState) {
        self.budget.global_bytes = next.global_bytes;
        self.budget.segment_entries = next.segment_entries;
        self.budget.segment_bytes = next.segment_bytes;
        self.outstanding_entries = next.outstanding_entries;
        self.outstanding_bytes = next.outstanding_bytes;
    }

    /// Single-ledger ownership contract: the ledger counters must equal the
    /// budget's segment counters before any transition.
    fn ensure_consistent(state: LedgerState) -> SearchResult<()> {
        if state.outstanding_entries != state.segment_entries
            || state.outstanding_bytes != state.segment_bytes
        {
            return Err(SearchError::CorruptIndex {
                detail: "segment ledger and candidate budget disagree".to_owned(),
            });
        }
        Ok(())
    }

    fn checked_reserve(&self, entries: u64, bytes: u64) -> SearchResult<LedgerState> {
        let state = self.snapshot();
        Self::ensure_consistent(state)?;
        let new_segment_entries =
            state
                .segment_entries
                .checked_add(entries)
                .ok_or(SearchError::ResourceLimit {
                    limit: self.budget.max_segment_entries,
                    requested: u64::MAX,
                })?;
        let new_segment_bytes =
            state
                .segment_bytes
                .checked_add(bytes)
                .ok_or(SearchError::ResourceLimit {
                    limit: self.budget.max_total_bytes,
                    requested: u64::MAX,
                })?;
        let new_outstanding_entries =
            state
                .outstanding_entries
                .checked_add(entries)
                .ok_or(SearchError::ResourceLimit {
                    limit: self.budget.max_segment_entries,
                    requested: u64::MAX,
                })?;
        let new_outstanding_bytes =
            state
                .outstanding_bytes
                .checked_add(bytes)
                .ok_or(SearchError::ResourceLimit {
                    limit: self.budget.max_total_bytes,
                    requested: u64::MAX,
                })?;
        if new_segment_entries > self.budget.max_segment_entries {
            return Err(SearchError::ResourceLimit {
                limit: self.budget.max_segment_entries,
                requested: new_segment_entries,
            });
        }
        let new_total = state.global_bytes.checked_add(new_segment_bytes).ok_or(
            SearchError::ResourceLimit {
                limit: self.budget.max_total_bytes,
                requested: u64::MAX,
            },
        )?;
        #[cfg(test)]
        perf07f_observation::record_primary_preflight_bytes(new_total);
        if new_total > self.budget.max_total_bytes {
            return Err(SearchError::ResourceLimit {
                limit: self.budget.max_total_bytes,
                requested: new_total,
            });
        }
        Ok(LedgerState {
            global_bytes: state.global_bytes,
            segment_entries: new_segment_entries,
            segment_bytes: new_segment_bytes,
            outstanding_entries: new_outstanding_entries,
            outstanding_bytes: new_outstanding_bytes,
        })
    }

    fn checked_release(&self, entries: u64, bytes: u64) -> SearchResult<LedgerState> {
        let state = self.snapshot();
        Self::ensure_consistent(state)?;
        if entries > state.segment_entries || entries > state.outstanding_entries {
            return Err(SearchError::CorruptIndex {
                detail: "candidate entry release underflow".to_owned(),
            });
        }
        if bytes > state.segment_bytes || bytes > state.outstanding_bytes {
            return Err(SearchError::CorruptIndex {
                detail: "candidate byte release underflow".to_owned(),
            });
        }
        Ok(LedgerState {
            global_bytes: state.global_bytes,
            segment_entries: state.segment_entries - entries,
            segment_bytes: state.segment_bytes - bytes,
            outstanding_entries: state.outstanding_entries - entries,
            outstanding_bytes: state.outstanding_bytes - bytes,
        })
    }

    fn checked_transfer(&self, entries: u64, bytes: u64) -> SearchResult<LedgerState> {
        let state = self.snapshot();
        Self::ensure_consistent(state)?;
        if entries > state.segment_entries || entries > state.outstanding_entries {
            return Err(SearchError::CorruptIndex {
                detail: "transfer entries exceed the live segment reservation".to_owned(),
            });
        }
        if bytes > state.segment_bytes || bytes > state.outstanding_bytes {
            return Err(SearchError::CorruptIndex {
                detail: "transfer bytes exceed the live segment reservation".to_owned(),
            });
        }
        let new_global =
            state
                .global_bytes
                .checked_add(bytes)
                .ok_or(SearchError::ResourceLimit {
                    limit: self.budget.max_total_bytes,
                    requested: u64::MAX,
                })?;
        let new_segment_bytes = state.segment_bytes - bytes;
        let total =
            new_global
                .checked_add(new_segment_bytes)
                .ok_or(SearchError::ResourceLimit {
                    limit: self.budget.max_total_bytes,
                    requested: u64::MAX,
                })?;
        if total > self.budget.max_total_bytes {
            return Err(SearchError::ResourceLimit {
                limit: self.budget.max_total_bytes,
                requested: total,
            });
        }
        Ok(LedgerState {
            global_bytes: new_global,
            segment_entries: state.segment_entries - entries,
            segment_bytes: new_segment_bytes,
            outstanding_entries: state.outstanding_entries - entries,
            outstanding_bytes: state.outstanding_bytes - bytes,
        })
    }

    /// All-or-nothing segment reservation (standalone/local only).
    fn reserve(&mut self, entries: u64, bytes: u64) -> SearchResult<()> {
        self.reserve_with_memory(entries, bytes, None)
    }

    /// All-or-nothing reservation with an ephemeral batch-memory sink: local
    /// preflight, batch preflight, batch commit, then the local commit.
    fn reserve_with_memory(
        &mut self,
        entries: u64,
        bytes: u64,
        mut memory: Option<&mut (dyn MemoryCharge + '_)>,
    ) -> SearchResult<()> {
        let next = self.checked_reserve(entries, bytes)?;
        if let Some(sink) = memory.as_deref_mut() {
            sink.preflight(bytes)
                .map_err(|error| error.to_search_error())?;
        }
        if let Some(sink) = memory {
            sink.commit(bytes)
                .map_err(|error| error.to_search_error())?;
        }
        self.commit(next);
        Ok(())
    }

    /// All-or-nothing segment release (standalone/local only).
    fn release(&mut self, entries: u64, bytes: u64) -> SearchResult<()> {
        self.release_with_memory(entries, bytes, None)
    }

    /// All-or-nothing release: validate both balances, release batch, commit local.
    fn release_with_memory(
        &mut self,
        entries: u64,
        bytes: u64,
        mut memory: Option<&mut (dyn MemoryCharge + '_)>,
    ) -> SearchResult<()> {
        let next = self.checked_release(entries, bytes)?;
        if let Some(sink) = memory.as_deref_mut() {
            sink.preflight_release(bytes)?;
        }
        if let Some(sink) = memory {
            sink.release(bytes)?;
        }
        self.commit(next);
        Ok(())
    }

    /// All-or-nothing transfer of outstanding segment ownership to global bytes.
    fn transfer_to_global(&mut self, entries: u64, bytes: u64) -> SearchResult<()> {
        let next = self.checked_transfer(entries, bytes)?;
        self.commit(next);
        Ok(())
    }

    /// Verify that every owned segment temporary was released or transferred, then
    /// close the segment. This is deliberately **not** a bulk release: leaving an
    /// outstanding reservation is an internal invariant failure.
    fn finish(&mut self) -> SearchResult<()> {
        if self.outstanding_entries != 0 || self.outstanding_bytes != 0 {
            return Err(SearchError::CorruptIndex {
                detail: "segment ledger still owns reservations at finish".to_owned(),
            });
        }
        self.budget.end_segment()
    }
}

impl Drop for SegmentCandidateLedger<'_> {
    fn drop(&mut self) {
        #[cfg(test)]
        let before = perf07f_ledger_witness::Snapshot {
            segment_entries: self.budget.segment_entries,
            segment_bytes: self.budget.segment_bytes,
            outstanding_entries: self.outstanding_entries,
            outstanding_bytes: self.outstanding_bytes,
            global_bytes: self.budget.global_bytes,
        };
        if self.outstanding_entries != 0 || self.outstanding_bytes != 0 {
            // Best-effort cleanup of outstanding segment charges. With the atomic
            // release a partial underflow cannot occur; a genuinely inconsistent
            // injected state is not silently repaired with fabricated counters.
            let _ = self
                .budget
                .release_segment(self.outstanding_entries, self.outstanding_bytes);
            self.outstanding_entries = 0;
            self.outstanding_bytes = 0;
        }
        #[cfg(test)]
        perf07f_ledger_witness::record(
            before,
            perf07f_ledger_witness::Snapshot {
                segment_entries: self.budget.segment_entries,
                segment_bytes: self.budget.segment_bytes,
                outstanding_entries: self.outstanding_entries,
                outstanding_bytes: self.outstanding_bytes,
                global_bytes: self.budget.global_bytes,
            },
        );
    }
}

/// A scoped owner for phrase-verification scratch reservations.
///
/// Wraps a segment ledger and tracks only the scratch charged by one
/// `match_phrase` invocation. The guard releases any outstanding scratch on drop;
/// it never owns the collections themselves, so callers must drop a collection
/// before releasing its charge (or rely on the guard being declared after the
/// scratch vectors, which makes Rust drop the vectors first).
pub(super) struct PhraseScratch<'l, 'b> {
    ledger: &'l mut SegmentCandidateLedger<'b>,
    charges: Charges,
}

impl<'l, 'b> PhraseScratch<'l, 'b> {
    fn new(ledger: &'l mut SegmentCandidateLedger<'b>) -> Self {
        Self {
            ledger,
            charges: Charges::ZERO,
        }
    }

    /// Reserve scratch for `entries` elements of `bytes_each`, committing local
    /// totals only after the ledger transition succeeds.
    pub(super) fn reserve(
        &mut self,
        entries: u64,
        bytes_each: u64,
        memory: Option<&mut (dyn MemoryCharge + '_)>,
    ) -> SearchResult<()> {
        let bytes = bytes_for_count(entries, bytes_each)?;
        let next = self.charges.add(entries, bytes)?;
        self.ledger.reserve_with_memory(entries, bytes, memory)?;
        self.charges = next;
        Ok(())
    }

    /// Release previously reserved scratch, validating local totals before the
    /// ledger transition.
    pub(super) fn release(
        &mut self,
        entries: u64,
        bytes_each: u64,
        memory: Option<&mut (dyn MemoryCharge + '_)>,
    ) -> SearchResult<()> {
        let bytes = bytes_for_count(entries, bytes_each)?;
        if entries > self.charges.entries || bytes > self.charges.bytes {
            return Err(SearchError::CorruptIndex {
                detail: "phrase scratch release underflow".to_owned(),
            });
        }
        self.ledger.release_with_memory(entries, bytes, memory)?;
        self.charges.entries -= entries;
        self.charges.bytes -= bytes;
        Ok(())
    }

    /// Test-only view of the currently outstanding scratch `(entries, bytes)`.
    #[cfg(test)]
    pub(super) fn test_charges(&self) -> (u64, u64) {
        (self.charges.entries, self.charges.bytes)
    }
}

impl Drop for PhraseScratch<'_, '_> {
    fn drop(&mut self) {
        if self.charges.entries != 0 || self.charges.bytes != 0 {
            let _ = self
                .ledger
                .release(self.charges.entries, self.charges.bytes);
            self.charges = Charges::ZERO;
        }
    }
}

/// Test-only scratch owner for direct `phrase.rs` unit tests.
#[cfg(test)]
pub(super) fn phrase_scratch_for_test() -> PhraseScratch<'static, 'static> {
    let limits = SearchLimits::default();
    let budget: &'static mut CandidateBudget = Box::leak(Box::new(CandidateBudget::new(&limits)));
    let ledger: &'static mut SegmentCandidateLedger<'static> = Box::leak(Box::new(
        SegmentCandidateLedger::new(budget).expect("fresh budget"),
    ));
    PhraseScratch::new(ledger)
}

/// Per-leaf postings for one segment.
pub(crate) enum LeafData {
    Term {
        field_id: u32,
        terms: Vec<TermPostings>,
    },
    /// True document-ID-only membership for a `Docs`-detail field.
    ///
    /// This representation physically cannot carry a frequency or an occurrence,
    /// so no downstream consumer can score from it or verify a phrase against it.
    DocsOnly {
        /// Leaf field identity, retained for representation symmetry with
        /// [`LeafData::Term`]. E's membership path needs no field lookup because
        /// the segment decoder already selected the payload family.
        ///
        /// `field_id` is never read, so it is explicitly marked as such: it is part
        /// of the frozen leaf-shape contract, not dead weight.
        #[allow(dead_code)]
        field_id: u32,
        terms: Vec<DocTermPostings>,
    },
    Phrase {
        field_id: u32,
        matches: Vec<PhraseMatch>,
    },
}

/// One term's document-ID-only membership for one segment.
pub(crate) struct DocTermPostings {
    /// Analyzed term identity, retained so a document-only leaf keeps the same
    /// term-keyed shape as [`TermPostings`] for equality/reuse tests. Membership
    /// only needs the document ids, so this field is deliberately unread in
    /// production.
    #[allow(dead_code)]
    term: String,
    /// Decoded document ids in strictly ascending order.
    ///
    /// The order comes from the document-only decoder, which rejects
    /// non-increasing deltas; this vector is never re-sorted.
    doc_ids: Vec<u64>,
}

pub(crate) struct TermPostings {
    term: String,
    /// Decoded `(doc_id, freq)` pairs in strictly ascending `doc_id` order.
    ///
    /// PR 15E-B1b relies on this invariant: [`LeafData::matches`] binary-searches
    /// this vector instead of scanning it. The order comes from
    /// `PostingsReader::next_with`, which rejects non-increasing doc-id deltas, and
    /// `build_leaf_data` pushes the decoded postings without reordering them. No
    /// other production constructor exists, so this vector must never be sorted or
    /// reordered after construction (that would only add work, not correctness).
    postings: Vec<(u64, u64)>,
}

impl LeafData {
    /// Whether this leaf matches one physical document.
    pub(crate) fn matches(&self, doc_id: u64) -> bool {
        match self {
            // Sorted-decoded postings (see [`TermPostings::postings`]) make each
            // term's membership a binary search: no copy, no extra index and no
            // re-sort per examined document. The outer `any` keeps the existing OR
            // semantics across the expanded terms of one leaf.
            Self::Term { terms, .. } => {
                #[cfg(test)]
                test_observation::record_term_membership_lookup();
                terms.iter().any(|term| {
                    term.postings
                        .binary_search_by_key(&doc_id, |(posting_doc_id, _)| *posting_doc_id)
                        .is_ok()
                })
            }
            // Document-only membership is a binary search over the same strictly
            // ascending decoded order.
            Self::DocsOnly { terms, .. } => terms
                .iter()
                .any(|term| term.doc_ids.binary_search(&doc_id).is_ok()),
            // Phrase membership is unchanged: phrase verification already produced
            // the matching doc ids, so a linear membership scan is retained.
            Self::Phrase { matches, .. } => matches.iter().any(|matched| matched.doc_id == doc_id),
        }
    }

    /// Upper bound on the number of docs this leaf can match.
    fn entry_upper_bound(&self) -> u64 {
        match self {
            Self::Term { terms, .. } => terms
                .iter()
                .map(|term| term.postings.len() as u64)
                .fold(0u64, |acc, value| acc.saturating_add(value)),
            Self::DocsOnly { terms, .. } => terms
                .iter()
                .map(|term| term.doc_ids.len() as u64)
                .fold(0u64, |acc, value| acc.saturating_add(value)),
            Self::Phrase { matches, .. } => matches.len() as u64,
        }
    }

    fn match_set(&self) -> BTreeSet<u64> {
        let mut set = BTreeSet::new();
        match self {
            Self::Term { terms, .. } => {
                for term in terms {
                    for (doc_id, _) in &term.postings {
                        set.insert(*doc_id);
                    }
                }
            }
            Self::DocsOnly { terms, .. } => {
                for term in terms {
                    for doc_id in &term.doc_ids {
                        set.insert(*doc_id);
                    }
                }
            }
            Self::Phrase { matches, .. } => {
                for matched in matches {
                    set.insert(matched.doc_id);
                }
            }
        }
        set
    }
}

/// A boolean intermediate set together with its live segment reservation.
struct ReservedSet {
    set: BTreeSet<u64>,
    entries: u64,
}

impl ReservedSet {
    fn release(self, ledger: &mut SegmentCandidateLedger<'_>) -> SearchResult<()> {
        // Drop the set before releasing its ledger reservation so the release is
        // observably tied to the storage death.
        let ReservedSet { set, entries } = self;
        drop(set);
        let bytes = bytes_for_count(entries, SET_BYTES_PER_ENTRY)?;
        ledger.release(entries, bytes)
    }
}

/// Bitmap positions inspected per cancellation poll while the postings-driven
/// path counts effective-live documents (PR 15E Phase 4).
const EXAMINATION_COUNT_CHUNK: usize = 4096;

/// Reuse the query-local, verified effective-live count for the unchanged
/// logical examination charge on the strict postings-driven path.
///
/// Poll exactly as the previous bitmap recount: once before processing,
/// once for each physical 4096-slot chunk, and once afterward. No bitmap
/// element is read here; `compute_stats` already counted the same immutable data.
fn effective_live_examination_count(
    live: &[bool],
    verified_live_count: u64,
    meter: &MixedWorkMeter<'_>,
) -> SearchResult<u64> {
    meter.check_cancelled()?;
    for _ in live.chunks(EXAMINATION_COUNT_CHUNK) {
        meter.check_cancelled()?;
    }
    meter.check_cancelled()?;
    Ok(verified_live_count)
}

/// Execute a compiled query against an immutable snapshot.
pub(crate) fn execute_search(
    snapshot: &ReaderSnapshot,
    compiled: &CompiledQuery,
    search_limits: &SearchLimits,
    top_k: TopK,
    cancel: &dyn Cancellation,
) -> SearchResult<SearchResponse> {
    let mut work = SearchWork::new(search_limits.max_total_work_units(), cancel)
        .with_scanned_limit(search_limits.max_scanned_posting_occurrences());
    work.check_cancelled()?;

    // Open every segment once for the whole search. The guarded readers hold a
    // bounded encoded-byte reservation and are released by RAII on any exit.
    let mut guards = Vec::new();
    guards
        .try_reserve_exact(snapshot.segment_count())
        .map_err(|_| SearchError::ResourceLimit {
            limit: search_limits.max_segment_candidate_entries(),
            requested: snapshot.segment_count() as u64,
        })?;
    for index in 0..snapshot.segment_count() {
        guards.push(snapshot.open_segment_reader(index)?);
    }
    let readers: Vec<&SegmentReader> = guards.iter().map(|guard| guard.reader()).collect();
    for reader in &readers {
        if reader.schema() != &compiled.codec {
            return Err(SearchError::CorruptIndex {
                detail: "segment schema/analyzer bindings do not match the supplied schema"
                    .to_owned(),
            });
        }
    }

    let mut live: Vec<LiveDocsView<'_>> = Vec::new();
    live.try_reserve_exact(readers.len())
        .map_err(|_| SearchError::ResourceLimit {
            limit: search_limits.max_segment_candidate_entries(),
            requested: readers.len() as u64,
        })?;
    for (index, guard) in guards.iter().enumerate() {
        live.push(snapshot.prepared_effective_live_docs(index, guard)?);
    }

    let expansion = expand_query(&readers, compiled, search_limits, &mut work, cancel)?;
    let stats = compute_stats(
        &readers,
        &live,
        &compiled.scoring_field_ids,
        expansion.positive_terms(),
        search_limits,
        &mut work,
        cancel,
    )?;

    let mut budget = CandidateBudget::new(search_limits);
    let mut global: BTreeMap<DocumentKey, f64> = BTreeMap::new();
    for (segment_index, reader) in readers.iter().enumerate() {
        work.check_cancelled()?;
        let batch = execute_segment(
            reader,
            compiled,
            &stats,
            &expansion,
            &live[segment_index],
            segment_index,
            &mut work,
            &mut budget,
            cancel,
        )?;
        // The batch bytes are already charged to `global_bytes`; moving keys into
        // the global map does not change the accounting and must not re-reserve.
        let SegmentResults {
            entries,
            reserved_bytes: _reserved_bytes,
        } = batch;
        for (key, score) in entries {
            work.check_cancelled()?;
            if global.contains_key(&key) {
                return Err(SearchError::CorruptIndex {
                    detail: format!(
                        "duplicate live document key across segments: {}",
                        key.as_str()
                    ),
                });
            }
            global.insert(key, score);
        }
    }

    let total_hits = global.len() as u64;
    let mut selector = TopKSelector::new(top_k.limit, search_limits.max_topk_heap_bytes())?;
    for (key, score) in global {
        selector.push(key, score)?;
    }
    let hits = selector
        .finish()
        .into_iter()
        .map(|(key, score)| SearchHit { key, score })
        .collect();
    Ok(SearchResponse {
        hits,
        total_hits,
        generation: snapshot.generation(),
        view_ordinal: snapshot.view_ordinal(),
    })
}

/// Evaluate and score one segment, returning its resolved logical keys and scores
/// whose byte reservation has already been transferred to global ownership.
///
/// All segment temporaries and their reservations are explicitly released inside
/// this function; the output batch reservation is transferred to `global_bytes`
/// before returning. `finish` only verifies that no segment reservation remains.
/// The caller must never re-reserve the batch bytes.
#[allow(clippy::too_many_arguments)]
fn execute_segment(
    reader: &SegmentReader,
    compiled: &CompiledQuery,
    stats: &SnapshotStats<'_>,
    expansion: &Expansion,
    live: &[bool],
    segment_index: usize,
    work: &mut SearchWork<'_>,
    budget: &mut CandidateBudget,
    cancel: &dyn Cancellation,
) -> SearchResult<SegmentResults> {
    let mut ledger = SegmentCandidateLedger::new(budget)?;
    let outcome = execute_segment_inner(
        reader,
        compiled,
        stats,
        expansion,
        live,
        segment_index,
        work,
        &mut ledger,
        cancel,
    );
    match outcome {
        Ok((results, charges)) => {
            // Transfer before closing the segment: the output batch is never
            // uncharged between segment and global ownership.
            ledger.transfer_to_global(charges.entries, charges.bytes)?;
            ledger.finish()?;
            Ok(SegmentResults {
                entries: results,
                reserved_bytes: charges.bytes,
            })
        }
        // The ledger's `Drop` releases every outstanding segment reservation.
        Err(error) => Err(error),
    }
}

#[allow(clippy::too_many_arguments)]
fn execute_segment_inner(
    reader: &SegmentReader,
    compiled: &CompiledQuery,
    stats: &SnapshotStats<'_>,
    expansion: &Expansion,
    live: &[bool],
    segment_index: usize,
    work: &mut SearchWork<'_>,
    ledger: &mut SegmentCandidateLedger<'_>,
    cancel: &dyn Cancellation,
) -> SearchResult<(Vec<(DocumentKey, f64)>, Charges)> {
    // 1. Live-document universe: charged, alive through `eval_node`.
    let live_count = live.iter().filter(|flag| **flag).count() as u64;
    let live_bytes = bytes_for_count(live_count, LIVE_SET_BYTES_PER_ENTRY)?;
    ledger.reserve(live_count, live_bytes)?;
    let live_set: BTreeSet<u64> = live
        .iter()
        .enumerate()
        .filter_map(|(index, flag)| flag.then_some(index as u64))
        .collect();

    // 2. Retained leaf postings/matches: charged, alive through `score_segment`.
    let (leaf_data, leaf_charges) = build_leaf_data(
        reader,
        &compiled.leaves,
        expansion,
        segment_index,
        live,
        work,
        ledger,
        None,
        cancel,
    )?;

    // 3. Boolean result set: charged until scoring consumes it.
    let matches = eval_node(&compiled.root, &leaf_data, &live_set, ledger, work)?;

    // `live_set`'s last use is `eval_node`; drop before releasing its charge.
    drop(live_set);
    ledger.release(live_count, live_bytes)?;

    // 4. Scored map: charged until doc-id-to-key conversion completes.
    let (scored, scored_charges) = score_segment(
        matches.set.iter(), // ONLY change from &matches.set
        &leaf_data,
        stats,
        segment_index,
        &compiled.positive_leaf_indices,
        ledger,
        None,
    )?;

    // `matches` and `leaf_data`'s last use is `score_segment`.
    matches.release(ledger)?;
    drop(leaf_data);
    ledger.release(leaf_charges.entries, leaf_charges.bytes)?;

    // 5. Output batch: segment-owned until `execute_segment` transfers it.
    let mut results: Vec<(DocumentKey, f64)> = Vec::new();
    results
        .try_reserve_exact(scored.len())
        .map_err(|_| SearchError::ResourceLimit {
            limit: u64::MAX,
            requested: u64::MAX,
        })?;
    let mut result_charges = Charges::ZERO;
    for (doc_id, score) in scored {
        work.check_cancelled()?;
        let key = reader.doc_key(doc_id)?;
        let bytes = bytes_for_key(&key)?;
        ledger.reserve(1, bytes)?;
        result_charges = result_charges.add(1, bytes)?;
        results.push((key, score));
    }
    // The scored map was consumed by the loop; release its charge now.
    ledger.release(scored_charges.entries, scored_charges.bytes)?;

    Ok((results, result_charges))
}

#[allow(clippy::too_many_arguments)]
// The instrumented decoder loops need the phase guard immediately *before* the
// real `next_with`, which `while let` cannot express.
#[allow(clippy::while_let_loop)]
fn build_leaf_data(
    reader: &SegmentReader,
    leaves: &[CompiledLeaf],
    expansion: &Expansion,
    segment_index: usize,
    live: &[bool],
    work: &mut SearchWork<'_>,
    ledger: &mut SegmentCandidateLedger<'_>,
    mut memory: Option<&mut (dyn MemoryCharge + '_)>,
    cancel: &dyn Cancellation,
) -> SearchResult<(Vec<LeafData>, Charges)> {
    #[cfg(test)]
    perf07f_observation::record_materialized_leaf_entry();
    let mut charges = Charges::ZERO;
    let mut data = Vec::new();
    data.try_reserve_exact(leaves.len())
        .map_err(|_| SearchError::ResourceLimit {
            limit: u64::MAX,
            requested: leaves.len() as u64,
        })?;
    for (leaf_index, leaf) in leaves.iter().enumerate() {
        work.check_cancelled()?;
        match leaf {
            CompiledLeaf::Term { field_id, terms } => {
                if reader
                    .schema()
                    .field(*field_id)
                    .is_some_and(|field| field.postings_detail == PostingsDetail::Docs)
                {
                    let mut collected: Vec<DocTermPostings> = Vec::new();
                    collected.try_reserve_exact(terms.len()).map_err(|_| {
                        SearchError::ResourceLimit {
                            limit: u64::MAX,
                            requested: terms.len() as u64,
                        }
                    })?;
                    for term in terms {
                        let mut doc_ids: Vec<u64> = Vec::new();
                        if let Some(mut postings) = reader.doc_ids(*field_id, term)? {
                            loop {
                                let next = {
                                    #[cfg(test)]
                                    let _phase = perf07f_phase::enter_next_decoder();
                                    postings.next_with(cancel)?
                                };
                                let Some(posting) = next else {
                                    break;
                                };
                                // One stored document-term presence record.
                                work.charge_scanned(1)?;
                                let is_live = *live
                                    .get(usize::try_from(posting.doc_id).unwrap_or(usize::MAX))
                                    .ok_or_else(|| SearchError::CorruptIndex {
                                        detail: "posting doc id is out of range".to_owned(),
                                    })?;
                                if is_live {
                                    ledger.reserve_with_memory(
                                        1,
                                        TERM_POSTING_BYTES,
                                        memory.as_deref_mut(),
                                    )?;
                                    charges = charges.add(1, TERM_POSTING_BYTES)?;
                                    doc_ids.try_reserve(1).map_err(|_| {
                                        SearchError::ResourceLimit {
                                            limit: u64::MAX,
                                            requested: u64::MAX,
                                        }
                                    })?;
                                    doc_ids.push(posting.doc_id);
                                }
                            }
                        }
                        collected.push(DocTermPostings {
                            term: term.clone(),
                            doc_ids,
                        });
                    }
                    data.push(LeafData::DocsOnly {
                        field_id: *field_id,
                        terms: collected,
                    });
                    continue;
                }
                let mut collected = Vec::new();
                for term in terms {
                    let mut postings_list = Vec::new();
                    if let Some(postings) = reader.postings(*field_id, term)? {
                        let mut postings = postings.into_doc_freq();
                        loop {
                            let next = {
                                #[cfg(test)]
                                let _phase = perf07f_phase::enter_next_decoder();
                                postings.next_with(cancel)?
                            };
                            let Some(posting) = next else {
                                break;
                            };
                            work.charge_scanned(posting.freq)?;
                            let is_live = *live
                                .get(usize::try_from(posting.doc_id).unwrap_or(usize::MAX))
                                .ok_or_else(|| SearchError::CorruptIndex {
                                    detail: "posting doc id is out of range".to_owned(),
                                })?;
                            if is_live {
                                ledger.reserve_with_memory(
                                    1,
                                    TERM_POSTING_BYTES,
                                    memory.as_deref_mut(),
                                )?;
                                charges = charges.add(1, TERM_POSTING_BYTES)?;
                                postings_list.push((posting.doc_id, posting.freq));
                            }
                        }
                    }
                    collected.push(TermPostings {
                        term: term.clone(),
                        postings: postings_list,
                    });
                }
                data.push(LeafData::Term {
                    field_id: *field_id,
                    terms: collected,
                });
            }
            CompiledLeaf::MultiTerm { field_id, .. } => {
                let terms = expansion
                    .terms_for(segment_index, leaf_index)
                    .ok_or_else(|| SearchError::CorruptIndex {
                        detail: "multi-term leaf was not expanded before execution".to_owned(),
                    })?;
                let entries = reader
                    .dictionary()
                    .and_then(|dictionary| dictionary.field(*field_id));
                if reader
                    .schema()
                    .field(*field_id)
                    .is_some_and(|field| field.postings_detail == PostingsDetail::Docs)
                {
                    let mut collected: Vec<DocTermPostings> = Vec::new();
                    collected.try_reserve_exact(terms.len()).map_err(|_| {
                        SearchError::ResourceLimit {
                            limit: u64::MAX,
                            requested: terms.len() as u64,
                        }
                    })?;
                    for term_id in terms {
                        let term = expansion.term(*term_id);
                        let entry =
                            entries.and_then(|entries| super::expand::lookup_entry(entries, term));
                        let mut doc_ids: Vec<u64> = Vec::new();
                        if let Some(entry) = entry {
                            let mut postings = reader.doc_ids_for_entry(entry)?;
                            while let Some(posting) = postings.next_with(cancel)? {
                                work.charge_scanned(1)?;
                                let is_live = *live
                                    .get(usize::try_from(posting.doc_id).unwrap_or(usize::MAX))
                                    .ok_or_else(|| SearchError::CorruptIndex {
                                        detail: "posting doc id is out of range".to_owned(),
                                    })?;
                                if is_live {
                                    ledger.reserve_with_memory(
                                        1,
                                        TERM_POSTING_BYTES,
                                        memory.as_deref_mut(),
                                    )?;
                                    charges = charges.add(1, TERM_POSTING_BYTES)?;
                                    doc_ids.try_reserve(1).map_err(|_| {
                                        SearchError::ResourceLimit {
                                            limit: u64::MAX,
                                            requested: u64::MAX,
                                        }
                                    })?;
                                    doc_ids.push(posting.doc_id);
                                }
                            }
                        }
                        collected.push(DocTermPostings {
                            term: term.to_owned(),
                            doc_ids,
                        });
                    }
                    data.push(LeafData::DocsOnly {
                        field_id: *field_id,
                        terms: collected,
                    });
                    continue;
                }
                let mut collected = Vec::new();
                collected.try_reserve_exact(terms.len()).map_err(|_| {
                    SearchError::ResourceLimit {
                        limit: u64::MAX,
                        requested: terms.len() as u64,
                    }
                })?;
                for term_id in terms {
                    let term = expansion.term(*term_id);
                    let entry =
                        entries.and_then(|entries| super::expand::lookup_entry(entries, term));
                    let mut postings_list = Vec::new();
                    if let Some(entry) = entry {
                        let mut postings = reader.postings_for_entry(entry)?.into_doc_freq();
                        while let Some(posting) = postings.next_with(cancel)? {
                            work.charge_scanned(posting.freq)?;
                            let is_live = *live
                                .get(usize::try_from(posting.doc_id).unwrap_or(usize::MAX))
                                .ok_or_else(|| SearchError::CorruptIndex {
                                    detail: "posting doc id is out of range".to_owned(),
                                })?;
                            if is_live {
                                ledger.reserve_with_memory(
                                    1,
                                    TERM_POSTING_BYTES,
                                    memory.as_deref_mut(),
                                )?;
                                charges = charges.add(1, TERM_POSTING_BYTES)?;
                                postings_list.push((posting.doc_id, posting.freq));
                            }
                        }
                    }
                    collected.push(TermPostings {
                        term: term.to_owned(),
                        postings: postings_list,
                    });
                }
                data.push(LeafData::Term {
                    field_id: *field_id,
                    terms: collected,
                });
            }
            CompiledLeaf::Phrase { field_id, tokens } => {
                let (matches, phrase_charges) = build_phrase(
                    reader,
                    *field_id,
                    tokens,
                    live,
                    work,
                    ledger,
                    memory.as_deref_mut(),
                    cancel,
                )?;
                charges = charges.add(phrase_charges.entries, phrase_charges.bytes)?;
                data.push(LeafData::Phrase {
                    field_id: *field_id,
                    matches,
                });
            }
        }
    }
    Ok((data, charges))
}

#[allow(clippy::too_many_arguments)]
fn build_phrase(
    reader: &SegmentReader,
    field_id: u32,
    tokens: &[PhraseToken],
    live: &[bool],
    work: &mut SearchWork<'_>,
    ledger: &mut SegmentCandidateLedger<'_>,
    mut memory: Option<&mut (dyn MemoryCharge + '_)>,
    cancel: &dyn Cancellation,
) -> SearchResult<(Vec<PhraseMatch>, Charges)> {
    if tokens.is_empty() {
        return Ok((Vec::new(), Charges::ZERO));
    }
    // Scratch postings are charged separately and released as soon as `distinct`
    // dies, before any sibling phrase leaf is processed.
    let mut scratch = Charges::ZERO;
    // Distinct term data in first-appearance order.
    let mut distinct: Vec<PhraseTermData> = Vec::new();
    let mut index_of: BTreeMap<&str, usize> = BTreeMap::new();
    for token in tokens {
        if index_of.contains_key(token.term.as_str()) {
            continue;
        }
        let index = distinct.len();
        index_of.insert(token.term.as_str(), index);
        let mut term_data = PhraseTermData {
            term: token.term.clone(),
            ..PhraseTermData::default()
        };
        if let Some(mut postings) = reader.postings(field_id, &token.term)? {
            if !postings.is_positional() {
                return Err(SearchError::CorruptIndex {
                    detail: "phrase requires positional postings".to_owned(),
                });
            }
            while let Some(posting) = postings.next_with(cancel)? {
                work.charge_scanned(posting.freq)?;
                let is_live = *live
                    .get(usize::try_from(posting.doc_id).unwrap_or(usize::MAX))
                    .ok_or_else(|| SearchError::CorruptIndex {
                        detail: "posting doc id is out of range".to_owned(),
                    })?;
                if !is_live {
                    continue;
                }
                ledger.reserve_with_memory(1, PHRASE_DOC_BYTES, memory.as_deref_mut())?;
                scratch = scratch.add(1, PHRASE_DOC_BYTES)?;
                term_data.docs.push(posting.doc_id);
                let occurrences = posting.occurrences.len() as u64;
                let occurrence_bytes = bytes_for_count(occurrences, phrase_occurrence_bytes())?;
                ledger.reserve_with_memory(occurrences, occurrence_bytes, memory.as_deref_mut())?;
                scratch = scratch.add(occurrences, occurrence_bytes)?;
                term_data
                    .occurrences
                    .insert(posting.doc_id, posting.occurrences);
            }
        }
        distinct.push(term_data);
    }
    // Worst-case match reservation: at most the smallest distinct term doc set,
    // each with at most `distinct.len()` constituent term frequencies.
    let candidate_upper = distinct
        .iter()
        .map(|data| data.docs.len() as u64)
        .min()
        .unwrap_or(0);
    let per_match_bytes = PHRASE_MATCH_BYTES
        .checked_add(
            PHRASE_MATCH_TERM_BYTES
                .checked_mul(distinct.len() as u64)
                .ok_or(SearchError::ResourceLimit {
                    limit: u64::MAX,
                    requested: u64::MAX,
                })?,
        )
        .ok_or(SearchError::ResourceLimit {
            limit: u64::MAX,
            requested: u64::MAX,
        })?;
    let upper_bytes = bytes_for_count(candidate_upper, per_match_bytes)?;
    ledger.reserve_with_memory(candidate_upper, upper_bytes, memory.as_deref_mut())?;

    let per_token: Vec<&PhraseTermData> = tokens
        .iter()
        .map(|token| {
            let index = index_of.get(token.term.as_str()).copied().unwrap_or(0);
            &distinct[index]
        })
        .collect();
    // Bounded phrase-verification scratch owns exactly the internal vectors; the
    // caller's worst-case match reservation below covers retained
    // `matches`/`term_freqs` and is not charged again.
    let matches = {
        let mut phrase_scratch = PhraseScratch::new(ledger);
        let result = match_phrase(
            tokens,
            &per_token,
            work,
            cancel,
            &mut phrase_scratch,
            memory.as_deref_mut(),
        );
        // Release all phrase scratch before returning; Drop is the safety net.
        drop(phrase_scratch);
        result?
    };

    // Release the unused portion of the worst-case match reservation; the actual
    // match bytes remain charged as part of `LeafData`.
    let actual_entries = matches.len() as u64;
    let mut actual_bytes = 0u64;
    for matched in &matches {
        let term_bytes = PHRASE_MATCH_TERM_BYTES
            .checked_mul(matched.term_freqs.len() as u64)
            .ok_or(SearchError::ResourceLimit {
                limit: u64::MAX,
                requested: u64::MAX,
            })?;
        actual_bytes = actual_bytes
            .checked_add(PHRASE_MATCH_BYTES)
            .and_then(|value| value.checked_add(term_bytes))
            .ok_or(SearchError::ResourceLimit {
                limit: u64::MAX,
                requested: u64::MAX,
            })?;
    }
    if candidate_upper > actual_entries || upper_bytes > actual_bytes {
        ledger.release_with_memory(
            candidate_upper - actual_entries,
            upper_bytes - actual_bytes,
            memory.as_deref_mut(),
        )?;
    }
    // End all borrows of `distinct`/`index_of`, then drop the scratch storage
    // before releasing its reservation.
    drop(per_token);
    drop(index_of);
    drop(distinct);
    ledger.release_with_memory(scratch.entries, scratch.bytes, memory)?;
    Ok((
        matches,
        Charges {
            entries: actual_entries,
            bytes: actual_bytes,
        },
    ))
}

fn eval_node(
    node: &CompiledNode,
    leaf_data: &[LeafData],
    live_set: &BTreeSet<u64>,
    ledger: &mut SegmentCandidateLedger<'_>,
    work: &mut SearchWork<'_>,
) -> SearchResult<ReservedSet> {
    match node {
        CompiledNode::MatchAll => {
            work.check_cancelled()?;
            let entries = live_set.len() as u64;
            ledger.reserve(entries, bytes_for_count(entries, SET_BYTES_PER_ENTRY)?)?;
            Ok(ReservedSet {
                set: live_set.clone(),
                entries,
            })
        }
        CompiledNode::Leaf(index) => {
            work.check_cancelled()?;
            let data = leaf_data
                .get(*index)
                .ok_or_else(|| SearchError::CorruptIndex {
                    detail: "compiled leaf index is out of range".to_owned(),
                })?;
            let upper = data.entry_upper_bound();
            ledger.reserve(upper, bytes_for_count(upper, SET_BYTES_PER_ENTRY)?)?;
            let set = data.match_set();
            let actual = set.len() as u64;
            if upper > actual {
                ledger.release(
                    upper - actual,
                    bytes_for_count(upper - actual, SET_BYTES_PER_ENTRY)?,
                )?;
            }
            Ok(ReservedSet {
                set,
                entries: actual,
            })
        }
        CompiledNode::And(children) => {
            let mut iter = children.iter();
            let Some(first) = iter.next() else {
                return Ok(ReservedSet {
                    set: BTreeSet::new(),
                    entries: 0,
                });
            };
            let mut accumulator = eval_node(first, leaf_data, live_set, ledger, work)?;
            for child in iter {
                work.check_cancelled()?;
                let next = eval_node(child, leaf_data, live_set, ledger, work)?;
                let upper = accumulator.entries.min(next.entries);
                ledger.reserve(upper, bytes_for_count(upper, SET_BYTES_PER_ENTRY)?)?;
                let set = intersection(&accumulator.set, &next.set);
                let actual = set.len() as u64;
                if upper > actual {
                    ledger.release(
                        upper - actual,
                        bytes_for_count(upper - actual, SET_BYTES_PER_ENTRY)?,
                    )?;
                }
                accumulator.release(ledger)?;
                next.release(ledger)?;
                accumulator = ReservedSet {
                    set,
                    entries: actual,
                };
                if accumulator.set.is_empty() {
                    break;
                }
            }
            Ok(accumulator)
        }
        CompiledNode::Or(children) => {
            let mut accumulator = ReservedSet {
                set: BTreeSet::new(),
                entries: 0,
            };
            for child in children {
                work.check_cancelled()?;
                let next = eval_node(child, leaf_data, live_set, ledger, work)?;
                let upper = next.entries;
                ledger.reserve(upper, bytes_for_count(upper, SET_BYTES_PER_ENTRY)?)?;
                let before = accumulator.set.len() as u64;
                let ReservedSet {
                    set: mut next_set,
                    entries: next_entries,
                } = next;
                accumulator.set.append(&mut next_set);
                let added = accumulator.set.len() as u64 - before;
                if upper > added {
                    ledger.release(
                        upper - added,
                        bytes_for_count(upper - added, SET_BYTES_PER_ENTRY)?,
                    )?;
                }
                ledger.release(
                    next_entries,
                    bytes_for_count(next_entries, SET_BYTES_PER_ENTRY)?,
                )?;
                accumulator.entries = accumulator.set.len() as u64;
            }
            Ok(accumulator)
        }
        CompiledNode::Not(inner) => {
            work.check_cancelled()?;
            let inner_set = eval_node(inner, leaf_data, live_set, ledger, work)?;
            let upper = live_set.len() as u64;
            ledger.reserve(upper, bytes_for_count(upper, SET_BYTES_PER_ENTRY)?)?;
            let complement: BTreeSet<u64> = live_set.difference(&inner_set.set).copied().collect();
            let actual = complement.len() as u64;
            if upper > actual {
                ledger.release(
                    upper - actual,
                    bytes_for_count(upper - actual, SET_BYTES_PER_ENTRY)?,
                )?;
            }
            inner_set.release(ledger)?;
            Ok(ReservedSet {
                set: complement,
                entries: actual,
            })
        }
    }
}

fn intersection(left: &BTreeSet<u64>, right: &BTreeSet<u64>) -> BTreeSet<u64> {
    if left.len() <= right.len() {
        left.iter()
            .filter(|value| right.contains(*value))
            .copied()
            .collect()
    } else {
        right
            .iter()
            .filter(|value| left.contains(*value))
            .copied()
            .collect()
    }
}

fn score_segment<'a>(
    matches: impl ExactSizeIterator<Item = &'a u64>,
    leaf_data: &[LeafData],
    stats: &SnapshotStats<'_>,
    segment_index: usize,
    positive: &BTreeSet<usize>,
    ledger: &mut SegmentCandidateLedger<'_>,
    memory: Option<&mut (dyn MemoryCharge + '_)>,
) -> SearchResult<(BTreeMap<u64, f64>, Charges)> {
    #[cfg(test)]
    test_observation::record_generic_scorer_call();
    let entries = matches.len() as u64;
    let bytes = bytes_for_count(entries, SCORED_MAP_BYTES_PER_ENTRY)?;
    ledger.reserve_with_memory(entries, bytes, memory)?;
    let charges = Charges { entries, bytes };
    let mut scores: BTreeMap<u64, f64> = matches.map(|doc| (*doc, 0.0)).collect();
    if scores.is_empty() {
        return Ok((scores, charges));
    }

    // A distinct `(field, term)` contributes **once per document**, even when
    // several positive leaves contain it (e.g. `Term(rust) OR Prefix(ru)`).
    // Term-like leaves own their terms over phrase leaves because their postings
    // cover every document that contains the term; if a term appears only in
    // phrase leaves the first one owns it.
    let mut owner: BTreeMap<(u32, &str), usize> = BTreeMap::new();
    for (index, leaf) in leaf_data.iter().enumerate() {
        if !positive.contains(&index) {
            continue;
        }
        if let LeafData::Term { field_id, terms } = leaf {
            for term in terms {
                owner
                    .entry((*field_id, term.term.as_str()))
                    .or_insert(index);
            }
        }
    }
    for (index, leaf) in leaf_data.iter().enumerate() {
        if !positive.contains(&index) {
            continue;
        }
        if let LeafData::Phrase { field_id, matches } = leaf {
            for phrase_match in matches {
                for (term, _) in &phrase_match.term_freqs {
                    owner.entry((*field_id, term.as_str())).or_insert(index);
                }
            }
        }
    }

    for (index, leaf) in leaf_data.iter().enumerate() {
        // Only scoring-eligible (positive/even-`Not`-parity) leaves contribute.
        if !positive.contains(&index) {
            continue;
        }
        match leaf {
            LeafData::Term { field_id, terms } => {
                let Some(field_stats) = stats.field(*field_id) else {
                    continue;
                };
                for term in terms {
                    if owner.get(&(*field_id, term.term.as_str())) != Some(&index) {
                        continue;
                    }
                    for (doc_id, freq) in &term.postings {
                        if let Some(current) = scores.get_mut(doc_id) {
                            let dl = field_stats.length(segment_index, *doc_id);
                            let contribution = field_stats.bm25_score(&term.term, *freq, dl)?;
                            *current += contribution;
                        }
                    }
                }
            }
            // Public preflight rejects every scored positive `Docs` leaf before any
            // segment is opened. This arm is a private invariant tripwire, never a
            // zero-scoring fallback.
            LeafData::DocsOnly { .. } => {
                return Err(SearchError::CorruptIndex {
                    detail: "document-only leaf reached scoring".to_owned(),
                });
            }
            LeafData::Phrase { field_id, matches } => {
                let Some(field_stats) = stats.field(*field_id) else {
                    continue;
                };
                for phrase_match in matches {
                    let Some(current) = scores.get_mut(&phrase_match.doc_id) else {
                        continue;
                    };
                    for (term, freq) in &phrase_match.term_freqs {
                        if owner.get(&(*field_id, term.as_str())) != Some(&index) {
                            continue;
                        }
                        let dl = field_stats.length(segment_index, phrase_match.doc_id);
                        let contribution = field_stats.bm25_score(term, *freq, dl)?;
                        *current += contribution;
                    }
                }
            }
        }
    }
    Ok((scores, charges))
}

/// Strict single-positive-term scorer: consume exact `(doc_id, freq)` candidates
/// collected after matching and logical admissions, and emit the final scores
/// directly (no full-M scored map and no second postings traversal).
#[allow(clippy::too_many_arguments)]
fn score_single_term_candidates(
    matches: &[(u64, u64)],
    field_id: u32,
    term: &str,
    stats: &SnapshotStats<'_>,
    segment_index: usize,
    positive: &BTreeSet<usize>,
    ledger: &mut SegmentCandidateLedger<'_>,
    memory: Option<&mut (dyn MemoryCharge + '_)>,
) -> SearchResult<(Vec<(u64, f64)>, Charges)> {
    #[cfg(test)]
    test_observation::record_single_term_scorer_call();

    // Preserve the old scored-map admission even without the physical map.
    let entries = matches.len() as u64;
    let bytes = bytes_for_count(entries, SCORED_MAP_BYTES_PER_ENTRY)?;
    ledger.reserve_with_memory(entries, bytes, memory)?;
    let charges = Charges { entries, bytes };

    // Direct final output: no scored BTreeMap, no second postings walk.
    let mut scored: Vec<(u64, f64)> = Vec::with_capacity(matches.len());
    let field_stats = if positive.contains(&0) {
        stats.field(field_id)
    } else {
        None
    };

    for &(doc_id, freq) in matches {
        let mut score = 0.0_f64;
        if let Some(field) = field_stats {
            let dl = field.length(segment_index, doc_id);
            let contribution = field.bm25_score(term, freq, dl)?;
            // Generic score_segment adds to an initially +0.0 map slot.
            score += contribution;
        }
        scored.push((doc_id, score));
    }
    Ok((scored, charges))
}

/// Move the already decoded and validated sole term's posting Vec into the
/// strict candidate owner. Call only after every matching callback completed.
fn take_strict_one_term_postings(
    leaf_data: &mut [LeafData],
    typed_examination: bool,
) -> SearchResult<Vec<(u64, u64)>> {
    match leaf_data {
        [LeafData::Term { terms, .. }] if terms.len() == 1 && !typed_examination => {
            #[cfg(test)]
            test_observation::record_postings_move();
            Ok(std::mem::take(&mut terms[0].postings))
        }
        _ => Err(SearchError::CorruptIndex {
            detail: "single-term postings eligibility mismatch".to_owned(),
        }),
    }
}

/// Record whether an eligible caller ever rejected a decoded posting.
/// Normally the B1 callback accepts all; only a rejection needs a copied Vec.
#[derive(Default)]
struct StrictTermMatchSelection {
    saw_rejection: bool,
    copied_matches: Vec<(u64, u64)>,
}

impl StrictTermMatchSelection {
    fn observe(&mut self, postings: &[(u64, u64)], index: usize, accepted: bool) {
        if !accepted {
            if !self.saw_rejection {
                // All positions before the first rejection were accepted.
                self.copied_matches.extend_from_slice(&postings[..index]);
                self.saw_rejection = true;
            }
        } else if self.saw_rejection {
            self.copied_matches.push(postings[index]);
        }
    }

    fn finish(
        self,
        leaf_data: &mut [LeafData],
        typed_examination: bool,
    ) -> SearchResult<Vec<(u64, u64)>> {
        if self.saw_rejection {
            #[cfg(test)]
            test_observation::record_postings_rejection_fallback();
            Ok(self.copied_matches)
        } else {
            take_strict_one_term_postings(leaf_data, typed_examination)
        }
    }
}

/// Test-only observation of membership callbacks.
///
/// This is deliberately thread-local and compiled only in test builds. It
/// proves early-stop behavior without adding a production counter or exposing a
/// test-only public API.
/// PERF-07-F test-only structural witnesses for bounded execution.
///
/// Deliberately thread-local and compiled only in test builds: there is no
/// production counter, runtime strategy flag, environment variable or tracing
/// hook. Every entry records actual work at the production site, so provisional
/// Top-K callback attempts can legitimately be positive while a failed request
/// reports zero completed segments and zero committed matches.
#[cfg(test)]
pub(crate) mod perf07f_observation {
    use std::cell::RefCell;

    /// The finite set of bounded-execution admission refusals.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub(crate) enum Refusal {
        /// The CountOnly request shape is not the approved single-term form.
        CountShape,
        /// The strict Top-K request still requires eager scoring.
        EagerScoring,
        /// The compact ordinal identity path is not usable for this segment.
        CompactIdentity,
        /// No `Ready` B3 key-identity directory for this segment.
        KeyIdentity,
        /// No certified positional postings proof for this field/term.
        PostingsProof,
    }

    /// One completed block's actual retained live contents.
    ///
    /// The variant distinguishes a true `Docs` block (ids only, never a
    /// placeholder frequency) from a genuine `(doc_id, frequency)` block.
    #[derive(Clone, Debug, PartialEq, Eq)]
    pub(crate) enum BlockRows {
        /// A true document-only block: ids in ascending physical order.
        Docs(Vec<u64>),
        /// A frequency/positional block: genuine decoded pairs.
        Pairs(Vec<(u64, u64)>),
    }

    impl BlockRows {
        /// Number of retained live rows.
        pub(crate) fn len(&self) -> usize {
            match self {
                Self::Docs(rows) => rows.len(),
                Self::Pairs(rows) => rows.len(),
            }
        }

        /// The document ids in retained order.
        pub(crate) fn doc_ids(&self) -> Vec<u64> {
            match self {
                Self::Docs(rows) => rows.clone(),
                Self::Pairs(rows) => rows.iter().map(|(doc_id, _)| *doc_id).collect(),
            }
        }

        /// The genuine pairs, or a panic for a Docs block.
        pub(crate) fn pairs(&self) -> &[(u64, u64)] {
            match self {
                Self::Docs(_) => panic!("a Docs block retains no frequency"),
                Self::Pairs(rows) => rows,
            }
        }
    }

    /// A collector event observed with its owner's physical document count.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub(crate) enum SegmentEvent {
        /// The real strict collector began processing this owner.
        CollectorEntered,
        /// The ordinal sort column was bound for this segment.
        ColumnBound,
        /// The bounded count producer was admitted for this segment.
        CountAdmitted,
        /// The bounded strict producer was admitted for this segment.
        TopKAdmitted,
        /// The segment's bounded phase completed.
        Completed,
        /// The authoritative key binder ran for this segment.
        BinderRan,
    }

    /// Actual progress of one entered strict collector, including failed owners.
    #[derive(Clone, Debug, Default, PartialEq, Eq)]
    pub(crate) struct SegmentProgress {
        pub(crate) physical_docs: u64,
        pub(crate) decoded_rows: u64,
        pub(crate) decoder_calls: u64,
        pub(crate) charged_scanned: u64,
        pub(crate) work_units: u64,
        pub(crate) terminal_eofs: u64,
        pub(crate) completed: bool,
        pub(crate) incoming_global_bytes: u64,
        pub(crate) blocks: Vec<(u64, u64)>,
        pub(crate) held_tail_physical: u64,
        pub(crate) held_tail_live: u64,
    }

    /// Observed bounded-execution work for the current thread.
    #[derive(Clone, Debug, Default, PartialEq, Eq)]
    pub(crate) struct Counts {
        /// CountOnly segments admitted to the bounded count producer.
        pub(crate) count_admissions: u64,
        /// Every CountOnly admission refusal, in order.
        pub(crate) count_refusals: Vec<Refusal>,
        /// Segments admitted to the bounded strict Top-K producer.
        pub(crate) topk_admissions: u64,
        /// Every strict Top-K admission refusal, in order.
        pub(crate) topk_refusals: Vec<Refusal>,
        /// Execution decoders created by a bounded producer.
        pub(crate) decoder_creations: u64,
        /// Real bounded `next_with(cancel)` invocations, one per loop evaluation.
        pub(crate) decoder_next_calls: u64,
        /// Successful physical posting rows decoded by a bounded producer.
        pub(crate) physical_rows: u64,
        /// Completed blocks as `(physical_rows, live_rows)`.
        pub(crate) blocks: Vec<(u64, u64)>,
        /// Actual retained live contents of each completed block, in order.
        pub(crate) block_contents: Vec<BlockRows>,
        /// The strict producer's nonempty final partial block, observed at EOF.
        pub(crate) held_tail: Option<BlockRows>,
        /// Physical rows in the observed held tail.
        pub(crate) held_tail_physical: u64,
        /// Optional `Ready` key-identity probe attempts.
        pub(crate) key_probe_attempts: u64,
        /// Optional prepared-certified-postings probe attempts.
        pub(crate) postings_probe_attempts: u64,
        /// Ordered collector events with the owner's physical document count.
        pub(crate) segment_events: Vec<(u64, SegmentEvent)>,
        /// Real per-owner collector progress, including returns before completion.
        pub(crate) segment_progress: Vec<SegmentProgress>,
        /// Combined byte totals presented to actual candidate preflights.
        pub(crate) candidate_preflight_bytes: Vec<u64>,
        /// Retained global bytes after actual successful candidate mutations.
        pub(crate) candidate_global_bytes: Vec<u64>,
        /// Combined bytes at actual primary ledger preflights.
        pub(crate) primary_preflight_bytes: Vec<u64>,
        /// Entries into the shared compact candidate handler on either route.
        pub(crate) shared_candidate_attempts: u64,
        /// Successful returns from that shared candidate handler.
        pub(crate) shared_candidate_callbacks: u64,
        /// Per-owner committed match counts as `(physical_docs, matches)`.
        pub(crate) completed_matches: Vec<(u64, u64)>,
        /// Whether the bounded producer saved a candidate-side error.
        pub(crate) candidate_error_saved: bool,
        /// Actual firings of the shared candidate-failure hook on either route.
        pub(crate) candidate_faults: u64,
        /// Largest initialized live prefix observed in one completed block.
        pub(crate) max_live_block_rows: u64,
        /// Largest initialized live prefix observed immediately after a push.
        pub(crate) max_live_prefix_rows: u64,
        /// Authoritative terminal `None` completions.
        pub(crate) terminal_eofs: u64,
        /// Full-block provisional candidate attempts.
        pub(crate) provisional_attempts: u64,
        /// Successful compact-callback returns from a full block.
        pub(crate) provisional_callbacks: u64,
        /// Successful compact-callback returns from the held partial tail.
        pub(crate) tail_callbacks: u64,
        /// Primary barrier completions (primary accounting fully unwound).
        pub(crate) primary_barriers: u64,
        /// Segments whose bounded primary phase completed successfully.
        pub(crate) completed_segments: u64,
        /// Effective-live matches committed to the outer collector.
        pub(crate) committed_matches: u64,
        /// Entries into the materialized leaf builder (`build_leaf_data`).
        pub(crate) materialized_leaf_entries: u64,
    }

    thread_local! {
        static COUNTS: RefCell<Counts> = RefCell::new(Counts::default());
        static FORCE_MATERIALIZED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
        static INJECT_CANDIDATE: std::cell::Cell<Option<u64>> =
            const { std::cell::Cell::new(None) };
    }

    /// The exact synthetic candidate failure used by the paired-fault schedule.
    ///
    /// Explicitly synthetic: it changes no bytes, proofs, budgets or cancellation
    /// behaviour and exists only in test builds.
    pub(crate) const INJECTED_CANDIDATE_DETAIL: &str = "INJECTED_PERF07F_CANDIDATE";

    /// Scoped arm that makes the shared compact candidate body fail at one doc id.
    pub(crate) struct CandidateFaultGuard {
        previous: Option<u64>,
    }

    impl CandidateFaultGuard {
        pub(crate) fn arm(doc_id: u64) -> Self {
            let previous = INJECT_CANDIDATE.with(|cell| cell.replace(Some(doc_id)));
            Self { previous }
        }
    }

    impl Drop for CandidateFaultGuard {
        fn drop(&mut self) {
            INJECT_CANDIDATE.with(|cell| cell.set(self.previous));
        }
    }

    /// Whether the synthetic candidate failure fires for this document.
    pub(crate) fn injected_candidate_error(doc_id: u64) -> bool {
        let fires = INJECT_CANDIDATE.with(|cell| cell.get() == Some(doc_id));
        if fires {
            update(|counts| counts.candidate_faults += 1);
        }
        fires
    }

    /// Scoped test-only control that disables only the new PERF-07-F producers.
    ///
    /// It never changes the request, the preparation, the demand or the scoring
    /// mode: the same request then runs through the accepted materialized
    /// executor, which is the differential control. It is not a production switch.
    pub(crate) struct ForceMaterializedGuard {
        previous: bool,
    }

    impl ForceMaterializedGuard {
        #[allow(dead_code)] // Consumed by the PERF-07-F differential bodies.
        pub(crate) fn arm() -> Self {
            let previous = FORCE_MATERIALIZED.with(|cell| cell.replace(true));
            Self { previous }
        }
    }

    impl Drop for ForceMaterializedGuard {
        fn drop(&mut self) {
            let previous = self.previous;
            FORCE_MATERIALIZED.with(|cell| cell.set(previous));
        }
    }

    /// Whether the scoped control currently disables the bounded producers.
    pub(crate) fn force_materialized_armed() -> bool {
        FORCE_MATERIALIZED.with(std::cell::Cell::get)
    }

    /// Reset every witness. Call only at an explicit test-arm boundary.
    #[allow(dead_code)] // Consumed by the PERF-07-F test bodies.
    pub(crate) fn reset() {
        COUNTS.with(|counts| *counts.borrow_mut() = Counts::default());
    }

    /// The current thread's observed work.
    #[allow(dead_code)] // Consumed by the PERF-07-F test bodies.
    pub(crate) fn snapshot() -> Counts {
        COUNTS.with(|counts| counts.borrow().clone())
    }

    fn update<F: FnOnce(&mut Counts)>(apply: F) {
        COUNTS.with(|counts| apply(&mut counts.borrow_mut()));
    }

    pub(crate) fn record_count_admission() {
        update(|counts| counts.count_admissions += 1);
    }

    pub(crate) fn record_count_refusal(reason: Refusal) {
        update(|counts| counts.count_refusals.push(reason));
    }

    pub(crate) fn record_topk_admission() {
        update(|counts| counts.topk_admissions += 1);
    }

    pub(crate) fn record_topk_refusal(reason: Refusal) {
        update(|counts| counts.topk_refusals.push(reason));
    }

    pub(crate) fn record_decoder_creation() {
        update(|counts| counts.decoder_creations += 1);
    }

    pub(crate) fn record_physical_row() {
        update(|counts| counts.physical_rows += 1);
    }

    pub(crate) fn record_live_prefix(len: usize) {
        update(|counts| counts.max_live_prefix_rows = counts.max_live_prefix_rows.max(len as u64));
    }

    pub(crate) fn record_decoder_next_call() {
        update(|counts| counts.decoder_next_calls += 1);
    }

    pub(crate) fn record_terminal_eof() {
        update(|counts| counts.terminal_eofs += 1);
    }

    pub(crate) fn record_block_with_contents(physical_rows: u64, live_rows: u64, rows: BlockRows) {
        debug_assert_eq!(rows.len() as u64, live_rows);
        update(|counts| {
            counts.blocks.push((physical_rows, live_rows));
            counts.block_contents.push(rows);
            counts.max_live_block_rows = counts.max_live_block_rows.max(live_rows);
        });
    }

    pub(crate) fn record_held_tail(physical_rows: u64, rows: BlockRows) {
        update(|counts| {
            counts.held_tail_physical = physical_rows;
            counts.held_tail = Some(rows);
        });
    }

    /// Begin a real owner without carrying the preceding owner's partial tail.
    pub(crate) fn reset_held_tail() {
        update(|counts| {
            counts.held_tail = None;
            counts.held_tail_physical = 0;
        });
    }

    pub(crate) fn record_key_probe_attempt() {
        update(|counts| counts.key_probe_attempts += 1);
    }

    pub(crate) fn record_postings_probe_attempt() {
        update(|counts| counts.postings_probe_attempts += 1);
    }

    pub(crate) fn record_segment_event(physical_docs: u64, event: SegmentEvent) {
        update(|counts| counts.segment_events.push((physical_docs, event)));
    }

    pub(crate) fn record_segment_progress(progress: SegmentProgress) {
        update(|counts| counts.segment_progress.push(progress));
    }

    pub(crate) fn record_candidate_preflight_bytes(bytes: u64) {
        update(|counts| counts.candidate_preflight_bytes.push(bytes));
    }

    pub(crate) fn record_candidate_global_bytes(bytes: u64) {
        update(|counts| counts.candidate_global_bytes.push(bytes));
    }

    pub(crate) fn record_primary_preflight_bytes(bytes: u64) {
        update(|counts| counts.primary_preflight_bytes.push(bytes));
    }

    pub(crate) fn record_shared_candidate_attempt() {
        update(|counts| counts.shared_candidate_attempts += 1);
    }

    pub(crate) fn record_shared_candidate_callback() {
        update(|counts| counts.shared_candidate_callbacks += 1);
    }

    impl Counts {
        /// Whether no candidate-side error was saved during the run.
        pub(crate) fn pending_error_free(&self) -> bool {
            !self.candidate_error_saved
        }
    }

    pub(crate) fn record_candidate_error_saved() {
        update(|counts| counts.candidate_error_saved = true);
    }

    pub(crate) fn record_completed_matches(physical_docs: u64, matches: u64) {
        update(|counts| counts.completed_matches.push((physical_docs, matches)));
    }

    pub(crate) fn record_provisional_attempt() {
        update(|counts| counts.provisional_attempts += 1);
    }

    pub(crate) fn record_provisional_callback() {
        update(|counts| counts.provisional_callbacks += 1);
    }

    pub(crate) fn record_tail_callback() {
        update(|counts| counts.tail_callbacks += 1);
    }

    pub(crate) fn record_primary_barrier() {
        update(|counts| counts.primary_barriers += 1);
    }

    pub(crate) fn record_completed_segment() {
        update(|counts| counts.completed_segments += 1);
    }

    pub(crate) fn record_committed_matches(matched: u64) {
        update(|counts| counts.committed_matches += matched);
    }

    pub(crate) fn record_materialized_leaf_entry() {
        update(|counts| counts.materialized_leaf_entries += 1);
    }
}

/// PERF-07-F test-only execution-phase witness.
///
/// A scoped, thread-local label set immediately around the real bounded decoder
/// call and the real authoritative binder call, so a tracing cancellation object
/// can record which phase each cancellation poll observed. Compiled only in test
/// builds; it adds no poll, hashing, read or allocation to production paths.
#[cfg(test)]
pub(crate) mod perf07f_phase {
    use std::cell::Cell;

    /// The phase a cancellation poll observed.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub(crate) enum Phase {
        /// Any site outside the two instrumented phases.
        Other,
        /// Inside the real bounded decoder call for `attempt` (1-based).
        Decoder(u64),
        /// Inside one of the two real authoritative binder polls.
        ReadyBinder,
    }

    thread_local! {
        static PHASE: Cell<Phase> = const { Cell::new(Phase::Other) };
        static ATTEMPTS: Cell<u64> = const { Cell::new(0) };
    }

    /// Restores the previous phase on drop, including during unwinding.
    pub(crate) struct Guard {
        previous: Phase,
    }

    impl Guard {
        pub(crate) fn enter(phase: Phase) -> Self {
            let previous = PHASE.with(|cell| cell.replace(phase));
            Self { previous }
        }
    }

    impl Drop for Guard {
        fn drop(&mut self) {
            let previous = self.previous;
            PHASE.with(|cell| cell.set(previous));
        }
    }

    /// Clear the phase and the decoder attempt counter for a new arm.
    pub(crate) fn reset() {
        PHASE.with(|cell| cell.set(Phase::Other));
        ATTEMPTS.with(|cell| cell.set(0));
    }

    /// The current phase.
    pub(crate) fn current() -> Phase {
        PHASE.with(Cell::get)
    }

    /// Enter the `Decoder` phase for the next real decoder call.
    pub(crate) fn enter_next_decoder() -> Guard {
        let attempt = ATTEMPTS.with(|cell| {
            let next = cell.get() + 1;
            cell.set(next);
            next
        });
        Guard::enter(Phase::Decoder(attempt))
    }
}

/// PERF-07-F test-only witness for the actual `SegmentCandidateLedger` drop.
///
/// Enabled per arm around the intended execution ledger. It records the exact
/// before/after balance snapshots without allocating during unwinding and
/// without changing any release arithmetic or error handling.
#[cfg(test)]
pub(crate) mod perf07f_ledger_witness {
    use std::cell::Cell;

    /// The five balances that prove a primary ledger was released.
    #[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
    pub(crate) struct Snapshot {
        pub(crate) segment_entries: u64,
        pub(crate) segment_bytes: u64,
        pub(crate) outstanding_entries: u64,
        pub(crate) outstanding_bytes: u64,
        pub(crate) global_bytes: u64,
    }

    /// Fixed capacity for per-segment receipts in one arm.
    pub(crate) const MAX_RECEIPTS: usize = 8;

    #[derive(Clone, Copy, Debug, Default)]
    struct State {
        enabled: bool,
        events: u64,
        before: Option<Snapshot>,
        after: Option<Snapshot>,
        /// Bounded per-drop receipts, so a multi-segment run keeps one per segment.
        receipts: [Option<(Snapshot, Snapshot)>; MAX_RECEIPTS],
        recorded: usize,
    }

    thread_local! {
        static STATE: Cell<State> = const { Cell::new(State {
            enabled: false,
            events: 0,
            before: None,
            after: None,
            receipts: [None; MAX_RECEIPTS],
            recorded: 0,
        }) };
    }

    /// Scoped arm that restores the entire prior witness state on drop.
    #[allow(dead_code)] // Consumed by the PERF-07-F cleanup-assertion bodies.
    pub(crate) struct Scope {
        previous: State,
    }

    impl Scope {
        #[allow(dead_code)] // Consumed by the PERF-07-F cleanup-assertion bodies.
        pub(crate) fn arm() -> Self {
            let previous = STATE.with(|cell| {
                let previous = cell.get();
                cell.set(State {
                    enabled: true,
                    ..State::default()
                });
                previous
            });
            Self { previous }
        }
    }

    impl Drop for Scope {
        fn drop(&mut self) {
            let previous = self.previous;
            STATE.with(|cell| cell.set(previous));
        }
    }

    /// Record one actual ledger-drop observation.
    pub(super) fn record(before: Snapshot, after: Snapshot) {
        STATE.with(|cell| {
            let mut state = cell.get();
            if !state.enabled {
                return;
            }
            state.events += 1;
            state.before = Some(before);
            state.after = Some(after);
            if state.recorded < MAX_RECEIPTS {
                state.receipts[state.recorded] = Some((before, after));
                state.recorded += 1;
            }
            cell.set(state);
        });
    }

    /// Observed ledger-drop events in this arm.
    #[allow(dead_code)] // Consumed by the PERF-07-F cleanup-assertion bodies.
    pub(crate) fn events() -> u64 {
        STATE.with(|cell| cell.get().events)
    }

    /// The last `(before, after)` snapshots, if any.
    /// The bounded per-drop receipts recorded in this arm, in order.
    #[allow(dead_code)] // Consumed by the PERF-07-F cleanup-assertion bodies.
    pub(crate) fn receipts() -> Vec<(Snapshot, Snapshot)> {
        STATE.with(|cell| {
            let state = cell.get();
            state.receipts[..state.recorded]
                .iter()
                .filter_map(|entry| *entry)
                .collect()
        })
    }

    #[allow(dead_code)] // Consumed by the PERF-07-F cleanup-assertion bodies.
    pub(crate) fn last() -> Option<(Snapshot, Snapshot)> {
        STATE.with(|cell| {
            let state = cell.get();
            Some((state.before?, state.after?))
        })
    }
}

#[cfg(test)]
pub(crate) mod test_observation {
    use std::cell::Cell;

    thread_local! {
        static CALLBACKS: Cell<usize> = const { Cell::new(0) };
        static PREDICATE_CALLS: Cell<usize> = const { Cell::new(0) };
        static TERM_MEMBERSHIP_LOOKUPS: Cell<usize> = const { Cell::new(0) };
        static GENERIC_SCORER_CALLS: Cell<usize> = const { Cell::new(0) };
        static SINGLE_TERM_SCORER_CALLS: Cell<usize> = const { Cell::new(0) };
        static POSTINGS_MOVES: Cell<usize> = const { Cell::new(0) };
        static POSTINGS_REJECTION_FALLBACKS: Cell<usize> = const { Cell::new(0) };
    }

    pub(crate) fn reset() {
        CALLBACKS.with(|value| value.set(0));
    }

    pub(crate) fn count() -> usize {
        CALLBACKS.with(Cell::get)
    }

    pub(crate) fn record() {
        CALLBACKS.with(|value| value.set(value.get() + 1));
    }

    /// PR 15E Phase 4 witness: how many times the membership predicate was
    /// invoked. Compiled out of production and benchmark builds.
    pub(crate) fn reset_predicate_calls() {
        PREDICATE_CALLS.with(|value| value.set(0));
    }

    pub(crate) fn predicate_calls() -> usize {
        PREDICATE_CALLS.with(Cell::get)
    }

    pub(crate) fn record_predicate_call() {
        PREDICATE_CALLS.with(|value| value.set(value.get() + 1));
    }

    /// PERF-05-B1 witness: how many times a positive lexical `Term` leaf performed
    /// its binary-search membership proof. Compiled out of production builds.
    pub(crate) fn reset_term_membership_lookups() {
        TERM_MEMBERSHIP_LOOKUPS.with(|value| value.set(0));
    }

    pub(crate) fn term_membership_lookups() -> usize {
        TERM_MEMBERSHIP_LOOKUPS.with(Cell::get)
    }

    pub(crate) fn record_term_membership_lookup() {
        TERM_MEMBERSHIP_LOOKUPS.with(|value| value.set(value.get() + 1));
    }

    /// PERF-05-B4 witness: which scorer the unified evaluator selected.
    pub(crate) fn reset_scorer_calls() {
        GENERIC_SCORER_CALLS.with(|v| v.set(0));
        SINGLE_TERM_SCORER_CALLS.with(|v| v.set(0));
    }

    pub(crate) fn generic_scorer_calls() -> usize {
        GENERIC_SCORER_CALLS.with(Cell::get)
    }

    pub(crate) fn single_term_scorer_calls() -> usize {
        SINGLE_TERM_SCORER_CALLS.with(Cell::get)
    }

    pub(crate) fn record_generic_scorer_call() {
        GENERIC_SCORER_CALLS.with(|v| v.set(v.get() + 1));
    }

    pub(crate) fn record_single_term_scorer_call() {
        SINGLE_TERM_SCORER_CALLS.with(|v| v.set(v.get() + 1));
    }

    /// PERF-05-B5 witness: strict-term ownership handoff path selection.
    pub(crate) fn reset_postings_handoff() {
        POSTINGS_MOVES.with(|v| v.set(0));
        POSTINGS_REJECTION_FALLBACKS.with(|v| v.set(0));
    }

    pub(crate) fn postings_moves() -> usize {
        POSTINGS_MOVES.with(Cell::get)
    }

    pub(crate) fn postings_rejection_fallbacks() -> usize {
        POSTINGS_REJECTION_FALLBACKS.with(Cell::get)
    }

    pub(crate) fn record_postings_move() {
        POSTINGS_MOVES.with(|v| v.set(v.get() + 1));
    }

    pub(crate) fn record_postings_rejection_fallback() {
        POSTINGS_REJECTION_FALLBACKS.with(|v| v.set(v.get() + 1));
    }
}

/// PERF-06-C2 test-only structural witnesses and one synthetic score-fault seam.
///
/// Deliberately thread-local and compiled out of every non-test build: no
/// production counter, no runtime strategy flag, no environment variable and no
/// `tracing` dependency. The score fault injector deliberately does **not** modify
/// [`super::score::FieldStats::bm25_score`]; it only proves the C2 error/heap
/// precedence structure and its evidence is labelled `INJECTED_C2_ONLY`.
#[cfg(test)]
pub(crate) mod c2_observation {
    use std::cell::Cell;

    thread_local! {
        static STRICT_EVALUATOR_CALLS: Cell<usize> = const { Cell::new(0) };
        static STRICT_MEMBERSHIP_OBSERVATIONS: Cell<usize> = const { Cell::new(0) };
        static CONVERTED_ROWS: Cell<usize> = const { Cell::new(0) };
        static CALLBACKS: Cell<usize> = const { Cell::new(0) };
        static INPLACE_POINTER: Cell<usize> = const { Cell::new(0) };
        static INPLACE_CAPACITY: Cell<usize> = const { Cell::new(0) };
        static INPLACE_PRESERVED: Cell<bool> = const { Cell::new(false) };
        static SCORE_FAILURE_DOC: Cell<Option<u64>> = const { Cell::new(None) };
    }

    pub(crate) fn reset() {
        STRICT_EVALUATOR_CALLS.with(|value| value.set(0));
        STRICT_MEMBERSHIP_OBSERVATIONS.with(|value| value.set(0));
        CONVERTED_ROWS.with(|value| value.set(0));
        CALLBACKS.with(|value| value.set(0));
        INPLACE_POINTER.with(|value| value.set(0));
        INPLACE_CAPACITY.with(|value| value.set(0));
        INPLACE_PRESERVED.with(|value| value.set(false));
        SCORE_FAILURE_DOC.with(|value| value.set(None));
    }

    pub(crate) fn strict_evaluator_calls() -> usize {
        STRICT_EVALUATOR_CALLS.with(Cell::get)
    }

    pub(crate) fn strict_membership_observations() -> usize {
        STRICT_MEMBERSHIP_OBSERVATIONS.with(Cell::get)
    }

    pub(crate) fn converted_rows() -> usize {
        CONVERTED_ROWS.with(Cell::get)
    }

    pub(crate) fn callbacks() -> usize {
        CALLBACKS.with(Cell::get)
    }

    /// Whether the sole decoded posting vector kept both its address and its
    /// capacity across the in-place frequency -> score-bits rewrite.
    pub(crate) fn inplace_preserved() -> bool {
        INPLACE_PRESERVED.with(Cell::get)
    }

    pub(crate) fn record_strict_evaluator_call() {
        STRICT_EVALUATOR_CALLS.with(|value| value.set(value.get() + 1));
    }

    pub(crate) fn record_strict_membership_observation() {
        STRICT_MEMBERSHIP_OBSERVATIONS.with(|value| value.set(value.get() + 1));
    }

    pub(crate) fn record_callback() {
        CALLBACKS.with(|value| value.set(value.get() + 1));
    }

    pub(crate) fn record_inplace_start(postings: &Vec<(u64, u64)>) {
        INPLACE_POINTER.with(|value| value.set(postings.as_ptr() as usize));
        INPLACE_CAPACITY.with(|value| value.set(postings.capacity()));
        INPLACE_PRESERVED.with(|value| value.set(false));
    }

    pub(crate) fn record_inplace_finish(postings: &Vec<(u64, u64)>) {
        CONVERTED_ROWS.with(|value| value.set(value.get() + postings.len()));
        let same_pointer = INPLACE_POINTER.with(Cell::get) == postings.as_ptr() as usize;
        let same_capacity = INPLACE_CAPACITY.with(Cell::get) == postings.capacity();
        INPLACE_PRESERVED.with(|value| value.set(same_pointer && same_capacity));
    }

    /// Whether the armed synthetic score fault targets this document.
    pub(crate) fn injected_score_failure(doc_id: u64) -> bool {
        SCORE_FAILURE_DOC.with(Cell::get) == Some(doc_id)
    }

    /// Whether the synthetic C2 score fault is armed at all, without resetting it.
    ///
    /// PERF-06-C3 uses this to force the eager C2 route so an armed synthetic
    /// fault still surfaces exactly at its accepted score checkpoint.
    pub(crate) fn score_failure_armed() -> bool {
        SCORE_FAILURE_DOC.with(Cell::get).is_some()
    }

    /// Thread-local RAII arm for the synthetic C2 score fault.
    pub(crate) struct ScoreFailureArm;

    impl ScoreFailureArm {
        pub(crate) fn arm(doc_id: u64) -> Self {
            SCORE_FAILURE_DOC.with(|value| value.set(Some(doc_id)));
            Self
        }
    }

    impl Drop for ScoreFailureArm {
        fn drop(&mut self) {
            SCORE_FAILURE_DOC.with(|value| value.set(None));
        }
    }
}

/// Control returned by a membership visitor callback.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum VisitControl {
    /// Continue traversing effective-live documents.
    Continue,
    /// Stop immediately without examining another document.
    Stop,
}

/// PERF-07-F: fixed number of physical posting rows in one bounded execution
/// block.
///
/// A block boundary is every 128 *physical* rows, even when some or all of them
/// are dead. Dead rows consume decode/work and the physical boundary but never a
/// live slot, a live count, a key lookup or a candidate.
pub(super) const BOUNDED_BLOCK_ROWS: usize = 128;

/// PERF-07-F: the fixed-capacity document-id accumulator used by an admitted
/// true-`Docs` traversal.
///
/// It retains at most [`BOUNDED_BLOCK_ROWS`] live rows and never acquires a
/// placeholder frequency. Unused slots stay zero-initialized and are never
/// exposed through [`Self::as_slice`].
pub(super) struct DocIdBlock {
    rows: [u64; BOUNDED_BLOCK_ROWS],
    len: usize,
}

impl DocIdBlock {
    fn new() -> Self {
        Self {
            rows: [0; BOUNDED_BLOCK_ROWS],
            len: 0,
        }
    }

    /// Append one live doc id. Callers never push past the fixed capacity.
    fn push(&mut self, doc_id: u64) {
        debug_assert!(self.len < BOUNDED_BLOCK_ROWS);
        self.rows[self.len] = doc_id;
        self.len += 1;
    }

    /// The initialized live prefix only.
    #[allow(dead_code)] // Cross-block inspection seam for the bounded tests.
    fn as_slice(&self) -> &[u64] {
        &self.rows[..self.len]
    }

    #[allow(dead_code)] // Cross-block inspection seam for the bounded tests.
    fn len(&self) -> usize {
        self.len
    }

    /// Release the retained live prefix at a completed physical block boundary.
    ///
    /// Block observation happens at the call site, where the actual contents are
    /// still available; this only clears the initialized prefix.
    fn finish_block(&mut self, physical_rows: usize) {
        let _ = physical_rows;
        self.len = 0;
    }
}

/// PERF-07-F: the fixed-capacity `(doc_id, frequency)` accumulator used by an
/// admitted frequency/positional traversal.
///
/// It stores only genuine decoded pairs; no placeholder, synthesized or
/// positional-derived frequency is ever invented.
pub(super) struct DocFreqBlock {
    rows: [crate::segment::postings::DocFreqPosting; BOUNDED_BLOCK_ROWS],
    len: usize,
}

impl DocFreqBlock {
    fn new() -> Self {
        Self {
            rows: [crate::segment::postings::DocFreqPosting { doc_id: 0, freq: 0 };
                BOUNDED_BLOCK_ROWS],
            len: 0,
        }
    }

    fn push(&mut self, posting: crate::segment::postings::DocFreqPosting) {
        debug_assert!(self.len < BOUNDED_BLOCK_ROWS);
        self.rows[self.len] = posting;
        self.len += 1;
    }

    pub(super) fn as_slice(&self) -> &[crate::segment::postings::DocFreqPosting] {
        &self.rows[..self.len]
    }

    #[allow(dead_code)] // Cross-block inspection seam for the bounded tests.
    fn len(&self) -> usize {
        self.len
    }

    fn finish_block(&mut self, physical_rows: usize) {
        let _ = physical_rows;
        self.len = 0;
    }
}

/// PERF-07-F: the private outcome of one bounded strict Top-K segment phase.
///
/// The held `tail` is the final partial physical block; it must not be processed
/// before the primary barrier (and the authoritative key binder) succeeded. The
/// struct is neither `Clone` nor `Copy`, so the sole array is moved exactly once.
pub(super) struct BoundedStrictOutcome {
    /// Exact matches excluded only from ranking by the caller’s ordered and
    /// unique physical-key proof. All of their primary accounting was applied.
    pub(super) skipped_candidates: u64,
    pub(super) matched_count: usize,
    pub(super) tail: DocFreqBlock,
    pub(super) pending_candidate_error: Option<SearchError>,
}

/// PERF-07-F: bounded CountOnly execution for an admitted single-term shape.
///
/// Every supported persisted postings family and detail is handled through the
/// existing readers: a true `Docs` field iterates the document-id cursor and any
/// frequency/positional field iterates the existing document/frequency cursor.
/// Exactly one execution traversal runs to authoritative terminal EOF, retaining
/// one fixed block of at most [`BOUNDED_BLOCK_ROWS`] live rows. No candidate
/// callback, key access, ordinal preparation, scorer, projection, matched tree or
/// scored tree is created, and no partial count is ever returned.
#[allow(clippy::too_many_arguments)]
// The `loop`/`let ... else` shape is required: the decoder-call observation must
// be recorded immediately *before* the real `next_with`, which `while let` cannot
// express.
#[allow(clippy::while_let_loop)]
pub(crate) fn count_single_term_bounded_with(
    reader: &SegmentReader,
    field_id: u32,
    term: &str,
    live: &[bool],
    budget: &mut CandidateBudget,
    meter: &mut MixedWorkMeter<'_>,
    cancel: &dyn Cancellation,
) -> SearchResult<u64> {
    #[cfg(test)]
    perf07f_observation::record_count_admission();
    let mut ledger = SegmentCandidateLedger::new(budget)?;
    // The original leaf-entry cancellation check, in the same position the
    // materialized leaf builder polls it (before the first decoder call).
    meter.check_cancelled()?;
    let mut charges = Charges::ZERO;
    // Only one representation is instantiated for this traversal.
    let docs_detail = reader
        .schema()
        .field(field_id)
        .is_some_and(|field| field.postings_detail == PostingsDetail::Docs);
    {
        let mut work = SearchWork::shared(meter);
        if docs_detail {
            let mut block = DocIdBlock::new();
            if let Some(mut postings) = reader.doc_ids(field_id, term)? {
                #[cfg(test)]
                perf07f_observation::record_decoder_creation();
                let mut physical_in_block = 0usize;
                loop {
                    #[cfg(test)]
                    perf07f_observation::record_decoder_next_call();
                    let next = {
                        #[cfg(test)]
                        let _phase = perf07f_phase::enter_next_decoder();
                        postings.next_with(cancel)?
                    };
                    let Some(posting) = next else {
                        // EOF is authoritative: the cursor performed terminal
                        // validation. A genuinely absent term reaches the other
                        // branch and records no EOF.
                        #[cfg(test)]
                        perf07f_observation::record_terminal_eof();
                        break;
                    };
                    #[cfg(test)]
                    perf07f_observation::record_physical_row();
                    // One stored document-term presence record.
                    work.charge_scanned(1)?;
                    let is_live = *live
                        .get(usize::try_from(posting.doc_id).unwrap_or(usize::MAX))
                        .ok_or_else(|| SearchError::CorruptIndex {
                            detail: "posting doc id is out of range".to_owned(),
                        })?;
                    if is_live {
                        ledger.reserve(1, TERM_POSTING_BYTES)?;
                        charges = charges.add(1, TERM_POSTING_BYTES)?;
                        block.push(posting.doc_id);
                        #[cfg(test)]
                        perf07f_observation::record_live_prefix(block.len());
                    }
                    physical_in_block += 1;
                    if physical_in_block == BOUNDED_BLOCK_ROWS {
                        #[cfg(test)]
                        perf07f_observation::record_block_with_contents(
                            physical_in_block as u64,
                            block.len() as u64,
                            perf07f_observation::BlockRows::Docs(block.as_slice().to_vec()),
                        );
                        block.finish_block(physical_in_block);
                        physical_in_block = 0;
                    }
                }
                if physical_in_block > 0 {
                    #[cfg(test)]
                    perf07f_observation::record_block_with_contents(
                        physical_in_block as u64,
                        block.len() as u64,
                        perf07f_observation::BlockRows::Docs(block.as_slice().to_vec()),
                    );
                    block.finish_block(physical_in_block);
                }
            }
        } else {
            let mut block = DocFreqBlock::new();
            if let Some(postings) = reader.postings(field_id, term)? {
                #[cfg(test)]
                perf07f_observation::record_decoder_creation();
                let mut postings = postings.into_doc_freq();
                let mut physical_in_block = 0usize;
                loop {
                    #[cfg(test)]
                    perf07f_observation::record_decoder_next_call();
                    let next = {
                        #[cfg(test)]
                        let _phase = perf07f_phase::enter_next_decoder();
                        postings.next_with(cancel)?
                    };
                    let Some(posting) = next else {
                        #[cfg(test)]
                        perf07f_observation::record_terminal_eof();
                        break;
                    };
                    #[cfg(test)]
                    perf07f_observation::record_physical_row();
                    work.charge_scanned(posting.freq)?;
                    let is_live = *live
                        .get(usize::try_from(posting.doc_id).unwrap_or(usize::MAX))
                        .ok_or_else(|| SearchError::CorruptIndex {
                            detail: "posting doc id is out of range".to_owned(),
                        })?;
                    if is_live {
                        ledger.reserve(1, TERM_POSTING_BYTES)?;
                        charges = charges.add(1, TERM_POSTING_BYTES)?;
                        block.push(posting);
                        #[cfg(test)]
                        perf07f_observation::record_live_prefix(block.len());
                    }
                    physical_in_block += 1;
                    if physical_in_block == BOUNDED_BLOCK_ROWS {
                        #[cfg(test)]
                        perf07f_observation::record_block_with_contents(
                            physical_in_block as u64,
                            block.len() as u64,
                            perf07f_observation::BlockRows::Pairs(
                                block
                                    .as_slice()
                                    .iter()
                                    .map(|row| (row.doc_id, row.freq))
                                    .collect(),
                            ),
                        );
                        block.finish_block(physical_in_block);
                        physical_in_block = 0;
                    }
                }
                if physical_in_block > 0 {
                    #[cfg(test)]
                    perf07f_observation::record_block_with_contents(
                        physical_in_block as u64,
                        block.len() as u64,
                        perf07f_observation::BlockRows::Pairs(
                            block
                                .as_slice()
                                .iter()
                                .map(|row| (row.doc_id, row.freq))
                                .collect(),
                        ),
                    );
                    block.finish_block(physical_in_block);
                }
            }
        }
    }
    // Preserve the accepted membership visitor's count-examination sequence
    // exactly: one cancellation poll and one lexical examination charge per
    // effective-live document, in ascending physical order.
    for flag in live {
        if *flag {
            meter.check_cancelled()?;
            meter.charge_lexical(1)?;
        }
    }
    // Release the logical leaf reservation, finish/check the ledger, return M.
    ledger.release(charges.entries, charges.bytes)?;
    ledger.finish()?;
    Ok(charges.entries)
}

/// Streaming, non-scoring lexical/typed membership visitor.
///
/// This mirrors the setup and accounting of [`evaluate_lexical_with`] but never
/// builds a matched set, never calls [`score_segment`] and never materializes a
/// scored result vector. The caller's `is_match` predicate performs the same
/// lexical/typed membership decision; on a true result `on_match` is invoked
/// immediately with the shared candidate budget so it can apply distinct-key
/// and resource accounting before traversal continues.
///
/// The callback receives the already-borrowed candidate budget because the
/// segment ledger owns it for the duration of the traversal. This preserves one
/// combined candidate budget and prevents a separate-budget cap bypass.
///
/// Traversal iterates `live` directly (PR 15E-B1, B1a) instead of materializing a
/// transient `BTreeSet<u64>` of live document ids. That set had no reader-visible
/// role: it carried neither ordering beyond the snapshot's ascending index order
/// nor any membership semantics, so it is not charged as retained memory
/// anywhere. Only physically retained collections (leaf postings/matches,
/// matched/scored maps, global candidates) remain reserved through the ledger.
#[allow(clippy::too_many_arguments)]
pub(crate) fn visit_lexical_membership_with<F, G>(
    reader: &SegmentReader,
    leaves: &[CompiledLeaf],
    expansion: &Expansion,
    segment_index: usize,
    live: &[bool],
    budget: &mut CandidateBudget,
    meter: &mut MixedWorkMeter<'_>,
    memory: &mut Option<&mut (dyn MemoryCharge + '_)>,
    typed_examination: bool,
    cancel: &dyn Cancellation,
    mut is_match: F,
    mut on_match: G,
) -> SearchResult<VisitControl>
where
    F: FnMut(
        u64,
        &[LeafData],
        &mut MixedWorkMeter<'_>,
        Option<&mut (dyn MemoryCharge + '_)>,
    ) -> SearchResult<bool>,
    G: FnMut(u64, &mut CandidateBudget) -> SearchResult<VisitControl>,
{
    let mut ledger = SegmentCandidateLedger::new(budget)?;
    let (leaf_data, leaf_charges) = {
        let mut work = SearchWork::shared(meter);
        build_leaf_data(
            reader,
            leaves,
            expansion,
            segment_index,
            live,
            &mut work,
            &mut ledger,
            memory.as_deref_mut(),
            cancel,
        )?
    };
    let mut control = VisitControl::Continue;
    // Ascending physical doc-id order, each effective-live document exactly once.
    for (index, flag) in live.iter().enumerate() {
        if !*flag {
            continue;
        }
        let doc_id = index as u64;
        meter.check_cancelled()?;
        if typed_examination {
            meter.charge_typed(1)?;
        } else {
            meter.charge_lexical(1)?;
        }
        let matched = is_match(doc_id, &leaf_data, meter, memory.as_deref_mut())?;
        #[cfg(test)]
        if matched {
            test_observation::record();
        }
        // The ledger owns the sole mutable borrow of the shared budget.
        // Reborrow it only for the callback so one combined cap is kept.
        if matched && on_match(doc_id, &mut *ledger.budget)? == VisitControl::Stop {
            control = VisitControl::Stop;
            break;
        }
    }
    drop(leaf_data);
    ledger.release_with_memory(
        leaf_charges.entries,
        leaf_charges.bytes,
        memory.as_deref_mut(),
    )?;
    Ok(control)
}

/// Reusable per-segment lexical evaluation seam for the unified executor.
///
/// Builds the existing per-leaf postings/phrase data over the effective-live
/// universe, evaluates the caller's combined predicate (`is_match`, which may
/// consult lexical leaf membership via [`LeafData::matches`] and typed leaves),
/// then scores the matched set with the existing positive-leaf [`score_segment`]
/// BM25 path. Negative-only lexical leaves never score. Returns `(doc_id, score)`
/// pairs in ascending doc order.
///
/// Traversal iterates `live` directly (PR 15E-B1, B1a) instead of materializing a
/// transient `BTreeSet<u64>` of live document ids; only retained collections are
/// charged (see [`visit_lexical_membership_with`]).
#[allow(clippy::too_many_arguments)]
pub(crate) fn evaluate_lexical_with<F>(
    reader: &SegmentReader,
    leaves: &[CompiledLeaf],
    expansion: &Expansion,
    stats: &SnapshotStats<'_>,
    positive: &BTreeSet<usize>,
    segment_index: usize,
    live: &[bool],
    budget: &mut CandidateBudget,
    meter: &mut MixedWorkMeter<'_>,
    memory: &mut Option<&mut (dyn MemoryCharge + '_)>,
    typed_examination: bool,
    postings_candidate_eligible: bool,
    cancel: &dyn Cancellation,
    is_match: F,
) -> SearchResult<Vec<(u64, f64)>>
where
    F: FnMut(
        u64,
        &[LeafData],
        &mut MixedWorkMeter<'_>,
        Option<&mut (dyn MemoryCharge + '_)>,
    ) -> SearchResult<bool>,
{
    evaluate_lexical_payload_with::<true, _>(
        reader,
        leaves,
        expansion,
        Some(stats),
        stats.live_summary(),
        positive,
        segment_index,
        live,
        budget,
        meter,
        memory,
        typed_examination,
        postings_candidate_eligible,
        cancel,
        is_match,
    )
}

/// No-score lexical evaluator: identical membership, validation and logical
/// admissions, but no BM25 preparation, scoring or score map.
#[allow(clippy::too_many_arguments)]
pub(crate) fn evaluate_lexical_unscored_with<F>(
    reader: &SegmentReader,
    leaves: &[CompiledLeaf],
    expansion: &Expansion,
    live_summary: &SnapshotLiveSummary,
    positive: &BTreeSet<usize>,
    segment_index: usize,
    live: &[bool],
    budget: &mut CandidateBudget,
    meter: &mut MixedWorkMeter<'_>,
    memory: &mut Option<&mut (dyn MemoryCharge + '_)>,
    typed_examination: bool,
    postings_candidate_eligible: bool,
    cancel: &dyn Cancellation,
    is_match: F,
) -> SearchResult<Vec<(u64, f64)>>
where
    F: FnMut(
        u64,
        &[LeafData],
        &mut MixedWorkMeter<'_>,
        Option<&mut (dyn MemoryCharge + '_)>,
    ) -> SearchResult<bool>,
{
    evaluate_lexical_payload_with::<false, _>(
        reader,
        leaves,
        expansion,
        None,
        live_summary,
        positive,
        segment_index,
        live,
        budget,
        meter,
        memory,
        typed_examination,
        postings_candidate_eligible,
        cancel,
        is_match,
    )
}

#[allow(clippy::too_many_arguments)]
fn evaluate_lexical_payload_with<const SCORES: bool, F>(
    reader: &SegmentReader,
    leaves: &[CompiledLeaf],
    expansion: &Expansion,
    stats: Option<&SnapshotStats<'_>>,
    live_summary: &SnapshotLiveSummary,
    positive: &BTreeSet<usize>,
    segment_index: usize,
    live: &[bool],
    budget: &mut CandidateBudget,
    meter: &mut MixedWorkMeter<'_>,
    memory: &mut Option<&mut (dyn MemoryCharge + '_)>,
    typed_examination: bool,
    postings_candidate_eligible: bool,
    cancel: &dyn Cancellation,
    mut is_match: F,
) -> SearchResult<Vec<(u64, f64)>>
where
    F: FnMut(
        u64,
        &[LeafData],
        &mut MixedWorkMeter<'_>,
        Option<&mut (dyn MemoryCharge + '_)>,
    ) -> SearchResult<bool>,
{
    let mut ledger = SegmentCandidateLedger::new(budget)?;
    // The shared-meter borrow is scoped to leaf construction only; the callback
    // below receives the meter directly, so no two mutable borrows overlap.
    let (mut leaf_data, leaf_charges) = {
        let mut work = SearchWork::shared(meter);
        build_leaf_data(
            reader,
            leaves,
            expansion,
            segment_index,
            live,
            &mut work,
            &mut ledger,
            memory.as_deref_mut(),
            cancel,
        )?
    };
    // Both enumerators visit each effective-live physical doc ID once and in
    // strictly ascending order. Keep the old logical SET_BYTES_PER_ENTRY charge.
    let mut matched: Vec<u64> = Vec::new();
    // Only the eligible one-term branch fills this ordered (doc_id, freq) buffer.
    // The generic `matched` Vec stays empty for that branch.
    let mut single_term_matched: Vec<(u64, u64)> = Vec::new();
    if postings_candidate_eligible {
        // Runtime guard (P4-AD-01 clause 6): only exactly one single-analyzed-term
        // leaf with one postings stream may take this branch. Any other shape is an
        // internal invariant mismatch, never a silent partial enumeration.
        let postings = match leaf_data.as_slice() {
            [LeafData::Term { terms, .. }] if terms.len() == 1 && !typed_examination => {
                &terms[0].postings
            }
            _ => {
                return Err(SearchError::CorruptIndex {
                    detail: "single-term postings eligibility mismatch".to_owned(),
                });
            }
        };
        // Preserve the legacy logical charge: one examination per effective-live
        // document, not one per candidate posting and not `postings.len()`.
        let verified_live_count =
            live_summary.verified_segment_live_count(segment_index, live.len())?;
        let live_count = effective_live_examination_count(live, verified_live_count, meter)?;
        if live_count > 0 {
            meter.charge_lexical(live_count)?;
        }
        meter.check_cancelled()?;
        // Candidate order is the decoder's strictly ascending, effective-live
        // filtered order: no copy, re-sort, extra set or index seek. Every
        // callback observes the complete original leaf data; the sole posting
        // allocation is moved only after the final callback returns.
        let mut selection = StrictTermMatchSelection::default();
        let mut last_accepted: Option<u64> = None;
        for (index, (doc_id, _freq)) in postings.iter().enumerate() {
            meter.check_cancelled()?;
            #[cfg(test)]
            test_observation::record_predicate_call();
            let accepted = is_match(*doc_id, &leaf_data, meter, memory.as_deref_mut())?;
            if accepted {
                debug_assert!(last_accepted.is_none_or(|last| last < *doc_id));
                last_accepted = Some(*doc_id);
            }
            selection.observe(postings, index, accepted);
        }
        // All callbacks finished while the full original leaf_data remained intact.
        single_term_matched = selection.finish(&mut leaf_data, typed_examination)?;
    } else {
        // Unmodified live-bitmap scan (fallback for every ineligible shape).
        // Ascending physical doc-id order, each effective-live document exactly once.
        for (index, flag) in live.iter().enumerate() {
            if !*flag {
                continue;
            }
            let doc_id = index as u64;
            // Poll cancellation once per examined document (in addition to the
            // interval poll inside `charge`).
            meter.check_cancelled()?;
            // Charge the per-document examination itself so zero-hit, MatchAll and
            // typed-only scans never bypass work accounting. Typed queries charge the
            // typed sub-counter; lexical/neutral scans charge total work only.
            if typed_examination {
                meter.charge_typed(1)?;
            } else {
                meter.charge_lexical(1)?;
            }
            #[cfg(test)]
            test_observation::record_predicate_call();
            if is_match(doc_id, &leaf_data, meter, memory.as_deref_mut())? {
                debug_assert!(matched.last().is_none_or(|last| *last < doc_id));
                matched.push(doc_id);
            }
        }
    }
    let matched_entries = if postings_candidate_eligible {
        single_term_matched.len() as u64
    } else {
        matched.len() as u64
    };
    let matched_bytes = bytes_for_count(matched_entries, SET_BYTES_PER_ENTRY)?;
    ledger.reserve_with_memory(matched_entries, matched_bytes, memory.as_deref_mut())?;

    let (scored_vec, scored_charges): (Vec<(u64, f64)>, Charges) = if SCORES {
        let stats = stats.ok_or_else(|| SearchError::CorruptIndex {
            detail: "missing scored statistics".to_owned(),
        })?;
        if postings_candidate_eligible {
            // Reconfirm only the already runtime-validated one-term shape.
            let (field_id, term) = match leaf_data.as_slice() {
                [LeafData::Term { field_id, terms }] if terms.len() == 1 && !typed_examination => {
                    (*field_id, terms[0].term.as_str())
                }
                _ => {
                    return Err(SearchError::CorruptIndex {
                        detail: "single-term postings eligibility mismatch".to_owned(),
                    });
                }
            };
            score_single_term_candidates(
                &single_term_matched,
                field_id,
                term,
                stats,
                segment_index,
                positive,
                &mut ledger,
                memory.as_deref_mut(),
            )?
        } else {
            // The existing scorer is unchanged for all other query shapes.
            let (scored, charges) = score_segment(
                matched.iter(),
                &leaf_data,
                stats,
                segment_index,
                positive,
                &mut ledger,
                memory.as_deref_mut(),
            )?;
            (scored.into_iter().collect(), charges)
        }
    } else {
        // Keep the full-M logical admission and the ascending carrier order, but
        // never call either scorer. This zero is an internal carrier only.
        let entries = matched_entries;
        let bytes = bytes_for_count(entries, SCORED_MAP_BYTES_PER_ENTRY)?;
        ledger.reserve_with_memory(entries, bytes, memory.as_deref_mut())?;
        let scored = if postings_candidate_eligible {
            single_term_matched
                .iter()
                .map(|(doc_id, _)| (*doc_id, 0.0))
                .collect()
        } else {
            matched.iter().map(|doc_id| (*doc_id, 0.0)).collect()
        };
        (scored, Charges { entries, bytes })
    };

    // Drop both buffers and decoded leaves before their logical reservations.
    drop(matched);
    drop(single_term_matched);
    drop(leaf_data);
    ledger.release_with_memory(matched_entries, matched_bytes, memory.as_deref_mut())?;
    ledger.release_with_memory(
        leaf_charges.entries,
        leaf_charges.bytes,
        memory.as_deref_mut(),
    )?;
    ledger.release_with_memory(
        scored_charges.entries,
        scored_charges.bytes,
        memory.as_deref_mut(),
    )?;
    Ok(scored_vec)
}

/// PERF-06-C2: the strict-term, in-place scored-posting executor.
///
/// Preconditions (checked again at runtime, fail-closed):
///
/// * `leaves` is exactly one [`CompiledLeaf::Term`] with exactly one analyzed
///   term, `positive == {0}`, and no typed examination is involved (C2 never
///   admits a typed leaf, so there is no argument for it).
/// * the caller already proved the request-wide C1 eligibility, the request-wide
///   B1 ordinal map is `Ready`, and the effective-live document frequency of that
///   single term exceeds `top_k + 1`.
///
/// Mechanism (see the C2 plan §4.2): the sole validated `(doc_id, freq)` posting
/// allocation produced by [`build_leaf_data`] is kept, every matched document is
/// scored eagerly with the unchanged [`super::score::FieldStats::bm25_score`], and its
/// frequency word is rewritten **in place** as `score.to_bits()`. Only after the
/// whole segment is scored, every logical reservation has been released in the
/// accepted order and `ledger.finish()` succeeded, the caller's callback receives
/// `(doc_id, f64::from_bits(bits))` for every matched document, in ascending
/// physical `doc_id` order. No second full-M scored vector, score array, second
/// postings reader or second BM25 implementation exists.
#[allow(clippy::too_many_arguments)]
fn visit_strict_term_payload_with<const SCORES: bool, const DEFERRED: bool, F>(
    reader: &SegmentReader,
    leaves: &[CompiledLeaf],
    expansion: &Expansion,
    stats: Option<&SnapshotStats<'_>>,
    live_summary: &SnapshotLiveSummary,
    positive: &BTreeSet<usize>,
    segment_index: usize,
    live: &[bool],
    budget: &mut CandidateBudget,
    meter: &mut MixedWorkMeter<'_>,
    cancel: &dyn Cancellation,
    certificate: Option<&DeferredBm25<'_, '_>>,
    mut on_payload: F,
) -> SearchResult<()>
where
    F: FnMut(u64, u64, usize, &mut CandidateBudget) -> SearchResult<()>,
{
    #[cfg(test)]
    c2_observation::record_strict_evaluator_call();

    let mut ledger = SegmentCandidateLedger::new(budget)?;
    // Standalone-only path: no batch memory sink (batch requests stay Legacy).
    let (mut leaf_data, leaf_charges) = {
        let mut work = SearchWork::shared(meter);
        build_leaf_data(
            reader,
            leaves,
            expansion,
            segment_index,
            live,
            &mut work,
            &mut ledger,
            None,
            cancel,
        )?
    };

    // Runtime guard: the statically eligible shape must still hold. Capture only
    // the field id; no `&str` borrow into `leaf_data` is retained across the
    // upcoming mutable `take_strict_one_term_postings` call.
    let field_id = match leaf_data.as_slice() {
        [LeafData::Term { field_id, terms }] if terms.len() == 1 => *field_id,
        _ => return Err(strict_term_shape_error()),
    };
    if positive.len() != 1 || !positive.contains(&0) {
        return Err(strict_term_shape_error());
    }

    // Accepted strict N examination charge: once per effective-live document, not
    // once per candidate posting. Same polls, same order as `evaluate_lexical_with`.
    let verified_live_count =
        live_summary.verified_segment_live_count(segment_index, live.len())?;
    let live_count = effective_live_examination_count(live, verified_live_count, meter)?;
    if live_count > 0 {
        meter.charge_lexical(live_count)?;
    }
    meter.check_cancelled()?;

    // Enumerate every decoded posting while the sole leaf allocation is still
    // intact. The root is exactly this term, so every decoded (already
    // effective-live filtered) posting is a true match: no membership relookup and
    // no typed/Boolean evaluation is performed. Cancellation is polled per
    // posting exactly as the accepted strict callback loop did.
    {
        let postings = match leaf_data.as_slice() {
            [LeafData::Term { terms, .. }] => terms[0].postings.as_slice(),
            _ => return Err(strict_term_shape_error()),
        };
        let mut last: Option<u64> = None;
        for (doc_id, _freq) in postings {
            meter.check_cancelled()?;
            debug_assert!(last.is_none_or(|previous| previous < *doc_id));
            last = Some(*doc_id);
            #[cfg(test)]
            c2_observation::record_strict_membership_observation();
        }
    }

    // Move the sole posting allocation out of the validated leaf data. The term
    // string stays owned by `leaf_data`, so it is borrowed only now.
    let mut scored_postings = take_strict_one_term_postings(&mut leaf_data, false)?;
    let term = match leaf_data.as_slice() {
        [LeafData::Term { field_id: f, terms }] if terms.len() == 1 && *f == field_id => {
            terms[0].term.as_str()
        }
        _ => return Err(strict_term_shape_error()),
    };

    // PERF-06-C3: the mode is a compile-time constant, so the certificate is
    // verified once against the already validated shape boundary, never per
    // document. A request-wide certificate rejection has already selected eager
    // C2, so a mismatch here is only private internal misuse.
    if DEFERRED {
        if !SCORES {
            return Err(strict_term_shape_error());
        }
        let stats = stats.ok_or_else(strict_term_shape_error)?;
        let cert = certificate.ok_or_else(strict_term_shape_error)?;
        let field = stats.field(field_id).ok_or_else(strict_term_shape_error)?;
        if !cert.matches(field, term) {
            return Err(strict_term_shape_error());
        }
    } else if certificate.is_some() {
        return Err(strict_term_shape_error());
    }

    let m = u64::try_from(scored_postings.len()).map_err(|_| SearchError::ResourceLimit {
        limit: u64::MAX,
        requested: u64::MAX,
    })?;
    // Accepted logical matched-set admission (no physical tree is created).
    let matched_bytes = bytes_for_count(m, SET_BYTES_PER_ENTRY)?;
    ledger.reserve_with_memory(m, matched_bytes, None)?;
    // Accepted logical scored-map admission, kept even though the physical map is
    // replaced by the in-place rewrite. Removing it would weaken a resource limit.
    let scored_bytes = bytes_for_count(m, SCORED_MAP_BYTES_PER_ENTRY)?;
    ledger.reserve_with_memory(m, scored_bytes, None)?;

    // Under the certified `DEFERRED` mode this phase is absent: the decoder already
    // proved every frequency positive, so the second word stays the raw integer
    // term frequency and only retained returned hits are scored after heap
    // selection. The eager statements below are the accepted C2 block verbatim.
    if SCORES && !DEFERRED {
        #[cfg(test)]
        c2_observation::record_inplace_start(&scored_postings);
        let stats = stats.ok_or_else(strict_term_shape_error)?;
        let field_stats = if positive.contains(&0) {
            stats.field(field_id)
        } else {
            None
        };
        // Eager, complete scoring of every matched document, including those that
        // will lose numeric Top-K. One deliberate `+0.0` accumulation per document
        // preserves the accepted float grouping and signed-zero behavior.
        for row in &mut scored_postings {
            let (doc_id, freq) = *row;
            #[cfg(test)]
            if c2_observation::injected_score_failure(doc_id) {
                return Err(SearchError::InvalidScore {
                    detail: "injected C2 score failure",
                });
            }
            let mut score = 0.0_f64;
            if let Some(field) = field_stats {
                let dl = field.length(segment_index, doc_id);
                let contribution = field.bm25_score(term, freq, dl)?;
                score += contribution;
            }
            row.1 = score.to_bits();
        }
        #[cfg(test)]
        c2_observation::record_inplace_finish(&scored_postings);
    }

    // The term borrow ends here; discard the now-empty leaf allocation and
    // release the logical charges in the accepted order.
    drop(leaf_data);
    ledger.release_with_memory(m, matched_bytes, None)?;
    ledger.release_with_memory(leaf_charges.entries, leaf_charges.bytes, None)?;
    ledger.release_with_memory(m, scored_bytes, None)?;
    ledger.finish()?;
    drop(ledger);

    let matched_count = usize::try_from(m).map_err(|_| SearchError::ResourceLimit {
        limit: u64::MAX,
        requested: u64::MAX,
    })?;
    for (doc_id, word) in &scored_postings {
        on_payload(*doc_id, *word, matched_count, budget)?;
        #[cfg(test)]
        c2_observation::record_callback();
    }
    Ok(())
}

/// PERF-07-F: bounded strict-term Top-K evaluator.
///
/// This is the ``primary'' phase of the already-selected strict ordinal route. It
/// ordinarily decodes the certified document/frequency cursor through terminal
/// EOF. A certified ordered prefix can reuse a previously verified tail.
/// One fixed block retains at most
/// [`BOUNDED_BLOCK_ROWS`] live pairs. Full physical blocks are handed to
/// `on_candidate` in ascending physical order as *tentative* candidates; a later
/// primary failure discards them with the request.
///
/// `DEFERRED` is the compile-time demand mode. `false` is the NoScores demand
/// (no scorer, no certificate); `true` is the certified DeferredBm25 demand. Eager
/// scoring never enters here.
///
/// Phase order is fixed and copied from [`visit_strict_term_payload_with`]: the
/// leaf-entry cancellation check, one decoder traversal, the runtime shape guard,
/// the original `N` examination charge, the `M` membership polls, the exact
/// certificate agreement, the matched/scored admissions, the release order
/// (matched, leaf, scored), ledger finish, then the `M -> usize` conversion. A
/// saved candidate error is returned only after the primary barrier.
///
/// The caller may prove that only the first `ranking_prefix` matches can
/// enter the heap. Independently require all-live membership and a fully
/// validated unit-frequency posting list before retiring a physical suffix.
/// An unavailable proof leaves the ordinary bounded traversal in place.
#[allow(clippy::too_many_arguments, clippy::while_let_loop)]
pub(crate) fn visit_strict_term_bounded_with<const DEFERRED: bool, F>(
    leaves: &[CompiledLeaf],
    field_id: u32,
    term: &str,
    mut cursor: crate::segment::postings::DocFreqPostingsReader<'_>,
    stats: Option<&SnapshotStats<'_>>,
    positive: &BTreeSet<usize>,
    segment_index: usize,
    live: &[bool],
    live_summary: &SnapshotLiveSummary,
    budget: &mut CandidateBudget,
    meter: &mut MixedWorkMeter<'_>,
    cancel: &dyn Cancellation,
    certificate: Option<&DeferredBm25<'_, '_>>,
    ranking_prefix: Option<usize>,
    on_candidate: &mut F,
) -> SearchResult<BoundedStrictOutcome>
where
    F: FnMut(u64, u64, &mut CandidateBudget) -> SearchResult<()>,
{
    #[cfg(test)]
    c2_observation::record_strict_evaluator_call();

    // The primary phase runs against a private accounting copy, so incoming
    // global candidate bytes stay reserved while the actual request budget funds
    // the real heap untouched until the collector's callback runs.
    let mut accounting = budget.fork_for_bounded_segment_accounting()?;
    let mut ledger = SegmentCandidateLedger::new(&mut accounting)?;
    // The original leaf-entry cancellation check, before the first decoder call.
    meter.check_cancelled()?;

    let mut charges = Charges::ZERO;
    let mut block = DocFreqBlock::new();
    let mut physical_in_block = 0usize;
    let mut pending_candidate_error: Option<SearchError> = None;
    let mut skipped_candidates = 0;
    // Refusing here is silent; the original checked summary read stays after
    // decoding. Cutting over at a real block boundary preserves tentative
    // callback timing, and decodes at most 127 postings beyond the ranking prefix.
    let early_end = ranking_prefix.and_then(|prefix| {
        let prefix = u64::try_from(prefix).ok()?;
        let count = cursor.certified_unit_frequency_count(live.len())?;
        let live_count = live_summary
            .verified_segment_live_count(segment_index, live.len())
            .ok()?;
        let width = BOUNDED_BLOCK_ROWS as u64;
        let decoded_prefix = prefix.checked_next_multiple_of(width)?;
        (prefix > 0 && live_count == u64::try_from(live.len()).ok()? && decoded_prefix < count)
            .then_some((prefix, decoded_prefix, count))
    });
    {
        let mut work = SearchWork::shared(meter);
        // The ordinary path requires fresh terminal EOF. Only the qualified
        // unit-frequency prefix may reuse a completed immutable EOF proof.
        loop {
            #[cfg(test)]
            perf07f_observation::record_decoder_next_call();
            let next = {
                #[cfg(test)]
                let _phase = perf07f_phase::enter_next_decoder();
                cursor.next_with(cancel)?
            };
            let Some(posting) = next else {
                // A genuinely absent term has no cursor at all, so this is the
                // only real EOF site.
                #[cfg(test)]
                perf07f_observation::record_terminal_eof();
                break;
            };
            #[cfg(test)]
            perf07f_observation::record_physical_row();
            // Actual decoded frequency, before any live decision.
            work.charge_scanned(posting.freq)?;
            let is_live = *live
                .get(usize::try_from(posting.doc_id).unwrap_or(usize::MAX))
                .ok_or_else(|| SearchError::CorruptIndex {
                    detail: "posting doc id is out of range".to_owned(),
                })?;
            if is_live {
                ledger.reserve(1, TERM_POSTING_BYTES)?;
                charges = charges.add(1, TERM_POSTING_BYTES)?;
                block.push(posting);
                #[cfg(test)]
                perf07f_observation::record_live_prefix(block.len());
            }
            physical_in_block += 1;
            if physical_in_block == BOUNDED_BLOCK_ROWS {
                #[cfg(test)]
                perf07f_observation::record_block_with_contents(
                    physical_in_block as u64,
                    block.len() as u64,
                    perf07f_observation::BlockRows::Pairs(
                        block
                            .as_slice()
                            .iter()
                            .map(|row| (row.doc_id, row.freq))
                            .collect(),
                    ),
                );
                // Full block: tentative candidates in ascending physical order.
                let cutoff =
                    early_end.filter(|&(_, decoded_prefix, _)| decoded_prefix == charges.entries);
                let ranked_rows = match cutoff {
                    Some((prefix, _, _)) => ((prefix - 1) % BOUNDED_BLOCK_ROWS as u64 + 1) as usize,
                    None => block.len(),
                };
                if pending_candidate_error.is_none() {
                    for row in &block.as_slice()[..ranked_rows] {
                        #[cfg(test)]
                        perf07f_observation::record_provisional_attempt();
                        match on_candidate(row.doc_id, row.freq, &mut *budget) {
                            Ok(()) => {
                                #[cfg(test)]
                                perf07f_observation::record_provisional_callback();
                            }
                            Err(error) => {
                                // Keep only the first candidate-side error and stop
                                // every later candidate operation.
                                pending_candidate_error = Some(error);
                                #[cfg(test)]
                                perf07f_observation::record_candidate_error_saved();
                                break;
                            }
                        }
                    }
                }
                block.finish_block(physical_in_block);
                physical_in_block = 0;
                if let Some((prefix, decoded_prefix, count)) = cutoff {
                    // The frozen owner proof includes positive frequencies,
                    // every doc-id bound, decode limits and successful EOF.
                    // Replay the permitted *logical* work in the very same
                    // order as each decoder boundary. Bulk charging would
                    // report different first-failure totals or poll ordering.
                    // The final iteration is the original EOF cancellation poll.
                    let mut remaining = count - decoded_prefix;
                    loop {
                        if cancel.is_cancelled() {
                            return Err(SearchError::Cancelled);
                        }
                        if remaining == 0 {
                            break;
                        }
                        work.charge_scanned(1)?;
                        ledger.reserve(1, TERM_POSTING_BYTES)?;
                        charges = charges.add(1, TERM_POSTING_BYTES)?;
                        remaining -= 1;
                    }
                    skipped_candidates = count - prefix;
                    break;
                }
            }
        }
        // The nonempty final partial block is observed but not cleared, moved or
        // processed here: the collector owns that after the primary barrier.
        #[cfg(test)]
        if physical_in_block > 0 {
            perf07f_observation::record_held_tail(
                physical_in_block as u64,
                perf07f_observation::BlockRows::Pairs(
                    block
                        .as_slice()
                        .iter()
                        .map(|row| (row.doc_id, row.freq))
                        .collect(),
                ),
            );
        }
    }

    // Runtime guard: the statically admitted compiled shape must still hold. Only
    // the compiled leaf structure is inspected; there is no second traversal.
    match leaves {
        [
            CompiledLeaf::Term {
                field_id: leaf_field,
                terms,
            },
        ] if terms.len() == 1 => {
            if *leaf_field != field_id || terms[0] != term {
                return Err(strict_term_shape_error());
            }
        }
        _ => return Err(strict_term_shape_error()),
    }
    if positive.len() != 1 || !positive.contains(&0) {
        return Err(strict_term_shape_error());
    }

    // The accepted strict `N` examination charge and its polls, unchanged.
    let verified_live_count =
        live_summary.verified_segment_live_count(segment_index, live.len())?;
    let live_count = effective_live_examination_count(live, verified_live_count, meter)?;
    if live_count > 0 {
        meter.charge_lexical(live_count)?;
    }
    meter.check_cancelled()?;

    // The accepted `M` membership cancellation polls: a scalar loop with no
    // posting/vector lookup, no second decoder and no second data traversal.
    let m = charges.entries;
    let mut polls = m;
    while polls > 0 {
        meter.check_cancelled()?;
        #[cfg(test)]
        c2_observation::record_strict_membership_observation();
        polls -= 1;
    }

    // The exact DeferredBm25 field/term agreement stays at the accepted point.
    if DEFERRED {
        let stats = stats.ok_or_else(strict_term_shape_error)?;
        let cert = certificate.ok_or_else(strict_term_shape_error)?;
        let field = stats.field(field_id).ok_or_else(strict_term_shape_error)?;
        if !cert.matches(field, term) {
            return Err(strict_term_shape_error());
        }
    } else if certificate.is_some() {
        return Err(strict_term_shape_error());
    }

    // Accepted logical matched-set and scored-map admissions.
    let matched_bytes = bytes_for_count(m, SET_BYTES_PER_ENTRY)?;
    ledger.reserve_with_memory(m, matched_bytes, None)?;
    let scored_bytes = bytes_for_count(m, SCORED_MAP_BYTES_PER_ENTRY)?;
    ledger.reserve_with_memory(m, scored_bytes, None)?;

    // Release in the accepted order: matched, leaf, scored.
    ledger.release_with_memory(m, matched_bytes, None)?;
    ledger.release_with_memory(charges.entries, charges.bytes, None)?;
    ledger.release_with_memory(m, scored_bytes, None)?;
    ledger.finish()?;
    drop(ledger);

    let matched_count = usize::try_from(m).map_err(|_| SearchError::ResourceLimit {
        limit: u64::MAX,
        requested: u64::MAX,
    })?;
    #[cfg(test)]
    perf07f_observation::record_primary_barrier();
    Ok(BoundedStrictOutcome {
        skipped_candidates,
        matched_count,
        tail: block,
        pending_candidate_error,
    })
}

/// PERF-06-C2: eager all-match scoring entry point (the accepted default).
///
/// This wrapper is byte-equivalent to the pre-C3 executor: it runs the shared
/// const-generic body in eager mode and hands the caller the decoded score as
/// `f64`. Every original C2 unit test and the production eager fallback call this.
#[allow(clippy::too_many_arguments)]
pub(crate) fn visit_strict_term_scored_with<F>(
    reader: &SegmentReader,
    leaves: &[CompiledLeaf],
    expansion: &Expansion,
    stats: &SnapshotStats<'_>,
    positive: &BTreeSet<usize>,
    segment_index: usize,
    live: &[bool],
    budget: &mut CandidateBudget,
    meter: &mut MixedWorkMeter<'_>,
    cancel: &dyn Cancellation,
    mut on_scored: F,
) -> SearchResult<()>
where
    F: FnMut(u64, f64, usize, &mut CandidateBudget) -> SearchResult<()>,
{
    visit_strict_term_payload_with::<true, false, _>(
        reader,
        leaves,
        expansion,
        Some(stats),
        stats.live_summary(),
        positive,
        segment_index,
        live,
        budget,
        meter,
        cancel,
        None,
        |doc_id, bits, matched_count, budget| {
            on_scored(doc_id, f64::from_bits(bits), matched_count, budget)
        },
    )
}

/// PERF-06-C3: certified deferred-scoring entry point.
///
/// Identical decoding, `N` examination, membership polling, logical admissions
/// and release order as [`visit_strict_term_scored_with`], but the raw positive
/// integer term frequency is handed to the callback instead of a score. The
/// caller holds a [`DeferredBm25`] certificate for this exact field/term.
#[allow(clippy::too_many_arguments)]
pub(crate) fn visit_strict_term_deferred_with<F>(
    reader: &SegmentReader,
    leaves: &[CompiledLeaf],
    expansion: &Expansion,
    stats: &SnapshotStats<'_>,
    positive: &BTreeSet<usize>,
    segment_index: usize,
    live: &[bool],
    budget: &mut CandidateBudget,
    meter: &mut MixedWorkMeter<'_>,
    cancel: &dyn Cancellation,
    certificate: &DeferredBm25<'_, '_>,
    mut on_candidate: F,
) -> SearchResult<()>
where
    F: FnMut(u64, std::num::NonZeroU64, usize, &mut CandidateBudget) -> SearchResult<()>,
{
    visit_strict_term_payload_with::<true, true, _>(
        reader,
        leaves,
        expansion,
        Some(stats),
        stats.live_summary(),
        positive,
        segment_index,
        live,
        budget,
        meter,
        cancel,
        Some(certificate),
        |doc_id, tf, matched_count, budget| {
            // Defensive only: the sole producer is the full decoder, which already
            // rejects a zero frequency before any callback.
            let tf = std::num::NonZeroU64::new(tf).ok_or(SearchError::Segment(
                crate::segment::SegmentError::ZeroFrequency { doc_id },
            ))?;
            on_candidate(doc_id, tf, matched_count, budget)
        },
    )
}

/// No-score strict-term entry point: identical decoding, validation, `N`
/// examination charge, logical admissions and release order, but neither eager
/// nor deferred scoring is reachable and the callback receives no score/tf.
#[allow(clippy::too_many_arguments)]
pub(crate) fn visit_strict_term_unscored_with<F>(
    reader: &SegmentReader,
    leaves: &[CompiledLeaf],
    expansion: &Expansion,
    live_summary: &SnapshotLiveSummary,
    positive: &BTreeSet<usize>,
    segment_index: usize,
    live: &[bool],
    budget: &mut CandidateBudget,
    meter: &mut MixedWorkMeter<'_>,
    cancel: &dyn Cancellation,
    mut on_payload: F,
) -> SearchResult<()>
where
    F: FnMut(u64, usize, &mut CandidateBudget) -> SearchResult<()>,
{
    visit_strict_term_payload_with::<false, false, _>(
        reader,
        leaves,
        expansion,
        None,
        live_summary,
        positive,
        segment_index,
        live,
        budget,
        meter,
        cancel,
        None,
        |doc_id, _word, matched_count, budget| on_payload(doc_id, matched_count, budget),
    )
}

/// The established C2 runtime-shape failure. Never a fallback and never a panic.
fn strict_term_shape_error() -> SearchError {
    SearchError::CorruptIndex {
        detail: "single-term postings eligibility mismatch".to_owned(),
    }
}

/// PERF-06-C2 crate-level adversarial tests for the in-place evaluator.
///
/// These are the only tests that exercise the evaluator directly, which is what
/// makes two things provable that the public search path cannot express:
///
/// * a runtime shape disagreement returns the established typed corruption
///   instead of a panic or a silent fallback, and
/// * a checksum-valid segment container rebuilt with a corrupted `POSTINGS` or
///   `DOC_KEYS` body proves that the *whole* posting stream is validated before
///   any candidate callback and that a late scoring failure precedes every key
///   resolution (the synthetic fault is labelled `INJECTED_C2_ONLY`).
#[cfg(test)]
mod c2_physical_tests {
    use super::*;
    // PERF-07-C: historical Rc-based statistics fixtures route through the
    // test-only compatibility adapter.
    use crate::analysis::{AnalysisLimits, AnalyzerRegistry, NeverCancel};
    use crate::contract::document::{Cardinality, Document, DocumentKey, FieldValues};
    use crate::contract::query::Query;
    use crate::contract::schema::{FieldDefinition, FieldOptions, Schema};
    use crate::contract::value::{FieldType, FieldValue};
    use crate::index::{Index, IndexLimits};
    use crate::search::score::{
        c3_score_observation, compute_stats_from_flags as compute_stats, prepare_live_summary,
    };
    use crate::segment::SegmentReader;
    use crate::segment::live_docs::LiveDocsView;
    use crate::segment::{
        ContainerBuilder, ContainerKind, SectionKind, SegmentLimits, parse_container,
    };
    use crate::storage::{Directory, MemoryDirectory};
    use std::rc::Rc;
    use std::sync::Arc;

    fn schema() -> Schema {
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
                )
                .with_normalizer("keyword"),
            ],
            None,
        )
        .expect("schema")
    }

    fn document(index: usize) -> Document {
        let key = format!("doc{index:06}");
        let mut document = Document::new(DocumentKey::new(key.clone()).expect("key"));
        document
            .insert(
                "grp",
                FieldValues::Single(FieldValue::Keyword("common".to_owned())),
            )
            .expect("grp");
        document
            .insert("doc_id", FieldValues::Single(FieldValue::Keyword(key)))
            .expect("doc_id");
        document
    }

    fn term_query() -> Query {
        Query::Term {
            field: "grp".to_owned(),
            value: FieldValue::Keyword("common".to_owned()),
        }
    }

    /// A real native single-segment index and its snapshot.
    fn index(count: usize) -> (Index, Arc<crate::index::ReaderSnapshot>) {
        let directory: Arc<dyn Directory> = Arc::new(MemoryDirectory::new());
        let schema = schema();
        let registry = AnalyzerRegistry::builtin();
        let limits = IndexLimits::new()
            .with_max_pending_docs(100_000)
            .with_max_pending_bytes(64 * 1024 * 1024);
        {
            let index = Index::create_with_limits(
                Arc::clone(&directory),
                schema.clone(),
                registry.clone(),
                limits.clone(),
            )
            .expect("create");
            let mut writer = index.writer().expect("writer");
            for position in 0..count {
                writer.insert(document(position)).expect("insert");
            }
            writer.commit().expect("commit");
        }
        let index = Index::open_with_limits(directory, schema, registry, limits).expect("reopen");
        let snapshot = index.snapshot();
        (index, snapshot)
    }

    struct StrictInputs<'a> {
        leaves: Vec<CompiledLeaf>,
        expansion: crate::search::expand::Expansion,
        stats: SnapshotStats<'a>,
        positive: BTreeSet<usize>,
    }

    /// Build the real compiled leaves, real expansion and real prepared statistics
    /// for one single-term query, exactly as `collect_mixed` does.
    fn strict_inputs<'a>(
        readers: &'a [&'a SegmentReader],
        live: &Rc<Vec<bool>>,
    ) -> StrictInputs<'a> {
        let schema = schema();
        let registry = AnalyzerRegistry::builtin();
        let limits = SearchLimits::default();
        let compiled = crate::search::plan::compile(
            &term_query(),
            &schema,
            &registry,
            &limits,
            &AnalysisLimits::default(),
            &NeverCancel,
        )
        .expect("compile");
        let live_rows: Vec<Rc<Vec<bool>>> = vec![Rc::clone(live)];
        let mut meter = MixedWorkMeter::new(
            limits.max_total_work_units(),
            limits.max_typed_work_units(),
            limits.max_scanned_posting_occurrences(),
            &NeverCancel,
        );
        let expansion = {
            let mut work = SearchWork::shared(&mut meter);
            expand_query(readers, &compiled, &limits, &mut work, &NeverCancel).expect("expand")
        };
        let stats = {
            let mut work = SearchWork::shared(&mut meter);
            compute_stats(
                readers,
                &live_rows,
                &compiled.scoring_field_ids,
                expansion.positive_terms(),
                &limits,
                &mut work,
                &NeverCancel,
            )
            .expect("stats")
        };
        let positive = compiled.positive_leaf_indices.clone();
        StrictInputs {
            leaves: compiled.leaves,
            expansion,
            stats,
            positive,
        }
    }

    fn live_all(reader: &SegmentReader) -> Rc<Vec<bool>> {
        Rc::new(vec![true; reader.doc_count() as usize])
    }

    fn make_budget() -> CandidateBudget {
        CandidateBudget::new(&SearchLimits::default())
    }

    fn make_meter() -> MixedWorkMeter<'static> {
        MixedWorkMeter::new(u64::MAX, u64::MAX, u64::MAX, &NeverCancel)
    }

    #[test]
    fn c2_p01_shape_mismatch_fails_closed() {
        let (_index, snapshot) = index(8);
        let guard = snapshot.open_segment_reader(0).expect("guard");
        let reader = guard.reader();
        let live = live_all(reader);
        let readers = [reader];
        let inputs = strict_inputs(&readers, &live);
        // Wrong positive set.
        let mut budget = make_budget();
        let mut meter = make_meter();
        let error = visit_strict_term_scored_with(
            reader,
            &inputs.leaves,
            &inputs.expansion,
            &inputs.stats,
            &BTreeSet::from([1usize]),
            0,
            &live,
            &mut budget,
            &mut meter,
            &NeverCancel,
            |_, _, _, _| panic!("no callback on a shape mismatch"),
        )
        .expect_err("positive set mismatch");
        assert!(
            matches!(error, SearchError::CorruptIndex { ref detail } if detail == "single-term postings eligibility mismatch"),
            "{error:?}"
        );
        // Extra leaf shape.
        let mut leaves = inputs.leaves.clone();
        leaves.push(leaves[0].clone());
        let mut budget = make_budget();
        let error = visit_strict_term_scored_with(
            reader,
            &leaves,
            &inputs.expansion,
            &inputs.stats,
            &inputs.positive,
            0,
            &live,
            &mut budget,
            &mut meter,
            &NeverCancel,
            |_, _, _, _| panic!("no callback on a shape mismatch"),
        )
        .expect_err("two leaves");
        assert!(
            matches!(error, SearchError::CorruptIndex { .. }),
            "{error:?}"
        );
        // Empty leaf list.
        let mut budget = make_budget();
        let error = visit_strict_term_scored_with(
            reader,
            &[],
            &inputs.expansion,
            &inputs.stats,
            &inputs.positive,
            0,
            &live,
            &mut budget,
            &mut meter,
            &NeverCancel,
            |_, _, _, _| panic!("no callback on a shape mismatch"),
        )
        .expect_err("no leaves");
        assert!(
            matches!(error, SearchError::CorruptIndex { .. }),
            "{error:?}"
        );
        // The budget is reusable: the failed attempts released every charge.
        let mut budget = make_budget();
        let mut meter = make_meter();
        let mut callbacks = 0usize;
        visit_strict_term_scored_with(
            reader,
            &inputs.leaves,
            &inputs.expansion,
            &inputs.stats,
            &inputs.positive,
            0,
            &live,
            &mut budget,
            &mut meter,
            &NeverCancel,
            |_, score, matched, _| {
                assert!(score.is_finite());
                assert_eq!(matched, 8);
                callbacks += 1;
                Ok(())
            },
        )
        .expect("happy path");
        assert_eq!(callbacks, 8);
    }

    #[test]
    fn c2_p02_inplace_reuse_and_callback_order() {
        let (_index, snapshot) = index(40);
        let guard = snapshot.open_segment_reader(0).expect("guard");
        let reader = guard.reader();
        let live = live_all(reader);
        let readers = [reader];
        let inputs = strict_inputs(&readers, &live);
        c2_observation::reset();
        let mut budget = make_budget();
        let mut meter = make_meter();
        let mut observed: Vec<(u64, u64)> = Vec::new();
        visit_strict_term_scored_with(
            reader,
            &inputs.leaves,
            &inputs.expansion,
            &inputs.stats,
            &inputs.positive,
            0,
            &live,
            &mut budget,
            &mut meter,
            &NeverCancel,
            |doc_id, score, matched, _| {
                assert_eq!(matched, 40);
                observed.push((doc_id, score.to_bits()));
                Ok(())
            },
        )
        .expect("strict evaluation");
        assert!(c2_observation::inplace_preserved());
        assert_eq!(c2_observation::converted_rows(), 40);
        assert_eq!(c2_observation::callbacks(), 40);
        // Ascending physical order, one entry per matched document.
        let ids: Vec<u64> = observed.iter().map(|(doc, _)| *doc).collect();
        assert_eq!(ids, (0..40u64).collect::<Vec<_>>());
        // The accepted strict scorer never ran: no second full-M scored vector.
        assert_eq!(test_observation::single_term_scorer_calls(), 0);
        // The score of doc 0 equals the unchanged BM25 of an explicit recompute
        // through the same prepared statistics.
        let field_id = reader.schema().field_id("grp").expect("field");
        let field = inputs.stats.field(field_id).expect("stats");
        let expected = field.bm25_score("common", 1, 1).expect("bm25");
        assert_eq!(observed[0].1, expected.to_bits());
    }

    /// Rebuild a checksum-valid container with one section body replaced.
    fn rebuild_with(
        original: &[u8],
        kind: SectionKind,
        mutate: impl FnOnce(Vec<u8>) -> Vec<u8>,
    ) -> Vec<u8> {
        let view = parse_container(original, &SegmentLimits::default()).expect("container");
        let doc_count = view.doc_count();
        let features: Vec<(u16, u16)> = view.required_features().to_vec();
        let optional: Vec<(u16, u16)> = view.optional_features().to_vec();
        let sections: Vec<(SectionKind, u16, u64, Vec<u8>)> = view
            .sections()
            .iter()
            .map(|entry| {
                (
                    entry.kind,
                    entry.flags,
                    entry.aux,
                    view.body(entry.kind).expect("body").to_vec(),
                )
            })
            .collect();
        let mut builder = ContainerBuilder::new(ContainerKind::Segment, doc_count);
        for (id, version) in &features {
            builder.require_feature(*id, *version);
        }
        for (id, version) in &optional {
            builder.optional_feature(*id, *version);
        }
        let mut mutate = Some(mutate);
        for (section, flags, aux, body) in &sections {
            let body = match (mutate.take(), *section == kind) {
                (Some(apply), true) => apply(body.clone()),
                (taken, _) => {
                    mutate = taken;
                    body.clone()
                }
            };
            builder.section(*section, *flags, *aux, body);
        }
        builder.build().expect("rebuild")
    }

    #[test]
    fn c2_p03_corrupt_postings_precede_every_callback() {
        let (_index, snapshot) = index(24);
        let guard = snapshot.open_segment_reader(0).expect("guard");
        let original = guard.reader().bytes().to_vec();
        drop(guard);
        let corrupted = rebuild_with(&original, SectionKind::Postings, |mut body| {
            // Keep every section length (so the dictionary extent check still
            // passes) but make the final varint unterminated.
            let len = body.len();
            for byte in &mut body[len.saturating_sub(4)..] {
                *byte = 0xFF;
            }
            body
        });
        let reader = SegmentReader::open(corrupted, SegmentLimits::default())
            .expect("a corrupt POSTINGS body is not validated at open");
        let live = live_all(&reader);
        let readers = [&reader];
        let inputs = strict_inputs(&readers, &live);
        c2_observation::reset();
        let mut budget = make_budget();
        let mut meter = make_meter();
        let error = visit_strict_term_scored_with(
            &reader,
            &inputs.leaves,
            &inputs.expansion,
            &inputs.stats,
            &inputs.positive,
            0,
            &live,
            &mut budget,
            &mut meter,
            &NeverCancel,
            |_, _, _, _| panic!("a malformed posting stream must not reach a candidate"),
        )
        .expect_err("corrupt postings");
        assert!(
            matches!(
                error,
                SearchError::Segment(_) | SearchError::Index(_) | SearchError::CorruptIndex { .. }
            ),
            "{error:?}"
        );
        assert_eq!(c2_observation::callbacks(), 0);
        // No reservation leaked: a fresh ledger on the same budget succeeds.
        let mut ledger = SegmentCandidateLedger::new(&mut budget).expect("fresh segment");
        ledger.reserve(1, 16).expect("reserve");
        ledger.release(1, 16).expect("release");
        ledger.finish().expect("finish");
    }

    #[test]
    fn c2_p04_late_score_fault_precedes_corrupt_doc_keys() {
        let (_index, snapshot) = index(30);
        let guard = snapshot.open_segment_reader(0).expect("guard");
        let original = guard.reader().bytes().to_vec();
        drop(guard);
        let corrupted = rebuild_with(&original, SectionKind::DocKeys, |mut body| {
            // Byte 12 is inside the first key body (u16 version + u64 count).
            if body.len() > 12 {
                body[12] ^= 0xFF;
            }
            body
        });
        let reader = SegmentReader::open(corrupted, SegmentLimits::default())
            .expect("a corrupt DOC_KEYS body is not validated at open");
        let live = live_all(&reader);
        let readers = [&reader];
        let inputs = strict_inputs(&readers, &live);

        // Control: without a scoring fault, the callback's key resolution raises
        // the original typed corruption (so the key error is genuinely reachable).
        let mut budget = make_budget();
        let mut meter = make_meter();
        let mut key_errors = 0usize;
        let outcome = visit_strict_term_scored_with(
            &reader,
            &inputs.leaves,
            &inputs.expansion,
            &inputs.stats,
            &inputs.positive,
            0,
            &live,
            &mut budget,
            &mut meter,
            &NeverCancel,
            |doc_id, _, _, _| {
                if reader.doc_key(doc_id).is_err() {
                    key_errors += 1;
                    return Err(SearchError::CorruptIndex {
                        detail: "corrupt doc keys".to_owned(),
                    });
                }
                Ok(())
            },
        );
        assert!(outcome.is_err(), "the corrupt key must surface");
        assert!(key_errors > 0);

        // Structural adversarial case: a late synthetic scoring failure wins,
        // because the whole segment is scored before any candidate exists.
        // Evidence class: INJECTED_C2_ONLY.
        c2_observation::reset();
        let mut budget = make_budget();
        let mut meter = make_meter();
        let mut callbacks = 0usize;
        let outcome = {
            let _arm = c2_observation::ScoreFailureArm::arm(29);
            visit_strict_term_scored_with(
                &reader,
                &inputs.leaves,
                &inputs.expansion,
                &inputs.stats,
                &inputs.positive,
                0,
                &live,
                &mut budget,
                &mut meter,
                &NeverCancel,
                |_, _, _, _| {
                    callbacks += 1;
                    Ok(())
                },
            )
        };
        let error = outcome.expect_err("late score fault");
        assert!(
            matches!(error, SearchError::InvalidScore { detail } if detail == "injected C2 score failure"),
            "{error:?}"
        );
        assert_eq!(callbacks, 0, "no candidate callback in that segment");
    }

    #[test]
    fn c2_p05_n_examination_and_scanned_frequency() {
        let (_index, snapshot) = index(20);
        let guard = snapshot.open_segment_reader(0).expect("guard");
        let reader = guard.reader();
        let mut live = vec![true; reader.doc_count() as usize];
        // Tombstone every third physical document.
        for (position, flag) in live.iter_mut().enumerate() {
            if position % 3 == 0 {
                *flag = false;
            }
        }
        let expected_live: Vec<u64> = vec![1, 2, 4, 5, 7, 8, 10, 11, 13, 14, 16, 17, 19];
        assert_eq!(
            (0..live.len() as u64)
                .filter(|doc| live[*doc as usize])
                .collect::<Vec<u64>>(),
            expected_live,
            "the effective-live mask is the deterministic test input"
        );
        let live_rows: Vec<Rc<Vec<bool>>> = vec![Rc::new(live.clone())];
        let readers = [reader];
        let inputs = strict_inputs(&readers, &live_rows[0]);

        // Every direct evaluator call gets a fresh meter starting at zero; the
        // prepared inputs above used their own, separate meter.
        //   scanned postings: 20 physical postings of frequency 1
        //   N examination:    13 effective-live documents
        //   work units:       20 * (1 + 1) + 13 = 53
        struct Row {
            total: u64,
            scanned: u64,
            /// `None` means success; `Some((limit, requested))` is the exact
            /// ResourceLimit payload.
            failure: Option<(u64, u64)>,
            callbacks: usize,
            meter_total: u64,
        }
        let rows = [
            Row {
                total: u64::MAX,
                scanned: 10,
                failure: Some((10, 11)),
                callbacks: 0,
                meter_total: 20,
            },
            Row {
                total: u64::MAX,
                scanned: 19,
                failure: Some((19, 20)),
                callbacks: 0,
                meter_total: 38,
            },
            Row {
                total: u64::MAX,
                scanned: 20,
                failure: None,
                callbacks: 13,
                meter_total: 53,
            },
            Row {
                total: u64::MAX,
                scanned: 21,
                failure: None,
                callbacks: 13,
                meter_total: 53,
            },
            Row {
                total: 52,
                scanned: 20,
                failure: Some((52, 53)),
                callbacks: 0,
                meter_total: 40,
            },
            Row {
                total: 53,
                scanned: 20,
                failure: None,
                callbacks: 13,
                meter_total: 53,
            },
        ];

        for row in rows {
            let mut budget = make_budget();
            let mut meter = MixedWorkMeter::new(row.total, u64::MAX, row.scanned, &NeverCancel);
            let mut observed: Vec<u64> = Vec::new();
            let result = visit_strict_term_scored_with(
                reader,
                &inputs.leaves,
                &inputs.expansion,
                &inputs.stats,
                &inputs.positive,
                0,
                &live,
                &mut budget,
                &mut meter,
                &NeverCancel,
                |doc_id, score, matched, _| {
                    assert_eq!(matched, 13, "matched count is the live count");
                    assert!(score.is_finite(), "the score is finite");
                    observed.push(doc_id);
                    Ok(())
                },
            );
            assert_eq!(
                meter.total_used(),
                row.meter_total,
                "total work for total={} scanned={}",
                row.total,
                row.scanned
            );
            assert_eq!(
                observed.len(),
                row.callbacks,
                "completed callbacks for total={} scanned={}",
                row.total,
                row.scanned
            );
            match row.failure {
                Some((limit, requested)) => {
                    let error = result.expect_err("this row must be rejected");
                    match error {
                        SearchError::ResourceLimit {
                            limit: got_limit,
                            requested: got_requested,
                        } => assert_eq!(
                            (got_limit, got_requested),
                            (limit, requested),
                            "exact resource payload"
                        ),
                        other => {
                            panic!("expected ResourceLimit {{{limit}, {requested}}}, got {other:?}")
                        }
                    }
                }
                None => {
                    result.expect("this row must succeed");
                    assert_eq!(observed, expected_live, "exact live doc-id order");
                }
            }
            // The ledger returned to zero in every outcome.
            assert_eq!(budget.segment_entries, 0, "segment entries released");
            assert_eq!(budget.segment_bytes, 0, "segment bytes released");
            assert_eq!(budget.global_bytes, 0, "global bytes released");
            eprintln!(
                "C2-F1 P05: total={} scanned={} failure={:?} callbacks={} work={}",
                row.total, row.scanned, row.failure, row.callbacks, row.meter_total
            );
            // A rejected admission must leave the *same* budget reusable.
            let mut recovery = make_meter_with(53, 20);
            let mut recovered: Vec<u64> = Vec::new();
            visit_strict_term_scored_with(
                reader,
                &inputs.leaves,
                &inputs.expansion,
                &inputs.stats,
                &inputs.positive,
                0,
                &live,
                &mut budget,
                &mut recovery,
                &NeverCancel,
                |doc_id, _, _, _| {
                    recovered.push(doc_id);
                    Ok(())
                },
            )
            .expect("the same budget admits the recovery run");
            assert_eq!(recovered, expected_live, "recovery doc-id order");
            assert_eq!(recovery.total_used(), 53, "recovery work");
            assert_eq!(budget.segment_entries, 0);
            assert_eq!(budget.segment_bytes, 0);
            assert_eq!(budget.global_bytes, 0);
        }
    }

    /// PERF-06-C3 P01: the deferred visitor is the same validated decoder, `N`
    /// examination, membership poll, logical admissions and release sequence as
    /// the eager one, but it hands the caller the raw positive integer frequency
    /// and invokes no scorer at all.
    #[test]
    fn c3_p01_deferred_decode_and_ledger() {
        use crate::search::score::c3_score_observation;

        let (_index, snapshot) = index(20);
        let guard = snapshot.open_segment_reader(0).expect("guard");
        let reader = guard.reader();
        let mut live = vec![true; reader.doc_count() as usize];
        for (position, flag) in live.iter_mut().enumerate() {
            if position % 3 == 0 {
                *flag = false;
            }
        }
        let expected_live: Vec<u64> = vec![1, 2, 4, 5, 7, 8, 10, 11, 13, 14, 16, 17, 19];
        let live_rows: Vec<Rc<Vec<bool>>> = vec![Rc::new(live.clone())];
        let readers = [reader];
        let inputs = strict_inputs(&readers, &live_rows[0]);
        let field_id = reader.schema().field_id("grp").expect("field");
        let cert = inputs
            .stats
            .field(field_id)
            .expect("grp stats")
            .certify_deferred("common")
            .expect("the 13-live-doc /grp/common fixture is certifiable");

        struct Row {
            total: u64,
            scanned: u64,
            failure: Option<(u64, u64)>,
            callbacks: usize,
            meter_total: u64,
        }
        let rows = [
            Row {
                total: u64::MAX,
                scanned: 10,
                failure: Some((10, 11)),
                callbacks: 0,
                meter_total: 20,
            },
            Row {
                total: u64::MAX,
                scanned: 19,
                failure: Some((19, 20)),
                callbacks: 0,
                meter_total: 38,
            },
            Row {
                total: u64::MAX,
                scanned: 20,
                failure: None,
                callbacks: 13,
                meter_total: 53,
            },
            Row {
                total: u64::MAX,
                scanned: 21,
                failure: None,
                callbacks: 13,
                meter_total: 53,
            },
            Row {
                total: 52,
                scanned: 20,
                failure: Some((52, 53)),
                callbacks: 0,
                meter_total: 40,
            },
            Row {
                total: 53,
                scanned: 20,
                failure: None,
                callbacks: 13,
                meter_total: 53,
            },
        ];

        let mut completed = 0usize;
        for row in rows {
            let mut budget = make_budget();
            let mut meter = MixedWorkMeter::new(row.total, u64::MAX, row.scanned, &NeverCancel);
            let mut observed: Vec<u64> = Vec::new();
            c2_observation::reset();
            c3_score_observation::reset();
            let result = visit_strict_term_deferred_with(
                reader,
                &inputs.leaves,
                &inputs.expansion,
                &inputs.stats,
                &inputs.positive,
                0,
                &live,
                &mut budget,
                &mut meter,
                &NeverCancel,
                &cert,
                |doc_id, tf, matched, _| {
                    assert_eq!(tf.get(), 1, "raw positive frequency is preserved");
                    assert_eq!(matched, 13, "matched count is the live count");
                    observed.push(doc_id);
                    Ok(())
                },
            );
            assert_eq!(
                meter.total_used(),
                row.meter_total,
                "total work for total={} scanned={}",
                row.total,
                row.scanned
            );
            assert_eq!(
                observed.len(),
                row.callbacks,
                "completed callbacks for total={} scanned={}",
                row.total,
                row.scanned
            );
            assert_eq!(
                c3_score_observation::calls(),
                0,
                "deferred mode never scores"
            );
            assert_eq!(
                c2_observation::converted_rows(),
                0,
                "no in-place frequency -> score rewrite happened"
            );
            match row.failure {
                Some((limit, requested)) => {
                    let error = result.expect_err("this row must be rejected");
                    match error {
                        SearchError::ResourceLimit {
                            limit: got_limit,
                            requested: got_requested,
                        } => assert_eq!(
                            (got_limit, got_requested),
                            (limit, requested),
                            "exact resource payload"
                        ),
                        other => {
                            panic!("expected ResourceLimit {{{limit}, {requested}}}, got {other:?}")
                        }
                    }
                }
                None => {
                    result.expect("this row must succeed");
                    assert_eq!(observed, expected_live, "exact live doc-id order");
                }
            }
            assert_eq!(budget.segment_entries, 0, "segment entries released");
            assert_eq!(budget.segment_bytes, 0, "segment bytes released");
            assert_eq!(budget.global_bytes, 0, "global bytes released");
            eprintln!(
                "C3 P01: total={} scanned={} failure={:?} callbacks={} work={}",
                row.total, row.scanned, row.failure, row.callbacks, row.meter_total
            );

            // A rejected admission leaves the same budget reusable; the recovery
            // run also never scores.
            let mut recovery = make_meter_with(53, 20);
            let mut recovered: Vec<u64> = Vec::new();
            c3_score_observation::reset();
            visit_strict_term_deferred_with(
                reader,
                &inputs.leaves,
                &inputs.expansion,
                &inputs.stats,
                &inputs.positive,
                0,
                &live,
                &mut budget,
                &mut recovery,
                &NeverCancel,
                &cert,
                |doc_id, tf, _, _| {
                    assert_eq!(tf.get(), 1);
                    recovered.push(doc_id);
                    Ok(())
                },
            )
            .expect("the same budget admits the recovery run");
            assert_eq!(recovered, expected_live, "recovery doc-id order");
            assert_eq!(recovery.total_used(), 53, "recovery work");
            assert_eq!(c3_score_observation::calls(), 0, "recovery never scores");
            assert_eq!(budget.segment_entries, 0);
            assert_eq!(budget.segment_bytes, 0);
            assert_eq!(budget.global_bytes, 0);
            completed += 1;
        }
        assert_eq!(completed, 6, "six deferred ledger rows completed");

        // Internal misuse guard: a certificate issued for a *different* prepared
        // statistics object must fail closed before any callback, and the same
        // budget must still admit a correct retry.
        let other_inputs = strict_inputs(&readers, &live_rows[0]);
        let other_cert = other_inputs
            .stats
            .field(field_id)
            .expect("second grp stats")
            .certify_deferred("common")
            .expect("second stats are also certifiable");
        let mut budget = make_budget();
        let mut meter = make_meter();
        c3_score_observation::reset();
        let error = visit_strict_term_deferred_with(
            reader,
            &inputs.leaves,
            &inputs.expansion,
            &inputs.stats,
            &inputs.positive,
            0,
            &live,
            &mut budget,
            &mut meter,
            &NeverCancel,
            &other_cert,
            |_, _, _, _| panic!("no callback for a foreign certificate"),
        )
        .expect_err("a certificate for another stats object must be rejected");
        assert!(
            matches!(error, SearchError::CorruptIndex { ref detail } if detail == "single-term postings eligibility mismatch"),
            "{error:?}"
        );
        assert_eq!(c3_score_observation::calls(), 0);
        assert_eq!(budget.segment_entries, 0, "entries released on misuse");
        assert_eq!(budget.segment_bytes, 0, "bytes released on misuse");
        assert_eq!(budget.global_bytes, 0, "global bytes released on misuse");
        let mut recovered: Vec<u64> = Vec::new();
        visit_strict_term_deferred_with(
            reader,
            &inputs.leaves,
            &inputs.expansion,
            &inputs.stats,
            &inputs.positive,
            0,
            &live,
            &mut budget,
            &mut meter,
            &NeverCancel,
            &cert,
            |doc_id, tf, _, _| {
                assert_eq!(tf.get(), 1);
                recovered.push(doc_id);
                Ok(())
            },
        )
        .expect("the same budget and the correct certificate recover");
        assert_eq!(recovered, expected_live, "recovery after misuse guard");
        assert_eq!(c3_score_observation::calls(), 0, "recovery never scores");
        eprintln!("C3 P01 misuse-guard=ok recovery=ok rows={completed}");
    }

    fn make_meter_with(total: u64, scanned: u64) -> MixedWorkMeter<'static> {
        MixedWorkMeter::new(total, u64::MAX, scanned, &NeverCancel)
    }
    // PERF07B_TESTS_BEGIN
    use crate::segment::postings::perf07b_observation;

    // P01 — certified document/frequency access keeps the exact logical work,
    // callbacks, scores and candidate-ledger release of the ordinary path.
    #[test]
    fn perf07b_p01_certified_work_and_ledger_parity() {
        use crate::search::score::c3_score_observation;

        let (_index, snapshot) = index(20);
        let guard = snapshot.open_segment_reader(0).expect("guard");
        let reader = guard.reader();
        let mut live = vec![true; reader.doc_count() as usize];
        for (position, flag) in live.iter_mut().enumerate() {
            if position % 3 == 0 {
                *flag = false;
            }
        }
        let expected_live: Vec<u64> = vec![1, 2, 4, 5, 7, 8, 10, 11, 13, 14, 16, 17, 19];
        assert_eq!(
            (0..live.len() as u64)
                .filter(|doc| live[*doc as usize])
                .collect::<Vec<u64>>(),
            expected_live,
            "the effective-live mask is the deterministic test input"
        );
        let live_rows: Vec<Rc<Vec<bool>>> = vec![Rc::new(live.clone())];
        let readers = [reader];
        let inputs = strict_inputs(&readers, &live_rows[0]);
        let field_id = reader.schema().field_id("grp").expect("grp field");
        let cert = inputs
            .stats
            .field(field_id)
            .expect("grp stats")
            .certify_deferred("common")
            .expect("the 13-live-doc /grp/common fixture is certifiable");

        // Guarantee a real, complete priming of this owner's proof through the
        // production cursor; no synthetic state is fabricated.
        {
            let entry = reader
                .dictionary()
                .expect("dictionary")
                .lookup(field_id, "common")
                .expect("grp/common")
                .clone();
            let mut priming = reader
                .postings_for_entry(&entry)
                .expect("open")
                .into_doc_freq();
            while priming.next().expect("priming decode").is_some() {}
        }

        struct Row {
            total: u64,
            scanned: u64,
            failure: Option<(u64, u64)>,
            callbacks: usize,
            meter_total: u64,
            forced_reads: u64,
        }
        let rows = [
            Row {
                total: u64::MAX,
                scanned: 10,
                failure: Some((10, 11)),
                callbacks: 0,
                meter_total: 20,
                forced_reads: 55,
            },
            Row {
                total: u64::MAX,
                scanned: 19,
                failure: Some((19, 20)),
                callbacks: 0,
                meter_total: 38,
                forced_reads: 100,
            },
            Row {
                total: u64::MAX,
                scanned: 20,
                failure: None,
                callbacks: 13,
                meter_total: 53,
                forced_reads: 100,
            },
            Row {
                total: u64::MAX,
                scanned: 21,
                failure: None,
                callbacks: 13,
                meter_total: 53,
                forced_reads: 100,
            },
            Row {
                total: 52,
                scanned: 20,
                failure: Some((52, 53)),
                callbacks: 0,
                meter_total: 40,
                forced_reads: 100,
            },
            Row {
                total: 53,
                scanned: 20,
                failure: None,
                callbacks: 13,
                meter_total: 53,
                forced_reads: 100,
            },
        ];

        let mut primaries = 0usize;
        let mut recoveries = 0usize;
        for row in rows {
            let label = format!("total={} scanned={}", row.total, row.scanned);
            let mut eager_scores: Option<Vec<u64>> = None;
            for (visitor, force) in [
                ("eager", true),
                ("eager", false),
                ("deferred", true),
                ("deferred", false),
            ] {
                let mut budget = make_budget();
                let mut meter = MixedWorkMeter::new(row.total, u64::MAX, row.scanned, &NeverCancel);
                let mut observed: Vec<u64> = Vec::new();
                let mut scores: Vec<u64> = Vec::new();
                let mut tfs: Vec<u64> = Vec::new();
                c2_observation::reset();
                c3_score_observation::reset();
                perf07b_observation::reset();
                let guard = force
                    .then(crate::segment::postings::perf07b_observation::ForceValidationGuard::arm);
                let result = if visitor == "eager" {
                    visit_strict_term_scored_with(
                        reader,
                        &inputs.leaves,
                        &inputs.expansion,
                        &inputs.stats,
                        &inputs.positive,
                        0,
                        &live,
                        &mut budget,
                        &mut meter,
                        &NeverCancel,
                        |doc_id, score, matched, _| {
                            assert_eq!(matched, 13, "{label}: matched count");
                            assert!(score.is_finite(), "{label}: finite score");
                            observed.push(doc_id);
                            scores.push(score.to_bits());
                            Ok(())
                        },
                    )
                } else {
                    visit_strict_term_deferred_with(
                        reader,
                        &inputs.leaves,
                        &inputs.expansion,
                        &inputs.stats,
                        &inputs.positive,
                        0,
                        &live,
                        &mut budget,
                        &mut meter,
                        &NeverCancel,
                        &cert,
                        |doc_id, tf, matched, _| {
                            assert_eq!(matched, 13, "{label}: matched count");
                            observed.push(doc_id);
                            tfs.push(tf.get());
                            Ok(())
                        },
                    )
                };
                drop(guard);
                let counts = perf07b_observation::counts();
                if force {
                    assert_eq!(
                        counts.position_varints, row.forced_reads,
                        "{label}/{visitor}/forced: positional reads"
                    );
                    assert_eq!(counts.position_bytes, row.forced_reads);
                    assert_eq!(counts.cache_hits, 0, "{label}/{visitor}/forced: no hit");
                } else {
                    assert_eq!(
                        counts.position_varints, 0,
                        "{label}/{visitor}/certified: no positional reads"
                    );
                    assert_eq!(counts.cache_hits, 1, "{label}/{visitor}/certified: hit");
                }

                match row.failure {
                    Some((limit, requested)) => {
                        match result.expect_err("this row must be rejected") {
                            SearchError::ResourceLimit {
                                limit: got_limit,
                                requested: got_requested,
                            } => assert_eq!(
                                (got_limit, got_requested),
                                (limit, requested),
                                "{label}/{visitor}: exact resource payload"
                            ),
                            other => panic!(
                                "{label}/{visitor}: expected {limit}/{requested}, got {other:?}"
                            ),
                        }
                    }
                    None => {
                        result.expect("this row must succeed");
                        assert_eq!(observed, expected_live, "{label}/{visitor}: live order");
                        if visitor == "deferred" {
                            assert!(
                                tfs.iter().all(|tf| *tf == 1),
                                "{label}/{visitor}: deferred tf is the literal 1"
                            );
                        }
                    }
                }
                assert_eq!(
                    meter.total_used(),
                    row.meter_total,
                    "{label}/{visitor}: work"
                );
                assert_eq!(
                    observed.len(),
                    row.callbacks,
                    "{label}/{visitor}: callbacks"
                );
                assert_eq!(
                    budget.segment_entries, 0,
                    "{label}/{visitor}: entries released"
                );
                assert_eq!(budget.segment_bytes, 0, "{label}/{visitor}: bytes released");
                assert_eq!(budget.global_bytes, 0, "{label}/{visitor}: global released");
                if visitor == "eager" && row.failure.is_none() {
                    match &eager_scores {
                        None => eager_scores = Some(scores.clone()),
                        Some(reference) => assert_eq!(
                            &scores, reference,
                            "{label}: certified scores keep the ordinary bits"
                        ),
                    }
                }
                primaries += 1;

                // Immediate ordinary recovery on the same budget and reader.
                let mut recovery_meter = MixedWorkMeter::new(53, u64::MAX, 20, &NeverCancel);
                let mut recovered: Vec<u64> = Vec::new();
                perf07b_observation::reset();
                let recovered_result = if visitor == "eager" {
                    visit_strict_term_scored_with(
                        reader,
                        &inputs.leaves,
                        &inputs.expansion,
                        &inputs.stats,
                        &inputs.positive,
                        0,
                        &live,
                        &mut budget,
                        &mut recovery_meter,
                        &NeverCancel,
                        |doc_id, _, _, _| {
                            recovered.push(doc_id);
                            Ok(())
                        },
                    )
                } else {
                    visit_strict_term_deferred_with(
                        reader,
                        &inputs.leaves,
                        &inputs.expansion,
                        &inputs.stats,
                        &inputs.positive,
                        0,
                        &live,
                        &mut budget,
                        &mut recovery_meter,
                        &NeverCancel,
                        &cert,
                        |doc_id, _, _, _| {
                            recovered.push(doc_id);
                            Ok(())
                        },
                    )
                };
                recovered_result.expect("recovery succeeds");
                assert_eq!(
                    recovered, expected_live,
                    "{label}/{visitor}: recovery order"
                );
                assert_eq!(
                    recovery_meter.total_used(),
                    53,
                    "{label}/{visitor}: recovery work"
                );
                assert_eq!(
                    perf07b_observation::counts().position_varints,
                    0,
                    "{label}/{visitor}: recovery reads no positions"
                );
                assert_eq!(budget.segment_entries, 0);
                assert_eq!(budget.segment_bytes, 0);
                assert_eq!(budget.global_bytes, 0);
                recoveries += 1;
            }
        }

        assert_eq!(primaries, 24, "P01 twenty-four primary calls");
        assert_eq!(recoveries, 24, "P01 twenty-four recoveries");
        eprintln!("PERF07B P01 primaries={primaries} recoveries={recoveries} evaluator_calls=48");
    }
    // PERF07B_TESTS_END

    #[test]
    fn perf07d_x01_unscored_shape_validation_and_ledger() {
        let (_index, snapshot) = index(8);
        let guard = snapshot.open_segment_reader(0).expect("guard");
        let reader = guard.reader();
        let pristine = reader.bytes().to_vec();
        let grp_field = reader.schema().field_id("grp").expect("grp field");
        let entry = reader
            .dictionary()
            .expect("dictionary")
            .lookup(grp_field, "common")
            .expect("grp/common");
        assert_eq!(entry.doc_freq, 8);
        let postings_offset = entry.postings_offset;
        let postings_length = entry.postings_length;
        let readers = [reader];

        // Zero matches: no callbacks, no scorer/IDF/length work.
        let live = Rc::new(vec![false; reader.doc_count() as usize]);
        let inputs = strict_inputs(&readers, &live);
        let views = vec![LiveDocsView::from_test_flags(Rc::clone(&live))];
        let summary = prepare_live_summary(&views).expect("summary");
        crate::search::score::perf07d_observation::reset();
        crate::search::score::idf_observation::reset();
        c3_score_observation::reset();
        test_observation::reset_scorer_calls();
        test_observation::reset_postings_handoff();
        c2_observation::reset();
        let mut budget = make_budget();
        let mut meter = make_meter();
        let mut callbacks = 0usize;
        visit_strict_term_unscored_with(
            reader,
            &inputs.leaves,
            &inputs.expansion,
            &summary,
            &inputs.positive,
            0,
            &live,
            &mut budget,
            &mut meter,
            &NeverCancel,
            |_, _, _| {
                callbacks += 1;
                Ok(())
            },
        )
        .expect("zero-match unscored");
        assert_eq!(callbacks, 0);
        assert_eq!(meter.total_used(), 16, "zero-live validated postings");
        assert_eq!(
            crate::search::score::perf07d_observation::score_activity(),
            (0, 0, 0, 0, 0, 0, 0)
        );
        assert_eq!(test_observation::generic_scorer_calls(), 0);
        assert_eq!(test_observation::single_term_scorer_calls(), 0);
        assert_eq!(budget.segment_entries, 0);
        assert_eq!(budget.segment_bytes, 0);
        assert_eq!(budget.global_bytes, 0);

        // Three matches: ascending callbacks, matched_count 3, no deferred payload.
        let live = Rc::new(vec![true, true, true, false, false, false, false, false]);
        let inputs = strict_inputs(&readers, &live);
        let views = vec![LiveDocsView::from_test_flags(Rc::clone(&live))];
        let summary = prepare_live_summary(&views).expect("summary");
        assert_eq!(
            live.as_slice(),
            &[true, true, true, false, false, false, false, false]
        );
        test_observation::reset_postings_handoff();
        test_observation::reset_scorer_calls();
        c2_observation::reset();
        crate::search::score::perf07d_observation::reset();
        crate::search::score::idf_observation::reset();
        c3_score_observation::reset();
        let mut budget = make_budget();
        let mut meter = make_meter();
        let mut ids = Vec::new();
        visit_strict_term_unscored_with(
            reader,
            &inputs.leaves,
            &inputs.expansion,
            &summary,
            &inputs.positive,
            0,
            &live,
            &mut budget,
            &mut meter,
            &NeverCancel,
            |doc_id, matched, _| {
                assert_eq!(matched, 3);
                ids.push(doc_id);
                Ok(())
            },
        )
        .expect("three-match unscored");
        assert_eq!(ids, vec![0, 1, 2]);
        assert_eq!(meter.total_used(), 19, "three-live strict work");
        assert_eq!(
            test_observation::postings_moves(),
            1,
            "one posting Vec handoff"
        );
        assert_eq!(test_observation::postings_rejection_fallbacks(), 0);
        assert_eq!(c2_observation::strict_membership_observations(), 3);
        assert_eq!(c2_observation::converted_rows(), 0);
        assert_eq!(test_observation::generic_scorer_calls(), 0);
        assert_eq!(test_observation::single_term_scorer_calls(), 0);
        assert_eq!(
            crate::search::score::perf07d_observation::score_activity(),
            (0, 0, 0, 0, 0, 0, 0)
        );
        assert_eq!(budget.segment_entries, 0);
        assert_eq!(budget.segment_bytes, 0);
        assert_eq!(budget.global_bytes, 0);

        // Late corrupt frequency: the decoder wins before any callback.
        let rebuilt = rebuild_with(&pristine, SectionKind::Postings, |mut body| {
            let start = usize::try_from(postings_offset).expect("offset");
            let end = start
                .checked_add(usize::try_from(postings_length).expect("len"))
                .expect("end");
            assert_eq!(postings_length, 63);
            assert_eq!(&body[start..start + 7], &[7, 1, 8, 8, 8, 8, 40]);
            assert_eq!(&body[start + 7..start + 15], &[0, 1, 1, 1, 1, 1, 1, 1]);
            assert_eq!(&body[start + 15..start + 23], &[1; 8]);
            assert_eq!(end, start + 63);
            body[start + 22] = 0;
            body
        });
        let corrupt = SegmentReader::open(rebuilt, crate::segment::SegmentLimits::default())
            .expect("ordinary admission");
        let corrupt_live = Rc::new(vec![true; 8]);
        let corrupt_views = vec![LiveDocsView::from_test_flags(Rc::clone(&corrupt_live))];
        let corrupt_summary = prepare_live_summary(&corrupt_views).expect("corrupt summary");
        test_observation::reset_postings_handoff();
        test_observation::reset_scorer_calls();
        c2_observation::reset();
        let mut budget = make_budget();
        let mut meter = make_meter();
        let mut late_callbacks = 0usize;
        let late_error = visit_strict_term_unscored_with(
            &corrupt,
            &inputs.leaves,
            &inputs.expansion,
            &corrupt_summary,
            &inputs.positive,
            0,
            &corrupt_live,
            &mut budget,
            &mut meter,
            &NeverCancel,
            |_, _, _| {
                late_callbacks += 1;
                Err(SearchError::CorruptIndex {
                    detail: "X01 callback must not win".to_owned(),
                })
            },
        )
        .expect_err("late corruption must fail");
        assert!(
            matches!(
                late_error,
                SearchError::Segment(crate::segment::SegmentError::ZeroFrequency { doc_id: 7 })
            ),
            "{late_error:?}"
        );
        assert_eq!(late_callbacks, 0, "no callback before validation");
        assert_eq!(meter.total_used(), 14, "late work charge");
        assert_eq!(test_observation::postings_moves(), 0);
        assert_eq!(budget.segment_entries, 0);
        assert_eq!(budget.segment_bytes, 0);
        assert_eq!(budget.global_bytes, 0);
        // Reuse this exact late-failure budget after decoder cleanup.
        {
            let mut ledger = SegmentCandidateLedger::new(&mut budget).expect("reusable budget");
            ledger.reserve(1, 16).expect("reserve");
            ledger.release(1, 16).expect("release");
            ledger.finish().expect("finish");
        }
        assert_eq!(budget.segment_entries, 0);
        assert_eq!(budget.segment_bytes, 0);
        assert_eq!(budget.global_bytes, 0);

        // Runtime shape failures use the existing typed corruption, not a panic.
        let mut leaves = inputs.leaves.clone();
        leaves.push(leaves[0].clone());
        let mut budget = make_budget();
        let mut meter = make_meter();
        let error = visit_strict_term_unscored_with(
            reader,
            &leaves,
            &inputs.expansion,
            &summary,
            &inputs.positive,
            0,
            &live,
            &mut budget,
            &mut meter,
            &NeverCancel,
            |_, _, _| panic!("no callback on a shape mismatch"),
        )
        .expect_err("two leaves");
        assert!(
            matches!(error, SearchError::CorruptIndex { ref detail } if detail == "single-term postings eligibility mismatch"),
            "{error:?}"
        );
        assert_eq!(meter.total_used(), 32, "two-leaf validation work");
        assert_eq!(budget.segment_entries, 0);
        assert_eq!(budget.segment_bytes, 0);
        assert_eq!(budget.global_bytes, 0);
        let mut budget = make_budget();
        let mut meter = make_meter();
        let error = visit_strict_term_unscored_with(
            reader,
            &inputs.leaves,
            &inputs.expansion,
            &summary,
            &BTreeSet::new(),
            0,
            &live,
            &mut budget,
            &mut meter,
            &NeverCancel,
            |_, _, _| panic!("no callback on a shape mismatch"),
        )
        .expect_err("empty positive set");
        assert!(
            matches!(error, SearchError::CorruptIndex { ref detail } if detail == "single-term postings eligibility mismatch"),
            "{error:?}"
        );
        assert_eq!(meter.total_used(), 16, "empty-positive validation work");
        assert_eq!(budget.segment_entries, 0);
        assert_eq!(budget.segment_bytes, 0);
        assert_eq!(budget.global_bytes, 0);

        // Summary lookup failures happen at the accepted position.
        let empty_summary = prepare_live_summary(&[]).expect("empty summary");
        let mut budget = make_budget();
        let mut meter = make_meter();
        let error = visit_strict_term_unscored_with(
            reader,
            &inputs.leaves,
            &inputs.expansion,
            &empty_summary,
            &inputs.positive,
            0,
            &live,
            &mut budget,
            &mut meter,
            &NeverCancel,
            |_, _, _| panic!("no callback on a summary error"),
        )
        .expect_err("missing summary");
        assert!(
            matches!(error, SearchError::CorruptIndex { ref detail } if detail == "snapshot live summary segment index is missing"),
            "{error:?}"
        );
        assert_eq!(meter.total_used(), 16, "missing-summary validation work");
        assert_eq!(budget.segment_entries, 0);
        assert_eq!(budget.segment_bytes, 0);
        assert_eq!(budget.global_bytes, 0);
        let short_view = vec![LiveDocsView::from_test_flags(Rc::new(vec![true]))];
        let short_summary = prepare_live_summary(&short_view).expect("short summary");
        let mut budget = make_budget();
        let mut meter = make_meter();
        let error = visit_strict_term_unscored_with(
            reader,
            &inputs.leaves,
            &inputs.expansion,
            &short_summary,
            &inputs.positive,
            0,
            &live,
            &mut budget,
            &mut meter,
            &NeverCancel,
            |_, _, _| panic!("no callback on a summary error"),
        )
        .expect_err("slot mismatch");
        assert!(
            matches!(error, SearchError::CorruptIndex { ref detail } if detail == "snapshot live summary slot count mismatch"),
            "{error:?}"
        );
        assert_eq!(meter.total_used(), 16, "short-summary validation work");
        assert_eq!(budget.segment_entries, 0);
        assert_eq!(budget.segment_bytes, 0);
        assert_eq!(budget.global_bytes, 0);

        // A separately observed scored reference uses the same three-live
        // prepared statistics and an independent scalar BM25 expression.
        let expected = (1.0_f64 + (3.0 - 3.0 + 0.5) / (3.0 + 0.5)).ln() * (1.0 * (1.2 + 1.0))
            / (1.0 + 1.2 * (1.0 - 0.75 + 0.75 * 1.0 / 1.0));
        crate::search::score::perf07d_observation::reset();
        crate::search::score::idf_observation::reset();
        c3_score_observation::reset();
        let mut scored_budget = make_budget();
        let mut scored_meter = make_meter();
        let mut scored_ids = Vec::new();
        visit_strict_term_scored_with(
            reader,
            &inputs.leaves,
            &inputs.expansion,
            &inputs.stats,
            &inputs.positive,
            0,
            &live,
            &mut scored_budget,
            &mut scored_meter,
            &NeverCancel,
            |doc_id, score, _, _| {
                assert_eq!(score.to_bits(), expected.to_bits(), "scored scalar oracle");
                scored_ids.push(doc_id);
                Ok(())
            },
        )
        .expect("independent scored control");
        assert_eq!(scored_ids, vec![0, 1, 2]);
        assert_eq!(
            crate::search::score::perf07d_observation::score_activity(),
            (0, 0, 0, 0, 3, 0, 3),
            "direct scored observation"
        );
        assert_eq!(scored_budget.segment_entries, 0);
        assert_eq!(scored_budget.segment_bytes, 0);
        assert_eq!(scored_budget.global_bytes, 0);

        // Valid generic unscored execution on the same three-live/8-physical owner.
        // It uses the exact prescribed candidate cap and proves the posting move.
        let exact_limits = SearchLimits::default()
            .with_max_segment_candidate_entries(9)
            .expect("entries")
            .with_max_total_candidate_bytes(384)
            .expect("bytes");
        crate::search::score::perf07d_observation::reset();
        crate::search::score::idf_observation::reset();
        c3_score_observation::reset();
        test_observation::reset_scorer_calls();
        test_observation::reset_postings_handoff();
        c2_observation::reset();
        let mut budget = CandidateBudget::new(&exact_limits);
        let mut meter = make_meter();
        let rows = evaluate_lexical_unscored_with(
            reader,
            &inputs.leaves,
            &inputs.expansion,
            &summary,
            &inputs.positive,
            0,
            &live,
            &mut budget,
            &mut meter,
            &mut None,
            false,
            true,
            &NeverCancel,
            |_, _, _, _| Ok(true),
        )
        .expect("generic exact cap");
        assert_eq!(
            rows.iter().map(|(id, _)| *id).collect::<Vec<_>>(),
            vec![0, 1, 2],
            "generic IDs"
        );
        for (_, score) in &rows {
            assert_eq!(score.to_bits(), 0, "zero score carrier");
        }
        assert_eq!(meter.total_used(), 19, "generic work");
        assert_eq!(
            crate::search::score::perf07d_observation::score_activity(),
            (0, 0, 0, 0, 0, 0, 0)
        );
        assert_eq!(test_observation::single_term_scorer_calls(), 0);
        assert_eq!(test_observation::generic_scorer_calls(), 0);
        assert_eq!(budget.segment_entries, 0);
        assert_eq!(budget.segment_bytes, 0);
        assert_eq!(budget.global_bytes, 0);

        // Direct move-primitive proof for the same three-live leaf data.
        let mut budget_ptr = make_budget();
        let mut ledger_ptr = SegmentCandidateLedger::new(&mut budget_ptr).expect("ledger");
        let mut leaf_meter = make_meter();
        let (mut leaf_ptr, charges) = {
            let mut work = SearchWork::shared(&mut leaf_meter);
            build_leaf_data(
                reader,
                &inputs.leaves,
                &inputs.expansion,
                0,
                &live,
                &mut work,
                &mut ledger_ptr,
                None,
                &NeverCancel,
            )
            .expect("build leaf data")
        };
        let source = match &leaf_ptr[..] {
            [LeafData::Term { terms, .. }] => terms[0].postings.as_slice() as *const [(u64, u64)],
            _ => unreachable!(),
        };
        let source_capacity = match &leaf_ptr[..] {
            [LeafData::Term { terms, .. }] => terms[0].postings.capacity(),
            _ => unreachable!(),
        };
        let taken = take_strict_one_term_postings(&mut leaf_ptr, false).expect("take");
        assert_eq!(
            source,
            taken.as_slice() as *const [(u64, u64)],
            "moved Vec retains pointer"
        );
        assert_eq!(
            source_capacity,
            taken.capacity(),
            "moved Vec retains capacity"
        );
        assert_eq!(taken, vec![(0, 1), (1, 1), (2, 1)]);
        match &leaf_ptr[..] {
            [LeafData::Term { terms, .. }] => {
                assert!(
                    terms[0].postings.is_empty(),
                    "source postings Vec was taken"
                );
            }
            _ => unreachable!(),
        }
        drop(taken);
        drop(leaf_ptr);
        ledger_ptr
            .release_with_memory(charges.entries, charges.bytes, None)
            .expect("release leaf");
        ledger_ptr.finish().expect("finish");
        drop(ledger_ptr);
        assert_eq!(budget_ptr.segment_entries, 0);
        assert_eq!(budget_ptr.segment_bytes, 0);
        assert_eq!(budget_ptr.global_bytes, 0);
    }
}

#[cfg(test)]
mod budget_tests {
    use super::*;
    // PERF-07-C: historical Rc-based statistics fixtures route through the
    // test-only compatibility adapter.
    use crate::search::score::compute_stats_from_flags as compute_stats;

    fn limits(entries: u64, bytes: u64) -> SearchLimits {
        SearchLimits::default()
            .with_max_segment_candidate_entries(entries)
            .unwrap()
            .with_max_total_candidate_bytes(bytes)
            .unwrap()
    }

    #[test]
    fn reserve_release_round_trip_and_reset() {
        let mut budget = CandidateBudget::new(&limits(100, 10_000));
        budget.begin_segment().unwrap();
        budget.reserve_segment(10, 1_000).unwrap();
        budget.reserve_segment(5, 500).unwrap();
        assert_eq!(budget.segment_entries, 15);
        assert_eq!(budget.segment_bytes, 1_500);
        budget.release_segment(5, 500).unwrap();
        assert_eq!(budget.segment_entries, 10);
        budget.release_segment(10, 1_000).unwrap();
        budget.end_segment().unwrap();
    }

    #[test]
    fn segment_entry_limit_is_exact_and_atomic() {
        let mut budget = CandidateBudget::new(&limits(10, 10_000));
        budget.begin_segment().unwrap();
        budget.reserve_segment(10, 0).unwrap();
        let error = budget.reserve_segment(1, 0).unwrap_err();
        assert!(matches!(error, SearchError::ResourceLimit { .. }));
        // Failed reservation did not mutate the counters.
        assert_eq!(budget.segment_entries, 10);
        assert_eq!(budget.segment_bytes, 0);
    }

    #[test]
    fn global_plus_segment_byte_sum_is_enforced() {
        // Each budget passes alone; combined they exceed the total.
        let mut budget = CandidateBudget::new(&limits(1_000, 1_000));
        budget.begin_segment().unwrap();
        budget.reserve_segment(1, 600).unwrap();
        budget.reserve_global(300).unwrap();
        let error = budget.reserve_global(200).unwrap_err();
        assert!(matches!(error, SearchError::ResourceLimit { .. }));
        // Atomic: the failed reserve did not change global bytes.
        assert_eq!(budget.global_bytes, 300);
        // Releasing the segment then retrying succeeds.
        budget.release_segment(1, 600).unwrap();
        budget.reserve_global(200).unwrap();
        assert_eq!(budget.global_bytes, 500);
    }

    #[test]
    fn global_byte_boundary_is_exact() {
        let mut budget = CandidateBudget::new(&limits(1_000, 194));
        budget.begin_segment().unwrap();
        budget.reserve_global(97).unwrap();
        budget.reserve_global(97).unwrap();
        assert!(matches!(
            budget.reserve_global(1),
            Err(SearchError::ResourceLimit { .. })
        ));
        assert_eq!(budget.global_bytes, 194);
    }

    #[test]
    fn production_global_bytes_exact_then_one_over_and_release() {
        let mut budget = CandidateBudget::new(&limits(1_000, 100));
        budget.reserve_global_bytes(100).unwrap();
        assert!(matches!(
            budget.reserve_global_bytes(1),
            Err(SearchError::ResourceLimit {
                limit: 100,
                requested: 101
            })
        ));
        // The rejected reservation did not change the counter.
        assert_eq!(budget.global_bytes, 100);
        budget.release_global_bytes(100).unwrap();
        budget.reserve_global_bytes(100).unwrap();
        assert_eq!(budget.global_bytes, 100);
    }

    #[test]
    fn overflow_is_typed_and_atomic() {
        // Constructed directly so the hard-ceiling validation of public limits does
        // not mask the checked-arithmetic paths under test.
        let mut budget = CandidateBudget {
            max_segment_entries: u64::MAX,
            max_total_bytes: u64::MAX,
            global_bytes: 0,
            segment_entries: 0,
            segment_bytes: 0,
        };
        budget.begin_segment().unwrap();
        budget.reserve_segment(u64::MAX, 0).unwrap();
        assert!(matches!(
            budget.reserve_segment(1, 0),
            Err(SearchError::ResourceLimit { .. })
        ));
        assert_eq!(budget.segment_entries, u64::MAX);
        // Segment bytes can also overflow independently; entries must be freed first
        // because the entry bound is already saturated.
        budget.release_segment(u64::MAX, 0).unwrap();
        budget.reserve_segment(0, u64::MAX).unwrap();
        assert!(matches!(
            budget.reserve_segment(0, 1),
            Err(SearchError::ResourceLimit { .. })
        ));
        budget.release_segment(0, u64::MAX).unwrap();
        budget.end_segment().unwrap();

        let mut budget = CandidateBudget {
            max_segment_entries: 10,
            max_total_bytes: u64::MAX,
            global_bytes: 0,
            segment_entries: 0,
            segment_bytes: 0,
        };
        budget.begin_segment().unwrap();
        budget.reserve_global(u64::MAX).unwrap();
        assert!(matches!(
            budget.reserve_global(1),
            Err(SearchError::ResourceLimit { .. })
        ));
        assert_eq!(budget.global_bytes, u64::MAX);
    }

    #[test]
    fn begin_and_end_require_zero() {
        let mut budget = CandidateBudget::new(&limits(10, 1_000));
        budget.begin_segment().unwrap();
        budget.reserve_segment(1, 10).unwrap();
        assert!(matches!(
            budget.begin_segment(),
            Err(SearchError::CorruptIndex { .. })
        ));
        assert!(matches!(
            budget.end_segment(),
            Err(SearchError::CorruptIndex { .. })
        ));
        budget.release_segment(1, 10).unwrap();
        budget.end_segment().unwrap();
        budget.begin_segment().unwrap();
    }

    #[test]
    fn ledger_releases_outstanding_reservations_on_drop() {
        let mut budget = CandidateBudget::new(&limits(100, 10_000));
        {
            let mut ledger = SegmentCandidateLedger::new(&mut budget).unwrap();
            ledger.reserve(5, 100).unwrap();
            ledger.reserve(3, 60).unwrap();
            assert_eq!(ledger.outstanding_entries, 8);
        }
        assert_eq!(budget.segment_entries, 0);
        assert_eq!(budget.segment_bytes, 0);
        budget.begin_segment().unwrap();
    }

    #[test]
    fn release_underflow_is_typed() {
        let mut budget = CandidateBudget::new(&limits(100, 10_000));
        budget.begin_segment().unwrap();
        budget.reserve_segment(1, 10).unwrap();
        assert!(matches!(
            budget.release_segment(2, 10),
            Err(SearchError::CorruptIndex { .. })
        ));
    }

    // A2-01 — segment-to-global transfer is atomic and preserves the total.
    #[test]
    fn a2_01_transfer_is_atomic_and_preserves_total() {
        let mut budget = CandidateBudget::new(&limits(100, 1_000));
        budget.begin_segment().unwrap();
        budget.reserve_segment(3, 300).unwrap();
        let total_before = budget.segment_bytes + budget.global_bytes;
        budget.transfer_segment_to_global(2, 200).unwrap();
        assert_eq!(budget.segment_entries, 1);
        assert_eq!(budget.segment_bytes, 100);
        assert_eq!(budget.global_bytes, 200);
        assert_eq!(budget.segment_bytes + budget.global_bytes, total_before);
        // The ledger mirrors the transfer.
        let mut ledger_budget = CandidateBudget::new(&limits(100, 1_000));
        {
            let mut ledger = SegmentCandidateLedger::new(&mut ledger_budget).unwrap();
            ledger.reserve(3, 300).unwrap();
            ledger.transfer_to_global(2, 200).unwrap();
            assert_eq!(ledger.outstanding_entries, 1);
            assert_eq!(ledger.outstanding_bytes, 100);
            assert!(ledger.finish().is_err(), "one outstanding reservation");
            ledger.release(1, 100).unwrap();
            ledger.finish().unwrap();
        }
        assert_eq!(ledger_budget.global_bytes, 200);
        // A release-then-reserve sequence would transiently drop the total; the
        // atomic transfer never does.
        let mut budget = CandidateBudget::new(&limits(100, 1_000));
        budget.begin_segment().unwrap();
        budget.reserve_segment(1, 300).unwrap();
        budget.release_segment(1, 300).unwrap();
        assert_eq!(budget.segment_bytes + budget.global_bytes, 0);
        budget.reserve_global(300).unwrap();
        assert_eq!(budget.segment_bytes + budget.global_bytes, 300);
    }

    // A2-04 — every rejected transfer leaves all counters unchanged.
    #[test]
    fn a2_04_transfer_rejections_are_atomic() {
        let mut budget = CandidateBudget::new(&limits(100, 1_000));
        budget.begin_segment().unwrap();
        budget.reserve_segment(2, 200).unwrap();
        let snapshot = (
            budget.segment_entries,
            budget.segment_bytes,
            budget.global_bytes,
        );
        assert!(matches!(
            budget.transfer_segment_to_global(3, 200),
            Err(SearchError::CorruptIndex { .. })
        ));
        assert!(matches!(
            budget.transfer_segment_to_global(2, 201),
            Err(SearchError::CorruptIndex { .. })
        ));
        assert_eq!(
            (
                budget.segment_entries,
                budget.segment_bytes,
                budget.global_bytes
            ),
            snapshot
        );
        // Overflow on global bytes is typed and atomic.
        let mut budget = CandidateBudget {
            max_segment_entries: 100,
            max_total_bytes: u64::MAX,
            global_bytes: u64::MAX,
            segment_entries: 1,
            segment_bytes: 10,
        };
        assert!(matches!(
            budget.transfer_segment_to_global(1, 10),
            Err(SearchError::ResourceLimit { .. })
        ));
        assert_eq!(budget.global_bytes, u64::MAX);
        assert_eq!(budget.segment_bytes, 10);
    }

    // A2-05 — a segment reservation that would join an at-limit global fails before mutation.
    #[test]
    fn a2_05_global_plus_segment_boundary_is_atomic() {
        let mut budget = CandidateBudget::new(&limits(100, 1_000));
        budget.begin_segment().unwrap();
        budget.transfer_segment_to_global(0, 0).unwrap();
        budget.reserve_global(700).unwrap();
        budget.reserve_segment(1, 300).unwrap();
        let snapshot = (budget.segment_entries, budget.segment_bytes);
        assert!(matches!(
            budget.reserve_segment(1, 1),
            Err(SearchError::ResourceLimit { .. })
        ));
        assert_eq!((budget.segment_entries, budget.segment_bytes), snapshot);
        assert_eq!(budget.global_bytes, 700);
    }

    // A2-07 — charge records use checked addition.
    #[test]
    fn a2_07_charges_overflow_is_typed() {
        let charges = Charges {
            entries: u64::MAX,
            bytes: 0,
        };
        assert!(matches!(
            charges.add(1, 0),
            Err(SearchError::ResourceLimit { .. })
        ));
        assert_eq!(
            charges,
            Charges {
                entries: u64::MAX,
                bytes: 0
            }
        );
        assert_eq!(
            Charges::ZERO.add(2, 3).unwrap(),
            Charges {
                entries: 2,
                bytes: 3
            }
        );
    }

    /// Test helper: one expanded term whose postings are supplied in ascending
    /// doc-id order (the invariant production decoding guarantees).
    fn term_leaf(field_id: u32, term: &str, docs: &[u64]) -> LeafData {
        LeafData::Term {
            field_id,
            terms: vec![TermPostings {
                term: term.to_owned(),
                postings: docs.iter().map(|doc| (*doc, 1)).collect(),
            }],
        }
    }

    // -----------------------------------------------------------------------
    // PR 15E-B1b — sorted-postings membership (U07–U10)
    // -----------------------------------------------------------------------

    /// One leaf with several expanded terms, each with ascending-doc postings.
    fn term_leaf_multi(field_id: u32, terms: &[(&str, &[u64])]) -> LeafData {
        LeafData::Term {
            field_id,
            terms: terms
                .iter()
                .map(|(term, docs)| TermPostings {
                    term: (*term).to_owned(),
                    postings: docs.iter().map(|doc| (*doc, 1)).collect(),
                })
                .collect(),
        }
    }

    /// Independent reference membership: materialize the union of the supplied
    /// postings into a `BTreeSet` and test it directly. This never consults the
    /// executor's representation.
    fn reference_membership(terms: &[&[u64]], doc_id: u64) -> bool {
        terms.iter().any(|docs| {
            docs.iter()
                .copied()
                .collect::<BTreeSet<u64>>()
                .contains(&doc_id)
        })
    }

    fn assert_membership_matches_oracle(leaf: &LeafData, terms: &[&[u64]], doc_range: u64) {
        for doc_id in 0..doc_range {
            assert_eq!(
                leaf.matches(doc_id),
                reference_membership(terms, doc_id),
                "doc_id {doc_id}"
            );
        }
    }

    // U07 — empty, single-element and boundary vectors.
    #[test]
    fn u07_term_membership_boundaries_match_oracle() {
        // Empty postings never match, including doc 0.
        let empty = term_leaf_multi(0, &[("empty", &[])]);
        assert_membership_matches_oracle(&empty, &[&[]], 8);

        // A single posting at the very first and very last valid doc id.
        let first = term_leaf_multi(0, &[("first", &[0])]);
        assert_membership_matches_oracle(&first, &[&[0]], 8);
        assert!(first.matches(0));
        let last = term_leaf_multi(0, &[("last", &[7])]);
        assert_membership_matches_oracle(&last, &[&[7]], 8);
        assert!(last.matches(7));
        // Immediately past the maximum and one below the first entry.
        assert!(!last.matches(8));
        assert!(!last.matches(u64::MAX));
        assert!(!first.matches(1));

        // Gaps: only the encoded document ids are members.
        let gapped = term_leaf_multi(0, &[("gap", &[0, 3, 4, 9])]);
        assert_membership_matches_oracle(&gapped, &[&[0, 3, 4, 9]], 12);
    }

    // U08 — multiple expanded terms OR together without double counting.
    #[test]
    fn u08_multi_term_or_with_overlapping_postings_matches_oracle() {
        let terms: [&[u64]; 3] = [&[1, 2, 5, 8], &[2, 3, 8], &[0, 8, 9]];
        let leaf = term_leaf_multi(0, &[("a", terms[0]), ("b", terms[1]), ("c", terms[2])]);
        assert_membership_matches_oracle(&leaf, &terms, 12);
        // Overlaps and duplicates in the union do not change membership.
        assert!(leaf.matches(8));
        assert!(leaf.matches(0));
        assert!(!leaf.matches(4));
    }

    // U09 — deterministic generated sparse/dense sets against the reference sets.
    #[test]
    fn u09_seeded_generated_postings_match_reference_sets() {
        // Fixed seed: every case is reproducible from this constant alone.
        let mut state: u64 = 0x5EED_0B1B_0000_0001;
        let mut next = || {
            state = state
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            state >> 11
        };
        for case in 0..256u64 {
            let max_doc = 1 + next() % 40;
            // Alternate dense and sparse generation to cover both profiles.
            let density = if case % 2 == 0 { 3 } else { 9 };
            let mut docs: Vec<u64> = (0..max_doc).filter(|_doc| next() % density == 0).collect();
            docs.sort_unstable();
            docs.dedup();
            let mut second: Vec<u64> = (0..max_doc)
                .filter(|_doc| next() % (density + 2) == 0)
                .collect();
            second.sort_unstable();
            second.dedup();
            let leaf = term_leaf_multi(0, &[("a", &docs), ("b", &second)]);
            assert_membership_matches_oracle(&leaf, &[&docs, &second], max_doc + 2);
        }
    }

    // U10 — the phrase arm is unchanged (set membership over verified matches).
    #[test]
    fn u10_phrase_membership_unchanged() {
        let matched = [2u64, 5, 11];
        let leaf = LeafData::Phrase {
            field_id: 0,
            matches: matched
                .iter()
                .map(|doc_id| PhraseMatch {
                    doc_id: *doc_id,
                    term_freqs: Vec::new(),
                })
                .collect(),
        };
        for doc_id in 0..14 {
            assert_eq!(
                leaf.matches(doc_id),
                matched.contains(&doc_id),
                "doc_id {doc_id}"
            );
        }
        // An empty phrase match set matches nothing.
        let empty = LeafData::Phrase {
            field_id: 0,
            matches: Vec::new(),
        };
        assert!((0..8).all(|doc_id| !empty.matches(doc_id)));
    }

    fn eval_reserved(
        node: &CompiledNode,
        leaves: &[LeafData],
        universe: &BTreeSet<u64>,
        work: &mut SearchWork<'_>,
    ) -> BTreeSet<u64> {
        let mut budget = CandidateBudget::new(&limits(100, 100_000));
        let mut ledger = SegmentCandidateLedger::new(&mut budget).unwrap();
        let reserved = eval_node(node, leaves, universe, &mut ledger, work).unwrap();
        let entries = reserved.entries;
        let set = reserved.set;
        ledger
            .release(
                entries,
                bytes_for_count(entries, SET_BYTES_PER_ENTRY).unwrap(),
            )
            .unwrap();
        ledger.finish().unwrap();
        set
    }

    // A2-08 — Boolean set algebra and peak-entry accounting against a std-set oracle.
    #[test]
    fn a2_08_boolean_set_algebra_and_peak() {
        let leaves = vec![term_leaf(0, "a", &[1, 2]), term_leaf(0, "b", &[2, 3])];
        let universe: BTreeSet<u64> = [1, 2, 3].into_iter().collect();
        let mut work = SearchWork::new(1_000_000, &crate::analysis::NeverCancel);

        let a: BTreeSet<u64> = [1, 2].into_iter().collect();
        let b: BTreeSet<u64> = [2, 3].into_iter().collect();
        let and = eval_reserved(
            &CompiledNode::And(vec![CompiledNode::Leaf(0), CompiledNode::Leaf(1)]),
            &leaves,
            &universe,
            &mut work,
        );
        assert_eq!(and, a.intersection(&b).cloned().collect::<BTreeSet<_>>());
        let or = eval_reserved(
            &CompiledNode::Or(vec![CompiledNode::Leaf(0), CompiledNode::Leaf(1)]),
            &leaves,
            &universe,
            &mut work,
        );
        assert_eq!(or, a.union(&b).cloned().collect::<BTreeSet<_>>());
        let not = eval_reserved(
            &CompiledNode::Not(Box::new(CompiledNode::Leaf(0))),
            &leaves,
            &universe,
            &mut work,
        );
        assert_eq!(
            not,
            universe.difference(&a).cloned().collect::<BTreeSet<_>>()
        );
        let nested = eval_reserved(
            &CompiledNode::Or(vec![
                CompiledNode::And(vec![CompiledNode::Leaf(0), CompiledNode::Leaf(1)]),
                CompiledNode::Not(Box::new(CompiledNode::Leaf(1))),
            ]),
            &leaves,
            &universe,
            &mut work,
        );
        let expected: BTreeSet<u64> = a
            .intersection(&b)
            .cloned()
            .collect::<BTreeSet<_>>()
            .union(&universe.difference(&b).cloned().collect::<BTreeSet<_>>())
            .cloned()
            .collect();
        assert_eq!(nested, expected);

        // A one-entry per-segment bound rejects while a generous bound passes.
        let mut tight = CandidateBudget::new(&limits(1, 100_000));
        let mut ledger = SegmentCandidateLedger::new(&mut tight).unwrap();
        let node = CompiledNode::Or(vec![CompiledNode::Leaf(0), CompiledNode::Leaf(1)]);
        assert!(matches!(
            eval_node(&node, &leaves, &universe, &mut ledger, &mut work),
            Err(SearchError::ResourceLimit { .. })
        ));
    }

    // -----------------------------------------------------------------------
    // T — transactional ledger accounting
    // -----------------------------------------------------------------------

    // T01 — a direct release with valid entries but excessive bytes mutates nothing.
    #[test]
    fn t01_direct_release_is_atomic_on_mixed_underflow() {
        let mut budget = CandidateBudget::new(&limits(100, 100));
        budget.begin_segment().unwrap();
        budget.reserve_segment(2, 10).unwrap();
        assert!(matches!(
            budget.release_segment(1, 11),
            Err(SearchError::CorruptIndex { .. })
        ));
        assert_eq!(budget.segment_entries, 2);
        assert_eq!(budget.segment_bytes, 10);
        // A later valid release still succeeds.
        budget.release_segment(2, 10).unwrap();
        budget.end_segment().unwrap();
    }

    // T02 — ledger release preflights the ledger-local counters before the budget.
    #[test]
    fn t02_ledger_release_preflights_before_budget_mutation() {
        let mut budget = CandidateBudget::new(&limits(100, 100));
        let mut ledger = SegmentCandidateLedger::new(&mut budget).unwrap();
        ledger.reserve(2, 10).unwrap();
        // Inject an inconsistent local counter (fewer outstanding entries).
        ledger.outstanding_entries = 1;
        assert!(matches!(
            ledger.release(2, 5),
            Err(SearchError::CorruptIndex { .. })
        ));
        assert_eq!(ledger.budget.segment_entries, 2);
        assert_eq!(ledger.budget.segment_bytes, 10);
        assert_eq!(ledger.outstanding_entries, 1);
        assert_eq!(ledger.outstanding_bytes, 10);
    }

    // T03 — transfer preflights both owners before any mutation.
    #[test]
    fn t03_transfer_preflights_ledger_state() {
        let mut budget = CandidateBudget::new(&limits(100, 1_000));
        let mut ledger = SegmentCandidateLedger::new(&mut budget).unwrap();
        ledger.reserve(2, 10).unwrap();
        ledger.outstanding_bytes = 5;
        assert!(matches!(
            ledger.transfer_to_global(1, 10),
            Err(SearchError::CorruptIndex { .. })
        ));
        assert_eq!(ledger.budget.segment_entries, 2);
        assert_eq!(ledger.budget.segment_bytes, 10);
        assert_eq!(ledger.budget.global_bytes, 0);
        assert_eq!(ledger.outstanding_entries, 2);
        assert_eq!(ledger.outstanding_bytes, 5);
    }

    // T04 — reserve rejects an inconsistent ledger without touching the budget.
    #[test]
    fn t04_reserve_preflights_ledger_state() {
        let mut budget = CandidateBudget::new(&limits(100, 1_000));
        let mut ledger = SegmentCandidateLedger::new(&mut budget).unwrap();
        ledger.reserve(2, 10).unwrap();
        ledger.outstanding_entries = u64::MAX;
        assert!(matches!(
            ledger.reserve(1, 1),
            Err(SearchError::CorruptIndex { .. })
        ));
        assert_eq!(ledger.budget.segment_entries, 2);
        assert_eq!(ledger.budget.segment_bytes, 10);
    }

    // T05 — checked overflow in reserve/transfer is typed and atomic.
    #[test]
    fn t05_near_max_overflow_is_typed_and_atomic() {
        let mut budget = CandidateBudget {
            max_segment_entries: u64::MAX,
            max_total_bytes: u64::MAX,
            global_bytes: 0,
            segment_entries: 0,
            segment_bytes: 0,
        };
        let mut ledger = SegmentCandidateLedger::new(&mut budget).unwrap();
        ledger.reserve(u64::MAX, 0).unwrap();
        assert!(matches!(
            ledger.reserve(1, 0),
            Err(SearchError::ResourceLimit { .. })
        ));
        assert_eq!(ledger.budget.segment_entries, u64::MAX);
        assert_eq!(ledger.outstanding_entries, u64::MAX);
        assert!(matches!(
            ledger.transfer_to_global(1, 1),
            Err(SearchError::CorruptIndex { .. })
        ));
        assert_eq!(ledger.budget.global_bytes, 0);
    }

    // T06 — a valid sequence reaches zero with global bytes retained.
    #[test]
    fn t06_valid_sequence_reaches_consistent_zero() {
        let mut budget = CandidateBudget::new(&limits(100, 1_000));
        let mut ledger = SegmentCandidateLedger::new(&mut budget).unwrap();
        ledger.reserve(2, 10).unwrap();
        ledger.release(1, 4).unwrap();
        ledger.reserve(3, 6).unwrap();
        ledger.transfer_to_global(2, 8).unwrap();
        ledger.release(2, 4).unwrap();
        ledger.finish().unwrap();
        assert_eq!(ledger.budget.segment_entries, 0);
        assert_eq!(ledger.budget.segment_bytes, 0);
        assert_eq!(ledger.budget.global_bytes, 8);
    }

    // T07 — seeded operation sequence against an independent tuple model.
    #[test]
    fn t07_seeded_transactions_match_tuple_model() {
        #[derive(Clone, Copy, Debug)]
        enum Op {
            Reserve(u64, u64),
            Release(u64, u64),
            Transfer(u64, u64),
        }
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        struct Model {
            global: u64,
            seg_e: u64,
            seg_b: u64,
            out_e: u64,
            out_b: u64,
        }
        const MAX_E: u64 = 50;
        const MAX_B: u64 = 300;
        let mut rng_state: u64 = 0xA303_0000_0000_0001;
        let mut next = move || {
            rng_state = rng_state
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            rng_state >> 33
        };
        let mut budget = CandidateBudget::new(&limits(MAX_E, MAX_B));
        let mut ledger = SegmentCandidateLedger::new(&mut budget).unwrap();
        let mut model = Model {
            global: 0,
            seg_e: 0,
            seg_b: 0,
            out_e: 0,
            out_b: 0,
        };

        let apply = |model: &mut Model, op: Op| -> bool {
            let consistent = model.out_e == model.seg_e && model.out_b == model.seg_b;
            match op {
                Op::Reserve(e, b) => {
                    if !consistent {
                        return false;
                    }
                    let (Some(ne), Some(nb), Some(oe), Some(ob)) = (
                        model.seg_e.checked_add(e),
                        model.seg_b.checked_add(b),
                        model.out_e.checked_add(e),
                        model.out_b.checked_add(b),
                    ) else {
                        return false;
                    };
                    let Some(total) = model.global.checked_add(nb) else {
                        return false;
                    };
                    if ne > MAX_E || total > MAX_B {
                        return false;
                    }
                    model.seg_e = ne;
                    model.seg_b = nb;
                    model.out_e = oe;
                    model.out_b = ob;
                    true
                }
                Op::Release(e, b) => {
                    if consistent
                        && e <= model.seg_e
                        && e <= model.out_e
                        && b <= model.seg_b
                        && b <= model.out_b
                    {
                        model.seg_e -= e;
                        model.seg_b -= b;
                        model.out_e -= e;
                        model.out_b -= b;
                        true
                    } else {
                        false
                    }
                }
                Op::Transfer(e, b) => {
                    if consistent
                        && e <= model.seg_e
                        && e <= model.out_e
                        && b <= model.seg_b
                        && b <= model.out_b
                    {
                        let new_global = model.global.checked_add(b);
                        let new_seg_b = model.seg_b - b;
                        let total = new_global.and_then(|g| g.checked_add(new_seg_b));
                        if let (Some(g), Some(t)) = (new_global, total) {
                            if t <= MAX_B {
                                model.global = g;
                                model.seg_e -= e;
                                model.seg_b = new_seg_b;
                                model.out_e -= e;
                                model.out_b -= b;
                                return true;
                            }
                        }
                        false
                    } else {
                        false
                    }
                }
            }
        };

        // Seed a non-zero consistent state.
        assert!(apply(&mut model, Op::Reserve(10, 100)));
        ledger.reserve(10, 100).unwrap();

        for step in 0..300 {
            let op = match next() % 3 {
                0 => Op::Reserve(next() % 9, next() % 31),
                1 => Op::Release(next() % 9, next() % 31),
                _ => Op::Transfer(next() % 9, next() % 31),
            };
            let expected = apply(&mut model, op);
            let actual = match op {
                Op::Reserve(e, b) => ledger.reserve(e, b),
                Op::Release(e, b) => ledger.release(e, b),
                Op::Transfer(e, b) => ledger.transfer_to_global(e, b),
            };
            assert_eq!(actual.is_ok(), expected, "step {step} op {op:?}");
            assert_eq!(
                ledger.budget.global_bytes, model.global,
                "step {step} global"
            );
            assert_eq!(
                ledger.budget.segment_entries, model.seg_e,
                "step {step} seg_e"
            );
            assert_eq!(
                ledger.budget.segment_bytes, model.seg_b,
                "step {step} seg_b"
            );
            assert_eq!(ledger.outstanding_entries, model.out_e, "step {step} out_e");
            assert_eq!(ledger.outstanding_bytes, model.out_b, "step {step} out_b");
        }
    }

    // T08 — Drop cleans up consistent state and never fabricates a repair.
    #[test]
    fn t08_drop_cleanup_and_injected_inconsistency() {
        // Consistent state cleans up fully.
        let mut budget = CandidateBudget::new(&limits(100, 1_000));
        {
            let mut ledger = SegmentCandidateLedger::new(&mut budget).unwrap();
            ledger.reserve(2, 10).unwrap();
        }
        assert_eq!(budget.segment_entries, 0);
        assert_eq!(budget.segment_bytes, 0);
        budget.begin_segment().unwrap();

        // Injected inconsistency cannot silently touch unrelated global bytes.
        let mut budget = CandidateBudget::new(&limits(100, 1_000));
        {
            let mut ledger = SegmentCandidateLedger::new(&mut budget).unwrap();
            ledger.reserve(2, 10).unwrap();
            ledger.outstanding_entries = 1;
            assert!(ledger.release(2, 10).is_err());
        }
        assert_eq!(budget.global_bytes, 0);
        assert_eq!(budget.segment_entries, 1);
    }
    // C1 — candidate local preflight/commit transactional primitives.
    #[test]
    fn c1_local_segment_exact_then_one_over_atomic() {
        let mut budget = CandidateBudget::new(&limits(100, 100));
        budget.reserve_segment(100, 50).unwrap();
        let snapshot = (
            budget.segment_entries,
            budget.segment_bytes,
            budget.global_bytes,
        );
        assert_eq!(snapshot, (100, 50, 0));
        // Entry ceiling one-over.
        assert!(budget.reserve_segment(1, 0).is_err());
        assert_eq!(
            (
                budget.segment_entries,
                budget.segment_bytes,
                budget.global_bytes
            ),
            snapshot
        );
        // Byte ceiling one-over.
        assert!(budget.preflight_segment(0, 51).is_err());
        assert_eq!(
            (
                budget.segment_entries,
                budget.segment_bytes,
                budget.global_bytes
            ),
            snapshot
        );
    }

    #[test]
    fn c1_global_exact_then_one_over_atomic() {
        let mut budget = CandidateBudget::new(&limits(100, 100));
        budget.reserve_global_bytes(100).unwrap();
        assert_eq!(budget.global_bytes, 100);
        assert!(budget.reserve_global_bytes(1).is_err());
        assert_eq!(budget.global_bytes, 100);
    }

    #[test]
    fn c1_overflow_atomic() {
        let budget = CandidateBudget {
            max_segment_entries: u64::MAX,
            max_total_bytes: u64::MAX,
            global_bytes: u64::MAX,
            segment_entries: 0,
            segment_bytes: 0,
        };
        assert!(budget.preflight_global_bytes(1).is_err());
        assert_eq!(budget.global_bytes, u64::MAX);
        assert!(budget.preflight_segment(0, 1).is_err());
        assert_eq!(budget.segment_bytes, 0);
        assert_eq!(budget.global_bytes, u64::MAX);
    }

    #[test]
    fn c1_release_underflow_atomic() {
        let mut budget = CandidateBudget {
            max_segment_entries: 100,
            max_total_bytes: 100,
            global_bytes: 10,
            segment_entries: 5,
            segment_bytes: 5,
        };
        assert!(budget.release_global_bytes(11).is_err());
        assert_eq!(budget.global_bytes, 10);
        assert!(budget.release_segment(6, 0).is_err());
        assert_eq!(budget.segment_entries, 5);
        assert!(budget.release_segment(0, 6).is_err());
        assert_eq!(budget.segment_bytes, 5);
    }

    #[test]
    fn c1_existing_callers_parity() {
        let mut combined = CandidateBudget::new(&limits(100, 1_000));
        combined.reserve_global_bytes(50).unwrap();
        combined.reserve_segment(3, 40).unwrap();

        let mut split = CandidateBudget::new(&limits(100, 1_000));
        split.preflight_global_bytes(50).unwrap();
        split.commit_global_bytes(50);
        split.preflight_segment(3, 40).unwrap();
        split.commit_segment(3, 40);

        assert_eq!(combined.global_bytes, split.global_bytes);
        assert_eq!(combined.segment_entries, split.segment_entries);
        assert_eq!(combined.segment_bytes, split.segment_bytes);
    }
    // C2 — segment ledger ephemeral batch-memory sink.
    #[test]
    fn c2_segment_exact_and_one_over_atomic() {
        let mut meter = super::super::batch_meter::BatchMemoryMeter::new(100);
        let mut budget = CandidateBudget::new(&limits(100, 1_000));
        {
            let mut scope = super::super::memory::SlotMemoryScope::new(&mut meter);
            let mut ledger = SegmentCandidateLedger::new(&mut budget).unwrap();
            ledger
                .reserve_with_memory(1, 100, Some(&mut scope))
                .unwrap();
            assert_eq!(scope.temporary_bytes(), 100);
            // Local would allow 101 bytes; batch rejects first.
            assert!(ledger.reserve_with_memory(0, 1, Some(&mut scope)).is_err());
            assert_eq!(scope.temporary_bytes(), 100);
            ledger
                .release_with_memory(1, 100, Some(&mut scope))
                .unwrap();
            assert_eq!(scope.temporary_bytes(), 0);
            ledger.finish().unwrap();
        }
        assert_eq!(meter.current(), 0);
    }

    #[test]
    fn c2_local_reject_no_batch_change() {
        let mut meter = super::super::batch_meter::BatchMemoryMeter::new(1_000);
        let mut budget = CandidateBudget::new(&limits(100, 10));
        {
            let mut scope = super::super::memory::SlotMemoryScope::new(&mut meter);
            let mut ledger = SegmentCandidateLedger::new(&mut budget).unwrap();
            ledger.reserve_with_memory(1, 10, Some(&mut scope)).unwrap();
            assert!(ledger.reserve_with_memory(0, 1, Some(&mut scope)).is_err());
            assert_eq!(scope.temporary_bytes(), 10);
        }
        // Scope drop releases the batch reservation without a leak.
        assert_eq!(meter.current(), 0);
    }

    #[test]
    fn c2_release_underflow_no_mutation() {
        let mut meter = super::super::batch_meter::BatchMemoryMeter::new(100);
        let mut budget = CandidateBudget::new(&limits(100, 100));
        {
            let mut scope = super::super::memory::SlotMemoryScope::new(&mut meter);
            let mut ledger = SegmentCandidateLedger::new(&mut budget).unwrap();
            ledger.reserve_with_memory(1, 10, Some(&mut scope)).unwrap();
            assert!(ledger.release_with_memory(2, 10, Some(&mut scope)).is_err());
            assert_eq!(scope.temporary_bytes(), 10);
        }
        assert_eq!(meter.current(), 0);
    }

    #[test]
    fn c2_two_segment_reuse_single_scope() {
        let mut meter = super::super::batch_meter::BatchMemoryMeter::new(100);
        let mut budget = CandidateBudget::new(&limits(100, 100));
        {
            let mut scope = super::super::memory::SlotMemoryScope::new(&mut meter);
            for _ in 0..2 {
                let mut ledger = SegmentCandidateLedger::new(&mut budget).unwrap();
                ledger.reserve_with_memory(1, 10, Some(&mut scope)).unwrap();
                assert_eq!(scope.temporary_bytes(), 10);
                ledger.release_with_memory(1, 10, Some(&mut scope)).unwrap();
                assert_eq!(scope.temporary_bytes(), 0);
                ledger.finish().unwrap();
            }
        }
        assert_eq!(meter.current(), 0);
    }

    #[test]
    fn c2_standalone_none_parity() {
        let mut local = CandidateBudget::new(&limits(100, 1_000));
        let mut none = CandidateBudget::new(&limits(100, 1_000));
        {
            let mut ledger = SegmentCandidateLedger::new(&mut local).unwrap();
            ledger.reserve(2, 20).unwrap();
            ledger.release(2, 20).unwrap();
            ledger.finish().unwrap();
        }
        {
            let mut ledger = SegmentCandidateLedger::new(&mut none).unwrap();
            ledger.reserve_with_memory(2, 20, None).unwrap();
            ledger.release_with_memory(2, 20, None).unwrap();
            ledger.finish().unwrap();
        }
        assert_eq!(local.segment_entries, none.segment_entries);
        assert_eq!(local.segment_bytes, none.segment_bytes);
        assert_eq!(local.global_bytes, none.global_bytes);
    }
    // C2 acceptance — postings materialization uses the batch sink.
    #[test]
    fn c2_postings_exact_and_one_over() {
        // 3 live docs and 3 term postings; independent constants.
        let live = 3 * LIVE_SET_BYTES_PER_ENTRY;
        let postings = 3 * TERM_POSTING_BYTES;

        // Exact peak (live + postings) succeeds.
        let mut meter = super::super::batch_meter::BatchMemoryMeter::new(live + postings);
        let mut budget = CandidateBudget::new(&limits(100, 10_000));
        {
            let mut scope = super::super::memory::SlotMemoryScope::new(&mut meter);
            let mut ledger = SegmentCandidateLedger::new(&mut budget).unwrap();
            ledger
                .reserve_with_memory(3, live, Some(&mut scope))
                .unwrap();
            ledger
                .reserve_with_memory(3, postings, Some(&mut scope))
                .unwrap();
            assert_eq!(scope.temporary_bytes(), live + postings);
            ledger
                .release_with_memory(3, postings, Some(&mut scope))
                .unwrap();
            ledger
                .release_with_memory(3, live, Some(&mut scope))
                .unwrap();
            ledger.finish().unwrap();
        }
        assert_eq!(meter.current(), 0);

        // One byte under the peak rejects the postings reservation atomically.
        let mut meter = super::super::batch_meter::BatchMemoryMeter::new(live + postings - 1);
        let mut budget = CandidateBudget::new(&limits(100, 10_000));
        {
            let mut scope = super::super::memory::SlotMemoryScope::new(&mut meter);
            let mut ledger = SegmentCandidateLedger::new(&mut budget).unwrap();
            ledger
                .reserve_with_memory(3, live, Some(&mut scope))
                .unwrap();
            assert!(
                ledger
                    .reserve_with_memory(3, postings, Some(&mut scope))
                    .is_err()
            );
            assert_eq!(scope.temporary_bytes(), live);
            // Local still owns the live reservation; release succeeds.
            ledger
                .release_with_memory(3, live, Some(&mut scope))
                .unwrap();
            ledger.finish().unwrap();
        }
        assert_eq!(meter.current(), 0);
    }

    // C2 acceptance — phrase scratch uses the batch sink and cleans up.
    #[test]
    fn c2_phrase_scratch_exact_and_one_over() {
        let mut meter = super::super::batch_meter::BatchMemoryMeter::new(PHRASE_SCRATCH_REF_BYTES);
        let mut budget = CandidateBudget::new(&limits(100, 10_000));
        {
            let mut scope = super::super::memory::SlotMemoryScope::new(&mut meter);
            let mut ledger = SegmentCandidateLedger::new(&mut budget).unwrap();
            {
                let mut scratch = PhraseScratch::new(&mut ledger);
                scratch
                    .reserve(1, PHRASE_SCRATCH_REF_BYTES, Some(&mut scope))
                    .unwrap();
                assert_eq!(scope.temporary_bytes(), PHRASE_SCRATCH_REF_BYTES);
                assert!(scratch.reserve(1, 1, Some(&mut scope)).is_err());
                assert_eq!(scope.temporary_bytes(), PHRASE_SCRATCH_REF_BYTES);
                scratch
                    .release(1, PHRASE_SCRATCH_REF_BYTES, Some(&mut scope))
                    .unwrap();
                assert_eq!(scope.temporary_bytes(), 0);
            }
            ledger.finish().unwrap();
        }
        assert_eq!(meter.current(), 0);
    }

    // C2 acceptance — scored-map materialization uses the batch sink.
    #[test]
    fn c2_scored_map_exact_and_one_over() {
        let matched = SET_BYTES_PER_ENTRY;
        let scored = SCORED_MAP_BYTES_PER_ENTRY;
        let exact = matched + scored;

        let mut meter = super::super::batch_meter::BatchMemoryMeter::new(exact);
        let mut budget = CandidateBudget::new(&limits(100, 10_000));
        {
            let mut scope = super::super::memory::SlotMemoryScope::new(&mut meter);
            let mut ledger = SegmentCandidateLedger::new(&mut budget).unwrap();
            ledger
                .reserve_with_memory(1, matched, Some(&mut scope))
                .unwrap();
            ledger
                .reserve_with_memory(1, scored, Some(&mut scope))
                .unwrap();
            assert_eq!(scope.temporary_bytes(), exact);
            ledger
                .release_with_memory(1, scored, Some(&mut scope))
                .unwrap();
            ledger
                .release_with_memory(1, matched, Some(&mut scope))
                .unwrap();
            ledger.finish().unwrap();
        }
        assert_eq!(meter.current(), 0);

        let mut meter = super::super::batch_meter::BatchMemoryMeter::new(exact - 1);
        let mut budget = CandidateBudget::new(&limits(100, 10_000));
        {
            let mut scope = super::super::memory::SlotMemoryScope::new(&mut meter);
            let mut ledger = SegmentCandidateLedger::new(&mut budget).unwrap();
            ledger
                .reserve_with_memory(1, matched, Some(&mut scope))
                .unwrap();
            assert!(
                ledger
                    .reserve_with_memory(1, scored, Some(&mut scope))
                    .is_err()
            );
            assert_eq!(scope.temporary_bytes(), matched);
            ledger
                .release_with_memory(1, matched, Some(&mut scope))
                .unwrap();
            ledger.finish().unwrap();
        }
        assert_eq!(meter.current(), 0);
    }

    // C2 acceptance — cancellation abandons phrase scratch; the slot scope
    // releases the batch charge even though PhraseScratch::Drop is local-only.
    #[test]
    fn c2_cancel_phrase_cleanup() {
        let mut meter = super::super::batch_meter::BatchMemoryMeter::new(100);
        let mut budget = CandidateBudget::new(&limits(100, 1_000));
        {
            let mut scope = super::super::memory::SlotMemoryScope::new(&mut meter);
            {
                let mut ledger = SegmentCandidateLedger::new(&mut budget).unwrap();
                {
                    let mut scratch = PhraseScratch::new(&mut ledger);
                    scratch
                        .reserve(1, PHRASE_SCRATCH_DOC_BYTES, Some(&mut scope))
                        .unwrap();
                    // Abandon without explicit release (cancellation path).
                }
                // PhraseScratch::Drop released the local charge only.
            }
            // Slot scope releases the remaining batch temporary charge.
        }
        assert_eq!(meter.current(), 0);
    }

    /// Deterministic cancellation object for polling-parity tests. Its counter is
    /// not a timer: it only controls when `is_cancelled` first returns `true`.
    struct B2PollCancel {
        checks: std::cell::Cell<usize>,
        fail_at: usize,
    }

    impl crate::analysis::Cancellation for B2PollCancel {
        fn is_cancelled(&self) -> bool {
            let before = self.checks.get();
            self.checks.set(before + 1);
            before >= self.fail_at
        }
    }

    /// Test-only preserved copy of the historical bitmap-recounting helper body.
    /// Used solely to compare cancellation-poll schedules; never production code.
    fn b2_legacy_recount_for_test(live: &[bool], meter: &MixedWorkMeter<'_>) -> SearchResult<u64> {
        meter.check_cancelled()?;
        let mut count: u64 = 0;
        for chunk in live.chunks(EXAMINATION_COUNT_CHUNK) {
            for flag in chunk {
                if *flag {
                    count = count.checked_add(1).ok_or(SearchError::ResourceLimit {
                        limit: u64::MAX,
                        requested: u64::MAX,
                    })?;
                }
            }
            meter.check_cancelled()?;
        }
        meter.check_cancelled()?;
        Ok(count)
    }

    // PERF-05-B2 U04: the reuse helper returns the verified count at every chunk
    // edge (empty, exact chunk, one over, multiples) for dead/live/mixed bitmaps.
    #[test]
    fn b2_u04_count_helper_chunk_edges() {
        use crate::analysis::NeverCancel;
        for slots in [0usize, 1, 4095, 4096, 4097, 8192, 8193] {
            let patterns = [
                vec![false; slots],
                vec![true; slots],
                (0..slots).map(|index| index % 5 != 0).collect::<Vec<_>>(),
            ];
            for flags in patterns {
                let expected = flags.iter().filter(|flag| **flag).count() as u64;
                let meter = MixedWorkMeter::new(u64::MAX, u64::MAX, u64::MAX, &NeverCancel);
                let count = effective_live_examination_count(&flags, expected, &meter)
                    .expect("verified count");
                assert_eq!(count, expected, "slots={slots}");
            }
        }
    }

    // PERF-05-B2 U05: the logical charge still equals the exact number of
    // effective-live flags, not the bitmap slot count or a postings count.
    #[test]
    fn b2_u05_helper_preserves_work_charge() {
        use crate::analysis::NeverCancel;
        for slots in [0usize, 1, 4095, 4096, 4097, 8192, 8193] {
            let flags: Vec<bool> = (0..slots).map(|index| index % 4 != 0).collect();
            let expected = flags.iter().filter(|flag| **flag).count() as u64;

            let mut meter = MixedWorkMeter::new(u64::MAX, u64::MAX, u64::MAX, &NeverCancel);
            let count =
                effective_live_examination_count(&flags, expected, &meter).expect("verified count");
            if count > 0 {
                meter.charge_lexical(count).expect("charge");
            }
            assert_eq!(count, expected, "slots={slots}");
            assert_eq!(meter.total_used(), expected, "slots={slots}");
        }

        // Exact limit passes; one below is a typed ResourceLimit.
        let flags = vec![true; 10];
        let expected = 10u64;
        let mut exact = MixedWorkMeter::new(expected, u64::MAX, u64::MAX, &NeverCancel);
        let count = effective_live_examination_count(&flags, expected, &exact).expect("count");
        exact.charge_lexical(count).expect("exact limit");
        assert_eq!(exact.total_used(), expected);

        let mut tight = MixedWorkMeter::new(expected - 1, u64::MAX, u64::MAX, &NeverCancel);
        let count = effective_live_examination_count(&flags, expected, &tight).expect("count");
        assert!(matches!(
            tight.charge_lexical(count),
            Err(SearchError::ResourceLimit { .. })
        ));

        // All-dead: no charge at all.
        let flags = vec![false; 4097];
        let mut meter = MixedWorkMeter::new(u64::MAX, u64::MAX, u64::MAX, &NeverCancel);
        let count = effective_live_examination_count(&flags, 0, &meter).expect("count");
        if count > 0 {
            meter.charge_lexical(count).expect("charge");
        }
        assert_eq!(count, 0);
        assert_eq!(meter.total_used(), 0);
    }

    // PERF-05-B2 U06: reuse helper and the preserved legacy recount perform the
    // same cancellation polls in the same order at every chunk edge.
    #[test]
    fn b2_u06_cancel_poll_schedule_same_as_legacy() {
        // Expected successful cancellation checks: leading + per chunk + trailing.
        let cases = [
            (0usize, 2usize),
            (1, 3),
            (4095, 3),
            (4096, 3),
            (4097, 4),
            (8192, 4),
            (8193, 5),
        ];
        for (slots, required) in cases {
            let flags: Vec<bool> = (0..slots).map(|index| index % 3 != 0).collect();
            let expected = flags.iter().filter(|flag| **flag).count() as u64;
            for fail_at in 0..=(required + 1) {
                let old_cancel = B2PollCancel {
                    checks: std::cell::Cell::new(0),
                    fail_at,
                };
                let old_meter = MixedWorkMeter::new(u64::MAX, u64::MAX, u64::MAX, &old_cancel);
                let old = b2_legacy_recount_for_test(&flags, &old_meter);

                let new_cancel = B2PollCancel {
                    checks: std::cell::Cell::new(0),
                    fail_at,
                };
                let new_meter = MixedWorkMeter::new(u64::MAX, u64::MAX, u64::MAX, &new_cancel);
                let new = effective_live_examination_count(&flags, expected, &new_meter);

                match (&old, &new) {
                    (Ok(old_count), Ok(new_count)) => {
                        assert_eq!(*old_count, expected);
                        assert_eq!(*new_count, expected);
                        // With no cancellation triggered, exactly `required` polls ran.
                        assert_eq!(old_cancel.checks.get(), required);
                        assert_eq!(new_cancel.checks.get(), required);
                    }
                    (Err(SearchError::Cancelled), Err(SearchError::Cancelled)) => {}
                    _ => panic!(
                        "divergent outcomes slots={slots} fail_at={fail_at}: old={old:?} new={new:?}"
                    ),
                }
                assert_eq!(
                    old_cancel.checks.get(),
                    new_cancel.checks.get(),
                    "poll count divergence slots={slots} fail_at={fail_at}"
                );
            }
        }
    }

    /// Test-only adapter: drive the real production `score_segment` from either a
    /// `BTreeSet` or a `Vec` exact-sized iterator, then release the real reservation.
    fn b3_score_from_iterator<'a>(
        ids: impl ExactSizeIterator<Item = &'a u64>,
        leaf_data: &[LeafData],
        stats: &SnapshotStats<'_>,
        positive: &BTreeSet<usize>,
    ) -> (Vec<(u64, u64)>, Charges) {
        let limits = SearchLimits::default();
        let mut budget = CandidateBudget::new(&limits);
        let mut ledger = SegmentCandidateLedger::new(&mut budget).unwrap();
        let (scored, charges) =
            score_segment(ids, leaf_data, stats, 0, positive, &mut ledger, None).unwrap();
        let result_bits = scored
            .into_iter()
            .map(|(doc_id, score)| (doc_id, score.to_bits()))
            .collect::<Vec<_>>();
        ledger.release(charges.entries, charges.bytes).unwrap();
        ledger.finish().unwrap();
        (result_bits, charges)
    }

    // PERF-05-B3 U01: one scorer accepts the sibling BTreeSet iterator and the new
    // unified ordered-Vec iterator with identical keys, zero scores and charges.
    #[test]
    fn b3_u01_scorer_accepts_tree_and_vec_iterators() {
        use crate::analysis::NeverCancel;

        let cancel = NeverCancel;
        let limits = SearchLimits::default();
        let readers: [&SegmentReader; 0] = [];
        let live: Vec<Rc<Vec<bool>>> = Vec::new();
        let terms: crate::search::score::QueryTerms = BTreeMap::new();
        let mut work = SearchWork::new(limits.max_total_work_units(), &cancel);
        let stats = compute_stats(&readers, &live, &[], &terms, &limits, &mut work, &cancel)
            .expect("empty scoring stats");
        let positive = BTreeSet::<usize>::new();
        let leaves: Vec<LeafData> = Vec::new();
        let cases: [&[u64]; 4] = [&[], &[0], &[0, 3, 9], &[0, 1, 2, 3]];

        for case in cases {
            let ordered = case.to_vec();
            let tree: BTreeSet<u64> = ordered.iter().copied().collect();
            let (from_tree, tree_charge) =
                b3_score_from_iterator(tree.iter(), &leaves, &stats, &positive);
            let (from_vec, vec_charge) =
                b3_score_from_iterator(ordered.iter(), &leaves, &stats, &positive);
            let expected: Vec<(u64, u64)> =
                case.iter().map(|doc| (*doc, 0.0f64.to_bits())).collect();
            assert_eq!(from_tree, expected);
            assert_eq!(from_vec, expected);
            assert_eq!(tree_charge, vec_charge);
            assert_eq!(vec_charge.entries, case.len() as u64);
            assert_eq!(
                vec_charge.bytes,
                case.len() as u64 * SCORED_MAP_BYTES_PER_ENTRY
            );
        }
    }

    // PERF-05-B3 U02: real decoded postings over the real norms fixture produce
    // bit-identical BM25 from the BTreeSet and ordered-Vec iterator sources.
    #[test]
    fn b3_u02_positive_bm25_tree_and_vec_score_bits_match() {
        use crate::analysis::NeverCancel;
        use crate::segment::SegmentLimits;

        const NORMS: &[u8] = include_bytes!("../../tests/fixtures/segment/golden_norms.seg");
        let reader = SegmentReader::open(NORMS.to_vec(), SegmentLimits::default()).unwrap();
        let field_id = reader.schema().field_id("title").expect("title field");
        let cancel = NeverCancel;
        let limits = SearchLimits::default();
        let readers = [&reader];
        let live = vec![Rc::new(vec![true; reader.doc_count() as usize])];
        let mut terms: crate::search::score::QueryTerms = BTreeMap::new();
        terms.insert(field_id, BTreeSet::from(["hello".to_owned()]));
        let mut work = SearchWork::new(limits.max_total_work_units(), &cancel);
        let stats = compute_stats(
            &readers,
            &live,
            &[field_id],
            &terms,
            &limits,
            &mut work,
            &cancel,
        )
        .expect("real field norms");

        let mut source = reader
            .postings(field_id, "hello")
            .unwrap()
            .expect("hello postings");
        let mut postings: Vec<(u64, u64)> = Vec::new();
        while let Some(posting) = source.next_with(&cancel).unwrap() {
            postings.push((posting.doc_id, posting.freq));
        }
        assert!(!postings.is_empty());
        let ordered: Vec<u64> = postings.iter().map(|(doc_id, _)| *doc_id).collect();
        let tree: BTreeSet<u64> = ordered.iter().copied().collect();
        assert_eq!(tree.len(), ordered.len());
        let leaf_data = vec![LeafData::Term {
            field_id,
            terms: vec![TermPostings {
                term: "hello".to_owned(),
                postings,
            }],
        }];
        let positive = BTreeSet::from([0usize]);

        let (tree_bits, tree_charge) =
            b3_score_from_iterator(tree.iter(), &leaf_data, &stats, &positive);
        let (vec_bits, vec_charge) =
            b3_score_from_iterator(ordered.iter(), &leaf_data, &stats, &positive);
        assert_eq!(tree_bits, vec_bits);
        assert_eq!(tree_charge, vec_charge);
        assert_eq!(vec_charge.entries, ordered.len() as u64);
        assert!(
            tree_bits
                .iter()
                .all(|(_, bits)| f64::from_bits(*bits).is_finite())
        );
        assert!(
            tree_bits
                .iter()
                .all(|(_, bits)| f64::from_bits(*bits) > 0.0)
        );
    }

    /// Test-only adapter: run the generic `score_segment` under the evaluator's
    /// modeled protocol (48-byte matched reservation, then 64-byte scored).
    fn b4_generic_scored_bits_result(
        ids: &[u64],
        leaf_data: &[LeafData],
        stats: &SnapshotStats<'_>,
        positive: &BTreeSet<usize>,
    ) -> SearchResult<(Vec<(u64, u64)>, Charges)> {
        let limits = SearchLimits::default();
        let mut budget = CandidateBudget::new(&limits);
        let mut ledger = SegmentCandidateLedger::new(&mut budget).unwrap();
        let entries = ids.len() as u64;
        let bytes = bytes_for_count(entries, SET_BYTES_PER_ENTRY)?;
        ledger.reserve(entries, bytes)?;
        let (scored, charges) =
            score_segment(ids.iter(), leaf_data, stats, 0, positive, &mut ledger, None)?;
        let bits = scored
            .into_iter()
            .map(|(doc_id, score)| (doc_id, score.to_bits()))
            .collect();
        ledger.release(entries, bytes)?;
        ledger.release(charges.entries, charges.bytes)?;
        ledger.finish()?;
        Ok((bits, charges))
    }

    fn b4_generic_scored_bits(
        ids: &[u64],
        leaf_data: &[LeafData],
        stats: &SnapshotStats<'_>,
        positive: &BTreeSet<usize>,
    ) -> (Vec<(u64, u64)>, Charges) {
        b4_generic_scored_bits_result(ids, leaf_data, stats, positive).unwrap()
    }

    /// Test-only adapter: run the B4 strict single-term helper under the same
    /// matched-then-scored modeled reservation protocol.
    fn b4_single_term_scored_bits_result(
        pairs: &[(u64, u64)],
        field_id: u32,
        term: &str,
        stats: &SnapshotStats<'_>,
        positive: &BTreeSet<usize>,
    ) -> SearchResult<(Vec<(u64, u64)>, Charges)> {
        let limits = SearchLimits::default();
        let mut budget = CandidateBudget::new(&limits);
        let mut ledger = SegmentCandidateLedger::new(&mut budget).unwrap();
        let entries = pairs.len() as u64;
        let bytes = bytes_for_count(entries, SET_BYTES_PER_ENTRY)?;
        ledger.reserve(entries, bytes)?;
        let (scored, charges) = score_single_term_candidates(
            pairs,
            field_id,
            term,
            stats,
            0,
            positive,
            &mut ledger,
            None,
        )?;
        let bits = scored
            .into_iter()
            .map(|(doc_id, score)| (doc_id, score.to_bits()))
            .collect();
        ledger.release(entries, bytes)?;
        ledger.release(charges.entries, charges.bytes)?;
        ledger.finish()?;
        Ok((bits, charges))
    }

    fn b4_single_term_scored_bits(
        pairs: &[(u64, u64)],
        field_id: u32,
        term: &str,
        stats: &SnapshotStats<'_>,
        positive: &BTreeSet<usize>,
    ) -> (Vec<(u64, u64)>, Charges) {
        b4_single_term_scored_bits_result(pairs, field_id, term, stats, positive).unwrap()
    }

    // PERF-05-B4 U01 — red-first: the strict single-term helper must reproduce the
    // generic scorer's bit-exact BM25 over real decoded norms postings.
    #[test]
    fn b4_u01_single_term_scores_match_generic_bm25_bits() {
        use crate::analysis::NeverCancel;
        use crate::segment::SegmentLimits;

        const NORMS: &[u8] = include_bytes!("../../tests/fixtures/segment/golden_norms.seg");
        let reader = SegmentReader::open(NORMS.to_vec(), SegmentLimits::default()).unwrap();
        let field_id = reader.schema().field_id("title").expect("title field");
        let limits = SearchLimits::default();
        let readers = [&reader];
        let live = vec![Rc::new(vec![true; reader.doc_count() as usize])];
        let mut terms: crate::search::score::QueryTerms = BTreeMap::new();
        terms.insert(field_id, BTreeSet::from(["hello".to_owned()]));
        let mut work = SearchWork::new(limits.max_total_work_units(), &NeverCancel);
        let stats = compute_stats(
            &readers,
            &live,
            &[field_id],
            &terms,
            &limits,
            &mut work,
            &NeverCancel,
        )
        .unwrap();

        let mut source = reader
            .postings(field_id, "hello")
            .unwrap()
            .expect("hello postings");
        let mut postings: Vec<(u64, u64)> = Vec::new();
        while let Some(posting) = source.next_with(&NeverCancel).unwrap() {
            postings.push((posting.doc_id, posting.freq));
        }
        assert!(!postings.is_empty());
        let ids: Vec<u64> = postings.iter().map(|(doc_id, _)| *doc_id).collect();
        let leaf_data = vec![LeafData::Term {
            field_id,
            terms: vec![TermPostings {
                term: "hello".to_owned(),
                postings: postings.clone(),
            }],
        }];
        let positive = BTreeSet::from([0usize]);

        let (generic_bits, generic_charge) =
            b4_generic_scored_bits(&ids, &leaf_data, &stats, &positive);
        let (single_bits, single_charge) =
            b4_single_term_scored_bits(&postings, field_id, "hello", &stats, &positive);

        assert_eq!(generic_bits, single_bits);
        assert_eq!(generic_charge, single_charge);
        assert_eq!(single_charge.entries, postings.len() as u64);
        assert_eq!(
            single_charge.bytes,
            postings.len() as u64 * SCORED_MAP_BYTES_PER_ENTRY
        );
        assert!(
            single_bits
                .iter()
                .all(|(_, bits)| f64::from_bits(*bits).is_finite())
        );
        assert!(
            single_bits
                .iter()
                .all(|(_, bits)| f64::from_bits(*bits) > 0.0)
        );
    }

    // PERF-05-B4 U02 — empty and selected subsets keep bit-exact parity; the
    // reference leaf still contains every decoded posting.
    #[test]
    fn b4_u02_empty_and_selected_subset_score_parity() {
        use crate::analysis::NeverCancel;
        use crate::segment::SegmentLimits;

        const NORMS: &[u8] = include_bytes!("../../tests/fixtures/segment/golden_norms.seg");
        let reader = SegmentReader::open(NORMS.to_vec(), SegmentLimits::default()).unwrap();
        let field_id = reader.schema().field_id("title").expect("title field");
        let limits = SearchLimits::default();
        let readers = [&reader];
        let live = vec![Rc::new(vec![true; reader.doc_count() as usize])];
        let mut terms: crate::search::score::QueryTerms = BTreeMap::new();
        terms.insert(field_id, BTreeSet::from(["hello".to_owned()]));
        let mut work = SearchWork::new(limits.max_total_work_units(), &NeverCancel);
        let stats = compute_stats(
            &readers,
            &live,
            &[field_id],
            &terms,
            &limits,
            &mut work,
            &NeverCancel,
        )
        .unwrap();

        let mut source = reader
            .postings(field_id, "hello")
            .unwrap()
            .expect("hello postings");
        let mut postings: Vec<(u64, u64)> = Vec::new();
        while let Some(posting) = source.next_with(&NeverCancel).unwrap() {
            postings.push((posting.doc_id, posting.freq));
        }
        let leaf_data = vec![LeafData::Term {
            field_id,
            terms: vec![TermPostings {
                term: "hello".to_owned(),
                postings: postings.clone(),
            }],
        }];
        let positive = BTreeSet::from([0usize]);
        let mut subsets: Vec<Vec<(u64, u64)>> = vec![Vec::new()];
        subsets.push(postings.iter().take(1).copied().collect());
        subsets.push(postings.clone());

        for subset in subsets {
            let ids: Vec<u64> = subset.iter().map(|(doc_id, _)| *doc_id).collect();
            let (generic_bits, generic_charge) =
                b4_generic_scored_bits(&ids, &leaf_data, &stats, &positive);
            let (single_bits, single_charge) =
                b4_single_term_scored_bits(&subset, field_id, "hello", &stats, &positive);
            assert_eq!(generic_bits, single_bits);
            assert_eq!(generic_charge, single_charge);
            assert_eq!(generic_bits.len(), subset.len());
            if subset.is_empty() {
                assert!(generic_bits.is_empty());
                assert_eq!(single_charge.entries, 0);
                assert_eq!(single_charge.bytes, 0);
            }
        }
    }

    // PERF-05-B4 U05 — modeled 48M matched + 64M scored peak is exact; one below
    // fails with the same typed ResourceLimit and RAII cleanup.
    #[test]
    fn b4_u05_scored_reservation_exact_and_one_below() {
        use crate::analysis::NeverCancel;
        use crate::segment::SegmentLimits;

        const NORMS: &[u8] = include_bytes!("../../tests/fixtures/segment/golden_norms.seg");
        let reader = SegmentReader::open(NORMS.to_vec(), SegmentLimits::default()).unwrap();
        let field_id = reader.schema().field_id("title").expect("title field");
        let base_limits = SearchLimits::default();
        let readers = [&reader];
        let live = vec![Rc::new(vec![true; reader.doc_count() as usize])];
        let mut terms: crate::search::score::QueryTerms = BTreeMap::new();
        terms.insert(field_id, BTreeSet::from(["hello".to_owned()]));
        let mut work = SearchWork::new(base_limits.max_total_work_units(), &NeverCancel);
        let stats = compute_stats(
            &readers,
            &live,
            &[field_id],
            &terms,
            &base_limits,
            &mut work,
            &NeverCancel,
        )
        .unwrap();
        let mut source = reader
            .postings(field_id, "hello")
            .unwrap()
            .expect("hello postings");
        let mut postings: Vec<(u64, u64)> = Vec::new();
        while let Some(posting) = source.next_with(&NeverCancel).unwrap() {
            postings.push((posting.doc_id, posting.freq));
        }
        let positive = BTreeSet::from([0usize]);
        let m = postings.len() as u64;
        let matched_bytes = bytes_for_count(m, SET_BYTES_PER_ENTRY).unwrap();
        let scored_bytes = bytes_for_count(m, SCORED_MAP_BYTES_PER_ENTRY).unwrap();
        let peak = matched_bytes + scored_bytes;

        // Exact modeled peak passes and charges the same 64-byte scored entries.
        let mut budget = CandidateBudget::new(&limits(1000, peak));
        let mut ledger = SegmentCandidateLedger::new(&mut budget).unwrap();
        ledger.reserve(m, matched_bytes).unwrap();
        let (_scored, charges) = score_single_term_candidates(
            &postings,
            field_id,
            "hello",
            &stats,
            0,
            &positive,
            &mut ledger,
            None,
        )
        .unwrap();
        assert_eq!(charges.entries, m);
        assert_eq!(charges.bytes, scored_bytes);
        ledger.release(m, matched_bytes).unwrap();
        ledger.release(charges.entries, charges.bytes).unwrap();
        ledger.finish().unwrap();

        // One byte below the peak fails at the scored admission with typed bounds.
        let mut budget = CandidateBudget::new(&limits(1000, peak - 1));
        let mut ledger = SegmentCandidateLedger::new(&mut budget).unwrap();
        ledger.reserve(m, matched_bytes).unwrap();
        match score_single_term_candidates(
            &postings,
            field_id,
            "hello",
            &stats,
            0,
            &positive,
            &mut ledger,
            None,
        ) {
            Err(SearchError::ResourceLimit { limit, requested }) => {
                assert_eq!(limit, peak - 1);
                assert_eq!(requested, peak);
            }
            other => panic!("unexpected one-below outcome: {other:?}"),
        }
        drop(ledger);
        assert_eq!(budget.segment_entries, 0);
        assert_eq!(budget.segment_bytes, 0);
    }

    // PERF-05-B4 U06 — invalid df, missing field stats and absent owner all keep
    // the generic scorer's exact typed error / +0.0 score-bit behavior.
    #[test]
    fn b4_u06_invalid_df_and_zero_score_parity() {
        use crate::analysis::NeverCancel;
        use crate::segment::SegmentLimits;

        const NORMS: &[u8] = include_bytes!("../../tests/fixtures/segment/golden_norms.seg");
        let reader = SegmentReader::open(NORMS.to_vec(), SegmentLimits::default()).unwrap();
        let field_id = reader.schema().field_id("title").expect("title field");
        let limits = SearchLimits::default();
        let readers = [&reader];
        let live = vec![Rc::new(vec![true; reader.doc_count() as usize])];
        let mut terms: crate::search::score::QueryTerms = BTreeMap::new();
        terms.insert(field_id, BTreeSet::from(["hello".to_owned()]));

        let mut source = reader
            .postings(field_id, "hello")
            .unwrap()
            .expect("hello postings");
        let mut postings: Vec<(u64, u64)> = Vec::new();
        while let Some(posting) = source.next_with(&NeverCancel).unwrap() {
            postings.push((posting.doc_id, posting.freq));
        }
        let ids: Vec<u64> = postings.iter().map(|(doc_id, _)| *doc_id).collect();
        let leaf_data = vec![LeafData::Term {
            field_id,
            terms: vec![TermPostings {
                term: "hello".to_owned(),
                postings: postings.clone(),
            }],
        }];
        let positive = BTreeSet::from([0usize]);

        // Invalid df: mutate only the test-local prepared record's frequency, so
        // the deferred invalid-frequency error path is exercised unchanged.
        let mut work = SearchWork::new(limits.max_total_work_units(), &NeverCancel);
        let mut stats = compute_stats(
            &readers,
            &live,
            &[field_id],
            &terms,
            &limits,
            &mut work,
            &NeverCancel,
        )
        .unwrap();
        let n = stats.field(field_id).expect("field").n;
        stats
            .fields
            .get_mut(&field_id)
            .unwrap()
            .df
            .get_mut("hello")
            .expect("prepared record")
            .doc_freq = n + 1;
        let generic_err = b4_generic_scored_bits_result(&ids, &leaf_data, &stats, &positive);
        let single_err =
            b4_single_term_scored_bits_result(&postings, field_id, "hello", &stats, &positive);
        assert!(matches!(generic_err, Err(SearchError::InvalidScore { .. })));
        assert!(matches!(single_err, Err(SearchError::InvalidScore { .. })));

        // Missing field stats: both leave the initialized +0.0 score untouched.
        let empty_terms: crate::search::score::QueryTerms = BTreeMap::new();
        let mut work = SearchWork::new(limits.max_total_work_units(), &NeverCancel);
        let no_stats = compute_stats(
            &readers,
            &live,
            &[],
            &empty_terms,
            &limits,
            &mut work,
            &NeverCancel,
        )
        .unwrap();
        assert!(no_stats.field(field_id).is_none());
        let (generic_bits, _) = b4_generic_scored_bits(&ids, &leaf_data, &no_stats, &positive);
        let (single_bits, _) =
            b4_single_term_scored_bits(&postings, field_id, "hello", &no_stats, &positive);
        assert_eq!(generic_bits, single_bits);
        assert!(
            generic_bits
                .iter()
                .all(|(_, bits)| *bits == 0.0f64.to_bits())
        );

        // No positive owner: also +0.0 in both paths.
        let mut work = SearchWork::new(limits.max_total_work_units(), &NeverCancel);
        let real_stats = compute_stats(
            &readers,
            &live,
            &[field_id],
            &terms,
            &limits,
            &mut work,
            &NeverCancel,
        )
        .unwrap();
        let no_owner = BTreeSet::<usize>::new();
        let (generic_bits, _) = b4_generic_scored_bits(&ids, &leaf_data, &real_stats, &no_owner);
        let (single_bits, _) =
            b4_single_term_scored_bits(&postings, field_id, "hello", &real_stats, &no_owner);
        assert_eq!(generic_bits, single_bits);
        assert!(
            generic_bits
                .iter()
                .all(|(_, bits)| *bits == 0.0f64.to_bits())
        );
    }

    // PERF-05-B4 U07 — a frequency above 2^53 is carried as exact u64 until the
    // existing BM25 conversion, so both paths produce identical score bits.
    #[test]
    fn b4_u07_exact_u64_frequency_transport() {
        use crate::analysis::NeverCancel;
        use crate::segment::SegmentLimits;

        const NORMS: &[u8] = include_bytes!("../../tests/fixtures/segment/golden_norms.seg");
        let reader = SegmentReader::open(NORMS.to_vec(), SegmentLimits::default()).unwrap();
        let field_id = reader.schema().field_id("title").expect("title field");
        let limits = SearchLimits::default();
        let readers = [&reader];
        let live = vec![Rc::new(vec![true; reader.doc_count() as usize])];
        let mut terms: crate::search::score::QueryTerms = BTreeMap::new();
        terms.insert(field_id, BTreeSet::from(["hello".to_owned()]));
        let mut work = SearchWork::new(limits.max_total_work_units(), &NeverCancel);
        let stats = compute_stats(
            &readers,
            &live,
            &[field_id],
            &terms,
            &limits,
            &mut work,
            &NeverCancel,
        )
        .unwrap();

        let large = 9_007_199_254_740_993u64;
        let pairs = vec![(0u64, large)];
        let leaf_data = vec![LeafData::Term {
            field_id,
            terms: vec![TermPostings {
                term: "hello".to_owned(),
                postings: pairs.clone(),
            }],
        }];
        let positive = BTreeSet::from([0usize]);
        let ids = vec![0u64];
        let (generic_bits, _) = b4_generic_scored_bits(&ids, &leaf_data, &stats, &positive);
        let (single_bits, _) =
            b4_single_term_scored_bits(&pairs, field_id, "hello", &stats, &positive);
        assert_eq!(generic_bits, single_bits);
        assert!(
            single_bits
                .iter()
                .all(|(_, bits)| f64::from_bits(*bits).is_finite())
        );
    }

    // PERF-05-B5 U01 — red-first: the checked handoff must move the exact
    // original posting allocation (same pointer, length and capacity).
    #[test]
    fn b5_u01_handoff_moves_exact_vec_allocation() {
        test_observation::reset_postings_handoff();
        let original = vec![(0u64, 1u64), (3, 2), (9, 4)];
        let mut leaf_data = vec![LeafData::Term {
            field_id: 7,
            terms: vec![TermPostings {
                term: "alpha".to_owned(),
                postings: original.clone(),
            }],
        }];
        let (ptr, len, capacity) = match &leaf_data[0] {
            LeafData::Term { terms, .. } => {
                let postings = &terms[0].postings;
                (postings.as_ptr(), postings.len(), postings.capacity())
            }
            _ => panic!("expected term leaf"),
        };

        let moved = take_strict_one_term_postings(&mut leaf_data, false).unwrap();
        assert_eq!(moved, original);
        assert_eq!(moved.as_ptr(), ptr);
        assert_eq!(moved.len(), len);
        assert_eq!(moved.capacity(), capacity);
        match &leaf_data[0] {
            LeafData::Term { field_id, terms } => {
                assert_eq!(*field_id, 7);
                assert_eq!(terms[0].term, "alpha");
                assert!(terms[0].postings.is_empty());
            }
            _ => panic!("expected term leaf"),
        }
        assert_eq!(test_observation::postings_moves(), 1);
        assert_eq!(test_observation::postings_rejection_fallbacks(), 0);
    }

    // PERF-05-B5 U02 — lazy rejection selection keeps exact accepted subsets and
    // frequencies; only all-accepted/empty cases move the original allocation.
    #[test]
    fn b5_u02_lazy_rejection_selection_preserves_subsets() {
        struct B5Case {
            postings: Vec<(u64, u64)>,
            mask: Vec<bool>,
            expected: Vec<(u64, u64)>,
        }
        let base = vec![(0u64, 1u64), (3, 2), (7, 3), (9, 4)];
        let cases = vec![
            B5Case {
                postings: vec![],
                mask: vec![],
                expected: vec![],
            },
            B5Case {
                postings: base[..1].to_vec(),
                mask: vec![true],
                expected: base[..1].to_vec(),
            },
            B5Case {
                postings: base.clone(),
                mask: vec![true, true, true, true],
                expected: base.clone(),
            },
            B5Case {
                postings: base.clone(),
                mask: vec![true, true, false, true],
                expected: vec![(0, 1), (3, 2), (9, 4)],
            },
            B5Case {
                postings: base.clone(),
                mask: vec![false, true, false, true],
                expected: vec![(3, 2), (9, 4)],
            },
            B5Case {
                postings: base.clone(),
                mask: vec![false, false, false, false],
                expected: vec![],
            },
            B5Case {
                postings: base.clone(),
                mask: vec![true, true, true, false],
                expected: vec![(0, 1), (3, 2), (7, 3)],
            },
        ];

        for B5Case {
            postings,
            mask,
            expected,
        } in cases
        {
            let mut leaf_data = vec![LeafData::Term {
                field_id: 7,
                terms: vec![TermPostings {
                    term: "alpha".to_owned(),
                    postings: postings.clone(),
                }],
            }];
            test_observation::reset_postings_handoff();
            let mut selection = StrictTermMatchSelection::default();
            for (index, accepted) in mask.iter().copied().enumerate() {
                selection.observe(&postings, index, accepted);
            }
            let selected = selection.finish(&mut leaf_data, false).unwrap();
            assert_eq!(selected, expected);

            let saw_rejection = mask.iter().any(|accepted| !accepted);
            match &leaf_data[0] {
                LeafData::Term { terms, .. } => {
                    if saw_rejection {
                        assert_eq!(terms[0].postings, postings, "original must stay intact");
                        assert_eq!(test_observation::postings_moves(), 0);
                        assert_eq!(test_observation::postings_rejection_fallbacks(), 1);
                    } else {
                        assert!(terms[0].postings.is_empty());
                        assert_eq!(test_observation::postings_moves(), 1);
                        assert_eq!(test_observation::postings_rejection_fallbacks(), 0);
                    }
                }
                _ => panic!("expected term leaf"),
            }
        }
    }

    // PERF-05-B5 U03 — every non-eligible shape fails closed with the exact typed
    // detail and no mutation or witness activity.
    #[test]
    fn b5_u03_strict_handoff_shape_failure_nonmutating() {
        fn assert_shape_error(leaf_data: &mut [LeafData], typed_examination: bool) {
            match take_strict_one_term_postings(leaf_data, typed_examination) {
                Err(SearchError::CorruptIndex { detail }) => {
                    assert_eq!(detail, "single-term postings eligibility mismatch");
                }
                other => panic!("unexpected shape result: {other:?}"),
            }
        }

        test_observation::reset_postings_handoff();

        let mut empty: Vec<LeafData> = Vec::new();
        assert_shape_error(&mut empty, false);

        let mut phrase = vec![LeafData::Phrase {
            field_id: 7,
            matches: Vec::new(),
        }];
        assert_shape_error(&mut phrase, false);

        let make_term = || LeafData::Term {
            field_id: 7,
            terms: vec![TermPostings {
                term: "alpha".to_owned(),
                postings: vec![(0u64, 1u64)],
            }],
        };
        let mut two_leaves = vec![make_term(), make_term()];
        assert_shape_error(&mut two_leaves, false);

        let mut typed = vec![make_term()];
        assert_shape_error(&mut typed, true);

        let mut two_terms = vec![LeafData::Term {
            field_id: 7,
            terms: vec![
                TermPostings {
                    term: "alpha".to_owned(),
                    postings: vec![(0u64, 1u64)],
                },
                TermPostings {
                    term: "beta".to_owned(),
                    postings: vec![(2u64, 1u64)],
                },
            ],
        }];
        assert_shape_error(&mut two_terms, false);

        // The failing calls did not mutate the non-empty leaves.
        for leaf in [&two_leaves[0], &typed[0], &two_terms[0]] {
            match leaf {
                LeafData::Term { terms, .. } => {
                    assert!(terms.iter().all(|term| !term.postings.is_empty()));
                }
                _ => panic!("expected term leaf"),
            }
        }
        assert_eq!(test_observation::postings_moves(), 0);
        assert_eq!(test_observation::postings_rejection_fallbacks(), 0);
    }

    // ===== PERF-06-A1: query-local prepared BM25 term weights =====

    /// Frozen pre-A1 scalar BM25, restated in `execute.rs` so the referee never
    /// calls the prepared accessor it is checking.
    fn a1_frozen_scalar_bm25(tf: u64, df: u64, n: u64, dl: u64, avgdl: f64) -> SearchResult<f64> {
        if tf == 0 || n == 0 || avgdl <= 0.0 {
            return Ok(0.0);
        }
        if df > n {
            return Err(SearchError::InvalidScore {
                detail: "document frequency exceeds the live-document count",
            });
        }
        let tf = tf as f64;
        let df = df as f64;
        let n = n as f64;
        let dl = dl as f64;
        let idf = (1.0 + (n - df + 0.5) / (df + 0.5)).ln();
        let k1 = crate::search::score::BM25_K1;
        let b = crate::search::score::BM25_B;
        let denominator = tf + k1 * (1.0 - b + b * dl / avgdl);
        let score = idf * (tf * (k1 + 1.0)) / denominator;
        if score.is_finite() && score >= 0.0 {
            Ok(score)
        } else {
            Err(SearchError::InvalidScore {
                detail: "BM25 produced a non-finite or negative score",
            })
        }
    }

    /// Test-only adapter: run the generic `score_segment` for an explicit segment
    /// ordinal under the modeled matched-then-scored reservation protocol.
    fn b4_generic_scored_bits_at(
        segment_index: usize,
        ids: &[u64],
        leaf_data: &[LeafData],
        stats: &SnapshotStats<'_>,
        positive: &BTreeSet<usize>,
    ) -> SearchResult<(Vec<(u64, u64)>, Charges)> {
        let limits = SearchLimits::default();
        let mut budget = CandidateBudget::new(&limits);
        let mut ledger = SegmentCandidateLedger::new(&mut budget).unwrap();
        let entries = ids.len() as u64;
        let bytes = bytes_for_count(entries, SET_BYTES_PER_ENTRY)?;
        ledger.reserve(entries, bytes)?;
        let (scored, charges) = score_segment(
            ids.iter(),
            leaf_data,
            stats,
            segment_index,
            positive,
            &mut ledger,
            None,
        )?;
        let bits = scored
            .into_iter()
            .map(|(doc_id, score)| (doc_id, score.to_bits()))
            .collect();
        ledger.release(entries, bytes)?;
        ledger.release(charges.entries, charges.bytes)?;
        ledger.finish()?;
        Ok((bits, charges))
    }

    /// Test-only adapter: run the strict single-term helper for an explicit
    /// segment ordinal under the same modeled reservation protocol.
    #[allow(clippy::too_many_arguments)]
    fn b4_single_term_scored_bits_at(
        segment_index: usize,
        pairs: &[(u64, u64)],
        field_id: u32,
        term: &str,
        stats: &SnapshotStats<'_>,
        positive: &BTreeSet<usize>,
    ) -> SearchResult<(Vec<(u64, u64)>, Charges)> {
        let limits = SearchLimits::default();
        let mut budget = CandidateBudget::new(&limits);
        let mut ledger = SegmentCandidateLedger::new(&mut budget).unwrap();
        let entries = pairs.len() as u64;
        let bytes = bytes_for_count(entries, SET_BYTES_PER_ENTRY)?;
        ledger.reserve(entries, bytes)?;
        let (scored, charges) = score_single_term_candidates(
            pairs,
            field_id,
            term,
            stats,
            segment_index,
            positive,
            &mut ledger,
            None,
        )?;
        let bits = scored
            .into_iter()
            .map(|(doc_id, score)| (doc_id, score.to_bits()))
            .collect();
        ledger.release(entries, bytes)?;
        ledger.release(charges.entries, charges.bytes)?;
        ledger.finish()?;
        Ok((bits, charges))
    }

    fn a1_score_bits(pairs: &[(u64, u64)]) -> BTreeMap<u64, u64> {
        pairs.iter().copied().collect()
    }

    // A1-U04 — IDF is prepared once per valid positive `(field, term)`, across
    // every hit, repetition, scorer and segment, never per hit.
    #[test]
    fn a1_u04_idf_is_prepared_once_per_query_term() {
        use crate::analysis::NeverCancel;
        use crate::segment::SegmentLimits;

        const LEGACY: &[u8] = include_bytes!("../../tests/fixtures/segment/golden.seg");
        const NORMS: &[u8] = include_bytes!("../../tests/fixtures/segment/golden_norms.seg");
        let legacy = SegmentReader::open(LEGACY.to_vec(), SegmentLimits::default()).unwrap();
        let norms = SegmentReader::open(NORMS.to_vec(), SegmentLimits::default()).unwrap();
        let field_id = legacy.schema().field_id("title").expect("title field");
        let limits = SearchLimits::default();
        let readers = [&legacy, &norms];
        let live = vec![Rc::new(vec![true, true]), Rc::new(vec![true, true])];
        let mut terms: crate::search::score::QueryTerms = BTreeMap::new();
        terms.insert(field_id, BTreeSet::from(["hello".to_owned()]));

        crate::search::score::idf_observation::reset();
        let mut work = SearchWork::new(limits.max_total_work_units(), &NeverCancel);
        let stats = compute_stats(
            &readers,
            &live,
            &[field_id],
            &terms,
            &limits,
            &mut work,
            &NeverCancel,
        )
        .expect("two-segment stats");
        assert_eq!(
            crate::search::score::idf_observation::count(),
            1,
            "one valid positive (field, term) prepares exactly one IDF"
        );
        assert_eq!(stats.field(field_id).expect("field").doc_freq("hello"), 4);

        let mut per_segment = Vec::new();
        for reader in [&legacy, &norms] {
            let mut source = reader
                .postings(field_id, "hello")
                .unwrap()
                .expect("hello postings");
            let mut postings: Vec<(u64, u64)> = Vec::new();
            while let Some(posting) = source.next_with(&NeverCancel).unwrap() {
                postings.push((posting.doc_id, posting.freq));
            }
            assert!(!postings.is_empty());
            per_segment.push(postings);
        }

        for (segment_index, postings) in per_segment.iter().enumerate() {
            let ids: Vec<u64> = postings.iter().map(|(doc_id, _)| *doc_id).collect();
            let leaf_data = vec![LeafData::Term {
                field_id,
                terms: vec![TermPostings {
                    term: "hello".to_owned(),
                    postings: postings.clone(),
                }],
            }];
            let positive = BTreeSet::from([0usize]);
            for _ in 0..3 {
                let (generic_bits, _) =
                    b4_generic_scored_bits_at(segment_index, &ids, &leaf_data, &stats, &positive)
                        .expect("generic score");
                let (single_bits, _) = b4_single_term_scored_bits_at(
                    segment_index,
                    postings,
                    field_id,
                    "hello",
                    &stats,
                    &positive,
                )
                .expect("strict score");
                assert_eq!(generic_bits, single_bits);
            }
        }
        assert_eq!(
            crate::search::score::idf_observation::count(),
            1,
            "hits, repetitions, both scorers and both segments must reuse the weight"
        );

        // An independent query re-prepares; an absent (zero-df) term never does.
        let mut work = SearchWork::new(limits.max_total_work_units(), &NeverCancel);
        compute_stats(
            &readers,
            &live,
            &[field_id],
            &terms,
            &limits,
            &mut work,
            &NeverCancel,
        )
        .expect("fresh query stats");
        assert_eq!(crate::search::score::idf_observation::count(), 2);

        let mut absent: crate::search::score::QueryTerms = BTreeMap::new();
        absent.insert(field_id, BTreeSet::from(["absent_term".to_owned()]));
        let mut work = SearchWork::new(limits.max_total_work_units(), &NeverCancel);
        let absent_stats = compute_stats(
            &readers,
            &live,
            &[field_id],
            &absent,
            &limits,
            &mut work,
            &NeverCancel,
        )
        .expect("absent-term stats");
        assert_eq!(
            crate::search::score::idf_observation::count(),
            2,
            "zero-df terms must not consume a logarithm"
        );
        assert_eq!(
            absent_stats
                .field(field_id)
                .expect("field")
                .doc_freq("absent_term"),
            0
        );
    }

    // A1-U07 — generic term/phrase owner attribution and the strict single-term
    // scorer agree with the frozen scalar formula per owner, never double-scoring
    // a repeated term and never scoring a non-positive leaf.
    #[test]
    fn a1_u07_owner_attribution_matches_frozen_scalar() {
        use crate::analysis::NeverCancel;
        use crate::segment::SegmentLimits;

        const NORMS: &[u8] = include_bytes!("../../tests/fixtures/segment/golden_norms.seg");
        let reader = SegmentReader::open(NORMS.to_vec(), SegmentLimits::default()).unwrap();
        let field_id = reader.schema().field_id("title").expect("title field");
        let limits = SearchLimits::default();
        let readers = [&reader];
        let live = vec![Rc::new(vec![true; reader.doc_count() as usize])];
        let mut terms: crate::search::score::QueryTerms = BTreeMap::new();
        terms.insert(
            field_id,
            BTreeSet::from(["hello".to_owned(), "there".to_owned()]),
        );
        crate::search::score::idf_observation::reset();
        let mut work = SearchWork::new(limits.max_total_work_units(), &NeverCancel);
        let stats = compute_stats(
            &readers,
            &live,
            &[field_id],
            &terms,
            &limits,
            &mut work,
            &NeverCancel,
        )
        .unwrap();
        assert_eq!(
            crate::search::score::idf_observation::count(),
            2,
            "both present query terms must be prepared exactly once"
        );
        let field = stats.field(field_id).expect("field");
        let n = field.n;
        let avgdl = field.avgdl;
        let hello_df = field.doc_freq("hello");
        let there_df = field.doc_freq("there");
        // Both phrase and term contributions must come from prepared weights, so
        // their document frequencies have to be real, nonzero statistics.
        assert_eq!(hello_df, 2, "hello is in both fixture documents");
        assert_eq!(there_df, 1, "there is only in the first fixture document");
        let dl = field.length(0, 0);
        assert_eq!(field.length(0, 0), field.length(0, 1));

        // A duplicated term leaf must be scored exactly once per document.
        let hello = vec![(0u64, 1u64), (1, 1)];
        let leaf_data = vec![
            LeafData::Term {
                field_id,
                terms: vec![TermPostings {
                    term: "hello".to_owned(),
                    postings: hello.clone(),
                }],
            },
            LeafData::Term {
                field_id,
                terms: vec![TermPostings {
                    term: "hello".to_owned(),
                    postings: hello.clone(),
                }],
            },
            LeafData::Phrase {
                field_id,
                matches: vec![PhraseMatch {
                    doc_id: 0,
                    term_freqs: vec![("there".to_owned(), 1)],
                }],
            },
        ];
        let ids = vec![0u64, 1];
        let positive = BTreeSet::from([0usize, 1, 2]);
        let (bits, charges) = b4_generic_scored_bits_at(0, &ids, &leaf_data, &stats, &positive)
            .expect("generic score");
        let bits = a1_score_bits(&bits);

        let hello_contribution =
            a1_frozen_scalar_bm25(1, hello_df, n, dl, avgdl).expect("hello reference");
        let there_contribution =
            a1_frozen_scalar_bm25(1, there_df, n, dl, avgdl).expect("there reference");
        let expected_doc0 = (0.0_f64 + hello_contribution) + there_contribution;
        assert_eq!(
            bits[&0],
            expected_doc0.to_bits(),
            "doc 0 = hello (owned once) + phrase there"
        );
        assert_eq!(
            bits[&1],
            hello_contribution.to_bits(),
            "doc 1 = hello only, with the duplicated leaf deduplicated"
        );
        assert_eq!(charges.entries, ids.len() as u64);

        // Strict single-term scoring matches the same frozen formula.
        let (single_bits, _) =
            b4_single_term_scored_bits_at(0, &hello, field_id, "hello", &stats, &positive)
                .expect("strict score");
        for (doc_id, score_bits) in single_bits {
            assert_eq!(score_bits, hello_contribution.to_bits(), "doc {doc_id}");
        }

        // No positive leaf (negative-only / typed-only parity) leaves `+0.0`.
        let no_positive = BTreeSet::<usize>::new();
        let (zero_bits, _) = b4_generic_scored_bits_at(0, &ids, &leaf_data, &stats, &no_positive)
            .expect("unscored generic");
        assert!(
            zero_bits.iter().all(|(_, bits)| *bits == 0.0f64.to_bits()),
            "non-positive leaves keep the initialized +0.0 score"
        );
        let (strict_zero_bits, _) =
            b4_single_term_scored_bits_at(0, &hello, field_id, "hello", &stats, &no_positive)
                .expect("unscored strict");
        assert!(
            strict_zero_bits
                .iter()
                .all(|(_, bits)| *bits == 0.0f64.to_bits()),
            "strict scorer keeps the initialized +0.0 score without a positive owner"
        );

        // Every contribution above used a prepared weight: term, phrase and strict
        // scoring must not evaluate another IDF logarithm after preparation.
        assert_eq!(
            crate::search::score::idf_observation::count(),
            2,
            "phrase and strict scoring must reuse the prepared IDFs"
        );
    }

    // A1-U08 — several contributions to one document (different fields, term
    // lengths and frequencies above 2^53) sum in the original order with exact
    // frozen-scalar bits.
    #[test]
    fn a1_u08_ordered_contribution_sum_matches_frozen_scalar() {
        use crate::analysis::NeverCancel;
        use crate::segment::SegmentLimits;

        const NORMS: &[u8] = include_bytes!("../../tests/fixtures/segment/golden_norms.seg");
        let reader = SegmentReader::open(NORMS.to_vec(), SegmentLimits::default()).unwrap();
        let title_id = reader.schema().field_id("title").expect("title field");
        let path_id = reader.schema().field_id("path").expect("path field");
        let limits = SearchLimits::default();
        let readers = [&reader];
        let live = vec![Rc::new(vec![true; reader.doc_count() as usize])];
        let mut terms: crate::search::score::QueryTerms = BTreeMap::new();
        terms.insert(
            title_id,
            BTreeSet::from(["hello".to_owned(), "there".to_owned()]),
        );
        terms.insert(path_id, BTreeSet::from(["/b".to_owned()]));
        crate::search::score::idf_observation::reset();
        let mut work = SearchWork::new(limits.max_total_work_units(), &NeverCancel);
        let stats = compute_stats(
            &readers,
            &live,
            &[title_id, path_id],
            &terms,
            &limits,
            &mut work,
            &NeverCancel,
        )
        .unwrap();
        assert_eq!(
            crate::search::score::idf_observation::count(),
            3,
            "hello, there and /b are each prepared exactly once"
        );
        let title = stats.field(title_id).expect("title stats");
        let path = stats.field(path_id).expect("path stats");
        assert_eq!(title.doc_freq("hello"), 2);
        assert_eq!(
            title.doc_freq("there"),
            1,
            "the multi-contribution sum must use a prepared nonzero df"
        );
        assert_eq!(path.doc_freq("/b"), 1);
        let n = title.n;
        assert_eq!(path.n, n);

        let large = 9_007_199_254_740_993u64;
        let leaf_data = vec![
            LeafData::Term {
                field_id: title_id,
                terms: vec![
                    TermPostings {
                        term: "hello".to_owned(),
                        postings: vec![(0, large), (1, 1)],
                    },
                    TermPostings {
                        term: "there".to_owned(),
                        postings: vec![(0, 1)],
                    },
                ],
            },
            LeafData::Term {
                field_id: path_id,
                terms: vec![TermPostings {
                    term: "/b".to_owned(),
                    postings: vec![(0, 1)],
                }],
            },
        ];
        let ids = vec![0u64, 1];
        let positive = BTreeSet::from([0usize, 1]);
        let (bits, _) = b4_generic_scored_bits_at(0, &ids, &leaf_data, &stats, &positive)
            .expect("generic score");
        let bits = a1_score_bits(&bits);

        let hello = a1_frozen_scalar_bm25(
            large,
            title.doc_freq("hello"),
            n,
            title.length(0, 0),
            title.avgdl,
        )
        .expect("hello reference");
        let there = a1_frozen_scalar_bm25(
            1,
            title.doc_freq("there"),
            n,
            title.length(0, 0),
            title.avgdl,
        )
        .expect("there reference");
        let path_b =
            a1_frozen_scalar_bm25(1, path.doc_freq("/b"), n, path.length(0, 0), path.avgdl)
                .expect("path reference");
        let expected_doc0 = ((0.0_f64 + hello) + there) + path_b;
        assert_eq!(
            bits[&0],
            expected_doc0.to_bits(),
            "ordered contribution sum"
        );

        let expected_doc1 = a1_frozen_scalar_bm25(
            1,
            title.doc_freq("hello"),
            n,
            title.length(0, 1),
            title.avgdl,
        )
        .expect("doc 1 reference");
        assert_eq!(bits[&1], expected_doc1.to_bits(), "single contribution");

        // All three contributions came from prepared weights: scoring must not
        // evaluate any additional IDF logarithm.
        assert_eq!(
            crate::search::score::idf_observation::count(),
            3,
            "multi-contribution scoring must reuse the prepared IDFs"
        );
    }
}

#[cfg(test)]
mod perf07e_q04 {
    //! Exact real-executor boundaries on the fixed six-document U corpus.

    use std::cell::Cell;
    use std::rc::Rc;
    use std::sync::Arc;

    use super::*;
    use crate::analysis::{AnalysisLimits, AnalyzerRegistry, NeverCancel};
    use crate::contract::document::{Cardinality, DocumentKey, FieldValues};
    use crate::contract::schema::{FieldDefinition, FieldOptions, PostingsDetail, Schema};
    use crate::contract::value::{FieldType, FieldValue};
    use crate::search::batch_meter::BatchMemoryMeter;
    use crate::search::limits::SearchLimits;
    use crate::search::memory::SlotMemoryScope;
    use crate::search::score::{c3_score_observation, idf_observation, perf07d_observation};
    use crate::search::work::MixedWorkMeter;
    use crate::segment::build::{Layout, SegmentBuilder};
    use crate::segment::metadata::MetadataBudget;
    use crate::segment::model::SegmentDocument;
    use crate::segment::postings::perf07b_observation;
    use crate::segment::reader::VerifiedSegmentState;
    use crate::segment::{SegmentLimits, SegmentReader};

    const DOC_COUNT: usize = 6;
    const ALPHA: &[u8] = &[9, 1, 3, 3, 0, 1, 2];

    fn fixture_schema() -> Schema {
        let mut fields = Vec::new();
        for (name, detail) in [
            ("d", PostingsDetail::Docs),
            ("f", PostingsDetail::DocsAndFreqs),
            ("p", PostingsDetail::Positions),
        ] {
            fields.push(
                FieldDefinition::new(
                    name,
                    FieldType::Text,
                    Cardinality::Multi,
                    FieldOptions::new(true, true, false),
                )
                .with_analyzer("standard_folded")
                .with_postings_detail(detail),
            );
        }
        fields.push(FieldDefinition::new(
            "n",
            FieldType::I64,
            Cardinality::Single,
            FieldOptions::new(false, true, true),
        ));
        Schema::new(fields, None).expect("U schema")
    }

    fn fixture_bytes() -> Vec<u8> {
        let mut builder = SegmentBuilder::new(fixture_schema(), AnalyzerRegistry::builtin())
            .expect("builder")
            .with_layout(Layout::Insertion);
        let rows: [(&str, Option<&[&str]>, i64); DOC_COUNT] = [
            ("a", Some(&["alpha alpha beta"]), 30),
            ("b", Some(&["alpha gamma"]), 10),
            ("c", Some(&["beta gamma gamma"]), 20),
            ("d", Some(&["alpha beta", "gamma alpha"]), 10),
            ("e", None, 40),
            ("f", Some(&[]), 50),
        ];
        for (key, values, n) in rows {
            let mut document = SegmentDocument::new(DocumentKey::new(key).expect("key"));
            for field in ["d", "f", "p"] {
                let value = match values {
                    None => FieldValues::Absent,
                    Some([]) => FieldValues::Empty,
                    Some(values) => FieldValues::Multi(
                        values
                            .iter()
                            .map(|value| FieldValue::Text((*value).to_owned()))
                            .collect(),
                    ),
                };
                document.insert(field, value).expect("lexical value");
            }
            document
                .insert("n", FieldValues::Single(FieldValue::I64(n)))
                .expect("n");
            builder.add_document(document).expect("add");
        }
        builder.build().expect("build").bytes
    }

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    enum Mode {
        Generic,
        Count,
    }

    struct Attempt {
        result: SearchResult<()>,
        ids: Vec<u64>,
        count: u64,
        callbacks: u64,
        work: u64,
    }

    /// Every call admits a new real owner. Setup precedes measured execution;
    /// cleanup assertions run after both Ok and Err, never behind an early `?`.
    fn attempt(
        bytes: &[u8],
        mode: Mode,
        live: &[bool],
        limits: SearchLimits,
        cancel: &dyn Cancellation,
    ) -> Attempt {
        let metadata = MetadataBudget::new(u64::MAX);
        assert_eq!(metadata.used(), 0);
        let state = VerifiedSegmentState::build_cached(
            Arc::new(bytes.to_vec()),
            SegmentLimits::default(),
            &metadata,
        )
        .expect("ordinary admission")
        .expect("owner admitted");
        let reader = SegmentReader::from_shared(state);
        let admitted = metadata.used();
        assert!(admitted > 0);
        assert_eq!(reader.doc_count(), DOC_COUNT as u64);
        let setup_limits = SearchLimits::default();
        let compiled = crate::search::plan::compile(
            &crate::contract::query::Query::Term {
                field: "d".to_owned(),
                value: FieldValue::Text("alpha".to_owned()),
            },
            &fixture_schema(),
            &AnalyzerRegistry::builtin(),
            &setup_limits,
            &AnalysisLimits::default(),
            &NeverCancel,
        )
        .expect("compile before measurement");
        assert_eq!(compiled.leaves.len(), 1);
        assert!(compiled.positive_leaf_indices.contains(&0));
        let expansion = {
            let mut setup = MixedWorkMeter::new(
                setup_limits.max_total_work_units(),
                setup_limits.max_typed_work_units(),
                setup_limits.max_scanned_posting_occurrences(),
                &NeverCancel,
            );
            crate::search::expand::expand_query(
                &[&reader],
                &compiled,
                &setup_limits,
                &mut SearchWork::shared(&mut setup),
                &NeverCancel,
            )
            .expect("expand before measurement")
        };
        let view = LiveDocsView::from_test_flags(Rc::new(live.to_vec()));
        let summary = crate::search::score::prepare_live_summary(&[view]).expect("live summary");
        let _score_scope = perf07d_observation::Scope::new();
        perf07d_observation::reset();
        idf_observation::reset();
        c3_score_observation::reset();
        test_observation::reset_scorer_calls();
        perf07b_observation::reset();

        let mut meter = MixedWorkMeter::new(
            limits.max_total_work_units(),
            limits.max_typed_work_units(),
            limits.max_scanned_posting_occurrences(),
            cancel,
        );
        let mut budget = CandidateBudget::new(&limits);
        let mut memory_meter = BatchMemoryMeter::new(u64::MAX);
        let mut ids = Vec::new();
        let mut count = 0;
        let mut callbacks = 0;
        let result;
        {
            let mut scope = SlotMemoryScope::new(&mut memory_meter);
            {
                let mut memory: Option<&mut (dyn MemoryCharge + '_)> = Some(&mut scope);
                result = match mode {
                    Mode::Generic => evaluate_lexical_unscored_with(
                        &reader,
                        &compiled.leaves,
                        &expansion,
                        &summary,
                        &compiled.positive_leaf_indices,
                        0,
                        live,
                        &mut budget,
                        &mut meter,
                        &mut memory,
                        false,
                        false,
                        cancel,
                        |doc_id, leaves, _, _| {
                            callbacks += 1;
                            Ok(leaves[0].matches(doc_id))
                        },
                    )
                    .map(|matched| {
                        for (doc_id, carrier) in &matched {
                            assert_eq!(carrier.to_bits(), 0.0_f64.to_bits());
                            ids.push(*doc_id);
                        }
                        // The real output owner is gone before its slot finishes.
                        drop(matched);
                    }),
                    Mode::Count => visit_lexical_membership_with(
                        &reader,
                        &compiled.leaves,
                        &expansion,
                        0,
                        live,
                        &mut budget,
                        &mut meter,
                        &mut memory,
                        false,
                        cancel,
                        |doc_id, leaves, _, _| {
                            callbacks += 1;
                            Ok(leaves[0].matches(doc_id))
                        },
                        |_, _| {
                            count += 1;
                            Ok(VisitControl::Continue)
                        },
                    )
                    .map(|control| assert!(matches!(control, VisitControl::Continue))),
                };
            }
            assert_eq!(
                (
                    budget.segment_entries,
                    budget.segment_bytes,
                    budget.global_bytes
                ),
                (0, 0, 0),
                "candidate balances on every return path",
            );
            if result.is_ok() {
                assert_eq!(scope.temporary_bytes(), 0, "successful scratch release");
                scope
                    .finish_success(0)
                    .expect("finish with no retained payload");
            } else {
                assert!(ids.is_empty(), "no returned generic output on failure");
                // The outer slot owns external-memory cleanup after inner-ledger
                // Drop has released local candidate reservations.
                scope.finish_failure().expect("real failed-slot cleanup");
            }
            assert_eq!(scope.temporary_bytes(), 0);
        }
        assert_eq!(memory_meter.current(), 0);
        assert_eq!(perf07d_observation::score_activity(), (0, 0, 0, 0, 0, 0, 0));
        assert_eq!(test_observation::generic_scorer_calls(), 0);
        assert_eq!(test_observation::single_term_scorer_calls(), 0);
        assert_eq!(
            perf07b_observation::counts(),
            perf07b_observation::Counts::default()
        );
        assert_eq!(
            metadata.used(),
            admitted,
            "Docs cannot publish a B certificate"
        );
        drop(reader);
        assert_eq!(metadata.used(), 0, "fresh owner releases all metadata");
        Attempt {
            result,
            ids,
            count,
            callbacks,
            work: meter.total_used(),
        }
    }

    fn assert_success(row: &Attempt, mode: Mode, masked: bool) {
        assert!(row.result.is_ok(), "healthy execution: {:?}", row.result);
        let expected_ids: &[u64] = if masked { &[0, 3] } else { &[0, 1, 3] };
        assert_eq!(row.work, if masked { 11 } else { 12 });
        assert_eq!(row.callbacks, if masked { 5 } else { 6 });
        match mode {
            Mode::Generic => {
                assert_eq!(row.ids, expected_ids);
                assert_eq!(row.count, 0);
            }
            Mode::Count => {
                assert!(row.ids.is_empty());
                assert_eq!(row.count, if masked { 2 } else { 3 });
            }
        }
    }

    fn assert_limit(row: Attempt, expected_limit: u64, expected_requested: u64, callbacks: u64) {
        match row.result {
            Err(SearchError::ResourceLimit { limit, requested }) => {
                assert_eq!((limit, requested), (expected_limit, expected_requested));
            }
            other => panic!("expected exact resource error, got {other:?}"),
        }
        assert!(row.ids.is_empty());
        assert_eq!(row.count, 0);
        assert_eq!(row.callbacks, callbacks);
    }

    #[test]
    fn perf07e_q04_docs_executor_limits_cancel_and_corruption() {
        let bytes = fixture_bytes();
        let limits = SearchLimits::default();
        let all_live = [true; DOC_COUNT];
        let mut masked = all_live;
        masked[1] = false;
        for (mode, live, is_masked, entries, logical_bytes) in [
            (Mode::Generic, all_live, false, 9, 384),
            (Mode::Count, all_live, false, 3, 48),
            (Mode::Generic, masked, true, 6, 256),
            (Mode::Count, masked, true, 2, 32),
        ] {
            let exact = limits
                .with_max_segment_candidate_entries(entries)
                .expect("entries")
                .with_max_total_candidate_bytes(logical_bytes)
                .expect("bytes")
                .with_max_scanned_posting_occurrences(3)
                .expect("exact scanned cap");
            assert_success(
                &attempt(&bytes, mode, &live, exact, &NeverCancel),
                mode,
                is_masked,
            );
            let callbacks = if mode == Mode::Count {
                0
            } else if is_masked {
                5
            } else {
                6
            };
            assert_limit(
                attempt(
                    &bytes,
                    mode,
                    &live,
                    exact
                        .with_max_segment_candidate_entries(entries - 1)
                        .expect("one under"),
                    &NeverCancel,
                ),
                entries - 1,
                entries,
                callbacks,
            );
            assert_limit(
                attempt(
                    &bytes,
                    mode,
                    &live,
                    exact
                        .with_max_total_candidate_bytes(logical_bytes - 1)
                        .expect("one under"),
                    &NeverCancel,
                ),
                logical_bytes - 1,
                logical_bytes,
                callbacks,
            );
            assert_limit(
                attempt(
                    &bytes,
                    mode,
                    &live,
                    exact
                        .with_max_scanned_posting_occurrences(2)
                        .expect("one under"),
                    &NeverCancel,
                ),
                2,
                3,
                0,
            );
        }

        for (label, replacement, expected) in [
            (
                "nonmonotone",
                vec![9, 1, 3, 3, 0, 1, 0],
                ExpectError::NonMonotone,
            ),
            (
                "out-of-range",
                vec![9, 1, 3, 3, 0, 1, 5],
                ExpectError::OutOfRange,
            ),
            (
                "trailing",
                vec![9, 1, 3, 4, 0, 1, 2, 9],
                ExpectError::Trailing,
            ),
        ] {
            let corrupt = corrupt_fixture(&bytes, &replacement);
            for mode in [Mode::Generic, Mode::Count] {
                let row = attempt(&corrupt, mode, &all_live, limits, &NeverCancel);
                expected.assert(row.result, label);
                assert!(row.ids.is_empty());
                assert_eq!(row.count, 0);
                assert_eq!(row.callbacks, 0, "{label}: validation precedes callbacks");
                assert_success(
                    &attempt(&bytes, mode, &all_live, limits, &NeverCancel),
                    mode,
                    false,
                );
            }
        }

        struct CountingCancel {
            polls: Cell<u64>,
            cancel_at: Option<u64>,
        }
        impl Cancellation for CountingCancel {
            fn is_cancelled(&self) -> bool {
                let poll = self.polls.get() + 1;
                self.polls.set(poll);
                matches!(self.cancel_at, Some(at) if poll >= at)
            }
        }
        let healthy = CountingCancel {
            polls: Cell::new(0),
            cancel_at: None,
        };
        assert_success(
            &attempt(&bytes, Mode::Generic, &all_live, limits, &healthy),
            Mode::Generic,
            false,
        );
        let p = healthy.polls.get();
        assert!(p > 0 && p <= 256, "measured cancellation bound P={p}");
        println!("PERF07E_Q04 cancellation_p={p}");
        for ordinal in 1..=p {
            let cancel = CountingCancel {
                polls: Cell::new(0),
                cancel_at: Some(ordinal),
            };
            let row = attempt(&bytes, Mode::Generic, &all_live, limits, &cancel);
            assert!(
                matches!(row.result, Err(SearchError::Cancelled)),
                "ordinal {ordinal}/{p}"
            );
            assert!(row.ids.is_empty());
            assert_eq!(row.count, 0);
            assert_eq!(cancel.polls.get(), ordinal);
            assert_success(
                &attempt(&bytes, Mode::Generic, &all_live, limits, &NeverCancel),
                Mode::Generic,
                false,
            );
        }
    }

    /// Replace only d:alpha; all unrelated term payloads retain their exact bytes.
    fn corrupt_fixture(bytes: &[u8], replacement: &[u8]) -> Vec<u8> {
        use crate::segment::dictionary::encode_dictionary;
        use crate::segment::format::{
            ContainerBuilder, ContainerKind, FEATURE_BASELINE, SectionKind, parse_container,
        };
        let limits = SegmentLimits::default();
        let reader = SegmentReader::open(bytes.to_vec(), limits).expect("healthy U admission");
        let original = parse_container(bytes, &limits).expect("container");
        let mut fields = reader.dictionary().expect("dictionary").fields().to_vec();
        let alpha = reader
            .dictionary()
            .expect("dictionary")
            .lookup(0, "alpha")
            .expect("d alpha");
        assert_eq!(reader.schema().fields()[0].name, "d");
        assert_eq!(alpha.doc_freq, 3);
        let start = usize::try_from(alpha.postings_offset).expect("offset");
        let end = start + usize::try_from(alpha.postings_length).expect("length");
        let mut sections: Vec<_> = original
            .sections()
            .iter()
            .map(|section| {
                let start = usize::try_from(section.offset).expect("section offset");
                let end = start + usize::try_from(section.length).expect("section length");
                (
                    section.kind,
                    section.flags,
                    section.aux,
                    bytes[start..end].to_vec(),
                )
            })
            .collect();
        let postings = &mut sections
            .iter_mut()
            .find(|row| row.0 == SectionKind::Postings)
            .expect("postings")
            .3;
        assert_eq!(
            &postings[start..end],
            ALPHA,
            "independent literal before corruption"
        );
        let original_postings = postings.clone();
        postings.splice(start..end, replacement.iter().copied());
        let delta = replacement
            .len()
            .checked_sub(ALPHA.len())
            .expect("same size or trailing byte");
        for (field_id, entries) in &mut fields {
            for entry in entries {
                if *field_id == 0 && entry.term == "alpha" {
                    entry.postings_length = replacement.len() as u64;
                } else {
                    let old_start = usize::try_from(entry.postings_offset).expect("old offset");
                    let length = usize::try_from(entry.postings_length).expect("other length");
                    assert!(
                        old_start + length <= start || old_start >= end,
                        "disjoint term extent"
                    );
                    if old_start >= end {
                        entry.postings_offset += delta as u64;
                    }
                    let new_start = usize::try_from(entry.postings_offset).expect("new offset");
                    assert_eq!(
                        &postings[new_start..new_start + length],
                        &original_postings[old_start..old_start + length]
                    );
                }
            }
        }
        sections
            .iter_mut()
            .find(|row| row.0 == SectionKind::Dictionary)
            .expect("dictionary section")
            .3 = encode_dictionary(&fields, &limits).expect("dictionary offsets");
        let mut builder = ContainerBuilder::new(ContainerKind::Segment, reader.doc_count());
        let mut baseline_consumed = false;
        for &(id, version) in reader.required_features() {
            if !baseline_consumed && (id, version) == (FEATURE_BASELINE, 1) {
                baseline_consumed = true;
            } else {
                builder.require_feature(id, version);
            }
        }
        assert!(baseline_consumed);
        for &(id, version) in reader.optional_features() {
            builder.optional_feature(id, version);
        }
        for (kind, flags, aux, body) in sections {
            builder.section(kind, flags, aux, body);
        }
        let repaired = builder.build().expect("rebuild outer integrity");
        let rebuilt = parse_container(&repaired, &limits).expect("valid outer integrity");
        assert_eq!(rebuilt.required_features(), original.required_features());
        assert_eq!(rebuilt.optional_features(), original.optional_features());
        repaired
    }

    enum ExpectError {
        NonMonotone,
        OutOfRange,
        Trailing,
    }
    impl ExpectError {
        fn assert(&self, result: SearchResult<()>, label: &str) {
            match (self, result) {
                (
                    Self::NonMonotone,
                    Err(SearchError::Segment(crate::segment::SegmentError::NonMonotoneDocId {
                        previous,
                        next,
                    })),
                ) => {
                    assert_eq!((previous, next), (1, 1), "{label}");
                }
                (
                    Self::OutOfRange,
                    Err(SearchError::Segment(crate::segment::SegmentError::Corrupt {
                        context,
                        detail,
                    })),
                ) => {
                    assert_eq!(
                        (context, detail.as_str()),
                        ("document-only postings", "doc id out of range"),
                        "{label}"
                    );
                }
                (
                    Self::Trailing,
                    Err(SearchError::Segment(crate::segment::SegmentError::Corrupt {
                        context,
                        detail,
                    })),
                ) => {
                    assert_eq!(
                        (context, detail.as_str()),
                        ("document-only postings", "doc stream trailing bytes"),
                        "{label}"
                    );
                }
                (_, other) => panic!("{label}: exact codec error required, got {other:?}"),
            }
        }
    }
}

/// PERF-07-F bounded-execution unit bodies.
#[cfg(test)]
mod perf07f_tests {
    use super::*;
    use crate::analysis::{Cancellation, CancellationFlag, NeverCancel};
    use crate::search::perf07f_support as support;
    use crate::search::perf07f_support::{CorruptMode, Family};

    const P_VALUES: [usize; 8] = [0, 1, 127, 128, 129, 255, 256, 257];

    fn field_id(reader: &SegmentReader) -> u32 {
        reader.schema().field_id("tag").expect("tag field")
    }

    fn fresh_budget() -> CandidateBudget {
        CandidateBudget::new(&SearchLimits::default())
    }

    fn bound_meter() -> MixedWorkMeter<'static> {
        MixedWorkMeter::new(u64::MAX, u64::MAX, u64::MAX, &NeverCancel)
    }

    struct CountRun {
        count: u64,
        observations: perf07f_observation::Counts,
    }

    /// Open a budgeted fixture owner for the direct evaluator bodies.
    fn budgeted_owner(bytes: Vec<u8>) -> SegmentReader {
        SegmentReader::open_with_test_access_budget(bytes, u64::MAX / 4)
            .expect("budgeted fixture reader")
    }

    /// Warm one owner's completed positional-validation proof.
    fn warm_strict_proof(reader: &SegmentReader) {
        let pid = field_id(reader);
        assert!(
            reader
                .bind_key_identity(&NeverCancel)
                .expect("B3 identity")
                .is_some(),
            "strict fixture must retain a complete identity"
        );
        assert!(
            reader.ready_key_identity().is_some(),
            "strict fixture B3 is Ready"
        );
        let mut cursor = reader
            .postings(pid, "common")
            .expect("postings open")
            .expect("term present")
            .into_doc_freq();
        while cursor
            .next_with(&NeverCancel)
            .expect("clean traversal")
            .is_some()
        {}
    }

    /// Reset at the measured-call boundary, after fixture creation and warmup.
    fn reset_count_omissions() {
        perf07f_observation::reset();
        test_observation::reset();
        test_observation::reset_scorer_calls();
        crate::search::score::c3_score_observation::reset();
        crate::search::b2_observation::reset();
        crate::search::b3_observation::reset();
        crate::segment::reader::reset_b3_counters();
        crate::segment::reader::test_observation::reset();
        crate::segment::reader::perf07a_observation::reset();
        crate::segment::docs_postings::perf07e_observation::reset();
        crate::segment::postings::perf07b_observation::reset();
    }

    fn assert_count_omissions(observed: &perf07f_observation::Counts, label: &str) {
        assert_eq!(
            test_observation::generic_scorer_calls(),
            0,
            "{label}: generic scorer"
        );
        assert_eq!(
            test_observation::single_term_scorer_calls(),
            0,
            "{label}: single scorer"
        );
        assert_eq!(
            crate::search::score::c3_score_observation::calls(),
            0,
            "{label}: BM25"
        );
        assert_eq!(
            test_observation::count(),
            0,
            "{label}: membership callbacks"
        );
        assert_eq!(
            (
                observed.materialized_leaf_entries,
                observed.topk_admissions,
                observed.key_probe_attempts,
                observed.postings_probe_attempts,
                observed.provisional_attempts,
                observed.provisional_callbacks,
                observed.tail_callbacks,
                observed.primary_barriers
            ),
            (0, 0, 0, 0, 0, 0, 0, 0),
            "{label}: no candidate/strict machinery"
        );
        assert_eq!(
            (
                observed.shared_candidate_attempts,
                observed.shared_candidate_callbacks,
                observed.candidate_faults,
            ),
            (0, 0, 0),
            "{label}: no shared candidate handler activity"
        );
        assert!(
            !observed.candidate_error_saved,
            "{label}: no pending candidate error"
        );
        assert_eq!(
            (
                crate::search::b2_observation::map_preparations(),
                crate::search::b2_observation::bound_columns(),
                crate::search::b2_observation::numeric_candidates(),
                crate::search::b2_observation::owned_single_strings()
            ),
            (0, 0, 0, 0),
            "{label}: no ordinal work"
        );
        assert_eq!(
            (
                crate::segment::reader::b3_build_attempts(),
                crate::segment::reader::b3_directory_builds(),
                crate::segment::reader::b3_meta_reads(),
                crate::segment::reader::b3_raw_key_borrows(),
                crate::search::b3_observation::owned_key_materializations()
            ),
            (0, 0, 0, 0, 0),
            "{label}: no identity work"
        );
        assert_eq!(
            crate::segment::reader::test_observation::selected_keys_owned(),
            0,
            "{label}: no selected-key allocation"
        );
        assert_eq!(
            crate::segment::reader::perf07a_observation::counts(),
            crate::segment::reader::perf07a_observation::Counts::default(),
            "{label}: all eight stored/projection observations stay zero"
        );
    }

    fn run_count(family: Family, physical_rows: usize, live: &[bool]) -> CountRun {
        let reader = support::open_reader(support::count_segment(family, physical_rows));
        let id = field_id(&reader);
        let mut budget = fresh_budget();
        let mut meter = bound_meter();
        reset_count_omissions();
        let count = count_single_term_bounded_with(
            &reader,
            id,
            "common",
            live,
            &mut budget,
            &mut meter,
            &NeverCancel,
        )
        .expect("bounded count");
        let observations = perf07f_observation::snapshot();
        assert_count_omissions(&observations, family.label());
        if family.docs_only() {
            assert_eq!(
                crate::segment::docs_postings::perf07e_observation::counts(),
                (physical_rows as u64, 0),
                "Docs reads only document ids"
            );
            assert_eq!(
                crate::segment::postings::perf07b_observation::counts(),
                crate::segment::postings::perf07b_observation::Counts::default(),
                "Docs has no positional proof activity"
            );
        }
        CountRun {
            count,
            observations,
        }
    }

    /// The literal count-block contents for one family/mask, derived from the
    /// fixture rules alone (never from a second decode).
    fn literal_block_rows(
        family: Family,
        physical_rows: usize,
        live: &[bool],
    ) -> Vec<perf07f_observation::BlockRows> {
        let mut blocks = Vec::new();
        let mut offset = 0usize;
        while offset < physical_rows {
            let physical = (physical_rows - offset).min(BOUNDED_BLOCK_ROWS);
            let ids: Vec<u64> = (offset..offset + physical)
                .filter(|doc_id| live[*doc_id])
                .map(|doc_id| doc_id as u64)
                .collect();
            blocks.push(if family.docs_only() {
                perf07f_observation::BlockRows::Docs(ids)
            } else {
                perf07f_observation::BlockRows::Pairs(
                    ids.into_iter()
                        .map(|doc_id| (doc_id, support::fixture_frequency(doc_id)))
                        .collect(),
                )
            });
            offset += physical;
        }
        blocks
    }

    /// R01: every family, every P value, both live configurations.
    #[test]
    fn perf07f_r01_block_boundaries_and_detail() {
        let mut rows = 0usize;
        for family in Family::ALL {
            for physical_rows in P_VALUES {
                let configurations: [(&str, Vec<bool>); 2] = [
                    ("all-live", support::live_all(physical_rows)),
                    ("masked", support::masked_live(physical_rows)),
                ];
                for (label, live) in configurations {
                    perf07f_observation::reset();
                    let reader =
                        support::open_reader(support::count_segment(family, physical_rows));
                    let id = field_id(&reader);
                    let mut budget = fresh_budget();
                    let mut meter = bound_meter();
                    let count = count_single_term_bounded_with(
                        &reader,
                        id,
                        "common",
                        &live,
                        &mut budget,
                        &mut meter,
                        &NeverCancel,
                    )
                    .unwrap_or_else(|error| {
                        panic!(
                            "{} P={physical_rows} {label}: bounded count failed: {error:?}",
                            family.label()
                        )
                    });
                    let context = format!("{} P={physical_rows} {label}", family.label());
                    assert_eq!(
                        count,
                        support::expected_matched(&live),
                        "{context}: exact effective-live count"
                    );
                    let observed = perf07f_observation::snapshot();
                    assert_eq!(observed.count_admissions, 1, "{context}: one admission");
                    assert_eq!(
                        observed.decoder_creations,
                        u64::from(physical_rows > 0),
                        "{context}: one execution decoder only when the term exists"
                    );
                    assert_eq!(
                        observed.decoder_next_calls,
                        if physical_rows > 0 {
                            physical_rows as u64 + 1
                        } else {
                            0
                        },
                        "{context}: P+1 real next calls, or none for an absent term"
                    );
                    assert_eq!(
                        observed.physical_rows, physical_rows as u64,
                        "{context}: every physical row decoded exactly once"
                    );
                    assert_eq!(
                        observed.terminal_eofs,
                        u64::from(physical_rows > 0),
                        "{context}: one authoritative EOF only when a stream exists"
                    );
                    assert_eq!(
                        observed.materialized_leaf_entries, 0,
                        "{context}: the materialized leaf builder never runs"
                    );
                    assert_eq!(
                        observed.blocks,
                        support::expected_block_geometry(physical_rows, &live),
                        "{context}: exact per-block physical/live geometry"
                    );
                    // Actual retained block contents, derived from the input rules.
                    assert_eq!(
                        observed.block_contents,
                        literal_block_rows(family, physical_rows, &live),
                        "{context}: actual block contents"
                    );
                    assert_eq!(
                        observed.block_contents.len(),
                        observed.blocks.len(),
                        "{context}: one content trace per completed block"
                    );
                    for (index, rows) in observed.block_contents.iter().enumerate() {
                        assert_eq!(
                            rows.len() as u64,
                            observed.blocks[index].1,
                            "{context}: block {index} content length"
                        );
                        if family.docs_only() {
                            assert!(
                                matches!(rows, perf07f_observation::BlockRows::Docs(_)),
                                "{context}: true Docs retains ids only"
                            );
                        } else {
                            assert!(
                                matches!(rows, perf07f_observation::BlockRows::Pairs(_)),
                                "{context}: frequency/positional retains genuine pairs"
                            );
                        }
                    }
                    assert!(
                        observed.max_live_block_rows <= BOUNDED_BLOCK_ROWS as u64,
                        "{context}: bounded live block"
                    );
                    assert!(
                        observed.blocks.iter().all(|(physical, live_rows)| {
                            *physical <= BOUNDED_BLOCK_ROWS as u64
                                && *live_rows <= BOUNDED_BLOCK_ROWS as u64
                        }),
                        "{context}: no block exceeds the fixed capacity"
                    );
                    rows += 1;
                }
            }
        }
        assert_eq!(rows, 9 * 8 * 2, "144 count boundary rows");

        // Nine supplementary dead-middle rows: an empty live block must not end
        // traversal. Kept out of the 144 count above.
        let mut dead_middle = 0usize;
        for family in Family::ALL {
            let physical_rows = 257usize;
            let live: Vec<bool> = (0..physical_rows).map(|id| id < 128 || id == 256).collect();
            assert_eq!(support::expected_matched(&live), 129);
            perf07f_observation::reset();
            let reader = support::open_reader(support::count_segment(family, physical_rows));
            let id = field_id(&reader);
            let mut budget = fresh_budget();
            let mut meter = bound_meter();
            let count = count_single_term_bounded_with(
                &reader,
                id,
                "common",
                &live,
                &mut budget,
                &mut meter,
                &NeverCancel,
            )
            .expect("dead-middle count");
            let context = format!("{} dead-middle", family.label());
            assert_eq!(count, 129, "{context}: exact count across the empty block");
            let observed = perf07f_observation::snapshot();
            assert_eq!(
                observed.blocks,
                vec![(128, 128), (128, 0), (1, 1)],
                "{context}: empty live block advances the physical boundary"
            );
            assert_eq!(
                observed.decoder_next_calls, 258,
                "{context}: full traversal"
            );
            assert_eq!(
                observed.terminal_eofs, 1,
                "{context}: terminal after the last row"
            );
            let expected_ids: Vec<u64> = (0..128u64).chain(std::iter::once(256)).collect();
            assert_eq!(
                observed.block_contents[0].doc_ids(),
                (0..128u64).collect::<Vec<_>>(),
                "{context}: first block ids"
            );
            assert_eq!(
                observed.block_contents[1].doc_ids(),
                Vec::<u64>::new(),
                "{context}: middle block retains nothing"
            );
            assert_eq!(
                observed.block_contents[2].doc_ids(),
                vec![256],
                "{context}: final block ids"
            );
            assert_eq!(
                observed
                    .block_contents
                    .iter()
                    .flat_map(|rows| rows.doc_ids())
                    .collect::<Vec<_>>(),
                expected_ids,
                "{context}: flattened contents"
            );
            if !family.docs_only() {
                assert_eq!(
                    observed.block_contents[2].pairs(),
                    &[(256, support::fixture_frequency(256))],
                    "{context}: final genuine frequency"
                );
            }
            dead_middle += 1;
        }
        assert_eq!(dead_middle, 9, "nine dead-middle family rows");

        // The strict positional boundary mechanism: three certified positional
        // families over seven P values and both masks.
        let mut strict_rows = 0usize;
        for family in [Family::SplitPos, Family::AdaptivePos, Family::EPos] {
            for physical_rows in [1usize, 127, 128, 129, 255, 256, 257] {
                for (label, live) in [
                    ("all-live", support::live_all(physical_rows)),
                    ("masked", support::masked_live(physical_rows)),
                ] {
                    let context = format!("{} P={physical_rows} {label}", family.label());
                    let bytes = support::segment_with_postings(
                        family,
                        physical_rows,
                        &support::fixture_postings(family, physical_rows),
                    );
                    let run = run_strict(
                        bytes,
                        live.clone(),
                        limits_with(u64::MAX, u64::MAX, u64::MAX, u64::MAX),
                        None,
                    );
                    // Exactly one private ledger drop for this direct evaluator run.
                    assert_eq!(
                        run.ledger.events, 1,
                        "{context}: one private accounting-copy drop"
                    );
                    assert_ledger_receipt(run.ledger, 0, 0, 0, &context);
                    let after = run.ledger.after;
                    assert_eq!(
                        (
                            after.segment_entries,
                            after.segment_bytes,
                            after.outstanding_entries,
                            after.outstanding_bytes,
                            after.global_bytes,
                        ),
                        (0, 0, 0, 0, 0),
                        "{context}: the primary copy released everything"
                    );
                    let matched = run
                        .result
                        .unwrap_or_else(|error| panic!("{context}: strict evaluator: {error:?}"));
                    assert_eq!(
                        matched,
                        support::expected_matched(&live) as usize,
                        "{context}: matched count"
                    );
                    let observed = &run.observations;
                    assert_eq!(observed.physical_rows, physical_rows as u64, "{context}");
                    // Exact full-block geometry with literal per-block live counts.
                    let full_blocks = physical_rows / BOUNDED_BLOCK_ROWS;
                    let tail_rows = physical_rows % BOUNDED_BLOCK_ROWS;
                    let live_in = |offset: usize, physical: usize| -> u64 {
                        live[offset..offset + physical]
                            .iter()
                            .filter(|flag| **flag)
                            .count() as u64
                    };
                    let expected_blocks: Vec<(u64, u64)> = (0..full_blocks)
                        .map(|block| {
                            (
                                128u64,
                                live_in(block * BOUNDED_BLOCK_ROWS, BOUNDED_BLOCK_ROWS),
                            )
                        })
                        .collect();
                    assert_eq!(
                        observed.blocks, expected_blocks,
                        "{context}: full-block geometry"
                    );
                    if tail_rows > 0 {
                        assert_eq!(
                            observed
                                .held_tail
                                .as_ref()
                                .map(perf07f_observation::BlockRows::len),
                            Some(live_in(full_blocks * BOUNDED_BLOCK_ROWS, tail_rows) as usize),
                            "{context}: held tail length"
                        );
                    } else {
                        assert!(observed.held_tail.is_none(), "{context}: empty tail");
                    }
                    assert!(
                        observed.pending_error_free(),
                        "{context}: no pending candidate error"
                    );
                    assert_eq!(
                        observed.decoder_next_calls,
                        physical_rows as u64 + 1,
                        "{context}: P+1 calls"
                    );
                    assert_eq!(observed.terminal_eofs, 1, "{context}: one real EOF");
                    assert_eq!(observed.primary_barriers, 1, "{context}: one barrier");
                    assert_eq!(
                        observed.materialized_leaf_entries, 0,
                        "{context}: no materialized builder"
                    );
                    let expected_scanned = (0..physical_rows as u64)
                        .map(support::fixture_frequency)
                        .sum::<u64>();
                    assert_eq!(run.scanned, expected_scanned, "{context}: scanned");
                    assert_eq!(
                        run.work,
                        physical_rows as u64 + expected_scanned + support::expected_matched(&live),
                        "{context}: work P + sum(tf) + N"
                    );
                    // Zero positional reads on the certified execution.
                    assert_eq!(
                        run.position_activity,
                        (0, 0),
                        "{context}: certified execution reads no positions"
                    );
                    // Actual invoked full-block rows plus the held tail equal the
                    // literal live input sequence.
                    let literal: Vec<(u64, u64)> = live
                        .iter()
                        .enumerate()
                        .filter(|(_, flag)| **flag)
                        .map(|(doc_id, _)| {
                            (doc_id as u64, support::fixture_frequency(doc_id as u64))
                        })
                        .collect();
                    let mut actual = run.invoked.clone();
                    if let Some(tail) = observed.held_tail.as_ref() {
                        actual.extend_from_slice(tail.pairs());
                    }
                    assert_eq!(actual, literal, "{context}: executed sequence");
                    let tail_len = observed
                        .held_tail
                        .as_ref()
                        .map(perf07f_observation::BlockRows::len)
                        .unwrap_or(0);
                    let expected_tail = if physical_rows % BOUNDED_BLOCK_ROWS == 0 {
                        0
                    } else {
                        let offset = physical_rows / BOUNDED_BLOCK_ROWS * BOUNDED_BLOCK_ROWS;
                        live[offset..].iter().filter(|flag| **flag).count()
                    };
                    assert_eq!(tail_len, expected_tail, "{context}: held tail length");
                    if expected_tail > 0 {
                        assert!(
                            observed.held_tail.is_some(),
                            "{context}: a nonempty final partial block is observed"
                        );
                    }
                    assert_eq!(
                        observed
                            .blocks
                            .iter()
                            .map(|(_, live_rows)| *live_rows)
                            .sum::<u64>()
                            + tail_len as u64,
                        support::expected_matched(&live),
                        "{context}: geometry covers every live row"
                    );
                    assert!(observed.max_live_block_rows <= BOUNDED_BLOCK_ROWS as u64);
                    assert_eq!(
                        run.budget_balances,
                        (0, 0, 0),
                        "{context}: actual budget cleaned"
                    );
                    strict_rows += 1;
                }
            }
        }
        assert_eq!(strict_rows, 3 * 7 * 2, "42 strict positional boundary rows");
    }

    /// X01: exact count across details and masks, with no score/key/sort work.
    #[test]
    fn perf07f_x01_exact_count_all_details_and_masks() {
        // Dense 257-row corpus: all-live, four-deletion mask and all-deleted.
        for family in Family::ALL {
            let all_live = support::live_all(257);
            let masked = support::masked_live(257);
            let all_dead = vec![false; 257];
            for (label, live, expected) in [
                ("all-live", all_live.as_slice(), 257u64),
                ("four-deletion", masked.as_slice(), 253u64),
                ("all-deleted", all_dead.as_slice(), 0u64),
            ] {
                let run = run_count(family, 257, live);
                assert_eq!(
                    run.count,
                    expected,
                    "{} {label}: exact count",
                    family.label()
                );
                assert!(
                    run.observations.max_live_block_rows <= BOUNDED_BLOCK_ROWS as u64,
                    "{} {label}: bounded live block",
                    family.label()
                );
            }
            // Absent term (P=0) returns an exact zero with no fabricated block.
            let absent = run_count(family, 0, &[]);
            assert_eq!(absent.count, 0, "{} absent term", family.label());
            assert_eq!(
                absent.observations.decoder_creations,
                0,
                "{} absent term: no decoder",
                family.label()
            );
        }
        // Independent N != M fixture for the three reduced/full details.
        let dead = [0u64, 3, 6, 9, 12, 15, 18, 20, 21, 22];
        let live: Vec<bool> = (0..40u64).map(|id| !dead.contains(&id)).collect();
        assert_eq!(support::expected_matched(&live), 30, "N");
        let expected_ids: Vec<u64> = vec![1, 2, 4, 5, 7, 8, 10, 11, 13, 14, 16, 17, 19];
        for family in [Family::EDocs, Family::EFreq, Family::EPos] {
            let bytes = support::segment_with_postings(
                family,
                40,
                &support::unit_frequency_postings(family, 20),
            );
            let reader = SegmentReader::open_with_test_access_budget(bytes.clone(), u64::MAX / 4)
                .expect("budgeted owner");
            let id = field_id(&reader);
            let mut budget = fresh_budget();
            let mut meter = bound_meter();
            reset_count_omissions();
            let ledger_scope = perf07f_ledger_witness::Scope::arm();
            let count = count_single_term_bounded_with(
                &reader,
                id,
                "common",
                &live,
                &mut budget,
                &mut meter,
                &NeverCancel,
            )
            .unwrap_or_else(|error| panic!("{}: {error:?}", family.label()));
            let receipt = ledger_receipt();
            drop(ledger_scope);
            let context = format!("{} N!=M", family.label());
            assert_eq!(count, 13, "{context}: M");
            assert_eq!(meter.scanned_used(), 20, "{context}: P");
            assert_eq!(meter.total_used(), 70, "{context}: P + sum(tf) + N");
            let observed = perf07f_observation::snapshot();
            assert_eq!(observed.physical_rows, 20, "{context}");
            assert_eq!(
                observed.max_live_prefix_rows, 13,
                "{context}: peak leaf entries"
            );
            assert_eq!(observed.materialized_leaf_entries, 0, "{context}");
            assert_eq!(
                observed.topk_admissions + observed.key_probe_attempts,
                0,
                "{context}"
            );
            assert_eq!(
                observed
                    .block_contents
                    .iter()
                    .flat_map(|rows| rows.doc_ids())
                    .collect::<Vec<_>>(),
                expected_ids,
                "{context}: matching ids"
            );
            assert_eq!(budget.segment_entries(), 0, "{context}: released");
            assert_eq!(budget.segment_bytes(), 0, "{context}: released");
            let docs = crate::segment::docs_postings::perf07e_observation::counts();
            match family {
                Family::EDocs => assert_eq!(docs, (20, 0), "{context}: no frequency read"),
                _ => {
                    // Frequency/positional families read one genuine frequency
                    // per decoded posting and never enter the Docs decoder, so
                    // the document-only varint witness stays at zero.
                    assert_eq!(docs, (0, 20), "{context}: genuine frequency reads only");
                }
            }
            assert_count_omissions(&observed, &context);
            assert_ledger_receipt(receipt, 0, 0, 0, &context);
            assert_eq!(budget.global_bytes(), 0, "{context}: actual global balance");
            if family == Family::EDocs {
                assert_eq!(
                    crate::segment::postings::perf07b_observation::counts(),
                    crate::segment::postings::perf07b_observation::Counts::default(),
                    "{context}: all B proof fields stay zero"
                );
            }
        }

        // The count producer never enters a scorer or the materialized builder.
        let _ = run_count(Family::EPos, 257, &support::live_all(257));
        assert_eq!(test_observation::generic_scorer_calls(), 0);
        assert_eq!(test_observation::single_term_scorer_calls(), 0);
        assert_eq!(perf07f_observation::snapshot().materialized_leaf_entries, 0);
    }

    /// Preserve the full private outcome, including the exact pending callback error.
    type StrictRawReceipt = (
        SearchResult<BoundedStrictOutcome>,
        perf07f_observation::Counts,
        u64,
        u64,
        (u64, u64, u64),
        LedgerReceipt,
        Vec<(u64, u64)>,
    );

    /// The caller owns the actual budget and meter, so they survive a caught unwind.
    fn execute_strict_raw_on(
        reader: &SegmentReader,
        live: &[bool],
        budget: &mut CandidateBudget,
        meter: &mut MixedWorkMeter<'_>,
        mut callback: impl FnMut(u64, u64) -> SearchResult<()>,
    ) -> (SearchResult<BoundedStrictOutcome>, Vec<(u64, u64)>) {
        let pid = field_id(reader);
        let cursor = reader
            .prepared_doc_freq_for_streaming(pid, "common")
            .expect("fresh certified cursor on the retained owner");
        let view = LiveDocsView::from_test_flags(Rc::new(live.to_vec()));
        let live_summary = crate::search::score::prepare_live_summary(std::slice::from_ref(&view))
            .expect("live summary");
        let leaves = vec![CompiledLeaf::Term {
            field_id: pid,
            terms: vec!["common".to_owned()],
        }];
        let positive = BTreeSet::from([0usize]);
        let mut invoked = Vec::new();
        let outcome = visit_strict_term_bounded_with::<false, _>(
            &leaves,
            pid,
            "common",
            cursor,
            None,
            &positive,
            0,
            view.as_slice(),
            &live_summary,
            budget,
            meter,
            &NeverCancel,
            None,
            None,
            &mut |doc_id, freq, _budget| {
                invoked.push((doc_id, freq));
                callback(doc_id, freq)
            },
        );
        (outcome, invoked)
    }

    fn run_strict_raw_on(
        reader: &SegmentReader,
        live: &[bool],
        limits: SearchLimits,
        callback: impl FnMut(u64, u64) -> SearchResult<()>,
    ) -> StrictRawReceipt {
        let mut budget = CandidateBudget::new(&limits);
        let mut meter = MixedWorkMeter::new(
            limits.max_total_work_units(),
            limits.max_typed_work_units(),
            limits.max_scanned_posting_occurrences(),
            &NeverCancel,
        );
        perf07f_observation::reset();
        let scope = perf07f_ledger_witness::Scope::arm();
        let (outcome, invoked) =
            execute_strict_raw_on(reader, live, &mut budget, &mut meter, callback);
        let receipt = ledger_receipt();
        drop(scope);
        (
            outcome,
            perf07f_observation::snapshot(),
            meter.total_used(),
            meter.scanned_used(),
            (
                budget.segment_entries(),
                budget.segment_bytes(),
                budget.global_bytes(),
            ),
            receipt,
            invoked,
        )
    }

    fn assert_raw_recovery(
        reader: &SegmentReader,
        live: &[bool],
        limits: SearchLimits,
        label: &str,
    ) {
        let (result, observed, work, scanned, balances, receipt, invoked) =
            run_strict_raw_on(reader, live, limits, |_, _| Ok(()));
        let outcome = result.expect("healthy direct strict recovery");
        assert_eq!(outcome.matched_count, 257, "{label}");
        assert!(
            outcome.pending_candidate_error.is_none(),
            "{label}: no saved failure"
        );
        assert_eq!(
            outcome
                .tail
                .as_slice()
                .iter()
                .map(|row| (row.doc_id, row.freq))
                .collect::<Vec<_>>(),
            vec![(256, 1)],
            "{label}: retained real tail"
        );
        assert_eq!((work, scanned), (771, 257), "{label}: exact meter");
        assert_eq!(
            (
                observed.physical_rows,
                observed.decoder_next_calls,
                observed.terminal_eofs,
                observed.primary_barriers,
                observed.completed_segments
            ),
            (257, 258, 1, 1, 0),
            "{label}"
        );
        assert_eq!(
            invoked,
            (0..256).map(|id| (id, 1)).collect::<Vec<_>>(),
            "{label}: actual full-block offers"
        );
        assert_eq!(balances, (0, 0, 0), "{label}: actual outer budget");
        assert_ledger_receipt(receipt, 0, 0, 0, label);
    }

    /// X04: a saved callback error and a real unwind, both with actual owner reuse.
    fn strict_callback_error_and_unwind() {
        let owner = budgeted_owner(support::segment_with_postings(
            support::STRICT_FAMILY,
            257,
            &support::unit_postings(&(0..257).collect::<Vec<u64>>()),
        ));
        warm_strict_proof(&owner);
        let live = support::live_all(257);
        let generous = limits_with(u64::MAX, u64::MAX, u64::MAX, u64::MAX);
        let (result, observed, work, scanned, balances, receipt, invoked) =
            run_strict_raw_on(&owner, &live, generous, |doc_id, freq| {
                assert_eq!(
                    (doc_id, freq),
                    (0, 1),
                    "all later callbacks must be suppressed"
                );
                Err(SearchError::CorruptIndex {
                    detail: perf07f_observation::INJECTED_CANDIDATE_DETAIL.to_owned(),
                })
            });
        let outcome = result.expect("primary succeeds while retaining the callback failure");
        assert_eq!(outcome.matched_count, 257);
        assert!(
            matches!(&outcome.pending_candidate_error,
            Some(SearchError::CorruptIndex {detail}) if detail == perf07f_observation::INJECTED_CANDIDATE_DETAIL),
            "the actual private outcome preserves the exact typed pending callback error"
        );
        assert_eq!(
            outcome
                .tail
                .as_slice()
                .iter()
                .map(|row| (row.doc_id, row.freq))
                .collect::<Vec<_>>(),
            vec![(256, 1)]
        );
        assert_eq!((work, scanned), (771, 257));
        assert_eq!(
            (
                observed.physical_rows,
                observed.decoder_next_calls,
                observed.terminal_eofs,
                observed.primary_barriers,
                observed.provisional_attempts,
                observed.provisional_callbacks,
                observed.tail_callbacks,
                observed.completed_segments
            ),
            (257, 258, 1, 1, 1, 0, 0, 0)
        );
        assert!(observed.candidate_error_saved);
        assert_eq!(
            observed.held_tail.as_ref().expect("observed tail").pairs(),
            &[(256, 1)]
        );
        assert_eq!(invoked, vec![(0, 1)]);
        assert_eq!(balances, (0, 0, 0));
        assert_ledger_receipt(receipt, 0, 0, 0, "callback error primary barrier");
        assert_raw_recovery(&owner, &live, generous, "after callback error");

        // Keep the real budget and meter outside catch_unwind. Observe their real
        // post-unwind values and the nonallocating Drop receipt before closing it.
        let mut budget = CandidateBudget::new(&generous);
        let mut meter = MixedWorkMeter::new(
            generous.max_total_work_units(),
            generous.max_typed_work_units(),
            generous.max_scanned_posting_occurrences(),
            &NeverCancel,
        );
        perf07f_observation::reset();
        let scope = perf07f_ledger_witness::Scope::arm();
        let unwind = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            execute_strict_raw_on(&owner, &live, &mut budget, &mut meter, |doc_id, freq| {
                assert_eq!(
                    (doc_id, freq),
                    (0, 1),
                    "unwind is the first callback's actual input"
                );
                panic!("INJECTED_PERF07F_CALLBACK_UNWIND")
            })
        }));
        let payload = match unwind {
            Err(payload) => payload,
            Ok(_) => panic!("the injected callback must unwind"),
        };
        let message = payload
            .downcast_ref::<&str>()
            .copied()
            .or_else(|| payload.downcast_ref::<String>().map(String::as_str));
        assert_eq!(
            message,
            Some("INJECTED_PERF07F_CALLBACK_UNWIND"),
            "exact panic payload"
        );
        let observed = perf07f_observation::snapshot();
        assert_eq!(
            (
                observed.physical_rows,
                observed.decoder_next_calls,
                meter.scanned_used(),
                meter.total_used()
            ),
            (128, 128, 128, 256),
            "exact unwind phase"
        );
        assert_eq!(
            (
                observed.terminal_eofs,
                observed.primary_barriers,
                observed.completed_segments,
                observed.committed_matches,
                observed.provisional_attempts,
                observed.provisional_callbacks,
                observed.tail_callbacks
            ),
            (0, 0, 0, 0, 1, 0, 0)
        );
        assert_eq!(observed.blocks, vec![(128, 128)]);
        assert!(observed.held_tail.is_none());
        assert_eq!(observed.held_tail_physical, 0);
        assert!(
            !observed.candidate_error_saved,
            "panic is not a returned callback error"
        );
        let receipt = ledger_receipt();
        assert_ledger_receipt(receipt, 128, 2048, 0, "actual unwind Drop");
        assert_eq!(
            (
                budget.segment_entries(),
                budget.segment_bytes(),
                budget.global_bytes()
            ),
            (0, 0, 0),
            "caller-owned actual budget is clean after the caught unwind"
        );
        drop(scope);
        assert_raw_recovery(&owner, &live, generous, "after callback unwind");
    }

    /// X02 (count arm): literal logical boundaries, incoming global bytes and
    /// same-owner recovery.
    #[test]
    fn perf07f_x02_literal_resource_boundaries() {
        // Small fixture: P=20, every frequency one, live mask deletes every third
        // id starting at zero, so M = N = 13.
        let physical_rows = 20usize;
        let live: Vec<bool> = (0..physical_rows as u64)
            .map(|doc_id| doc_id % 3 != 0)
            .collect();
        assert_eq!(support::expected_matched(&live), 13);
        // Per-record work is `1 + freq` and the count examination charges N.
        let base_work = 2 * physical_rows as u64;
        let expected_work = base_work + 13;
        let expected_entries = 13u64;
        let expected_bytes = expected_entries * TERM_POSTING_BYTES;

        let context = "small count fixture";
        assert_eq!(expected_entries, 13, "{context}: entries");
        assert_eq!(expected_bytes, 208, "{context}: bytes");

        // The exact count succeeds under generous limits.
        let bytes = support::segment_with_postings(
            Family::EPos,
            physical_rows,
            &support::unit_frequency_postings(Family::EPos, physical_rows),
        );
        let reader = support::open_reader(bytes.clone());
        let id = field_id(&reader);
        let mut budget = fresh_budget();
        let mut meter = bound_meter();
        let count = count_single_term_bounded_with(
            &reader,
            id,
            "common",
            &live,
            &mut budget,
            &mut meter,
            &NeverCancel,
        )
        .expect("healthy count");
        assert_eq!(count, 13);
        assert_eq!(meter.total_used(), expected_work);

        fn assert_count_limit(
            bytes: &[u8],
            live: &[bool],
            scanned: u64,
            total: u64,
            label: &str,
        ) -> SearchError {
            let reader = support::open_reader(bytes.to_vec());
            let id = field_id(&reader);
            let mut budget = fresh_budget();
            let mut meter = MixedWorkMeter::new(total, u64::MAX, scanned, &NeverCancel);
            count_single_term_bounded_with(
                &reader,
                id,
                "common",
                live,
                &mut budget,
                &mut meter,
                &NeverCancel,
            )
            .expect_err(label)
        }
        let scanned_error = assert_count_limit(&bytes, &live, 19, u64::MAX, "scanned one-under");
        assert!(
            matches!(
                scanned_error,
                SearchError::ResourceLimit {
                    limit: 19,
                    requested
                } if requested == physical_rows as u64
            ),
            "scanned refuses the twentieth record exactly: {scanned_error:?}"
        );
        let work_error =
            assert_count_limit(&bytes, &live, u64::MAX, expected_work - 1, "work one-under");
        assert!(
            matches!(work_error, SearchError::ResourceLimit { requested, .. } if requested <= expected_work),
            "total work refusal under the literal cap: {work_error:?}"
        );
        // The actual count ledger drop is witnessed: exactly one event, zero
        // after-values, and the incoming global reservation preserved.
        {
            let reader = support::open_reader(bytes.clone());
            let id = field_id(&reader);
            let mut budget = fresh_budget();
            budget.reserve_global_bytes(300).expect("retained global");
            let mut meter = bound_meter();
            let scope = perf07f_ledger_witness::Scope::arm();
            let count = count_single_term_bounded_with(
                &reader,
                id,
                "common",
                &live,
                &mut budget,
                &mut meter,
                &NeverCancel,
            )
            .expect("witnessed count");
            assert_eq!(count, 13);
            assert_eq!(
                perf07f_ledger_witness::events(),
                1,
                "exactly one count ledger drop"
            );
            let (before, after) = perf07f_ledger_witness::last().expect("receipt");
            assert_eq!(
                (after.segment_entries, after.segment_bytes),
                (0, 0),
                "count ledger released"
            );
            assert_eq!(after.global_bytes, 300, "incoming G preserved");
            assert_eq!(before.global_bytes, 300);
            drop(scope);
            assert_eq!(
                (
                    budget.segment_entries(),
                    budget.segment_bytes(),
                    budget.global_bytes()
                ),
                (0, 0, 300),
                "actual budget leaves only the incoming G"
            );
            budget.release_global_bytes(300).expect("release global");
        }

        // A failed count leaves no stranded segment reservation.
        let mut budget = fresh_budget();
        let mut meter = MixedWorkMeter::new(u64::MAX, u64::MAX, 19, &NeverCancel);
        let error = count_single_term_bounded_with(
            &reader,
            id,
            "common",
            &live,
            &mut budget,
            &mut meter,
            &NeverCancel,
        )
        .expect_err("scanned refusal");
        assert!(matches!(error, SearchError::ResourceLimit { .. }));
        // The same healthy owner still succeeds afterwards.
        let mut budget = fresh_budget();
        let mut meter = bound_meter();
        let recovered = count_single_term_bounded_with(
            &reader,
            id,
            "common",
            &live,
            &mut budget,
            &mut meter,
            &NeverCancel,
        )
        .expect("same-owner recovery");
        assert_eq!(recovered, 13);

        // Incoming global bytes are part of the count byte ceiling.
        let mut budget = fresh_budget();
        budget.reserve_global_bytes(300).expect("retained global");
        let mut meter = bound_meter();
        let count = count_single_term_bounded_with(
            &reader,
            id,
            "common",
            &live,
            &mut budget,
            &mut meter,
            &NeverCancel,
        )
        .expect("count with incoming global bytes");
        assert_eq!(count, 13);
        budget.release_global_bytes(300).expect("release global");
        // The strict arm of the same frozen body.
        strict_literal_boundaries();
        // §6.2.1/§6.2.2 literal rows and the fork invariants.
        small_count_table();
        dense_variable_frequency_rows();
        budget_fork_invariants();
    }

    /// One actual private-ledger Drop, captured before its observation scope ends.
    #[derive(Clone, Copy, Debug)]
    struct LedgerReceipt {
        events: u64,
        before: perf07f_ledger_witness::Snapshot,
        after: perf07f_ledger_witness::Snapshot,
    }

    fn ledger_receipt() -> LedgerReceipt {
        let (before, after) = perf07f_ledger_witness::last().expect("actual ledger Drop receipt");
        LedgerReceipt {
            events: perf07f_ledger_witness::events(),
            before,
            after,
        }
    }

    fn assert_ledger_receipt(
        receipt: LedgerReceipt,
        entries: u64,
        bytes: u64,
        global: u64,
        label: &str,
    ) {
        use perf07f_ledger_witness::Snapshot;
        assert_eq!(receipt.events, 1, "{label}: exactly one actual Drop");
        assert_eq!(
            receipt.before,
            Snapshot {
                segment_entries: entries,
                segment_bytes: bytes,
                outstanding_entries: entries,
                outstanding_bytes: bytes,
                global_bytes: global,
            },
            "{label}: exact pre-Drop ownership"
        );
        assert_eq!(
            receipt.after,
            Snapshot {
                global_bytes: global,
                ..Snapshot::default()
            },
            "{label}: exact cleanup preserves incoming G"
        );
    }

    /// One private strict-evaluator run over an owner with a warm proof.
    struct StrictRun {
        result: SearchResult<usize>,
        work: u64,
        scanned: u64,
        observations: perf07f_observation::Counts,
        /// Actual `(doc_id, freq)` inputs handed to the callback, in order.
        invoked: Vec<(u64, u64)>,
        /// Positional payload varints/bytes observed during the execution.
        position_activity: (u64, u64),
        /// Actual budget segment balances after the call.
        budget_balances: (u64, u64, u64),
        ledger: LedgerReceipt,
    }

    fn run_strict(
        bytes: Vec<u8>,
        live: Vec<bool>,
        limits: SearchLimits,
        global: Option<u64>,
    ) -> StrictRun {
        let reader = budgeted_owner(bytes);
        warm_strict_proof(&reader);
        run_strict_on(&reader, &live, limits, global)
    }

    /// Run the bounded evaluator on an already-open, already-warm owner with a
    /// fresh meter and budget, so a recovery attempt reuses the same owner.
    fn run_strict_on(
        reader: &SegmentReader,
        live: &[bool],
        limits: SearchLimits,
        global: Option<u64>,
    ) -> StrictRun {
        let pid = field_id(reader);
        let cursor = reader
            .prepared_doc_freq_for_streaming(pid, "common")
            .expect("certified streaming cursor after a warm proof");
        let view = LiveDocsView::from_test_flags(Rc::new(live.to_vec()));
        let live_summary = crate::search::score::prepare_live_summary(std::slice::from_ref(&view))
            .expect("live summary");
        let leaves = vec![CompiledLeaf::Term {
            field_id: pid,
            terms: vec!["common".to_owned()],
        }];
        let positive = BTreeSet::from([0usize]);
        let mut budget = CandidateBudget::new(&limits);
        if let Some(reserved) = global {
            budget
                .reserve_global_bytes(reserved)
                .expect("global reservation");
        }
        let mut meter = MixedWorkMeter::new(
            limits.max_total_work_units(),
            limits.max_typed_work_units(),
            limits.max_scanned_posting_occurrences(),
            &NeverCancel,
        );
        perf07f_observation::reset();
        crate::segment::postings::perf07b_observation::reset();
        let mut invoked: Vec<(u64, u64)> = Vec::new();
        let ledger_scope = perf07f_ledger_witness::Scope::arm();
        let outcome = visit_strict_term_bounded_with::<false, _>(
            &leaves,
            pid,
            "common",
            cursor,
            None,
            &positive,
            0,
            view.as_slice(),
            &live_summary,
            &mut budget,
            &mut meter,
            &NeverCancel,
            None,
            None,
            &mut |doc_id, freq, _budget| {
                invoked.push((doc_id, freq));
                Ok(())
            },
        );
        let work = meter.total_used();
        let scanned = meter.scanned_used();
        let counts = crate::segment::postings::perf07b_observation::counts();
        let result = outcome.map(|outcome| {
            assert!(
                outcome.pending_candidate_error.is_none(),
                "ordinary strict callback succeeds"
            );
            outcome.matched_count
        });
        let ledger = ledger_receipt();
        drop(ledger_scope);
        let budget_balances = (
            budget.segment_entries,
            budget.segment_bytes,
            budget.global_bytes,
        );
        if let Some(reserved) = global {
            budget
                .release_global_bytes(reserved)
                .expect("release incoming G after receipt");
        }
        assert_eq!(
            (
                budget.segment_entries,
                budget.segment_bytes,
                budget.global_bytes
            ),
            (0, 0, 0)
        );
        StrictRun {
            result,
            work,
            scanned,
            observations: perf07f_observation::snapshot(),
            invoked,
            position_activity: (counts.position_varints, counts.position_bytes),
            budget_balances,
            ledger,
        }
    }

    /// Build limits from explicit caps; `u64::MAX` selects that field's hard
    /// ceiling so a "generous" value still passes validation.
    fn limits_with(entries: u64, bytes: u64, scanned: u64, work: u64) -> SearchLimits {
        use crate::search::limits::{
            HARD_MAX_SCANNED_POSTING_OCCURRENCES, HARD_MAX_SEGMENT_CANDIDATE_ENTRIES,
            HARD_MAX_TOTAL_CANDIDATE_BYTES, HARD_MAX_TOTAL_WORK_UNITS,
        };
        let pick = |value: u64, ceiling: u64| if value == u64::MAX { ceiling } else { value };
        SearchLimits::default()
            .with_max_segment_candidate_entries(pick(entries, HARD_MAX_SEGMENT_CANDIDATE_ENTRIES))
            .expect("entries cap")
            .with_max_total_candidate_bytes(pick(bytes, HARD_MAX_TOTAL_CANDIDATE_BYTES))
            .expect("bytes cap")
            .with_max_scanned_posting_occurrences(pick(
                scanned,
                HARD_MAX_SCANNED_POSTING_OCCURRENCES,
            ))
            .expect("scanned cap")
            .with_max_total_work_units(pick(work, HARD_MAX_TOTAL_WORK_UNITS))
            .expect("work cap")
    }

    fn expect_limit_u64(result: SearchResult<u64>, limit: u64, requested: u64, label: &str) {
        match result {
            Err(SearchError::ResourceLimit {
                limit: actual_limit,
                requested: actual_requested,
            }) => {
                assert_eq!(
                    (actual_limit, actual_requested),
                    (limit, requested),
                    "{label}"
                );
            }
            other => panic!("{label}: expected ResourceLimit({limit},{requested}), got {other:?}"),
        }
    }

    fn expect_limit(result: SearchResult<usize>, limit: u64, requested: u64, label: &str) {
        match result {
            Err(SearchError::ResourceLimit {
                limit: actual_limit,
                requested: actual_requested,
            }) => {
                assert_eq!(
                    (actual_limit, actual_requested),
                    (limit, requested),
                    "{label}"
                );
            }
            other => panic!("{label}: expected ResourceLimit({limit},{requested}), got {other:?}"),
        }
    }

    /// The small strict fixture: P=20, every frequency one, M=N=13.
    fn small_strict_fixture() -> (Vec<u8>, Vec<bool>) {
        let bytes = support::segment_with_postings(
            support::STRICT_FAMILY,
            20,
            &support::unit_frequency_postings(support::STRICT_FAMILY, 20),
        );
        let live: Vec<bool> = (0..20u64).map(|id| id % 3 != 0).collect();
        assert_eq!(support::expected_matched(&live), 13);
        (bytes, live)
    }

    /// Literal reached-phase expectations, independent of the measured result.
    #[derive(Clone, Copy)]
    struct ExecutionPhase {
        physical: u64,
        calls: u64,
        scanned: u64,
        work: u64,
        eof: u64,
        entries: u64,
        bytes: u64,
    }

    fn phase(
        physical: u64,
        calls: u64,
        scanned: u64,
        work: u64,
        eof: u64,
        entries: u64,
        bytes: u64,
    ) -> ExecutionPhase {
        ExecutionPhase {
            physical,
            calls,
            scanned,
            work,
            eof,
            entries,
            bytes,
        }
    }

    fn assert_strict_phase(run: &StrictRun, expected: ExecutionPhase, global: u64, label: &str) {
        assert_eq!(
            (
                run.observations.physical_rows,
                run.observations.decoder_next_calls,
                run.scanned,
                run.work,
                run.observations.terminal_eofs
            ),
            (
                expected.physical,
                expected.calls,
                expected.scanned,
                expected.work,
                expected.eof
            ),
            "{label}: exact strict reached phase"
        );
        assert_eq!(
            run.observations.primary_barriers,
            u64::from(run.result.is_ok()),
            "{label}: barrier"
        );
        assert_eq!(
            (
                run.observations.completed_segments,
                run.observations.committed_matches
            ),
            (0, 0),
            "{label}: direct evaluator never fabricates collector completion"
        );
        assert_eq!(
            run.budget_balances,
            (0, 0, global),
            "{label}: actual outer budget"
        );
        assert_eq!(
            run.position_activity,
            (0, 0),
            "{label}: frozen certification skips positions"
        );
        assert_ledger_receipt(run.ledger, expected.entries, expected.bytes, global, label);
    }

    fn assert_strict_recovery(
        reader: &SegmentReader,
        live: &[bool],
        matched: usize,
        expected: ExecutionPhase,
        global: u64,
        label: &str,
    ) {
        let recovered = run_strict_on(
            reader,
            live,
            limits_with(u64::MAX, u64::MAX, u64::MAX, u64::MAX),
            Some(global),
        );
        assert_strict_phase(&recovered, expected, global, label);
        assert_eq!(
            recovered.result.expect("same-owner strict recovery"),
            matched,
            "{label}"
        );
    }

    fn assert_count_phase(run: &CountAttempt, expected: ExecutionPhase, global: u64, label: &str) {
        assert_eq!(
            (
                run.observations.physical_rows,
                run.observations.decoder_next_calls,
                run.scanned,
                run.work,
                run.observations.terminal_eofs
            ),
            (
                expected.physical,
                expected.calls,
                expected.scanned,
                expected.work,
                expected.eof
            ),
            "{label}: exact count reached phase"
        );
        assert_eq!(
            (
                run.observations.primary_barriers,
                run.observations.completed_segments,
                run.observations.committed_matches
            ),
            (0, 0, 0),
            "{label}: no strict/collector completion"
        );
        assert_eq!(run.balances, (0, 0, global), "{label}: actual budget");
        assert_ledger_receipt(run.ledger, expected.entries, expected.bytes, global, label);
    }

    fn assert_count_recovery(
        reader: &SegmentReader,
        live: &[bool],
        matched: u64,
        expected: ExecutionPhase,
        global: u64,
        label: &str,
    ) {
        let recovered = count_attempt_on(
            reader,
            live,
            limits_with(u64::MAX, u64::MAX, u64::MAX, u64::MAX),
            global,
        );
        assert_count_phase(&recovered, expected, global, label);
        assert_eq!(
            recovered.result.expect("same-owner count recovery"),
            matched,
            "{label}"
        );
    }

    /// X02 (strict arm): every small literal threshold retains one prepared owner.
    fn strict_literal_boundaries() {
        const G: u64 = u64::MAX;
        let (bytes, live) = small_strict_fixture();
        let owner = budgeted_owner(bytes);
        warm_strict_proof(&owner);
        let healthy = phase(20, 21, 20, 53, 1, 0, 0);
        assert_strict_recovery(&owner, &live, 13, healthy, 0, "healthy small strict");
        // Caps, exact error, and independently fixed pre-Drop state for each stage.
        for (label, limits, global, limit, requested, expected) in [
            (
                "leaf entries",
                limits_with(12, G, G, G),
                0,
                12,
                13,
                phase(20, 20, 20, 40, 0, 12, 192),
            ),
            (
                "matched entries",
                limits_with(25, G, G, G),
                0,
                25,
                26,
                phase(20, 21, 20, 53, 1, 13, 208),
            ),
            (
                "scored entries",
                limits_with(38, G, G, G),
                0,
                38,
                39,
                phase(20, 21, 20, 53, 1, 26, 832),
            ),
            (
                "leaf bytes",
                limits_with(G, 207, G, G),
                0,
                207,
                208,
                phase(20, 20, 20, 40, 0, 12, 192),
            ),
            (
                "matched bytes",
                limits_with(G, 831, G, G),
                0,
                831,
                832,
                phase(20, 21, 20, 53, 1, 13, 208),
            ),
            (
                "scored bytes",
                limits_with(G, 1663, G, G),
                0,
                1663,
                1664,
                phase(20, 21, 20, 53, 1, 26, 832),
            ),
            (
                "scanned occurrences",
                limits_with(G, G, 19, G),
                0,
                19,
                20,
                phase(20, 20, 19, 38, 0, 12, 192),
            ),
            (
                "total work",
                limits_with(G, G, G, 52),
                0,
                52,
                53,
                phase(20, 21, 20, 40, 1, 13, 208),
            ),
            (
                "entries13 passes leaf",
                limits_with(13, G, G, G),
                0,
                13,
                26,
                phase(20, 21, 20, 53, 1, 13, 208),
            ),
            (
                "entries26 passes matched",
                limits_with(26, G, G, G),
                0,
                26,
                39,
                phase(20, 21, 20, 53, 1, 26, 832),
            ),
            (
                "bytes208 passes leaf",
                limits_with(G, 208, G, G),
                0,
                208,
                832,
                phase(20, 21, 20, 53, 1, 13, 208),
            ),
            (
                "bytes832 passes matched",
                limits_with(G, 832, G, G),
                0,
                832,
                1664,
                phase(20, 21, 20, 53, 1, 26, 832),
            ),
            (
                "G300 leaf one-under",
                limits_with(G, 507, G, G),
                300,
                507,
                508,
                phase(20, 20, 20, 40, 0, 12, 192),
            ),
            (
                "G300 matched one-under",
                limits_with(G, 1131, G, G),
                300,
                1131,
                1132,
                phase(20, 21, 20, 53, 1, 13, 208),
            ),
            (
                "G300 scored one-under",
                limits_with(G, 1963, G, G),
                300,
                1963,
                1964,
                phase(20, 21, 20, 53, 1, 26, 832),
            ),
            (
                "G300 leaf exact",
                limits_with(G, 508, G, G),
                300,
                508,
                1132,
                phase(20, 21, 20, 53, 1, 13, 208),
            ),
            (
                "G300 matched exact",
                limits_with(G, 1132, G, G),
                300,
                1132,
                1964,
                phase(20, 21, 20, 53, 1, 26, 832),
            ),
        ] {
            let run = run_strict_on(&owner, &live, limits, Some(global));
            assert_strict_phase(&run, expected, global, label);
            expect_limit(run.result, limit, requested, label);
            assert_strict_recovery(&owner, &live, 13, healthy, global, label);
        }
        for (label, limits, global) in [
            ("entries39 exact", limits_with(39, G, G, G), 0),
            ("bytes1664 exact", limits_with(G, 1664, G, G), 0),
            ("scanned20 exact", limits_with(G, G, 20, G), 0),
            ("work53 exact", limits_with(G, G, G, 53), 0),
            ("G300 bytes1964 exact", limits_with(G, 1964, G, G), 300),
        ] {
            let run = run_strict_on(&owner, &live, limits, Some(global));
            assert_strict_phase(&run, healthy, global, label);
            assert_eq!(run.result.expect(label), 13);
        }

        // Independent N!=M: P20, M13, N30, literal work70.
        let dead = [0u64, 3, 6, 9, 12, 15, 18, 20, 21, 22];
        let live: Vec<bool> = (0..40u64).map(|id| !dead.contains(&id)).collect();
        let owner = budgeted_owner(support::segment_with_postings(
            support::STRICT_FAMILY,
            40,
            &support::unit_postings(&(0..20).collect::<Vec<u64>>()),
        ));
        warm_strict_proof(&owner);
        assert_strict_recovery(
            &owner,
            &live,
            13,
            phase(20, 21, 20, 70, 1, 0, 0),
            0,
            "N!=M strict",
        );

        // Preserve the separate tf1 paired-fault corpus's direct strict boundaries.
        let owner = budgeted_owner(support::segment_with_postings(
            support::STRICT_FAMILY,
            257,
            &support::unit_postings(&(0..257).collect::<Vec<u64>>()),
        ));
        warm_strict_proof(&owner);
        let live = support::live_all(257);
        let healthy = phase(257, 258, 257, 771, 1, 0, 0);
        assert_strict_recovery(&owner, &live, 257, healthy, 0, "dense tf1 healthy");
        for (label, limits, limit, requested, expected) in [
            (
                "dense tf1 scanned",
                limits_with(G, G, 256, G),
                256,
                257,
                phase(257, 257, 256, 512, 0, 256, 4096),
            ),
            (
                "dense tf1 work",
                limits_with(G, G, G, 770),
                770,
                771,
                phase(257, 258, 257, 514, 1, 257, 4112),
            ),
            (
                "dense tf1 entries",
                limits_with(770, G, G, G),
                770,
                771,
                phase(257, 258, 257, 771, 1, 514, 16448),
            ),
            (
                "dense tf1 bytes",
                limits_with(G, 32895, G, G),
                32895,
                32896,
                phase(257, 258, 257, 771, 1, 514, 16448),
            ),
        ] {
            let run = run_strict_on(&owner, &live, limits, Some(0));
            assert_strict_phase(&run, expected, 0, label);
            expect_limit(run.result, limit, requested, label);
            assert_strict_recovery(&owner, &live, 257, healthy, 0, label);
        }
    }

    /// A bounded count attempt with its real work, scan and budget balances.
    struct CountAttempt {
        result: SearchResult<u64>,
        observations: perf07f_observation::Counts,
        work: u64,
        scanned: u64,
        balances: (u64, u64, u64),
        proof: crate::segment::postings::perf07b_observation::Counts,
        docs_reads: (u64, u64),
        ledger: LedgerReceipt,
    }

    fn count_attempt(bytes: Vec<u8>, live: &[bool], limits: SearchLimits) -> CountAttempt {
        let reader = budgeted_owner(bytes);
        count_attempt_on(&reader, live, limits, 0)
    }

    /// Count on an already-open owner with a fresh budget and meter.
    fn count_attempt_on(
        reader: &SegmentReader,
        live: &[bool],
        limits: SearchLimits,
        global: u64,
    ) -> CountAttempt {
        let id = field_id(reader);
        let mut budget = CandidateBudget::new(&limits);
        if global > 0 {
            budget
                .reserve_global_bytes(global)
                .expect("retained global");
        }
        let mut meter = MixedWorkMeter::new(
            limits.max_total_work_units(),
            limits.max_typed_work_units(),
            limits.max_scanned_posting_occurrences(),
            &NeverCancel,
        );
        perf07f_observation::reset();
        crate::segment::postings::perf07b_observation::reset();
        crate::segment::docs_postings::perf07e_observation::reset();
        let scope = perf07f_ledger_witness::Scope::arm();
        let result = count_single_term_bounded_with(
            reader,
            id,
            "common",
            live,
            &mut budget,
            &mut meter,
            &NeverCancel,
        );
        let ledger = ledger_receipt();
        drop(scope);
        let balances = (
            budget.segment_entries(),
            budget.segment_bytes(),
            budget.global_bytes(),
        );
        if global > 0 {
            budget
                .release_global_bytes(global)
                .expect("release incoming G after receipt");
        }
        assert_eq!(
            (
                budget.segment_entries(),
                budget.segment_bytes(),
                budget.global_bytes()
            ),
            (0, 0, 0)
        );
        CountAttempt {
            proof: crate::segment::postings::perf07b_observation::counts(),
            docs_reads: crate::segment::docs_postings::perf07e_observation::counts(),
            result,
            observations: perf07f_observation::snapshot(),
            work: meter.total_used(),
            scanned: meter.scanned_used(),
            balances,
            ledger,
        }
    }

    /// The fixed §4.2.1 valid-framing record and trailer defects.
    fn valid_framing_record_defects() {
        use crate::search::perf07f_support::{EposFraming, EposMutation, epos_container};

        let live = support::live_all(257);
        let generous = limits_with(u64::MAX, u64::MAX, u64::MAX, u64::MAX);

        // (mutation, next calls, rows, scanned, work, completed blocks, peak prefix)
        let rows = [
            (
                EposMutation::ZeroFrequencyAt(0),
                1u64,
                0u64,
                0u64,
                0u64,
                0usize,
                0u64,
            ),
            (
                EposMutation::ZeroFrequencyAt(127),
                128,
                127,
                127,
                254,
                0,
                127,
            ),
            (
                EposMutation::ZeroFrequencyAt(128),
                129,
                128,
                128,
                256,
                1,
                128,
            ),
            (
                EposMutation::ZeroFrequencyAt(256),
                257,
                256,
                256,
                512,
                2,
                128,
            ),
            (EposMutation::ZeroPositionLengthAt(0), 1, 0, 0, 0, 0, 0),
            (
                EposMutation::ZeroPositionLengthAt(127),
                128,
                127,
                127,
                254,
                0,
                127,
            ),
            (
                EposMutation::ZeroPositionLengthAt(128),
                129,
                128,
                128,
                256,
                1,
                128,
            ),
            (
                EposMutation::ZeroPositionLengthAt(256),
                257,
                256,
                256,
                512,
                2,
                128,
            ),
        ];
        for (mutation, calls, physical, scanned, work, blocks, peak) in rows {
            let payload = EposFraming::canonical().mutated(mutation);
            let owner = budgeted_owner(epos_container(payload));
            let context = format!("{mutation:?}");
            // One witnessed count ledger drop per failed traversal.
            let attempt = count_attempt_on(&owner, &live, generous, 0);
            assert_ledger_receipt(attempt.ledger, physical, physical * 16, 0, &context);
            let drop_events = attempt.ledger.events;
            let drop_after = attempt.ledger.after;
            assert_eq!(drop_events, 1, "{context}: one count ledger drop");
            assert_eq!(
                (
                    drop_after.segment_entries,
                    drop_after.segment_bytes,
                    drop_after.outstanding_entries,
                    drop_after.outstanding_bytes,
                    drop_after.global_bytes,
                ),
                (0, 0, 0, 0, 0),
                "{context}: the failed traversal released everything"
            );
            // `attempt.result` is consumed below, so keep the first error's exact
            // debug rendering for the repeat-traversal comparison.
            let first_error = match &attempt.result {
                Err(error) => format!("{error:?}"),
                Ok(_) => panic!("{context}: must be a typed error"),
            };
            let error = match &attempt.result {
                Err(error) => error,
                Ok(_) => panic!("{context}: must be a typed error"),
            };
            match mutation {
                EposMutation::ZeroFrequencyAt(row) => assert!(
                    matches!(
                        error,
                        SearchError::Segment(crate::segment::SegmentError::ZeroFrequency { doc_id })
                            if *doc_id == row as u64
                    ),
                    "{context}: exact ZeroFrequency: {error:?}"
                ),
                _ => assert!(
                    matches!(
                        &error,
                        SearchError::Segment(crate::segment::SegmentError::Corrupt {
                            context: "postings",
                            detail,
                        }) if detail == "zero position length"
                    ),
                    "{context}: exact zero position length: {error:?}"
                ),
            }
            assert_eq!(
                attempt.observations.decoder_next_calls, calls,
                "{context}: calls"
            );
            assert_eq!(
                attempt.observations.physical_rows, physical,
                "{context}: rows"
            );
            assert_eq!(attempt.scanned, scanned, "{context}: scanned");
            assert_eq!(attempt.work, work, "{context}: work");
            assert_eq!(
                attempt.observations.blocks.len(),
                blocks,
                "{context}: blocks"
            );
            assert_eq!(
                attempt.observations.max_live_prefix_rows, peak,
                "{context}: peak initialized live prefix"
            );
            assert_eq!(attempt.observations.terminal_eofs, 0, "{context}: no EOF");
            assert_eq!(
                attempt.balances,
                (0, 0, 0),
                "{context}: no stranded reservation"
            );
            assert_eq!(
                attempt.observations.primary_barriers + attempt.observations.committed_matches,
                0,
                "{context}: no primary completion"
            );
            // No proof may be published for corrupt bytes.
            assert_eq!(
                attempt.proof.fully_validated_finishes, 0,
                "{context}: no clean finish"
            );
            assert_eq!(
                attempt.proof.inserted_keys, 0,
                "{context}: no published proof"
            );
            let fid = field_id(&owner);
            assert!(
                owner
                    .prepared_doc_freq_for_streaming(fid, "common")
                    .is_none(),
                "{context}: the same owner's F probe declines"
            );
            // A second fresh cursor on the same corrupt owner repeats the same
            // first error, and its history can never publish a proof.
            {
                let mut cursor = owner
                    .postings(fid, "common")
                    .expect("open")
                    .expect("term")
                    .into_doc_freq();
                // A fresh cursor on the same owner replays the same rows and the
                // same terminal error.
                let mut seen = 0u64;
                let repeat = loop {
                    match cursor.next_with(&NeverCancel) {
                        Ok(Some(_)) => seen += 1,
                        Ok(None) => panic!("{context}: a corrupt extent must not reach EOF"),
                        Err(error) => break error,
                    }
                };
                assert_eq!(
                    seen, physical,
                    "{context}: the repeat decodes the same rows"
                );
                assert_eq!(
                    format!("{:?}", SearchError::from(repeat)),
                    first_error,
                    "{context}: the repeat traversal reports the same first error"
                );
            }
            assert!(
                owner
                    .prepared_doc_freq_for_streaming(fid, "common")
                    .is_none(),
                "{context}: no proof after the repeat"
            );
        }

        // The split terminal trailer: 257 successful rows, then the exact error.
        let payload = EposFraming::canonical().mutated(EposMutation::TrailingPositionByte);
        let owner = budgeted_owner(epos_container(payload));
        let attempt = count_attempt_on(&owner, &live, generous, 0);
        assert_ledger_receipt(attempt.ledger, 257, 4112, 0, "split terminal trailer");
        assert_eq!(attempt.proof.fully_validated_finishes, 0);
        assert_eq!(attempt.proof.inserted_keys, 0);
        let first_error = format!("{:?}", attempt.result.as_ref().expect_err("terminal error"));
        let error = attempt
            .result
            .expect_err("terminal trailer must be rejected");
        assert!(
            matches!(
                &error,
                SearchError::Segment(crate::segment::SegmentError::Corrupt {
                    context: "split postings",
                    detail,
                }) if detail == "position stream trailing bytes"
            ),
            "terminal trailer: {error:?}"
        );
        assert_eq!(attempt.observations.decoder_next_calls, 258);
        assert_eq!(attempt.observations.physical_rows, 257);
        assert_eq!(attempt.scanned, 257);
        assert_eq!(attempt.work, 514);
        assert_eq!(attempt.observations.blocks.len(), 2);
        assert_eq!(attempt.observations.max_live_prefix_rows, 128);
        assert_eq!(attempt.observations.terminal_eofs, 0);
        assert_eq!(attempt.balances, (0, 0, 0));
        let fid = field_id(&owner);
        assert!(
            owner
                .prepared_doc_freq_for_streaming(fid, "common")
                .is_none(),
            "terminal corruption leaves the same owner's probe cold"
        );
        let mut repeat = owner
            .postings(fid, "common")
            .expect("fresh open")
            .expect("same term")
            .into_doc_freq();
        for doc_id in 0..257 {
            let row = repeat
                .next_with(&NeverCancel)
                .expect("same clean prefix")
                .expect("row");
            assert_eq!((row.doc_id, row.freq), (doc_id, 1));
        }
        let repeat_error = SearchError::from(
            repeat
                .next_with(&NeverCancel)
                .expect_err("same terminal error"),
        );
        assert_eq!(
            format!("{repeat_error:?}"),
            first_error,
            "same-owner terminal error"
        );
        assert!(
            owner
                .prepared_doc_freq_for_streaming(fid, "common")
                .is_none()
        );
        let repeated_proof = crate::segment::postings::perf07b_observation::counts();
        assert_eq!(
            (
                repeated_proof.fully_validated_finishes,
                repeated_proof.inserted_keys
            ),
            (0, 0)
        );

        // A distinct healthy owner succeeds and really reaches EOF.
        let healthy = count_attempt(
            crate::search::perf07f_support::epos_canonical_container(),
            &live,
            generous,
        );
        assert_eq!(healthy.result.expect("healthy count"), 257);
        assert_eq!(healthy.work, 771);
        assert_eq!(healthy.observations.terminal_eofs, 1);
        assert_eq!(healthy.balances, (0, 0, 0));
    }

    /// §6.2.1: three count details, G0/G300, exact phases and same-owner retries.
    fn small_count_table() {
        const G: u64 = u64::MAX;
        let live: Vec<bool> = (0..20u64).map(|id| id % 3 != 0).collect();
        let healthy = phase(20, 21, 20, 53, 1, 0, 0);
        for family in [Family::EDocs, Family::EFreq, Family::EPos] {
            let owner = budgeted_owner(support::segment_with_postings(
                family,
                20,
                &support::unit_frequency_postings(family, 20),
            ));
            for global in [0u64, 300] {
                let label = format!("{} G={global}", family.label());
                for (limits, refusal, expected) in [
                    (
                        limits_with(12, G, G, G),
                        Some((12, 13)),
                        phase(20, 20, 20, 40, 0, 12, 192),
                    ),
                    (limits_with(13, G, G, G), None, healthy),
                    (
                        limits_with(G, global + 207, G, G),
                        Some((global + 207, global + 208)),
                        phase(20, 20, 20, 40, 0, 12, 192),
                    ),
                    (limits_with(G, global + 208, G, G), None, healthy),
                    (
                        limits_with(G, G, 19, G),
                        Some((19, 20)),
                        phase(20, 20, 19, 38, 0, 12, 192),
                    ),
                    (limits_with(G, G, 20, G), None, healthy),
                    (
                        limits_with(G, G, G, 52),
                        Some((52, 53)),
                        phase(20, 21, 20, 52, 1, 13, 208),
                    ),
                    (limits_with(G, G, G, 53), None, healthy),
                ] {
                    let run = count_attempt_on(&owner, &live, limits, global);
                    assert_count_phase(&run, expected, global, &label);
                    match refusal {
                        Some((limit, requested)) => {
                            expect_limit_u64(run.result, limit, requested, &label)
                        }
                        None => assert_eq!(run.result.expect("small count exact"), 13, "{label}"),
                    }
                    assert_count_recovery(&owner, &live, 13, healthy, global, &label);
                }
            }
        }
    }

    /// §6.2.2: all three count details and certified EPos strict, literal dense rows.
    fn dense_variable_frequency_rows() {
        const G: u64 = u64::MAX;
        let all_live = support::live_all(257);
        let masked = support::masked_live(257);
        for family in [Family::EDocs, Family::EFreq, Family::EPos] {
            // Retain this exact owner for every cap, both masks, and every retry.
            let owner = budgeted_owner(support::count_segment(family, 257));
            for (
                mask,
                live,
                matched,
                leaf_bytes,
                retained_before_last,
                bytes_before_last,
                fail_rows,
                freq_scanned_at_leaf,
                freq_work_at_leaf,
                docs_work_at_leaf,
                freq_work,
                docs_work,
                count_g300_bytes,
            ) in [
                (
                    "all-live", &all_live, 257, 4112, 256, 4096, 257, 513, 770, 514, 1027, 771,
                    4412,
                ),
                (
                    "masked", &masked, 253, 4048, 252, 4032, 255, 510, 765, 510, 1023, 767, 4348,
                ),
            ] {
                let label = format!("{} {mask}", family.label());
                let docs = family == Family::EDocs;
                let (
                    scanned,
                    work,
                    scan_cap,
                    scan_limit_requested,
                    scan_prior_work,
                    scan_prior,
                    leaf_scan,
                    leaf_work,
                ) = if docs {
                    (
                        257,
                        docs_work,
                        256,
                        257,
                        512,
                        256,
                        fail_rows,
                        docs_work_at_leaf,
                    )
                } else {
                    (
                        513,
                        freq_work,
                        512,
                        513,
                        767,
                        511,
                        freq_scanned_at_leaf,
                        freq_work_at_leaf,
                    )
                };
                let healthy = phase(257, 258, scanned, work, 1, 0, 0);
                assert_count_recovery(&owner, live, matched, healthy, 0, &label);
                let leaf_refusal = phase(
                    fail_rows,
                    fail_rows,
                    leaf_scan,
                    leaf_work,
                    0,
                    retained_before_last,
                    bytes_before_last,
                );
                // Entry one-under/exact and both actual byte ceilings with G0/G300.
                for (limits, global, refusal, expected) in [
                    (
                        limits_with(matched - 1, G, G, G),
                        0,
                        Some((matched - 1, matched)),
                        leaf_refusal,
                    ),
                    (limits_with(matched, G, G, G), 0, None, healthy),
                    (
                        limits_with(G, leaf_bytes - 1, G, G),
                        0,
                        Some((leaf_bytes - 1, leaf_bytes)),
                        leaf_refusal,
                    ),
                    (limits_with(G, leaf_bytes, G, G), 0, None, healthy),
                    (
                        limits_with(G, count_g300_bytes - 1, G, G),
                        300,
                        Some((count_g300_bytes - 1, count_g300_bytes)),
                        leaf_refusal,
                    ),
                    (limits_with(G, count_g300_bytes, G, G), 300, None, healthy),
                    (
                        limits_with(G, G, scan_cap, G),
                        0,
                        Some((scan_cap, scan_limit_requested)),
                        phase(
                            257,
                            257,
                            scan_prior,
                            scan_prior_work,
                            0,
                            if mask == "all-live" { 256 } else { 253 },
                            if mask == "all-live" { 4096 } else { 4048 },
                        ),
                    ),
                    (limits_with(G, G, scanned, G), 0, None, healthy),
                    (
                        limits_with(G, G, G, work - 1),
                        0,
                        Some((work - 1, work)),
                        phase(257, 258, scanned, work - 1, 1, matched, leaf_bytes),
                    ),
                    (limits_with(G, G, G, work), 0, None, healthy),
                ] {
                    let run = count_attempt_on(&owner, live, limits, global);
                    assert_count_phase(&run, expected, global, &label);
                    match refusal {
                        Some((limit, requested)) => {
                            expect_limit_u64(run.result, limit, requested, &label)
                        }
                        None => {
                            assert_eq!(run.result.expect("dense count exact"), matched, "{label}")
                        }
                    }
                    // A fresh budget on this identical reader follows every attempted boundary.
                    assert_count_recovery(&owner, live, matched, healthy, global, &label);
                }
            }
        }

        let owner = budgeted_owner(support::count_segment(Family::EPos, 257));
        warm_strict_proof(&owner);
        for (
            mask,
            live,
            matched,
            leaf_bytes,
            strict_entries,
            strict_bytes,
            strict_g300,
            before_scored_entries,
            before_scored_bytes,
            work,
            scan_entries,
            scan_bytes,
        ) in [
            (
                "all-live", &all_live, 257, 4112, 771, 32896, 33196, 514, 16448, 1027, 256, 4096,
            ),
            (
                "masked", &masked, 253, 4048, 759, 32384, 32684, 506, 16192, 1023, 253, 4048,
            ),
        ] {
            let healthy = phase(257, 258, 513, work, 1, 0, 0);
            let scored = phase(
                257,
                258,
                513,
                work,
                1,
                before_scored_entries,
                before_scored_bytes,
            );
            assert_strict_recovery(&owner, live, matched as usize, healthy, 0, mask);
            for (limits, global, refusal, expected) in [
                (
                    limits_with(strict_entries - 1, G, G, G),
                    0,
                    Some((strict_entries - 1, strict_entries)),
                    scored,
                ),
                (limits_with(strict_entries, G, G, G), 0, None, healthy),
                (
                    limits_with(G, strict_bytes - 1, G, G),
                    0,
                    Some((strict_bytes - 1, strict_bytes)),
                    scored,
                ),
                (limits_with(G, strict_bytes, G, G), 0, None, healthy),
                (
                    limits_with(G, strict_g300 - 1, G, G),
                    300,
                    Some((strict_g300 - 1, strict_g300)),
                    scored,
                ),
                (limits_with(G, strict_g300, G, G), 300, None, healthy),
                (
                    limits_with(G, G, 512, G),
                    0,
                    Some((512, 513)),
                    phase(257, 257, 511, 767, 0, scan_entries, scan_bytes),
                ),
                (limits_with(G, G, 513, G), 0, None, healthy),
                (
                    limits_with(G, G, G, work - 1),
                    0,
                    Some((work - 1, work)),
                    phase(257, 258, 513, 770, 1, matched, leaf_bytes),
                ),
                (limits_with(G, G, G, work), 0, None, healthy),
            ] {
                let run = run_strict_on(&owner, live, limits, Some(global));
                assert_strict_phase(&run, expected, global, mask);
                match refusal {
                    Some((limit, requested)) => expect_limit(run.result, limit, requested, mask),
                    None => assert_eq!(
                        run.result.expect("dense strict exact"),
                        matched as usize,
                        "{mask}"
                    ),
                }
                assert_strict_recovery(&owner, live, matched as usize, healthy, global, mask);
            }
        }

        // N!=M count and strict 70/69 use the same budgeted prepared owner.
        let dead = [0u64, 3, 6, 9, 12, 15, 18, 20, 21, 22];
        let live: Vec<bool> = (0..40u64).map(|id| !dead.contains(&id)).collect();
        let owner = budgeted_owner(support::segment_with_postings(
            support::STRICT_FAMILY,
            40,
            &support::unit_postings(&(0..20).collect::<Vec<u64>>()),
        ));
        warm_strict_proof(&owner);
        let healthy = phase(20, 21, 20, 70, 1, 0, 0);
        let exact = count_attempt_on(&owner, &live, limits_with(G, G, G, 70), 0);
        assert_count_phase(&exact, healthy, 0, "N!=M count work70");
        assert_eq!(exact.result.expect("N!=M count exact"), 13);
        let refused = count_attempt_on(&owner, &live, limits_with(G, G, G, 69), 0);
        assert_count_phase(
            &refused,
            phase(20, 21, 20, 69, 1, 13, 208),
            0,
            "N!=M count work69",
        );
        expect_limit_u64(refused.result, 69, 70, "N!=M count work69");
        assert_count_recovery(&owner, &live, 13, healthy, 0, "N!=M count recovery");
        let exact = run_strict_on(&owner, &live, limits_with(G, G, G, 70), Some(0));
        assert_strict_phase(&exact, healthy, 0, "N!=M strict work70");
        assert_eq!(exact.result.expect("N!=M strict exact"), 13);
        let refused = run_strict_on(&owner, &live, limits_with(G, G, G, 69), Some(0));
        assert_strict_phase(
            &refused,
            phase(20, 21, 20, 40, 1, 13, 208),
            0,
            "N!=M strict work69",
        );
        expect_limit(refused.result, 69, 70, "N!=M strict work69");
        assert_strict_recovery(&owner, &live, 13, healthy, 0, "N!=M strict recovery");
    }

    /// §6.2.2: the checked-overflow and fork contract on the private structs.
    fn budget_fork_invariants() {
        use crate::search::limits::SearchLimits as Limits;
        let limits = Limits::default();
        // A saturated copy forks and preserves every field.
        let mut saturated = CandidateBudget::new(&limits);
        saturated.max_segment_entries = u64::MAX;
        saturated.max_total_bytes = u64::MAX;
        saturated.global_bytes = u64::MAX;
        let fork = saturated
            .fork_for_bounded_segment_accounting()
            .expect("saturated fork");
        assert_eq!(
            (
                fork.max_segment_entries,
                fork.max_total_bytes,
                fork.global_bytes,
                fork.segment_entries,
                fork.segment_bytes
            ),
            (u64::MAX, u64::MAX, u64::MAX, 0, 0)
        );
        let mut accounting = fork;
        {
            let mut ledger = SegmentCandidateLedger::new(&mut accounting).expect("ledger");
            match ledger.reserve(1, 1) {
                Err(SearchError::ResourceLimit { limit, requested }) => assert_eq!(
                    (limit, requested),
                    (u64::MAX, u64::MAX),
                    "saturated reserve overflow"
                ),
                other => panic!("saturated reserve: got {other:?}"),
            }
            assert_eq!(
                (
                    ledger.budget.segment_entries,
                    ledger.budget.segment_bytes,
                    ledger.budget.global_bytes,
                    ledger.outstanding_entries,
                    ledger.outstanding_bytes
                ),
                (0, 0, u64::MAX, 0, 0),
                "checked overflow is atomic before Drop"
            );
        }
        assert_eq!(
            (
                accounting.segment_entries(),
                accounting.segment_bytes(),
                accounting.global_bytes()
            ),
            (0, 0, u64::MAX),
            "the overflow leaves the copy unchanged"
        );
        // A valid copy preserves caps and G and starts clean.
        let mut valid = CandidateBudget::new(&limits_with(39, 1964, u64::MAX, u64::MAX));
        valid.reserve_global_bytes(300).expect("global");
        let fork = valid
            .fork_for_bounded_segment_accounting()
            .expect("valid fork");
        assert_eq!(
            (
                fork.max_segment_entries,
                fork.max_total_bytes,
                fork.global_bytes,
                fork.segment_entries,
                fork.segment_bytes
            ),
            (39, 1964, 300, 0, 0)
        );
        // Non-zero segment balances reject the fork by exact typed detail.
        for (entries, bytes) in [(1u64, 0u64), (0, 1)] {
            let mut dirty = CandidateBudget::new(&limits);
            dirty.segment_entries = entries;
            dirty.segment_bytes = bytes;
            match dirty.fork_for_bounded_segment_accounting() {
                Err(SearchError::CorruptIndex { detail }) => assert_eq!(
                    detail, "candidate ledger was not released before a new segment",
                    "dirty fork detail"
                ),
                Err(other) => panic!("dirty fork: unexpected error {other:?}"),
                Ok(_) => panic!("dirty fork must be rejected"),
            }
            assert_eq!(
                (dirty.segment_entries, dirty.segment_bytes),
                (entries, bytes)
            );
        }
    }

    /// §4.2.2 compact positional terminal controls.
    fn compact_terminal_controls() {
        use crate::search::perf07f_support::{
            compact_epos_payload, fixture_container, mutate_compact_trailing_positions,
        };

        for rows in [128usize, 1] {
            let live = support::live_all(rows);
            let payload = mutate_compact_trailing_positions(compact_epos_payload(rows));
            let bytes = fixture_container(Family::EPos, rows, rows as u64, &payload);
            let attempt = count_attempt(
                bytes,
                &live,
                limits_with(u64::MAX, u64::MAX, u64::MAX, u64::MAX),
            );
            let context = format!("compact positional P={rows}");
            let error = attempt.result.expect_err(&format!("{context}: must fail"));
            assert!(
                matches!(
                    &error,
                    SearchError::Segment(crate::segment::SegmentError::Corrupt {
                        context: "adaptive postings",
                        detail,
                    }) if detail == "position stream trailing bytes"
                ),
                "{context}: exact adaptive trailer error: {error:?}"
            );
            assert_eq!(
                attempt.observations.decoder_next_calls,
                rows as u64 + 1,
                "{context}"
            );
            assert_eq!(attempt.observations.physical_rows, rows as u64, "{context}");
            assert_eq!(attempt.scanned, rows as u64, "{context}: scanned");
            assert_eq!(attempt.work, rows as u64 * 2, "{context}: work");
            assert_eq!(attempt.observations.terminal_eofs, 0, "{context}");
            assert_eq!(attempt.balances, (0, 0, 0), "{context}: cleanup");
        }
    }

    /// §4.2.3 true Docs terminal trailer and the two cursor latch behaviors.
    fn docs_terminal_and_latch() {
        use crate::search::perf07f_support::{
            docs_payload, fixture_container, mutate_docs_latch, mutate_docs_terminal,
        };

        // Blocked Docs terminal trailer.
        let live = support::live_all(257);
        let bytes = fixture_container(
            Family::EDocs,
            257,
            257,
            &mutate_docs_terminal(docs_payload(257)),
        );
        let attempt = count_attempt(
            bytes,
            &live,
            limits_with(u64::MAX, u64::MAX, u64::MAX, u64::MAX),
        );
        let error = attempt.result.expect_err("Docs terminal trailer must fail");
        assert!(
            matches!(
                &error,
                SearchError::Segment(crate::segment::SegmentError::Corrupt {
                    context: "document-only postings",
                    detail,
                }) if detail == "doc stream trailing bytes"
            ),
            "Docs terminal trailer: {error:?}"
        );
        assert_eq!(attempt.observations.decoder_next_calls, 258);
        assert_eq!(attempt.observations.physical_rows, 257);
        assert_eq!(attempt.scanned, 257);
        assert_eq!(attempt.work, 514);
        assert_eq!(attempt.observations.terminal_eofs, 0);
        assert_eq!(attempt.balances, (0, 0, 0));
        assert_eq!(
            attempt.docs_reads,
            (257, 0),
            "Docs terminal reads no frequency"
        );
        assert_eq!(
            attempt.proof,
            crate::segment::postings::perf07b_observation::Counts::default(),
            "Docs terminal performs no B proof work"
        );
        assert_ledger_receipt(attempt.ledger, 257, 4112, 0, "Docs terminal trailer");

        // Docs facade latch: the second delta repeats id 1.
        let bytes = fixture_container(Family::EDocs, 3, 3, &mutate_docs_latch(docs_payload(3)));
        let reader = SegmentReader::open_with_test_access_budget(bytes, u64::MAX / 4)
            .expect("budgeted Docs owner");
        let fid = field_id(&reader);
        let mut cursor = reader
            .doc_ids(fid, "common")
            .expect("docs open")
            .expect("term present");
        assert_eq!(
            cursor
                .next_with(&NeverCancel)
                .expect("first")
                .map(|row| row.doc_id),
            Some(0)
        );
        assert_eq!(
            cursor
                .next_with(&NeverCancel)
                .expect("second")
                .map(|row| row.doc_id),
            Some(1)
        );
        match cursor.next_with(&NeverCancel) {
            Err(crate::segment::SegmentError::NonMonotoneDocId { previous, next }) => {
                assert_eq!((previous, next), (1, 1));
            }
            other => panic!("expected NonMonotoneDocId, got {other:?}"),
        }
        // The latch is sticky for non-cancelled calls.
        assert!(matches!(
            cursor.next_with(&NeverCancel),
            Err(crate::segment::SegmentError::Corrupt { context: "document-only postings", ref detail })
                if detail == "cursor previously failed"
        ));
        assert!(matches!(
            cursor.advance_with(0, &NeverCancel),
            Err(crate::segment::SegmentError::Corrupt { context: "document-only postings", ref detail })
                if detail == "cursor previously failed"
        ));
        // A pre-cancelled call still reports Cancelled before checking the latch.
        let flag = crate::analysis::CancellationFlag::new();
        flag.cancel();
        assert!(matches!(
            cursor.next_with(&flag),
            Err(crate::segment::SegmentError::Cancelled)
        ));
        assert!(matches!(
            cursor.next_with(&NeverCancel),
            Err(crate::segment::SegmentError::Corrupt { ref detail, .. })
                if detail == "cursor previously failed"
        ));

        // The older frequency cursor is not sticky: it surfaces a later error.
        let live40 = support::live_all(257);
        let bytes = fixture_container(
            Family::EPos,
            257,
            257,
            &crate::search::perf07f_support::EposFraming::canonical()
                .mutated(crate::search::perf07f_support::EposMutation::ZeroPositionLengthAt(0)),
        );
        let reader = SegmentReader::open_with_test_access_budget(bytes, u64::MAX / 4)
            .expect("budgeted frequency owner");
        let fid = field_id(&reader);
        let mut cursor = reader
            .postings(fid, "common")
            .expect("open")
            .expect("term")
            .into_doc_freq();
        assert!(matches!(
            cursor.next_with(&NeverCancel),
            Err(crate::segment::SegmentError::Corrupt { context: "postings", ref detail })
                if detail == "zero position length"
        ));
        assert!(matches!(
            cursor.next_with(&NeverCancel),
            Err(crate::segment::SegmentError::Corrupt { context: "split postings", ref detail })
                if detail == "block doc offset mismatch"
        ));
        let _ = live40;
        // No proof may be published after either history.
        assert!(
            reader
                .prepared_doc_freq_for_streaming(fid, "common")
                .is_none(),
            "an interrupted frequency cursor publishes no proof"
        );
    }

    /// §4.2.4 cancellation resume and the exact budget-before-next-decode rows.
    fn cancellation_resume_and_budget_order() {
        use crate::search::perf07f_support::{
            EposFraming, EposMutation, epos_canonical_container, epos_container, fixture_container,
        };

        // Positional resume: cancellation consumes nothing and the next call
        // returns doc128, then the interrupted history publishes no proof.
        let bytes = epos_canonical_container();
        let reader = SegmentReader::open_with_test_access_budget(bytes.clone(), u64::MAX / 4)
            .expect("budgeted owner");
        let fid = field_id(&reader);
        let mut cursor = reader
            .postings(fid, "common")
            .expect("open")
            .expect("term")
            .into_doc_freq();
        for expected in 0..128u64 {
            let row = cursor
                .next_with(&NeverCancel)
                .expect("row")
                .expect("present");
            assert_eq!((row.doc_id, row.freq), (expected, 1));
        }
        let flag = crate::analysis::CancellationFlag::new();
        flag.cancel();
        assert!(matches!(
            cursor.next_with(&flag),
            Err(crate::segment::SegmentError::Cancelled)
        ));
        let resumed = cursor
            .next_with(&NeverCancel)
            .expect("resume")
            .expect("present");
        assert_eq!((resumed.doc_id, resumed.freq), (128, 1));
        while cursor.next_with(&NeverCancel).expect("drain").is_some() {}
        assert!(
            reader
                .prepared_doc_freq_for_streaming(fid, "common")
                .is_none(),
            "an interrupted positional history publishes no proof"
        );
        // A fresh clean cursor publishes the proof.
        {
            let mut clean = reader
                .postings(fid, "common")
                .expect("open")
                .expect("term")
                .into_doc_freq();
            while clean.next_with(&NeverCancel).expect("clean").is_some() {}
        }
        assert!(
            reader
                .prepared_doc_freq_for_streaming(fid, "common")
                .is_some(),
            "a clean traversal publishes the proof"
        );

        // Docs resume: cancellation does not set the Docs failure latch.
        let docs = fixture_container(
            Family::EDocs,
            257,
            257,
            &crate::search::perf07f_support::docs_payload(257),
        );
        let reader = SegmentReader::open_with_test_access_budget(docs, u64::MAX / 4)
            .expect("budgeted Docs owner");
        let fid = field_id(&reader);
        let mut cursor = reader.doc_ids(fid, "common").expect("open").expect("term");
        for expected in 0..128u64 {
            let row = cursor
                .next_with(&NeverCancel)
                .expect("row")
                .expect("present");
            assert_eq!(row.doc_id, expected);
        }
        assert!(matches!(
            cursor.next_with(&flag),
            Err(crate::segment::SegmentError::Cancelled)
        ));
        let resumed = cursor
            .next_with(&NeverCancel)
            .expect("resume")
            .expect("present");
        assert_eq!(resumed.doc_id, 128);

        // Budget-before-next-decode: the second fault is at row128, so the four
        // earlier limits must fail before call129.
        let corrupt_owner = budgeted_owner(epos_container(
            EposFraming::canonical().mutated(EposMutation::ZeroPositionLengthAt(128)),
        ));
        let live = support::live_all(257);
        for (label, limits, limit, requested, scanned, work, entries_only) in [
            (
                "scanned cap127",
                limits_with(u64::MAX, u64::MAX, 127, u64::MAX),
                127u64,
                128u64,
                127u64,
                254u64,
                false,
            ),
            (
                "total work cap255",
                limits_with(u64::MAX, u64::MAX, u64::MAX, 255),
                255,
                256,
                127,
                254,
                false,
            ),
            (
                "segment entries cap127",
                limits_with(127, u64::MAX, u64::MAX, u64::MAX),
                127,
                128,
                128,
                256,
                true,
            ),
            (
                "leaf byte cap2047",
                limits_with(u64::MAX, 2047, u64::MAX, u64::MAX),
                2047,
                2048,
                128,
                256,
                true,
            ),
        ] {
            let attempt = count_attempt_on(&corrupt_owner, &live, limits, 0);
            match attempt.result {
                Err(SearchError::ResourceLimit {
                    limit: actual_limit,
                    requested: actual_requested,
                }) => assert_eq!(
                    (actual_limit, actual_requested),
                    (limit, requested),
                    "{label}"
                ),
                other => {
                    panic!("{label}: expected ResourceLimit({limit},{requested}), got {other:?}")
                }
            }
            assert_eq!(
                attempt.observations.decoder_next_calls, 128,
                "{label}: calls"
            );
            assert_eq!(attempt.observations.physical_rows, 128, "{label}: rows");
            assert_eq!(attempt.scanned, scanned, "{label}: scanned");
            assert_eq!(attempt.work, work, "{label}: work");
            assert_eq!(
                attempt.scanned,
                if entries_only { 128 } else { 127 },
                "{label}: charge stage"
            );
            assert_eq!(attempt.balances, (0, 0, 0), "{label}: cleanup");
            assert_ledger_receipt(attempt.ledger, 127, 2032, 0, label);
            assert_eq!(attempt.proof.fully_validated_finishes, 0, "{label}");
            let recovered = count_attempt_on(
                &corrupt_owner,
                &live,
                limits_with(u64::MAX, u64::MAX, u64::MAX, u64::MAX),
                0,
            );
            assert!(
                matches!(recovered.result,
                Err(SearchError::Segment(crate::segment::SegmentError::Corrupt {context: "postings", detail}))
                    if detail == "zero position length"),
                "{label}: generous same-owner traversal reaches row128"
            );
            assert_eq!(
                (
                    recovered.observations.decoder_next_calls,
                    recovered.observations.physical_rows,
                    recovered.work,
                    recovered.scanned
                ),
                (129, 128, 256, 128)
            );
            assert_ledger_receipt(recovered.ledger, 128, 2048, 0, label);
        }
        // Generous limits on the same corrupt owner really reach call129.
        let attempt = count_attempt_on(
            &corrupt_owner,
            &live,
            limits_with(u64::MAX, u64::MAX, u64::MAX, u64::MAX),
            0,
        );
        assert!(matches!(
            attempt.result,
            Err(SearchError::Segment(crate::segment::SegmentError::Corrupt { context, detail }))
                if context == "postings" && detail == "zero position length"
        ));
        assert_eq!(attempt.observations.decoder_next_calls, 129);
        assert_ledger_receipt(attempt.ledger, 128, 2048, 0, "generous same corrupt owner");
    }

    /// R02: real corruption and cancellation never produce a partial count.
    #[test]
    fn perf07f_r02_block_error_order_and_resume() {
        // A truncated positional payload must fail, never return a shorter count.
        for physical_rows in [128usize, 129, 257] {
            let family = Family::EPos;
            let reader = support::open_reader(support::count_segment(family, physical_rows));
            let id = field_id(&reader);
            let live = support::live_all(physical_rows);
            let mut budget = fresh_budget();
            let mut meter = bound_meter();
            let healthy = count_single_term_bounded_with(
                &reader,
                id,
                "common",
                &live,
                &mut budget,
                &mut meter,
                &NeverCancel,
            )
            .expect("healthy count");
            assert_eq!(healthy, physical_rows as u64);

            // Trailing garbage after a complete stream is rejected at terminal EOF.
            let bytes = support::count_segment(family, physical_rows);
            let corrupted = support::corrupt_tag_postings(&bytes, CorruptMode::TrailingByte);
            let reader = support::open_reader(corrupted);
            let id = field_id(&reader);
            let mut budget = fresh_budget();
            let mut meter = bound_meter();
            let error = count_single_term_bounded_with(
                &reader,
                id,
                "common",
                &live,
                &mut budget,
                &mut meter,
                &NeverCancel,
            )
            .expect_err("trailing byte rejected");
            assert!(
                matches!(error, SearchError::Segment(_)),
                "terminal trailing byte yields the canonical postings error: {error:?}"
            );

            // Truncation inside an early record is rejected before any count.
            let corrupted = support::corrupt_tag_postings(&bytes, CorruptMode::Truncate(3));
            let reader = support::open_reader(corrupted);
            let id = field_id(&reader);
            let mut budget = fresh_budget();
            let mut meter = bound_meter();
            assert!(
                count_single_term_bounded_with(
                    &reader,
                    id,
                    "common",
                    &live,
                    &mut budget,
                    &mut meter,
                    &NeverCancel,
                )
                .is_err(),
                "early truncation is a typed error"
            );

            // Cancellation before the first decoder call.
            let flag = CancellationFlag::new();
            flag.cancel();
            let mut budget = fresh_budget();
            let mut meter = MixedWorkMeter::new(u64::MAX, u64::MAX, u64::MAX, &flag);
            let error = count_single_term_bounded_with(
                &reader,
                id,
                "common",
                &live,
                &mut budget,
                &mut meter,
                &flag,
            )
            .expect_err("pre-cancel");
            assert!(matches!(error, SearchError::Cancelled), "{error:?}");
        }

        // The fixed valid-framing record and trailer defects.
        valid_framing_record_defects();
        // The compact positional terminal controls.
        compact_terminal_controls();
        // The true Docs terminal trailer and cursor latch behaviors.
        docs_terminal_and_latch();
        // Cancellation resume and the exact budget-before-next-decode rows.
        cancellation_resume_and_budget_order();
    }

    /// Cancellation-poll counting adapter used by the exhaustive sweep.
    struct CountingCancel {
        polls: std::cell::Cell<u64>,
        target: u64,
    }

    impl CountingCancel {
        fn new(target: u64) -> Self {
            Self {
                polls: std::cell::Cell::new(0),
                target,
            }
        }
        fn polls(&self) -> u64 {
            self.polls.get()
        }
    }

    impl Cancellation for CountingCancel {
        fn is_cancelled(&self) -> bool {
            let next = self.polls.get() + 1;
            self.polls.set(next);
            next == self.target
        }
    }

    /// X04 (count arm): exhaustive measured cancellation sweep with the same
    /// error and no stranded reservation.
    #[test]
    fn perf07f_x04_cancel_poll_and_unwind() {
        let cases: [(Family, usize, Vec<bool>); 3] = [
            (Family::EPos, 257, support::live_all(257)),
            (Family::EDocs, 257, support::live_all(257)),
            (
                Family::AdaptiveFreq,
                20,
                (0..20u64).map(|id| id % 3 != 0).collect(),
            ),
        ];
        for (family, physical_rows, live) in cases {
            let bytes = support::count_segment(family, physical_rows);
            let reader = support::open_reader(bytes);
            let id = field_id(&reader);

            let counter = CountingCancel::new(u64::MAX);
            let mut budget = fresh_budget();
            let mut meter = MixedWorkMeter::new(u64::MAX, u64::MAX, u64::MAX, &counter);
            let healthy = count_single_term_bounded_with(
                &reader,
                id,
                "common",
                &live,
                &mut budget,
                &mut meter,
                &counter,
            )
            .expect("healthy count");
            assert_eq!(
                healthy,
                support::expected_matched(&live),
                "{} healthy",
                family.label()
            );
            assert_eq!(
                (
                    budget.segment_entries(),
                    budget.segment_bytes(),
                    budget.global_bytes()
                ),
                (0, 0, 0)
            );
            let total_polls = counter.polls();
            assert!(
                total_polls > 0 && total_polls <= 4096,
                "{} bounded poll count {total_polls}",
                family.label()
            );

            for ordinal in 1..=total_polls {
                let counter = CountingCancel::new(ordinal);
                let mut budget = fresh_budget();
                let mut meter = MixedWorkMeter::new(u64::MAX, u64::MAX, u64::MAX, &counter);
                perf07f_observation::reset();
                let scope = perf07f_ledger_witness::Scope::arm();
                let error = count_single_term_bounded_with(
                    &reader,
                    id,
                    "common",
                    &live,
                    &mut budget,
                    &mut meter,
                    &counter,
                )
                .expect_err("cancel at ordinal");
                assert!(
                    matches!(error, SearchError::Cancelled),
                    "{} cancellation ordinal {ordinal}: {error:?}",
                    family.label()
                );
                assert_eq!(
                    counter.polls(),
                    ordinal,
                    "{} cancellation ordinal {ordinal} stops at that poll",
                    family.label()
                );
                assert_eq!(
                    (
                        budget.segment_entries(),
                        budget.segment_bytes(),
                        budget.global_bytes()
                    ),
                    (0, 0, 0),
                    "{} ordinal {ordinal}: actual failed count budget",
                    family.label()
                );
                let receipt = ledger_receipt();
                assert_eq!(receipt.events, 1, "one actual failed count ledger Drop");
                assert_eq!(
                    receipt.after,
                    perf07f_ledger_witness::Snapshot::default(),
                    "{} ordinal {ordinal}: actual private cleanup",
                    family.label()
                );
                assert_eq!(receipt.before.global_bytes, 0);
                let observed = perf07f_observation::snapshot();
                assert_eq!(
                    (observed.completed_segments, observed.committed_matches),
                    (0, 0),
                    "failed direct count publishes no completion"
                );
                drop(scope);
            }
            // Ordinal `total_polls + 1` and an unarmed run both succeed.
            let counter = CountingCancel::new(total_polls + 1);
            let mut budget = fresh_budget();
            let mut meter = MixedWorkMeter::new(u64::MAX, u64::MAX, u64::MAX, &counter);
            let count = count_single_term_bounded_with(
                &reader,
                id,
                "common",
                &live,
                &mut budget,
                &mut meter,
                &counter,
            )
            .expect("ordinal past the end");
            assert_eq!(count, support::expected_matched(&live));
            assert_eq!(
                (
                    budget.segment_entries(),
                    budget.segment_bytes(),
                    budget.global_bytes()
                ),
                (0, 0, 0)
            );
            let mut recovery_budget = fresh_budget();
            let mut recovery_meter = bound_meter();
            let recovered = count_single_term_bounded_with(
                &reader,
                id,
                "common",
                &live,
                &mut recovery_budget,
                &mut recovery_meter,
                &NeverCancel,
            )
            .expect("same-owner unarmed count recovery");
            assert_eq!(recovered, support::expected_matched(&live));
            assert_eq!(
                (
                    recovery_budget.segment_entries(),
                    recovery_budget.segment_bytes(),
                    recovery_budget.global_bytes()
                ),
                (0, 0, 0)
            );
        }

        // Callback error retention and a genuine callback unwind.
        strict_callback_error_and_unwind();

        // The Top-K arm: independently measured bounded vs forced-materialized
        // cancellation parity, including a full multi-block corpus and a single
        // partial-tail corpus.
        let topk = support::topk_cancel_parity();
        assert_eq!(
            topk.len(),
            3,
            "full-block, partial-tail and masked N != M cases"
        );
        for receipt in topk {
            assert_eq!(receipt.polls, receipt.swept);
            assert!(receipt.polls > 0 && receipt.polls <= 4096);
        }
        // The CountOnly arm for positional/frequency and true `Docs` details.
        let count = support::count_cancel_parity();
        assert_eq!(
            count.len(),
            9,
            "three details x full257/partial20/N!=M count cases"
        );
        for receipt in count {
            assert_eq!(receipt.polls, receipt.swept);
            assert!(receipt.polls > 0 && receipt.polls <= 4096);
        }
    }
}

/// PERF-07-G: conservative exact-count acceptance (C01/C02).
#[cfg(test)]
mod perf07g_tests {
    use super::*;
    use crate::analysis::NeverCancel;
    use crate::search::perf07f_support::Family;
    use crate::search::perf07g_support as sparse;
    use crate::segment::postings::perf07g_observation;

    /// Literal direct bounded-count work totals for the sparse corpus.
    const WORK_ALL_LIVE: u64 = 1541;
    const WORK_MASKED: u64 = 1534;
    /// Literal scanned frequencies (all 257 physical postings are scanned).
    const SCANNED: u64 = 513;
    /// Literal cumulative retained leaf entries and bytes.
    const PEAK_ALL_LIVE: u64 = 257;
    const PEAK_MASKED: u64 = 252;
    const PEAK_BYTES_ALL_LIVE: u64 = 4112;
    const PEAK_BYTES_MASKED: u64 = 4032;

    fn field_id(reader: &SegmentReader) -> u32 {
        reader.schema().field_id("tag").expect("tag field")
    }

    /// One directly measured bounded-count arm.
    struct CountArm {
        result: SearchResult<u64>,
        work: u64,
        scanned: u64,
        observations: perf07f_observation::Counts,
        seek: perf07g_observation::Counts,
        ledger: Option<(
            perf07f_ledger_witness::Snapshot,
            perf07f_ledger_witness::Snapshot,
        )>,
        ledger_events: u64,
        balances: (u64, u64, u64),
        positional: u64,
        decode: (u64, u64),
    }

    /// Run one arm with fresh budget, meter and observation state.
    fn run_arm(
        reader: &SegmentReader,
        live: &[bool],
        limits: SearchLimits,
        total_limit: u64,
        scanned_limit: u64,
    ) -> CountArm {
        let mut budget = CandidateBudget::new(&limits);
        let mut meter = MixedWorkMeter::new(total_limit, u64::MAX, scanned_limit, &NeverCancel);
        perf07f_observation::reset();
        let _seek_scope = perf07g_observation::Scope::arm();
        crate::segment::postings::perf07b_observation::reset();
        crate::segment::postings::decode_observation::reset();
        let ledger_scope = perf07f_ledger_witness::Scope::arm();
        let result = count_single_term_bounded_with(
            reader,
            field_id(reader),
            "common",
            live,
            &mut budget,
            &mut meter,
            &NeverCancel,
        );
        let ledger = perf07f_ledger_witness::last();
        let ledger_events = perf07f_ledger_witness::events();
        drop(ledger_scope);
        CountArm {
            result,
            work: meter.total_used(),
            scanned: meter.scanned_used(),
            observations: perf07f_observation::snapshot(),
            seek: perf07g_observation::counts(),
            ledger,
            ledger_events,
            balances: (
                budget.segment_entries(),
                budget.segment_bytes(),
                budget.global_bytes(),
            ),
            positional: crate::segment::postings::perf07b_observation::counts().position_varints,
            decode: crate::segment::postings::decode_observation::counts(),
        }
    }

    /// A generous measurement limit set.
    fn generous() -> SearchLimits {
        SearchLimits::default()
    }

    /// The shared sparse positional owner, warmed once through a real proof.
    fn warm_owner() -> SegmentReader {
        let reader = SegmentReader::open_with_test_access_budget(
            sparse::sparse_corpus(Family::SplitPos),
            u64::MAX / 4,
        )
        .expect("sparse positional owner");
        let mut cursor = reader
            .postings(field_id(&reader), "common")
            .expect("postings open")
            .expect("term present")
            .into_doc_freq();
        while cursor.next().expect("warm traversal").is_some() {}
        drop(cursor);
        reader
    }

    /// Assert no occurrence materialization and no bounded candidate machinery.
    fn assert_count_omissions(arm: &CountArm, label: &str) {
        assert_eq!(arm.decode, (0, 0), "{label}: no occurrence materialization");
        assert_eq!(arm.positional, 0, "{label}: no positional payload reads");
        assert_eq!(
            arm.observations.materialized_leaf_entries, 0,
            "{label}: no materialized leaf"
        );
        assert_eq!(
            (
                arm.observations.topk_admissions,
                arm.observations.key_probe_attempts,
                arm.observations.postings_probe_attempts
            ),
            (0, 0, 0),
            "{label}: no Top-K or probe machinery"
        );
        assert_eq!(
            (arm.seek.seek_directory_probes, arm.seek.committed_jumps),
            (0, 0),
            "{label}: no PERF-07-G seek"
        );
        assert_eq!(
            (
                arm.observations.count_admissions,
                arm.observations.decoder_creations,
                arm.observations.terminal_eofs,
                arm.observations.physical_rows
            ),
            (1, 1, 1, 257),
            "{label}: the existing F bounded count route"
        );
    }

    /// Assert the complete released ledger and budget balances of a passing arm.
    fn assert_released(arm: &CountArm, label: &str) {
        assert_eq!(arm.ledger_events, 1, "{label}: exactly one ledger Drop");
        let (before, after) = arm.ledger.expect("ledger Drop receipt");
        assert_eq!(
            (
                before.segment_entries,
                before.segment_bytes,
                before.global_bytes
            ),
            (0, 0, 0),
            "{label}: explicit release before Drop"
        );
        assert_eq!(
            (
                after.segment_entries,
                after.segment_bytes,
                after.global_bytes
            ),
            (0, 0, 0),
            "{label}: nothing retained after Drop"
        );
        assert_eq!(arm.balances, (0, 0, 0), "{label}: actual budget balance");
    }

    /// Assert one exact `ResourceLimit` refusal, its pending leaf charges and the
    /// actual RAII release on unwind of the error.
    fn assert_refusal_at(
        arm: &CountArm,
        limit: u64,
        requested: u64,
        rows: u64,
        pending: (u64, u64),
        label: &str,
    ) {
        match &arm.result {
            Err(SearchError::ResourceLimit {
                limit: actual_limit,
                requested: actual_requested,
            }) => assert_eq!(
                (*actual_limit, *actual_requested),
                (limit, requested),
                "{label}: exact refusal values"
            ),
            other => {
                panic!("{label}: expected ResourceLimit {{{limit}, {requested}}}, got {other:?}")
            }
        }
        assert_eq!(
            arm.observations.materialized_leaf_entries, 0,
            "{label}: no partial materialization"
        );
        assert_eq!(
            arm.observations.physical_rows, rows,
            "{label}: the traversal reached this row"
        );
        assert_eq!(
            (arm.seek.seek_directory_probes, arm.seek.committed_jumps),
            (0, 0),
            "{label}: no PERF-07-G seek"
        );
        assert_eq!(arm.ledger_events, 1, "{label}: exactly one ledger Drop");
        let (before, after) = arm.ledger.expect("ledger Drop receipt");
        assert_eq!(
            (
                before.segment_entries,
                before.segment_bytes,
                before.outstanding_entries,
                before.outstanding_bytes,
                before.global_bytes
            ),
            (pending.0, pending.1, pending.0, pending.1, 0),
            "{label}: pending leaf charges at the failure"
        );
        assert_eq!(
            (
                after.segment_entries,
                after.segment_bytes,
                after.global_bytes
            ),
            (0, 0, 0),
            "{label}: exact RAII release"
        );
        assert_eq!(arm.balances, (0, 0, 0), "{label}: actual budget balance");
    }

    // C01 — conservative visible counts and their actual work.
    #[test]
    fn perf07g_c01_conservative_visible_counts_and_work() {
        let reader = warm_owner();
        let all_live = sparse::live_all(sparse::SPARSE_N);
        let masked = sparse::sparse_masked_live();
        assert_eq!(all_live.len(), 771);
        assert_eq!(masked.iter().filter(|flag| **flag).count(), 764);
        assert_eq!(TERM_POSTING_BYTES, 16, "the fixed leaf charge");

        let all = run_arm(&reader, &all_live, generous(), u64::MAX, u64::MAX);
        assert_eq!(*all.result.as_ref().expect("all-live count"), 257);
        assert_eq!(all.scanned, SCANNED, "all-live: scanned frequencies");
        assert_eq!(all.work, WORK_ALL_LIVE, "all-live: exact total work");
        assert_eq!(
            all.observations.blocks,
            vec![(128, 128), (128, 128), (1, 1)],
            "all-live: physical blocks and live counts"
        );
        assert_eq!(
            all.observations.max_live_prefix_rows, 128,
            "all-live: the bounded per-block live prefix"
        );
        assert_count_omissions(&all, "all-live");
        assert_released(&all, "all-live");

        let masked_arm = run_arm(&reader, &masked, generous(), u64::MAX, u64::MAX);
        assert_eq!(*masked_arm.result.as_ref().expect("masked count"), 252);
        assert_eq!(
            masked_arm.scanned, SCANNED,
            "masked: every physical posting is still scanned"
        );
        assert_eq!(masked_arm.work, WORK_MASKED, "masked: exact total work");
        assert_eq!(
            masked_arm.observations.blocks,
            vec![(128, 126), (128, 126), (1, 0)],
            "masked: physical blocks and live counts"
        );
        assert_eq!(
            masked_arm.observations.max_live_prefix_rows, 126,
            "masked: the bounded per-block live prefix"
        );
        assert_count_omissions(&masked_arm, "masked");
        assert_released(&masked_arm, "masked");

        // The cumulative retained leaf peak is observable only while the ledger is
        // still outstanding: the arm that fails at the final live-examination
        // charge has already reserved every matched row. Asserting it here proves
        // the plan's literal peak (257/4112 and 252/4032) and the exact release.
        for (label, live, exact, entries, bytes) in [
            (
                "all-live peak",
                &all_live,
                WORK_ALL_LIVE,
                PEAK_ALL_LIVE,
                PEAK_BYTES_ALL_LIVE,
            ),
            (
                "masked peak",
                &masked,
                WORK_MASKED,
                PEAK_MASKED,
                PEAK_BYTES_MASKED,
            ),
        ] {
            let arm = run_arm(&reader, live, generous(), exact - 1, u64::MAX);
            assert_refusal_at(&arm, exact - 1, exact, 257, (entries, bytes), label);
        }

        eprintln!(
            "PERF07G C01 all_live=257 masked=252 work={WORK_ALL_LIVE}/{WORK_MASKED} \
             scanned={SCANNED} peak={PEAK_ALL_LIVE}/{PEAK_MASKED}"
        );
    }

    /// Recover immediately after a refusal on the same owner and live input.
    fn assert_same_owner_recovery(
        reader: &SegmentReader,
        live: &[bool],
        expected: u64,
        work: u64,
        prefix: u64,
        label: &str,
    ) {
        let arm = run_arm(reader, live, generous(), u64::MAX, u64::MAX);
        assert_eq!(
            *arm.result.as_ref().expect(label),
            expected,
            "{label}: recovery count"
        );
        assert_eq!(arm.work, work, "{label}: recovery work");
        assert_eq!(arm.scanned, SCANNED, "{label}: recovery scanned");
        assert_eq!(
            arm.observations.max_live_prefix_rows, prefix,
            "{label}: recovery live prefix"
        );
        let blocks = match expected {
            257 => vec![(128, 128), (128, 128), (1, 1)],
            252 => vec![(128, 126), (128, 126), (1, 0)],
            _ => panic!("{label}: unsupported literal recovery count {expected}"),
        };
        assert_eq!(
            arm.observations.blocks, blocks,
            "{label}: recovery physical blocks and live counts"
        );
        assert_count_omissions(&arm, label);
        assert_released(&arm, label);
    }

    // C02 — exact refusal values and same-owner recovery.
    #[test]
    fn perf07g_c02_count_limits_and_same_owner_recovery() {
        let reader = warm_owner();
        let all_live = sparse::live_all(sparse::SPARSE_N);
        let masked = sparse::sparse_masked_live();

        // Scanned occurrences: exact at 513; one under fails on the last physical
        // posting, even when that posting is masked.
        for (label, live, expected, work, prefix, pending) in [
            (
                "all-live scanned",
                &all_live,
                257u64,
                WORK_ALL_LIVE,
                128u64,
                (256u64, 4096u64),
            ),
            (
                "masked scanned",
                &masked,
                252u64,
                WORK_MASKED,
                126u64,
                (252, 4032),
            ),
        ] {
            let arm = run_arm(&reader, live, generous(), u64::MAX, SCANNED);
            assert_eq!(
                *arm.result.as_ref().expect(label),
                expected,
                "{label}: exact scanned limit"
            );
            assert_eq!(arm.scanned, SCANNED, "{label}: scanned work");
            assert_released(&arm, label);
            let under = run_arm(&reader, live, generous(), u64::MAX, SCANNED - 1);
            assert_refusal_at(&under, SCANNED - 1, SCANNED, 257, pending, label);
            assert_same_owner_recovery(&reader, live, expected, work, prefix, label);
        }

        // Total work: exact at 1541/1534; one under fails with the exact request
        // after every matched leaf reservation.
        for (label, live, exact, expected, prefix, pending) in [
            (
                "all-live work",
                &all_live,
                WORK_ALL_LIVE,
                257u64,
                128u64,
                (257u64, 4112u64),
            ),
            (
                "masked work",
                &masked,
                WORK_MASKED,
                252u64,
                126u64,
                (252, 4032),
            ),
        ] {
            let arm = run_arm(&reader, live, generous(), exact, u64::MAX);
            assert_eq!(
                *arm.result.as_ref().expect(label),
                expected,
                "{label}: exact work limit"
            );
            assert_eq!(arm.work, exact, "{label}: exact work total");
            assert_released(&arm, label);
            let under = run_arm(&reader, live, generous(), exact - 1, u64::MAX);
            assert_refusal_at(&under, exact - 1, exact, 257, pending, label);
            assert_same_owner_recovery(&reader, live, expected, exact, prefix, label);
        }

        // Candidate bytes: exact at 4112/4032; one under fails with the exact
        // request.
        // The masked byte ceiling fails on the 252nd live reservation, while the
        // all-live ceiling fails on the 257th posting: the row literal is the
        // actual row the traversal reached.
        for (label, live, exact, expected, work, prefix, pending, rows) in [
            (
                "all-live bytes",
                &all_live,
                4112u64,
                257u64,
                WORK_ALL_LIVE,
                128u64,
                (256u64, 4096u64),
                257u64,
            ),
            (
                "masked bytes",
                &masked,
                4032u64,
                252u64,
                WORK_MASKED,
                126u64,
                (251, 4016),
                255u64,
            ),
        ] {
            let limits = SearchLimits::default()
                .with_max_total_candidate_bytes(exact)
                .expect("candidate byte ceiling");
            let arm = run_arm(&reader, live, limits, u64::MAX, u64::MAX);
            assert_eq!(
                *arm.result.as_ref().expect(label),
                expected,
                "{label}: exact byte limit"
            );
            assert_released(&arm, label);
            let limits = SearchLimits::default()
                .with_max_total_candidate_bytes(exact - 1)
                .expect("candidate byte ceiling");
            let under = run_arm(&reader, live, limits, u64::MAX, u64::MAX);
            assert_refusal_at(&under, exact - 1, exact, rows, pending, label);
            assert_same_owner_recovery(&reader, live, expected, work, prefix, label);
        }

        eprintln!("PERF07G C02 arms=18 recovery=6");
    }
}

#[cfg(test)]
mod ordered_unit_prefix_tests {
    use std::collections::BTreeSet;
    use std::rc::Rc;

    use super::*;
    use crate::analysis::NeverCancel;
    use crate::search::perf07f_support as support;
    use crate::search::score::prepare_live_summary;

    fn warm_reader(postings: &[crate::segment::Posting]) -> SegmentReader {
        let bytes =
            support::segment_with_postings(support::STRICT_FAMILY, postings.len(), postings);
        let reader = SegmentReader::open_with_test_access_budget(bytes, u64::MAX / 4)
            .expect("open unit-prefix fixture");
        let field = reader.schema().field_id("tag").expect("tag field");
        let mut ordinary = reader
            .postings(field, "common")
            .unwrap()
            .unwrap()
            .into_doc_freq();
        while ordinary.next_with(&NeverCancel).unwrap().is_some() {}
        reader
    }

    #[derive(Debug, PartialEq)]
    struct Logical {
        count: Result<usize, String>,
        work: u64,
        scanned: u64,
        polls: u64,
    }

    struct Run {
        logical: Logical,
        invoked: Vec<u64>,
        skipped: u64,
        decoded: u64,
    }

    fn run(
        reader: &SegmentReader,
        live: &[bool],
        prefix: Option<usize>,
        cap: u64,
        cancel_at: u64,
    ) -> Run {
        run_with_limits(
            reader,
            live,
            prefix,
            cap,
            cancel_at,
            &SearchLimits::default(),
        )
    }

    fn run_with_limits(
        reader: &SegmentReader,
        live: &[bool],
        prefix: Option<usize>,
        cap: u64,
        cancel_at: u64,
        limits: &SearchLimits,
    ) -> Run {
        let field = reader.schema().field_id("tag").unwrap();
        let cursor = reader
            .prepared_doc_freq_for_streaming(field, "common")
            .unwrap();
        let view = LiveDocsView::from_test_flags(Rc::new(live.to_vec()));
        let summary = prepare_live_summary(std::slice::from_ref(&view)).unwrap();
        let cancel = support::CountingCancel::new(cancel_at);
        let mut meter = MixedWorkMeter::new(u64::MAX, u64::MAX, cap, &cancel);
        let mut budget = CandidateBudget::new(limits);
        let mut invoked = Vec::new();
        perf07f_observation::reset();
        let outcome = visit_strict_term_bounded_with::<false, _>(
            &[CompiledLeaf::Term {
                field_id: field,
                terms: vec!["common".to_owned()],
            }],
            field,
            "common",
            cursor,
            None,
            &BTreeSet::from([0]),
            0,
            view.as_slice(),
            &summary,
            &mut budget,
            &mut meter,
            &cancel,
            None,
            prefix,
            &mut |doc_id, _, _| {
                invoked.push(doc_id);
                Ok(())
            },
        );
        let mut skipped = 0;
        let count = outcome
            .map(|outcome| {
                assert!(outcome.pending_candidate_error.is_none());
                invoked.extend(outcome.tail.as_slice().iter().map(|p| p.doc_id));
                skipped = outcome.skipped_candidates;
                outcome.matched_count
            })
            .map_err(|error| format!("{error:?}"));
        assert_eq!(
            (
                budget.segment_entries(),
                budget.segment_bytes(),
                budget.global_bytes()
            ),
            (0, 0, 0)
        );
        Run {
            logical: Logical {
                count,
                work: meter.total_used(),
                scanned: meter.scanned_used(),
                polls: cancel.polls(),
            },
            invoked,
            skipped,
            decoded: perf07f_observation::snapshot().physical_rows,
        }
    }

    #[test]
    fn certified_unit_prefix_preserves_counts_cancellation_and_first_refusal() {
        const N: usize = 4097;
        let reader = warm_reader(&support::unit_frequency_postings(support::STRICT_FAMILY, N));
        let live = vec![true; N];
        let full = run(&reader, &live, None, u64::MAX, u64::MAX);
        assert_eq!(full.logical.count, Ok(N));
        assert_eq!(full.logical.work, 3 * N as u64);
        assert_eq!(full.logical.scanned, N as u64);
        assert_eq!(full.decoded, N as u64);
        for (prefix, physical) in [(11, 128), (128, 128), (129, 256)] {
            let cut = run(&reader, &live, Some(prefix), u64::MAX, u64::MAX);
            assert_eq!(full.logical, cut.logical);
            assert_eq!(cut.invoked, full.invoked[..prefix]);
            assert_eq!(cut.decoded, physical);
            assert_eq!(cut.skipped, (N - prefix) as u64);
        }
        for (cap, target) in [(1500, u64::MAX), (u64::MAX, 1500), (u64::MAX, 5000)] {
            let full = run(&reader, &live, None, cap, target);
            let cut = run(&reader, &live, Some(11), cap, target);
            assert!(full.logical.count.is_err());
            assert_eq!(cut.logical, full.logical);
        }
        // With all 1s the scanned and logical work counters are observable on
        // failure. Compare the exact first overflowing admission inside the
        // skipped suffix for both ledger dimensions.
        for (limits, expected_limit, expected_requested) in [
            (
                SearchLimits::default()
                    .with_max_segment_candidate_entries(1500)
                    .unwrap(),
                1500,
                1501,
            ),
            (
                SearchLimits::default()
                    .with_max_total_candidate_bytes(1500 * TERM_POSTING_BYTES)
                    .unwrap(),
                1500 * TERM_POSTING_BYTES,
                1501 * TERM_POSTING_BYTES,
            ),
        ] {
            let full = run_with_limits(&reader, &live, None, u64::MAX, u64::MAX, &limits);
            let cut = run_with_limits(&reader, &live, Some(11), u64::MAX, u64::MAX, &limits);
            let expected = SearchError::ResourceLimit {
                limit: expected_limit,
                requested: expected_requested,
            };
            assert_eq!(cut.logical.count, Err(format!("{expected:?}")));
            assert_eq!(cut.logical, full.logical);
        }
        let mut masked = live;
        masked[N - 2] = false;
        let full = run(&reader, &masked, None, u64::MAX, u64::MAX);
        let cut = run(&reader, &masked, Some(11), u64::MAX, u64::MAX);
        assert_eq!(cut.logical, full.logical);
        assert_eq!(cut.invoked, full.invoked);
        assert_eq!(cut.skipped, 0);
        assert_eq!(cut.decoded, N as u64);
    }

    #[test]
    fn certified_unit_prefix_requires_all_positive_frequencies_to_be_one() {
        const N: usize = 4096;
        let postings = support::fixture_postings(support::STRICT_FAMILY, N);
        let reader = warm_reader(&postings);
        let live = vec![true; N];
        let full = run(&reader, &live, None, u64::MAX, u64::MAX);
        let cut = run(&reader, &live, Some(11), u64::MAX, u64::MAX);
        assert_eq!(cut.logical, full.logical);
        assert_eq!(cut.invoked, full.invoked);
        assert_eq!(cut.skipped, 0);
        assert_eq!(cut.decoded, N as u64);
    }
}
