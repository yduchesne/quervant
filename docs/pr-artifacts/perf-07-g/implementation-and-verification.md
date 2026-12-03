# PERF-07-G — implementation and verification record

Current status: **`PERF07_G_LOCAL_ACCEPTANCE_COMPLETE_PENDING_CI`** for the
reviewer-fix amendment. The reviewer-supplied corrections are verified on
`fc5a628bc6ef970e83ae319e634e26bf4a05e84b` (tree
`5769314ac33609132434b69d5df0c2d7ca2bdce1`); see the
[reviewer-fix verification report](review-fix-verification.md),
[command ledger](review-fix-commands.tsv), [decisions](review-fix-decisions.md) and
the [correction checklist](correction-checklist.tsv). Hosted CI is unobserved; no
merge and no timing claim.

The three permitted `#[cfg(test)]` test locations gained the amended assertions;
`segment/postings.rs`, `search/perf07g_support.rs` and the production prefixes of
`search/execute.rs` and `search/unified.rs` are byte-identical to
`fe08dd0548d2323670360aeb1f03802858a49a29`. The sole executable repair made under
this contract was the D05 rustfmt commit `fc5a628` (token stream identical after
whitespace removal). Sections 3–6 below describe the retained historical execution
at `a5a58de…`; they are historical evidence and do not verify the amended bodies.

Historical tested source: `a5a58deadc03b09e9965b6627bbcc389101b85cd`, tree
`287e5f20d99a75aaf1c732a93361cab7f0f1f64b`, against `BASE_G`
`3f0fa2d6d330e2091c64d7463a9fc2251281e8aa`.

Reviewed published head: `fe08dd0548d2323670360aeb1f03802858a49a29`.
Sections 3–6 describe retained historical executions, not current-fix acceptance.
The [reviewer correction record](reviewer-fixes.md) identifies missing assertions,
unsupported focused claims and explicit amendments to the preserved archive.

## 1. Production implementation

Only `crates/quervant-core/src/segment/postings.rs` contains production changes.

| Item | Location | Contract |
|---|---|---|
| `DocFreqPostingsReader::current: Option<DocFreqPosting>` | `DocFreqPostingsReader` | Lean current pair, independent of the full reader's positional `current`; initialized `None` at conversion |
| `PostingsReader::certified_prefix_skipped: bool` | `PostingsReader` | Monotonic; set only by a committed forward split jump; initialized `false` in all three constructors |
| `read_one_with` | `PostingsReader` | Unchanged entry, now delegating with `seek_target = None` |
| `read_one_with_seek_target` | `PostingsReader` | Captures `prior_clean`/`was_finished`, clears `validation_clean`, retains the target only for a clean `CertifiedDocFreq` read, then runs the shared body and keeps the existing restoration/publication logic |
| `read_one_body_with(..., seek_target)` | `PostingsReader` | Existing fault → poll → finished → terminal order preserved; the optional jump preparation/commit sits between the terminal check and `check_entries` |
| `seek_floor_block` | `PostingsReader` | Upper-bound binary search over the validated borrowed directory; keeps the probe candidate, never re-reads it |
| `prepare_split_jump` | `PostingsReader` | Copies both borrowed readers, checked offset conversion, checked forward delta, checked `bytes` advance; no live field modified on any failure |
| `commit_split_jump` | `PostingsReader` | Four non-failing assignments; no fallible operation or cancellation callback between them |
| `finish` split arm | `PostingsReader` | The single relaxed check: frequency-sum comparison skipped only when `certified && certified_prefix_skipped` |
| `read_lean`, `advance`, `advance_with` | `DocFreqPostingsReader` | One shared lean result/current path; cached-current shortcut; exactly one target offer per advance call |
| `perf07g_observation` | `postings.rs` (`cfg(test)`) | Thread-local counters at the six named production sites with a restoring RAII scope |

Explicit state contract (implemented and asserted in S02/S06):

| Event | `current` | Behaviour |
|---|---|---|
| Successful pair | `Some(pair)` | Existing decoder behaviour |
| Successful EOF | `None` | Existing EOF poll |
| Cancelled | last decoded pair | Cancellation precedes that read's planning |
| Other error | `None` | Existing typed error |
| Unwind | last decoded pair | Early clean-history guard stays disarmed |
| `target <= current` | unchanged | zero polls, probes, decoding |
| `advance` after EOF | `None` | one existing EOF poll |

## 2. Source-level audit

- No production counting, scoring, selection or query call site was changed; every
  `.advance(` call in the crate is inside a test.
- `PostingsReader::advance`/`advance_with` (full) and
  `DocIdPostingsReader::advance`/`advance_with` are byte-unchanged; the full and
  DocId siblings keep their own `current` behaviour (asserted in S03).
- No new persisted field, marker, feature, directory entry, format version, cache
  entry or retained metadata was added: the two new fields are `Copy` scalars.
- No assertion was weakened; the only production check that became conditional is
  the documented split terminal frequency sum, gated on a real committed jump.

## 3. Ten registered bodies — historical execution results

Every PASS in this section is a retained terminal result at historical `TESTED_G`.
Review identified incomplete required assertions in S04/S06, C02 and I01, plus a
Q01/I01 fixture-reason correction.
Passing a body did not establish that every plan row was present. Preterminal G
focused and diagnostic receipts were not retained; those historical claims are
**UNVERIFIED**, and terminal logs are not relabeled as focused readiness evidence.

| ID | Registered name | Result |
|---|---|---|
| S01 | `perf07g_s01_sparse_seek_results_and_decode_bounds` | PASS — `families=3 rows=48` |
| S02 | `perf07g_s02_current_conversion_and_terminal_state` | PASS — `conversions=4 sequences=1` |
| S03 | `perf07g_s03_family_geometry_and_sibling_fallbacks` | PASS — `rows=576` |
| S04 | `perf07g_s04_real_proof_histories_and_identity` | PASS — `histories=18` |
| S05 | `perf07g_s05_corrupt_prefix_tail_and_proof_refusal` | PASS — `faults=6 early=1 full=1 forced=1 control=1` |
| S06 | `perf07g_s06_cancellation_unwind_and_resume` | PASS — `arms=9 unwind=1` |
| C01 | `perf07g_c01_conservative_visible_counts_and_work` | PASS — `all_live=257 masked=252 work=1541/1534 scanned=513 peak=257/252` |
| C02 | `perf07g_c02_count_limits_and_same_owner_recovery` | PASS — `arms=14 recovery=2` |
| Q01 | `perf07g_q01_filtered_count_fallback` | PASS — `term=257,252 range=128,126 reference=equal` |
| I01 | `perf07g_i01_real_fs_seek_and_visibility_lifecycle` | PASS — full `PERF07G_I01_PASS …` marker |

### Historical coverage and review limits

- **S01** — the literal 16-row target table for SplitPos/AdaptivePos/EPos: exact
  pairs, decoded pairs, document-id reads, genuine frequency reads, zero positional
  reads, zero occurrence materialization, exact probe counts, committed jumps,
  skipped rows, cancellation polls and terminal finishes; each row is also compared
  with an independent `next_with` reference cursor that never calls `advance`. The
  literal split framing table is asserted from a real encoder first.
- **S02** — ordinary `next`, one real jump (127 skipped), cached-current shortcuts
  under a panic-on-poll cancellation object, a second jump (126 skipped), pre-EOF
  cached answer, successful EOF with observed sum 7 against header 513, a 2-versus-
  513 repeat with B's publication deltas zero, the four conversion rows and a
  fully sequential certified traversal that keeps the ordinary sum check.
- **S03** — eight legal families × nine lengths × cold/warm × four targets,
  independent literal expectations, the split/adaptive compact admission difference,
  warm `SplitPos` directory use without a later block, unbound raw split/adaptive
  sequential behaviour next to a warm owner, absent terms, the true-`Docs` capability
  rejection (including an absent term), full and `DocId` sibling preservation, and
  the `max_decoded_entries` 257/256 boundary.
- **S04** — empty cache, stopped traversal, terminal-poll cancellation, completed
  clean traversal, cold-converted cursor, no access budget, real proof-table budgets
  at `0`, `C−1` and `C` (with D09's exact-capacity branch handled), real
  allocate/finalize refusal faults, same-length/different-extent identity, a second
  owner with identical bytes, genuine 64-slot FIFO eviction before and after
  conversion, `Ready` contention during conversion with a 5 s timeout and the lock
  released before join, poison before conversion and a proof captured before poison.
  Several refusal histories only exercised `next()`; the contended cursor was not
  retained for a seek after lock release. Other missing exact history assertions
  are addressed by reviewer fixes R02–R04. The `histories=18` marker alone does
  not close those required schedules.
- **S05** — the six literal corruption mutations with their exact typed errors,
  each with ordinary warmup, a fresh `advance(u64::MAX)`, a warm independent owner
  that transfers nothing, and a valid-owner recovery; plus the early-target corrupt
  tail case, full and forced-ordinary frequency-mismatch retention, and a certified
  non-skipping control.
- **S06** — nine exact cancellation arms (including the 129/130 poll boundary), the
  forward-only retries, and one `FaultGuard::panic_before_read_body` unwind with
  unchanged current/stream position, disarmed history, sequential continuation and
  fresh-cursor jump recovery.
  Review found additional prescribed state/observation assertions missing; R04
  addresses them, with verification pending.
- **C01** — the unchanged `count_single_term_bounded_with` on the sparse positional
  owner for all-live and masked views with fresh budgets/meters, asserting every
  §7.3 literal (physical rows, one EOF, block geometry, live block counts, scanned
  frequencies, work totals, leaf peak, omissions and zero G seek).
- **C02** — the exact `ResourceLimit { limit, requested }` values for scanned work,
  total work and candidate bytes at the exact value and value − 1, the pending leaf
  charges and RAII release at failure, and two same-owner recovery runs with fresh
  generous limits at the ends of the two visibility groups. Historical C02 did not
  perform the required immediate recovery after each of the six failing arms;
  reviewer fix R01 implements those recoveries. Historical `arms=14 recovery=2`
  remains an accurate record of that earlier test, not acceptance of R01.
- **Q01** — real writer corpus on `MemoryDirectory`, seven real key deletions, both
  committed views obtained through `Index::open_with_limits`, standalone CountOnly
  (bounded F route) and term+range CountOnly (generic membership) with complete
  response equality against the scoped `ForceMaterializedGuard` reference, and the
  bounded route restored afterwards.
  Reviewer fix R05 gives this fixture the explicit `perf07g-q01` mutation reason
  instead of sharing I01's reason string; verification of the changed body is pending.
- **I01** — the real filesystem lifecycle described in the plan §9.2, including
  `prepared_effective_live_docs` exact membership, persisted-object byte equality
  read back from disk, G2 deletion-only commit, held-view replay equality and
  exact-root cleanup.
  Reviewer fix R05 asserts the complete warm-G1 seek pair `Some((769, 2))` and
  passes the explicit `perf07g-i01` mutation reason. The historical filesystem
  marker is retained unchanged; the changed body has not been executed here.

## 4. Historical terminal gate table

All gates below ran at historical `TESTED_G`, before reviewer fixes, from the clean
frozen worktree with the source-qualified
[receipt runner](run-local.sh) under
`PERF07G_EVIDENCE=<external>/terminal-002`. Every receipt records `expected_head`,
`head`, `tree`, `cwd`, clean status, before/after identities, argv, UTC times and
command/tee/source/metadata statuses.
No current-fix test, compilation, coverage or service PASS is claimed here.

| ID | Command | Result |
|---|---|---|
| G-LIST | `cargo +1.98.1 test -p quervant-core --all-features --lib perf07g_ -- --list` | PASS — exactly the ten named bodies |
| G-SERIAL | same filter, `--test-threads=1` | PASS — 10 passed, 0 failed |
| G-PARALLEL | same filter, `--test-threads=8` | PASS — 10 passed, 0 failed |
| REG-B | `perf07b_`, 8 threads | PASS — 20 passed, 0 failed |
| REG-F | `perf07f_`, 8 threads | PASS — 12 passed, 0 failed |
| REG-FS | `perf06_c2_physical perf07f_i01_real_fs_bounded_execution_lifecycle` | PASS — 1 passed; `PERF07F_I01_PASS successes=48 hit_checks=1260 token_checks=32 capability_errors=4 stale_errors=1` |
| QA01 | `cargo +1.98.1 fmt --all -- --check` | PASS |
| QA02 | `cargo +1.85.0 fmt --all -- --check` | PASS |
| QA03 | `cargo +1.98.1 clippy --workspace --all-targets -- -D warnings` | PASS |
| QA04 | `cargo +1.98.1 clippy --workspace --all-targets --all-features -- -D warnings` | PASS |
| QA05 | `cargo +1.85.0 clippy --workspace --all-targets -- -D warnings` | PASS |
| QA06 | `cargo +1.85.0 clippy --workspace --all-targets --all-features -- -D warnings` | PASS |
| QA07 | `cargo +1.98.1 test --workspace --all-targets` | PASS — 2883 passed, 0 failed (146 result lines) |
| QA08 | `cargo +1.98.1 test --workspace --all-targets --all-features` | PASS — 2928 passed, 0 failed |
| QA09 | `cargo +1.85.0 test --workspace --all-targets` | PASS — 2883 passed, 0 failed |
| QA10 | `cargo +1.85.0 test --workspace --all-targets --all-features` | PASS — 2928 passed, 0 failed |
| QA11 | `cargo +1.98.1 llvm-cov --workspace --all-targets --fail-under-lines 85` | PASS — Lines **94.62%**, Functions 89.27%, Regions 94.85%, 0 failures |
| QA12 | `cargo +1.98.1 llvm-cov --workspace --all-targets --all-features --fail-under-lines 85` | PASS — Lines **94.30%**, Functions 89.10%, Regions 94.60%, 0 failures |
| QA13 | `cargo +1.98.1 doc --workspace --no-deps` | PASS |
| QA14 | `cargo +1.98.1 doc --workspace --all-features --no-deps` | PASS |
| QA15 | `cargo +1.98.1 bench --workspace --no-run` | PASS — compilation only, no timing claim |
| QA17 | `env RUSTUP_TOOLCHAIN=1.98.1 bash benchmarks/scripts/test-scripts.sh` | PASS — 108 passed, 0 failed |
| DOC01 | `git diff --check "$BASE_G" "$TESTED_G"` | PASS — clean complete G delta |
| DISK | `df -P .` | Recorded — 42% used |

Retained focused baseline receipts (at `BASE_G`, existing F runner): B01
`perf07b_r06_conversion_and_proof_timing`, B02
`perf07b_r07_owner_extent_feature_and_limit_identity`, B03
`perf07f_x01_exact_count_all_details_and_masks` — one executed test each, all PASS.

The archive contains no other preterminal focused receipts. In particular, the
claimed incremental S02/S03/S06 failures and repairs and the claimed preterminal
G serial/parallel, B/F and filesystem passes have no retained raw receipts.
They remain **UNVERIFIED**; the terminal results above cannot establish when those
earlier checks ran or whether the historical readiness predicate was satisfied.

## 5. Applicability

| Topology | Disposition |
|---|---|
| New G unit/in-crate real-Fs bodies | Mandatory — historical executions retained; current-fix verification pending |
| Existing F real-Fs lifecycle | Historical execution retained; amendment applicability follows the verification handoff |
| Both toolchains, both feature regimes, coverage | Historical executions retained; current-fix verification pending |
| Additional local RustFS / ignored service campaign | NOT APPLICABLE — G changes no remote adapter, materialization, cache identity, persisted format, publication path or remote query integration |
| Standalone benchmark adapter builds / external probes | NOT APPLICABLE — no adapter or dependency change |
| Timing, profiling, cross-engine comparison | NOT APPLICABLE — PERF-07-I |
| Hosted CI / merge / release | Unobserved / not performed |

## 6. Failure handling

One mandatory gate failed during the first campaign: **DOC01** at
`290f007d818e…` returned exit 2 because `git diff --check` found seven whitespace
findings, all in the frozen plan copy `docs/pr-artifacts/perf-07-g/plan.md`
(trailing Markdown hard-break spaces and one extra blank line at EOF). Taxonomy:
documentation-artifact defect, deterministically reproduced, not a code or test
regression. The repair normalized trailing whitespace in that one file (content
verified identical modulo whitespace and the removed trailing blank lines), the
single G commit was rewritten, and the **complete** terminal campaign was rerun from
scratch as `terminal-002` with new labels. `terminal-001` is preserved in the
archive as a failed attempt and supports no acceptance claim.

That full rerun was unnecessary under §12.2/D21: the repair changed only plan-copy
whitespace. Documentation-only corrections require source-equivalence and
documentation/link/diff checks, not another unchanged code/coverage/service
campaign. The unnecessary historical rerun is preserved; it does not itself
invalidate the passing second campaign or justify another rerun now.

No gate failed, retried and passed on the accepted head, so no run-until-green
classification applies.

## 7. Historical source equivalence and missing final-check receipts

The historical artifact import through reviewed head
`fe08dd0548d2323670360aeb1f03802858a49a29` changed **only**
`docs/` paths (`docs/ARCHITECTURE.md`, `docs/PERF_OPTIMIZATION_ROADMAP.md`,
`docs/TESTING.md` status text and `docs/pr-artifacts/perf-07-g/**`). No `.rs`,
`Cargo.toml`, `Cargo.lock`, benchmark/script, CI workflow or fixture input changes,
so those code/test/coverage receipts remain attached to historical `TESTED_G` under
§12.2/D21. The plan and runner also lost executable bits without content changes.

The former statement that both final delta checks were recorded in the command
ledger was incorrect. Its 51 entries are three baseline gates and two 24-gate
campaigns. `terminal-002/DOC01` checks only `BASE_G..TESTED_G`; no retained receipt
establishes the two final post-import checks against the published evidence head.
Fresh final checks, source identity and receipts for the reviewer amendment remain
pending. The later test fixes are not documentation-only and are not covered by
historical source equivalence.

The historical archive, all raw members and the tool manifest remain byte-identical.
The external member manifest now uses exact tar-relative paths, and its checksum
is refreshed. Explicit corrections to the preserved `READY_G.md` coverage labels
and unsupported focused claims are recorded in [reviewer fixes](reviewer-fixes.md)
and the [evidence README](evidence/README.md); the raw record is not silently edited.

## 8. Historical adversarial self-review tracepoints

These are the original tracepoints, not an assertion that the reviewed gaps are
closed. Current R01–R07 implementation and pending verification are tracked in the
correction checklist.

| Counterexample | Prevention | Evidence |
|---|---|---|
| Target 383 skips past 385 | Literal floor search + the 129-row gap row | S01 rows 383/384; I01 gap seek |
| Geometry-valid wrong offset becomes authority | Complete B proof + K05 | S04, S05 K05 |
| Later cache publication upgrades a cold cursor | Frozen conversion | S04 history 5 |
| Cancellation commits a jump with no decoded current | Existing poll before preparation | S06 arm 1 |
| EOF falsely compares observed 2 to header 513 | Narrow actual-skip reuse | S02, S06 arm 5 |
| Blanket certified EOF waiver hides corruption | Flag false without commit; unchanged ordinary/compact checks | S02 sequential control, S05 K04, REG-B |
| Cache eviction causes a seek-time relookup/failure | Captured immutable fact | S04 histories 11–12 |
| Dead last block stops counting early | Masked block 1/0 + last-row refusal | C01, C02 |
| Dictionary 257 returned as masked 252 or filtered 126 | Unchanged membership execution | Q01, C01, I01 |
| New lean current changes old `DocId` behaviour | Separate current fields | S03 sibling rows |
| In-memory bytes mistaken for persisted immutability | Real disk reads | I01 steps 7 and 9 |
| Successful retry hides a failed gate | Unique receipts, preserved attempts | §6 above |
