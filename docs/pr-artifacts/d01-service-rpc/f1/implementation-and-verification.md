# D01-F1 implementation and verification

**Tested source:** `342c2f229e3501c5597e5d32bc602a9e7bec5ceb` (tree `afeb2e24d81056ff2ebc937abdecb2037849f848`), branch `dev/distributed-d01-service-rpc`,
base `42cee207737f6c6f3680e90615fbda71bfaa93a3`, previous head `26b65672166f6602e82f08ec4823db00d3d71271`.
**Disposition:** `D01_F1_LOCAL_ACCEPTANCE_PASS_CI_PENDING` → see `ci-results.md`.

## RF01–RF08 corrections

| RF | Change | Source symbols |
|---|---|---|
| RF01 | One production reader implementation with a narrow generic seam; the abandoned/vacuous contract test was renamed to a pure error-classification test; deterministic literal-frame scripts now drive the real state machine | `client.rs`: `ProbeReaderCore<S>`, `ProbeReader`, `TranscriptState`, `Step`; `f1_c01`–`f1_c25` |
| RF02 | Strict absolute deadline helper used by connect, unary, stream open, every read and EOF; `remaining()` no longer fabricates a nanosecond; a cancelled polled read reports `Closed`, and `Deadline` wins at/after expiry | `client.rs`: `check_deadline`, `await_before_deadline`, `remaining`, `Connect` path |
| RF03 | Internal transport token, close-then-cancel ordering, one five-second budget covering transport plus tracker, typed `DrainTimeout`/`Lifecycle`/`Transport`, checked lifecycle API, validated-id registration failure, terminal `FrameStream` source ownership | `service/mod.rs`: `close_checked`, `wait_for_producers`, `probe_transport`; `server.rs`: `serve`, `Initial`, `await_drain_before`, `finish_drain`, `ShutdownOnDrop`, `FrameStream` |
| RF04 | TLS acceptor built in `RpcServer::new` (prepared boundary) instead of in `serve`; structural-vs-prepared semantics documented | `server.rs`: `RpcServer { builder }`, `new`; `tls.rs` docs |
| RF05 | `CallError::LocalValidation`, literal provenance/correlation table, code 12 client-local, auth before application metadata | `client.rs`: `CallError`, `local_invalid_request`; `codec.rs`: `call_error_from_status`; `server.rs` handler ordering |
| RF06 | Method-aware reply validation, exactly-16 384 advertised ceiling, advertised timeout must cover the body budget | `codec.rs`: `validate_negotiation_reply(..., method)`, `valid_limits` |
| RF07 | Terminal event carries the verified role and adapter aggregates; bounded test-only collector in the child; parent capture-overflow detection | `server.rs`: `record`, `trace_terminal`, `FrameStream`; `tests/rpc/trace_capture.rs`; `tests/rpc/process.rs` |
| RF08 | Exhaustive method/role match with no wildcard | `admission.rs`: `role_allows`; `service/mod.rs`: `f1_a01` |

## Scope and non-goals

No wire/schema/manifest/lock/toolchain/QA/CI/benchmark change. No new dependency, no
new capability or role, no retry policy, no public endpoint, no result streaming, no
certificate lifecycle. `quervant-core` and `quervant-objectstore` are untouched, and
the core default/all-feature graphs are byte-identical to P0.

## Test registration and execution (TESTED_F1)

| Target | Registered | Executed | Ignored |
|---|---:|---:|---:|
| `--lib` | 125 | 125 | 0 |
| `tests/rpc_contract.rs` | 17 | 17 | 0 |
| `tests/rpc_process.rs` | 33 | 32 | 1 (`d01_child_server` harness entry) |
| **Total** | **175** | **174** | **1** |

All 174 executed tests pass. Selected new-case runs during implementation:

```
cargo test -p quervant-distributed --lib          # 125 passed
cargo test -p quervant-distributed --test rpc_contract   # 17 passed
cargo test -p quervant-distributed --test rpc_process    # 32 passed, 1 ignored
```

Targeted filters (`f1_c`, `f1_e`, `f1_v`, `f1_s`, `f1_a`, `f1_n`, `f1_t`) selected
non-zero counts for every case family; the final comprehensive coverage execution
re-ran all of them in one instrumented pass.

## Local terminal gates

| Gate | Command | Result |
|---|---|---|
| QF01 | toolchain, policy, `git diff --check`, `--name-status`, frozen-path `--exit-code`, metadata, 3× `cargo tree` | PASS — 14 changed paths, all allowlisted; frozen paths unchanged; graphs identical |
| QF02 | `cargo fmt --all -- --check`; `clippy -D warnings`; `RUSTDOCFLAGS=-D warnings cargo doc` | PASS |
| QF03 | `cargo llvm-cov -p quervant-distributed --all-targets --all-features --no-cfg-coverage --fail-under-lines 85` + report-only + `check_coverage.py` | PASS — **95.5501%** (6184/6472) |
| QF04 | file/line inventory + case audit | PASS — see `coverage-inventory.md`, `test-traceability.md` |
| QF05 | synthetic merge + `tests/qa/classify.py` | `scope=FULL`, `reason=LOCK_UNPROVEN` (accepted, M16) |
| QF06 | final source/evidence audit | PASS |

## Real-boundary observations (sanitized)

- `f1_n01`: real stalled consumer (16 384/32 768 windows, 128×8192, one-slot queue);
  barrier `active_producers=1`, `0 < samples_enqueued < 128`, `samples_enqueued ==
  samples_received + 1` stable across two snapshots; STOP `stop_seen=1`, elapsed
  within the 7 s diagnostic bound, `active_work=0`, `active_producers=0`, no extra
  clean completion, no validated `End` on resume.
- `f1_n02`: pending read cancelled and dropped → one `Closed`, not complete; server
  `active_work=0` with `cancelled_stops≥1` and `completed=0`; wrapper still usable.
- `f1_n03`: `LocalValidation` for bad id/budget/shape with zero dispatch; verified
  `Remote` code 5 with the exact correlation id; exactly one new dispatch afterwards.
- `f1_n04`: forbidden actor with malformed/duplicate `grpc-timeout` → `Forbidden`
  (authentication precedes application metadata parsing).
- `f1_n05`: real captured events — exactly one unary admission event
  (`method="Negotiate"`, `role=1`, `outcome="ok"`, `request_id` 32 hex), exactly two
  events for the successful probe (`streaming`, then `probe stream terminated` with
  `outcome="eof"`, `samples=2`, `payload_bytes=6`), exactly one terminal event for the
  interrupted probe (never `eof`), allowed field names only, and no
  marker/key/PEM/DER/fingerprint/principal text. No collector overflow.

## Residual risks

1. Five-second drain is an application-level cooperative bound; Tonic-internal task
   teardown after a timeout remains the owner's responsibility (documented).
2. PKI issuance/rotation/revocation, cluster membership, tenant/index/shard authority,
   real shard-result streaming and query execution remain out of scope
   (D02/D04/D07/D12/D13/D15).
3. The two pre-existing RustSec advisories in unchanged baseline versions remain a
   maintenance follow-up (M17); F1 adds no dependency and uses no affected API.
4. Hosted routing is conservatively `FULL` because of the original #148 lock delta; the
   selective RPC route stays unobserved for this PR.
5. No performance claim of any kind; no benchmark or timing experiment was run.
