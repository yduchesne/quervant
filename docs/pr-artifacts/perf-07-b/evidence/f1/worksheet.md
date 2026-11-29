# PERF-07-B-F1 pre-implementation worksheet (§2.4)

1. **Why joining while holding the mutex deadlocks a blocked worker.** The
   injected control blocks the worker inside
   `PostingsValidationCache::hold_lock`, i.e. it waits for the same `Mutex` the
   parent closure holds in `state.postings_validation.hold_lock(|| …)`. A
   `handle.join()` inside that closure waits for the worker, which waits for the
   parent's guard: a two-party deadlock. The guard is only released when the
   closure returns, so the closure must return the `JoinHandle` and the retained
   `recv_timeout` result instead of joining inside it. F1-I1.
2. **Why the join precedes inspection of the retained receive error but follows
   unlock.** The worker must be allowed to observe the released mutex and
   terminate before we interpret its result; `recv_timeout` already produced the
   diagnostic we will report. Joining first guarantees the worker's side effects
   (and any panic payload) are complete and that no thread is left running when
   we unwind or panic with the case-specific message. F1-I1, §2.2 rows
   "R12 worker blocked…" and "R12 worker panic / channel disconnection".
3. **Where the completed callback counter increments.** In the shared
   `visit_strict_term_payload_with::<DEFERRED>` body in
   `crates/quervant-core/src/search/execute.rs`, at the point a candidate
   callback returns `Ok`, i.e. `physical::callbacks()` counts *successful
   completed* callbacks for both the deferred and eager normal routes. §6.1.
4. **Why healthy callbacks = 30 prevents a vacuous zero witness.** If the
   witness never incremented (wrong route, unused counter, early return), the
   healthy control would also report 0 and every "0 callbacks" error assertion
   would pass trivially. Requiring exactly 30 on the healthy first/repeat proves
   the same counter is live on the same fixture, so the 15 primary `0` values are
   meaningful. F1-I2.
5. **Why D0 (corrupt doc key) may publish despite query failure.** The key error
   occurs in projection after the postings traversal reached successful terminal
   EOF, so the completed immutable-byte fact is legitimately retained: the proof
   describes positional bytes, not query success or key validity. F1-I3, B §4.5.
6. **Why D0's forced repeat has a validated finish but no insertion.** The
   `ForceValidationGuard` makes that search use ordinary document/frequency
   detail, so it finishes with `fully_validated_finishes = 1`; publication then
   finds the identical key already resident, and duplicate publication inserts
   nothing and does not advance the FIFO, hence `I = 0, A = 0`. F1-I3, §6.3.
7. **Why the probe owner cannot prime the query.** The Full probe opens its own
   `SegmentReader::open(copied.rebuild(), …)` — an unmetered owner with no
   optional access account and no snapshot/`Arc<VerifiedSegmentState>` sharing —
   so its traversal creates no `PostingsValidationCache` binding and cannot
   publish into any query owner's cache. F1-I4, §6.4.
8. **Why repeated response equality alone cannot establish literal
   correctness.** Two equally wrong responses compare equal, so
   `repeated == first` only proves determinism. The literal singletons
   (`d00007`, complete `title`/`n`/`tag` projection, no cursor), the absent
   metadata and the explicit score bits are checked against input-derived
   oracles, which is what actually rejects a consistently wrong response. F1-I5,
   §7.
