# D02 matrix decisions

| Rule | Trigger | Action | Gate impact |
|---|---|---|---|
| M01 | nonempty `git status` (one untracked foreign `perf-06-b` artifact) | Treated as a known, intentionally-excluded artifact (a prior package already kept it out via `ce9221e`); never staged/deleted/modified. Proceed recorded as the M01 resolution. | unblocked P0 |
| M02 | PR #148 merged with a real merge commit; parents = pre-D01 main + accepted D01 head | Adopt actual `BASE`; source-exact. | P0/Q01/Q05 |
| M03 | D02 branch absent locally and remotely, no PR | Create once from verified `BASE`. | P0 |
| M09 | pinned asset reachable (HTTP 200), SHA/size verified | No retry needed. | R |
| M07 | three test-oracle errors (foreign-cid bootstrap, txn count after bootstrap, literal compare value, R09 stale-identity class) | Corrected each test to the prescribed contract; production unchanged. | U14/U15/U22/R09 |
