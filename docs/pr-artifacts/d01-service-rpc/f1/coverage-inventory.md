# D01-F1 coverage inventory

TESTED_F1 `342c2f229e3501c5597e5d32bc602a9e7bec5ceb` (tree `afeb2e24d81056ff2ebc937abdecb2037849f848`).

Command (single comprehensive affected-package execution; no separate plain run):
`cargo llvm-cov --locked -p quervant-distributed --all-targets --all-features --no-cfg-coverage --fail-under-lines 85`
then report-only `cargo llvm-cov report --workspace --locked --json --summary-only`
and `python3 tests/qa/check_coverage.py --root <repo> --report <summary> --package quervant-distributed`.

## Result

```
COVERAGE_PASS package=quervant-distributed lines=6472 covered=6184 percent=95.5501
```

Floor 85%; no exclusion added, no floor changed, no report manipulated.

## Per-file production rows

| File | Lines | Missed | Line cover |
|---|---:|---:|---:|
| `src/lib.rs` | 6 | 0 | 100.00% |
| `src/service/error.rs` | 101 | 0 | 100.00% |
| `src/service/types.rs` | 324 | 15 | 95.37% |
| `src/service/negotiation.rs` | 412 | 47 | 88.59% |
| `src/service/admission.rs` | 932 | 49 | 94.74% |
| `src/service/mod.rs` | 493 | 20 | 95.94% |
| `src/service/probe.rs` | 583 | 31 | 94.68% |
| `src/rpc/mod.rs` | 7 | 0 | 100.00% |
| `src/rpc/codec.rs` | 763 | 13 | 98.30% |
| `src/rpc/tls.rs` | 181 | 2 | 98.90% |
| `src/rpc/incoming.rs` | 157 | 8 | 94.90% |
| `src/rpc/server.rs` | 681 | 37 | 94.57% |
| `src/rpc/client.rs` | 1832 | 66 | 96.40% |
| **TOTAL** | **6472** | **288** | **95.55%** |

## Changed-behaviour rows inspected

- `rpc/client.rs`: strict deadline helper (pre/post/equality), `ProbeReaderCore`
  transitions, `Closed`/`Deadline` interruption precedence, provenance plumbing.
- `rpc/codec.rs`: literal provenance/correlation table, method-aware reply
  validation, fixed 16 384 ceiling, body-budget consistency.
- `rpc/server.rs`: prepared builder, single-budget `finish_drain`, `Lifecycle`
  precedence, `FrameStream` terminal ownership and aggregates.
- `service/mod.rs`: `close_checked`, checked `wait_for_producers`, validated-id
  lifecycle failure.
- `service/admission.rs`: exhaustive method/role match.

## Child-process profile attribution

Real-network parents spawn the same instrumented executable
(`current_exe()` + `--exact d01_child_server --ignored`), inheriting
`LLVM_PROFILE_FILE`, so server-only modules are covered by real child runs:
`rpc/server.rs` 644/681 and `rpc/incoming.rs` 149/157 lines are unreachable from the
client-side tests. `f1_n01` asserts the child PID, a real stall barrier, a typed STOP
sentinel, bounded elapsed time and reaping; `f1_n05` proves the child executed
production tracing. The intentionally killed child in `n16_child_crash_*` does not
flush a profile; its assertions still execute and clean children cover the same
modules. No profile was fabricated, reused or excluded.
