# PERF-07-C execution report

**Plan:** [PERF07C_DETAILED_IMPLEMENTATION_PLAN.md](PERF07C_DETAILED_IMPLEMENTATION_PLAN.md)  
**Branch:** `dev/perf-07-c`  
**BASE_C:** `fdb04e41077feb9151e9dfb335297d2d25ef9dfc` (tree `3d47d49f2f59e0a50b51b89fd787936be03dd9fe`)  
**RED_C:** `7f1da7a76542ae9ecf658521211eb6856e6f51f6` (tree `64e008e00178127959a4ebf58d160a78f6f1311e`)  
**TESTED_C:** `5cdba7cf2f30079c972d61e316f0199584ce8c3c` (tree `434814ab3dfcb0f242b8393dff607a1700a849df`)  
**H_C:** see the final commit on the branch after this docs/evidence-only commit.

## Dimension status

| Dimension | Status |
| --- | --- |
| Implementation | Complete: new private `segment::live_docs`, physical cache in `VerifiedSegmentState`, effective cache in `SegmentCacheSlot`, four producer adaptations, prepared statistics. |
| Correctness | Passed on TESTED_C: 14/14 C library bodies, real FsDirectory I01, real pinned RustFS RF01, inherited B/C2/C3/G1–G5 regressions. |
| Local QA | PASS: all 17 QA commands on TESTED_C, both toolchains, both feature sets. |
| Evidence | Authentic raw receipts, RED witness, control receipts, inventories and this report under `evidence/`. |
| Hosted CI | Observed after push; terminal receipt is supplied separately (outside tracked source). |
| Delivery | Draft PR targeting `main`; see terminal receipt. |
| Review | Independent review pending; this report is not a review acceptance. |

## Implementation summary

- `crates/quervant-core/src/segment/live_docs.rs` (new, crate-private) owns
  `PreparedLiveDocs`, `LiveDocsView`, `LiveDocsCandidate`, the `OnceLock` +
  `Mutex` `LiveDocsCache`, one fused `build_live_candidate`, one
  actual-capacity `finish_live_candidate`, and the scoped `cfg(test)`
  observations/controls (`LiveWorkCounts`, `LiveAllocationCounts`,
  `ForceCLocal`, fault guards, state/capacity/lock seams).
- `SegmentReader::prepared_live_docs` retains physical flags at the existing
  `VerifiedSegmentState`; `SegmentReader::live_docs` keeps its public per-reader
  `Rc` behavior and shares the same validation/bit-expansion code.
- `ReaderSnapshot::prepared_effective_live_docs` validates index then
  binding/index identity before any cache lookup, returns the physical view for
  `None` masks, and retains the exact `base && mask` zip for `Some` masks,
  including all-true masks. The old accessor remains `cfg(test)`-only.
- `execute_search`, `UnifiedSearcher::select_keys`, `UnifiedSearcher::collect_mixed`
  and `TypedSearcher::scan` acquire prepared views; `compute_stats` copies the
  prepared count and uses `all_live()` instead of recounting.
- No public reader/search/request/response signature, codec format, B witness
  region, B expected value, score, cursor, cancellation poll, logical work charge
  or resource payload changed.

## Ownership, accounting and failure behavior

- Physical reservation: owned by the final `Arc<VerifiedSegmentState>`; a guard
  that outlives its snapshot keeps it alive.
- Effective reservation: owned by the snapshot/PitHandle lifetime; views borrow
  their owner.
- Retained payload charge is the **measured actual `Vec<bool>` capacity**
  (`capacity_bytes::<bool>`), not `ceil(N/8)`. Fixed snapshot slot control
  headers are inline in the existing slot array and are not part of the
  retained-payload account.
- `Empty` / `Declined` / `Ready` are nonblocking; `Ready` is served before the
  initializer is inspected. Contention, `Empty` poison, ineligible owners and
  optional reserve/allocate/top-up/finalize refusal all produce a complete local
  view. Optional refusal is sticky per owner/slot. Genuine codec errors keep the
  original lazy boundary and payload.
- R04 asserts the exact allocated/retained charges at runtime (`M`, `M+C`,
  `M+2C`) and equal physical/effective capacities; allocator capacity is read
  from the real `Vec`, not hard-coded. Exact allocator slot counts are
  environment-dependent and were asserted, not separately printed.

## Correctness evidence (TESTED_C)

| Item | Result |
| --- | --- |
| RED R01 | `(9,9,0)` warm repeat versus `(0,0,0)`; exit 101; exact `warm repeat` assertion |
| C library bodies | 14/14 (R01–R10, Q01–Q04), serial and `--test-threads=8` |
| R04 totals | D81 / I117 / S0 across 15 measured preparations |
| R06 totals | 36 errors, 4 padding-compatible successes, D27 / I0 / S0 |
| R08 | 8 held/poison cases, 18 measured preparations, exact bounded diagnostic on injected controls |
| Q02 | exactly 15 searches; literal E/B/S payloads; recovery parity |
| Q03 | `P=96`, searches `200 = 2P+8`; forced/warm poll parity at every point |
| Q04 | 14 attempts: 12 typed errors, 2 pruned empty successes, zero C work |
| I01 (real FsDirectory) | 8 phases, 28 successful requests, 64 per-hit checks, 1 stale-cursor rejection |
| RF01 (real pinned RustFS) | 8 phases, 20 successful requests, 24 per-hit checks, 3 provider-repeat comparisons, 1 stale-cursor rejection |

## Inventories

- Library tests: **1268** total (1267 passed + 1 ignored); exactly the 14 named
  `perf07c_` bodies, no inherited test removed/renamed.
- `perf06_c2_physical`: **17** tests (16 inherited + I01).
- `pr15g_b_rustfs`: **4** tests (3 inherited + RF01).
- Inherited `perf07b_` library tests unchanged (20).

## Local QA (TESTED_C)

| Gate | Command | Result |
| --- | --- | --- |
| QA01 | `cargo +1.98.1 fmt --all -- --check` | PASS |
| QA02 | `cargo +1.85.0 fmt --all -- --check` | PASS |
| QA03 | `cargo +1.98.1 clippy --workspace --all-targets -- -D warnings` | PASS |
| QA04 | `cargo +1.98.1 clippy --workspace --all-targets --all-features -- -D warnings` | PASS |
| QA05 | `cargo +1.85.0 clippy --workspace --all-targets -- -D warnings` | PASS |
| QA06 | `cargo +1.85.0 clippy --workspace --all-targets --all-features -- -D warnings` | PASS |
| QA07 | `cargo +1.98.1 test --workspace --all-targets` | PASS |
| QA08 | `cargo +1.98.1 test --workspace --all-targets --all-features` | PASS |
| QA09 | `cargo +1.85.0 test --workspace --all-targets` | PASS |
| QA10 | `cargo +1.85.0 test --workspace --all-targets --all-features` | PASS |
| QA11 | `cargo +1.98.1 llvm-cov --workspace --all-targets --fail-under-lines 85` | PASS — **94.32% lines / 88.84% branches** |
| QA12 | `cargo +1.98.1 llvm-cov --workspace --all-targets --all-features --fail-under-lines 85` | PASS — **94.03% lines / 88.66% branches** |
| QA13 | `cargo +1.98.1 doc --workspace --no-deps` | PASS |
| QA14 | `cargo +1.98.1 doc --workspace --all-features --no-deps` | PASS |
| QA15 | `cargo +1.98.1 bench --workspace --no-run` | PASS (compile only; no timing) |
| QA16 | `cargo +1.98.1 test --locked --manifest-path benchmarks/pr15d/adapters/quervant/Cargo.toml` | PASS (6 tests) |
| QA17 | `bash benchmarks/scripts/test-scripts.sh` | PASS (108 scripts) |

Real-service commands on TESTED_C used the pinned
`rustfs/rustfs@sha256:1803faef57627e2d9c2e7d89d655d712ddded5389040054987163043fecb6a3c`
image (`podman 4.9.3`, `127.0.0.1:19007`, unique bucket). Both
`pr15g_b_rustfs --ignored` (4/4) and `perf06_b1_rustfs --ignored` (1/1) passed.

## Controls

- RED_C uses only test observations plus the R01 bridge/helpers; the marked R01
  body is byte-identical to TESTED_C.
- LOCK-EMPTY (`c1e43dadca0ce2b5ecdca3954d0fca61daf4c5bb`) and LOCK-READY
  (`728a42dd2acafa7b063abbaea75a098ae043dd55`) are detached disposable commits
  whose parent is TESTED_C. Each built one `quervant_core` lib-test binary and
  failed R08 with exit 101, one selected/one failed and the exact
  `PERF07C R08 physical-<case>-held: worker did not finish while the cache lock
  was held: Timeout` diagnostic. Control targets/dirs are archived without their
  build trees.
- R07 was compiled separately and run alone under the same 30-second bound:
  exit 0, one selected, one passed.

## Scope and frozen witnesses

- Only the ten authorized source/test paths changed. Manifests, lockfiles,
  toolchains, workflows, formats, benchmarks and historical evidence are
  unchanged.
- All four `PERF07B_TESTS_BEGIN/END` regions are byte-identical to BASE_C; the
  earlier B R01 body is unchanged.
- The R01 marked body is byte-identical RED_C → TESTED_C (and through H_C).
- Only docs/evidence paths change after TESTED_C.

## Deviations and open items

1. **Q04 `when` options** — the plan text says `FieldOptions::new(false,true,true)`,
   but the repository schema rejects a non-indexed primary timestamp. The test
   uses `(true,true,true)`; all Q04 behavior/oracles are unchanged (D13).
2. **RF01 compaction sub-phase** — the current remote writer cannot publish a
   local compaction (`compact()` advances local CURRENT; the following remote
   `commit()` is `no_op` and skips publication). RF01 keeps real cold
   bootstrap/mutation/PIT/stale-cursor coverage and uses a second genuinely cold
   reopen instead of the unpublishable compaction phase; real filesystem
   compaction remains covered by I01. This is a pre-existing remote-lifecycle
   gap outside PERF-07-C's scope (D30).
3. **Hosted CI / independent review** are observed after delivery and are not
   claimed here.
