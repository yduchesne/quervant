# PERF-07-G — decisions

Only exercised matrix decisions and actual deferred/hard-stop cases are listed.
No row was generalized to a neighbouring architectural change.

| ID | Trigger observed | Category | Action taken | Evidence | Gates affected |
|---|---|---|---|---|---|
| D00 | Successful checkpoints throughout P0–P5 and satisfied `READY_G` | AUTO-RESOLVE | Recorded the outcome and continued to the next prescribed step; no approval was requested | `READY_G.md` (archive root), gate receipts | all |
| D01 | PERF-07-F already merged into main through merge commit `3f0fa2d` | AUTO-RESOLVE (not exercised as a stacked start) | Started G from that main commit and recorded how F inclusion was established: `dev/perf-07-f` is an ancestor of `BASE_G` and `git diff dev/perf-07-f HEAD` is empty, with both trees equal to `0c9f86b1` | `READY_G.md`, `git diff --name-status` | P0 |
| D04 | The user's checkout carried an unrelated untracked artifact (`docs/pr-artifacts/perf-06-b/evidence/f2-ci-status.txt`) | AUTO-RESOLVE | Preserved it untouched and created an isolated worktree from `BASE_G` (`dev/perf-07-g-wt`); nothing was stashed, reset, cleaned or deleted | `git worktree list`, preserved file still present | P0 |
| D05 | Compiler/lint/format corrections in the new code (unused binding, `too_many_arguments`, `unnecessary_min_or_max`, identical `if` blocks, formatting) | AUTO-RESOLVE | Mechanical corrections preserving exact fields, values, order, ownership and assertions; one file-scoped `#[allow(clippy::too_many_arguments)]` on the fixed 8-argument test helper | QA01–QA06 receipts | QA01–QA06 |
| D06 | First S02/S06/S03 runs failed on *test-harness* defects (a poll counter not installed on a `next()` call, a wrong literal expectation for the shifted extent, a probe expectation applied to a cold cursor) | AUTO-RESOLVE | Corrected the test side to the fixed algorithm/state tables; production code was not relaxed | focused reruns, final S01–S06 receipts | S01–S06 |
| D09 | At `C` the real table allocation was admitted (`Ready`, occupancy 1, capacity 64, charge = C) | AUTO-RESOLVE (positive branch, refusal branch not triggered) | Asserted the real `Ready` state, retained charge and an admitted jump; the `C_EXACT_CAPACITY_REFUSAL` branch remains implemented and would have recorded `actual_capacity=unobserved` | S04 history 7 | S04 |
| D11 | Test transcription mismatches against the plan literals (shifted extent id 770, cold-vs-warm probe eligibility, per-arm "reached row" and pending-charge literals) | AUTO-RESOLVE | Corrected only the transcription, deriving each value from the literal input formula; the plan's literals and the production code were unchanged | fixture/assertion diffs, final receipts | S03, C02 |
| D14 | The six malformed owners failed exactly as prescribed during ordinary traversal | AUTO-RESOLVE | Preserved each exact typed failure and the absence of publication, and recovered with the specified valid owner; corruption was never treated as an empty list and geometry alone never certified | S05 receipts | S05 |
| D16 | Contention row used the 5 s `recv_timeout` worker pattern | AUTO-RESOLVE (timeout never fired) | Released the cache lock before joining, collected the worker receipt, then asserted the nonblocking outcome; no sleep and no retry loop | S04 history 13 | S04 |
| D19 | Disk reached 42% during the campaign and never reached 60% | AUTO-RESOLVE (no cleanup needed) | No generated output was removed; the owned target directory was preserved for the sequential gates | `DISK` receipt | DISK |
| D21 | Artifact import after the terminal campaign | AUTO-RESOLVE | Verified the complete changed path list is documentation/evidence only and recorded source equivalence to `TESTED_G`; ran the docs/diff checks without restarting code/coverage gates | §7 of the implementation record, DOC01 receipts | DOC01 |
| D23 | Hosted CI unobserved, F predecessor already merged | AUTO-RESOLVE | Reported the honest disposition `PERF07_G_LOCAL_ACCEPTANCE_COMPLETE_PENDING_CI`; no CI polling and no merge | README, final report | — |
| D24 | Work remained lengthy (576-row family matrix, 18 proof histories, two full coverage regimes) | AUTO-RESOLVE | Continued the prescribed work under the unlimited-task-budget instruction; no scope reduction and no budget request | checklist rows, gate receipts | all |
| **G-specific: plan-copy whitespace** | `DOC01` failed with exit 2 on seven whitespace findings, all in `docs/pr-artifacts/perf-07-g/plan.md` | Documentation-artifact defect (taxonomy category 3) | Preserved `terminal-001` as a failed attempt, normalized trailing whitespace and trailing EOF blank lines in the plan copy only (content verified identical modulo that whitespace), rewrote the single G commit, and reran the **complete** terminal campaign under `terminal-002` | `terminal-001-failed-attempt/`, `terminal-002/`, `READY_G.md` | DOC01 and every terminal gate |

## Notes on rows deliberately *not* exercised

- **D02, D03, D08, D10, D12, D13, D15, D17, D18, D20, D22, D25** did not trigger:
  the transport ref matched the reviewed source, no new conflicting source appeared,
  every fallback case behaves as the fixed tables require, no count behaviour
  contradicted §7, positive certification was obtained with generous budgets, no
  format/cache/writer/query integration was needed, no gate failed-then-passed on the
  accepted head, no tool was missing, every expected test name was present, and no
  unlisted case arose.
- The two deliberate panic injections inside S04 (poison) and S06 (unwind) are
  *expected* caught panics produced by the repository's existing test-only fault
  guards; their messages appear in the receipts by design and are asserted.
