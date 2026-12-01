# F2 correctness worksheet

| Case | Status | Evidence |
|---|---|---|
| Q03 helper tag MIN6/tag MAX1 literal correction | DONE | Q03 assertions, d-serial |
| X01 late-row local shadow isolation | DONE | X01 passes; later rows use three-live mask |
| Q06 cap bound to fresh corrupted-P owner | DONE | cap5, requested6, 30 positional reads |
| B02 redundant query removal/saved NoScores token | DONE | B02 11-call schedule |
| X01 exact generic 9/384 cap and move-pointer proof | NOT DONE | disclosed |
| Q02 B1 sticky ResourceBudget refusal pair | NOT DONE | disclosed |
| Q05 two-field fixture and printed P | NOT DONE | existing fixture/P still used |
| Q07 sibling submatrix and real normless unrelated corruption | NOT DONE | disclosed |
| I01 fixed page schedule/compaction lifecycle/teardown | PARTIAL | existing walk still adaptive |
| RF01 Legacy/CountOnly full oracles | NOT DONE | file unchanged |
| Full QA/coverage rerun on F2_TESTED | PARTIAL | focused + QA03/QA18/probe-msrv only |
