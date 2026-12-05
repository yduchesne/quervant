# D01-F1 — Strict RPC lifecycle, client validation and independent acceptance closure

**Repository:** `yduchesne/quervant`
**Existing PR:** [#148 — Distributed D01 — secure internal RPC foundation](https://github.com/yduchesne/quervant/pull/148)
**Existing branch:** `dev/distributed-d01-service-rpc` (continue this branch; do not open another PR)
**Planning date:** 2026-12-04
**Intended implementer:** low-reasoning coding agent; this document prescribes the design, not a request to design it.
**Review disposition being repaired:** `D01_REVIEW_FIX_REQUIRED` (RF01–RF08).
**Compiler:** Rust/Cargo **1.98.1 only**.
**Authority:** this F1 amendment, the original D01 plan and repository policy. This amendment overrides the original plan only for the explicitly enumerated RF01–RF08 corrections, clarified boundary behavior and new evidence schedule. No other D01 contract is relaxed.

## 0. Execution contract — read first

> **Continuous execution authorization:** When instructed to execute this plan, execute all authorized stages from P0 through P8 without requesting routine approval. A successful preflight, a completed stage, a passing focused test or an AUTO-RESOLVE decision is not a stopping point. Classify obstacles using §12 before acting. Apply only a matching, preauthorized decision; continue independent safe tasks when an obstacle is isolated. For an unknown condition, conflicting contract, new dependency/architecture decision, or unproven safety-critical assumption, STOP affected work and request a plan amendment. Stop the entire fixup if the work cannot safely be isolated. Do not improvise, weaken acceptance criteria, silently substitute tests or infer that a successful build establishes correctness.

The first repository action is synchronization of the existing delivery branch (P0). Do not edit or test stale source. Do not merge, release, tag, mark ready, change draft status, change rulesets or alter branch protection. At planning, the PR was **open, non-draft, unmerged**, although the earlier delivery report described a draft. Preserve the live PR state; do not create a new draft or convert it automatically.

The objective is to correct **RF01–RF08 as one narrow D01 fixup**, not to implement D02 or to repeat D01 from scratch. Preserve already qualified paths and historic receipts. Work incrementally with inexpensive focused tests. Only when the readiness predicate in §10 is true, commit and freeze the complete source/test candidate and run the terminal affected-package checks once. Hosted CI owns broad regression. Do not run a local workspace-wide test/coverage sweep, RustFS, adapter/comparative suites, Python benchmark tests, benchmark builds, timing experiments or profilers. No additional dependency or compiler is authorized.

At every stage record actual observations, not predicted outputs. A test exists != a test executed != a test passed in the required topology. An unresolved required row is not closed by high coverage, an unrelated green test, a pending CI run or a BLOCKED label. This plan is authorization for the stated changes and their tests, not for new product scope or independent acceptance/merge.

## 1. Inspected source and reconciliation

### 1.1 Immutable planning identities

The following were checked against GitHub during planning. Reverify them locally at P0.

| Identity | Value |
|---|---|
| Current `main` / original D01 base | `42cee207737f6c6f3680e90615fbda71bfaa93a3` |
| D01 locally tested source (historical, not F1) | `9ede2e807747e2adff43db73d1800330ea3f19f3` |
| Historical tested tree | `ff9678b994da22b84130cab26aef68d525a3333e` |
| Current PR #148 head (`START` expected) | `26b65672166f6602e82f08ec4823db00d3d71271` |
| Historical successful hosted runs | `47452153544`, `47454431577` |
| Historical package evidence | 76 library + 8 contract + 27 executed process tests; one ignored child entry point; 4,086/4,356 covered lines (93.8017%) |
| Toolchain pin, policy, original plan | Rust 1.98.1; PRE-D01-QA merged; original plan retained at `docs/pr-artifacts/d01-service-rpc/DETAILED_PLAN.md` |

The comparison `9ede2e80..26b65672` contains only 11 added Markdown files under the original D01 artifact directory. No executable input changed. The previous review verified both hosted job rosters and the full D01 changed-file inventory. Those results establish the starting evidence, **not** F1 acceptance. No local Rust execution was performed by the plan author. In particular, the exact pinned Tonic 0.14.9 upstream source was not retrievable by the reviewer; P0 requires inspection of the actual resolved local crate and forbids guessing a library API or silently changing the design if that check fails.

The current repository policy is `docs/QA_EXECUTION_POLICY.md` (effective after #147), `docs/TESTING.md`, `docs/RUST_TOOLCHAIN.md`, `AGENTS.md`, and `docs/DETAILED_PR_PLAN_AUTHORING_GUIDE.md` (especially §§3A–3G, 15–20, 27–30, 37–40). The original D01 plan §§5–8, 10, 13–16 defines the wire/service semantics and historical case IDs. The source of this work is the **existing D01 branch**, not an empty distributed crate on main. Main's standalone query/storage/segment contracts and benchmark policy are outside this fixup: the D01 base-to-head diff contains no core/objectstore/benchmark/QA/toolchain/installer code changes. F1 must preserve that boundary and the original locked dependency graph.

### 1.2 Capability status at start

| Area | Status before F1 | Treatment |
|---|---|---|
| Two-method Protobuf package; IDs and service paths | DONE + VERIFIED for D01 | Freeze schema/build.rs and wire module; regression only |
| mTLS, exact verified-leaf binding, role set, no plaintext | DONE + VERIFIED for tested paths | Retain transport security; fix startup readiness and explicit method policy only |
| Global/per-principal admission, connection/stream limits, one-slot diagnostic producer | DONE + VERIFIED for tested paths | Retain; repair shutdown lifecycle boundary, no queue/limit changes |
| Client happy-path stream, interruption/crash handling | PARTIAL | Retain algorithm; make production reader independently testable and strictly deadline-aware |
| U26/U27/U28/U30 independent transcript/deadline oracles | NOT VERIFIED / PARTIAL implementation | Missing deterministic independent frame sequences; implement and run actual reader tests |
| Bounded whole cooperative server shutdown | PARTIAL | Five seconds currently starts after transport returns; repair |
| TLS preparation before listener binding | PARTIAL | Real parsing/identity validation deferred to `serve`; repair |
| Error provenance and correlation | PARTIAL | `Remote` currently constructed from local validation and accepts invalid remote detail patterns; repair |
| Method-specific client reply validation | PARTIAL | Independent validator missing explicit Probe capability and fixed-size check; repair |
| Actual production tracing exercised by N19 | DONE, NOT VERIFIED | Current child installs no subscriber; capture actual events and assert positive and negative oracles |
| Main/CI QA/coverage | Historical DONE + VERIFIED | No classifier/workflow modification; requalify final source under existing policy |
| PKI rotation/revocation, cluster membership/catalog, shard queries and real result streaming | NOT STARTED, out of scope | D02/D04/D07/D12/D13/D15; do not implement |

### 1.3 Observed findings and source anchors

The following symbols, rather than line numbers after edits, control the implementation.

| Finding | Starting source | Exact defect / evidence gap |
|---|---|---|
| RF01 | `tests/rpc_contract.rs::client_transcript_state_is_terminal_after_invalid_input` (189–198); `rpc/client.rs::ProbeReader` | The cited contract test constructs errors and checks formatting; it never drives a reader. No independent malformed-frame/extra-after-End matrix substantiates U26–U28. |
| RF02 | `rpc/client.rs::RpcClient::{negotiate,probe_transport}`, `absolute_deadline`, `remaining`, `ProbeReader::{next_event,advance,end}` | `timeout_at` can return a ready inner future before observing the timeout; no explicit pre/post success check. After a polled read future is cancelled while retaining the reader, `stream.take()` leaves `None` and the next read silently returns EOF. |
| RF03 | `rpc/server.rs::RpcServer::serve` (258–277); `service/mod.rs::FoundationService::{close,wait_for_producers}` | Transport drain is awaited without the five-second deadline; tracker wait starts afterwards. Poisoned lifecycle lock currently lets `wait_for_producers` return `()` without proof of drain. |
| RF04 | `rpc/tls.rs::validate_pem`; `rpc/server.rs::RpcServer::new`; `tests/rpc_contract.rs::server_and_client_are_constructible_from_valid_material` | PEM label/size validation only; builder `tls_config` called in `serve` after caller binds. Placeholder `MIIB` fixtures are accepted by preparation despite invalid credentials. |
| RF05 | `rpc/client.rs::CallError`, `local_invalid_request`, local `map_err(CallError::Remote)`; `rpc/codec.rs::call_error_from_status` | Local errors appear verified remote; remote details allow empty correlation for all codes and accept client-local code 12. |
| RF06 | `rpc/codec.rs::{valid_limits,validate_negotiation_reply}`, `rpc/client.rs::ProbeReader::start` | Valid-looking Probe Start may be accepted despite capability 2 not being explicitly required. `max_message_bytes` currently accepts lower values though D01 fixes it to 16,384. |
| RF07 | `tests/rpc_process.rs::d01_child_server`, N19 tests; `rpc/server.rs::{record,trace_terminal}` | No subscriber installed in child; negative string checks cannot establish trace safety without positive evidence that real events were emitted. |
| RF08 | `service/admission.rs::role_allows` | `_method` ignored; future methods would silently inherit permissions. Both existing policies are intentionally identical. |

## 2. Scope, ownership and protected paths

### 2.1 Allowed modifications

All paths below are relative to the repository root. `D` means `crates/quervant-distributed/` and `A` means `docs/pr-artifacts/d01-service-rpc/f1/` (new subdirectory). Only these files may be added/modified. Do not remove or rename other files.

| Path | Ownership / permitted delta |
|---|---|
| `D/src/rpc/client.rs` | RF01/RF02/RF05/RF06: one private reader implementation shared by production and unit tests, strict deadline helper, local validation classification, test cases; no new public transport methods |
| `D/src/rpc/codec.rs` | RF05/RF06: error detail provenance/correlation and method-aware independent negotiation validator, existing mappings and tests |
| `D/src/rpc/server.rs` | RF03/RF04: prepared Tonic builder, bounded shutdown orchestration, typed lifecycle failure, terminal stream cleanup; RF07 minimal bounded tracing fields as specified |
| `D/src/rpc/tls.rs` | RF04: documentation/tests clarifying structural material checks vs actual prepared TLS validation; no custom crypto/PKI parser |
| `D/src/service/mod.rs` | RF03: checked lifecycle close/drain, no false success on poisoned lock, existing tracker and synchronization; tests |
| `D/src/service/admission.rs` | RF08 exhaustive role-method policy; RF05 timeout metadata classification only if needed by prescribed pipeline; targeted tests |
| `D/tests/rpc_contract.rs` | Fix misleading transcript and invalid TLS construction fixture; actual public API assertions |
| `D/tests/rpc_process.rs` | Real child protocol, RF03/RF04/RF05/RF07/Nxx tests as specified; keep existing N01–N19 |
| `D/tests/rpc/process.rs` | Bounded shutdown receipt/watchdog and exact PID/reap checks; bounded trace capture support |
| `D/tests/rpc/fixtures.rs`, `D/tests/rpc/pki.rs`, `D/tests/rpc/mod.rs` | Reuse runtime PKI/child fixture; only necessary narrowly prescribed test fixture/collector wiring |
| `D/tests/rpc/trace_capture.rs` | Optional new **test-only** file for the exact subscriber described in §7; no new dependency |
| `docs/distributed/D01-RPC-FOUNDATION.md` | Accurate contract for preparation, deadlines, interrupted readers, provenance, lifecycle and traces |
| `docs/distributed/09-SERVICE-PROTOCOLS.md`, `docs/TESTING.md` | Only narrow corrections/links for F1 contracts and test topology |
| `A/DETAILED_FIXUP_PLAN.md`, `A/preflight.md`, `A/implementation-and-verification.md`, `A/test-traceability.md`, `A/coverage-inventory.md`, `A/commands.md`, `A/decisions.md`, `A/ci-results.md`, `A/log-hashes.md` | New F1 evidence; do not rewrite earlier D01 reports |

`D/src/rpc/mod.rs` may change **only** if an existing re-export needs a new/updated error type already named in this plan. No other source file is authorized. Private test-only helper names and mechanical imports/formatting may be adjusted without architectural choice. All production source changes must trace to an F1 invariant and case.

### 2.2 Explicitly frozen

- `Cargo.lock` (including all standalone adapter locks), every `Cargo.toml`, `D/build.rs`, `D/proto/**`, `D/src/rpc/wire.rs`, `D/src/rpc/incoming.rs`, `D/src/service/types.rs`, `D/src/service/error.rs`, `D/src/service/negotiation.rs`, `D/src/service/probe.rs`, `D/src/lib.rs` are byte-identical to START. No features or dependency changes. The existing producer algorithm, fixed queue, role enum, domain error numeric mapping, request context, error messages and negotiation algorithm remain intact.
- `crates/quervant-core/**`, `crates/quervant-objectstore/**`, root workspace, `.cargo/**`, `rust-toolchain.toml`, `install.sh`, `.github/**`, `tests/qa/**`, `tests/toolchain/**`, `benchmarks/**`, historical artifacts outside the F1 subdirectory, architecture/roadmap status and release files are frozen. The original D01 lock additions are retained unchanged.
- Do not add an RPC method, generated DTO, schema tag, capability, service role, domain numeric error code, retry policy, session, public API endpoint, cert lifecycle, etcd, RustFS coupling, cluster readiness, tenant/shard authority, result streaming or telemetry backend. No unsafe, custom TLS parser, plaintext fallback, disabled verification, sleeps as correctness oracles, full transcript allocation in production, extra forwarding task/channel, new runtime, global subscriber in library, per-frame log, new dependency, `cargo update`, version adjustment, new Clippy allow, or coverage exclusion. No benchmarks or performance claims.
- No change to PR state (including draft/ready), PR title, rulesets or branch protection. Update the existing PR body/comment only with truthful F1 evidence if needed; no separate PR.

### 2.3 Cross-component impact matrix

| Boundary | Change | Must preserve / acceptance |
|---|---|---|
| Generated server/client methods and protobuf | None | W01–W05, actual N01–N19, exact same wire bytes |
| Service admission and method authority | Explicit match of existing two methods; checked lifecycle | U03–U17, N02/N03/N09/N13, no new principal creation or role inference |
| Probe producer and queue | None | U18–U25, N11/N12; one slot, bounded work, exact diagnostic data |
| Server frame adaptation | Terminal source ownership; bounded terminal diagnostics | N11/N12/N14/N16/N19; exact sequence/payload/correlation |
| Client wrapper and reader | Strict time/error/state behavior | F1-Cxx, N11/N14/N15/N16; no application retry, clean EOF |
| TLS operator configuration | Actual builder preparation before bind | F1-Txx, N01/N02/N04; real cert/CA/key, hostname/mTLS unchanged |
| Lifecycle and TCP connection bounds | Common deadline after shutdown; tracker proof | F1-Sxx, N12/N16/N17/N18; accepted connection cap intact |
| Logs and captured status | Fixed bounded fields; no secrets; test collector only | F1-Lxx, N19; no global lib subscriber |
| Local and remote storage, index/segment formats, query execution | None | Diff proof + core graph equality; CI broad regression only |
| QA and dependency graph | None | Exact lock/manifests vs START, local package gate, canonical hosted scope/aggregator |

## 3. Correctness contract, state boundaries and independent oracles

### 3.1 Observable invariants and traceability

All original D01 I01–I11 remain required. New invariant IDs refine them; they do not supersede historical requirements.

| ID | Falsifiable invariant | Source work | Required case IDs |
|---|---|---|---|
| F-I01 (RF01, I08) | The same production reader implementation accepts exactly Start → N ordered valid Samples → End → clean EOF, otherwise returns one error and never Complete. Independent literal scripts exercise every missing/invalid/extra transition. | §4 | F1-C01–C18, C21, N11/N16, U26–28 |
| F-I02 (RF02, I06/I08) | One checked monotonic deadline spans unary/open/each read/final EOF. At `now >= deadline`, even a ready buffered message/EOF cannot produce success. No renewed budget. A cancelled polled read drops the source; a retained reader reports interruption once, not clean EOF. | §4 | F1-C19–C25, N14/N15, U30 |
| F-I03 (RF03, I06/I07) | Close registration/admission before initiating Tonic drain. One five-second budget covers transport and task tracker wait. Return OK only if transport succeeded and tracked producers actually drained in time. Poison/timeout cannot be reported clean; cancelled/dropped server cannot silently keep application work alive. | §5 | F1-S01–S10, U17/U19, N12/N16/N17/N18 |
| F-I04 (RF04, I03) | `RpcServer::new` succeeds only after real Tonic TLS preparation accepts operator material and service config; caller binds only after successful preparation. Invalid DER/trust/key pair cannot yield a prepared server. No plaintext/native-root fallback. | §6 | F1-T01–T06, U06, N01/N02/N04 |
| F-I05 (RF05, I05) | Local syntax/shape/budget errors are LocalValidation, not Remote. Only a bounded known consistent status detail with allowed correlation provenance is Remote. Code12 remains client-local. No peer status text exposed. | §4.5 | F1-E01–E10, U13/U31, N03/N06/N08/N14 |
| F-I06 (RF06, I04/I08) | Client checks its own method contract independently of server negotiation; Probe success requires cap2 explicitly required and enabled; fixed message ceiling exactly 16,384. No unknown local semantics enabled. | §4.4 | F1-C13–C18, F1-V01–V05, U29, N06/N07/N11 |
| F-I07 (RF07, I11) | The test actually observes real production admitted and terminal tracing events in a distinct child; only prescribed fields/values, bounded event counts, no private key/PEM/DER/principal/spoofed metadata/raw status strings. No library-owned subscriber. | §7 | F1-L01–L04, U32/N19 |
| F-I08 (RF08, I03) | Each existing method has explicit exhaustive policy for all five roles; no wildcard or ignored method, new Method variant requires an explicit compiler-checked policy. | §8 | F1-A01–A02, U05/N03 |
| F-I09 (I01/I02/I09/I10) | No scope/dependency/wire drift; actual child topology and instrumented production paths verified; ≥85% changed package production line coverage and hosted required gates. Evidence distinguishes historic, focused, final and hosted identities. | §§9–13 | QF01–QF06, HF01–HF03 |

### 3.2 State transitions

Client reader states: `NeedStart`, `Samples(next_sample)`, `NeedEnd`, `Complete`, `Failed`. The existing representation may keep `next_sample` as a separate u32. There is no successful externally visible End until a **separate clean EOF observation** before the deadline. A cancellation of a polled `next_event` future before it returns discards the source; reader remains in a nonterminal state until next call observes missing source and fails. Complete and Failed are terminal/fused; after either, `next_event` returns `Ok(None)`, but `is_complete` is true only for Complete. Never turn Failed/interrupted into Complete. Do not create another source, session, automatic reconnect or retry.

Server states: prepared (TLS already validated, no listener owned) → serving → closing (service admission token cancelled and tracker registration closed under existing mutex) → transport drain and tracker drain within one absolute budget → clean success / typed failure. Transport signal is internal and only released after the service-close attempt. If lifecycle lock poisoned, fail closed and return typed error, not OK. If server future exits independently without a shutdown signal, close application service and treat unexpected completion as failure. If shutdown watchdog expires, owning caller must tear down runtime/process; no clean drain claim. Do not interpret dropping the serving future as proof all Tonic-internal tasks ended.

TLS states: raw bounded PEM blobs → structurally validated `ServerTlsMaterial` → configured service/bindings and **prepared** Tonic server builder with actual validated TLS acceptor → caller binds → serve. Invalid config cannot cross prepared boundary. Configured CA and identity supplied explicitly; actual peer validity/chain/usage/SAN checked by existing TLS library at handshake, not by a new application parser.

Errors: local rejected before sending, remote typed detail, transport status/failure, protocol violation, and successful result are mutually distinguishable at the public `CallError` boundary. `domain_code()` is a reporting classification, never proof of remote authenticity. `as_service_error()` remains exclusively a verified remote detail accessor.

### 3.3 Failure/cleanup table

| Condition | Required result / precedence | Cleanup and subsequent state |
|---|---|---|
| Invalid local timeout/header/shape | `LocalValidation(ServiceError)`; syntactic validation before network | No RPC dispatched; no remote detail fabricated; channel reusable |
| Local timeout elapsed before/after poll (including equality) | `Transport(Deadline)` even if ready data/status arrives; already terminal reader remains fused | Drop RPC future/source, no event or End; Failed, no retry |
| Remote valid application rejection before admission | `Remote` only per §4.5 | No fabricated success; existing server no-dispatch rule |
| Bare transport status / malformed detail | `Transport(Status(code))` / `ProtocolViolation` respectively | No Remote; no End; no raw peer string retained |
| Invalid/gap/duplicate/wrong ID/sample/end/shape | `ProtocolViolation(Transcript)` (or Reply for invalid embedded negotiation, see §4.3) | Drop source, one error, no Complete |
| End then extra frame, status error, EOF timeout | Extra = Transcript; status = normal typed decoding; timeout = Deadline | Do not yield End; drop source, Failed |
| Pending read future cancelled while reader retained | On next nonterminal read, `Transport(Closed)` (unless deadline has expired, Deadline wins) | Taken source dropped at future cancellation; one error then fused, `is_complete=false` |
| Reader dropped early | Source dropped, no retry | Server producer cancellation/deadline release per existing contract |
| Server shutdown while active/stalled | Cooperative cancel, no successful interrupted transcript; `DrainTimeout` if transport/tracker misses deadline | No new producers; work released when cooperative; caller tears down on failure; no unlimited wait |
| Unexpected transport exit/error | Close service, bounded tracker drain, `Transport` if drained; `DrainTimeout` if deadline exceeded | Never return OK unexpectedly |
| Lifecycle poison | Cancel admission token, do not register, typed `Lifecycle` (or DrainTimeout if deadline exceeded) | Never assert tracker drained without proof; bounded return |
| Malformed TLS material or mismatched pair | `StartupError::Tls` from `RpcServer::new`, structural config errors earlier | No prepared server/listener; no fallback |
| Overload/invalid capability/auth | Original D01 typed error and no dispatch; no limit change | Existing RAII restoration; subsequent legitimate call works |
| Process death | Transport/protocol failure, no End, no replay | Transient work only; new independent child works |
| Persistent mutation/rollback/format migration/storage fault | N/A | D01 owns no durable state or storage operations |

Use independent literal DTOs, expected outputs/error variants, paused monotonic time, explicit poll gates, real TCP/mTLS and actual counters. Never generate test expected frames by calling the producer, negotiation mapper or codec under test. No random tests/dependencies: finite adversarial matrix plus one-field mutations and controlled paused time are adequate for the specified D01 risks; real-process tests cover the actual transport. Existing small-domain negotiation matrices remain intact.

## 4. Design and implementation — client reader, deadlines, errors and validation (RF01/RF02/RF05/RF06)

### 4.1 One production reader implementation with a narrow test seam

Do not add a second transcript validator, fake the service under test, add a production message-transport abstraction or expose testing APIs. Reuse current `ProbeReader` state machine, `codec::frame_matches`, `codec::validate_negotiation_reply`, existing `start`/`sample`/`end` logic and Tonic generated client. Mechanically move the reader's private state and methods into a generic **private** `ProbeReaderCore<S>` where `S: futures::Stream<Item = Result<wire::ProbeFrame, tonic::Status>> + Unpin`. The sole production instantiation uses `tonic::Streaming<wire::ProbeFrame>`; test instantiations use a bounded scripted stream. `ProbeReader` is a public thin owner of that core, retaining the existing public `next_event`, `is_complete` and redacted `Debug` behavior. No public generic, new dependency, forwarding task/channel, unsafe pin projection or prebuffering. Confirm at P0 that pinned `Streaming<T>` implements the required Stream/Unpin semantics, and that its `message()` is equivalent to polling the Stream for `Some(Ok(frame))` / `Some(Err(status))` / `None`. If Unpin alone is unavailable but semantics are identical, the one preauthorized mechanical adaptation is to store `Pin<Box<S>>` in the core and call `source.as_mut().next()`; no different protocol handling. If Stream does not preserve required trailer/error semantics, STOP RF01/RF02 and provide pinned source evidence (M04/M19); do not fabricate EOF.

Prescribed private state:

```rust,ignore
// Names may differ only mechanically; semantics and ownership are fixed.
struct ProbeReaderCore<S> {
    source: Option<S>, // or Option<Pin<Box<S>>> under the exact Unpin rule
    request_id: RequestId,
    requested: ProbeInput,
    header: HeaderInput,
    deadline: tokio::time::Instant,
    state: TranscriptState,
    next_sample: u32,
}
enum TranscriptState { NeedStart, Samples, NeedEnd, Complete, Failed }
pub struct ProbeReader { core: ProbeReaderCore<tonic::Streaming<wire::ProbeFrame>> }
```

Remove the redundant independent `finished` flag; `Complete` and `Failed` are the only terminal states. Keep a single `next_sample`, initialize to 1. No source can be returned to the reader after a terminal error, successful End or cancelled future. `is_complete()` compares the state to `Complete`, not whether the source is absent. Debug exposes only validated correlation ID and state, never source/headers/raw status/credentials.

### 4.2 Strict monotonic deadline helper

Reuse the existing `MAX_CALL_TIMEOUT=12s`, `CONNECT_TIMEOUT=3s` and checked monotonic `Instant`. `absolute_deadline` rejects `Duration::ZERO` and >12s as LocalValidation(InvalidRequest) before any send; checked-add failure is Transport(Deadline). Remove `remaining`'s current one-nanosecond fabrication on expiration. Implement **one** private helper:

```rust,ignore
fn check_deadline(deadline: Instant) -> Result<(), CallError> {
    if Instant::now() >= deadline {
        Err(CallError::Transport(TransportFailure::Deadline))
    } else { Ok(()) }
}
async fn await_before_deadline<F: std::future::Future>(
    deadline: Instant, future: F,
) -> Result<F::Output, CallError> {
    check_deadline(deadline)?;
    let result = tokio::time::timeout_at(deadline, future).await
        .map_err(|_| CallError::Transport(TransportFailure::Deadline))?;
    check_deadline(deadline)?; // applies even when inner output is an error
    Ok(result)
}
```

For `remaining(deadline)`, capture `now` once; if `now >= deadline` return Transport(Deadline); else return `deadline.duration_since(now)` (nonzero). Use the result immediately for `Request::set_timeout`. Do not refresh deadline after validation, RPC headers, message, Start, Sample, End or EOF. The server work budget in the body is independent. After input syntax validation succeeds, check deadline before sending. For both wrapper methods, wrap the generated RPC future with `await_before_deadline`. Classify its status only after the outer deadline check succeeds. For unary, run independent reply validation, then check deadline again immediately before returning a successful reply; no late success. For stream open, check again immediately before constructing/returning reader, drop the received stream if expired. Connect retains the three-second configuration and actual TLS handshake; use the same helper with one checked connect deadline (starts before awaiting `Endpoint::connect`) in place of the existing outer timeout, preserving typed connect/TLS error mapping. No timeout extension or retry.

Why explicit checks: pinned Tokio's `Timeout::poll` polls the inner future first. `timeout_at` alone is not a strict equality or buffered-ready-result oracle. At equality deadline wins, including if EOF is already ready. Synchronous validation is bounded but can cross the time boundary; check immediately before publishing success. Once a result was successfully delivered before its deadline, later reads on a terminal Complete reader remain `Ok(None)`; do not retroactively fail it.

### 4.3 Exact reader algorithm

Implement this control flow in the private core. The public wrapper delegates directly; tests call the same core method. No independent test copy.

```text
next_event():
    if state is Complete or Failed: return Ok(None)
    if deadline expired:
        take/drop source; state = Failed; return Err(Deadline)
    take source out of self; if absent:
        state = Failed; return Err(Transport(Closed))
    # source owned by this invocation: dropping a polled future drops actual source.
    result = await next frame via await_before_deadline(original deadline, source.next())
    if None before NeedEnd's separately validated EOF: fail Transcript
    if Err(status): classify using §4.5 (early allowed only while NeedStart); fail
    if Ok(frame): verify exact frame correlation; apply state-specific checks below
    after every successful bounded validation, check_deadline(original deadline)
    if valid nonterminal event:
        commit next state; restore source; return Ok(Some(event))
    if valid End frame:
        do NOT publish End or set Complete
        await separate source.next() via same deadline helper
        None -> check deadline once more; commit Complete; drop source; yield End once
        Some(Ok(_)) -> fail Transcript; no End
        Some(Err(status)) -> classify with early=false; fail; no End
        deadline -> fail Deadline; no End
    every fail: set Failed; drop owned source; return exactly one Err
```

Use a private `advance`/`read_frame` helper or the existing `start`/`sample`/`end` methods as appropriate; **avoid early `?` returns from `next_event` that skip terminal cleanup**. Centralize finalization in one match on the result of the inner read/validation future, as in current `next_event`, and mark `Failed` on every returned error. If helper methods update `next_sample` before the final time check, error finalization still sets Failed; no successful event may escape after expiration. For End, state remains NeedEnd until the clean EOF and final time check succeed; set Complete only in finalization. A dropped future before it is first polled has not taken the source and does not cancel; a dropped future after `take()` cancels the underlying stream and leaves an observable interrupted read. If the retained reader is called again at/after deadline, Deadline takes precedence over Closed. If source is missing after a cancelled polled read before deadline, return `Transport(Closed)` once, never `Ok(None)` as the first observation. No extra reader task or cancellation token needed; ownership of the Tonic stream is the cancellation mechanism.

Frame rules (unchanged except RF06):

- Every frame request ID equals original 16 validated nonzero bytes. Start sequence 0, present Start oneof, present embedded negotiation, exact requested shape, within returned limits. Validate negotiation via §4.4 with Method::ProbeTransport. A bad embedded negotiation is `ProtocolViolation(Reply)`; other frame/state/shape errors `ProtocolViolation(Transcript)`. Both map to domain IncompleteStream. Do not normalize invalid replies into success.
- Samples exactly 1 through requested N, one Sample event, exact requested bytes length, every byte equal to `sequence % 251`; checked increment. No duplicate/gap/out-of-order/Start/End before required Samples. Keep at most one frame and constant-sized counters; no full transcript retention. The only permitted End sequence is checked `N+1`, counts and checked total exactly `N * sample_bytes`; do not reconstruct totals from untrusted End counts. Return checked expected sequence; no saturating arithmetic used as error concealment.
- End accepted only after EOF as above. Unknown-only protobuf event yields missing oneof and is rejected; unknown unrelated fields remain legal per original schema. A status without a good detail is not success. All terminal errors release source and fuse; `is_complete=false` for errors. No success from absent source/empty stream or bare OK.

### 4.4 Independent successful negotiation validator (RF06)

Change private `codec::validate_negotiation_reply` signature to include `method: Method`; update **all** callers and tests. Keep existing independently implemented expected intersection, canonical list checks, required-capability inclusion, local known-capability check, version/request ID/server role/limits checks. Do not call `service::negotiation::negotiate` to validate a reply. Do not change the server negotiation algorithm or locally reject unknown required capabilities that should be sent to the server.

Prescribed additions:

1. In `valid_limits`, require `limits.max_message_bytes == MAX_MESSAGE_BYTES as u32` (exactly 16,384); keep remaining limits in original allowed ranges. Zero interval max remains allowed. Reject missing limits. Do not let advertised values enlarge local limits.
2. Require the original requested body timeout to be within the returned advertised `max_timeout_ms` for successful replies. A server advertising a smaller limit than the accepted body budget contradicts the existing server contract; reject, do not clamp. This narrow consistency assertion applies to both methods and must be tested explicitly (F1-V05).
3. Exhaustively match `method`: `Negotiate` has no additional required method capability. `ProbeTransport` requires `requested.required_capabilities.contains(&2)` **and** `reply.enabled_capabilities.contains(&2)` (supported intersection and required inclusion independently validated). If absent or optional-only, any successful response is invalid even if otherwise plausible. Preserve server-side typed rejection for the real request; wrapper sends structurally valid missing/optional-only cap2 request to server rather than synthesizing a remote result. No implicit session or cached grant.
4. Keep forward-compatible unknown advertised capabilities (sorted, unique, nonzero, max16, must include 1) when not enabled locally; if a requested unknown is advertised and appears in enabled intersection, reject. A future capability is not activated just because it is advertised. Original version 1 and server role 4 remain exact.

### 4.5 Error provenance and correlation (RF05)

Add `CallError::LocalValidation(ServiceError)` to the public enum. `local_invalid_request`, client-side `validate_header` and `validate_probe_spec` map to this variant, not Remote. `domain_code()` returns the contained code for both LocalValidation and Remote; `Display` for both uses the fixed domain message. `as_service_error()` returns Some **only** for Remote, None for LocalValidation/Transport/ProtocolViolation; callers wanting local detail can match the explicit variant. No new error numeric values or new public RPC methods. Preserve `CallError` error trait, fixed display text, no raw peer messages. `grpc_to_domain` remains reporting-only and cannot be used to promote a bare status into Remote. Existing transport `Closed` means a lost/interrupted source and reports domain Cancelled; no new status code.

Amend private `call_error_from_status(status, expected, allow_early: bool)` (or a private enum `BeforeStart/AfterStart` with the same two values). The decoder has these **literal** rules in order; no guessed semantic fallback:

| Observation | Classification |
|---|---|
| Empty `status.details()` | `Transport(Status(actual_grpc_code))` |
| Details >64 bytes; malformed protobuf; unknown code/zero; mismatched gRPC status; nonempty ID invalid length/allzero/foreign | `ProtocolViolation(Reply)` |
| Domain code12 (`IncompleteStream`), even matching DataLoss + valid ID | `ProtocolViolation(Reply)` — client-local only, not verified remote |
| Code1 (`InvalidRequest`), empty ID, `allow_early=true` | Remote, None (early invalid/missing ID or invalid pre-envelope metadata) |
| Code1 with exact valid ID | Remote, Some(expected), even if `allow_early=false`; preserve generic bounded mapping |
| Codes2/3 (`Unauthenticated`/`Forbidden`), empty ID, `allow_early=true` | Remote, None; these occur before validated caller correlation |
| Codes2/3 with any nonempty ID or `allow_early=false` | ProtocolViolation(Reply) |
| Codes4–11, empty ID | ProtocolViolation(Reply) — typed post-envelope errors require exact ID |
| Codes4–11, exact valid ID with matching gRPC code | Remote, Some(expected) |
| Any other empty ID with `allow_early=false` | ProtocolViolation(Reply) |

Use `allow_early=true` on initial generated unary/stream-open response and the first read while NeedStart (some framework errors may arrive in first stream status); `false` once a validated Start has been delivered, including status after End. Do not require peer-provided status message text to match; ignore it, always use fixed local error messages. `grpc_code_for` and `ErrorCode` still define all 12 stable mappings; tests can exercise mapping for 12 without accepting its encoded form as remote. No registered server operation emits code12. All server typed post-envelope errors must carry the validated ID: attach it on any `FoundationService::probe_transport` lifecycle-lock failure (§5.2); preserve early errors with empty ID. Keep framework pre-handler status without details a transport failure.

In both `ControlAdapter` handlers, authenticate and authorize **before** extracting application `grpc-timeout` metadata. Current extraction precedes authentication. This narrowly restores the original rejection order for early app-level metadata rejection and keeps early code1 uncorrelated (request ID has not been validated yet). Standard Tonic pre-handler rejection is still allowed, but must never dispatch or fabricate typed admission. Keep `grpc_timeout` duplicate/ASCII checks; body/header value parsing and deadline calculation remain in existing `Admission::admit`. For a syntactically malformed timeout value that reaches the admitted handler after correlation is validated, current `deadline_from` returns code1 with ID. No changes to gRPC framework or authentication data source. No new code paths for forged metadata.

### 4.6 Exact deterministic test seam and scripts (write test inventory before production changes)

Tests reside in `rpc/client.rs` and `rpc/codec.rs` private unit modules and use actual production core/helper. No production-only test knobs. Create a finite `ScriptedSource` test fixture implementing Stream, holding a test-local queue of literal steps: `Frame(wire::ProbeFrame)`, `Status(tonic::Status)`, `Eof`, `WaitUntil(Instant, next step)` and `Pending` (never-ready). It may use `Pin<Box<Sleep>>`, explicit `poll_next` and a `Drop` sentinel (`Arc<AtomicBool>` or exact drop counter); no real sleeps, random scheduling or fake TLS for process tests. `WaitUntil` returns the supplied next step only when its pinned sleep is ready. `Eof` must actually return None, not an OK frame. Count polls/drops and assert source dropped on every terminal case, still retained after each valid nonterminal read. `futures::poll!` on a pinned future supplies explicit pending barrier, `tokio::time::advance` under `#[tokio::test(start_paused = true)]` controls boundary. Use a deliberately small script (<=8 steps per case except the maximum-shape original N11) and fresh core for each case.

Literal fixture (not produced by server or `frame_from_event`): request ID `[0x11;16]`, offered versions `[1]`, required `[2]`, optional `[1]`, body timeout `1000`, count2, bytes3, interval0. Literal valid Start: ID same, seq0, reply selected1, supported `[1,2]`, enabled `[1,2]`, role4, all six advertised limits exactly default (`16384,10000,128,8192,1000,1048576`), shape `2,3,0`. Sample seq1 data `[1,1,1]`, seq2 `[2,2,2]`, End seq3 `emitted_samples=2,payload_bytes=6`; then EOF. Write each expected event/field independently; compare exact type/ID/sequence/bytes/totals and `is_complete`. For unknown-only event use literal protobuf bytes with an unknown event field and verify resulting `event=None`. Test can construct independent DTO literals but must not generate valid expected replies with server code. One-field mutants each start from a fresh fixture. A script failing after a prefix must assert that exact valid prefix, exactly one specified error, **no End**, source dropped and subsequent `Ok(None)` with `is_complete=false`. For successful End assert it is delivered only after EOF poll, source dropped, subsequent `Ok(None)` twice, `is_complete=true`.

Name actual tests with prefix `f1_c`, `f1_e`, `f1_v` and include exact case labels in assertions. Group rows in table-driven tests only if each is executed and reports its ID on failure; record actual counts rather than pretending one row equals one test binary case.

| Case | Script / precise mutation | Expected observation |
|---|---|---|
| F1-C01 / U26 | Literal valid Start, sample1, sample2, End, EOF | Exact 4 events, End only after EOF, Complete |
| F1-C02 / U26 | Immediate EOF; separately Start then EOF; separately Start/sample1 then EOF; separately all samples then EOF | Transcript error after indicated prefix, no End |
| F1-C03 / U27 | Wrong request ID on Start, Sample, End independently; also ID length15/zero | Reject at corrupted frame, no End |
| F1-C04 / U27 | Start seq1; Sample as first event; absent Start oneof; unknown-only event | Transcript, no successful Start |
| F1-C05 / U27 | Start then duplicate Start; Start then Sample seq0 | Transcript after Start |
| F1-C06 / U27 | Start then seq2; Start/seq1 then seq1; Start/seq1 then seq3 | Gap, duplicate, out-of-order rejected at frame |
| F1-C07 / U27 | End directly after Start; End after only sample1; extra Sample seq3 after both | Reject before End |
| F1-C08 / U27 | Sample length0, length2, length4, correct length wrong first/middle/last byte, missing oneof | Reject each independently |
| F1-C09 / U27 | After valid samples, End seq2, seq4, count1/3, payload5/7, missing oneof | Reject each independently |
| F1-C10 / U28 | Valid End followed by extra Sample, extra End, or extra Start | No validated End; Transcript |
| F1-C11 / U28 | Valid End followed by `Status::new(Unavailable, sentinel)` (no details) | Transport(Status(Unavailable)); no End, no sentinel retained |
| F1-C12 / U28 | Valid End followed by typed status7 with exact ID; separately malformed detail/foreign ID | Remote deadline error / Reply violation, no End |
| F1-C13 / U27/U29 | Missing embedded negotiation; wrong embedded ID/version/role; absent limits | Transcript for absent negotiation, Reply for invalid negotiation |
| F1-C14 / U27 | Change Start count/bytes/interval one at a time, including out-of-advertised bound | Transcript, no Start |
| F1-C15 / U27 | Start shape exact but advertised sample count/bytes/interval/payload smaller than shape | Transcript; each lowered bound independently |
| F1-C16 / RF06 | Request cap2 omitted entirely; crafted plausible reply enabled only requested intersection | Reply, no Start |
| F1-C17 / RF06 | Request cap2 optional-only; reply advertises/enables2 | Reply, no Start |
| F1-C18 / RF06 | Correct required2 but supported/enabled2 omitted or extra unknown enabled | Reply, no Start |
| F1-C19 / U30 | Already expired at first read with ready valid Start; exactly deadline and one tick after | Deadline, zero source polls, dropped; no events |
| F1-C20 / U30 | Start and sample1 before deadline, advance to exact original deadline with sample2 already ready; separately advance one tick past | Deadline, no sample2, no refresh |
| F1-C21 / U28/U30 | All valid frames incl End ready, EOF pending until exact deadline / one tick past (separate) | Deadline; End withheld; Failed |
| F1-C22 / U30 | End and EOF already ready, consume prior prefix before deadline, advance to equality before next read | Deadline, no End or late success |
| F1-C23 / U30 | Same helper used by unary/open: immediately ready inner value before deadline (success), already expired (no poll), gated ready at exact equality (failure), gated error at equality (Deadline wins). Prove actual helper is called by both wrappers and reader. | Exact outcomes; no timer-only shortcut |
| F1-C24 / RF02 | Consume Start; manually poll next_event against Pending, assert Pending, drop that future while retaining core/reader. Source drop sentinel increments. Next read before deadline; next read after deadline in separate instance. | Closed / Deadline respectively; exactly one error, no Complete, no retry |
| F1-C25 / RF02 | Construct and drop unpolled read future; then read valid script. Separately drop reader with pending source. Complete reader read after deadline. | Unpolled drop preserves source; reader drop releases it; completed remains Complete/fused |

For C21/C23 use `WaitUntil` with a pinned sleep, first assert Pending by explicitly polling the relevant future; advance paused time, then await the future. This exercises the case where the inner future is ready when the timer is ready. Also assert one tick before deadline can succeed (choose 1ms separation; no reliance on platform nanosecond resolution). C19/C20/C22 must assert no poll on expired source; C21/C23 assert late ready result discarded even though polled. C24 must actually poll pending before cancellation; dropping an unpolled future is a distinct C25 case. F1-C24 does not claim a fake stream proves TCP cancellation: the real test in §9 exercises a retained production reader and actual server permit/counter recovery.

Additional codec/response tests:

| Case | Exact acceptance |
|---|---|
| F1-E01 | Local invalid timeout zero/>12s, invalid ID/lists/shape produce LocalValidation; `as_service_error()==None`, exact domain code and fixed text. Real connected wrapper negative call asserts zero server dispatch (N08 supplement); do not test only constructed enums. |
| F1-E02 | Literal status details with code1 + empty ID before Start, code1 + exact ID in either phase; Remote, expected code/ID. |
| F1-E03 | Codes2/3 empty ID before Start accepted; nonempty exact ID rejected; same empty ID after Start rejected. |
| F1-E04 | Every code4–11 with matching status and exact ID accepted; empty ID rejected in either phase. |
| F1-E05 | Code12 + DataLoss + exact ID and empty ID rejected as Reply; stable domain↔gRPC mapping remains tested for all 12 codes. |
| F1-E06 | Code0/unknown, malformed/truncated protobuf, >64 bytes, mismatched grpc status, wrong/zero/15/17-byte ID all rejected; exact valid detail passes. |
| F1-E07 | Empty detail + any representative transport error remains Transport, not Remote; domain reporting classification doesn't change provenance; fixed Display, raw sentinel absent. |
| F1-E08 | Reader status before Start allowing early code1/2/3, same status after valid Start fails protocol; End + early error also fails; actual reader, not codec alone. |
| F1-E09 | Real N03 spoofed metadata still rejected as auth/role before application timeout extraction; valid actor with malformed/duplicate timeout either framework-rejected without typed detail or typed InvalidRequest per original plan, zero dispatch. If framework sanitizes metadata before handler, unit-test adapter helper ordering and record actual framework classification, do not simulate successful dispatch. |
| F1-E10 | Internal lock-poison after validated request carries exact ID (unit test from service seam); no empty-ID post-envelope error; no producer spawned. |
| F1-V01 | Literal valid Negotiate, Probe method-aware responses accepted; correct known intersection, unknown optional advertised but unrequested remains unenabled. |
| F1-V02 | `max_message_bytes` 0,1,16383,16385,u32::MAX rejected; 16384 accepted; other limits min/max/invalid remain tested, zero interval allowed. |
| F1-V03 | Wrong ID/version/role, absent limits, invalid lists (zero, unsorted, duplicate, >16), missing required, enabled extra/missing, unknown enabled rejected; retain all existing U29 cases. |
| F1-V04 | Method-specific required2 omission/optional-only rejected even with plausible success; correct required2/enabled2 accepted; ordinary Negotiate with no capabilities remains valid. |
| F1-V05 | Valid advertised timeout equal to requested body budget passes; one less rejects for both methods; no enlargement/clamp. |

Remove or rename the misleading `client_transcript_state_is_terminal_after_invalid_input` test in `tests/rpc_contract.rs` to an accurately named public **error classification/display** test; preserve its useful assertions and add LocalValidation/Remote distinction. It must no longer be cited as transcript-state evidence. F1 traceability explicitly supersedes original U26–U28/U30 PASS claims with real production-reader tests; do not alter historical receipts.

## 5. Design and implementation — whole-shutdown bound and lifecycle proof (RF03)

### 5.1 Prepare, serve and close ownership

Do not replace `BoundedIncoming`, `BoundedIo`, `Admission`, `CancellationToken`, `TaskTracker` or the existing mutex-protected registration boundary. Preserve every transport builder setting from START (HTTP/2 only, mTLS, message/header/window/frame limits, stream/concurrency caps, load shed, keepalive, connection max age/grace and handler timeout). No new long-lived task, runtime or queue.

`RpcServer::new` will retain the prepared Tonic `Server` builder per §6. `serve` creates the actual service router and uses a **new internal** `CancellationToken` for both `BoundedIncoming` and Tonic's `serve_with_incoming_shutdown` signal. Do not give the caller's external shutdown token directly to the incoming stream or to Tonic's drain signal. The current code does so, creating a possible ordering ambiguity between incoming termination and closing the registration lock. Only the serving orchestration (and its drop guard) may cancel the internal token. The external token is observed by the orchestration. Close service admission/registration before cancelling the internal transport token. This maintains the original shutdown lock invariant even if incoming is polled first by Tonic.

Use the existing constant `SHUTDOWN_WAIT=Duration::from_secs(5)`. Measure the monotonic deadline when the serving orchestration **observes** shutdown, not when transport drain has finished; this is an application-level cooperative bound, not a promise of OS scheduling precision or immediate network teardown. Construct the absolute deadline once via `Instant::now().checked_add(SHUTDOWN_WAIT)`. If checked add somehow fails, close/cancel and return `DrainTimeout`; do not use an unlimited fallback.

### 5.2 Checked service lifecycle

In `service/mod.rs`:

- Introduce `pub(crate) fn close_checked(&self) -> ServiceResult<()>` on `FoundationService`. Reuse the existing synchronous mutex and existing `closing` flag; on a valid lock, set `closing=true`, cancel admission's shutdown token, and close the existing tracker **under that same lock**, in that order, then return Ok. If already closed, return Ok (it must have reached the checked close sequence before releasing the lock). On poisoned lock, cancel admission's token, return `ServiceError::early(Internal)` and do not recover poisoned state, register a task or pretend tracker closure was proved. No lock held across await.
- Keep the public `close(&self)` signature and idempotent cancellation semantics for compatibility; delegate to `close_checked` and discard its result **only in this public best-effort signal API**. Document that it does not prove drain. Production serving uses `close_checked`, never the unchecked wrapper for reporting success.
- Change the crate-private `wait_for_producers(&self)` to `async fn ... -> ServiceResult<()>`: lock lifecycle briefly, clone the tracker, release lock, await `tracker.wait()`, return Ok. Poison returns Internal, not a successful early return. It is called only after a close attempt; ordinary clean close must have closed the tracker. Update existing test call sites to require `.await.expect(...)` or exact expected failure; do not discard a Result in normal drain paths. A poisoned lock is not a reason to call `into_inner` or bypass the guard.
- In `FoundationService::probe_transport`, when `self.lifecycle()` fails after validated request ID is known, map the fixed error code into `ServiceError::new(error.code(), Some(request_id))`. The existing `ProbeHandle` is dropped, so context and source release normally. Keep the admitted-but-not-registered closing check, tracker spawn under lock and no-await rule. Do not change producer or queue implementation. No dispatch/producer count increment on failed registration.
- Add public Rust enum `ServerError::Lifecycle` (fixed Display `service lifecycle failure`), used only for inability to prove checked service close/tracker wait. This is a local transport-server error, not a new domain/wire error. Retain `Tls`, `Transport` and `DrainTimeout` variants and fixed text. `Tls` remains for compatibility, though malformed operator TLS now normally fails before serving. No raw lock/transport/credential text in errors.

### 5.3 Prescribed orchestration and single absolute shutdown budget

Implement a private `await_drain_before<F: Future>(deadline: Instant, f: F) -> Result<F::Output, ServerError>` in `rpc/server.rs`, with the same pre-check / `timeout_at` / post-check shape as the client helper, but `ServerError::DrainTimeout` and the server's deadline. Keep client and server error families separate. Reuse the same server helper for **both** the transport and tracker stages. A private `finish_drain` function may encapsulate the exact two awaits described below, so unit tests can inject deterministic futures at this boundary without running a fake production server. Use that function in the real server, not a test-only replica.

Prescribed structure (pseudocode; use actual pinned Tonic ownership/types):

```text
serve(self, listener, external_shutdown):
    internal_stop = CancellationToken::new()
    install stack-owned ShutdownOnDrop guard(service Arc, internal_stop.clone())
    incoming = BoundedIncoming::new(listener, limits.max_connections, internal_stop.clone, stats)
    router = prepared_builder.add_service(existing generated control service)
    serving = pinned router.serve_with_incoming_shutdown(incoming,
                      async move { internal_stop_clone.cancelled().await })
    # The serving future is polled in this task; never spawn/detach it.
    initial = select! biased:
         external_shutdown.cancelled() => ShutdownRequested
         serving.as_mut() => UnexpectedExit(actual result)
    deadline = checked Instant::now() + 5s
    close_result = service.close_checked()       # always attempted
    internal_stop.cancel()                      # only AFTER close attempt
    if initial == ShutdownRequested:
         transport_result = await_drain_before(deadline, serving.as_mut())
         if timed out: drop serving; return DrainTimeout
         # actual transport Result is retained even if Err
    else:
         transport_result = the already returned result
         # do not poll a completed serving future again
    tracker_result = await_drain_before(deadline, service.wait_for_producers())
    if timed out: return DrainTimeout
    if close_result or tracker_result is Err: return Lifecycle
    if initial == UnexpectedExit or transport_result is Err: return Transport
    final deadline check; if expired return DrainTimeout
    return Ok(())
```

`tokio::select! { biased; ... }` gives an already-observed external cancellation precedence over simultaneous transport completion. After that select, the exact same serving future must continue to be polled while draining, not reconstructed, aborted immediately, or awaited without a bound. Use `Box::pin` or `tokio::pin!` with a borrow that permits normal drop; no unsafe. Keep the internal token and guard owned by this call. On an early transport error or unexpected clean exit (without external shutdown), still close application admission, signal internal stop and await tracker under the same five-second budget; never return clean success. Error precedence: expired budget → DrainTimeout; unprovable lifecycle before expiry → Lifecycle; otherwise unexpected/failed transport → Transport; only requested shutdown plus both proven drains before deadline → Ok. If `close_checked` is Err, still attempt transport and tracker bounded cleanup; do not return success. A `DrainTimeout` may mean the transport or tracked producer did not drain; it does not claim that Tonic's internal network tasks are already gone. Caller must terminate owning runtime/process after this failure.

Implement a small private `ShutdownOnDrop` RAII guard with `Arc<FoundationService>` and internal token. Its Drop calls `close_checked` best-effort (ignore only the result here), then cancels internal token. It spawns no work and does not await. Normal exit may run the guard idempotently; an externally aborted/dropped serving future closes application admission and signals cancellation, but cannot claim cooperative transport/task drain. Do not add a separate OS signal handler. A caller abandoning the serve future must tear down the owning runtime or otherwise supervise cleanup; document distinction from a successful `serve` return. The guard does not replace the actual checked drain path.

**Framework prerequisite:** P0 inspects pinned Tonic's `serve_with_incoming_shutdown`, `ServerTlsConfig` and `Server::tls_config`; note which future drives signal, incoming and transport watchers. Dropping `serving` on timeout is the bounded return boundary, not proof that Tonic cancels each spawned internal task. Do not invent a custom transport cancellation API or assert a library-internal guarantee unsupported by the actual source. If continuing to poll a pinned serving future and using a distinct internal token is not supported, M04/M19 STOP. Do not bypass Tonic or extend time limits.

### 5.4 Terminal frame adaptation ownership

Keep one existing `FrameStream` that maps domain events to generated frames. Change its `inner` to `Option<ResultStream<ProbeEvent>>` and retain `done`/terminal state so that on terminal mapping error, inner error, or EOF, the source is immediately taken and dropped, not retained until the outer wrapper is eventually dropped. This fulfills the original §7.2 terminal-source contract and complements RF03. Do not add another channel, forwarder, producer or change `service/probe.rs`. On a nonterminal successful frame, retain the source. If polled after terminal, return None. On wrapper Drop, release the source; the existing underlying drop guard cancels the producer. Exactly one terminal trace for each admitted streaming response as in §7; no duplicated error/EOF/drop trace. No need to add an artificial oversized frame test hook to production; the existing bound and independent unit test may exercise a private FrameStream using a finite fake domain stream. Mapping invariant violation still returns fixed Internal with correlation, never emits a success End after error.

### 5.5 Server deterministic and real-process acceptance cases

Unit tests in `rpc/server.rs` use the **actual production** `await_drain_before` and private `finish_drain`/orchestration boundary for transport/tracker futures. Use a generic private function with two future arguments or closures solely for sequentially awaiting the actual drains under one supplied deadline; no fake server, no alternate state machine. Pinned futures or simple async blocks may be supplied from unit tests. For the real server, the transport argument is the continuing pinned Tonic future (or a ready future holding the already observed result), tracker argument is the real `service.wait_for_producers()` future. Error mapping is in this shared function or the single caller; tests must exercise actual decision logic, not reproduce it in a test helper. Use `#[tokio::test(start_paused = true)]`, explicit poll barriers and `advance`. Keep existing U17 and producer tests.

| Case | Exact stimulus and oracle |
|---|---|
| F1-S01 | Transport ready Ok and tracker ready Ok before deadline, external shutdown observed: checked close succeeds, result Ok. Assert no new registration and tracker idle. |
| F1-S02 | Transport pending forever; tracker ready; advance to exactly 5s: DrainTimeout. Transport future drop sentinel; no later poll/retry or success. |
| F1-S03 | Transport completes at t=4s, tracker remains pending until t=6s: advance to original t=5s, DrainTimeout; no fresh 5s timer. Companion transport at t=2s + tracker ready at t=4s yields Ok. |
| F1-S04 | Transport ready at exact deadline or tracker ready at exact deadline: DrainTimeout even if ready inner future wins Tokio's timer poll. |
| F1-S05 | Transport returns Err before deadline, tracker completes: Transport; also unexpected Ok without external shutdown: Transport. In both cases service closed and tracker waited. Transport error followed by tracker timeout: DrainTimeout. |
| F1-S06 | Poison lifecycle mutex in unit only using `catch_unwind` while holding guard, then `close_checked` returns Internal, cancellation token is cancelled, `wait_for_producers` returns Err. Shared server drain decision returns Lifecycle (before deadline); never Ok. Existing U17 close twice and admitted-before-close rejection remain. |
| F1-S07 | Obtain valid admitted context, poison mutex before `probe_transport` without pre-cancelling context. It returns Internal with exact validated ID (F1-E10), no spawn/dispatch, permits return. Test-only access to existing private mutex; no production fault knob. |
| F1-S08 | Exercise guard drop with active registered diagnostic producer in actual service (unit boundary); wait bounded tracker after guard drop; token cancelled, registration refused, active counts return zero. No claim of network shutdown from guard drop. |
| F1-S09 | Real process: existing N16 graceful STOP with active consumer and crash variant, plus new stalled-flow-control STOP (details §9). Assert actual outcome, bounded watchdog, no new successful End, counters and exact PID reaping. |
| F1-S10 | Private FrameStream fed bounded literal domain sequence with error and unexpected/normal EOF; verify terminal source drop sentinel, one error/EOF, subsequent None and exactly one terminal outcome. For too-large frame, a test-local literal oversized sample is permitted only at this isolated mapper seam; verify Internal, immediate inner drop, fused. Do not bypass network limits. |

No fixture timing used as latency/throughput criterion. The deterministic tests prove the exact absolute five-second budget independently of CI host scheduling. The real case proves production TCP/mTLS/backpressure topology and bounded completion under a generous watchdog, with typed failure if actual transport cannot cooperate.

## 6. Design and implementation — actual TLS preparation before listener bind (RF04)

### 6.1 Prescribed change

Reuse the exact resolved Tonic 0.14.9 library and `ServerTlsMaterial::server_tls_config()`. `ServerTlsMaterial::new` remains a bounded structural-material constructor; it checks sizes/armor label presence, not full DER semantics. Make its docs explicit that success is **not** an accepted TLS configuration or handshake. Do not add Rustls, PEM, X.509, OpenSSL, crypto or verifier dependencies. Do not expose key bytes via Debug. `ServerConfig::new` retains existing limits/nonempty binding checks; `FoundationService::new` retains actual complete binding uniqueness/limits validation. Clarify that `RpcServer::new` is the definitive prepared boundary, not `ServerConfig::new` alone.

Move the entire existing Tonic builder configuration from `serve` into `RpcServer::new`, including `.tls_config(config.tls.server_tls_config())`, mapped via `.map_err(|_| StartupError::Tls)?`. Store the **prepared builder** (the concrete returned `tonic::transport::Server` with its default layer type, verified at P0) in `RpcServer` instead of `ServerTlsConfig`. Build `FoundationService` as before and retain its stats/limits. Do not hold two configured builders or keep raw TLS material in `RpcServer` merely to rebuild it later. The Tonic builder is not included in Debug. The builder must actually construct/validate the TLS acceptor, not only retain material lazily. If pinned library's `tls_config` does not validate real certificate/key/root at this boundary, M04/M19 STOP; no custom TLS parser or newly selected dependency is authorized.

`serve` consumes that exact prepared builder, adds only the existing generated InternalNodeControlServer with fixed max encode/decode sizes, and executes §5. No second `.tls_config` call after listener binding. Preserve all settings verbatim (as seen in START): `.accept_http1(false)`, `.max_concurrent_streams(Some(8))`, `.concurrency_limit_per_connection(8)`, `.load_shed(true)`, `.http2_adaptive_window(Some(false))`, `.initial_stream_window_size(Some(65536))`, `.initial_connection_window_size(Some(262144))`, `.http2_max_header_list_size(Some(8192))`, `.max_frame_size(Some(16384))`, `.http2_keepalive_interval(Some(20s))`, `.http2_keepalive_timeout(Some(5s))`, `.max_connection_age(60s)`, `.max_connection_age_grace(2s)`, `.timeout(12s)`. Continue to use existing `BoundedIncoming`, exact Connected identity, no plaintext/health/reflection. Do not rely on illustrative API parameter types; reuse the already compiled builder chain from START. P0 must confirm concrete builder type is storable and `tls_config` eager validation; a harmless exact type spelling adaptation is M03, not authority to change semantics.

Caller contract: `RpcServer::new(...) ?` must succeed **before** the embedding caller calls `TcpListener::bind(...)`. The API cannot prevent callers from binding a listener independently; it does ensure no `RpcServer` can be constructed/served without successful actual TLS preparation. Do not assert that all certificates are valid for all peers at startup: chain/expiry/EKU/SAN, mutual authentication, correct trust anchor for the actual peer and enrollment are verified by the existing handshake and role boundary. A structurally valid unrelated CA is not malformed operator material and may construct a server; it must fail for an untrusted peer at handshake. Preserve wrong DNS/CA and client expiry tests.

### 6.2 Exact test cases (runtime-generated keys only)

Use existing `tests/rpc/pki.rs::generate` (through `ChildFixture::create()` and `pki()` or direct `tempfile::tempdir()` + generate) and existing `TestPki` accessors for server key/cert, distinct other key and CA A/B. Do not commit any certificate/key fixture; `rcgen` is already a dev dependency. `rpc_contract.rs` may import existing `mod rpc` support (existing `#![allow(dead_code)]` is test-only; no new lint suppression). Keep the placeholder PEM literals in tests that deliberately exercise structural validation or failure; **replace** their use in any test claiming actual valid server preparation. Inspect all existing `RpcServer::new` test call sites, update only successful-preparation fixtures to real generated valid material. The positive public API test should create both valid `ServerConfig`/`RpcServer` and valid `ClientConfig` with enrolled matching client and explicit CA/name, without binding or connecting; N01 proves actual connect/serve. The old test's invalid client CA assertion may remain under a separate negative test; do not call invalid material valid.

| Case | Exact stimulus / required result |
|---|---|
| F1-T01 | Valid CA A, valid server chain/key, real enrolled binding, default limits. `RpcServer::new` Ok, stats zero, limits unchanged, redacted Debug; no listener has been bound by this test. Valid client config constructed with real cert/key/CA/name. |
| F1-T02 | Cert PEM with correct armor and malformed DER (existing `MIIB` placeholder), valid real key and CA; `ServerTlsMaterial::new` may succeed structurally, but `RpcServer::new` must return `StartupError::Tls` before binding. |
| F1-T03 | Real cert/key, single malformed CA PEM with correct armor and invalid DER (no valid root). `RpcServer::new` returns Tls before binding. Also malformed key PEM with armor+invalid DER; fail Tls. |
| F1-T04 | Real server A certificate, distinct valid key not matching it (use `server_wrong_dns.key_pem()` or another existing distinct generated leaf key), real CA A. `RpcServer::new` returns Tls before binding. Assert generated keys are distinct; do not use a missing/empty key to fake mismatch. |
| F1-T05 | Missing/oversized/non-PEM and invalid DNS continue failing structural constructors as appropriate; duplicate/invalid service limits/bindings fail Config. Valid but unrelated CA/DNS with syntactically valid material fails peer handshake as in N02/N04, not necessarily prepare. |
| F1-T06 | Real N01/N02/N04 continue using `RpcServer::new` **before** child binds/readiness, actual TLS over distinct process. Wrong/missing/expired peer identity/CA/SAN and plaintext fail without app dispatch; valid subsequent call works. |

If exact Tonic validation rejects malformed material with a different local wrapper error, preserve public `StartupError::Tls` mapping. If mismatched certificate/key or malformed single root is not rejected by the actual prepared builder, this is a real safety-contract blocker (M04/M19), not permission to loosen T02–T04 or pretend later handshake is equivalent.

## 7. Design and implementation — non-vacuous trace qualification (RF07)

### 7.1 Preserve production tracing; make terminal record explicit

The existing `record` emits fixed debug event `internal control call` with method, numeric role, fixed outcome and validated hex correlation. The existing `trace_terminal` emits `probe stream terminated`. Preserve these event names and fixed outcomes for admitted calls. Do not log raw TLS/PEM/key/DER/fingerprint, principal names, header values, payload bytes (only numeric total), peer status text, arbitrary caller metadata, or per-frame events. No production global subscriber or exporter. Existing client-side fixed error messages remain; this fixup does not introduce a client telemetry subsystem. The correction is confined to the existing trace boundary and its actual verification.

For `FrameStream`, carry the verified numeric `ServiceRole` from `ControlAdapter::probe_transport` as an immutable field, not from metadata. `record(..., Some(role), "streaming", Some(request_id))` remains the one admission event. In `trace_terminal`, add the verified role and actual aggregate emitted sample count and payload byte count to the terminal event; count a Sample only after its frame passes encoded-length validation and is returned from the adapter. Use checked/bounded accumulation (`u32` samples, `u64` bytes; hard shape limits make overflow impossible, but Internal on violated invariant); no per-sample trace. On clean End/EOF the totals equal exact diagnostic shape; on error/drop they reflect frames emitted by adapter, not acknowledgment by client. The count is adapter diagnostic, not wire receipt or producer counter. Do not derive partial byte count from an End that may never arrive. On source error emit `outcome="error"`; on clean EOF `"eof"`; on mapping invariant failure `"frame_too_large"` (or `"error"` for impossible checked counter overflow); on early outer Drop before terminal `"dropped"`. All fixed literals. Terminal helper sets done once, takes/drops inner as in §5.4, emits one terminal event; Drop emits only if not done. On unary admitted success/error use existing `record` once. Do not add events on each frame or on raw pre-auth inputs. Correlation ID is existing validated 32 hex characters only. Keep TLS and principal values out of Debug used by production tracing.

### 7.2 Test-only collector using existing `tracing` dependency

No dependency change. In existing `tests/rpc` support (or the explicitly allowed `trace_capture.rs`), implement a small test-only `tracing::Subscriber` with `enabled` restricted to event metadata target exactly `quervant_distributed::rpc::server` (verify actual compiled module target; if Rust target spelling differs, choose the exact module target from START source, not broad wildcard log collection). Enable DEBUG and above for that target. Do not install production subscriber. In the test child entry `d01_child_server` install it **once** using `tracing::subscriber::set_global_default` before constructing the multithreaded test runtime, so all production server worker threads are captured. This is a separate OS test process, not a global subscriber in the production library or parent test harness. An existing global subscriber or failure to install is an acceptance failure, not a reason to run negative checks on empty output. Do not suppress tracing with `RUST_LOG` or depend on external configuration.

Implement required `Subscriber` trait methods using the already pinned tracing API: `enabled`, `new_span`, `record`, `record_follows_from`, `event`, `enter`, `exit`; filter out spans (only production events are relevant); unused span methods no-op, `new_span` if required returns a monotonically allocated nonzero `tracing::span::Id` using an atomic counter (no per-span map). The collector is `Send+Sync`. Use default callsite registration semantics or return `Interest::sometimes()` for exact target and `Interest::never()` otherwise; do not select a broad level that causes actual production events to be filtered. `event` must use `event.record(&mut visitor)` with a `tracing::field::Visit` that records **all actual field names and values** (not a whitelist that hides a new secret field). Format each value with standard Debug/escaped text so a value cannot inject line separators; preserve the text for sentinel inspection. Numeric values remain parseable. For `record_debug`, format actual supplied value; for strings record escaped string; no redaction or dropping prohibited field values in the test collector, since the test must detect production leaks. Do not fabricate events from counters/expected strings. Keep the test collector bounded: <=256 events per child, <=2 KiB per event, total <=128 KiB. If a bound is exceeded, emit fixed `D01_TRACE_OVERFLOW` once and mark failure; no silent truncation or acceptance. A test-only Mutex may serialize output to stderr; do not hold production locks. Prefix each captured line with `D01_TRACE `, include event metadata target and actual field list; flush or use stderr locked writes. No raw captured trace in committed artifacts. Non-target logs are outside this collector, but parent still checks captured stderr/status strings for sentinel/key leaks. Test-only collector is an oracle, not production logging implementation.

Extend parent `ChildServer` stderr capture to record whether the existing `MAX_CAPTURED_BYTES=256KiB` cap was exceeded; continue draining pipe but mark overflow. Parent tests fail if capture overflow/truncation occurs, particularly N19. Do not silently inspect a truncated prefix. Preserve stdout protocol sentinels separate from stderr traces. `stop_with_stderr` still returns captured output after child reaped; no waiting on live child stderr in a test. Ensure the test-only collector cannot accidentally become a dependency/feature of normal library builds.

### 7.3 Non-vacuous N19 and trace tests

Use actual runtime-generated PKI, real child and existing `SECRET_MARKER` (distinct test fixture string). Extend N19 rather than creating an in-process fake production server. The positive and negative tests must inspect actual `D01_TRACE` lines after child is reaped. Parse fields with their names, not just substring `"trace"`. Use distinctive fixed request IDs (e.g. `[0x71;16]` unary, `[0x72;16]` successful probe, `[0x73;16]` cancelled probe) and literal expected caller role. **Caller role is Coordinator (numeric 1), endpoint role SearchNode (4)**; verify exact `ServiceRole` numeric definitions at P0 and use literal caller role1 for Coordinator, not endpoint role4. Use an authenticated Coordinator raw Negotiate with spoofed `principal` / `x-quervant-role` carrying marker to prove actual admitted event does not leak caller metadata; the true caller role remains Coordinator. Capture status of a forbidden spoofed SearchNode separately, require no dispatch and no sentinel in status/error. Do not expect a production trace event for a pre-auth or pre-admission rejection if none is emitted by contract.

| Case | Exact acceptance |
|---|---|
| F1-L01 | Actual admitted unary event `message="internal control call"`, method Negotiate, role1, outcome `ok`, request ID fixed 32 hex `71…`; exactly one such event. If no event observed, fail. |
| F1-L02 | Successful Probe (count2, bytes3, interval0), Start/Samples/End+EOF via production reader; admission event `streaming` and terminal event `probe stream terminated`, role1, same `72…` ID, outcome `eof`, samples2/payload_bytes6. Exactly two events for that request ID, no per-sample event, no duplicate terminal. |
| F1-L03 | Active long-interval Probe, read Start then drop production reader. Wait real server counters restored and cancellation observed; terminal event exactly once (`dropped` or `error` depending actual transport consumption; both mean no clean success), correct ID/role, bounded numeric aggregate counts within request shape, not fabricated complete totals. No `eof` success on interrupted stream; no End delivered. Existing N15 explicit drop assertions remain. |
| F1-L04 | Across actual captured lines and fixed status/error displays, assert absence of marker, private-key/PEM header strings, actual test private-key base64 body, actual cert DER/PEM body, fingerprint hex, operator principal ID, raw spoofed metadata values, arbitrary raw peer status text. Use actual fixture strings from `TestPki` without writing them to evidence. Assert allowed actual event field names only (admission: message/method/role/outcome/request_id; terminal adds samples/payload_bytes); reject unrecognized field even if value happens not to contain marker. No `D01_TRACE_OVERFLOW`, no truncated stderr. No raw cert/key in failure artifacts. |

For base64/DER comparisons use the actual fixture's PEM body text (select a distinctive complete nonempty base64 line of adequate length, not a short accidental substring), the hex fingerprint from existing fixture, actual principal string. Do not invent a crypto parser. Check status strings and captured production field values, not only child `D01_READY`/`D01_STATS` control protocol. Fixed diagnostic identifiers such as method names/correlation hex are expected and permitted. A test failure may report only case ID/field name and classification, not dump actual secret material. Existing `U32` redaction tests stay. If target event not observed, inspect collector filtering/callsite and actual source; M10 permits only correcting test collector mechanics, never treating absent evidence as pass.

## 8. Design and implementation — explicit fail-closed method/role policy (RF08)

Change only `service/admission.rs::role_allows(role, method)` from ignored `_method` to an exhaustive outer match. Use no wildcard in either role match, so additions to either enum require an explicit decision. Current two methods have deliberately identical rules; do not combine into a catch-all or introduce a permission flag inferred from request data.

```rust,ignore
match method {
    Method::Negotiate => match role {
        ServiceRole::Coordinator | ServiceRole::QueryAggregator |
        ServiceRole::IndexingCoordinator => true,
        ServiceRole::SearchNode | ServiceRole::PublicationAuthority => false,
    },
    Method::ProbeTransport => match role {
        ServiceRole::Coordinator | ServiceRole::QueryAggregator |
        ServiceRole::IndexingCoordinator => true,
        ServiceRole::SearchNode | ServiceRole::PublicationAuthority => false,
    },
}
```

Do not add a future Method variant to test exhaustiveness, or a compile-fail dependency. F1-A01: existing literal U05 table must enumerate all five roles × two methods with independent expected booleans; preserve wrong-role/auth status tests. F1-A02: source audit confirms no `_method`, wildcard, `matches!(role, ...)` shared indiscriminately across methods or fallback allow; actual N03 mTLS metadata spoofing and denied roles unchanged. No actual authorization widening.

## 9. Real cross-process acceptance additions and harness discipline

### 9.1 Reuse actual authoritative topology

All N01–N19 remain in `tests/rpc_process.rs` and must run in final affected-package coverage. The child entry `d01_child_server` remains the **only ignored test** and is explicitly launched by parents using the same instrumented binary; do not turn new tests into ignored tests. Existing fixture creates unique temporary PKI, binds loopback port0, production `RpcServer::new` before bind and actual `RpcServer::serve`, generated raw client for adversarial request input, production `RpcClient`/`ProbeReader` for client behavior. No external service, Docker, RustFS, fixed port, ambient credentials, fake TLS, custom fake production server or startup sleep. Keep separate process PID and exact real network acceptance. Ensure unique inherited LLVM profile names for all children (existing coverage setup, see §10). Unit ScriptedSource is only the isolated client response boundary; it never replaces real Nxx acceptance. Do not spin up a deliberately malformed alternate server just to duplicate the deterministic malformed-reply matrix; actual D01 server stays production behavior.

### 9.2 Fix child STOP evidence/watchdog for RF03

The START harness bounds `child.wait()` only **after** it reads `D01_STOPPED`, leaving an unbounded wait for that sentinel. Repair only this STOP evidence path and exact PID comparison. `ChildServer::spawn` already knows the actual OS pid: `await_ready` must require reported `pid == spawned_pid`, nonzero, not parent, port nonzero; do not overwrite the spawn identity with an arbitrary reported pid. Keep readiness watchdog 20s.

Extend `D01_STOPPED` line to include a fixed `result=ok|drain_timeout|transport|tls|lifecycle`, `stop_seen=0|1` and `elapsed_ms=<integer>` plus existing active work/producer counters and actual `completed`, `cancelled_stops`, `samples_enqueued`, `samples_received` counters from the final snapshot. The child control task records a single local monotonic STOP-observed timestamp immediately before cancelling external shutdown (e.g. `Arc<std::sync::OnceLock<tokio::time::Instant>>`, set once; if control pipe closes, record before cancelling as well). The child prints actual result from `serve` and elapsed from recorded instant, not guessed based on expected test. `stop_seen=0` is failure for any expected STOP scenario. For unexpected startup/serve exit retain actual typed outcome, never claim requested shutdown. `D01_STOPPED` must be flushed before exit. Normal child still asserts `served.is_ok()` and zero active counts; on `DrainTimeout` the typed sentinel is emitted before the existing test assertion fails (nonzero child exit). This failure is expected only in the one explicitly classified stalled STOP test below; do not make general child failures green. No special production variant, no fake failure signal.

Refactor `ChildServer::stop_inner` to a single bounded parent STOP exchange: start an 8s watchdog (`STOP_TIMEOUT`) **before** sending STOP; within it write+flush, read exact sentinel, parse all required fields (reject missing/duplicate/malformed result/counters/elapsed), await exact owned child exit and join stderr capture. Never reset the watchdog after receiving a line. On watchdog/error, kill only the owned child, reap it with a separate bounded 8s cleanup watchdog, retain safe diagnostic summary and fail the test. This cleanup watchdog is not an extension of the acceptance bound. Preserve capture draining/kill-on-drop fallback; normal expected paths explicitly await reaping. Do not await live stderr before stopping/killing. Return a small private/test-only `StopReceipt` containing parsed outcome enum, counters, child exit success, actual PID, elapsed, stderr capture and overflow flag (existing `stop()` / `stop_with_stderr()` can wrap it and require normal Ok+exit success). Use the new outcome-aware helper only for F1-S09 stalled STOP. Never accept arbitrary panic/exit failure as `DrainTimeout`: exact sentinel `result=drain_timeout`, `stop_seen=1`, active counts expected below, nonzero child exit, actual reaped PID and no missing/malformed evidence are mandatory. A normal `result=ok` requires success exit; a mismatched receipt fails. Snapshot parsing for new acceptance fields must check presence via `keys()` or strict parse, not `get()` returning zero for absent field. Retain existing normal STOP behavior for every other Nxx.

### 9.3 New real boundary cases

**F1-N01 / RF03 stalled-flow-control shutdown (extends N12/N16):**

1. Fresh child, default limits except as needed only from existing `ChildLimits`; body timeout **10,000ms**, caller timeout **12s**. Use real Coordinator and lower client windows **16,384/32,768**, Probe count128 × bytes8192, interval0. Read only validated Start, then stop reading. Do not drop reader or channel before STOP. Keep parent source owned and unpolled.
2. Through actual pipe snapshots, establish live work/producers=1 and partial generation (`0 < samples_enqueued <128`), one-slot pressure `samples_enqueued == samples_received + 1` at a quiescent observation, with stable sample counts in two successive snapshots separated by a short bounded observation interval (25ms, max 20 attempts within 1s after Start; no time-only assertion). Record both snapshots. This is evidence of actual transport stall; exact framework prefetch count is not required. If full transcript produced, no live producer, no partial/pressure barrier before deadline or caller budget expired, fail M08 (do not fake backpressure or extend windows/time limits). If scheduler cannot establish barrier within the finite window, classify with evidence, permitted one identical retry only under M09. Do not wait until the server body budget naturally expires.
3. With reader still not polled, send STOP using the new outcome-aware helper. All STOP exchange within existing 8s parent watchdog, actual child monotonic elapsed <=7s as generous scheduling/IPC watchdog (not SLA; exact 5s bound proved by paused unit tests). Require `stop_seen=1`, exact spawned PID reaped, active_work=0 and active_producers=0 (cooperative application cancellation proved), no additional successful producer completion. The only acceptable outcomes are (a) `ok` + successful exit if Tonic can deliver terminal/close despite stall; (b) `drain_timeout` + nonzero exit with precise typed sentinel if transport cannot drain. Both are legitimate under §5; do not insist actual Tonic blocks if it safely drains, nor accept a generic Transport/Lifecycle/Tls failure. F1-S02/S03/S04 deterministically prove DrainTimeout branch and combined budget even when real Tonic can drain. The child's typed `DrainTimeout` is a deliberately observed product failure outcome, not a waiver of the test. No extra wait/reset or sleep until max-age/grace.
4. Only after child exit resume reading original production `ProbeReader`. It may return previously buffered valid Samples before the terminal failure, but it must never yield validated End, must return one error (Transport/Remote/ProtocolViolation as appropriate to actual connection/status), `is_complete=false`, then `Ok(None)`; do not accept mere silent EOF. Explicit source drop follows. Confirm temp fixture ownership/cleanup. Do not run this against a fake server.

**F1-N02 / RF02 cancelled polled read retained (extends N15):** fresh child, body budget 8,000ms, caller 10s, count8/bytes4/interval1000ms; consume Start and first Sample; next Sample cannot be immediate because interval spacing is prescribed. Pin `reader.next_event()` and explicitly poll with `futures::poll!`; require Pending (if host already delayed > interval, preserve failure and classify under M09; do not skip). Drop the polled future while retaining `reader`. Immediately next read before caller deadline returns `Transport(Closed)` exactly once and never Complete; next returns None. Real server snapshots within <=3s after cancellation must observe active work/producers return zero and cancelled_stops increment, no completed producer and no continuing sample generation at quiescent barrier. Subsequent valid Negotiate from same connected wrapper succeeds. Reap exact child. This is separate from existing N15 reader-drop test, proving cancellation of a **pending future**, not just Drop of whole reader. Do not extend body budget to disguise natural deadline as cancellation.

**F1-N03 / RF05 local error provenance:** fresh child and production connected client, record zero/initial dispatch counts. Call wrapper Negotiate with invalid ID/list, zero and >12s caller budget; call wrapper Probe with valid header but count0/invalid shape. For each, require LocalValidation with exact InvalidRequest code, `as_service_error()==None`, no dispatch/producer/counter changes. Then send structurally valid unsupported required99 and missing/optional-only cap2 via production wrapper, require verified Remote code5 from actual server, no dispatch. Perform one valid Negotiate; exactly one new dispatch. Keep N06/N07/N08 raw server rejection tests. This proves local versus remote classification at actual public API, not merely enum construction.

**F1-N04 / RF05 early metadata ordering:** extend real N08/N03 using existing raw generated client, valid TLS for allowed/forbidden actors. Inject duplicate or syntactically invalid `grpc-timeout` metadata where framework allows (ASCII value, duplicate via metadata API); record whether actual Tonic rejects before handler. If pre-handler failure, require no typed detail and no dispatch; if app sees malformed/duplicate metadata, authorized actor gets code1 fixed classification, forbidden/unenrolled actor still auth/role rejection before app timeout extraction. Do not assert exact framework status code for pre-handler rejection; do not modify Tonic to force handler reachability. Include deterministic private helper test of metadata extraction (`MetadataMap` duplicate/ASCII) and source ordering for both handlers. For all errors after validated ID require correlation per §4.5. Keep no-data/zero-dispatch and valid subsequent call. This is a narrow original U14/N08 contract closure, not a new RPC mechanism.

**F1-N05 / RF07 actual production trace:** N19 extended per §7.3. No separate fake tracing server. All real cases include child readiness PID, actual loopback mTLS, no ambient creds, clean/typed expected failure cleanup and recorded observations. `F1-N01`–`N05` may be new tests or precise subcases inside named existing tests; name new tests `f1_n...` and map each case to executed symbol and receipt. Preserve original N01–N19 semantics and registrations, including the process crash case.

## 10. Ordered implementation, verification schedule and exact commands

### 10.1 P0 — synchronize and admit source/prerequisites (FIRST ACTION)

Run in existing Quervant working repository, clean working tree. Do not reset or stash user changes. Fetch actual remote identities, check branch and fast-forward only. Example exact sequence (if local branch absent, use tracking checkout of existing remote branch; do not create a new delivery branch or PR):

```bash
set -euo pipefail
git status --porcelain=v1
# If nonempty: M01 STOP; do not proceed.
git fetch origin --prune
git switch dev/distributed-d01-service-rpc
# If local branch absent only: git switch --track origin/dev/distributed-d01-service-rpc
git pull --ff-only origin dev/distributed-d01-service-rpc
START=$(git rev-parse HEAD)
BASE=$(git rev-parse origin/main)
REMOTE=$(git rev-parse origin/dev/distributed-d01-service-rpc)
test "$START" = "$REMOTE"
git merge-base --is-ancestor "$BASE" "$START"
git status --porcelain=v1
# Confirm PR #148 head/base/state using gh (or authenticated read-only GitHub API).
gh pr view 148 --repo yduchesne/quervant --json number,state,isDraft,baseRefName,headRefName,headRefOid,mergeCommit,url
```

Expected START and BASE in §1.1. If either advanced, apply M01/M02 (no auto-rebase/merge, no overwriting work). `BASE` must be ancestor of actual START and no unreviewed executable delta accepted. Verify #147 merged and base tree matches original D01 qualification. Confirm original historical tested-to-start diff docs-only; compare actual Git objects (not API file-list truncation). Record full SHAs/trees, actual PR state and ancestry, working tree clean. Preserve current branch. If PR metadata inaccessible but remote refs available, classify M11 for hosted delivery; continue only if branch identity and ownership are verified by Git and no contradictory known state. If already merged/closed, STOP all branch changes.

Create unique, owned absolute `EVIDENCE` directory outside repository (e.g. `mktemp -d` under a user-owned work/evidence root; record path); retain logs/raw coverage/profiles there. Never delete unrelated files, caches or user work. No cleanup campaign unless actually needed and separately authorized; check disk space before compilation; if insufficient, M12. Capture stdout/stderr/exit code of every gate and relevant failed focused test without `tee` masking status (`set -o pipefail`, preserve actual exit code). UTC start/end, cwd, command, source SHA/tree or working-tree diff identity, toolchain, topology and receipt hash. Raw test trace/PKI not committed; redact any secret-bearing output before sharing.

Inspect governing files at pulled head and actual `main`: `AGENTS.md`, `docs/DETAILED_PR_PLAN_AUTHORING_GUIDE.md`, `docs/QA_EXECUTION_POLICY.md`, `docs/TESTING.md`, `docs/RUST_TOOLCHAIN.md`, `rust-toolchain.toml`, `.github/workflows/ci.yml`, original D01 plan and evidence, actual allowed source/tests. Inspect current distributed manifest, root workspace, core/objectstore manifest/boundaries and protected-path diff; no need to redesign standalone storage/search/benchmark code. Record original 112 registered tests/111 executed as **historical**, actual symbol inventory via source and `cargo test --locked -p quervant-distributed --all-targets -- --list` only if needed (compilation/listing is not execution evidence; avoid duplicate build solely to list when final coverage log provides registration; baseline source audit sufficient). No full baseline suite. Verify exact toolchain and installed tools:

```bash
rustc --version
cargo --version
rustup show active-toolchain
python3 tests/toolchain/check_policy.py
cargo llvm-cov --version
cargo metadata --locked --format-version 1 > "$EVIDENCE/start-metadata.json"
cargo tree --locked -p quervant-core --edges normal,build > "$EVIDENCE/start-core-default.txt"
cargo tree --locked -p quervant-core --all-features --edges normal,build > "$EVIDENCE/start-core-all.txt"
cargo tree --locked -p quervant-distributed -e features > "$EVIDENCE/start-dist-features.txt"
```

Only Rust 1.98.1. Record exact versions of `tonic=0.14.9`, `tokio=1.53.3`, `tracing=0.1.44`, `prost=0.14.4` and dev fixtures via actual `cargo metadata` resolved package/manifest paths (no dependency changes). P0 indispensable library-source inspection: use each actual resolved local `manifest_path` directory (from metadata JSON) to read pinned source, not web snippets or floating version. Confirm (a) Tokio `Timeout::poll` inner-first behavior; (b) Tonic `Streaming` Stream poll / `message()` trailer/error semantics and Unpin, (c) Tonic `Server::builder` concrete returned type and eager `tls_config` acceptor construction incl. certificate/key/root validation; (d) actual `serve_with_incoming_shutdown` ownership/continuation and shutdown signal path; (e) pinned tracing Subscriber/Visit APIs. Record paths/symbols and exact semantic observations in F1 preflight. If source not present, locked Cargo metadata/fetch of exact already declared dependencies is permitted; if impossible, M04/M12. This is a mandatory prerequisite, not authority to choose a new framework or dependency. Inspect test helper PKI and STOP protocol, actual coverage profile inheritance. Confirm distributed crate has no declared feature regimes; default/all-feature affected-package scope equivalent; hosted workspace has distinct core/objectstore regimes. If not true, M19 STOP for scope decision.

### 10.2 P1 — pre-implementation correctness gate (before production edits)

Create `A/preflight.md` and a working F1 case inventory (may be in external EVIDENCE until final commit). Map every F-I01–F-I09 to allowed paths, exact F1 case IDs and original U/W/N regression. Read source anchors and challenge each invariant with the literal counterexamples already specified: vacuous transcript test; late-ready `timeout_at`; cancelled taken source; End+error/extra/EOF at deadline; transport consumes all five seconds then tracker gets another five; lifecycle poison; fake PEM accepted; local Remote error; missing cap2/fixed limit; no subscriber; ignored method. Verify new unit scripts and real test stimuli reach actual production code, and no contradictions. Add test case bodies or failing counterexample assertions first where feasible, in the prescribed stage; a test that cannot compile until the private seam exists is registered as pending implementation, not a fake baseline failure. For each actual source contradiction use §12 before modifying. Unknown contract/required boundary → STOP affected work, continue only independent approved work. Do not ask for routine sign-off on this inventory.

Baseline evidence reuse: previous exact source-qualified/hosted results are sufficient for unchanged D01 behavior at START; do not run entire baseline suite. Run only necessary narrow reproductions when a defect can be demonstrated on unchanged START or when classifying a failure (M13). For example `cargo test --locked -p quervant-distributed --test rpc_contract client_transcript_state_is_terminal_after_invalid_input -- --exact` is **not** needed to establish vacuity; source shows it. If proving a regression, run only the specific relevant test on isolated baseline worktree. Never report old green as new case proof.

### 10.3 P2–P8 implementation and verification cadence

| Stage | Required work and prerequisite | Focused checks before moving on |
|---|---|---|
| P2 (RF01/02/05/06) | P0/P1 done; implement §4 core/helper, response/error validation and literal deterministic tests. Adjust public contract error test. | `cargo test --locked -p quervant-distributed --lib f1_c`, then `... --lib f1_e`, `... --lib f1_v`; run targeted existing `rpc::codec::tests` and `rpc::client::tests` filters if affected. Record nonzero selected counts. Exact real N03/N04 variants may wait until P5. |
| P3 (RF03/RF04) | P0 library proof; implement §5 checked lifecycle/orchestration/terminal ownership and §6 prepared TLS builder. Add deterministic S tests and real PKI public contract fixtures. | `cargo test --locked -p quervant-distributed --lib f1_s`, `cargo test --locked -p quervant-distributed --test rpc_contract f1_t`; existing `u17` and affected contract tests; one focused real N01 and N16 after compiled child. No all-package sweep. |
| P4 (RF07/RF08) | P2/P3 interfaces stable; implement §7 capture/terminal trace, §8 policy. | `cargo test --locked -p quervant-distributed --lib f1_a` (if named unit row) or exact `u05` filter, `cargo test --locked -p quervant-distributed --test rpc_process n19`; assert actual emitted trace fields/cases. |
| P5 (real boundaries) | Finish §9 harness and F1-N01–N05; P2–P4 complete; no missing mandatory rows. | `cargo test --locked -p quervant-distributed --test rpc_process f1_n` (new cases), targeted `n03`, `n08`, `n12`, `n15`, `n16`, `n19` as directly affected. Do not rerun an already-passed focused case if its relevant source/fixtures unchanged; note reuse. Run other affected tests individually only if needed. |
| P6 (inventory and readiness) | Update D01 docs and F1 case mapping, audit every row/source/test/fixture against §2 and §3; formatter apply once `cargo fmt --all`; review diff, no known defects/pending rows. | Focused tests invalidated by code fixes; cheap `cargo fmt --all -- --check`, `git diff --check`; ensure test symbols/filters actually select intended cases (zero is failure M06). Commit completed source/tests/docs; freeze `TESTED_F1`, tree, clean status. Evaluate readiness below. |
| P7 (terminal local acceptance) | QF readiness true, source frozen, exact toolchain and profiles available. | Execute QF01–QF06 once on frozen source. No premature full matrix. If defect requires source/test correction, go back to affected stage, focused verify, refreeze, rerun affected terminal gates under M13/M15. |
| P8 (delivery/hosted/closeout) | Local acceptance or accurately recorded blocker; never push known defective candidate as ready. New F1 evidence-only files; verify diff; push existing branch without force; observe canonical CI and report. | HF01–HF03 on actual final head/merge identity, no new PR/trigger/manual broad run. Do not merge. |

Use test command prefixes exactly; shorthand `... --lib` means `cargo test --locked -p quervant-distributed --lib`. Case names can group rows but actual registration/selection must be recorded. If a required case is inside an existing test name instead of new prefix, run that exact test by discovered fully qualified symbol and verify nonzero count. Focused tests may be ordinary (not coverage) during implementation; no duplicate ordinary comprehensive package run at terminal. Do not repeat the entire integration suite after every fix. A test whose source/fixture/dependency changed loses focused evidence; re-run affected selections only. RustFS tests are **not** included in local F1 QA. Do not run them locally, nor core/objectstore suites, unless a future separately approved plan changes their scope (none here).

### 10.4 Terminal readiness predicate (all true; no discretionary checkpoint)

- P0/P1 source and library proof completed; actual branch/Base and frozen dependency/toolchain verified; exact allowlist respected.
- Every required implementation item RF01–RF08 and all F1-C01–25/E01–10/V01–05/S01–10/T01–06/L01–04/A01–02/N01–05 is present, registered or mapped to explicit subcase, with actual test bodies/oracles. Original U/W/N invariants retained; no placeholder `todo!`, fake success, vacuous test, unresolved acceptance row or new ignored test. New test inventory audited by source and symbol. No architecture decision pending.
- All affected focused checks passed on current relevant source/fixtures; representative actual loopback mTLS child tests for valid startup, strict client cancellation, stalled STOP, real tracing have executed and passed. No hidden failure or unclassified blocker. Capture actual child sentinel/pid/counters.
- Source, tests, docs that influence checks, manifests/lock/features fixed and committed; `TESTED_F1=$(git rev-parse HEAD)`, record tree, clean checkout. No pending implementation/test change. Actual Rust 1.98.1, coverage tool, generated protoc/ring C prerequisites, real loopback and runtime PKI available; enough disk space, unique owned profile/log directory. No new dependency. If profile prerequisites blocked, QF03/QF04 BLOCKED, do not claim accepted.
- If readiness false, continue prescribed implementation or narrow diagnosis; do not run terminal sweep to show progress. An independent static gate may be completed if it does not claim final acceptance on incomplete source; terminal evidence must match the actual frozen candidate.

### 10.5 Exact local terminal gates on `TESTED_F1`

From clean repo root, set EVIDENCE as P0, retain exit codes and log hashes. Use actual same toolchain, fresh owned coverage directory (prefer unique `CARGO_TARGET_DIR`/coverage tool's documented existing profile location; inspect `cargo llvm-cov --help` and actual original receipt, do not use `--no-clean` with stale profiles). Do not remove unrelated cache or profiles. If baseline command already proves unchanged policy, record same immutable policy input plus rerun cheap policy/version check at final source. No coverage exclusion or lowering floor.

**QF01 — scope, identity, graph/policy (terminal, cheap):**

```bash
rustc --version
cargo --version
rustup show active-toolchain
python3 tests/toolchain/check_policy.py
git diff --check "$START" "$TESTED_F1" --
git diff --check "$BASE" "$TESTED_F1" --
git diff --name-status --no-renames "$START" "$TESTED_F1" --
git diff --exit-code "$START" "$TESTED_F1" -- Cargo.lock Cargo.toml \
  crates/quervant-distributed/Cargo.toml crates/quervant-distributed/build.rs \
  crates/quervant-distributed/proto crates/quervant-distributed/src/rpc/wire.rs \
  crates/quervant-distributed/src/rpc/incoming.rs crates/quervant-distributed/src/service/types.rs \
  crates/quervant-distributed/src/service/error.rs crates/quervant-distributed/src/service/negotiation.rs \
  crates/quervant-distributed/src/service/probe.rs crates/quervant-distributed/src/lib.rs \
  crates/quervant-core crates/quervant-objectstore .cargo rust-toolchain.toml install.sh \
  .github tests/qa tests/toolchain benchmarks
# Standalone adapter locks and historical docs/artifacts also frozen; exact allowlist review.
cargo metadata --locked --no-deps --format-version 1 > "$EVIDENCE/f1-metadata.json"
cargo tree --locked -p quervant-core --edges normal,build > "$EVIDENCE/f1-core-default.txt"
cargo tree --locked -p quervant-core --all-features --edges normal,build > "$EVIDENCE/f1-core-all.txt"
cargo tree --locked -p quervant-distributed -e features > "$EVIDENCE/f1-dist-features.txt"
diff -u "$EVIDENCE/start-core-default.txt" "$EVIDENCE/f1-core-default.txt"
diff -u "$EVIDENCE/start-core-all.txt" "$EVIDENCE/f1-core-all.txt"
diff -u "$EVIDENCE/start-dist-features.txt" "$EVIDENCE/f1-dist-features.txt"
```

Verify exact all-file allowlist including mode/rename/deletions; no changes to historical D01 evidence. Compare BASE→TESTED F1 protected core/objectstore/workspace/QA/toolchain paths too. Original root lock delta BASE→START remains unchanged, not a newly approved dependency change. Record core graph comparison (if printed absolute checkout path differs, normalize only that exact path with proof, not package/edge text; same checkout normally exact). Verify no source code references to new crates, no added `allow(clippy::...)`, no new unsafe, no feature switches. Manual source audit two methods only, byte-identical schema/build and producer. Scope drift = M05/M19, no gate waiver.

**QF02 — format, warnings-denied lint, docs (terminal):**

```bash
cargo fmt --all -- --check
cargo clippy --locked -p quervant-distributed --all-targets --all-features -- -D warnings
RUSTDOCFLAGS='-D warnings' cargo doc --locked -p quervant-distributed --all-features --no-deps
```

No lint suppression. Update docs before freeze; link/anchor checks QF05. Existing `#[allow(dead_code)]` in shared test support remains as historical approved scope; no new allowances. If existing test fixture import generates warning, use exact existing shared support or narrow code cleanup, not a new allow. `RUSTDOCFLAGS=-D warnings` is the stronger already proven D01 docs command. Cargo lock must not drift.

**QF03 — one comprehensive affected-package execution + coverage (terminal):**

```bash
cargo llvm-cov --locked -p quervant-distributed --all-targets --all-features \
  --no-cfg-coverage --fail-under-lines 85
cargo llvm-cov report --workspace --locked --json --summary-only \
  --output-path "$EVIDENCE/f1-coverage-summary.json"
python3 tests/qa/check_coverage.py --root "$PWD" \
  --report "$EVIDENCE/f1-coverage-summary.json" --package quervant-distributed
cargo llvm-cov report --workspace --locked --json \
  --output-path "$EVIDENCE/f1-coverage-lines.json"
```

This is the required complete affected-package unit/contract/process execution, including all original N01–N19 and F1 additions. The crate has no distinct default/all-feature regime (verify metadata); coverage replaces equivalent ordinary package test. **Do not run another full ordinary package test after coverage, nor full workspace tests, nor local RustFS.** Report-only commands read same profiles; do not pass `--all-features` to report; no execution during report. Verify actual all-targets inventory, one ignored child entry only, parent test names and explicit child entry invocation in actual process tests. Record test counts by binary (not assumed 112 after additions), actual line denominator/covered/percent, package floor and report hashes. If normal coverage tool omitted executable new file, fail QF04; no exclusions or fake profiles. Preserve child `LLVM_PROFILE_FILE` environment/unique output behavior; prove profiles from actual instrumented child processes (noncolliding files/actual child test topology and production server-only line hits). If profile collisions/missing child instrumentation, M14. Required floor >=85%, no averaging percentages. Prior 93.8017% is historical, not F1 gate; investigate meaningful regressions in changed uncovered paths rather than impose arbitrary new floor. No extra workspace coverage locally.

**QF04 — correctness/coverage inventory (terminal, same profiles):** enumerate production module files with executable lines (service and rpc including new changed branches) and compare actual JSON report. Record covered/uncovered changed functions and line counts; inspect strict deadline pre/post checks, actual terminal transitions, status decode/provenance, builder validation, checked close/poison/drain, method policy, trace terminal/drop and server-only modules. Type-only/generated declarations can be absent only with concrete rationale and normal tool exclusion; no new exclusion. Every F1 invariant and case maps to real assertion and receipt; preserve original test registrations and mandatory Nxx. Actual process topology/clean/typed expected failure receipt recorded, no hidden error or fake PID. Test body present, executed, PASS separately; row table must not claim tests that only construct an enum or verify text. Verify F1-L positive captured events before negative absence claims. Verify exact role/capability wire mappings unchanged. No performance claim. If a mandatory changed behavior is not exercised by a real or deterministic prescribed oracle, QF04 fails even if coverage high.

**QF05 — final PR routing simulation and documentation (terminal, cheap; before push):** classify the **entire** PR BASE→TESTED_F1, not only F1 delta. The original lock edge additions remain; expected conservative `FULL / LOCK_UNPROVEN` (same reason as #148). Do not force RPC selection simply because F1 itself changes no manifest/lock. If classifier legitimately returns RPC with verified complete delta and policy proof, record actual; do not modify selector. `DOCS`/`BENCHMARK` would omit required workspace and are invalid for this PR. Use actual Git objects and correct event head/base identities. `BASE` must be ancestor. Create synthetic merge commit with exact tested tree and parents in order BASE, TESTED_F1, no push of synthetic object:

```bash
FIXTURE_MERGE=$(git -c commit.gpgsign=false -c user.name='D01 F1 QA' \
  -c user.email='qa@example.invalid' commit-tree "$(git rev-parse "$TESTED_F1^{tree}")" \
  -p "$BASE" -p "$TESTED_F1" -m 'D01 F1 routing fixture')
# Choose unique owned detached temporary worktree path in EVIDENCE.
MERGE_WT="$EVIDENCE/merge-wt"
git worktree add --detach "$MERGE_WT" "$FIXTURE_MERGE"
python3 - "$BASE" "$TESTED_F1" "$EVIDENCE/f1-event.json" <<'PY'
import json, sys
base, head, path = sys.argv[1:]
with open(path, 'w', encoding='utf-8') as f:
    json.dump({'pull_request': {'base': {'ref': 'main', 'sha': base},
                                'head': {'ref': 'dev/distributed-d01-service-rpc', 'sha': head}}}, f)
PY
python3 "$MERGE_WT/tests/qa/classify.py" --root "$MERGE_WT" \
  --event-name pull_request --event-path "$EVIDENCE/f1-event.json" \
  --expected-head "$FIXTURE_MERGE" --github-output "$EVIDENCE/f1-scope.out"
# Verify exact parents/tree, scope JSON/reason/paths, output and exit status.
git worktree remove "$MERGE_WT"
```

Use same known event schema as original D01 corrected fixture and actual classifier source; if additional exact event keys required by unchanged source, add only those grounded keys (M07). Do not set event `head.sha` to the merge fixture SHA (previous original D01 fixture bug). Assert classifier itself successful, not simply FULL fallback due a malformed synthetic fixture. `FULL/LOCK_UNPROVEN` expected from original dependency delta. If `FULL` for a fixture-identity mistake, correct fixture once and record both; if legitimate conservative fallback, accept and explain. A scope selection failure/nonzero exit is not a valid fallback. Manual review local links/anchors in changed docs, classifier's actual diff/link checks, no new broken link. No need to rerun whole QA/toolchain unit suite locally; unchanged scripts are covered by hosted scope/workspace. Re-run cheap simulation if evidence-only final head differs (with correct parents/event); actual hosted selector is canonical.

**QF06 — final source acceptance audit:** all local required gates QF01–QF05 PASS at TESTED_F1, actual counts and tests complete, diff protected paths/lock unchanged, git status clean and exact candidate SHA/tree. Confirm no unapproved changes, no lingering child process or unowned cleanup. Review residual risks in §13 and answer explicit reviewer checklist. If local gate blocked, report exact blocker, do not substitute hosted or old evidence for feature acceptance. No benchmark, RustFS local, external AWS, full workspace or toolchain matrix. N/A recorded for those local scopes.

### 10.6 Gate ownership, invalidation and dispositions

| Gate | Class/owner | Prerequisite | Invalidation / required action |
|---|---|---|---|
| P0/BF | Baseline prerequisite, local | Clean synchronized branch, library/toolchain/graph proof | Source identity/policy/framework change: reconcile; no broad baseline repeat |
| P1 | Pre-implementation correctness | Actual source read and all cases mapped | New discrepancy: matrix, no improvisation |
| P2–P5 | Focused local | Relevant implementation/fixtures compiled | Rerun affected targeted tests on edits; not full matrix |
| QF01/02 | Terminal local | §10.4, frozen source | Any source/test/doc/manifest/lock changes relevant to check: refreeze/re-run affected; fmt/lint/docs no waiver |
| QF03/04 | Terminal affected package + real boundary | §10.4, instrumented child profiles | Source/test/config/feature changes invalidate affected-package terminal coverage and traceability; run one new comprehensive affected-package campaign after refreeze, not after each partial edit. Report-only changes use same profiles |
| QF05/06 | Terminal scope/evidence | Correct BASE/head tree and source docs | Evidence-only docs may change scope/link diff; rerun cheap classification and diff, not package tests if executable inputs proven unchanged |
| HF01–03 | Hosted canonical broad regression | Existing PR final head, actual merge identity | New source/merge input invalidates hosted result; observe canonical run for new exact head. No redundant manual run for green same identity |
| Local RustFS/workspace/adapter/Python/bench/perf | N/A for F1 local | Policy: no affected storage/query/benchmark path | Hosted selected broad jobs run per scope; never waive selected job |

Mandatory failure classification (guide §3C): introduced regression; feature implementation defect; deterministic pre-existing (only with narrow reproduction on correct baseline or equivalent immutable proof); nondeterministic/flaky (actual nondeterminism evidence); environment/harness failure. Preserve first failure, commands, logs, identities, exact case, remediation and any retry. No retry-until-green or hiding failure. A pre-existing failure of a mandatory selected gate still blocks unless maintainer explicitly resolves it. A failing mandatory assertion cannot be reworded to match wrong behavior. Tests ran and passed at final correct topology or gate is FAIL/BLOCKED/NOT RUN, not PASS. CI owns broad regressions but cannot waive local real-process acceptance.

## 11. Documentation, evidence and delivery on the existing PR

### 11.1 Required documentation changes

Update `docs/distributed/D01-RPC-FOUNDATION.md` with the exact public behavior implemented in F1: real TLS preparation in `RpcServer::new` before caller binds; distinction from structural TLS material/actual peer authentication; one absolute caller deadline with explicit ready-result rejection at equality, validated End only after clean EOF, retained-reader interruption behavior and `is_complete` contract; LocalValidation versus verified Remote and allowed correlation table; method-specific response negotiation and fixed 16,384 limit; one five-second cooperative drain covering transport and tracker from shutdown observation, checked Lifecycle/DrainTimeout and caller cleanup responsibility; trace fields and actual test topology. Correct misleading examples: valid `ProbeTransport` header must include capability 2 in its **required** list (the starting embedding example reuses a Negotiate header with only required1 and optional2; use separate header with required2, preserve exact request ID/shape semantics). Do not use placeholder credentials as valid material. Keep examples reflecting actual public signatures; if an existing example is `ignore` documentation, the public contract test exercises actual usable configuration.

Update `docs/distributed/09-SERVICE-PROTOCOLS.md` only where error/lifecycle/client validation text needs consistency, and `docs/TESTING.md` only to record actual independent deterministic client oracle, real process stalled shutdown/pending cancellation/trace capture and policy ownership. No new product scope, roadmap [DONE], release claim or historical evidence rewrite. The original D01 test traceability is an immutable historical report; the F1 traceability corrects overclaimed U26–U28/U30/N19 rows explicitly, with verified new symbols and receipts. Do not retroactively change historical source or pretend those cases were exercised at `9ede2e80`.

### 11.2 Evidence files and report format

Create the new F1 subdirectory from §2; retain exact supplied plan (normalize only trailing Markdown whitespace if the repository diff checker requires it; record original SHA-256 and normalized copy hash). No new binary, coverage JSON, certificates, key material, raw trace, generated Rust/protoc or large logs committed. All raw receipts under unique EVIDENCE; record SHA-256 hashes using `sha256sum` (or already installed platform equivalent) and bounded sanitized summaries. Do not print secret sentinel actual fixture material to PR. `log-hashes.md` identifies actual file/receipt path relative to owned external evidence root, SHA-256, source identity and scope. The artifact set:

| File under `docs/pr-artifacts/d01-service-rpc/f1/` | Mandatory content |
|---|---|
| `DETAILED_FIXUP_PLAN.md` | This plan, original/copy hash if normalization |
| `preflight.md` | BASE/START/tree/PR state; actual branch ancestry/clean check; toolchain and library-source contract proof; baseline graph and historical evidence reconciliation; P1 counterexample/oracle map and blockers |
| `implementation-and-verification.md` | RF01–08 exact changes, actual source symbols, F-I01–09 results; scope/non-goals; test registration/execution counts, local and hosted separately, no invented completion; residual risks |
| `test-traceability.md` | One row per F1 case/subcase plus original U/W/N row mapping: invariant, case, exact symbol, stimulus, independent expected observation, actual receipt/result, topology, SHA, status. Identify explicitly which previous D01 claims are superseded. No vague “covered by suite.” |
| `coverage-inventory.md` | Actual instrumented source-file inventory, changed functions/line coverage, profile/child evidence, package line numerator/denominator/percent, known uncovered lines and justification, no added exclusions |
| `commands.md` | Gate, phase, SHA/tree (or incremental diff identity), UTC start/end, cwd, exact argv, topology/config, exit code, PASS/FAIL/BLOCKED/NOT RUN/N/A, receipt/log hash; include all failed commands/retries |
| `decisions.md` | Matrix ID, observed trigger/source or command evidence, chosen exact rule, prohibited alternative avoided, affected gate/dependencies, status, owner/approval if needed; record no decisions if none |
| `ci-results.md` | Actual QF05 simulation BASE/head/fixture identities/reason/paths, final hosted run identifiers and actual checkout merge identity, all selected/skipped jobs/aggregator, actual source/test counts and coverage; not predicted results |
| `log-hashes.md` | Hash inventory and evidence location; sanitized summaries only |

No ongoing series of status-only commits. After QF01–06, commit the evidence-only F1 report(s) once. `FINAL_F1` must be descendant of `TESTED_F1`; prove `git diff --name-status --no-renames "$TESTED_F1" "$FINAL_F1" --` lists only F1 artifact Markdown (no executable/source/test/manifest/lock/proto/build/workflow or other check inputs changed). A change to production docs after freeze may require new QF02/QF05 documentation verification; avoid by completing them before freeze. Evidence-only follow-up does not invalidate product coverage if the exact proof holds. Rerun cheap final routing simulation/diff/link checks on FINAL_F1, not package tests. Record final tree/hash and actual push head. If any non-evidence verification input changes after TESTED_F1, refreeze and rerun affected local terminal checks under M15; no “evidence-only” label without proof.

### 11.3 Existing PR delivery and canonical hosted gates (HF01–HF03)

Use `git push origin dev/distributed-d01-service-rpc` **without force** when final source is locally accepted or an isolated external blocker is accurately described (do not present incomplete as ready). If there is an unresolved known source defect or unknown unsafe choice, keep it local; preserve evidence and report to maintainer under M19. No new branch/PR. Verify remote head with `git ls-remote origin refs/heads/dev/distributed-d01-service-rpc`, and PR #148 head/state/base. Preserve its live draft/ready state. Update PR body append or add comment with the F1 source/evidence summary (no overwriting unrelated user content); do not claim approval, mergeability or branch protection changes. The original PR was reviewed on `26b65672`; F1 must receive independent review on the actual new head.

Canonical hosted workflow `.github/workflows/ci.yml` runs on PR update. Do not dispatch a duplicate full run, modify any trigger, manually rerun a successful run, or split/change original lock delta to force RPC scope. The full PR delta BASE→FINAL_F1 contains original lock feature-edge additions; conservative FULL is expected. Record **actual** scope, reason and actual selected job set, not prediction. Confirm actual GitHub `pull_request` run corresponds to current final head and the merge checkout SHA/tree with ordered parents `[actual base, actual PR head]`. Inspect checkout/log and Git metadata, not merely workflow API `head_sha`. If base advanced during work or hosted checkout tree not source-equivalent, M02/M16; no unapproved rebase. Record both local and hosted identities separately.

| Gate | Required actual result |
|---|---|
| HF01 — scope and workspace | `scope` success with `RPC` or `FULL`; actual workspace job success, pinned Rust 1.98.1; original default workspace test execution and all-feature workspace execution under coverage, Clippy/docs/toolchain and lock guards; ≥85% workspace and ≥85% distributed from same profiles. Check F1 unit/contract/process test names/counts and all original Nxx are present/executed in both required regimes, actual real child topology including expected typed failure case, no skipped mandatory acceptance. |
| HF02 — scope-dependent jobs | For FULL: actual RustFS, `benchmark-adapter-contract`, `python-benchmark-framework` jobs and conditional benchmark compile/scripts all selected and successful under unchanged CI. These are hosted conservative regressions, not extra local F1 prerequisites or timed benchmarking. For RPC: those conditional jobs skipped exactly as policy. No alternate comparative/perf run introduced. |
| HF03 — required `rust` aggregator | Actual `QA_GATE_PASS scope=FULL` or `scope=RPC`; all selected jobs success, omitted jobs skipped, no cancelled/failed/missing selected job or unrecognized scope. Record run IDs, URLs, merge SHA/tree/parents, actual selected jobs and coverage counts. |

If hosted pending/unavailable, deliver local PASS/CI pending status, not hosted qualification. If failure, classify under M13/M16; repair only a specified narrow introduced defect within allowlist, freeze/requalify affected source, observe new canonical hosted run. If required job fails from unrelated baseline, preserve evidence and report blocked; no gate waiver. Once final head hosted result available, append exact run result in PR body/comment rather than another evidence commit that triggers an endless new CI run. Historical CI run `47452153544`/`47454431577` cannot establish F1 acceptance. No independent reviewer approval implied by coding-agent self-review.

## 12. Binding preauthorized architectural decisions and exception-handling matrix

The matrix applies **before** an action or pause, throughout P0–P8. Match observable trigger and verify source/evidence. If several rules match, use most restrictive. AUTO-RESOLVE is exactly the named action within verified conditions, not a general license to design; continue automatically afterwards. DEFER AND CONTINUE marks affected task/gate BLOCKED and continues only tasks that do not rely on the missing decision. HARD STOP means halt affected work immediately, no guessing; global when dependency/scope/safety prevents isolation. A missing matrix entry is **M19**, not permission to invent a fallback. All categories require decision log, affected gates, actual evidence and owner. No rule waives a required gate, lowers a bound, changes the wire/schema/lock/toolchain, adds a dependency, broadens testing unnecessarily or grants merge approval.

| ID | Observable trigger / source check | Category | Exact authorized response | Prohibited action | Evidence / affected gates / escalation owner |
|---|---|---|---|---|---|
| M01 | Dirty working tree; divergent branch; START not remote head; PR closed/merged, wrong repo/branch, or remote branch missing | HARD STOP (global for source changes) | Record `git status`, actual refs/PR metadata, commit ancestry; request maintainer to resolve ownership/sync. Clean local branch behind same known remote only: ordinary `git pull --ff-only` as P0, then evaluate M02. | Stash/reset/force-push, overwrite user work, create a replacement PR, change draft state, continue from stale branch | P0 identity; maintainer |
| M02 | BASE or START advanced from planning identities, but Git proves old BASE/START ancestors and new changes are **only** additional non-executable F1/D01 evidence Markdown (no collisions, no governing docs or link/executable-input change), PR open same branch | AUTO-RESOLVE only for that exact benign fast-forward | Adopt new actual immutable START/BASE only after complete diff and ancestor/tree proof; record all changed paths; preserve existing evidence, continue if plan anchors unchanged. If main advanced with any executable/governing input, or branch has new source/test changes, M19 STOP affected/global; no automatic rebase. | Blindly trusting SHA prefix, auto-merging/rebasing substantive main, reimplementing overlapping changes | P0/QF01/QF05/HF identity; maintainer |
| M03 | Pinned library signatures/type spellings differ from pseudocode but exact existing compiled semantics and all required behavior verified (builder type, method receiver, import path, Future generic/Pin syntax, Subscriber trait method spelling) | AUTO-RESOLVE | Use actual exact resolved API/types; record local source paths and proof, compile and focused test. Only the explicitly prescribed generic Stream seam fallback `Pin<Box<S>>` is permitted if Unpin unavailable but Stream semantics identical. | Replacing library, silently dropping limit/check, selecting alternate architecture, assuming EOF semantics | P0/P2–P4, F-I01–07; reviewer if not exact |
| M04 | Exact Tonic/other pinned source unavailable; Stream does not preserve status/EOF; builder `tls_config` not eager/mismatch validation not proven; actual serve future cannot be resumed/supervised as prescribed | HARD STOP affected safety contract; DEFER AND CONTINUE only independent fixes | Preserve actual resolved crate/version/source/experiment; use locked Cargo fetch/metadata for already declared packages only if needed. If prerequisite still unproved, STOP affected work and request smallest architecture decision. Other independent source/test/docs may continue if no dependency. | Add Rustls/PEM/tracing dependency, custom crypto/transport, fake EOF or validate only after binding, extend drain budget, assume API from unrelated version | RF01/02/03/04, QF readiness; architecture/security reviewer |
| M05 | Any diff outside §2, changed lock/manifest/proto/toolchain/core/objectstore/QA/workflow, new dependency or unsupported source mode | HARD STOP affected/global if cannot isolate; exact accidental own formatting change can AUTO-RESOLVE | Revert **only** an accidental clearly attributable F1 edit to frozen path using exact START contents (preserve user changes); verify diff and record. If needed change is substantive or ownership uncertain, STOP M19. | `cargo update`, lock edit, change classifier, dependency tweak for trace collector, alter test floors or protected paths, broad reset | QF01/F-I09; maintainer/dependency owner |
| M06 | Required test filter selects zero, wrong symbol, case not registered, or misleading/vacuous assertion discovered | AUTO-RESOLVE for test registration/selection or prescribed oracle | Inspect actual symbol and test body; use exact fully qualified test filter or `f1_*` prefix, add the missing explicitly prescribed assertion/case. Record count and selected names; rerun focused. No terminal until inventory closed. | Treat zero as PASS, count unrelated test, delete failing case, new ignored test, substitute enum display for reader | P1–P6/QF03/04; correctness reviewer if new contract needed |
| M07 | Local QF05 event schema/identity fixture mismatch (e.g. event head equals synthetic merge instead of PR head); unchanged classifier expects additional known event key | AUTO-RESOLVE | Correct synthetic fixture to actual BASE/HEAD/tree/ordered parents/ref per verified classifier source; record failed and corrected attempts; rerun only cheap simulation. Legitimate FULL reason accepted, not error. | Force scope output, edit classifier/workflow, fake event, use incomplete PR file list | QF05; QA owner if real classifier failure |
| M08 | Real backpressure not established (whole transcript generated or no active producer/one-slot stable partial barrier), shutdown exceeds watchdog, invalid typed outcome, unexpected Complete, no cancellation/permit restoration | HARD STOP affected RF03/RF02 unless exact prescribed implementation/harness defect M13 | Record actual real counts, sentinel, deadlines and topology, kill/reap owned child on failure. Apply only already specified source fix if exact defect proven; otherwise STOP affected contract and request reviewer. | Increase windows/budgets/watchdog to hide bug, drop reader before stalled STOP, fake pressure, accept missing sentinel or generic crash as timeout, replace real test with fake | F1-S09/N01/N02, QF04; architecture reviewer |
| M09 | Timing-sensitive real scenario fails due to plausible actual host scheduling (e.g. first Start/next Pending not reached in fixed budget), with no established logic defect | AUTO-RESOLVE **one** identical diagnostic retry only after recording failure and checking host/resources; otherwise DEFER/STOP | Preserve exact failure/inputs, inspect CPU/disk/fixture prerequisites and rerun only that named case once unchanged. If passes, document evidence of nondeterminism if truly demonstrated, verify mandatory final exact case still passes. If unexplained/recurs, classify blocker/defect, M08/M13/M19. | Retry until green, change timeout/body/interval/shape or skip pressure barrier, call flaky without evidence, broad test rerun for timing | N14/N15/F1-N01/N02, QF03/04; operator/reviewer |
| M10 | Trace subscriber install/target/capture fails, positive trace missing, stderr truncated or overflow | AUTO-RESOLVE only collector/fixture mechanics within §7; otherwise HARD STOP trace acceptance | Confirm exact module target, event fields, installation before runtime; correct existing test-only filter/visitor/output capture, rerun named N19. Overflow is failure, not evidence; bounded test scenario must fit specified cap. If actual production logs prohibited fields, remove only those fields and restore prescribed fixed schema, requalify affected tests. | New tracing-subscriber dependency, global production subscriber, hiding fields in visitor, comparing empty/truncated output, increasing unlimited logging/capture, raw secrets in PR | RF07/N19/QF04; security reviewer |
| M11 | Authenticated GitHub/CI read or push unavailable but local repository refs/branch ownership verified | DEFER AND CONTINUE | Complete local source/test/evidence; report exact permission/access failure, local accepted CI pending or blocked; no fabricated hosted result. If branch identity uncertain M01. | Promise CI pass, open duplicate PR, change settings/credentials, force push | P8/HF01–03; maintainer/CI owner |
| M12 | Rust 1.98.1/tools/locked dependencies/loopback/coverage/C toolchain/disk unavailable | DEFER AND CONTINUE isolated prerequisite; HARD STOP dependent build if indispensable | Use only documented pinned install `rustup toolchain install 1.98.1 --profile minimal --component rustfmt,clippy,llvm-tools-preview` if already authorized by environment policy; locked Cargo fetch for existing pins; use existing tool path. Record failed prerequisite and continue independent code/docs/source audit where safe. Ask operator for missing coverage tool/disk/loopback; no destructive cleanup. | Alternate compiler, toolchain default change, dependency upgrade, arbitrary tool install, external endpoints, deleting unowned data, pretending fake loopback acceptance | P0/QF readiness, QF03; operator |
| M13 | Compiler/lint/test/logic failure introduced by F1 and exact correction follows a prescribed invariant, algorithm, test matrix and allowlist; or baseline/preexisting claim requires proof | AUTO-RESOLVE narrow exact correction; otherwise DEFER/STOP | Classify §10.6; preserve first failure, make only necessary source/fixture correction already specified (type/ownership/error mapping/bound/correlation/fixture assertion). Run affected focused check. For alleged preexisting, reproduce only relevant narrow check on isolated START or BASE worktree as applicable; if mandatory remains failed, no ready claim. | Broad refactor, weakening assertion to match bad result, added lint allows, rewriting producer or core, full baseline sweep, claiming unrelated without proof | Affected P/QF/HF; reviewer for unknown semantics |
| M14 | Coverage tool report-only command rejects build flags; instrumented child profiles missing/colliding; mandatory changed production lines absent; <85% package floor | AUTO-RESOLVE exact report syntax; DEFER/STOP if evidence missing | Use report-only commands in §10.5 with same profiles; fix test harness inheritance/unique documented LLVM profile names only within allowed test files. Add only missing prescribed behavior-focused case/assertion. If instrumentation interferes, one exact affected real test ordinary run may supplement topology evidence, **not** replace instrumented coverage or package floor. Freeze new candidate and rerun affected coverage if source/test changed. | Rerun entire suite solely for report, manipulate profile files/coverage regex/floor, count ordinary run as coverage, exclude server modules, assume ignored helper ran | QF03/04, HF01; coverage owner |
| M15 | Any source/test/build/config change after TESTED_F1 or evidence-only commit changes executable inputs | AUTO-RESOLVE only authorized correction/refreeze | Invalidate affected terminal results, complete remaining rows/focused checks, freeze new candidate, run affected terminal QF group (changed package comprehensive coverage once on new stable source), rerun QF05; hosted evidence tied to new exact head. Evidence-only Markdown in F1 with proven no executable change: reuse local product results, rerun cheap link/diff/routing checks. | Reusing stale qualification, repeated comprehensive gates on partial work, labeling source as evidence-only | QF01–06/HF identity; reviewer |
| M16 | Actual hosted scope FULL for original lock delta (or safe conservative proof fallback); hosted pending/failure/cancelled/missing/merge parent/tree mismatch | AUTO-RESOLVE valid FULL; DEFER AND CONTINUE unavailable/pending/failure; HARD STOP unsafe omission | Record actual reason/job set, accept legitimate FULL, observe all selected jobs without local duplication. Failure classify M13; if base/head/tree mismatch reconcile exact identity, M02/M19 for substantive change. Missing required workspace or wrong selected skip = STOP. No final ready until actual aggregator PASS. | Edit CI, force RPC, add branch trigger, cancel selected jobs, manually duplicate green full run, claim wrong source pass | HF01–03; CI/maintainer |
| M17 | RustSec findings already present in baseline graph (`time 0.3.45`, `url 2.5.8`), with no F1 dependency change | AUTO-RESOLVE preserve documented maintenance follow-up | Verify lock/manifests byte-identical to START and no new use of affected APIs; retain historical audit/reference. If genuinely new F1 relevant security exposure found, M19 STOP. | Upgrade/downgrade, run cargo update, silently waive new vulnerability or fabricate current audit | QF01/F-I09; security/dependency maintainer |
| M18 | All stages/checks pass, or routine progress checkpoint reached | AUTO-RESOLVE continue | Automatically perform next prescribed stage; after final evidence push observe required hosted run and report exact status. No permission request for normal progress. | Pause after preflight or each test, merge/tag/release/mark ready without maintainer | P0–P8; independent reviewer/maintainer at final |
| M19 | Any unlisted condition, ambiguity/contradiction with source or governing contract, new architectural/dependency decision, missing safety proof, required exact oracle cannot execute, unexpected behavior not matching a rule, unapproved scope | HARD STOP affected work (global if not demonstrably isolated); DEFER AND CONTINUE only for strictly independent authorized tasks | Record exact observation, file/symbol/command, invariant, source SHA, failure/evidence, affected gates, smallest human decision needed and independent completed tasks. Request amendment before affected work proceeds. No guessed solution, even if plausible. | Improvise, redesign, extend scope, waive gate/threshold, substitute test, silently normalize unknown result, merge/declare DONE | Any dependent task; maintainer/architecture reviewer (security/CI/operator owner where relevant) |

**No broad discretion:** M03 permits API spelling only with semantic proof, M13 permits narrowly prescribed fixes only, and M19 covers every unknown. Neither code compilation nor agent reasoning can authorize an exception. If a new defect is outside RF01–RF08 and the exact specified related corrections, report it separately; do not fix it unless an existing rule and allowlist unambiguously authorize the change. Do not stop independent work merely to announce an informational checkpoint.

## 13. Reviewer checklist, acceptance contract, residual risks and handoff

### 13.1 Required adversarial self-review (before declaring ready)

For each row, identify the actual test that would fail for the plausible incorrect implementation. Quote exact case ID and test symbol/observed assertion. Do not cite only coverage percentage.

| Risk / plausible incorrect implementation | Required counterexample evidence |
|---|---|
| Validator only checks valid frames and not full terminal transcript | C02/C05–C12, C21/C22; End withheld until separately observed clean EOF |
| Fake test only constructs `CallError`, never invokes reader | C01–C25 through production `ProbeReaderCore`, actual drop and terminal state assertions |
| `timeout_at` alone or renewed timeout permits ready data at expiry | C19–C23, explicit helper use in unary/open and EOF; equality before/after poll |
| Cancelled pending read becomes clean EOF | C24/N02, source drop and Closed once then fused; actual server cancellation counters |
| Five seconds only starts after transport, or reset before tracker | S02–S04 plus S09/N01 real stalled flow control; exact typed outcome/child watchdog |
| Service lock poisoned yet returns clean drain | S06/S07; checked close/wait and validated ID |
| TLS armor label treated as valid certificate or key | T02–T04 actual prepare failure with real remaining components, no bind |
| Local invalid input becomes authenticated Remote | E01/N03 actual client wrapper zero dispatch and provenance |
| Empty correlation accepted for post-envelope error or code12 promoted | E03–E08 literal decoder and reader phases; stable mapping retained |
| Defective peer claims Probe success without explicitly required cap2 or fixed size | C16–C18/V02/V04/V05, independent method-aware validator |
| Negative logging test passes because no logs | L01–L04 actual captured event counts and values; no overflow/truncation |
| Future method silently inherits permission | A01/A02 exhaustive match source and real N03 |
| New code alters standalone core/dependency graph or weakens QA | QF01/QF05 diff/graph/lock proof and actual hosted aggregator |

### 13.2 Objective terminal acceptance checklist

- [ ] P0/P1 complete; exact START/BASE reconciled and local pinned framework contract proof recorded; no unresolved architecture decisions.
- [ ] RF01–RF08 corrections implemented within allowlist; no changes to schema, dependency graph, core/objectstore, producer, QA/workflows, toolchain or benchmark path. No new unsafe or Clippy allow.
- [ ] All F1 case IDs and all inherited required U/W/N behavior actually executed in prescribed topology, exact independent expected results; no missing/zero-count filters, no new ignored tests, no vacuous assertions. Corrected historical traceability claims documented.
- [ ] Strict client absolute deadline and pending read cancellation verified; malformed/overlong/error-after-End scripts never Complete, exact valid transcript accepts once; real cancellation/permit cleanup observed.
- [ ] Actual TLS preparation before bind, strict mTLS/hostname/role boundary, real generated PKI negative tests pass.
- [ ] One bounded server shutdown, lifecycle poison failure, real stalled reader STOP exact typed outcome and actual owned PID/reap; no claim all network tasks drained on timeout; tracker proven for Ok.
- [ ] Actual production trace positive event presence, correct fields/counters, redaction checks and no overflow; no global production subscriber or per-frame event.
- [ ] QF01–QF06 PASS against TESTED_F1; affected-package ≥85% production line coverage, actual child instrumentation and changed-line inventory. No unnecessary local full workspace/RustFS/benchmark run.
- [ ] Final head evidence-only proof, exact remote head and PR #148 state preserved; HF01–HF03 PASS against actual final merge identity; any genuine blocker reported explicitly.
- [ ] Documentation/links reflect actual behavior, not hypothetical success. Residual risks listed; no release or roadmap DONE claim; no merge.

### 13.3 Residual risk and deferred ownership (explicit, not waived)

| Residual / not claimed by F1 | Severity / disposition / owner |
|---|---|
| Pinned Tonic upstream source not independently retrieved during planning; actual local resolved framework validation/stream/drain semantics must be checked | Safety-critical prerequisite; P0/M04 STOP if not verified. No approval of alternate TLS/transport design. |
| OS scheduling, socket/kernel buffers and Tonic-internal detached task behavior not exactly bounded in bytes/time by application-level helper | Accepted narrow boundary only: five-second cooperative return and producer proof; failure requires owner teardown. No total process RSS, throughput or p99 claims. D13/D15 operational qualification. |
| Full PKI issuance, rotation, revocation, membership, cluster identity, tenant/index/shard grants | Out of scope, deferred to approved D02/D04/D07/D13 work; mTLS leaf enrollment is transport auth only. |
| Real shard-result streaming/attempt identity/query result merging, cluster failure recovery | D07/D10/D12 and later integration milestones; diagnostic Probe is not search execution. |
| Two baseline RustSec advisories in unchanged versions | Retain recorded maintenance follow-up; separate authorized dependency update, no new affected API use. M17 if changed exposure. |
| Selective RPC hosted route may remain unobserved because entire #148 lock delta selects FULL | Valid conservative scope; QA follow-up on eligible separate PR, not a blocker or authority to modify classifier. |
| No local workspace/RustFS/adapter/Python sweep, no timing/benchmarks | Not F1 local ownership; hosted canonical selected regressions required, performance/release qualification separate. |
| Independent reviewer acceptance not yet performed after F1 | Required maintainer/reviewer step after agent's report; no automatic merge/approval. |

### 13.4 Completion dispositions (exact)

Use one terminal disposition, based on actual gates:

- `D01_F1_IMPLEMENTATION_INCOMPLETE` — required implementation/assertion missing or introduced feature defect unresolved; no ready claim.
- `D01_F1_BLOCKED_DECISION_REQUIRED` — M19 or other explicit decision blocker; affected gates named, independent work reported.
- `D01_F1_LOCAL_ACCEPTANCE_PASS_CI_PENDING` — all QF and real feature/correctness gates PASS, final hosted run not yet complete or unavailable; local versus hosted clearly separated.
- `D01_F1_HOSTED_ACCEPTANCE_FAIL_OR_BLOCKED` — local accepted but selected hosted gate failed/blocked; no ready claim.
- `D01_F1_IMPLEMENTED_AND_QUALIFIED_READY_FOR_INDEPENDENT_REVIEW` — all local and hosted mandatory gates and exact source identity proofs pass, RF01–08 traceability complete; independent review and maintainer merge pending.

Report this final structured receipt in PR #148 and to maintainer:

```text
DISPOSITION:
REPO / EXISTING_PR / BRANCH / LIVE_PR_STATE:
BASE / START / HISTORICAL_TESTED_D01:
TESTED_F1 / TESTED_F1_TREE / FINAL_F1 / FINAL_F1_TREE / REMOTE_VERIFIED:
PLAN_SHA256:
RF01..RF08: exact change, invariant, acceptance case IDs and receipts
P0/P1 framework/source admission observations
F-I01..F-I09: case inventory, registered/executed/passed counts, actual topology
Local QF01..QF06 status, exact commands, SHA, coverage numerator/denominator/percent
Actual child PID/profile/counter/STOP/trace evidence (sanitized)
Protected path/lock/dependency/wire invariance and TESTED_F1-to-FINAL_F1 diff
QF05 selector reason and correct fixture identities
Hosted HF01..HF03: run IDs, merge identity, ordered parents, selected/skipped jobs,
  actual test counts/coverage, required aggregator status
All failures/retries/decisions/blockers, residual risks and ownership
No local workspace/RustFS/benchmark sweep, no performance claim
Existing PR state preserved, no merge, independent review pending
Smallest next action if blocked; otherwise independent review request
```

Suggested appended PR summary (populate only with actual evidence):

> D01-F1 corrects the independent-review RF01–RF08 findings on the existing D01 branch: production-reader adversarial transcript tests, strict monotonic caller deadline and interrupted-reader state, bounded whole cooperative shutdown, eager TLS preparation, local/remote error provenance, method-aware reply validation, non-vacuous production trace capture and explicit method-role policy. The original two-method wire schema, mTLS identity, admission limits, diagnostic producer, dependency graph, core/objectstore, toolchain, QA and benchmarks remain unchanged. Local affected-package and real-process verification: [actual results]. Hosted canonical scope/required gate: [actual results and identity]. No merge/release or performance qualification; independent review pending.

### 13.5 Dependency-ordered handoff

D01-F1 -> independent review of exact final source and evidence -> maintainer decision/merge of existing #148 -> only then D02 planning/implementation against actual merged main. Do not start D02, add a catalog/etcd implementation or treat F1 qualification as D01 merge. A failed/unresolved F1 gate prevents ready disposition; no new work package should assume acceptance.

## 14. Authoritative source references and final instructions

The actual pulled source is authoritative. Planning links pinned to immutable inspected revisions:

- [Current main at planning](https://github.com/yduchesne/quervant/commit/42cee207737f6c6f3680e90615fbda71bfaa93a3), [PR #148](https://github.com/yduchesne/quervant/pull/148), [historical tested implementation](https://github.com/yduchesne/quervant/commit/9ede2e807747e2adff43db73d1800330ea3f19f3), [START](https://github.com/yduchesne/quervant/commit/26b65672166f6602e82f08ec4823db00d3d71271).
- [Detailed PR Plan Authoring Guide](https://github.com/yduchesne/quervant/blob/42cee207737f6c6f3680e90615fbda71bfaa93a3/docs/DETAILED_PR_PLAN_AUTHORING_GUIDE.md), [AGENTS](https://github.com/yduchesne/quervant/blob/42cee207737f6c6f3680e90615fbda71bfaa93a3/AGENTS.md), [QA execution policy](https://github.com/yduchesne/quervant/blob/42cee207737f6c6f3680e90615fbda71bfaa93a3/docs/QA_EXECUTION_POLICY.md), [testing](https://github.com/yduchesne/quervant/blob/26b65672166f6602e82f08ec4823db00d3d71271/docs/TESTING.md), [Rust toolchain](https://github.com/yduchesne/quervant/blob/42cee207737f6c6f3680e90615fbda71bfaa93a3/docs/RUST_TOOLCHAIN.md), [CI workflow](https://github.com/yduchesne/quervant/blob/42cee207737f6c6f3680e90615fbda71bfaa93a3/.github/workflows/ci.yml).
- [Original D01 detailed plan](https://github.com/yduchesne/quervant/blob/26b65672166f6602e82f08ec4823db00d3d71271/docs/pr-artifacts/d01-service-rpc/DETAILED_PLAN.md), [historical traceability](https://github.com/yduchesne/quervant/blob/26b65672166f6602e82f08ec4823db00d3d71271/docs/pr-artifacts/d01-service-rpc/test-traceability.md), [historical CI evidence](https://github.com/yduchesne/quervant/blob/26b65672166f6602e82f08ec4823db00d3d71271/docs/pr-artifacts/d01-service-rpc/ci-results.md), [dependency audit](https://github.com/yduchesne/quervant/blob/26b65672166f6602e82f08ec4823db00d3d71271/docs/pr-artifacts/d01-service-rpc/dependency-audit.md), [D01 reference](https://github.com/yduchesne/quervant/blob/26b65672166f6602e82f08ec4823db00d3d71271/docs/distributed/D01-RPC-FOUNDATION.md).
- [Client](https://github.com/yduchesne/quervant/blob/9ede2e807747e2adff43db73d1800330ea3f19f3/crates/quervant-distributed/src/rpc/client.rs), [codec](https://github.com/yduchesne/quervant/blob/9ede2e807747e2adff43db73d1800330ea3f19f3/crates/quervant-distributed/src/rpc/codec.rs), [server](https://github.com/yduchesne/quervant/blob/9ede2e807747e2adff43db73d1800330ea3f19f3/crates/quervant-distributed/src/rpc/server.rs), [TLS](https://github.com/yduchesne/quervant/blob/9ede2e807747e2adff43db73d1800330ea3f19f3/crates/quervant-distributed/src/rpc/tls.rs), [incoming](https://github.com/yduchesne/quervant/blob/9ede2e807747e2adff43db73d1800330ea3f19f3/crates/quervant-distributed/src/rpc/incoming.rs), [service/lifecycle](https://github.com/yduchesne/quervant/blob/9ede2e807747e2adff43db73d1800330ea3f19f3/crates/quervant-distributed/src/service/mod.rs), [admission](https://github.com/yduchesne/quervant/blob/9ede2e807747e2adff43db73d1800330ea3f19f3/crates/quervant-distributed/src/service/admission.rs), [probe producer](https://github.com/yduchesne/quervant/blob/9ede2e807747e2adff43db73d1800330ea3f19f3/crates/quervant-distributed/src/service/probe.rs).
- [Public contract tests](https://github.com/yduchesne/quervant/blob/9ede2e807747e2adff43db73d1800330ea3f19f3/crates/quervant-distributed/tests/rpc_contract.rs), [real process tests](https://github.com/yduchesne/quervant/blob/9ede2e807747e2adff43db73d1800330ea3f19f3/crates/quervant-distributed/tests/rpc_process.rs), [child harness](https://github.com/yduchesne/quervant/blob/9ede2e807747e2adff43db73d1800330ea3f19f3/crates/quervant-distributed/tests/rpc/process.rs), [runtime PKI](https://github.com/yduchesne/quervant/blob/9ede2e807747e2adff43db73d1800330ea3f19f3/crates/quervant-distributed/tests/rpc/pki.rs).
- [Tokio 1.53.3 Timeout source](https://github.com/tokio-rs/tokio/blob/tokio-1.53.3/tokio/src/time/timeout.rs): inner future polled first. Tonic/Tracing API semantics must be proved from the actual resolved pinned local crate source at P0, not an assumed upstream URL or a different release.
- [Hosted D01 source qualification](https://github.com/yduchesne/quervant/actions/runs/47452153544), [hosted D01 final head](https://github.com/yduchesne/quervant/actions/runs/47454431577): historical evidence only.

**Execution reminders:** pull the latest existing branch first. Follow the prescribed design and literal test/decision tables. Continue automatically through normal checkpoints. Do not run comprehensive checks on partial work. On completed frozen source, run only affected-package local QA and owning-plan real process acceptance, observe canonical hosted broad regression. Do not run local RustFS/workspace/benchmark suites. Do not invent a framework API, broaden the fixup, weaken a test or assert a guessed result. Unknown condition → M19 STOP affected work. Preserve evidence and report actual status on PR #148, without merging.
