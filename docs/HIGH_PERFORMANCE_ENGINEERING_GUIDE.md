# Quervant high-performance engineering guide

Quervant must do the least work needed to meet its correctness, durability, safety and functional contracts. Account for how often code runs, how much data it moves and how long resources stay live. Eliminate demonstrably redundant work during design and implementation. Support performance claims with evidence that measures the claimed effect.

This guide applies to runtime changes across Quervant, including Core, ObjectStore, Distributed and future Graph and Ontology work. It also applies to fixes. For documentation or tooling with no runtime effect, state that briefly and verify the affected inputs. A PR exercising existing runtime contracts still needs the applicable tests.

Use this guide with [AGENTS.md](../AGENTS.md), the approved architecture, [planning guide](DETAILED_PR_PLAN_AUTHORING_GUIDE.md), [testing guidance](TESTING.md), [QA policy](QA_EXECUTION_POLICY.md) and [benchmarking rules](BENCHMARKING.md). Preserve their safety, compatibility, scope and acceptance requirements. Resolve a conflict with the maintainer before changing a contract.

## Design and implementation principles

### HP-01 — Model the whole execution path

Trace one operation from entry through its callees, services and cleanup. Identify fixed costs and the dimensions that multiply work, including documents, matches, requested results, segments, shards, replicas, bytes, outstanding requests and retries. State expected and worst-case time, peak retained space and remote round trips where relevant. Account for work hidden in library calls, iterators, callbacks and downstream services.

For example, a binary search of the same M-element list for each match adds O(M log M) work to an existing linear traversal. A per-shard lookup repeated for every shard on every idle tick can dominate the cost of running a quiet cluster.

### HP-02 — Remove redundant work

Follow the data across stages. Pass forward an existing match, validated offset, decoded value or prepared result when it already supplies the required information. Avoid repeated walks, lookups, parsing, reconstruction and equivalent collections. Distinguish necessary independent checks from repeated computation. Preserve observable error order and logical budget charges when reducing physical work.

The [PERF-05 pipeline audit](pr-artifacts/perf-05/PERF05A_PIPELINE_COMPARISON.md) found a postings loop searching the vector it was already traversing. Core [compaction](../crates/quervant-core/src/index/merge.rs) preserves indexed-only data by remapping decoded structures directly.

### HP-03 — Prepare once at the correct lifetime

Choose the owner whose lifetime matches validity. Specify the identity, publication point, invalidation, retained bytes, admission limit and release rule for reused state.

| Lifetime | Work to place there when valid |
|---|---|
| Index or segment | Persist dictionaries, validate immutable offsets and derive block bounds |
| Reader snapshot | Prepare live-document information and shared rank mappings |
| Query or batch | Resolve analyzers, prepare scoring weights and share routing or scratch storage |
| Generation | Materialize exact immutable dependencies and retain verified reader state |
| Assignment or operation | Own admission, activation and cancellation for one valid identity |

For example, [PERF-06-A1](https://github.com/yduchesne/quervant/pull/120) prepares inverse document frequency once per query term. [PERF-07-B](https://github.com/yduchesne/quervant/pull/136) retains bounded validation information only after successful traversal. A cancelled or partial computation must never publish a reusable proof. Recheck mutable authority wherever the protocol requires it.

### HP-04 — Let demand determine work

Identify what the caller observes. Count without constructing result documents, avoid scoring when explicitly unnecessary, and defer expensive projection until selection when semantics permit. A bounded Top-K result can still require exact totals, duplicate detection, tie handling and cursor data. Reconcile an unchanged assignment without reactivating a valid reader. Reject unsupported capabilities explicitly.

### HP-05 — Process incrementally with bounded storage

Prefer iterators, fixed-size blocks, bounded collectors, streamed transfers and finite queues with backpressure. State which storage scales with input, output or concurrency and why. Bound expansion before allocating or submitting work. Include intermediate buffers in the peak. [PERF-07-F](https://github.com/yduchesne/quervant/pull/141) uses 128-row scratch blocks on eligible paths. Choose a size appropriate to the workload.

### HP-06 — Minimize allocations, copies and ownership transitions

Inspect repeated `clone`, `to_owned`, formatting, serialization, reference counting and collection construction. Borrow validated data or reuse appropriately sized buffers when ownership permits. Avoid collecting solely to iterate again. Reserve against checked bounds. Consider a small copy if borrowing would pin a large allocation for much longer. Ensure cancellation releases owned storage.

### HP-07 — Match representation to workload

Compare cardinality, density, ordering, locality, construction cost, mutation frequency and retention. Consider contiguous scans, numeric ordinals, bitmaps, sparse structures and adaptive layouts. Verify equality on fingerprint collisions. Include dictionary, index, cache, commit and reopen costs in the trade-off.

[PERF-06-B4](pr-artifacts/perf-06-b/PERF06B4_EXECUTION_REPORT.md) measured a 24.9–35.8% warm latency reduction across its four primary 100K-document workloads for the combined ordinal and key identity changes. That result applies to the series as a whole.

[PERF-06-A6](https://github.com/yduchesne/quervant/pull/125) reduced a 100K-document index from 23,713,222 bytes with split postings to 14,713,132 with adaptive encoding. Only two of four cumulative primary latency targets passed. Evaluate storage and latency separately.

### HP-08 — Keep frequent operations simple

Move strategy selection, configuration and schema resolution out of tight loops. Keep CPU-bound scoring and decoding synchronous and allocation-conscious. Use concrete types or generics where justified, retaining coarse runtime dispatch at service and I/O boundaries. Consider generated code size and instruction-cache effects before specializing. Avoid per-item locks, tracing, log formatting and blocking I/O. Aggregate counters at operation boundaries and bound telemetry queues.

### HP-09 — Control I/O and network amplification

Count physical reads, writes, bytes and round trips per logical operation, including cache misses and retries across layers. Batch compatible work, coalesce identical fills and reuse healthy authorized connections when permitted. Preserve request negotiation and isolation. Pick transfer granularity consistent with storage verification. Budget attempts across layers so nested retries cannot multiply without limit. Reconcile an ambiguous mutation using the original intent before any protocol-authorized next action.

### HP-10 — Bound aggregate concurrency

Define admission, queue capacity, overload behavior, deadlines, cancellation and shutdown. Reserve before starting expensive work. Charge memory, disk, connection and I/O usage through actual release, including tasks unwinding after cancellation. Account for overlapping generations, queues and in-flight work in the same resource units. A bounded operation repeated concurrently can still exhaust its host.

Inspect task creation in loops, serialized awaits and locks held across I/O. Justify serialization where ordering or safety demands it. Prefer bounded parallelism for independent work when it helps. [Core transfers](../crates/quervant-core/src/remote/transfer.rs) bound both request concurrency and retained bytes through the write.

### HP-11 — Preserve observable behavior and safety

Specify the preconditions for each shortcut, how they are proven, and the ordinary path when an optional proof is unavailable. Reject or stop safely when mandatory evidence is missing. Preserve exact counts, ordering, scores, errors, generation identity, budgets, cancellation, authentication, authorization, fencing, durability and replay semantics as applicable. A cached reader cannot confer current authority. Compare against an independent oracle or the complete reference result and exercise loss of eligibility.

### HP-12 — Protect cheap and unaffected cases

Exercise empty, absent, rare, small, unchanged, idle, fallback and failure cases alongside the intended high-volume case. Account for setup costs even when a specialization is never selected. The [rejected 15I-C experiment](pr-artifacts/pr-15i-c/closeout.md) recorded 1.36–1.77 times baseline latency on four low-match cases with the specialized collector disabled. Check prior negative results before reviving an approach and explain what has changed.

### HP-13 — Match evidence to the claim

Use the applicable levels below. A source-proven duplicate can be removed without a preliminary timing study. An elapsed-time or throughput claim requires controlled measurements.

| Level | When required | Evidence |
|---|---|---|
| 1. Design and source assessment | Every runtime change | Trace the real path, identify cost drivers, ownership, bounds, trade-offs and regression risks. |
| 2. Deterministic regression tests | Changes to performance-sensitive behavior or an explicit work or resource guarantee | Assert actual work counts or bounds and complete observable behavior, including controls that would detect a broken implementation. |
| 3. Controlled qualification | Performance claims, dedicated optimization qualification or explicit performance objectives | Use the approved benchmark protocol, comparable baseline, representative workloads, predeclared targets and regression limits, correctness oracles and stability controls. |

For level 2, use ordinary executable tests with independent counters, instrumented dependencies, deterministic barriers or controlled clocks. Assert peaks during overlap and release after failure. Test the production path. Keep instrumentation local to the test or use existing bounded observations. Avoid timing thresholds, sleeps used to infer ordering, log parsing and separate evidence ledgers.

The [ordered-prefix regression](../crates/quervant-core/src/search/unified/ordered_prefix_tests.rs) checks 128 physical rows and 11 ranking attempts for 4,100 exact matches at K=10, compares the full result including the cursor, and verifies full traversal for reverse order. Those counts establish work avoided. The [separate benchmark](pr-artifacts/perf-07-i/ORDERED_PREFIX_CROSS_ENGINE_REPORT.md) exposes the limits of timing comparisons when controls fail.

For level 3, separate cold bootstrap, warm execution, build, storage and recovery. Report relevant throughput, latency distribution, CPU, memory, bytes and I/O under declared conditions. Keep failed or inconclusive controls visible. Avoid causal claims from unpaired runs or attribution to one change in a series. Schedule integrated qualification at the approved milestone when appropriate. Do not add ad hoc elapsed-time gates to routine CI or assume that a host is qualified because it is idle.

## Applying the guide in Codegrinder

Keep the existing roadmap fields and response schemas. Put concrete obligations in the owning item's Goal and Acceptance and run their tests through deterministic Checks. Use [the planning guide](DETAILED_PR_PLAN_AUTHORING_GUIDE.md) to carry them through every attempt.

| Step | Responsibility |
|---|---|
| PLAN | Inspect the real call path. Specify representations, owners, limits, validity conditions, fallback and tests before handing over the design. |
| CODE | Implement the prescribed design, audit actual work and run the specified tests and mandatory checks. Correct ordinary in-scope failures before handoff. |
| REVIEW | Trace the published change independently, including unchanged callees and failure paths. Compare actual costs and evidence with the contract, even when the agent followed the plan. |
| REPLAN and CODE_FIXUP | Preserve earlier guarantees and tests, address each finding, add regression cases and repeat applicable checks. |

Request changes for concrete, correctable violations or missing required evidence. Identify the operation, how its cost multiplies, the affected case and the required fix. A syntactic pattern or an unmeasured preference alone is insufficient. Escalate indispensable unresolved design decisions through the normal Codegrinder contract. Independent verification, hosted checks and merge policy remain in force.
