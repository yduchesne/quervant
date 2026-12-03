# PERF-07-G reviewer-fix local verification report

**Disposition: `PERF07_G_LOCAL_ACCEPTANCE_COMPLETE_PENDING_CI`.** Every prescribed
local gate for the reviewer fixes passes on the frozen candidate below. Hosted CI
is unobserved; nothing was merged, and no timing/performance claim is made.

## 1. Identities

| Name | Value |
|---|---|
| `BASE_G` | `3f0fa2d6d330e2091c64d7463a9fc2251281e8aa` |
| `HISTORICAL_TESTED_G` | `a5a58deadc03b09e9965b6627bbcc389101b85cd` (tree `287e5f20d99a75aaf1c732a93361cab7f0f1f64b`) |
| `REVIEWED_G` | `fe08dd0548d2323670360aeb1f03802858a49a29` |
| `FIX_SOURCE` | `3160f9954e7445d22336cf8cfc5cd43800ffc573` (tree `f6a153f6d52e1a2ccc3c3641356c3475f6d68fb8`); parent = `REVIEWED_G`; changes exactly the three permitted Rust test files |
| `START_G_FIX` | `eed37e22c1c1d8024da186d37921ac92d679718b` (tree `6a7afad056eaf5432abf73944a0ae5684a6dee8d`); `FIX_SOURCE → START_G_FIX` is documentation/evidence only |
| `CANDIDATE_G_FIX` = `TESTED_G_FIX` | `fc5a628bc6ef970e83ae319e634e26bf4a05e84b` (tree `5769314ac33609132434b69d5df0c2d7ca2bdce1`) |
| `FINAL_G_FIX` | the documentation/evidence commit that ships this report; mapped to `TESTED_G_FIX` by source equivalence (§7) |
| Remote branch | `dev/perf-07-g` fast-forwarded to the delivered head; confirmed with `git ls-remote` (not a CI query) |

Fresh `origin/main` at handoff was unchanged (`3f0fa2d…`); no rebase was performed.

## 2. Changed files and reasons

| File | Change | Decision |
|---|---|---|
| `crates/quervant-core/src/segment/postings/perf07g_tests.rs` | R02/R03/R04/R06 reviewer assertions + rustfmt layout | FIX_SOURCE; D05 |
| `crates/quervant-core/src/search/execute.rs` (appended `perf07g_tests` only) | R01 six immediate same-owner recoveries | FIX_SOURCE |
| `crates/quervant-core/src/search/unified.rs` (appended `perf07g_tests` only) | R05 distinct mutation reasons + full warm-G1 pair | FIX_SOURCE |
| Documentation/evidence under `docs/` | R07 corrections, this report, ledgers, archive | D14 |

**No** production source, fixture support, codec, cache, budget, manifest,
dependency, CI or benchmark change exists in the amendment.

Every narrow repair actually applied under this contract is recorded in
[review-fix-decisions.md](review-fix-decisions.md); the only executable repair was
the D05 rustfmt commit `fc5a628`, whose token stream is identical to the reviewed
source after whitespace removal.

## 3. Correction disposition

| ID | Implemented | Focused | Terminal evidence | Receipt |
|---|---|---|---|---|
| R01 | six immediate `assert_same_owner_recovery` calls (three sites × two masks) | PASS `arms=18 recovery=6` | whole-workspace QA07–QA10 | `focused-001/F-C02/`, `focused-001/F-G-SERIAL/` |
| R02 | `assert_unavailable_seek` at capacity 0/C−1, fault and conditional C sites | PASS (S04 `histories=18`) | QA07–QA10 | `focused-001/F-S04/` |
| R03 | one worker cursor across lock release, 385→769 | PASS | QA07–QA10 | `focused-001/F-S04/` |
| R04 | full pairs, healthy 769/770/767 baselines, exact cancellation polls | PASS `arms=9 unwind=1` | QA07–QA10 | `focused-001/F-S06/`, `focused-001/F-S04/` |
| R05 | `commit_g2(index, reason)`, full warm-G1 pair | PASS `term=257,252 range=128,126` | QA07–QA10 | `focused-001/F-Q01/`, `focused-001/F-I01/` |
| R06 | `SeekAdmission` grouping, no lint suppression | PASS `rows=576`; four lint configurations | QA03–QA06 | `focused-001/F-S03/`, `focused-001/F-LINT-*` |
| R07 | manifest prefix/counts, historical amendments, current status | verified independently (§6) | artifact checks | `historical-preservation-check.txt` |

Full per-row detail is in [correction-checklist.tsv](correction-checklist.tsv).

## 4. Focused verification (`focused-001`, all `command_exit=0` / `tee_exit=0` / `source_after_exit=0`)

| Gate | Result |
|---|---|
| F-LIST | exactly the ten registered `perf07g_` bodies, 0 benchmarks |
| F-S03 | 1 passed; `PERF07G S03 rows=576` |
| F-S04 | 1 passed; `PERF07G S04 histories=18` (amended Unavailable/contention/eviction histories execute) |
| F-S06 | 1 passed; `PERF07G S06 arms=9 unwind=1` |
| F-C02 | 1 passed; `PERF07G C02 arms=18 recovery=6` |
| F-Q01 | 1 passed; `PERF07G Q01 term=257,252 range=128,126 reference=equal` |
| F-I01 | 1 passed; `PERF07G_I01_PASS physical=771 g1_live=771 g2_live=764 term=257,252 range=128,126 held=257,128 seek_last_rows=1 seek_gap_rows=129 root_removed=true` |
| F-G-SERIAL / F-G-PARALLEL | 10 / 0 each |
| F-B | 20 / 0 |
| F-F | 12 / 0 |
| F-FS | 1 / 0; `PERF07F_I01_PASS successes=48 hit_checks=1260 token_checks=32 capability_errors=4 stale_errors=1` |
| F-LINT-98-D / -98-A / -85-D / -85-A | all exit 0; no new suppression |

## 5. Terminal QA (`terminal-001`, all five statuses 0 on every gate)

| Gate | Result |
|---|---|
| QA01 / QA02 | rustfmt 1.98.1 and 1.85.0 clean |
| QA03 / QA04 | Clippy 1.98.1 (default, all features) warnings denied |
| QA05 / QA06 | Clippy 1.85.0 (default, all features) warnings denied |
| QA07 | **2883 passed, 0 failed** (146 result lines) |
| QA08 | **2928 passed, 0 failed** (146 result lines) |
| QA09 | **2883 passed, 0 failed** |
| QA10 | **2928 passed, 0 failed** |
| QA11 | zero failures; Lines **94.62%** (103 128 lines, 5 544 missed), Functions 89.27%, Regions 94.86% |
| QA12 | zero failures; Lines **94.31%** (104 638 lines, 5 959 missed), Functions 89.10%, Regions 94.61% |
| QA13 / QA14 | doc and doc --all-features exit 0 |
| QA15 | `bench --workspace --no-run` exit 0 (compilation only) |
| QA17 | executed fresh on `TESTED_G_FIX`: `script tests: 108 passed, 0 failed`, `fixture cases passed: 5` |
| DOC-BASE / DOC-FIX | both `git diff --check` runs produced no output (clean full G delta and clean amendment) |
| DISK | 45% used (< 60%) |

Lines are transcribed from the Lines column, not Regions or Functions. Workspace
counts equal the historical figures (2883/2928/2883/2928), so no existing body was
added or removed by the amendment.

## 6. Real filesystem topology and artifacts

- **G I01** (in-crate lib test): real `Index` writer → `FsDirectory` root → close →
  reopen → guarded snapshot reader → real `prepared_effective_live_docs` → cold EOF
  certification → warm `(769,2)` seek with 2 probes/1 jump/256 skipped/1 pair → gap
  seek 129 rows → public counts 257/128 → on-disk object bytes and descriptor →
  deletion-only G2 → reopen → exact 764 live mask → physical seek to the physically
  dead 769 → public counts 252/126 → held-G1 response equality → held-reader
  continuation → exact root removal (`root_removed=true`).
- **F I01** (existing integration target) remains the semantic regression for the
  public query path: `48/1260/32/4/1`, cleanup asserted.
- **New archive** `evidence/review-fix-fc5a628bc6ef.tar.gz`:
  287 regular members (325 tar members incl. directories), 0 duplicates, no unsafe
  paths or links, single top-level `review-fix-evidence/`; SHA-256
  `8da4805eee752b200dea2fb0921898d7c3ddde87c9f4b6266e1ce7a3adc1c05b`.
  External member manifest `review-fix-fc5a628bc6ef-members.sha256` lists all 287
  exact tar-relative names (SHA-256
  `9aa73f4e303f9e08703403c1caee759594c11f25325ae3dc07c4076e5bbb0961`) and verifies
  from an independent fresh extraction root (`tar -C` directory == `sha256sum -c`
  working directory).
- **Historical preservation**: `terminal-a5a58de.tar.gz`
  `0144740…` and `tool-versions.txt` `7cc8800…` are unchanged; the corrected member
  manifest is `e5606c9c…`; all 413 historical regular members verify with the exact
  member set (independently re-checked, see
  `historical-preservation-check.txt`).

## 7. Historical limitations (unchanged, disclosed)

- No preterminal G focused/diagnostic receipts were retained for the historical
  campaign; the old `READY_G.md` focused claims remain **UNVERIFIED**.
- The historical command campaign's passing gates did not establish the later
  added assertions; the old C02 `recovery=2` and S04 gaps are superseded here.
- Historical Lines/Regions labels in `READY_G.md` lines 35–36 were mislabeled; the
  actual values are given in `evidence/README.md` and are not rewritten in the raw
  archive.
- No retained receipt establishes the historical post-import final diff checks;
  this amendment supplies fresh `DOC-BASE`/`DOC-FIX` receipts instead.

## 8. Final source equivalence

The commit that ships this report, the ledgers and the archive changes only
documentation/evidence paths. `git diff --name-status "$TESTED_G_FIX" HEAD` lists
`docs/` entries only, and the retained final receipts show
`git diff --check "$BASE_G" HEAD` and `git diff --check "$TESTED_G_FIX" HEAD` clean
and an empty `git status --porcelain=v1 --untracked-files=all`.

## 9. Unresolved issues

None. No mandatory row was skipped, no gate is failing, no waiver was taken. The
conditional exact-C refusal branch legitimately admitted the 64-slot table on this
host, so that branch is implemented but not executed; the generous-owner positive
path and the capacity/table-fault refusal paths all executed.

## 10. Adversarial self-review

| Plausible false positive | Discriminator used | Receipt |
|---|---|---|
| C02 recovers another fixture or only at the end | same `reader`/`live` immediately after each of six refusals | `focused-001/F-C02/` |
| Refused owner passes only old `next` behavior | measured `advance_with(769)` on a real `Unavailable` owner: 257 pairs/doc/freq/polls, zero probes/jumps | `focused-001/F-S04/` |
| `FIFO=None` mistaken for `Unavailable` | `PostingsValidationSnapshot::Unavailable` asserted before and after | `focused-001/F-S04/` |
| Metadata asserted zero while a cached owner still owns metadata | pre-fault `owner_charge` baseline; zero added table charge; final zero after drop | `focused-001/F-S04/` |
| Contention replaces the cursor or consumes the suffix | one worker cursor: 385 while locked (129 rows), 769 after the resume signal (128 rows) | `focused-001/F-S04/` |
| Retry mislabeled as healthy baseline | independent fresh 769/770/767 baselines before the refusal arms | `focused-001/F-S06/` |
| Correct ids hide wrong frequencies | full `(doc_id, freq)` pairs, including real-Fs `(769,2)` | `focused-001/F-S04/`, `F-I01` |
| Lint pass obtained by suppression | no `allow(clippy…)` in the amended file; four lint configurations | `focused-001/F-LINT-*` |
| Terminal logs claimed as earlier readiness | readiness written before the campaign, with focused receipt paths | `review-fix-evidence/READY_G_FIX.md` |
| Manifest works only from an undocumented cwd | exact tar-relative names, verified from a fresh extraction root | `review-fix-fc5a628bc6ef-members.sha256` |
| Old failures/metric errors disappear | historical archive untouched; amendments listed explicitly | `historical-preservation-check.txt` |
| Docs-only publication restarts code QA | source-equivalence and artifact/diff checks only | §8 |
