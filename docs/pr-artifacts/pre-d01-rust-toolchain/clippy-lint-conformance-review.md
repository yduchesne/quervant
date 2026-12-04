# Clippy lint-conformance review (Pre-D01, option 1)

**Scope:** the 108 `-D warnings` errors that appeared only after removing `rust-version`.
**Authorization:** the maintainer approved option 1 — mechanical, behavior-preserving
corrections — in PR #146, with no suppressions, no dependency changes and no broader
modernization.
**Final tested commit:** `e9ebd2dc3b24edc670bd547927363b958c10ea96` (parent `33e7334`),
compiler `1.98.1` only.

## Why the errors existed

Clippy infers its target release from `package.rust-version`. Removing that field (the purpose
of this PR) removed the inferred minimum, so Clippy began suggesting APIs stabilized after
1.85. On untouched BASE at the same compiler the gate passes; `clippy.toml msrv = "1.85"`
restores the old behavior (reintroducing the removed policy); `msrv = "1.98.1"` still fails.

## Lint families and prescribed correction

| Lint | Errors observed on the failing candidate | Correction applied |
|---|---|---|
| `clippy::collapsible_if` | 88 | Merge the nested `if`/`if let` head into a let-chain / combined condition. |
| `clippy::manual_is_multiple_of` | 17 | Replace `x % N == 0` with `x.is_multiple_of(N)` and `x % N != 0` with `!x.is_multiple_of(N)`. |
| `clippy::chunks_exact_to_as_chunks` | 1 | Use `as_chunks::<N>()`; the remainder is still discarded. |

Across all build targets Clippy applied **139 fixes in 53 files** (a file is reported once per
target it is built for). At source level that is **41** `%`-predicate → `is_multiple_of`
replacements, **1** `chunks_exact` → `as_chunks` replacement, and the remaining changes are
nested-`if` collapses. Rustfmt reflowed only the rewritten expressions.

## Per-file fix inventory

| File | `is_multiple_of` | `as_chunks` | Clippy fixes |
|---|---|---|---|
| `crates/quervant-core/benches/common/mod.rs` | 4 | 0 | 4 |
| `crates/quervant-core/benches/typed_analytics.rs` | 0 | 0 | 1 |
| `crates/quervant-core/benches/unified_diag_common/mod.rs` | 1 | 0 | 2 |
| `crates/quervant-core/src/analysis/term.rs` | 0 | 0 | 1 |
| `crates/quervant-core/src/contract/aggregation.rs` | 0 | 0 | 3 |
| `crates/quervant-core/src/contract/batch.rs` | 0 | 0 | 1 |
| `crates/quervant-core/src/contract/query.rs` | 0 | 0 | 1 |
| `crates/quervant-core/src/contract/result.rs` | 0 | 0 | 1 |
| `crates/quervant-core/src/contract/schema.rs` | 0 | 0 | 4 |
| `crates/quervant-core/src/index/current.rs` | 0 | 1 | 1 |
| `crates/quervant-core/src/index/keyword_ordinals.rs` | 5 | 0 | 7 |
| `crates/quervant-core/src/index/merge.rs` | 0 | 0 | 1 |
| `crates/quervant-core/src/index/mutation_state.rs` | 0 | 0 | 13 |
| `crates/quervant-core/src/index/reconstruct.rs` | 0 | 0 | 1 |
| `crates/quervant-core/src/index/snapshot.rs` | 0 | 0 | 1 |
| `crates/quervant-core/src/index/writer.rs` | 0 | 0 | 3 |
| `crates/quervant-core/src/search/batch.rs` | 1 | 0 | 1 |
| `crates/quervant-core/src/search/execute.rs` | 0 | 0 | 1 |
| `crates/quervant-core/src/search/score.rs` | 0 | 0 | 1 |
| `crates/quervant-core/src/search/term_fst.rs` | 2 | 0 | 2 |
| `crates/quervant-core/src/search/typed.rs` | 0 | 0 | 9 |
| `crates/quervant-core/src/search/unified.rs` | 2 | 0 | 7 |
| `crates/quervant-core/src/search/unified/perf07h_tests.rs` | 1 | 0 | 2 |
| `crates/quervant-core/src/search/unified/perf07h_tests/review_cases.rs` | 0 | 0 | 1 |
| `crates/quervant-core/src/segment/column.rs` | 0 | 0 | 7 |
| `crates/quervant-core/src/segment/dictionary.rs` | 0 | 0 | 3 |
| `crates/quervant-core/src/segment/docs_postings.rs` | 3 | 0 | 6 |
| `crates/quervant-core/src/segment/format.rs` | 0 | 0 | 1 |
| `crates/quervant-core/src/segment/json_paths.rs` | 0 | 0 | 2 |
| `crates/quervant-core/src/segment/manifest.rs` | 0 | 0 | 3 |
| `crates/quervant-core/src/segment/norms.rs` | 0 | 0 | 2 |
| `crates/quervant-core/src/segment/postings.rs` | 2 | 0 | 9 |
| `crates/quervant-core/src/segment/reader.rs` | 0 | 0 | 4 |
| `crates/quervant-core/src/segment/spatial.rs` | 0 | 0 | 1 |
| `crates/quervant-core/src/segment/stored.rs` | 0 | 0 | 2 |
| `crates/quervant-core/src/segment/stored_blocks.rs` | 0 | 0 | 2 |
| `crates/quervant-core/src/segment/tests.rs` | 1 | 0 | 1 |
| `crates/quervant-core/src/storage/cache.rs` | 0 | 0 | 1 |
| `crates/quervant-core/tests/common/perf07h.rs` | 2 | 0 | 2 |
| `crates/quervant-core/tests/m3_delete_by_query.rs` | 1 | 0 | 1 |
| `crates/quervant-core/tests/perf06_c2_physical.rs` | 3 | 0 | 3 |
| `crates/quervant-core/tests/pr09_properties.rs` | 1 | 0 | 1 |
| `crates/quervant-core/tests/pr10_properties.rs` | 1 | 0 | 1 |
| `crates/quervant-core/tests/pr13_crash_rustfs.rs` | 0 | 0 | 2 |
| `crates/quervant-core/tests/pr13_remote.rs` | 1 | 0 | 1 |
| `crates/quervant-core/tests/pr15h_a_candidate_materialization.rs` | 2 | 0 | 2 |
| `crates/quervant-core/tests/pr15h_b_sort_materialization.rs` | 1 | 0 | 1 |
| `crates/quervant-core/tests/pr15i_b_stored.rs` | 1 | 0 | 1 |
| `crates/quervant-core/tests/pr15i_d3_b.rs` | 3 | 0 | 3 |
| `crates/quervant-core/tests/pr15i_d3_c.rs` | 3 | 0 | 3 |
| `crates/quervant-core/tests/segment_corrective_pass02.rs` | 0 | 0 | 2 |
| `crates/quervant-objectstore/src/s3.rs` | 0 | 0 | 2 |
| `crates/quervant-objectstore/tests/support/mod.rs` | 0 | 0 | 1 |
| **Total** | **41** | **1** | **139** |

## Invariants verified (beyond "the linter is green")

| Property | Check performed | Result |
|---|---|---|
| No suppressions introduced | `git diff -U0 \| grep -E '^\+.*(allow\(\|#\[cfg)'` | none |
| No dependency or lockfile change | `git diff --exit-code 66cd0d6 HEAD -- Cargo.lock ':(glob)**/Cargo.lock'` | clean |
| Only Rust sources touched by the fixup | `git diff --name-only c3cf5af e9ebd2d \| grep -v '\.rs$'` | none |
| No control-flow restructuring | every hunk containing `else` inspected | 7 hunks, all `%` → `is_multiple_of` inside pre-existing `if/else` expressions; no collapsed branch has an inner or outer `else` |
| No lost comments or docs | removed vs added comment lines compared | 0 comment lines lost |
| No changed failure behavior | `git diff -w` scanned for `unwrap(`/`expect(`/`panic!`/`unreachable!`/`todo!` | none added or removed |
| No changed unsafe surface | `git diff -w` scanned for `unsafe` | none |
| No other arithmetic changes | `git diff -w` scanned for `/`, `*`, `+`, `-` | none; only `% … == 0` / `!= 0` predicates removed |
| Division safety | every divisor is a non-zero compile-time constant: `2,3,4,5,8,10,100,125,250,256`, `CANCELLATION_INTERVAL=256`, `CANCELLATION_POLL_INTERVAL=256`, `DOCS_BLOCK_DOCS_U64=128`, `SPLIT_BLOCK_DOCS_U64=128` | no zero divisor; `is_multiple_of` is exactly `% N == 0` for these |
| Evaluation order / short-circuit | let-chains evaluate left to right, as the previous nested tests did | preserved, e.g. `emitted.is_multiple_of(256) && cancellation.is_cancelled()` |
| Lock and temporary lifetimes | all 3 hunks touching `lock()` inspected | guards are pre-bound `let` values, never temporaries created inside a collapsed condition; `drop(state)` order unchanged |
| Binding scopes | chains keep the same binding sequence (`if let a … && let b … && cond`) | unchanged; no branch became reachable that was not before |
| Remainder handling | the single `chunks_exact(2)` site is preceded by an exact-length check (64 bytes) | `as_chunks::<2>().0` yields the same 32 chunks; the empty remainder is ignored exactly as before |
| Error / cancellation / resource semantics | no error type, return, budget or cancellation call changed (greps above) | preserved |

The single `Drop` implementation touched (`FieldBuildGuard`) keeps its statement order exactly:
lock, collapse three predicates over the already-bound guard, `drop(state)`, `notify_all`.

## Behavioral confirmation on the final candidate

| Gate | Before fixup (`33e7334`) | After fixup (`e9ebd2d`) |
|---|---|---|
| tests (default) | 2902 passed, 0 failed, 16 ignored | **2902 passed, 0 failed, 16 ignored** |
| tests (all features) | 2947 passed, 0 failed, 107 ignored | **2947 passed, 0 failed, 107 ignored** |
| line coverage (default) | 94.91% | **94.93%** |
| line coverage (all features) | 94.67% | **94.68%** |
| Clippy (default / all features, `-D warnings`) | 108 errors | **0 / 0** |
| `cargo fmt --all -- --check` | PASS | **PASS** |

Identical test and ignored-test counts across the fixup are the primary behavior-preservation
oracle; the per-hunk checks above cover paths the suite may not exercise.

## Reviewer procedure

```sh
git diff c3cf5af e9ebd2d -- '*.rs'          # the complete source change
git diff -w c3cf5af e9ebd2d -- '*.rs'       # ignore the rustfmt reflow
git diff -U0 c3cf5af e9ebd2d | grep -E '^\+.*(allow\(|unsafe|unwrap\(|panic!)'   # expect empty
```
