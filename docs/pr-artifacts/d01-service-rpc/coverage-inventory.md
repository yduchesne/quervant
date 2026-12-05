# D01 coverage inventory

Command (single comprehensive execution, no separate plain suite):
`cargo llvm-cov --locked -p quervant-distributed --all-targets --all-features --no-cfg-coverage --fail-under-lines 85`
then report-only `cargo llvm-cov report --workspace --locked --json --summary-only` plus
`python3 tests/qa/check_coverage.py --root <repo> --report <summary> --package quervant-distributed`.

Implementation SHA: `9ede2e807747e2adff43db73d1800330ea3f19f3`.

## Result

```
COVERAGE_PASS package=quervant-distributed lines=4356 covered=4086 percent=93.8017
```

Floor: 85% of lines. No exclusion was added, no floor changed, no report manipulated.

## Per-file production rows (all executable production modules present)

| File | Lines | Missed | Line cover |
|---|---:|---:|---:|
| `src/lib.rs` | 6 | 0 | 100.00% |
| `src/service/error.rs` | 101 | 0 | 100.00% |
| `src/service/types.rs` | 324 | 15 | 95.37% |
| `src/service/negotiation.rs` | 412 | 47 | 88.59% |
| `src/service/admission.rs` | 927 | 49 | 94.71% |
| `src/service/mod.rs` | 397 | 23 | 94.21% |
| `src/service/probe.rs` | 583 | 31 | 94.68% |
| `src/rpc/mod.rs` | 7 | 0 | 100.00% |
| `src/rpc/codec.rs` | 573 | 8 | 98.60% |
| `src/rpc/tls.rs` | 181 | 2 | 98.90% |
| `src/rpc/incoming.rs` | 157 | 8 | 94.90% |
| `src/rpc/server.rs` | 242 | 34 | 85.95% |
| `src/rpc/client.rs` | 446 | 53 | 88.12% |

Every production module in the crate's module tree appears in the report. There is no
generated Rust in the denominator (`include_proto!` output lives in `OUT_DIR` and is
covered by the normal tool exclusion); no other exclusion exists.

## Child-process profile attribution

The real-network parent tests spawn the *same instrumented test executable* through
`std::env::current_exe()` with `--exact d01_child_server --ignored`; the child inherits
`LLVM_PROFILE_FILE` from the instrumented run, so its profiles are merged into the same
report. Evidence that the server side was really instrumented rather than merely
present:

- `rpc/server.rs` 208/242 lines and `rpc/incoming.rs` 149/157 lines are covered; those
  modules execute only inside the child process.
- `service/admission.rs` request-admission rows and `service/probe.rs` producer rows are
  covered although the client-side tests never construct them directly.
- `n01`–`n19` assert distinct child PIDs and clean/intentional-crash exits, so the child
  paths really ran.

The one intentionally `SIGKILL`ed child in `n16_child_crash_*` does not flush its own
profile; every assertion on that kill path still executed, and a clean child elsewhere
covers the same server modules.

## Notable covered rejection rows inspected

- admission rejection before dispatch (`u07`-class precedence, `n06`–`n10`),
- TLS identity extraction and failure (`rpc/tls.rs`, `n02`, `n04`),
- server dispatch and status mapping (`rpc/server.rs`, `n01`, `n03`),
- shutdown/connection bounds (`rpc/incoming.rs`, `u17`, `n16`, `n17`),
- client error mapping and transcript terminal handling (`rpc/client.rs`, `n05`, `n14`–`n16`),
- producer terminal outcomes (`service/probe.rs`, `u19`, `u23`, `n12`, `n15`).
