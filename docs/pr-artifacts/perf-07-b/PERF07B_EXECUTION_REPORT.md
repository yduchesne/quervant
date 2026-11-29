# PERF-07-B execution report

## Scope and status

| Item | Value |
| --- | --- |
| Plan | `PERF07B_DETAILED_IMPLEMENTATION_PLAN.md` (revision A1), SHA-256 `4b4954e9014489f79cc92293cff44122b37e583e6d522824d3734feb8c6f0ea9` |
| Superseded original plan | SHA-256 `a61bc6fcc63e378079ff0b3c3a7aa56059304f4b5cf793acdd7a20485bb76eac` |
| Branch | `dev/perf-07-b` |
| `A_REVIEWED` | `f7437954c87e070ffc5df15bbc4d80c826ace3e7` |
| `A_MERGED_HEAD` | `f229742ecbcf1799895df3026820bd17893da226` |
| `A_MERGE` / `BASE_B` | `8a89fc6d1bca88941967ddc9b29d686b64a0a97a` (tree `20bb3f91f21ebde47a84378530f60db3eaecafee`) |
| `RED` | `5a625c8ae23b903921999198d6942d48a5e152c8` |
| `R01_BODY_SHA256` | `64aa93f8dfbf813d53caa5726e8b811e433ea769df429193cd5856452e93f5ea` (unchanged RED→TESTED) |
| `TESTED` | `25649c49b7be45cf47129230d1396409fa7ecd00` (tree `f61d372801af995d304ae9faf54779f37877c09f`) |
| `DOCS_FINAL` | see the terminal receipt (`TESTED..H` is documentation/evidence only) |
| Disposition | `PERF07_B_ACCEPTANCE_PASS_REVIEW_PENDING` if hosted CI passes; otherwise `PERF07_B_LOCAL_ACCEPTANCE_PASS_CI_PENDING` |

No PERF-07-B Rust implementation was executed by the plan author; every receipt
below is from this coding agent's own runs.

## Admission (G0)

The original plan's Appendix A stopped at exit 3: a single inter-item LF removed
in `crates/quervant-core/src/search/unified.rs` outside the five admitted A-F1
bodies, and the prescribed `--lib segment::postings::` filter selected zero tests.
Revision A1 corrects both. The revised Appendix A (SHA-256
`3c1a60577176562436ef9517044cf6a5a147348310071876fcd8cc0883cbe3a5`) returns
**exit 0 / `status: PASS`** with exactly one `admission_amendments_applied`
receipt (`rule: A1-01`, `removed_bytes: 1`, `source_modified: false`) against
`BASE_B`; all 23 authoring anchors and the roadmap B scope match.
Evidence: `evidence/source-admission.json`.

Still-valid baseline receipts from the original attempt were adopted under
A1-03.4 (identical argv, `BASE_B`/tree, clean tracked source, exit 0, raw SHA and
length matching the original manifest): `base-lib-list`, `base-c2-list`,
`base-rustfs-list`, `base-perf07a`, `base-c2-physical`. The former zero-selection
`--lib segment::postings::` receipt is retained as `NOT_EXECUTED /
VACUOUS_FILTER`, never as passing evidence.

The corrected `--lib segment::tests::` command was executed once
(`base1-segment-tests`). It reports **85 selected** because libtest filters by
substring and also matches `storage::segment::tests::segment_id_validates` and
`storage::segment::tests::static_store_describes_and_reports_missing`. The exact
prefix subset is **83 names, bytewise equal to Appendix D**, and all 83 executed
and passed. §13.2 requires preserving the prefix/substring distinction, so the
set requirement is satisfied and the count deviation is recorded explicitly
(`A1-R1`) rather than silently restated as 83.

## Correctness preparation (G1)

Twelve-item worksheet answers, with symbols:

1. A checksum proves container bytes, not positional semantics: the decoder is
   lazy per term (`PostingStreams` + `read_one_body_with`). The R14 wrong
   block-position-offset row shows a checksum-valid payload whose position
   directory entry disagrees with the stream, failing only during traversal.
2. Terminal exhaustion is `PostingsReader::finish(detail)`, reached when
   `docs_read == posting_doc_count`; the last `Some` never runs it, so it proves
   nothing about trailing bytes or frequency totals.
3. R05's `Err(InvalidVarint{position delta}) → Some(1,1) → Some(2,1) → None`
   sequence is produced by `read_one_with` setting `validation_clean = false`
   before the body and never restoring it after `Err`; the later `Ok(None)` is
   therefore ineligible.
4. Omitted: the occurrence loop, the split block-start `pos_byte_offset`
   comparison and the split/compact `positions.is_empty()` check. Occurrences
   remain bounded by `limits.check_alloc::<Occurrence>(freq)`.
5. Owner scope (exact `Arc<Vec<u8>>`, full `SegmentLimits`, doc count, feature
   interpretation) plus `(offset, length, doc_freq)` identity prevents reuse
   across incompatible bytes/limits without rehashing positions.
6. Raw constructors have no owner; legacy positional payloads interleave
   positions with document/frequency records; doc-only payloads have nothing to
   omit, so none may retain or consume a proof.
7. `C = element_bytes::<Option<PostingsValidationKey>>(64) = 2048` bytes;
   `parser_allowance`/`measured_charge` already include
   `size_of::<VerifiedSegmentState>()`, so the inline cache/mutex is free.
8. `try_lock` `WouldBlock`/`Poisoned` return a miss: no error, no wait, no poll.
   A poisoned ready reservation stays owned by the state until final drop.
9. The choice is frozen once in `into_doc_freq`. A proof published before
   conversion may be used; one published after is never picked up; a cursor with
   any prior error or unwind is permanently ordinary.
10. A valid proof describes immutable bytes, so a later query error does not
    revoke it; a failed or resumed cursor may never publish because its own
    `validation_clean` is false.
11. Document/frequency consumers (`compute_stats`, BM25 priming) convert via
    `into_doc_freq`; full/phrase consumers use `next`/`next_with`/`advance` and
    always decode occurrences. Masked-statistics priming legitimately populates
    proofs, which P01 relies on.
12. Each B-I invariant maps to the tests in the contract document's invariant
    table; each high-risk invariant has a rejecting test (cross-owner: R07/R10;
    error→EOF: R05; extra positional read: R01/R02; early prevalidation: Q04
    Early-cap; unbounded retention: R10).

`RED` `5a625c8` produced exactly one selected failing test, exit 101, with
`PERF07B R01 warm positional reads must be zero` → `left: 1290, right: 0`, after
all literal semantic assertions passed (`evidence/commands/red-02.*`).

## Implementation summary

* Owner: `VerifiedSegmentState.postings_validation: PostingsValidationCache`
  (single `Mutex<Empty|Ready{slots:64,next,reservation}|Unavailable>`), allocated
  only on first publication, charged through `MetadataMeter`, released with the
  last owner handle. Measured `C = 2048` bytes, actual capacity 64.
* Key: `(offset, length, doc_freq)` relative to the owner's POSTINGS body.
* Binding: created only at the tail of the checked `postings_for_entry`, only
  when an optional access account exists and the constructed cursor is a
  positional split/compact payload.
* Conversion: one `try_lock` lookup in `into_doc_freq`, frozen as
  `DecodeDetail::CertifiedDocFreq`; never re-evaluated per posting.
* Publication: `read_one_with` clean-history wrapper; requires
  `prior_clean && !was_finished && finished && Ok(None) && detail != Certified`.
* Three omissions only, all guarded by the private certified detail.
* Fallbacks: miss, eviction, refusal (sticky `Unavailable`), contention, poison,
  legacy, doc-only, raw constructor and Missing access account all validate in
  full with no new error.

Mechanical adaptations applied under D11: `rustfmt` line wrapping;
`FaultPoint` variants renamed to `TableAllocate`/`TableFinalize`/`ReadBody` to
satisfy `clippy::enum_variant_names`; `while let` rewriting for
`clippy::while_let_loop`; `#[rustfmt::skip]` on the frozen R01 witness so its
bytes stay identical to `RED` while `cargo fmt --check` still passes.

## Acceptance results (all on `TESTED` `25649c4`)

| Group | Result |
| --- | --- |
| R01 | 1290 → 0 after literal semantic checks |
| R02 | 36 rows / 180 traversals |
| R03 | 6 histories (5 + 1 control) |
| R04 | 7 histories (3 cold + 3 ready + 1 panic) |
| R05 | 2 real error-resume histories (11 positional attempts / 12 bytes) |
| R06 | 6 isolated conversion-timing histories |
| R07 | 8 identity rows |
| R08 | 6 refusal/capacity rows + `INJECTED_PANIC_BEFORE_TABLE_ALLOCATE`; table_bytes 2048, capacity 64, no deviation |
| R09 | 2 real owners, `B0 + C` accounting, release to exactly 0 |
| R10 | 65 terms / 64 slots, captured proof survives eviction |
| R11 | 2 workers, 1 admission, 1 key, 1 charge |
| R12 | 4 cases (contention empty/ready, poison, publication unwind) |
| R13 | 24 corruption rows (4 fixtures × 6 mutations) |
| R14 | 8 terminal/competing-fault rows (1280 positional reads before block mismatch) |
| R15 | 192 differential rows (64 cases × 3 families) |
| Q01 | 16 rows / 48 searches |
| Q02 | 15 searches (8 primaries, 6 recoveries, 1 control) |
| Q03 | P=96 measured, 97 pairs, 200 searches |
| Q04 | 15 primaries, 6 controls, 22 searches |
| P01 | 24 primaries / 24 recoveries / 48 evaluator calls |
| I01 | 10 combinations / 40 searches / 400 per-hit / 20 pairs (real FsDirectory) |
| I02 | 8 walks / 32 page calls / 320 per-hit + stale-cursor rejection (real FsDirectory) |
| RF01 | real pinned RustFS, 28 requests / 14 pairs / 242 per-hit, provider requests 1 → 1 |

Inventory: lib 1234 → 1254 (+20 = 15 R + 4 Q + 1 P, no removals), broad `c2_`
58 → 63, `perf07a_` 15, `c3_` 26, `perf06_c2_physical` 14 → 16, `pr15g_b_rustfs`
2 → 3 (all ignored, all executed against the real service), `segment::tests::`
exact-prefix set still exactly Appendix D's 83 names.

## Local QA (`TESTED` `25649c4`)

| ID | Command | Result |
| --- | --- | --- |
| QA01/02 | `cargo +{1.98.1,1.85.0} fmt --all -- --check` | PASS (0) |
| QA03/04 | `cargo +1.98.1 clippy --workspace --all-targets [--all-features] -- -D warnings` | PASS (0) |
| QA05/06 | same on `+1.85.0` | PASS (0) |
| QA07 | `cargo +1.98.1 test --workspace --all-targets` | PASS (0) |
| QA08 | `... --all-features` | PASS (0) |
| QA09 | `cargo +1.85.0 test --workspace --all-targets` | PASS (0) |
| QA10 | `... --all-features` | PASS (0) |
| QA11 | `llvm-cov --workspace --all-targets --fail-under-lines 85` | PASS, **93.84 % lines** (82 903 / 5 104 missed) |
| QA12 | `... --all-features ...` | PASS, **93.46 % lines** (84 413 / 5 518 missed) |
| QA13/14 | `cargo doc --workspace [--all-features] --no-deps` | PASS (0) |
| QA15 | `cargo bench --workspace --no-run` | PASS (0) |
| QA16 | adapter contract test | PASS, 6 passed |
| QA17 | `bash benchmarks/scripts/test-scripts.sh` | PASS, 108 passed / 0 failed |

All 17 receipts are in `evidence/commands/t2-qa-*.json` with lossless Base64 raw
logs in `t2-qa-*.raw.b64` (`evidence/RAW-B64-MANIFEST.txt` records each decoded
SHA-256 and length, so committed evidence bytes stay exact). Earlier `qa-*` and
`t2-*` superseded attempts are retained in the working evidence directory and are
explicitly superseded by the `t2-` set on `TESTED`.

## Real storage topology

Pinned image `rustfs/rustfs@sha256:1803faef57627e2d9c2e7d89d655d712ddded5389040054987163043fecb6a3c`
(Podman 4.9.3), container `perf07b-rustfs`, host `127.0.0.1:19007` → container
`9000`, `/health` returned 200 on the first probe, task-unique bucket names,
`quervanttest`/`quervantsecret`. `t2-rf-01` ran the whole `pr15g_b_rustfs`
target (3 bodies) and `t2-rf-02` the retained `perf06_b1_rustfs` body; both
exit 0. The container was removed after evidence capture. See
`evidence/rustfs-topology.txt`.

## Rule ledger

| Rule | Observation |
| --- | --- |
| D01 | merged #135 resolved; ancestry verified |
| A1-01 | revised checker PASS with exactly the recorded separator receipt |
| A1-02 | corrected codec command executed; 83-name set verified; 85 selected (2 documented substring collisions, `A1-R1`) |
| A1-03 | original evidence preserved; new evidence dir; still-valid baseline receipts adopted explicitly |
| D11 | rustfmt, enum rename, `while let`, `#[rustfmt::skip]` on the frozen witness only |
| D12 | three implementation mistakes were corrected against the contract (fixture container lacked DICTIONARY/POSTINGS; R09 payload length argument; P01 block placement); no expected value was changed |
| D14 | TESTED moved twice (END marker, R01 freeze); full §13.4 re-run on the final `25649c4` |
| D08 | not triggered: actual capacity is exactly 64, so the certified-path gates closed on real admitted runs |

## Residual limits

First use, misses, refusals, contention, poison and all full/phrase reads still
validate positions; a certified traversal still reads document/frequency pairs
and retains the current query intermediates; whole-segment remote materialization
is unchanged; the 64-entry FIFO is a fixed design bound, not a measured optimum;
concurrent first use may validate twice. **No performance claim is made**, and
PERF-07-I owns timing.

## Review priorities

1. Trust boundary: checked extent/count/owner attachment and no cross-owner reuse.
2. Publication: clean-history/terminal-EOF rule, especially R05's real
   error→successful-EOF history.
3. Semantics: exactly three omissions; unchanged error ordering and charges.
4. Retention: reserve-before-allocate, actual-capacity finalization, FIFO,
   contention/poison fallback, final-owner release.
5. Acceptance/evidence: literal oracles, real corruption rows, complete cursor
   and score comparisons, real storage bodies, immutable identities.
