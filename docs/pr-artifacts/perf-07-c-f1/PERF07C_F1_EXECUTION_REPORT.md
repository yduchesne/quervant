# PERF-07-C-F1 execution report

**Plan:** [PERF07C_F1_DETAILED_FIX_PLAN.md](PERF07C_F1_DETAILED_FIX_PLAN.md)  
**Branch / PR:** `dev/perf-07-c` / https://github.com/yduchesne/quervant/pull/137 (draft)  
**FIX_BASE:** `564c2d1d54d84bcf33638018f8eec5804f423967` (tree `cfbd5e07461eac1536c12062b748884eaee2253b`)  
**FIX_TESTED:** `ee88fcbb74b5e7d13ff1b3d65a2ed84294683f42` (tree `dfdd546dc878d98e1c268e650dae4357a55b029e`)  
**H_FIX:** the final docs/evidence-only commit on the branch.

## 1. Reconciliation and permitted delta

Fresh `main` is BASE_C `fdb04e4`; PR #137 head was FIX_BASE `564c2d1`; the ten
original C source/test blobs are unchanged through FIX_BASE. F1 changed only
five Rust paths, inside the eight allowed existing test bodies and two C-only
helpers, plus the two prescribed `LiveDocsCache` comment passages:

- `crates/quervant-core/src/index/snapshot.rs` (R03/R04/R05/Q04 bodies)
- `crates/quervant-core/src/segment/live_docs.rs` (R09 body + two comments)
- `crates/quervant-core/src/search/unified.rs` (Q01 body)
- `crates/quervant-core/tests/perf06_c2_physical.rs` (`i01_walk` + I01 body)
- `crates/quervant-core/tests/pr15g_b_rustfs.rs` (`perf07c_rf01_walk` + RF01 body)

No executable production change: the `live_docs.rs` production diff is exactly
the two comment passages. R08, R07, their helpers, the four B marked regions and
the R01 marked witness are byte-identical to FIX_BASE. Test inventories are
unchanged: **1268 library / 17 physical / 4 RustFS**, exactly 14 `perf07c_`
library names (1267 passed + 1 ignored).

## 2. Finding closure

| ID | Finding | F1 treatment | Status |
| --- | --- | --- | --- |
| F1 | RF01 never exercised a compacted remote segment | Real g2 local compaction → g3 (merged 2, one segment), absent-key tombstone (`perf07c-rf01-absent-publish`), ordinary remote commit → g4 (`!no_op`, 0 docs/segments), cold reopen g4 = one segment/3 docs; then phases 6–8 | **CLOSED** (RMOTE g4 verified) |
| F2 | Incomplete assertions | R03 before/after metadata; Q01 K/B/U-P-U-T/PIT; Q04 P4 hits/gen/view; bounded I01/RF01 walks with 12/4 cursor checks | **CLOSED** |
| F3 | Evidence linkage | Original `build2.json` recovered and archived with matching executable/argv; fresh source-linked R07 build/run; measured R04/R05/R09 records; original RED raw commit/patch/tree/witness archived | **CLOSED** |
| F4 | Coverage labels | Historical line values corrected to 94.01%/93.64% (branches unmeasured); final header-aware extraction recorded; roadmap/PR wording corrected | **CLOSED** |

## 3. R03, R04/R05/R09 and query oracles

- **R03:** each of the three rejected calls (foreign guard, wrong slot,
  out-of-range) captures `metadata_used()` immediately before the call and
  asserts it unchanged after, in both normal and Force-C-local regimes (six
  meaningful checks).
- **R04:** six diagnostic records (one setup + B0–B4) and per-owner release to
  zero; still 15 preparations, D81/I117/S0. Measured M/P/E and pressure values
  are in [evidence/measured-values.md](evidence/measured-values.md).
- **R05:** one encoded-reader admission record (`2073 / 4145 / 4146 / 2073`),
  separate from the effective-payload account.
- **R09:** two actual-capacity records (`topup` budget 16, `refuse` budget 15;
  actual capacity 16 in both), nine prescribed rows unchanged.
- **Q01:** 28 operations (22 searches + 3 selections + 3 aggregations). K
  retains and compares both warm and forced complete 40-key results; B has
  literal `s40` scores, projection, generation/view and route `(0,1)` on all
  three attempts with full-response repeat comparators; U/P/U-T assert exact
  route pairs on all nine attempts and use `c3_assert_full_response`; PIT checks
  literal old-first keys and full-response repeats.
- **Q04:** 14 attempts (12 typed errors, 2 pruned empty successes) with exact
  hits/generation/view/diagnostics/work.

## 4. Real boundary totals

| Test | Phases | Successful searches | Stale-cursor rejections | Total attempts | Per-hit checks | Provider pairs | Cursor checks |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| I01 (real FsDirectory) | 8 | 28 | 1 | 29 | 64 | n/a | 12 |
| RF01 (real pinned RustFS) | 8 | 20 | 1 | 21 | 24 | 3 | 4 |

RF01 lifecycle outcome: g2 writer reader has 2 segments/3 docs; `compact()`
executes (`no_op=false`, generation 3, documents 3, `segments_merged=2`) and the
writer reader has 1 segment/3 docs; the absent-key delete returns
`intent=Delete`, `revision=Some(1)`, not replayed; `commit()` publishes
`no_op=false`, generation 4, documents 0, `segments_added=0`, reader still 1
segment/3 docs. The fresh cold opener reads generation 4 with one segment and
three documents.

Measured provider pairs: `provider-old=1->1 provider-new=2->2
provider-compacted=1->1` (identities differ by generation/opener; only
within-pair equality is asserted).

## 5. Original evidence recovery

- **R08 controls:** the original `control-empty/build2.json` (SHA-256
  `3cc1cfd9…4b1ecc`) and `control-ready/build2.json` (`b2858a83…1df28a7`) were
  recovered. Each has exactly one `quervant_core` lib-test executable, a
  successful final `build-finished`, and an executable equal to argv[4] of the
  matching original run receipt. Both old control commits are present with
  parent `5cdba7c` (TESTED_C). R08 code/helpers are unchanged by F1, so the
  original negative results are reused with their actual source.
- **Isolated R07:** freshly built and run on FIX_TESTED; the runner receipt now
  contains the actual under-timeout argv; binary exit 0, one selected/one passed.
- **RED provenance:** `7f1da7a` exists; raw commit hash-object equals `7f1da7a`,
  tree `64e008e`, parent BASE_C; the full-index patch reconstructs tree
  `64e008e` in a task-owned index; changed files are only `snapshot.rs` and
  `reader.rs` (observations/bridge/R01). The marked R01 fragment is
  byte-identical across RED_C, TESTED_C, FIX_BASE and FIX_TESTED (SHA-256
  `ef50b593…67a896`, 735 bytes).

## 6. Coverage

Final header-aware extraction (both above the 85% line floor; branches
unmeasured):

| Regime | Regions | Functions | Lines |
| --- | ---: | ---: | ---: |
| default | 94.33% | 88.84% | **94.01%** |
| all features | 94.04% | 88.65% | **93.64%** |

Historical correction: the original 94.32%/88.84% figures were regions/functions;
historical line coverage was 94.01% default / 93.64% all features, and branch
coverage was never measured. See
[evidence/coverage-correction.md](evidence/coverage-correction.md).

## 7. Command results

All rows were executed on FIX_TESTED `ee88fcb` through the immutable-source recorder.

| Label | Exit | Actual result |
| --- | ---: | --- |
| `f1-inventory-lib` | 0 | 1268 names (14 perf07c_) |
| `f1-inventory-fs` | 0 | 17 names (1 perf07c_) |
| `f1-inventory-rf` | 0 | 4 names (1 perf07c_) |
| `f1-r03` | 0 | ok: 1 passed, 0 failed, 0 ignored |
| `f1-r04` | 0 | ok: 1 passed, 0 failed, 0 ignored |
| `f1-r05` | 0 | ok: 1 passed, 0 failed, 0 ignored |
| `f1-r09` | 0 | ok: 1 passed, 0 failed, 0 ignored |
| `f1-q01` | 0 | ok: 1 passed, 0 failed, 0 ignored |
| `f1-q04` | 0 | ok: 1 passed, 0 failed, 0 ignored |
| `f1-c-serial` | 0 | ok: 14 passed, 0 failed, 0 ignored |
| `f1-c-parallel` | 0 | ok: 14 passed, 0 failed, 0 ignored |
| `f1-b-regression` | 0 | ok: 20 passed, 0 failed, 0 ignored |
| `f1-physical` | 0 | ok: 17 passed, 0 failed, 0 ignored |
| `f1-r07-build` | 0 | build exit 0, one lib-test executable |
| `f1-r07-run` | 0 | one selected, one passed, exit 0 |
| `f1-rustfs-c` | 0 | ok: 4 passed, 0 failed, 0 ignored |
| `f1-rustfs-regression` | 0 | ok: 1 passed, 0 failed, 0 ignored |
| `f1-qa01` | 0 | exit 0 |
| `f1-qa02` | 0 | exit 0 |
| `f1-qa03` | 0 | exit 0 |
| `f1-qa04` | 0 | exit 0 |
| `f1-qa05` | 0 | exit 0 |
| `f1-qa06` | 0 | exit 0 |
| `f1-qa07` | 0 | ok: 0 passed, 0 failed, 0 ignored |
| `f1-qa08` | 0 | ok: 0 passed, 0 failed, 8 ignored |
| `f1-qa09` | 0 | ok: 0 passed, 0 failed, 0 ignored |
| `f1-qa10` | 0 | ok: 0 passed, 0 failed, 8 ignored |
| `f1-qa11` | 0 | ok: 0 passed, 0 failed, 0 ignored |
| `f1-qa12` | 0 | ok: 0 passed, 0 failed, 8 ignored |
| `f1-qa13` | 0 | exit 0 |
| `f1-qa14` | 0 | exit 0 |
| `f1-qa15` | 0 | exit 0 |
| `f1-qa16` | 0 | ok: 6 passed, 0 failed, 0 ignored |
| `f1-qa17` | 0 | exit 0 |
| `f1-coverage-summary` | 0 | header-aware extraction, both lines >=85 |

## 8. Delivery, CI and residual issues

The PR is updated in place as a draft; no merge or ready transition is
authorized. Hosted CI is observed after H_FIX; the terminal receipt records its
actual state. Standalone remote `compact()` followed by a mutation-free
`commit()` remains a deferred lifecycle issue; F1's tombstone-only publication
is the prescribed test topology, not a production fix. No performance/speedup
claim is made; PERF-07-I owns timing. Independent review is pending.
