# PERF-07-F — decision register

## Current disposition

**SOURCE_IMPLEMENTED_VERIFICATION_PENDING.** The current reconciliation is D27
below. Earlier rows are historical events and claims; their PASS/completion/CI
language does not qualify the repaired source or supersede the current ledgers.
The exact original register is preserved in [history](history/README.md).

## Historical entries as published before the current repair

| ID | Trigger | Action taken |
|---|---|---|
| D00 | Successful checkpoints | Recorded and continued automatically; no approval stops. |
| D01 | Post-E base is the E merge commit rather than the historical E SHA | Used `91359db` (tree `ad4e2eb…`) as the actual post-E base. |
| D03 | Unrelated dirty file `docs/pr-artifacts/perf-06-b/evidence/f2-ci-status.txt` | Left untouched; created no destructive worktree reset. |
| D04 | Needed private-state inspection from sibling test modules | Added crate-private production accessors (`contains_completed_extent`, `is_certified_for_streaming`, `ready_key_identity`, `prepared_doc_freq_for_streaming`) and one `cfg(test)` support module (`search/perf07f_support.rs`). No public API change. |
| D05 | Requests outside the Section 2.2 admission table | Kept the specified existing path; Q01 asserts the fallback. |
| D06 | Missing/cold/refused/evicted proof or `Ready` identity | Canonical materialized wrapper for that segment before any F decode. |
| D07 | Preliminary proof hit but final conversion misses | Dropped the cursor and used the canonical path (race is a normal refusal). |
| D08 | Probe observes an error/absent geometry | Admission miss only; the canonical checked opener reports its own typed error. |
| D09 | Primary decoder/work/leaf/N/M error after F starts | Returned the primary error; request-local provisional work discarded; ledger released by RAII. |
| D10 | Candidate error during a full provisional block | Kept the first error, suppressed later candidate work, completed the primary phase, ran the real binder, then returned the winner. |
| D11 | Final partial block at EOF | Held through the primary barrier and binder, processed last. |
| D12 | Binder error / impossible `None` | Binder error returned; impossible `None` mapped to `CorruptIndex { detail: "ready key identity disappeared during bounded execution" }`. |
| D13 | Compiler/lint/test defects | Fixed in scope; re-ran the focused checks. |
| D14 | Unfinished test/assertion items | Delivered the twelve frozen library bodies. |
| D17 | Toolchain availability | Both `+stable` 1.98.1 and `+1.85.0` are installed and used. |
| D22 | Docs-only corrections | Docs-only additions; no Rust rerun required by the plan for prose alone, but QA was run on the complete candidate. |
| D24 | No protected-boundary change was needed | None. |
| D14 | I01, RF01 and the literal §5.3/§5.5 rows were initially left unimplemented | Finished them: `tests/common/perf07f.rs`, `perf07f_i01...`, `perf07f_rf01...`, the strict entry/byte thresholds (including the `G_entry=300` variants), the `N != M` fixture, the dense peak and the PF01–PF08 paired-fault schedule plus the real candidate-byte refusal. |
| D04 | Private-state inspection from sibling test modules | Added `SegmentReader::open_with_test_access_budget`, `CandidateBudget::global_bytes` and `MixedWorkMeter::scanned_used` as `cfg(test)`-only accessors. No production behaviour or public API change. |
| D13 | Compile/lint defects in the new bodies | Fixed in scope (borrow lifetimes, `Copy` limits, `eq_op` constant assertions, unused bindings) and re-ran the focused checks. |
| D19 | Port selection for the pinned session | 19007 was free; used it consistently and recorded it in the session topology. |
| D20 | Pinned service startup | Healthy on the first probe in both sessions. |
| D21 | Container cleanup | `podman rm --force --volumes` by exact ID, then a responsive-runtime full-ID listing proving that exact ID is absent; `cleanup_failed=0`. |
| D22 | Docs/evidence updated after the terminal gates | The follow-up commit touches only Markdown under `docs/`; it is mapped to TESTED_F `30aa950`, not presented as a new tested source commit. |
| D14 | Three acceptance rows were reported as residual rather than completed: Q03 forced collision, R03 contention/poison and X04 measured parity | Completed all three under the existing design: test-only fingerprint-override and lock-hold/lock-poison seams, forced-collision identity comparison through the F path, B/B3 contention and poison histories with canonical-diagnosis assertions, and full bounded-vs-materialized cancellation parity at every ordinal. |
| D22 | Evidence updated after the terminal gates | The follow-up commit touches only Markdown under `docs/`; it is mapped to TESTED_F `7d6e563`, not presented as a new tested source commit. |
| D03 | An earlier docs-only `git add` accidentally staged an unrelated untracked file | Returned it to untracked and preserved its on-disk content. |
| D23 | CI pending after complete local work | Pushed `dev/perf-07-f` (PR #141) and reported the running head instead of waiting blindly; the run completed green. |
| D26 | All local, remote and hosted gates pass | Final status is `PERF07_F_COMPLETE_PENDING_REVIEW`. Source under test: TESTED_F `7d6e563` (tree `45c92c8`). Hosted Rust CI run `46965238481` on head `4512336` passed `rust` (24m34s), `msrv` (7m38s), `rustfs` (3m4s), `benchmark-adapter-contract` (1m33s) and `python-benchmark-framework` (2m49s). Remaining action is independent review and merge. |

## D27 — current source and evidence reconciliation

The remaining prescribed assertion and experiment corrections were implemented
within the existing bounded-execution design. They include genuine route/proof
selection, actual accounting and work witnesses, held prepared-input reuse,
independent complete response oracles, and same-owner recovery. Their current
focused and terminal outcomes must be recorded against the integrated source;
this entry claims no execution PASS.

The five old reports and all eleven old evidence files were archived exactly as of
`0a05d7ee4b2c0dd69577e2623a2ace898dafc66c`. Every extracted member was compared
byte-for-byte before removal of the old current-evidence copies. Checksums prove
preservation integrity; they do not repair missing qualification provenance.
Old coverage/service summaries and output excerpts remain historical unless
complete original receipts and equivalent input mappings are recovered.

Current README, report, 16-group checklist, command ledger, roadmap status and
architecture heading now distinguish implemented source from pending focused
and terminal verification. No historical SHA, percentage, hosted run or summary
is relabelled as a pass for the new repairs. No new CI polling, service execution,
coverage campaign or terminal QA was performed by this documentation operation.

## D28 — Reviewer fixes implemented and focused-tested

Source `4a2379c6c97c8a031e372b0734028fe026967236`, tree
`5e79789d204443f1e4c97f207dfcd4514b16ba2c`, passes all12 F bodies on
Rust1.85.0/default/serial and the production core library check. Qualified raw
receipts, the failed first attempt, its exact X03 setup-poll correction, and the
logger checks are preserved in `evidence/reviewer-focused-4a2379c.tar.gz`.
The source/design corrections are implemented; the new terminal QA, coverage,
real-Fs, RustFS, parallel/all-features and hosted-CI acceptance remain pending.
Successful verification checkpoints authorize continued execution; the separate
verification plan permits only its enumerated narrow repairs and stops unknown
semantic changes. These documentation/evidence changes do not modify tested Rust
or either runner.

## D29 — Stable-clippy type-complexity repair in the R03 peek witness

Trigger: the reviewer-delivered source (`af6b7fa` / `FIX_SOURCE` tree
`5e79789`) passes MSRV 1.85.0 clippy but fails **stable 1.98.1** clippy on
`perf07f_r03`'s `peek_activity` six-element tuple return type
(`clippy::type_complexity`), so QA03–QA06 all exited 101 on this environment.
Class: D06 (mechanically equivalent spelling in an allowed file).
Action: introduce `type PeekActivity = (...)` with the identical element types and
order in `crates/quervant-core/src/segment/reader.rs`; no value, assertion,
observation site, ordering or error changes.
Result: commit `5fbae28` (tree `86d084c`); all four clippy configurations clean and
the 12-body focused set still passes. Because a source file changed, the candidate
was refrozen and the **complete** T01–T06/QA01–QA19 campaign was rerun. The failed
first terminal attempt at `af6b7fa` is preserved as
`final-campaign-5fbae28.tar.gz:terminal-001/`.

## D30 — Two preserved nondeterministic observations, not waived

Two mandatory gates failed once and passed on repeat, in **pre-existing, non-F**
test infrastructure. Both failures are preserved; neither is reported as a pass on
the failing attempt.

1. `terminal-002/QA12` (all-features coverage, stable): exit 101 because the
   pre-existing `search::unified::phase4_tests::phase4_u14_cancellation_unwinds_cleanly`
   panicked at `segment/reader.rs:1152` with `injected STORED v2 certificate failure`.
   Mechanically, the pre-existing
   `segment::reader::…::initializer_panic_publishes_nothing_and_poison_fails_closed`
   body flips the **process-global** `stored_blocks::FAIL_STORED_BLOCKS_BUILD` flag
   for a window while any other concurrently scheduled test may build a STORED v2
   certificate; its `test_serial()` mutex is not taken by the rest of the suite.
   Classification: demonstrated nondeterministic isolation hazard, pre-existing.
   Evidence: 1 failure; `QA12-retry` PASS Lines 94.55%; and 0 failures in five
   baseline (`af6b7fa`) and four candidate repeats of the same coverage command.
2. `terminal-002/QA17` (repository script suite): exit 1 because the fake-`perf`
   fixture reported `fake perf run did not produce perf-report.txt`.
   Classification: environment/harness nondeterminism in a pre-existing benchmark
   fixture. Evidence: 1 failure; `QA17-retry-1` and `QA17-retry-2` PASS 108/0; the
   untouched `af6b7fa` baseline also passes 108/0 under the same installed
   `perf`/`heaptrack`.

Neither cause is attributable to the F delta: the F source is byte-identical across
the failing and passing runs of the same gate, the failing bodies are unchanged
predecessor tests, and the baseline reproduces neither. Repairing either would
change an unrelated test body or an existing test-only hook's cross-test semantics,
which §4/D13 do not authorize; the affected acceptance therefore stays reported as
nondeterministic and a decision is requested.

## D31 — Closeout disposition

Frozen candidate `5fbae2866bd6cc608b5ee023aed8eeca54c131ea` (tree
`86d084cdfa1979b043173de93af7b6551197b55e`). T01–T06 and the RF01 construction pass,
as do QA01–QA11 and QA13–QA19. QA12 and QA17 are reported as nondeterministic per
D30 rather than waived. Hosted CI was not polled.
Disposition: `VERIFICATION_INCOMPLETE` for QA12/QA17 only, with the smallest
requested decision being either (a) authorization to make the pre-existing
`FAIL_STORED_BLOCKS_BUILD` hook thread-scoped or RAII-restored, and to make the
fake-`perf` fixture robust, or (b) an explicit documented waiver for these two
pre-existing infrastructure nondeterminisms.

## D32 — QA12 thread-local fault scope and QA17 isolated fixture (targeted amendment)

Trigger: QA12's preserved failure named `phase4_u14…` panicking at
`segment/reader.rs:1152` on the process-global `FAIL_STORED_BLOCKS_BUILD` flag, and
QA17's preserved failure reported only `fake perf run did not produce
perf-report.txt` with no recoverable cause. Both were classified under D30 as
nondeterministic pre-existing infrastructure defects with a decision requested.

Decision applied: the user's targeted amendment authorized the two repairs.

- **QA12 (I12-1..I12-4).** `stored_blocks.rs` now holds a thread-local
  `Cell<bool>` read by `fail_stored_blocks_build()`, and a thread-bound
  `StoredBlocksBuildFaultGuard` (non-`Send`/`Sync` via `PhantomData<Rc<()>>`) whose
  `Drop` restores the exact previous value, so nesting and panic unwinding compose.
  The injection site keeps its position after the initialization mutex and recheck,
  with the same panic text. The existing initializer-poison test arms the guard
  inside its `catch_unwind` closure and keeps every same-owner assertion. New
  regression `stored_blocks_fault_scope_is_thread_local_and_restores` proves: a
  nested disabled scope reads through a real owner and restores the armed outer
  value; a worker thread reads successfully while the parent stays armed; the parent
  then observes the exact injected panic through the real reader path; and a fresh
  owner publishes after unwinding.
- **QA17 (I17-1..I17-4).** New `benchmarks/scripts/test-profile-pr07-fixture.sh`
  copies the real wrapper byte-for-byte into five independent case roots (verified
  with `cmp`) and drives each with strictly validating fake `cargo`/`perf`
  executables confined to one owned temporary directory. HF01–HF05 assert the
  wrapper exit, cargo/record/report invocation counts, executable/data/report state
  and the distinct `BUILD_REFUSED`, `RECORD_REFUSED`, `REPORT_REFUSED` and
  `EMPTY_REPORT` classifications, so an empty report can never be accepted as a
  capture. `A4-T10` calls the helper once, prints its full diagnostics on both
  outcomes, and keeps a single outer assertion. `profile-pr07.sh` is unchanged.

Candidate: `34fd3a664ae1fff704c92afd95226fab45bed6b4`, tree
`c91c8905ea14a66fde7438925224e310d504b384`. Targeted gates: QA01/QA02,
LINT-STABLE-CORE, LINT-MSRV-CORE, QA12 (Lines **94.25 %**, Regions 94.56 %,
Functions 89.04 %, zero failures) and QA17 (108/0 with all five fixture
diagnostics) all pass. Per the user's instruction no T01–T06, RF01, service,
separate workspace-test or default-coverage campaign was rerun; those results remain
historical evidence at `5fbae28`.

## D33 — Evidence corrections applied with this amendment

1. The historical `QA12-retry` row is corrected to **Lines 94.24 %, Regions
   94.55 %, Functions 89.04 %**; the earlier record wrongly printed "Lines 94.55 %".
   QA11's default-features Lines figure remains 94.56 %.
2. The historical clippy record is corrected: **all four** of QA03–QA06 failed on
   the first attempt with `clippy::type_complexity`, including both MSRV
   configurations; all four passed after the `PeekActivity` alias. The earlier
   "MSRV stayed clean" and "stopped at QA03" wording was wrong.
3. Checklist receipt links now name real archive members
   (`perf07f-campaign-tmp/terminal-002/T01/`, `T02/`, `T03/`, the nested
   `rustfs-terminal-…` and `rustfs-construction-…` session directories, and the new
   `perf07f-targeted-tmp/*` members). The nonexistent `terminal-002/R01`,
   `I01`, `EVIDENCE`, `T04` and `focused-001/T01` references are removed; the
   focused `B0/F-INVENTORY/F-SET/F-I01` receipts stay attributed to `af6b7fa`.
4. The claimed "five baseline / four candidate QA12 repeats" and the claimed
   baseline QA17 receipt were **not retained** as files, so they are marked
   unverified and excluded from acceptance support rather than reconstructed.
5. The historical archive has **no complete tool-version manifest**; that limitation
   is recorded. New tool provenance for this amendment is recorded in
   `evidence/targeted-qa12-qa17-34fd3a6-members.sha256` and the targeted QA12/QA17
   logs (stable `rustc 1.98.1 (48a229cea 2026-09-01)`, MSRV
   `rustc 1.85.0 (4d91de4e4 2025-02-17)`, `cargo-llvm-cov 0.9.1`, `git 2.43.0`,
   Bash 5.2.21, Python 3.12.3; `perf` and `heaptrack` both installed).

Disposition after these repairs: `QA12_QA17_REPAIRED_TARGETED_QA_VERIFIED_PENDING_CI`
for this user-scoped amendment only. Hosted CI remains unobserved and no merge is
authorized.

## D34 — QA12/QA17 narrowing fixes and evidence corrections (review round 2)

Trigger: review of the first targeted amendment found three omissions, all inside
the new test/helper rather than the repair design.

Applied:

1. **QA12 regression.** The three healthy-read cases now share one assertion helper
   that checks the exact returned physical doc ids `[0, 299]`, the logical keys
   `v000000`/`v000299` and an empty stored-field map in **every** case, including the
   fresh-owner recovery after unwinding. The previous version discarded `doc_id` in
   all three loops and skipped the empty-fields check in the fresh-owner case. The
   guard implementation is unchanged.
2. **QA17 fixture exactness.** The fake tools now compare the argument **count** and
   each element against fixed Bash arrays (`expected_cargo`, `expected_args`) instead
   of joined `$*` strings, so one argument carrying the whole command is rejected;
   the synthetic payloads and reports are compared with `cmp -s` against prescribed
   `printf` output instead of `$(cat …)`, so a missing or extra trailing newline is
   rejected; and both fakes accept only the explicit `HF01`–`HF05` whitelist,
   otherwise emitting `FIXTURE_CONTRACT_MISMATCH` and exit 84. `profile-pr07.sh` is
   unchanged. The two rejected-shape behaviours were demonstrated directly
   (argc 6 accepted / argc 1 rejected; extra- and missing-newline payloads rejected;
   exact bytes accepted).
3. **Evidence corrections.** The nonexistent `terminal-002/EVIDENCE` receipt is
   removed; the `I01`, `RF01` and `EVIDENCE` focused/terminal cells now name real
   archive members; `commands.tsv` QA11 Regions is corrected 94.78 % → **94.81 %**
   (its Lines 94.56 % was already right); the new amendment publishes an **original**
   `tool-versions.txt` capture instead of prose-only provenance; and every ledger
   receipt reference is mechanically checked against the archive manifests.

Source change invalidation (§6.4): the new frozen candidate is
`003d9a5477fa88dfd78d9f2e9bd8a6b0f45d09eb` (tree
`63cb180d85ec4287980472558aa7848c6bfc2eeb`). Only the affected groups were rerun:
F12-D/F12-A/F12-M/F12-U, F17-S-HELPER/F17-S-SUITE/F17-H/F17-B, QA01/QA02,
LINT-STABLE-CORE/LINT-MSRV-CORE, QA12 (Lines 94.24 %, Regions 94.56 %, Functions
89.04 %, zero failures) and QA17 (108/0 with HF01–HF05). No T01–T06, RF01, service,
separate workspace-test or default-coverage campaign was rerun; those remain
historical evidence at `5fbae28`. The previous targeted attempt at `34fd3a6` is
preserved as a superseded archive rather than deleted.
