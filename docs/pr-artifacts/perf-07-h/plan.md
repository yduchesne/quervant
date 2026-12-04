# PERF-07-H — Verified sort-bound pruning inside bounded Keyword Top-K

**Document type:** detailed implementation and acceptance contract for the coding agent.  
**Planning date:** 2026-12-03.  
**Predecessor assumption:** PERF-07-G is merged, as directed by the user.  
**Next work:** PERF-07-I, integrated performance qualification.  
**Execution branch:** `dev/perf-07-h`.  
**Final local disposition:** `PERF07_H_LOCAL_ACCEPTANCE_COMPLETE_PENDING_CI`, only after every mandatory local gate below passes.  
**Planning status:** source inspected; H is designed here, not implemented or tested by this document.

**Navigation:** [execution rules](#0-execution-contract-keep-working-follow-this-design) · [source basis](#1-source-basis-and-the-exact-missing-capability) · [invariants](#2-correctness-contract-and-boundaries) · [metadata design](#3-frozen-metadata-and-ownership-design) · [query design](#4-frozen-query-algorithm-and-phase-ordering) · [file scope](#5-allowed-changes-test-instrumentation-and-protected-files) · [implementation sequence](#6-implementation-sequence-and-the-pre-edit-correctness-checkpoint) · [fixtures](#7-fixed-fixtures-and-independent-oracles) · [library tests](#8-mandatory-library-acceptance-exactly-11-named-bodies) · [real boundaries](#9-mandatory-real-boundary-integration) · [verification](#10-verification-schedule-readiness-and-exact-commands) · [decision matrix](#11-preauthorized-decisions-narrow-repairs-and-escalation) · [evidence](#12-evidence-identities-and-downloadablereviewable-closeout) · [documentation](#13-documentation-and-pr-description) · [closeout](#14-completion-checklist-residual-risks-and-final-report).

## 0. Execution contract: keep working, follow this design

This plan fixes the architecture, admission rules, data ownership, algorithm, test oracles, work sequence, and exception decisions. Implement them. Do not ask another coding agent to choose a layout, invent a pruning algorithm, relax a test, or reinterpret the completion criteria.

**Continuous execution authorization:** once the user assigns this plan for execution, execute all prescribed stages without asking for routine reconfirmation. Successful preflight, completion of an implementation step, a passing focused check, an AUTO-RESOLVE decision, candidate freeze, and entry into an admitted verification group are **record-and-continue checkpoints**. They are not approval requests. Stop affected work only under an applicable HARD STOP, a genuinely missing human decision, or an essential external dependency. Continue every provably independent, safe, authorized task.

**Assume an unlimited task budget and no self-imposed time limit.** Do not stop because of elapsed time, token estimates, effort estimates, the number of remaining tests, or a desire to send an interim report. Those are not blockers. Context compaction or an interrupted session requires a durable checkpoint and resumption. An actual execution quota, tool denial, missing credential, or unavailable service is an external constraint: record its exact scope and continue independent work. Never turn an estimate into `BLOCKED`.

**Implement before terminal QA.** During construction, run focused checks. Do not run the comprehensive QA campaign while a required body, assertion, recovery, fixture, or oracle remains unfinished. Apply the observable readiness predicates in §10. A passing partial suite cannot close a missing row.

**No unauthorized design freedom:** conditions covered by §11 use exactly the prescribed decision. An unforeseen condition stops the dependent change. Investigate and preserve evidence, continue independent work, and request the smallest necessary amendment. Do not invent an answer, silently reduce scope, or mark a missing case optional.

The user's waiver of PERF-07-G's minor corrections is binding. Do not reopen those corrections, alter G's historical artifacts, or require another G closeout campaign. Treat the reviewed G source as the planning predecessor. Do not poll or wait for hosted CI, merge, force-push, run timing campaigns, change CI triggers, or promote benchmark baselines under this plan.

This is a new production change. Its prescribed QA and real RustFS acceptance are mandatory. The earlier instruction limiting reruns to QA12/QA17 applied to that earlier test-infrastructure amendment; it does not replace H's acceptance schedule. H runs the single scoped real-service campaign in §10, not an unrestricted storage qualification campaign.

## 1. Source basis and the exact missing capability

### 1.1 Planning identities and executor preflight

The source inspected for this plan is the final G branch:

| Identity | Full value / treatment |
| --- | --- |
| Reviewed G final head | `719ebcc15b3b00710ce4fa02f0348dfc61444a04` |
| Reviewed G final tree | `53c78600b4304105b551e956e41176d22c9683b3` |
| G tested source | `fc5a628bc6ef970e83ae319e634e26bf4a05e84b` |
| G tested tree | `5769314ac33609132434b69d5df0c2d7ca2bdce1` |
| Fresh `main` observed during planning | `3f0fa2d6d330e2091c64d7463a9fc2251281e8aa`, tree `0c9f86b1c8fb995e767b2921245a7c396df9095a` |
| Assumed post-G predecessor | The reviewed G source above incorporated into `main`; no unobserved merge SHA is invented |
| `BASE_H` | Executor's freshly fetched, verified post-G `origin/main` |
| `TESTED_H` | Full immutable commit containing every final H production, test, harness, and verification-input change |
| `FINAL_H` | Final evidence/documentation head, source-equivalent to `TESTED_H` under §12 |

At execution, fetch `origin/main` and the H branch if it exists. Record full commits and trees. Confirm G incorporation by ancestry, or by exact source equivalence if G was squash-merged. A missing original G SHA after a squash is not itself a blocker. Compare the actual G-bearing source, including its tests, rather than relying on commit-message wording. An incorporated G plus unrelated docs-only changes is AUTO-RESOLVE. Conflicting changes to the source contracts named here require §11/D03; do not merge or replay G yourself.

Use a clean isolated worktree when the user's working tree has unrelated work. Do not reset, stash, clean, or overwrite user changes. If H work already exists, inventory it as implemented/verified/partial/missing before doing more; preserve conforming work. The default new-work state is **H NOT STARTED**, not an assumption that a previous report implements this plan.

### 1.2 Source-grounded facts and reuse

The authoring basis is the repository's [Detailed PR Plan Authoring Guide](https://github.com/yduchesne/quervant/blob/719ebcc15b3b00710ce4fa02f0348dfc61444a04/docs/DETAILED_PR_PLAN_AUTHORING_GUIDE.md), [AGENTS.md](https://github.com/yduchesne/quervant/blob/719ebcc15b3b00710ce4fa02f0348dfc61444a04/AGENTS.md), [testing policy](https://github.com/yduchesne/quervant/blob/719ebcc15b3b00710ce4fa02f0348dfc61444a04/docs/TESTING.md), and [PERF roadmap](https://github.com/yduchesne/quervant/blob/719ebcc15b3b00710ce4fa02f0348dfc61444a04/docs/PERF_OPTIMIZATION_ROADMAP.md).

| Existing capability | Actual owner / symbol | H treatment |
| --- | --- | --- |
| Immutable verified segment metadata and accounting | `segment/reader.rs::VerifiedSegmentState`, `DecodedMetadata::measured_charge`; `segment/metadata.rs::MetadataMeter` | Reuse lifetime, publication, reservation and finalization. No new cache or accounting framework. |
| Validated column geometry | `segment/column.rs::ColumnGeometry`, `ColumnMeta`, v2 parser | Extend retained geometry with an optional bounds vector; collect during the existing authoritative validation scan. |
| Borrowed ordinal column and logical decode admission | `KeywordOrdinalColumn`, `KeywordSortOrdinalColumn::read_sort_row`, `DecodeBudget::reserve_string` | Keep public ordinal API unchanged. Borrow H proof only from retained verified geometry. Preserve per-value error semantics. |
| Snapshot ordinal rank space | `SnapshotKeywordOrdinals`, `SegmentOrdinalMap::translate` | Reuse exact segment-to-snapshot translation. Never compare unrelated local ordinals. |
| Strict one-term route and deferred scoring | `search/unified.rs::keyword_ordinal_eligible`, `strict_term_static_target`, `collect_strict_term_ordinal_body` | Add H only inside the already admitted F segment path. No new request selector. |
| Compact key metadata and exact duplicate policy | `BoundKeyIdentity`, `CompactHashAudit`, `d3c::State::check_compact` | Every matched live candidate still traverses these obligations, including a proven loser. |
| Bounded exact execution | `search/execute.rs::visit_strict_term_bounded_with` | Preserve production body byte-for-byte. Full sequential traversal, counts, virtual ledger, cancellation and held-tail ordering remain. |
| G certified physical seeking | `DocFreqPostingsReader::advance_with` and G seek proof | Preserve and regression-test. Do not call it from H query execution. |
| Durable local / remote paths | `Index`, `FsDirectory`, `RemoteIndex`, existing segment provider/cache and RustFS harness | Reuse production APIs and the F lifecycle schedule. No provider or publication redesign. |

The roadmap permits sort-aligned layout **and/or** validated sort bounds. This plan admits the bounds option. It closes a new sort-aligned physical layout and physical posting skipping as **NOT ADMITTED IN H**: neither is needed for this change, and G's navigation proof supplies no certificate for skipped frequencies, exact masked totals, retained duplicate checks, or preserved cancellation/error phases.

**Dominant problem:** the admitted strict Keyword Top-K route still reads and prepares each matched row's sort value even when a validated physical column block is strictly worse than the full K+1 heap. H removes that detailed sort work for such blocks, while the existing exact traversal remains authoritative.

This is a structural work-reduction claim. It is not a latency, throughput, allocation-total, RSS, or postings-enumeration speedup claim. PERF-07-I qualifies the cumulative stack.

## 2. Correctness contract and boundaries

### 2.1 Invariants and traceability

Each row must have implementation evidence, executed assertions, and a receipt. §8 names the mandatory bodies; §10 names commands. A single body may cover several rows but must contain every named subcase.

| ID | Falsifiable invariant | Implementation | Acceptance / receipt |
| --- | --- | --- | --- |
| H01 | Only fully validated immutable layout-3 rows contribute to a retained bound; failed validation publishes none. | S02, §3 | B01/B02; H suite; QA11/12 |
| H02 | Bounds are optional, metered by actual retained capacity, and released with their owner; refusal preserves the ordinary valid-owner path. | S02 | B02, immediate recovery/drop assertions |
| H03 | A query handle borrows bounds from its exact verified owner and field, never a temporary reader; physical block identity uses persisted `block_docs`. | S03 | B01, Q03, Q08, I01/RF01 |
| H04 | Only a homogeneous Single block strictly worse than a full K+1 heap may skip detailed preparation. Equal/better, mixed-state, absent proof and insufficient heap take the ordinary path. | S04 | Q01/Q02/B03 |
| H05 | Local endpoints are translated through the actual segment's snapshot map; primary equality always preserves ascending raw-key tie-breaking. | S04 | Q02/Q04; complete page/token checks |
| H06 | H-on and H-off on the identical prepared request return exactly equal complete responses, including scores and cursors. | S04/S05 | Q01/Q03/Q08; public literal oracle in I01/RF01 |
| H07 | All postings reach authoritative EOF; exact live totals, frequencies, resource charges, ledger releases and cancellation phases match F. | S04; preserve `execute.rs` | Q03/Q05/Q06; existing F/G regressions |
| H08 | Every live candidate retains key metadata, hash audit, exact duplicate check and ordinal audit in their prescribed order. A losing duplicate still errors. | S04 | Q04/Q05/Q06 |
| H09 | Lazy Single decode-limit errors and MultiOne legacy decode errors occur at the same ordinary candidate phase; optional proof refusal cannot introduce an early error. | S02/S04 | B03/Q02/Q05 |
| H10 | Saved candidate errors cannot outrank later primary failure or the authoritative binder; the partial tail remains held until both pass. | S04 | Q05/Q06 literal phase rows |
| H11 | H performs no work outside the existing admitted F strict route; CountOnly and sibling APIs retain their contracts. | S04/S05 | Q07, F/G/B suites |
| H12 | Commit/refresh/compaction cannot mutate original segment bytes, held PIT results, or ownership. Real cold remote reads use existing provider/cache behavior. | S06 | Q08, I01, RF01 |
| H13 | Actual detailed preparations decrease on the positive fixture, without new M-sized query storage or per-hit allocation. | S04/S05 | Q01: 384 vs 512; Q03: 192 vs 256; Q05: 128 vs 257 |
| H14 | Completion distinguishes source existence, execution, pass, topology and tested identity; no missing row is waived. | S00/S07/S08 | Inventory, readiness, command and artifact ledgers |

### 2.2 Cross-component impact

| Component / API | Required treatment | Regression evidence |
| --- | --- | --- |
| COLUMNS v1/v2 wire bytes, writer, dictionary order, compaction encoder | Unchanged; no persisted bounds or format feature bit | Existing column/codec suites in QA; B01/B02 corrupt and version rows |
| Verified owner, metadata budget, cache publication | Existing mechanisms; only geometry payload and measured charge change | B02 and existing owner tests |
| B1 map construction, including one-segment identity path | Unchanged; no added row scan at map binding | B01 binding witnesses and existing B1 tests |
| F producer, CountOnly, G navigation | Production source unchanged | F 12, G 10, B 20 regression bodies; Q07 |
| Strict Keyword Top-K, NoScores / certified DeferredBm25 | Only admitted F segment may use H | Q01–Q06 |
| Eager score path, generic/materialized compact collector | Same candidate algorithm with compile-time H disabled | Q07 and differential controls |
| Missing/Null/MultiOne, compact refusal, cold/unavailable proof | Ordinary candidate path | B03/Q02/Q07 |
| Cursor continuation; Boolean/phrase/multi-term; relevance/native/multi-sort; typed/geo | Existing route, zero H decisions | Q07 and full workspace suites |
| Batch and aggregation | Existing execution and cancellation/resource contracts | Q07, Q08 |
| Local writer/reopen/refresh/held PIT | No production change | Q08/I01 |
| S3 adapter, RustFS, materialization/cache, remote publication | No production change | RF01 plus 8/1/7 scoped terminal targets |
| Public request/result/configuration and dependencies | No new public option, flag, dependency, feature, or trait | Diff inventory, docs/Clippy/workspace QA |

### 2.3 State and failure policy

| State / failure | Defined result | Cleanup / continuing use |
| --- | --- | --- |
| No layout-3 blocks; unmetered/v1/owned geometry | No H proof | Ordinary query behavior; no error |
| Optional count conversion, size overflow, entry/allocation cap, metadata extension or allocation refusal | No H proof; still perform full authoritative parse | Existing base owner may remain Ready; finalization discards surplus allowance |
| Invalid header/dictionary/state/ordinal/truncation/later section | Existing typed `SegmentError`, same authoritative validation order | No partial owner/proof publication; reservations drop |
| All Single, valid limit, full heap, strictly losing endpoint | Cache `Rejected` for this physical block | Still check every candidate identity/duplicate and traverse every posting |
| Missing/Null/MultiOne anywhere in block, even dead/unmatched | Cache `Ordinary` | Original candidate decode and error ordering |
| Equal endpoint, better endpoint, heap not full, invalid optional translation/heap proof | Cache `Ordinary` | No new early error; ordinary handler remains authoritative |
| Maximum Single length fails logical decode admission | Cache `Ordinary`, not a new error | Real matched row later succeeds/fails under its unchanged decoder |
| Candidate error in full block | Existing first-error save and suppression | Primary traversal/ledger/binder still determine precedence |
| Primary resource/cancellation failure | Existing exact typed error | Actual ledger Drop restores entry balances and preserves incoming global reservation |
| Binder cancellation/error | Binder wins over saved candidate error and held tail | No tail processing; owner remains reusable |
| Candidate failure in held tail | Existing candidate error after primary and binder | Earlier completed work is not replayed or silently discarded |
| Refresh/compaction/no-op commit | Existing generation and visibility rules | Held owner and original bytes remain valid |
| Real I/O/service failure | Existing error; gate FAIL/BLOCKED with evidence | Exact task-owned cleanup, no fake substitution or unbounded retry |

Concurrency needs immutable proof publication, scoped test controls, owner retention and repeat-read checks. This PR adds no production lock, concurrent builder protocol, background task or remote retry. Exhaustive scheduling proof, new crash points, distributed/vector services, alternative providers and a new storage format are not applicable to this delta.

## 3. Frozen metadata and ownership design

### 3.1 Representation

In `crates/quervant-core/src/segment/column.rs`, keep `ColumnMeta` unchanged and `Copy`. Add exactly one optional retained vector to `ColumnGeometry`:

```rust
keyword_sort_bounds: Option<Vec<KeywordSortBlockBound>>,
```

Use this private fixed-size record:

```rust
#[derive(Debug, Clone, Copy)]
pub(crate) struct KeywordSortBlockBound {
    field_id: u32,
    block_index: u32,
    min_local_ordinal: u64,
    max_local_ordinal: u64,
    max_single_len: u64,
    single_only: bool,
}
```

Store one record for **every physical block of every layout-3 field**, including ineligible blocks, ordered by `(field_id, block_index)`. The block size comes from each field's validated persisted `ColumnMeta.block_docs`, not a constant. Current default column blocks contain 1024 documents; F's 128-posting buffer is a separate geometry. The main H fixture explicitly persists 128-document column blocks.

For a block, initialize `single_only = true`, minimum to `u64::MAX`, maximum and maximum length to zero. On every authoritative row:

- Single: update minimum/maximum local ordinal and maximum validated raw dictionary-term byte length.
- Missing, ExplicitNull or MultiOne: set `single_only = false`; it never becomes true again for that block.
- Invalid state/ordinal: preserve the parser's original typed error, not an ineligible record.

An empty column has no records. A nonempty tail has its actual physical extent. Ineligible records' extrema are not consulted by query code. Do not compute live/matching extrema: this immutable metadata describes physical rows, independent of a request or generation mask.

### 3.2 Build once in the authoritative parser

Only `ColumnReader`'s **metered v2 parser** attempts optional H allocation. Unmetered parsing, v1 parsing and zero layout-3 blocks set `None`.

1. Preserve existing section/header validation and canonical field inventory first.
2. Checked-sum layout-3 `block_count` values and attempt one optional allocation under §3.3.
3. Continue the existing dictionary, block, state and ordinal validation in precisely its existing order.
4. Accumulate a row's bound only **after** the existing validation of that row has succeeded. Use the already validated dictionary geometry/offsets to obtain term length. Do not allocate or decode an owned string, revalidate UTF-8, call `read_sort_row`, apply `DecodeBudget`, or add a second row traversal.
5. Append exactly one completed record per block. Admitted capacity covers the entire inventory; implicit growth is forbidden. Assert the final record count in tests.
6. Publish only with the existing complete `ColumnGeometry` / verified owner. An error in the remainder of COLUMNS or a later metadata section discards all H scratch with the ordinary candidate.

Do not move lazy per-value logical string-limit failures into segment opening. Full structural validation already proves dictionary extent, UTF-8, raw order, the `u16::MAX` string-length ceiling, row states and ordinal range. H records that validated fact; it does not change the validation contract.

### 3.3 Optional allocation and measured accounting

Reuse `MetadataMeter::{extend, charge, finalize}`. Do not add a second budget, rollback API, reservation owner, cache, lock, or guessed term to `decode_allowance`.

Before allocating:

1. Check count conversion, checked `count * size_of::<KeywordSortBlockBound>()`, applicable entry and single-allocation ceilings using existing `SegmentLimits`/capacity helpers.
2. `meter.extend(wanted_bytes)` then `meter.charge(wanted_bytes)`.
3. Make one `Vec::try_reserve_exact(wanted_count)` attempt.
4. Measure actual vector capacity with the existing `capacity_bytes` convention. If actual capacity exceeds requested capacity, check the actual single-allocation ceiling and extend/charge **only the difference**.
5. Any optional refusal in these steps means drop the vector, retain `None`, and complete ordinary validation. No retry and no implicit later growth.

Only those optional allocation/admission failures may become fallback. Never catch all parser errors or convert corrupt input into a valid owner. If an invariant unexpectedly fails while reading supposedly validated geometry, diagnose it; do not hide it in a generic optional-error catch.

`ColumnGeometry::metadata_charge` becomes existing column-table actual capacity plus retained bounds actual capacity, using checked arithmetic. `DecodedMetadata::measured_charge` already calls it. `parser_allowance` already includes `size_of::<VerifiedSegmentState>()`, covering the inline `Option<Vec<_>>` growth. Production `reader.rs` allowance/finalization algorithms remain unchanged.

An optional failure after extension may leave temporary surplus until existing finalization; the dropped vector is excluded from measured retained charge and surplus is released. The global metadata limit and actual retention remain authoritative. Exact cache-admission history under unusual allocator overcapacity is not an invariant; do not add another base-allowance mechanism to freeze that history.

**Portable boundary rule:** `try_reserve_exact` does not promise a portable reported capacity equal to the request. Record real capacities. With isolated budget `A = candidate_allowance_for_test(bytes, limits)` and nonzero requested H bytes `W`, `A` and `A+W-1` must decline H before allocation while retaining the otherwise admissible base owner. `A+W` admits if actual capacity fits; extra-capacity refusal is valid. A generously funded real allocation must always establish the positive case. Never hardcode a 40-byte ABI assumption or fabricate allocator overcapacity.

### 3.4 Safe borrowed view and field binding

Keep the existing public `KeywordOrdinalColumn<'a>` unchanged. Add a private optional copied view to `KeywordSortOrdinalColumn<'a>`:

```rust
#[derive(Clone, Copy)]
pub(crate) struct KeywordSortBlockView<'a> {
    doc_count: u64,
    block_docs: u32,
    bounds: &'a [KeywordSortBlockBound],
    limits: SegmentLimits,
}
```

Expose a crate-private `pruning_view()` returning `Option<KeywordSortBlockView<'a>>`. The view owns no allocation or `Arc`.

In `ColumnReader::bind_keyword_sort_ordinal`, retain existing ordinal binding and error behavior. For `GeometrySource::Borrowed`, copy the underlying `&'a ColumnGeometry`, locate this field's contiguous range with two `partition_point` boundaries **once**, and perform O(1) length/first/last identity checks against `ColumnMeta`. Do not scan/revalidate the entire bounds slice at binding. For `GeometrySource::Owned`, expose `None`: the returned sort handle may outlive that temporary reader. Do not borrow its owned vector, leak it, clone it, or change the public lifetime contract.

The pure view lookup checks `doc_id < doc_count`, divides by persisted nonzero `block_docs`, indexes that field slice directly, and requires a matching record with `single_only`. It provides local endpoints and maximum length, not decoded values. No field-name resolution or field-range search belongs in the candidate loop.

Freeze the cross-module API as two crate-private methods: `block_index(doc_id: u64) -> Option<u32>` and `admitted_bound(block_index: u32) -> Option<KeywordSortBlockEndpoints>`. The latter checks the indexed record's identity, Single-only state and logical string admission and returns a copied record with crate-private `block_index: u32`, `min_local_ordinal: u64`, and `max_local_ordinal: u64` fields. Keep geometry internals private. The pruner obtains a block ID first so it can cache Ordinary even when `admitted_bound` declines. No allocation or Result/error is exposed by these optional methods.

At block admission, a fresh `DecodeBudget::new(&view.limits).reserve_string(max_single_len)` must succeed. Both per-allocation and per-logical-decode limits therefore match ordinary Single processing. Failure means ordinary path. It is not an early error.

## 4. Frozen query algorithm and phase ordering

### 4.1 Admission is the intersection with the existing F route

H may run only after the existing strict one-term, single Keyword sort, snapshot ordinal readiness and request-wide effective-live `M > K+1` guard have selected the strict route, and after F admits this segment with:

- NoScores or certified DeferredBm25;
- a compact-compatible existing duplicate strategy;
- a genuine Ready B3 identity;
- a genuine certified positional posting cursor;
- an available borrowed H view.

No new public eligibility test, cache initialization, UTF-8 scan, proof wait, hash build, cancellation poll, or request option is permitted. A missing H view leaves F enabled and uses the ordinary compact candidate handler. Cold/refused B/B3 and all other F refusals keep the materialized route unchanged.

### 4.2 One query-local decision per encountered physical block

Create a `KeywordBlockPruner<'a>` with the copied view and one cached `(block_index, decision)`; `decision` is `Ordinary` or `Rejected`. This is O(1) per-segment query scratch. Do not allocate a bitmap/vector of query decisions.

At the **first live candidate encountered in each physical column block**, decide exactly once:

| Condition, in order | Decision for the remainder of that block |
| --- | --- |
| No consistent view/record, unsupported state, or maximum-length logical admission fails | Ordinary |
| Heap has fewer than `heap_limit = K+1` entries, or no valid numeric worst entry | Ordinary |
| Ascending | Translate the block's minimum local ordinal through this segment's actual `SegmentOrdinalMap` |
| Descending | Translate the block's maximum local ordinal through the same map |
| Optional endpoint translation cannot establish a valid rank | Ordinary; leave ordinary row translation authoritative |
| Existing `ordinal_sort_key_cmp(Value(best_rank), worst_rank, direction, missing)` returns `Greater` | Rejected |
| Comparator returns `Equal` or `Less` | Ordinary |

No tie-key comparison is used to strengthen a bound. Equality always preserves the ordinary row/key path. Missing and Null heap thresholds are compared with the existing comparator; their class order is independent of direction. A block containing any non-Single remains ordinary.

**Freeze negative decisions too.** If the heap was not full at the block's first live candidate, the entire block remains ordinary even if it fills later. This deliberate conservative rule avoids per-hit rechecks. A rejected block remains rejected because admission can only improve the worst retained threshold. At the next physical block, discard the prior decision and reevaluate.

The proof check is pure: no new cancellation, request-work charge, candidate reservation, heap mutation, stored-field access, key-string access, or I/O. It must not publish a new error. Invalid optional evidence declines pruning.

### 4.3 Modify the existing compact handler without duplicating it

Give `consider_compact_ordinal_candidate` a const parameter `const PRUNE: bool` and one trailing `Option<&mut KeywordBlockPruner<'_>>`. Keep its existing arguments and algorithm otherwise. At the four existing call sites, select:

| Existing call site | Const / pruner |
| --- | --- |
| Generic legacy compact collector | `::<false>`, `None` |
| F bounded candidate closure inside `collect_strict_term_ordinal_body` | `::<true>`, this segment's optional mutable pruner |
| Strict materialized collector | `::<false>`, `None` |
| Existing F private seed call | `::<false>`, `None` |

Construct the optional pruner only inside the admitted F segment block, before the bounded closure. The same closure serves full blocks and the held tail. Existing compile-time scoring specializations remain.

Preserve this candidate order:

1. Existing shared-attempt observation and existing injected-candidate-fault seam, once.
2. `identity.meta(doc_id)`, once.
3. If `PRUNE` and the pure block decision proves rejection, take the certified-loser sequence below. Otherwise perform the existing `prepare_ordinal_candidate` and exact charge computation.
4. Existing hash audit, exact duplicate policy, ordinal audit.
5. For ordinary candidates, existing numeric comparison/key tie-break and possible owned materialization/heap admission.

Extract step 4 into one private helper, used by both branches, with only these seven inputs: heap, identity, doc ID, key hash, hash audit, ordinal audit, duplicate state. Its order is exactly:

```text
hash_audit.verify_once(heap)
experiment.check_compact(heap, hash, || identity.key_str(doc_id))
ordinal_audit.verify_once(heap)
```

The certified-loser branch calls that helper, records the existing successful shared callback and Single-rejected witnesses once, records H's pruned row, then returns `Ok(())`. Do not return before duplicate checking. Do not re-read key metadata or duplicate the full ordinary candidate algorithm. Do not add a lint suppression or a new hot-loop trait object.

Why the omitted charge computation cannot fail here: validated key metadata bounds key length by `DocumentKey::MAX_BYTES = 1024`; layout-3 dictionary validation bounds a term by `u16::MAX`; a Single candidate's modeled charge is at most `64 + 1024 + 32 + 65535 + 4 = 66659`. The maximum-length logical admission has also succeeded. A noncompetitive ordinary candidate makes no heap reservation. The normal path must retain its actual checked charge computation and error order.

### 4.4 Preserve F's primary phase, binder and tail

Do not change production `search/execute.rs`. In particular, keep:

- real sequential cursor traversal to authoritative EOF, including corrupt/empty/dead tails;
- actual decoded-frequency scanned charge before effective-live filtering;
- F's 128-physical-posting buffer and existing live pairs;
- logical leaf, matched and scored reservations (`16*M`, `48*M`, `64*M`);
- existing effective-live examination work, membership polls and certificate agreement;
- private ledger accounting and release order matched → leaf → scored;
- first candidate-error save and suppression of all later candidate work;
- full primary barrier before authoritative B3 binder;
- binder error before saved candidate error;
- held partial tail only after primary and binder succeed.

The collector continues to increment total-hit state at its existing site before the handler. Deferred raw frequencies and final-page scoring remain unchanged. No second posting pass, count-only side query, dictionary-count answer, physical G seek, early EOF assumption or cached count substitution is allowed.

## 5. Allowed changes, test instrumentation and protected files

### 5.1 File map

All paths are relative to the repository root. New paths below are deliberately prescribed additions, not claims that they exist already.

| Path | Permitted delta |
| --- | --- |
| `crates/quervant-core/src/segment/column.rs` | §3 representation, metered accumulation, measured charge, borrowed private view, narrowly scoped test witnesses and module declaration |
| `crates/quervant-core/src/search/unified.rs` | §4 private pruner/helper and four call sites; H module declaration; the specific F test-only adjustments below |
| `crates/quervant-core/src/segment/reader.rs` | H **test module declaration/test-only access only**; no production allowance/cache/binder change |
| `crates/quervant-core/src/segment/column/perf07h_tests.rs` | New B01/B03 bodies |
| `crates/quervant-core/src/segment/reader/perf07h_tests.rs` | New B02 body |
| `crates/quervant-core/src/search/unified/perf07h_tests.rs` | New Q01–Q08 bodies and their private fixture/runner/oracle helpers |
| `crates/quervant-core/tests/common/perf07h.rs` | New public-boundary fixture and independent response oracle |
| `crates/quervant-core/tests/perf06_c2_physical.rs` | Append I01 using existing real local lifecycle helpers |
| `crates/quervant-core/tests/pr15g_b_rustfs.rs` | Append ignored RF01 using existing real remote lifecycle helpers |
| `docs/pr-artifacts/perf-07-h/**` | Plan copy, evidence runners, ledgers, reports and manifests |
| `docs/TESTING.md`, `docs/ARCHITECTURE.md`, `docs/PERF_OPTIMIZATION_ROADMAP.md`, `README.md` | Focused delivered-scope, ownership, test and status updates only |

Protect production `search/execute.rs`, `segment/postings.rs`, metadata/cache accounting, B1 map construction, request planning, scoring, projection, writer/compaction/manifest formats, S3 adapter, all Cargo files, lockfiles, features, `.github/workflows/**`, benchmark configurations, `quervant-distributed`, and G/F historical evidence. No unsafe code, dependency, public API, or blanket allowance/suppression is authorized.

### 5.2 Test controls and direct observations

Use `#[cfg(test)]` only, thread-local state, RAII restoration of the exact prior value, and a `PhantomData<Rc<()>>` guard so a control is neither Send nor Sync. Test nesting and panic unwinding. Do not use process-global toggles or environment variables.

Add these controls:

1. **H disable guard:** declines only H, leaving F active. This is the primary H-off reference on the identical request and immutable owners.
2. **BoundsFault::Allocate:** one-shot refusal after successful extension/charge, immediately before the sole allocation.
3. **BoundsFault::Retain:** one-shot refusal after an actual successful allocation and measurement of its real capacity, before population/retention; drop the actual vector. This proves allocated-refusal cleanup, not natural allocator overcapacity.

Reuse existing F force-materialized, candidate-fault, phase/ledger, B/B3, hash-collision and d3c scoped controls. Do not add an injected fake search algorithm or manufacture successful bounds/maps.

Observe at actual operation sites:

- construction attempt, requested/actual capacity, allocation attempt, record/row counts, refusal point, retained bytes;
- bound field binding and block decision with reason;
- attempted endpoint translations, rejected blocks, and successful pruned rows;
- actual calls to `prepare_ordinal_candidate` and exact duplicate-check helper;
- existing posting rows/next calls/EOF, B position work, F callbacks/ledger/phase, B3 metadata, score calls and candidate admissions.

Counters must describe real operations. A selected-route flag or an arithmetic estimate alone does not prove omitted work. Reset query observations **after** genuine warm-up, preserve construction counts separately, and record per-arm receipts.

### 5.3 Preserve existing F mechanism assertions

At the start of exactly these five existing F library bodies in `unified.rs`, arm the scoped H-disable guard for the whole body:

- `perf07f_q01_dispatch_and_low_hit_structural_guards`
- `perf07f_q02_warm_topk_masked_full_responses`
- `perf07f_q03_duplicates_ties_missing_and_owned_fallback`
- `perf07f_q04_multisegment_failure_and_recovery`
- `perf07f_q05_pit_demand_and_sibling_preservation`

Retain every existing assertion and test name. These bodies remain reference checks of F's own mechanisms; Q01–Q08 separately test production-default H. Do not disable H across the test process or integration target.

For reuse of prepared private inputs, narrowly expose the existing F test-only `PreparedStrict` and its fields, `with_prepared_strict`, `pf_limits`, `PhaseTrace` and its fields, and `phase_of` to the sibling H module with `pub(super)`. Change no algorithm in these helpers. The H module supplies its own small collection harness calling the real `collect_strict_term_ordinal_body`: `<false,false>` with **stats=None and certificate=None** for NoScores, `<true,true>` with the actual prepared statistics and certificate for Legacy/deferred. The reused preparation helper may build these objects outside the zero-consumed execution meter; the NoScores arm neither passes nor uses them. Public Q01 separately verifies its real no-score preparation behavior. Every arm gets fresh mutable meters/budgets/heap/audits over the same prepared immutable owners. Do not generalize production visibility or move test helpers into non-test code.

## 6. Implementation sequence and the pre-edit correctness checkpoint

Each successful step below ends with **record evidence and continue**. None is a request for user approval.

| Step | Exact work | Exit evidence / next action |
| --- | --- | --- |
| S00 — establish source and work ledger | Fetch/record §1 identities, clean worktree, read governing docs and named source. Inventory any existing H work. Capture tools/features and small baseline §10. | `source-identities.md`, `implementation-checklist.tsv`, baseline receipts. Continue to S01. |
| S01 — challenge the contract before production edits | Map H01–H14 to §8/§9 subcases. Record the concrete counterexamples below and confirm source supports the prescribed design. Classify any mismatch with §11. Create exact test inventory/fixture helpers and receipt runners. | `correctness-preflight.md`, named inventory with assertions planned. Do not register assertion-free Rust skeleton tests as implemented. Continue to S02 when affected design is consistent. |
| S02 — optional immutable bounds | Implement §3.1–3.3 and test-only allocation controls. Build B02's owner/accounting assertions and B01's geometry assertions to the extent independent of the view. Use existing encoders/parsers/owners, not fabricated metadata. | Metadata compiles and existing affected parser checks pass. Full B01/B02/B03 closure depends on S03: do not pause waiting for the not-yet-implemented view. Continue directly. |
| S03 — safe binding | Implement §3.4 borrowed view and direct indexing. Finish B01/B02/B03, including lifetime, field isolation, no-rebuild, budget/refusal/drop and logical decode assertions. | Full B01/B02/B03 focused PASS; no dangling ownership or query scan. Continue. |
| S04 — query integration | Implement §4 exactly, shared duplicate/audit helper, compile-time call sites, H controls/observations and specified F test adjustments. Do not change the F producer. | Q01–Q04 focused PASS incrementally; no prohibited source hunks. Continue. |
| S05 — complete adversarial acceptance | Finish Q05/Q06 resource/phase/recovery rows, Q07 sibling/refusal rows and Q08 held-view assertions. Complete every mandatory subcase; run H serial/parallel and focused F/G/B regressions. | All 11 library bodies complete; exact inventory; no reduced-scope rows. Continue. |
| S06 — real boundaries and harness | Add shared public oracle, actual I01 and RF01, mechanical H receipt/RustFS runners. Run I01; compile/list RF01. Inspect service prerequisites. | I01 complete marker; RF01 exists with every assertion; real topology ready or isolated blocker recorded. Continue with independent work. |
| S07 — audit readiness and freeze | Source-level inventory audit of all §8/§9 rows, focused PASS on relevant final inputs, tools/topology admission, adversarial self-review. Commit all executable/harness inputs as `TESTED_H`. | Deterministic readiness record; then automatically run admitted terminal groups once. |
| S08 — acceptance and publication | Run §10 terminal gates, classify failures and perform only §11 repairs. Reconcile metrics/identities, archive receipts, verify fresh extraction, update delivered docs and prepare/publish branch/PR under existing execution authorization. | §12/§14 closeout, clean source-equivalent final head. No CI polling/merge. |

Before the first production edit, explicitly answer these counterexamples in `correctness-preflight.md` using this plan's fixed answer:

| Counterexample | Required answer |
| --- | --- |
| Block endpoint equals the worst heap rank, but its incoming key is lexically smaller | Ordinary path; Q02 proves the incoming key wins. |
| A term's 128th posting is physical document 254 | H uses physical column IDs, independent of F posting-buffer boundaries; Q03. |
| A dead/nonmatching row carries the block's best rank or a MultiOne state | Physical bound remains conservative; state makes the whole block ordinary; Q02/Q03. |
| Segment B local ordinal 0 denotes `z`, while segment A's worst shared ordinal is 1 | Translate B to shared rank 3; descending must accept B; Q04. |
| A losing range contains a duplicate of an already retained key | Still run exact duplicate policy; Q04's real two-owner negative topology. |
| Losing Single has a term too long for the current logical decode budget | Max-length proof declines; ordinary row exposes the same error; B03/Q02. |
| Candidate128 fails, then decoder257 or a binder poll cancels | Primary/binder cancellation wins; Q06. |
| Candidate byte reservation fails, but later primary scanned/byte cap also fails | Primary typed error wins; Q05. |
| Optional H allocation fails after reserving allowance, then input corruption is found | Bounds drop; authoritative error remains; B02. |
| Heap becomes full midway through a block | Cached Ordinary stays ordinary until next physical block; Q02 K128. |
| Another request or PIT holds the geometry after a temporary column reader is dropped | Owner-borrowed lifetime remains valid; B01/Q08/I01/RF01. |
| Terminal QA is green but RF01 body or a negative row is missing | Readiness is false; continue implementation, do not close. |

Identifying another counterexample is welcome; resolving an unapproved semantic choice is not. Use D24 for unknown conditions.

## 7. Fixed fixtures and independent oracles

### 7.1 Oracle rules

Use real encoders, readers, compiled plans, bound identities, ordinal maps and candidate handlers. Expected keys, rank strings, score inputs, masks, totals, limits and lifecycle generations come from the literal input definitions below. Do not read candidate output, production sort keys, decoded rank maps or H counters to manufacture expected results.

Use three distinct controls where prescribed:

1. H-on production default.
2. Scoped H-off with F still active, identical request and prepared owners: exact complete response/error/phase equality.
3. Existing F force-materialized control: semantic and inherited accounting/error reference, not an assertion that physical traversal/callback timing is identical in every failure arm.

A deterministic input-only oracle may sort `(state class, raw rank bytes, raw key bytes)` with the explicitly frozen rules. It must not call the production comparator/collector. Assert the literal short arrays below as cross-checks of that oracle. Use no randomness, new test framework or dependency. Exhaustive bounded matrices and the cancellation sweep are sufficient for this PR.

For scores, write the existing independent F-style expression from input counts, without calling production scoring:

```rust
let avgdl = total_length as f64 / n as f64;
let idf = (1.0_f64 + (n as f64 - df as f64 + 0.5)
    / (df as f64 + 0.5)).ln();
let tf = tf as f64;
let dl = dl as f64;
let expected = 0.0_f64 + (idf * (tf * (1.2 + 1.0))
    / (tf + 1.2 * (1.0 - 0.75 + 0.75 * dl / avgdl)));
```

Compare `to_bits()` for actual returned Legacy scores. NoScores requires `None`, not `Some(0.0)`. Whole same-request H-on/H-off responses, including cursor fingerprints, must be equal. A changed AST, sort field or demand intentionally changes the request fingerprint; compare literal/public token components where requests differ, never demand whole-token equality across different requests.

### 7.2 H512 main corpus

Create a real one-segment index with `IndexLimits::default().with_segment_limits(SegmentLimits::default().with_block_docs_default(128))`. Pass the same limits at every local/remote reopen.

Schema:

- `d`, `f`, `p`: indexed and stored Text, cardinality Multi, analyzer `standard_folded`, details Docs / DocsAndFreqs / Positions respectively. Insert Single Text values.
- `rank`, `rank_rev`: indexed, stored and columnar Keyword, cardinality Single, normalizer `keyword`.

Documents `i = 0..511` have key `doc-{i:04}`. The three text fields contain `common` repeated `1 + i % 3` times. Thus `tf = dl = 1 + i % 3` and total field length is **1023**.

| Physical IDs | `rank` value/state |
| --- | --- |
| 0–127 | `r{127-i:04}` |
| 128–255 | `r{1000+255-i:04}` |
| 256–265 | `r{i-256:04}` |
| 266–383 | `r{2000+i-266:04}` |
| 384–511, even | Absent |
| 384–511, odd | ExplicitNull |

For each present rank numeric value `r`, `rank_rev = r{4095-r:04}`. Preserve identical Absent/Null state in the reverse field. This gives a real positive descending-pruning case without assuming insertion order.

For `rank Asc MissingLast` or `rank_rev Desc MissingLast`, K10's first eleven IDs are:

```text
[127,256,126,257,125,258,124,259,123,260,122]
```

For plain `rank Desc MissingLast`, they are:

```text
[383,382,381,380,379,378,377,376,375,374,373]
```

MissingFirst orders Missing before Null before Value; descending changes only Value order. Its first eleven IDs in either direction are:

```text
[384,386,388,390,392,394,396,398,400,402,404]
```

For the positive ascending/reverse-descending requests with K10 or K100:

| Property | H-on | H-off/F |
| --- | --- | --- |
| Physical matched rows / next calls / EOF | 512 / 513 / 1 | Same |
| Exact hits / frequency sum | 512 / 1023 | Same |
| Actual ordinary sort preparations | **384** | **512** |
| Encountered column-block decisions / rejected blocks / successful prunes | 4 / 1 / 128 | 0 / 0 / 0 |
| Identity/duplicate-check obligations | 512 each | Same |
| Primary peak entries / bytes | 1536 / 65536 | Same |
| Private execution work, zero-consumed meter | 2047 | Same |

The first block caches Ordinary; block1 (IDs128–255) rejects; block2 contains ties/winners; block3 is mixed-state. Warm-up is separate from these measured requests.

### 7.3 Sparse H512 variant

Only even IDs contain `common`; odd IDs contain `other` with the same number of tokens. Ranks and physical rows are unchanged.

- N=512 physical/effective-live rows, M=256 common matches.
- Common frequency sum=**511**; private execution work=**1279**.
- First F posting block spans physical document IDs0..254 and therefore crosses two H blocks.
- Positive rank sort: **64 pruned rows**, **192 ordinary preparations** vs256 H-off.
- First eleven matching IDs:

```text
[256,126,258,124,260,122,262,120,264,118,116]
```

Use this to detect conflation of posting and column geometry. It also supplies nonmatching-row mixed-state counterexamples.

### 7.4 U257 resource/phase fixture

One real segment, 257 live/common rows, tf=dl=1, persisted column block size128, eight-byte `doc-{i:04}` keys, seven-byte `r{:06}` rank strings:

- IDs0–127: rank127−i.
- IDs128–255: rank1000+i−128.
- ID256: rank2000.

K10 ascending: returned IDs127 down through118; lookahead117; cursor boundary `doc-0118` / `r000009`.

| Quantity | Literal |
| --- | --- |
| Work / scanned / total | 771 / 257 / 257 |
| Primary peak entries / bytes | 771 / 32896 |
| H ordinary preparations / successful prunes | 128 / 129 |
| H decisions / rejected blocks | 3 / 2 |
| Shared attempts / callbacks | 257 / 257 |
| Provisional attempts / callbacks / held-tail callbacks | 256 / 256 / 1 |
| Heap size / retained candidate bytes | 11 / 1265 |
| Retained physical IDs | 117..127 inclusive |

The long-key variant uses `"x".repeat(1016) + format!("doc-{i:04}")`, exactly1024 bytes, K100 and the same ranks. Each candidate charges1131 bytes. Generous recovery retains IDs27..127 (101 entries), charging114231 bytes.

### 7.5 Mutation and retained-view fixture

Start with H512 G1. In one mutation commit:

1. Delete keys for `{0,1,127,128,256,383,511}`.
2. Upsert `doc-0020` to text `other` in all three text fields, unchanged ranks; the replacement has one token.
3. Insert `doc-0512`, three `common` tokens in each text field, rank `r0000`, reverse rank `r4095`.

G2 has two segments,514 physical slots,506 effective-live documents,505 common matches and total live field length1009. Its first eleven positive-sort matching IDs are:

```text
[512,126,257,125,258,124,259,123,260,122,261]
```

Local compaction gives generation3,506 physical/live rows and one segment. Held G1 remains generation1 with the original responses/tokens. Remote compaction publication follows §9's existing tombstone schedule and yields remote generation4; do not copy the local generation number into RF01.

## 8. Mandatory library acceptance: exactly 11 named bodies

Register exactly these new library bodies under the respective `perf07h_tests` modules. Subcases are ordinary helper calls/loops within the named bodies; they are mandatory, not suggestions. Existing test counts remain separate. Do not turn subcases into ignored tests or reduce them after a green partial run.

| ID | Exact test name | Location | Mandatory coverage |
| --- | --- | --- | --- |
| B01 | `perf07h_b01_geometry_binding_and_lifetime` | `segment/column/perf07h_tests.rs` | §8.1 |
| B02 | `perf07h_b02_optional_budget_validation_and_release` | `segment/reader/perf07h_tests.rs` | §8.2 |
| B03 | `perf07h_b03_logical_decode_guard` | `segment/column/perf07h_tests.rs` | §8.3 |
| Q01 | `perf07h_q01_pruning_and_complete_response_parity` | `search/unified/perf07h_tests.rs` | §8.4 |
| Q02 | `perf07h_q02_threshold_ties_and_state_fallbacks` | same | §8.5 |
| Q03 | `perf07h_q03_sparse_geometry_and_masks` | same | §8.6 |
| Q04 | `perf07h_q04_duplicate_and_rank_space_preservation` | same | §8.7 |
| Q05 | `perf07h_q05_resource_precedence_and_recovery` | same | §8.8 |
| Q06 | `perf07h_q06_cancellation_binder_and_tail` | same | §8.9 |
| Q07 | `perf07h_q07_dispatch_refusals_and_siblings` | same | §8.10 |
| Q08 | `perf07h_q08_snapshot_lifecycle_and_owner_reuse` | same | §8.11 |

### 8.1 B01 — geometry, binding, lifetimes and versions

Use existing column encoders, `open_with_doc_count_metered`, `into_geometry` and `from_validated_geometry`, plus actual verified owners where needed. Never populate a successful proof by hand.

| Subcase | Input and exact obligation |
| --- | --- |
| B01.1 | Persisted sizes1,2,31,128,1024; for each size b, distinct N from `{0,1,b−1,b,b+1,2b+1}`: **27 geometry cells**. Two single Keyword fields with an I64 field between their canonical IDs. Keyword A uses `r{(37*i)%97:03}`, Z uses `r{96-(37*i)%97:03}`. Independently sort/deduplicate literal input terms, derive each local ordinal, and assert every block's endpoints/max length/identity and exact record count. |
| B01.2 | Bind each field and confirm only its contiguous slice is exposed. Per-bind H full-row observations=0; no vector copy; repeated bind shares the actual retained backing. Direct lookup at first/last row, each boundary and one-past-end; out-of-range optional lookup returnsNone. |
| B01.3 | Drop temporary `ColumnReader` while keeping bound sort handle and owner. Read valid bounds/rows afterward. Keep a second owner handle and bind through that surviving handle before dropping the first. Drop the bound handle/readers before the final owner; assert final charge release. This must compile without lifetime escape, unsafe or leaked memory. |
| B01.4 | N257,b128: put each of Missing, Null, MultiOne at physical255 in separate rows. Only block1 becomes ineligible; block0 and one-row block2 remain Single. Dictionary terms containing non-ASCII UTF-8 assert **byte** length, not character count. |
| B01.5 | Existing valid v1 literal, unmetered v2 reader, and Owned geometry expose no H view. Zero columns/zero blocks also exposeNone; ordinary accessors retain existing values/errors. Metered v2→borrowed geometry is the positive control. |

### 8.2 B02 — optional budget, corruption and owner drop

Use an isolated `MetadataBudget` and real `VerifiedSegmentState::build_cached`/shared reader. Do not warm B3/live/postings metadata while measuring base-owner charge. Derive A from the actual source's `candidate_allowance_for_test`; derive W from actual record size and inventory; establish base measured charge≤A.

| Subcase | Required outcome |
| --- | --- |
| B02.1 | Cap A and cap A+W−1: ownerSome/Ready, HNone, zero H allocation attempts, complete ordinary validation, measured base-only charge, drop balance0. |
| B02.2 | Generous cap: one real allocation, all expected records, retained charge exactly base plus actual bounds capacity; repeat reader opens/query binding do not rebuild; retain through extra owner handle and release only after last owner. |
| B02.3 | Cap A+W: if actual capacity equals request, admit; if real extra capacity cannot be funded, decline only H. Record the observed branch. No portable equality assumption or invented capacity. |
| B02.4 | Allocate fault and Retain fault, separately: one actual fired seam; owner retained without H; appropriate zero/real allocated capacity witness; surplus released at finalization; last-drop0; fresh generous owner outside scope admits. |
| B02.5 | Optional count/size/entry/allocation preflight helper boundaries: exact legal values and checked overflow/refusal without giant allocations. Real small fixture with a bounds-specific allocation ceiling decline, where ordinary metadata remains admissible. If an independently smaller ordinary allocation prevents that specific real limit arrangement, use the existing metered-column unit boundary for this row, record which boundary is exercised, and still require B02.1/.4 real owner refusals. |
| B02.6 | Corrupt last ordinal slot, corrupt state, invalid dictionary UTF-8, out-of-range dictionary offset, truncated last block, and a corrupt later metadata section. Rebuild container framing/digests with existing test helpers where necessary. Metered generous, metered optional-refused and unmetered parses return the same existing typed error/detail for the **same corrupted bytes**. No partial owner, no retained H vector, budget0. |
| B02.7 | Fault controls nested, consumed once, restored on unwind and isolated from a second thread. The worker builds a healthy real owner while parent fault remains armed; no process-wide serialization workaround. |

Every refusal has an immediate healthy recovery using the same immutable bytes and a new valid owner with a generous budget. No test “recovers” by changing production flags globally or weakening the limits under the failing arm.

### 8.3 B03 — the skipped logical decode must be proved safe

Use the actual borrowed column wrapper, not a fake Boolean certificate. Build valid geometry with Single terms of byte lengths79/80 and a late maximum. Rebind the same validated geometry through the existing borrowed reader constructor with the tested logical limits; this isolates per-value admission from unrelated whole-owner allocations.

| Subcase | Expected |
| --- | --- |
| B03.1 | Single-only maximum80 with both relevant ceilings80: `admitted_bound` succeeds; ordinary row reads succeed. |
| B03.2 | `max_single_allocation=79`, generous section-decode limit: bound declines; actual 80-byte row returns `LimitExceeded {limit:79, requested:80}` at `read_sort_row`. Earlier short rows still succeed. |
| B03.3 | `max_section_decode_bytes=79`, generous single-allocation limit: same decline and typed row failure. |
| B03.4 | A long value only on a dead/nonmatching row still makes the optional maximum proof decline; do not assert that the query itself must fail if the offending row is never a candidate. |
| B03.5 | Missing/Null/MultiOne blocks decline before endpoint use; MultiOne still follows existing full vector/string decode when sent through the ordinary query handler (Q02). Existing `b2_u07_decode_budget_79_rejects_the_80_byte_single_before_discard` stays intact. |

### 8.4 Q01 — actual pruning plus complete response equality

Warm real B/B3 owners by actual binding and consuming the exact posting cursor; build the actual snapshot ordinal map. Reuse the same owners between arms. A no-op warm-up label is not sufficient: assert Ready identities/proofs and available H view.

Run the fixed **eight positive rows**: K∈{10,100} × sort∈{rankAscLast, rank_revDescLast} × demand∈{NoScores,Legacy}. For each row run H-on, H-off/F and materialized control on the identical request.

- Assert full `UnifiedResponse` equality, independent complete projected fields, score bits, exact total, generation/view, aggregation absence, cursor binding/key/value and retained K+1 result order.
- On H-on require the §7.2 exact mechanism table, not merely `pruned>0`.
- On H-off require512 ordinary preparations and zero H decisions; F remains admitted.
- On materialized control require zero H decisions and the existing materialized route witness.
- NoScores actual BM25 calls0; Legacy final-page BM25 calls exactlyK. No H-induced score/statistics preparation.
- Certified posting position bytes/varints0. Physical posting/F callbacks/duplicate checks and primary ledger/total/work unchanged between H-on/off.
- Repeated H-on request does not allocate/build bounds again.
- Verify plain rankDescLast gives its literal winners with zero rejected blocks; this prevents calling arbitrary physical order sort-aligned.

### 8.5 Q02 — threshold, equality and state rows

| Subcase | Fixed discriminator / oracle |
| --- | --- |
| Q02.1 | H512 positive sort K1 and K127: block1 rejects128; K128: block1's first row sees fewer than129 heap entries, so cacheOrdinary and prune0 for the entire request. M≤K+1 cases K511/K512 admit no F/H Top-K. |
| Q02.2 | Two genuine segments, K1: A has keys `zz-00000`,`zz-00001`, both rank`r000005`; B has129 keys `aa-{i:05}`, all same rank. First B bound equals heap worst, so no pruning; winners/lookahead are `aa-00000`,`aa-00001`. Exercise both directions; raw-key ascending tie rule is unchanged. |
| Q02.3 | H512 rank/reverse fields × Asc/Desc × MissingFirst/Last, NoScores K10: assert input-only full order and literal MissingFirst array. The mixed-state block is ordinary; Null is distinct from Missing. |
| Q02.4 | U257 with block1's physical255 changed separately to Missing, Null or real MultiOne on a Single-cardinality sortable field using the existing accepted `rank_shape_index` fixture convention. Entire block1 is ordinary, whereas the unmodified positive control prunes it. Repeat with that row nonmatching and with it deleted: ineligibility persists. Do not replace MultiOne by Single. |
| Q02.5 | Two real segments, K1: A has keys `aa-00000`,`aa-00001`, both set in separate fixtures to Absent, ExplicitNull, or Single `m`; B has129 `bb-{i:05}` keys, all Single `z`. Exercise both directions and both missing policies: 12 rows. B prunes129 against Absent/Null only with MissingFirst; against Value `m`, B prunes129 only with Asc (either missing policy). All remaining rows prune0. A or B's first two keys are winner/lookahead according to that rule. Use real candidate admissions and actual map, not a manually inconsistent heap. |
| Q02.6 | Long losing Single and MultiOne legacy-decode fixtures from existing B2/F tests: actual ordinary typed errors and H-off parity survive. Where the metadata/logical limit itself declines H, assert that refusal explicitly; B03 separately proves the maximum-length guard. No assertion that H must prune an unsupported/erroring block. |

### 8.6 Q03 — sparse boundaries and visibility

Run sparse §7.3 positive K10 under NoScores and Legacy, H-on/H-off/materialized: assert256 totals,511 scanned frequencies,1279 private work,192 vs256 preparations,64 prunes, literal first eleven, and actual F-block/H-block crossing.

Then use independent real indexes/committed deletions for these masks:

| Subcase | Mutation / obligation |
| --- | --- |
| Q03.1 | Delete every matching even ID128..254 in the sparse corpus:192 live common hits. That physical block has no candidate and hence no H decision/prune, but all256 physical postings and frequency511 still decode. |
| Q03.2 | Delete only matching IDs128,130:254 live matches; block1 has62 live losers and62 successful prunes. Full physical postings/frequencies remain256/511. |
| Q03.3 | H512 delete best-valued ID256 and leave its physical rank as a conservative extremum. Exact literal/input-derived winners change; the retained physical bound is not tightened from the live mask. |
| Q03.4 | Set an unmatched/dead physical row in a would-be-losing block to Missing/Null/MultiOne in separate corpus variants: zero pruning of that block, all matched totals/order unchanged from the independent oracle. |
| Q03.5 | Persist column block sizes31 and1024 for the sparse corpus. Size31:17 encountered blocks,6 rejected blocks (indices5,6,7,9,10,11),92 pruned rows,164 ordinary preparations. Size1024:1 mixed-state block,0 prunes,256 preparations. Assert actual physical boundary identities and full response parity. F still uses128 posting rows. |

For masks, freeze the private execution accounting as **physical posting count P + decoded frequency sum + effective-live document count N**, not live matched M plus frequency plus N. Require these literals and actual ledger receipts:

| Row | P | Frequency sum | N | M | Work | Peak entries / bytes | Preparations / prunes |
| --- | --- | --- | --- | --- | --- | --- | --- |
| Q03.1 | 256 | 511 | 448 | 192 | 1215 | 576 /24576 | 192 /0 |
| Q03.2 | 256 | 511 | 510 | 254 | 1277 | 762 /32512 | 192 /62 |
| Q03.3 | 512 | 1023 | 511 | 511 | 2046 | 1533 /65408 | 383 /128 |

Q03.1/.2 first eleven IDs remain the sparse literal in §7.3. Q03.3 first eleven are `[127,126,257,125,258,124,259,123,260,122,261]`. Do not reuse all-live N after deletions.

### 8.7 Q04 — duplicate obligation and rank-space identity

**Q04.1 real losing duplicate, Linear mode.** Build two independent writer-produced positional segments, then combine them using existing `ReaderSnapshot::for_test` with all physical documents live. This intentionally invalid duplicate-live topology tests corruption handling; one normal writer would correctly mask the older key and cannot serve this negative fixture.

Segment A has two rows: `aa-dup00/r000000` and `ab-keep0/r000001`, both common/tf1. Segment B has129 rows: row0 `aa-dup00/r001000`; rows1..128 `zz-{i:05}/r{1000+i:06}`, all common/tf1. Use b128,K1,Asc, shared actual B1 map, genuine warm B/B3. Start the real private collector with empty heap, zero meter and total0.

A naturally retains two entries/230bytes. B's best shared rank2 is strictly worse than worst1. Require:

- H rejected-block/proven-loser-attempt witness before the exact duplicate error; successful prunes0.
- `CorruptIndex` detail exactly `duplicate live document key across segments`, equal H-off/materialized.
- work393, scanned131, physical131, next calls133, EOF2, barriers2, completed segments1.
- shared attempts/callbacks3/2, provisional1/0, aggregate tail callbacks2 from A and **zero B tail callbacks**.
- total_hits3, heap2/global230. Both primary ledgers release; B's ledger preserves incoming global230 and peaks16742 bytes.

**Q04.2 Prefilter mode.** A has101 common rows `aa-{i:05}` / `r{i:06}`, i0..100. B has129 common rows; first key duplicates `aa-00000` at rank1000, remaining keys `zz-{i:05}` / rank1000+i. K100 uses actual production Prefilter/P2. A fills101 entries/11615bytes; B must enter proven-loser branch then report the same exact duplicate error. H successfulprunes0, total_hits102, retained heap101/11615. Keep same-owner H-off/materialized controls and per-segment ledger release assertions.

**Q04.3 collision and ExactSet controls.** Change B's duplicate key to distinct `zz-00000`; force its fingerprint equal to A's first key using the existing scoped hash hook **before real B3 warm-up**, and keep the scope active through collection. Exact byte comparison must distinguish them; H prunes all129 B rows and public winners remain A. Exercise K1 andK100. Separately use existing scoped ExactSet strategy: compact admission is refused, H decisions0, ordinary duplicate behavior preserved. Do not add a production collision or strategy flag. Restore scoped controls and prove healthy recovery.

**Q04.4 local ordinal collision.** Real segment A: `a-000000/a/other`, `a-000001/m/common`, `a-000002/n/common`. Real segment B:129 keys `b-{i:06}`, all rank`z`, common. Shared dictionary `[a,m,n,z]`; B local0 maps to shared3. Total131,K1.

- Asc winner/lookahead=`a-000001/m`,`a-000002/n`; B prunes129, ordinary preparations2.
- Desc winner/lookahead=`b-000000/z`,`b-000001/z`; B prunes0, ordinary preparations131.
- Exact H-off complete response/token parity and literal fields. This must fail if B local0 is compared directly to A shared ranks.

### 8.8 Q05 — exact limits, saved failure precedence and recovery

Use U257 with both demands, one prepared immutable input set per request, and a fresh **zero-consumed private execution meter** per arm. Do not impose these private-execution constants on a whole public request that also pays preparation work. H-off leaves F active; materialized control checks semantic/accounting parity where stated.

For each row below, set only the named cap; all other caps are the existing generous hard maxima. Require exact `SearchError::ResourceLimit {limit, requested}`, actual pre-/post-Drop ledger snapshots, no tail completion, and immediate generous recovery on the same owners.

| ID | Refusal | Limit / requested | Work / scanned | Ledger before Drop: entries / bytes | F next / EOF |
| --- | --- | --- | --- | --- | --- |
| L01 | Leaf entries | 256 /257 | 514 /257 | 256 /4096 | 257 /0 |
| L02 | Matched entries | 513 /514 | 771 /257 | 257 /4112 | 258 /1 |
| L03 | Scored entries | 770 /771 | 771 /257 | 514 /16448 | 258 /1 |
| L04 | Leaf bytes | 4111 /4112 | 514 /257 | 256 /4096 | 257 /0 |
| L05 | Matched bytes | 16447 /16448 | 771 /257 | 257 /4112 | 258 /1 |
| L06 | Scored bytes | 32895 /32896 | 771 /257 | 514 /16448 | 258 /1 |
| L07 | Scanned frequencies | 256 /257 | 512 /256 | 256 /4096 | 257 /0 |
| L08 | Total work | 770 /771 | 514 /257 | 257 /4112 | 258 /1 |

For incoming global0, segment and outstanding counters both equal the listed pre-Drop balances and all fields are0 after Drop. Independently test exact overall caps entries771, bytes32896, scanned257 and work771; each whole collection succeeds. The earlier intermediate thresholds are refusal points, not whole-query success limits.

**L09 incoming global300:** establish an explicitly owned real `budget.reserve_global_bytes(300)` reservation before collector entry and release it exactly once after each arm. Repeat byte rows at4411/4412,16747/16748,33195/33196 and overall exact33196. The primary ledger's global field remains300 before and after Drop, while segment/outstanding balances return0. Actual heap bytes are separate and must be released before checking the final whole harness balance0. Do not compare the complete post-Drop snapshot to default when global300 is retained.

**L10 paired saved candidate:** repeat L01–L08 with actual `CandidateFaultGuard::arm(128)`. The fault occurs before H's proof check and is saved; each later primary typed failure wins. Every one of these eight rows permits the second full posting block, so H-on/H-off each require129 shared attempts/128 successful callbacks, unconditionally. Materialized control may execute zero candidate operations before a primary failure; require the same winning typed error and accounting, not synthetic callback parity.

**L11 real candidate-byte failure:** long-key U257,K100, byte cap32896. The30th candidate (physical29) requests33930 after29 admissions retain32799. Require exact `ResourceLimit(32896,33930)`,30/29 attempts/callbacks, heap29, H successfulprunes0 because the heap never filled101, full primary work771/scanned257 and balanced primary ledger. Pair with scanned256 (L07 wins) and byte cap32895 (L06 wins over pending33930). Run H-off and actual materialized controls.

**L12 complete recovery:** after each L11 refusal, on the same prepared owners with a fresh budget of1,000,000 bytes, require heap101/114231, retained IDs27..127, exact full public K100 response, score bits or None as demanded, fields, total257, generation/view and token boundary. Every other refusal recovers to U257's full K10 response and §7.4 mechanism values. A successful private `Ok(())` alone is not a complete public recovery assertion.

### 8.9 Q06 — precise cancellation, binder and held-tail ordering

For each demand, prepare once and reuse owners for every arm. Independently capture healthy H-on and H-off `PhaseTrace` sequences from the actual private collector. They must be equal, have526 polls, Decoder257 at absolute261 and the two ReadyBinder polls at525/526. These are private-collector literals, not public-search poll counts.

| Subcase | Required result and witnesses |
| --- | --- |
| C01 | Candidate fault128, generous caps:129/128 shared and provisional attempts/callbacks, fault1,total129; full physical257/next258/EOF1/barrier1,work771/scanned257; binder runs, then exact injected detail; tail0, completed0, ledger0→0. |
| C02 | Fault128 plus cancellation at actual Decoder257: Cancelled wins; physical256,next257,work512/scanned256; ledger256/4096→0; attempts129/callbacks128; no EOF/barrier/binder/tail. |
| C03 | Fault128 plus cancellation at each real binder poll525/526: Cancelled wins; complete primary771/257 and0→0 ledger; pending candidate remains suppressed; no tail/completion. |
| C04 | Exhaustive absolute targets1..527, fault128 armed, H-on/H-off: targets1..526 Cancelled, target527 exact saved candidate error. Compare full captured prefixes, error variants/details, work/scanned and all actual releases. First setup poll may precede ledger creation; assert no receipt there, not a fabricated zero receipt. |
| C05 | Fault256 on held tail: shared257/256,fault1,total257; provisional256/256, H ordinary preparations128 and successfulprunes128 before fault; primary/binder complete; tail callbacks0/completed0. |
| C06 | Fault256 plus binder cancellation525/526: shared256/256,faults0,total256,tail0; binder wins before the tail seam. |
| C07 | Nested H-disable guard, panic unwind, and worker thread isolation restore exact prior control state. End every refusal arm with immediate same-owner generous recovery, full response parity and no lingering fault; require successful tail once on recovery. |

Do not insert cancellation into H's proof lookup. The exhaustive trace is meant to detect accidental new polls or omitted inherited polls. If literal traces differ on the verified base before H edits, preserve both receipts and apply source-drift D03; do not rewrite the expected trace to match a candidate.

### 8.10 Q07 — dispatch, optional proof refusals and siblings

Use H512, complete literal response checks where successful, and direct H decision/prune counters. Every row below is mandatory; parameterize within this body.

| Row | Input / setup | Required route observation |
| --- | --- | --- |
| D01 | Fresh owner before B/B3 warm-up, then repeated warm eligible request | First path keeps existing fallback; warm path reaches H with128 prunes. Record actual B/B3 readiness, not just cold/warm labels. |
| D02 | Valid base owner with H budget refusal and with each bounds fault | F remains available after real B/B3 preparation, H view absent/decisions0; exact complete response equals generous H case. |
| D03 | Existing real B3 Unavailable/refused owner and existing B cache cold/evicted/contended proof fixtures, respectively | Existing F refusal, zero H; no extra initializer/poll/wait from H. Use actual inherited seams, not hand-set ready booleans. |
| D04 | `count_only` on d/f/p common | Exact512, no hits/token/aggregation, H decisions0; F/G CountOnly contract unchanged, no G seek. |
| D05 | d/f Top-K NoScores; legacy-interleaved positional fallback from existing fixture | Existing materialized route, H0; full result parity with input oracle. Docs Legacy capability rejection remains exact existing typed rejection. |
| D06 | Force existing eager-score mode for p; force materialized F; ExactSet compact refusal | Each zero H; retain actual scorer/route witnesses and correct response/error. |
| D07 | Cursor second page from actual first-page token; stale token on different snapshot | Continuation zero H and literal second page; stale typed rejection before provider activity. |
| D08 | And([Term]), two-term Boolean, phrase on p, relevance/native sort, two-field sort | Each zero H, existing response semantics; do not redesign these requests to make them eligible. |
| D09 | Empty/singleton indexes and M≤K+1 | No H and unchanged totals/tokens. Use actual canonical CountOnly for zero-hit mode, not an invalid demand combination. |
| D10 | Existing aggregate count request and existing batch API with Legacy,NoScores,CountOnly slots | Exact count512 and per-slot standalone response parity; H0 in batch/aggregation. Preserve slot errors and actual existing batch-cancellation behavior. |
| D11 | Bad/unsupported demand combinations and typed/geo sibling regression inputs already in F/D suites | Same typed rejection or existing generic path; H0. Reuse request constructors and current tests, do not invent invalid public APIs. |

For D02's real owner budget setup, use the established owner-replacement/test snapshot pattern from F reader/collector tests so metadata admission is controlled without charging unrelated lazy caches into B02's isolated budget arithmetic. If exact owner insertion APIs have changed, D03 applies; do not fabricate a proof object.

### 8.11 Q08 — generation, owner reuse, batch and held PIT

Run §7.5 in memory through the real index writer, snapshot, mutation, compaction and no-op APIs. Execute the §9 fixed ten-request bundle on G1, G2, compacted G3 and held G1. Independently verify the same literals; internal tests additionally use H-off on the identical snapshot/request to compare complete responses, scores and tokens.

- Hold the actual G1 owner and response vector through all mutations and compaction; held replay equals it exactly.
- Same-view repeated requests retain the same geometry/bounds backing and do not rebuild. New segment/generation gets its actual owner; no stale ordinal/mask reuse.
- Verify physically unchanged originals, local generations1/2/3 and no-op generation3.
- On held G1 after current G3, run the existing batch API for Legacy/NoScores/CountOnly requests and existing count aggregation: per-slot results equal standalone held G1, aggregate512. Current G3 counterparts total505.
- Selected generation/view and request fingerprint remain correctly bound. No new identity is based only on field name, path, generation number, or mutable index pointer.

## 9. Mandatory real-boundary integration

There are **two additional named integration bodies**. Together with §8, the new inventory is11 library bodies +1 real-Fs body +1 ignored real-RustFS body. An ignored RF01 declaration is not execution evidence.

### 9.1 Shared public fixture and ten-request bundle

Implement `tests/common/perf07h.rs` using public production APIs, following the structure of `tests/common/perf07f.rs` without editing the F fixture. Required helpers are `schema`, `limits`, `document`, `document_other_20`, `document_512`, `rank_for`, `rank_rev_for`, `ViewCase::{G1,G2}`, `expected_fields`, `bm25_oracle`, `assert_page`, `assert_token`, `verify_view_with_hook`, `verify_view`, `assert_view_counts`, and `expect_stale_token`. Both integration targets use the existing direct-module convention `#[path = "common/perf07h.rs"] mod perf07h;`; do not add a `common/mod.rs` framework.

The hit-bearing requests use TopK10, `Budgets::new()`, `NeverCancel`, `SearchLimits::default()`, and exactly:

```rust
Projection::Fields(vec!["p".to_owned(), "rank".to_owned(), "rank_rev".to_owned()])
```

Use `SortField::new` and assign its `missing` field for MissingFirst; do not invent a sort API. `UnifiedRequest` has query, sort, top_k, projection, after and demand. Use `UnifiedRequest::count_only(query)` for V08.

| ID | Query | Demand | Sort | Cursor |
| --- | --- | --- | --- | --- |
| V01 | p:common | Legacy | rank Asc MissingLast | None |
| V02 | Exact V01 repeat | Legacy | Same | None |
| V03 | p:common | NoScores | rank Asc MissingLast | None |
| V04 | p:common | Legacy | rank_rev Desc MissingLast | None |
| V05 | p:common | NoScores | rank_rev Desc MissingLast | None |
| V06 | p:common | NoScores | rank Asc MissingFirst | None |
| V07 | p:common | NoScores | rank_rev Desc MissingFirst | None |
| V08 | Canonical count_only(p:common) | CountOnly | Empty | None |
| V09 | And([p:common]) | NoScores | rank Asc MissingLast | None |
| V10 | Same request identity as V03 | NoScores | Same as V03 | V03's actual token |

The hook runs only immediately after V01 and V02 for provider-transfer observations. Return the complete ten-response vector for held-PIT equality.

| View | V01–V05 and V09, first10 IDs | V06/V07 | V10 second page |
| --- | --- | --- | --- |
| G1 and held G1 | 127,256,126,257,125,258,124,259,123,260 | 384,386,388,390,392,394,396,398,400,402 | 122,261,121,262,120,263,119,264,118,265 |
| G2 and compacted | 512,126,257,125,258,124,259,123,260,122 | Same even IDs | 261,121,262,120,263,119,264,118,265,117 |

For every hit, assert exact logical key, full ordered projected field values (Absent and ExplicitNull remain distinct), score bits/None, exact total, expected generation, view0 and no aggregation. V08 has empty hits/no cursor/no aggregation. Every hit-bearing page has a token, with actual snapshot binding and `last_score=None` even for Legacy field sorting.

| View | V01/V02/V03/V09 token boundary | V04/V05 boundary | V06/V07 boundary | V10 boundary |
| --- | --- | --- | --- | --- |
| G1 | key260 / r0004 | key260 / r4091 | key402 / Missing | key265 / r0009 |
| G2/compacted | key122 / r0005 | key122 / r4090 | key402 / Missing | key117 / r0010 |

V02 equals V01 completely. Held G1 replay equals the original vector completely. V09 and V03 match hits/metadata/public token components, **not the complete cursor fingerprint**, because And([Term]) and Term have different canonical request identities. Do not exchange Legacy and NoScores tokens.

Increment `HCounts` only after actual success/assertions: `successful_searches`, `hit_checks`, `token_checks`, `stale_errors`. Per view:10/90/9/0. Four views plus one stale rejection: **40/360/36/1**. Do not reuse F's48/1260/32/4/1 marker or add artificial searches to preserve an old number.

### 9.2 I01 — real FsDirectory

Append `perf07h_i01_real_fs_sort_bound_lifecycle` to `crates/quervant-core/tests/perf06_c2_physical.rs`. Use the existing real temporary-root/FsDirectory lifecycle helpers. All index creation/reopening uses the §7.2 limits through actual `Index::create_with_limits` / `Index::open_with_limits` APIs.

1. Assert task-owned fresh root; write512 G1 documents; commit `(generation, documents, segments_added, no_op)=(1,512,1,false)`.
2. Drop the writer/index and reopen from disk. Pin actual G1 PIT and retain its snapshot/owners. Record original immutable segment-object bytes.
3. Run V01–V10: generation1,1 segment,512 physical/live,512 common.
4. Apply §7.5's exact deletion/upsert/insertion schedule; commit `(2,2,1,false)`. Drop/reopen current writer/index separately; G2 has2 segments,514 physical,506 live,505 common.
5. Before G2 bundle, reuse the actual G1 V01 token with the same Legacy request on G2: require `SearchError::Query(QueryError::InvalidQuery(InvalidQueryReason::CursorPitMismatch))` once.
6. Run G2 bundle. Compact through the existing real API; assert `(generation, documents, segments_merged, no_op)=(3,506,2,false)`.
7. Subsequent ordinary commit is `(3,0,0,true)`. Drop/reopen compacted generation3 with one segment and506 physical/live; run bundle.
8. Run held G1 bundle and compare complete response vector with step3. Original immutable segment bytes remain byte-identical.
9. Drop all owners/handles, remove only exact owned test root and assert it no longer exists.

Print only after all assertions and actual cleanup:

```text
PERF07H_I01_PASS successes=40 hit_checks=360 token_checks=36 stale_errors=1 root_removed=true
```

### 9.3 RF01 — real S3/RustFS cold lifecycle

Append `perf07h_rf01_real_rustfs_sort_bound_lifecycle` to `crates/quervant-core/tests/pr15g_b_rustfs.rs`, ignored with the same actual-service requirement convention as F RF01. Use the existing `require_env`, S3 store, async runner, `RemoteConfig`, `RemoteIndex` and provider-stat APIs. Do not add a fake adapter or service API.

Use one unique task prefix and four workspaces named `initial`, `g1`, `g2`, `compacted`; each must be absent before its first open. Pass the H limits at create/open. Reuse the existing F remote lifecycle schedule:

1. Create/publish G1 in initial workspace, then drop and remove that workspace.
2. Cold-open G1 into absent g1 workspace from RustFS. Pin and hold G1 PIT; run bundle. Provider `transfer_stats().requests()` immediately after V01/V02 must be **(1,1)**.
3. Apply the exact mutations and publish G2. Cold-open into absent g2 workspace. Before its first search, reject G1's actual V01 token with provider request delta **0**. Run bundle; pair **(2,2)**.
4. Compact locally to generation3. Use the **existing F absent-key tombstone publication** sequence to publish remote generation4; do not design a mutation-free remote compaction protocol. Cold-open in absent compacted workspace; physical/live506, one segment; bundle pair **(1,1)**.
5. Replay held G1, exact original response-vector equality; original immutable object bytes remain unchanged. Drop all owners before deleting exact owned workspaces and assert absence.

Remote generations are **1,2,4,1** across G1/G2/compacted/held. Local I01 generations are1,2,3,1. Provider pairs count actual segment-provider requests, not all S3 operations.

For the remote original-byte assertion, use existing public object APIs: after G1's V01/V02 provider pair is captured, iterate held `g1_snapshot.segments()`. For each segment, compute `g1_config.prefix().object_key(segment.meta().object_key())`; fetch with `ObjectStore::get(store.as_ref(), &key, None, &TransferLimits::new(segment.meta().descriptor().length)).await`; require `segment.meta().descriptor().matches(&bytes)` and retain the exact key, descriptor and bytes. After G4 publication and held replay, GET the same exact keys under the same transfer limits, recheck descriptors and byte equality. Import `ObjectStore`/`TransferLimits` from the existing object-store contract. These direct reads stay outside provider-pair measurements and do not replace cold provider fetching. Do not invent a remote immutability helper or assume F already provides one.

Final body marker:

```text
PERF07H_RF01_PASS successes=40 hit_checks=360 token_checks=36 stale_errors=1 pairs=(1,1),(2,2),(1,1)
```

The service runner separately must prove successful exit and exact container absence. A test marker without session cleanup/source receipts does not close RF01.

### 9.4 Authoritative topology and mechanical runners

Create `docs/pr-artifacts/perf-07-h/run-local.sh` by copying G's `run-local.sh` and mechanically substituting `PERF07G`→`PERF07H`, `perf07g`→`perf07h`. Preserve its frozen clean-source checks, external-evidence restriction, unique labels, argv capture and separate command/tee/source/metadata statuses.

Create H's `run-rustfs.sh` by copying `docs/pr-artifacts/perf-07-f/run-rustfs.sh` and only these mechanical changes: `PERF07F`→`PERF07H`, `perf07f`→`perf07h`, task prefix/labels, the exact construction-body replacement `perf07f_rf01_real_rustfs_bounded_execution_lifecycle`→`perf07h_rf01_real_rustfs_sort_bound_lifecycle`, and `+stable`→`+1.98.1` including version capture. A global prefix replacement alone leaves the wrong `bounded_execution_lifecycle` suffix; fix it explicitly. Preserve health/setup/error/cleanup logic. `bash -n` both runners and review the mechanical diff; also verify the construction filter registers exactly the one H body. Syntax checking cannot detect a zero-test filter. Do not rewrite the harness.

The prescribed real topology remains:

- Working Podman first; otherwise working Docker. A binary existing is not proof of a responsive runtime.
- Pinned image `rustfs/rustfs@sha256:1803faef57627e2d9c2e7d89d655d712ddded5389040054987163043fecb6a3c`.
- First available loopback port among19007,19017,19027; unique task bucket/prefix.
- Existing30 health probes, each `curl --max-time 5`, with one-second intervals. This bounded service-readiness policy is not a time limit on the overall task.
- Exact returned64-hex container ID, source checks around gates, cleanup by that ID, responsive-runtime check and full-ID listing proving absence. Never delete containers by broad name filters or reset the shared runtime.
- No credential/environment dumps; record credential presence and redacted topology only.

Normal path uses **one terminal service session** after readiness. Its first target runs all8 ignored `pr15g_b_rustfs` bodies including RF01; then the existing1-body B1 and7-body proxy targets. A separate construction RF01 run is allowed only for a concrete focused defect/recovery investigation, not a mandatory duplicate campaign. I01 is the preterminal real-boundary focused check; RF01 must be fully implemented and compiled/listed before terminal admission.

## 10. Verification schedule, readiness and exact commands

### 10.1 Gate classes and normal order

All commands run from the workspace root with experimental overrides `QUERVANT_PR15I_D3C_STRATEGY` and `QUERVANT_PR15I_D3C_PREFILTER_PROFILE` absent. Capture actual Rust/Cargo versions for1.98.1 and1.85.0, cargo-llvm-cov, Git, shell, Python and runtime/image identity. The inspected CI uses1.98.1 and MSRV1.85.0; do not silently substitute an unpinned `stable` alias.

| Group | Class / timing | Purpose / pass rule | Invalidation / next action |
| --- | --- | --- | --- |
| B0–B2 | Baseline, S00, before affected edits | Small predecessor checks below; actual counts/errors preserved | A baseline failure requires §11 classification, not broad speculative QA. |
| Per-body H checks | Focused, after relevant S02–S06 edits | Unique named body passes every prescribed subcase | Repeat affected body after edits; keep implementing. |
| H inventory, serial, parallel, F/G/B regressions, I01, focused Clippy, RF01 compile/list | Focused closure on completed source, before terminal | Exact inventory/counts; representative real local path; current candidate passes | Any required missing assertion keeps readiness false. |
| T04–T06 real service | Terminal, READY_REMOTE | Actual8/1/7 target counts, H/F/B markers, source receipts, session/cleanup success | Run first among terminal groups when available to expose boundary issues before long local QA; apply §10.5 if inputs change. |
| QA01–QA15 and QA17 | Terminal, READY_LOCAL, frozen `TESTED_H` | Exact supported configurations, zero failures, Lines≥85 both coverage regimes | One normal campaign. Preserve failures; repair under §11; rerun affected gates only after renewed readiness. |
| DOC/IDENTITY/ARCHIVE/DISK | Closeout | Source-equivalent final head, valid receipts/links/hashes, clean diff, disk disposition | Docs-only amendments repeat these checks, not Rust/service gates. |
| Hosted CI / timing / cross-engine campaigns | Outside this execution | Record UNOBSERVED / NOT APPLICABLE | Do not poll, wait, alter triggers or make performance claims. |

Focused commands are not redundant terminal standalone reruns: workspace QA executes their applicable bodies again on `TESTED_H`; the special8-thread H check and direct mechanism receipts are retained from the same source or explicitly source-equivalent focused candidate. Do not add a second full T01–T03 campaign merely to rename those receipts.

### 10.2 Baseline and focused invocations

Small baseline:

```bash
cargo +1.98.1 test -p quervant-core --lib perf07g_ -- --test-threads=1 --nocapture
cargo +1.98.1 test -p quervant-core --lib perf07f_q02_warm_topk_masked_full_responses -- --test-threads=1 --nocapture
cargo +1.98.1 test -p quervant-core --lib b1_u02_standalone_parser_accepts_both_known_versions -- --test-threads=1 --nocapture
```

Expected unique bodies:10,1,1. Stop treating a filter as evidence if it matches0 or an unexpected set; inspect `--list` and apply D04.

During implementation, a single named H body uses the same `--lib <exact-unique-name>` form, requiring exactly1 passed/0 failed. At focused closure run:

```bash
cargo +1.98.1 test -p quervant-core --lib perf07h_ -- --list
cargo +1.98.1 test -p quervant-core --lib perf07h_ -- --test-threads=1 --nocapture
cargo +1.98.1 test -p quervant-core --all-features --lib perf07h_ -- --test-threads=8 --nocapture
cargo +1.98.1 test -p quervant-core --lib perf07f_ -- --test-threads=1 --nocapture
cargo +1.98.1 test -p quervant-core --lib perf07g_ -- --test-threads=1 --nocapture
cargo +1.98.1 test -p quervant-core --lib perf07b_ -- --test-threads=1 --nocapture
cargo +1.98.1 test -p quervant-core --test perf06_c2_physical perf07h_i01_real_fs_sort_bound_lifecycle -- --exact --test-threads=1 --nocapture
cargo +1.98.1 clippy -p quervant-core --all-targets --all-features -- -D warnings
cargo +1.85.0 clippy -p quervant-core --all-targets --all-features -- -D warnings
cargo +1.98.1 test -p quervant-core --all-features --test pr15g_b_rustfs --no-run
cargo +1.98.1 test -p quervant-core --all-features --test pr15g_b_rustfs perf07h_rf01_real_rustfs_sort_bound_lifecycle -- --ignored --exact --list
bash -n docs/pr-artifacts/perf-07-h/run-local.sh
bash -n docs/pr-artifacts/perf-07-h/run-rustfs.sh
```

Expected H library inventory11, serial11/0, parallel11/0; existing F12/0, G10/0, B20/0; I01 exactly1 plus40/360/36/1/root-removed marker; RF01 list exactly1 registered ignored body, **not executed**. Do not count `--no-run`/`--list` as RF01 passing.

Use unique source-qualified receipt labels such as `F-B01`, `H-LIST`, `H-SERIAL`, `H-PARALLEL`, `REG-F`, `REG-G`, `REG-B`, `H-FS`, `LINT-STABLE-CORE`, `LINT-MSRV-CORE`, `RF-COMPILE`, `RF-LIST`. Increment attempt directories, not overwritten labels.

### 10.3 Deterministic readiness predicates

**READY_LOCAL is true only if all of these are true:**

1. Every production requirement S02–S04 and every §8/§9 body, subcase, assertion, literal oracle and recovery is present. RF01 code and its complete fixture are included even if its service is externally unavailable.
2. `implementation-checklist.tsv` has no mandatory MISSING/PARTIAL row. Every H01–H14 invariant has the prescribed positive/negative evidence mapping. Conditional allocator-capacity branch disposition follows B02.3 only; it is not a waiver of B02.4.
3. All applicable current focused checks in §10.2 passed on the final source inputs; I01 actually executed and removed its root. Errors are classified and resolved; no failing focused gate is hidden by a repeat.
4. A source-level audit confirms tests assert the mechanism/error/cleanup, not just that calls succeed. No source changes lie outside §5. No planned case is deferred for effort.
5. All executable/test/harness inputs are committed and clean. Record `TESTED_H` full SHA/tree. The readiness record can be external until final docs; it need not dirty the frozen source.
6. Both Rust toolchains and required local QA tools are ready. Required future local commands have known exact forms and evidence destinations.

**READY_REMOTE = READY_LOCAL plus:** RF01 compile/list succeeded; the runtime responds; the pinned image is available or can be pulled under ordinary authorized setup; chosen loopback port and unique task bucket/prefix are available; the exact runner inputs/cleanup method are ready. The runner still performs its authoritative setup checks.

If a service prerequisite is genuinely blocked, mark only the remote group BLOCKED and continue the independently ready local group. If an implementation/assertion row is missing, readiness is false: continue implementation/focused diagnosis, not terminal QA. Lack of time or a large matrix is never a readiness exception.

### 10.4 Terminal invocations

Route each local command through H's unchanged local receipt runner:

```bash
PERF07H_EXPECTED_HEAD="$TESTED_H" PERF07H_EVIDENCE="$PERF07H_LOCAL_EVIDENCE" \
  bash docs/pr-artifacts/perf-07-h/run-local.sh QA01 \
  cargo +1.98.1 fmt --all -- --check
```

`TESTED_H` is the verified40-hex commit; `PERF07H_LOCAL_EVIDENCE` is an absolute, task-owned directory **outside** the repository. The remaining table supplies command argv for the same runner. Set actual values, never literally execute placeholder angle-bracket strings.

| Gate | Exact command argv | Required result |
| --- | --- | --- |
| QA01 | `cargo +1.98.1 fmt --all -- --check` | Exit0 |
| QA02 | `cargo +1.85.0 fmt --all -- --check` | Exit0 |
| QA03 | `cargo +1.98.1 clippy --workspace --all-targets -- -D warnings` | Exit0, no warnings |
| QA04 | `cargo +1.98.1 clippy --workspace --all-targets --all-features -- -D warnings` | Same |
| QA05 | `cargo +1.85.0 clippy --workspace --all-targets -- -D warnings` | Same |
| QA06 | `cargo +1.85.0 clippy --workspace --all-targets --all-features -- -D warnings` | Same |
| QA07 | `cargo +1.98.1 test --workspace --all-targets` | Zero failures; actual aggregate counts |
| QA08 | `cargo +1.98.1 test --workspace --all-targets --all-features` | Same |
| QA09 | `cargo +1.85.0 test --workspace --all-targets` | Same |
| QA10 | `cargo +1.85.0 test --workspace --all-targets --all-features` | Same |
| QA11 | `cargo +1.98.1 llvm-cov --workspace --all-targets --fail-under-lines 85` | Exit0, zero test failures, actual workspace **Lines≥85%** |
| QA12 | `cargo +1.98.1 llvm-cov --workspace --all-targets --all-features --fail-under-lines 85` | Same |
| QA13 | `cargo +1.98.1 doc --workspace --no-deps` | Exit0 |
| QA14 | `cargo +1.98.1 doc --workspace --all-features --no-deps` | Exit0 |
| QA15 | `cargo +1.98.1 bench --workspace --no-run` | Exit0; compilation only |
| QA17 | `env RUSTUP_TOOLCHAIN=1.98.1 bash benchmarks/scripts/test-scripts.sh` | Fresh108/0, actual five profiling-fixture classifications; record environment-dependent branches |

Do not freeze G's historical workspace test counts or coverage values as H's values. H adds tests and production lines. Capture Lines, Regions and Functions under their correct labels. The hard gate is workspace Lines, including all applicable production crates; no new exclusions, lowered threshold, selective-file report, or missed-test reclassification is authorized. Inspect new-branch coverage as well as aggregate percentage.

Real-service command:

```bash
PERF07H_SERVICE_MODE=terminal \
PERF07H_EXPECTED_HEAD="$TESTED_H" \
PERF07H_EVIDENCE="$PERF07H_REMOTE_EVIDENCE" \
  bash docs/pr-artifacts/perf-07-h/run-rustfs.sh
```

The mechanically copied runner executes:

| Gate | Exact inner command | Required |
| --- | --- | --- |
| T04 | `cargo +1.98.1 test -p quervant-core --all-features --test pr15g_b_rustfs -- --ignored --nocapture --test-threads=1` | **8 passed**, H RF01 marker and existing required target markers |
| T05 | `cargo +1.98.1 test -p quervant-core --all-features --test perf06_b1_rustfs -- --ignored --nocapture --test-threads=1` | **1 passed**, existing B1 pass marker |
| T06 | `cargo +1.98.1 test -p quervant-core --all-features --test pr13_remote_proxy -- --ignored --nocapture --test-threads=1` | **7 passed**, existing h06–h12 coverage |

Session exit0, cleanup_failed0, successful source checks and exact container absence are mandatory. Do not run every ignored workspace test, all RustFS targets, adapters, profilers or stage probes beyond this table. They are not new H acceptance gates.

### 10.5 Failure invalidation and bounded reruns

Preserve the failing attempt first. Accumulate all authorized related fixes, finish their tests, restore readiness and freeze a new source before repeating expensive gates. Do not run the entire matrix after each small intermediate edit.

| Change after qualifying receipts | Invalidation / required rerun |
| --- | --- |
| Production bounds/query code, production limits/feature/dependency input | Affected focused bodies plus H suite/F/G/B/I01, all local terminal QA, and T04–T06 on new frozen source. Production changes invalidate the real-service qualification. |
| H library test-only body/control/helper, with byte-identical integration production library and remote test/fixture/harness inputs | Focused affected bodies/H serial+parallel, formatting/Clippy, four workspace test regimes and both coverage regimes. Carry over remote results only with explicit byte-equivalence of every relevant source/input and unchanged tool/topology contract. Do not relabel the old source receipt as executed on new head. |
| Shared integration fixture, I01 or RF01 body | Rerun affected integration and local Rust test/coverage/lint gates. RF01/shared remote fixture invalidates T04 and session cleanup; carry over T05/T06 only if their production/test/harness inputs are proved identical and the new session contract is unchanged. |
| Receipt/service runner implementation | Rerun syntax checks and gates whose capture/topology/cleanup could change. If only a report link changes, use docs-only row. |
| Formatting repair in executable/test files | New immutable candidate; apply the corresponding source/test row. Do not count unfrozen format changes as source-equivalent acceptance by assertion. |
| Docs/evidence/report/roadmap text only, no runner or embedded executable verification-input change | No Rust/service rerun. Check exact path delta, source equivalence, links, manifests, archive extraction/hashes and `git diff --check`. |
| Environment-only failure with unchanged inputs | Preserve failed receipt, correct the diagnosed environment, rerun the failed gate with a new attempt label. Other valid receipts remain attributed to their real source/tool/topology. |

Any proposed carryover requires a specific equivalence record; similarity, a passing CI badge, or an agent report is insufficient. If equivalence cannot be established, the affected gate remains unverified until run. No arbitrary full-campaign restart for docs-only corrections.

## 11. Preauthorized decisions, narrow repairs and escalation

### 11.1 Mandatory protocol

Before pausing or changing a prescribed behavior, identify the applicable row below. Record its ID, observed trigger, source/evidence, exact action and affected gates in `decisions.tsv`. If several rows apply, the most restrictive wins. AUTO-RESOLVE means **act and continue**, not ask permission. DEFER AND CONTINUE means do independent work while preserving the blocked dependent gate. HARD STOP is scoped to the unsafe/unapproved change, except source/evidence integrity failures that invalidate the entire candidate.

The escalation owner is the **user / human reviewer**. Another coding agent cannot approve a new architecture, alter an oracle, waive a gate or override a STOP. Assistance with executing already prescribed implementation/test work is allowed; design authority is not delegated.

| ID | Observable trigger / source check | Category | Exact authorized action | Prohibited action | Required evidence; affected gates; owner |
| --- | --- | --- | --- | --- | --- |
| D01 | A checkpoint passes, a stage finishes, work looks lengthy, or a context window ends | AUTO-RESOLVE | Record status/checkpoint, persist continuation state if necessary, execute next unblocked step under §0 | Stop for effort/time/token estimates or routine reconfirmation; call unfinished work externally blocked | Current inventory/next step; all stages; no escalation |
| D02 | Fresh main contains reviewed G by ancestry or exact source-equivalent squash | AUTO-RESOLVE | Record actual BASE_H and incorporation proof; begin/reuse H work | Require original merge SHA after a squash; reopen waived G nits; merge G yourself | Source identities/diff; S00; no escalation. If G source really absent, defer dependent H edits and ask user for actual prerequisite source |
| D03 | Actual production/test contracts named here differ semantically from assumed G, or real H work conflicts with the frozen design | HARD STOP affected contract; DEFER independent work | Preserve existing work, identify exact symbol/diff and impacted invariant; continue independent inventory/artifacts; request plan amendment | Rewrite working predecessor, choose a new contract, assume reports prove compatibility | Minimal source delta and dependency map; affected implementation/tests; user/reviewer |
| D04 | Test filter matches0/multiple unexpected bodies, names moved without semantic change, or verified base has an additional unrelated service test | AUTO-RESOLVE only for naming/inventory | Resolve full actual qualified names with `--list`; keep all planned body assertions. For unrelated pre-existing service additions, retain the complete base inventory plus exactly1 H RF01 and record adjusted aggregate count | Count0 asPASS; drop/rename required cases; silently absorb a semantic predecessor change | Before/after inventory, unique body match, unchanged body contract; focused/T04 inventory; escalate semantic change viaD03 |
| D05 | Formatting-only defect in authorized file | AUTO-RESOLVE | Run pinned formatter, review diff confined to permitted scope, commit/refreeze before affected gates | Format unrelated files, mutate source while gates run, erase failed receipt | Format diff and new identity; §10.5 reruns; no escalation |
| D06 | Compiler/Clippy reports an import, lifetime annotation, needless borrow or type-complexity issue in authorized H/test code | AUTO-RESOLVE if behavior/order unchanged | Add exact private imports, explicit lifetimes/reborrows, or a descriptive type alias for the same type; keep assertions/operations/order; focused compile/lint then normal readiness | New suppressions, broad refactor, new public visibility, unsafe, changed arithmetic/ownership/semantics | Diagnostic, minimal diff, relevant focused/lint receipts; affected gates; semantic issue→user/reviewer |
| D07 | Bounds absent, owned/unmetered/v1 geometry, unsupported state, non-full heap, equal/better endpoint or unavailable optional translation | AUTO-RESOLVE | Use specified Ordinary path, preserve normal errors and record actual refusal where tested | Treat runtime optimization refusal as agent STOP; initialize/wait/build another proof; prune ties | H decision/route witnesses; B01/B03/Q02/Q07; no escalation |
| D08 | Optional bounds capacity/admission/allocation fails at a named §3.3 step | AUTO-RESOLVE | Drop optional vector, finish authoritative validation, retain measured base owner if otherwise admissible, release surplus normally | Fail valid input solely for H, swallow corruption, increase public limits or create new budget/cache | Actual requested/capacity/charge/refusal/drop evidence; B02 and queries; no escalation |
| D09 | Real allocator capacity differs from request | AUTO-RESOLVE | Measure actual capacity, apply exact difference admission; use B02.3's conditional result and mandatory generous/Retain controls | Hardcode capacity, fake an allocation or claim natural overcapacity branch executed when it did not | Actual size/capacity and branch disposition; B02/coverage; no escalation |
| D10 | Candidate could lose but duplicate policy/audit remains required | AUTO-RESOLVE | Run the shared exact sequence; surface the existing typed duplicate/audit error at the existing saved-error phase | Early return before duplicate check; hash-only identity; weaken Q04 | Q04 proven-loser-attempt vs successful-prune counts and typed error; no escalation |
| D11 | Need to change wire layout, writer ordering, compaction, public request API, cache architecture, dependencies or use G seek in H | HARD STOP affected work | Document why frozen bounds design cannot be followed; preserve implementation and request design amendment | Introduce excluded architecture or choose another pruning/layout algorithm | Exact dependency/invariant evidence; all dependent acceptance; user/reviewer |
| D12 | A prescribed test body/assertion/oracle/recovery or harness still missing | AUTO-RESOLVE | Continue implementing that work and focused checks; keep terminal readiness false | Call it BLOCKED due effort, mark partial complete, run terminal QA for appearances | Missing-row ledger and completed implementation diff; readiness/terminal groups; no escalation |
| D13 | Test-only helper privacy prevents prescribed reuse | AUTO-RESOLVE only for §5.3 list | Add the specified `pub(super)` on listed test-only types/fields/helpers, or correct an import path without changing bodies | Broaden production API, expose arbitrary helpers, duplicate actual search algorithm | Test-only diff + focused compile; affected H/F tests; otherwiseD24 |
| D14 | Current candidate fails a prescribed invariant because implementation differs from §§3–4 | AUTO-RESOLVE | Make the smallest change inside authorized files restoring the exact specified algorithm/order; complete missing regression; refreeze after all related fixes | Change oracle, disable H globally, choose a new algorithm, reduce assertions or limits | Failing receipt, invariant ID, minimal fix and recovery; §10.5 affected gates; design contradiction→D24 |
| D15 | Candidate cancellation/accounting differs while base has the frozen expected behavior | AUTO-RESOLVE | Remove added/omitted H work and restore frozen phase/ledger order, retaining exact expected rows | Update526/limits to whatever candidate emits; move binder/tail; weaken parity | Base/control/candidate traces and exact counters; Q05/Q06 + invalidated gates; no escalation |
| D16 | Coverage below85 or an intended new behavior untested | AUTO-RESOLVE within prescribed design | Add meaningful assertions/fixtures for uncovered authorized behavior, finish focused checks, refreeze and rerun affected coverage/test gates | Lower threshold, exclusions, assertion-free tests, counting compilation as execution | Actual Lines and uncovered branches; QA11/12 and affected tests; architecture gap→D24 |
| D17 | Toolchain/tool/runtime/network prerequisite unavailable | DEFER AND CONTINUE | Attempt normal user-authorized setup, inspect concrete error, preserve logs; continue independent local implementation/QA. Use working Docker if Podman fails as runner permits | Unsafe host repair/reset, unapproved provider/version substitution, fake service, claim unexecutedPASS | Exact versions/commands/error and dependency map; affected gatesBLOCKED; user/reviewer only if essential access/decision needed |
| D18 | A mandatory gate fails in apparently unrelated/pre-existing code or appears nondeterministic | DEFER AND CONTINUE after classification | Preserve failure; reproduce smallest same command on clean BASE_H or capture equivalent direct evidence. At most one unchanged diagnostic retry per investigation step; continue diagnosis/independent work | Infer pre-existing/flaky from opinion; retry until green, waive failure, repair unrelated body/hook without approval | Failure taxonomy §11.2, actual baseline/retry receipts; gate remainsOPEN; user/reviewer for unrelated fix or explicit waiver |
| D19 | Source changes while a source-qualified gate runs, hashes mismatch, logs missing, or archive set/checksum fails | HARD STOP acceptance of affected receipts | Preserve evidence, identify source/IO cause, restore clean immutable inputs; rerun affected gate after readiness; repair artifact packaging when original bytes exist | Reconstruct historical outputs, overwrite failed attempts, relabel old source as new, ignore tampering | Exact mismatch, before/after IDs/hashes; affected acceptance or whole candidate if identity lost; user/reviewer if original evidence irrecoverable |
| D20 | A literal expected value in this plan conflicts with two independent input-only derivations or verified unchanged source contract | HARD STOP dependent assertion | Record formula, minimal literal corpus and both derivations; request specific plan correction; continue unaffected work | Set expected output from production, silently change plan/oracle, classify mismatch as success | Reproduction and invariant impact; affected test/gates; user/reviewer |
| D21 | Disk use≥60%, cleanup or service removal would touch unowned data/runtime | AUTO-RESOLVE owned cleanup; HARD STOP broader deletion | Inspect existing cleanup script/ownership; remove only exact task-owned artifacts after preserving evidence. Record disk and exact container/root absence | Blanket `git clean`, shared runtime reset, broad container filters, deleting unrelated files/volumes | `df -P .`, owned-path/ID proof and cleanup receipt; affected environment gate; user/reviewer for destructive scope |
| D22 | Only non-executable docs/evidence changes after accepted source | AUTO-RESOLVE | Keep historical command attribution, prove source equivalence, repeat docs/hash/archive/link checks only | Full QA/service restart solely for prose; count docs-only head as separately test-executed | Exact path allowlist/diff and manifest checks; closeout; no escalation |
| D23 | Local acceptance is complete, hosted CI unobserved, or publication requires ordinary fast-forward push | AUTO-RESOLVE within user execution/publication authorization | Record local-complete/pending-CI, commit/push the H branch without force and prepare/update PR where authorized; report actual result | Poll/wait CI, markCIgreen, merge, release, publish timing claims, send unsolicited messages | TESTED_H/FINAL_H/remote head and actual PR link; publication; user only for a genuinely missing publication authorization |
| D24 | Any other condition not exactly covered; two applicable rules conflict; continuing needs an unapproved semantic assumption | HARD STOP dependent work; DEFER independent work | Preserve exact source/error, stop affected change, state smallest required human decision, continue only demonstrably independent tasks | Improvise architecture, interpret silence as authorization, delegate design approval to another coding agent | File/symbol/trigger, violated invariant, safe remaining work; affected gatesOPEN; user/reviewer |

The matrix authorizes ordinary fixes needed to fulfill this design. It does not authorize unrelated repairs or indefinite investigation as a substitute for requesting an actual missing design decision.

### 11.2 Failure taxonomy and decision record

Every nonzero mandatory gate gets one of these classifications with real evidence:

| Class | Evidence needed | Disposition |
| --- | --- | --- |
| Introduced regression | Same relevant baseline/control passes; candidate fails inherited behavior | Restore prescribed behavior under D14/D15; required rerun |
| Feature implementation defect | H violates a frozen invariant/oracle | Narrow in-scope fix, complete regression, renewed readiness |
| Deterministic pre-existing failure | Actual clean BASE_H reproduction with same relevant command/environment, or equivalent direct retained evidence | Gate remains unresolved; scoped user decision for unrelated repair/waiver |
| Nondeterministic/flaky failure | Actual retained same-input failures and successes; identified limits of diagnosis | Preserve both; no automatic waiver or unrelated test-hook redesign |
| Environment/harness failure | Concrete missing service/tool/permission, unhealthy runtime, invalid harness capture or network symptom | Correct allowed environment/harness issue, rerun affected gate; independent work continues |

`decisions.tsv` columns: `id`, `trigger`, `classification`, `source_or_receipt`, `authorized_action`, `actual_action`, `affected_steps`, `affected_gates`, `outcome`, `escalation_owner`, `next_action`. A blank evidence field cannot support a pre-existing/flaky claim. No retrospective fabricated receipts.

## 12. Evidence, identities and downloadable/reviewable closeout

### 12.1 Repository artifacts

Under `docs/pr-artifacts/perf-07-h/`, produce:

- `plan.md`: executed version of this plan, with approved amendments explicitly recorded.
- `README.md`: concise scope, tested/final identities, actual disposition, links to evidence and limits.
- `source-identities.md`: BASE_H, G incorporation, each focused/candidate/tested/final commit/tree, source equivalence and toolchain provenance.
- `correctness-preflight.md`: H01–H14 mapping, fixed counterexamples, matrix decisions before production edits.
- `implementation-checklist.tsv`: each S-step and **every B/Q/L/C/D/I/RF subcase** separately tracked, not just11 parent bodies.
- `decisions.tsv`: §11 decisions and actual blockers/repairs.
- `commands.tsv`: each actual invocation/attempt, source, class, environment/topology, timestamps, exit/counts, actual coverage fields, status and receipt path.
- `implementation-and-verification.md`: source-grounded design delta, actual mechanism counts, oracle/phase/accounting/cold-vs-warm results, failures and recovery, limitations.
- `run-local.sh`, `run-rustfs.sh`: frozen executable inputs, not mutable final-report prose.
- `evidence/`: real receipt archive(s), exact member manifests, outer SHA256SUMS and tool manifest.

Implementation ledger columns must separate `implementation_status`, `focused_status`, `terminal_status`, `topology`, `source`, `receipt`, `disposition`. Mark a genuinely conditional natural allocator branch as conditional with observed condition; all mandated refusal/positive/fault controls still execute. No MISSING/PARTIAL row may be renamed COMPLETE to match a green suite.

### 12.2 Capture and archive rules

Use external task-owned evidence directories while source-qualified gates run. The local runner captures argv, cwd, start/end UTC, source-before/after, output and all statuses. A qualifying local gate has source_before/command/tee/source_after/metadata exit0. Record actual source and counts, not just process success.

For remote evidence retain setup/version/health, inner gate argv/output/status/source, marker/provider assertions, session exit, cleanup failure flag, exact container ID and responsive-runtime/full-ID absence proof. Redact secrets without altering result facts; never dump credential-bearing environments.

Archive only regular files using safe relative member names. Reject duplicates, absolute paths, `..`, symlinks and hardlinks. Record archive SHA-256, exact regular-member set/count, and a member checksum manifest using **the exact names stored in the tar**. Extract into a fresh empty owned directory and run manifest checks from that extraction root. Verify exact set equality, not just that listed files exist. Count tar directory entries separately if reported.

Use system/vetted SHA-256 tools; no custom hash implementation. Do not create circular self-checksums: the inner member manifest lists captured receipt members; outer SHA256SUMS covers archive, manifest and final textual receipts with a clear noncircular layout. Each cited receipt in ledgers/Markdown must resolve to a real member. Failed attempts are retained in separate uniquely named archives/directories and remain clearly failed.

No need to rearchive G/F history or fix their waived notes. Preserve old artifacts byte-for-byte.

### 12.3 Tested source versus final head

After acceptance, only non-executable documentation/evidence may differ between TESTED_H and FINAL_H. Audit:

```bash
git diff --name-status "$TESTED_H" HEAD
git diff --check "$BASE_H" HEAD
git diff --check "$TESTED_H" HEAD
git status --porcelain=v1 --untracked-files=all
df -P .
```

Allowed final changes are the named documentation files and H report/ledger/evidence files. Merely living under `docs/` is insufficient: changes to shell/Python runners, fixture inputs, command definitions used for verification, or other executable inputs invalidate the relevant gates. Explicitly prove all production/test/Cargo/feature/CI/harness source-equivalence paths are unchanged. Record ancestor relationship as well as path diff.

Commit final evidence/docs; verify manifests again after copy. Push `dev/perf-07-h` by normal fast-forward only when publication is authorized; verify the remote branch head with `git ls-remote`. Do not poll CI. A network/auth problem blocks publication, not completed local implementation or evidence packaging. Prepare the exact PR body locally before any publication decision. No Slack/email notification is part of this plan.

## 13. Documentation and PR description

### 13.1 Required documentation delta

| File | Exact content to add/update |
| --- | --- |
| `docs/ARCHITECTURE.md` | Optional validated physical-column bounds owned/metered by verified geometry; ephemeral per-segment cached decision; full exact traversal/duplicate/accounting preserved; no persisted format or new cache |
| `docs/TESTING.md` |11 H library bodies, I01/RF01 topology, ten-request40/360/36/1 oracle, scoped controls, literal fault/limit rows, actual commands and evidence links |
| `docs/PERF_OPTIMIZATION_ROADMAP.md` | H bounds option delivered only after local acceptance; physical sort layout and posting skipping explicitly not admitted; G untouched; I owns timing; tested identity and pending/unobserved CI state |
| `README.md` | Brief accurate delivered capability and links; no broad speedup or all-query claim |
| H artifact README/report | Eligible/fallback matrix, construction vs warm reuse, observed actual-capacity branch, structural counts, exact source and gate disposition |

Do not edit `AGENTS.md`, benchmarking configurations or CI workflows to make the plan easier to pass. Do not mark roadmap H `[DONE]`/merged or CI passed from local receipts. The permitted local status is `PERF07_H_LOCAL_ACCEPTANCE_COMPLETE_PENDING_CI`; if a mandatory local gate is open, use `PERF07_H_VERIFICATION_INCOMPLETE` or a specifically scoped external-blocker status with the gate named.

### 13.2 Suggested PR body

Use this structure, replacing factual placeholders only with observed values:

```markdown
## Why

The admitted strict Keyword Top-K route prepared each matched sort row even when
a validated physical column block could not enter its full K+1 heap.

## Change

- Retain optional metered Single-only block bounds in verified column geometry.
- Bind those bounds to the existing immutable segment/field and shared rank map.
- Skip detailed sort preparation only for strictly losing blocks inside the
  existing F NoScores/deferred route.
- Preserve complete posting traversal, exact totals, duplicate policy, logical
  limits, cancellation, primary/binder/tail order and existing fallbacks.

## Evidence

- BASE_H: [full SHA/tree]; TESTED_H: [full SHA/tree]; FINAL_H: [full SHA/tree].
- H11 library bodies, exact adversarial rows, same-owner recoveries and real
  Fs/RustFS lifecycle results: [actual receipts].
- Main positive fixture: [observed384 vs512 preparations and128 prunes]; sparse
  and tail cases: [actual observations].
- Both toolchains/feature regimes and workspace Lines coverage: [actual values].
- Final non-executable delta/source equivalence and archive checks: [receipts].

## Scope and status

No new layout/format, posting seek integration, API/configuration or timing claim.
Local acceptance: [actual disposition]. Hosted CI is unobserved; nothing merged.
Residual limits and any unresolved gate: [explicit record].
```

Do not report a bracketed example as a completed result. Preserve actual newlines in a structured PR argument or `--body-file`; do not interpolate shell-sensitive Markdown into command text.

## 14. Completion checklist, residual risks and final report

### 14.1 Objective acceptance

The implementation is locally complete only when all are true:

- Every authorized production requirement exists and conforms to §§3–4; protected production areas are unchanged.
- All11 H library bodies and both integration bodies contain every prescribed subcase/assertion; inventory and H01–H14 traceability are closed.
- Actual positive pruning, equal-bound/mixed-state/refused fallbacks, cross-segment ranks, losing duplicates/collisions, exact resources, cancellation/binder/tail precedence and immediate same-owner recoveries have passed.
- Same-request complete response/token/score parity and independent literals pass, including held G1 after current compacted view.
- I01 and real RF01 passed in their required topology; root/workspace/container cleanup is proven.
- Both toolchains and feature regimes, coverage Lines≥85%, documentation/bench compilation and fresh script tests passed under the exact schedule and immutable source identity.
- Failed attempts are retained, classifications substantiated, and every mandatory gate resolved without an invented waiver.
- Archive member names/set/checksums, links, source equivalence, clean diffs and disk disposition are verified.
- Roadmap/README report only observed local acceptance, with hosted CI unobserved and timing deferred.

A source-level adversarial self-review must name at least one plausible remaining failure for each H04–H10 high-risk invariant and cite the specific counterexample assertion that detects it. Coverage and parent-body counts alone do not satisfy this review.

### 14.2 Explicit residual limits

| Limit | Severity / disposition |
| --- | --- |
| H still enumerates every required posting and performs exact live/duplicate/accounting work | Intentional design boundary; no claim to reduce scan count or frequency work |
| Mixed-state, non-full/equal-bound, unavailable-proof and unsupported query blocks may do ordinary work | Accepted conservative eligibility; measured explicitly, no correctness deficit |
| One negative decision cached for a block can miss later opportunities after threshold improvement | Accepted fixed algorithm, proved by K128 case; no adaptive redesign in H |
| Bounds construction/retention adds optional owner metadata work and bytes | Measured construction/capacity evidence required; total timing/memory benefit belongs to I |
| Real allocator may never produce excess reported capacity on this host | Conditional natural branch disclosed; real allocation/refusal cleanup covered by mandatory Retain control; no fabricated allocator claim |
| Bounded deterministic corpus and cancellation sweeps are not exhaustive concurrency/fuzz proofs | Accepted test boundary for this immutable, synchronous delta; no new concurrency protocol |
| Real RustFS lifecycle is a scoped query/ownership check, not a new provider conformance or crash campaign | Existing provider contracts reused and regression targets run; no stronger service guarantee claimed |
| New physical layout, skip-aware count/frequency/duplicate certificate and broader route pruning | Not admitted in H; any future implementation needs a separate approved design |
| Latency/QPS/RSS benefit and cross-engine comparison | Deferred to PERF-07-I; no causal speedup claim here |

### 14.3 Required final coding-agent report

Lead with actual disposition. Then provide:

1. BASE_H, G incorporation, focused/candidate/TESTED_H/FINAL_H full commits and trees; clean/equivalent source proof and actual publication result.
2. What changed, why, exact production file scope and narrow repairs with decision IDs.
3. Eligible versus ordinary fallback behavior, including physical block identity and actual384/512,192/256,128/257 structural witnesses where passed.
4. Complete per-gate actual PASS/FAIL/BLOCKED/NOT APPLICABLE table, test counts, correct Lines coverage fields, topology and receipt links.
5. 13-body and subcase ledger closure, real40/360/36/1 lifecycle markers, provider pairs and cleanup evidence.
6. Every failed attempt and its classification/repair; any conditional branch or carryover with evidence; unresolved gates explicitly named.
7. Residual limits, disk disposition, archive/hash verification, hosted CI UNOBSERVED, no merge and no timing claim.

Do not stop at an implementation-only summary while prescribed unblocked work remains. Do not ask whether to continue at a successful checkpoint. If dependent work truly stops, identify the exact D-rule, concrete evidence, affected gates, independent work completed and smallest human decision required. Otherwise finish the plan and report completion.

---

## Appendix A. Source navigation references

These immutable links identify the inspected predecessor; use actual symbols on BASE_H, with source-drift rules above.

- [Column geometry, parser, bound accessor and existing column tests](https://github.com/yduchesne/quervant/blob/719ebcc15b3b00710ce4fa02f0348dfc61444a04/crates/quervant-core/src/segment/column.rs)
- [Verified owner, budget allowance, B3 identity and prepared posting access](https://github.com/yduchesne/quervant/blob/719ebcc15b3b00710ce4fa02f0348dfc61444a04/crates/quervant-core/src/segment/reader.rs)
- [Existing metadata reservation/meter](https://github.com/yduchesne/quervant/blob/719ebcc15b3b00710ce4fa02f0348dfc61444a04/crates/quervant-core/src/segment/metadata.rs)
- [Logical decode budget](https://github.com/yduchesne/quervant/blob/719ebcc15b3b00710ce4fa02f0348dfc61444a04/crates/quervant-core/src/segment/decode_budget.rs)
- [Strict collector, compact candidate order and F private test harness](https://github.com/yduchesne/quervant/blob/719ebcc15b3b00710ce4fa02f0348dfc61444a04/crates/quervant-core/src/search/unified.rs)
- [Bounded F producer and actual ledger/phase witnesses](https://github.com/yduchesne/quervant/blob/719ebcc15b3b00710ce4fa02f0348dfc61444a04/crates/quervant-core/src/search/execute.rs)
- [Sort comparator, including Missing/Null class order](https://github.com/yduchesne/quervant/blob/719ebcc15b3b00710ce4fa02f0348dfc61444a04/crates/quervant-core/src/search/typed_compare.rs)
- [F fixture and input-only scoring oracle](https://github.com/yduchesne/quervant/blob/719ebcc15b3b00710ce4fa02f0348dfc61444a04/crates/quervant-core/tests/common/perf07f.rs)
- [Real Fs lifecycle target](https://github.com/yduchesne/quervant/blob/719ebcc15b3b00710ce4fa02f0348dfc61444a04/crates/quervant-core/tests/perf06_c2_physical.rs)
- [Real RustFS lifecycle target](https://github.com/yduchesne/quervant/blob/719ebcc15b3b00710ce4fa02f0348dfc61444a04/crates/quervant-core/tests/pr15g_b_rustfs.rs)
- [Existing local receipt runner](https://github.com/yduchesne/quervant/blob/719ebcc15b3b00710ce4fa02f0348dfc61444a04/docs/pr-artifacts/perf-07-g/run-local.sh)
- [Existing service runner](https://github.com/yduchesne/quervant/blob/719ebcc15b3b00710ce4fa02f0348dfc61444a04/docs/pr-artifacts/perf-07-f/run-rustfs.sh)
- [Actual CI toolchains and target commands](https://github.com/yduchesne/quervant/blob/719ebcc15b3b00710ce4fa02f0348dfc61444a04/.github/workflows/ci.yml)

The plan author inspected source and independently checked its prescribed arithmetic/oracles. The author did not implement H, run its future tests, start RustFS, poll CI, or merge code. The execution evidence required above must be produced by the coding agent on the actual implementation.



