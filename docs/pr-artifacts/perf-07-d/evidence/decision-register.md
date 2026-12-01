# PERF-07-D decision register

| ID | Trigger | Category | Action | Evidence |
|---|---|---|---|---|
| D02 | Local `dev/perf-07-d` existed at BASE_D with no commits; no remote branch/PR | AUTO-RESOLVE | Resumed on the existing task branch; did not reset or duplicate | `source-identities.tsv`, git status |
| D03 | Foreign untracked `docs/pr-artifacts/perf-06-b/evidence/f2-ci-status.txt` | AUTO-RESOLVE | Preserved it untouched; recorder accepts untracked docs | working-tree status |
| D04 | Fourteen complete request literals | AUTO-RESOLVE | Added Legacy demand (batch bridge copies `query.demand`) | source diff |
| D08 | Intended RED produced exact `(1,1,3)` vs `(0,0,0)` | AUTO-RESOLVE | Froze R01 and proceeded | `evidence/red/` |
| D12 | B01 host `FieldValues` size measured at runtime | AUTO-RESOLVE | Used `R = 1747 + 18F`; exact R/R-1 boundary passed | `b-regression`/B01 test |
| D16 | QA18 `--locked` probe fails | DEFER AND CONTINUE (open gate) | Reproduced on BASE_D; no lockfile edit; classified pre-existing deterministic | `qa18.raw`, isolated BASE_D metadata output |
| D21 | RF01 test schedule changed after first TESTED_D | AUTO-RESOLVE | New TESTED_D and reran all final focused/workspace/coverage gates as `-f2` | supersession note |
| D26 | Legacy hand-built zero-K / remote compact publication | DEFER AND CONTINUE outside D | No repair; canonical CountOnly and accepted tombstone topology used | plan/implementation |
