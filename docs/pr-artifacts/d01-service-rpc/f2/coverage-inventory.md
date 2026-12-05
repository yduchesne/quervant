# D01-F2 coverage inventory

TESTED_F2 `741da1151ced6190dbf49176ea1bf399abdd64ac`.

Single comprehensive affected-package execution:
`cargo llvm-cov --locked -p quervant-distributed --all-targets --all-features --no-cfg-coverage --fail-under-lines 85`,
then report-only `cargo llvm-cov report --workspace --locked --json --summary-only` and
`python3 tests/qa/check_coverage.py --root <repo> --report <summary> --package quervant-distributed`.

## Result

```
COVERAGE_PASS package=quervant-distributed lines=6912 covered=6625 percent=95.8478
```

Floor 85%; no exclusion added or changed, no floor lowered, no report manipulated.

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
| `src/rpc/server.rs` | 997 | 36 | 96.39% |
| `src/rpc/client.rs` | 1956 | 66 | 96.63% |
| **TOTAL** | **6912** | **287** | **95.85%** |

## Test inventory actually executed

| Target | Registered | Executed | Ignored |
|---|---:|---:|---:|
| library (`--lib`) | 133 | 133 | 0 |
| `tests/rpc_contract.rs` | 17 | 17 | 0 |
| `tests/rpc_process.rs` | 33 | 32 | 1 (`d01_child_server` harness entry) |
| **Total** | **183** | **182** | **1** |

All eight new F2 cases (`f2_s01`–`f2_s07`, `f2_c01`) appear as executed rows in the
coverage log, and the strengthened `f1_n01`/`f1_n05` real-process cases ran with their
actual children.

## Changed-line and child attribution

- `src/rpc/server.rs` grew from 681 to 997 instrumentable lines and now covers the
  measured-aggregate branch, the atomic overflow/oversize failures and the new mapper
  cases (96.39%).
- `src/rpc/client.rs` grew from 1832 to 1956 lines and covers the fail-closed terminal
  arm and `f2_c01` (96.63%).
- Server-only modules remain covered by the real child processes
  (`rpc/server.rs`, `rpc/incoming.rs` are unreachable from client-side tests); the child
  inherits `LLVM_PROFILE_FILE` from the same instrumented executable.
- No new exclusion, no fabricated profile, no stale-profile reuse, no ordinary-suite
  substitute.
