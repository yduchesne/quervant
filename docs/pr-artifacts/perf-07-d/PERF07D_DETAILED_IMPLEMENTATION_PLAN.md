# PERF-07-D — Explicit query demand and scoreless execution

- **Status:** implementation design, ready for execution under the user's authorization.
- **Planning date:** 2026-11-29, America/Los_Angeles.
- **Repository:** https://github.com/yduchesne/quervant
- **Branch to deliver:** `dev/perf-07-d`; one new **draft** PR against `main`.
- **Reviewed planning base, BASE_D:** `7918c9cffa46ad3d753f913ccd9d97daf6b3750a`, the merge of PERF-07-C / PR #137.
- **Base tree:** `ac373d52af6b2794aca0509e25c41ccbf355c845`.
- **Predecessors:** PERF-07-B and C, including their accepted repairs, are merged.
- **Authoritative guide:** `docs/DETAILED_PR_PLAN_AUTHORING_GUIDE.md` at BASE_D, together with `AGENTS.md`, `docs/ARCHITECTURE.md`, `docs/TESTING.md`, and the D entry in `docs/PERF_OPTIMIZATION_ROADMAP.md`.


## 0. Execution contract

Implement the design in this document. The coding agent does **not** select the API, scoring policy, execution strategy, error policy, storage capability, alternative optimization, or test oracle.

> **Continuous execution authorization:** Execute the approved plan from its authorized starting point through all remaining prescribed work without asking for routine reconfirmation. Continue automatically after successful preflight, stage completion, permitted AUTO-RESOLVE decisions, and ordinary verification checkpoints. Stop affected work only for an explicitly applicable HARD STOP, a genuinely missing human decision, or an essential external dependency that prevents that work. When the obstacle is isolated, record its scope and continue every independent, safe, authorized task. Do not reinterpret an informational checkpoint as a request for approval.

This authorization covers implementation, the specified tests and real-service runs, ordinary local fixes that restore this exact design, committing, pushing the task branch, and creating/updating its draft PR when the agent is instructed to execute the plan. It does not authorize merging, marking the PR ready, changing public semantics outside this design, changing benchmark campaigns, or weakening a failed gate.

**One dominant concern:** make requested score/result work explicit, while preserving the complete existing behavior of requests that do not opt in.

D establishes:

1. A default-preserving public demand contract.
2. A live-summary owner that can be used without BM25 statistics.
3. No-score field-sort execution that retains the existing eligible ordinal path.
4. Count-only execution through the existing membership visitor.
5. Correct demand propagation through ordinary and pinned batch requests.
6. Exact behavioral and structural acceptance evidence.

D does not claim faster latency or throughput. PERF-07-I owns timing. D does not implement E's storage modes or F's bounded postings blocks.

### 0.1 Source facts versus execution evidence

The plan author inspected the merged source, predecessor repairs, existing fixtures, tests, and CI. The planning host did not compile Rust or execute D tests; D does not yet exist. All D acceptance results must be produced by the implementing agent. Predecessor results are regression context, not D acceptance.

The tested C source was `ee88fcbb74b5e7d13ff1b3d65a2ed84294683f42`. Its ten source/test blobs match delivered C head `e06ef3f94e7aa20332dc2eba54660a1ca066e7c6` and the BASE_D tree. PR #137 was merged at BASE_D. Do not execute D on the pre-C base.

### 0.2 Required terminal states

Keep implementation, local acceptance, hosted CI, delivery, and independent review separate.

- `PERF07_D_LOCAL_ACCEPTANCE_PASS_CI_PENDING`: every required local gate passed; hosted CI remains pending or its required body cannot yet be verified.
- `PERF07_D_LOCAL_AND_CI_ACCEPTANCE_PASS`: local gates passed and the current-head hosted gates, including the named D RustFS body, are verified.
- `PERF07_D_BLOCKED`: a mandatory dependency or decision prevents closure; record completed independent work and exact blocked gates.
- `PERF07_D_FAILED`: a required gate has an unresolved classified failure.
- `DELIVERY_STATUS=DELIVERED` only after remote branch and draft PR head equal the delivered commit. Independent review remains pending.

Do not report “merged,” “DONE,” or “performance qualified” from local acceptance or draft delivery.

## 1. Current-main reconciliation and reuse

### 1.1 Verified source map

| Current source | Existing capability / constraint | D treatment |
|---|---|---|
| `contract/result.rs` | Sort, projection, TopK, opaque public cursor contracts; response scores already optional elsewhere | Add the demand enum and pure request-shape validation here. |
| `contract/batch.rs::QueryRequest` | Public request with query, sort, K, aggregation, projection, budgets, capabilities, PIT and cursor | Add demand with Legacy default; add canonical count constructor. |
| `search/unified.rs::UnifiedRequest` | Public unified request; all ordinary execution reaches `collect_mixed` | Add demand; branch only at planned request/segment boundaries. |
| `search/batch.rs::execute_slot` | Converts QueryRequest into UnifiedRequest; retains response memory and converts optional f64 scores to optional f32 | Copy demand; preserve None through conversion and retained response accounting. |
| `search/unified_cursor.rs` | Existing SHA-256 fingerprint over canonical query/schema/sort; process-local cursor | Preserve Legacy bytes; domain-separate NoScores. |
| `search/score.rs::compute_stats` | Copies C live counts, computes global n, consumes norms or reconstructs legacy lengths, computes queried df, avgdl and IDF | Extract only the initial live-summary owner; preserve the Legacy statistics algorithm and order. |
| `SnapshotStats::verified_segment_live_count` | Constant-time checked N count used by strict execution | Move its implementation onto the independent live-summary owner and retain the old forwarding API. |
| `unified.rs::strict_term_dispatch_eligible` | Uses effective-live df to prove `M > K+1`, with static shape and B1 Ready prerequisites | Preserve eligibility; supply a separate exact term-count proof for NoScores. |
| `execute.rs::evaluate_lexical_with` | Fully builds/validates leaves; enumerates matches; materializes scores before candidate processing | Share a const-selected core; NoScores keeps matched/output buffers but omits scorer calls. |
| `execute.rs::visit_strict_term_payload_with` | Reuses one full-M posting allocation; keeps virtual admissions; eager or certified deferred scoring | Add a compile-time unscored mode with the same validation/ledger schedule. |
| `execute.rs::visit_lexical_membership_with` | Existing non-scoring membership visitor; full leaf validation; N examination; no matched/scored result map | Reuse for CountOnly. Do not create another visitor framework. |
| `index/snapshot.rs`, `segment/live_docs.rs` | C's optional physical/effective live ownership, exact count, all-live summary and fallback | Consume unchanged. |
| `segment/reader.rs` | B validation-cache lookup at DocFreq conversion; complete ordinary validation before certification | Consume unchanged. |
| `unified.rs::select_keys` | FD-04 deliberately retains statistics and work/cancellation behavior for mutation selection | Keep unchanged. |
| Direct lexical and typed searchers | Established public contracts, direct score/result types, error/work behavior | Keep unchanged. |

### 1.2 State classification

- **DONE + VERIFIED, preserve:** A projection reuse; B validation lifetime; C prepared live state; B1 ordinals; C2 strict physical execution; C3 returned-winner scoring; existing batch/PIT contracts.
- **NOT STARTED at BASE_D:** explicit request demand, independent live-summary owner, no-score routing/count preparation, CountOnly result path, demand-bound cursors.
- **DEFERRED, separate owner:** remote `compact()` followed by mutation-free `commit()` publication behavior; E field/codec capabilities; F bounded blocks; G/H seek/pruning; I timing.
- No D implementation branch or report is assumed to exist. If a task branch already exists, apply D02 in the decision matrix rather than overwrite it.

### 1.3 Critical existing boundaries

1. Explicit field sort currently does **not** imply score omission. Preserve Legacy scored field-sort responses.
2. The strict ordinal dispatcher needs an exact live term cardinality. Removing `compute_stats` without replacing this proof disables an existing structural path.
3. Negative-only, typed-only and neutral queries can already return no score. Do not turn them into BM25 queries.
4. Segment opening still verifies/parses ordinary immutable metadata, including field norms where present. D omits **search-side BM25 consumption/preparation**, not all norm I/O or integrity checking.
5. No-score requests still use current frequency/postings formats. Phrase membership still needs positions. E, not D, changes stored capabilities.
6. CountOnly counts matching effective-live physical documents, as current `total_hits` does. Do not introduce a distinct-logical-key scan.
7. The public `TopK::new(0)` constructor rejects zero. A hand-built Legacy `TopK { limit: 0 }` can reach pre-existing invalid indexing. D does not broaden that Legacy contract or fix that separate issue. Canonical CountOnly is safe only because its explicit enum selects a branch that cannot create/finalize a heap.

## 2. Fixed public contract

### 2.1 Demand enum

In `crates/quervant-core/src/contract/result.rs` define:

~~~rust
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum QueryDemand {
    #[default]
    Legacy,
    NoScores,
    CountOnly,
}
~~~

Export it through `contract/mod.rs` alongside result types and through `search/mod.rs` for unified-search callers. Do not add serde derives or a new capability-negotiation bit. Neither current request nor unified cursor has a serialized wire representation; no disk/wire format migration belongs here.

Add `pub demand: QueryDemand` to:

- `UnifiedRequest` in `search/unified.rs`.
- `QueryRequest` in `contract/batch.rs`.

Both existing `new` constructors set `Legacy`. All existing complete request literals set Legacy except the batch conversion, which copies `query.demand`.

Add:

~~~rust
UnifiedRequest::count_only(query: Query) -> UnifiedRequest
QueryRequest::count_only(query: Query) -> QueryRequest
~~~

Both constructors select exactly:

- `demand = QueryDemand::CountOnly`;
- `top_k = TopK { limit: 0 }`;
- empty default sort;
- `projection = Projection::Fields(Vec::new())`;
- no after/cursor.

The QueryRequest factory otherwise retains its existing new-request defaults for budgets, capabilities, PIT and aggregation. Callers may subsequently bind a PIT and/or add an ordinary aggregation. Do not change `TopK::new` or `TopK::validate`.

NoScores is selected by assigning `request.demand = QueryDemand::NoScores`. It does not rewrite the query, sort, projection, K, or cursor.

### 2.2 Complete demand matrix

“Positive lexical” means the existing AST polarity classification, including double negation. It is not guessed from a field's type or from whether a particular fixture matches.

| Demand | Positive lexical clause? | Sort | K | Required behavior |
|---|---|---|---:|---|
| Legacy | Yes | Empty | Supported positive K | Existing relevance ordering, score bits, cursors, limits and errors. |
| Legacy | Yes | Explicit | Supported positive K | Existing field ordering **and returned scores**, unchanged. |
| Legacy | No | Any valid | Supported positive K | Existing key/field order and absent scores, unchanged. |
| NoScores | Yes | Empty | Positive | Reject before projection compilation or segment access. |
| NoScores | Any | Explicit valid field sort | Positive | Exact membership, total, field order/ties, projection and identity; every score is None. |
| NoScores | No | Empty | Positive | Existing key order; every score is None. |
| NoScores | Any | Any | Zero | Reject before segment access. |
| CountOnly | Any | Empty | Zero | Exact total and generation/view; empty hits; no cursor; optional exact aggregation. |
| CountOnly | Any | Noncanonical shape | Any | Reject with the first fixed shape error below. |

**NoScores does not mean `Some(0.0)`.** Internal zero carriers described later are never returned or used to rank positive lexical results.

Legacy is the compatibility/default policy; it is not a promise that typed-only results suddenly receive scores.

### 2.3 Exact validation and errors

Move `has_positive_lexical` from `search/unified.rs` to `contract/result.rs` as a crate-private helper **without changing its algorithm**. Unified execution and demand validation reuse this one implementation; no contract-to-search dependency.

Add one error variant:

~~~rust
InvalidQueryReason::InvalidDemandCombination {
    reason: &'static str,
}
~~~

Use only these exact reason strings:

| Check order | Condition | Exact reason |
|---:|---|---|
| N1 | NoScores and K == 0 | `no-scores requires a positive result window` |
| N2 | NoScores, positive lexical AST, empty sort | `no-scores requires an explicit sort for positive lexical queries` |
| C1 | CountOnly and K != 0 | `count-only requires a zero result window` |
| C2 | CountOnly and nonempty sort | `count-only requires an empty sort` |
| C3 | CountOnly and projection is not exactly Fields(empty) | `count-only requires an empty field projection` |
| C4 | CountOnly and cursor/after present | `count-only does not accept a cursor` |

Add the corresponding existing-style Display handling if an exhaustive match requires it. Do not substitute an execution failure, silent coercion, panic or generic unsupported-operator error.

Implement one crate-private `QueryDemand::validate` receiving query, sort, TopK, projection and a cursor-present boolean. Legacy immediately returns Ok. Within each new mode, checks run in the table's order.

Validation order:

1. Existing query validation.
2. Existing sort validation.
3. Existing TopK budget validation.
4. Existing projection validation.
5. New demand validation.
6. Existing remainder.

For UnifiedRequest, step 5 precedes `ProjectionPlan::compile`. For QueryRequest, it precedes existing aggregation validation and capability negotiation. Existing Legacy ordering remains identical because its step 5 cannot fail. Existing query/sort/projection failures win over an invalid new demand shape.

Do not validate raw AST positivity by compiling/analyzing twice. Expansion and actual execution still use the existing plan.

### 2.4 Cursor identity

Keep `unified_cursor::fingerprint(query, codec, sort)` unchanged. Keep `encode_canonical_query` unchanged: mutation-batch idempotency uses it.

Add `fingerprint_for_demand`:

- Legacy returns the existing fingerprint directly, with identical bytes.
- NoScores returns SHA-256 of these exact concatenated bytes: ASCII `quervant-unified-cursor-demand-v1`; one byte `0x01`; the 32-byte existing fingerprint.
- CountOnly uses the same construction with tag `0x02` if the common preflight computes a fingerprint, but never emits or accepts a continuation cursor.

Use the existing `sha2::{Digest, Sha256}` dependency. No new hash implementation, debug-string encoding, new random identity, serialization, or mutation encoding change.

Pass `scoring = demand == Legacy && has_positive_lexical(query)` to cursor shape validation. NoScores field-sort tokens have `last_score == None`. Cross-demand reuse in either direction fails through existing `CursorSortMismatch`, even if sort/order would happen to match. Snapshot/PIT binding, expiry, query/schema/sort identity and all existing Legacy token fields remain intact.

### 2.5 Batch and sibling contracts

In `search/batch.rs::execute_slot` propagate `demand: query.demand`. All ordinary and pinned batch entry points already pass through this bridge; do not add a second execution path.

- Optional f64→f32 score conversion must preserve None.
- CountOnly may have an ordinary aggregation; count and aggregation concern all matching documents.
- Retain ordinary response/aggregation memory accounting even for an empty hit list.
- An invalid or failing slot follows existing slot-local/fatal batch policy; demand does not redefine that policy.
- Existing lexical, typed, mutation selection, standalone aggregation and storage APIs retain their current contracts. No new demand parameters are added to them.

**Rust source compatibility:** constructor-based callers retain behavior. Complete Rust struct literals require the listed mechanical new field. Do not claim otherwise. Existing benchmark requests remain Legacy; no benchmark variant is introduced.


### 2.6 Complete request-literal migration inventory

A source search at BASE_D finds fourteen complete UnifiedRequest literals across ten files. Update only the demand field as follows; constructor/default/update-style callers already inherit Legacy.

| File, relative to repository root | Complete literals | Prescribed field |
|---|---:|---|
| `crates/quervant-core/src/search/unified.rs` | 4 | `demand: QueryDemand::Legacy` |
| `crates/quervant-core/src/search/batch.rs` | 1 | `demand: query.demand` |
| `crates/quervant-core/tests/pr14a_public_cursor.rs` | 2 | Legacy |
| `crates/quervant-core/tests/pr14_batch_memory.rs` | 1 | Legacy |
| `crates/quervant-core/tests/pr14_storage_vertical.rs` | 1 | Legacy |
| `crates/quervant-core/tests/pr14_bench_remote.rs` | 1 | Legacy |
| `crates/quervant-core/tests/pr14g_remote_zero_get.rs` | 1 | Legacy |
| `crates/quervant-core/tests/pr14_storage_faults.rs` | 1 | Legacy |
| `benchmarks/pr15d/adapters/quervant/src/main.rs` | 1 | Legacy |
| `benchmarks/pr15i_b/selected_probe/src/main.rs` | 1 | Legacy |

Use the existing import groups for QueryDemand; a fully qualified name is also mechanical if necessary to avoid an unused import. Do not change queries, budgets, scores, expected values, benchmark manifests or scenarios in these migrations.

`tests/pr15i_d3_c.rs` uses struct-update syntax inheriting `UnifiedRequest::new` and needs no added field. There is no complete QueryRequest literal outside its own constructor at BASE_D. If fresh inspection contradicts this inventory, apply D01/D04; do not silently choose semantics for another consumer.


## 3. Internal ownership and statistics design

### 3.1 Independent live summary

Add to `search/score.rs`:

~~~rust
#[derive(Debug)]
pub(crate) struct SnapshotLiveSummary {
    n: u64,
    segments: Vec<SegmentLiveSummary>,
}
~~~

Keep the existing `SegmentLiveSummary` fields and their meaning. Add:

~~~rust
pub(crate) fn prepare_live_summary(
    live: &[LiveDocsView<'_>],
) -> SearchResult<SnapshotLiveSummary>;
~~~

Move the current initial `compute_stats` loop into this function mechanically: the same `try_reserve_exact`, checked global n accumulation, count copy, and slot count copy. It must not scan bitmap flags, reopen readers, perform new validation, poll cancellation, or charge work.

Move the existing checked getter to `SnapshotLiveSummary::verified_segment_live_count` with the same two exact errors:

- `snapshot live summary segment index is missing`;
- `snapshot live summary slot count mismatch`.

SnapshotStats owns `live: SnapshotLiveSummary` instead of a bare segment-summary vector. Its existing getter forwards to the new owner; `live_summary()` returns a borrow.

Keep `compute_stats`'s public-to-crate signature unchanged. At its original beginning call `prepare_live_summary`, take n, then execute the existing scoring-field loop unchanged. Preserve iteration order, norm/legacy reconstruction, df aggregation, avgdl arithmetic, IDF preparation, work and cancellation schedule, and error payloads. Return fields plus the live owner.

No persistent cache, extra Arc, mutex, metadata charge, or snapshot owner is added by D. This remains request-local O(number of segments) numeric preparation over C-owned immutable views.

### 3.2 Request-local ownership

Use one private owner in unified execution:

~~~rust
enum PreparedExecutionStats<'a> {
    Scored(SnapshotStats<'a>),
    Unscored(SnapshotLiveSummary),
}
~~~

Selection occurs once per request:

- Legacy always calls the old `compute_stats`, including typed/negative-only requests, preserving behavior.
- NoScores and CountOnly call only `prepare_live_summary`.
- The existing test-only C3 statistic mutation seam applies only to Scored.
- Never manufacture an empty SnapshotStats, fake FieldStats, zero avgdl, disabled IDF, or default norm array to satisfy an old function signature.

Accessors may borrow the live owner and optional real stats. Mode/option consistency is checked at existing private execution boundaries, not by adding an earlier failure to the Legacy path.

### 3.3 Exact strict-term count without BM25

Add exactly one private helper in `score.rs`, `exact_term_doc_frequency`, returning `SearchResult<Option<u64>>`. Inputs are the existing readers/live views, independent live summary, one field ID, one analyzed term, SearchLimits, SearchWork and cancellation.

It is **not** a general query-statistics cache and is never a substitute for final result counting.

Algorithm, in segment order:

1. Call the existing work cancellation check.
2. Check reader doc_count versus corresponding live-view length, using the existing `segment live bitmap length does not match doc count` corruption error.
3. If C says all-live: use the existing charged `lookup_term` against that field's dictionary; absent field/term adds zero. Add dictionary df with checked arithmetic.
4. Otherwise: open only the queried term's postings, convert once to DocFreq, traverse to terminal EOF, charge every decoded frequency through `charge_scanned`, perform the existing doc-ID range check, and add one for each effective-live posting.
5. If an all-live entry's df exceeds that segment's live count, mark the proof unusable. Continue the remaining helper segments; do not hide their errors. A combined df above n also makes the proof unusable.
6. Checked accumulation overflow keeps `ResourceLimit { limit: n, requested: u64::MAX }`. Return Some(df) when usable, otherwise None. None means ordinary generic NoScores execution; its complete queried-postings validation still determines actual corruption.
7. Never consume norms, reconstruct unrelated term lengths, allocate a legacy length map, compute avgdl or IDF, call a scorer, or return BM25 InvalidScore.

Invoke only for NoScores requests satisfying the static strict-ordinal shape, at the current statistics phase **before** B1 ordinal preparation. This occurs at most once per request. If B1 later refuses, keep already incurred count work; do not retry or refund it.

Split the existing strict predicate into its existing static checks and the final cardinality comparison. Legacy obtains df from real FieldStats exactly as before. NoScores obtains the helper's optional df. Retain every prerequisite: standalone request, no cursor, no aggregation, one root term/one analyzed term, positive leaf set {0}, compatible one-field Keyword sort, B1 Ready, and `M > K+1`. No invalid proof or optional refusal can widen admission.

The all-live dictionary count is a route proof under the existing encoded-data contract. Both routes still fully validate/query the term before exposing any candidate. Do not return dictionary df directly as total_hits.

The fixed helper signatures intentionally retain existing execution arguments. Following the repository's current convention, function-local `#[allow(clippy::too_many_arguments)]` is preauthorized only on the four newly prescribed functions `exact_term_doc_frequency`, `evaluate_lexical_unscored_with`, `evaluate_lexical_payload_with` and `visit_strict_term_unscored_with`. Preserve the same existing attribute on the refactored strict core and other existing affected helpers. No other new lint suppression, argument regrouping design or module-wide allowance is authorized.

## 4. Fixed execution changes

### 4.1 Generic materialized evaluator

Keep `execute::evaluate_lexical_with`'s signature as the Legacy wrapper. Add `evaluate_lexical_unscored_with` accepting the independent live summary and no BM25 stats.

Move the current body into a shared const-generic core `evaluate_lexical_payload_with<const SCORES: bool, F>`. Preserve all existing arguments except add `&SnapshotLiveSummary` and replace the required stats argument by `Option<&SnapshotStats>`.

- Old wrapper: `<true>`, real stats, `stats.live_summary()`.
- New wrapper: `<false>`, no stats, real independent summary.
- Keep the same runtime shape guard, complete leaf construction, optional one-term postings enumeration, full fallback N scan, typed/lexical examination charges, callbacks, matched selection and matched reservation.
- Replace the old summary getter with the new owner's getter at **the same location**. Do not perform it earlier in a wrapper.
- At the original scoring phase, true executes the old score-single-term / score-segment branches.
- At that phase, false computes the full matched entry count M and checked `bytes_for_count(M, SCORED_MAP_BYTES_PER_ENTRY)`, then makes one bulk `reserve_with_memory(M, bytes, ...)` at the original scoring boundary. Materialize ascending `(doc_id, +0.0)` carriers from the selected IDs without either scorer. Retain the matched and full-M output Vec buffers; no score BTreeMap is needed in the false branch. Preserve exact checked payloads, memory sink use and cleanup order; do not add a second decoder.
- All buffers are dropped and reservations released in the same order as the current body.

The zero is an internal carrier only. The collector uses include_score=false. Do not clear `positive_lexical` to suppress scoring: polarity and route eligibility still depend on it.

**D retains full-M buffers and logical admissions.** Existing constants are leaf posting 16 bytes, matched entry 48 bytes and scored-result admission 64 bytes. This design does not claim those bytes disappear from the logical budget. F owns the later block/operator change.

### 4.2 Strict evaluator

Extend the existing common strict core to `const SCORES: bool, const DEFERRED: bool`, independent live-summary input, and optional real stats. Retain existing wrapper signatures:

| Wrapper | Consts | Stats | Certificate | Payload |
|---|---|---|---|---|
| Existing eager | true,false | Real | None | Existing score bits |
| Existing deferred | true,true | Real | Existing certificate | Existing validated raw tf |
| New `visit_strict_term_unscored_with` | false,false | None | None | Doc ID/count only; ignore validated raw tf |

Preserve complete `build_leaf_data`, runtime leaf/positive-set validation, N examination charge and polls, per-posting polls, movement of the one posting vector, matched/scored virtual admissions, release order, `ledger.finish()` and callback order.

At the existing certificate-check position reject impossible mode/option combinations using the existing private strict-shape corruption. Do not introduce an earlier Legacy error. Eager rewrite executes only under `SCORES && !DEFERRED`. Unscored keeps the raw validated frequency word untouched; it never calls `field.length`, `bm25_score`, a certificate constructor, or deferred winner finalization.

New callback shape: `(doc_id, matched_count, &mut CandidateBudget) -> SearchResult<()>`. It forwards into the existing ordinal candidate handlers with:

~~~text
score = +0.0
include_score = false
deferred_tf = None
~~~

No per-document trait dispatch or runtime demand switch is introduced.

### 4.3 NoScores collectors

Use const-selected shared collector bodies for scored versus unscored execution; retain old wrappers when needed to keep existing direct tests/signatures valid.

- Compute `scoring = SCORES && !plan.positive_lexical.is_empty()` once.
- Generic body selects scored/unscored evaluator outside the candidate loop, using the same predicate and aggregation closure.
- Strict body selects eager/deferred/unscored visitor outside the candidate loop.
- Preserve selected physical identity, B1 numeric mapping, borrowed-string fallback, key binding/refusal, duplicate handling, exact total increments, sort tuple extraction, geo/JSON sort behavior, cursor comparisons, candidate admission and A projection.
- Preserve all query-shape restrictions on the shipped strict and borrowed-keyword paths.
- NoScores never attempts a deferred-score certificate and never stores deferred_tf.
- NoScores selected hits always have None scores. Its outer `deferred_score` remains None, so `finalize_deferred_entries` is not called.

NoScores excludes only BM25-specific work. All queried term/frequency/phrase validation and applicable candidate/sort/projection work remain real.

### 4.4 CountOnly collector

After common aggregation setup, reader opening, codec checks, C live views, expansion and independent live-summary preparation, branch on CountOnly **before**:

- B1 ordinal preparation;
- heap/prefilter/duplicate-audit construction;
- strict cardinality preparation;
- any candidate/key/sort work;
- cursor selection/finalization.

Create the same shared CandidateBudget, MixedWorkMeter and batch SlotMemoryScope required by membership, geo and aggregation. Do not construct a Top-K state.

For each segment, in existing order:

1. Open ColumnAccess, then JsonAccess.
2. Prepare typed geo membership and its actual memory charges.
3. Do not build geo-sort distances or sort scratch.
4. Invoke the existing `visit_lexical_membership_with`. Its complete leaf build/validation precedes any predicate.
5. Its predicate invokes existing `evaluate_unified`. For a match, invoke existing `typed::visit_aggregate` if requested, then return true.
6. Its match callback checked-adds one to total_hits and returns Continue. Never stop at K0; never return a metadata df instead of enumeration.
7. Drop geo buffers before releasing their charges.

After all segments, perform an explicit final cancellation check, finish aggregation using the existing engine, and return empty selected page, exact total, no cursor, optional aggregation.

At `execute_unified` response construction, CountOnly supplies an empty projection result without calling `project_selected_hits`. Retain ordinary batch response/aggregation byte handoff and generation/view echoes. No partial response is published on any error.

CountOnly reuses an existing non-scoring visitor and still has full decoded leaf postings. It does not add F's bounded block infrastructure.

### 4.5 Fixed new-mode error/work policy

| Work or error source | Legacy | NoScores | CountOnly |
|---|---|---|---|
| Request/schema/cursor validation | Existing | Existing plus demand/cursor rules | Existing plus canonical shape; no cursor accepted |
| Immutable reader/open integrity | Existing | Required | Required |
| C visibility/prepared live | Existing | Required | Required |
| Expansion and complete queried leaf/phrase validation | Existing | Required | Required |
| Unrelated legacy postings read solely for BM25 norm reconstruction | Existing | Omitted | Omitted |
| BM25 norm consumption, avgdl/IDF, scorer error | Existing | Omitted | Omitted |
| Exact effective-live membership | Existing | Required | Required |
| Queried occurrence accounting | Existing | Required | Required |
| N examination and applicable typed work | Existing | Required | Required |
| Matched/scored virtual admissions | Existing | Retained | Absent; existing visitor does not create these results |
| Key resolution, candidate ordering, projection | Existing | Required | Omitted |
| Aggregation | Existing | Existing if requested | Existing if requested |
| Final response memory | Existing | Existing | Existing, including aggregation |
| Partial result after a failure | Never | Never | Never |

Only Legacy must have identical historical error precedence and poll counts. New modes have the explicit reduced-demand contract above. Do not claim every error from unused score/key/projection work must still occur, and do not suppress any error from an operation the new mode actually requires.

A corruption only in an unrelated legacy posting that was formerly touched solely to reconstruct field lengths can remain unread in NoScores/CountOnly. A malformed queried posting/phrase tail must still fail. Ordinary segment-open verification remains unchanged and may reject either kind before query execution.

## 5. Correctness contract and traceability

### 5.1 Observable invariants

| ID | Falsifiable invariant | Implementation | Acceptance |
|---|---|---|---|
| INV01 | Existing constructors/literals select Legacy; accepted Legacy scores, order, errors and cursor bytes remain unchanged. | §§2,3,4 true modes | A01–A03, Q07, unchanged B/C/C2/C3 regressions |
| INV02 | Every successful NoScores hit has score None; requested fields and physical/logical key parity remain exact. | §§2,4.3 | R01, Q01–Q03, B01, I01/RF01 |
| INV03 | NoScores and CountOnly perform zero actual BM25 field preparation, length consumption, IDF and BM25 calls. | §§3,4 | R01, Q01–Q08, positive Legacy controls |
| INV04 | CountOnly returns exact all-match total, no hits/cursor, correct generation/view and requested aggregation. | §4.4 | Q01,Q04,Q05,B01/B02,I01/RF01 |
| INV05 | Strict NoScores preserves valid static eligibility, B1 readiness and exact `M>K+1` guard, including masks. | §3.3,4.2 | S01,Q02,X01 |
| INV06 | Complete required leaf validation for the current segment precedes that segment's candidate processing; no warm certificate hides an unvalidated tail. | §4 | X01,Q06,B regressions |
| INV07 | Current C snapshot ownership and old PIT isolation remain intact across demands and mutations. | §§3,4 | Q02,Q08,I01/RF01,C regressions |
| INV08 | Mode changes cannot reuse a continuation token; Legacy fingerprints remain identical. | §2.4 | A03,Q03,B02,I01/RF01 |
| INV09 | Applicable budgets/cancellation remain enforced; errors release temporary scope and allow later independent requests. | §4.5 | X01,Q05,Q06,B01/B02 |
| INV10 | Batch propagation cannot discard mode, invent scores, or leak a failed slot's retained bytes. | §2.5 | A02,B01/B02 |
| INV11 | Segment codecs, immutable data and publication protocols remain unchanged. | Scope/file map | Diff checks, real reopen/compaction, E/F deferred |
| INV12 | Structural work measurements are real operation counters, not output guesses or timing claims. | §6 | Raw per-attempt records and counts |

### 5.2 State and boundary analysis

Exercise all these states; test IDs below own them.

- Demand: default/explicit Legacy; NoScores; canonical/noncanonical CountOnly.
- Shape: empty snapshot, singleton, absent term, zero matches, single term, multiple analyzed terms, phrase, expansion, Boolean/mixed/negative/typed/neutral.
- Count boundary: `M=K+1` versus `M=K+2`; masks make dictionary physical df differ from effective df.
- Ownership: first use; same-snapshot warm; forced C-local; B certification first/warm; metadata refusal; pinned old snapshot versus mutation/new snapshot/compaction.
- Output: ASC/DESC, equal sort values and key tie-break, missing/null/multivalue, JSON/distance sort, empty/some/source projection where allowed, final/intermediate cursor.
- Failure: invalid demand, malformed queried tail, unrelated legacy posting, required key/sort/projection error, budget exact/one-below, cancellation before/during traversal, batch partial slot outcomes.
- Concurrency: two independent request workers holding the same immutable snapshot; thread-local observation isolation.
- No new publication/transaction state is introduced by D. Existing storage fault/recovery regression remains authoritative.

### 5.3 Failure classification

Every failed mandatory command is classified with evidence as:

1. introduced regression;
2. feature defect;
3. deterministic pre-existing failure, reproduced on BASE_D;
4. evidenced nondeterministic/flaky failure;
5. environment/harness failure.

A green rerun does not erase the first failure. Do not label a failure “unrelated” without classification. Known fixture/API mistakes may be corrected only to implement the fixed fixture/contract; never change the expected answer to match current output.

### 5.4 Pre-implementation correctness worksheet

Before changing executable behavior, write `evidence/correctness-worksheet.md`:

- Map every INV ID to code and named tests.
- Explicitly challenge: NoScores score=None with hidden scoring; disabled strict path; physical df used after delete; cross-mode cursor reuse; K0 reaching heap indexing; CountOnly early-stop; batch dropping demand; norms validation accidentally weakened; late corruption behind key/projection error; Legacy poll/error reordering.
- Confirm the response of each challenge from this plan. Preserve per-segment error order: do not add whole-request postings prevalidation that moves a later segment's posting error ahead of an earlier segment's candidate error.
- If a counterexample is outside the matrix, stop dependent work and request a plan amendment. Continue only independent safe tasks.

Do not run this as a permission checkpoint. When the worksheet agrees with the plan, continue.


## 6. Test observations and RED-first implementation

### 6.1 Observations

Add a private `cfg(test)` module `perf07d_observation` in `search/score.rs` with thread-local scoped observations. No production counter, telemetry, mutex, environment switch or public API.

Record actual operations at their sites:

| Field | Increment site |
|---|---|
| `stats_calls` | Entry into real `compute_stats`. |
| `field_preparations` | Each actual scoring-field iteration inside compute_stats. |
| `persisted_norm_sources` | Each real Some(norms) branch during BM25 preparation. |
| `legacy_reconstructions` | Each real None(norms) reconstruction branch. |
| `length_lookups` | Entry into `FieldStats::length`. |
| `strict_df_calls` | Entry into the new exact-term count helper. |

Provide a scoped guard with saved/restored prior state and `reset/counts` for the current thread. Reset counts, not active fault arms. Nested guards and unwind must restore the previous observation state. Existing IDF and actual BM25-call counters remain authoritative for their operations.

Define a test-only `score_activity` tuple from actual observations in this fixed order: `(stats_calls, field_preparations, persisted_norm_sources, legacy_reconstructions, length_lookups, idf_count, bm25_calls)`. Every new-mode assertion of “zero BM25 work” below means this complete seven-element tuple equals `(0,0,0,0,0,0,0)`. `strict_df_calls` is deliberately separate because eligible NoScores needs its cardinality proof. R01 retains its specified three-element first assertion, followed by the complete zero-activity check.

Reuse existing route/evaluator/callback, B positional/certificate, C decode/intersection/recount, projection/key, work and batch-memory observations. Add only a test-scoped count of actual CountOnly requests and actual CountOnly match callbacks in unified execution when needed to prove that path. Any new counter is incremented at the operation, not from the request mode or expected M.

For CountOnly non-access assertions, use the existing key/projection observations plus actual deliberate lazy-corruption probes. A counter set to zero by the demand branch is not proof.

For every measured attempt:

1. Reset observations.
2. Execute exactly one request.
3. Snapshot observations immediately, before any recovery, full-reader probe or scalar oracle evaluation.
4. Check that request's complete response/error and those same counts.
5. Then run separately labelled probes/recovery.

Record measured counts as numbers in the evidence, not “unchanged” or “as expected.”

### 6.2 R01 immutable RED witness

Place `perf07d_r01_no_score_omits_bm25_preparation` inside existing `search::unified::c2_tests`. Reuse `Fixture`, `body_documents(12)`, `term_body()`, doc_id ASC request helper, and `exact_set_config_threshold_one()`.

Fixture: one committed segment; body tf is `1 + i % 4` and gamma count `i % 5`; total alpha frequency 30; total field length 51; n=df=12; K3; projection exactly doc_id. Use one Legacy request to prime B/C and ordinal state. Validate its literal result and score bits. Reset D/IDF/BM25 observations. Execute the otherwise identical request with NoScores.

The **first new-mechanism assertion**, before checking None scores, is:

~~~rust
assert_eq!(
    (
        observed.field_preparations,
        idf_observation::count(),
        c3_score_observation::calls(),
    ),
    (0, 0, 0),
    "PERF07D R01 no-score warm preparation"
);
~~~

Final response oracle:

- total_hits 12;
- keys `doc000000`, `doc000001`, `doc000002` in that order;
- each field list exactly the doc_id projection for that key;
- generation Some(1), view 0, no aggregation;
- continuation present, same snapshot binding, last key doc000002, one Keyword sort value doc000002, last_score None;
- all returned scores None;
- stats_calls, norm-source/reconstruction and length-lookup counts zero;
- strict_df_calls 1; one strict route; three selected hits; no deferred certificate or winner scoring.

### 6.3 Exact RED sequence

1. Before optimization, add only the API scaffolding: demand enum/fields/defaults/count constructors/reexports, batch field copy and mechanical literal migrations. The existing collector still ignores demand and executes its current Legacy path. Do **not** add a separate emulation hook or change output scores for RED.
2. Add the test-only operation observations and R01 only. No other new D test body yet.
3. Commit this compilable state as RED_D. It is intentionally not a deliverable implementation.
4. Execute the exact R01 command through the recorder.
5. Require a real test failure: exit 101, one selected, one failed, exact assertion label above, actual tuple **(1,1,3)** versus **(0,0,0)**. Compilation failure, absent match, unrelated panic or different counter tuple is not RED acceptance.
6. Archive the complete raw output, receipt, full RED commit ID/tree, raw Git commit object and full-index BASE_D→RED_D patch. Verify the archived commit hashes to RED_D and the patch reconstructs the recorded tree in an isolated index. Use Git/hashlib, not custom hashing.
7. Freeze R01's function source bytes. Its final assertions must not change. The API scaffolding has no “bridge switch” to leave behind: subsequent implementation makes the real demand field effective.
8. Implement §§2–4 and the remaining tests. Final R01 must pass unchanged.

RED is a proof that the structural witness detects the old work, not a benchmark. If the exact intended RED does not occur, stop the dependent optimization gate and explain the discrepancy; do not change the expected tuple or move the assertion to obtain a convenient failure.

## 7. Deterministic test matrix

### 7.1 Exact body inventory

Add **16 library test bodies** and the two integration bodies in §8. Helpers are not additional tests. Keep existing test bodies/oracles unchanged except the exact public-literal migration or direct private-owner field access required by §3.

| ID | Fully qualified test name |
|---|---|
| A01 | `contract::result::tests::perf07d_a01_demand_validation_matrix` |
| A02 | `contract::batch::tests::perf07d_a02_batch_demand_defaults_and_validation` |
| A03 | `search::unified_cursor::tests::perf07d_a03_demand_fingerprint_binding` |
| S01 | `search::score::tests::perf07d_s01_live_summary_and_strict_cardinality` |
| R01 | `search::unified::c2_tests::perf07d_r01_no_score_omits_bm25_preparation` |
| X01 | `search::execute::c2_physical_tests::perf07d_x01_unscored_shape_validation_and_ledger` |
| Q01 | `search::unified::c2_tests::perf07d_q01_query_demand_differential_matrix` |
| Q02 | `search::unified::c2_tests::perf07d_q02_strict_routes_masks_and_refusals` |
| Q03 | `search::unified::c2_tests::perf07d_q03_sort_projection_and_cursor_matrix` |
| Q04 | `search::unified::c2_tests::perf07d_q04_count_only_and_aggregation` |
| Q05 | `search::unified::c2_tests::perf07d_q05_limits_cancellation_and_recovery` |
| Q06 | `search::unified::c2_tests::perf07d_q06_corruption_and_error_precedence` |
| Q07 | `search::unified::c2_tests::perf07d_q07_legacy_norms_and_sibling_contracts` |
| Q08 | `search::unified::c2_tests::perf07d_q08_empty_singleton_and_concurrent_owners` |
| B01 | `search::batch::tests::perf07d_b01_mixed_demands_and_slot_memory` |
| B02 | `search::batch::tests::perf07d_b02_pinned_cursor_demand_and_budget` |

Default library inventory: **1268→1284**. All-feature library inventory: **1310→1326**. Physical target: **17→18**. RustFS target: **4→5**. Exactly 16 library names contain `perf07d_`. Enumerate names with `--list` and compare sets; do not infer the inventory from a substring's advertised count.

Existing C remains exactly 14 named library bodies; B remains 20. Existing ignored tests stay ignored. New library and filesystem tests are not ignored; the new RustFS body uses the target's existing real-service ignore convention.

### 7.2 A01/A02 — API, validation and defaults

A01 uses existing result-test schemas and pure validation. Cover all these named rows:

- Legacy default constructor versus explicit Legacy equality.
- NoScores positive Term + empty sort: N2.
- NoScores positive Term + valid field sort: accepted.
- NoScores Phrase, Prefix, Glob, Regex and Fuzzy + empty sort: N2 for each.
- NoScores And/Or containing a positive lexical term + empty sort: N2.
- NoScores Not(term) + empty sort: accepted.
- NoScores Not(Not(term)) + empty sort: N2.
- NoScores typed-only range and MatchAll + empty sort: accepted.
- NoScores K0 with otherwise valid explicit sort: N1.
- NoScores K0 plus positive lexical/empty sort: N1 wins.
- Canonical CountOnly factory shape and clone/equality.
- CountOnly one violation at a time: K1, sort, Source, nonempty Fields, cursor-present.
- CountOnly all violations simultaneously: C1; restore K then C2; restore sort then C3; restore projection then C4.
- Legacy remains unaffected by these demand-specific checks.

Test the actual pure helper for cursor-present shape without manufacturing an invalid public token. Full token behavior belongs to Q03/B02.

A02 verifies QueryRequest constructor defaults and canonical count shape, ordinary and pinned validators, aggregation compatibility, and old validation precedence. Fixed competing cases: invalid query + N2 returns the old query error; NoScores K0 plus a nonempty explicit sort on unknown field `missing_sort` returns `InvalidQueryReason::InvalidSortField { field: "missing_sort" }` before N1; unstored projection + N2 returns the old projection error; canonical CountOnly plus invalid aggregation returns the existing aggregation error. N2 requires an empty sort, so it cannot be combined with an unknown sort field. No cursor may be accepted by CountOnly merely because a PIT matches.

### 7.3 A03 — Independent cursor golden values

Use empty contract schema, builtin resolved bindings, its real CodecSchema, Query::MatchAll and empty Sort. All are valid existing constructors.

The old encoding is the ASCII v1 domain, MatchAll tag 1, zero schema-field count as u64 little endian, zero sort-field count as u64 little endian. Assert these literal hex digests:

| Mode | Digest |
|---|---|
| Legacy | `518ac39c1a7207579dea44f68b2f9c70246b82c82556025dbd7a8d2582220016` |
| NoScores | `9bf02c360cda4a825d37cf55725c5f20e325fa683502daa80140a54f1cb6481d` |
| CountOnly internal fingerprint | `75885ae994870962ef8541b3d0450c28fb2292ee5d3de84f4e23b7ae14e0bfb2` |

These values were independently calculated from the specified byte sequence using Python hashlib. Compare byte arrays or a test-local hex formatter; do not add a hex dependency. Also assert deterministic repetition and distinct modes. Existing canonical query encoding tests remain unchanged and green.

### 7.4 S01 — Summary and strict cardinality

Reuse `golden.seg` and `golden_norms.seg` as the existing score tests do. They each have two documents containing title/hello. Use `LiveDocsView::from_test_flags` only as the existing test adapter; real reader/postings implementations remain in use.

Run the eight crossed rows: each of legacy/norms fixtures × masks [TT, TF, FT, FF]. Expected n/df respectively 2/2,1/1,1/1,0/0. Run an absent term in the same four masks for each fixture: df0. Run mixed readers with masks TT/FT: n3, df3. No BM25 preparation, length reconstruction, IDF or scorer call occurs in any helper row.

Exercise summary missing-index and wrong-slot-count errors with their exact strings. Preserve existing summary overflow validation by constructing only the numeric private summary where needed; do not allocate u64::MAX flags.

For invalid dictionary proof, use the existing checksum-valid copied-container dictionary helper pattern to make the title/hello declared df exactly3, exceeding that segment's two slots without changing the query's underlying data. If the ordinary reader rejects the metadata first, assert that rejection and test the same comparison through a private numeric helper immediately around the documented df comparison, with segment_live=2 and df2 accepted/df3 declined; do not weaken reader validation to reach it. Record which boundary is authoritative. All ordinary valid-reader rows still must run. This is the sole allowed validation-location alternative for this case.

### 7.5 X01 — Private evaluator boundaries

Reuse existing `c2_physical_tests` fixture and corruption helpers. Invoke the new unscored wrappers with real prepared summaries, real leaf expansion and the existing CandidateBudget.

Required rows:

1. Valid strict single term, zero matches: no callbacks, zero scorer/IDF/length operations, ledger released.
2. Valid strict single term, three matches: callbacks in physical order with matched_count3, same retained posting allocation, no deferred payload, zero scoring.
3. Invalid leaf shape (two terms).
4. Invalid positive set (empty).
5. Invalid summary index.
6. Invalid summary slot count.
7. Late queried zero-frequency fault + a callback that would otherwise fail: queried corruption wins and callback count0.
8. Valid generic unscored match with exact ledger cap; identical IDs as the scored wrapper after discarding scores, but zero scorer calls.

Rows3/4 retain the existing `single-term postings eligibility mismatch` typed corruption. Rows5/6 retain the summary errors and occur at the same execution position as their Legacy equivalents. Verify budget release after failures with the existing ledger observation/assertion facilities. Do not expose private production APIs just for tests or instantiate fake FieldStats.

### 7.6 Q01 — Independent membership and score oracles

Use existing `c2_tests::document(i)` for i0..19, committed as two segments i0..9 and i10..19. Key/doc_id is `doc%06d`, n=i; grp/common on every row; body is “alpha beta” on even i and “gamma delta” on odd i.

Projection is exactly [doc_id, body, n], in that order. K3; explicit doc_id ASC/DESC. Canonical CountOnly has no output shape.

| Row | Query | Literal matching indices | Total |
|---|---|---|---:|
| 1 | grp/common | 0..19 | 20 |
| 2 | body/alpha | 0,2,4,6,8,10,12,14,16,18 | 10 |
| 3 | phrase alpha beta | same evens | 10 |
| 4 | phrase beta alpha | empty | 0 |
| 5 | prefix body/alp | same evens | 10 |
| 6 | Or(body/alpha, body/gamma) | 0..19 | 20 |
| 7 | And(body/alpha, n>=10) | 10,12,14,16,18 | 5 |
| 8 | Not(body/alpha) | 1,3,5,7,9,11,13,15,17,19 | 10 |
| 9 | n>=10 | 10..19 | 10 |
| 10 | MatchAll | 0..19 | 20 |

Per row execute Legacy ASC, Legacy DESC, NoScores ASC, NoScores DESC, CountOnly. Repeat all 50 requests on the same snapshot: **50 primary +50 repeat =100**.

Every request checks literal total, generation Some(2), view0 and no aggregation. Every returned hit checks exact key, complete ordered projection and score policy. Each page checks cursor absence/presence, exact binding, last key, sort tuple and last_score. CountOnly always checks empty hits and no cursor.

Legacy scalar score facts:

- grp/common: tf1,df20,n20,dl1,avgdl1.
- body alpha/gamma: tf1,df10,n20,dl2,avgdl2.
- phrase alpha beta: add the two frozen scalar term contributions in the existing order.
- pure-negative, typed-only, MatchAll: None.

Reuse the existing frozen scalar oracle, not production FieldStats. Assert f64 bits. Positive Legacy rows with matches prove nonzero actual preparation/score work; new modes prove the complete seven-element score_activity tuple is zero. For the no-match positive phrase, preparation may be positive while scorer calls are zero; do not assert “every positive query scores a hit.”

Compare NoScores results to the literal oracle and to Legacy with scores omitted. Compare cursor public fields separately across modes; their fingerprints intentionally differ. Within one mode, repeat responses are fully equal.

### 7.7 Q02 — Strict route, masks and optional fallbacks

Use K3, grp/common, one sortable doc_id Keyword, default limits and exact-set threshold1. Fresh fixtures for M=0,1,3,4,5 contain `documents(M)` followed by `other_documents(2,M)` in one commit, so the two nonmatching keys are M and M+1 and N=M+2. Legacy scalar facts are tf1, dfM, nM+2, dl1, avgdl1.

Run Legacy and NoScores once for each row. Expected strict route only for M5; M4 equals K+1 and must stay generic. Assert exact total, selected keys/projection, cursor, complete Legacy score bits and NoScores None. NoScores strict helper returns the applicable M; score preparation/calls stay zero.

Add a real writer mask: initially ten matching documents0..9, retain `fixture.index.pin()` as the old PIT, delete exactly keys doc000000 through doc000005 using the real writer's MutationRequest API and commit once. Obtain the new snapshot with that writer's first `refresh()` after commit, generationSome(2)/view0; the original Index handle remains a read-only old view. Run NoScores and CountOnly on old and new snapshots, four requests. On new snapshot the exact matching keys are6,7,8,9, total4; M4 must not be inferred as physical10 and K3 stays generic. Old PIT generationSome(1)/view0,total10 and keys0..9 remain, with the NoScores request strict. CountOnly performs no strict-df helper or ordinal preparation.

For M12, add five independent control rows, each with a fresh single-segment fixture and NoScores grp/common, doc_id ASC K3, complete [doc_id,body,n] projection. Each checks total12, keys0,1,2, None scores and the complete continuation. The controls are:

1. Existing `ForceLegacy`: scoreless generic execution. Drop the scoped control and repeat on the same snapshot; the healthy request is eligible for strict execution.
2. Existing B `ForceValidation`: first prime B with one ordinary grp/common DocFreq traversal through terminal EOF on the same owner, counted as a reader setup probe. Reset observations. The forced request performs60 positional varint reads/60 positional bytes for the12 valid matches. Drop the scoped control and repeat on the same snapshot; expect zero positional reads/bytes and a certificate hit.
3. Existing C `ForceCLocal`: first prime C with one real `prepared_effective_live_docs(0,&guard)` setup probe. Reset observations. This single unmasked segment gives forced `(decode_flags,intersection_flags,recount_visits)=(12,0,0)` and normal repeat `(0,0,0)`. Drop the control for that repeat; exact result and same-mode work/cancellation contract remain unchanged.
4. **Actual B1 admission refusal:** copy the committed M12 segment with `CopiedSegment::parse`. Make a fresh permissive `p07a_snapshot` with metadata cap256*1024*1024; acquire its one real guard and call `prepared_effective_live_docs(0,&guard)`, but perform no query, postings, key or ordinal preparation. Record its actual `metadata_used()` as U and physical live-cache retained capacity. Use the existing C-R04 test-pressure pattern: obtain `metadata_budget_handle()`, let cap be that budget's actual limit, reserve exactly `cap-U` through `crate::segment::metadata::MetadataMeter::reserve`, and assert total usage equals cap. With the already admitted guard call real `prepare_keyword_ordinals` on doc_id and assert exactly `NotAvailable(ResourceBudget)`. Drop the pressure reservation, assert usage returns to U, and make a second real ordinal setup call; the sticky result remains ResourceBudget with usage U. Drop setup handles and reset observations. The primary NoScores search must succeed with B2 preparation1/fallback1/Ready0 and generic route while normal memory is available again. Its one healthy comparison uses a **new identical permissive snapshot**, where Ready and strict execution must occur. The refusal formula is precisely cap-U after reader/live admission; do not rebuild a reader with cap=retained U, because construction has a larger transient admission peak. Do not tune a budget from failed query output or use private registry-size estimates.
5. **Actual B3 allocation refusal:** use a fresh M12 native fixture with existing `linear_config()`, specifically for this row. Exact-set configuration skips the intended key-directory binding and must not be used. Install the existing `B3ProbeReset` and one `BeforeHashAllocation` callback returning `RefuseAllocation`. Assert fired1, build_attempts1, directory_builds0, preflight_fallbacks1, owned_key_fallback_segments[0], strict route1, strict evaluator1 and callbacks12, with the full literal response. Clear/drop the probe. Refusal is sticky on that verified owner, so the one healthy comparison uses a **new identical fresh fixture**, same linear_config, no probe; require its ordinary successful directory preparation and exact response.

The last two controls exercise real admission/refusal paths; the B3 failure source is explicitly an existing test-only allocation-refusal injection. Do not add a production fallback switch. Record U/capacity and the exact observations before any healthy comparison. If the prescribed construction no longer establishes its condition, stop that gate rather than replace it with forced Legacy.

The B1 copied snapshots created through `p07a_snapshot` have generationNone/view0; assert that identity and each snapshot's own token binding. Native one-commit B3 fixtures have generationSome(1)/view0. Compare literal result content across fresh owners, not opaque cursor equality across different snapshots.

Do not cross-product independent controls. Q02 has exactly24 search calls: ten initial requests, four masked requests, five control requests and five healthy comparisons. Three comparisons reuse their snapshot; the two sticky-refusal comparisons use fresh owners. Separately enumerate the B certification, C live, B1 mandatory-reader/live and two ordinal setup probes; they are not searches. Reset observations after setup and capture primaries before comparisons.

### 7.8 Q03 — Sort, projection and cursor matrix

Eight real documents based on `document(i)`, two four-document commits, all grp/common. Modify rank and tag exactly:

| i | rank | tag |
|---:|---|---|
| 0 | b | [b,a] |
| 1 | a | [a,z] |
| 2 | a | [a] |
| 3 | Absent | Absent |
| 4 | ExplicitNull | ExplicitNull |
| 5 | é | Empty |
| 6 | z | [é,z] |
| 7 | Absent | [b,b] |

Keep projection [doc_id,n]; rank/tag are not stored in this schema. Inspect their actual sort tuple through the cursor.

| Sort | Complete literal order |
|---|---|
| rank ASC, missing last | 1,2,0,6,5,4,3,7 |
| rank DESC, missing last | 5,6,0,1,2,4,3,7 |
| rank ASC, missing first | 3,7,4,1,2,0,6,5 |
| rank DESC, missing first | 3,7,4,5,6,0,1,2 |
| tag MIN ASC, missing last | 0,1,2,7,6,4,3,5 |
| tag MAX DESC, missing first | 3,5,4,6,1,0,7,2 |

K2, exactly four pages for each sort and Legacy/NoScores: **48 successful requests,96 per-hit checks,36 continuation checks**. Fixed page loop, two hits per page, first three cursors present and fourth absent; validate complete tuples including Missing/Null, last key, binding and last_score None.

Use an actual first-page token for two additional attempts, Legacy→NoScores and NoScores→Legacy: exact CursorSortMismatch, no reader/scoring work. Preserve existing snapshot/query/sort mismatch checks.

Add four first-page requests, two demand modes for each of:

- existing JSON numeric sort over `js.n`: ASC expected0,1,2 at K3;
- existing geo-distance sort from the fixture's point for document0: ASC expected0,1,2 at K3.

Use `SortField::new("js", Asc).with_json_path(JsonPathExpr::parse("$.n").expect("path"))` for JSON and `SortField::geo_distance("loc", GeoPoint::new(1.0,2.0).expect("point"), Asc)` for distance. JSON's cursor tuple is exactly Value(I64(2)); distance's cursor tuple is Value(F64(222.25468639007658)), absolute tolerance1e-6 metres. The latter literal was independently calculated using spherical law of cosines at high precision with radius6371008.8 and the fixture's longitude delta0.002 degrees/latitude2 degrees; do not add a dependency or compute the expected answer with production haversine. Both requests check full [doc_id,n] projection, total8, Some(2)/view0, no aggregation, last key doc000002 and last_score None. New-mode scores remain None. These four additional calls have12 hit checks and4 continuation checks, separate from the 48-page matrix.

### 7.9 Q04 — CountOnly and exact aggregation

On Q01's 20-document corpus, query And(body/alpha,n>=10), literal matches10,12,14,16,18.

Execute Legacy field-sort, NoScores field-sort and CountOnly with each aggregation:

1. Global Count: 5.
2. Global Sum(n): 70.
3. Group by columnar n with Count and Sum(n): exactly five groups in numeric order10,12,14,16,18, each count1 and sum equal to its n. Do not group by grp: the reused fixture's grp is not columnar.

Invoke the existing crate-private `UnifiedSearcher::search_with_batch_aggregation_retained` with `Some(&aggregation)` and a fresh high-budget `BatchExecutionMeter` for each request; use its current argument order and release the returned retained bytes after assertions. This seam returns UnifiedResponse with generation/view and already exercises the actual aggregation path. Do not invent an aggregation argument for public `search`. Use the current Aggregation API and existing exact group assertions; no new aggregate implementation. This is nine requests, each with literal total5 and exact group/value shape. Hit-bearing modes return keys10,12,14 at K3; CountOnly returns no hits/cursor. Snapshot identity remains Some(2)/view0. Every new-mode attempt has zero BM25 work.

Add six identity/non-access case groups with nine query attempts:

1. CountOnly MatchAll on empty index: total0, one attempt.
2. CountOnly grp/common on a native singleton document0: total1, one attempt.
3. CountOnly absent term on that singleton: total0, one attempt.
4. Delete document0 through the real writer and commit; CountOnly grp/common: total0, one attempt.
5. On a separate singleton document0 fixture, hold an old PIT, upsert the same key with grp changed to "other" while preserving other fields, and commit once. Three attempts: new CountOnly MatchAll gives1; new CountOnly grp/common gives0; held-old CountOnly grp/common gives1.
6. Use the existing native32-document copied-container fixture required by `u12_corrupt_doc_key`, and corrupt record0 with that helper. Prove ordinary reader admission succeeds and a separate unmetered `doc_keys()` probe returns `SegmentError::InvalidUtf8 { context: "doc key" }`. Two attempts on an independent query snapshot of those bytes: CountOnly MatchAll succeeds with total32, no keys/projection work; NoScores MatchAll, doc_id ASC K3, [doc_id,body,n] projection fails with `SearchError::Segment(InvalidUtf8 { context: "doc key" })` when the selected key is demanded. Do not use a12-document input with the fixed32-record fault helper.

Q04 therefore has18 query attempts: nine aggregation cases and nine edge/non-access attempts, plus the one separately counted ordinary key probe. Every successful CountOnly response has empty hits/cursor, no aggregation except the nine explicitly aggregated cases, and the expected fixture snapshot identity. The key probe does not warm the independent query snapshot. Do not bypass ordinary reader validation to construct the non-access case.

### 7.10 Q05 — Exact resource boundaries and cancellation

Use a dedicated two-field schema: indexed/stored Text body with the existing analyzer, and unindexed stored/columnar single Keyword doc_id. Twelve documents use body tf `1+i%4` and gamma count `i%5`, with nine-byte keys/doc_id values doc000000 through doc000011. This is **one scoring field**, not a literally one-field schema. Use doc_id ASC, K10 and exactly `Projection::Fields(vec!["doc_id".into()])` for NoScores; canonical CountOnly for count. Source projection is not an alternative for this fixed byte-boundary test.

Fixed formula: twelve postings ×16 bytes; NoScores additionally admits twelve matched entries ×48 and twelve result entries ×64. Thus:

| Demand | Entries: one-below / exact | Bytes: one-below / exact | Scanned occurrences: one-below / exact |
|---|---|---|---|
| NoScores | 35 fails requested36 /36 passes | 1535 fails requested1536 /1536 passes | 29 fails requested30 /30 passes |
| CountOnly | 11 fails requested12 /12 passes | 191 fails requested192 /192 passes | 29 fails requested30 /30 passes |

For each mode run one high-budget control. For each of the three resources: one-below failure, immediate high-budget recovery, exact-boundary success. Other limits remain high for that dimension. **Ten requests per mode,20 total.** Assert the exact ResourceLimit payload and complete healthy response. CountOnly total12/hits0/cursorNone; NoScores first ten literal keys/projections, total12, continuation, None scores. Record each primary before recovery.

Cancellation uses the existing CancelAfter on the same twelve-document fixture with high budgets and B already certified. For each new demand independently:

1. Healthy NoScores/CountOnly probe measures P, require 1<=P<=4096.
2. A C-forced-local healthy probe must have the same P as normal warm execution; C does not add cancellation polls.
3. For each cancel_at1..P, run warm normal and forced-C-local; require Cancelled, no returned partial response, zero BM25 work and matching same-mode poll count.
4. cancel_atP+1 succeeds in both regimes with the complete literal oracle.
5. Exactly two already-cancelled requests per mode, one normal and one forced-C-local, return Cancelled; record actual earlier preflight observations without claiming a new poll position.
6. One final healthy recovery per mode.

Record actual P. Cancellation contributes `2P+7` requests per mode: two probes,2P cancelling attempts, two P+1 successes, two already-cancelled attempts and one final recovery. Including the20 fixed resource-boundary attempts, Q05 has exactly `34 + 2*(P_NoScores + P_CountOnly)` query attempts. Any direct-reader certification probes are separately labelled and excluded. Do not require P equality between Legacy, NoScores and CountOnly. If the shared existing cancellation implementation violates the same-mode cache parity, retain failure and stop the affected gate; do not drop a poll or invent a cancellation exception.

### 7.11 Q06 — Real-byte corruption and competing failures

Reuse the existing B/C2 32-document copied-container fixture: queried term matches physical docs0..29; docs30/31 are nonmatches. K3 leaves doc29 outside returned winners. Preserve container checksums with the existing builder. Each mutated input gets a separate unmetered ordinary-reader probe to establish the exact real fault; probes are counted separately from searches.

For each of NoScores and CountOnly, run these four rows twice on the same corrupt snapshot:

| Row | Bytes changed | Required error |
|---|---|---|
| F | Queried doc29 frequency zero | `SearchError::Segment(ZeroFrequency { doc_id: 29 })` |
| P | Queried doc29 position length zero | `SearchError::Segment(Corrupt { context: "postings", detail: "zero position length" })` |
| F+D | F plus lazy invalid UTF-8 key0 | F wins before any candidate/key callback. |
| P+D | P plus lazy invalid UTF-8 key0 | P wins before any candidate/key callback. |

No new certificate publishes after the error; no BM25 work. This is16 primary searches and8 pristine recoveries, one recovery per row/mode after its two attempts.

Add these six competing primaries: each of the two modes × three rows:

- eager malformed Keyword column + P+D: exact `SearchError::Index(IndexError::Segment(InvalidUtf8 { context: "keyword" }))`; zero postings/candidate activity;
- occurrence cap5 + P: exact ResourceLimit5/requested6, with30 positional varint reads before the cap stops traversal;
- P with an absent query: ordinary reader admission succeeds and the unqueried postings fault remains untouched; literal empty response/count. Do not claim that only a checksum certifies an unqueried list.

Run one healthy recovery after each of these six primaries. Preserve the categories explicitly: the four-row block has24 searches, the competing block12, total36 searches, plus separately enumerated ordinary probes.

Add one phrase-specific pair on a valid fixture: cold and warm NoScores phrase still perform actual positional work and return literal phrase matches. This makes38 search attempts in Q06, with ordinary probes counted separately. B certification never turns a phrase into DocFreq-only access.

The malformed-column test deliberately fails CountOnly too: column decoding is an existing reader-admission boundary, even though count does not sort. Do not weaken reader validation.

### 7.12 Q07 — Legacy norms and unchanged siblings

Keep the existing golden files in S01's direct-reader tests. For this query-level test use the known native C2 schema/analyzer, avoiding any invented mapping between a golden codec schema and a public query schema. Build native segments from document0..5 and document6..11 in separate commits; copy both with `CopiedSegment::parse`.

For the first copy remove exactly `SectionKind::FieldNorms` from `sections` and exactly `(FEATURE_FIELD_NORMS,1)` from `required`; assert that each existed once. Preserve all other required/optional features, sections, flags, aux bytes and document count. Rebuild with the existing container builder and construct SegmentMeta from the updated feature list and content descriptor, as `p07a_multi_snapshot` already does. The ordinary reader must open it, expose an unchanged codec/schema and report `field_norms().is_none()`. Removing only the section is invalid: reader admission requires feature/section agreement. The second copy stays byte-identical and must report Some(norms).

Run Legacy, NoScores and CountOnly against three actual-reader topologies: first legacy copy alone (keys0..5,total6), second normed copy alone (keys6..11,total6), and both distinct-key copies (keys0..11,total12). Query grp/common; hit-bearing requests use doc_id ASC K3 with [doc_id,body,n] projection. Legacy scalar facts are tf1,df=n,dl1,avgdl1 with n6 or12. All nine requests check exact keys/projection/count/cursor/score policy and the identity exposed by the test snapshot. Legacy must show real reconstruction for the legacy-only and mixed cases; new demands must show zero statistics preparation, reconstruction, IDF and scoring for every topology. This is a format-compatible test fixture, not a production codec or capability change.

Use current scoped `StatFaultArm` values DfAboveN and MissingIdf on the native positive control. Legacy must expose its existing typed scorer failure; NoScores and CountOnly execute correctly without applying or reading BM25 stats. Label these INJECTED_SHARED_STATS, not persisted corruption.

Also prove the precise omitted legacy-work error boundary with real bytes. Use the existing32-document U12 corpus: grp/common matches0..29; grp/other matches30/31. Remove FieldNorms and its required feature together using the recipe above, then call the existing `u12_corrupt_final_posting` on common to zero doc29's frequency. Rebuild checksums/meta. On separate ordinary reader probes, require successful admission, exact ZeroFrequency29 from common, and the two valid other postings (docs30/31, frequency1 each) followed by EOF. Use independent query snapshots of those bytes for exactly three additional labelled attempts, all querying grp/other: Legacy fails `SearchError::Segment(ZeroFrequency { doc_id: 29 })` while reconstructing the whole grp length map; NoScores doc_id ASC K3 returns exactly keys30/31, total2, complete [doc_id,body,n] projection, None scores and no cursor; CountOnly returns total2, no hits/cursor. New modes must leave common unread. These probes are not searches. This row establishes §4.5's intentional omitted-work boundary; do not replace it with the injected statistics faults or an absent query.

Direct sibling checks, on healthy native data:

- Direct LexicalSearcher returns the existing scalar bitwise scores and total/order.
- Direct TypedSearcher returns its established typed result and cursor semantics.
- `select_keys` returns the same exact complete key set/limit outcome and still invokes real statistics. Its FD-04 behavior is intentionally retained.
- Explicit Legacy versus default UnifiedRequest: complete response equality, including scores and cursor.
- Existing B/C/C2/C3 assertions run unchanged as regression evidence.

This test is not permission to change sibling entry points to accept demand.

### 7.13 Q08 — Empty/singleton and concurrent owners

On real MemoryDirectory writer snapshots, run both new modes for empty snapshot, singleton match, singleton absent term, and a snapshot after deleting the singleton. Expected totals0,1,0,0; exact hit/None score policy; generation/view echoes come from the known commit schedule; no phantom cursor.

Share one immutable 20-document snapshot among exactly two worker threads. Each thread creates its own searcher and observation scope, runs NoScores grp/common ASC K3 then CountOnly grp/common. Expected literal total20 and new-mode zero BM25 work in each worker. Join workers after their own scopes have dropped. No new lock control or timing assertion is introduced. After joins, one parent-thread Legacy request still yields its normal scores and thread-local observation independence. Q08 has exactly13 search calls: eight edge requests, four worker requests and one parent control.

### 7.14 B01 — Demand propagation, slot isolation and memory

Add one test-only fixture builder inside `search::batch::tests`; this module currently has no native-index fixture. Reuse the production APIs and construction pattern from `tests/pr14_common/mod.rs` and the C2 fixture, without importing an integration-test module into production. Build a real MemoryDirectory index with three fields: body Text indexed/stored with standard_folded analyzer, doc_id single Keyword unindexed/stored/columnar, n single I64 unindexed/stored/columnar. Create docs0..19 with nine-byte doc%06d key/doc_id, n=i, even body "alpha beta", odd body "gamma delta"; commit0..9 and10..19 separately, then open_existing on the same directory. Return the directory Arc, schema, registry and Index so B02 can mutate/reopen it. No new production fixture API.

One ordinary five-slot batch, in this fixed order:

1. Legacy body/alpha, doc_id ASC K3, complete [doc_id,body,n] projection.
2. NoScores, same query/sort/K/projection.
3. CountOnly body/alpha with global Count aggregation.
4. Invalid NoScores positive lexical + empty sort.
5. CountOnly MatchAll.

Expected totals10,10,10,error,20. Slots1/2 keys0,2,4 with literal projections; slot1 exact existing f32 conversion of scalar score; slot2 None; slots3/5 empty hits/cursor; slot3 count10. Slot4 has N2's exact InvalidDemandCombination and does not corrupt slot5.

Use existing `BudgetPolicy::new` with ceilings for QueriesPerBatch64, BatchAggregate2^32, BatchMemoryBytes2^30 and the stated response ceiling; no limits are silently omitted. Since this is an unpinned batch, public continuations are absent.

Let F be measured `size_of::<FieldValues>() as u64`. Independently derive the logical public response bytes: the three projected fields cost75+F,74+F,65+F; one hit costs255+3F; each three-hit slot costs797+9F. The global Count aggregation has one key[0], no components, metrics[Count(10)], no frequencies, and costs89 bytes; slot3 therefore costs121. Slot5 costs32 and the invalid slot4 costs0. The full successful payload ceiling is exactly **R=1747+18F**.

Run the five-slot batch at high budget, at R, at R-1, and once more at high budget for recovery. At R-1 only slot5 changes to `BudgetExceeded { kind: BatchResponseBytes }`; slots1/2/3 succeed and slot4 retains its demand error. Record actual F, R and outcome vector. Do not adjust the formula to match output.

Separately in this same unit body use private `execute_slot` with a fresh explicit BatchExecutionMeter and contextNone: for a successful NoScores slot and successful CountOnly+aggregation slot, assert current-memory delta equals returned retained bytes and the independently checked response size; release that retained amount and require zero current memory. The invalid demand slot leaves current memory unchanged. This exercises the real handoff without pretending public execute_batch exposes its internal meter. No RSS-based oracle.

### 7.15 B02 — Public pinned cursors and demand

Reuse B01's new test-only three-field native fixture and the call pattern in `tests/pr14a_public_cursor.rs`. Call the real `execute_batch_pinned` with a retained PitHandle, shared_pit equal to that handle's id, now=Timestamp::from_micros(1000), deadline=Timestamp::from_micros(10000), the B01 high-budget policy and CapabilitySet::new(). NoScores body/alpha ASC K3 over the twenty-document corpus has10 matches and exactly four pages with lengths3,3,3,1. Validate every key/projection, None score, total10 and continuation presence. Assert identity on the PitHandle's snapshot and token binding: public batch SearchResponse has no generation/view fields. Keep the same pinned context and ordinary public Cursor conversion.

Perform these additional fixed attempts:

1. Legacy first page succeeds.
2. Legacy token with NoScores rejects CursorSortMismatch.
3. NoScores token with Legacy rejects CursorSortMismatch.
4. CountOnly with any returned token rejects C4.
5. Through the real writer delete doc000000 and upsert doc000002 with body "gamma delta", keeping its doc_id/n, then commit once. CountOnly body/alpha on the held PIT remains10.
6. Open_existing on the shared directory, create a new PIT and run CountOnly body/alpha: total8, no hits/cursor; new snapshot generationSome(3),view0,document_count19.
7. An old token bound to the new PIT rejects the existing PIT mismatch error.

Keep the original PIT's snapshot at generationSome(2),view0 throughout; it remains live while the fresh opener is used. These are11 one-slot public batch attempts: four pages and the seven additional attempts. The fixed timestamps above require no real sleeps. Memory/cancellation error behavior stays under the existing batch tests and B01/Q05.

## 8. Real-boundary acceptance

### 8.1 Required topology

Two new tests exercise production writers, immutable segments, actual readers, UnifiedSearcher and public request demand:

- `tests/perf06_c2_physical.rs::perf07d_i01_real_fs_demand_mutations_pit_compaction`.
- `tests/pr15g_b_rustfs.rs::perf07d_rf01_real_rustfs_demand_cold_and_pit`, using the existing ignored real-service convention.

Keep original C I01/RF01 and all A/B integration bodies intact. Add D-prefixed walk/response helpers; reuse existing document/schema/scalar-oracle functions. A new D helper may be a test-local copy of C's bounded walk with explicit demand and score-policy checks. Do not refactor frozen C helpers to add mode parameters.

### 8.2 Fixed eight phases

Both tests use:

1. Old first read.
2. Old repeat.
3. Mutated snapshot first read.
4. Mutated snapshot repeat.
5. Held old PIT after mutation.
6. Compacted, genuinely cold reopened snapshot first read.
7. Compacted repeat.
8. Held old PIT after compaction.

In each phase:

- Run the existing literal alpha and beta walks with **NoScores**.
- Run canonical CountOnly(alpha) and CountOnly(beta).
- In phases1,3,6 only, after new-mode reads, run one Legacy alpha first-page control with original scalar score bits.

This order makes the initial new-mode requests exercise cold preparation; Legacy controls do not warm them first.

Every successful response asserts full metadata, exact count, aggregation absence, complete requested projection, demand-specific scores and exact cursor state. Walks are bounded by expected page count, including one page for an empty result; no `while cursor.is_some()` loop.

### 8.3 Filesystem corpus and oracles

Reuse C's `reopen_scoring_corpus("perf07d-i01",9,4)`. Original alpha keys s0000..s0008; beta empty. Literal tf sequence1,2,3,4,1,2,3,4,1; field lengths1,3,5,7,5,2,4,6,4; total length37; n9/alpha df9.

Mutate through the real writer:

- delete s0001,s0004,s0007;
- upsert s0003 body to “beta beta”;
- insert scoring document9;
- commit/refresh.

New logical document count7. Alpha keys exactly s0000,s0002,s0005,s0006,s0008,s0009, total6. Beta only s0003, total1. New total field length24; n7, alpha df6, beta df1. Reuse C's independent scalar helper for Legacy controls.

Perform real local compaction and fresh FsDirectory reopen; assert one segment and the same new visible corpus. Retain the old actual PIT until phase8.

### 8.4 RustFS corpus and compaction publication

Reuse C-F1's exact real topology with D-owned names/paths:

- g1: a=(alpha,n1), b=(alpha alpha,n2), c=(beta,n3).
- g2: upsert a→beta beta, delete b, insert d=(alpha alpha alpha,n4).
- Old alpha a,b; old beta c; old lengths4,n3.
- New alpha d; new beta a,c; new lengths6,n3.
- Real local compact g2→g3; assert non-no-op, segments_merged2, documents3, one output segment.
- Apply absent-key delete `perf07d-rf01-absent-publish`; assert Delete intent, revision1, not replayed.
- Ordinary remote commit→g4; assert non-no-op, documents0, segments_added0.
- Assert the new reader workspace does not exist before opening.
- Cold reopen from remote; assert g4, one segment, three visible documents.
- Keep old g1 PIT through phase8.

This is the accepted tombstone-publication test topology. Do not “fix” remote compact→mutation-free commit or replace the real compaction with another cold reopen.

Use the existing request-counting real provider wrapper. Measure actual repeat pairs for old/new/compacted openers; expected **1→1,2→2,1→1**. Counts are observations, not values to substitute into the log.

### 8.5 Exact totals and rejection

| Evidence | Filesystem I01 | RustFS RF01 |
|---|---:|---:|
| NoScores successful searches | 28 | 20 |
| CountOnly successful searches | 16 | 16 |
| Legacy first-page controls | 3 | 3 |
| Total successful searches | **47** | **39** |
| Per-hit complete checks, including controls | **73** | **27** |
| NoScores continuation checks | **12** | **4** |
| Legacy control continuation checks | **3** | **1** |
| Stale NoScores cursor rejection | **1** | **1** |

The stale token is the old first-page NoScores token applied to the new snapshot; assert exact CursorPitMismatch. Keep it outside the successful-search total. There are48/40 total search attempts respectively.

Print one named terminal line per test with all actual totals. Every additional diagnostic query must be declared separately; do not silently change the expected schedule.

Drop all snapshots/index/PIT owners before deleting exact owned workspaces. Surface cleanup errors with path context. No foreign files, caches or services may be removed.

### 8.6 Regression versus new feature evidence

Run the complete physical target (18 passes) and complete real RustFS target (5 actual passes,0 ignored under `--ignored`), including existing A/B/C bodies. Also run the unchanged `perf06_b1_rustfs` target's one real body.

The new D bodies establish demand behavior. Existing tests establish prior storage/caching behavior. Default workspace tests that skip the ignored RustFS bodies are not substitutes.

D changes no ObjectStore publication, cache eviction or download algorithm. Existing hosted RustFS fault/recovery targets remain regression gates; D does not add a new provider fault-injection framework or AWS acceptance campaign.

## 9. Ordered execution: baseline to delivered draft

These are work stages, not permission checkpoints. Follow the decisions in §12. Record a decision only when its actual trigger occurs.

### 9.1 Preflight and baseline

1. Read this complete plan and the current repository instructions. Fetch origin/main and PR #137's merge identity. Require the pinned BASE_D and tree in the header, or the strictly limited documentation-only advance permitted by D01. Record full 40-character identities, not only short display prefixes.
2. Inspect tracked/untracked status and current branch. Preserve foreign edits and the previously disclosed untracked PERF-06-B file. Create an isolated task-owned worktree and `dev/perf-07-d` from the accepted base. If that branch already exists, inspect it under D02; do not reset it or create an unrelated duplicate PR.
3. Record toolchain/compiler/OS, Python, git, cargo-llvm-cov and available container runtime versions. Use Rust1.98.1, matching the inspected CI pin, and MSRV1.85.0. Ordinary installation of those exact missing tools is allowed. Do not change project pins or dependency lockfiles.
4. Establish the recording paths in §10.1. Run BASE01 and BASE02 on clean BASE_D. Capture the four baseline inventories. Compare with §7.1; distinguish actual measured baseline counts from the planned final increments.
5. Copy this plan into `docs/pr-artifacts/perf-07-d/PERF07D_DETAILED_IMPLEMENTATION_PLAN.md`. Copy the two prescribed predecessor evidence scripts byte-for-byte into the D script directory. Open the correctness worksheet and decision register under D's artifacts only.
6. Complete §5's pre-implementation correctness gate: map every invariant to code locations and fixed test rows; walk the adversarial counterexamples; confirm no storage/ownership or sibling behavior change is needed. This is an actual inspection result, not a template checkbox. If the design cannot satisfy one of these contracts, stop that dependent work before implementation.

Baseline passes prove the starting checkout is usable. They do not establish new-demand behavior, final regressions or real D service acceptance.

### 9.2 API scaffold and immutable RED witness

1. Add the enum, default fields, count factory signatures/bodies and required exports. Apply exactly §2.6's complete-literal migrations. Copy demand through the batch bridge.
2. Add only the actual-site, scoped test observations from §6 and R01's exact body from §6.2. In this RED stage the production executor still executes the existing Legacy algorithm for every demand. Do not add a temporary score-clearing branch, a force-failure control, a production testing flag or a special case for R01.
3. Compile and resolve only mechanical import/type/default-field issues. Format R01 before freezing it. Existing callers must still select Legacy.
4. Commit the scaffold plus R01 and initial D documentation. Name its full SHA/tree `RED_D`. Run the one exact RED command in §10.2 through the recorder.
5. Require compilation success followed by exactly one selected/one failed test, binary exit101 and the prescribed first observation mismatch `(1,1,3) != (0,0,0)`. A compile failure, different assertion, panic, zero tests or timeout is not the intended RED.
6. Immediately archive raw commit object, full-index BASE_D→RED_D patch, RED tree, exact R01 function text and the raw/JSON command receipt. Use `git cat-file commit` and `git diff --binary --full-index`, not a regenerated narrative patch. Record SHA-256 for each artifact.
7. Freeze R01 byte-for-byte through TESTED_D and H_D. No assertion, input, expectation, helper call or witness selection may change. If formatter differences require an exception, D08 applies; do not silently replace the witness.

No additional D test body belongs in RED. Final additive tests must not retroactively alter the causal witness.

### 9.3 Implement the fixed production design

Work in this order, running narrow development checks as useful. Development runs on a dirty tree are diagnostics, not final acceptance.

1. Complete request-shape validation and its typed error (§2), including demand-bound fingerprints that preserve Legacy bytes.
2. Extract SnapshotLiveSummary and preserve the old SnapshotStats forwarding APIs (§3.1–3.2). Keep the Legacy statistics field loop and errors in their existing order.
3. Implement the independent strict term cardinality proof (§3.3), including masked traversal, invalid-proof fallback and unchanged metadata/occurrence validation.
4. Refactor the existing generic evaluator into the prescribed compile-time scored/unscored core (§4.1). Preserve true-mode statement order and unscored virtual admission quantities.
5. Refactor the existing strict payload visitor into its prescribed compile-time modes (§4.2); add the unscored wrapper without changing the eager/deferred Legacy wrappers.
6. Wire NoScores through the current key/ordinal candidate paths (§4.3), retaining B1 readiness, exact M>K+1 eligibility, optional fallbacks and physical selected-hit identity.
7. Add the CountOnly branch at the exact common-preflight boundary (§4.4), using the existing membership visitor, aggregation accumulator, cancellation and batch accounting. Ensure K0 cannot reach candidate or cursor-finalization code.
8. Complete batch propagation, public score conversion and cursor adaptation (§§2.4–2.5 and4.4). Keep mutation selection and direct sibling APIs unchanged.
9. Add the remaining15 library test bodies and two integration bodies from §§7–8. Append D-specific helpers next to the existing tests; reuse existing observers/builders. Do not rewrite old B/C witnesses or their assertions.
10. Complete API and architecture documentation in §13. Do not write an implementation-pass or performance claim yet.

If borrow checking or helper visibility requires a mechanical signature adjustment, D05 permits only one that preserves the specified ownership, error order, algorithm and public contract. It does not permit a replacement design.

### 9.4 Development closure, source freeze and final acceptance

1. Run narrow D tests, then B/C regressions and the physical target until introduced defects are resolved. Keep failed diagnostics; do not rewrite an expected literal to make a test green.
2. Inspect the complete BASE_D diff, not only the final patch. Verify the file restrictions in §13.1, all fourteen literal migrations, protected sibling functions and historical evidence.
3. Format, finish the prescribed assertions, and commit every code/test/manifest-relevant change. Record this clean commit and tree as `TESTED_D`. The recorder must observe a clean tracked tree before and after each accepted command.
4. On TESTED_D run all focused commands, inventories, real RustFS commands and QA01–QA18. Archive measured values before reporting pass. Formatting checks do not mutate source.
5. If any code, test, configuration or manifest changes after this freeze, retain the failed/superseded receipts, create a new clean TESTED_D and rerun every affected required gate. Code/test changes require fresh workspace coverage. For this cross-cutting execution change, the final focused matrix, the four workspace test combinations and both coverage modes must all correspond to the final freeze.
6. Finish evidence/documentation closeout only after final local results are known. Commit only docs/evidence to produce `H_D`. Prove every non-docs blob at TESTED_D is identical at H_D; this includes standalone benchmark adapter/probe source.
7. Push the task branch normally, create/update its single draft PR and perform hosted verification under §11. Do not force-push away failed history or mark it ready/merged.

### 9.5 Retry, cleanup and ownership rules

Query execution is read-only. Every request creates fresh request-local statistics/accumulators and either returns a complete response or a typed error. Errors and cancellation do not return partial counts, hits or aggregations. No D cache entry survives a request because D adds no cache.

Test writer mutations and RustFS publication use the existing real writer transaction APIs. Commit/refresh/compaction boundaries are the exact ones in §§7–8; do not emulate them by replacing segment metadata in the real-boundary tests.

After a failed diagnostic, preserve its receipt, remove only task-owned disposable resources after their owners are dropped, and perform the specified healthy recovery on a fresh request. A rerun does not erase the first failure. Do not retry failed production operations automatically beyond the test schedule or retry a failed CI workflow to obtain a preferable result.

## 10. Exact commands and local evidence

### 10.1 Recorder and output setup

Run from the accepted task worktree. The following variables are task-local; never repurpose HOME, home or CODEX_HOME.

~~~sh
PERF07D_ROOT="$(git rev-parse --show-toplevel)"
PERF07D_ARTIFACT="$PERF07D_ROOT/docs/pr-artifacts/perf-07-d"
PERF07D_EVIDENCE="$PERF07D_ROOT/target/perf07-d-evidence-$(date -u +%s)-$$"
mkdir -p "$PERF07D_EVIDENCE/commands"
mkdir -p "$PERF07D_ARTIFACT/evidence/scripts"

cp docs/pr-artifacts/perf-07-c-f1/evidence/scripts/record_command.py \
  "$PERF07D_ARTIFACT/evidence/scripts/record_command.py"
cp docs/pr-artifacts/perf-07-c-f1/evidence/scripts/read_coverage_totals.py \
  "$PERF07D_ARTIFACT/evidence/scripts/read_coverage_totals.py"

cmp docs/pr-artifacts/perf-07-c-f1/evidence/scripts/record_command.py \
  "$PERF07D_ARTIFACT/evidence/scripts/record_command.py"
cmp docs/pr-artifacts/perf-07-c-f1/evidence/scripts/read_coverage_totals.py \
  "$PERF07D_ARTIFACT/evidence/scripts/read_coverage_totals.py"

perf07d_record() {
  PERF07D_LABEL="$1"
  shift
  python3 "$PERF07D_ARTIFACT/evidence/scripts/record_command.py" \
    --root "$PERF07D_ROOT" \
    --out "$PERF07D_EVIDENCE/commands" \
    --label "$PERF07D_LABEL" -- "$@"
}
~~~

The unchanged recorder accepts untracked docs artifacts but rejects dirty tracked files and unexpected untracked source. It captures actual argv, cwd, UTC start/end, before/after SHA/tree/status, exit status, recorder hash and raw output byte count/hash. Preserve its rules. A wrapper failure or `immutable_source_verified=false` is not accepted evidence.

Labels in this document are unique for the final run. For a necessary rerun use a new explicit suffix and disclose which prior receipt it supersedes; never overwrite a raw file or receipt. Keep final acceptance logs in ignored target during the freeze and copy them into D documentation only during closeout.

### 10.2 Baseline, RED, inventories and feature commands

Run these commands through `perf07d_record <label> <command...>`. The expected count is an acceptance check, not a filter to add after seeing results.

| Label | Command | Required observation |
|---|---|---|
| base01 | `cargo +1.98.1 test -p quervant-core --lib` | Baseline1268 listed:1267 passed,0 failed,1 existing ignored, before D code. |
| base02 | `cargo +1.98.1 test -p quervant-core --test perf06_c2_physical` | Baseline17 actual passes. |
| red-r01 | `cargo +1.98.1 test -p quervant-core --lib search::unified::c2_tests::perf07d_r01_no_score_omits_bm25_preparation -- --exact --nocapture --test-threads=1` | At RED_D only: one selected/failed, exit101, prescribed observation failure. |
| inventory-lib | `cargo +1.98.1 test -p quervant-core --lib -- --list` | Final1284 tests; exactly16 named perf07d_ bodies. |
| inventory-lib-all | `cargo +1.98.1 test -p quervant-core --all-features --lib -- --list` | Final1326 tests; same16 D names. |
| inventory-fs | `cargo +1.98.1 test -p quervant-core --test perf06_c2_physical -- --list` | Final18 bodies including I01. |
| inventory-rf | `cargo +1.98.1 test -p quervant-core --all-features --test pr15g_b_rustfs -- --list` | Final5 bodies including RF01. List is not execution. |
| d-serial | `cargo +1.98.1 test -p quervant-core --lib perf07d_ -- --nocapture --test-threads=1` | Exactly16 selected/passed. |
| d-parallel | `cargo +1.98.1 test -p quervant-core --lib perf07d_ -- --nocapture --test-threads=8` | Same16 selected/passed; scopes isolate observations. |
| b-regression | `cargo +1.98.1 test -p quervant-core --lib perf07b_ -- --test-threads=8` | Existing20 selected/passed unchanged. |
| c-regression | `cargo +1.98.1 test -p quervant-core --lib perf07c_ -- --test-threads=8` | Existing14 selected/passed unchanged. |
| physical | `cargo +1.98.1 test -p quervant-core --test perf06_c2_physical -- --nocapture --test-threads=1` | All18 passed, including named D I01 and literal schedule. |

For the four baseline inventories use the same list commands before D edits, labels `base-inventory-lib` / `base-inventory-lib-all` / `base-inventory-fs` / `base-inventory-rf` and baseline1268/1310/17/4. Filter actual fully qualified test names from list output; do not count Cargo diagnostic lines. Final default library inventory1284 corresponds to1283 normal passes plus the same1 existing ignored body; do not force an ignored baseline body to run or report it passed. Final D names must equal the sorted16-name table in §7.1, not merely contain16 occurrences of a substring.

D introduces no synchronization mechanism, so no new blocking-lock negative control is prescribed. Existing B/C lock tests execute in their unchanged regression suites. Do not expand D into another lock qualification campaign.

### 10.3 Real RustFS setup

Use the same pinned real image as CI and accepted C-F1:

~~~text
rustfs/rustfs@sha256:1803faef57627e2d9c2e7d89d655d712ddded5389040054987163043fecb6a3c
~~~

Select existing Podman first, otherwise existing Docker. Record the selected runtime/version. If neither can be used after ordinary permitted setup, D17 blocks real-service acceptance while independent work continues.

~~~sh
PERF07D_SERVICE_ID="$(date -u +%s)-$$"
PERF07D_CONTAINER="quervant-perf07d-$PERF07D_SERVICE_ID"
PERF07D_BUCKET="quervant-perf07d-$PERF07D_SERVICE_ID"

if command -v podman >/dev/null 2>&1; then
  PERF07D_RUNTIME=podman
elif command -v docker >/dev/null 2>&1; then
  PERF07D_RUNTIME=docker
else
  printf '%s\n' 'BLOCKED: no prescribed runtime'
fi
~~~

Do not execute dependent commands if runtime selection is blocked. Check the prescribed local port before launch:

~~~sh
python3 - <<'PY'
import socket
with socket.socket() as listener:
    listener.bind(("127.0.0.1", 19007))
PY
~~~

Require exit0. If occupied by an unowned process, do not stop it or silently change ports. Otherwise launch the image with its ordinary entrypoint, no custom server command and no host-data mount:

~~~sh
"$PERF07D_RUNTIME" run --detach \
  --name "$PERF07D_CONTAINER" \
  --publish 127.0.0.1:19007:9000 \
  --env RUSTFS_ACCESS_KEY=quervanttest \
  --env RUSTFS_SECRET_KEY=quervantsecret \
  rustfs/rustfs@sha256:1803faef57627e2d9c2e7d89d655d712ddded5389040054987163043fecb6a3c
~~~

Capture launch output and container inspection/digest. Probe `http://127.0.0.1:19007/health` with `curl --fail --silent --show-error --max-time 2`, at most30 attempts with two seconds between attempts, stopping at first success. Record actual attempts. Yield between long-running operations so progress remains visible. A missing server, wrong digest or failed health check cannot be called a passed integration.

Run these two final commands serially on TESTED_D through the recorder:

~~~sh
perf07d_record rustfs-d env \
  QUERVANT_RUSTFS_ENDPOINT=http://127.0.0.1:19007 \
  QUERVANT_RUSTFS_REGION=us-east-1 \
  QUERVANT_RUSTFS_BUCKET="$PERF07D_BUCKET" \
  QUERVANT_RUSTFS_ACCESS_KEY=quervanttest \
  QUERVANT_RUSTFS_SECRET_KEY=quervantsecret \
  cargo +1.98.1 test -p quervant-core --all-features \
  --test pr15g_b_rustfs -- --ignored --nocapture --test-threads=1

perf07d_record rustfs-regression env \
  QUERVANT_RUSTFS_ENDPOINT=http://127.0.0.1:19007 \
  QUERVANT_RUSTFS_REGION=us-east-1 \
  QUERVANT_RUSTFS_BUCKET="$PERF07D_BUCKET" \
  QUERVANT_RUSTFS_ACCESS_KEY=quervanttest \
  QUERVANT_RUSTFS_SECRET_KEY=quervantsecret \
  cargo +1.98.1 test -p quervant-core --all-features \
  --test perf06_b1_rustfs -- --ignored --nocapture --test-threads=1
~~~

Require pr15g_b_rustfs **five selected/five passed/zero ignored**, with the exact D body name and its literal totals, plus one actual perf06_b1 pass. Capture command return codes and named test lines; a green build or an ignored-body summary is insufficient.

The test harness creates the unique bucket. The credentials above are disposable local test credentials copied from existing CI; do not capture real account credentials. Do not export service settings into unrelated QA.

On success or failure, archive owned container diagnostics, drop test owners, and remove only the exact recorded task-owned container. Record cleanup status. No shared cache, foreign container, unrelated bucket or old evidence is a cleanup target.

### 10.4 Mandatory local QA — eighteen gates

Every command below runs through the recorder on final TESTED_D. Use labels `qa01` through `qa18`.

| ID | Exact command | Acceptance |
|---|---|---|
| QA01 | `cargo +1.98.1 fmt --all -- --check` | Exit0; no source mutation. |
| QA02 | `cargo +1.85.0 fmt --all -- --check` | Exit0. |
| QA03 | `cargo +1.98.1 clippy --workspace --all-targets -- -D warnings` | Exit0; only the exact function-local too_many_arguments exception in §3.3 is allowed. |
| QA04 | `cargo +1.98.1 clippy --workspace --all-targets --all-features -- -D warnings` | Exit0. |
| QA05 | `cargo +1.85.0 clippy --workspace --all-targets -- -D warnings` | Exit0. |
| QA06 | `cargo +1.85.0 clippy --workspace --all-targets --all-features -- -D warnings` | Exit0. |
| QA07 | `cargo +1.98.1 test --workspace --all-targets` | All applicable bodies pass; actual per-target counts. |
| QA08 | `cargo +1.98.1 test --workspace --all-targets --all-features` | Same, all features. |
| QA09 | `cargo +1.85.0 test --workspace --all-targets` | Same, MSRV default. |
| QA10 | `cargo +1.85.0 test --workspace --all-targets --all-features` | Same, MSRV all features. |
| QA11 | `cargo +1.98.1 llvm-cov --workspace --all-targets --fail-under-lines 85` | Measured workspace production line coverage >=85%. |
| QA12 | `cargo +1.98.1 llvm-cov --workspace --all-targets --all-features --fail-under-lines 85` | Separately measured line coverage >=85%. |
| QA13 | `cargo +1.98.1 doc --workspace --no-deps` | Exit0. |
| QA14 | `cargo +1.98.1 doc --workspace --all-features --no-deps` | Exit0. |
| QA15 | `cargo +1.98.1 bench --workspace --no-run` | Compile only; no timing campaign. |
| QA16 | `cargo +1.98.1 test --locked --manifest-path benchmarks/pr15d/adapters/quervant/Cargo.toml` | Existing standalone adapter contract tests pass. |
| QA17 | `bash benchmarks/scripts/test-scripts.sh` | Existing scripts pass; record actual summary, baseline108. |
| QA18 | `cargo +1.98.1 check --locked --manifest-path benchmarks/pr15i_b/selected_probe/Cargo.toml` | Mechanically updated standalone probe builds without changing its lockfile. |

QA18 is necessary because the probe's complete UnifiedRequest literal is outside workspace-wide compilation. No new benchmark scenario, corpus or invocation is authorized.

Run the unchanged header-aware coverage parser:

~~~sh
perf07d_record coverage-summary python3 \
  "$PERF07D_ARTIFACT/evidence/scripts/read_coverage_totals.py" \
  "$PERF07D_EVIDENCE/commands/qa11.raw" \
  "$PERF07D_EVIDENCE/commands/qa12.raw"
~~~

Report **Lines**, with actual total/missed/percentage, separately from Regions and Functions. Under the inspected tool output, Branches `0 0 -` means **unmeasured**; do not label a different column as branch coverage. If the header or branch mode changes, stop interpretation under D19, retain raw output and request the smallest interpretation amendment.

Inspect uncovered new production branches. Correct implementation or add assertions to the already prescribed behavioral rows. Do not lower85%, exclude production modules, disable error paths, add assertion-free invocations, or change the test-body inventory without an amendment. Coverage passing does not waive a failed correctness or real-boundary gate.

### 10.5 Source-level closure proofs

Record machine-readable and reviewed evidence for all of these:

1. Fourteen complete-literal edits match §2.6: thirteen Legacy defaults and one batch demand copy. Existing struct-update syntax already inheriting `new` is not changed unnecessarily.
2. No new demand argument or behavior appears in direct LexicalSearcher, TypedSearcher, `select_keys` or mutation canonical-query encoding.
3. No production diff in segment/reader/live_docs, snapshot ownership, storage/provider, codecs, wire formats, dependencies or CI.
4. Generic/strict false modes make no reachable FieldStats/avgdl/IDF/BM25/deferred-certification call. Verify the actual code branches as well as zero observations.
5. Exact strict NoScores route predicates and M>K+1 remain; CountOnly bypasses strict-df/ordinal preparation and every candidate/heap/cursor finalizer.
6. The Legacy fingerprint function body and canonical mutation encoding are byte-identical to BASE_D. The moved positive-lexical AST helper is byte-identical except visibility/location/imports needed for reuse.
7. B/C witness functions, observation semantics, existing failure oracles and historical artifacts remain unchanged. Adding D sibling tests/helpers is allowed; rewriting an inherited body is not.
8. R01 is byte-identical at RED_D, TESTED_D and H_D. Confirm its recorded RED failure and final16-test selection.
9. All final commands attest the same clean TESTED_D. `git diff --name-only TESTED_D H_D` contains only `docs/` paths; `git diff TESTED_D H_D -- . ':(exclude)docs/**'` is empty.
10. `git diff --check` passes on BASE_D→RED_D, RED_D→TESTED_D, BASE_D→TESTED_D, TESTED_D→H_D, BASE_D→H_D and the final working tree. Lossless raw-log encoding, if needed, follows D25; it is not permission to alter raw bytes.

For frozen function comparisons use source text extracted from each Git revision with explicit function start/end anchors; fail on missing/duplicate anchors. Do not rely on moving line numbers or compare a file only to itself. Archive extracted text and hashes.

## 11. Hosted CI and delivery

### 11.1 Create one reviewable draft

Only after preparing the concrete implementation and evidence:

1. Require final local status and source identity to be recorded. A blocked or failed local gate must remain visible; it cannot be renamed CI_PENDING.
2. Use `git push -u origin dev/perf-07-d` without force. If an existing task branch/PR was verified under D02, update it in place and preserve draft/readiness state.
3. Create the new draft with base main, head dev/perf-07-d and title `PERF-07-D: explicit query demand and scoreless execution`. Use §14.3's body, filled with actual results.
4. With CLI tooling, write the exact Markdown body to a temporary task-owned file and use `gh pr create --draft --base main --head dev/perf-07-d --title 'PERF-07-D: explicit query demand and scoreless execution' --body-file ...`. The filename argument refers to that existing prepared file; do not embed multiline shell text or invent a PR number. An authenticated structured connector is equivalent.
5. Re-read PR metadata. Record URL/number, OPEN/draft/unmerged state, base ref, head ref and full head SHA. Require remote branch SHA = PR head SHA = H_D. Never report delivery from the local commit alone.

The user approves the implementation by review; this execution plan does not authorize merging or marking ready. No email, chat notification or unrelated issue/comment is required.

### 11.2 Current-head hosted proof

At BASE_D, `.github/workflows/ci.yml` runs on pull_request and on pushes to main. A push to this task branch should produce the PR workflow, not an extra equivalent branch-push suite. Do not edit workflow triggers or jobs.

The required job names are:

- rust;
- msrv;
- rustfs;
- python-benchmark-framework;
- benchmark-adapter-contract.

Find the pull_request run whose head SHA is H_D. Capture run URL/ID/event/head/base identity and each job's name/status/conclusion. For CLI retrieval, use the read-only API for `repos/yduchesne/quervant/actions/runs` filtered by event=pull_request and head_sha=H_D, followed by the selected run's jobs. Do not accept an earlier C run, a different D head, or a run selected only by newest timestamp.

If Actions checks out a synthetic PR merge commit, archive that commit's parents/tree and compare its tested non-docs source to H_D/current accepted base. A merge-ref build is acceptable only when its source is the intended PR against the recorded base; unexplained source drift uses D01/D30.

Observe status at most20 times,30 seconds apart using yielding waits. Stop early when all jobs terminate. If the bound expires, retain actual job states and use CI_PENDING while finishing independent delivery/reporting. Do not wait indefinitely, cancel or rerun workflows, change CI scope or create another commit to provoke a green run.

A green rustfs job must be supplemented by its completed log showing the exact new RF01 test name and successful target summary. Existing workflow commands omit `--nocapture`, so a successful named test line is sufficient; the detailed D diagnostic totals come from the local real-service receipt. If the named-body line is unavailable, report “job success; named D body unverified” and leave that hosted sub-gate pending.

Do not create an endless sequence of documentation commits to chase a new CI head. The committed execution report records local acceptance and its hosted observation time. Put the final current-H_D hosted receipt in the task evidence directory and update the PR body in place; a body edit does not change the tested head. If later source changes are needed, create a new freeze and a new actual current-head run.

### 11.3 Terminal receipt and disk check

After delivery attempts, write `PERF07D_TERMINAL_RECEIPT.md` under the task-owned target evidence directory. Include:

- actual terminal status and separate delivery status;
- full BASE_D/RED_D/TESTED_D/H_D commit and tree identities;
- all final non-docs blob comparisons and R01 witness hashes;
- per-gate PASS/FAIL/BLOCKED/NOT APPLICABLE, actual command counts and line coverage;
- real Fs/RustFS topology, requests/hits/cursors/provider observations and cleanup;
- PR state/head equality, hosted run/jobs/named-body verification and observation time;
- unresolved risks/decisions, independently completed work and exact dependent blockers;
- preservation of foreign work and disk usage.

Hash the finished receipt and report its exact path and SHA-256. H_D belongs here and in the live PR body, avoiding a self-referential commit hash inside the commit that defines it.

Check disk usage after the task. If it is below60%, record it and do not run cleanup. At60% or above, follow the repository's specified command:

~~~sh
disk-cleanup.sh --apply --yes --purge-root-target --allow-podman-repair --allow-podman-reset
~~~

Archive the only copy of evidence before any cleanup. Inspect the script's target/ownership requirements; if it would delete foreign state or the only evidence copy, stop that destructive operation under D27 and report the conflict. Do not substitute a broad manual delete. Recheck usage and record exact cleanup result.

## 12. Preauthorized Architectural Decisions and Exception-Handling Matrix

Use these categories literally:

- **AUTO-RESOLVE:** the trigger and response are fully specified. Execute the response, retain evidence and continue without asking permission.
- **DEFER AND CONTINUE:** leave the dependent gate open, record the blocker and continue only demonstrably independent safe work.
- **HARD STOP:** do not perform the affected operation or choose a replacement design. Record the smallest missing decision and escalate to the named owner. Safe independent work may continue when its independence is established.

When multiple rows apply, use the most restrictive. Every applied row gets a decision-register entry with the actual source/observation, action, evidence paths, affected gate and owner. “Not applicable” requires no speculative exception.

| ID | Observable trigger / source check | Category | Authorized response | Prohibited response | Required evidence | Dependent gate | Escalation owner |
|---|---|---|---|---|---|---|---|
| D01 | Fresh main differs from pinned BASE_D | AUTO-RESOLVE only for ordinary docs-only advance with unchanged instructions, guide, roadmap contract and all non-docs blobs; otherwise HARD STOP | Record both identities/diff. Use the new main as execution base only when all stated equalities hold; otherwise request a rebased design amendment. | Assume source drift is harmless, silently cherry-pick onto older main, redesign around new code. | Full commit/tree and changed-path/blob comparison. | Admission, all dependent implementation. | Plan author/maintainer for substantive drift. |
| D02 | dev/perf-07-d or a D PR already exists | AUTO-RESOLVE for exact same plan and known task-owned history; otherwise HARD STOP | Inspect branch, PR, status and receipts. Reuse intact verified work and resume only missing stages. Preserve draft/readiness and foreign work. | Reset/rewrite unknown history, duplicate PR, assume a report proves code. | Diff, identity map, work-state classification. | Admission/delivery. | User/maintainer when ownership or design differs. |
| D03 | Working checkout has foreign edits/untracked files | AUTO-RESOLVE | Use a clean isolated task worktree from accepted base; leave original paths untouched. | clean/reset/stash/delete foreign work without authorization. | Before/after status and worktree identity. | Recorder admission. | None unless isolation cannot be created. |
| D04 | Complete request literal fails to compile after adding demand | AUTO-RESOLVE for one of the14 listed literals; otherwise HARD STOP | Add its prescribed Legacy field or batch copy and necessary import only. Confirm the inventory and standalone builds. | Infer another caller's desired semantics, change benchmark request shape, add unrelated default behavior. | Location, exact diff, compiler output. | API compatibility/QA16–18. | Plan author for an unlisted consumer. |
| D05 | Borrowing, lifetimes, private visibility or helper factoring prevents compiling prescribed design | AUTO-RESOLVE only for mechanical adaptation preserving ownership, branch placement and evaluation order | Adjust borrows/imports/private signatures or getter forwarding; retain fixed public API and algorithms. | New Arc/cache, fake stats, dynamic hot-loop policy, new abstraction framework, reordered Legacy checks. | Compiler error, narrow diff, invariant mapping. | Implementation/Legacy correctness. | Plan author if a substantive change is required. |
| D06 | New request violates the explicit demand matrix | AUTO-RESOLVE | Return the exact N1/N2/C1–C4 error in the fixed order. | Infer CountOnly from K0, auto-insert a sort, ignore projection/cursor, broaden TopK. | A01/A02 typed-error assertions. | API correctness. | None. |
| D07 | NoScores strict count is unusable, B1 not Ready or static shape is ineligible | AUTO-RESOLVE | Use ordinary generic NoScores, retaining incurred required work and full queried validation. | Fall back to BM25, trust physical df through masks, widen strict eligibility, return helper df as total. | S01/Q02 observations, literal response, exact reason. | Route/correctness. | None for specified fallback. |
| D08 | Intended RED fails for another reason or R01 bytes would change | HARD STOP for RED-dependent work; AUTO-RESOLVE only for pre-freeze mechanical build/import/format fixes | Preserve failed receipt. Before RED freeze, correct scaffolding to this specification. After freeze, request amendment if the witness contract itself must change. A narrowly scoped rustfmt::skip on that already frozen function is allowed only if both required formatters cannot otherwise preserve its exact bytes. | Change expected tuple, move/remove assertion, use a synthetic failure, mutate frozen witness unnoticed. | Actual failure, source hash, both formatter diagnostics if relevant. | RED/structural acceptance. | Plan author for a different witness or expectation. |
| D09 | Prescribed test fixture does not compile because of an API spelling/type/import mismatch | AUTO-RESOLVE only when the semantic construction and oracle remain identical | Correct constructor/import/type syntax to the inspected API; record correction. | Change schema capabilities, data, request matrix, answer or expected error to fit implementation. | Compiler diagnostic and fixed contract mapping. | Affected test. | Plan author if semantics differ. |
| D10 | Q07 legacy fixture fails section/feature agreement | AUTO-RESOLVE only via §7.12's paired omission | Remove FieldNorms and exactly its required-feature tuple, rebuild checksums/meta, verify same codec/schema and ordinary open. | Disable reader validation, remove unrelated features, invent a new codec or golden analyzer mapping. | Feature/section diff and real reader probe. | Legacy-format acceptance. | Plan author if exact recipe does not open. |
| D11 | A deliberately excessive dictionary df is rejected by mandatory reader validation before S01's helper | AUTO-RESOLVE via S01's finite alternative | Assert that exact admission error, test the private numeric proof comparison with the fixed values, retain a valid actual-reader helper control. | Bypass the reader, weaken integrity checks, count unreachable injected stats as persisted corruption. | Ordinary-reader result and independent numeric rows. | S01 proof/error boundary. | None for the specified alternative. |
| D12 | Actual allocator capacity or FieldValues size differs from a nominal estimate | AUTO-RESOLVE only for stated formulas | Measure actual capacity/size and calculate the prewritten admission or B01 formula; record operands/results. | Tune budgets after seeing pass/fail, treat length as capacity, hardcode a favorable host size. | Measured C/F, exact formula, failure/exact-success receipts. | Resource/retention acceptance. | Plan author if formula fails. |
| D13 | Required new-mode work raises corruption, ResourceLimit or Cancelled | AUTO-RESOLVE | Propagate exact typed error, release request scope, execute prescribed healthy recovery; keep zero BM25 expectations where execution reached that stage. | Return partial counts/hits, suppress queried corruption, publish a false certificate, shift a Legacy poll. | Primary observations captured before recovery and full recovery oracle. | Correctness/failure handling. | None for specified failure. |
| D14 | Only unused BM25/key/projection work would fail in a new mode | AUTO-RESOLVE only according to §4.5 | Omit the unused work. Required reader admission, queried leaves and requested sort/projection still execute and may fail. | Add artificial reads to recreate a removed-work error, or skip mandatory open/queried validation. | Real-byte probe and query-demand/error table. | Error contract. | Plan author for an unlisted operation. |
| D15 | A test fails but implementation can be corrected to an already prescribed invariant/oracle | AUTO-RESOLVE | Fix within allowed files/design, preserve failed evidence, rerun affected gates on a new freeze if needed. | Modify expected score/count/error/order, drop a row, weaken an assertion or ignore a required test. | Original failure, causal diff, final receipts. | Affected correctness/QA. | Plan author if the specification itself is inconsistent. |
| D16 | A mandatory failure is suspected pre-existing, flaky or unrelated | DEFER AND CONTINUE bounded diagnosis | Retain original. Run the same failing command once on isolated BASE_D when comparable; record environment and classify per §5.3. Keep gate open pending disposition. | Call it pre-existing from intuition, retry until green, grant own waiver. | Exact command/exit/raw logs on both states or concrete nondeterministic evidence. | Affected mandatory gate. | Maintainer for any waiver. |
| D17 | Required toolchain/runtime/image/health endpoint is unavailable | AUTO-RESOLVE ordinary exact-version setup; then DEFER AND CONTINUE if still unavailable | Use stated tools/pin and bounded health attempts; finish independent code/tests/docs. Mark real service or tool-dependent QA BLOCKED. | Change pins, fake a real boundary, disable host protections, claim ignored tests ran. | Version/setup/launch/health diagnostics and attempts. | Environment-dependent acceptance. | Environment owner. |
| D18 | Port19007 or named resource is occupied by an unowned process | DEFER AND CONTINUE | Preserve it; use only exact owned names, record blocker and finish independent work. | Kill foreign process, reuse unknown container/bucket, silently change topology. | Port/resource ownership evidence. | RustFS acceptance. | Environment owner/user. |
| D19 | Coverage header/column meaning differs or reported branches are ambiguous | HARD STOP for interpretation, not independent work | Keep raw output and parser failure; request a narrow format/interpretation amendment. For expected header use exact Lines and state branches unmeasured. | Guess column offsets, quote Regions as Lines, invent branch coverage. | Header, TOTAL row, tool version, parser receipt. | Coverage reporting/QA11–12. | Plan author/coverage owner. |
| D20 | Coverage below85% or uncovered planned branch | AUTO-RESOLVE within prescribed behavior; otherwise HARD STOP for scope | Add meaningful assertions/cases within the fixed test bodies or correct code, then rerun required coverage. Record the invariant and uncovered path. | Lower floor, exclusions, no-op tests, change test inventory or design without amendment. | Coverage report, branch-to-test mapping and final rerun. | Correctness/coverage. | Plan author for new semantics/test body. |
| D21 | Any source/test/manifest/config changes after TESTED_D | AUTO-RESOLVE | Preserve superseded receipts, commit new freeze, rerun affected mandatory gates including coverage and final matrices as §9.4. | Reuse stale results, call a test edit docs-only, hide an intermediate freeze. | Old/new identities, diff and receipt supersession map. | All affected final acceptance. | None. |
| D22 | Current-head hosted job or named RF01 log remains pending/unavailable at bound | DEFER AND CONTINUE | Record actual partial state and pending sub-gate, finish draft delivery and terminal receipt. | Claim complete hosted acceptance from job color alone, wait indefinitely, churn heads. |20 observations maximum with times, run/head/jobs/log attempts. | Hosted CI only. | CI/environment owner. |
| D23 | Current-head hosted job fails/cancels | DEFER AND CONTINUE diagnosis; own defects use D15/D21 | Preserve failure, classify, fix only introduced defects under this plan, leave hosted acceptance open. | Treat cancellation as pass, auto-rerun to erase history, weaken workflow. | Job logs/conclusion, matching source identity. | Hosted acceptance. | Responsible maintainer/environment owner. |
| D24 | GitHub write/auth/network is unavailable after local work | DEFER AND CONTINUE | Preserve complete local commits/body/evidence; report DELIVERY_STATUS=BLOCKED with exact attempted operation. | Claim PR delivery, fabricate number/URL, use another repository or account. | Push/API error and local identities. | Delivery. | User/environment owner. |
| D25 | Exact raw log bytes cause docs diff whitespace failures | AUTO-RESOLVE lossless representation only | Store raw bytes as Base64 plus decoded byte count/SHA-256 and path mapping; verify round-trip equality. Keep original in task evidence. | Trim logs, strip escape bytes, rewrite diagnostics or call encoded data a fresh run. | Raw/decoded hashes, round-trip check, clean diff. | Evidence/whitespace. | None. |
| D26 | A Legacy hand-built zero-limit request exposes the pre-existing heap bug, or remote compact→mutation-free commit is unpublishable | DEFER AND CONTINUE outside D | Record separate residual issue; use canonical CountOnly and exact tombstone-publication integration topology. | Repair unrelated Legacy/remote lifecycle semantics or replace the required D real-compaction test. | Source boundary and fixed D test topology. | No D waiver; dependent D cases still required. | Maintainer for separately scoped follow-up. |
| D27 | Disk threshold/cleanup would affect foreign state or only evidence copy | AUTO-RESOLVE for safe prescribed owned cleanup; otherwise HARD STOP for destructive step | Archive evidence, follow inspected repository script only when ownership is established, record before/after usage. | Delete foreign work, broad reset/purge, remove only evidence copy. | Usage, inspected targets, exact removed paths/command. | Environment/terminal report. | User/environment owner for conflict. |
| D28 | Formatter or Clippy reports a style issue in new D code | AUTO-RESOLVE mechanical only | Apply idiomatic equivalent preserving expression/evaluation order and fixed witness; use only §3.3's named function-local too_many_arguments exception; rerun affected gates. | Other new lint suppression, module-wide allowances, semantic reordering, editing old oracles, treating a source fix as docs-only. | Diagnostic/diff and rerun receipts. | QA/source freeze. | Plan author if semantics must change. |
| D29 | Independent inspection reveals a new architectural/semantic choice or required out-of-scope file | HARD STOP for dependent work | Write concrete counterexample, required decision and minimal proposed amendment; continue only proven independent tasks. | Add cache/codec/provider/dispatcher design, alter mutation semantics, expand E–I scope. | File/symbol/input, violated invariant, blocked steps. | Affected implementation/correctness. | User/plan author. |
| D30 | Any condition is unlisted, conflicting or not fully decided by a row | HARD STOP for affected work; DEFER AND CONTINUE only where independence is proven | Record facts, applicable rules, unresolved choice, minimal amendment and independent work that can continue. Ask for that decision before resuming dependent work. | Treat silence or broad autonomy as permission to invent architecture, oracle, fallback or waiver. | Decision register entry with source and impact. | All affected gates. | User/plan author. |

D08's narrow formatter accommodation changes an attribute only when required and documented; the archived R01 function body remains identical. It is not a general formatting exemption.

## 13. File scope, documentation and evidence package

### 13.1 Expected source changes

| Class | Allowed paths / changes |
|---|---|
| Public contract | `crates/quervant-core/src/contract/result.rs`, `error.rs`, `batch.rs`, `mod.rs`: only fixed demand enum, shape validation/error, defaults/factory/export and A01/A02. |
| Search implementation | `crates/quervant-core/src/search/mod.rs`, `score.rs`, `execute.rs`, `unified.rs`, `unified_cursor.rs`, `batch.rs`: the exact fixed internals, wrappers, observations and test bodies. |
| New real boundaries | `crates/quervant-core/tests/perf06_c2_physical.rs` and `pr15g_b_rustfs.rs`: append D bodies/helpers; existing A/B/C bodies and oracles unchanged. |
| Mechanical callers only | The six other integration files and two standalone benchmark source files listed in §2.6; only demand Legacy plus imports. |
| Documentation | `docs/ARCHITECTURE.md`, `docs/TESTING.md`, `docs/PERF_OPTIMIZATION_ROADMAP.md` and new `docs/pr-artifacts/perf-07-d/**`. |

No edits to `AGENTS.md`, the authoring guide, Cargo manifests/locks, dependencies, CI, segment formats/readers/live_docs, snapshot/cache ownership, index writers, storage/provider implementations, benchmark corpora/measurements, canonical mutation encoding or previous artifact directories.

The existing private field-access tests in score/execute may be mechanically adjusted for SnapshotStats's owner extraction, without changing expected values, timing/order semantics or named bodies. Any broader exception uses D29/D30.

### 13.2 Required documentation updates

Update `docs/ARCHITECTURE.md` with:

- public Legacy/NoScores/CountOnly semantics, canonical count factories and Rust literal compatibility;
- per-request live summary versus BM25 statistics ownership;
- exact strict NoScores proof and retained B1/C2 eligibility;
- CountOnly's full membership/aggregation path and omitted hit/cursor/projection work;
- explicit new-demand error/work policy, preserved Legacy and sibling boundaries;
- no new persistence/cache/codec and no measured performance claim.

Append a focused D acceptance section to `docs/TESTING.md`: test names, real topology, commands, independent literal/scalar oracles, counters, source freeze and correct coverage interpretation. Do not repair pre-existing unrelated formatting/conflict-marker-looking text as part of D.

Update the D roadmap subsection with actual implemented scope and current gate status. State that A/B/C are merged where the current section needs that factual predecessor update; do not rewrite historical receipts or re-open waived B/C nonblocking work. Keep E's storage demand, F's blocks, G/H pruning and I's timing ownership. “Implemented; local accepted; CI pending; review pending” is distinct from DONE.

Do not claim a full “no norm I/O” path: ordinary reader open/integrity checks remain. Do not describe CountOnly as constant-time or block-bounded. NoScores retains full-M current-format validation/materialization and selected projection. Explain these limits accurately.

### 13.3 Evidence artifact tree

Create exactly the D artifact root, with these required logical contents:

~~~text
docs/pr-artifacts/perf-07-d/
  PERF07D_DETAILED_IMPLEMENTATION_PLAN.md
  PERF07D_EXECUTION_REPORT.md
  evidence/
    correctness-worksheet.md
    decision-register.md
    measured-values.md
    source-identities.tsv
    source-freeze.tsv
    manifest.json
    scripts/record_command.py
    scripts/read_coverage_totals.py
    red/commit.raw
    red/base-to-red.patch
    red/identities.txt
    red/witness-RED_D.txt
    red/witness-TESTED_D.txt
    commands/  (actual raw/JSON command pairs)
    rustfs-topology.txt
    ci-observation.json
    superseded/  (only if an earlier run/freeze must be retained)
~~~

This tree is an artifact contract, not permission to fabricate files. If no superseded run exists, omit that directory. Large/raw whitespace-sensitive logs may use D25's explicit Base64 representation and manifest mapping.

The manifest lists each artifact's relative path, exact byte count and SHA-256, plus source command label and commit identity where applicable. Do not put the manifest's own hash inside itself. The terminal receipt separately hashes the finished evidence/report package as needed.

`measured-values.md` records real values, with formula and source receipt:

- final inventories and all16 names;
- R01 RED and GREEN actual counters;
- Q01–Q08/B01/B02 schedules, complete structural observations and declared probes/recoveries;
- Q05 actual P for each mode and formula-derived cancellation attempts;
- B01 actual FieldValues size and derived R;
- actual metadata admission capacities/budgets for Q02 controls;
- I01/RF01 literal schedules, actual provider pairs and stale rejections;
- default/all-feature coverage Lines totals/missed/percent and branches unmeasured;
- completed/superseded command labels and classified failures.

The execution report separates intended design, source implementation, actual executed evidence and residual limitations. Include every mandatory gate's PASS/FAIL/BLOCKED/NOT APPLICABLE state. A test that exists but did not run is not a pass.

Do not silently copy a predecessor raw log into a D command slot. The reused scripts are utilities; their earlier execution results are not new evidence.

### 13.4 Residual risks and explicit dispositions

| Residual boundary | Disposition in D |
|---|---|
| Complete request literals are source-breaking | All known repository callers migrate mechanically; constructor defaults preserve behavior. Document the change. |
| Ordinary segment admission can still parse/validate norms and columns | Preserved intentionally. New modes omit search-side score preparation, not integrity checks. |
| New modes skip failures arising only from work they no longer request | Defined in §4.5 and tested at real corruption boundaries; Legacy unchanged. |
| Generic NoScores and CountOnly still use current full leaf buffers | Accepted scope limit. F owns bounded blocks; no memory-complexity improvement claim. |
| NoScores strict proof may traverse masked queried postings before execution | Required to preserve exact route eligibility; actual work is charged and measured. No timing claim. |
| NoScores may intentionally reject an empty field sort for a positive lexical AST | Fixed public contract; callers use explicit field order or CountOnly. No implicit ranking policy. |
| Legacy zero-limit hand-built request | Pre-existing separate issue; canonical CountOnly avoids the path. No D repair. |
| Remote standalone compact publication without a subsequent mutation | Separately deferred lifecycle issue. Required RF01 uses accepted real tombstone-publication topology. |
| Faults in unrelated storage/publication paths | Existing regression/hosted conformance remains; no new D transaction/storage algorithm. |
| Hosted run or named-body evidence incomplete | CI_PENDING; local result and delivery reported separately. No self-approved waiver. |
| D speedup magnitude | Unmeasured. PERF-07-I owns comparable timing after the dependency chain. |

Partial I/O, provider timeouts and publication crash recovery are not new D algorithm states: their existing storage errors propagate through unchanged reader/open boundaries. Existing real-service conformance remains mandatory in hosted CI. D's local adversarial scope is the changed query demand, membership, validation, budgeting and result path; do not invent a new provider-fault framework.

## 14. Objective acceptance and reviewer handoff

### 14.1 Independent gates

| Gate | PASS requires |
|---|---|
| G0 — Admission/design | Correct merged base/source; complete correctness worksheet; no unresolved architectural choice; allowed scope. |
| G1 — Implementation | Fixed enum/validation/factories/cursors, independent live owner/count proof, no-score evaluators and count visitor, correct batch bridge, unchanged siblings. |
| G2 — Causal witness | Real prescribed RED; archived/reconstructable commit/patch/tree; R01 body unchanged and GREEN on final source. |
| G3 — Correctness | All16 D tests actually pass serial/parallel; exact response/error/route/counter oracles; existing B/C unchanged; actual inventories match. |
| G4 — Real boundaries |18 physical bodies and5 real pinned RustFS bodies plus B1 real regression pass, named D schedules/compaction/PIT/provider facts verified. |
| G5 — Repository QA | QA01–QA18 pass at final source; both line coverage modes >=85%; changed code coverage inspected. |
| G6 — Evidence/source | Raw command provenance, truthful metrics/failure classification, frozen non-docs blobs, witness/history preservation and clean whitespace. |
| G7 — Delivery | Remote branch and one OPEN draft unmerged PR equal H_D; concrete PR body/report/terminal receipt; owned cleanup complete or explicit blocker. |
| G8 — Hosted | Correct current-head PR run; all five required jobs success; named D RF01 line verified. |
| G9 — Independent review | Separate reviewer evaluates implementation/evidence and resolves findings. The coding agent cannot self-close this gate. |

G0–G6 establish local acceptance. G7 is delivery, G8 is hosted acceptance and G9 is independent review. Performance qualification is **NOT APPLICABLE to D**, with an explicit I dependency; it is not a skipped D gate.

### 14.2 Reviewer checklist

- [ ] Existing callers use Legacy, including both standalone benchmark sources; no benchmark request semantics changed.
- [ ] NoScores has no hidden score preparation/calls and still reaches strict ordinal execution for the prescribed eligible cases.
- [ ] CountOnly cannot allocate/finalize a top-K heap, request keys/projection, return a cursor, or stop after K.
- [ ] Snapshot live summary uses C's count/all-live facts without rescanning; no new persistent owner/cache exists.
- [ ] Masked cardinality is exact and all-live invalid proof cannot bypass queried validation.
- [ ] Legacy expression/iteration/error/poll/work order, score bits and cursor fingerprint remain unchanged.
- [ ] New-mode errors are judged against requested work, with required admission/postings/phrase validation intact.
- [ ] Every inherited B/C witness remains effective; the new RED witness detects old BM25 work and is frozen.
- [ ] Tests check whole responses and measured work, including projection, scores, totals, identity, cursors, aggregation and recovery.
- [ ] Real Fs/RustFS first/repeat/mutation/old-PIT/compaction/cold reopen schedules actually ran on final source.
- [ ] Count aggregation and public batch retention use existing production contracts; byte formulas and slot failures are exact.
- [ ] Actual coverage Lines are correctly identified; no Regions/Functions/Branches substitution.
- [ ] Commands/results are tied to the clean tested commit and source blobs; docs-only delivery changes are proven.
- [ ] All exceptions follow the matrix, residual risks are explicit, and no E–I or remote lifecycle design entered D.
- [ ] PR and roadmap status reflect the slowest mandatory gate and independent review state.

### 14.3 Suggested PR description

Use this text structure with measured execution facts. Bracketed items are explicitly evidence fields to fill from receipts, not design choices or permission to guess.

~~~markdown
## Problem

Unified requests currently prepare BM25 statistics and scores even when a caller
only needs an explicit field order or a total count. The strict ordinal path also
depends on live term cardinality, so score omission must preserve that proof.

## Change

Add explicit QueryDemand::{Legacy, NoScores, CountOnly}. Existing constructors and
repository callers retain Legacy behavior. NoScores preserves exact membership,
field ordering, projection and demand-bound cursors while omitting BM25 work.
CountOnly uses the existing membership visitor and returns an exact total plus
any requested aggregation, with no hits or cursor.

Separate request-local live summaries from scored statistics and retain the
existing strict route's static checks, B1 readiness and M > K+1 proof. Propagate
demand through ordinary and pinned batches.

## Verification

- Base / RED / tested commit and tree: [actual identities].
- Immutable R01: [actual RED tuple/exit and final passing witness hash].
- D library: [16 serial /16 parallel actual results]; B/C: [actual results].
- Fs I01: [actual schedule]; pinned real RustFS RF01: [actual schedule/provider pairs].
- QA01–QA18: [actual result table or report link].
- Line coverage: [default actual]% /[all-features actual]%; branches [measured state].
- TESTED_D to delivered head: [actual docs-only/source-blob proof].
- Hosted current-head run: [URL, actual jobs and named-body state].

## Limits and status

No measured speedup claim; PERF-07-I owns timing. Current postings formats and
full-leaf materialization remain; E/F/G/H scope is unchanged. Direct lexical,
typed and mutation-selection contracts are unchanged.

[Exact terminal status], DELIVERY_STATUS=[actual].
Draft, unmerged; independent review pending.
[Explicit unresolved blockers/decisions, or “none” only if evidenced.]
~~~

### 14.4 Next-PR dependency and critical execution rules

E may consume the explicit demand contract when designing field/codec storage modes, but D does not decide those modes or reinterpret legacy segments. F owns postings-block memory behavior. G/H own further seek/pruning. I owns comparable performance qualification after the chain is ready.

The implementing agent must:

1. Execute continuously under §0 when instructed to execute this plan.
2. Implement this design rather than selecting alternatives.
3. Use fixed literals/scalar oracles and actual operation counters.
4. Preserve the exact tested-source/evidence chain and all failed/superseded receipts.
5. Resolve only listed conditions by their preauthorized action.
6. Stop affected work for every unlisted semantic or architectural choice and request a plan amendment.
7. Deliver a concrete draft PR with truthful gate status; never self-merge or declare independent review complete.

## Appendix A. Inspected source references

All design references below are anchored to BASE_D. Their code and predecessor artifacts were read during planning; acceptance commands in this document remain future execution requirements.

- [Detailed plan authoring guide](https://github.com/yduchesne/quervant/blob/7918c9cffa46ad3d753f913ccd9d97daf6b3750a/docs/DETAILED_PR_PLAN_AUTHORING_GUIDE.md)
- [Repository instructions](https://github.com/yduchesne/quervant/blob/7918c9cffa46ad3d753f913ccd9d97daf6b3750a/AGENTS.md)
- [Performance optimization roadmap](https://github.com/yduchesne/quervant/blob/7918c9cffa46ad3d753f913ccd9d97daf6b3750a/docs/PERF_OPTIMIZATION_ROADMAP.md)
- [Query/result contracts](https://github.com/yduchesne/quervant/blob/7918c9cffa46ad3d753f913ccd9d97daf6b3750a/crates/quervant-core/src/contract/result.rs)
- [Public batch contracts](https://github.com/yduchesne/quervant/blob/7918c9cffa46ad3d753f913ccd9d97daf6b3750a/crates/quervant-core/src/contract/batch.rs)
- [Unified execution and existing fixtures](https://github.com/yduchesne/quervant/blob/7918c9cffa46ad3d753f913ccd9d97daf6b3750a/crates/quervant-core/src/search/unified.rs)
- [Lexical execution and membership visitors](https://github.com/yduchesne/quervant/blob/7918c9cffa46ad3d753f913ccd9d97daf6b3750a/crates/quervant-core/src/search/execute.rs)
- [Statistics and score preparation](https://github.com/yduchesne/quervant/blob/7918c9cffa46ad3d753f913ccd9d97daf6b3750a/crates/quervant-core/src/search/score.rs)
- [Unified cursor fingerprint](https://github.com/yduchesne/quervant/blob/7918c9cffa46ad3d753f913ccd9d97daf6b3750a/crates/quervant-core/src/search/unified_cursor.rs)
- [Batch execution and memory handoff](https://github.com/yduchesne/quervant/blob/7918c9cffa46ad3d753f913ccd9d97daf6b3750a/crates/quervant-core/src/search/batch.rs)
- [Real filesystem acceptance target](https://github.com/yduchesne/quervant/blob/7918c9cffa46ad3d753f913ccd9d97daf6b3750a/crates/quervant-core/tests/perf06_c2_physical.rs)
- [Real RustFS acceptance target](https://github.com/yduchesne/quervant/blob/7918c9cffa46ad3d753f913ccd9d97daf6b3750a/crates/quervant-core/tests/pr15g_b_rustfs.rs)
- [CI topology and pinned runtime](https://github.com/yduchesne/quervant/blob/7918c9cffa46ad3d753f913ccd9d97daf6b3750a/.github/workflows/ci.yml)
- [Accepted C-F1 execution report](https://github.com/yduchesne/quervant/blob/7918c9cffa46ad3d753f913ccd9d97daf6b3750a/docs/pr-artifacts/perf-07-c-f1/PERF07C_F1_EXECUTION_REPORT.md)
