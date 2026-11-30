# PERF-07-D-F1 execution report

- Fix base: `ce9221e8485c06f3c68b2ccbe66ef7f2878ced79`
- FIX_TESTED: `929e20d2b817d63cd1c61014546518c8ee6501e8` (tree `22abb68ff314a4bab8218909d58a47255df8ef65`)
- H_FIX: docs-only successor, recorded in the terminal receipt/PR body.
- PR: https://github.com/yduchesne/quervant/pull/138 (draft/open/unmerged).
- Terminal status: see `PERF07D_F1_TERMINAL_RECEIPT.md` in task evidence.

## Repairs completed
- S01 now mutates the real dictionary df2→3 in a checksummed container, proves ordinary reader admission, gets `Ok(None)` from the real cardinality helper, and gets the exact postings-open mismatch on a separate probe.
- X01 adds the real postings byte corruption at final doc7, proves ZeroFrequency7 before any callback, work14, zero ledgers and no posting move.
- Q01 now executes 100 requests (CountOnly outside the direction loop).
- Q02 adds real delete masks, ForceLegacy, B forced-validation and C forced-local controls plus a real B3 allocation-refusal pair.
- Q03 checks literal continuation sort tuples; Q04 checks CountOnly zero-score activity; Q06 adds cap/malformed/absent recoveries; Q08 fixes its empty NoScores mode.
- B01 checks exact public f32 score bits and full projected fields; B02 adds the old-token/new-PIT `CursorPitMismatch` call.
- I01 checks complete projected values and literal cursor tuples.
- The exact Appendix A selected-probe lock patch is applied and both stable/MSRV locked builds pass.

## Local gates on FIX_TESTED
- Inventories 1284/1326/18/5; 16 D bodies.
- D serial/parallel 16/16; B/C 20/20 and 14/14.
- Physical 18/18, I01 47/73/15/stale1.
- Real RustFS 5/5, RF01 39/27/5/stale1 with provider pairs 1→1,2→2,1→1; B1 regression 1/1.
- QA01–QA18 PASS, including QA18 and probe-msrv.
- Line coverage 94.11% default / 93.76% all features; branches unmeasured.

## Historical evidence
The original RED command receipt was recovered from task evidence. The original D artifact tree remains byte-identical. Corrections are in `evidence/historical-corrections.md`.

## Known incomplete F1 rows
The plan's full Q02 24-search B1 refusal pair, Q07 sibling/normless-triple rows, Q05 two-field fixture, and X01 exact generic cap/move-pointer proof were not completed. The executed tests pass and production code is unchanged from FIX_BASE. These gaps are disclosed in the correction register and measured values; they prevent a claim that every F1 subrow was executed.

## Hosted status
Pre-head original CI and new-head F1 CI are recorded in the terminal receipt. No performance claim; draft/unmerged; independent review pending.
