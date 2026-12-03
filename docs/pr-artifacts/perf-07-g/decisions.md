# PERF-07-G — decisions

## Reviewer-fix verification decisions

Decisions exercised while verifying R01–R07 (D00, D01, D02, D05, D13, D14, D17,
D19, D21, D22, plus the verified-absent rows) are recorded in
[review-fix-decisions.md](review-fix-decisions.md). They do not alter any earlier
decision or the preserved historical evidence.

## Historical decisions and review amendments

The table records decisions reported for historical `TESTED_G`
`a5a58deadc03b09e9965b6627bbcc389101b85cd` and its first attempt. It does not
authorize a new design or establish current-fix verification. The reviewer
amendments identify unsupported claims and deviations explicitly; historical raw
receipts, including `READY_G.md`, remain unchanged inside the archive.

| ID | Trigger observed | Category | Action taken | Evidence | Gates affected |
|---|---|---|---|---|---|
| D00 | Historical checkpoints and claimed `READY_G` | Historical AUTO-RESOLVE report; readiness partly UNVERIFIED | The archive preserves the claimed readiness record, but preterminal G focused/diagnostic receipts are absent. Terminal PASS results cannot retrospectively prove focused readiness | `perf07g-evidence/READY_G.md`; terminal receipts at historical source only | all |
| D01 | PERF-07-F already merged into main through merge commit `3f0fa2d` | AUTO-RESOLVE (not exercised as a stacked start) | Started G from that main commit and recorded how F inclusion was established: `dev/perf-07-f` is an ancestor of `BASE_G` and `git diff dev/perf-07-f HEAD` is empty, with both trees equal to `0c9f86b1` | `READY_G.md`, `git diff --name-status` | P0 |
| D04 | The user's checkout carried an unrelated untracked artifact (`docs/pr-artifacts/perf-06-b/evidence/f2-ci-status.txt`) | AUTO-RESOLVE | Preserved it untouched and created an isolated worktree from `BASE_G` (`dev/perf-07-g-wt`); nothing was stashed, reset, cleaned or deleted | `git worktree list`, preserved file still present | P0 |
| D05 | Reported compiler/lint/format corrections, including a new helper-level `#[allow(clippy::too_many_arguments)]` | Historical deviation for the suppression | D05 explicitly forbids suppressing warnings. The helper attribute was not an authorized mechanical fix; reviewer fix R06 removes that exception while preserving the expectations | Historical QA01–QA06 PASS does not authorize the suppression; current verification pending | QA01–QA06 |
| D06 | Reported early S02/S06/S03 harness failures and repairs | UNVERIFIED historical diagnosis | The claimed incremental failures/reruns have no retained raw receipts. Do not reconstruct them or present later terminal group output as those earlier executions | No retained focused receipt; historical terminal groups remain separately attributable | S01–S06 |
| D09 | At `C` the real table allocation was admitted (`Ready`, occupancy 1, capacity 64, charge = C) | AUTO-RESOLVE (positive branch, refusal branch not triggered) | Asserted the real `Ready` state, retained charge and an admitted jump; the `C_EXACT_CAPACITY_REFUSAL` branch remains implemented and would have recorded `actual_capacity=unobserved` | S04 history 7 | S04 |
| D11 | Reported test transcription corrections against plan literals | Historical AUTO-RESOLVE report; focused history UNVERIFIED | Later terminal logs establish results of the historical test bodies, not the unretained diagnosis/repair sequence. R01 separately corrects the missing immediate C02 recoveries | Historical terminal S03/C02 group log; no retained earlier focused receipt | S03, C02 |
| D14 | The six malformed owners failed exactly as prescribed during ordinary traversal | AUTO-RESOLVE | Preserved each exact typed failure and the absence of publication, and recovered with the specified valid owner; corruption was never treated as an empty list and geometry alone never certified | S05 receipts | S05 |
| D16 | Historical contention row used the 5 s `recv_timeout` worker pattern | Historical partial schedule | The lock was released before join, but the contended cursor was not retained for the required seek after release. R03 adds that exact same-cursor schedule; current verification pending | Historical S04 group PASS does not close the missing schedule | S04 |
| D19 | Disk reached 42% during the campaign and never reached 60% | AUTO-RESOLVE (no cleanup needed) | No generated output was removed; the owned target directory was preserved for the sequential gates | `DISK` receipt | DISK |
| D21 | Historical artifact import through `fe08dd0548d2323670360aeb1f03802858a49a29` | Documentation-only equivalence; final-check history UNVERIFIED | The full path delta is documentation/evidence only and mode-only plan/runner changes preserve contents. The claimed final post-import diff receipts are absent; historical DOC01 covers only `BASE_G..TESTED_G`. Fresh final checks remain pending | Implementation record §7; historical DOC01 argv | DOC01 |
| D23 | Hosted CI unobserved, F predecessor already merged | Historical completion claim superseded by review | The 24 historical command gates passed, but missing prescribed assertions prevent carrying the old complete disposition forward. Current status is reviewer fixes implemented, verification pending; no CI polling or merge | README; reviewer-fixes.md | — |
| D24 | Work remained lengthy (576-row family matrix, 18 proof histories, two full coverage regimes) | AUTO-RESOLVE | Continued the prescribed work under the unlimited-task-budget instruction; no scope reduction and no budget request | checklist rows, gate receipts | all |
| **G-specific: plan-copy whitespace** | First-attempt DOC01 exit 2 on seven plan-copy whitespace findings | Documentation-only repair; unnecessary verification deviation | Whitespace normalization preserved plan content, but restarting the complete unchanged campaign contradicted §12.2/D21. Preserve both attempts; future documentation-only corrections perform equivalence and documentation checks without restarting code/coverage/service QA | `terminal-001-failed-attempt/DOC01/`; historical `terminal-002/`; unchanged `READY_G.md` | DOC01; unnecessary rerun of other historical gates |

## Limits on the historical decision record

- The original report said **D02, D03, D08, D10, D12, D13, D15, D17, D18,
  D20, D22, D25** did not trigger. That statement is not evidence that every
  prescribed fallback/recovery assertion existed. Reviewer findings R01–R06
  identify the concrete missing work and the unauthorized lint suppression.
- The two deliberate panic injections inside S04 (poison) and S06 (unwind) are
  *expected* caught panics produced by the repository's existing test-only fault
  guards; their messages appear in the receipts by design and are asserted.
- Reviewer fixes R01–R07 are tracked in [reviewer-fixes.md](reviewer-fixes.md)
  and [correction-checklist.tsv](correction-checklist.tsv). Their implementation
  state is separate from focused/terminal verification; no historical receipt is
  relabeled as a result for the changed test source.
- Successful checkpoints remain record-and-continue points. Missing prescribed
  implementation remains work to complete, not an effort-based blocker. Unknown
  cases still follow the scoped stop rule in the approved plan.
