# PERF-07-C — Snapshot-prepared effective-live membership

**Detailed implementation and acceptance plan**  
**Plan date:** 2026-11-28 (America/Los_Angeles)  
**Repository:** `yduchesne/quervant`  
**Intended implementer:** a coding agent executing a fixed design, without architectural discretion  
**Starting revision:** `fdb04e41077feb9151e9dfb335297d2d25ef9dfc`  
**Starting tree:** `3d47d49f2f59e0a50b51b89fd787936be03dd9fe`  
**Suggested branch:** `dev/perf-07-c`  
**Repository copy of this plan:** `docs/pr-artifacts/perf-07-c/PERF07C_DETAILED_IMPLEMENTATION_PLAN.md`

## 1. Execution contract and intended outcome

Implement one concern: retain validated physical live flags at their existing verified-segment owner and retain effective membership, exact count, and the constant-time all-live summary at the requesting immutable snapshot. An admitted, repeated request on the same snapshot must perform **zero live-bit decoding iterations, zero mask-intersection iterations, and zero initial live-summary recount iterations**, including when it opens fresh query-local reader guards.

The performance acceptance in this PR is structural. It is not a latency, throughput, allocation-total, or Tantivy-parity claim. PERF-07-I owns integrated timing. Do not run a performance acquisition, profiler, Criterion measurement, or cross-engine qualification for C. Compilation of the existing benches remains mandatory QA.

PERF-07-B and its F1 repair have merged through PR #136. The user accepted that merge and waived the remaining nonblocking B review notes. C does not reopen those notes, rewrite B evidence, or repair historical B wording.

This document supplies the architecture, algorithms, ownership, fallback behavior, source changes, test fixtures, expected results, commands, and exception decisions. Implement them. Do not choose another cache representation, redesign score demand, introduce a new public API, or relax an oracle to make a test pass.

> **Continuous execution authorization:** Once assigned this plan for execution, execute all prescribed implementation, testing, documentation, evidence, and draft-PR delivery work without routine reconfirmation. Continue automatically after successful preflight, stage completion, applicable AUTO-RESOLVE decisions, and verification checkpoints. Stop affected work only for an applicable HARD STOP, an essential unavailable dependency, or a genuinely missing human decision. When a blocker is isolated, record it and complete every independent safe task. An informational checkpoint is not an approval request.

Assignment of this plan authorizes the prescribed branch, commits, push, and draft PR. It does not authorize merging, changing branch protection, marking the PR ready contrary to this plan, approving an architectural exception, or implementing D–I. The present plan-authoring task does not itself execute these coding or delivery actions.

### 1.1 Completion is multidimensional

Report these independently:

| Dimension | Required distinction |
| --- | --- |
| Implementation | Required source changes exist versus are absent. |
| Correctness | Invariants and adversarial cases actually passed versus remain unverified. |
| Local QA | Exact commands on final source passed, failed, or were blocked. |
| Evidence | Authentic logs and source linkage are complete versus missing. |
| Hosted CI | Matching new-source jobs and named RustFS body passed versus pending/failed/unavailable. |
| Delivery | Draft PR exists at the reported head versus local-only or blocked. |
| Review | Independent review pending versus performed. |

A compiled test is not an executed test. An ignored service test in ordinary workspace QA is not real-service execution. A green aggregate CI job without the named required body is not proof that body ran.

## 2. Current-main reconciliation and source anchors

This plan was designed from freshly fetched main at the starting revision above. The merged tree equals the delivered B-F1 head tree; the predecessor is not an unmerged draft dependency.

The roadmap's original planning paragraph still says every A–I stage is not started. Treat that paragraph as historical planning context. The merged A/B source and later status entries establish their delivered state. C remains the next implementation concern; D depends on B/C, and I owns timing.

### 2.1 Facts that determine this design

| Current fact | Consequence for C |
| --- | --- |
| `SegmentReader::live_docs() -> SegmentResult<Rc<Vec<bool>>>` lazily decodes into a **per-reader** cache. | Preserve this public signature, its per-reader pointer behavior, and `is_live` behavior. Add a separate private prepared path. |
| `VerifiedSegmentState` is already retained by an admitted snapshot slot and reader guards. | Store physical prepared live data inline in that existing owner. Do not create a global identity map or claim existing cross-snapshot physical sharing. |
| `ReaderSnapshot::effective_live_docs` currently allocates `base.zip(mask)` on each invocation. | Store the effective result in the requesting snapshot's existing per-segment slot. A different snapshot gets a different effective cache. |
| `compute_stats` already retains a query-local `SegmentLiveSummary` but initially counts every flag. | Replace only that first recount with constant-time prepared-summary reads. Keep the query-local numeric summary and checked global sum. |
| Persisted norm totals and dictionary frequencies already accelerate all-live scoring. | Reuse them unchanged; they are not C's invention. Masked norm and frequency scans remain. |
| Native visibility construction supplies `Some(mask)` even for all-live segments. | Ordinary first-use native queries normally perform a physical decode **and** an intersection. A no-mask test requires an explicit `None` fixture. |
| Live decoding, intersection, and the initial recount currently add no cancellation polls or logical work charges. | Add none. Preserve all later query polls and charges at their existing positions. |
| The existing fixed-size `Arc::new` exception is expressly limited. | Avoid a new retained Arc allocation: borrow inline prepared data from owners already kept alive by the query. |
| Reader admission reserves encoded bytes before cache acquisition. | A warm prepared cache never permits a free reader acquisition. |
| `SegmentSnapshot::new` can describe bytes with a different descriptor doc count; mask construction checks the descriptor. | Preserve existing `zip` truncation and later scoring-length validation; do not introduce an earlier physical/mask-length error. |

### 2.2 Immutable reading references

Use these source links for the design's factual basis; read the files in the execution checkout as well.

- [Plan authoring guide](https://github.com/yduchesne/quervant/blob/fdb04e41077feb9151e9dfb335297d2d25ef9dfc/docs/DETAILED_PR_PLAN_AUTHORING_GUIDE.md)
- [Repository instructions](https://github.com/yduchesne/quervant/blob/fdb04e41077feb9151e9dfb335297d2d25ef9dfc/AGENTS.md)
- [PERF roadmap, including C and D/I boundaries](https://github.com/yduchesne/quervant/blob/fdb04e41077feb9151e9dfb335297d2d25ef9dfc/docs/PERF_OPTIMIZATION_ROADMAP.md)
- [Verified-reader ownership and accounting contract](https://github.com/yduchesne/quervant/blob/fdb04e41077feb9151e9dfb335297d2d25ef9dfc/docs/architecture/VERIFIED_SEGMENT_READER_REUSE.md)
- [Reader and live decoder](https://github.com/yduchesne/quervant/blob/fdb04e41077feb9151e9dfb335297d2d25ef9dfc/crates/quervant-core/src/segment/reader.rs)
- [Existing metadata meter](https://github.com/yduchesne/quervant/blob/fdb04e41077feb9151e9dfb335297d2d25ef9dfc/crates/quervant-core/src/segment/metadata.rs)
- [Snapshot admission, masks, and cache slots](https://github.com/yduchesne/quervant/blob/fdb04e41077feb9151e9dfb335297d2d25ef9dfc/crates/quervant-core/src/index/snapshot.rs)
- [Scoring preparation](https://github.com/yduchesne/quervant/blob/fdb04e41077feb9151e9dfb335297d2d25ef9dfc/crates/quervant-core/src/search/score.rs)
- [Lexical execution](https://github.com/yduchesne/quervant/blob/fdb04e41077feb9151e9dfb335297d2d25ef9dfc/crates/quervant-core/src/search/execute.rs)
- [Unified consumers and existing C2/C3/B witnesses](https://github.com/yduchesne/quervant/blob/fdb04e41077feb9151e9dfb335297d2d25ef9dfc/crates/quervant-core/src/search/unified.rs)
- [Typed scan ordering and pruning](https://github.com/yduchesne/quervant/blob/fdb04e41077feb9151e9dfb335297d2d25ef9dfc/crates/quervant-core/src/search/typed.rs)
- [Real filesystem harness](https://github.com/yduchesne/quervant/blob/fdb04e41077feb9151e9dfb335297d2d25ef9dfc/crates/quervant-core/tests/perf06_c2_physical.rs)
- [Real RustFS harness](https://github.com/yduchesne/quervant/blob/fdb04e41077feb9151e9dfb335297d2d25ef9dfc/crates/quervant-core/tests/pr15g_b_rustfs.rs)
- [CI toolchains, targets, service image and triggers](https://github.com/yduchesne/quervant/blob/fdb04e41077feb9151e9dfb335297d2d25ef9dfc/.github/workflows/ci.yml)

Read `docs/TESTING.md` and applicable scoped instructions before coding. Do not replace current instructions with facts remembered from an earlier PR.

### 2.3 Source identities useful for review

These are Git blob IDs at the inspected baseline, not a separate approval ceremony.

| Path | Blob |
| --- | --- |
| `AGENTS.md` | `08fcd3dea6e4cd62bde52d597e0a6be7ddf4f39c` |
| `docs/DETAILED_PR_PLAN_AUTHORING_GUIDE.md` | `c871d370dc050fad9457bfa81a8421dbb846fbf2` |
| `docs/PERF_OPTIMIZATION_ROADMAP.md` | `bdd69bd184628598170b1a976b4c8a05c9c7f9bb` |
| `docs/architecture/VERIFIED_SEGMENT_READER_REUSE.md` | `fd7f63b8854b184c89d7100fde8ab8320601045a` |
| `crates/quervant-core/src/segment/reader.rs` | `ebcc66595c26a2286cec332fb04dec2b71ca4f1a` |
| `crates/quervant-core/src/segment/metadata.rs` | `4e471b87bc79d7c91f45039775a11ad366a6e7f1` |
| `crates/quervant-core/src/index/snapshot.rs` | `65fef3bc9b66467580ee3f2e9c367a1bdaf8543e` |
| `crates/quervant-core/src/search/score.rs` | `7c181a556dca5f69614c739a466478a7bee0b7da` |
| `crates/quervant-core/src/search/execute.rs` | `dabece3414ebb0f92c68ff6564ec0cbc26faefcb` |
| `crates/quervant-core/src/search/unified.rs` | `d308b98e532199d2155bfd56b1bea38575c29f17` |
| `crates/quervant-core/src/search/typed.rs` | `fb47e99c4a7aeb3870a9233b2c2e3f53ce09efe8` |

## 3. Scope, ownership and protected surfaces

### 3.1 Allowed production work

1. Add `crates/quervant-core/src/segment/live_docs.rs` with the private representation, optional cache, metered Vec construction helpers, and test-only observations.
2. Register that crate-private module in `segment/mod.rs`.
3. Add the physical prepared cache and private accessor in `segment/reader.rs`; share the existing live decoder's validation and bit-expansion algorithm.
4. Add the effective prepared cache inline in the existing `SegmentCacheSlot` and a guard-bound private accessor in `index/snapshot.rs`.
5. Adapt the four query acquisition sites, two unified helper signatures, and the initial statistics recount specified in section 7.
6. Add the prescribed tests and documentation.

No production edit is required in `segment/metadata.rs`, `index/visibility.rs`, `search/batch.rs`, writer/mutation/compaction code, or object-store adapters.

### 3.2 Exact expected source paths

| Path | Authorized change |
| --- | --- |
| `crates/quervant-core/src/segment/live_docs.rs` | New private module and cfg(test) support. |
| `crates/quervant-core/src/segment/mod.rs` | One crate-private module declaration. |
| `crates/quervant-core/src/segment/reader.rs` | Inline physical cache, decoder helper, accessor, narrowly scoped observation hooks. |
| `crates/quervant-core/src/index/snapshot.rs` | Inline effective cache, bound accessor, test-only legacy accessor and owner tests. |
| `crates/quervant-core/src/search/score.rs` | Prepared-view parameter and initial summary copy; test adapter and R10. |
| `crates/quervant-core/src/search/execute.rs` | Acquisition vector/accessor; compatibility imports only in old test modules. |
| `crates/quervant-core/src/search/unified.rs` | Two acquisitions, two helper parameters, compatibility import, Q01–Q03. |
| `crates/quervant-core/src/search/typed.rs` | One accessor adaptation at its existing location. |
| `crates/quervant-core/tests/perf06_c2_physical.rs` | One new C filesystem test and C-prefixed helpers outside B markers. |
| `crates/quervant-core/tests/pr15g_b_rustfs.rs` | One new ignored C RustFS test and C-prefixed helpers outside B markers. |

Authorized documentation: `docs/architecture/VERIFIED_SEGMENT_READER_REUSE.md`, `docs/PERF_OPTIMIZATION_ROADMAP.md`, `docs/TESTING.md`, and new `docs/pr-artifacts/perf-07-c/` contents. Preserve all historical artifacts byte-for-byte.

### 3.3 Prohibited scope

Do not change public reader/search/request/response signatures; add score-demand modes; remove `select_keys` statistics; cache query-specific BM25 statistics; change postings certification, FIFO behavior, occurrence preflight or error order; implement new postings formats; alter masks or binding IDs; add global caches, LRU, cross-generation sharing or a cache eviction service; add dependencies, Cargo features, unsafe code, new allocator APIs, new cryptographic code, telemetry on per-document production loops, or an allocation exception.

Do not change `Cargo.toml`, lockfiles, toolchain pins, CI workflows, benchmark source/data/contracts, object-store or distributed crates, format constants, golden codec bytes, or existing expected result/error/ledger values. Do not modify the existing `PERF07B_TESTS_BEGIN/END` regions in execute, unified, filesystem, or RustFS files. Preserve the earlier frozen B R01 witness and its `rustfmt::skip` attribute.

The source remains Rust 2024, MSRV 1.85.0. Production prepared owners remain `Send + Sync`. `SegmentReader` and a fallback live view may remain query-local. Do not add `unsafe impl`.

## 4. Correctness contract and cross-component invariants

Complete a pre-implementation worksheet mapping each row to its source changes and tests. Challenge each with the counterexample in the last column. Record the result in the execution report before production edits.

| ID | Falsifiable invariant | Acceptance | Counterexample that must fail |
| --- | --- | --- | --- |
| C-I01 | Prepared flags equal the physical bitmap intersected with this snapshot's mask, using current zip semantics. | R02, R03, R06, I01, RF01 | Two equal-count masks return the same membership. |
| C-I02 | Count is exact; all-live is `live_count == slot_count`, including empty. | R02, R10, Q01 | Count copied from descriptor, generation count, or a different mask. |
| C-I03 | An admitted repeated snapshot preparation performs no live decode, intersection or initial summary recount, with fresh guards. | R01, R02, R10, Q01 | Recreate an Rc by cloning the retained Vec on every request. |
| C-I04 | Physical data are owned by existing verified state; effective data by the requesting snapshot slot. No borrowed view escapes those lifetimes. | R03, R05, compile-time assertions, I01, RF01 | Reuse by segment ID or numeric generation across independent snapshots. |
| C-I05 | Retained Vec payloads are precharged, fallibly allocated, reconciled to actual capacity, and released with the owning object. | R04, R05, R09 | Retain uncharged flags or release while a reader can still reach physical data. |
| C-I06 | Reader-copy admission is unchanged even with a ready live cache. | R05 and inherited G1–G4 tests | Warm acquisition succeeds beyond the encoded-byte limit. |
| C-I07 | Optional contention, refusal and empty-cache poison use complete local data; no waiting, partial publication, or fallback on genuine corruption. | R06–R09 | Blocking lock or swallowed corrupt LIVE_DOCS body. |
| C-I08 | Reader/public API, lazy validation timing and every existing corruption payload remain compatible. | R06, Q04, existing segment and reader tests | Decode LIVE_DOCS eagerly at reader open or reject ignored padding bits. |
| C-I09 | Query keys, totals, projection order/values, score bits, aggregation, cursor semantics, generations and views are unchanged. | Q01, Q02, I01, RF01, inherited C2/C3/B suites | Correct total with wrong visible keys, score or cursor. |
| C-I10 | Logical work, scanned-frequency charges, candidate/field-length limits, cancellation polls and error precedence are unchanged. | Q02–Q04, inherited C2/C3/B suites | Remove masked norm scans, omit no-score stats, or add a preparation poll. |
| C-I11 | No cache lock is held during caller-controlled cancellation, query evaluation, scoring, projection or callbacks. | R08, Q03, source audit | Query waits behind an optional initializer. |
| C-I12 | All consumer paths use the prepared path, with typed pruning and validation order preserved. | Q01/Q04 and four-site source audit | Optimize unified search only; lexical, select_keys or typed still rebuild. |
| C-I13 | Test controls are private, scoped, restored on unwind, and absent from non-test execution. | R07–R09, source/feature builds | Force switch leaks to a subsequent test or changes B cache behavior. |
| C-I14 | Acceptance belongs to the executed immutable source and required real topology. | Evidence/QA/CI/delivery gates | Report an ignored body or a different-source log as acceptance. |

### 4.1 Cross-component disposition

| Producer/consumer | Change or preserve | Required proof |
| --- | --- | --- |
| Segment codec builder and encoded LIVE_DOCS | Preserve format and bytes. | Existing codec tests; R06 semantic mutations. |
| Public `live_docs`/`is_live` | Preserve Rc cache contract. | Existing `g1_02_query_local_caches_are_per_reader` plus R05. |
| Verified state construction | Initialize an empty physical cell; stay lazy. | Open succeeds before semantic live corruption is consumed. |
| Snapshot masks / mutations / refresh / PIT | Preserve construction and binding; add per-slot effective retention. | Equal-count distinct masks; I01/RF01 held views. |
| Reader admission and metadata budget | Preserve independent accounts; add measured payload reservations. | R04/R05/R09. |
| Lexical, unified, select_keys, typed | Adapt exact four sites. | Q01/Q04. |
| Batch and aggregation | Existing forwarding reaches prepared sites; no batch production edit. | Q01 and inherited batch tests. |
| Stats/scoring | Copy summary; preserve remaining algorithm and arithmetic grouping. | R10/Q02; independent scalar score oracles. |
| Full/phrase/postings cache | Preserve B logic and existing tests. | Unchanged B marker hashes and full focused suite. |
| FsDirectory and RustFS | No adapter edit. Drive actual public paths. | I01/RF01 plus inherited targets. |
| Durability/recovery/remote object ownership | No protocol or deletion changes. | Existing workspace/real-service regressions; explicit scope check. |

## 5. Fixed representation and ownership design

Implement these types in the new crate-private `segment/live_docs.rs`. Fields may be private with narrowly scoped crate-private constructors/accessors; do not expose them in the public API.

~~~rust
pub(crate) struct PreparedLiveDocs {
    flags: Vec<bool>,
    live_count: u64,
    _reservation: MetadataReservation,
}

pub(crate) enum LiveDocsView<'a> {
    Retained(&'a PreparedLiveDocs),
    Local {
        flags: Rc<Vec<bool>>,
        live_count: u64,
    },
}

pub(crate) struct LiveDocsCandidate {
    flags: Vec<bool>,
    live_count: u64,
    reservation: Option<MetadataReservation>,
}

pub(crate) struct LiveDocsCache {
    value: OnceLock<Option<PreparedLiveDocs>>,
    init: Mutex<()>,
}
~~~

The three OnceLock states are: uninitialized = Empty; initialized `None` = Declined; initialized `Some(prepared)` = Ready. Declined is sticky for that owner/slot lifetime. There is no reset, invalidation, replacement, generation mutation, or eviction API.

`PreparedLiveDocs` owns exactly one variable-size retained allocation: the flags Vec. The reservation references the already-existing metadata budget. It owns no reader, guard, snapshot, encoded bytes, mask, query, callback, or newly allocated Arc payload. There is no ownership cycle.

`LiveDocsView` exposes crate-private `as_slice() -> &[bool]`, `slot_count() -> usize`, `live_count() -> u64`, and `all_live() -> bool`. Slot count is the slice length. All-live is exactly `live_count == slot_count as u64`, so it is true for the empty set. Implement `Deref<Target = [bool]>` to preserve existing slice consumers. Do not implement a generic runtime membership trait or a production Clone requirement. A retained view is only a borrow; producing it cannot copy flags.

Add `prepared_live: LiveDocsCache` to `VerifiedSegmentState` and initialize it in `from_decoded`. Add `effective_live: LiveDocsCache` to the existing `SegmentCacheSlot` and initialize it in `SegmentCacheSlot::new`. Do not allocate another vector of slots or an index/map.

The physical lifetime is the last existing `Arc<VerifiedSegmentState>` owner: snapshot slot and/or outliving guarded reader. The effective lifetime is the exact `ReaderSnapshot`, including its PIT/Arc owners. A query's views borrow its snapshot and admitted guards, so they cannot outlive either.

A `None` mask returns the physical prepared view directly and leaves the effective cell Empty. A `Some` mask, including an all-true mask, follows the intersection path. Do not scan masks to find aliasing opportunities, reuse a mask Arc as the result, or add an all-true bypass.

### 5.1 Exact private interfaces

~~~rust
impl LiveDocsCache {
    pub(crate) fn new() -> Self;

    pub(crate) fn prepare<'a>(
        &'a self,
        retention_eligible: bool,
        build: impl FnOnce(bool) -> SegmentResult<LiveDocsCandidate>,
    ) -> SegmentResult<LiveDocsView<'a>>;
}

impl LiveDocsCandidate {
    pub(crate) fn into_flags(self) -> Vec<bool>;
}

impl SegmentReader {
    pub(crate) fn live_docs_retention_eligible(&self) -> bool;
    pub(crate) fn prepared_live_docs(&self) -> SegmentResult<LiveDocsView<'_>>;
}

impl ReaderSnapshot {
    pub(crate) fn prepared_effective_live_docs<'a>(
        &'a self,
        index: usize,
        guard: &'a GuardedSegmentReader,
    ) -> IndexResult<LiveDocsView<'a>>;
}
~~~

`live_docs_retention_eligible` is exactly `self.shared.access_budget.is_some()`. Both caches require an admitted verified owner. A zero metadata cap or refusal of verified-state admission uses complete local preparation and leaves both C cells Empty. Do not retain an effective bitmap after the underlying verified owner failed admission.

An admitted owner's physical live cache may independently decline. Its validated Local flags are still legitimate input to effective preparation. Do not require physical Ready as a prerequisite for effective retention.

The physical builder uses the existing owner's access budget. The effective builder uses the existing snapshot metadata budget after binding validation. Do not expose a public budget accessor.

### 5.2 Public Rc compatibility

Keep `SegmentReader::live_docs`, `is_live`, the `live_docs_cache: RefCell<Option<Rc<Vec<bool>>>>` field, and per-reader cache initialization.

The prepared path neither reads nor fills this public local Rc cache. Its single newly built Vec moves into a retained payload or a Local Rc; it is not cloned from the public cache. Mixing public access with private preparation can independently decode once for each API. The four optimized query paths do not mix them, and this PR makes no public accessor cross-reader reuse claim.

Keep the old `ReaderSnapshot::effective_live_docs(index, &SegmentReader)` as a **cfg(test)** legacy reference, with the old decode/zip behavior and narrow observation hooks only. It must not remain a production query path.

## 6. Construction, accounting, publication and failure behavior

### 6.1 Preserve the authoritative physical validation order

Extract a private validator from the existing `decode_live_docs` that returns the validated count and bitmap slice. Preserve every existing error variant, context, field and order:

1. Locate `SectionKind::LiveDocs` or return the existing MissingSection.
2. Read u16 version; require 1.
3. Read u8 presence; require 1.
4. Read u64 count; require the verified container's doc count.
5. Convert count to usize with the existing LimitExceeded payload.
6. Read exactly `count_usize.div_ceil(8)` bitmap bytes.
7. Call `expect_end("live docs")`.
8. Only now attempt optional metadata reservation and allocate/expand flags.

Unused padding bits stay ignored. Do not add a new `max_single_allocation` preflight: the current decoder uses that limit in actual conversion/allocation-failure payloads, and C preserves that behavior.

Do not decode live flags from `open`, `validate`, `build_cached`, `acquire_reader`, snapshot construction, mutation, commit, or refresh. Semantic LIVE_DOCS validation remains lazy at consumption.

### 6.2 One concrete builder and one finalizer

Use one private generic helper:

~~~rust
pub(crate) fn build_live_candidate<I>(
    flags: I,
    budget: Option<&Arc<MetadataBudget>>,
    allocation_error_limit: u64,
) -> SegmentResult<LiveDocsCandidate>
where
    I: ExactSizeIterator<Item = bool>;
~~~

Its only production inputs are the range-to-physical-bit map and the effective slice-zip map specified below. There is no trait object. The iterator's exact length is the allocation count. Build the Vec once and increment `live_count` while pushing each flag. Do not perform a later true-count scan.

The public decoder wrapper calls the same validated physical iterator and builder with retention disabled, then returns its Vec to the existing public Rc wrapper. This shares validation/bit expansion and preserves public caching behavior.

Extract a private `finish_live_candidate(flags: Vec<bool>, live_count: u64, allowance: u64, meter: Option<MetadataMeter>) -> LiveDocsCandidate` helper for the actual-capacity reconciliation in steps 5–6 below. Its input flags are already complete and valid. It must not iterate, clone, recount, or shrink them. Every optional measurement/top-up/finalization refusal returns an unreserved candidate, not a new query error. This exact helper is also the R09 test seam for real overcapacity vectors. The public decoder wrapper extracts its unretained Vec through `LiveDocsCandidate::into_flags`; candidate fields stay private.

For each candidate, perform this sequence:

| Step | Required operation |
| --- | --- |
| 1 | Complete input validation. For effective input, obtain successful physical preparation first. |
| 2 | If retention is allowed, use checked `element_bytes::<bool>(N)` as allowance A. Reserve A through `MetadataMeter` and call `charge_vec::<bool>(N)` **before** the Vec allocation. If optional arithmetic/reserve/charge fails, release the meter and proceed locally. |
| 3 | Call `Vec::try_reserve_exact(N)`. If this is a retained candidate and that allocation fails, release its meter and make exactly one ordinary unmetered allocation attempt. An already-local path attempts its ordinary allocation only once. |
| 4 | If the ordinary attempt fails, return `SegmentError::LimitExceeded { limit: allocation_error_limit, requested: N as u64 }`. Otherwise push and count each authoritative flag once. A count cannot exceed validated N. |
| 5 | Measure C with `capacity_bytes::<bool>(flags.capacity())`. If C exceeds A, call `meter.extend(C-A)` and charge exactly C-A. Any optional top-up refusal releases the meter and returns the existing valid Vec as Local. |
| 6 | Finalize the measured C. Success attaches the reservation to the candidate. Optional finalization refusal returns the valid Vec Local. Neither path retries decoding, intersection or counting. |

The allocation-error limit passed by both producers is the reader's unchanged `SegmentLimits::max_single_allocation()`. Mandatory codec and ordinary allocation failures propagate; optional cache reservation failures do not become query errors.

Use existing checked size helpers and RAII. No custom allocator, packed bitmap, Box graph, BTreeMap, new Arc data allocation, retry loop, alternate capacity limit, or new allocation exception is authorized.

### 6.3 Exact physical and effective producer algorithms

**Physical prepared accessor**

Call `shared.prepared_live.prepare` with the reader's retention eligibility. Its builder validates physical framing, creates the bit iterator, and invokes `build_live_candidate` with the existing access budget only when `retain_allowed` is true. A Ready hit does not invoke the builder.

**Snapshot prepared accessor**

Execute these operations in order:

1. Reject an out-of-range index with the existing `IndexError::SegmentOutOfRange { index, count }`.
2. Check both `guard.snapshot_binding() == self.binding_id` and `guard.segment_index() == index`. Otherwise return `IndexError::CorruptCommittedState { detail: "effective live reader does not match snapshot".to_owned() }`. This check precedes cache lookup and test bypass.
3. With no mask, return the guard reader's physical prepared view.
4. With a mask, call this slot's effective cache with the same retention eligibility.
5. The effective builder first invokes the physical prepared accessor. Only after success does it reserve and allocate its effective candidate.
6. Use exactly `base.iter().zip(mask.iter()).map(|(a,b)| *a && *b)`, with the intersection observer at the actual evaluation. Length is `min(base.len(), mask.len())`. Accumulate count while pushing.

An effective Ready hit bypasses physical preparation completely. Reader admission and binding still precede it.

Preserve zip truncation even for an inconsistent descriptor fixture. Do not add a live/mask length check here. The existing `compute_stats` length check stays at its current position after its existing cancellation poll. Production snapshot construction already validates masks against descriptor counts; C must not alter error precedence for malformed internal inputs.

Physical retention receives capacity first. With enough space for physical flags only, the physical cell is Ready, effective is Declined, and later preparation only intersects. With both admitted, later preparation does neither.

### 6.4 Frozen optional-cache state machine

| Observed condition | Action | Cell/state result |
| --- | --- | --- |
| Test-only Force-C-local active | Invoke `build(false)` before any Ready lookup. | No cell mutation. |
| Retention ineligible | Invoke `build(false)`. | Leave Empty; no cache admission attempt. |
| Ready | Return `Retained` by borrow. | No lock, allocation, flag read, count pass, poll or work charge. |
| Declined | Invoke `build(false)`; return Local. | Remain Declined; never retry admission. |
| Empty; `try_lock` returns WouldBlock | Invoke `build(false)` outside any initializer guard. | No publication, no waiting. |
| Empty; `try_lock` returns Poisoned | Invoke `build(false)`. | Do not recover, write or trust poisoned initialization. |
| Empty; `try_lock` succeeds | Recheck the cell under that guard; if still Empty invoke `build(true)` once. | Follow next rows. |
| Complete valid candidate with reservation | Move flags/count/reservation into inline payload and publish. | Ready. |
| Complete valid candidate without reservation | Publish initialized None; move flags/count into a Local Rc. | Declined. |
| Genuine codec failure or ordinary allocation failure | Propagate the typed error and drop temporaries/meter/guard. | Remain Empty. |
| Unwind before publication | RAII drops candidate and reservation; init mutex may poison. | No partial value; subsequent Empty poison falls back. |

Ready lookup deliberately comes before checking the initializer mutex. A fully published immutable Ready entry remains usable if that mutex is later held or poisoned. Empty poison remains a fallback. These two cases must not be conflated.

Explicitly drop a `TryLockError::Poisoned` before calling `build(false)` because the contained PoisonError owns a mutex guard. If the post-lock recheck finds Declined, drop the acquired initializer before ordinary fallback. Fallback construction must not accidentally retain an optional initializer guard.

Every cell write holds the same initializer guard; recheck after acquiring it. For successful publication use `get_or_init(|| Some(prepared))`, then return the Some reference. Under the declared single-writer/recheck/no-reset rules, a returned None is impossible. Map that internal invariant failure to exactly:

~~~rust
SegmentError::Corrupt {
    context: "prepared live docs",
    detail: "publication invariant failed".to_owned(),
}
~~~

Do not panic, add an AtomicBool state machine, or start a fallback loop for this impossible branch. If a test reaches it, stop affected work and report the invariant violation.

The initializer can cover pure validation/construction, but is dropped before the view returns. There is no lock across query code, scoring, projection, aggregation, callbacks or caller-controlled cancellation.

### 6.5 Memory accounting and ownership proof

For flags with actual capacity Cslots, the retained payload charge is:

~~~text
capacity_bytes::<bool>(Cslots)
~~~

Do not use the on-disk bitmap length `ceil(N/8)`. A Rust `Vec<bool>` stores bool elements; the accounting follows actual capacity and `size_of::<bool>()`.

The physical cache's inline header is included in the existing `size_of::<VerifiedSegmentState>()` candidate allowance and measured shared-state header charge. Do not charge it again. Verify both existing size-based calculations still include the expanded owner.

The effective cache's fixed control/header fields are inline in the existing segment-slot array. That snapshot control allocation remains outside the existing retained-payload account. Document this explicitly, including its fixed per-segment growth; do not call the budget an RSS bound or claim every snapshot control byte is metered. All new retained bool payloads **are** metered. No new slot registry allocation is permitted.

With measured existing verified charge M, retained physical charge P, and retained effective charge E, successful masked preparation retains M+P+E. No-mask preparation retains M+P. Same-owner warm use adds zero retained bytes. Query-local fallback Rc payloads remain transient query storage.

Physical charge releases with the final verified-owner Arc, even when a guard outlives its snapshot. Effective charge releases with the last snapshot/PIT owner; it has no independently owned handle that can escape the snapshot. Borrowing enforces this lifetime. Test these separately.

Retention is snapshot-lifetime, as in the existing VSR contract. No LRU is introduced. Declined stays declined even if unrelated capacity later becomes free; a fresh snapshot/owner can attempt admission. Report that tradeoff rather than claiming every warm request is admitted.

### 6.6 Failure and interruption matrix

| Failure/boundary | Observable result and cleanup |
| --- | --- |
| Section digest/container corruption | Existing open/acquisition failure; no C value can repair or hide it. |
| Validly resealed semantic LIVE_DOCS corruption | Original lazy decoder error at the same consumer boundary; no C publication; candidate meter released. Verified metadata may legitimately remain Ready. |
| Out-of-range segment / foreign guard | Exact section 6.3 errors before cache lookup, even if the requested slot is warm. |
| Optional metadata exhaustion | Complete Local result; no retained leak; sticky decline only after a complete valid winning build. |
| Optional allocation refusal | Exactly one ordinary retry after releasing the meter; complete Local result or original typed mandatory failure. |
| Capacity exceeds initial request | Exact top-up before publication, otherwise valid Local result and full refund. |
| Codec failure after acquiring initializer | No cell value; ordinary retry later validates again. |
| Panic before publication | No partial value, no retained leak; poisoned Empty uses local fallback later. |
| Cancellation before preparation in existing query flow | Existing cancellation result; no new poll or preparation. |
| Cancellation at a later existing poll | Existing result and poll count; a complete immutable live value may remain cached. |
| Concurrent first access | At most one publication per cell; duplicate **local** construction is allowed; no waiting on C initialization. |
| Same segment ID / generation reused in another snapshot | Separate owner/slot; validate its own bytes and mask. |
| Partial network I/O, durable crash/retry | C performs no new I/O or publication protocol; unchanged storage recovery owns these cases. Exercise the existing real boundaries, do not invent a C-specific durability protocol. |

## 7. Fixed query integration

All four producers already keep the snapshot and their admitted guards alive. Build each guard vector completely before borrowing it, and do not mutate it afterward.

| Site | Exact adaptation | Preserved surrounding order |
| --- | --- | --- |
| `execute_search` in `search/execute.rs` | `Vec<LiveDocsView<'_>>`; pass the corresponding guard to the new snapshot accessor. | Initial cancellation → admissions → schema checks → live preparation → expansion → stats → execution. |
| `UnifiedSearcher::select_keys` | Same vector/accessor change. | Validate/compile → admissions → schema checks → live → expansion → existing `_stats` → selection. |
| `UnifiedSearcher::collect_mixed` | Same change. | Aggregation setup → admissions → schema checks → live → expansion/stats → ordinal/route/candidate work. |
| `TypedSearcher::scan` | Pass existing local `guarded` at the current live-access statement. | Existing polls → time pruning → admission → columns → JSON → geo membership → geo sort → live → document loop. |

Keep the existing vector reserve and error mapping in lexical execution. Change the `live` parameters of only `collect_mixed_legacy_body` and `collect_strict_term_ordinal_body` to `&[LiveDocsView<'_>]`. Their bodies and existing named request/heap lifetimes remain unchanged.

Downstream evaluators already take `&[bool]`. Use the view's slice/Deref; do not clone a Vec to make an old signature compile.

### 7.1 Statistics delta

Change `compute_stats`'s private input from `&[Rc<Vec<bool>>]` to `&[LiveDocsView<'_>]`. Its named reader lifetime and returned `SnapshotStats` remain reader-backed; **do not tie the live-view borrow lifetime to that return lifetime**.

Keep the initial `Vec<SegmentLiveSummary>` reservation, its exact error payload, and the checked global `n` addition. At the same location after expansion, replace only the per-bitmap `iter().filter(...).count()` with `bitmap.live_count()`. Continue storing `slot_count: bitmap.len()` and the count.

Use `segment_live.all_live()` at the current all-live branch. Preserve:

- All per-field cancellation polls and the later reader/live length check.
- Persisted norm totals and dictionary probes on all-live data.
- Masked norm scans, masked document-frequency postings scans, and legacy normless reconstruction.
- Query-specific term maps, lengths, IDF/BM25 preparation and arithmetic grouping.
- Every logical work, scanned-frequency, candidate-memory and field-length charge.
- The body of `effective_live_examination_count` and its 4096-sized cancellation replay, byte-for-byte. Its adjacent comment may say the count was copied from prepared live metadata instead of saying stats counted the bitmap.
- `select_keys`'s FD-04 `_stats` preparation, including its meter effects.

The two existing summary-access errors stay literal: `"snapshot live summary segment index is missing"` and `"snapshot live summary slot count mismatch"`. No recount fallback may replace them.

### 7.2 Preserve old tests without weakening their assertions

Add cfg(test), crate-private `LiveDocsView::from_test_flags(Rc<Vec<bool>>)`. It keeps the original Rc and calculates its true count once, with the summary-scan observer. It is not a production constructor.

Add cfg(test), crate-private `score::compute_stats_from_flags` with the exact old Rc input signature. Fallibly allocate the view vector using the existing summary-vector reserve error mapping, clone the Rc handles into `LiveDocsView<'static>` Local values, and call the real `compute_stats`. Do not duplicate scoring logic.

Add an explicit `use ...::compute_stats_from_flags as compute_stats` in these four existing test modules, outside frozen B markers:

1. `score::tests`.
2. `execute::c2_physical_tests`.
3. `execute::budget_tests`.
4. `unified::c2_tests`.

The explicit import shadows each module's glob import. Existing test bodies, `strict_inputs`, `live_all`, fixture values, expected errors and observations remain unchanged. Production Rc imports may become cfg(test) imports as needed.

New C prepared-stats tests in an aliased module must call the production function **fully qualified**. They must not accidentally exercise only the compatibility wrapper.

## 8. Test observations, controls and RED discipline

### 8.1 Only private deterministic instrumentation

Add scoped thread-local cfg(test) observations in `segment/live_docs.rs`:

~~~rust
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct LiveWorkCounts {
    pub decode_flags: u64,
    pub intersection_flags: u64,
    pub summary_scan_flags: u64,
}
~~~

Increment at the actual physical-bit expansion, actual `base && mask` evaluation, and actual legacy/test summary-recount iteration. During RED, instrument the current `compute_stats` recount as well. When that loop is removed, there is no production summary-scan iteration to increment.

Do not infer work by multiplying a cache-hit count by N. Do not count masked BM25 norm or frequency work as C's removed live recount. Do not claim these counters measure all CPU, all allocations, or all flag reads anywhere in search.

Provide scoped reset/capture and an RAII `ForceCLocal` guard restoring the previous TLS value on drop, including unwind and nested scopes. Check it before Ready lookup in both cache levels. It bypasses **only C** lookup/publication and invokes the fused ordinary local builder; all B, ordinal, reader and route behavior remains available.

For masked N, forced-local C preparation therefore has D=N, I=N, S=0. It is not the historical recount implementation. The separate cfg(test) old effective accessor plus `from_test_flags` provides the legacy membership/count oracle with S=N.

Narrow cfg(test) fault seams are limited to optional allocation refusal, finalization refusal after complete data, and panic after reservation. Scope faults to the current thread/candidate; do not add production fields, alter query outputs, fake codecs, bypass binding, or modify arbitrary caller results. R09's top-up case uses real overcapacity Vecs and the production finalizer, not invented capacities.

Freeze these additional cfg(test), crate-private interfaces so tests do not widen production fields: `LiveDocsCacheState::{Empty,Declined,Ready}`; `LiveDocsCache::state_for_test() -> LiveDocsCacheState`; `retained_capacity_for_test() -> Option<usize>`; and `with_init_lock_for_test<R>(&self, f: impl FnOnce() -> R) -> R`. The last helper deliberately holds only the optional init mutex while invoking a test closure and releases it on return/unwind. It is never production query code. Poison it with a caught unwind inside that closure; do not clear poison. Expose `SegmentReader::prepared_live_cache_for_test() -> &LiveDocsCache` and `ReaderSnapshot::effective_live_cache_for_test(index) -> &LiveDocsCache` only under cfg(test). Tests use these accessors for state/capacity/held-lock evidence; no production field visibility is broadened.

For R09, add a separate TLS `LiveAllocationCounts` with `optional_allocations`, `ordinary_allocations`, and `finalizations`, reset/captured with the existing test scope. Count an optional allocation at the declared optional-allocation boundary (including an injected refusal), an ordinary allocation immediately before its actual `try_reserve_exact`, and finalization at its retained finalization boundary (including an injected refusal). These are attempt-boundary observations, not allocator/RSS measurements. A Declined repeat must enter no optional allocation/finalization boundary. Fault guards must save/restore the prior fault state on unwind.

### 8.2 One selected RED witness

Before production changes, add R01 and the observation module/hooks only. Keep its test function between unique `PERF07C_RED_WITNESS_BEGIN/END` markers.

R01 uses the literal nine-slot P/M1 fixture from section 9, opens and drops fresh guards, and calls a cfg(test) `perf07c_probe(snapshot,index)` bridge that returns owned flags **for test comparison only**. Initially the bridge invokes the old effective accessor. After implementation, change only the bridge to invoke the new prepared accessor. This bridge change is explicit, not an oracle change.

The frozen R01 body must:

1. Prepare once and assert the literal nine flags and D=9/I=9.
2. Reset observations.
3. Prepare again with a fresh guard on the same snapshot.
4. Assert the same literal flags.
5. Assert the observed tuple equals (0,0,0).

On the unoptimized baseline, the selected assertion must fail with **warm (9,9,0) versus (0,0,0)**. This direct snapshot witness does not invoke statistics and makes no RED recount claim. R10/Q01 independently cover statistics.

Commit the test-only state as `RED_C`; run that one exact test and record one selected/one failed test with the intended assertion. A build error, wrong selector, panic in setup, unrelated test failure, or timeout is not RED acceptance. Preserve the R01 marked bytes from RED_C through TESTED_C and H.

Use no test-only early return or synthetic counter value to manufacture the failure. Keep baseline, RED, regression and new-feature evidence distinct.

## 9. Fixed library acceptance inventory

Add exactly the following fourteen test bodies. Put new bodies outside historical frozen regions. Extra helpers are allowed only to construct the specified fixtures, record observations, compare exact results, or expose the specified cfg(test) seams. Do not add a new production abstraction to simplify tests.

| ID | Exact test name | Module | Fixed scope |
| --- | --- | --- | --- |
| R01 | `perf07c_r01_warm_effective_preparation_elides_slot_work` | `index::snapshot::verified_state_cache` | Two preparations; frozen RED body. |
| R02 | `perf07c_r02_literal_membership_and_summary_matrix` | Same | Ten literal rows × first/repeat/forced = 30 preparations. |
| R03 | `perf07c_r03_owner_binding_and_mask_validation` | Same | Four valid owners, four invalid constructors, three invalid binding/index rows, one corrupt replacement row = 12 logical rows. |
| R04 | `perf07c_r04_metadata_admission_and_sticky_refusal` | Same | Five budget rows × three calls = 15 measured preparations, plus one capacity setup probe. |
| R05 | `perf07c_r05_lifetime_and_reader_admission` | Same | Physical lifetime, effective lifetime, reader admission; compile-time owner assertions. |
| R06 | `perf07c_r06_live_codec_error_parity` | Same | Ten codec rows × two regimes × two fresh guards = 40 preparations. |
| R07 | `perf07c_r07_concurrent_first_preparation` | Same | Two workers, then one warm fresh-guard call. |
| R08 | `perf07c_r08_contention_and_poison_fallbacks` | Same | Eight held/poison state cases; 18 measured preparations. |
| R09 | `perf07c_r09_refusal_capacity_topup_and_unwind` | `segment::live_docs::tests` | Six fault rows, two actual-capacity finalizer rows, one ordinary allocation-failure row = 9 rows. |
| R10 | `perf07c_r10_summary_norms_and_legacy_contract` | `search::score::tests` | Six stats-success rows, two lookup errors, three stats-error rows = 11 rows. |
| Q01 | `perf07c_q01_consumers_and_pit_masks` | `search::unified::c2_tests` | Eight consumer rows × three operations + four PIT searches = 28 operations. |
| Q02 | `perf07c_q02_resource_payloads_and_recovery` | Same | Exactly 15 searches. |
| Q03 | `perf07c_q03_cancel_poll_parity` | Same | Exactly `2P+8` searches, measured `0<P<=4096`. |
| Q04 | `perf07c_q04_validation_precedence_and_pruning` | `index::snapshot::verified_state_cache` | Seven rows × two regimes = 14 search attempts. |

The inherited reported baseline is 1,254 library tests, 16 physical integration tests, and three tests in the RustFS target. Confirm these with fresh named inventories. If confirmed, the final counts are **1,268 / 17 / 4** respectively. The exact fourteen-name C library set is mandatory even if an accepted baseline inventory correction is necessary. Do not substitute a substring total for a named set.

### 9.1 Shared literal membership corpus

Use actual `SegmentBuilder` bytes, `Layout::Insertion`, and `SegmentDocument::with_live`. Use a fixed body `"alpha beta gamma"` when the schema needs an indexed field. Do not fabricate Ready cells.

The nine-slot literals, in physical ID order, are:

~~~text
P  = [true, false, true, true, false, true, false, true, true]
M1 = [true, true, false, true, true, false, true, false, true]
M2 = [false, false, true, false, true, true, false, true, false]

P & M1 = [true, false, false, true, false, false, false, false, true]
P & M2 = [false, false, true, false, false, true, false, true, false]
~~~

P's bitmap bytes are `[0xAD,0x01]`. M1's bit representation is `[0x5B,0x01]`; M2's is `[0xB4,0x00]`. The masks are stored as Vec<bool> in the snapshot, not as these encoded bytes.

| Row | Physical flags | Mask | Expected live IDs | Slots | Count | All-live |
| --- | --- | --- | --- | ---: | ---: | --- |
| 1 | Empty | None | [] | 0 | 0 | true |
| 2 | [true] | None | [0] | 1 | 1 | true |
| 3 | [false] | None | [] | 1 | 0 | false |
| 4 | Eight true | None | [0,1,2,3,4,5,6,7] | 8 | 8 | true |
| 5 | Nine true | None | [0,1,2,3,4,5,6,7,8] | 9 | 9 | true |
| 6 | P | None | [0,2,3,5,7,8] | 9 | 6 | false |
| 7 | P | M1 | [0,3,8] | 9 | 3 | false |
| 8 | P | M2 | [2,5,7] | 9 | 3 | false |
| 9 | P | Nine false | [] | 9 | 0 | false |
| 10 | Nine true | Nine true | [0,1,2,3,4,5,6,7,8] | 9 | 9 | true |

The synthetic physical-dead fixtures can have a prepared count different from `ReaderSnapshot::document_count()`, which currently counts the supplied mask alone. For example, P/M1 prepares three effective live flags although M1 contains six true values. Do not “fix” the snapshot constructor or assert its count equals three in this contrived fixture. Real writer visibility fixtures have their separately specified authoritative document counts.

For helpers needing separate metadata/admission limits, add only a cfg(test) `pub(crate) ReaderSnapshot::for_test_with_masks` with the same arguments as existing `for_test` plus masks and an `IndexResult<Self>` return. Construct through existing `new_with_masks(None,0,...)` and its validation, using a test PinCounter; before any reader exists, replace the empty metadata budget with `MetadataBudget::new(metadata_cap)`. This preserves constructor validation, requires no public API change, and lets score tests construct real prepared masked views. R03's explicit generation/view variants stay inside the snapshot test module and use the existing constructor directly.

### 9.2 R02 — literal summaries and pointer reuse

Each table row owns a fresh roomy snapshot. Execute first normal, repeat normal, then Force-C-local, each with a fresh sequential guard. Check full flags, slots, exact count and all-live every time.

For nonempty retained rows, first/repeat slice pointers must be equal. Do not assert pointer inequality for zero-length Vecs. The forced result must be Local and must leave the existing retained values and budget charge unchanged.

Expected D/I/S:

- First: `(N,N,0)` for Some(mask), `(N,0,0)` for None.
- Repeat: `(0,0,0)`.
- Forced: the same tuple as first.

Across exactly 30 calls, totals are **D128/I72/S0**: the ten row lengths sum to64, and each row decodes on first and forced access only. This excludes legacy-reference or public-Rc setup calls. No-mask effective cells remain Empty; Some(all-true) retains a separate effective allocation.

Add one explicitly labelled, separately counted legacy-reference comparison for P/M1 using the unchanged old accessor plus `from_test_flags`: literal flags/count must match, with D9/I9/S9 on a fresh reader. It is not part of the 30-call structural matrix or its totals.

### 9.3 R03 — identities, masks and binding

Keep four snapshots alive simultaneously, with roomy budgets:

| Owner | Physical bytes | Mask | Generation/view | Identity detail | Exact IDs/count |
| --- | --- | --- | --- | --- | --- |
| A | P | M1 | Some(1)/1 | Segment ID `c-shared` | [0,3,8] / 3 |
| B | Same bytes as A | M2 | Some(2)/2 | Same segment descriptor | [2,5,7] / 3 |
| C | Same bytes as A | M2 | Some(1)/1 | Different snapshot binding despite equal numbers | [2,5,7] / 3 |
| D | New valid all-true nine-slot bytes | M1 | Some(1)/1 | Same segment ID/object key, descriptor for its own bytes | [0,1,3,4,6,8] / 6 |

Prepare each twice; prepare A once more through an Arc clone of A. Same-owner pointers remain equal. Different nonempty effective owners have different pointers while all are alive. Four cold preparations total D36/I36/S0; five repeats total zero.

Constructor error rows against one declared-nine-doc segment:

- Zero masks and two masks: `CorruptCommittedState` with `"snapshot mask count does not match segment count"`.
- Mask length eight and ten: `CorruptCommittedState` with `"snapshot mask length does not match segment doc count"`.

After warming target cells where applicable, run each of these binding rows normally and under Force-C-local:

1. Guard from A passed to B/index0: exact `"effective live reader does not match snapshot"`.
2. In one two-segment snapshot, guard for slot0 passed to index1: same exact error.
3. One-segment snapshot queried at index1: `SegmentOutOfRange { index:1, count:1 }`, before binding rejection.

All six rejected calls have D/I/S0 and unchanged metadata usage.

Finally, create a new snapshot with A's segment ID/key/generation/view but validly resealed LIVE_DOCS version2 bytes and its own descriptor. Its live preparation must return the exact version error from R06 and publish neither Ready nor Declined. Reusing A's already-warm snapshot must still return [0,3,8] with zero slot work. A segment name or matching generation cannot convey a validation certificate.

### 9.4 R04 — real budget pressure and sticky refusal

Use one roomy P/M1 setup probe to measure physical/effective capacities. Require equal payload charges C for this fixture and C>=9; record actual C. Do not hardcode a historical B charge or assume an allocator capacity.

For B1–B4, use a fresh snapshot and first admit its verified owner with roomy metadata limit L=`1<<22`. Record existing measured owner charge M before C preparation. Hold a real pressure reservation of `L-M-remaining` using `MetadataMeter::reserve`, `charge` and `finalize`. This leaves the exact residual capacity without accidentally failing the earlier conservative verified-owner allowance. Drop that pressure reservation only at the specified third call. B0 is constructed with metadata cap0 from the outset, has no admitted owner/pressure reservation, and never initializes either C cell.

| Row | Policy/residual | First D/I/S | Physical/effective cells | Repeat D/I/S | Third, after pressure release |
| --- | --- | --- | --- | --- | --- |
| B0 | Whole metadata cap0; no pressure | 9/9/0 | Empty/Empty, ineligible | 9/9/0 | 9/9/0 |
| B1 | C−1 | 9/9/0 | Declined/Declined | 9/9/0 | 9/9/0 |
| B2 | C | 9/9/0 | Ready/Declined | 0/9/0 | 0/9/0 |
| B3 | 2C−1 | 9/9/0 | Ready/Declined | 0/9/0 | 0/9/0 |
| B4 | 2C | 9/9/0 | Ready/Ready | 0/0/0 | 0/0/0 |

Every result is P/M1, count3/slots9/all-live false. The 15 measured calls total **D81/I117/S0**. After releasing pressure, retained charge is 0 for B0, M for B1, M+C for B2/B3, M+2C for B4. End all view borrows, drop guards/snapshots, and require zero remaining budget.

C may exceed nine if the allocator reports larger capacity; use measured C in thresholds. A mismatch between the two fixture capacities, an earlier owner-admission failure, or a changed expected route is not permission to tune caps until green. Apply the decision matrix.

### 9.5 R05 — lifetimes and active-reader admission

Include compile-time generic `Send + Sync` assertions for `PreparedLiveDocs`, `LiveDocsCache`, `VerifiedSegmentState` and `ReaderSnapshot`. No unsafe implementation.

Three cases:

1. **Physical:** no-mask P, prepared charge M+C. End the view borrow, retain its guard, drop every snapshot Arc. Budget remains M+C. The guard's physical prepared accessor still returns the literal flags with no slot work. Drop the guard; budget becomes zero.
2. **Effective:** P/M1, prepared M+2C. End views/drop guard; keep two snapshot Arcs. Drop one; charge unchanged. Prepare through the remaining Arc with a fresh guard; zero slot work and correct flags. Drop the view, guard and final snapshot; budget becomes zero. Do not pretend a borrowed effective handle can outlive the snapshot.
3. **Admission:** encoded length E; active reader cap `2E−1`, independently roomy metadata cap through the test constructor. Warm C while holding one guard; reader usage is E. A second open returns exact `IndexError::ResourceLimit { limit:2E−1, requested:2E }` with no C work or metadata change. Drop the first guard; usage zero. A new guard succeeds and prepares warm with zero slot work.

Use checked arithmetic for test threshold construction. Preserve the existing public-Rc identity test unchanged.

### 9.6 R06 — exact semantic codec errors

Build real containers and retain every unrelated section/feature/version. Use existing resealing helpers for same-length tampering and the actual `ContainerBuilder` for changed lengths or omission. Use existing `sha2` helpers; do not implement hashing.

The valid nine-slot body is version1/present1/count9 (11 header bytes) plus two bitmap bytes. Integers are little endian.

| Row | Body mutation | Exact underlying result |
| --- | --- | --- |
| C1 | Omit LIVE_DOCS | `MissingSection { kind:6 }` |
| C2 | Empty body | `Truncated { context:"live docs version", needed:2, available:0 }` |
| C3 | Version2 | `Corrupt { context:"live docs version", detail:"unsupported 2" }` |
| C4 | Body `[1,0]` | `Truncated { context:"live docs present", needed:1, available:0 }` |
| C5 | Presence byte0 | `Corrupt { context:"live docs", detail:"unexpected presence tag" }` |
| C6 | Body `[1,0,1]` | `Truncated { context:"live docs count", needed:8, available:0 }` |
| C7 | Count8 with container count9 | `Corrupt { context:"live docs", detail:"live-doc count does not match segment doc_count" }` |
| C8 | Count9 header plus one bitmap byte | `Truncated { context:"live docs bitmap", needed:2, available:1 }` |
| C9 | Valid body plus one extra0 | `Corrupt { context:"live docs", detail:"1 trailing bytes" }` |
| C10 | All-live9 bitmap `[0xFF,0xFF]` | Success: IDs0–8, count9, all-live true; padding ignored. |

Use no snapshot mask. Each row runs in one normal-admitted snapshot and one Force-C-local snapshot, with two fresh guards per regime. Semantic-bad rows must open the reader before the live accessor fails; no eager validation. Assert every error field wrapped in `IndexError::Segment`.

There are **36 errors and four padding-compatible successes**. Error calls have zero D/I/S and no C publication. The normal verified metadata charge may remain. Padding normal-first D9, normal-repeat D0, forced calls D9 each: aggregate **D27/I0/S0** across 40 calls. Existing unsealed digest-error tests remain mandatory regression coverage.

### 9.7 R07 — concurrent first preparation

Use one Arc P/M1 snapshot and exactly two workers. Before spawning, open/drop a reader solely to admit the verified owner and record M; assert both live cells still Empty. This is not live preparation. Each worker starts at a two-worker barrier **before any fallible reader open**, opens its own guard, prepares once, and sends owned flags/count/slots/all-live plus its own TLS counts through a channel. Do not move a SegmentReader, Local Rc, or borrowed view across threads.

Both outputs must be the literal correct result. Use bounded receives, join both workers, and propagate worker panic after cleanup. On completion, both cells are Ready; measure their actual equal payload capacities through the test accessor to derive C, require retained charge exactly M+2C, and require reader usage zero. One main-thread fresh-guard preparation then has (0,0,0).

Cold worker counts are recorded, not constrained to one decode: intentional local fallback can duplicate construction. At most one value/charge is **published** per cell. Do not turn this into an exactly-once computation contract or a scheduling-sensitive test.

### 9.8 R08 — held and poisoned initializers

Eight cases: `physical/effective × Empty/Ready × held/poisoned`. Use a fresh owner for each. Physical cases use no mask. Effective Empty cases first prepare physical only; effective Ready cases prepare both. Reset observations after setup.

| Case | Required measured preparations |
| --- | --- |
| Empty physical held | Worker Local (9,0,0), cell Empty; release lock; main first publishes (9,0,0); next warm (0,0,0). |
| Empty effective held | Physical Ready; worker Local (0,9,0), effective Empty; release; main publishes (0,9,0); next warm zero. |
| Empty physical poisoned | Two calls Local (9,0,0); cell stays Empty. |
| Empty effective poisoned | Physical Ready; two calls Local (0,9,0); effective stays Empty. |
| Ready physical held | Two Retained calls, zero, same pointer. |
| Ready physical poisoned | Two Retained calls, zero, same pointer. |
| Ready effective held | Two Retained calls, zero, same pointer. |
| Ready effective poisoned | Two Retained calls, zero, same pointer. |

Total: **18 measured preparations**, excluding setup. Poison by a caught unwind while holding only the optional initializer, never by corrupting the value.

In each Ready-held row, the first call runs in one worker while the main thread holds the initializer; the second call runs on the main thread only after releasing the lock and joining that worker. Do not call preparation synchronously on the lock-holding main thread: the LOCK-READY regression control would then hang before reaching a bounded receive.

For held cases use a five-second `recv_timeout`. Preserve the receive result and worker handle; release the held lock **before** joining, asserting, calling expect, or resuming panic. Join, then report the retained timeout/error or resume worker panic. A timeout is a failure observed after that receive bound, not a success “inside” it.

Create the channel outside the held-lock closure and keep its receiver alive through join. The worker gathers owned observations and uses `let _ = tx.send(observations)`; it does not panic on a late send or assert Local/Ready expectations inside the worker. Perform expected-mode/count/state assertions on the main thread only after join and successful receipt. Preserve genuine worker panics. Freeze the held-case timeout diagnostic as `PERF07C R08 <case>: worker did not finish while the cache lock was held: Timeout`, with case literals `physical-empty-held`, `effective-empty-held`, `physical-ready-held` and `effective-ready-held`.

#### Disposable regression controls

On final TESTED_C create two separate detached disposable worktrees. Insert a temporary blocking acquisition at the **top** of `LiveDocsCache::prepare`:

- **LOCK-EMPTY:** only when `self.value.get().is_none()`, call `drop(self.init.lock().unwrap_or_else(std::sync::PoisonError::into_inner))` before ordinary logic.
- **LOCK-READY:** only when `self.value.get().is_some_and(|v| v.is_some())`, make that same blocking acquisition before ordinary logic.

Do not replace the production TryLock error arms or edit R08 assertions. The first control must fail the Empty physical held case; the second must fail the Ready physical held case. Each held-lock test releases the lock after its receive timeout, allowing the worker to finish and the test to report its intended failure.

Commit each injected patch only in its detached disposable worktree, with TESTED_C as its parent. Record that control commit/tree and patch; never push it or merge it into C. This makes the control's deliberately changed source immutable for the recorder. Use a separate task-owned target directory per control and the split-output build workflow in section 13.2. Regular treatment results remain on TESTED_C; control results are explicitly labelled injected-source evidence.

Build each control once, separately from timing the runner. Use Cargo JSON compiler artifacts to select the single `quervant_core` library-test executable (target kind lib, profile test); require exactly one path. Execute that binary with the full R08 name and `--exact --nocapture --test-threads=1` under `timeout --signal=TERM --kill-after=5s 30s`. Require the intended timeout assertion, exactly one selected/one failed test, test binary exit101, and no outer timeout. Preserve compiler JSON, build result, runner stdout/stderr and exit status. The controls must be absent from the delivered source. Never treat a hung control or a build error as proof.

### 9.9 R09 — direct shared-cache allocation and finalization tests

This module-level test exercises the real `LiveDocsCache`, shared candidate builder and private finalizer directly. It does not need access to private snapshot fixture helpers.

Use two literal nine-element input streams: P/count6 and P&M1/count3. Each has its own isolated `MetadataBudget` and cache, so existing owner charge M=0 in these rows. Count **local iterator visits**, with a test-local counter on actual emitted input; do not label these visits physical decoding or snapshot intersection. Global D/I/S are not this test's oracle.

For each stream run three fault rows on fresh caches:

1. **Optional allocation refusal:** one injected retained-allocation refusal, one successful ordinary retry, complete Local flags/count, nine iterator visits, candidate charge zero, cell Declined. A second ordinary call is Local, another nine visits, no optional admission retry.
2. **Finalization refusal:** inject only after complete data/count. Return that same Vec Local, exactly nine visits, refund all candidate bytes, cell Declined. A second call stays local; no extra loop within either call.
3. **Panic after reservation:** catch unwind before consuming any flag. Visits zero, budget zero, no value published. The initializer may poison. One subsequent healthy call produces the literal Local result with nine visits and no retained publication.

Then two **reconciliation-only** rows use the production finalizer. Build a real Vec with `try_reserve_exact(16)`, push the nine literal P flags, count6, and record actual capacity C>=16. Give the finalizer a real meter reserved/charged for allowance9:

- Budget C: exact top-up C−9 succeeds; reservation retains C; dropping it restores zero.
- Budget C−1: top-up refuses; the intact Vec/count return unreserved; usage zero.

These finalizer rows prove actual-capacity reconciliation. They do not claim that constructing a test Vec before the finalizer proves production preallocation charging; the builder source order and real-owner tests prove that.

Ninth row: on an already-local candidate, use the exact-size `(0..usize::MAX).map(|_| false)` iterator with allocation-error limit4096. `try_reserve_exact` must fail before consuming any element due to impossible Vec capacity. Assert exact `LimitExceeded { limit:4096, requested: usize::MAX as u64 }`, zero visits/charge, Empty cell, and no retry. Do not attempt a physical huge allocation or consume the iterator.

For each stream, allocation-attempt tuples `(optional,ordinary,finalizations)` must be: allocation-refusal first `(1,1,0)`, Declined repeat `(0,1,0)`; finalization-refusal first `(1,0,1)`, repeat `(0,1,0)`; panic before allocation `(0,0,0)`, healthy poisoned recovery `(0,1,0)`. The impossible-local-capacity row is `(0,1,0)`. These observations prove the specified one-retry/no-admission-retry behavior without inferring it from flag visits.

### 9.10 R10 — prepared statistics, legacy data and errors

Use the checked-in `golden_norms.seg` and `golden.seg` bytes, never regenerate them. Assert the physical live flags are [true,true], legacy has no norms, norms fixture has norms, and both expose the same title field ID.

For six success rows, construct real roomy snapshots with the indicated masks through the cfg(test) mask constructor. Make real guarded prepared views once, drop the borrows/guards, then obtain fresh-guard warm prepared views for the actual statistics call. Use the real fully qualified production `compute_stats`, `query_for(title,"hello")`, default limits, and `NeverCancel`. Capture observations across warm preparation and stats: D/I/S must all be zero.

| Row | Readers and masks | Segment counts | N | df(hello) | avgdl |
| --- | --- | --- | ---: | ---: | ---: |
| S1 | Norms / TT | [2] | 2 | 2 | 2.0 |
| S2 | Norms / FT | [1] | 1 | 1 | 2.0 |
| S3 | Norms / FF | [0] | 0 | 0 | 0.0 |
| S4 | Legacy / TT; norms / TT | [2,2] | 4 | 4 | 2.0 |
| S5 | Legacy / TT; norms / FT | [2,1] | 3 | 3 | 2.0 |
| S6 | Legacy / TT; norms / FF | [2,0] | 2 | 2 | 2.0 |

Check each summary slot count2, the per-segment and global counts, exact avgdl bits, df, and existing physical norm lengths. For positive live rows compare hello score bits at fixed (tf,dl)=(1,2) and (3,2) against the existing independent `frozen_scalar_bm25` with the literal N/df/avgdl. For N0 assert the existing +0.0 result. Do not replace masked norm or legacy reconstruction work with cached global totals.

While S1's stats/readers remain alive, run two summary-lookup negatives: segment1/slots2 gives the exact missing-index error; segment0/slots3 gives the exact slot-mismatch error.

Three additional stats-error rows use explicit test-local views where needed:

- Norms reader with [true] live flags: exact `"segment live bitmap length does not match doc count"`.
- The same malformed length with precancelled `SearchWork`: `SearchError::Cancelled` before that length error.
- Legacy two-live-doc reader with `max_field_length_entries=1`: exact `ResourceLimit { limit:1, requested:2 }`.

For these local constructors, reset their legacy summary-scan observations **before** calling production stats. No new initial cancellation poll or silent recount is allowed. There are nine production statistics calls and two checked-summary lookup failures. Existing B2 and legacy budget tests stay unchanged.

## 10. Fixed query acceptance cases

### 10.1 Q01 — all consumers and two snapshot generations

For each of the eight consumer rows below create a fresh existing `Fixture::new(&[documents(40)])` from `unified::c2_tests`. Require one segment, generation Some(1), view0, and a Some all-true mask of length40. Use default SearchLimits, `Budgets::new()` and `NeverCancel`. Unified rows use `exact_set_config_threshold_one()` without forcing Legacy, eager scoring or B validation.

Each row executes exactly **first normal → warm normal → C-forced-local** on its own snapshot. The first operation naturally primes B where applicable; no extra priming searches. Reset observations immediately before each operation, not cache state.

Define:

~~~rust
Query::Range {
    field: "n".to_owned(),
    lower: Bound::Included(FieldValue::I64(0)),
    upper: Bound::Included(FieldValue::I64(2)),
}
Query::Phrase {
    field: "body".to_owned(),
    terms: vec!["alpha".to_owned(), "beta".to_owned()],
}
~~~

`key(i)` in the following table means the literal six-digit key `doc000000` through `doc000039`; `doc_id` projection is exactly one ordered pair whose Keyword value equals that key.

| Row | Exact entry point/request | Literal response contract |
| --- | --- | --- |
| L | `LexicalSearcher::new(...).search(&term_common(), TopK::new(3), ...)` | total40; keys0,1,2; scores S40; generation Some(1)/view0. No invented lexical projection/cursor/aggregation fields. |
| U | Existing fixture UnifiedSearcher; `request_asc(term_common(),3)` | total40; keys0,1,2; Some(S40); exact doc_id projection; cursor Some; aggregation None; generation/view exact. Strict route1/legacy0. |
| P | Unified; `request_asc(phrase,3)` | total20; keys0,2,4; Some(Sphrase); exact projection; cursor Some; aggregation None. Strict0/legacy1. |
| U-T | Unified; `request_asc(range_n,3)` | total3; keys0,1,2; scores None; exact projection; cursor None; aggregation None. Strict0/legacy1. |
| K | Unified `select_keys(&term_common(),1000,...)` | `CompleteKeySelection::Complete` with exactly all40 sorted keys; no LimitExceeded. |
| B | Unified `search_with_batch` on common/TopK3, with a fresh `BatchExecutionMeter::new(1_000_000_000,1_000_000_000,1_000_000_000)` each attempt | Same response as U; strict0/legacy1 for batch. After return memory.current=0; all three work.used and memory.peak values equal, work>0. |
| T | `TypedSearcher::search` with range_n, doc_id Asc/missing Last, TopK3, after None, primary_time_field None | total3; keys0,1,2; exact keyword sort value per hit; cursor None; diagnostics (considered,skipped,examined,matching)=(1,0,40,3); exact metadata. |
| A | `TypedSearcher::aggregate` with range_n, empty group_fields, no time_bucket, metrics [Count], no frequency_top_k/primary_time_field | One group: key [0], components [], metrics [Count(3)], frequencies None; diagnostics (1,0,40,3); exact metadata. |

For every row, first C observations are (40,40,0), warm (0,0,0), forced (40,40,0). Native Some masks require the first intersection. No score-demand work is omitted just because a request is typed or selects keys.

Use literal scalar score oracles with the existing arithmetic order; do not call the production scorer for the expected value:

~~~rust
let term = (1.0_f64 + 0.5 / 40.5).ln() * 2.2 / 2.2;
let s40 = 0.0_f64 + term;
let phrase_term = (1.0_f64 + 20.5 / 20.5).ln() * 2.2 / 2.2;
let sphrase = (0.0_f64 + phrase_term) + phrase_term;
~~~

Common has N=df40, tf=dl=avgdl1. Each phrase term has N40/df20/tf1/dl2/avgdl2. Require exact score bits. Use the existing `c3_assert_full_response` for Unified responses, full typed response/aggregate equality, exact selected-key vectors, and lexical keys/score bits/metadata. Check all stated fields, not only totals.

After the 24 operations, create the existing two-segment PIT mutation recipe: documents0–5 and6–11. Execute exactly four more searches:

1. Old first common/TopK3: total12, keys0,1,2, generation Some(2)/view0.
2. Delete keys0,4,9; insert document500; commit/refresh. New first: total10, keys1,2,3, generation Some(3)/view0.
3. New repeat: full equality, C work zero.
4. Old repeat: full equality with old first, C work zero.

Associate new effective counts4+5+1 with physical segment identity; do not assume canonical segment order is insertion order. Old physical slots12, new13. Check exact doc_id projections, Some scores, cursor Some, aggregation None and response metadata. Common scores use `0.0 + ((1.0 + 0.5/(n+0.5)).ln()*2.2/2.2)` at literal n12/n10.

Q01 receipt: **28 operations = 22 searches + three selections + three aggregations**.

### 10.2 Q02 — resource payloads and recovery, exactly 15 searches

Reuse existing `Fixture::new(&[body_documents(12)])`, `request_asc(term_body(),10)`, default duplicate config, `q02_limits`, `q02_error` and `c3_assert_full_response`. Define these immutable rows:

| Label | Limits E/B/S | Required outcome |
| --- | --- | --- |
| X | 36 / 1536 / 30 | Success |
| E | 35 / 1536 / 30 | `ResourceLimit { limit:35, requested:36 }` |
| B | 36 / 1535 / 30 | `ResourceLimit { limit:1535, requested:1536 }` |
| S | 36 / 1536 / 29 | `ResourceLimit { limit:29, requested:30 }` |

Execute this exact schedule:

| Call | Mode/row | Expected result |
| ---: | --- | --- |
| 1 | Normal X | Healthy control, primes C+B. |
| 2 | Forced C-local E | Exact E error. |
| 3 | Normal X | Full recovery. |
| 4 | Warm normal E | Exact E error. |
| 5 | Normal X | Full recovery. |
| 6 | Forced C-local B | Exact B error. |
| 7 | Normal X | Full recovery. |
| 8 | Warm normal B | Exact B error. |
| 9 | Normal X | Full recovery. |
| 10 | Forced C-local S | Exact S error. |
| 11 | Normal X | Full recovery. |
| 12 | Warm normal S | Exact S error. |
| 13 | Normal X | Full recovery. |
| 14 | Forced C-local X | Full success. |
| 15 | Warm normal X | Full success. |

The control has total12, keys0–9, exact doc_id fields, Some scores, cursor Some, aggregation None, generation Some(1)/view0. Literal input totals: alpha tf30, body length51, N=df12, avgdl4.25. For i0–9, tf=1+i%4 and dl=tf+i%5. Compute each expected score from the frozen scalar BM25 expression using those inputs and preserve zero-plus-contribution and division order.

Reset B observations per call. Call1 has150 positional component reads. Each of the remaining14 calls has zero positional reads and exactly one B cache hit, including forced-C calls; these are the inherited B certified E/B/S/X semantics. A failure of this assertion must not be “fixed” by disabling B in the control.

C first is (12,12,0), ordinary warm attempts are zero, forced attempts are (12,12,0). Rejected queries do not invalidate already-complete C data. Exact recovery and all resource payloads remain fixed.

Receipt: one control + eight primary attempts (six errors/two successes) + six recoveries =15.

### 10.3 Q03 — every cancellation point, bounded measured P

Use one fresh `body_documents(40)` fixture, body term/TopK3, default limits, ExactSet threshold1, and existing `CancelAfter`.

1. Healthy normal NeverCancel control: total40, keys0,1,2, complete doc_id projection/metadata, Some scores, cursor Some, aggregation None. C=(40,40,0); B positional reads500/hits0; actual deferred BM25 calls3.
2. Healthy Force-C-local probe with cancel_at0: measure P; require `0<P<=4096`, full response equality, C=(40,40,0), B positions0/hit1.
3. Healthy warm probe with cancel_at0: require exactly P, full response equality, C zero, B positions0/hit1.
4. For every j in1..=P+1, execute forced C-local then warm normal using separate fresh cancellation objects. Compare exact poll counts. For j<=P both return precisely Cancelled; j=P+1 both return the complete control response. Warm C counts are zero throughout. B positional reads are zero in both modes; its hit can be0 or1 depending on the cancellation point.
5. Run forced and normal with an already-cancelled flag: both Cancelled, no C work, no B lookup/positions.
6. Healthy normal recovery: complete control response, C zero, B positions0/hit1, actual BM25 calls3.

Total: **`2P+8` searches**. Record P from execution; do not guess a literal poll count or omit any point. A changed forced/warm P is a defect, not permission to shorten the sweep.

Literal input totals are alpha tf100, body length180, N=df40, avgdl4.5. First three (tf,dl) are (1,1),(2,3),(3,5). Check control score bits against the same scalar BM25 arithmetic with these values; all later successful responses must be bit-identical.

No new cancellation call belongs in C. Complete pure live preparation may stay cached when a later existing poll cancels the request.

### 10.4 Q04 — validation, live corruption and typed pruning

Place Q04 in the snapshot verified-state test module to reuse real container and resealing support.

Use a new **two-field** test schema:

- `body`: Text/Single/`FieldOptions::indexed_stored()`, analyzer `standard`.
- `when`: Timestamp/Single/`FieldOptions::new(false,true,true)`.
- Schema primary time field `Some("when")`.

Do not reuse the old noncolumnar timestamp fixture. Build real insertion-layout docs a/b/c, each body `alpha`, timestamps `Timestamp::from_micros(1000/1001/1002)`.

Decode the pristine reader's actual time bounds. Assert known=true, presence=`PRESENCE_ALL` (3), live_count=present_count=3, min1000/max1002 and the actual `when` field ID. Put those actual bounds into SegmentMeta. Its descriptor must describe the actual bytes in that snapshot. The generic old helper sets bounds None and must not be used unchanged.

Bad-live bytes alter only LIVE_DOCS version1→2 and reseal the real container. Other metadata remain valid. Each bad-live row/regime uses a fresh snapshot.

Valid Unified request: body term alpha, TopK3, default sort/projection, no aggregation/cursor. The missing field literal is `missing`. Typed request: half-open TimeRange when [2000,2001), default sort, TopK3, after None, primary_time_field None. Use existing `TypedSearcher::with_pruning_disabled(false/true)`.

| Row | Request/state | Exact result |
| --- | --- | --- |
| P1 | Bad-live + Unified term on missing field | `SearchError::Query(QueryError::InvalidQuery(UnknownField { field:"missing" }))` |
| P2 | Bad-live + valid Unified, already cancelled | `SearchError::Cancelled` |
| P3 | Bad-live + valid healthy Unified | `SearchError::Index(IndexError::Segment(Corrupt { context:"live docs version", detail:"unsupported 2" }))` |
| P4 | Bad-live + typed range, pruning on | Empty success; total0/cursor None/exact generation-view; diagnostics (1,1,0,0); verification_count0. |
| P5 | Bad-live + same typed range, pruning off | Exact nested live-version error from P3. |
| P6 | Pristine C-warm + missing field | Exact P1 error. |
| P7 | Pristine C-warm + valid Unified, already cancelled | Cancelled. |

Execute normal and Force-C-local for all seven rows: **14 attempts, 12 typed errors and two empty successes**. Every measured D/I/S tuple is zero because rejection/pruning precedes the bit loop. For P6/P7 prepare the pristine C state directly before resetting observations; these explicit setup preparations are not searches.

This tests request validation, cancellation, semantic live corruption and time-pruning precedence. It does not claim new dynamic multi-fault tests for column/JSON/geo ordering: preserve their existing statement order and run the required inherited regressions.

## 11. Real filesystem and RustFS acceptance

These new bodies are feature acceptance through real storage/lifecycle paths. Existing B tests remain regression evidence and cannot substitute for C's new membership scenarios. Unit counters prove C's structural work; no diagnostic public API is added for integration tests.

### 11.1 I01 — real FsDirectory, nine-doc mutations and held PIT

Append `perf07c_i01_real_fs_effective_live_masks_and_pit` to existing `tests/perf06_c2_physical.rs`, outside B markers. Reuse actual `reopen_scoring_corpus("perf07c-i01",9,4)`, scoring schema/document helpers, sort/projection and frozen scalar oracle. It opens real FsDirectory, uses the actual writer and reopens the actual index.

Initial keys s0000..s0008 span physical segments4+5. Freeze these input arrays:

~~~text
tf(alpha) = [1,2,3,4,1,2,3,4,1]
dl        = [1,3,5,7,5,2,4,6,4]
N = 9; df(alpha) = 9; total_length = 37
~~~

Create an actual PIT handle with `let old_pit = index.pin().expect("old PIT");` and use `let old = Arc::clone(old_pit.snapshot());` for all old-view queries. Keep the handle through phase8. Through the real writer delete s0001/s0004/s0007; upsert s0003 with body exactly `"beta beta"`; insert `scoring_document(9)`, whose body is exactly `"alpha alpha gamma gamma gamma gamma"`. Commit and refresh.

New logical keys are **s0000,s0002,s0003,s0005,s0006,s0008,s0009**. N7, df(alpha)6, df(beta)1, total_length24. Old physical segment effective counts become2 and3; the new segment contributes2. Associate by physical identity, not incidental segment order.

Each phase performs a complete alpha term/body cursor walk, doc_id Asc/missing Last, TopK3, projection doc_id/body; then one beta term page with the same settings:

- Old alpha: three pages of three, total9, keys0–8. Old beta: empty, total0, no cursor.
- New/compacted alpha: two pages of three, total6, keys0,2,5,6,8,9. Beta: only s0003, total1, no cursor.

Every hit must check literal key, the entire ordered doc_id/body projection and exact scalar score bits. Old alpha inputs are the arrays above with df9/N9/total37. New alpha uses those arrays for surviving old documents and (tf,dl)=(2,6) for s0009, df6/N7/total24. New beta s0003 uses (tf,dl,df,N,total)=(2,2,1,7,24). Do not derive expected lengths/counts from prepared metadata.

Every response checks total, actual generation/view, aggregation None, cursor presence and binding, cursor last key/sort/score, and no duplicate/missing key across its walk. Exact projection strings for unchanged documents come from the frozen input `scoring_body` formula, not readback.

| Phase | Required action | Successful requests | Per-hit checks |
| --- | --- | ---: | ---: |
| 1 | Old first | 4 | 9 |
| 2 | Old repeat, fully equal to phase1 | 4 | 9 |
| 3 | New first after real mutations | 3 | 7 |
| 4 | New repeat, fully equal to phase3 | 3 | 7 |
| 5 | Held old after mutation, equal to phase1 | 4 | 9 |
| 6 | Real compact/commit, cold Fs reopen, first; exactly one physical segment | 3 | 7 |
| 7 | Compacted repeat, fully equal to phase6 | 3 | 7 |
| 8 | Held old after compaction, equal to phase1 | 4 | 9 |

Compacted logical results and score bits equal phase3, with their actual new generation/view/binding rather than whole-response identity across generations.

Also use the old alpha first-page cursor against the new snapshot and require exact `SearchError::Query(QueryError::InvalidQuery(CursorPitMismatch))`. No partial response.

Receipt: **eight phases, 28 successful requests, one stale-cursor rejection =29 attempts, 64 per-hit checks**. Print this named summary only after every assertion succeeds.

### 11.2 RF01 — real pinned RustFS with the same lifecycle

Append one ignored body `perf07c_rf01_real_rustfs_effective_live_pit_mutations` to existing `tests/pr15g_b_rustfs.rs` outside B markers. Keep the target's s3 feature gate and ignore reason. Existing hosted CI already runs the complete target; no workflow edit is needed.

Reuse its actual schema, `document`, registry, request/search helpers and `perf07b_oracle` unchanged. Create one task-unique remote prefix `perf07c/rf01-<pid>-<run_id>` and separate task-owned local workspace paths for initial writing, old cold reopen, new cold reopen and compacted cold reopen. Use the same remote prefix for all phases. Do not reuse another test's prefix/workspace or remove a workspace still owned by the held old view.

Initial real commit g1:

| Key | Title | n | tag | tf(alpha) | tf(beta) | dl |
| --- | --- | ---: | --- | ---: | ---: | ---: |
| a | alpha | 1 | t1 | 1 | 0 | 1 |
| b | alpha alpha | 2 | t2 | 2 | 0 | 2 |
| c | beta | 3 | t3 | 0 | 1 | 1 |

Cold reopen from an initially empty disposable local workspace; generation Some(1), document_count3. Create an actual `old_pit = reopened.pin().expect("old PIT")` and take `Arc::clone(old_pit.snapshot())` as the old query view. Keep that PitHandle through phase8; do not substitute an unpinned Arc for the PIT claim.

Each phase uses title alpha sorted n Asc/missing Last, TopK1, full ordered title/n/tag projection, followed by title beta sorted the same way with TopK3.

Old alpha page1=a, page2=b, total2; beta=c, total1. Expected score inputs:

- a: `oracle(1,1,2,3,4)`.
- b: `oracle(2,2,2,3,4)`.
- c on beta: `oracle(1,1,1,3,4)`.

Through the real remote writer upsert a to title `"beta beta"`/n1/tagt1, delete b, insert d title `"alpha alpha alpha"`/n4/tagt4, then commit g2. Use a separate empty workspace to cold-open g2; do not accidentally query the old opener's snapshot.

New logical keys a,c,d; N3/total_length6; df(alpha)1/df(beta)2:

- Alpha: d only, total1, `oracle(3,3,1,3,6)`.
- Beta: a then c, total2; a score `oracle(2,2,2,3,6)`, c `oracle(1,1,2,3,6)`.

Check complete ordered title/n/tag projections literally, score presence and bits, total, actual generation/view, aggregation None and every cursor field/binding. Only old alpha page1 has a continuation cursor.

| Phase | Action | Successful requests | Per-hit checks |
| --- | --- | ---: | ---: |
| 1 | Old cold-open first | 3 | 3 |
| 2 | Old repeat, full equality | 3 | 3 |
| 3 | New cold-open first | 2 | 3 |
| 4 | New repeat, full equality | 2 | 3 |
| 5 | Held old after mutation | 3 | 3 |
| 6 | Actual writer.compact(), async commit, separate cold reopen; one physical segment | 2 | 3 |
| 7 | Compacted repeat | 2 | 3 |
| 8 | Held old after compaction | 3 | 3 |

For phase pairs1→2,3→4,6→7, record provider `requests()` after the first phase and require the same value after the repeat. Assert exactly three such comparisons and report the actual numbers; do not guess an absolute request total or compare across writes/reopens.

Use the old alpha page1 cursor on g2 and require exact CursorPitMismatch. Keep old results fully equal to their originals after both mutations and compaction. Compare new/compacted logical rows and score bits while checking each view's own metadata.

Receipt: **eight phases, 20 successful requests, one stale-cursor rejection =21 attempts, 24 per-hit checks, three provider-repeat comparisons**. Print a named RF01 completion line only after all are verified.

Drop owners/pins before removing only exact task-owned local paths. Do not broadly delete remote objects or another test's data.

### 11.3 Real-service topology and bounded setup

Use the existing pinned image:

~~~text
rustfs/rustfs@sha256:1803faef57627e2d9c2e7d89d655d712ddded5389040054987163043fecb6a3c
~~~

Select existing Podman first, otherwise existing Docker. A normal user-permitted installation of the missing runtime is allowed; changing project pins, disabling host protections, or stopping an unrelated service is not. If setup remains unavailable, apply DEFER AND CONTINUE to real-service acceptance and finish independent work.

Use these task variables; never overwrite HOME, home, or CODEX_HOME:

~~~sh
PERF07C_SERVICE_ID="$(date -u +%s)-$$"
PERF07C_CONTAINER="quervant-perf07c-$PERF07C_SERVICE_ID"
PERF07C_BUCKET="quervant-perf07c-$PERF07C_SERVICE_ID"

if command -v podman >/dev/null 2>&1; then
    PERF07C_RUNTIME=podman
elif command -v docker >/dev/null 2>&1; then
    PERF07C_RUNTIME=docker
else
    printf '%s\n' 'BLOCKED: no prescribed runtime'
fi
~~~

If runtime selection is blocked, do not run dependent service blocks. Otherwise check port ownership before launch:

~~~sh
python3 - <<'PY'
import socket
with socket.socket() as listener:
    listener.bind(("127.0.0.1", 19007))
PY
~~~

Require exit0, then launch with its normal image entrypoint, no extra application command or host data mount:

~~~sh
"$PERF07C_RUNTIME" run --detach \
  --name "$PERF07C_CONTAINER" \
  --publish 127.0.0.1:19007:9000 \
  --env RUSTFS_ACCESS_KEY=quervanttest \
  --env RUSTFS_SECRET_KEY=quervantsecret \
  rustfs/rustfs@sha256:1803faef57627e2d9c2e7d89d655d712ddded5389040054987163043fecb6a3c
~~~

Save launch stdout/stderr and container inspection with actual digest. Probe `http://127.0.0.1:19007/health` with `curl --fail --silent --show-error --max-time 2` at most30 times, two seconds between attempts, ending at first success. Yield long-running setup/polls so progress remains visible. Record attempts. No unbounded retries, alternate unpinned image, substitute fake, or automatic alternate port.

For the two real target commands in section 13, pass through an `env` prefix:

~~~text
QUERVANT_RUSTFS_ENDPOINT=http://127.0.0.1:19007
QUERVANT_RUSTFS_REGION=us-east-1
QUERVANT_RUSTFS_BUCKET=<the actual PERF07C_BUCKET variable value>
QUERVANT_RUSTFS_ACCESS_KEY=quervanttest
QUERVANT_RUSTFS_SECRET_KEY=quervantsecret
~~~

The angle-bracket notation above denotes the exact task variable already assigned, not an unresolved design choice. The test harness creates the unique bucket. Do not export service variables into unrelated QA.

Record service identity, runtime version, health, prefix/workspaces, test command and named bodies. After service tests, remove only the owned container by the exact recorded name. Do not reuse a name if its ownership cannot be established.

## 12. Ordered execution instructions

These steps are work stages, not permission gates. Proceed continuously under the decision matrix.

### 12.1 Inspect and establish the baseline

1. Read current instructions, this plan, the guide, testing documentation and the pinned source. Fetch origin/main and record BASE_C commit/tree. Apply D01/D02 for drift; do not silently rebase the design.
2. Record current branch, tracked status and untracked paths. Preserve foreign edits and untracked files. Prefer a new task-owned worktree and branch from the accepted BASE_C. Never reset/clean another checkout.
3. Record Git, Python, Rust1.98.1, Rust1.85.0, rustfmt/clippy, cargo-llvm-cov, container runtime and GNU timeout versions. Install missing prescribed tools normally when authorized by the environment; do not change project pins.
4. Copy this plan into its repository artifact path. Create a task evidence directory below ignored `target/` and reuse the existing B command recorder **without editing historical files**.
5. Capture fresh lib/physical/RustFS named inventories. Run baseline B library and physical B tests once. Existing authentic exact-tree receipts may supply baseline evidence only if complete raw bytes, command, environment and source identity match; final C evidence must be new.
6. Complete the C-I01–C-I14 worksheet, including concrete counterexamples and source/test mappings. Classify contradictions before coding; independent safe work continues if one item blocks.

Fixed workspace/evidence setup, from the task worktree root:

~~~sh
PERF07C_ROOT="$(git rev-parse --show-toplevel)"
mkdir -p "$PERF07C_ROOT/target"
PERF07C_EVIDENCE="$(mktemp -d "$PERF07C_ROOT/target/perf07c-evidence-XXXXXXXX")"
cp docs/pr-artifacts/perf-07-b/evidence/record_command.py \
   "$PERF07C_EVIDENCE/record_command.py"

record_c() {
    PERF07C_LABEL="$1"
    shift
    python3 "$PERF07C_EVIDENCE/record_command.py" \
      --root "$PERF07C_ROOT" \
      --out "$PERF07C_EVIDENCE/commands" \
      --label "$PERF07C_LABEL" -- "$@"
}
~~~

The existing recorder rejects dirty tracked source and unexpected untracked non-doc inputs. Resolve this through isolated worktree/source commits, not by weakening the recorder. An existing foreign file remains untouched in its original checkout. Use unique labels; never overwrite receipts.

Baseline commands:

~~~sh
record_c base-inv-lib cargo +1.98.1 test -p quervant-core --lib -- --list
record_c base-inv-fs cargo +1.98.1 test -p quervant-core --test perf06_c2_physical -- --list
record_c base-inv-rf cargo +1.98.1 test -p quervant-core --all-features --test pr15g_b_rustfs -- --list
record_c base-b-lib cargo +1.98.1 test -p quervant-core --lib perf07b_ -- --nocapture --test-threads=1
record_c base-b-fs cargo +1.98.1 test -p quervant-core --test perf06_c2_physical perf07b_ -- --nocapture --test-threads=1
~~~

Do not run a whole extra workspace/coverage matrix merely to obtain a baseline.

### 12.2 Establish RED before the optimization

Add only observations, fixture/bridge and R01. Keep production behavior unchanged apart from cfg(test) observers. Commit a clean RED_C. Record:

~~~sh
record_c c-red-r01 cargo +1.98.1 test -p quervant-core --lib \
  index::snapshot::verified_state_cache::perf07c_r01_warm_effective_preparation_elides_slot_work \
  -- --exact --nocapture --test-threads=1
~~~

This command is expected to return the actual test failure exit101. Preserve it and verify the precise warm (9,9,0) assertion. Do not let a shell's automatic failure exit skip classification of this intentionally failing receipt. Then continue automatically.

### 12.3 Implement the owner and cache layer

Implement sections 5–6 in this order:

1. Private types, constructor, accessors, common candidate builder/finalizer, state machine and cfg(test) seams.
2. Physical decoder extraction with unchanged validation order; physical cache field/accessor.
3. Snapshot slot cache and guard-bound accessor; no-mask/zip behavior; cfg(test) old accessor.
4. Adapt the R01 bridge only, retain its marked test bytes.
5. Add R02–R09 and the exact private test constructor. Run the focused owner tests during development.

Do not add score demand, global sharing, new admission limits, eviction or an Arc exception. If compilation exposes an unexpected ownership need, apply the matrix instead of cloning retained vectors.

### 12.4 Integrate all query consumers

Implement section 7 at exactly four acquisitions and two helper signatures. Replace only the initial stats recount and scalar all-live predicate. Add the four test compatibility imports. Preserve existing B marked bodies and all old expected values.

Add R10 and Q01–Q04 with their complete literal matrices and operation accounting. New prepared tests must bypass the old-test adapter where specified. Run the serial C suite, then inherited B/C2/C3 regressions as development checks.

### 12.5 Add and run the real boundaries

Append I01/RF01 with fixed fixtures, phase schedules, projections, score bits and counts. Use the genuine writer/reopen/mutation/compaction paths. Provision the pinned service under section 11.3. Run the full physical target and both real-service targets; do not substitute a mock or default ignored run.

If service access blocks, record the exact setup failure and finish independent implementation, tests, local QA and documentation. Service acceptance remains open.

### 12.6 Freeze final source and execute acceptance

Format the completed patch, inspect the scope, preserve protected witnesses, and commit a clean **TESTED_C**. Record its tree and the blob IDs of all ten allowed source/test files plus manifests, lockfiles, toolchains and CI files.

On this immutable revision run every required treatment command in section 13, plus the explicitly separate injected-source R08 controls. Development receipts do not replace final-source receipts. If a source/test/build input changes, create a new TESTED_C, supersede old evidence and rerun the applicable feature acceptance plus all mandatory local QA and coverage.

### 12.7 Finish documentation, deliver and observe CI

Complete the report, archive evidence losslessly and make documentation/evidence-only commits. The final delivered head is **H_C**. Require TESTED_C..H_C to change only the allowed docs/evidence paths, with all tested source/build blobs identical.

Push the task branch and create/update one draft PR targeting main. Use the provided PR description structure, preserve draft status, and record remote head=H_C. Do not merge or mark ready.

Observe hosted CI at that head using section 14. Update the PR body with actual outcomes and links. Create the terminal receipt **after** H_C and CI observations are fixed. Keep terminal/CI receipt additions outside tracked source so recording those observations does not start an endless docs-head/CI cycle. Do not make another commit solely to turn a pending status into prose.

## 13. Exact validation command matrix

Use the recorder with unique labels from clean TESTED_C for treatment. The explicitly injected R08 controls instead use their own clean disposable commits and recorder `--root` paths. Run Cargo invocations serially when sharing a target directory or instrumentation outputs. Do not run coverage jobs concurrently.

Every selected filter must select a nonzero expected name set. Report actual passed/failed/ignored counts and completed inner row/operation counts. A changed total is not automatically a failure if a named additive inventory proves the precise authorized delta; an unexplained change is a stop condition.

### 13.1 Final named inventories

Repeat the three baseline inventory commands on TESTED_C with `final-inv-*` labels. Extract test names from libtest list output, compare sets, and require:

- Exactly the fourteen new R/Q library names, once each, with no removed/renamed inherited test.
- One new physical I01 and one new ignored RustFS RF01.
- Expected totals1268/17/4 when baseline1254/16/3 was confirmed.
- Inherited twenty `perf07b_` library tests unchanged.
- Exact `segment::tests::` module-prefix set unchanged. The historical broad substring filter selects85, including two storage-segment collisions, while the exact prefix contains83; report both honestly.

### 13.2 Focused correctness and inherited regression runs

| Label | Exact command |
| --- | --- |
| c-focused-01 | `cargo +1.98.1 test -p quervant-core --lib perf07c_ -- --nocapture --test-threads=1` |
| c-focused-02 | `cargo +1.98.1 test -p quervant-core --lib perf07c_ -- --nocapture --test-threads=8` |
| c-focused-03 | `cargo +1.98.1 test -p quervant-core --lib index::snapshot::verified_state_cache:: -- --test-threads=8` |
| c-focused-04 | `cargo +1.98.1 test -p quervant-core --lib search::score::tests::b2_ -- --test-threads=8` |
| c-focused-05 | `cargo +1.98.1 test -p quervant-core --lib perf07b_ -- --nocapture --test-threads=8` |
| c-focused-06 | `cargo +1.98.1 test -p quervant-core --lib perf07a_ -- --test-threads=8` |
| c-focused-07 | `cargo +1.98.1 test -p quervant-core --lib segment::tests:: -- --test-threads=8` |
| c-focused-08 | `cargo +1.98.1 test -p quervant-core --lib segment::reader:: -- --test-threads=8` |
| c-focused-09 | `cargo +1.98.1 test -p quervant-core --lib c2_ -- --test-threads=8` |
| c-focused-10 | `cargo +1.98.1 test -p quervant-core --lib c3_ -- --test-threads=8` |
| c-focused-11 | `cargo +1.98.1 test -p quervant-core --test perf06_c2_physical -- --nocapture --test-threads=1` |

Additionally execute the compiled R07 test binary alone under the same30-second external timeout pattern used by R08 controls, after compiling separately. It must select one/pass one with exit0. This is a deadlock bound, not a performance measurement.

For control builds use exactly `cargo +1.98.1 test --locked -p quervant-core --lib --no-run --message-format=json`, keeping complete stdout JSON separate from stderr. The source contains a reusable parser/runner at `docs/pr-artifacts/perf-07-b/evidence/f1/run_r12_blocking_control.py`. A C-owned copy may change only its test-name constant, expected case diagnostic strings and the required success/failure expectation for the stated C cases. Do not edit the historical runner.

For R08's runner set the test constant to `index::snapshot::verified_state_cache::perf07c_r08_contention_and_poison_fallbacks`. Case1 requires the exact `PERF07C R08 physical-empty-held: worker did not finish while the cache lock was held: Timeout` string; case2 requires the same string with `physical-ready-held`. Preserve the existing parser's unique-executable rule and binary exit101/one-selected/one-failed checks. A separate C-owned copy for R07 sets its test constant to `index::snapshot::verified_state_cache::perf07c_r07_concurrent_first_preparation` and requires exit0, one selected and one passed. The external30-second timeout remains unchanged.

#### Split-output build workflow

Create this exact C-owned `capture_stdout_stderr.py` below the task evidence directory. It is a small byte-capture wrapper, not a replacement for the existing immutable-source recorder:

~~~python
import json
from pathlib import Path
import subprocess
import sys

if len(sys.argv) < 5 or sys.argv[3] != "--":
    raise SystemExit("usage: capture_stdout_stderr.py OUT ERR -- COMMAND ...")
stdout_path = Path(sys.argv[1]).resolve()
stderr_path = Path(sys.argv[2]).resolve()
if stdout_path == stderr_path:
    raise SystemExit("stdout and stderr destinations must differ")
stdout_path.parent.mkdir(parents=True, exist_ok=True)
stderr_path.parent.mkdir(parents=True, exist_ok=True)
argv = sys.argv[4:]
with stdout_path.open("xb") as out, stderr_path.open("xb") as err:
    result = subprocess.run(argv, stdout=out, stderr=err, check=False)
print(json.dumps({
    "argv": argv,
    "returncode": result.returncode,
    "stdout": str(stdout_path),
    "stderr": str(stderr_path),
}))
raise SystemExit(result.returncode if result.returncode >= 0 else 128 - result.returncode)
~~~

For each injected control, set `PERF07C_CONTROL_ROOT` to its actual clean detached worktree, `PERF07C_CONTROL_DIR` to its own evidence subdirectory, and `PERF07C_CONTROL_LABEL` to `empty` or `ready`. Use the recorder with that control root, not the ordinary `record_c` helper that fixes the treatment root:

~~~sh
python3 "$PERF07C_EVIDENCE/record_command.py" \
  --root "$PERF07C_CONTROL_ROOT" \
  --out "$PERF07C_EVIDENCE/commands" \
  --label "c-control-build-$PERF07C_CONTROL_LABEL" -- \
  python3 "$PERF07C_EVIDENCE/capture_stdout_stderr.py" \
    "$PERF07C_CONTROL_DIR/build.json" \
    "$PERF07C_CONTROL_DIR/build.stderr" -- \
  env CARGO_TARGET_DIR="$PERF07C_CONTROL_DIR/target" \
  cargo +1.98.1 test --locked -p quervant-core --lib \
    --no-run --message-format=json
~~~

Require build exit0. Feed only `build.json` to the runner; never feed the recorder's merged outer `.raw` file to a JSON parser. Run the C-owned runner under the same recorder `--root` control setting and capture its receipt plus the separate binary log. Archive the complete JSON, stderr, control patch, control parent/commit/tree and raw runner log before removing a disposable worktree/target.

For R07 use the same wrapper against clean TESTED_C, with its own output paths, no injected patch and the treatment target/root. A build timeout is not the test timeout: only the already-compiled binary receives the prescribed30-second bound.

### 13.3 Real RustFS commands, same final source

Run serially through the recorder with the five specified `env` assignments:

~~~sh
cargo +1.98.1 test -p quervant-core --all-features \
  --test pr15g_b_rustfs -- --ignored --nocapture --test-threads=1

cargo +1.98.1 test -p quervant-core --all-features \
  --test perf06_b1_rustfs -- --ignored --nocapture --test-threads=1
~~~

Require all four pr15g_b bodies to actually pass, including the new named RF01, plus the inherited perf06_b1 real boundary. Preserve named-body lines and nonignored successful target summaries. The old B RF01 still runs unchanged.

### 13.4 Mandatory local QA — seventeen commands

These are additional final acceptance requirements, not alternatives to feature tests or real-service proof.

| ID | Exact command | Acceptance |
| --- | --- | --- |
| QA01 | `cargo +1.98.1 fmt --all -- --check` | Exit0; no source delta. |
| QA02 | `cargo +1.85.0 fmt --all -- --check` | Exit0. |
| QA03 | `cargo +1.98.1 clippy --workspace --all-targets -- -D warnings` | Exit0; no lint suppression. |
| QA04 | `cargo +1.98.1 clippy --workspace --all-targets --all-features -- -D warnings` | Exit0. |
| QA05 | `cargo +1.85.0 clippy --workspace --all-targets -- -D warnings` | Exit0. |
| QA06 | `cargo +1.85.0 clippy --workspace --all-targets --all-features -- -D warnings` | Exit0. |
| QA07 | `cargo +1.98.1 test --workspace --all-targets` | All required tests pass; actual target counts. |
| QA08 | `cargo +1.98.1 test --workspace --all-targets --all-features` | Same; ignored service bodies are not real execution. |
| QA09 | `cargo +1.85.0 test --workspace --all-targets` | Same on MSRV. |
| QA10 | `cargo +1.85.0 test --workspace --all-targets --all-features` | Same on MSRV. |
| QA11 | `cargo +1.98.1 llvm-cov --workspace --all-targets --fail-under-lines 85` | Measured applicable production Rust lines >=85%. |
| QA12 | `cargo +1.98.1 llvm-cov --workspace --all-targets --all-features --fail-under-lines 85` | Separately measured >=85%. |
| QA13 | `cargo +1.98.1 doc --workspace --no-deps` | Exit0. |
| QA14 | `cargo +1.98.1 doc --workspace --all-features --no-deps` | Exit0. |
| QA15 | `cargo +1.98.1 bench --workspace --no-run` | Compile only; no timing acquisition. |
| QA16 | `cargo +1.98.1 test --locked --manifest-path benchmarks/pr15d/adapters/quervant/Cargo.toml` | Existing adapter contracts pass. |
| QA17 | `bash benchmarks/scripts/test-scripts.sh` | Existing script suite passes; actual summary. |

Inspect uncovered new branches, not only aggregate coverage. Correct implementation or extend assertions only when the required behavior is already prescribed by a fixed row. A new semantic case or changed test-body inventory requires the D19/D30 amendment process; do not design another acceptance contract. Never lower85%, add exclusions, skip production crates, or inflate coverage with assertion-free calls.

### 13.5 Source and witness checks

Require these source-level proofs in addition to tests:

1. Exactly four production calls to the new snapshot accessor; no production call to the cfg(test) legacy accessor.
2. No live preparation moved into open/commit/refresh or ahead of typed pruning/validation.
3. No retained-path Vec clone, recount, unmetered bool retention, extra Arc payload, production test switch or new wait.
4. The post-initial-count body of stats and the specified work/cancellation replay retain their semantics and exact error strings.
5. All four old B marked regions are byte-identical to BASE_C; the earlier B R01 source is unchanged.
6. R01's marked test body is byte-identical RED_C→TESTED_C→H_C. The only bridge adaptation is the specified accessor replacement.
7. Only allowed source/test paths changed; manifests, lockfiles, workflow, formats, benchmarks and historical evidence are unchanged.
8. TESTED_C..H_C is docs/evidence only, with the ten tested source/test blobs identical. Scope checks must include untracked task files, not only Git's tracked diff.

Use Git and standard Python `hashlib` for manifests. Do not implement a digest algorithm, normalize bytes before comparing frozen witnesses, or silently omit an unfavourable diff.

## 14. Evidence, documentation, CI and delivery

### 14.1 Durable execution artifacts

Create these new artifacts under `docs/pr-artifacts/perf-07-c/`:

- This complete plan.
- `PERF07C_EXECUTION_REPORT.md`.
- `evidence/manifest.json` with artifact paths, byte lengths, standard SHA-256 hashes and source links.
- The exact C-owned command recorder copy, inventories, worksheet, decision register, test/witness isolation results and command receipts.
- Lossless raw logs, including RED and control failures. Plain UTF-8 is preferred; when line-ending/whitespace protection requires Base64, use one clearly labelled `.raw.b64` representation and record decoded byte length/hash. Decode and compare before accepting the archive.
- Control compiler JSON, stderr, injected patch, actual runner command/status and expected diagnostic checks.
- Real-service setup/health/container identity and local named-body receipts.

Do not edit or re-encode prior A/B evidence. Do not store just a log hash when the raw log is required. Do not commit generated target binaries, coverage build trees, service credentials from a real account, or environment dumps. The specified local test credentials are fixture configuration.

Each command receipt must preserve argv, working directory, immutable source commit/tree, tracked status before/after, start/end, actual executed flag, command return code, wrapper return code, raw-byte hash/length and actual summary. Preserve failed and superseded attempts; explain their disposition.

The report must include measured M/P/E charges, allocator capacities, all C state transitions, complete test-name deltas, R/Q inner inventories, the Q03 P value, I01/RF01 totals and actual provider-repeat pairs. Distinguish required evidence from authoring reasoning.

### 14.2 Documentation edits

In `VERIFIED_SEGMENT_READER_REUSE.md` add a dated C amendment that distinguishes the unchanged public per-reader Rc cache from new private retained physical data and snapshot-owned effective data. Reconcile the older statement that physical live bytes are retained only in encoded form. Document borrowed lifetimes, eligibility, nonblocking state machine, sticky decline, lazy errors, exact charge and snapshot-control-header exclusion. Do not extend VSR-G2-04a's Arc exception or change earlier historical acceptance claims.

In `TESTING.md` add the new test filter, exact real-service body/target, fault/RED controls, and the scope of structural counters. State that C adds no speedup claim.

In the roadmap add one dated C status/evidence subsection linked to the report. Clarify A/B are merged and C is this work; preserve original planning text as historical context. Mark C's actual implementation/local/CI/review disposition. Do not mark an unverified gate DONE or alter D–I scope.

### 14.3 Hosted CI and source attribution

After pushing H_C, find the `pull_request` run for this PR/head. Verify repository, event, head SHA, base SHA, run/attempt, job IDs and conclusions. Required jobs remain:

- `rust`.
- `msrv`.
- `python-benchmark-framework`.
- `benchmark-adapter-contract`.
- `rustfs`.

Record the actual checkout revision. GitHub may execute a synthetic PR merge commit; identify its parents and compare applicable source/build blobs to the locally tested source instead of calling it the branch head. If unexpected base changes alter tested production inputs, stop acceptance and apply D02/D21.

Use at most20 status observations,30 seconds apart through yielding waits. After the bound, pending or inaccessible evidence is DEFER AND CONTINUE; preserve actual state and finish delivery/reporting. Do not silently rerun/cancel workflows, change triggers or create another head just to obtain a convenient green run.

Retrieve the RustFS job log and require the exact named `perf07c_rf01_real_rustfs_effective_live_pit_mutations ... ok` line plus the complete target's successful non-skipped summary. Require the unchanged B RF01 body as part of that target too. A green job whose named body log cannot be retrieved leaves named-body evidence unverified. Local real-service acceptance and hosted evidence are separate.

Do not add branch-specific push triggers: current pull_request plus push-to-main is intentional and avoids duplicate full suites.

### 14.4 Terminal receipt and final report

Write `PERF07C_TERMINAL_RECEIPT.md` in the task evidence directory after H_C is fixed. Include:

- BASE_C/RED_C/TESTED_C/H_C commits and trees.
- Tested source-blob equality through H_C.
- Local gate statuses and every failed/blocked command.
- CI identity, actual checkout, job status and named-body evidence.
- PR URL, open/draft/unmerged state, and remote head equality.
- Applied matrix decisions and unresolved dependencies.
- Container cleanup result and foreign-file preservation.
- Artifact manifest identity/hash. Write the terminal receipt's own hash only to a sibling `.sha256` file and the final handoff after the receipt bytes are complete; never try to embed a file's hash inside itself. Likewise, the manifest must not include its own hash as one of its entries.

Keep terminal CI observations available alongside the final report without changing H_C solely to record them. The PR body links the committed report and actual CI run/jobs; the terminal receipt can be supplied as the final downloadable handoff. Report delivery and acceptance separately.

## 15. Preauthorized decisions and exception-handling matrix

Evaluate the observed trigger before acting. If several rows apply, use the most restrictive. AUTO-RESOLVE authorizes only the listed action after verifying its preconditions. DEFER AND CONTINUE leaves an explicit open gate and permits independent safe work. HARD STOP stops the affected work; it stops the whole PR only when isolation is not possible.

For every applied row, record ID, source/observation, action, evidence and affected gate in the decision register. A new condition outside this matrix is **D30: stop affected work; do not improvise**.

| ID | Observable trigger | Class | Authorized action | Prohibited action | Evidence | Affected gate / escalation |
| --- | --- | --- | --- | --- | --- | --- |
| D01 | Fresh origin/main equals the pinned starting commit; source and instructions agree | AUTO-RESOLVE | Set BASE_C and continue through all stages. | Ask for another routine go-ahead. | Commit/tree and clean worktree record. | Baseline; none. |
| D02 | At initial BASE_C establishment, main/guide/architecture/relevant source differs from this pinned design | HARD STOP | Preserve exact diff; stop dependent implementation pending plan amendment; continue read-only diagnosis. After baseline is fixed, CI checkout attribution uses D21 instead. | Assume compatibility, silently rebase the design, or implement stale instructions. | Paths/symbols and source diff. | Source/design; plan author. |
| D03 | Original checkout contains foreign edits/untracked files | AUTO-RESOLVE | Create a clean task-owned worktree from accepted BASE_C; leave originals untouched. | Reset, clean, stage or delete foreign files. | Status before/after and worktree identity. | Source isolation; none. |
| D04 | Owned C branch/worktree already has partial work | AUTO-RESOLVE only if identity is proven | Validate existing plan/source/witnesses/receipts; resume at the first unverified prescribed step. Use a timestamp-suffixed task branch for an unrelated name collision. | Overwrite another branch or count dirty/different-source receipts. | Ownership, diffs, source-linked receipts. | Execution continuity; maintainer if ownership unclear. |
| D05 | Required tool/runtime/component is missing | DEFER AND CONTINUE | Attempt normal installation of prescribed version; record failure and finish independent tasks. | Change toolchain/dependency pins, unsafe host changes, waive checks. | Version/setup output. | Dependent checks; environment owner. |
| D06 | Verified owner has no access budget, including metadata cap0 | AUTO-RESOLVE | Use fused Local preparation, leave C cells Empty. | Retain effective data without eligible owner or mark Declined. | R04 B0/state/counters. | Implementation/correctness; none. |
| D07 | Known optional reserve/allocation/top-up/finalization refusal | AUTO-RESOLVE | Follow exact section 6 sequence; complete Local result or one ordinary typed allocation failure. | Retry loops, uncharged retention, swallowed corruption. | R04/R09 state, charges and attempt counts. | Correctness; none. |
| D08 | Empty initializer held/poisoned or immutable Ready initializer later poisoned | AUTO-RESOLVE | Apply exact Ready-first/nonblocking table. | Blocking lock, poison recovery publication, new query error. | R08 and controls. | Correctness; none. |
| D09 | Genuine LIVE_DOCS/container corruption, invalid guard or index | AUTO-RESOLVE | Preserve the specified typed error and timing; publish no invalid C data. | Treat corruption as cache miss success or bypass binding when warm. | R03/R06/Q04 exact fields. | Correctness; none. |
| D10 | Publication invariant reached, Send/Sync fails, borrowed ownership cannot compile under specified signatures | HARD STOP | Identify exact source/type/lifetime and stop that design change. | New Arc exception, unsafe impl, cloned retained Vec, alternate state machine. | Compiler/error and smallest counterexample. | Design; plan author. |
| D11 | Declared mask length and physical bytes disagree in an internal fixture | AUTO-RESOLVE | Preserve old zip length and later stats length/cancellation check. | Add eager normalization/rejection or change snapshot count semantics. | Literal fixture and precedence result. | Compatibility; none. |
| D12 | Mechanical import/privacy/type-annotation/constructor spelling issue within stated APIs | AUTO-RESOLVE | Correct syntax/qualification/independent lifetimes only; keep representation, call order and outputs fixed. | Public API change, new allocation, new algorithm, altered fixture values. | Narrow diff and compiling prescribed test. | Implementation; plan author if not mechanical. |
| D13 | Test setup accidentally differs from an explicit literal recipe | AUTO-RESOLVE | Correct the builder/field options/timestamp/descriptor/phase setup to this plan; retain the original failed attempt. | Change expected result, cap or count to observed output. | Before/after setup and literal source contract. | Correctness; none. |
| D14 | Formatting or compatibility edit changes a frozen B region or R01 body | HARD STOP for that edit | Restore the frozen bytes; adjust only authorized surrounding adapters/helpers. | Add broad rustfmt skips, rewrite old assertions or normalize witness bytes. | Exact byte diff. | Test isolation; plan author if no compatible edit exists. |
| D15 | New C charge changes an existing fixed-cap route/cache expectation | HARD STOP for cap/oracle change | Measure owner/P/E costs and preserve failing result; propose a precise amendment; continue independent work. | Raise old caps, disable C around old tests, or relax route/ledger assertions. | Exact baseline/final charges and failing row. | Budget compatibility; plan author. |
| D16 | Actual Vec capacity exceeds requested N | AUTO-RESOLVE | Top up by measured difference as specified; use measured equal C in R04. | Assume ceil(N/8), hardcode stale bytes, shrink to conceal capacity. | Actual capacities and finalizer receipts. | Accounting; none. |
| D17 | R08 control hangs, outer timeout fires, wrong diagnostic/selection occurs | AUTO-RESOLVE only within fixed cleanup recipe | Repair the specified lock-release/channel/join harness and rerun that control; treat prior result as failed. | Increase receive/outer bounds, ignore worker panic, claim timeout proof. | Full build/runner logs and source diff. | Correctness; plan author if fixed recipe cannot work. |
| D18 | Required RustFS port occupied by unrelated service, image/health/credentials unavailable | DEFER AND CONTINUE | Keep real gate open; complete units/QA/docs; clean only owned container. | Stop another service, alternate unpinned topology, fake service, unlimited retries. | Port/launch/health/ownership evidence. | Real boundary; environment owner. |
| D19 | Coverage or a prescribed case reveals missing behavior/branch | AUTO-RESOLVE only for a specified case | Correct implementation/assertions to the existing fixed contract and rerun affected gates. If a new semantic case or test-body inventory is needed, apply D30 first. | Weaken85%, exclusions, arbitrary extra design, changed expected literals. | Uncovered branch, invariant and prescribed oracle. | Correctness/QA; plan author for new cases. |
| D20 | Mandatory local check fails | AUTO-RESOLVE bounded diagnosis | Classify; fix introduced defects within this plan. For a suspected pre-existing failure, run the exact failing command once on isolated BASE_C. | Call it unrelated/flaky without evidence or hide original failure behind reruns. | Original and diagnostic receipts. | Local acceptance; maintainer for any waiver. |
| D21 | CI merge checkout changes applicable source/build inputs versus TESTED_C | HARD STOP for acceptance | Preserve actual parents/diff and request updated source/plan disposition. Docs/evidence-only differences with identical tested inputs may be recorded as equivalent. | Claim merge SHA is branch head or reuse mismatched local QA. | Checkout SHA, parents, source/build blob comparison. | Hosted/source acceptance; maintainer. |
| D22 | Source/test/manifest/CI input changes after TESTED_C | AUTO-RESOLVE revalidation | Make a new clean TESTED_C; supersede old receipts; rerun affected feature proof, both coverages and all17 QA. | Mix old/new source into one final pass. | New identities and receipt linkage. | Local acceptance; none. |
| D23 | Only allowed docs/evidence change after TESTED_C | AUTO-RESOLVE | Verify source/build blobs identical; keep local results; set H_C and perform current-head CI observation. | Claim a source change is docs-only. | Full diff and blob equality. | Evidence/delivery; none. |
| D24 | CI pending/log unavailable after20 observations | DEFER AND CONTINUE | Record actual state, named-body gap and pending acceptance; finish draft delivery/terminal receipt. | Claim green from a partial job, auto-rerun workflows, wait indefinitely. | Run/head/jobs/log retrieval attempts. | Hosted acceptance; CI/environment owner. |
| D25 | CI fails or is cancelled | DEFER AND CONTINUE diagnosis; fix own defect under D20/D22 | Preserve failure, diagnose source/environment; continue independent tasks; keep acceptance open. | Treat cancelled as pass or automatically rerun to erase failure. | Full job failure and source identity. | Hosted acceptance; responsible owner. |
| D26 | Required raw evidence missing, truncated or not source-linked | DEFER AND CONTINUE | Recover exact bytes or rerun the exact affected check on the frozen source with a new receipt label. | Reconstruct fabricated output, store only a hash, borrow different-source results. | Recovery/re-execution provenance. | Evidence; execution owner. |
| D27 | Disk pressure from task-owned build/control outputs | AUTO-RESOLVE narrowly | Record usage; archive evidence; remove only proven task-owned disposable outputs no longer needed. | Broad cleanup, delete foreign builds/source, remove only copy of evidence. | Exact removed paths and before/after usage. | Environment; none. |
| D28 | Push/PR/API permission is unavailable | DEFER AND CONTINUE | Preserve completed commits, reviewable diff and evidence; report delivery blocked; finish local work. | Claim PR created or push another identity/repository. | Exact failed action and local head. | Delivery; repository owner. |
| D29 | Requested work would add D–I features, timing, new format, dependency, allocator or global cache | HARD STOP for expansion | Keep C narrow; record separate follow-up ownership. | Implement it as a convenient fix or infer speedup. | Scope/contract delta. | Design; user/plan author. |
| D30 | Any unlisted condition or conflicting rules | HARD STOP for affected work | Record file/symbol, observation, invariant, blocked steps and smallest required decision. Continue only demonstrably independent safe work. | Improvise, silently reinterpret the contract, weaken an oracle or claim completion. | Concrete counterexample and proposed amendment. | Affected gates; user/plan author. |

Failure classification must be one of: introduced regression; feature implementation defect; deterministic pre-existing failure; demonstrated nondeterminism/flakiness; environment/harness failure. “Unrelated” alone is not a classification. Baseline reproduction does not automatically waive a required final check.

## 16. Acceptance and final status derivation

| Gate | PASS requires |
| --- | --- |
| A1 — Source and scope | Accepted BASE_C; worksheet complete; exact allowed diff; B/R01 frozen witnesses; no prohibited architecture/format/public API change. |
| A2 — Implementation | All four consumers use the fixed borrowed representation; owners/admission/accounting/state machine implemented; stable/MSRV compile. |
| A3 — Correctness | Genuine RED; all14 R/Q tests and fixed inner cases; bounded R07/R08 controls; I01/RF01 actually run; old semantic/error/ledger contracts preserved; final adversarial review below. |
| A4 — Local QA | Eleven focused runs, isolated bounded R07, both real targets and17 QA commands pass on final TESTED_C; both coverage values >=85%. |
| A5 — Evidence | Complete authentic raw logs/receipts, measured capacities/charges, inventories, source linkage, protected-region checks, TESTED_C→H_C equality and final terminal receipt. |
| A6 — Hosted | Required five jobs pass for matching new source; actual checkout understood; named C and B RustFS bodies verified. |
| A7 — Delivery | One open draft PR targets main, remote/PR head=H_C; report/PR body truthful; no merge or ready transition. |

Use these dispositions verbatim where their conditions hold:

- `PERF07_C_BLOCKED_NOT_VERIFIED`: any required implementation/correctness/local gate is failed or unexecuted. Still report what is complete and whether a clearly labelled draft was delivered.
- `PERF07_C_LOCAL_ACCEPTANCE_PASS_CI_PENDING`: A1–A5 pass, hosted work is pending, and delivery status is stated separately.
- `PERF07_C_LOCAL_ACCEPTANCE_PASS_CI_EVIDENCE_PENDING`: required jobs are green but the required source/named-body evidence remains unavailable.
- `PERF07_C_LOCAL_ACCEPTANCE_PASS_CI_FAILED`: local gates passed but a hosted job failed/cancelled and remains unresolved. If that failure demonstrates a C correctness defect, reopen A3 and use BLOCKED_NOT_VERIFIED instead.
- `PERF07_C_LOCAL_ACCEPTANCE_PASS_CI_SOURCE_BLOCKED`: local gates passed but the hosted checkout has a known unaccepted source/build difference; A6 is blocked.
- `PERF07_C_ACCEPTANCE_PASS_REVIEW_PENDING`: A1–A6 pass; independent human/agent review has not yet accepted the PR.
- `DELIVERY_STATUS=DELIVERED` only when A7 is actually verified; otherwise `DELIVERY_STATUS=BLOCKED` or `LOCAL_ONLY` with the exact cause.

Do not report unqualified DONE, merge approval, or a measured performance improvement. Roadmap status follows these facts; it is not evidence for them.

### 16.1 Final adversarial self-review

Before finalizing, answer each question with source/test evidence or an explicit blocked gate:

1. Can equal-count different masks, equal numeric generations, same segment IDs, or resealed replacement bytes inherit another view's flags?
2. Can a foreign guard hit a ready effective cache before binding validation?
3. Is any live count copied from descriptor/document_count rather than the prepared flags?
4. Is any warm path still cloning/decoding/intersecting/recounting N flags?
5. Can a cache reserve succeed but an oversized actual Vec publish without top-up?
6. Can a partial or errored construction publish Declined/Ready, leak a reservation, or become trusted after poison?
7. Does reader admission still charge E for every guard, including ready-cache access?
8. Does a guard outliving a snapshot keep physical charge alive? Does an effective view remain tied to its snapshot?
9. Can any C mutex be held across query code or cancellation? Would the regression test fail cleanly if a blocking lock were reintroduced?
10. Did a generic wrapper or test alias cause a new C test to exercise only legacy synthetic flags?
11. Are masked norm/df work, FD-04 stats, occurrence charges, C2/C3 ledgers and every cancellation point preserved?
12. Does a time-pruned typed request avoid live validation as before, while an unpruned one exposes the exact corruption?
13. Are scalar score oracles independent of production stats and complete projections/cursors checked on both real boundaries?
14. Are every final claim, CI source identity and named-body result traceable to executed evidence?

Passing coverage or having many tests is not a substitute for these answers.

## 17. Suggested PR description and reviewer checklist

Use the title **PERF-07-C: retain snapshot effective-live preparation**.

The PR description should lead with this concrete problem and behavior:

> Repeated queries currently decode segment live flags, rebuild snapshot mask intersections, and recount effective membership. This change retains complete immutable live data at the verified-segment and snapshot lifetimes. Admitted warm requests borrow those flags and counts; optional refusal and contention use complete local preparation. Public reader APIs, query results, score bits, error timing, cancellation and logical work accounting are preserved.

Then include the actual implementation summary, BASE_C/TESTED_C/H_C identities, local/CI/delivery dispositions, links to the plan/report/evidence, exact14/1/1 test additions, observed RED→warm counts, measured retained charges, real I01/RF01 summaries, coverage values and unresolved gates. Keep the body concise and link the complete matrix. Do not paste invented results from this plan.

Reviewer checklist:

- Confirm the two ownership boundaries and borrowed lifetime implementation.
- Inspect guard validation before lookup and no-mask/Some-mask behavior.
- Review the one builder, reserve-before-allocation order, actual-capacity finalizer and RAII release.
- Verify Ready/Declined/Empty, poison, contention, eligibility and force-control behavior.
- Inspect all four producer sites and the exact stats delta; ensure D work has not entered C.
- Check public Rc compatibility and unchanged B witness bytes.
- Read RED and blocking-control failures, not only green treatment logs.
- Inspect literal mask, resource, cancellation, codec, typed-pruning and score oracles.
- Verify real filesystem and pinned RustFS lifecycle/body evidence.
- Verify final source, command inventories, coverage, CI checkout and truthful pending statuses.

The coding agent must not declare its own independent review accepted. Deliver the reviewable draft and factual status.

## 18. Residual risks and next-stage boundary

| Property not established by C | Disposition |
| --- | --- |
| End-to-end latency/QPS benefit or aggregate allocation improvement | Deferred to PERF-07-I; no numerical speedup claim. |
| Elimination of all N-sized masked scoring preparation | Not C's contract. Existing masked norm/df scans remain. D defines future demand-specific omission. |
| Cross-snapshot physical cache sharing | Not implemented. Existing verified-owner identity remains the boundary. |
| Exact RSS or aggregate memory across all retained PITs | Existing snapshot/pin limits plus per-snapshot accounted payload apply; allocator overhead and fixed snapshot control headers are outside that account. |
| Recovery from catastrophic process allocation failure at inherited Rc/Arc constructors | Existing allocator behavior remains. This design adds no new retained Arc allocation exception. |
| Every possible thread schedule | Two-worker, held/poisoned, panic and regression-control proofs cover the prescribed state machine; they are not a formal concurrency proof. |
| Dynamic multifault ordering for every column/JSON/geo combination | Existing source order and regression suites are preserved; Q04 specifically proves the enumerated precedence cases. |
| Future allocator capacity variations | Measured-capacity/top-up/refusal contract applies; exact old capacity numbers are not assumed. |
| Re-admission after sticky refusal in an existing owner | Intentionally absent; a fresh owner may attempt admission. Warm-zero guarantee is conditional on actual admission. |

PERF-07-D next defines explicit score-demand planning while preserving legacy defaults. Its author must inspect the merged C owner/summary mechanism and reuse it. C does not preauthorize D's API, scoring omission or validation changes.

PERF-07-E owns postings capability/format work; F owns bounded postings blocks; G/H remain conditional; I owns integrated qualification. No next-stage implementation is bundled into this PR.

## 19. Plan-author verification and handoff

This is an executable design and acceptance plan, not a report that C was implemented.

The author inspected the fresh merged source, current guide, repository instructions, ownership/accounting contract, four consumer paths, existing regression tests, real storage harnesses and CI pins. Separate ownership, query-semantics and validation reviews reconciled the borrowed representation, public Rc compatibility, guard binding, allocation policy, exact fixtures and command topology. The literal membership/count and phase/request inventories were checked independently.

No C production code was committed, no C Cargo/test/coverage/real-service acceptance was claimed, no PR was created or pushed, and no benchmark was acquired while authoring this plan. Those remain the execution requirements above. Plan validation checks the Markdown, source references, numerical fixtures, prescribed names and internal consistency; it cannot substitute for implementation execution.

**Final instruction to the coding agent:** execute the fixed design continuously, preserve exact oracles and source provenance, record every prescribed result, and use the decision matrix for exceptions. If a condition is not covered, stop the affected work and request a plan amendment. Do not make the architecture up.












