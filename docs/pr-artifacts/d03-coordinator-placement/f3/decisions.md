# D03-F3 applied decisions

| Rule | Trigger observed | Action | Result / retest |
|---|---|---|---|
| M01 | Foreign untracked `docs/pr-artifacts/perf-06-b/evidence/f2-ci-status.txt` present | Left untouched; explicit staging only | Hash rechecked before each commit; never staged |
| M02 | Plan copy byte-identical | Copied unmodified | SHA-256 `aa69f6f4…7304e9` matches source |
| M03 | Resume checkpoint existed | Continued from `7ed9027`, then `361d5a7`, `ae91d1f`, `f24c269`, `abae780`; no reset/rebase/stash | All commits are ordinary local descendants of F3 START |
| M05 | Scripted faults returned a false `TxnReply` at revision R | Preserved the real reply so `Store::submit` classifies `Conflict`; no sanitized error | BeforeTxn/post-image tests pass |
| M07 | Applied-but-uncertain action during cancellation | Recorded `DropWitness` and asserted ambiguous/lost telemetry | Seam-action and run-transient tests pass |
| M09 | Expired local proof on `run`/tick/report/admin | Coordinator emits `leader_lost/lost`; node emits `control_error/lost`; `AmbiguousWrite` emits `control_error/ambiguous`; node never emits `leader_lost` | T01 and seam telemetry tests pass |
| M10 | Fixture probe could start after its deadline | Added `before_deadline`; every connect/status/Range/Txn retry and no-quorum attempt uses one captured absolute deadline | All six real parents pass |
| M10 | No-quorum proof via outer timeout | Requires an actual linearizable Range failure (`Unavailable`/`DeadlineExceeded`); `Cancelled`/`Unknown` retry but never prove | R04 passes |
| M10 | Probe identity corruption | Typed `ProbeError::{Transient,Fatal}`; checked header mismatch is fatal, transport is transient | Fixture compiles and real parents pass |
| M10 | `etcdctl` failure could abandon drains | On error/timeout, kill and reap child, abort both drains under the remaining bound | Implemented in fixture |
| M10 | R03 task joined through a timed-out future | `OwnedCoordinatorRun` owns the handle, verifies `!is_finished()` before cancel, bounded `stop`, abort on drop | R03 passes |
| M13 | Coverage log present from the tested freeze | Reused merged profile logs; no warm-up rerun | `COVERAGE_PASS` 93.9129% |
| M19 | No unforeseen contradiction requiring redesign | None observed | No scope broadening |

Residual limits: D03 remains a control-plane implementation; there is no publication pointer, physical shard start/stop, query readiness, DR, performance claim, or distributed data-plane acceptance.
