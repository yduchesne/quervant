# D01 — Transport-neutral service contracts and secure internal RPC foundation

**Repository:** `yduchesne/quervant`
**Work package:** D01 (v0.2 Distributed). This is not a GitHub PR number.
**Delivery branch:** `dev/distributed-d01-service-rpc`
**Plan date:** 2026-12-04
**Disposition at authoring:** DESIGN / NOT IMPLEMENTED. This file authorizes execution only when the maintainer approves it and the baseline admission below succeeds.

## 0. Execution contract — read first

The objective is one independently deployable transport foundation, not a distributed search engine. Implement the specified design in `quervant-distributed`, with one real authenticated unary capability-negotiation RPC and one bounded finite **transport diagnostic** server-streaming RPC. The latter proves an actual transport boundary for DS-001; it does not execute, advertise, or emulate shard queries. Both use the same transport-independent service contracts, admission, typed errors and limits. No persistent state or external service is introduced.

> **Continuous execution authorization:** Execute the approved plan from its authorized starting point through all remaining prescribed work without asking for routine reconfirmation. Continue automatically after successful preflight, stage completion, permitted AUTO-RESOLVE decisions, and ordinary verification checkpoints. Stop affected work only for an explicitly applicable HARD STOP, a genuinely missing human decision, or an essential external dependency that prevents that work. When the obstacle is isolated, record its scope and continue every independent, safe, authorized task. Do not reinterpret an informational checkpoint as a request for approval.

Use the decision matrix in §15 before acting on an exception. An unknown condition is not permission to invent a solution. Do not merge, release, tag, mutate branch protection, alter other PRs, run a benchmark acquisition, or implement later packages. The agent may fix narrow defects in this implementation to conform exactly to this plan; no latitude to change the wire format, authentication policy, security boundaries, limits, test oracle, or dependency architecture. No routine approval gates. Record source identities and actual command evidence. Do not run a broad local workspace sweep merely because CI runs one. Do not run any old compiler, floating stable toolchain, real RustFS, etcd, cross-engine acquisition or performance benchmark locally for D01.

**Dependency on PRE-D01:** This plan assumes #147 is merged, as directed by the maintainer. It does NOT assert that merge has happened. At authoring, actual main is `b36a219fc3f53ebbb301dfd9412201318cd61622` (tree `7a214c601690b56f0eb8e1006066da939b613711`, merged #146); the reviewed #147 head including F1 is `bde97446f32e93255a37f8b02136d8dfd7e919d4` (tree `aa2107bd774aa759e93a70001688db797722a5d5`). The current #147 candidate is the design reference, not a guessed future merge SHA. Start only on fresh main containing accepted #147 and its F1 fix. Section 4 specifies exact reconciliation.

**Normative precedences:** `AGENTS.md`, `docs/TESTING.md`, `docs/QA_EXECUTION_POLICY.md`, `docs/RUST_TOOLCHAIN.md`, `docs/distributed/09-SERVICE-PROTOCOLS.md` (DS-001), `docs/distributed/W0-CONTRACT-REVIEW.md`, `docs/distributed/ROADMAP.md`, `docs/INTEGRATION_ROADMAP.md` and the accepted invariants in `docs/ARCHITECTURE.md`. This plan specifies the narrow implementation details DS-001 leaves open. It follows the actual `docs/DETAILED_PR_PLAN_AUTHORING_GUIDE.md` (§§2, 3A–3G, 17–19, 27–30, 40). Do not copy pre-#147 local verification matrices from older plans. If a genuine contradiction exists, apply D18, not the agent's interpretation.

## 1. Purpose, current-source facts and architectural scope

### 1.1 Inspected baseline

The plan was prepared from fresh main metadata and the exact reviewed prospective post-#147 source tree. No local build/compile of the proposed design has been performed by the plan author. Source references below are immutable; recheck against the actual merged base.

| Source (at reviewed #147 head) | Fact / implication |
|---|---|
| [`crates/quervant-distributed/src/lib.rs`](https://github.com/yduchesne/quervant/blob/bde97446f32e93255a37f8b02136d8dfd7e919d4/crates/quervant-distributed/src/lib.rs) (blob `b85e32ea3ff83545b7beff668c65fd9240c2547a`) | `#![forbid(unsafe_code)]`, only `core_project_name()` and its unit test. No RPC, service context, catalog, node runtime or feature graph. Preserve the wrapper/test. Add modules, not a new workspace crate. |
| [`crates/quervant-distributed/Cargo.toml`](https://github.com/yduchesne/quervant/blob/bde97446f32e93255a37f8b02136d8dfd7e919d4/crates/quervant-distributed/Cargo.toml) (blob `24b887dbe4f997561e8ebec8798b42e72bd9d9d8`) | ELv2, one dependency on core. Root resolver 3, edition 2024, three existing workspace members. Rust 1.98.1 only; no first-party minimum-version declaration. |
| Core/objectstore Cargo manifests | Core default `stored-lz4`; `s3` is opt-in, forwards to objectstore. Core already uses executor-neutral futures and timer; Tokio dev-only in core, optional in S3 adapter. Default normal core does not require network runtime. Do not modify either manifest, their code, test fixtures, or feature policy. |
| Root `Cargo.lock` | Existing exact versions include Tokio 1.53.3, tokio-util 0.7.20, futures 0.3.34, bytes 1.12.1, sha2 0.11.0 (also 0.10.9 elsewhere), tracing 0.1.44. Tonic/Prost and rustls not present in this lock inventory. No dependency refresh of existing packages is authorized. |
| `crates/quervant-core/src/search/mod.rs` exports | `UnifiedRequest`, `UnifiedResponse`, `UnifiedSearcher`, `UnifiedCursor`, `execute_batch`, `execute_batch_pinned`, lexical and typed searchers. Existing responses are pages/materialized results; no public bounded finite pull result producer is established. No adaptation to a fake shard stream in D01. |
| W0 IG-01–04 | Still OPEN for accountable owner approval/executable qualification. D02 owns catalog/index/shard identities, D04 publication authority/fencing, D07 pin/reservations/attempt identity, D08 logical IR, D10 ordering, D12 real result-stream contract. D01 does not freeze these encodings or close these gates. |
| DS-001 §08 stages 1–2 | Common transport-neutral types, internal Tonic/Prost RPC, real cross-process integration and tests of auth, deadline, version/capability and stream flow control. The bounded diagnostic stream qualifies the transport mechanics only; real shard streaming waits for a qualified D07/D12 producer. |
| [QA execution policy](https://github.com/yduchesne/quervant/blob/bde97446f32e93255a37f8b02136d8dfd7e919d4/docs/QA_EXECUTION_POLICY.md), `.github/workflows/ci.yml`, `tests/qa/{classify,check_gate,check_coverage}.py` | Local affected package tests/coverage; hosted workspace default tests once + all-feature coverage tests once; separate >=85% Distributed line report from same profiles. Exact path-based RPC scope, additive-lock proof (F1 includes docs), otherwise FULL. Required `rust` aggregator. Do not edit routing to force RPC scope. |

This is guide §3 Outcome A: D01 remains one dominant problem; no existing runtime implementation to repeat. Existing foundations are DONE as source, not D01 acceptance. W0 gates remain open. D02+ and release tests are not applicable to this work package.

### 1.2 Deliverables and non-goals

Deliver:

- Transport-neutral typed control service interfaces, validated request context, error codes, negotiated version/capability model, finite pull-facing result stream and cancellation/limits ownership.
- One internal versioned Protobuf package, two methods (`Negotiate`, `ProbeTransport`), strict request/reply conversion and a client wrapper. Real server and client on Tonic/Prost HTTP/2 **mutual TLS**. No public HTTP, public gRPC or shard data RPC. Server reports only its own supported transport protocol/capabilities. A successful negotiation does not indicate shard READY, cluster membership, leadership, a usable index, or successful query execution.
- Real authenticated caller roles based on verified TLS leaf certificate identity, server-side role policy, fail-closed capability checks before dispatch; no caller-supplied authorization fields.
- Bounds on decoded/encoded messages, application work, connections, concurrent streams, finite diagnostic output, timers and shutdown. Tests prove actual producer lifecycle and transport behavior, not a production search performance claim.
- Deterministic unit/adversarial tests, real TCP cross-process acceptance with runtime-generated test PKI, source/coverage/dependency evidence, updated documentation, draft PR for review.

Not authorized: etcd, catalog, topology, elections, writer grants, ObjectStore/RustFS changes, Valkey, node placement, index lifecycle, ingest, BM25/statistics, search/aggregation/shard plan or streaming result execution, snapshot or work reservation implementation, retry of application operations, persisted format/cursor changes, graph/ontology/vector, Axum public API, public query DTOs, OpenTelemetry exporters, distributed admin APIs, service discovery, cert issuance/rotation automation, production role daemons or deployment packaging. D01 supplies a reusable server composition root in the library; actual role binaries are later work. Do not write stub `SearchService` or `MutationService` methods that report success or fabricate data. Do not freeze public query/HTTP schema or W0 representations; future interfaces reuse the context/error/result-stream boundary. There is no `ExecuteShardPlan`/`StreamShardResults` RPC in this PR. Unknown required capability for either is rejected. No new workspace member, generic plugin architecture, remote cache, unsafe code or cryptographic primitive.

## 2. Invariants, ownership, state and oracles

| ID | Falsifiable contract | Implementation / verification |
|---|---|---|
| I01 | `quervant-core` and `quervant-objectstore` are byte-identical to BASE; core default normal/build dependency graph has no distributed/Tonic/TLS/etcd runtime requirement introduced by D01. | S1/S2/S7; B03, U01, Q01 |
| I02 | Domain request/context/result/error types have no Tonic, Prost, HTTP or generated DTO types; only `rpc` imports them. Protocol mapping is one authoritative boundary, generated code from one schema. | S2/S3; U02, W01–W05, Q01 |
| I03 | Every admitted call uses verified mTLS leaf identity, exact local binding and method-role table. Missing/untrusted/unknown/forged identity cannot dispatch. No plaintext fallback. | S3/S4; U03–U07, N01–N05 |
| I04 | Version is highest supported common version (only 1 today); every required capability must be implemented, optional unknown IDs do not negotiate. Reject malformed lists, missing method-required capability and unsupported required version/capability before work permit/dispatch. No implicit downgrade or cached negotiation session. | S3; U08–U12, W01, N06–N09 |
| I05 | Stable bounded semantic errors, codes and gRPC status mapping; pre-admission errors never yield rows or stream success; missing/invalid remote details are not interpreted as a typed successful result. | S2/S4; U13, W02–W05, N06–N10 |
| I06 | Every application call has checked finite deadline, no automatic retry; cancellation, deadline, disconnect and shutdown stop work and release permits on all paths. Shutdown prevents any new probe registration. | S3/S4/S5; U14–U19, N11–N16 |
| I07 | Message bytes, headers, frame count/size/output, queues, connections and active work are bounded. No unbounded spawning, copying caller-controlled payload, or unbounded queue; reject excess work. Application queue bound is one reserved/queued frame per stream, not a claim about exact TLS/kernel memory. | S3/S4; U20–U25, N10–N13, N17–N18 |
| I08 | Diagnostic stream has Start, exactly requested ordered Samples, End and clean EOF. No duplicate, gap, extra event or success on partial output/error/unclean close. Client validates protocol, not merely OK status. No stream represents search results. | S3/S4; U26–U31, W03, N11–N16 |
| I09 | Tests exercise actual TCP+mTLS Tonic server in a distinct OS process, production service implementation, and generated client/wire. Fakes only at isolated unit boundaries. Child exit, cleanup, nonzero test count and instrumented profile evidence required. | S5/S7; N01–N19, Q03, H01 |
| I10 | Only D01-owned files, root lock and permitted Markdown/artifacts change. Existing versions/checksums/feature semantics are preserved, no standalone adapter lock drift. CI scope honestly classified; no test/coverage weakening. | S1/S2/S7; B02, Q01–Q05, H01 |
| I11 | Bounded tracing records admitted method/role, validated correlation ID, outcome and counters; no raw PEM/key, request body, peer certificate, principal identifier or secrets in errors/logs. No global subscriber in library. | S3/S4; U32, N19 |

**Ownership:** `service` owns the types, input validation, negotiation, role policy, admission, work lifetime and diagnostic semantics. `rpc` owns TLS identity extraction, trusted config, generated wire mapping, server/client transport and framed-status mapping. There is no duplicate application validator in the client: client checks the returned transcript independently using its own requested values and literal rules (not calls into server negotiation/producer). Core remains standalone. Role transport identity is not `IndexId`, tenant, document identity or a shard ownership grant. D02/D04/D07 define those later.

**State model:** Unauthenticated → authenticated → authorized → valid envelope/body → negotiated → admitted (permit) → unary completed OR finite producer active → completed/deadline/cancelled/failed → permit released. A stream consumer separately transitions NeedStart → Samples(1..N) → NeedEnd → NeedCleanEOF → Complete, or TerminalError. No transition from error or missing terminal to Complete. A producer terminal can be reached while transport has buffered data; this is not proof the client received a successful result. Every invocation independently negotiates and acquires admission. Duplicate request IDs are correlation only, not idempotency keys; repeated calls are independent. No durable state, transaction, persistent writes, recovery generation, index format or lease. Crash kills transient work; no durable rollback needed; client gets failure, no implicit retry. Overflow, invalid lengths, malformed enum values, shutdown races, resource exhaustion and interrupted frames covered below.

**Oracle:** literal capability sets, literal expected role/mapping tables, hand-authored protobuf byte fixtures, literal sample byte rule, explicit state/sequence expectations, independent counters/permit assertions and a real TCP/TLS boundary. Do not compare a function against a second call to itself. Use paused Tokio time for unit timer tests and explicit gates/channel capacity for determinism. Exhaustive small-domain matrices, not probabilistic fuzzing: versions from {0,1,2,u32::MAX}; capabilities from {0,1,2,3,u32::MAX}; ordered/unordered/duplicate/overlap; generate combinations of length 0..3 in unit tests using nested loops, cap at 1,000 selected cases per matrix, assert expected outcomes from literal truth table. Use named exact-boundary cases for maximum list sizes. No benchmark/throughput oracle. No uncontrolled external endpoints. Real integration timeouts are watchdogs with generous margins, not performance criteria.

## 3. Prescribed files, interfaces and dependency selection

### 3.1 Allowlist

All executable paths below are within the reviewed PRE-D01-QA RPC allowlist. Files can be split only into the listed subdirectories; no new root/module layout. Name every changed file in final report.

```text
crates/quervant-distributed/Cargo.toml
crates/quervant-distributed/build.rs
crates/quervant-distributed/proto/internal/v1/control.proto
crates/quervant-distributed/src/lib.rs
crates/quervant-distributed/src/service/mod.rs
crates/quervant-distributed/src/service/types.rs
crates/quervant-distributed/src/service/error.rs
crates/quervant-distributed/src/service/negotiation.rs
crates/quervant-distributed/src/service/admission.rs
crates/quervant-distributed/src/service/probe.rs
crates/quervant-distributed/src/rpc/mod.rs
crates/quervant-distributed/src/rpc/wire.rs
crates/quervant-distributed/src/rpc/codec.rs
crates/quervant-distributed/src/rpc/tls.rs
crates/quervant-distributed/src/rpc/incoming.rs
crates/quervant-distributed/src/rpc/server.rs
crates/quervant-distributed/src/rpc/client.rs
crates/quervant-distributed/tests/rpc_contract.rs
crates/quervant-distributed/tests/rpc_process.rs
crates/quervant-distributed/tests/rpc/{mod.rs,pki.rs,process.rs,fixtures.rs}
Cargo.lock
README.md (narrow status/links only)
docs/distributed/{09-SERVICE-PROTOCOLS.md,ROADMAP.md,D01-RPC-FOUNDATION.md}
docs/TESTING.md (D01 test/ownership section)
docs/pr-artifacts/d01-service-rpc/**/*.md (Markdown plan/evidence only; no keys/binaries)
```

Inline `#[cfg(test)] mod tests` or sibling test modules under `src/service/` or `src/rpc/` permitted. No production code outside these paths. No new root scripts, CI changes, QA router exceptions, core tests, toolchain file, license changes, benchmark path edits or generated Rust checked into Git. Existing user untracked data and historical evidence remain untouched. `#![forbid(unsafe_code)]` stays on Distributed; `build.rs` and test helpers also forbid unsafe. No `#[allow(clippy::...)]` introduced to make gates pass. Generated upstream code uses existing compiler/tool conventions; no hand-edits. Any generated-code lint needing a new suppression is a STOP for explicit review, not global allow.

### 3.2 Dependency decision (exact selected direct releases)

Add only to Distributed manifest. Reuse existing locked releases for the existing crates. Pin direct versions for this initial network/security boundary. New transitive crates resolved once with Cargo and captured in root lock; not a request to upgrade any existing dependency. Do not add new optional feature regimes for D01: all its transport dependencies are normal; default and `--all-features` for this package are identical. A Tonic router has a transitive Axum dependency; that is not authorization to implement a public Axum server. Core normal standalone graph remains isolated.

```toml
# Retain existing [package] and quervant-core dependency exactly.
[dependencies]
quervant-core = { version = "0.1.0", path = "../quervant-core" }
tokio = { version = "=1.53.3", default-features = false, features = ["rt-multi-thread", "macros", "net", "sync", "time", "io-util"] }
tokio-util = { version = "=0.7.20", default-features = false, features = ["rt"] }
futures = { version = "=0.3.34", default-features = false, features = ["std", "async-await"] }
bytes = "=1.12.1"
sha2 = "=0.11.0"
tracing = "=0.1.44"
tonic = { version = "=0.14.9", default-features = false, features = ["transport", "router", "codegen", "tls-ring"] }
tonic-prost = "=0.14.9"
prost = "=0.14.4"

[build-dependencies]
tonic-prost-build = "=0.14.9"
protoc-bin-vendored = "=3.2.0"

[dev-dependencies]
tokio = { version = "=1.53.3", default-features = false, features = ["test-util", "process", "io-util"] }
rcgen = { version = "=0.14.10", default-features = false, features = ["crypto", "pem", "ring"] }
tempfile = "=3.27.0"
```

No `async-trait` direct dependency (service uses sync admission and explicit boxed stream at coarse boundary); no `serde`, CLI, OpenSSL CLI, custom X.509 parser, additional TLS backend, runtime-config PKI or system `protoc` installation. Use Tonic/rustls with ring only and explicit trust roots. Use RustCrypto sha2 digest for leaf certificate fingerprint; no custom hashing/signing/random generator. `rcgen` and tempfile are strictly dev dependencies. `time`/PKI functionality via rcgen test helpers; use rcgen date helper rather than custom certificate encoder. `protoc-bin-vendored` supplies pinned prebuilt host compiler via Cargo, avoiding CI/installer changes or `set_var` unsafe in Rust 2024. Inspect shipped licenses, native build needs, trust roots, crate source and security advisories for the resolved dependency set before shipping (record actual checks against RustSec advisory data or the existing approved audit mechanism; if the data/tool unavailable record BLOCKED, do not install arbitrary versions or claim absence of advisories); do not invent license compatibility or proceed with known unresolved relevant advisories. Ring requires normal host C tooling; if missing, install only existing documented prerequisites or STOP. Vendored binary provenance: record exact crate/source/checksum, resolved host binary path (not user PATH), actual protoc version and license. Never fetch an arbitrary compiler or switch source to Git.

**Resolution rule:** after manifest/build schema edits, run one `cargo metadata --format-version 1 --manifest-path crates/quervant-distributed/Cargo.toml` (without `--locked`, necessary for new dependencies) in the isolated worktree; inspect lock delta. Every old package key `(name,version,source)` remains with same version/source/checksum. Existing package dependency-list additions caused only by newly activated feature dependencies, or textual version/source disambiguation of an unchanged resolved edge, are allowed *only* if explainable by before/after Cargo metadata/graph, no old resolved dependency edge removed/rebound, no existing package update/removal. Such a delta must select FULL in hosted CI. Newly added registry records allowed; root distributed package dependency list adds declared deps. Disallow changes to existing core/objectstore records except lock dependency-edge additions proven purely optional activation with unchanged old features for standalone builds; if unsure D04 STOP. No `cargo update` globally; no manual lock edit. If solver requires changing an existing release or exact selected direct dependency cannot resolve on 1.98.1, D04 HARD STOP with conflict; no version picking by agent. After resolution all commands use `--locked` where supported. The existing additive-lock CI rule is stricter than the resolution policy; if it rejects legitimate new graph edges, accept FULL. Do not manipulate lockfile or split PR to evade QA. Preserve standalone adapter/probe lockfiles byte-identical.

**Source/API references for implementation (verified docs, actual build is mandatory):**

- Tonic 0.14.9: https://docs.rs/crate/tonic/0.14.9 ; feature definitions https://docs.rs/crate/tonic/latest/source/Cargo.toml.orig ; server settings https://docs.rs/tonic/0.14.9/tonic/transport/server/struct.Server.html ; endpoint settings https://docs.rs/tonic/latest/tonic/transport/struct.Endpoint.html ; `Request::peer_certs`, `set_timeout`: https://docs.rs/tonic/latest/tonic/struct.Request.html ; `ServerTlsConfig`: https://docs.rs/tonic/latest/tonic/transport/server/struct.ServerTlsConfig.html ; `Connected`/`TcpConnectInfo`: https://docs.rs/tonic/latest/tonic/transport/server/trait.Connected.html . Read **resolved version** source for precise signatures, timeout behavior and TLS connect info; no fabricated APIs.
- Codec/build: https://docs.rs/crate/tonic-prost/0.14.9 , https://docs.rs/tonic-prost-build/latest/tonic_prost_build/struct.Builder.html (`compile_with_config`), https://docs.rs/tonic-prost-build/latest/tonic_prost_build/struct.Config.html (`protoc_executable`), https://docs.rs/crate/prost/0.14.4 , https://docs.rs/crate/protoc-bin-vendored/3.2.0 .
- Cancellation/tracked task lifecycle: https://docs.rs/tokio-util/0.7.20/tokio_util/task/struct.TaskTracker.html and https://docs.rs/tokio-util/0.7.20/tokio_util/sync/struct.CancellationToken.html . TaskTracker::close allows wait to complete; it does NOT forbid spawning. Our admission close/registration lock supplies that invariant.
- Test PKI: https://docs.rs/rcgen/0.14.10/rcgen/struct.CertificateParams.html and https://docs.rs/crate/rcgen/0.14.10 ; https://docs.rs/crate/tempfile/3.27.0 .
- gRPC timeout/message semantics: https://github.com/grpc/grpc/blob/master/doc/PROTOCOL-HTTP2.md ; https://grpc.io/docs/guides/deadlines/ .
- Coverage reporting: https://github.com/taiki-e/cargo-llvm-cov ; use installed version help, and repository QA policy; report-only command does not accept `--all-features`.

The pinned releases are a reviewed initial selection, not a claim that their combined graph builds against this repository or that all security checks have already passed. Section 4/5 require executable preflight and dependency audit before depending on them. A minor API spelling adaptation is allowed only under D03; no alternate TLS/auth/message design.

## 4. S1 — Baseline admission and pre-implementation correctness gate

### B01 source and branch

Run from existing repo. Do not touch user's working tree, discard changes, clean shared targets, reset main or force push. Create an isolated worktree after verifying remote:

```bash
set -euo pipefail
git remote get-url origin
git fetch origin --prune
# Verify PR 146 and 147 merged to main through gh (or authenticated read-only API).
gh pr view 146 --repo yduchesne/quervant --json state,mergedAt,mergeCommit,headRefOid
gh pr view 147 --repo yduchesne/quervant --json state,mergedAt,mergeCommit,headRefOid
BASE=$(git rev-parse origin/main)
git show -s --format='%H %T %P %s' "$BASE"
# Use actual merged base, not the planning ref as branch start.
# If branch already exists, D02; never overwrite it.
WORK_ROOT=$(mktemp -d "${TMPDIR:-/tmp}/quervant-d01.XXXXXXXX")
EVIDENCE="$WORK_ROOT/evidence"
mkdir "$EVIDENCE"
git worktree add -b dev/distributed-d01-service-rpc "$WORK_ROOT/repo" "$BASE"
cd "$WORK_ROOT/repo"
git status --porcelain=v1
```

Use `git merge-base --is-ancestor` on actual PR merge commit against BASE. For squash merge verify `git diff` of reviewed #147 candidate vs actual merge tree for all QA/source paths and #146 pin, not assume ancestry of #147 head. Confirm F1 line in `decide` and regression methods in `tests/qa/test_classifier.py`, mandatory `rust` status and #147 hosted selected checks PASS at reviewed merge/head. If #147 not merged, D01 execution blocked (D01 matrix entry). If #147 changes beyond F1, inspect actual diff; if relevant behavior differs, D18 STOP. For benign additional main commits, demonstrate all named contracts/manifests/CI/classifier/lock assumptions unchanged or classify exact approved rule, not a vague 'main newer'. Record `BASE`, `BASE_TREE`, merge IDs, #147 tree comparison and head. Use `gh api repos/yduchesne/quervant/rulesets/24886640` read-only to confirm required context `rust`; if unable, record and continue independent local work, don't assert hosted eligibility. Do not alter ruleset.

### B02 environment / scope

Use Rust 1.98.1 and Python 3.12 (QA helper); Git, cargo-llvm-cov and normal host C build tools. Linux/WSL and CI Ubuntu loopback available. No service or host timing setup required. `rustc --version`, `cargo --version`, `rustup show active-toolchain`, `cargo llvm-cov --version`, `cargo llvm-cov --help`, `cargo llvm-cov report --help`, `python3 --version`, `git --version`; check exactly pinned release, components and available loopback. Record disk free and avoid shared build dir corruption; use this worktree's default target or uniquely owned target dir. No cleanup of user's targets/volumes. If disk is low, use non-destructive repo-safe diagnostics and ask approval for any destructive cleanup. No perf-host validation. Verify root is repo, expected manifests, no first-party `rust-version`. Run `python3 tests/toolchain/check_policy.py`. Do not run old compiler. No full baseline Rust tests/coverage. The existing #147 evidence is baseline, not new D01 acceptance.

### B03 source audit / core dependency baseline

Inspect full `AGENTS.md`, guide, W0, DS-001, roadmap, QA policy, current distributed lib/manifests, relevant core exports/limits/PIT, existing test process lifecycle examples (e.g. PR6 separate-process tests), root lock, QA classifier and coverage helper. `git ls-files` and targeted `git grep` for `tonic|prost|grpc|peer_certs|CancellationToken|TaskTracker|ResultStream|RequestContext`, including active `.rs`, `.toml`, `.proto`, test/CI code (distinguish historical docs). No duplicate implementation. Read actual Rust source around discovered matches. Preserve standalone core abstractions; do not touch segment/directory/manifest/reader/search APIs. Record current `cargo metadata --locked --no-deps --format-version 1`, both commands below from BASE, and exact old package record inventory using Python `tomllib`:

```bash
cargo tree --locked -p quervant-core --edges normal,build > "$EVIDENCE/core-default-before.txt"
cargo tree --locked -p quervant-core --all-features --edges normal,build > "$EVIDENCE/core-all-before.txt"
cargo tree --locked -p quervant-distributed --edges normal,build > "$EVIDENCE/dist-before.txt"
```

`EVIDENCE` is an absolute new per-run directory outside tracked source; record location and use same env in later commands. Do not substitute a workspace-wide feature-unified tree for the isolated core graph. Inspect baseline normal/build graph and features; default core must remain equal semantically; `s3` all-feature graph may already have Tokio from existing adapter, do not call that a regression. Diff candidate core package graph by crate identity/edge/features, not printed tree order. Use `cargo tree -e features` as needed. No old-code edits to simplify graphs.

Before implementing, write `docs/pr-artifacts/d01-service-rpc/preflight.md` with the I01–I11 mapping, explicit counterexamples (wrong certificate role even with claimed coordinator metadata; unsupported capability with a full work pool; absent End; blocked producer at expiry; shutdown/register race; shared lock drift; F1 docs+lock route), source/dependency inventory and known unresolved inputs. Mark statuses correctly. Check test harness will run separate processes in ordinary and coverage executions, not depend on network beyond loopback. All of these are observation gates, not approval stops if admitted. Use D03–D18 on a concrete discrepancy.

## 5. S2 — Schema and transport-neutral contract

### 5.1 Protobuf — exact schema to implement

File `proto/internal/v1/control.proto`. Wire package and service are frozen for D01; not public/external HTTP API. The tag numbers, enum numbers and method names below are design decisions. Do not add optional speculative fields. Use numeric `uint32` for protocol/capability IDs to preserve unknown values rather than lossy enum conversion. Proto3 repeated numeric fields use default packed encoding; normal unknown *fields* may be ignored by Prost; required semantics are controlled by explicit version/capability lists. Removed tags must be reserved by future reviewed evolution. No authority, shard, tenant, principal, caller-role, index/query fields or generic bytes payload for arbitrary plans.

```proto
syntax = "proto3";
package quervant.internal.control.v1;

service InternalNodeControl {
  rpc Negotiate(NegotiateRequest) returns (NegotiationReply);
  rpc ProbeTransport(ProbeRequest) returns (stream ProbeFrame);
}

message CallHeader {
  bytes request_id = 1;
  repeated uint32 supported_versions = 2;
  repeated uint32 required_capabilities = 3;
  repeated uint32 optional_capabilities = 4;
  uint32 timeout_ms = 5;
}
message NegotiateRequest { CallHeader header = 1; }

message TransportLimits {
  uint32 max_message_bytes = 1;
  uint32 max_timeout_ms = 2;
  uint32 max_probe_samples = 3;
  uint32 max_sample_bytes = 4;
  uint32 max_interval_ms = 5;
  uint32 max_probe_payload_bytes = 6;
}
message NegotiationReply {
  bytes request_id = 1;
  uint32 selected_version = 2;
  repeated uint32 supported_capabilities = 3;
  repeated uint32 enabled_capabilities = 4;
  uint32 server_role = 5;
  TransportLimits limits = 6;
}
message ProbeRequest {
  CallHeader header = 1;
  uint32 sample_count = 2;
  uint32 sample_bytes = 3;
  uint32 interval_ms = 4;
}
message ProbeStart {
  NegotiationReply negotiated = 1;
  uint32 sample_count = 2;
  uint32 sample_bytes = 3;
  uint32 interval_ms = 4;
}
message ProbeSample { bytes data = 1; }
message ProbeEnd {
  uint32 emitted_samples = 1;
  uint64 payload_bytes = 2;
}
message ProbeFrame {
  bytes request_id = 1;
  uint32 sequence = 2;
  oneof event {
    ProbeStart start = 3;
    ProbeSample sample = 4;
    ProbeEnd end = 5;
  }
}
// Private internal gRPC status detail payload, not google.rpc.Status.
message ErrorDetail {
  uint32 code = 1;
  bytes request_id = 2;
}
```

Fully qualified RPC paths `/quervant.internal.control.v1.InternalNodeControl/Negotiate` and `/quervant.internal.control.v1.InternalNodeControl/ProbeTransport`. Protocol version value 1 independent of service package naming. Capability `1 = NEGOTIATION_V1`, `2 = TRANSPORT_PROBE_V1`. Only these are advertised, sorted `[1,2]`. No claim of search/placement/readiness/streaming-query support; do not allocate later feature IDs. D02+ changes require reviewed additions. No metadata claims of caller identity honored. An unknown RPC is framework UNIMPLEMENTED, not a domain success.

`build.rs` (exact design; use actual documented signatures, no environment mutation):

```rust
#![forbid(unsafe_code)]
fn main() -> Result<(), Box<dyn std::error::Error>> {
    println!("cargo:rerun-if-changed=proto/internal/v1/control.proto");
    let mut config = tonic_prost_build::Config::new();
    config.protoc_executable(protoc_bin_vendored::protoc_bin_path()?);
    tonic_prost_build::configure()
        .build_server(true)
        .build_client(true)
        .compile_with_config(config, &["proto/internal/v1/control.proto"], &["proto"])?;
    Ok(())
}
```

`rpc/wire.rs`: `tonic::include_proto!("quervant.internal.control.v1");`. Generated files in Cargo OUT_DIR only. May expose `pub mod rpc::wire` for internal transport interoperability tests, explicitly document not public application API; no wire imports in `service`. Keep `core_project_name()` unchanged and export `pub mod service; pub mod rpc;`. Verify schema generated both client/server; no manual serialization and no `unsafe { set_var(...) }`.

### 5.2 Types and API shape

Implement types in `service/types.rs` and re-export via `service/mod.rs`. The following signatures prescribe externally relevant shape; private helper names/organization may vary only to satisfy compiler. All `pub` items documented, fields private if validated/authority-bearing; accessors return read-only values. No broad generic architecture. `std`/futures/Tokio types may be used in `service` but no transport-specific types.

```rust
pub const PROTOCOL_V1: u32 = 1;
pub const CAP_NEGOTIATION_V1: u32 = 1;
pub const CAP_TRANSPORT_PROBE_V1: u32 = 2;
pub const SUPPORTED_CAPABILITIES: [u32; 2] = [1, 2];

#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd)]
#[repr(u32)]
pub enum ServiceRole {
    Coordinator = 1, QueryAggregator = 2, IndexingCoordinator = 3,
    SearchNode = 4, PublicationAuthority = 5,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Method { Negotiate, ProbeTransport }
// Validated exactly 16 nonzero (not all zero) bytes; no text parsing ambiguity.
pub struct RequestId([u8; 16]);
// Input may be unvalidated at decoding boundary; validator owns checks.
pub struct HeaderInput {
    pub request_id: Vec<u8>,
    pub supported_versions: Vec<u32>,
    pub required_capabilities: Vec<u32>,
    pub optional_capabilities: Vec<u32>,
    pub timeout_ms: u32,
}
pub struct ProbeInput { pub sample_count: u32, pub sample_bytes: u32, pub interval_ms: u32 }
// Validated private fields (getters). Sorted IDs, not arbitrary caller bytes.
pub struct Negotiated { /* version: u32, enabled: Vec<u32> */ }
pub struct Principal { /* private bounded identifier + authenticated role */ }
pub struct RequestContext {
    // private Principal, RequestId, Negotiated, tokio::time::Instant deadline,
    // child CancellationToken, Method, owned work/per-principal permits.
    // No Clone, no public constructor or user-controlled auth setters.
}
pub struct NegotiationResult {
    // RequestId, selected version, supported/enabled IDs, ServiceRole, TransportLimits.
}
pub struct ProbeSpec { /* checked sample_count, sample_bytes, interval_ms, total_payload */ }
pub enum ProbeEvent {
    Start { /* negotiated result, checked shape */ },
    Sample { sequence: u32, data: Vec<u8> },
    End { sequence: u32, emitted_samples: u32, payload_bytes: u64 },
}
pub type ServiceResult<T> = Result<T, ServiceError>;
pub type ResultStream<T> = std::pin::Pin<Box<dyn futures::Stream<Item = ServiceResult<T>> + Send + 'static>>;
pub trait InternalControlService: Send + Sync + 'static {
    fn negotiate(&self, context: RequestContext) -> ServiceResult<NegotiationResult>;
    fn probe_transport(&self, context: RequestContext, spec: ProbeSpec)
        -> ServiceResult<ResultStream<ProbeEvent>>;
}
```

This is the real first service trait, not a fake placeholder. `FoundationService` implements it using its actual limits/negotiation result and diagnostic stream producer. `ResultStream` is a demand-facing stream (not `Vec`); later query service types and event kinds will be introduced with D07/D12, not generic erased query payloads now. Domain context already supplies authenticated role, request correlation, negotiated capabilities, monotonic deadline, cancellation and per-call policy-derived admission. Tenant/index scope, snapshot choice and distributed work reservations are deliberately not invented; D02/D07 extend the transport-neutral context or create typed owning requests when their W0 contracts are approved. Do not include `Option<String>` placeholders for these authorities. Preserve core query semantics, no public HTTP contract. Internal service is not used as a public search service. No framework DTOs or `tonic::Status` in service code. Domain constructors/validation in `service`; generated request presence/shape mapping in `rpc/codec.rs`. `RequestContext` exposes getters and cooperative check; owned permits inaccessible to callers; no public creation from an asserted role. Authorized in-process application composition is trusted code, not a network authorization mechanism.

### 5.3 Exact validation/negotiation rules

Server supported version set `{1}`, capabilities `{1,2}`. For every method independently, validate:

- Header present, `request_id.len()==16`, not `[0;16]`. Reject all other lengths including 15/17, no truncation. Response uses exact bytes. IDs need not be globally unique in D01; they are correlation only, no retry/idempotency semantics. Never log an unvalidated ID. Validated correlation ID may be rendered fixed 32 hex chars in tracing (not a metric label).
- `supported_versions` 1..=8 entries; `required_capabilities` 0..=16 entries; `optional_capabilities` 0..=16; total capability entries <=16. Every ID >0. Reject duplicates within each list, overlap of required/optional, overflow/over-limit. Accept either order; canonicalize output sorted ascending. No integer truncation or converting unknown enum to zero. Version unknown but >0 may be offered; choose 1 iff present. No common -> `IncompatibleProtocol`. Unknown required -> `UnsupportedRequiredCapability`; unknown optional ignored. `enabled = sorted((required ∪ optional) ∩ supported)`; supported list exactly `[1,2]`. A known optional not required can be enabled; nothing else. Empty required and optional valid on Negotiate. `ProbeTransport` must include 2 explicitly in **required** list; 2 only optional or omitted -> `UnsupportedRequiredCapability`. No remembered session or prior negotiation required; no call bypasses these checks. Unknown extra protobuf fields allowed by protobuf; never interpreted as identity/authority. Future mandatory semantics require new capability/version.
- Request timeout integer 1..=server configured max (`10_000` hard maximum); 0 or >limit -> `InvalidRequest`; no silent unlimited default or clamp of invalid input. Server application deadline begins when handler receives decoded bounded message. Read `grpc-timeout` when present; parse standard 1..8 ASCII decimal digits then one of `H M S m u n` (hours, minutes, seconds, millis, micros, nanos). Reject malformed/duplicate header; checked arithmetic/duration conversions, `0` => `DeadlineExceeded` not unlimited. If absent, explicit body budget still required. Min(body budget, parsed gRPC timeout, server cap), convert to monotonic `Instant` with checked add. Do not trust absolute wall-clock timestamps or grant extra time on a hop. Tonic may reject or terminate transport before handler; that is a transport failure, never fake typed application admission. This is bounded service work from handler entry, not a guarantee of precise network transit accounting. Client enforces separate end-to-end call deadline (§8). No downstream hop in D01; later hops carry remaining duration.
- Probe shape: sample count `1..=128`; bytes/sample `1..=8192`; interval `0..=1000` ms. Checked `u64` multiplication of samples*bytes, <=1,048,576 (1 MiB). Limits may be lowered by server config, never above hard maxima. Invalid count/bytes/interval/overflow/over-budget -> `InvalidRequest` (shape) or `ResourceExhausted` (valid fields whose product exceeds configured total). Do not preallocate whole transcript. Interval is actual spacing between sample generation, first sample immediate after Start admission to queue; no catch-up burst. Diagnostic sample is repeated `sequence % 251` as a byte, exact length; sequence 1..N. Not caller-provided payload, never interpreted as search data. `End` seq N+1, counts/payload exact. Use checked arithmetic even though validated maxima make overflow unreachable; internal invariant violation -> `Internal` not panic. `Start` seq 0. All frames echo same RequestId. `Start` embeds same NegotiationResult plus exact shape. No Progress/event variants beyond schema.

Order (both RPCs): framework TLS and bounded message decode -> extract trusted principal from TLS -> authorize method role -> validate envelope and shape -> negotiate version and required capabilities -> check deadline/shutdown -> nonblocking work admission -> actual application dispatch. Do not consume work permit or invoke service on rejected inputs; auth failure must not reveal capabilities. For multiple invalidities use this order; within envelope: presence/ID/lists/timeout/shape structural validation first, then version, then required caps, then method-required cap, then timeout exhaustion and admission. A transport may reject malformed/oversized request before app auth or mapping; prove no dispatch. Test rejection while capacity is full must still give incompatibility/unsupported error for structurally valid unsupported request (application pool full, not saturated HTTP/2 transport). Every method uses same admission function; do not duplicate policy per handler.

### 5.4 Typed errors and exact mapping

`service/error.rs`: stable `#[repr(u32)] enum ErrorCode`, `ServiceError { code, request_id: Option<RequestId> }` private fields/read-only accessors, `Display` fixed short ASCII message per code; `std::error::Error`. No raw user text, TLS private errors, strings from library, certificate info or secret Debug. Define only D01 codes. Later owners add new typed domain error codes (snapshot expired, conflict, budget, incomplete shards, ambiguous mutation) with reviewed mapping, not fabricated operations today.

| ID | Domain code / fixed message | Tonic gRPC code |
|---:|---|---|
| 1 | InvalidRequest / `invalid request` | InvalidArgument |
| 2 | Unauthenticated / `authentication required` | Unauthenticated |
| 3 | Forbidden / `operation forbidden` | PermissionDenied |
| 4 | IncompatibleProtocol / `incompatible protocol` | FailedPrecondition |
| 5 | UnsupportedRequiredCapability / `unsupported required capability` | FailedPrecondition |
| 6 | ResourceExhausted / `resource limit exceeded` | ResourceExhausted |
| 7 | DeadlineExceeded / `deadline exceeded` | DeadlineExceeded |
| 8 | Cancelled / `request cancelled` | Cancelled |
| 9 | Unavailable / `service unavailable` | Unavailable |
| 10 | Internal / `internal error` | Internal |
| 11 | UnsupportedOperation / `unsupported operation` | Unimplemented |
| 12 | IncompleteStream / `incomplete stream` | DataLoss (local client transcript error; never used to fake a server response) |

Numeric zero and other codes invalid to D01 decoder. `rpc/codec.rs` maps known service errors with `tonic::Status::with_details(code, fixed_message, ErrorDetail::encode_to_vec().into())`; opaque internal detail bytes, documented not Google standard status envelope. Empty `request_id` only for errors before ID has been validated/authenticated, otherwise exact 16 bytes. No arbitrary error detail size: max encoded <=64 bytes; cap received details at 64 before decode. If remote details present, require decode success, known numeric domain code, gRPC code matches mapping, request ID either absent (only early rejection) or equals current request; otherwise client `ProtocolViolation`/IncompleteStream (never success). If detail absent, preserve `TransportFailure` with gRPC code classification; TLS/connect/transport timeout/reset errors are distinct from authenticated service errors. Do not guess application code from string. `CallError` enum `Remote(ServiceError)`, `Transport(TransportFailure)` (`Connect`, `TlsOrConnect` as opaque category when Tonic doesn't distinguish, `Status(tonic::Code)` within rpc only, `Deadline`, `Closed`), `ProtocolViolation` (fixed typed reason, maps to IncompleteStream when reporting to domain). Avoid storing/logging raw status messages from peer. Client validates successful response too (§8). Status `OK` alone is never stream success. No HTTP mappings implemented D01; later adapter maps same stable domain codes to documented HTTP status rules, no duplicate domain errors.

## 6. S3 — Authentication, admission and bounded diagnostic service

### 6.1 Identity and role binding

`rpc/tls.rs` defines owned `ServerTlsMaterial { cert_chain_pem, key_pem, client_ca_pem }` and `ClientTlsMaterial { cert_chain_pem, key_pem, server_ca_pem, expected_dns_name }` with private fields/constructors; reject empty and each PEM blob >65,536 bytes before TLS parser. No `Debug` derive revealing bytes; errors fixed. Files supplied by caller, do not read ambient env credentials or fetch certs. No insecure testing option in production. Test fixture runtime generated; no actual keys committed. Use Tonic `ServerTlsConfig::new().identity(Identity::from_pem(...)).client_ca_root(Certificate::from_pem(...)).client_auth_optional(false).timeout(Duration::from_secs(3))`. Validate config before starting listener service; TLS errors abort startup, no plaintext fallback. Client uses `ClientTlsConfig::new().ca_certificate(explicit_server_ca).identity(client_identity).domain_name(expected_dns_name)` with `https://` endpoint only. DNS name nonempty ASCII, <=253 bytes, no wildcard from config, host role identity bound by designated CA and SAN; no native/public roots and no verification bypass. Require explicit DNS name; test `localhost` SAN with 127.0.0.1 address. No trust on first use. TLS library verifies validity/chain/usage/hostname; application does not parse/trust CN/SAN roles or CA subject. D01 static cert enrollment, no live rotation/revocation automation; later ops must define issuance/renewal/revocation. Credentials provisioned out of band; never claim TLS trust establishes cluster membership or shard ownership.

`service/admission.rs` accepts immutable `PeerBinding { fingerprint: [u8;32], principal_id: String, role: ServiceRole }` from trusted operator config; validate 1..=64 bindings, principal ID 1..=64 ASCII `[A-Za-z0-9_.-]`, unique fingerprint, unique principal ID, nonzero fingerprint. Reject duplicates even same role; no dynamic binding edits. `rpc` adapter obtains `Request::peer_certs()` from the TLS transport, **only first leaf** from nonempty chain, reject more than 8 certs or leaf >65,536 bytes after framework handshake. Compute `sha2::Sha256::digest(leaf.as_ref())` exactly over DER, use vetted crate; never trust chain issuer fingerprint, metadata, caller `principal` or role string. Certificate fingerprint is not a secret MAC; ordinary exact map equality sufficient. `AuthRegistry::authenticate_leaf(der)` crate-private constructs private `Principal` only if binding exact. Missing cert/unknown valid TLS leaf -> Unauthenticated. Bad/no CA/client cert usually fails handshake before handler; client sees transport failure and service dispatch count unchanged. Valid identity but wrong role -> Forbidden. Same binding all connections; per-principal limits share one semaphore regardless of connection. No fake network constructor of `Principal`.

Endpoint is fixed `ServiceRole::SearchNode` **transport** endpoint in D01 (not cluster-ready search node). Role table, both methods:

| Authenticated role | Negotiate | ProbeTransport |
|---|---|---|
| Coordinator | allow | allow |
| QueryAggregator | allow | allow |
| IndexingCoordinator | allow | allow |
| SearchNode | deny | deny |
| PublicationAuthority | deny | deny |
| Missing/unknown binding | reject authentication | reject authentication |

Roles are internal semantic enum; not a request field. Unknown certificate with forged role metadata denied; allowed identity cannot elevate to future admin or publication API (not registered). No anonymous health/reflection service. Negotiation response `server_role=4`, meaning only D01 endpoint role designation. Actual Coordinator/Authority/public interfaces later get their own explicit role table and TLS config; do not silently reuse this table for other methods or allow all roles.

### 6.2 Admission/limits and context ownership

Define `RpcLimits` / domain `TransportLimits` (separate operator server config and advertised wire shape). Defaults/hard bounds:

| Limit | Default | Accepted config range / invariant |
|---|---:|---|
| Message (encoded protobuf bytes, each direction) | 16,384 | fixed D01, Tonic max decoding & encoding on both server/client; gRPC header overhead separate; no compression |
| Header list | 8,192 | fixed server HTTP/2 limit; client also set if API supports exact knob per D03, record |
| App budget ms | 10,000 | 1..=10,000 |
| Probe count | 128 | 1..=128 |
| Bytes/sample | 8,192 | 1..=8,192 |
| Interval ms | 1,000 max | 0..=1,000 max (zero only immediate) |
| Total diagnostic payload | 1,048,576 | 1..=1,048,576; need not cover all count×bytes combinations |
| Live accepted TCP connections (includes TLS handshake) | 16 | 1..=64 |
| Concurrent HTTP/2 streams per connection | 8 | fixed 8 |
| Global active application work | 16 | 1..=64 |
| Per-principal active work | 4 | 1..=global active, max 64 |
| App queue | 1 | fixed, mpsc capacity 1; reserve before creating a frame |
| TLS handshake / client connect | 3 s | fixed |
| HTTP/2 initial stream / connection windows | 65,536 / 262,144 bytes | fixed server and default client, adaptive off; test client can lower windows to 16,384 / 32,768 for real backpressure test, never raise above defaults |
| Connection max age / grace | 60 s / 2 s | fixed initial safety limit, no unbounded idle accepted sessions; no transparent app retry |
| HTTP/2 keepalive interval / timeout | 20 s / 5 s | fixed |
| Client service buffer / concurrency | 8 / 8 | fixed per channel; no unbounded channel pool |
| Shutdown wait | 5 s | testable bound for cooperative drain, report error if unmet; no success while producer alive |

Reject invalid server configuration at construction, including zero where nonzero required, per-principal >global, empty/malformed TLS config. No network binding before configuration validation. Bound message decode at Tonic (`max_decoding_message_size`, `max_encoding_message_size`), do not accept/enable compression; apply header/window/concurrency limits through framework. Bound application Vec allocations after message limits and count checks. Use exactly one global `Arc<Semaphore>` and one semaphore per bounded principal, `try_acquire_owned` (no waiter queue), global then principal; if second fails immediately drop global. Overload -> ResourceExhausted. Context owns both permits, no cloning. Unary releases on all exits; probe producer receives context and holds permits until it stops (including error/deadline/cancel/blocked send). Transport-level concurrent-stream/connection caps bound remaining response envelopes even when producer has completed. Reject work when shutting down -> Unavailable before dispatch; for already admitted calls -> Cancelled unless deadline already expired (deadline wins). No transparent retries, no permit refund model for future cluster budgets. Use private `RequestContext` creation by `Admission::admit(verified_principal, Method, HeaderInput, [ProbeInput], deadline_header, shutdown)` after checks. Type result contains checked `ProbeSpec` only for Probe; for clarity private methods `admit_negotiate`, `admit_probe` share one helper not duplicated validation. The trait receives already-admitted context/spec; domain method checks method/identity consistency and cooperative cancellation before any output, not another role map.

Use `tokio::time::Instant` monotonic clock, per-call child `CancellationToken` of service shutdown token. `context.check_live()` returns DeadlineExceeded if now>=deadline, then Cancelled if token cancelled, else OK. No lock held across await. `Principal` and context getters private authority fields; `pub(crate)` trusted adapter only. `Method` and limits validated at construction. `FoundationService` owns immutable config, `Admission`, bounded statistics, and lifecycle state. A single synchronous mutex protects `closing` and `TaskTracker` registration (not stream work). `close()` under lock sets closing and cancels shutdown token, closes tracker; `open_probe` under same lock rechecks live/closing before spawning. A context admitted just before shutdown but not registered cannot start after close: release permits, fail Cancelled. No poisoned-lock recovery that would bypass admission; fail Internal/Unavailable, no spawn. No `TaskTracker::close` alone as guard. `close` idempotent; no reopen in D01. No global static state or Tokio runtime created by library.

### 6.3 Bounded producer — prescribed algorithm

Implement one finite producer in `service/probe.rs`, called only by `FoundationService::probe_transport`. Use `tokio::sync::mpsc::channel::<ProbeEvent>(1)`; no unbounded channel, precomputed transcript or channel of entire batch. The producer is one `TaskTracker::spawn` per admitted probe; one owned permit reservation before creating a frame; task tracked until exit. The returned `ResultStream<ProbeEvent>` wraps the receiver and a drop guard cancelling the per-call token. It has access to the same monotonic deadline and a shared tiny terminal state. Do not spawn a task per sample, use a blocking sleep, detach an untracked job, or hold locks across awaits. Use `futures::Stream`/`poll_next` and `Receiver::poll_recv`; `Pin::new` only for Unpin fields; no unsafe pin projection.

State: `ProducerOutcome = Running | Completed | Failed(ErrorCode)` in `Arc<std::sync::Mutex<...>>` (short lock, no await). Producer owns a guard that sets Failed(Internal) if dropped/unwound while Running and releases permit; no panic crosses boundary as success. Guard never logs secrets. If lock poisoned, treat as Internal. Counters below record actual work. On normal producer exit set terminal outcome before dropping sender and context. If receiver vanished, release work and record cancelled; no attempt to send terminal to a closed channel. Consumer `Drop` cancels token and drops receiver; sender `closed`/reserve failure terminates producer. Producer uses deadline/cancellation aware wait for interval and capacity. `tokio::select! { biased; deadline; cancellation; sender.closed(); reserve/sleep }` or equivalent explicit ordering, recheck `context.check_live()` after each await and before send. Never wait on a full channel without selecting deadline/cancellation. Only build sample bytes **after** `reserve` succeeds. One permit/queued frame total in app queue, plus currently held/encoded frame by Tonic; no retained copy of prior samples. Transport may buffer finite data outside app queue; exact RSS not claimed.

```text
check_live; emit(Start seq=0 via reserve-before-build)
for seq in 1..=N:
    if seq > 1: cancellable sleep(interval) (no catch-up)
    check_live
    reserve one channel slot, racing deadline/cancel/receiver close
    check_live
    allocate exactly sample_bytes; fill byte seq % 251
    send via reserved permit; increment emitted counters only after send
check_live
reserve one slot, race cancellation/deadline/close, recheck live
send End(seq=N+1, emitted=N, payload=N*size)
mark Completed; drop sender + owned context, release work
```

On any failure before successful End, **do not enqueue a success End**. Set terminal Failed with typed reason, drop sender, context and any unused slot. For failure while a channel frame is buffered, receiver discards pending frames on observing Failed/expired/cancelled (may already have delivered earlier ones), emits exactly one `Err(ServiceError)` then EOF. This maps to terminal gRPC Status. If consumer blocked at transport window when deadline fires, producer must still terminate/release permits; terminal status delivery may be delayed until writable or transport closes. Never promise immediate terminal delivery to a non-reading client. Receiver checks live/deadline and terminal state before and after each poll result; wake via sender close for producer terminal, via a pinned sleep to deadline and a token cancellation future (use `Box::pin` as needed) while awaiting. After End has been received by receiver, accept clean EOF only if Completed; failure/cancel/deadline before clean transport completion cannot be advertised as success by client. End may already be on wire when the transport breaks; client verifies clean EOF. Consumer drops after terminal, returns `None` on subsequent polls; never emits another error/end/data. Unexpected channel close without Completed+End -> Internal/IncompleteStream, not successful EOF. If `Completed` set just after sending End, receiver must wait for sender close/terminal rather than assume race failure; do not let a timer race return false success. Normal end and cancel precedence: deadline at/after boundary wins while live work remains, cancellation next, success only after checked send and recorded outcome; after Completed producer no more work. Client must still check its own deadline/EOF.

`ServiceStats` read-only bounded counters for operators/test observation (no new remote RPC): total dispatched negotiate/probe, active application work, active producers, peak active producers, samples enqueued, samples received by application stream adapter, successful producer completions, deadline/cancel/internal stops; active/peak accepted connections from transport. Atomics for counters (saturating cumulative counters, checked decrement via owning RAII), no per-request maps. Statistics are diagnostic not authoritative cluster accounting. Increment dispatch only once on actual service invocation after admission; producer count on task registration and guard drop, release observable even if channel blocked. Expose immutable snapshot API on service/server handle for embedding process; no network admin endpoint. Test snapshots of related counters at quiescent barriers (don't assert a concurrent non-atomic multi-counter snapshot is linearizable). Unit tests inspect one-slot capacity using actual producer/receiver, not a dummy queue. Add `tracing` spans/events at admission/terminal, one bounded event per request/stream completion, method name/role/outcome/correlation ID/aggregate samples/bytes. Do not log per-frame or certificate fingerprint/principal name, credentials, header payloads, raw statuses, arbitrary network addresses. No subscriber in library; embedding process owns. No new exporters, telemetry benchmark; later D15 qualifies production overhead.

## 7. S4 — Real Tonic server transport

### 7.1 Bounded accepted connections

`rpc/incoming.rs`: own `tokio::net::TcpListener`, connection semaphore, shutdown token. Implement a `Stream<Item=Result<BoundedIo, std::io::Error>>` via `futures::stream::unfold` or explicit state (one accept future in flight). Acquire an owned connection permit **before** calling listener.accept, select shutdown while waiting and while accepting; no spawn per pending accept. A permit may be held by one pending accept (counts toward reservation; not reported as live accepted connection), returned if accept cancelled/error. On accepted `TcpStream`, set `set_nodelay(true)`; wrap in `BoundedIo { tcp, permit, active_guard }` which implements Tokio `AsyncRead`, `AsyncWrite` by delegating `Pin::new(&mut self.tcp)` and implements Tonic `Connected` with **exact** `type ConnectInfo = tonic::transport::server::TcpConnectInfo` delegating `Connected::connect_info(&tcp)`. This type identity matters: Tonic's TLS `Request::peer_certs` expects `TlsConnectInfo<TcpConnectInfo>`. No fake extension of peer certs. Retain permit for IO lifetime, including TLS handshake, release on every drop/error. `poll_shutdown` delegates, ownership released on Drop. Do not use `serve(addr)` (would bypass connection cap) or `TcpListenerStream` without permit. On accept error propagate once and terminate incoming (or STOP if Tonic cannot surface it; no busy retry loop). Kernel backlog and framework buffers are not app queues; do not claim exact kernel memory bound. Cap TLS handshake duration (3 s) so a peer holding raw TCP doesn't permanently occupy a slot. No global `unsafe` socket APIs.

### 7.2 Server configuration and composition root

`rpc/server.rs`: `RpcServer::new(config: ServerConfig) -> Result<RpcServer, StartupError>` validates all material, roles and limits, builds `FoundationService` with admission/trackers. `RpcServer::serve(self, listener: TcpListener, shutdown: CancellationToken) -> Result<(), ServerError>` (or same semantic split `prepare` + `serve` if Tonic builder consumes self; no unvalidated listen path). `stats_handle(&self)` returns clonable read-only diagnostic handle before serving. Caller binds listener only after config validation; production root never silently binds all interfaces. Test binds 127.0.0.1:0. `serve` owns actual Tonic builder, registers **only** generated `InternalNodeControlServer`. No plaintext variant, no reflection/health server, no public endpoints or direct service trait registration bypass. Configure:

- TLS as §6.1. Use builder `.accept_http1(false)`, `.max_concurrent_streams(Some(8))`, `.concurrency_limit_per_connection(8)`, `.load_shed(true)`, `.http2_adaptive_window(Some(false))`, `.initial_stream_window_size(Some(65_536))`, `.initial_connection_window_size(Some(262_144))`, `.http2_max_header_list_size(Some(8192))` (verify exact parameter type), `.max_frame_size(Some(16_384))`, `.http2_keepalive_interval(Some(Duration::from_secs(20)))`, `.http2_keepalive_timeout(Some(Duration::from_secs(5)))`, `.max_connection_age(Duration::from_secs(60))`, `.max_connection_age_grace(Duration::from_secs(2))`, `.timeout(Duration::from_secs(12))` outer handler guard. Use exact resolved API. Incoming wrapper sets TCP_NODELAY because Tonic builder's option is ignored with custom incoming. Do not enable compression. `InternalNodeControlServer::new(adapter).max_decoding_message_size(16384).max_encoding_message_size(16384)`. Wire errors from framework may have no ErrorDetail; record status classification, never pretend these are typed app errors.
- `serve_with_incoming_shutdown(incoming, signal)` on prepared listener. Server shutdown initiates `FoundationService::close()` (shared mutex prevents new spawn) before signaling transport drain. Do not stop polling drain merely because shutdown token fired: continue to poll server future until drain/error or bounded 5s deadline. `TaskTracker::wait` must finish before successful return. On serve error also close service, cancel tasks and wait bounded; return typed ServerError. No detached app task; failure to drain in 5s returns failure and caller must tear down owning runtime/process, no clean shutdown claim. Test child joins its server task and exits; no retry/reopen. Tonic owns network task internals; document app task cleanup distinct from library/kernel teardown. Connection max age/grace and finite client deadline limit stalled connection; later operational design owns graceful failover. No background server beyond caller's future.

`InternalNodeControl` generated trait adapter uses Tonic's generated async trait annotation. Each method does the same pipeline from §5.3 (capture verified leaf, validate request presence/body, parse timeout once, `Admission`, dispatch). `ProbeTransportStream = Pin<Box<dyn Stream<Item=Result<wire::ProbeFrame,tonic::Status>> + Send + 'static>>` maps domain stream frame by frame with `futures::StreamExt::map`; do not spawn extra forwarding task or create second channel. Map fixed bounded domain frames, verify `encoded_len() <= 16384` prior to emit as invariant; framework also enforces max. For unary verify response encoded length likewise. Status on mapping error terminates stream and drops source immediately; use explicit small wrapper if needed to guarantee fused terminal behavior, not a naïve map continuing after Err. Capture the validated RequestId and checked shape before moving the owned RequestContext into the service/producer; the response adapter uses that ID on every frame, not an ambient request field. Retain all request IDs/sequence and validate no extra payload. No work dispatch on unsupported method/version/capability. Real server default dependencies/build unchanged except Distributed crate/lock.

## 8. S5 — Real client, end-to-end deadlines and transcript validation

`rpc/client.rs`: `RpcClient::connect(ClientConfig) -> Result<Self, CallError>` explicit `https://` endpoint/identity/CA/expected DNS, validates config before constructing Tonic Endpoint, actual TLS connect with 3s bound. Use `.connect_timeout(3s)`, outer `tokio::time::timeout(3s, endpoint.connect())`; `.buffer_size(Some(8))`, `.concurrency_limit(8)`, fixed windows default 65,536/262,144 and adaptive off, max frame/header settings as available in chosen Endpoint (D03; record any framework-enforced fallback if knob name differs; no unbounded buffer). Client optionally accepts **lower** window sizes >=16,384 stream and >=32,768 connection and <=defaults; used for real diagnostic/slow consumer, not an unbounded setting. No auto reconnect loop, retry/backoff, hedging or pool. A Tonic channel may transparently manage physical connection as framework behavior; code never retries a failed application RPC, no retry policy configured. Generated client max encode/decode same 16,384; compression disabled. Require verified peer server DNS by CA; no fallback to IP/CN or accepting all certs.

Public wrapper methods (internal API):

```rust
impl RpcClient {
    pub async fn negotiate(&mut self, header: HeaderInput, call_timeout: Duration)
        -> Result<NegotiationResult, CallError>;
    pub async fn probe_transport(&mut self, header: HeaderInput, spec: ProbeInput,
        call_timeout: Duration) -> Result<ProbeReader, CallError>;
}
impl ProbeReader {
    pub async fn next_event(&mut self) -> Result<Option<ProbeEvent>, CallError>;
}
```

`call_timeout` >0 and <=12s, checked `Instant::now()+timeout` at entry (includes queue, RPC, response consumption, not preceding connect). Header timeout is server work budget and remains independent (can be shorter than caller time); `Request::set_timeout(remaining)` before sending; apply client `timeout_at` to awaiting RPC and to every subsequent streaming message against the *same* absolute local deadline, never refresh per frame. On timeout drop underlying RPC future/stream and fail typed local Deadline; cancellation by dropping reader or aborting caller task drops actual transport stream. No leaked reader task. Client returns fixed errors, never logs raw peer details. `ProbeReader` owns `Option<tonic::Streaming<wire::ProbeFrame>>` to explicitly take/drop on terminal. Caller may use raw generated transport stubs for wire conformance tests but production clients use wrapper. Validate input through shared domain envelope syntax helpers (not trust server admission); raw test bypasses wrapper to test server rejection. Wrapper need not reject unsupported required capability locally, send to server. If client shape structurally invalid fail InvalidRequest before network, but verify server raw path separately. No self-created authenticated principal on client.

Independent response validation:

- Negotiate: message present; request ID exact; selected version 1 and present in offered list; server role exactly 4; advertised supported caps sorted unique nonzero, 1..=16 entries including capability 1; D01 server emits exactly `[1,2]`, but the client may receive additional future advertised IDs (never grant unrequested semantics); enabled sorted unique and exact requested supported intersection, all required included; client must not activate a capability outside its implemented local set `{1,2}` (if a server enables an unknown requested ID, fail ProtocolViolation rather than assume semantics); `limits` present and valid within D01 hard bounds. Reject malformed/inconsistent success reply, unknown mandatory capability, wrong correlation, version, limits, role. No storing session/auth grant. No use server reply to enlarge client's limits. Client future versions must define evolution explicitly.
- Stream state stores requested header/spec, returned verified negotiation, expected next seq/count/byte total and one terminal state. NeedStart: frame seq0, correct ID, oneof Start present, embedded negotiation independently validated, shape exact and within advertised limits. Samples: exactly seq1..N, bytes length==requested, each byte `seq % 251`, correct ID, no duplicate/gap/extra. End: only after N, seq N+1, counts/payload exact, same ID; **do not yield End to caller until one more `Streaming::message()` returns clean `Ok(None)` before caller deadline**. If extra data/error/timeout/unexpected EOF before valid End, return one `CallError` and drop stream. After validated End yield End exactly once; next returns `Ok(None)`, further calls also None. On any error, return Err once, terminal; subsequent calls `Ok(None)` but caller already got error, not completion. Keep `completion` state distinct for API docs; user only treats successfully yielded End as success. Missing Start/oneof/invalid sequence or ID/payload/protocol is ProtocolViolation/IncompleteStream. On remote Status error decode details per §5.4 or classify transport; no synthesized End. End followed by transport error is failure. Framework may deliver gRPC Status before trailers/connection loss: verify actual behavior; Tonic 0.14.9 source has explicit non-clean trailers handling; test malformed/aborted streams via real fixture and raw unit frame validator. No catch-and-resume, no default successful result. Dropping before End intentionally cancels not success.

Trace client request correlation only on valid envelope, record terminal kind; do not log PEM, role binding, body, response data or raw status strings. Test helpers may observe typed code, not stringify raw secrets.

## 9. S6 — Test infrastructure: real process boundary, not in-process emulation

### 9.1 Tests and dependency-free process control

Use `tests/rpc_contract.rs` for public contract/wire/client transcript tests where appropriate; use inline unit modules for private state and deterministic paused-time tests. Use `tests/rpc_process.rs` for real TCP/mTLS. All parent acceptance test functions are ordinary (not ignored), run under `cargo llvm-cov --all-targets` and hosted default/all-feature suites. The *only* ignored test introduced by D01 is a named subprocess entry point `d01_child_server` invoked explicitly by each parent. It is an implementation harness, not a skipped acceptance scenario. Keep it in the same integration-test binary and use `std::env::current_exe()`; do not recursively invoke Cargo or use a separate uninstrumented binary.

Test helper files `tests/rpc/{mod.rs,pki.rs,process.rs,fixtures.rs}`. `rpc_process.rs` declares `mod rpc;` and uses that support. Avoid name collision with `quervant_distributed::rpc` by explicit alias. Each parent gets a fresh `tempfile::TempDir` and independent PKI/child process, never a fixed port or global service singleton. Use OS-assigned `127.0.0.1:0`; child binds after config validation and reports exact actual address. No test uses public AWS/network, Docker/Podman, etcd, RustFS, DNS beyond TLS hostname verification on loopback, benchmark acquisition, fixed shared port, or real customer credentials.

PKI generated **at runtime** with rcgen ring backend, never handwritten cryptography or committed private keys. Generate two independent test CAs (trusted A, untrusted B) and leaf cert/key pairs signed by A for server (`localhost` DNS SAN, ServerAuth EKU) and each principal role (ClientAuth EKU; distinct key+serial, role not inferred from name). Generate extra valid CA-A leaf not enrolled; extra leaf signed by B; expired leaf signed by A; wrong DNS server leaf signed by A. Use CA BasicConstraints CA, appropriate signing usages, leaves non-CA with digital signature/key usage and exact EKU. Use rcgen API `CertificateParams`, `KeyPair`, `Issuer`/`CertifiedIssuer`, `self_signed`/`signed_by`, `der`, `pem`; use fixed broad test validity dates e.g. 2020-01-01 to 2040-01-01 and expired 2020..2021, verify actual host date is within valid test window before tests; no environment clock mutation. Record only fixture type, never secret bytes. CA/server/client private files exist only in parent-owned temp dir, Unix mode 0600 for private files (explicitly set Unix temp directory permissions 0700); no copying into logs/artifacts. Parent derives allowlist leaf DER fingerprints with RustCrypto sha2 using actual generated DER. Child loads exactly fixture paths, config limits, role bindings; do not use user paths or ambient credential env. Can generate all PKI per parent or a parent-local shared fixture; never reuse across processes from global temp names. Tests may use a valid CA-B server to test wrong trust root; production client never skips verification.

**Process protocol (test-only, never an RPC):** parent spawns its test executable with args `--exact d01_child_server --ignored --nocapture --test-threads=1` (confirm exact libtest name with source/test output; no filter matching another test). Child fixture root passed in `QUERVANT_D01_CHILD_DIR`; config as fixed fixture file or typed test-only env values `QUERVANT_D01_MAX_CONNECTIONS`, `QUERVANT_D01_MAX_ACTIVE`, `QUERVANT_D01_PER_PRINCIPAL`, `QUERVANT_D01_MAX_TIMEOUT_MS`, `QUERVANT_D01_MAX_PROBE_PAYLOAD_BYTES`, `QUERVANT_D01_SERVER_VARIANT`. Only child entry reads these, not production server. Prefer ordinary test fixture files for PEM and fixed role binding inventory; parse strictly, no external file names in untrusted RPC. Child constructs actual `RpcServer` and `FoundationService`, calls real `serve`, one Tokio runtime, no stub service or alternate auth implementation. Child reports `D01_READY pid=<pid> port=<port>` after `RpcServer::new` and `TcpListener::bind`; validates actual nonzero port; parent accepts only one line and confirms child's PID equals `Child::id` and differs from parent PID. Readiness is transport binding, not shard readiness. Parent establishes actual TLS Negotiate before a scenario that needs connected state. No blind fixed startup sleeps. If test expects startup failure, use a separate fixture and bounded child exit, not a false READY.

Parent holds piped stdin/stdout, reads line protocol asynchronously (`tokio::process::Command`, `tokio::io::{AsyncBufReadExt, AsyncWriteExt}`; bounded read per line, bounded number of lines). Child control input exact `SNAPSHOT\n` -> one `D01_STATS key=value ...` with integer service/connection counters from production read-only handle; `STOP\n` or EOF -> cancel shutdown, join `serve`, print `D01_STOPPED active_work=0 active_producers=0` only after actual successful drain, exit success. Use test-only pipe control loop, no test-only service port or fake timeout/cert bypass. Child stdout/stderr capture bounded (e.g. 256 KiB total per stream, fail if exceeded, drain concurrently to prevent deadlock), parse only exact sentinels, ignore bounded libtest wrapper lines. Do not emit sensitive config. Use one STOP, await exit <=8s; if timeout, kill exact owned child and reap, test FAIL with cleanup evidence. Intentional crash scenario explicitly kill exact child after Start/sample barrier, reap, test client failure and classify expected crash (no clean stop claim); no killing other processes. Use RAII child guard with `kill_on_drop(true)` and explicit kill/wait on every error path; on panic/unwind ensure cleanup/reap via owning helper. Do not leave children on host or rely solely on temp-dir deletion. Parent-side test watchdog per scenario <=30s, outer test group <=180s; no infinite sleeps/retries. Use readiness/snapshot polls <=25ms intervals with absolute watchdog, no timing benchmark. For expected connect after closing a connection, wait observable active count then one new connect; no retries for failed application RPC. Record exact child PID separation, actual clean/intentional-crash exits, test names, and counters (no PEM).

**Coverage:** use the same test executable from instrumented run, inherit `LLVM_PROFILE_FILE`/runtime environment rather than constructing replacement paths, ensure filename pattern yields distinct process profiles (e.g. includes `%p`; inspect actual tool behavior). Parent does not run `cargo test` to spawn child. Clean child exits must flush instrumented data; verify at least one new child `.profraw` from successful server path and report nonzero source-line coverage for `rpc/server.rs`, `rpc/tls.rs`, `rpc/incoming.rs`, `service/admission.rs`, `service/probe.rs`, `rpc/client.rs` as applicable, not just client lines. Intentional SIGKILL need not flush its own profile, but all kill-path assertions must execute and a clean child covers server paths. Do not weaken `check_coverage.py`, omit generated/test files using new regex, merge arbitrary stale profiles, or count child helper as an unexecuted test. If profile attribution cannot be established, follow D10. Do not report 100% merely from original six lines of `core_project_name`; audit all new compiled production modules and generated/excluded code using actual report. Build script codegen exercised during compilation; document normal tool exclusions rather than inventing denominator. Verify test-only helper not included in production build/runtime dependency graph.

### 9.2 Test discipline

Implement new tests before or alongside the targeted code they exercise. For new negative cases, demonstrate a plausible incorrect behavior would fail (e.g. mutate expected response sequence in literal fixture, wrong role admitted, omit End, do not release permit, changed checksum routing), not introduce intentional defective production code on branch. At least one focused red-first check for admission-before-dispatch and transcript missing terminal when feasible, record result or explain compile dependency. Avoid mutation-testing infrastructure or external fuzz crates. Use actual production constructors/validators/producer; mocks only for interaction boundary or time, deterministic unit inputs, no mock of TLS/codec in network tests. Unit-only transcript fixture inputs are hand-authored independent responses, not a production fake server. Paused time `#[tokio::test(start_paused = true)]` uses current-thread runtime; explicit gates/yields and `advance` for deadlines/spacing, no sleeping wall-clock for unit tests. Observe snapshots at barriers; choose fixed generous watchdog for real network tests, not assertions of latency percentiles.

## 10. Required test matrix and evidence mapping

Use the IDs below in test names/comments and `test-traceability.md`. Several rows may share a test body with named subcases, but each required observation must have an assertion and receipt. No row is complete on compilation alone. `U*` unit/contract (in-process); `W*` wire codec/client transcript unit or contract; `N*` real network/cross-process, `Q*` quality/architecture and `H*` hosted. Mark both implementation and actual execution separately. All test scenarios must pass under the single compiler. Test matrix is not a minimum numeric count to game; add precisely the cases below and retain previous unit test. If invariant cannot be proven using approved seam, D18 STOP, no invented production backdoor.

### 10.1 Unit and deterministic contract tests

| ID | Exact scenario / independent expected assertion | Invariants |
|---|---|---|
| U01 | Preserve `depends_on_standalone_core` wrapper; original expected `quervant-core`. No service initialization to invoke it. | I01 |
| U02 | Public domain `InternalControlService` trait can be used with only service types (compile fixture `Send + Sync`, stream `Send + 'static`, `RequestContext` not publicly constructible or Clone; verify source privacy); domain code import audit no tonic/prost/wire/http; no unsafe. | I02 |
| U03 | Binding validation: 1 and 64 valid unique peers accepted, 0/65 rejected, duplicate fingerprint same/different role, duplicate ID, zero digest, empty/65-char/unicode/space ID rejected. Use synthetic fingerprints in trusted-config unit inputs; do not mock TLS in integration. | I03/I07 |
| U04 | Auth leaf exact hash with known SHA-256 bytes using RustCrypto published vector/fixture, lookup exact binding, wrong DER byte, missing/empty/oversize leaf, chain over limit; matching CA fingerprint not sufficient. Private constructor never reads metadata. | I03 |
| U05 | Literal role table for both methods × all five roles, unauthenticated distinct. Wrong authenticated role Forbidden; no permit/dispatch. | I03/I05 |
| U06 | Configuration bounds: all allowed max/min values, zero/nonzero constraints, per-principal > global, invalid/oversized/missing PEM, wrong client/server trust identity config rejected as appropriate at construction or handshake, no plaintext URI or empty/wildcard DNS. No listen path on invalid config. | I03/I07 |
| U07 | Rejected call precedence: unknown auth+unsupported version → auth rejection; forbidden role+valid header → forbidden; structurally invalid list+unsupported cap → invalid request; full application semaphore+unknown required cap → unsupported, no dispatch count/permit delta. Admission spy/counter on production service seam. | I03/I04/I05 |
| U08 | Version set `{1}`: `[1]`, `[2,1]`, `[1,u32::MAX]` select1; `[2]`, `[u32::MAX]` incompatible; empty, zero, duplicate, 9 entries invalid; exactly eight unique nonzero incl1 valid. | I04 |
| U09 | Required/optional matrix `{1,2}`: empty Negotiate enabled empty; required1 optional2 -> [1,2]; reversed order canonical; unknown optional ignored; unknown required incl `u32::MAX` typed unsupported; zero/duplicates/overlap invalid; combined exactly16 unique (including unknown optional) valid, 17 invalid. Include small matrix defined §2. | I04 |
| U10 | Probe requires cap2 in required; missing/optional only rejected even if negotiation would enable2; required2 known with optional unknown accepted; unsupported required rejected before producer creation. | I04 |
| U11 | Request ID exact 16 valid not all-zero; 0,15,17, allzero reject. Header missing/wire omission rejected. Same valid ID repeated on two calls yields independent counts, no dedup session; request ID echo exact; no unvalidated ID in error. | I04/I05 |
| U12 | Probe shape exact min/max, zero/one-over and `u32::MAX` count/bytes/interval reject, checked product limit exact vs one-over with lowered configured budget (e.g. 2×512=1024 and 2×513=1026 with limit1024; choose 1×1025 for one-over), no allocation before valid admission. | I07 |
| U13 | All 12 ErrorCode numeric values, fixed messages and literal status map tested independently, `0`/unknown/malformed invalid. Valid ID detail echoed, early empty ID allowed; status mismatch/foreign ID/bad length/bad details not accepted as typed response. No raw strings in display. | I05/I11 |
| U14 | Timeout parsing: all six units (e.g. 1H,1M,1S,1m,1u,1n), 1..8 digits, invalid letter/case, negative, whitespace, non-ASCII, >8 digits, duplicate metadata, missing grpc-timeout uses explicit body; zero grpc-timeout deadline; body 0/max+1 invalid; min of 100ms body and 20ms header / vice versa. Checked conversions; paused time exactly-at deadline rejects, one tick before allows. | I06 |
| U15 | Permit RAII: global max 2 and per-principal1; one per identity, second same principal rejected and global reservation restored, other principal can acquire second, global full rejects third; drop contexts and prove capacity exact recovery; no overshoot on concurrent starts. | I06/I07 |
| U16 | Early unary success/error/cancellation releases both; expired/cancelled context before invocation creates no successful reply. Test cancellation token set by parent shutdown. Deadline wins while live at equality. | I06 |
| U17 | Shutdown/registration ordering: construct admitted context, close before probe dispatch → no producer spawn/permit leak; register active producer then close → cancel, tracker wait succeeds; close twice idempotent, later calls refused. `TaskTracker.close` not sole protection. | I06 |
| U18 | Paused time, probe count3 interval10ms: Start first, sample1 immediate, advance9ms no sample2, advance1ms sample2; delayed consumer doesn't trigger catch-up burst; exact order and totals. Do not rely on scheduler race (explicit reserve/receipt barrier). | I06/I08 |
| U19 | Producer blocked on reserve with queue capacity1 and no receiver reads; advance to deadline, producer active→0, permit released, receiver emits one typed Deadline then terminal, no End. Separately drop receiver while reserve blocked, wait tracker idle, cancelled count/permit restore. No detached tasks. | I06/I07 |
| U20 | Fill queue: no poll from receiver; at most one reserved/queued frame, no allocation/sample construction beyond available slot (actual production counters/permit state). After consuming Start at most one sample enqueued until next dequeue; advance time while blocked does not allocate/queue more. | I07 |
| U21 | Normal probe exactly 1 sample of 1 byte and exact configured max shape (`128×8192`, interval0) consumed incrementally; max payload count exactly1MiB, encoded frames <=16KiB, no extra. Confirm output is deterministic sample bytes, not caller data. | I07/I08 |
| U22 | Config lowered limit total payload one-over rejects before work; interval exactly0 accepted; interval1000 accepted (may deadline intentionally), 1001 rejects. | I07 |
| U23 | Receiver terminal race: normal End + Completed yields one end/EOF; failed producer after Start/sample never End, buffered data discarded once failure observed; unexpected sender drop while Running -> Internal; poll after terminal returns None. Test guard unwinding/drop without actual production panic injection (construct guard in unit). | I06/I08 |
| U24 | BoundedIo delegates real loopback async read/write/flush/shutdown, exposes exact TcpConnectInfo, accepted count and permit returns on drop/failed accept/cancel before accept. Test pure incoming semaphore with 1 slot, second accept not polled until release; shutdown while waiting. | I03/I07 |
| U25 | Encoded exact limit verification using `prost::Message::encoded_len`, ensure all maximum valid replies/frame sizes below ceiling; rejected invalid external lengths bounded, framework settings applied once both client/server; no compression registration. | I07 |
| U26 | Independent transcript validator literal Start, samples1/2, End with exact totals then clean EOF accepted; empty/EOF before Start, before End, after partial sample rejected, no synthesized End. | I08 |
| U27 | Wrong request ID, unknown/missing oneof, nonzero Start seq, duplicate Start, sequence 0/gap/duplicate/out-of-order, early End, extra Sample, too many samples, wrong shape or data length/byte, wrong End totals; each independently rejects before yielding success. | I08 |
| U28 | End followed by extra frame, transport status error, missing clean EOF or deadline => no validated End returned; clean End then EOF exactly once; subsequent reads terminal. Validate client state separately from server producer. | I06/I08 |
| U29 | Negotiation reply independent validation: wrong ID/version/role, missing limits, invalid limits, required not enabled, noncanonical/duplicate lists, enabled not exact intersection, unknown/unrequested enabled ID rejected; valid literal response succeeds. Unknown optional advertisement evolution (§8) never activates unrequested semantics. | I04/I05 |
| U30 | Local client absolute deadline persists across frames (fake deterministic frame reader/time seam only in unit); first response within deadline, next frame past original deadline fails, no resetting timeout per frame; drop on cancellation. | I06/I08 |
| U31 | Error decode: nonempty valid details + matching status/id → Remote typed; absent details → Transport; malformed/unknown/oversize/details mismatch → ProtocolViolation; raw transport OK without message/end not success. | I05/I08 |
| U32 | Secret-redaction structural and negative checks: config Debug unavailable/redacted; fixed status/log strings contain no PEM, private key, DER, user-supplied principal, spoofed metadata or raw peer message. Test malicious distinctive sentinel strings; validate correlation not log before validation, no per-frame tracing. | I11 |

### 10.2 Wire-level tests (fixed independent fixtures)

Use `prost::Message` generated types, encode/decode against independently written literal byte arrays; do not construct expected bytes by same encoder. Test presence and numeric IDs. Field order in actual protobuf decoder may vary, so encode only exact stable single-field examples or compare parsed tags and semantic values; no claim canonical byte order across future protobuf implementations. Freeze package/method path and tags from schema. A wire fixture may be inside Rust test source (no separate binary fixture). At minimum:

| ID | Test |
|---|---|
| W01 | `CallHeader` with supported_versions [1,2], required [1], optional [99], timeout_ms 1500, ID bytes `[0x01;16]`: literal expected wire tags `0x0a 0x10` + 16 ID bytes, `0x12 0x02 0x01 0x02`, `0x1a 0x01 0x01`, `0x22 0x01 0x63`, `0x28 0xdc 0x0b`; decode exact values, encode/decode roundtrip. Unknown optional extra field (e.g. tag 15 varint7 bytes `0x78 0x07`) ignored without semantic authorization. Unknown numeric required capability preserved; packed/unpacked legal repeated forms decode same list. |
| W02 | `ErrorDetail` code5 ID omitted literal `[0x08,0x05]`; code5+ID `[0x08,0x05,0x12,0x10,...16 bytes]`; map FailedPrecondition with fixed text. Zero unknown detail rejected. Truncated length and invalid protobuf varint rejected. |
| W03 | `ProbeFrame` request ID + sequence1 + sample with byte1: literal tags `0x0a,0x10,...ID,0x10,0x01,0x22,0x03,0x0a,0x01,0x01`; decode `Sample` at seq1, separately exercise Start/End oneof tags 3/5 and End counts. Unknown-only event leaves oneof absent; transcript rejects. |
| W04 | Missing header, malformed/truncated raw proto bytes, zero and unknown numeric IDs, overflow/overlength lists; Prost decode failure or typed app rejection, no panic. Raw unknown protobuf field cannot impersonate caller (no principal field). |
| W05 | Roundtrip all domain→wire success/error/frame types; client rejects valid protobuf with semantically invalid response as specified in U26–31. Verify exact generated service name/method paths; source/descriptor or generated `NamedService::NAME` assertion, no registered public API. |

### 10.3 Real cross-process TCP + mTLS acceptance (N01–N19)

All cases use real `RpcServer::serve`, generated Tonic transport and actual TLS certificate chain, separate child OS process (parent is client). Parent tests may group scenarios per child (fresh stats barriers) to reduce setup. Use production `RpcClient` for successful and transcript/failure paths, raw generated client for malformed request/metadata/message boundaries to avoid client-side rejection masking server behavior. The raw client still verifies TLS/hostname; no fake peer identity. Verify actual child PID, typed response or appropriate framework error, dispatch deltas, no leaks and clean cleanup. For network failure before authenticated handler, gRPC status/transport error varies by framework; **assert no application error is falsely authenticated and no dispatch**, not fragile exact OS error message. For application rejections assert exact domain code and gRPC mapping. For expected overload while active, use separate authorized transport connection if needed to isolate app limit from h2 per-connection cap. No sleeps as admission proof. Real timing deadlines have generous watchdog; no perf claims.

| ID | Exact scenario / expected observation |
|---|---|
| N01 | Child binds port0; parent and child distinct PIDs. Valid server CA+SAN/client enrolled Coordinator, Negotiate header ID fixed, versions [2,1], required1 optional2/99, timeout 2000ms, caller 4s. Exact selected1, supported [1,2], enabled [1,2], server_role4, default/configured limits, echo ID; dispatch count +1 and active=0 at barrier. Repeat with QueryAggregator and IndexingCoordinator, same semantics. |
| N02 | No client cert, CA-B client cert, expired A client cert, wrong client private key; real handshake/connect or first RPC fails, no dispatch, valid subsequent call works. Raw plaintext attempt (HTTP endpoint through raw Tonic or TCP probe) fails, no service success. No plaintext production constructor. |
| N03 | CA-A valid but unenrolled leaf → application Unauthenticated with code2, no dispatch. Enrolled SearchNode/PublicationAuthority → Forbidden code3 both methods. Inject raw `principal`, `caller-role`, `x-quervant-role` metadata claiming Coordinator; still same rejection. Enrolled Coordinator with spoofed lower/higher role metadata cannot change actual role; allowed methods only. Prove role determined by TLS not metadata; no alternate authority path. |
| N04 | Client rejects server wrong CA or valid CA-A wrong DNS SAN with actual TLS; configured expected `localhost`, server cert only `other.invalid`; no bypass. Wrong configured TLS material fails startup/client creation. Valid server connection works after isolated negative child fixture. |
| N05 | From allowed client, invoke unknown/administrative RPC path using test-only low-level `tonic::client::Grpc::unary` with `tonic_prost::ProstCodec` and typed request/response (or generated `NamedService` plus literal unknown method path); require framework UNIMPLEMENTED, no dispatch. D01 never registers shard execution or public admin. Do not add a fake production method for this test. |
| N06 | Raw authenticated Negotiate unsupported version [2] returns typed4/FailedPrecondition; required99 returns typed5/FailedPrecondition; unknown optional99 ignored, valid version [2,1] works. Dispatch unchanged for each rejected call; no cached negotiation acceptance. |
| N07 | Valid prior Negotiate then Probe missing cap2 or unsupported required99 -> typed5 before Start, no producer/dispatch. Valid Probe without prior Negotiate but includes version1 + required2 succeeds; repeated request ID independently counted. |
| N08 | Raw malformed header (missing, ID15/17/zero, duplicate/overlap/zero cap, version count9, cap total17, timeout0/max+1), invalid shape/product beyond lowered configured total, malformed grpc-timeout when handler sees it; typed InvalidRequest/ResourceExhausted or framework pre-rejection, no dispatch. For standard syntactic failures assert app typed code; for malformed timeout framework may reject before handler, record. Good subsequent request succeeds. |
| N09 | Overload precedence: configure max_active=1, per_principal=1, hold one active Probe (read Start, long interval); authorized raw Negotiate unsupported cap99 on separate available HTTP/2 stream/connection still typed5, not pool overload; valid call gets typed6; drop held stream and observe permit recovery. |
| N10 | Actual protobuf size boundary: raw generated client raises **its own test-only** max encoding to 32768, server remains 16384. Construct NegotiateRequest with invalid long `request_id` and otherwise fixed header, choose length by `encoded_len()` so exactly 16384 and 16385 encoded bytes (find within bounded range, assert exact). At exact limit server reaches application validator and returns typed InvalidRequest for ID, no dispatch; one-over transport rejects before application (framework status may be OutOfRange/ResourceExhausted or documented version-specific, absent app details), no dispatch. Valid request afterwards. No compressed message acceptance configured (source/feature audit); valid max Probe samples 8192 bytes below server/client cap. |
| N11 | Valid Probe count3 bytes17 interval0; consume with production ProbeReader. Assert Start seq0 and negotiated exact, samples seq1/2/3 with respective bytes1/2/3 repeated 17, End seq4 count3 total51 and clean EOF; no extra frame. Stats exact +1 dispatch/+3 sample enqueue, producer completed, active=0, clean child exit. Max count128 bytes8192 interval0 consumed incrementally on separate request, total1MiB, no aggregate Vec retention; exact values. |
| N12 | Actual slow/zero consumer: client lower fixed h2 windows 16KiB/32KiB, probe 128×8192 interval0, server budget 2s, client 6s. Read Start only, then stop reading. Through pipe snapshots observe active producer and bounded partial generation (samples enqueued <128 when stalled; no whole transcript, app queue proven by U20). Do not require exact framework prefetch count. Wait until producer terminates due server deadline within generous watchdog (<=5s after start; barrier not a performance SLA), active work/producers restored even though receiver not consuming; resume read must yield error before validated End (may receive earlier buffered samples), no successful completion. Valid subsequent Negotiate. If real transport consumes all frames despite lowered windows, do not fake backpressure; D11 STOP for transport investigation. |
| N13 | Actual application concurrency: max_active2, per_principal1, accepted connections >=4; two principals hold separate long-interval probes after Start. Same-principal extra call typed6, third principal global typed6, no extra dispatch. Drop first reader, poll child stats until active decreases; previously rejected principal succeeds, no leaked permit or global underflow. Cancel/drop other reader, both counts zero, repeat one finite probe. Use remaining budget large enough to avoid natural completion before explicit cancellation. |
| N14 | Server deadline with active reader: probe count2, interval1000ms, header server budget 300ms, caller 4s. After Start/first sample, await next; expect authenticated typed7 DeadlineExceeded (server timer wins before caller deadline; if framework deadline race from header min, app budget shorter). No End, exactly one terminal error, active counts restore, next authorized call succeeds. Unit paused time covers exact equality; watchdog generous. |
| N15 | Client shorter total deadline (e.g. 400ms caller, body 5000ms, interval1000ms): consume Start/first sample then next times out/transport deadline. Production wrapper's absolute deadline not reset; typed local Deadline or verified remote Deadline if server honored propagated shorter deadline first, never success. Dropping reader/future cancels actual stream; active released by drop/deadline, stats prove no continuing samples/producer. Separately explicit client drop before server budget, wait observable cancellation/cleanup (use body budget 8000ms, interval1000ms count>=8, wait <=3s so natural deadline cannot masquerade as drop). Assert cancelled counter increment on explicit drop, next call works. |
| N16 | Child process crash: after Start or first sample barrier, kill exact owned child, wait exit; production ProbeReader reports Transport/ProtocolViolation, never End or clean success. New independent child with same fixture accepts valid call; no automatic replay. Separate graceful STOP while active probe: child cancellation/drain, parent observes terminal failure not success, STOPPED active=0 and successful exit within bound. |
| N17 | Connection cap: config max_connections2; keep two valid idle channels connected (Negotiate success on each), third connection attempt cannot complete TLS/application within 3s client deadline; live/peak accepted <=2. Drop one channel (all its clones/readers), wait observed live decrease, new channel connects and succeeds. Separate max_connections1 raw TCP connection without TLS handshake occupies one accepted slot; actual handshake timeout releases within watchdog <=6s, valid TLS client then connects. No permanent slot leak, no OS backlog equivalence claim. |
| N18 | Per-connection stream limit8: config active/per-principal >=16, one authenticated channel, 8 probes held after Start with count128, interval1000ms, server budgets10s, caller budgets12s; open quickly under one bounded watchdog. Ninth raw/wrapper call on same channel cannot be dispatched before stream released; caller deadline e.g. 300ms (transport may refuse/timeout), no new app dispatch. Drop one stream, observe active count fall; next call succeeds, drop remaining, drain. Check actual Tonic h2 setting and no unbounded request queue. If server framework/client buffers cause a legitimate different exact error, D03 only accepts non-success with zero dispatch and cleanup; no relaxing cap. |
| N19 | All above negative/positive calls produce bounded diagnostics; test child output does not contain distinctive secret fixture marker, PEM header/key/cert body or raw spoofed metadata; permitted trace events redacted. Clean shutdown no live producer/child temp dirs, no unowned file cleanup. Confirm source coverage/real PIDs in receipt. |

For N14/N15, if timing on extremely loaded host prevents reaching Start before short configured budget, classify environment/timing failure (not PASS). Record evidence; a single rerun of that scenario after confirming host/tool prerequisites allowed by D12, not repeated until green. Do not increase timeouts to hide real lifecycle bug; only D12 permits using the preapproved equivalent scale factor 2 for all short budget/caller/interval values **together** if source-level invariant and ordering unchanged, within hard max and recorded as an additional diagnostic, not a replacement for required exact N14/N15 without human review. Prefer synchronization via actual frame/stats barrier; assertions are semantic not speed. No failure masking.

## 11. Failure and boundary analysis

| Failure/state | Required result and cleanup | Proof |
|---|---|---|
| Invalid server TLS/config | Startup typed error; no serving/plaintext, no task spawned; config may be corrected by caller in a new instance. | U03/U06/N04 |
| Connection unavailable / missing/untrusted/expired cert | TLS/transport failure before dispatch, accepted slot eventually released; no raw secrets. | N02/N04/N17 |
| Valid TLS but missing binding/wrong role | Unauthenticated/Forbidden; zero service dispatch/permits; subsequent authorized calls unaffected. | U04/U05/N03 |
| Malformed envelope or incompatible required semantics | Typed rejection before dispatch (framework rejection allowed for malformed/oversize decode before app); no session or downgrade. | U07–U12/W04/N06–N10 |
| Excess header/message/body/shape | Framework or typed size/shape refusal; no unbounded copy/queue; connection remains usable or client establishes new explicit connection. | U12/U25/N08/N10 |
| Per-principal/global full | ResourceExhausted without waiting; global partial acquire released; unaffected principals obey remaining capacity. | U15/N09/N13 |
| No network demand | Capacity-one app queue, bounded accepted streams/connections; producer waits on reserve with deadline/cancel; no full response materialization. | U19–21/N12/N18 |
| Deadline/cancel/receiver close | Stop producer, release all work permits; exactly one failure if writable; no successful End; if terminal can't be delivered transport failure detectable. | U14/U16–U23/N12–N16 |
| Producer failure/Unexpected channel EOF | Fixed Internal/IncompleteStream, no End success; context and slot dropped. | U23/U26–U28 |
| Network break after visible data / after End before clean trailers | Client failure and no validated End; no resume/retry. | U28/N16 |
| Shutdown during admission/registration/work | Atomically prevent new registration; cancel/drain tracked work, bounded failure if cannot drain; no false successful shutdown. | U17/N16 |
| Malformed/forged reply | Client validates version, identity echo, state machine and exact totals; never trusts arbitrary status details or OK. | U26–31/W05 |
| Repeated calls / correlation reused | Independent requests, no dedup or durable idempotency; exact permit/counter behavior. | U11/N07 |
| Persistence, storage corruption, leader/epoch, shard retries, generation pins | N/A to D01 (no storage, cluster or query path). Later owning package must qualify these; W0 gates remain open. | Source scope audit |

Cross-component impact: schema/codec producer and consumer both change and are tested W01–05; common `Admission` used by both methods (all sibling rejection rows); `FoundationService` and client wrapper tested in-process and real network; TLS/connection bounds tested across server/client and actual child; core/objectstore, segment codecs, storage/public APIs, BM25/postings, fixtures, benchmarks and all existing safety protocols unchanged. Hosted workspace regression is independent regression evidence, not D01 feature proof. No real-service topology for etcd/ObjectStore is applicable locally; CI may conservatively select FULL, see §13.

## 12. Ordered implementation and verification schedule (guide §§3F–3G)

| Stage / gate | Prerequisite / invocation | Acceptance / invalidation |
|---|---|---|
| S1 / B01–B03 baseline | Fresh merged #147 admission (§4), version/tool/graph/metadata, exact reviewed source inventory, correctness gate. No comprehensive suite. | Record baseline receipts and source identities; if mismatch use decision matrix. |
| S2 schema/deps / F01 | Implement §3/§5. Resolve lock once, verify exact old versions/checksums and license/advisories; `cargo check --locked -p quervant-distributed --all-targets` after codegen/types compile. `cargo fmt -p quervant-distributed` as needed. | Generated client/server from specified proto, no unsafe; lock audit and core graph equality. Incremental rerun only affected compile/tests. |
| S3 domain/admission/probe / F02 | Implement §6, first finish unit bodies U01–U23/U32 (relevant subset). `cargo test --locked -p quervant-distributed --lib <actual module filter>` for changed module; name actual filters/test counts. Use paused-time tests. | Exact admission/state/queue proofs; fix narrow implementation defects under D13. No full workspace or expensive terminal sweep. |
| S4 transport / F03 | Implement §7, wire mapping and U24/U25/W01–W05, actual test fixture server bind/one TLS call. Targeted unit/contract tests; `cargo test --locked -p quervant-distributed --test rpc_contract <filter>` and `cargo test --locked -p quervant-distributed --test rpc_process <specific parent test>` for first real N01/N03 boundary. | Actual TLS and separate-process proof, no fake service. Negative capability before dispatch. Subsequent affected focused reruns only. |
| S5 client/fixture / F04 | Implement §8/§9 and U26–U31, complete N01–N19 parent tests and cleanup. Execute focused failing/new scenario groups with exact filters, not repeatedly full campaign. | All planned test assertions exist; local representative normal, auth reject, deadline, cancel and process crash tests passed on current candidate. |
| S6 docs & audit / F05 | Update docs §14; complete inventory/test traceability/decision log; inspect all changed source against invariants. `git diff --check`, targeted QA classifier on synthetic real merge of candidate (see Q05). | All required behavior and test bodies implemented, no known open mandatory row. Freeze source only after readiness predicate. |
| S7 final local Q01–Q05 | On immutable clean `TESTED_D01` after readiness below. Exact commands §13. One package coverage execution, not redundant plain final suite. | Local evidence and correctness gates pass; freeze inputs. Any production/test/build/manifest change invalidates affected gates, repeat on new commit only after readiness. |
| S8 hosted H01–H03 | Push source-qualified commit and artifacts; open draft PR base main. Observe actual selected hosted jobs at valid merge checkout, final required rust status. | No local broad duplication; final hosted acceptance only after selected jobs actually pass; record exact run identities, not just green status. |
| S9 closeout | All local and hosted acceptance pass, adversarial self-review, evidence-only diff proof. | Deliver PR ready for independent review; no merge. If any gate pending/fail/blocked, report accurate disposition. |

### Terminal readiness predicate (no discretionary checkpoint)

Before Q01–Q05 set `READY=true` only if B01–B03 passed, all prescribed source/schema/manifest/test/support files are implemented, U01–U32/W01–W05/N01–N19 inventory and required assertions accounted for (including negative and real topology), F01–F05 focused evidence passed, dependency graph/license/API audit complete, no unresolved required behavior/decision, local prerequisites (exact compiler, loopback, coverage tool, C toolchain, clean worktree, ample disk) available, source and tests committed as exact immutable `TESTED_D01` with tree hash, and all required inputs (including generated proto source, cfg, lock) identified. If readiness false, continue authorized implementation/focused diagnosis; do not run terminal QA for a knowingly incomplete candidate. External hosted blocker doesn't prevent local Q gates. If failure requires code edit, commit new candidate after affected focused tests and readiness, rerun all affected terminal gates; no stale evidence. Preserve failed receipts. Docs/evidence-only followup can reuse local evidence only after exact relevant-input diff proof; hosted CI may still run on new head, observe final status. No arbitrary repeated full campaigns. For normal successful path, one terminal package coverage run. Full workspace regression canonical in hosted CI. Do not start D02.

## 13. Exact acceptance commands, scope selection, evidence and status

### 13.1 Local terminal Q gates (Rust 1.98.1 only)

Run from isolated repository root, clean source at frozen tested commit. Set `EVIDENCE` to unique absolute directory outside source and `set -euo pipefail`; capture each command's stdout/stderr and actual exit code (use wrapper/`PIPESTATUS` for tee, don't hide failure), start/end UTC and identity. Use uniquely owned build target / fresh coverage directory; do not reuse profiles from previous compiler or tested candidate. Check existing coverage tool help; no instrumentation cfg changes from `--no-cfg-coverage`. Record actual child profile environment without secrets. Exact commands:

```bash
# Q01: toolchain + dependency/allowlist integrity
rustc --version
cargo --version
rustup show active-toolchain
python3 tests/toolchain/check_policy.py
cargo metadata --locked --no-deps --format-version 1 > "$EVIDENCE/metadata.json"
cargo tree --locked -p quervant-core --edges normal,build > "$EVIDENCE/core-default-after.txt"
cargo tree --locked -p quervant-core --all-features --edges normal,build > "$EVIDENCE/core-all-after.txt"
cargo tree --locked -p quervant-distributed --edges normal,build > "$EVIDENCE/dist-after.txt"
cargo tree --locked -p quervant-distributed -e features > "$EVIDENCE/dist-features.txt"
git diff --check "$BASE" "$TESTED_D01" --
git diff --exit-code "$BASE" "$TESTED_D01" -- crates/quervant-core crates/quervant-objectstore Cargo.toml .cargo rust-toolchain.toml install.sh .github/workflows tests/qa tests/toolchain benchmarks
# Existing historical evidence/docs frozen; only listed Markdown/artifact exceptions.
# Inspect parsed lock delta as §3.2 and root/standalone lock identities.

# Q02: affected Rust scope (format check workspace is cheap)
cargo fmt --all -- --check
cargo clippy --locked -p quervant-distributed --all-targets --all-features -- -D warnings
cargo doc --locked -p quervant-distributed --all-features --no-deps

# Q03: ONE comprehensive local affected-package test + line coverage execution.
# No ordinary duplicate cargo test of this identical final configuration.
cargo llvm-cov --locked -p quervant-distributed --all-targets --all-features \
  --no-cfg-coverage --fail-under-lines 85
# Same-profile reports only; no tests execute in report commands.
cargo llvm-cov report --workspace --locked --json --summary-only \
  --output-path "$EVIDENCE/d01-coverage-summary.json"
python3 tests/qa/check_coverage.py --root "$PWD" \
  --report "$EVIDENCE/d01-coverage-summary.json" --package quervant-distributed
cargo llvm-cov report --workspace --locked --json \
  --output-path "$EVIDENCE/d01-coverage-lines.json"
```

Report-only `--all-features` is invalid; do not use. Verify actual installed report command and profile paths, same-profile data. No separate normal default test run locally: D01 package declares no features, record cargo metadata proving identical default/all-feature package features/targets; if this assumption changes, D18 STOP rather than adding feature switch. Existing core/objectstore default vs all-feature differences remain in hosted workspace gates. `cargo llvm-cov` includes ordinary nonignored unit/integration tests; assert N01–N19 really executed (test body names + per-case receipts), ignored child helper invoked, actual clean child profiles and production module line rows. Record actual counts and exact measured line denominator/covered/percentage; require >=85% of Distributed and all changed production Rust crate code, normal exclusions only. `check_coverage.py` validates counts but does not establish missing-file completeness; independently enumerate actual production source files with executable lines from module tree, verify report includes them and no new exclusions. Source files containing only type/constant declarations with no instrumentable lines may be absent; document exact rationale per file, not a blanket generated-code waiver. Inspect actual line counts for admission rejection, TLS, server dispatch, shutdown/connection bound, client error and producer terminal cases. If coverage below 85% or unexercised mandatory paths, add missing behavior-focused tests within scope; never lower floor or manipulate report. A child-profile issue cannot be solved by asserting server integration tests were present. D10 permits specific real-boundary ordinary run for supplemental topology proof, not replacing coverage threshold or duplicate whole suite. New uncovered production Rust paths not resolved = BLOCKED pending review.

**Q04 correctness / evidence audit:** all U/W/N rows PASS (real subprocess topology for N), no unexpected skips, invariant-to-assertion traceability complete, actual process count and cleanup, feature/lock graph evidence, diagnostics redaction, codegen provenance and no semantic drift. Manually validate links/anchors changed in docs (relative paths and symbols); check exact final diff against §3.1. Source-qualified report after last code change. No local core/objectstore full suite, no real RustFS, no benchmark build/scripts/Python benchmark suite locally. Toolchain policy unit suite not required to repeat locally because unchanged; hosted workspace checks it. `tests/qa` unchanged; Q05 exercises router with candidate, not need whole QA suite locally. No throughput, p50/p99, host timing qualification. Do not imply D01 release qualification.

**Q05 routing:** before pushing, use actual Git objects to simulate the intended PR merge (without modifying `main` or actual branch). In a separate temporary worktree at `BASE`, create local synthetic merge commit with parents `[BASE, TESTED_D01]`, tree exactly tested candidate when BASE ancestor. Use `git -c commit.gpgsign=false -c user.name="D01 QA" -c user.email="qa@example.invalid" commit-tree "$(git rev-parse "$TESTED_D01^{tree}")" -p "$BASE" -p "$TESTED_D01" -m 'D01 routing fixture'` then detached worktree on resulting commit; no push of synthetic commit. Build temp event JSON using Python (literal base.ref main, base.sha/head.sha actual), run:

```bash
python3 tests/qa/classify.py --root "$MERGE_FIXTURE_WT" \
  --event-name pull_request --event-path "$EVIDENCE/d01-event.json" \
  --expected-head "$FIXTURE_MERGE_SHA" --github-output "$EVIDENCE/d01-scope.out"
```

Use script path from actual same fixture worktree or identical reviewed QA source. Record scope JSON, exact paths and reason. Assert docs+additive lock with F1 qualifies RPC if strict parsed equality of all old package records except distributed record; if any shared dependency additions/updates disallow strict proof, classifier correctly returns FULL (`LOCK_UNPROVEN`, etc.). No attempt to optimize dependency resolution to force RPC; no CI config change or bypass. For initial D01 adding transport features to existing deps, FULL is plausible and valid; report actual. If RPC paths/docs and no lock drift beyond eligible proof but router returns FULL, D14 records inefficiency and keeps FULL; do not alter QA in D01. If selector incorrectly omits mandatory workspace or new service boundary, HARD STOP, no merge. Remove only owned temp fixture worktree after proof; no branch force/reset. If docs/evidence followup changes delta, rerun cheap Q05 classification for final head. Actual hosted selector is canonical; simulation is not hosted evidence.

### 13.2 Hosted H01–H03 (canonical broad regression)

Open draft PR `Distributed D01 — secure internal RPC foundation` from `dev/distributed-d01-service-rpc` to `main`, after local Q PASS or clearly blocked/incomplete draft for review (no ready claim). Use `git push -u origin dev/distributed-d01-service-rpc` without force; `gh pr create --draft --base main --head dev/distributed-d01-service-rpc --title ... --body-file ...` only if no PR exists for branch, else update same PR. Do not mark ready/merge without maintainer. Hosted `scope` always, actual validated merge parents/source tree, exact decision. Record run ID, head SHA, merge checkout SHA/tree and ordered parents; verify actual checkout log/`GITHUB_SHA` (not solely API `head_sha`). If main advanced, verify merge tree/source differences; if candidate source differs, reconcile/rebase under D02/D15, rerun affected local checks; no reuse of CI against unrelated source. Do not add push feature trigger or rerun manually solely for head SHA. Current ruleset requires `rust` aggregator; never change settings.

| Gate | Required result |
|---|---|
| H01 standard `scope`, `workspace`, `rust` | All PASS for RPC or FULL. Scope classifier/tests/link/diff checks passed, toolchain+installer contract; fmt; workspace default/all-feature Clippy warnings denied; one default workspace test execution and one all-feature workspace coverage execution (>=85% workspace and separate >=85% Distributed report). Verify actual D01 parent test cases and child helper execution in both workspace regimes, real TLS and cleanup; no false green if tests absent. Docs and lock drift guard PASS. No duplicate ordinary all-feature test suite. |
| H02 scope-specific conditional jobs | If RPC: `rustfs`, `benchmark-adapter-contract`, `python-benchmark-framework` skipped and bench build/scripts omitted as prescribed. If FULL: all selected real RustFS tests, adapter contracts, Python coverage/configuration, separate bench build/scripts run/pass under unchanged topology. These hosted checks are conservative regression, not new D01 local prerequisites. No extra local runs of those suites. `comparative-adapters.yml` unchanged; ordinary D01 files not PR15D paths so no comparative run expected, if applicable separate smoke pass; opt-in full correctness not requested. |
| H03 final required aggregation | `QA_GATE_PASS scope=RPC` or `FULL` from actual `rust` job; every selected job success, omitted job skipped. Actual selective RPC hosted observation recorded if chosen; if FULL, D01 does not establish live RPC routing observation. No selected skipped/cancelled/missing status accepted. No force schedule/dispatch, no real AWS/perf; review ruleset unchanged. |

Hosted coverage count may differ from local due workspace features/instrumentation; record actual denominators. No need to repeat whole hosted run if still running; report pending rather than fabricate. Wait by observing normal workflow run in coding-agent environment using `gh run view`/`gh run watch` only while authorized; if unavailable, local accepted CI pending. Required failure classification: introduced regression, feature implementation defect, deterministic pre-existing failure (reproduce relevant narrow command on BASE or equivalent immutable evidence), nondeterministic/flaky (show nondeterminism), environment/harness failure. Preserve all failures/retries and scope. Pre-existing mandatory failure still blocks acceptance absent explicit maintainer decision. Never weaken gate, treat skipped as PASS, increase unrelated coverage exclusion, or relabel historical receipts. Missing infrastructure BLOCKED, not DONE.

### 13.3 Evidence files and completion dispositions

Under `docs/pr-artifacts/d01-service-rpc/` create `DETAILED_PLAN.md` (supplied plan copy; remove trailing Markdown hard-break whitespace only if mandatory diff check requires, record hash/original), `preflight.md`, `implementation-and-verification.md`, `test-traceability.md`, `commands.md`, `decisions.md`, `dependency-audit.md`, `coverage-inventory.md`, `rpc-wire-contract.md` (actual generated schema/method IDs, source pointers), `ci-results.md`, `log-hashes.md`. Keep raw logs, coverage JSON, actual child traces and profile receipts in unique local evidence dir or bounded reviewed text artifacts. Do not check in private keys, cert material, raw headers, arbitrary unredacted logs, build outputs, generated Rust, large binaries or timing datasets. Record SHA256SUMS for retained logs and inventory; use vetted `sha256sum` not custom cryptography. Use immutable tested SHA/tree and command status/actual output counts; `commands.md` (fenced TSV) columns gate, stage, source_sha, tree_sha, start_utc, end_utc, cwd, argv, topology, exit_code, result, log_path, log_sha256. `test-traceability.md` (fenced TSV): invariant, case_id, test_symbol, fixture/topology, source_sha, status, observed assertion/counters, receipt. `decisions.md`: matrix rule ID/trigger/source evidence, action, prohibited alternatives, gate impact, reviewer decision if any. Record actual dependency additions and old record comparison; license/source checks, protoc binary provenance and concrete API checks. Cover residual limitations below. Evidence reports do not invent PASS; preserve pre-#147 history. No user data in receipts.

Status choices (exact):

- `D01_IMPLEMENTATION_INCOMPLETE` — mandatory implementation/assertion unfinished or real feature defect unresolved.
- `D01_BLOCKED_DECISION_REQUIRED` — explicit matrix STOP/deferred unresolved necessary decision, report affected scope and independent completed work.
- `D01_LOCAL_ACCEPTANCE_PASS_CI_PENDING` — all Q/feature/correctness gates pass, hosted selected gates not yet complete.
- `D01_HOSTED_ACCEPTANCE_FAIL_OR_BLOCKED` — local accepted but selected CI failure/blocked; preserve logs, don't mark DONE.
- `D01_IMPLEMENTED_AND_QUALIFIED_READY_FOR_REVIEW` — all required local and hosted gates pass at exact source identities; independent review and maintainer merge still pending. Mark roadmap `IMPLEMENTED — local/hosted acceptance PASS; review/merge pending` only when this is true. Never claim DONE/merged before actual merge and human acceptance.

Final evidence-only commit permitted after tested candidate; prove `git diff --name-status TESTED_D01..FINAL` only allowed documentation/own artifact paths, no source/test/proto/build/manifest/lock/CI inputs change. Record `FINAL`, tree, remote verified head and test-to-final proof. CI on final head still must be observed; avoid endless status-only commit triggering fresh CI: keep source qualification report at tested SHA, if subsequent hosted CI runs on doc/evidence-only change record final run in PR description/comment instead of repeated source commits. If changing code/test/manifest invalidates evidence, new frozen candidate and affected gate reruns under §12.

## 14. Documentation and ownership updates

Implement documentation concurrently with design conformance, not a status claim before evidence. Change only the allowed Markdown paths:

1. New `docs/distributed/D01-RPC-FOUNDATION.md`: record the exact D01 package/method names and tags, version/capability negotiation rules, static mTLS leaf binding and role table, service vs wire ownership, exact default/hard limits, request deadline vs client deadline, finite diagnostic event contract, typed status mapping and error/cancellation behavior, connection/queue/permit limits and cleanup, static PKI prerequisites, supported and unsupported operations. Include a concise embedding example using real public signatures (compile-check as a doc example or relevant existing test; no illustrative fake API). Describe `RpcServer::new`/`serve`, `RpcClient` and `ProbeReader` actual usage with supplied TLS bytes, not actual private data. Explain End must be validated with clean EOF, no cluster readiness/query guarantee, no automatic retry. Note library does not install subscriber/runtime; test child owns one Tokio runtime; future role processes compose this foundation. Describe known Tonic transport limitations and residual safety owners. Link tests and source. No external public wire API.
2. `docs/distributed/09-SERVICE-PROTOCOLS.md`: add a D01 implementation-boundary section linking the new document; identify internal package `quervant.internal.control.v1`, only Negotiate and ProbeTransport; stage2 transport flow-control qualified by diagnostic stream, actual `StreamShardResults` deferred to D07/D12 per W0. Keep all original DS-001 distributed semantics/acceptance obligations; no weakening of real query stream, authz, pins, global budget, public HTTP/gRPC, multi-node etcd/RustFS requirements. Distinguish transport-neutral D01 context from eventual index/tenant/snapshot authorities. Do not freeze public URI/JSON, future Protobuf tags, relation IR, index or cursor IDs.
3. `docs/distributed/ROADMAP.md`: D01 plan/implementation status and link to exact evidence; D02 remains dependent on accepted D01. Preserve other rows. Only update acceptance marker after all required gates actually pass. W0 IG-01–04 remain OPEN, not closed by first RPC. Do not rewrite historical status or claim v0.2 complete. Document observed selective RPC or conservative FULL, not promised skip of unrelated checks if lock proof fails.
4. `docs/TESTING.md`: add concise D01 section identifying U/W/N and test locations, actual cross-process mTLS topology, test PKI and cleanup, local one package coverage execution vs hosted broad default/all-feature coverage, per-package coverage and child-profile audit, no local etcd/RustFS/benchmark run. Distinguish app-bound proof from later end-to-end query transport proof. Do not change PRE-D01-QA policy or coverage floor.
5. `README.md`: narrow status note that D01 internal RPC foundation exists only once code/tests support it; no distributed querying, cluster readiness or deployment support claim. Link new document. Keep licensing and existing search features unchanged. No D01 doc claim of production readiness.

`docs/INTEGRATION_ROADMAP.md` gate register stays unchanged in D01 unless solely adding a link is explicitly necessary; no representation/approval change. Do not change any other roadmap/graph/ontology docs or archives. Preserve completed PRE-D01-QA qualification and historical records. All tracked D01 reports must be Markdown (`.md`), even tabular receipts/hash lists; raw `.tsv`, `.txt`, JSON, logs, profiles remain external. This is substantive routing hygiene: PRE-D01-QA treats non-Markdown under docs as OTHER/FULL. Do not add a new classifier exemption to avoid that.

## 15. Preauthorized architectural decisions and exception-handling matrix

Apply in order of most restrictive matching condition; each rule requires source/receipt evidence. Owner for unresolved architectural/scope/security/coverage decisions is maintainer/architecture reviewer; environment dependency owner is local operator or CI owner. **AUTO-RESOLVE**: exact preauthorized action then continue. **DEFER AND CONTINUE**: record affected gate as blocked and execute only demonstrably independent authorized work; no acceptance until mandatory issue resolved. **HARD STOP**: stop affected work immediately, no improv; stop entire PR if not safely isolatable. An unknown situation uses D18, not a generic license to reason out a new architecture. Do not reinterpret checkpoints as requests to approve normal progress.

| ID | Observable trigger / source check | Category | Authorized action | Prohibited action | Evidence / dependent gate / owner |
|---|---|---|---|---|---|
| D01 | #146 or #147 not merged to main, F1 missing, or #147 selected hosted qualification not accepted | HARD STOP (global) | Report exact PR state/SHA/gate, no D01 code; wait for maintainer to merge/resolve predecessor | Start stacked D01 from unmerged branch, claim PRE-D01-QA effective | B01 all dependent stages; maintainer |
| D02 | Existing D01 branch/PR or newer main, relevant source matches plan exactly | AUTO-RESOLVE if safe | Fetch; use existing clean branch/PR only if exact ancestry and no conflicting owner changes; if main advanced and relevant inputs unchanged, fast-forward/reconcile by new base and record tree. If existing work diverges from plan or branch ownership unknown -> D18 | Force-push/rewrite user work, duplicate PR, silently rebase conflict | Git SHA/tree diff + ownership; B01/S8; maintainer if conflict |
| D03 | Resolved chosen library API spelling, return type or framework status differs from illustrative invocation | AUTO-RESOLVE only exact semantic equivalent | Inspect pinned crate source/docs, adapt private type/argument/method syntax (e.g. `Option` accepted) preserving exact behavior/limits/security/mapping; record source and focused tests. Framework pre-handler failure can have version-specific gRPC code only when no typed service response/dispatch and test specifies allowance | Invent API, silently drop limit, use alternate crate/TLS provider, accept insecure path; semantic uncertainty -> D18 | Source line, exact corrected call, U/W/N evidence; S2–S5; maintainer if missing capability |
| D04 | Cargo solver would remove/change existing key, source/checksum/version, existing resolved edge semantics, or exact new direct release incompatible/unavailable; new unresolved relevant advisory/license conflict | HARD STOP affected deps | Preserve conflict, versions, license/advisory; continue docs/test design independent only. If changes are solely new package records and proven feature-driven edge additions to old identical package identities (§3.2), AUTO-RESOLVE under D05 instead | `cargo update`, relax pin, upgrade/downgrade existing deps, custom crypto, unsafe workaround, unapproved license | B03/F01/Q01; architecture/security owner |
| D05 | New dependency records and old identical identities/checksums; old package dependency-list additions or textual disambiguation proven exact old resolved edges preserved | AUTO-RESOLVE | Accept Cargo-produced lockfile, record precise graph diff and existing features; if strict QA proof fails, route FULL. Check standalone core graph unchanged. If shared behavior uncertain -> D04/D18 | Edit lock by hand, force RPC classification, hide transitive changes | F01/Q01/Q05/H02; maintainer for graph ambiguity |
| D06 | C toolchain, pinned Rust components, protoc vendor host platform, loopback, Python or coverage tool missing/unavailable | DEFER AND CONTINUE for isolated gate; HARD STOP if essential build cannot run | Safe existing documented setup only (`rustup toolchain install 1.98.1 --profile minimal --component rustfmt,clippy,llvm-tools-preview` if absent); use pinned Cargo vendored protoc. Record exact setup/attempt, continue independent source/docs/tests not requiring missing dependency | Install alternative compiler, system-wide default changes, fetch untrusted binaries, substitute fake TLS/network, claim PASS | B02/F01/Q03/N/H; local operator |
| D07 | Missing/invalid cert, unknown role/leaf, auth data ambiguous, Tonic peer-certs missing with custom IO | HARD STOP security path unless expected negative fixture | Expected negative case fails closed per table and test; if real authorized path cannot extract verified TLS leaf, inspect exact Connected/TLS type and correct prescribed delegation (D03); otherwise STOP with evidence | Trust request metadata, accept self-asserted roles, disable mTLS, trust CA identity as principal, insecure fallback | I03/U/N; security owner |
| D08 | New required capability/version/method unsupported, or future wire field proposed by agent | AUTO-RESOLVE expected rejection | Implement literal typed rejection before dispatch. If requested operation not D01, omit and document owner; unknown optional ignored only per specified negotiation | Silent downgrade, invent new capability ID, stub shard query/cluster readiness, change tag/enum | I02/I04/W/N; architecture owner if new contract needed |
| D09 | `cargo llvm-cov report` rejects build-only flags or source layout differs within approved normal tool exclusions | AUTO-RESOLVE exact report-only syntax | Use documented §13 report commands without `--all-features`; read actual help; same profiles only. If normal exporter excludes generated or declaration-only lines, record precise inventory and rationale. Missing executable production file or unknown report semantics -> D10 | Rerun whole suite solely for report; change coverage floor/exclusions; fake profiles | Q03/H01; coverage owner |
| D10 | Child profiles absent/collide, instrumented process fails to execute required boundary, missing production rows, coverage below floor | DEFER AND CONTINUE then STOP if unresolved | Fix test harness to inherit distinct profile names using tool-documented env; add focused assertions/tests to actual paths; on isolated instrumentation interference run exact affected `cargo test --locked -p quervant-distributed --test rpc_process <parent>` as supplemental real-boundary evidence, not broad duplicate. Must still meet coverage and profile inventory from a valid instrumented candidate; if impossible require coverage-owner approval before acceptance | Pretend ignored child ran, lower floor, exclude server, fabricate profraw, count ordinary run as coverage, run old compiler | Q03/I09/H01; coverage owner |
| D11 | Actual bounded connection/backpressure/deadline semantics fail despite tests/expected transport settings | HARD STOP affected contract unless narrow defect per D13 | Preserve real trace/counters/Tonic settings; correct implementation of already prescribed queue/guard/permit/timeout only if exact violation understood. If framework behavior prevents proof, request decision, continue independent tests | Increase buffers/unbounded queue, drop slow-consumer test, fake read demand, weaken cleanup, claim transport p50 | U19–25/N12/N17/N18; architecture reviewer |
| D12 | One timing-sensitive real scenario fails due suspected host scheduling (not proven logic defect) | AUTO-RESOLVE diagnostic only | Retain failure; verify fixture/watchdog/host prerequisites, rerun **that scenario once** with identical input. If exact N14/N15 budget ordering was not reached, one 2× duration scale diagnostic as §10.3, not replacement. Classify flaky only with evidence; mandatory unresolved failure blocks | Repeated retry-until-green, silently alter timeouts/intervals, skip acceptance, timing benchmark | N/Q; local operator, reviewer for residual failure |
| D13 | New compiler/lint/test/logic failure is introduced by D01, exact correction follows specified types/state/limits | AUTO-RESOLVE | Narrow source/test fixture fix within allowlist, add/restore assertion, rerun focused affected tests, freeze new candidate and rerun affected terminal gates. Preserve failed logs | Broad refactor, test deletion, lint allow, unsafe, change oracle to match incorrect output | F/Q/H; maintainer if design change needed |
| D14 | Q05/hosted classification FULL for a D01 delta (shared lock features, unrecognized path, unverifiable event or benign conservative false positive) | AUTO-RESOLVE if safe omission not involved | Accept FULL, record actual reason. Hosted executes full standard selected gates. If extra unplanned path introduced by agent, remove only unintended D01-owned change; if mandatory workspace or boundary omitted -> D18 HARD STOP | Edit classifier/CI settings, split PR to game routing, bypass selected RustFS/benchmark gates, run full local workspace just because FULL | Q05/H01–03; QA owner if wrong omission |
| D15 | Hosted failed/cancelled/pending, base advances, merge identity not source-equivalent, CI access unavailable | DEFER AND CONTINUE | Record exact run/ref/status; for new merge base reconcile only if safe D02, rerun affected gates on correct source; for introduced defect D13; for unavailable CI deliver local accepted pending/blocked draft; no merge | Claim local from CI, stale CI status, bypass required rust, disable other selected job, extra automatic branch trigger | H01–03/S9; CI/maintainer |
| D16 | Existing unrelated test fails on hosted or necessary local gate | DEFER AND CONTINUE | Classify with narrow BASE reproduction or equivalent immutable evidence. Preserve failure and report; continue independent gates. If mandatory selected gate still fails, no ready/DONE without maintainer-authorized resolution. No broad baseline campaign | Repair unrelated core or historical benchmark framework, ignore/waive failure, call flaky without evidence | Q/H; owning subsystem maintainer |
| D17 | Evidence-only doc update after tested candidate; raw logs/profiles/secret material large or non-Markdown | AUTO-RESOLVE | Keep only Markdown receipts with hashes, raw in owned external evidence dir; prove source/test/build/manifest/lock/CI unchanged. Normalize trailing Markdown whitespace in supplied plan copy only if needed, record hash. Observe final hosted CI, post final run summary in PR description/comment rather than endless status commit | Commit private PKI, binary logs, non-Markdown files forcing scope, rewrite old archives, reuse evidence for changed source | Q04/Q05/S9; reviewer |
| D18 | Unforeseen case not covered by exact preconditions, contradiction with governing source, new protocol/auth/limits/architecture choice, missing safety proof, required boundary can't be validated, change outside allowlist or need new shared crate/API | HARD STOP affected work (global if not isolatable) | Report exact observation, file/symbol, invariant, evidence, affected gate, smallest concrete decision and alternatives; continue only independent safe work without assuming outcome | Improvise, expand scope, silently waive, reclassify UNKNOWN as approved, merge or declare DONE | Any dependent gate; maintainer/architecture/security owner |

For all failures apply guide §3C taxonomy; matrix cannot waive a required gate. AUTO-RESOLVE means act and continue, not ask permission; DEFER means continue safe independent work, not abandon implementation. Report exact matrix ID and evidence at closeout. User review/merge required regardless of green tests.

## 16. Reviewer checklist, acceptance contract and next packages

### Implementation acceptance (all required)

- [ ] Fresh merged #146/#147/F1 baseline verified; actual pinned compiler only; clean isolated branch.
- [ ] No new workspace member, core/objectstore changes, lock upgrades/old identities lost, feature regime changed or QA policy weakened; parsed dependency/feature graph evidence and license/security/protoc provenance reviewed.
- [ ] Exact internal `.proto` package, tags, methods, IDs and generated code; domain has no transport DTOs or custom crypto/unsafe; no fabricated public/search/shard API.
- [ ] TLS verification actually used on both endpoints, verified leaf role mapping, no trust in metadata, no plaintext path or wrong-role dispatch. Independent role/capability/error oracle passes.
- [ ] Finite limits at every prescribed boundary, per-principal/global admission, connection permits and shutdown race correctness; cancellation/deadline/full-queue resource release proven; no detached task or full response buffering.
- [ ] Actual two-OS-process TCP+mTLS positive/negative cases executed, unknown mandatory capability rejected before dispatch, slow consumer, interrupted stream, child process cleanup, exact terminal transcript proof. No search-result readiness or query-stream correctness claimed.
- [ ] All U/W/N acceptance bodies and assertions accounted for and pass; original wrapper test retained; line coverage >=85% Distributed locally and hosted, child profiles and all production executable rows audited; no unexplained ignores/exclusions.
- [ ] Q01–Q05 actually executed at frozen TESTED_D01, no broad duplicate local suite, docs and allowlist pass; canonical hosted scope/merge identity and H01–H03 actual PASS, every selected job green and omitted job skipped; no unrelated local service or performance campaign.
- [ ] Correctness gate separate from implementation: trace every I01–I11 to actual evidence; adversarial self-review of auth bypass, downgrade, terminal/error/EOF, permit leak, deadline while backpressured, shutdown race, source/coverage scope. Explicit residual risks/disposition. No unresolved mandatory defect or unapproved waiver.
- [ ] Remote branch/PR identity verified, evidence-only final diff proven, historical records intact, no release/merge/tag/branch-protection mutation.

### Residual risks / explicitly deferred ownership

| Topic | D01 proves | Not proven / owner |
|---|---|---|
| TLS trust | Valid configured CA/hostname/client chain and enrolled leaf role, reject wrong/missing/expired cert, no plaintext | PKI provisioning/rotation/revocation/distributed membership/tenant & target-shard authorization — D02/D03/D04/D13; static config not production deployment approval |
| Transport | Bounded diagnostic data, cap/negotiation, typed errors, actual TCP+mTLS, deadline/cancellation/cleanup, app work/queue caps | Exact total process RSS/HTTP2/TLS/OS buffering, sustained load/DoS, service pools/rollout and operational sizing — D13/D15. No throughput/latency claim. |
| Streaming | Finite diagnostic terminal/error contract and demand-facing bounded transport producer | Real shard query pull producer, shard generation/attempt/budget and exact global merge, resumability, public NDJSON/native gRPC parity — D07/D10/D12/D14. Diagnostic samples are not query rows. |
| Compatibility | v1 wire IDs, unknown required rejected; defined optional handling and literal protobuf fixtures | Mixed actual released binaries/rolling upgrades, new capability semantics — future D13/D15; no old Rust compiler qualification. |
| Storage | Unchanged standalone source/graph and hosted regression | Catalog/etcd topology D02/D03; authoritative pointer/writer fencing D04; recovery/retention D05/D14. No W0 gate closure. |
| QA | Actual selected scope and required gate for candidate, separate local package and hosted workspace evidence | If initial lock graph yields FULL, live selective RPC route remains to be observed on a later eligible PR; do not relax lock proof. All later executable service boundaries require router extension/acceptance review. |

### PR description (use after actual evidence is available)

> **D01 — internal service/RPC foundation.** Adds protocol-neutral request context, version/capability negotiation, typed errors, authenticated roles, bounded call/connection/diagnostic-stream lifecycle and Tonic/Prost mTLS server/client to `quervant-distributed`. `Negotiate` and `ProbeTransport` are the only wire methods; no query or shard-ready capability is advertised. Core and ObjectStore code/dependency direction unchanged. No etcd, RustFS change, catalog, query execution, public protocol, Valkey, format or cluster state. D07/D12 own real result streams. Validation: [actual tested SHA/tree, local U/W/N and Q commands/counts/coverage, actual two-process proof, hosted scope/run/merge identity and selected gates]. Report limitations and decisions; no performance claim. D02 remains next after independent review and merge.

### Dependency-ordered handoff

D01 is the transport foundation. D02 defines stable cluster/index/catalog/routing/shard identities and etcd boundary, introduces actual Coordinator service API and updates role/capability/router acceptance before advertising it. D03 HA placement/fencing, D04 sole publication authority, D05 node recovery, D06 ingestion, D07 pinned query/budget/attempt contract, D08 typed cross-index relation, D09 global BM25, D10 ordering/analytics, D11 UNION, D12 streaming/public protocols, D13 operations, D14 retention/DR, D15 release qualification remain roadmap work. Reuse `service` context/errors/limits and `rpc` framework; do not copy an independent server stack per role. W0 IG-01–04 stay open until accountable owner approval and executable qualification. Valkey experiment deferred to D05 if evidence of recovery bottleneck; no cache service here.

**Final coding-agent instruction:** Execute approved stages continuously in this branch, use literal scope/role/version/limit contracts and the matrix; do not design new architecture or invent test results. Local package coverage and actual two-process mTLS are mandatory. CI owns broad verification. If a blocker arises, preserve evidence and stop only affected work; do all safe independent work. Report accurate disposition, branch/PR, immutable source and actual results. Do not merge. End of plan.
