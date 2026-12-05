# D01-F2 implementation and verification

**TESTED_F2:** `741da1151ced6190dbf49176ea1bf399abdd64ac` (tree `882a3f7096ab38797fab03100e25a245b9fb6fc1`), branch `dev/distributed-d01-service-rpc`,
`START` `2f5085aad6a2579654604bf7f978b7e4a12646d6`, `BASE` `42cee207737f6c6f3680e90615fbda71bfaa93a3`.

## Exact corrections

| Finding | File | Change |
|---|---|---|
| F1-R01 | `src/rpc/server.rs` `FrameStream::poll_next` | Replaced the sample/End accounting with: if the mapped frame is a `Sample`, compute `next_samples = samples.checked_add(1)` and `next_payload = u64::try_from(data.len()).ok().and_then(|b| payload.checked_add(b))`, then assign **both** only when both succeed. Any failure emits `terminal("error")` and the fixed correlated `Internal`. The `End` payload is no longer read for accounting. Accurate comment added. |
| F1-R02 | `src/rpc/client.rs` `ProbeReaderCore::advance` | The `Complete \| Failed` arm now returns `Err(violation_transcript())` instead of a zero-count `End`. Public `next_event` fusion, deadline, transport and provenance behaviour untouched. |
| F1-R03 | `tests/rpc_process.rs` `f1_n05_*` | The interrupted probe now reads and asserts a real first sample (`sequence=1`, `[1,1]`) before cancelling, records a quiescent pre-probe snapshot, requires a live producer at that point, waits for cancellation with `cancelled_stops` increased and `completed` unchanged, derives an independent `partial_received` delta from `samples_received`, and requires the captured terminal event to carry `samples == partial_received`, `payload_bytes == samples*2`, both strictly inside `1..64`/`2..128`, plus the verified `role=1`/`method=ProbeTransport` and a non-`eof` outcome. It also compares each captured event's **exact** field multiset and checks generated client *and* server certificate and private-key bodies (per substantive line ≥32 chars plus the contiguous concatenation). |
| F1-R04 | `tests/rpc_process.rs` `f1_n01_*` | Captures `spawned_pid` immediately after spawn, asserts non-zero and different from the parent pid, and compares `receipt.pid` against it. |
| documentation | `docs/distributed/D01-RPC-FOUNDATION.md` §11.6 | One narrow clause: `samples`/`payload_bytes` measure Sample frames actually returned by the server's frame adapter (real data lengths), are not client acknowledgements or protobuf/TLS byte counts, and are partial on error/drop. |

## Added deterministic cases

Seven mapper cases in `src/rpc/server.rs` tests (`f2_s01`–`f2_s07`) and one client case in
`src/rpc/client.rs` tests (`f2_c01`). No new process or contract registration; existing
F1 cases are unchanged.

## Scope proof

`git diff --name-status --no-renames START TESTED_F2` lists exactly four paths:
`src/rpc/client.rs`, `src/rpc/server.rs`, `tests/rpc_process.rs`,
`docs/distributed/D01-RPC-FOUNDATION.md`. Frozen inputs (`Cargo.lock`, all manifests,
`build.rs`, `proto/`, `src/service/**`, `src/rpc/{codec,tls,incoming,mod,wire}.rs`,
`src/lib.rs`, `tests/rpc/**`, `tests/rpc_contract.rs`, `docs/pr-artifacts/.../f1/**`,
core/objectstore, `.github`, `tests/qa`, `tests/toolchain`, `benchmarks`, toolchain
files) are byte-identical to `START`, and core/objectstore are byte-identical to `BASE`.
Core default, core all-features, distributed and distributed-feature graphs are
identical to the P0 receipts.

## Gate results (TESTED_F2)

| Gate | Command | Result |
|---|---|---|
| P1 red | `cargo test --lib f2_s` on uncorrected source | FAIL as expected: `(1,0)` vs `(1,3)`, exit 101 |
| P2 focused | `cargo test --lib f2_s` | PASS — 7 executed |
| P2 focused | exact `f1_s10_frame_stream_fuses_and_drops_the_source_on_terminal` | PASS — 1 executed |
| P3 focused | exact `f2_c01_impossible_terminal_advance_is_never_success` | PASS — 1 executed |
| P3 regression | `cargo test --lib f1_c` | PASS — 26 executed (25 `f1_c01..c25` plus `f1_c24_retained_reader_after_deadline_reports_deadline`) |
| P4a focused | exact `f1_n01_...` (real child) | PASS — 1 executed, child reaped |
| P4b focused | exact `f1_n05_...` (real child) | PASS — 1 executed, child reaped |
| Q2-01 | toolchain/policy/metadata/diff/frozen-path/graphs | PASS |
| Q2-02 | `cargo fmt --check`, `clippy -D warnings`, `RUSTDOCFLAGS=-D warnings cargo doc` | PASS |
| Q2-03 | `cargo llvm-cov -p quervant-distributed --all-targets --all-features --no-cfg-coverage --fail-under-lines 85` | PASS — **95.8478%** (6625/6912) |
| Q2-03 counts | actual libtest results | 133 library + 17 contract + 32 process executed + 1 ignored `d01_child_server` = 183 registered, 182 executed |
| Q2-04 | case inventory audit | PASS — see `test-traceability.md` |
| Q2-05 | synthetic merge + `tests/qa/classify.py` | `scope=FULL`, `reason=LOCK_UNPROVEN` (M15 accepted) |

Two selected-filter runs initially selected **zero** tests because `--exact` needs the
fully qualified symbol; that is `M03`. The filters were corrected to
`rpc::server::tests::f1_s10_...` and `rpc::client::tests::f2_c01_...` and re-run with
nonzero counts. The first coverage execution passed but its log capture was truncated by
my own `tail`; the identical command was re-run once to capture the per-binary counts
(both attempts recorded; coverage identical). No test was weakened or skipped.

## Observed real-boundary values (sanitized)

- `f1_n01`: real stalled consumer, typed `STOP` receipt, reaped pid equal to the saved
  spawned pid, `active_work=0`, `active_producers=0`, no `End` after resume.
- `f1_n05`: `samples_received` delta for the interrupted probe in `1..64`; captured
  terminal event `samples == delta`, `payload_bytes == 2*samples`, outcome `dropped` or
  `error` (never `eof`), verified `role=1`, `method=ProbeTransport`; completed probe
  retains `samples=2`, `payload_bytes=6`, `outcome=eof`; no collector overflow; client
  and server certificate/private-key bodies absent from the capture.

## Residual limits

Counters describe adapter emission, not acknowledged remote bytes or TLS/kernel usage.
The overflow states are reachable only through the isolated test seam (production bounds
forbid them) and exist to prove fail-closed arithmetic. Exact partial sample counts vary
with scheduling/prefetch and are only asserted within the prescribed bounded oracle. The
two pre-existing RustSec advisory versions remain a maintenance follow-up (M17).
No performance claim is made.
