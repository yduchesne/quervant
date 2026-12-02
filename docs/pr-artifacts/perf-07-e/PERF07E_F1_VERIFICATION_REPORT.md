# PERF-07-E F1 — verification report

**Disposition:** `PERF07_E_F1_VERIFIED_PENDING_INDEPENDENT_ACCEPTANCE`
**Date:** 2026-12-01, America/Los_Angeles
**Branch / PR:** `dev/perf-07-e` / draft [PR #140](https://github.com/yduchesne/quervant/pull/140)

## 1. Identities

| Identity | Value |
| --- | --- |
| `BASE_E` / inspected `main` | `d9982633058e30f7a9e8be0a4432e6fb408f69cf` (tree `804de447759adac0350ac763564e8564104cbe96`) |
| `FIX_E_F1` (review corrections) | `ca04b2d5f5348f2ce99f66cefcecac04bae35d03` (tree `7251fed9f48ee8792318458adad335065bd3f877`) |
| `START_F1` | `ca04b2d5f5348f2ce99f66cefcecac04bae35d03` — the branch was pulled with `--ff-only` from `e19d53e` straight to `FIX_E_F1`; the working tree was clean before and after (D01) |
| `TESTED_F1` / tree | `ca04b2d5f5348f2ce99f66cefcecac04bae35d03` / `7251fed9f48ee8792318458adad335065bd3f877` |
| `H_F1` | `e17941a0e323f2156e903fda9eef917919c17bbb` (tree `dfc0cc6fcf878de06e6b91c75019afeef1260fc5`); docs/evidence only, see §7 |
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
| V05 atomic mutation/replay | `index::perf07e_tests` Q05: `writer.state_snapshot()` equality across all three rejections, literal revisions `[2,2,1,2,1,1]`, lifecycle metadata (Some1/view0 → Some2/view1 → reopen Some2/view0, held Some1/view0), replay flags | T01/T02 |
| V06 batch ownership | `search::batch::perf07e_q06`: six ordered public/private slots with full payload/error oracles, `drop(response)` before `release_memory(expected)`, per-slot zero on failure, `1103+12F` / `137` / `3446+36F` | T01/T02 |
| V07 real cursor binding | Q07/Q08: saved token submitted to a separately reopened PIT → `CursorPitMismatch`; same-PIT recovery; full page/token binding, sort and score absence; legacy odd-negative `c/e/f` at exact `+0.0` bits; complete d/f phrase errors | T01/T02 |
| V08 actual scoring work | Q08: Legacy f/p record strict 1, deferred 1 and exactly 2 real `c3_score_observation::calls()`; NoScores f/p and Docs record the full zero-activity tuple, no deferred route and no final scores, plus fixed route/move observations | T01/T02 |
| V09 codec-owner/value invariants | W01/F08: independent Positions frequencies vs occurrence length; admitted baseline M preserved across unpublished/interrupted/refused attempts; exact E/B/occurrence observations; budget 0 after the last owner with shared state dropped before the surviving-reader traversal | T01/T02 |
| V10 compaction/cancellation/immutability | M01–M06: all d/f/p modes, true norms, literal frequencies/occurrences, complete responses; actual Directory rereads; M03 cancellation/retry/held PIT; M04 frozen bytes + all-object immutability + exact schema errors; M06 persisted references/descriptor/reopened metadata | T01/T02, T03, T04 |
| V11 flushed reconstruction | P01: stored case inspects the effective-live winner; indexed-only case flushes two versions, refuses n3 with `ExpectedRevision(2)` and whole-state equality, then commits revision 2 and reopens | T01/T02 |
| V12 real boundaries | `tests/common/perf07e.rs` V oracle, I01 (actual persisted manifests/segments, PIT replay incl. tokens, explicit root removal), I02 (2 normless + 1 normed g2 segments, literal title/body/n), RF01 (four workspaces, g2 opened only after publication) | T03, T04, T05 |
| V13 truthful status | This report, `acceptance-inventory.md`, `PERF07E_EXECUTION_REPORT.md`, roadmap and PR body: current source, focused, terminal and independent acceptance are separate states; historical numbers stay historical | §6 |

Inventory check: `cargo +1.98.1 test -p quervant-core --lib perf07e_ -- --list` reports exactly
the 27 prescribed fully-qualified names (diffed against the Appendix A.3 list — identical), and
the three integration bodies exist at file scope with their exact prescribed names.

## 3. Focused receipts (pre-freeze)

| Gate | Command | Result |
| --- | --- | --- |
| fmt 1.98.1 / 1.85.0 | `fmt --all -- --check` | PASS both |
| library | `test -p quervant-core --lib perf07e_ -- --nocapture --test-threads=1` | 27 passed, 0 failed, 0 ignored |
| I01 | `test -p quervant-core --test perf06_c2_physical perf07e_i01_real_fs_postings_detail_lifecycle -- --exact` | 1 passed; `PERF07E_I01_PASS successes=30 hit_checks=26 cursor_checks=3 capability_errors=12 stale_errors=1` |
| I02 | `test -p quervant-core --test pr07_compatibility perf07e_i02_legacy_mixed_default_capabilities_compact -- --exact` | 1 passed; `PERF07E_I02_PASS requests=21 hit_checks=87 cursors=0` |
| RF01 compile | `test -p quervant-core --all-features --test pr15g_b_rustfs perf07e_rf01_… --no-run` | PASS |

## 4. Terminal group on `TESTED_F1`

| Gate | Command (toolchain `+1.98.1`) | Result |
| --- | --- | --- |
| T01 | `test -p quervant-core --lib perf07e_ -- --nocapture --test-threads=1` | 27 passed, 0 failed, 0 ignored |
| T02 | same, `--test-threads=8` | 27 passed, 0 failed, 0 ignored |
| T03 | `--test perf06_c2_physical perf07e_i01_… -- --exact` | 1 passed; 30/26/3/12/1 |
| T04 | `--test pr07_compatibility perf07e_i02_… -- --exact` | 1 passed; 21/87/0 |
| T05 | `--all-features --test pr15g_b_rustfs -- --ignored` | **6 passed** (`gb_r01…`, `perf07a…`, `perf07b…`, `perf07c…`, `perf07d…`, `perf07e_rf01…`); RF01 `30/26/3/12/1`, pairs `(1,1),(2,2),(1,1)` |
| T06 | `--all-features --test perf06_b1_rustfs -- --ignored` | 1 passed (`b1_r01_cold_shared_ordinals_and_pit`) |
| T07 | `--all-features --test pr13_remote_proxy -- --ignored` | 7 passed (`h06`…`h12`) |

## 5. QA01–QA19 on `TESTED_F1`

| Gate | Result |
| --- | --- |
| QA01 / QA02 (`fmt --check`, 1.98.1 / 1.85.0) | PASS / PASS |
| QA03 / QA04 (clippy workspace, 1.98.1, default / all-features) | PASS / PASS |
| QA05 / QA06 (clippy workspace, 1.85.0, default / all-features) | PASS / PASS |
| QA07 / QA08 (`test --workspace --all-targets`, 1.98.1, default / all-features) | PASS / PASS |
| QA09 / QA10 (same on 1.85.0) | PASS / PASS |
| QA11 (llvm-cov default) | PASS — **Lines 8463 / 153827 = 94.50%**, branches 88.80%, functions 94.19% |
| QA12 (llvm-cov all-features) | PASS — **Lines 9033 / 156585 = 94.23%**, branches 88.63%, functions 93.84% |
| QA13 / QA14 (`doc`, default / all-features) | PASS / PASS |
| QA14…QA19 | QA15 `bench --no-run` PASS (compilation only), QA16 adapter `--locked` PASS, QA17 script suite PASS, QA18/QA19 selected probe `--locked` PASS on 1.98.1 / 1.85.0 |

Coverage scope: full workspace production Rust code, floor 85% Lines in both regimes, no new
exclusions. Uncovered changed behavior was reviewed; the remaining uncovered lines are
error-path branches already exercised by neighbouring bodies or pre-existing.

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
CI (run 46785617957) on three Clippy diagnostics in the I01 helper; the reviewer repaired them
before handoff, and QA03/QA04/QA05/QA06 pass on the frozen source. That historical failure is
retained, not relabelled.

`H_F1` relation: this document and the evidence files are documentation/evidence only.
`git diff --name-status TESTED_F1..H_F1` lists only `docs/pr-artifacts/perf-07-e/**`, and
`git diff TESTED_F1..H_F1 -- crates Cargo.toml Cargo.lock rust-toolchain.toml .github benchmarks tests`
is empty, so no verification input changed after freeze (D14).

CI: run [`46797733790`](https://github.com/yduchesne/quervant/actions/runs/46797733790)
(`pull_request`, Rust CI) completed **success** on the delivered head — `rust` 18m9s,
`msrv` 15m0s, `rustfs` 2m33s, `benchmark-adapter-contract` 1m22s,
`python-benchmark-framework` 4m1s. This is a merge-integration run for the delivered
source, not an exact-head run.

## 8. Residual scope (deliberate, not waived)

Field detail is immutable for an existing index (reindex to change it); older binaries reject
reduced segments through required feature `0x0011`; `Docs` uses the existing budget-bounded
materialized generic membership path (bounded blocks are PERF-07-F); `advance` is sequential
(seek is G/H); remote mutation-free compaction publication remains a separate existing issue;
timing belongs to PERF-07-I. No speedup is claimed, nothing was merged or released, and no F–I
feature work was performed.
