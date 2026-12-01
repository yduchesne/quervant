# PERF-07-D-F1 correctness worksheet

Completed before test repair.

- S01: real dictionary df2→3 mutation, ordinary reader admission, one-byte dictionary change, exact helper `None`, postings-open exact error, valid df2 control. Rejects hidden fake summaries and arithmetic-only proofs.
- X01: real 63-byte grp/common payload, final doc7 frequency0, decoder-before-callback exact ZeroFrequency7, zero callbacks, work14, zero ledger, move counters. Rejects callback-first and skipped-validation paths.
- Q01: CountOnly moved out of the direction loop, yielding100 requests; literals, projections, scores, cursor tuples and repeats are checked. Rejects compute-then-strip and stale projection.
- Q02: M=0/1/3/4/5 plus real delete masks, ForceLegacy, B forced-validation and C forced-local controls. B1 refusal and the full 24-request schedule remain incomplete and are disclosed.
- Q03: literal page order plus exact sort tuples and cross-mode rejection; JSON/geo first-page oracles.
- Q04: nine aggregation requests with CountOnly zero-score activity and nine edge attempts.
- Q05: exact resource payloads and measured cancellation sweeps with P retained.
- Q06: F/P/F+D/P+D, malformed column, occurrence cap, absent query, real phrase positional work, 38 attempts.
- Q07: norm/legacy and injected-stat cases; the new real normless unrelated-corruption row and direct sibling submatrix remain incomplete and are disclosed.
- Q08: NoScores empty request fixed; edge totals, worker isolation and Legacy parent control checked.
- B01/B02: public f32 score bits, full projection, response formula, pinned pages and old-token/new-PIT rejection.
- I01/RF01: real filesystem/RustFS topology, held PIT, compaction, cold reopen, exact schedules and cursor/provider observations.

Escaping regressions explicitly rejected: compute-BM25-then-strip scores (Q01/Q04), correct keys with stale bodies (I01/RF01 fields), arbitrary public Legacy scores (B01 fixed f32 bits), skip validation after K winners (Q06 late corruption), physical df after deletes (Q02 mask), and stale-PIT replacement (B02 call11).
