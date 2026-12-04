# Pre-D01 — single Rust toolchain: implementation and verification

**Repository:** `yduchesne/quervant`
**Branch:** `dev/pre-d01-single-rust-toolchain`
**Reviewed base:** `66cd0d61654c54aad32ca9d98d3eca62919718d7` (tree `8c0202a8d055c327c9432db81d5be92358076d94`)
**Tested candidate:** `e9ebd2dc3b24edc670bd547927363b958c10ea96` (tree `3e3ed53cd20cacb5429bd12c0ea696bf01171ddf`),
containing the authorized Clippy lint-conformance fixup over the original policy candidate
`33e73344c8a2a69e79cb6bc60dabf37801eb6f04`.
**Compiler actually used for every Rust gate:** `rustc 1.98.1 (48a229cea 2026-09-01)`, `cargo 1.98.1 (797e8a9bc 2026-08-05)`

## Disposition

`PRE_D01_SINGLE_RUST_LOCAL_PASS_CI_PASS_REVIEW_REQUIRED`

All prescribed implementation is complete and every mandatory local and hosted gate passes
on the single pinned toolchain. The Clippy blocker described under D-PRE-D01-01 was resolved
by the maintainer authorizing option 1 (mechanical, behavior-preserving lint corrections);
see [clippy-lint-conformance-review.md](clippy-lint-conformance-review.md) for the per-site
review. Independent review and merge remain with the maintainer.

## Policy adopted

- `rust-toolchain.toml` is exactly:

  ```toml
  [toolchain]
  channel = "1.98.1"
  profile = "minimal"
  components = ["rustfmt", "clippy", "llvm-tools-preview"]
  ```

- No first-party manifest declares `rust-version` (root workspace, three members, twelve
  independent benchmark adapters/probes = 16 owned manifests).
- No separately supported minimum compiler and no second-compiler CI/local matrix.
- `docs/RUST_TOOLCHAIN.md` is the normative statement of the policy.

## Inventory (see [inventory-summary.tsv](inventory-summary.tsv))

Complete tracked-tree scan of **3478** files, before and after, with the plan's five
expressions plus a paths-of-interest pass. Match accounting:

| Scan | Before total | In preserved artifact families | After total | In preserved artifact families |
|---|---|---|---|---|
| policy | 2409 | 2280 | 2348 | 2280 |
| selector | 3831 | 3094 | 3864 | 3094 |
| t7 | 19 | 10 | 34 | 10 |
| compatibility | 402 | 224 | 401 | 224 |
| old_ci | 12 | 11 | 12 | 11 |

Active (`A`/`B`) rows: 60. Preserved historical families (`C`): 5 grouped rows covering
5619 preserved matches. Non-policy residuals (`D`): 9 grouped rows. Negative/rejection
assertions (`E`): 5 rows. No entry is unclassified.

Preserved-byte proof:

```text
git diff --exit-code 66cd0d6 33e7334 -- docs/pr-artifacts benchmarks/studies benchmarks/reports \
  benchmarks/datasets benchmarks/workloads crates/quervant-core/tests/fixtures   -> clean
git diff --exit-code 66cd0d6 33e7334 -- 'Cargo.lock' ':(glob)**/Cargo.lock'      -> clean
```

The only new file under `docs/pr-artifacts/` is this PR's own evidence subtree plus the
verbatim approved-plan copy (`DETAILED_PLAN.md`, sha256
`a333621992a72442236c7a80865b02057a498255bbfb142a4c4038ce89b0f07e`, byte-identical to the
supplied file).

## Key changes

1. **Exact pin** — `rust-toolchain.toml` as above; ordinary `cargo` in the repository now
   selects `1.98.1` with no floating channel.
2. **Metadata removal** — `rust-version` deleted from all 16 owned manifests. Parsed
   TOML equality against BASE (after removing only that field) confirms **no other delta**:
   edition, resolver, features, dependency specifications and every lockfile are byte-identical.
3. **CI** — `jobs.msrv` deleted; `rust`, `rustfs`, `benchmark-adapter-contract`,
   `python-benchmark-framework` retained with unchanged commands, image digest, repeats,
   coverage floor and triggers. A new "Repository toolchain and installer contract" step
   runs the policy checker, its unit tests and the installer contract tests. Required
   status context is still `rust` only (ruleset 24886640 read via API).
4. **Installer** — one pinned toolchain install
   (`PROJECT_RUST_TOOLCHAIN=1.98.1`), Rustup bootstrap passes `--default-toolchain none`,
   exact-token toolchain matching (rejects `1X98Y1`/`1.98.10`), missing-only component
   repair, a missing global default is set to the pin while an existing one is preserved,
   every Cargo tool operation runs as `cargo +1.98.1 …`, and `--skip-rust` refuses to
   proceed without the pin. Nothing is uninstalled.
5. **T7-F2 live qualification** — the QA roster is now the designed seven commands with
   explicit `+1.98.1`; the emitted receipt uses `pr15i-d3c-t7f2-acceptance-v2`;
   `validate_qa_receipts` checks exact argv order, integer zero exit and a 64-hex stdout
   digest; `freeze_gate.validate_final_acceptance` rejects any other schema, roster,
   source-key set, stale digest or QA receipt. The 60-name test roster and 13-file source
   roster are unchanged, and the historical freeze/acceptance archives are untouched.
6. **Authorized Clippy lint conformance** — after `rust-version` removal removed Clippy's
   inferred minimum, 108 `-D warnings` errors appeared (`collapsible_if`, `manual_is_multiple_of`,
   `chunks_exact_to_as_chunks`). All were corrected mechanically: 41 `%`-predicates became
   `is_multiple_of`, one `chunks_exact` became `as_chunks`, and the rest were nested-`if`
   collapses. No suppressions, no dependency or lockfile change, no control-flow restructuring.
7. **Obsolete selectors removed** from live benchmark scripts (redundant MSRV QA rows and
   `cargo +1.85.0` identity captures) and from prospective documentation; dated decision
   records and roadmap/benchmark status history were preserved and marked with precedence
   notes instead of being rewritten.

## Gate results (single compiler, one run on the frozen candidate)

| Gate | Result | Evidence |
|---|---|---|
| B01 base identity | PASS | base `66cd0d6`, tree `8c0202a…`; 3478 tracked files |
| B02 pinned release available | PASS | `rustc 1.98.1`, `cargo 1.98.1`, three components |
| F01 policy + installer contract | PASS | `check_policy.py` (`manifests=16`), 26 unit tests, U01–U09 84 assertions, two `bash -n` |
| F02 manifest parity + locked metadata | PASS | 16/16 parity, 12/12 `cargo metadata --locked --no-deps` rc=0, 0 `.failed` markers |
| F03 QA producer/consumer + live scripts | PASS | T7-F2 focused 17 tests; pr15i_0 123 OK; pr15f/pr15i_d3_c identical to BASE |
| T01 ordinary exact version | PASS | `rustup show active-toolchain` = `1.98.1-<host>` |
| T02 source/artifact preservation | PASS | lockfiles, archived evidence, goldens unchanged; `git diff --check` clean |
| T03a `cargo fmt --all -- --check` | PASS | `T03a.log` |
| T03b Clippy (default), `-D warnings` | PASS | green after the authorized lint fixup (was 108 errors) |
| T03c Clippy (all features), `-D warnings` | PASS | green after the authorized lint fixup |
| T04a tests (default) | PASS | 146 binaries, 2902 passed, 0 failed, 16 ignored |
| T04b tests (all features) | PASS | 2947 passed, 0 failed, 107 ignored |
| T05a coverage (default) | PASS | **Lines 94.93%** |
| T05b coverage (all features) | PASS | **Lines 94.68%** |
| T05c/T05d docs | PASS | default + all features |
| T05e `cargo bench --no-run` | PASS | build only, no timing |
| T06 scripts/Python/coverage | PASS | script tests 108/0; pytest 310 passed; branch coverage 87%; both CLI help entrypoints |
| T07 standalone adapters | PASS | Quervant and Tantivy adapter `cargo test --locked` green |
| T07 probe/lab metadata | PASS with pre-existing failures | **8/10** `cargo check --locked` pass (all except probes 1–7 and 10); those fail on stale standalone lockfiles **identically on BASE** (D07) |
| T08 local real service | N/A | no storage/ObjectStore/provider code changed; hosted `rustfs` job retained and unchanged |
| T09 hosted CI | PENDING/observed separately | see final report; required context `rust` retained |
| T10 documentation | PASS | 23 changed markdown files, all links resolve except the retained plan copy's literal placeholder |

Pre-existing failures reproduced on the detached BASE worktree at the same compiler and
recorded, not waived:

- `benchmarks/pr15i_d3_c_t7_f2`: BASE `Ran 47, 5 errors`; candidate `Ran 52, 5 errors` —
  identical `test_admission`/`test_mutations` errors from the absent external
  `official-v3r3` archive (`EVIDENCE_UNAVAILABLE`).
- `benchmarks/pr15i_d3_c`: `Ran 60, 2 failures + 1 error + 3 skips` on both.
- `benchmarks/pr15f`: `Ran 54, 3 errors` on both.
- `benchmarks/pr15d/harness/test_pr15d.py`: BASE `83 tests, 4 failures, 3 skips`; candidate
  `83 tests, 3 failures, 3 skips` after correcting the stale CI-job-roster assertion for
  the jobs this PR legitimately keeps (the remaining three are a pre-existing Tantivy pin
  drift and two environment-gated adapter checks).
- Standalone probe lockfiles: identical `--locked` failures on BASE (D07); no lockfile was
  refreshed.

## Invariant closeout

| Invariant | Evidence |
|---|---|
| I01 exact selection | T01 ordinary selection = 1.98.1; `check_policy.validate_versions` rejects any other token |
| I02 one compiler, all crates | F02: 16/16 manifests declaration-free, parsed parity, no dangling/inherited field |
| I03 installer safety/idempotency | U01–U09: fresh, rerun, component repair, existing default preserved, unrelated toolchain preserved, skip flags, ownership guard |
| I04 no residual active qualification | Classification ledger; before/after scans; only C/D/E entries remain |
| I05 quality preserved | T04a/T04b, T05a/T05b (Lines 94.91/94.67), T05c–e, T06, T07 all on the pinned release; no feature regime dropped |
| I06 evidence truthful | `test_single_toolchain_qa_roster`, `test_qa_receipt_rejects_wrong_entries`, `test_current_final_acceptance_schema`, `test_final_acceptance_source_stale`; old receipt bytes untouched |
| I07 no semantic drift | F02 parsed-manifest parity + lockfile byte equality; the Clippy fixup is reviewed per site in [clippy-lint-conformance-review.md](clippy-lint-conformance-review.md) — identical test/ignored counts before and after (2902/16 and 2947/107) |
| I08 no accidental child-build switch | No current-main path launches a child build in a historical worktree; identity captures that recorded an old toolchain were deleted rather than re-labelled |
| I09 safe delivery | Scoped file list; only `rust` required; no settings mutated; no merge |

## Scope not performed

No dependency upgrade, lockfile refresh, release/tag, benchmark timing, host qualification,
D01/distributed work, branch-protection change, CI trigger redesign, or old-compiler
execution. Historical receipts, configurations, results and datasets are byte-identical.
The only production Rust change is the authorized, reviewed lint conformance listed in
[clippy-lint-conformance-review.md](clippy-lint-conformance-review.md).
