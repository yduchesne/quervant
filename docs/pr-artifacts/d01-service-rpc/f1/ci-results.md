# D01-F1 hosted CI results

## Local QF05 routing simulation (whole-PR delta 42cee207737f6c6f3680e90615fbda71bfaa93a3..342c2f229e3501c5597e5d32bc602a9e7bec5ceb)

| Item | Value |
|---|---|
| Synthetic merge commit | `22886bc50beed026439240ada317888ef4f0807a` |
| Parents | `[42cee207737f6c6f3680e90615fbda71bfaa93a3, 342c2f229e3501c5597e5d32bc602a9e7bec5ceb]` (base `main`, then the F1 head) |
| Tree | identical to `342c2f229e3501c5597e5d32bc602a9e7bec5ceb` |
| Event | `pull_request`, base ref `main`, base `42cee207737f6c6f3680e90615fbda71bfaa93a3`, head `342c2f229e3501c5597e5d32bc602a9e7bec5ceb` |
| Classifier exit | 0 |
| Docs link check | passed |
| **Result** | **`scope=FULL`, `reason=LOCK_UNPROVEN`** |

The reason is the original #148 lock delta (feature edges activated on existing
`tokio`/`tower`/`hyper`/`time` packages), not an F1 regression: F1 changes no
manifest or lock entry. Per `M16`/`D14` this conservative `FULL` is accepted, and
no classifier, workflow or PR-splitting trick was used to force `RPC`.

## Hosted runs

Recorded after pushing the F1 head (run id, merge checkout, ordered parents, selected
jobs and the required `rust` aggregator status).
