# D01-F2 hosted CI results

## Local Q2-05 routing proof (whole-PR delta 42cee207737f6c6f3680e90615fbda71bfaa93a3..741da1151ced6190dbf49176ea1bf399abdd64ac)

| Item | Value |
|---|---|
| Synthetic merge commit | `1e52b6f6d2e9bf84c090089bf967abac54a6451e` |
| Parents | `[42cee207737f6c6f3680e90615fbda71bfaa93a3, 741da1151ced6190dbf49176ea1bf399abdd64ac]` (base `main`, then TESTED_F2) |
| Tree | identical to `741da1151ced6190dbf49176ea1bf399abdd64ac` |
| Event | `pull_request`, base ref `main`, base `42cee207737f6c6f3680e90615fbda71bfaa93a3`, head `741da1151ced6190dbf49176ea1bf399abdd64ac` |
| Classifier exit | 0 |
| Docs link check | passed |
| **Result** | **`scope=FULL`, `reason=LOCK_UNPROVEN`** |

The reason is the original #148 lock delta (feature-edge activation on existing
`tokio`/`tower`/`hyper`/`time` packages), not F2: F2 changes no manifest or lock entry.
Per `M15` this conservative `FULL` is accepted.

## Historical F1 hosted run (not F2 evidence)

Run [`47466135648`](https://github.com/yduchesne/quervant/actions/runs/47466135648) at
`6fcbfea`: attempt 1 failed only in `benchmark-adapter-contract` with Maven Central
`HTTP 429` resolving `org.apache.lucene:lucene-core:9.12.3`; a single failed-job retry
passed and the required aggregator reported `QA_GATE_PASS scope=FULL`. That run was not
re-run for F2 and does not qualify the F2 source.

## F2 hosted run

Recorded after pushing `FINAL_F2`: run id, merge checkout SHA/tree/parents, selected jobs
and the required `rust` aggregator status. If the identical external 429 recurs, `M16`
permits one failed-job retry on the new run only.
