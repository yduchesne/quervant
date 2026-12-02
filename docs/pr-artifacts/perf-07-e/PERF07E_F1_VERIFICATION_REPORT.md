# PERF-07-E F1 — verification report

**Disposition:** `PERF07_E_F1_REVIEW_PASS_CI_PENDING`
**Date:** 2026-12-01, America/Los_Angeles
**Branch / PR:** `dev/perf-07-e` / unmerged [PR #140](https://github.com/yduchesne/quervant/pull/140)

The prescribed local qualification and independent source/evidence review passed.
This report includes the reporting-only corrections from §9; CI for the final
reporting delivery is tracked separately in the PR checks. The observed PR is
open, ready for review (`draft=false`) and unmerged; the draft state recorded
below belongs to the coding agent's preflight.

## 1. Identities

| Identity | Value |
| --- | --- |
| `BASE_E` / inspected `main` | `d9982633058e30f7a9e8be0a4432e6fb408f69cf` (tree `804de447759adac0350ac763564e8564104cbe96`) |
| `FIX_E_F1` (review corrections) | `ca04b2d5f5348f2ce99f66cefcecac04bae35d03` (tree `7251fed9f48ee8792318458adad335065bd3f877`) |
| `START_F1` | `ca04b2d5f5348f2ce99f66cefcecac04bae35d03` — the branch was pulled with `--ff-only` from `e19d53e` straight to `FIX_E_F1`; the working tree was clean before and after (D01) |
| `TESTED_F1` / tree | `ca04b2d5f5348f2ce99f66cefcecac04bae35d03` / `7251fed9f48ee8792318458adad335065bd3f877` |
| Original verification delivery | `e17941a0e323f2156e903fda9eef917919c17bbb` (tree `dfc0cc6fcf878de06e6b91c75019afeef1260fc5`); docs/evidence only, see §7 |
| Independently reviewed delivery | `408b551e514cd66c43f23cdef97568dd6f2e30a2` (tree `741bb03689fc12fb12cad5a95acc68cb516cb806`); adds the original delivery's CI result only |
| Final reporting correction | A descendant of `408b551e…`; record its resulting full head in the PR description instead of making a self-referential commit |
| Ancestor check | `git merge-base --is-ancestor ca04b2d5… HEAD` → true |
| PR state | open, **draft**, base `main`, head `dev/perf-07-e`, head `ca04b2d5…` at preflight |

Toolchain recorded: `cargo/rustc 1.98.1`, `cargo/rustc 1.85.0`, `cargo-llvm-cov 0.9.1`,
Python 3.12.3, Podman available. No lockfile, toolchain policy or dependency was changed.

**No source fix was required.** The focused audit, the 27-body execution, I01/I02 and the
RF01 construction session all passed on `FIX_E_F1` unchanged, so `TESTED_F1` is `FIX_E_F1`
itself and no dummy commit was created.

## 2. Review-closure rows (V01–V13)

| Row | Distinguishing assertion (source) | Focused receipt |
| --- | --- | --- |
| V01 declaration/demand | `search::perf07e_tests` Q01/Q02: 45-case operator × field × demand matrix with literal values/bits/None, absent/empty/zero-token/all-deleted subrows, exact `UnsupportedPostingsDetail{field,required,available}` | T01/T02 |
| V02 typed siblings | Q02 uses a real `Query::Range` inclusive child and one real grouped typed count (`group_by` over `k`, two groups, `GroupValue::Value(Keyword)`, `frequencies.is_none()`) — blue 2 / red 1 — not two per-value queries | T01/T02 |
| V03 validation before I/O | `index::perf07e_tests` Q03: cold-slot panic tripwire per row, exact earlier errors in both leaf orders, five Docs Legacy operators, d/f phrase × three demands, empty-index controls, Keyword blue/red/blue compile error, unchanged generation/view/verification/metadata/copy | T01/T02 |
| V04 accounting on every exit | `search::execute::perf07e_q04`: setup outside the meter; exact work 12/12/11/11, callbacks 6/6/5/5, candidate peaks 9/384, 3/48, 6/256, 2/32 pinned through typed one-under `requested` values; scanned 3 pass / 2 reject before callback; three corruption variants with zero callbacks; measured cancellation 0<P≤256 with immediate recovery | T01/T02 |
| V05 atomic mutation/replay | `search::perf07e_tests` Q05: `writer.state_snapshot()` equality across all three rejections, literal revisions `[2,2,1,2,1,1]`, lifecycle metadata (Some1/view0 → Some2/view1 → reopen Some2/view0, held Some1/view0), replay flags | T01/T02 |
| V06 batch ownership | `search::batch::perf07e_q06`: six ordered public/private slots with full payload/error oracles, `drop(response)` before `release_memory(expected)`, per-slot zero on failure, `1103+12F` / `137` / `3446+36F` | T01/T02 |
| V07 real cursor binding | Q07/Q08: saved token submitted to a separately reopened PIT → `CursorPitMismatch`; same-PIT recovery; full page/token binding, sort and score absence; legacy odd-negative `c/e/f` at exact `+0.0` bits; complete d/f phrase errors | T01/T02 |
| V08 actual scoring work | Q08: Legacy f/p record strict 1, deferred 1 and exactly 2 real `c3_score_observation::calls()`; NoScores f/p and Docs record the full zero-activity tuple, no deferred route and no final scores, plus fixed route/move observations | T01/T02 |
| V09 codec-owner/value invariants | W01/F08: independent Positions frequencies vs occurrence length; admitted baseline M preserved across unpublished/interrupted/refused attempts; exact E/B/occurrence observations; budget 0 after the last owner with shared state dropped before the surviving-reader traversal | T01/T02 |
| V10 compaction/cancellation/immutability | M01–M06: all d/f/p modes, true norms, literal frequencies/occurrences, complete responses; actual Directory rereads; M03 cancellation/retry/held PIT; M04 frozen bytes + all-object immutability + exact schema errors; M06 persisted references/descriptor/reopened metadata | T01/T02, T03, T04 |
| V11 flushed reconstruction | P01: stored case inspects the effective-live winner; indexed-only case flushes two versions, refuses n3 with `ExpectedRevision(2)` and whole-state equality, then commits revision 2 and reopens | T01/T02 |
| V12 real boundaries | `tests/common/perf07e.rs` V oracle, I01 (actual persisted manifests/segments, PIT replay incl. tokens, explicit root removal), I02 (2 normless + 1 normed g2 segments, literal title/body/n), RF01 (four workspaces, g2 opened only after publication) | T03, T04, T05 |
| V13 truthful status | This report, `acceptance-inventory.md`, `PERF07E_EXECUTION_REPORT.md`, roadmap and PR body: current source, focused and terminal receipts, independent review, and final-delivery CI are separate states; superseded handoff statuses are explicitly historical. Closed by §9/F1-R2. | §7/§9 |

Inventory check: `cargo +1.98.1 test -p quervant-core --lib perf07e_ -- --list` reports exactly
the 27 prescribed fully-qualified names (diffed against the Appendix A.3 list — identical), and
the three integration bodies exist at file scope with their exact prescribed names.

## 3. Focused receipts (pre-freeze)

| Gate | Exact command | Result | Archived receipt |
| --- | --- | --- | --- |
| FOCUSED_FMT_198 | `cargo +1.98.1 fmt --all -- --check` | PASS, Rust1.98.1 formatting | `FOCUSED_FMT_198.ZzWCM6.log` |
| FOCUSED_FMT_185 | `cargo +1.85.0 fmt --all -- --check` | PASS, Rust1.85.0 formatting | `FOCUSED_FMT_185.bJRuCl.log` |
| FOCUSED_LIB | `cargo +1.98.1 test -p quervant-core --lib perf07e_ -- --nocapture --test-threads=1` | 27 passed, zero failed/ignored | `FOCUSED_LIB.0Kk2rQ.log` |
| FOCUSED_I01 | `cargo +1.98.1 test -p quervant-core --test perf06_c2_physical perf07e_i01_real_fs_postings_detail_lifecycle -- --exact --nocapture --test-threads=1` | 1 passed; I01 30/26/3/12/1 | `FOCUSED_I01.SXvG1r.log` |
| FOCUSED_I02 | `cargo +1.98.1 test -p quervant-core --test pr07_compatibility perf07e_i02_legacy_mixed_default_capabilities_compact -- --exact --nocapture --test-threads=1` | 1 passed; I02 21/87/0 | `FOCUSED_I02.fxtJuq.log` |
| FOCUSED_RF01_COMPILE | `cargo +1.98.1 test -p quervant-core --all-features --test pr15g_b_rustfs perf07e_rf01_real_rustfs_postings_detail_lifecycle --no-run` | PASS, compilation only; real execution in §6 | `FOCUSED_RF01_COMPILE.ylqCvt.log` |

## 4. Terminal group on `TESTED_F1`

| Gate | Exact command | Result | Archived receipt |
| --- | --- | --- | --- |
| T01 | `cargo +1.98.1 test -p quervant-core --lib perf07e_ -- --nocapture --test-threads=1` | PASS — 27 passed, 0 failed, 0 ignored | `T01.IUxQGo.log` |
| T02 | `cargo +1.98.1 test -p quervant-core --lib perf07e_ -- --nocapture --test-threads=8` | PASS — 27 passed, 0 failed, 0 ignored; eight threads | `T02.KSKLHP.log` |
| T03 | `cargo +1.98.1 test -p quervant-core --test perf06_c2_physical perf07e_i01_real_fs_postings_detail_lifecycle -- --exact --nocapture --test-threads=1` | PASS — 1 passed; I01 30/26/3/12/1 | `T03.727JgR.log` |
| T04 | `cargo +1.98.1 test -p quervant-core --test pr07_compatibility perf07e_i02_legacy_mixed_default_capabilities_compact -- --exact --nocapture --test-threads=1` | PASS — 1 passed; I02 21/87/0 | `T04.2TjbY1.log` |
| T05 | `cargo +1.98.1 test -p quervant-core --all-features --test pr15g_b_rustfs -- --ignored --nocapture --test-threads=1` | PASS — 6 passed; RF01 30/26/3/12/1, provider pairs (1,1),(2,2),(1,1) | `rustfs-terminal-20261202T024628Z-x4n270/T05.log` |
| T06 | `cargo +1.98.1 test -p quervant-core --all-features --test perf06_b1_rustfs -- --ignored --nocapture --test-threads=1` | PASS — 1 passed; exact B1 body | `rustfs-terminal-20261202T024628Z-x4n270/T06.log` |
| T07 | `cargo +1.98.1 test -p quervant-core --all-features --test pr13_remote_proxy -- --ignored --nocapture --test-threads=1` | PASS — 7 passed; exact h06–h12 bodies | `rustfs-terminal-20261202T024628Z-x4n270/T07.log` |

## 5. QA01–QA19 on `TESTED_F1`

| Gate | Exact command | Result | Archived receipt |
| --- | --- | --- | --- |
| QA01 | `cargo +1.98.1 fmt --all -- --check` | PASS | `QA01.DyuAaV.log` |
| QA02 | `cargo +1.85.0 fmt --all -- --check` | PASS | `QA02.9rxk2M.log` |
| QA03 | `cargo +1.98.1 clippy --workspace --all-targets -- -D warnings` | PASS | `QA03.9bMnKz.log` |
| QA04 | `cargo +1.98.1 clippy --workspace --all-targets --all-features -- -D warnings` | PASS | `QA04.M3ftbo.log` |
| QA05 | `cargo +1.85.0 clippy --workspace --all-targets -- -D warnings` | PASS | `QA05.c8lS9F.log` |
| QA06 | `cargo +1.85.0 clippy --workspace --all-targets --all-features -- -D warnings` | PASS | `QA06.NDv5Bc.log` |
| QA07 | `cargo +1.98.1 test --workspace --all-targets` | PASS; 2,859 passed, 0 failed, 16 ignored, 148 filtered | `QA07.LvR4LH.log` |
| QA08 | `cargo +1.98.1 test --workspace --all-targets --all-features` | PASS; 2,904 passed, 0 failed, 105 ignored, 148 filtered | `QA08.Kxkimb.log` |
| QA09 | `cargo +1.85.0 test --workspace --all-targets` | PASS; 2,859 passed, 0 failed, 16 ignored, 148 filtered | `QA09.TMX8g5.log` |
| QA10 | `cargo +1.85.0 test --workspace --all-targets --all-features` | PASS; 2,904 passed, 0 failed, 105 ignored, 148 filtered | `QA10.8gALkH.log` |
| QA11 | `cargo +1.98.1 llvm-cov --workspace --all-targets --fail-under-lines 85` | PASS; Lines 87,275 / 92,659 = 94.19% | `QA11.DAM0N5.log` |
| QA12 | `cargo +1.98.1 llvm-cov --workspace --all-targets --all-features --fail-under-lines 85` | PASS; Lines 88,371 / 94,169 = 93.84% | `QA12.0j3O89.log` |
| QA13 | `cargo +1.98.1 doc --workspace --no-deps` | PASS | `QA13.vgJ6AR.log` |
| QA14 | `cargo +1.98.1 doc --workspace --all-features --no-deps` | PASS | `QA14.dn4WHI.log` |
| QA15 | `cargo +1.98.1 bench --workspace --no-run` | PASS; benchmark compilation only | `QA15.AWY0aU.log` |
| QA16 | `cargo +1.98.1 test --locked --manifest-path benchmarks/pr15d/adapters/quervant/Cargo.toml` | PASS; six adapter tests | `QA16.eUY88f.log` |
| QA17 | `bash benchmarks/scripts/test-scripts.sh` | PASS; 108 script tests, zero failed | `QA17.GOrqby.log` |
| QA18 | `cargo +1.98.1 check --locked --manifest-path benchmarks/pr15i_b/selected_probe/Cargo.toml` | PASS | `QA18.vGRoEd.log` |
| QA19 | `cargo +1.85.0 check --locked --manifest-path benchmarks/pr15i_b/selected_probe/Cargo.toml` | PASS | `QA19.CgKHzu.log` |

Coverage scope is the full applicable production Rust workspace, with the existing
85% **Lines** floor in both regimes and no new exclusions. Read the named LLVM
columns independently:

| Metric | QA11: default | QA12: all features |
| --- | ---: | ---: |
| Total lines | 92,659 | 94,169 |
| Missed lines | 5,384 | 5,798 |
| Covered lines | 87,275 | 88,371 |
| **Line coverage** | **94.19%** | **93.84%** |
| Region coverage | 94.50% | 94.23% |
| Function coverage | 88.80% | 88.63% |
| Branch coverage | Not measured (`0 / 0`, `-`) | Not measured (`0 / 0`, `-`) |

The initial report confused these columns; §9/F1-R1 corrects the prose using the
unchanged raw logs. The command-level line thresholds passed. No production lines
changed during F1 verification; the reviewed assertion matrix and real-boundary
executions remain the evidence for the required behavior. The listed workspace
counts are sums of the 146 test-runner summaries in each command log. The ignored-test
counts do not qualify remote acceptance; the mandatory E real-service gates
were executed separately as recorded in §6.

## 6. Real-service sessions

Both sessions used the prescribed script (Appendix B) with `PERF07E_EXPECTED_HEAD` equal to
`TESTED_F1`, and each verified head/tree and a clean tracked tree before and after every command.

| Mode | Topology | Result |
| --- | --- | --- |
| `construction` | podman, requested `rustfs/rustfs@sha256:1803faef…3fecb6a3c`, container `29f9dd6e8b58953d30fab4302125f474916597949c456be12f5f776358a1b9c1`, endpoint `http://127.0.0.1:19007`, region `us-east-1`, task bucket, health probe 1 | focused RF01 PASS (`30/26/3/12/1`, pairs `(1,1),(2,2),(1,1)`); `session_exit=0`, `cleanup_failed=0`; exact container absent |
| `terminal` | podman, same image, container `499dabd8fdb53de44355196d5cb60894f42193b8bb752c2006c4a2dc7fd83b93`, endpoint `http://127.0.0.1:19007`, region `us-east-1`, task bucket, health probe 1 | T05 6 passed, T06 1 passed, T07 7 passed; `session_exit=0`, `cleanup_failed=0`; full-ID absence proved |

Workspaces: each RF01 invocation owns exactly `initial`, `g1`, `g2`, `compacted`; the tests'
explicit teardown assertions removed them. No task container, volume or workspace remains.

## 7. Evidence, failures and delivery

Evidence: `f1-verification-evidence/` in this directory holds `commands.tsv` (gate, child exit,
tee exit, log path), both service topologies and session exit files, and
`f1-raw-logs.tar.gz` (316278 bytes, SHA-256
`69a2b84c0d5e8dde91e69f061055a78fc6f476e275889b58384267919a1c597c`). Log paths inside the
archive reference the run-time evidence directory `/tmp/quervant-perf07e-f1-evidence.dJMNs6`.

Failures: none in this verification run. The earlier F1 correction commit `9a03d92` did fail
CI (run 46785617957) on three Clippy diagnostics in the lifecycle/index test helper; the reviewer repaired them
before handoff, and QA03/QA04/QA05/QA06 pass on the frozen source. That historical failure is
retained, not relabelled.

Delivery relation: the entire `TESTED_F1..408b551e…` diff contains exactly eleven
files under `docs/pr-artifacts/perf-07-e/`. Every top-level Git tree/blob outside
`docs` is identical; this was checked in addition to the path-limited source diff.
The §9 reporting correction also reconciles the E roadmap subsection, so its
whole-file-list comparison includes `docs/PERF_OPTIMIZATION_ROADMAP.md`. No source,
test, fixture, manifest, workflow, executable script or acceptance oracle changed
after freeze (D14). The raw archive and captured receipts remain unchanged.

CI: run [`46797733790`](https://github.com/yduchesne/quervant/actions/runs/46797733790)
(`pull_request`, Rust CI) completed **success** on the original `e17941a0…` delivery — `rust` 18m9s,
`msrv` 15m0s, `rustfs` 2m33s, `benchmark-adapter-contract` 1m22s,
`python-benchmark-framework` 4m1s. This is a merge-integration run for the delivered
source, not an exact-head run.

The reviewed `408b551e…` delivery has its own run
[`46800057087`](https://github.com/yduchesne/quervant/actions/runs/46800057087).
Its MSRV job log confirms checkout of merge commit
`5efb1ba0dac56068096fd6a7559f4939e9f1b9f4`, merging `408b551e…` into `BASE_E`.
That run was still executing during review; no pending step was counted as PASS.
CI for the subsequent reporting-only correction is identified in the PR description
and checks. This document does not substitute an older run for a newer required
check or require another result-only commit each time the live CI state changes.

## 8. Residual scope (deliberate, not waived)

Field detail is immutable for an existing index (reindex to change it); older binaries reject
reduced segments through required feature `0x0011`; `Docs` uses the existing budget-bounded
materialized generic membership path (bounded blocks are PERF-07-F); `advance` is sequential
(seek is G/H); remote mutation-free compaction publication remains a separate existing issue;
timing belongs to PERF-07-I. No speedup is claimed, nothing was merged or released, and no F–I
feature work was performed.

## 9. Independent review and reporting corrections

Independent review of `408b551e514cd66c43f23cdef97568dd6f2e30a2` found no new
production or acceptance-test defect. The coding agent needed no source repair:
its verified code is the already reviewed `TESTED_F1` unchanged.

| Finding | Observed defect | Correction and verification |
| --- | --- | --- |
| F1-R1 — coverage reporting | The report and summaries labeled LLVM Regions as Lines, Functions as Branches and Lines as Functions; the purported line numerator was missed regions | Read QA11/QA12 headers and TOTAL rows directly. Corrected line coverage to 94.19% / 93.84%, added covered/total line counts, and recorded branch coverage as unmeasured. Both unchanged `--fail-under-lines 85` receipts pass. |
| F1-R2 — current status reconciliation | The execution report header, inventory current tables and roadmap still said verification had not run, while appended sections said PASS. D14 also claimed a roadmap update absent from the delivered diff | Reconciled current sections with the qualified source and audited evidence; labeled reviewer/historical checkpoints accurately; distinguished completed independent source/evidence review from final-delivery CI; corrected the actual changed-file description. |
| Traceability corrections | V05 named the wrong source module; historical lint diagnostics were attributed to I01; the grouped QA15–QA19 label began with QA14 | Corrected Q05 to `search::perf07e_tests`, identified the lifecycle/index helper, and listed all nineteen QA commands and receipts individually. |

Review verified all 29 local receipts, all 23 local terminal command vectors, the
exact 27 library registration names, the real-boundary counts, both coverage
regimes, and the original archive SHA-256. The remote review verified both
sessions, all twelve source checks, all 38 exit receipts, exact 1 and 6/1/7 test
selection, pinned topology, complete RF01 counters, four-workspace lifecycle,
and cleanup through a responsive runtime and full-ID absence proof.

These corrections change prose only. The immutable evidence archive, source,
tests, fixtures and verification inputs are preserved. No local suite or service
session was rerun solely to correct reporting. Independent source/evidence review
is complete; the ordinary final delivered-head CI remains a separate gate. PR
#140 remains unmerged, and this review performs no merge or release.
