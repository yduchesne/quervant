# D02-F2 matrix decisions

| Rule | Trigger | Action |
|---|---|---|
| M02 | only the pre-recorded untracked `perf-06-b` path, unchanged | preserved, never staged |
| M03 | START == planned, fast-forward no-op, delta = nine `f1/*.md` | adopted actual START |
| M08 | F1-R01/R02/R03 uniquely prescribed by §3 | narrow corrections + N-U regressions |
| M04 | integration test needed the crate's regular `etcd-client`/`tonic`; verified empirically that test targets see normal dependencies | used them directly; **no manifest or lock change** (the intended raw-oracle design) |
| M07 | R07 initially read a parent sentinel with the (correctly denied) writer; R06 emitted a per-fixture parent pass | corrected the fixture to use root for inspection and one parent pass after all ten R06 fixtures were reaped; the validator itself caught the marker-ordering defect |
| M08 | Clippy nits in the new test harness (redundant `get().is_none()`, complex type, `if let Ok`) | narrow test-only fixes, no suppressions |

No HARD STOP was triggered. No dependency, toolchain, contract or protected path was changed.
