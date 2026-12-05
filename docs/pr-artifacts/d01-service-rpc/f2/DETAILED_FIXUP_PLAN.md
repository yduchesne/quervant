# D01-F2 — Narrow RPC diagnostic accounting and final adversarial acceptance correction

**Repository:** `yduchesne/quervant`
**Existing PR:** [#148 — Distributed D01 — secure internal RPC foundation](https://github.com/yduchesne/quervant/pull/148)
**Branch:** `dev/distributed-d01-service-rpc` (continue this branch; do not create another PR)
**Prepared:** 2026-12-04
**Audience:** low-reasoning coding agent; binding implementation and verification contract
**Compiler:** Rust **1.98.1**, exclusively
**Scope:** F1-R01 through F1-R04 only; complete the independent D01 review boundary, not D02.

## 0. Execution contract — read first

**First action: synchronize the existing PR branch from origin, following P0 in §9.1.** Do not edit, run tests, generate evidence from stale local files, or start a new branch before synchronization and identity admission. Never force-push or discard someone else's changes.

**Continuous execution authorization:** Execute the approved plan from its authorized starting point through all remaining prescribed work without asking for routine reconfirmation. Continue automatically after successful preflight, stage completion, permitted AUTO-RESOLVE decisions, and ordinary verification checkpoints. Stop affected work only for an explicitly applicable HARD STOP, a genuinely missing human decision, or an essential external dependency that prevents that work. When the obstacle is isolated, record its scope and continue every independent, safe, authorized task. Do not reinterpret an informational checkpoint as a request for approval.

This plan supplies the design. **The agent is not authorized to design an alternative.** Follow the exact semantics, implementation deltas, independent test inputs and decision matrix below. The matrix is exhaustive for authorized exceptional decisions, not a license to improvise. A condition not covered by an exact rule uses M19: HARD STOP affected work, document the evidence and smallest decision needed; continue only demonstrably independent tasks. Do not weaken a test, change a contract, introduce a new abstraction or dependency, or modify QA to obtain a green result.

Schedule verification in two phases: (1) complete the bounded implementation and targeted tests; (2) once the complete, stable candidate meets the readiness predicate in §9.4, execute the single affected-package terminal QA/coverage campaign. **Do not run a local workspace-wide suite, RustFS, Lucene, Tantivy, Python benchmark suite, comparative benchmarks, benchmark builds, performance profiling or actual timing benchmarks.** Hosted CI owns the broad regression selected by the repository's classifier. Do not rerun the original F1 CI attempt to close F2. The new F2 head receives its own canonical hosted qualification. No merge, release, tag, ruleset change, branch-protection change or PR draft-state change is authorized. Independent reviewer and maintainer acceptance remain mandatory.

## 1. Source reconciliation and exact open work

### 1.1 Planning identities and actual observations

The following identities were checked against GitHub at plan authoring. Recheck locally and remotely at P0; do not treat an old status receipt as current evidence.

| Name | Full identity / fact |
|---|---|
| BASE / current `main` | `42cee207737f6c6f3680e90615fbda71bfaa93a3` (merged PRE-D01-QA #147) |
| Original D01 tested source | `9ede2e807747e2adff43db73d1800330ea3f19f3` |
| Original D01 evidence head | `26b65672166f6602e82f08ec4823db00d3d71271` |
| TESTED_F1 | `342c2f229e3501c5597e5d32bc602a9e7bec5ceb` (tree `afeb2e24d81056ff2ebc937abdecb2037849f848`) |
| START (remote head at planning) | `6fcbfeae1f15dba0af10399b33fccb9405a35e76` |
| PR #148 | Open, non-draft, unmerged; target `main`; head branch as above |
| F1 evidence-only delta | TESTED_F1..START is nine added Markdown artifacts under `docs/pr-artifacts/d01-service-rpc/f1/`; no source/test/build/lock change |
| Local F1 receipts | 125 library + 17 contract + 33 process registered = 175; 174 executed, one ignored child entry. Reported lines 6184/6472 = 95.5501%; these are historical F1 results, not F2 evidence |
| Hosted F1 run | [47466135648](https://github.com/yduchesne/quervant/actions/runs/47466135648), head START; observed `scope`, `rustfs`, `python-benchmark-framework` success; workspace in progress; adapter failure; required aggregator not yet completed at inspection |
| Hosted adapter failure | Job [145503364348](https://github.com/yduchesne/quervant/actions/runs/47466135648/job/145503364348): Gradle `:compileJava` dependency acquisition failed for `org.apache.lucene:lucene-core:9.12.3` and `lucene-analysis-common:9.12.3`, Maven Central HTTP 429. Classified external dependency-acquisition/environment failure, **not a verified product regression and not a waived gate**. |

The original D01 qualification (93.8017% and hosted success) and F1's newly implemented strict reader, TLS preparation, checked lifecycle and method/role matrix remain valuable baseline/regression evidence. They cannot prove F2's changed behavior. Preserve their immutable receipts. No architecture split or new feature is appropriate: one narrow correction on the existing PR is the only authorized scope.

### 1.2 Reconcile the implemented capabilities (guide §3A)

| Work / capability | Status at START | F2 treatment |
|---|---|---|
| RF01 adversarial client validation and shared production reader | DONE + locally verified; accepted in independent review | Preserve all F1 scripted reader tests and real process cases. Add only the specified unreachable-state guard test. |
| RF02 absolute caller deadline, EOF and cancellation | DONE + locally verified; accepted | Preserve exact deadline helper, ownership, state transitions and error precedence. No redesign. |
| RF03 single shutdown budget and lifecycle lock | DONE + locally verified; accepted | Preserve shutdown implementation, bounded producer, actual two-process topology, checked tracker. Correct only the vacuous assertion in N01. |
| RF04 prepared server TLS acceptor | DONE + locally verified; accepted | No change to TLS, certificates, startup API, crypto or handshake. |
| RF05 local/remote error provenance and correlation | DONE + locally verified; accepted | Reuse `violation_transcript()` and existing fixed Internal mapping. No new error code or wire field. |
| RF06 method-aware independent successful replies | DONE + locally verified; accepted | Freeze codec and negotiation behavior. |
| RF07 actual production trace capture | DONE + locally verified in part | Preserve test-owned collector and terminal event. Partial payload accounting is incorrect; test oracles incomplete. F1-R01/R03 remain open. |
| RF08 exhaustive authorization | DONE + locally verified; accepted | Freeze authorization policy. |
| F1-R02 impossible terminal client state | PARTIAL: normal path correctly fused; unreachable arm synthesizes success | Replace that arm with the existing protocol-violation error; verify directly. |
| F1-R04 PID tautology | PARTIAL test assertion; actual harness already verifies identity | Save the real spawned PID and assert against it. No process-harness rewrite. |
| Hosted qualification of F1 | Incomplete at planning, adapter failure identified | Record latest historical status; do not run old-head gates for F2 acceptance. New canonical CI after corrected source. |

### 1.3 Concrete reviewed source facts and counterexamples

All locations below refer to the inspected START/TESTED_F1 source. Use symbols, not fragile line numbers, after synchronization.

- `crates/quervant-distributed/src/rpc/server.rs`, `FrameStream::poll_next` (~550–600): mapping, encoded length check, then Sample branch increments `samples` only; End branch assigns `this.payload = end.payload_bytes`. Therefore a stream that returned three 8,192-byte samples and stopped before End logs `samples=3,payload_bytes=0` instead of `24576`. A terminal End's aggregate is not a measurement of frames emitted by the adapter. The approved F1 plan §7.1 explicitly prohibits this dependence on End.
- `rpc/client.rs`, `ProbeReaderCore<S>::advance` (~517–572): `Complete | Failed` arm returns `Step::Terminal(ProbeEvent::End { sequence:0, emitted_samples:0, payload_bytes:0 })`. Normal `next_event` prechecks terminal state; thus the arm is unreachable by normal calls, but it is a fabricated success if reached. Existing `violation_transcript()` already supplies the correct local error.
- `tests/rpc_process.rs`, `f1_n05_production_trace_events_are_exact_and_secret_free` (~2376–2611): actual subscriber capture exists. Interrupted request `0x73` reads Start then drops, checks terminal outcome but not partial aggregates/verified terminal role. It checks one certificate body line but no actual private-key body. Missing required independent assertions allowed F1-R01 to pass.
- `tests/rpc_process.rs`, `f1_n01_stalled_flow_control_shutdown_is_bounded_and_typed` (~1982–2093): `assert_eq!(receipt.pid, receipt.pid, ...)` is tautological. `ChildServer::await_ready` and `stop_with_receipt` already compare reported/spawned PID; preserve those. Explicitly compare `receipt.pid` with the parent-captured `server.pid` in N01.

No storage, durability, query execution, index format or benchmark mechanics are implicated. They remain protected. The original lock delta still makes the full PR ineligible for strict additive-lock `RPC` selection (F1 itself and F2 must not change manifests or lock). Scope admission is based on actual whole-PR delta, not the F2-only diff.

## 2. Binding scope and ownership

### 2.1 Authorized file allowlist (START..FINAL_F2)

Only these existing Rust files may change:

```text
crates/quervant-distributed/src/rpc/server.rs
crates/quervant-distributed/src/rpc/client.rs
crates/quervant-distributed/tests/rpc_process.rs
```

New files may be **Markdown only**, under `docs/pr-artifacts/d01-service-rpc/f2/`, exactly the evidence files in §11.1. One optional narrow documentation clarification is permitted in `docs/distributed/D01-RPC-FOUNDATION.md`: describe `samples` and `payload_bytes` as measured frames returned from the adapter, not client acknowledgements, and explicitly note partial values on error/drop. If the existing F1 documentation already says this accurately, do not edit it. No other current documentation change is required. Do not edit the original D01 or F1 plans, reports, status receipts or traceability files: append a new F2 traceability/supersession section under `f2/` instead. The F1 historical report remains true as a report of what ran, not proof that omitted assertions existed.

**Production changes are constrained even within these files.** In `server.rs`, only the aggregate accounting branch in `FrameStream::poll_next` and a nearby accurate comment, plus focused tests. In `client.rs`, only the terminal-state arm in `ProbeReaderCore::advance` and focused tests. In `rpc_process.rs`, only F1-N01 PID assertion and F1-N05 test strengthening/local test helper described in §7. No unrelated cleanup or formatting changes outside rustfmt's necessary affected lines.

### 2.2 Frozen paths and semantics

Freeze `Cargo.lock` and **all** manifests (including Distributed's), `build.rs`, `proto/`, generated schema inputs, `src/rpc/{codec,incoming,tls,mod,wire}.rs`, all `src/service/`, `src/lib.rs`, existing test harness files `tests/rpc/{process,fixtures,pki,trace_capture,mod}.rs`, `tests/rpc_contract.rs`, every other crate, `Cargo.toml`, `.cargo/`, `rust-toolchain.toml`, `install.sh`, `.github/`, `tests/qa/`, `tests/toolchain/`, `benchmarks/`, historical documents/artifacts. All paths not explicitly allowed above are frozen. No new dependency, feature, API, TLS option, role/capability, stream format, retry or fallback. No dependency upgrades for the two previously disclosed advisory versions; see M17. No new transport, logger, collector, channel, thread, task, shared counter registry, metric label or trace field. No public test hook. No `unsafe` or lint/coverage allowances. No benchmark/latency claims.

### 2.3 Cross-component impact matrix

| Component / boundary | F2 modification | Must remain true | Acceptance |
|---|---|---|---|
| `FrameStream` adapter | Compute both aggregates from validated Sample frame, atomically commit pair | Same frame content, encoded ceiling, one terminal record, source drop/fusion; no per-frame log | F2-S01..S07, F2-L01, existing F1-S10 |
| `trace_terminal` / `record` | None | Fixed field names, authenticated role, request ID, terminal outcome; totals represent adapter emission | F2-L01/L02, F1-N05 |
| `ProbeReaderCore::advance` | Terminal arm error only | Valid End requires separately observed clean EOF before deadline; public terminal reads fused | F2-C01, F1-C01..C25 |
| `codec`, `service` producer, admission, shutdown | None | Existing bounded generation, typed errors, role table, lifecycle and mappings | Entire affected-package terminal regression; exact source freeze |
| Real process test | F1-N01 PID; F1-N05 positive partial stream + secret checks | Actual TCP/mTLS, process ownership, generated PKI, cancellation, collector bounds | F2-N01, F2-L01/L02; existing N01–N19 |
| RustFS, query/search/storage, comparative/benchmark paths | None | Core/objectstore/benchmark behavior unchanged | Path/graph proof; hosted selected regression only |
| Wire contract / public API | None | All v1 fields, types, limits, error IDs unchanged | Protected diff, existing wire and contract tests |

## 3. Correctness contract and state boundaries (guide §3E)

### 3.1 Falsifiable invariants

| ID | Observable invariant | Positive and negative oracle | Owner / stage |
|---|---|---|---|
| F2-I01 | For each successfully returned Sample frame, `samples` increases by 1 and `payload` increases by that frame's actual `data.len()`; no other event modifies these totals. Totals equal the prefix actually returned, not producer counters or End claims. | Literal sample sizes and exact prefix totals; no End, wrong End total, and zero-sample cases; F2-S01..S05 | FrameStream / P2 |
| F2-I02 | Encoded length rejected before accounting. Integer overflow in either prospective counter returns correlated fixed Internal, with neither counter mutated, exactly one terminal outcome, source released and fused. | Oversized frame after valid prefix; both overflow cases at isolated seam; F2-S06/S07 | FrameStream / P2 |
| F2-I03 | All success/terminal/error/drop paths retain original ownership guarantees. Termination logs the same exact prefix; no double accounting or repeated terminal event. | Drop sentinel for actual inner source, `terminal` snapshots, real captured partial and complete events; F2-S01..S07, F2-L01 | FrameStream / P2,P4 |
| F2-I04 | Terminal client state cannot synthesize a successful End. Public `next_event` remains fused for Complete/Failed, and impossible direct advance with a valid frame returns Transcript error. | Direct private advance in both terminal states, ordinary public/core terminal behavior; F2-C01, F1-C01/C25 | Client / P3 |
| F2-I05 | Actual real-child partial trace contains the bound role and accurate **nonzero partial** aggregate, and real complete trace retains exact totals. Trace qualification examines actual key/certificate content without exposing it in logs. | Known `0x72` and `0x73` IDs; sample receipt barrier; exact bytes relation and independent adapter counter delta; generated fixture body checks; F2-L01/L02 | Integration / P4 |
| F2-I06 | N01 asserts the actual spawned PID against the reaped receipt; it cannot pass an identity substitution. | Save before consuming server; compare, verify distinct parent; F2-N01 | Integration / P4 |
| F2-I07 | All accepted D01/F1 security, deadline, shutdown, scope and QA contracts preserved; no new executable inputs outside allowlist. | Byte-identical protected paths, prior mandatory suites at F2 source, local affected coverage and selected hosted regression; Q2/H2 | All / P0–P7 |

The tests must fail for the plausible wrong implementations enumerated above. A green suite without the required counterexample assertions is not acceptance. Use literal DTO/domain event fixtures and existing seams; do not derive the expected result by calling `FrameStream`'s accounting implementation or `trace_terminal` from test code. No fuzz dependency or random schedule is warranted: bounded deterministic cases cover the finite state/edge space. Existing real-network PKI randomness is only fixture construction, not the semantic oracle.

### 3.2 State, visibility and failure behavior

Initial FrameStream: `inner=Some`, `done=false`, counts `(0,0)`. Every `poll_next` first respects the existing fused state. While live:

| Input/result | Counters | Next action / externally visible result |
|---|---|---|
| `Pending` | unchanged | Pending; no logging, no allocation beyond original transport |
| Valid Start | unchanged | Return original mapped Start |
| Encoded-valid Sample with both checked additions valid | assign both prospective values together | Return original mapped Sample |
| Valid mapped End | unchanged | Return original mapped End; source remains until next poll/outer Drop as before |
| Encoded oversize (any event) | unchanged | `terminal("frame_too_large")`, drop source; correlated `Internal`, then None |
| Counter conversion/addition failure | unchanged pair | `terminal("error")`, drop source; correlated `Internal`, then None |
| Inner ServiceError | unchanged | `terminal("error")`, mapped original status; source dropped, then None |
| Inner EOF | unchanged | `terminal("eof")`, drop source; None |
| Outer Drop before terminal | unchanged | `terminal("dropped")`, drop source and record once |
| After terminal | unchanged | None; repeated polls and Drop cannot change counts or emit a second terminal record |

The atomicity here is **local pair update** in one synchronous `&mut self` poll, not an interthread transaction. Compute both prospective results before assigning either. Never increment `samples` then discover a byte overflow. No new lock/atomic counters in FrameStream. No changes to the service's `ServiceStats` semantics. Counts measure bytes of returned diagnostic samples (not protobuf overhead, TLS bytes, producer-enqueued frames, acknowledgements or query bytes). The terminal record is a diagnostic and not a durable accounting ledger. Crash, retries, persistent rollback, disk format, distributed consistency and partial storage I/O are inapplicable: no new persistent state, retry or query path.

`ProbeReaderCore`: public `next_event` already prechecks `Complete|Failed`, returns `Ok(None)`, and never consumes a new frame in those states. Internal `advance` retains every existing normal-state behavior, but if its terminal match arm is reached after a valid correlated frame, return `Err(ProtocolViolation(Transcript))`, not `Ok(Terminal(...))`. Do not change public fused behavior, force a new poll after normal completion, change state on the direct private error, or introduce synthetic End or panic. All normal deadline, transport and provenance semantics are inherited unchanged.

## 4. P2 — Exact implementation: adapter accounting (F1-R01)

### 4.1 Minimal production edit

In the existing `FrameStream::poll_next`, leave everything through `codec::frame_from_event` and `if frame.encoded_len() > MAX_MESSAGE_BYTES { ... }` unchanged. Replace only the subsequent sample/End accounting match. Implement this precise equivalent (the `wire` path and `status` helper already exist):

```rust,ignore
// Count only Sample frames actually returned by this adapter.
if let Some(wire::probe_frame::Event::Sample(sample)) = &frame.event {
    let next_samples = this.samples.checked_add(1);
    let next_payload = u64::try_from(sample.data.len())
        .ok()
        .and_then(|bytes| this.payload.checked_add(bytes));
    match (next_samples, next_payload) {
        (Some(samples), Some(payload)) => {
            this.samples = samples;
            this.payload = payload;
        }
        _ => {
            this.terminal("error");
            return Poll::Ready(Some(Err(status(ServiceError::new(
                ErrorCode::Internal,
                Some(this.request_id),
            )))));
        }
    }
}
Poll::Ready(Some(Ok(frame)))
```

Use the above order and failure mapping. Both computations occur after encoded-size validation, before returning the Sample. A conversion failure is treated as the same internal invariant violation as addition overflow. No saturating addition, unchecked cast, counter reset, counting on Start/End, counting from `ProbeSpec`, using `end.payload_bytes`, reading `ServiceStats` to compute adapter totals, or copying sample bytes. A normal End is still mapped and returned unmodified; **do not add a second domain transcript validator in the adapter**. The independent client already owns transcript validation. A mismatched End total in an isolated test is used only to prove no diagnostic counter overwrite; it is not permission to produce such an End from the actual service or to weaken client validation. Preserve the existing terminal/drop method and event formatting exactly. Do not change encoded-message ceiling or field shape. If rustc/clippy demands a mechanically equivalent local spelling, M04 applies only when semantics are identical; otherwise M19.

### 4.2 Deterministic mapper test seam (existing `server.rs` tests)

Reuse the existing private unit test module, `domain_stream`, `probe_start`, `id`, `FrameStream::new`, `StreamExt::next`, existing `f1_s10_frame_stream_fuses_and_drops_the_source_on_terminal`. Do not add a fake production producer or replace the real integration harness. For new tests use a private test-only drop sentinel, no production hooks. One exact approach:

```rust,ignore
struct F2DropWitness(std::sync::Arc<std::sync::atomic::AtomicUsize>);
impl Drop for F2DropWitness {
    fn drop(&mut self) {
        self.0.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    }
}
fn f2_tracked_domain_stream(
    events: Vec<ServiceResult<ProbeEvent>>,
    drops: std::sync::Arc<std::sync::atomic::AtomicUsize>,
) -> ResultStream<ProbeEvent> {
    let witness = F2DropWitness(drops);
    Box::pin(futures::stream::iter(events).map(move |event| {
        let _keep_witness_alive = &witness;
        event
    }))
}
```

Capture the entire witness by reference inside the move closure (ensure actual drop count, not just Arc lifetime). Use `Arc<AtomicUsize>` freshly zeroed per case; assert zero before terminal and one immediately after source termination or outer Drop, and still one after dropping fused wrapper. No global subscriber in unit tests, no need for a duplicate tracing collector: the counters and source ownership are directly visible at this private seam; F2-L01 observes actual terminal event fields through the existing real child collector. For the drop case explicitly assert counts immediately before dropping and assert actual source drop afterwards. The unchanged terminal helper emits those same fields; the real drop test verifies the actual event. If the witness cannot be expressed with exact same semantics using the existing imported StreamExt, fix import/spelling only (M04); no framework addition.

Use literal samples with different lengths at this isolated mapping seam (e.g. `[1,1,1]` and `[2,2,2,2,2]`), so a faulty `samples * assumed_size` implementation cannot pass. Real production probe samples have one size; this isolated test does not claim varying-size shapes are valid production transcripts. The adapter accepts domain events, maps them and counts actual data lengths. For assertions, compare explicit literals `(1,3)`, `(2,8)` etc, not a second copy of production accounting logic. For successful returned Sample verify returned `sequence` and exact data; verify End contents when present. Helpers may only construct literal event vectors or inspect private values; no alternative accounting implementation.

### 4.3 Exact mapper acceptance matrix — implement seven named tests

Use independent fixtures and `#[tokio::test]` (no real delays, no randomized loops). Construct Sample/End and error values directly, not by invoking the producer. For valid End examples, use coherent fixture totals unless expressly testing no-overwrite. Use existing fixed `id()` and `ServiceRole::Coordinator`. Use `codec::call_error_from_status` only if needed to inspect a typed status; preferably decode `wire::ErrorDetail` directly with `prost::Message::decode` and assert code numeric `10`, exact request ID bytes, gRPC `Internal`, fixed message `internal error` for new Internal errors. Assert fused `None` twice on terminal errors, source is `None` and counts remain unchanged; check drop witness. For source error compare original code, message, and correlation, e.g. `Cancelled`/numeric 8. Do not assert a result merely because an enum value exists.

| Case / required symbol | Literal steps and expectations | Specific counterexample rejected |
|---|---|---|
| F2-S01 `f2_s01_counts_each_returned_sample_before_end` | Start→counts (0,0); sample seq1 data length3→(1,3); sample seq2 length5→(2,8); End seq3 totals 2/8→still (2,8); EOF→None, (2,8), source dropped once, fused. Verify exact mapped frames and counters after **each** read. | End-only total; assumed fixed sample width; accidental Start/End contribution |
| F2-S02 `f2_s02_partial_error_preserves_actual_prefix_totals` | Start, sample seq1 length3, sample seq2 length5, `Err(ServiceError::new(Cancelled,Some(id())))`; counters (2,8) before error and after; typed mapped error with exact ID; no End; source dropped immediately; fused. | Reset, zero bytes, lost correlation on interruption |
| F2-S03 `f2_s03_outer_drop_releases_source_with_partial_counts` | Start, one sample length3, second sample length5 pending in the finite source; consume only Start and first Sample; (1,3), witness zero; drop wrapper without reading next; witness one. No consumption of remaining sample (if needed attach a test-only source-poll counter to this fixture; assert exactly two yielded items before Drop). F2-L01 independently observes actual dropped/error terminal trace. | Counting queued/unreturned data; keeping source alive on drop |
| F2-S04 `f2_s04_end_is_not_an_accounting_source` | Read Start then sample length3; deliberately use isolated End with reported payload 99 and emitted count 1; verify mapped End still contains 99, measured pair remains (1,3), EOF retains (1,3), source dropped, fused. This is strictly a mapper boundary fixture; real server producer remains correct and client rejects wrong End. | Overwriting with End claim or introducing unnecessary mapper transcript validation |
| F2-S05 `f2_s05_no_samples_means_zero_measured_payload` | Three subcases: empty source→EOF (0,0); Start then mapped error before Sample→(0,0); Start only then outer Drop→(0,0) before drop. Each source witness one on terminal/drop; no fabricated sample or End. | Nonzero default/reset, Start incorrectly counted |
| F2-S06 `f2_s06_oversized_sample_is_not_counted` | First return valid Sample length3 (1,3); next isolated Sample data length16,390 (explicitly assert resulting encoded length >16,384, using literal mapped wire DTO or actual encoded_len before reading); return correlated Internal, pair unchanged (1,3), inner dropped once, no later frame or count, fused. | Accounting before size validation; counting rejected data |
| F2-S07 `f2_s07_counter_overflow_is_atomic_and_terminal` | Two independent subcases: set private `samples=u32::MAX,payload=7` before a valid length3 Sample; set `samples=4,payload=u64::MAX-2` before valid length3 Sample. Return correlated Internal; original pair unchanged in **both** subcases; source dropped once; fused, no Sample/End success. These states are impossible through normal D01 bounds; fixture only directly sets private fields to test fail-closed arithmetic. | Wrapping/saturating; half-committed counter pair; success after overflow |

Keep and run existing F1-S10 unchanged except any minimal import or necessary test helper call. It still verifies exact ordinary mapper behavior. S01–S07 are additive, not substitutes. If the test-only fixture needs distinct `probe_start` shape for S01, use literal domain `ProbeEvent::Start` or existing fixture exactly; the isolated mapper does not interpret shape. Do not modify the original service producer or allow variable sample sizes over the network.

### 4.4 Focused verification and first counterexample

At P1, record these tests as required rows before touching production. It is useful and inexpensive to implement S01 and S02 first and run one focused baseline counterexample: at START with the new test body, it must fail because byte total is zero after the first Sample. Preserve expected-red log labelled pre-fix, not F2 final failure. No broader baseline suite. Implement §4.1, complete S01–S07, and run exact focused commands in §9.3. A test unexpectedly passes on an uncorrected branch requires inspecting actual source and test selection; do not assume the defect is fixed or invent a different design. M02/M03/M06 apply.

## 5. P3 — Exact client fail-closed correction (F1-R02)

In `crates/quervant-distributed/src/rpc/client.rs`, inside `ProbeReaderCore<S>::advance`'s `match self.state`, replace only the `TranscriptState::Complete | TranscriptState::Failed` branch that constructs zero-count End:

```rust,ignore
TranscriptState::Complete | TranscriptState::Failed => Err(violation_transcript()),
```

No other production edits to reader, codec, public wrapper, deadline helpers, transport or error enum. `violation_transcript()` already returns `CallError::ProtocolViolation(ProtocolViolation::Transcript)` (domain `IncompleteStream`). Do not replace with `unreachable!`, assertion/panic, `Ok(None)`, empty End, reset to NeedStart or a separate state machine. The public terminal guard remains unchanged, so normal `next_event` on either terminal state returns `Ok(None)` without polling input. Do not treat normal fused reads as errors. Do not introduce an additional early guard or otherwise change direct-private-call behavior beyond the terminal match arm; the current unreachable branch is the only corrected production path.

### 5.1 Exact regression test F2-C01

Add one `#[tokio::test(start_paused = true)]` named `f2_c01_impossible_terminal_advance_is_never_success` in existing client test module. Reuse `core`, `future_deadline`, `ScriptedSource::new`, `Cursor::Frame`, `start()` and existing typed error helpers. For **each** `TranscriptState::Complete`, `TranscriptState::Failed`, construct fresh `core(vec![Cursor::Frame(start())], future_deadline())`, set `reader.state` to target terminal state in this test-only private seam. First exercise normal `reader.next_event().await` twice: both must be `Ok(None)`, state unchanged, existing source `polls` counter remains zero. Then construct separate `ScriptedSource::new(vec![Cursor::Frame(start())])` (valid ID and nonexpired deadline ensures the terminal match arm is reached), call `reader.advance(&mut source).await` directly, match **exactly** `Err(CallError::ProtocolViolation(ProtocolViolation::Transcript))`, assert domain code `IncompleteStream` if convenient by matching bound error, and assert state stays original terminal state. Avoid `unwrap_err` if `Step` lacks `Debug`—use `match` or `matches!`, not a new derive on production types. Assert actual scripted source was polled at least once so a prior decode/deadline error could not masquerade as the intended branch. No synthetic terminal success. Separate source is test-local and will be dropped by test. Existing `f1_c01` and `f1_c25` remain the normal successful transcript and terminal fusion regression oracle. No changes to 25 existing F1-C cases or scripted source semantics.

## 6. P4a — Explicit process ownership assertion (F1-R04)

In existing `tests/rpc_process.rs::f1_n01_stalled_flow_control_shutdown_is_bounded_and_typed`, immediately after spawning `ChildServer`, save `let spawned_pid = server.pid;`. Assert `spawned_pid != std::process::id()` (and nonzero, if desired) before consuming server. Replace the tautology with:

```rust,ignore
assert_eq!(receipt.pid, spawned_pid, "F2-N01 reaped the spawned child");
```

Do not use `receipt.pid` on both sides; do not inspect a process with the same PID after reaping (PID reuse makes this invalid). Existing helper verifies actual spawned PID against `D01_READY`, awaits the owned child, and compares receipt; keep those proofs unchanged. Preserve original stall barrier, real windows, 7s bound, typed result, completion count, active work/producers, resumed stream terminal failure, watchdog and clean/nonclean exit checks. No extra spawn or timing case. This is a test assertion repair (nonblocking in isolation but mandatory in the approved F2 scope). Test case ID F2-N01 is mapped to existing test symbol; do not add duplicate process scenario.

## 7. P4b — Strengthen actual trace acceptance (F1-R03)

### 7.1 Preserve collector and real topology

Use `tests/rpc_process.rs::f1_n05_production_trace_events_are_exact_and_secret_free`, the existing `ChildFixture`, generated `TestPki`, `ChildServer`, existing trace collector, `trace_lines`, `trace_fields`, `trace_field`, and `stop_with_receipt`. No changes to production tracing format or to `tests/rpc/trace_capture.rs`. The child must execute production `RpcServer::serve` over actual mTLS loopback, with the collector installed **only in the existing child test entry**. Keep existing L01 admission event with spoofed metadata and L02 successful probe at IDs `0x71` and `0x72` and all existing secret/allowlist/overflow assertions. Extend this single test; do not run a duplicate separate real process for the same observation.

### 7.2 F2-L01 — make partial-count oracle non-vacuous

The current interrupted probe (`0x73`, count64, size2, interval1000ms, caller timeout10s) reads Start and immediately drops. That permits a zero-sample observation, which cannot distinguish incorrect accounting. Prescribe the following change **within this one test**:

1. After completed L02 transcript, explicitly assert `reader.is_complete()` and retain L02's exact terminal trace assertions. Before issuing the interrupted probe, take `let before_partial = server.snapshot().await;` and record its required `samples_received`, `completed`, `cancelled_stops`, `active_work`, `active_producers`. Require quiescent active counts zero. Since the completed client read requires EOF and producer terminal, quiescence should be established; if needed use the same existing 25ms snapshot polling loop capped at 120 iterations (3s plus pipe round trips) solely to observe actual quiescence, not a sleep as proof. Do not change workload/timing limits. Require exact successful prior sample total 2 in this fresh child; no other probes occurred. Missing required numeric fields is test failure, not zero.
2. Start existing request `probe_header_for(0x73)` with exactly original shape and deadlines. Verify Start. **Read and assert the first Sample**, exactly sequence1, data `[1,1]`, through the real `ProbeReader`. Use existing absolute caller deadline/watchdog; no synthetic producer or fake frame. This is the positive proof of emitted bytes. Then take a snapshot while the interrupted reader is still held: require `samples_received >= before_partial.samples_received + 1`, producer/active work still live and completed count unchanged. Do not read a second Sample. If the host was so slow that the required live boundary was missed, classify under M08; never pretend it is a pass.
3. Drop `interrupted` immediately after that observation; retain the existing polling loop (120 ×25ms) to wait for cancellation. Strengthen condition: active work and producers both zero, `cancelled_stops > before_partial.cancelled_stops`, `completed == before_partial.completed`. Assert all values at the observed quiescent barrier. The producer must not naturally complete; with 64 samples, 1-second interval and 10-second body budget, completion is impossible before interruption. Do not increase budgets or relax cancellation to a deadline. A 10-second natural deadline is not a successful explicit-cancellation test.
4. Use `server.stop_with_receipt().await` as before, assert stop_seen, successful clean result/exit and no truncation or overflow. Preserve exact prior L01/L02 capture assertions. In terminal `receipt.snapshot`, require fields `samples_received`, `completed`, `active_work`, `active_producers`, `cancelled_stops` exist, all parse as u64; compute `partial_received = receipt.snapshot.get("samples_received").checked_sub(before_partial.get("samples_received")).expect("monotonic samples_received")`. Assert `1 <= partial_received < 64`; completed unchanged, both active zero. This delta is a separate producer/consumer observation at quiescence, not the same adapter counter. `samples_received` increments in the domain receiver before mapping; for these known valid 2-byte frames every Sample fits the fixed ceiling and no mapper error is expected. Because the adapter synchronously maps and returns each received valid sample without await, the delta must equal the terminal adapter sample count. If source inspection or runtime observation contradicts this exact equivalence, M19 HARD STOP affected oracle; do not silently remove the independent delta assertion.
5. Select captured lines for exact `"73".repeat(16)` request ID using existing parser. Require exactly two events for this ID (one admission, one terminal), one admission `message="internal control call"`, `method="ProbeTransport"`, `role="1"`, `outcome="streaming"`; one terminal `message="probe stream terminated"`, `method="ProbeTransport"`, `role="1"`, `outcome` either literal `"dropped"` or `"error"` (both preauthorized in F1), never `"eof"`. Parse mandatory `samples` and `payload_bytes` by `trace_field(...).expect(...).parse::<u64>().expect(...)`, no `unwrap_or(0)` or default. Assert `1 <= samples && samples < 64`, `samples == partial_received`, `payload_bytes == samples.checked_mul(2).expect(...)` and `payload_bytes >= 2 && payload_bytes < 128`. Check exact verified role for terminal, not merely admission. No exact fixed number of samples beyond first is required; scheduling and HTTP/2 prefetch may legitimately affect it. A `samples=0,payload=0` result now fails. On the complete `0x72` terminal also assert `method="ProbeTransport"`, `role="1"`, samples=2,payload_bytes=6, `outcome="eof"`, as required. Preserve no per-frame events and existing field allowlist checks; all required fields must occur exactly once (see next paragraph).

For each captured admission/terminal line belonging to these three known IDs, require exact expected field set (including collector's `target`) with no duplicate keys and exact role and method. Existing allowlist is necessary but not sufficient to prove presence; compare sorted field-name vector against sorted prescribed literal allowed set (no dedup before comparison), or check each expected key occurs once and total length equals expected count. Do not replace existing negative checks. No change to parser or collector is authorized unless required by a precise M04 mechanical adaptation to existing valid strings; unexpected malformed capture with approved fields is M19, not permission to create a new format. This test verifies the actual event emitted by the library, not a string assembled from expected counters. Never assert expected logging using the production formatter as oracle.

**Independent discriminators:** The uncorrected F1 adapter would report a nonzero sample count and zero payload on interruption. The positive first-sample read makes the defect observable, irrespective of prefetch. The exact quiescent domain-receiver delta additionally rejects wrong sample totals. Reading only Start is not an acceptable substitute. The prefix is not a successful complete transcript; do not call the reader after intentionally dropping it.

### 7.3 F2-L02 — generated private-key material checks (no disclosure)

Within the same F1-N05 test, use the already bound `let leaf = pki.client("coordinator");`. Replace the single certificate line extraction and unused `let _ = leaf;` with checks of actual certificate and **private-key** PEM bodies. Use `leaf.cert_pem()` and `leaf.key_pem()` (existing fixture methods). Also check server leaf key/certificate from `pki.server` if these existing fixture accessors are available exactly as inspected, because the server holds its own private key; this is a fixture check only, not a new PKI setup. Do not log or commit any PEM, key/cert body, fingerprint, DER, raw status or raw trace. No new crypto/parser dependency. The following is the exact test-local algorithm (use a small private helper next to F1-N05, or an inline closure shared between the four inputs):

```rust,ignore
fn f2_assert_pem_body_absent(stderr: &str, pem: &[u8], kind: &'static str) {
    let text = std::str::from_utf8(pem).expect("fixture PEM must be UTF-8");
    let lines: Vec<&str> = text.lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with("-----"))
        .collect();
    assert!(!lines.is_empty(), "F2-L02 missing {kind} fixture body");
    assert!(lines.iter().any(|line| line.len() >= 32),
        "F2-L02 missing substantive {kind} fixture body");
    for line in lines.iter().copied().filter(|line| line.len() >= 32) {
        assert!(!stderr.contains(line),
            "F2-L02 {kind} fixture material leaked into capture");
    }
    let joined = lines.concat();
    assert!(!joined.is_empty() && !stderr.contains(&joined),
        "F2-L02 contiguous {kind} fixture material leaked into capture");
}
```

Check both meaningful wrapped body lines and contiguous concatenation, so leakage without armor or newlines is detected. Do not search tiny final padding fragments (false positives); full concatenation and each >=32-char line remain mandatory. Use fixed labels `"client certificate"`, `"client private key"`, `"server certificate"`, `"server private key"`; never pass secret string as assertion message or compare with `assert_eq!` that prints body on failure. `kind` is a literal label, not caller input. Existing `pki.server` is public `LeafFiles` with cert/key getters; if source differs, M01/M19 rather than inventing fixture files. Preserve existing forbidden `SECRET_MARKER`, `PRIVATE KEY`, `BEGIN CERTIFICATE`, fingerprint hex, operator principal `coordinator`, spoofed values, fixed status text checks and no overflow. Include server fingerprint in forbidden checks as an existing fixture, never print the actual value on failure. Use only existing runtime-generated test PKI and existing bounded captured stderr. Ensure tests do not print raw capture on new failure. Raw captures are transient test artifacts, not committed or copied into final reports. For evidence record assertion PASS and counts, not actual secrets. If a genuine leak occurs, M09 HARD STOP affected logging path; do not redact the test capture to make it green. Existing historical external logs remain governed by their original secure evidence policy.

### 7.4 Mandatory trace/PID test execution

F2-L01 and F2-L02 run in existing F1-N05 **one actual child** with the complete and partial probes and captured terminal events. F2-N01 runs in existing F1-N01 actual stalled consumer scenario. Keep existing process watchdogs, proof of distinct PID, typed receipts, read and shutdown bounds. No full local process suite as a separate routine focused command. Exact selected tests in §9.3; final package coverage includes the full existing process suite once. No disabling tests, `#[ignore]` additions, or relaxed assertion on absent fields. The only ignored parent registration is the existing child entry invoked by actual test parents.

## 8. Mandatory pre-implementation counterexamples and acceptance inventory

Before the first production edit, prepare the F2 inventory below in the external evidence directory. This is a correctness gate, **not a request for approval**. Review the actual START code and confirm each counterexample's path to its observable result; execute the narrow expected-red S01 reproduction from §4.4. The agent must not choose other designs or expand the plan based on its own preferences.

| Inventory row | New/changed test registration | Rejected wrong implementation | Required evidence |
|---|---|---|---|
| S01 | New mapper unit | Counts only from End; wrong byte width | Exact mapped events and per-poll literal pairs |
| S02 | New mapper unit | Partial byte total zero/reset after error | Prefix `(2,8)`; correlated Cancelled; witness drop; fusion |
| S03 | New mapper unit | Counts queued but not returned sample; source leak on outer drop | Prefix `(1,3)` before outer drop, witness one after drop |
| S04 | New mapper unit | End overwrites actual byte count | Returned End claims 99; counters stay `(1,3)` |
| S05 | New mapper unit | Start/EOF without samples changes totals | `(0,0)` on three zero-sample subcases |
| S06 | New mapper unit | Accounts rejected oversize frame | Internal, exact ID, unchanged `(1,3)`, witness/fusion |
| S07 | New mapper unit | Wrap/saturate/partially commit pair | Two exact injected overflow subcases, unchanged pair, Internal, witness/fusion |
| C01 | New reader unit | Synthesizes successful End in terminal state | Both private states exercised with a valid frame; normal public fusion remains |
| N01 | Existing F1-N01, strengthened | Tautological PID comparison | Saved spawned PID compared with actual receipt |
| L01 | Existing F1-N05, strengthened | Zero-sample interruption hides bug; wrong role/byte count | Positive first sample; independent snapshot delta; exact trace field/count/outcome |
| L02 | Existing F1-N05, strengthened | Secret key body leaks without PEM labels | Actual generated key/cert material tested, not printed; collector presence and overflow proof |
| RG01 | Existing F1-S10, F1-C01..C25, existing N01–N19 and all other D01/F1 package tests | Regression in already accepted behavior | Final affected-package execution on TESTED_F2 |

Expected registration after these precise additions: +7 library mapper tests and +1 library client test; no new process or contract test registrations. If START still has 125 library, 17 contract, 33 process registrations, expected final inventory is **133 library + 17 contract + 33 process = 183 registered; 182 executed; one ignored `d01_child_server` parent entry**. Treat these as predicted counts, not results. Read actual libtest lists, compare names not just totals, record the final observed count. If baseline registration differs from F1 receipts or a prescribed test name is missing, M02/M03/M19 before acceptance; no inventing counts or silently dropping required cases. Tests can be written in stages but all rows must be present and non-vacuous before terminal verification. F1 case names are frozen except strengthened existing tests retain their exact names. Test-only fixtures do not alter public APIs.

Adversarial self-review before freeze: examine the counter update order, terminal match exhaustiveness, typed errors, drop guard lifetime, actual first sample and quiescent barriers, exact trace field presence, actual PKI body use, PID source/receipt comparison. For each row write one sentence naming the plausible bad implementation and why the exact assertion would fail. If any oracle could pass without the required event or state, repair the test narrowly per M03/M06 and rerun that row. If an unknown invariant conflict is found, STOP affected work via M19, never modify the goal. Preserve the distinction among test registered, test executed, test passed in required topology.

## 9. Ordered execution and verification schedule

### 9.1 P0 — FIRST ACTION: synchronize and admit exact identities

From the existing Quervant checkout, record the repository root and remote identity without exposing credential-bearing URLs. Do not reset, stash, amend existing commits or clean someone else's files. Use commands equivalent to the following; stop on a nonzero prerequisite except an explicitly handled case. Preserve `BASE`, `START`, `TESTED_F1`, `TESTED_F2`, `FINAL_F2` as full commit IDs. Record tree IDs using `git rev-parse "$REF^{tree}"`.

```bash
set -euo pipefail
cd "$(git rev-parse --show-toplevel)"
git status --porcelain=v1 --untracked-files=all
# If nonempty: M01 global STOP; do not overwrite/stash/delete existing work.
git fetch origin main dev/distributed-d01-service-rpc
# Existing local branch: switch to it. If absent only: create its tracking checkout.
git switch dev/distributed-d01-service-rpc
# If absent: git switch --track origin/dev/distributed-d01-service-rpc
# Before fast-forward: prove local HEAD is an ancestor of remote head.
git merge-base --is-ancestor HEAD origin/dev/distributed-d01-service-rpc
git merge --ff-only origin/dev/distributed-d01-service-rpc
START=$(git rev-parse HEAD)
BASE=$(git rev-parse origin/main)
TESTED_F1=342c2f229e3501c5597e5d32bc602a9e7bec5ceb
# Verify no dirty state, remote head identity, base ancestry and PR identity.
git status --porcelain=v1 --untracked-files=all
git merge-base --is-ancestor "$BASE" "$START"
git merge-base --is-ancestor "$TESTED_F1" "$START"
gh pr view 148 --repo yduchesne/quervant \
  --json number,state,isDraft,baseRefName,baseRefOid,headRefName,headRefOid,url
# If gh cannot access PR: authenticated read-only GitHub API is permitted; M01/M11.
git diff --name-status --no-renames "$TESTED_F1" "$START" --
```

Assert all identities match §1.1, PR open, unmerged, existing branch and base main. At the time of plan authoring PR is non-draft; do not change its state. M02 alone permits a later **evidence-only** head under exact preconditions; do not blindly use stale hardcoded commit IDs. A new executable commit, changed main/base, competing edits, merged/closed PR or uncertain ownership is M01/M19. No rebasing in this fixup. If `git switch` fails for reasons other than branch absent, do not guess a different checkout. Do not create another PR or working branch. Verify START from actual remote via `git ls-remote origin refs/heads/dev/distributed-d01-service-rpc` and compare with PR head. If no access to establish source identity, global STOP; if only hosted logs unavailable after identity established, M11 isolated blocker.

Set `EVIDENCE` to a unique absolute directory **outside** the repository (e.g. `mktemp -d "${TMPDIR:-/tmp}/quervant-d01-f2.XXXXXXXX"`); record its path and ownership, use it for logs, candidate identities, classifier fixture and coverage exports. Do not remove any other directory. Ensure sufficient disk space, loopback permitted, no stale owned child, actual toolchain and coverage tools available. If disk exhaustion threatens required tests, clean only your own proven disposable build/artifact path with authorization in M12; never use broad repo clean or delete existing evidence. No cleanup merely to satisfy an invented percentage threshold. Record exact rustc/cargo/rustup and policy check; `rust-toolchain.toml` pins only 1.98.1. If toolchain missing, use existing documented install command `rustup toolchain install 1.98.1 --profile minimal --component rustfmt,clippy,llvm-tools-preview` (M12), no default change, no older/floating compiler. Verify exact resolved `tonic`, `tokio`, `prost`, `tracing` and dev fixture identities by `cargo metadata --locked --format-version 1`/existing lock; F1 source evidence and byte-identical dependencies establish previously accepted APIs. F2 adds no new framework API. Reuse existing Rust helpers and `--locked`; no Cargo solver changes. If a required external framework semantic differs, M19; do not solve it by adding dependencies or modifying F1 mechanisms.

Read current governing `AGENTS.md`, `docs/DETAILED_PR_PLAN_AUTHORING_GUIDE.md` (especially §§3A–3G, 17–20, 27, 37–38), `docs/TESTING.md`, `docs/QA_EXECUTION_POLICY.md`, `docs/RUST_TOOLCHAIN.md`, actual `.github/workflows/ci.yml`, `tests/qa/classify.py`, `tests/qa/check_coverage.py`, original D01 plan and F1 plan/receipts. The authoritative current policy is PRE-D01-QA, not obsolete pre-QA local workspace requirements. Verify no relevant baseline drift. Reinspect actual three source files, original F1 test helpers, `Snapshot::keys`/receipt parsing, trace collector and generated PKI fixture methods, and real `service::probe::ProbeStream` sample-received counter placement. Record specific source anchors and actual observations (not broad speculative architecture). F1 plan and tests demonstrate pinned Tonic streaming, server TLS acceptor and shutdown framework behavior; those areas are unchanged. No additional new source research or baseline workload is required unless a concrete P0 mismatch. Record standalone core dependency graph baselines before edits, using exactly commands in Q2-01 for both modes; record `quervant-distributed` graph and actual crate features (no declared feature regime in F1). Record baseline changed-file inventory and F1 package registered test names from actual source/previous verified inventory; compile-only list if necessary. No baseline full coverage run.

Read [F1 CI run](https://github.com/yduchesne/quervant/actions/runs/47466135648) once and capture latest status and known 429 failure classification. Do not rerun or cancel it. If it subsequently succeeds through someone else's retry, record actual run/attempt but not F2 acceptance. Preserve existing failed log/receipt. If no access, M11. Routine preflight success goes directly to P1.

### 9.2 P1 — correctness gate before production edits

Complete §8 inventory and exact P0 checks. Record `f2-pre-implementation.md` externally (summarize in the prescribed committed `preflight.md` later) with affected symbols, invariants, independent oracles, predicted baseline failure and all potential contradictions. The only required baseline execution is the targeted red S01 test on original production branch plus the uncommitted new test; record exact working-tree diff/identity and expected failure. If isolated compile issue prevents this red demonstration, fix only test construction with M03; if no meaningful red demonstration possible because source changed or oracle inconsistent, M02/M19. Do not count an expected-red run as accepted final evidence. Do not freeze while known mandatory rows are missing.

### 9.3 P2–P5 — implementation and focused verification

Use the following order. Where the build target directory is configurable, keep the same owned target for incremental checks; terminal coverage profiles must be fresh and candidate-specific. Every command must run from repository root with exact pin and `--locked`. Capture exit status, selected test names/counts and source/working-tree identity; a filter matching zero tests is failure (M03). No duplicate ordinary full-suite execution.

| Stage | Work | Focused checks after corresponding edits | Prerequisite / disposition |
|---|---|---|---|
| P2 | §§4.1–4.3, all seven mapper tests | `cargo test --locked -p quervant-distributed --lib f2_s` (7 tests); `cargo test --locked -p quervant-distributed --lib f1_s10_frame_stream_fuses_and_drops_the_source_on_terminal` (1) | P1 complete. Counterexample on uncorrected source documented. All eight selected tests pass before P5; if blocked, safe P3/P4 continue without claiming P2 accepted. |
| P3 | §5 only, terminal arm and C01 | `cargo test --locked -p quervant-distributed --lib f2_c01_impossible_terminal_advance_is_never_success` (1); `cargo test --locked -p quervant-distributed --lib f1_c` (25, names as registered at START) | Exact typed errors and terminal fusion verified; no full lib sweep. If actual F1 filter includes other pre-existing matches, record names and require the 25 cases, not a false exact total. |
| P4a | §6 PID correction | `cargo test --locked -p quervant-distributed --test rpc_process f1_n01_stalled_flow_control_shutdown_is_bounded_and_typed -- --exact --test-threads=1` (1 real parent + child) | No other process tests at this checkpoint. |
| P4b | §7 real trace oracle | `cargo test --locked -p quervant-distributed --test rpc_process f1_n05_production_trace_events_are_exact_and_secret_free -- --exact --test-threads=1` (1 real parent + child) | P2 corrected accounting required for success. Must actually observe positive partial sample, exact aggregates and real traces. |
| P5 | Format affected files, review complete inventory and exact production delta | `cargo fmt --all -- --check` after formatting (format command may use `cargo fmt -p quervant-distributed`; reject any outside allowlist diff). Use focused checks only for any post-edit affected row. | All new code/test assertions present; no terminal sweep yet. Apply §9.4 readiness. |

Do not blindly rerun every test after editing a comment, or run `cargo test --workspace`, `cargo test -p quervant-distributed` (without filter) between edits. A focused test family intentionally executes known related cases; the terminal coverage run later is the single comprehensive package acceptance. If a production change occurs after a focused result, rerun only impacted focused rows before freeze. Format-only changes that change executable source identity before freeze are part of that candidate; do not assert previously tested SHA. For failed tests preserve first failure and classify per §10; repair only preauthorized narrow errors. If exact timing-sensitive process case fails, M08 permits at most one identical targeted diagnostic rerun only after documenting environmental evidence; no repeated retry until green. Mandatory failed behavior is not waived by an eventual passing unrelated test.

### 9.4 P5 readiness predicate — all true before terminal campaign

A candidate is ready for comprehensive affected-package verification only when:

1. All F2-S01..S07, C01, N01, L01/L02 bodies and exact assertions exist, all eight newly registered library tests present; historical F1 cases retained. No outstanding required implementation/test row or open dependent architectural decision. P1 red reproduction and source audit complete.
2. P2/P3/P4 focused tests actually executed and passed with nonzero selection at final relevant executable inputs. Exact real process identities, positive partial sample and trace capture evidence recorded. No known failing required oracle, no weakened test.
3. Source, tests, documentation clarification if any, and all build/manifest/lock inputs stable and committed to one immutable `TESTED_F2`; allowlist and protected path proofs satisfied. No uncommitted input. Record commit and tree. Commit only allowed files, with ordinary non-force commit; do not push partial candidates. Do not add evidence Markdown requiring post-test claims to the source freeze if not yet known.
4. Rust 1.98.1, `cargo llvm-cov`, policy scripts, actual loopback/mTLS/PKI and sufficient owned build/profile storage ready. No required environment blocker for local acceptance. Default/all-features equivalent for this changed crate, as verified from actual manifest/graph. Existing F1 evidence retained and source/paths compared.

If false, continue implementation/focused diagnosis under §0 and matrix. Do not run expensive final QA just to record progress. If genuinely blocked, record incomplete status; do not mark rows pass. A routine successful readiness checkpoint grants automatic continuation into Q2. No human reconfirmation.

### 9.5 P6 — terminal local QA (one frozen affected-package execution)

Use `TESTED_F2=$(git rev-parse HEAD)` after freeze, capture full tree and clean status. Use unique fresh coverage profiles/owned target for this candidate; if retaining compilation caches, never reuse old profile data or other candidate's instrumented execution. Verify actual `LLVM_PROFILE_FILE` inheritance with distinct child paths using existing coverage harness. Do not change profiler config or normal file exclusions. Tests must actually execute, including instrumented subprocesses; no compile-only substitute. Run exact commands and save stdout/stderr, exit code, start/end UTC, cwd, argv, source and tree. With `tee`, use `set -o pipefail` and preserve actual command exit (`PIPESTATUS[0]`); a log file is not itself a pass. Run independent safe gates even if an isolated failure requires deferred diagnosis; final acceptance needs all mandatory gates.

**Q2-01 — scope/toolchain/dependency freeze (terminal cheap; preflight portions also run at P0):**

```bash
rustc --version
cargo --version
rustup show active-toolchain
python3 tests/toolchain/check_policy.py
cargo metadata --locked --no-deps --format-version 1 > "$EVIDENCE/f2-metadata.json"
git diff --check "$BASE" "$TESTED_F2" --
git diff --check "$START" "$TESTED_F2" --
git diff --name-status --no-renames "$START" "$TESTED_F2" --
git diff --exit-code "$START" "$TESTED_F2" -- Cargo.lock Cargo.toml \
  crates/quervant-distributed/Cargo.toml crates/quervant-distributed/build.rs \
  crates/quervant-distributed/proto crates/quervant-distributed/src/service \
  crates/quervant-distributed/src/rpc/codec.rs crates/quervant-distributed/src/rpc/tls.rs \
  crates/quervant-distributed/src/rpc/incoming.rs crates/quervant-distributed/src/rpc/mod.rs \
  crates/quervant-distributed/src/rpc/wire.rs crates/quervant-distributed/src/lib.rs \
  crates/quervant-distributed/tests/rpc crates/quervant-distributed/tests/rpc_contract.rs \
  docs/pr-artifacts/d01-service-rpc/f1
git diff --exit-code "$BASE" "$TESTED_F2" -- crates/quervant-core crates/quervant-objectstore \
  Cargo.toml .cargo rust-toolchain.toml install.sh .github tests/qa tests/toolchain benchmarks
cargo tree --locked -p quervant-core --edges normal,build > "$EVIDENCE/f2-core-default.txt"
cargo tree --locked -p quervant-core --all-features --edges normal,build > "$EVIDENCE/f2-core-all.txt"
cargo tree --locked -p quervant-distributed --edges normal,build > "$EVIDENCE/f2-distributed.txt"
cargo tree --locked -p quervant-distributed -e features > "$EVIDENCE/f2-distributed-features.txt"
# Compare each graph to its P0 receipt using diff -u; all must be unchanged.
# Independently validate complete changed-path inventory and content diff against §2.
```

`BASE..TESTED_F2` includes the original D01 lock delta and authorized D01/F1 changes. Do not mistake this for a new lock edit. The exact lock/manifests/feature identity comparison must be `START..TESTED_F2`. All original shared-package identities/versions/checksums remain as qualified in D01; no new audit/update needed for unchanged dependencies. Record original two RustSec maintenance findings and no new affected API usage. Verify every original F1 receipt unchanged. Check full F2 diff for no production edits outside exact locations even in allowed files. Byte-identical unaffected path/graph evidence plus hosted broad tests are sufficient, no extra local core/objectstore tests.

**Q2-02 — formatting, lint, documentation (terminal):**

```bash
cargo fmt --all -- --check
cargo clippy --locked -p quervant-distributed --all-targets --all-features -- -D warnings
RUSTDOCFLAGS='-D warnings' cargo doc --locked -p quervant-distributed --all-features --no-deps
```

Zero new lint allowances or warnings. Docs check includes changed Rust doc/API behavior; no new API or special docs exemptions. Do not run broad workspace Clippy/doc locally. No default duplicate for the no-feature Distributed crate; if verification reveals distinct regimes, M19 (not authority to invent new regime). Hosted workspace retains both distinct core/objectstore regimes as policy requires.

**Q2-03 — complete affected-package tests and coverage (terminal, single execution):**

```bash
cargo llvm-cov --locked -p quervant-distributed --all-targets --all-features \
  --no-cfg-coverage --fail-under-lines 85
cargo llvm-cov report --workspace --locked --json --summary-only \
  --output-path "$EVIDENCE/f2-coverage-summary.json"
python3 tests/qa/check_coverage.py --root "$PWD" \
  --report "$EVIDENCE/f2-coverage-summary.json" --package quervant-distributed
cargo llvm-cov report --workspace --locked --json \
  --output-path "$EVIDENCE/f2-coverage-lines.json"
```

The report-only commands read the same profiles; no test rerun, no build-only `--all-features` flag on report. The coverage execution replaces ordinary equivalent complete `cargo test` per QA policy. Require >=85% Distributed line coverage and actual all-target test results. Do not lower floor, add coverage exclusion, average per-file percentages, fake child profiles or count ignored child parent as skipped integration. Check actual names/counts against §8 and original F1 inventory. Every original real N scenario plus corrected F1-N01/N05 must run, including their actual `d01_child_server` child. Validate report lists all instrumentable Distributed production source modules and changed lines including aggregate branches and impossible-state arm, plus real server/incoming rows; inspect uncovered changed behavior. In original F1 coverage receipts the reported line denominator includes instrumentable files under `src/`, including inline unit code; use the current authoritative script and report, do not alter exclusions or claim an incomparable metric. Do not require an arbitrary higher percentage than 85%; a new missing mandatory semantic case is still failure regardless of percentage. Record exact final measured numerator/denominator/percent and file rows. If test harness or child profiles prove incomplete, M13/M19; do not substitute an ordinary suite for valid coverage. A targeted ordinary boundary run can supplement missing topology evidence under M13 but does not waive mandatory instrumented package qualification.

**Q2-04 — correctness and evidence audit (terminal, no new suite):** reconcile every S/C/L/N/RG row with actual named execution receipt on TESTED_F2, observed literal counts/partial delta/typed errors/drop witnesses/trace and process identity. Verify no source/test/proto/manifest/lock/CI input drift after freeze, all commands on exact candidate. Mark implementation and correctness separately. Review source assertions, not just coverage percentage. Verify the narrow optional doc accurately describes adapter emission not acknowledgement. Keep original F1 evidence and record supersession of deficient partial count/trace and PID assertions. Any mandatory row not run or failed → NOT RUN/FAIL/BLOCKED, not PASS. No tests outside selected package locally.

**Q2-05 — cheap whole-PR routing proof and docs validation (terminal before push):** use the actual Git objects for the full `BASE..TESTED_F2` PR delta. Reuse unchanged classifier, actual GitHub merge event schema as verified from F1, and a local detached fixture worktree outside repo. Use `git commit-tree` with candidate tree and ordered parents, only if BASE is ancestor, no push of synthetic commit. If BASE ancestry no longer true, M01/M19 STOP. Example commands (actual script path from fixture worktree, not different checkout):

```bash
TREE=$(git rev-parse "$TESTED_F2^{tree}")
FIXTURE_MERGE_SHA=$(git -c commit.gpgsign=false \
  -c user.name='D01 F2 QA' -c user.email='qa@example.invalid' \
  commit-tree "$TREE" -p "$BASE" -p "$TESTED_F2" -m 'D01 F2 scope fixture')
MERGE_WT="$EVIDENCE/merge-fixture"
git worktree add --detach "$MERGE_WT" "$FIXTURE_MERGE_SHA"
python3 - "$BASE" "$TESTED_F2" "$EVIDENCE/f2-event.json" <<'PY'
import json, sys
base, head, path = sys.argv[1:]
with open(path, 'w', encoding='utf-8') as f:
    json.dump({'pull_request': {'base': {'ref': 'main', 'sha': base},
                                 'head': {'sha': head}}}, f)
PY
python3 "$MERGE_WT/tests/qa/classify.py" --root "$MERGE_WT" \
  --event-name pull_request --event-path "$EVIDENCE/f2-event.json" \
  --expected-head "$FIXTURE_MERGE_SHA" --github-output "$EVIDENCE/f2-scope.out"
# Record classifier stdout, exit, reason, whole delta, exact fixture parents and tree.
git worktree remove "$MERGE_WT"
```

Check actual classifier event schema from START: if additional required keys exist, add only those grounded keys under M14; do not use merge SHA as event head, don't fabricate/reforge scope. Expected `FULL`/`LOCK_UNPROVEN`, because the original D01 lock addition activates edges in existing packages; even though F2 itself does not alter lock, whole PR still contains it. Legitimate conservative FULL accepted, not a product failure. RPC only if actual whole-PR strict proof admits it (unexpected for unchanged baseline, investigate source/fixture per matrix); DOCS/BENCHMARK cannot be accepted for this PR. Selector nonzero or mandatory workspace omitted is failure, not a license to manually route. Preserve required aggregator. Manually check any newly added relative Markdown links/anchors; classifier checks diff whitespace/docs links. Do not rerun whole QA Python suite locally (unchanged, hosted scope owns it). Re-run this cheap identity fixture on FINAL_F2 after evidence-only additions, not Q2-03. Do not push synthetic fixture or edit workflow/classifier.

### 9.6 Gate ownership, invalidation and result rules

| Gate/group | Class / owner | Readiness and exact invocation | Invalidation / next action |
|---|---|---|---|
| P0/P1 | baseline / local | Synchronize, source/identity/policy/feature/graph proof, one targeted expected-red S01 | Source/identity change → re-admit. Red log demonstrates defect, not failed final candidate. |
| P2–P4 | incremental / local | Named tests in §9.3; real child for N01/N05; no other local real services | Changed implementation or test → rerun only relevant focused checks before final. Failure M03/M06/M08/M19. |
| Q2-01/02 | terminal / local affected scope | Stable committed TESTED_F2, §9.4; commands above | Any invalidating edit requires new frozen candidate and affected checks. Frozen path/lock change → STOP. |
| Q2-03/04 | terminal / local affected package | Same complete stable candidate and ready loopback/coverage; one instrumented all-target all-feature test + reports, audit | Source/test/build/feature changes invalidate F2 package qualification; correct only authorized and rerun on new candidate. No redundant ordinary complete run. Evidence-only Markdown outside executable inputs preserves local qualification with diff proof. |
| Q2-05 | terminal / cheap routing/docs | Exact whole-PR synthetic merge identity, unchanged actual classifier | New final evidence head → rerun just cheap proof. Nonzero/unsafe omission blocks. |
| H2-01..03 | terminal / hosted canonical broad | Push final existing branch after local acceptance or explicitly incomplete delivery per matrix; actual PR CI | New executable head/base requires current qualification. Selected failed/skipped/missing cannot pass. Record environment failure; only prescribed failed-job retry. |
| RustFS/storage/query/bench work | local N/A; hosted selected only | No changed local paths or service requiring it. FULL may select broad hosted regressions. | No local duplicate. No performance claim. |

`PASS` requires actually executed mandatory command/assertion with correct candidate, topology, nonzero selection and expected outcome. `FAIL` means executed and unsatisfied. `BLOCKED` means indispensable dependency/decision unavailable. `NOT RUN` means unexecuted. `N/A` only for expressly non-applicable scope, not missing required test. Do not hide the failed attempt or label a regression flaky because rerun succeeded. Local acceptance ≠ hosted qualification ≠ independent reviewer acceptance ≠ merge/release. If an evidence-only follow-up touches a file used by an executable boundary (not expected), it is **not** evidence-only; M19, no reuse. If a source or test failure requires a correction, return to focused stage, freeze new TESTED_F2, rerun affected terminal checks under current policy. A test-only edit can invalidate the affected-package coverage run too. No repeated terminal runs on partial candidates and no waiving required gates to save time.

## 10. Binding exception-handling decision matrix

Apply the most restrictive matching rule **before** acting. Each AUTO-RESOLVE row authorizes only the precise response under its observable trigger. DEFER AND CONTINUE marks dependent work/gate BLOCKED and continues all independent safe work; no dependent design or acceptance assumption. HARD STOP affects the specified work immediately; global only when stated or safety cannot be isolated. Unknown/unmatched condition is M19, not a broad AUTO-RESOLVE. Record trigger, exact source/command/error evidence, rule, action, prohibited alternative avoided, impacted rows and actual verification. Request maintainer decision only if needed for dependent work; do not stop for routine progress. Do not conceal first failures.

Use repository guide §3C failure taxonomy: (1) introduced regression; (2) feature implementation defect; (3) deterministic pre-existing failure (requires narrow BASE reproduction or equivalent immutable evidence); (4) nondeterministic/flaky failure (requires evidence of nondeterminism, never merely a green retry); (5) environment/harness failure. A Maven HTTP 429 is evidenced acquisition failure, not an identified D01 regression or a reason to waive hosted gate. Do not call a failure "unrelated" without proof. An unresolved selected gate blocks acceptance even if implementation itself is correct.

| ID | Observable trigger / prerequisite | Category | Authorized response / fallback | Prohibited action | Evidence / affected gate / escalation owner |
|---|---|---|---|---|---|
| M01 | Dirty checkout, unknown remote ownership, HEAD divergence, PR closed/merged or wrong target/head branch, BASE differs from §1.1 or no longer ancestor; remote identity cannot be verified | HARD STOP global | Record actual status, refs, ancestry and smallest owner decision. Do not edit. | Reset, force, stash others' work, rebase, switch to a guessed branch, create another PR, start from stale local source | P0; maintainer |
| M02 | Remote START advanced from inspected head **only** by Markdown under own D01 F1/F2 evidence directory, all executable/doc contract inputs byte-identical, BASE unchanged, ancestor proof, existing PR same and no conflicting ownership | AUTO-RESOLVE exact continuation | Fast-forward only; record actual START/tree, full evidence-only diff and unchanged TESTED_F1 executable inputs; preserve added evidence; if any source/test/contract differs use M01/M19 | Ignore new commits, overwrite evidence, force or treat source change as docs | P0/Q2-01; maintainer if nonqualifying |
| M03 | Prescribed test construction/import/helper spelling fails to compile, or filter selected zero due exact symbol/argument typo; expected-red test fails on unrelated assertion before reaching defect | AUTO-RESOLVE | Fix only test-local construction/selection/import; verify actual symbol and nonzero count; ensure independent oracle exact. Re-run that test. If corrected red still cannot reproduce confirmed defect, M19 | Alter production design or oracle to match wrong behavior; report zero-test pass; weaken/remove required test | P1–P5; reviewer if unresolved |
| M04 | Pinned Rust/StreamExt/type inference needs mechanically equivalent spelling of exact prescribed expression or fixture helper; no API or semantic difference | AUTO-RESOLVE | Local type annotation/import/borrowing/equivalent checked-add syntax only, grounded in actual code; preserve order, fixed status, pair atomicity, ownership. Show focused pass. | New abstraction, dependencies, unsafe, unchecked/saturating arithmetic, changing semantics or source outside allowlist | S/C/L, Q2-02; architecture owner if not equivalent |
| M05 | F2 counter overflow or oversize branch occurs in specified private seam with injected impossible state | AUTO-RESOLVE prescribed behavior | Assert exact correlated Internal, unchanged pair, immediate source drop/fusion; normal production bounds unchanged | Panic, wrapping/saturating, count rejected bytes, weaken test, add production hook | S06/S07; correctness reviewer |
| M06 | Focused assertion fails due a known defect in F2 implementation within specified branch or exact wrong test expectation relative to literal plan | AUTO-RESOLVE narrow | Preserve first failure; correct only implementation to prescribed behavior or a clearly erroneous fixture to literal plan. Re-run affected rows. If candidate frozen, new commit and required affected terminal rerun after readiness. | Reinterpret contract, remove cases, weaken expectation, broad refactor, unlisted production edits | P2–P6/Q2; reviewer if not exactly covered |
| M07 | Captured actual partial probe has more than one sample due prefetch, but positive sample, `<64`, exact independent counter delta, `payload=2*samples` and required role/outcome all hold | AUTO-RESOLVE expected scheduling variation | Accept actual count; record sanitized values; keep all invariant assertions. | Require arbitrary exact count one, adjust windows/timeouts, accept zero or inconsistent count, fake snapshot | L01; no escalation |
| M08 | Required real-process scenario misses a timing boundary (host load, watchdog, cancellation), with specific evidence of environment/harness interference; no proven logic defect | DEFER AND CONTINUE with one authorized diagnostic | Preserve original failure; inspect actual fixture/counters/prerequisites. May run **that exact parent test once** with identical parameters after confirming host ready; record both. If persistent or not proven environment, STOP affected row M19. Resolve known narrow bug only M06. | Increase deadline/interval/windows, remove positive sample or quiescence check, switch to fake child, repeated retry-until-green, classify flaky without evidence | N01/L01, Q2-03; local operator/reviewer |
| M09 | Actual tracing contains key/cert/principal/marker, unexpected field leak, capture overflow/truncation, or production events missing | HARD STOP affected tracing acceptance | Preserve sanitized counts, field names and fixed error category; secure raw material outside repo. If issue is solely the prescribed aggregate correction already authorized, M06; otherwise request review. Continue independent client/PID work. | Redact or filter test capture, print secrets, add logging framework, loosen checks or collector bound | L01/L02; security/architecture reviewer |
| M10 | Snapshot/trace counters or typed receipt lack mandatory field; trace sample count disagrees with quiescent receiver delta; terminal role or EOF outcome contradicts plan | HARD STOP affected correctness row unless exact known F2 aggregate error M06 | Inspect actual placement, event/counter observation and status; report discrepancy with safe evidence, no new oracle. If known F2 defect correct per M06; if semantics differ, request decision M19. | Default missing counter to zero, loosen exact independent oracle, alter harness/collector or production semantics beyond allowlist | L01/N01; architecture reviewer |
| M11 | PR identity already verified, but hosted CI logs/status or push credentials unavailable | DEFER AND CONTINUE | Complete local prescribed work/receipts, report precise external blocker, status CI pending/blocked; do not claim pushed or hosted PASS without proof. If identity itself uncertain, M01 global. | Invent CI result, duplicate PR, credential/settings changes, force push, abandon local work | P0/P7/H2; maintainer/CI owner |
| M12 | Pinned toolchain/coverage tool/loopback/storage unavailable; source identity otherwise verified | DEFER AND CONTINUE; HARD STOP if essential build cannot execute | Use documented exact 1.98.1 rustup component setup and locked dependency acquisition; clean only own proven disposable build output if necessary, preserve logs. Record exact attempt and continue independent source/docs/test design. No acceptance if gate blocked. | Alternate compiler, arbitrary tool installation, network bypass, delete shared data, fake coverage/real boundary | P0/Q2-03; local operator |
| M13 | Instrumented child profiles missing/colliding, production module missing coverage row, changed mandatory path uncovered or package below 85% | DEFER AND CONTINUE / HARD STOP if unresolved | Inspect actual profile path/child inheritance per already accepted F1 harness. Use fresh owned coverage output; add only missing behavior-focused assertions within allowed rows or correct candidate-specific harness invocation without editing protected files. A single specific ordinary real-process test may supplement topology evidence, but still require valid instrumented coverage. New freeze/rerun if source/test changed. | Exclusions, fabricate profiles, average percentages, replace coverage by ordinary test, edit protected harness, lower threshold, duplicate whole suites without cause | Q2-03/04; coverage owner |
| M14 | Synthetic merge event fixture fails solely because an exact required event field/ref/parent identity is missing/wrong, while actual classifier unchanged | AUTO-RESOLVE fixture only | Read classifier and F1 corrected fixture, correct actual BASE/HEAD/tree/ref fields and rerun cheap fixture; preserve failed and corrected receipts | Force scope, change classifier/CI, use API file list instead of actual Git delta, synthetic push | Q2-05; QA owner if genuine classifier defect |
| M15 | Whole-PR classifier yields FULL with actual LOCK_UNPROVEN or legitimate conservative reason and workspace selected; all scope inputs valid | AUTO-RESOLVE accept FULL | Record exact reason; hosted all selected jobs required. If a verified actual strict proof admits RPC instead, accept only actual policy-valid selection and record proof; otherwise unsafe omission M19. | Force RPC to save time, split PR, skip RustFS/adapter/Python selected hosted gates, run them locally merely because FULL | Q2-05/H2; QA owner for omission |
| M16 | **New FINAL_F2** canonical run finishes with only adapter failure from logged Maven Central HTTP 429 (same locked existing deps); required aggregator may fail as consequence; all other selected jobs success; no new source/base/head change | AUTO-RESOLVE one targeted hosted retry after preserving failure | Confirm final head and merge identity unchanged, wait for natural workflow completion in coding-agent environment; use `gh run rerun <F2_RUN_ID> --failed --repo yduchesne/quervant` **once**, which retries failed jobs and affected downstream jobs. Inspect actual attempt logs and `rust` aggregator; do not rerun successful suites. If permission unavailable, still 429, other failure, or retry cannot evaluate required aggregator, mark hosted BLOCKED/FAIL and escalate. **Never apply to superseded F1 run.** | Change Gradle/Lucene versions/repos/cache/CI scripts, arbitrary alternate dependency acquisition, full run retry, retry loop, waive selected adapter/aggregator | H2; CI/maintainer |
| M17 | The two pre-existing RustSec findings from D01 remain (`time 0.3.45`, `url 2.5.8`) with exact same lock and no new use of affected APIs | AUTO-RESOLVE preserve historical maintenance disposition | Verify unchanged manifests/lock, narrow code paths; report prior advisories as deferred owner maintenance, not a new audit claim. If new relevant exposure observed, M19. | `cargo update`, new dependency, security waiver or invented fresh audit | Q2-01; security/dependency maintainer |
| M18 | Evidence-only final Markdown commit after TESTED_F2, exact allowed paths and no change to executable inputs; or normal canonical CI still pending | AUTO-RESOLVE preserve evidence / DEFER hosted pending | Diff prove source/test/build/manifest/lock/CI byte-identical; repeat cheap Q2-05 only on FINAL_F2; observe actual hosted run. Record hosted details in existing PR comment/body append to avoid endless evidence push cycles. If running and coding environment cannot observe completion, report CI_PENDING without fabrication. | Repeat local coverage solely for docs, mark hosted pass pending, change draft/merge/release, status-commit loop, reuse stale CI for changed code | P7/H2; reviewer/CI owner |
| M19 | Any condition not matched exactly above, safety/contract contradiction, unforeseen external/framework behavior, new design choice, required file/dependency/policy change, scope or source drift, unresolvable mandatory gate | HARD STOP affected work (global if cannot isolate) | Preserve evidence, identify file/symbol, invariant, observed failure, affected row/gate, precise smallest decision needed. Continue independent safe authorized tasks only. For hosted failures not qualifying M16, classify under §3C; do not self-authorize unrelated changes or retries. | Improvise, widen scope, approve residual risk, bypass safety, waive mandatory acceptance, claim done/merge | All; human maintainer/architecture/QA owner as applicable |

A successful AUTO-RESOLVE action returns to the next unblocked prescribed step. Routine progress requires no confirmation. An isolated DEFER is not permission to abandon other tasks. An uncovered case cannot become a new matrix rule authored by the agent; request an amendment from maintainer for that affected decision.

## 11. Evidence closeout, hosted qualification and delivery

### 11.1 Exact evidence files (new F2 directory only)

Create `docs/pr-artifacts/d01-service-rpc/f2/` with the following Markdown files, after actual tests/results as appropriate. Preserve original F1/initial D01 artifacts byte-for-byte. No raw logs, coverage JSON, secrets, binaries, build outputs, profiles, certs, key files, generated Rust or actual raw traces committed. Keep safe raw command receipts/coverage outside repo; no raw secret in a report. Record `sha256sum` for retained logs and supplied plan. Commit normalized plan copy only if diff check requires removing trailing Markdown hard-break spaces; preserve original hash and normalized hash. No content redesign by agent.

| File | Required content |
|---|---|
| `DETAILED_FIXUP_PLAN.md` | This exact approved F2 plan; record supplied SHA256, any whitespace-only normalization |
| `preflight.md` | BASE/START/TESTED_F1, PR/remote/tree checks, policy/toolchain/graph/lock evidence, source anchors, P1 counterexample and invariant inventory, original F1 CI/429 status at inspection |
| `implementation-and-verification.md` | Exact F1-R01..R04 fixes, all new/changed symbols, narrow diff, implementation vs correctness status, source SHA/tree, actual tests and coverage, safe observed partial trace counts and PID comparison, residual risks |
| `test-traceability.md` | One row for every §8 case and RG01; explicit subcases S05/S07 and both C01 states; actual test symbol, topology, execution status, source SHA, observed literal values, receipt reference. F1 historical missing assertions superseded, not rewritten. |
| `commands.md` | Fenced TSV: gate, phase, source SHA/tree or explicit pre-freeze dirty-diff identity, start/end UTC, cwd, exact argv, topology, actual exit, PASS/FAIL/BLOCKED/NOT RUN/N/A, log path, log SHA256. Include expected-red reproduction and every failed/retried command. |
| `coverage-inventory.md` | Actual package numerator/denominator/percent and per-file rows from same-profile exports, changed-line/semantic coverage and child attribution, normal exclusions unchanged, names/counts, any residual uncovered changed behavior |
| `decisions.md` | Matrix rule ID, observed trigger/source proof, action, prohibited alternative avoided, verification, dependent gate and any open decision. Explicit failure classifications. |
| `ci-results.md` | Q2-05 exact fixture event/parents/tree/selector reason; historical F1 429 log reference; canonical F2 run/attempt status if known at commit, pending otherwise. Final hosted result may be recorded in PR comment/body after immutable final push (see §11.3). No fabricated run IDs. |
| `log-hashes.md` | SHA256 of retained safe command logs/coverage exports/plan; paths outside source, no secret-bearing raw payload. |

Evidence may be prepared externally while working. At Q2-04 audit before push, all local receipts reconciled against TESTED_F2. Use a single **evidence-only** commit containing allowed Markdown files. Set `FINAL_F2=$(git rev-parse HEAD)`. Verify `git diff --name-status --no-renames "$TESTED_F2" "$FINAL_F2" --` only approved F2 artifact files (optional implementation doc clarification should have been frozen with TESTED_F2), and `git diff --check "$BASE" "$FINAL_F2" --`. No source/test/proto/build/manifest/lock/CI input changed. Repeat cheap Q2-05 synthetic fixture for FINAL_F2 with exact parents `[BASE, FINAL_F2]` and candidate tree; ensure docs links and correct selection. If any executable input differs, this is a new candidate requiring readiness and affected rerun, not evidence-only. Do not create multiple commits merely to record that the next CI ran. If local gate blocked but partial work safe/authorized and owner requires branch visibility, may push clearly incomplete existing PR with exact status; no READY claim. Do not merge.

### 11.2 P7 — normal existing-PR push

After local Q2 gates and correctness audit pass (or clearly incomplete status under matrix), verify `origin/main` still BASE, branch still matches admitted START before push, no concurrent change. Use `git push origin HEAD:refs/heads/dev/distributed-d01-service-rpc` (ordinary non-force). Confirm remote head equals FINAL_F2 via ls-remote and PR head via `gh pr view`. If non-fast-forward or competing owner update, M01/M19; never force or overwrite. Record commit and tree, exact remote verification. Keep PR #148 state as-is. No new PR, no release, no mark-ready/draft toggle, no merge. The existing PR body includes historical D01 status; append a clearly labelled F2 summary or post an existing-PR comment with updated source/CI facts, preserving historical evidence. Do not claim all findings closed until new mandatory tests run/pass and actual hosted selection passes. Do not push another source/evidence commit solely to record final CI if a PR comment suffices.

### 11.3 H2-01..03 — canonical hosted CI, not a second local suite

Inspect the normal `pull_request` run for FINAL_F2 (not obsolete F1). Use `gh run list --repo yduchesne/quervant --branch dev/distributed-d01-service-rpc --event pull_request --json databaseId,headSha,status,conclusion,workflowName,url`, `gh run view <run-id> --repo yduchesne/quervant --json headSha,status,conclusion,jobs,url`, and actual job logs (`gh run view <run-id> --repo ... --log`/`--job <job-id> --log`); use equivalent authenticated read-only API if necessary. Verify actual checked-out GitHub merge SHA, ordered parents `[BASE, FINAL_F2]` and source-equivalent tree (BASE ancestor) using actual scope/checkout logs and `git show`/API for commit/tree. `headSha` alone is not proof of merge checkout. If main advances, do not assume source-equivalence; M01/M19/owner decision. Observe normal run completion in coding-agent environment if permitted; no broad manual dispatch or duplicate workflow. If access/time prevents observation, report actual pending status. Preserve all failure/retry attempts.

| Gate | Required outcome |
|---|---|
| H2-01 identity, scope, workspace | Actual scope and canonical checks success. Expected `FULL / LOCK_UNPROVEN` over the entire PR; workspace mandatory. Verify pinned compiler, formatting, warnings-denied Clippy default/all-feature, ordinary default workspace tests and distinct all-feature coverage execution, no duplicate all-feature ordinary suite. Require workspace floor >=85% and separate Distributed package report >=85%. Confirm all F2 new mapper/client tests and strengthened real-process tests execute in actual workspace regimes. No source/test omission. Verify docs and lock-drift guards. |
| H2-02 selected conditional jobs | FULL: `rustfs`, `benchmark-adapter-contract`, `python-benchmark-framework` all success, unchanged canonical benchmark build/scripts within selected workspace, no timed measurements. If policy-valid RPC route proved, omitted jobs must be skipped as prescribed. No broad local duplicates. The original F1 adapter 429 is historical, not permission to skip it here. |
| H2-03 aggregator | `rust` success with `QA_GATE_PASS scope=FULL` (or genuinely policy-proven RPC); selected jobs success, omitted jobs skipped, correct merge/source identity. Failed/cancelled/missing/selected skipped does not pass. If new final run hits same isolated documented adapter 429, M16 permits one failed-job retry only after run completed and source identity unchanged; required aggregator must then succeed. Otherwise report hosted failure/blocked. Do not rerun old F1 run, all successful jobs, or change dependencies/workflows. |

The old F1 CI status may complete while implementation proceeds; its success/failure is not new-source evidence. A fresh F2 push invalidates previous hosted acceptance for the changed candidate. No extra comparative smoke/full run unless the unchanged canonical workflow actually selects one; no opt-in full performance/correctness campaign. No local Lucene dependency retrieval to work around Maven 429. Use actual logs to classify any new error rather than assuming it is the same external problem. A hosted run with successful workspace but failed adapter is **not** a fully qualified PR. Keep it open for maintainer review; no bypass.

### 11.4 Dispositions (literal labels)

Report one of the following, with implementation and correctness status separately:

- `D01_F2_IMPLEMENTATION_INCOMPLETE` — required correction or mandatory assertion unfinished or failing; include exact row(s).
- `D01_F2_BLOCKED_DECISION_REQUIRED` — matrix HARD STOP/deferred essential unresolved decision; list dependent scope and completed independent work.
- `D01_F2_LOCAL_ACCEPTANCE_PASS_CI_PENDING` — all local Q2 gates and prescribed feature/correctness cases pass at TESTED_F2; remote final head identified if pushed; hosted pending/not accessible; no merge recommendation yet.
- `D01_F2_HOSTED_ACCEPTANCE_FAIL_OR_BLOCKED` — local accepted but any selected hosted gate failed/blocked, including external dependency acquisition; report actual failed attempts and exact remaining gate.
- `D01_F2_IMPLEMENTED_AND_QUALIFIED_READY_FOR_INDEPENDENT_REVIEW` — all prescribed local and hosted gates pass at exact source identities; all F2 rows accepted by coding agent evidence; independent reviewer and maintainer merge still pending.

Never declare D01 DONE/merged, update roadmap to DONE, or authorize D02 based on this agent's report alone. Existing D01 status docs remain historical/current implementation descriptors; do not rewrite them to pretend previous inadequate assertions were adequate. No release qualification, throughput, latency or correctness claim beyond scoped verified evidence.

## 12. Independent-review checklist and objective final acceptance

A reviewer should be able to answer all of the following from immutable diff plus executed evidence; the coding agent must complete this checklist before the terminal disposition. A checked item must cite exact source/receipt, not subjective self-confidence.

- [ ] Same branch and PR, main/base ancestry confirmed; no unrelated changes, lock/toolchain/QA/CI unchanged, core graph baseline identical; no draft/state mutation.
- [ ] Adapter sums actual Sample byte lengths after encoded-size acceptance, both prospective counters checked before either assignment; never assigns payload from End. Source/status/error/fusion semantics preserved. No extra allocation/copy/lock or production task introduced.
- [ ] Seven named mapper tests actually execute including all S05/S07 subcases. Exact prefix totals, mismatch End case, oversize rejection and both overflow cases prove wrong implementations fail. Drop witness demonstrates immediate source release and no second drop.
- [ ] Client terminal arm no longer constructs any synthetic End. C01 drives both impossible states with a valid frame and checks the exact local Transcript error; public fusion still returns None with no source poll; all previous C cases retained.
- [ ] F1-N01 now compares saved spawned PID and actual receipt, preserving real stall and shutdown assertions. No tautology or process substitution.
- [ ] F1-N05 receives a positive real sample before cancellation. Real child traces include exactly expected ID/role/method/terminal outcomes, nonzero partial counts, actual independent `samples_received` delta, bytes equal twice samples, exact successful totals. All required field keys occur exactly once. No `eof` on interrupted stream, no hidden zero sample or default missing fields.
- [ ] Actual generated private-key and certificate body checks are non-vacuous; no secret value in failure message or committed receipts. Collector unchanged; actual trace events, no overflow/truncation, no per-frame logging.
- [ ] Original D01/F1 tests and receipts preserved; required local all-target package coverage run once on complete stable TESTED_F2 (or justified invalidating rerun), actual >=85% package, required real process profiles and source inventory, exact test names and counts.
- [ ] Correctness and execution status separately verified. All F2 cases have named actual PASS evidence, no waiver, no unexplained failure or ignored new test. Expected-red baseline explicitly not final evidence.
- [ ] Final evidence-only diff proof and actual remote FINAL_F2 identity; whole-PR routing proof; canonical hosted selected jobs and required aggregator pass on correct merge tree. Any external failure/retry logged, no unnecessary broad local runs.
- [ ] No performance claim, D02, storage/query/PKI lifecycle/benchmark framework work, merge or release.

### 12.1 Residual risk and deferred ownership

| Residual property | Severity / disposition |
|---|---|
| `FrameStream` counters describe returned adapter frames, not actual remote acknowledgement or exact TLS/kernel byte use | Intentional semantic limit; documented; not an authoritative cluster metric. D07/D12 own real result-stream contracts; D15 owns operational qualification. |
| F2 test-only overflow states not reachable under production bounds | Explicit isolated seam to prove fail-closed checked arithmetic, no production hook; normal real traffic separately tested. |
| Network prefetch and task scheduling may change exact partial sample count | Accepted only within prescribed positive bounded independent counter oracle; no latency/performance claim. If actual oracle cannot be proven, STOP M10/M19. |
| Existing two RustSec advisory versions | Prior maintenance follow-up preserved, no dependency delta or new affected APIs, no fresh remediation claim (M17). |
| F1 and possibly F2 hosted Maven rate limiting | External acquisition dependency; no waiver of selected adapter/aggregator; one targeted retry on new final run if M16 applies, otherwise CI owner. |
| Selective RPC hosted scope remains unobserved on #148 due original lock delta | Conservative FULL permitted by policy; later eligible PR/QA owner may establish selective observation; no attempt to game selection. |
| PKI rotation/revocation, membership, cluster authority, durable storage, actual shard data, recovery, full operational/performance qualification | Explicitly outside D01-F2; retain D02/D04/D07/D12/D13/D15 ownership from original roadmap, no design or implementation here. |

No new persistent state means no migration, rollback transaction, index-format or storage compatibility change. Ordinary recovery from a wrong F2 candidate is maintainer-reviewed narrow revert/correction on same branch, not destructive reset. The agent must not initiate rollback/merge autonomously if a new issue falls outside matrix.

### 12.2 Final coding-agent report format

Return one concise report with full identities and explicit gate evidence. Do not merely paste the plan or say tests should pass.

```text
DISPOSITION: <one exact §11.4 label>
REPOSITORY / BRANCH / PR / OPEN-NON-DRAFT-UNMERGED STATUS
BASE / TESTED_F1 / START / TESTED_F2 / TESTED_F2_TREE / FINAL_F2 / FINAL_F2_TREE / REMOTE_VERIFIED
PLAN_SHA256
F1-R01: source delta + actual S01..S07 outcomes (prefix counts, overflow, drop)
F1-R02: source delta + actual C01 both states / fusion
F1-R03: actual L01 nonzero partial samples/bytes/delta, verified role/outcome, L02 fixture checks
F1-R04: N01 saved-PID/receipt assertion passed (actual child reaped)
P0/P1: identity, expected-red counterexample and actual preflight
P2-P5: selected test names/counts + actual outcomes; readiness predicate
Q2-01..05: exact commands/exit/status/receipts; package coverage numerator/denominator/percent;
             registered/executed/ignored counts; actual real children and profile proof
START..TESTED_F2 changed-file list / protected diff / unchanged lock and graphs
TESTED_F2..FINAL_F2 evidence-only proof
H2-01..03: actual canonical run/attempt, checkout merge SHA/tree/parents, scope/reason,
            all selected and skipped job states, required aggregator, any Maven 429/retry
ALL FAILURES: taxonomy, original and corrected evidence, rule IDs; unresolved blockers
DECISIONS: exact matrix IDs/actions, any required human decision
RESIDUAL LIMITS / REVIEW PENDING / NO MERGE / NO D02 / NO PERFORMANCE CLAIM
```

Report actual values only. In particular do not copy F1's 174 tests or 95.5501% as F2 results. If hosted run is still pending, supply run ID/status and actual known results, not a future assurance. Continue all authorized independent work before reporting an isolated blocker. The final response is a delivery report, not a request for routine permission.

### 12.3 Suggested existing-PR comment / body append (only after actual evidence)

> D01-F2 narrowly corrects independent review findings F1-R01–R04: actual returned-sample aggregate accounting, impossible client terminal-state fail-closed behavior, non-vacuous partial trace and generated private-key body assertions, and a real saved-PID comparison. It preserves the D01/F1 architecture, mTLS, protocol, admission/lifecycle, bounded producer, strict deadlines, error provenance, and dependency graph. No core/storage/benchmark/CI change. Source `TESTED_F2=<actual>`; final evidence head `<actual>`. Local affected-package QA `<actual>`; hosted selected gates `<actual run and status>`. Independent review and maintainer merge pending. No performance claim or D02 work.

Replace placeholders only with observed results. If local/hosted gate blocked, explicitly label it; do not paste a blanket accepted comment. Preserve previous PR body/history and historical evidence. After review acceptance and actual merge, D02 is the next roadmap package; **not authorized by this plan**.

## 13. Authoritative references and planning limitations

Planning was grounded in inspected current `main`, actual PR #148 head, exact F1 source, original D01/F1 plans and committed test/evidence files, and actual GitHub Actions job logs. Use the exact pinned source references below; re-admit actual remote identity at P0. Source symbols and exact contracts control when line offsets drift. No independent local Rust execution was performed by the plan author. The earlier F1 qualification values are coding-agent receipts; actual F2 gates and counterexamples must be executed on the coding agent's host. No repository/CI changes were made during plan authoring. The one new policy-independent retry allowance M16 applies only to a future new-head run with the precise evidenced external 429 condition; it does not waive a gate. The decision to check the server's generated key/cert in addition to the existing client fixture is a narrow F1-L04 security-test strengthening, not new TLS design. All planned semantics have been prescribed here; unseen behavior must use the stop matrix.

- [Authoring guide at BASE](https://github.com/yduchesne/quervant/blob/42cee207737f6c6f3680e90615fbda71bfaa93a3/docs/DETAILED_PR_PLAN_AUTHORING_GUIDE.md), especially §§3A–3G, 17–20, 27 and 37–38.
- [Repository agent policy](https://github.com/yduchesne/quervant/blob/42cee207737f6c6f3680e90615fbda71bfaa93a3/AGENTS.md), [Testing](https://github.com/yduchesne/quervant/blob/42cee207737f6c6f3680e90615fbda71bfaa93a3/docs/TESTING.md), [QA execution policy](https://github.com/yduchesne/quervant/blob/42cee207737f6c6f3680e90615fbda71bfaa93a3/docs/QA_EXECUTION_POLICY.md), [Rust toolchain](https://github.com/yduchesne/quervant/blob/42cee207737f6c6f3680e90615fbda71bfaa93a3/docs/RUST_TOOLCHAIN.md), [canonical CI](https://github.com/yduchesne/quervant/blob/42cee207737f6c6f3680e90615fbda71bfaa93a3/.github/workflows/ci.yml).
- [Original D01 detailed plan](https://github.com/yduchesne/quervant/blob/6fcbfeae1f15dba0af10399b33fccb9405a35e76/docs/pr-artifacts/d01-service-rpc/DETAILED_PLAN.md), [F1 detailed plan](https://github.com/yduchesne/quervant/blob/6fcbfeae1f15dba0af10399b33fccb9405a35e76/docs/pr-artifacts/d01-service-rpc/f1/DETAILED_FIXUP_PLAN.md), especially F1 §7.1 and F1-L03/L04.
- [F1 verification report](https://github.com/yduchesne/quervant/blob/6fcbfeae1f15dba0af10399b33fccb9405a35e76/docs/pr-artifacts/d01-service-rpc/f1/implementation-and-verification.md), [F1 traceability](https://github.com/yduchesne/quervant/blob/6fcbfeae1f15dba0af10399b33fccb9405a35e76/docs/pr-artifacts/d01-service-rpc/f1/test-traceability.md), [F1 coverage inventory](https://github.com/yduchesne/quervant/blob/6fcbfeae1f15dba0af10399b33fccb9405a35e76/docs/pr-artifacts/d01-service-rpc/f1/coverage-inventory.md).
- [FrameStream at TESTED_F1](https://github.com/yduchesne/quervant/blob/342c2f229e3501c5597e5d32bc602a9e7bec5ceb/crates/quervant-distributed/src/rpc/server.rs#L503-L608), [client advance](https://github.com/yduchesne/quervant/blob/342c2f229e3501c5597e5d32bc602a9e7bec5ceb/crates/quervant-distributed/src/rpc/client.rs#L517-L572), [client scripted test seam](https://github.com/yduchesne/quervant/blob/342c2f229e3501c5597e5d32bc602a9e7bec5ceb/crates/quervant-distributed/src/rpc/client.rs#L844-L949).
- [F1-N01](https://github.com/yduchesne/quervant/blob/342c2f229e3501c5597e5d32bc602a9e7bec5ceb/crates/quervant-distributed/tests/rpc_process.rs#L1982-L2093), [F1-N05](https://github.com/yduchesne/quervant/blob/342c2f229e3501c5597e5d32bc602a9e7bec5ceb/crates/quervant-distributed/tests/rpc_process.rs#L2376-L2611), [process helper](https://github.com/yduchesne/quervant/blob/342c2f229e3501c5597e5d32bc602a9e7bec5ceb/crates/quervant-distributed/tests/rpc/process.rs), [trace collector](https://github.com/yduchesne/quervant/blob/342c2f229e3501c5597e5d32bc602a9e7bec5ceb/crates/quervant-distributed/tests/rpc/trace_capture.rs), [PKI fixtures](https://github.com/yduchesne/quervant/blob/342c2f229e3501c5597e5d32bc602a9e7bec5ceb/crates/quervant-distributed/tests/rpc/pki.rs).
- [F1 canonical hosted run](https://github.com/yduchesne/quervant/actions/runs/47466135648) and [failed adapter job](https://github.com/yduchesne/quervant/actions/runs/47466135648/job/145503364348).

**Start by pulling the current existing branch and admitting the source. Execute the prescribed narrow fixes and real assertions continuously, freeze only the complete candidate, run affected-package QA once, and deliver the actual new hosted outcome on PR #148. No improvised design, no broad local duplicate tests, no merge, no D02.**
