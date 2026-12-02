# PERF-07-E decision register

One row per applied decision. The original execution rows below retain their
historical checkpoint meaning. The current review amendment follows the user's
instruction to review and implement corrections first, then hand full
verification to the coding agent with necessary small fixes authorized.

## F1 review amendment (2026-12-01; historical handoff)

The rows in this section retain the handoff's then-open gates. The coding
agent's subsequent qualification and the independent review closeout are
recorded below; these historical pending labels are not current dispositions.

| ID | Observed condition | Action and evidence | Remaining gate |
| --- | --- | --- | --- |
| F1-01 | Review of delivered `e19d53e` found mandatory assertion and topology gaps despite historical green runs. | Implemented the finite query, accounting, lifecycle, codec-owner and integration corrections in the existing bodies. No production-engine redesign or new test registration. | Corrected-source terminal qualification |
| F1-02 | Q05 and P01 needed complete mutable-writer equality after rejection/replay. | Widened only existing `#[cfg(test)]` `state_snapshot` and `WriterStateSnapshot` visibility to `pub(crate)`; fields stay private. | Focused cases passed; full regression pending |
| F1-03 | I01 captured source objects from a stale creator snapshot; RF01 reopened a populated g2 workspace. | Capture actual persisted g1/g2 objects and reread bytes; publish g2 through g1 before opening the absent g2 workspace; retain original PIT for complete response/token replay. | I01 focused pass; real RF01 execution pending |
| F1-04 | Execution report, inventory and roadmap contained contradictory checkpoint statuses. | Reconciled current tables; retained source-bound historical results with explicit provenance. Old CI/coverage is not promoted to corrected-source acceptance. | Coding-agent evidence and final status update |
| F1-05 | Reviewer environment initially had no Rust toolchain. | Obtained official Rust 1.85.0 components, verified their published SHA-256 values, and installed them only in task scratch. No checked-in toolchain, dependency or lock change. | Full two-toolchain QA remains assigned to the coding agent |
| F1-06 | Corrected source was ready for focused feedback. | Rust 1.85.0 formatting/parse and focused 27 library + I01 + I02 tests passed; Q04 measured P=14. Real-service target compiled without starting RustFS. | T01–T07, QA01–QA19, current-source coverage and hosted CI |

## Historical execution decisions

| ID | Trigger observed | Action taken | Evidence | Affected gates |
| --- | --- | --- | --- | --- |
| D01 | `git diff --name-only 540f24f3 origin/main -- . ':!docs/**'` returned no paths; `origin/main` = `d9982633058e30f7a9e8be0a4432e6fb408f69cf`, tree `804de447759adac0350ac763564e8564104cbe96`. Every difference against accepted D (`5624c039`) is under `docs/`. | Admitted `BASE_E` = `d998263…`, tree `804de447…`; proceeded from it. Did not require D's historical commit as an ancestor. | `git diff --name-only 5624c039 origin/main` = 69 paths, all `docs/**`; non-doc diff vs `540f24f3` empty. | G0 |
| D04 | The user checkout had a foreign untracked file (`docs/pr-artifacts/perf-06-b/evidence/f2-ci-status.txt`). | Created a separate task worktree `/home/yduchesne/Dev/Github/yduchesne/quervant-e` on branch `dev/perf-07-e` at `BASE_E`. The original checkout was left untouched (verified before/after `git status --short`). | Worktree log; original checkout still shows only that untracked file. | G0 |
| D05 | Not triggered: the F01 byte witness was acquired **before** any E production edit. | Temporary acquisition-only ignored test `perf07e_capture_default_baseline` added on unmodified `BASE_E`, run once, then removed with its `mod` declaration. | `crates/quervant-core/tests/fixtures/perf07e/README.md` (BASE_E, command, selection=1, hashes). | F01 |
| D03 | Not triggered: `dev/perf-07-e` did not exist (`git branch -a --list '*perf-07-e*'` empty). | Created it from `BASE_E`. | Branch log. | all |
| D06 | Adding `postings_detail` to `FieldDefinition`/`CodecField` required no foreign struct-literal edits inside `crates/quervant-core`; the compiler found none. | No mechanical default insertions were needed. | `cargo check`/`cargo test` on the workspace. | A01, F01 |
| D07 | All-default schema path | Canonical descriptor v1 and the historical required-feature family are emitted unchanged; the frozen pre-E segment/schema pair remains byte-identical. | F01. | F01/A01 |
| D08 | Reduced schema with zero terms/documents | Descriptor v2 plus required E plus required norms are emitted even with no postings; dictionary/postings are absent as a legal pair. | F06 no-term case. | F06/F07/M06 |
| D09 | Reduced detail on non-indexed / non-lexical fields | `SchemaError::InvalidPostingsDetail` after the pre-existing option/type validations. | A01 (8 + 18 rejections, `UselessField`/`ColumnarTypeUnsupported` precedence). | A01 |
| D10 | Positive scoring / phrase on a reduced field | Typed `UnsupportedPostingsDetail` from the shared validator after full compilation, before segment access, independent of term existence and Boolean shape. | A02. | A02/Q01-Q03 |
| D11 | Keyword `Phrase` | Preserved the earlier `UnsupportedOperator { "phrase_on_non_text_field" }` compilation error; E's validator runs only after successful compilation. | A02 records the same ordering; the public Q03 row is OPEN. | Q03 |
| D12 | Negative-only / NoScores / CountOnly membership | Membership is capability-checked as `Docs`; the executor uses generic scoreless membership with a dedicated document-only leaf representation. | A02 negative/double-negative rows; F05 membership. Q01/Q02/Q04 rows are OPEN. | Q02/Q04 |
| D13 | Legacy markers named `DOC_ONLY` | Kept them frequency-bearing; only markers 8/9/10 are document-only, and only inside the E family. | F02 decodes the literal marker-6 payload `[6,1,2,4,2,2,0,0,2,3,1]` as real frequencies `(0,3),(2,1)`. F05 now contains the **actual** forged-adaptive control: a one-byte forged extent selecting relative payload byte 6 of `[5,1,1,1,1,5,8,1,0,1,0,0,5]` (the real absolute document id 8) in a verified ADAPTIVE_POSTINGS owner; both `postings_for_entry` and `doc_ids_for_entry` return exactly `Corrupt { context: "adaptive postings", detail: "invalid occurrence marker" }`, the dictionary entry is unchanged, and the original entry still decodes doc 8. | F02/F05/I02 |
| D14 | Corrupt/limit/terminal document-only traversal | Exact first error, cleared cached id, permanent latch; cancellation remains first and resumable. | F04 `assert_facade_latch` runs the **same public `DocIdPostingsReader`**: it asserts the accepted prefix, the exact first error through `next` and through `advance`, then `advance(old)` and `next()` both returning `cursor previously failed`, `next_with(AlwaysCancelled)` and `advance_with(old, AlwaysCancelled)` both returning `Cancelled`, and the latch again afterwards. F05 adds the real-segment late-corruption variant through `SegmentReader::doc_ids`. The former healthy-facade/private-decoder sequence was removed. | F04/F05 |
| D15 | Optional B certificate cache | `Docs` never looks up, publishes or allocates a certificate; `DocsAndFreqs` stays ineligible. No B internals changed and no B witness edited. | Production review; F08 quantitative rows are OPEN. | F08 |
| D16 | Fixture/setup mistakes during test construction (wrong header offset, wrong varint width, wrong default-detail offset, wrong slice index) | Corrected only the test setup to the prescribed literal/API; no expected result, count or error detail was changed. One prescribed detail string was re-read from the plan (`document-only postings` is the encoder/decoder context; the plan fixes only the `empty term postings` text). | Iterations recorded in the session; the final oracles are the plan's literals. | F01-F07 |
| D17 | Broad `--lib perf07e_` filter | Verified the selected count each run (11 selected/11 passed at the time of this freeze). | Command output in the execution report. | T01 (BLOCKED anyway) |
| D18 | Remote mutation-free compaction publication | Not exercised: RF01 is OPEN, so no tombstone topology was needed. Per plan, no remote publication change was made. | n/a | RF01 |
| D19 | Same field changed across segments / reopen | Rejected in the prescribed admission order (segment feature vs reference, then schema vs manifest); no capability choice, migration or STORED reanalysis. | F06/F07; M04/M05 rows are OPEN. | M04/M05 |
| D20/D21 | Pinned RustFS service | **Not attempted.** The real-service session is only meaningful once RF01 exists; running the terminal service group with a missing body would be a false gate. | n/a - classified as an open item, not a service failure. | G6 |
| D23 | Mandatory bodies known unfinished (16 library + 3 integration) | Did **not** start a comprehensive campaign. Finished the independently safe implementation and 11 bodies, ran the focused checks and the workspace suite, and recorded the rows as OPEN. No green subset is treated as acceptance. | This register + acceptance inventory. | G4/G5/G6 |
| D29 | **CLOSED by the repair amendment §6.1/C10.** The `document-only postings` context was already the specified common context, and the blocked-header field order is now implemented as wire-order reads plus the fixed semantic validation order (canonical count, per-term maximum, segment count, flags, reserved, block_docs, block count, geometry, extent, minimum stream length). No agent choice remains and no confirmation is requested. | Implemented exactly as §6.1 specifies; F04 PF01–PF11 pin every paired-fault precedence row. | F04 focused pass. | F04 |
| D31 / C15 | The work period ended while mandatory bodies remained unfinished | This was an **interrupted work period, not a design blocker and not waived acceptance work**. Recorded the precise remaining delta (F06 subrows, W01 full corpus, F08, Q01–Q08, M01–M06 incl. M06-PD, P01, I01/I02/RF01), committed checkpoint `0aa94cd`, kept `PERF07_E_BLOCKED`, and did not invent oracles, waive rows, or start F–I. | This register, `acceptance-inventory.md` §2/§3, and the report's remaining-delta table. | G4–G7 |

## Authorized exceptions

None. No repository policy, workflow, dependency, lockfile or toolchain change was
made; no coverage floor, feature flag or test was relaxed.

## F1 verification decisions (2026-12-01)

| ID | Trigger | Action | Evidence | Gates |
| --- | --- | --- | --- | --- |
| D01 | The existing `dev/perf-07-e` worktree was clean and the remote branch fast-forwarded from `e19d53e` to `FIX_E_F1`; PR #140 was open, draft, unmerged with the same branch/base | Pulled with `--ff-only`, recorded `START_F1 = ca04b2d5…`, reconciled prior receipts and continued without creating a branch or PR | `git pull --ff-only` output, head/tree, PR JSON | Preflight |
| D14 | The original F1 delivery after `TESTED_F1 = ca04b2d5…` changed only the verification report, evidence directory and inventory/decision/execution records; it did not update the roadmap subsection | Preserved `TESTED_F1`. Independent review verified all 11 changed paths through `408b551e…` are under `docs/pr-artifacts/perf-07-e/`, and every top-level tracked tree/blob except `docs` is identical. The roadmap is corrected now under F1-R2. | Full changed-file list and Git tree comparison from `ca04b2d5…` through `408b551e…` | Delivery; local source qualification retained |
| D17 | Required hosted checks are associated with each delivery head | Prior documentation head `e17941a0…` passed run `46797733790`; the later reporting-head run and final correction-delivery CI are observed separately, without a duplicate trigger or a source rerun | Run/head relationship in the F1 verification report and current PR description | Final reporting-delivery CI pending |
| — | No D05/D06/D07/D13 small fix was needed: focused audit, 27 bodies, I01/I02 and the RF01 construction session passed on unchanged `FIX_E_F1` | n/a | Focused receipts in the F1 report §3 | T/QA |

## Independent F1 review closeout (2026-12-01)

**Current disposition: `PERF07_E_F1_REVIEW_PASS_CI_PENDING`.** Qualified source
`ca04b2d5f5348f2ce99f66cefcecac04bae35d03` and its complete local evidence passed
independent review. The following repairs change reporting only. Final delivery
CI is a separate pending gate; PR #140 is unmerged and no PR-state change is
part of these corrections.

| ID | Finding | Correction and evidence | Verification effect |
| --- | --- | --- | --- |
| F1-R1 | The F1 summaries read llvm-cov Regions as Lines, Functions as branches, and Lines as functions | Corrected current Lines to **94.19% default / 93.84% all-features**, Regions to 94.50% / 94.23%, Functions to 88.80% / 88.63%; branches were not measured. Evidence: `f1-verification-evidence/f1-raw-logs.tar.gz`, members `QA11.DAM0N5.log` and `QA12.0j3O89.log`, using their named header columns and TOTAL rows. | Both existing Lines results exceed 85%. No source/input/log changes and no new measurements or local reruns. Historical reported figures remain explicitly historical. |
| F1-R2 | Current inventory/execution headers and gate tables still said verification was unrun; the roadmap remained stale, while V13 and D14 claimed reconciliation | Updated the actual current status sections, roadmap E subsection and F1 report; corrected D14's original path claim. Source/receipt review passed, with final reporting-delivery CI separately pending. Evidence: full `ca04b2d5…` to `408b551e…` changed-file/tree comparison and the unchanged F1 archive; exact qualification receipts are indexed in the F1 report. | Reporting-only correction closes V13. All 27+3 bodies, tests, fixtures, code, configuration and archived logs stay unchanged; qualified local receipts remain valid without reruns. |
