# D01 implementation and verification

**Tested source:** `9ede2e807747e2adff43db73d1800330ea3f19f3` (tree `ff9678b994da22b84130cab26aef68d525a3333e`), branch `dev/distributed-d01-service-rpc`,
base `42cee207737f6c6f3680e90615fbda71bfaa93a3`.
**Disposition:** `D01_LOCAL_ACCEPTANCE_PASS_CI_PENDING` → see `ci-results.md` for the
hosted outcome.

## Files delivered

| Path | Purpose |
|---|---|
| `crates/quervant-distributed/Cargo.toml` | transport dependency set (normal + build + dev) |
| `crates/quervant-distributed/build.rs` | generated-client/server bindings via vendored `protoc` |
| `crates/quervant-distributed/proto/internal/v1/control.proto` | frozen internal schema (2 methods) |
| `crates/quervant-distributed/src/lib.rs` | module exports; existing core wrapper preserved |
| `src/service/mod.rs` | `FoundationService`, lifecycle, bounded counters |
| `src/service/types.rs` | domain contracts, `RequestContext`, `ResultStream` |
| `src/service/error.rs` | 12 stable error codes and fixed messages |
| `src/service/negotiation.rs` | envelope validation and version/capability negotiation |
| `src/service/admission.rs` | peer bindings, role policy, limits, permits, `grpc-timeout` |
| `src/service/probe.rs` | bounded diagnostic producer + demand-facing stream |
| `src/rpc/mod.rs` | transport module surface |
| `src/rpc/wire.rs` | sole `include_proto!` |
| `src/rpc/codec.rs` | sole domain↔wire + status mapping |
| `src/rpc/tls.rs` | server/client TLS material and configuration |
| `src/rpc/incoming.rs` | counted accepted connections (`BoundedIo`, exact `TcpConnectInfo`) |
| `src/rpc/server.rs` | real Tonic server, composition root, framing adapter |
| `src/rpc/client.rs` | mTLS client wrapper, absolute deadlines, transcript validator |
| `tests/rpc_contract.rs` | public contract and literal wire fixtures |
| `tests/rpc_process.rs` | real two-process acceptance (N01–N19) |
| `tests/rpc/{mod,pki,fixtures,process}.rs` | runtime PKI, child fixtures, process control |
| `Cargo.lock` | additive resolution only |
| `docs/distributed/D01-RPC-FOUNDATION.md` | implementation reference |
| `docs/distributed/09-SERVICE-PROTOCOLS.md` | D01 boundary section |
| `docs/distributed/ROADMAP.md` | D01 status row |
| `docs/TESTING.md` | D01 acceptance section |
| `README.md` | narrow status note |

## Gate results (all executed at the tested source)

| Gate | Command | Result |
|---|---|---|
| Q01 toolchain/policy | `rustc --version`, `cargo --version`, `rustup show active-toolchain`, `python3 tests/toolchain/check_policy.py` | PASS — 1.98.1 everywhere, `QUERVANT_TOOLCHAIN_POLICY_PASS version=1.98.1 manifests=16` |
| Q01 metadata/graphs | `cargo metadata --locked --no-deps`, three `cargo tree --locked` invocations, `cargo tree -e features` | PASS — core default and all-feature graphs **byte-identical** to baseline |
| Q01 scope | `git diff --check BASE TESTED`, `git diff --exit-code BASE TESTED -- crates/quervant-core crates/quervant-objectstore Cargo.toml .cargo rust-toolchain.toml install.sh .github/workflows tests/qa tests/toolchain benchmarks` | PASS — frozen paths unchanged |
| Q02 format | `cargo fmt --all -- --check` | PASS |
| Q02 lint | `cargo clippy --locked -p quervant-distributed --all-targets --all-features -- -D warnings` | PASS — zero warnings, no `#[allow(clippy::...)]` added |
| Q02 docs | `cargo doc --locked -p quervant-distributed --all-features --no-deps` (also clean under `RUSTDOCFLAGS=-D warnings`) | PASS |
| Q03 tests + coverage | `cargo llvm-cov --locked -p quervant-distributed --all-targets --all-features --no-cfg-coverage --fail-under-lines 85` | PASS — **93.8017%** lines (4086/4356) |
| Q03 package floor | `cargo llvm-cov report --workspace --locked --json --summary-only` + `tests/qa/check_coverage.py` | PASS — `COVERAGE_PASS package=quervant-distributed` |
| Q03 line detail | `cargo llvm-cov report --workspace --locked --json` | PASS — per-file rows in `coverage-inventory.md` |
| Q04 correctness audit | invariant→assertion traceability + adversarial self-review | PASS — see below |
| Q05 routing | synthetic merge + `tests/qa/classify.py` | see `ci-results.md` |
| H01–H03 hosted | draft PR selected workflows | see `ci-results.md` |

## Test counts

| Target | Tests | Result |
|---|---:|---|
| `--lib` (unit/adversarial) | 76 | all pass |
| `tests/rpc_contract.rs` | 8 | all pass |
| `tests/rpc_process.rs` | 28 (27 executed + `d01_child_server` ignored entry point) | all executed pass |
| **Total** | **112** | 111 executed, 1 intentionally ignored harness entry |

Every `n*` scenario spawns a distinct OS process: the child prints `D01_READY pid=<pid>
port=<port>`, the parent asserts the PID differs from its own, drives it over a pipe, and
asserts clean exit (`STOP`) or an intentional kill (`SIGKILL`) with a bounded watchdog.
No child process is left behind; `ChildServer` uses `kill_on_drop(true)`.

## Adversarial self-review performed

- **Auth bypass:** a valid-but-unenrolled CA-A leaf, spoofed `principal`/`caller-role`/
  `x-quervant-role` metadata, and a publication/data-plane role all fail with zero
  dispatch (`n03`). Missing/foreign/expired/mismatched-key clients fail before the
  handler (`n02`).
- **Downgrade:** a previously successful `Negotiate` grants nothing to a later
  `ProbeTransport` (`n07`); unsupported versions/capabilities are rejected while the pool
  is full (`n09`).
- **Terminal correctness:** `End` requires clean EOF, and a killed or gracefully stopped
  server never yields `End` (`n16`). A deadline-truncated stream fails before `End`
  (`n12`, `n14`, `n15`).
- **Permit/lifecycle leaks:** admission, drop, deadline, cancel and shutdown all restore
  counters to zero; shutdown/registration share one lock so an admitted-but-unregistered
  context cannot spawn (`u17`, `n13`, `n15`, `n16`).
- **Bounds:** exactly-limit vs one-over messages (`n10`), one-slot application queue
  (`u20`), slow consumer (`n12`), connection cap and idle-peer handshake timeout (`n17`),
  per-connection stream cap (`n18`).
- **Secret exposure:** TLS material `Debug` is redacted (`u32`), error text is fixed
  (`u32`, `u13`), and child stdout/stderr is asserted free of PEM, key material, marker
  strings and principal names (`n19`).
- **Scope:** no core/objectstore/CI/QA/toolchain/benchmark path changed (Q01), and the
  dependency delta is additive only (`dependency-audit.md`).

## Residual risks (explicit)

1. **PKI operations** (issuance, rotation, revocation, membership) are out of scope; D01
   uses static operator bindings.
2. **Authorization granularity** stops at transport role. Tenant/index/shard authority is
   D02/D04/D07 work.
3. **Real shard/queries streaming** is unproven; the diagnostic stream only qualifies
   transport mechanics.
4. **Two pre-existing advisory-affected packages** (`time 0.3.45`, `url 2.5.8`) remain in
   the graph; remediation requires an authorised dependency update.
5. **No performance claim** of any kind is made; no throughput or latency benchmark was
   run, by design.
6. Hosted broad workspace regression is the canonical evidence for untouched crates; it
   is not a substitute for the local package gates recorded above.
