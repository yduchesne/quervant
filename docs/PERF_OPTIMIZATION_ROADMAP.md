# v0.1-perf — Performance optimization roadmap

> **Milestone:** `v0.1-perf` — standalone Quervant search-engine performance improvements.
>
> **Current status (2026-11-27, America/Los_Angeles):** PERF-01 and PERF-02-A are DONE; PERF-02-B remains MERGED with its historical `PERF02B_BLOCKED` disposition. PERF-05 and the PERF-06 A/B/C implementation lineage are merged. **PERF-06-C4 merged in [PR #133](https://github.com/yduchesne/quervant/pull/133)** at `44caa511f6e147836c446b970845f03de45eb515`; its targets-not-met and exploratory statistical outcomes are unchanged. **PERF-07 is the next PLANNED series**, owning all newly identified structural query optimizations, including the remaining PERF-04 projection/reader-state work and postings detail/validation lifetime. PERF-03 heap tuning stays deferred.
>
> **Authority boundary:** This is an ordered work register and research agenda, **not** blanket authorization to implement a proposed fast path, change a segment format, relax correctness rules, or run an unapproved benchmark. Each future PR requires a detailed execution plan and explicit acceptance gates under [DETAILED_PR_PLAN_AUTHORING_GUIDE.md](DETAILED_PR_PLAN_AUTHORING_GUIDE.md).
>
> **Toolchain precedence:** toolchain policy for new work is defined in [Rust toolchain policy](RUST_TOOLCHAIN.md) (exactly Rust 1.98.1). Dated implementation and qualification entries below retain the conditions and outcomes recorded at the time — including older compiler names — and do not impose additional compiler support today.

## Purpose and sequencing

The `v0.1-perf` milestone resumes Quervant's **engine optimization** program using the BM-10 direct benchmarking framework, successor to the terminated BM-09 certification approach. Benchmark framework work supplies measurement, statistical comparison and saved results; it is **not** an engine optimization. BM-09 was terminated incomplete; **BM-10 is DONE — MERGED** and the BM implementation series is closed. BM-10 delivered the native-string-sort comparison framework; subsequent PERF-06 warm and process-cold studies and their separate outcomes are recorded below. No BM-series completion status establishes a new search optimization or a causal performance improvement.

The current source baseline for PERF-07 is merged C4 at `44caa511f6e147836c446b970845f03de45eb515`, including the PERF-01 retained-key duplicate **prefilter** and all merged PERF-05/PERF-06 changes. Source adoption does not retroactively qualify failed controls or change a measured targets-not-met verdict. For each future optimization, identify the **actual accepted source** before that change (not an older retained-key diagnostic baseline or a later branch that contains the treatment). Warm-query performance remains authoritative under the [permanent query-optimization selection rule](BENCHMARKING.md#query-optimization-selection-warm-performance-is-authoritative-permanent-rule). The general prospective A/B protocol and the explicitly authorized PERF-05 B-only, historical-A protocol are **different evidence types**: only a contemporaneous paired experiment yields paired A/B intervals. PERF-06 retains the B-only/historical approach when the archived baseline is genuinely comparable; each qualification plan must verify provenance, identical logical work, semantic equivalence, build/host context, and readiness before computing descriptive relative gains. If no qualified historical reference exists, stop and obtain a separately approved acquisition design rather than inventing a comparison. New optimization studies require their own immutable configuration and result identities.

This milestone targets the **v0.1 single-shard lexical engine**. It does not include v0.2 distributed orchestration, vector/ANN, ontology, or unrelated product functionality. A performance improvement is not evidence of a functional release boundary being met.

## PR register and revised investigation priority

| PR / scope | Subject | Status / priority | Required first deliverable |
| --- | --- | --- | --- |
| **PERF-01** | Retained-key duplicate detection: request-local prefilter | **DONE — implementation** | Preserve shipped configuration and source evidence; no new optimization work |
| **PERF-02-A** | Pinned Quervant-only warm A/B benchmark study | **DONE — implementation, PR #115** | Pinned A/B build/stage study; no full timed readiness campaign |
| **PERF-02-B** | Bounded warm sort-path profiling | **MERGED — `BLOCKED`, PR #116** | Preserve the report and captured evidence. One lane has valid 11.6% sampled sort-path CPU; three fail the 85% attribution gate. No further PERF-02-B profiling or optimization claim |
| **PERF-05** | High-hit physical execution and representation reuse | **MERGED — PR #117** | B1–B5 implemented and independently reviewed; [C qualification results](../benchmarks/studies/perf-05/warm/results/quervant-perf05-b-only-warm-2026-11-23-002.json) COMPLETE with 16/16 B/B PASS and all historical-relative targets met. Earlier INCOMPLETE attempt preserved. No profiling was part of final C.
| **PERF-06-A** | Scoring and postings efficiency | **A1–A6 MERGED; historical targets-not-met outcomes preserved** | Reuse query-constant scoring, lean/split/adaptive postings and the completed A6 compatibility/storage work; preserve the recorded A4/A6 performance dispositions. |
| **PERF-06-B** | Fast-field and document-identity architecture | **B1–B4 MERGED; B4 QUALIFIED, PR #129** | Persistent keyword ordinals, numeric cross-segment sorting and compact document identity; B4 qualified the cumulative paired warm campaign. Historical per-lane result and guardrails remain unchanged. |
| **PERF-06-C** | Integrated physical query executor | **C1–C4 MERGED; C4 PR #133** | Reuse the strict-term executor and guarded K-only scoring. C4 met 1/4 incremental primary targets; the later full cross-engine warm acquisition is exploratory after one A/A failure. |
| **PERF-07** | Structural query-work reduction | **PLANNED — NEXT SERIES; A–I NOT STARTED** | Cover all five post-C4 opportunities in dependency order: selective projection, postings validation/detail, snapshot live state, demand-driven execution and bounded blocks; later conditional sort pruning; final warm qualification. |
| **PERF-04 (historical investigation)** | Residual reader-state / validated access reuse | **REMAINING WORK TRANSFERRED TO PERF-07-A/C** | Selective multi-hit projection and snapshot effective-live preparation now belong to PERF-07; no separate PERF-04 implementation campaign. |
| **Earlier ordinal-sort feasibility** | Prior source-only hypothesis | **DELIVERED THROUGH PERF-06-B** | Reuse shipped persistent/global ordinals and collector adoption; do not reintroduce ordinal mapping as new PERF-07 work. |
| **PERF-03 (historical investigation)** | Heap admission / comparison / ownership | **DEFERRED — NEW EVIDENCE REQUIRED** | Historical heap-child shares do not justify tuning; no new heap/prefilter optimization is included in PERF-07. |

**Current sequence:** completed PERF-05 → PERF-06-A → PERF-06-B → PERF-06-C, followed by the new **PERF-07-A through I** order and explicit predecessor table below. All post-C4 optimizations discussed in this review belong to PERF-07, including the remaining reader-state topics formerly listed under PERF-04. Historical plan/status text is preserved below as evidence of earlier decisions, not as a current instruction to restart completed work. Each implementation PR gets a source-specific detailed design and acceptance criteria; once authorized, it executes continuously within that design. Unknown conditions stop affected work rather than authorizing architectural improvisation.

**PERF-05 precedent retained for PERF-06:** source-proven redundant or unnecessarily expensive work justifies a prescriptive, correctness-first engineering design **without speculative pre-implementation speedup estimates or per-PR real benchmarks**. Mocked/deterministic adversarial QA and source reviews occur after each implementation PR; one separately approved **consolidated warm qualification** concludes each A/B/C subseries. Reuse qualified historical baseline measurements when the work and provenance are truly compatible, measure the candidate only with same-build B/B stability controls, and label all resulting historical-relative estimates **descriptive and unpaired**. Such evidence must never be represented as a paired A/B CI or a universal causal attribution. When a causal paired claim is necessary, it requires a separately authorized same-session A/B study. Do not retune failures or run unrelated tests and services solely to complete a checklist.

## PERF-07 — Structural query-work reduction [PLANNED]

**Planning date:** 2026-11-27 (America/Los_Angeles). **Starting lineage:** merged
PERF-06-C4, [PR #133](https://github.com/yduchesne/quervant/pull/133), merge
`44caa511f6e147836c446b970845f03de45eb515`. All new optimizations identified in the
post-C4 review belong to **PERF-07**. In particular, the remaining PERF-04
projection/reader-state opportunities are transferred into this series; they are
not a parallel PERF-04 implementation campaign. PERF-06 remains a completed
implementation/evidence lineage, with its measured qualifications preserved.

**Objective:** remove whole-segment reconstruction, unused postings traversal,
repeated request preparation and whole-match intermediates. Prioritize changes in
the amount of work and data touched, not comparator, inlining or nanosecond-scale
tuning. These are source-backed opportunities, not measured speedup estimates or
a promise of Tantivy parity.

This planning PR changes documentation only. Every implementation stage remains
**PLANNED / NOT STARTED**. Its execution plan must follow
[DETAILED_PR_PLAN_AUTHORING_GUIDE.md](DETAILED_PR_PLAN_AUTHORING_GUIDE.md), fix the
design and exception decisions before coding, and authorize continuous execution
through its prescribed work without routine reconfirmation. An unforeseen case
outside that matrix stops affected work; the coding agent must not invent an
architecture, weaken a contract or silently expand the stage.

### Coverage of the five required opportunities

| Review opportunity | PERF-07 ownership | Required outcome |
| --- | --- | --- |
| **1. Selective multi-hit projection** | **A** | Eliminate full owned-key reconstruction when returning selected hits; complete the concrete remaining PERF-04 projection work. |
| **2. Postings detail and validation lifetime** | **B**, then **E** | Reuse full validation of immutable postings to omit unused positional reads; then add explicit per-field document/frequency/position capabilities. |
| **3. Snapshot-prepared effective-live state** | **C** | Move repeated live-bitmap decoding, visibility intersection and counting to the correct immutable snapshot lifetime; complete the related PERF-04 reader-state work. |
| **4. Bounded postings blocks into count/Top-K** | **F** | Remove remaining whole-match buffers and redundant traversals, using the established demand and postings contracts. |
| **5. Query-demand-driven execution** | **D** | Explicitly distinguish count-only, field-sort without scores, field-sort with scores and relevance-ranked results; omit only work not required by the selected contract. |

All five are core series scope. The later **G/H** count/seek and sort-pruning work
is a conditional architectural extension, not a substitute for A–F. **I** is the
final consolidated warm qualification. No new implementation is assigned back to
PERF-04, and this series does not reopen PERF-03 heap tuning.

### Priority and dependency order

Execute the default sequence **A → B → C → D → E → F → G → H → I**. The predecessor
column is authoritative: finish a prerequisite's implementation and applicable
correctness acceptance before implementing its dependent. A, B and C have no
mutual technical dependency; their serial order expresses priority. Later stages
use the mechanisms actually delivered by their predecessors, with conservative
fallbacks for unsupported data and formats.

| Stage | Scope and priority | Required predecessors | Concrete completion evidence |
| --- | --- | --- | --- |
| **PERF-07-A** | **First: arbitrary-K selective key verification/projection.** Reuse accepted validated key offsets and preserve selected physical identities. | Merged C4 baseline. | Prepared-path owned key work scales with selected K, not segment N; unavailable offsets cause at most one validating scan per selected segment. |
| **PERF-07-B** | **Second: postings validation lifetime and genuinely non-positional access.** Certify immutable postings and reuse existing split streams for document/frequency reads. | Merged C4 baseline. | After certification, eligible document/frequency reads perform zero positional-stream reads/decodes; first-use, refusal and corrupt-data behavior remain covered. |
| **PERF-07-C** | **Third: snapshot effective-live preparation.** Retain decoded live state, effective-live intersection, exact count and all-live summary at their correct lifetimes. | Merged C4 baseline. | Repeated same-snapshot requests perform no N-sized live decode/intersection/recount; update/delete/PIT generations remain isolated. |
| **PERF-07-D** | **Query-demand contract and planning.** Add explicit score demand and preserve legacy defaults; separate count/visibility requirements from BM25 requirements. | **B, C** for the selected access and count-summary design. | No-score requests omit BM25-specific preparation and score calls while preserving exact membership/count/sort/projection; existing requests retain their score and error contracts. |
| **PERF-07-E** | **Per-field postings detail.** Explicit document-only, document-plus-frequency and positional capabilities, with versioned persistence and mixed-format behavior. | **B, D**. | Writer, reader, validation, merge/compaction and capability rejection agree; default/legacy fields preserve their semantics; requested data is absent only in explicitly configured modes. |
| **PERF-07-F** | **Bounded block execution.** Feed validated postings blocks into live filtering, exact count and numeric Top-K; remove the remaining full-M posting array and redundant full-array passes. | **B, C, D, E**. | On the admitted streaming path, physical scratch is bounded by the chosen block size plus retained candidates rather than M; exact results, error precedence, logical limits and cancellation are preserved. First-use certification and conservative fallbacks are reported separately. |
| **PERF-07-G** | **Conditional foundation: real block seek and exact visible counting.** Make existing block metadata operational and establish counts valid for the current visibility state. | **C, F**. | Seek avoids decoding skipped blocks only where validated; exact counts hold with all-live and masked data, or the conservative exact-count path is used. |
| **PERF-07-H** | **Conditional extension: sort-aligned layout and/or sort-bound block pruning.** Avoid detailed processing of candidate ranges that cannot win. | **D, E, F, G**. | **Bounds option delivered locally (`PERF07_H_LOCAL_ACCEPTANCE_COMPLETE_PENDING_CI`); new physical sort layout and physical posting skipping explicitly NOT ADMITTED.** Optional verified Single-only block bounds are owned and metered by the existing column geometry; only a block whose best endpoint is strictly worse than the full K+1 heap skips detailed sort preparation, inside the existing PERF-07-F NoScores/deferred route. Complete traversal, exact totals, duplicate policy, logical limits, cancellation/binder/tail order and all fallbacks are preserved. No persisted format, public option, dependency or timing claim; hosted CI unobserved; PERF-07-I owns qualification. See [PERF-07-H record](pr-artifacts/perf-07-h/implementation-and-verification.md). |
| **PERF-07-I** | **Final integrated warm qualification.** Compare the delivered stack with the merged C4 source and run the prescribed cross-engine comparison. | **A–F** correctness-complete; **G/H** completed or explicitly closed as not admitted, with no dependent optimization claiming their capability. | Full prescribed results, low-hit guards, construction/reuse and storage observations, control qualification and honest dispositions; no per-stage causal claim from the cumulative comparison. |

**PR #144 follow-up.** The original [warm cross-engine results](pr-artifacts/perf-07-i/PERF07I_CROSS_ENGINE_REPORT.md) measure post-H main. The follow-up shares resolved schema information between cursor validation and query planning. Eligible warm, ascending, single-term first pages can also stop physically decoding and ranking a posting suffix. This requires a single all-live segment, a certified unit-frequency list of at least 4,096 postings, unique ordered logical keys and verified Single sort ordinals equal to physical document IDs. Search still charges the full logical work and preserves the lookahead, scores, cancellation and resource-limit behavior. The [candidate benchmark configuration](../benchmarks/studies/cross-engine/warm/configurations/quervant-perf07i-ordered-prefix-tantivy-lucene-warm-2026-12-04.json) has its own result identity.

**Integration choices:** B deliberately improves the existing score-returning
document/frequency path before D/E add new demand or field capabilities; it does
not require score omission. F follows E so its operator supports one settled
capability/format matrix, rather than being redesigned after a new codec mode.
That is the chosen integration order, not a claim that streaming inherently needs
a new format. G is a prerequisite for H because skipping winner candidates does
not by itself supply exact total hits. Split a stage into design/implementation
PRs where necessary; every split keeps the same predecessor order and scope.

### A — Complete the remaining projection work

At the merged baseline, `project_selected_hits` in
[`search/unified.rs`](../crates/quervant-core/src/search/unified.rs) opens a fresh
reader and uses the selective key accessor only when exactly one hit is selected
from a segment with at least 1,024 documents. For two or more selected hits,
`doc_key` calls `doc_keys`, and
[`segment/reader.rs`](../crates/quervant-core/src/segment/reader.rs) constructs all
N owned document keys. Returning K=10 or K=100 from a 100K-document segment can
therefore reconstruct 100K keys after the collector has already selected winners.

Use the existing shared validated key-offset directory for arbitrary selected
sets. On optional-directory refusal, perform **one** full validating pass owning
only selected keys. Every fallback preserves that one-pass and selected-key
ownership bound. Never turn this into K scalar fallback scans. Preserve selected-hit-order physical
key parity before any STORED materialization, exact key bytes, unselected-key
corruption detection, typed failure/resource semantics and output order. Reuse
the existing selected-STORED implementation. This stage requires no new persistent
offset format and does not revive rejected PR 15G variants unchanged.

### B — Change the lifetime of positional validation

[`PostingsReader::read_one_with`](../crates/quervant-core/src/segment/postings.rs)
still reads position delta, position length, value index, start offset and end
offset in document/frequency mode. A2 removed occurrence-vector allocations; A3
split streams; neither removed that traversal. Keyword postings contain these
occurrences too. B must remove **positional reads**, not merely another allocation.

Reuse existing immutable segment ownership and bind a bounded validation
certificate to the exact bytes, term/block extent, format/features and applicable
limits. Full semantic validation remains required at the defined trust boundary;
a checksum alone is insufficient. Certificates are published only when complete,
are never shared across incompatible bytes/limits, and have metered retention and
safe refusal behavior. First-use, cancellation, allocation refusal, concurrent
initialization, corrupt unselected positions and later query-error precedence
must be addressed explicitly. Existing positional/phrase access remains intact.
Do not add an unbounded cache of decoded postings or weaken logical work charging.

### C — Complete the remaining reader-state work

[`ReaderSnapshot::effective_live_docs`](../crates/quervant-core/src/index/snapshot.rs)
obtains a query-local decoded base bitmap and creates a fresh intersection when a
snapshot visibility mask exists.
[`compute_stats`](../crates/quervant-core/src/search/score.rs) then counts its live
flags. B2's query-local live summary removed later recounts, not this initial work.

Share validated physical-segment live data only where its identity allows, and
own effective-live membership/count/all-live summaries at the snapshot/PIT
generation lifetime. Different update/delete masks must not share an effective
view merely because they reference the same segment. Keep reader admission,
metadata retention/eviction, publication/cancellation and optional fallback
bounded. Reuse already-persisted norm totals and dictionary frequencies on the
all-live path; do not describe those shipped shortcuts as new work. The warm
adapter already reuses a snapshot, so simply keeping an index open is not C.

### D/E — Match execution and storage to explicit requirements

**D is a request/planner capability; E is a field/schema/codec capability.** Keep
them separately reviewable. D must define the supported demand matrix and preserve
current defaults. Explicit field sorting alone does not authorize dropping scores
from a response that currently promises them. Count-only and no-score paths still
need exact visibility and membership summaries: the current strict dispatcher
uses effective-live document frequency to prove `M > K+1`, so deleting
`compute_stats` wholesale is not a design.

E defines document-only, document/frequency and positional storage modes, including
the current position-length, multivalue and offset obligations. A document-only
field cannot silently satisfy scoring/frequency/phrase requirements it cannot
represent. Freeze supported combinations and typed unsupported-query behavior.
Version capability metadata; cover build, reopen, legacy/mixed indexes,
merge/compaction, held PITs and affected local/RustFS recovery boundaries. Existing
fields retain their behavior unless explicitly configured otherwise.

The comparison motivating this work is concrete: the pinned Tantivy adapter uses
`IndexRecordOption::Basic` and scoreless collectors for the exact-keyword output
workload, while Quervant still carries positional/scoring preparation. But C3
already scores only returned K hits on its certified route. D's structural goal
is eliminating unnecessary **preparation and access requirements**, not claiming
that all-match BM25 remains. Any new no-score or reduced-detail benchmark variant
must disclose its request and index capabilities separately from legacy-compatible
request improvement.

### F — Remove the remaining whole-match intermediate

[`build_leaf_data` and `visit_strict_term_payload_with`](../crates/quervant-core/src/search/execute.rs)
still materialize M `(doc_id, frequency)` pairs, walk them for membership/cancel
observations, and feed them through candidate collection. C2 already removed the
physical matched/scored trees; F must identify and remove the **remaining** buffer
and passes rather than rename existing execution as streaming.

Use bounded blocks and the stable B–E access/demand contracts. Count every required
match, preserve live filtering, and retain numeric top-K with late owned output.
Resolve the full-validation-before-candidate-work error order before coding; a
naive callback during decoding can expose a key/budget failure before a later
corrupt posting. Retain the chosen logical resource/cancellation contract even
where physical storage disappears. On the already-certified eligible path, do not
add a second complete pass merely to recover omitted counts, frequencies or
validation. B's prescribed first-use certification and explicitly retained
conservative fallback paths remain permitted and must be reported separately;
neither may be presented as meeting the certified reuse path's work bounds.
Streaming still visits M matches and is not, by itself, an order-of-magnitude
speedup claim.

### G/H — Conditional reduction of candidate enumeration

G provides genuine seek/count behavior; existing 128-posting directory metadata
does not establish it because current advancing remains sequential. Exact count
metadata must be valid for effective visibility. Dictionary `doc_freq` alone is
not an exact live count after deletions or additional filters; retain a separate
exact-count path where necessary.

H owns both later options from the review: a declared physical order matching the
requested sort/tie-break, and validated per-block sort bounds for pruning. The
detailed design fixes which option or separately scoped substeps are admitted;
the coding agent cannot choose a new layout or pruning algorithm while executing.
Preserve ascending/descending order, missing/null/multivalue policy, exact duplicate
handling, K+1 lookahead, cursor/PIT stability and corrupt unvisited tails. Skipping
noncompetitive winners does not permit stopping exact counting after K matches.
Layout changes require explicit writer, compaction and compatibility treatment.
If applicability or correctness cannot be established, close that conditional
option with a reasoned no-change disposition and qualify the completed core stack.

### Common acceptance and final qualification

- **Correctness before timing:** each implementation PR needs the prescribed
  deterministic/adversarial unit and real-boundary integration coverage, including
  optional refusals, boundary limits, cancellation and recovery. Structural counters
  must prove the named removed work. The C4 benchmark-specific QA waiver is not a
  standing waiver for future code-bearing PERF-07 PRs.
- **Reusable contracts:** preserve exact counts, ordered results/ties, default
  returned score bits, physical/logical key parity, projection, duplicates,
  cursor/PIT visibility, typed corruption/error precedence and logical work/memory
  limits. Explicit new request/field capabilities have their own frozen contracts.
- **Repository validation:** future code PR plans name actual pinned-toolchain checks,
  relevant integration topology and the repository's 85% production coverage
  requirement. This documentation-only PR runs document/diff/link checks; code
  tests, coverage and benchmarks are not applicable to it.
- **One final performance stage:** A–H do not each launch a real comparative
  campaign. I owns the consolidated warm Quervant baseline/candidate and
  Quervant/Tantivy/Lucene studies after correctness is complete. Its detailed
  acquisition plan fixes inputs, repetitions, controls, thresholds, new immutable
  result identities and the decision matrix before timing. Existing BM-10 tools
  are reused; this is not a new benchmarking-framework series.
- **Host and autonomy:** assume the benchmark host is idle and ready. Host-load
  observations remain informational/non-blocking. Once execution is authorized,
  the fixed plan proceeds through acquisition, analysis and delivery without
  routine approval checkpoints. Statistical-control failure and genuine harness
  failure remain distinct; any advisory statistical continuation must be declared
  prospectively and keeps failed-control treatment exploratory.
- **Interpretation:** select query optimizations by warm behavior; keep cold/open
  and index-build/size observations separate. Preserve absent/rare guards, both
  corpus sizes and K10/K100, optional-fallback behavior, and first-use versus warm
  reuse costs. Separate default-compatible, explicit no-score, reduced-detail and
  sort-layout variants. A cumulative result does not attribute a speedup to each
  stage. The C4 exploratory cross-engine data motivates this work but cannot become
  a retrospectively qualified baseline or a paired interval with a new run.

**Existing work to reuse, not repeat:** shared `VerifiedSegmentState` and column
geometry, validated STORED/DOC_KEYS offsets, snapshot ordinal maps, compact key
fingerprints and exact collision handling, adaptive/split postings, C2 strict-term
execution, C3 K-only scoring, and the existing duplicate prefilter. Generic heap
tuning, unbounded result caching, distributed/vector work and cold-reader I/O
redesign are outside this series' defined optimization scope.

### C4 closeout and evidence continuity

PR #133 merged on 2026-11-27 (America/Los_Angeles; 2026-11-28 UTC). Its integrated
warm qualification remains `PERF06_C4_QUALIFIED_TARGETS_NOT_MET_REVIEW_REQUIRED`
as a historical measured disposition: 1/4 primary targets met and 12/12 guards
passed. Merge does not change those results. The first cross-engine warm attempt
remains `INCOMPLETE`; the separate cold study remains `COMPLETE`; the later full
warm acquisition remains `INCONCLUSIVE`, with 15/16 A/A controls passing and all
32 treatment comparisons exploratory. No data is pooled or relabeled.

The [autonomous C4 report](pr-artifacts/perf-06-c/PERF06C4_CROSS_ENGINE_AUTONOMOUS_EXECUTION_REPORT.md)
receives only the three reviewed corrections: observed A/A bound crossing without
an unsupported outlier explanation; Tantivy explicitly compared with Quervant;
and D16 classified as applied. All numeric tables, configurations, raw samples and
native dispositions are preserved. Its original draft/unmerged statements remain
execution-time observations with a subsequent-merge clarification. Earlier
sections and append-only historical amendments below are retained as history;
the current register and PERF-07 section govern the next work.


## PERF-06 — Architectural efficiency series [MERGED; HISTORICAL DESIGN AND EVIDENCE]

> The original planning text and dated amendments below are retained as historical evidence. The current register and PERF-07 section above supersede old open/unmerged/unstarted status statements; historical measurement dispositions remain unchanged.

**Authority and topology:** [PERF-06 planning PR #118](https://github.com/yduchesne/quervant/pull/118) and [series register](pr-artifacts/perf-06/PERF06_SERIES_REGISTER.md) record the agreed workstream structure. PR #118 is **planning/documentation only**; **A1–A4, B1–B4 and C1–C4 are twelve *planned, separately reviewable implementation/qualification PRs***, not twelve already-created GitHub PRs. No numbered PR can start until its source-specific detailed design is approved. Every next PR starts from the last accepted/merged dependency; do not carry unreviewed experiments forward.

**Baseline:** The starting source is the merged PERF-05 `main` lineage, including B1–B5. A1 begins against that accepted baseline. The accepted **A** completion becomes B1's baseline; accepted **A+B** becomes C1's baseline. Source revisions and archived benchmark identities must be pinned and verified for each new qualification. No PERF-05 result should be silently treated as the contemporaneous benchmark of later, structurally different work.

### PERF-06-A — Scoring and postings efficiency

**Goal:** eliminate unnecessary per-match computation and decoding, and provide a postings representation suitable for efficient lexical execution.

| Planned PR | Target and deliverable | Dependency / scope boundary |
| --- | --- | --- |
| **PERF-06-A1** | Precompute query-constant BM25 term weights and values (especially IDF) and use a shared term-scoring context; verify exact externally returned scores and non-finite/error contracts. | First; narrow scorer change, no postings-format change. Floating-point evaluation order and bitwise score parity must be explicitly designed and tested; STOP if exact preservation is infeasible without authorization. |
| **PERF-06-A2** | Introduce an explicit document-ID/frequency-only postings decoding API; avoid per-match positional `Occurrence` allocations/`Posting` clones where the consumer requires no positions. | After A1; preserve phrase/positional APIs, full corruption validation policy, limits and cancellation. No opportunistic skip of unvalidated positions. |
| **PERF-06-A3** | Versioned postings layout with separately accessible doc-ID, frequency and positional streams and block/skip metadata; integrate writer, decoder and index construction. | After A2; deep codec/storage refactor and reindexing allowed. Specify validation trust boundary, phrase compatibility, decoded-resource admission and index-size tradeoffs before coding. No unapproved change to query semantics. |
| **PERF-06-A4** | Integrate and independently review A1–A3, finish full deterministic/adversarial correctness QA, then run **one approved warm qualification** for the cumulative A-series candidate, including negative-case guards and preserved results. | Final A gate; no new optimization algorithm selected during qualification. Accepted A forms the B starting baseline. |

#### PERF-06-A current-status amendment (PERF-06-A5)

A1–A3 remain retained. A4 PR #123 is merged; its complete second paired campaign
met two of four primary targets and all guards, with no lane classified as
regressed. The measured targets-not-met disposition remains historical evidence.
A5 addresses short-list postings metadata and correctness/structural footprint.
A6 is a separately planned consolidated compatibility/storage/warm-performance
qualification before B1. No A6 acquisition is authorized by A5.

| Stage | Status | Deliverable / boundary |
| --- | --- | --- |
| **PERF-06-A5** | `IMPLEMENTED — INDEPENDENT REVIEW PENDING` | `FEATURE_ADAPTIVE_POSTINGS = 0x000F/1`; compact framed streams for `df <= 128`, unchanged A3 payloads for `df >= 129`; one-buffer compact encoding with fused size accounting; shared lazy full/lean decoder; both `SegmentBuilder` and `IndexWriter::compact` emit the adaptive family; legacy and split readers retained. Correctness/structural change only — no latency, writer-cost, RSS or real index-size claim. |
| **PERF-06-A6** | `PLANNED — SEPARATE DESIGN/ACQUISITION REQUIRED` | Consolidated A-series compatibility, storage and warm-performance qualification, including a genuine complete A3-produced (E) index appended/compacted by A5 and real benchmark-corpus index sizes. Must be separately designed and authorized; A5 authorizes no acquisition. |

**Updated dependency:** `A1 → A2 → A3 → A4 (merged, targets not all met) → A5 →
A6 → B1 → ...`. A6 remains a precondition for B1 and does not retune A4's
declared targets.

#### PERF-06-A current-status amendment (PERF-06-A6)

A6 executed the consolidated qualification of merged A5 at
`3bb232f868cb556ce9b4273d902164c65416af0f` under an explicit user instruction that
treats main as stable and waives unit/integration/QA/CI waiting for that task.
Two prospective paired warm campaigns were run once each (E→F isolation and
A0→F cumulative), real whole-index bytes were measured, and four descriptive
writer build-process observations were recorded. The compatibility gate initially
blocked on a driver compile defect and was then completed by the A6-F1
continuation, which corrected only the digest serializer and ran all six native
and real-RustFS modes successfully. Disposition:
`PERF06_A6_COMPLETE_TARGETS_NOT_MET_REVIEW_REQUIRED` — every compatibility, storage
and replay gate now passes, while one of sixteen A5 retention lanes and two of four
cumulative primary lanes remain below their frozen thresholds.

| Item | Measured A6 outcome |
| --- | --- |
| Retained metric changes | None. A1–A3 and A5 are unchanged; the A5 codec is not modified by A6. |
| Warm A5 retention (E→F) | 15/16 lanes inside the frozen retention budget; `10000/absent/k10` at −2.122% is the single NOT_MET lane. |
| Warm cumulative (A0→F) | 2/4 primary lanes ≥5% (`100000/common` K10 +6.2%, K100 +5.4%); `100000/medium` K10 +3.1% and K100 +3.4% are below target; 12/12 guards pass. |
| Whole-index bytes | F/E = 0.618 (10K) and 0.621 (100K): 38.2%/38.0% smaller than E and ~6.6% below A0. Both predeclared byte gates MET; the historical `90·(N+1)` byte model is MODEL_CONFIRMED exactly. |
| Writer resources | Descriptive single-run observations only; no acceptance threshold exists. Peak RSS ≈0.95–0.96×E, commit ≈0.80×E, reopen ≈0.67–0.70×E, total process CPU ≈0.81–0.83×E, narrower insertion `index_ns` ≈1.02–1.04×E. |
| Compatibility | Genuine old-writer coexistence, native compaction of E+F to one F segment, held PITs and real-RustFS cold reopen were **demonstrated** by six passing compatibility processes in A6-F1 (E created generation 1, F appended generation 2, native compaction produced one F segment at generation 3, and a separate process cold-opened the remote E+F mix). Remote compaction publication remains a maintainer-owned residual. |
| A4 history | Unchanged. A6 does not relabel, retune or re-derive A4's stored targets-not-met verdict. |

**B1 remains blocked.** A6 neither starts B1 automatically nor authorizes a merge,
release or promotion; independent maintainer review of the writer tradeoff and the
remote-compaction residual is still required. See
[PERF-06-A6 execution report](pr-artifacts/perf-06-a/PERF06A6_EXECUTION_REPORT.md).

### PERF-06-B — Fast-field and document-identity architecture

**Goal:** reduce string and identity work on candidates that cannot enter Top-K, using validated immutable representations.

| Planned PR | Target and deliverable | Dependency / scope boundary |
| --- | --- | --- |
| **PERF-06-B1** | Persistent, sorted keyword dictionaries plus per-document ordinal lookup for relevant single-valued keyword fields; define missing/null states and versioned segment codec. | After accepted A; separate schema/format design and reindexing permitted. Match UTF-8 lexical ordering, snapshot semantics, validation and logical work bounds. |
| **PERF-06-B2** | Segment-local ordinal-based ranking and exact cross-segment lexical merge, decoding retained strings only where semantically safe. | After B1; support correct sort direction, ties, null/missing, cursor/PIT, and fallback for unsupported shapes. No assumption that different segments share ordinal spaces. |
| **PERF-06-B3** | Compact validated document-key access and improved duplicate-identity handling so rejected candidates need not clone an owned key. | After B2; reconcile earlier 15H-C negative results and preserve exact-key deduplication, corruption/error ordering, mutation and resource semantics. No identity bypass or unapproved duplicate-policy change. |
| **PERF-06-B4** | Integrate and independently review B1–B3, finish format/reader/sort/identity QA and run **one approved warm qualification** for cumulative B. | Final B gate; include index-size, writer/rebuild and correct-sort checks as separate diagnostics, not warm latency. Accepted B forms C baseline. |

#### PERF-06-B current-status amendment (PERF-06-B3)

| Item | Status | Permanent design and evidence |
|---|---|---|
| **PERF-06-B3** | `IMPLEMENTED — INDEPENDENT REVIEW PENDING` | Runtime-only per-verified-segment-state key fingerprints (`DefaultHasher` over `str::Hash` of the raw key) built lazily on the first matched candidate of an eligible B2 `Ready` segment, charged to `MetadataBudget` under the existing `SegmentLimits`, retained once per verified state, and used *only* as a duplicate-check prefilter: a hash match is always confirmed with full raw UTF-8 key equality. Active only in the resolved `Linear`/`Prefilter` duplicate modes; resolved `ExactSet` keeps its unchanged `HashSet<DocumentKey>` path, and any metadata/allocation refusal downgrades the whole segment to the original owned-key path. Losing `Single` candidates own no `DocumentKey`, string or sort value; a numeric tie borrows the raw key once for the ascending byte tie-break; only a competitive candidate performs one fallible owned key allocation. No persisted hash, codec/writer/manifest change, public API or configuration addition. Correctness/resource evidence only — B4 owns every warm-performance, index-size and RSS question. Execution report: [PERF06B3_EXECUTION_REPORT.md](pr-artifacts/perf-06-b/PERF06B3_EXECUTION_REPORT.md). |

### PERF-06-C — Integrated physical query executor

**Goal:** build a coherent execution strategy on A/B's primitives rather than continue layering redundant full-match intermediates.

| Planned PR | Target and deliverable | Dependency / scope boundary |
| --- | --- | --- |
| **PERF-06-C1** | **Documentation only:** [physical execution contract](architecture/PERF06C_PHYSICAL_EXECUTION_CONTRACT.md) and [accepted-source/negative-evidence reconciliation](pr-artifacts/perf-06-c/PERF06C1_SOURCE_AUDIT.md). | From merged B4; review and approve the contracts, with **no C1 implementation, tests or coding-agent plan**. C2 starts only after C1 merges. |
| **PERF-06-C2** | Implement a specialized strict exact-term executor that validates/enumerates the full match set, preserves exact `total_hits` and retains only competitive Top-K entries. | After C1; no early stop at K, no unvalidated candidate bypass, no general Boolean/typed/phrase expansion without approval. |
| **PERF-06-C3** | Defer BM25 computation and owned result materialization until final winners **only where formally proven safe**, preserving required returned scores and every error/validation obligation. | After C2; use winner-only work when explicit sort is independent of score; relevance sorting and other ineligible shapes keep required scoring. Define score-error precedence before editing code. |
| **PERF-06-C4** | Integrate and independently review C1–C3, run final deterministic/end-to-end correctness and resource gates, then **one approved warm qualification** for the integrated C series. | Final C gate; report the **incremental C gain over accepted A+B** separately from any cumulative PERF-06 change since PERF-05. |

**Dependency graph:** `PERF-05 (merged) → A1 → A2 → A3 → A4 (merged; targets not all met) → A5 → A6 (qualification/acceptance) → B1 → B2 → B3 → B4 (qualification/acceptance) → C1 → C2 → C3 → C4 (qualification/acceptance)`. A and B are architecturally separable concepts, but the default release order is sequential to keep one reviewed baseline and prevent overlapping format/executor migrations. Altering dependencies or PR topology requires a documented maintainer decision.

### Overarching execution and benchmark approach — retained from PERF-05

1. **Plan, then implement.** For every numbered implementation PR, independently freeze exact source anchors, complete architecture, allowed changes and out-of-scope paths, data ownership, errors and validation precedence, scores, resource/cancellation charges, expected tests, and condition→decision→STOP matrix following [DETAILED_PR_PLAN_AUTHORING_GUIDE.md](DETAILED_PR_PLAN_AUTHORING_GUIDE.md). Coding agents implement the specified design; they do not select alternatives or redefine contracts.
2. **Correctness-first implementation PRs.** A1–A3, B1–B3, C1–C3 perform focused unit/property/differential/integration tests using mocks, deterministic fake-world fixtures and adversarial inputs. Require independent review and green applicable CI before the next dependency. No real performance campaign, `perf record`, profiler, RustFS bootstrap, Tantivy or Lucene run is automatic during implementation PRs. Tests may exercise a local segment codec/writer when required; do not confuse correctness integration tests with timed benchmarking.
3. **Deep refactors and formats are allowed.** Quervant is pre-customer and not deployed; versioned segment redesigns, breaking internal interfaces and rebuilding indexes are legitimate. Do not impose customer migration or legacy-read compatibility as an unapproved requirement. Still preserve or expressly re-specify query/result semantics, data integrity, snapshot isolation, security, corruption detection, error timing, budget/cancellation, and recovery. Index bytes, index-build cost and memory are recorded separately from warm-query latency.
4. **Benchmark once at each subseries' final PR.** A4, B4 and C4 own consolidated **uninstrumented warm** query acquisition for that subseries against the latest accepted source, with predeclared primary lanes, absent/rare/K10/K100 guardrails, 10K/100K logical corpus where applicable, deterministic oracle, pinned source/build/config, CPU-affinity/readiness, controls, immutable dated results and defined STOP. Source changes after qualification invalidate source-specific claims.
5. **Reuse historical A when sound.** Prefer a previously **qualified, immutable, exact-source** warm baseline and run **only the new candidate B** with same-candidate B/B stability aliases, as PERF-05-C did. Verify workload/semantic equivalence, relevant format-specific effects, compiler/host conditions, time boundaries, control records and historical provenance before reporting **descriptive, unpaired** B/A ratios. No manufactured paired CI and no automatic A execution; if comparability fails, stop for an approved alternative study. The permanent prospective paired-A/B methodology is still available only with a separately approved acquisition and is not silently replaced.
6. **Fail closed and preserve negative evidence.** A failing control or oracle yields an immutable `INCOMPLETE` result and stops; no automatic retuning, block pruning, favorable selective rerun, changed host, threshold relaxation or overwritten artifact. New acquisition after failure requires explicit fresh authorization and separate result identity. All attempts, including failed ones, remain visible in review.
7. **Avoid irrelevant work.** No automatic RustFS start, full three-engine benchmarks, process-cold studies, profiling, Criterion, or full Rust QA repeated after doc/result-only commits. Run applicable real storage/format correctness tests when a substage actually changes those contracts; test fixtures and preflight must be tailored to the change. Profiling is diagnostic only when a separately defined question requires it.
8. **Review and promote deliberately.** A4/B4/C4 present accepted/rejected/inconclusive evidence and explicitly recommend or block adoption. A subseries baseline advances only after correctness/CI, warm qualification, and maintainer acceptance. Do not merge or promote solely because a target flag was favorable.

**Measurement semantics:** PERF-05-C used **B-only warm qualification** of `ee18ed63…` against the separately measured, verified Nov 22 historical Q arm, not same-session A/B and not CPU profiling; it retained an initial unstable `INCOMPLETE` result and a separately authorized `COMPLETE` run ([result `002`](../benchmarks/studies/perf-05/warm/results/quervant-perf05-b-only-warm-2026-11-23-002.json)). PERF-06 keeps that resource-conscious approach **when its prerequisite comparability proofs hold**. This section authorizes **no new acquisition by itself**.

## PERF-01 — Retained-key prefilter [DONE]

**Delivered behavior.** The unified searcher implements configurable retained-key duplicate checking. Its production default is `TopKDuplicateConfig { min_top_k: 32, strategy: Prefilter }`; `ExactSet` remains separately configurable. Below the configured Top-K threshold the existing bounded linear behavior remains available. The prefilter is a **negative filter only**: a definitely absent key can avoid a duplicate scan, but a possible match still requires exact checking. It must never permit duplicate live document keys, alter top-K ordering, or weaken resource/cancellation semantics.

**Implementation authority:** `crates/quervant-core/src/search/unified.rs` (`TopKDuplicateConfig`, `TopKDuplicateStrategy` and the owned candidate-admission strategy). **DONE describes the implementation**, as explicitly adopted for this milestone. It does **not** retroactively turn the original PR 15I-D3-B measurement branches into qualified performance wins, assert an unobserved current-head speedup, or complete BM-09. The historic D3-B and F1/F1.1/F1.2 blocked/rejected experiments remain recorded without rewriting their dispositions in [ROADMAP.md](ROADMAP.md) and [BENCHMARKING.md](BENCHMARKING.md).

**Resulting baseline rule.** PERF-02 and later must use a source revision whose actual duplicate configuration is declared and verified. Record the default prefilter threshold and any experimental override, and compare like-for-like settings unless the override is the explicit treatment under study.

## PERF-02-A — Quervant warm A/B benchmark readiness [DONE — IMPLEMENTATION]

**Scope:** Extend the merged BM-10 direct runner with a dedicated `benchmarks/studies/perf-02/warm/` family, exactly two Quervant production-default arms (`A` baseline and `B` candidate), each bound to an explicit 40-hex immutable Git commit. A and B are separately compiled with identical release/locked settings, isolated target directories, independent prepared index paths, shared semantics and a common independent correctness oracle. The historical PR15I strategy feature and environment overrides are disabled; PERF-01 remains part of both source revisions' actual production defaults.

**Required framework gates:** preserve BM-10's existing 12-block/2-slot randomized schedule, A/A readiness, warmups, 10K/100K × absent/rare/medium/common × K10/K100 matrix (16 warm lanes), paired whole-block estimator and bootstrap uncertainty, retained raw samples, immutable artifact naming, exclusive result publication, source/host provenance, and fail-closed preparation-cache fingerprinting. No cross-engine binaries or unnecessary startup/throughput qualifications. All framework tests use stubs/mocks; no synthetic timing is presented as a real performance result.

**Host sanity boundary (stage-only):** The same-source A/B configuration pins both arms to the accepted production revision and prepares two separately compiled executables and four distinct committed indexes. On the benchmark host, the operator may run `validate` and `stage`, which checks all 16 declared lanes in both arms with **untimed** correctness oracles. **No `quervant-bench run`, A/A control acquisition, shortened campaign or timed A/B samples are authorized as part of PERF-02-A.** The coding agent was instructed to abort the mistakenly initiated full campaign; do not resume it. Host-stage evidence, if separately collected, must be reported as such, not as a statistically qualified performance result. See the [corrected handoff](pr-artifacts/perf-02-a/REAL_HOST_HANDOFF.md).

**Closeout decision:** **DONE — implementation**, by maintainer direction. The required implementation scope is the reusable warm A/B study, pinned build/prepare path, deterministic framework checks and a bounded stage-only host sanity procedure. A full real-host timed A=A run is **not** an exit criterion. This status does not independently assert a successful host-stage run or final CI jobs without corresponding recorded evidence; report those separately if needed. The first authorized full A/B campaign belongs to PERF-02-B, after a candidate and predeclared measurement contract exist.

## PERF-02-B — Residual sort-value processing [MERGED — PROFILING BLOCKED, PR #116; HISTORICAL RECORD]

**Hypothesis.** After eliminating much of duplicate-key checking, repeated sort-value access, validation, comparisons and sort-key construction may account for the next material portion of candidate-processing cost. The existing five-run D3-A-F2 attribution measured **steady-candidate child shares** for sort views of 23.83% (100K medium/K100), 17.58% (100K common/K100), and 26.26% (100K common/K10). These percentages are **not** end-to-end latency shares or proven removable work, and they predate the fully configured prefilter baseline. [D3-A-F2 five-run data](pr-artifacts/pr-15i-d3a/fixup-f2-five-run-performance.md).

**Prior work to reuse.** PR 15H-B investigated a borrowed keyword sort view with late owned tuples and recorded locally qualified improvements; its implementation and review status must be audited on the exact new baseline before designing anything overlapping. Do **not** implement that same borrowed-`&str` technique a second time, infer that its earlier measurement is a current-head gain, or broaden its eligibility by default. [PR 15H-B qualification](pr-artifacts/pr-15h-b/qualification.md).

**PERF-02-B scope and engineering principle:** **PERF investigations are bounded, bottleneck-driven engineering efforts.** Profiling identifies material contributors to *end-to-end warm-query latency* in the **already identified sort-value processing path**, not a new general search-engine profiling exercise. Optimization work proceeds only when a clearly identified change offers a material, defensible potential benefit. **Microbenchmarking, instruction-level tuning, machine-code instruction ordering, compiler-flag experimentation, and iterative trial-and-error optimization are not objectives.** When the evidence does not justify a bounded implementation, the investigation terminates and the roadmap advances.

**Execution-path boundary:** Focus on `UnifiedSearcher::collect_mixed()` → `consider_borrowed_keyword_candidate()` and the relevant `ColumnReader::keyword_sort_view()` borrowed/fallback paths, sort comparisons, and conditional owned tuple materialization. Include the ordinary owned `sort_tuple_for_doc()` fallback to understand eligible versus fallback traffic. Heap behavior, duplicate detection, and document-key resolution may be recorded **only as nearby context**, not independently optimized under PERF-02-B; postings/scoring, general query planning, heap redesign (PERF-03) and reader caching (PERF-04) are outside this investigation.

**PERF-02-B investigation contract (fixed bounds):**

1. **Establish the warm baseline and denominator.** Inspect existing PERF-01/PR 15H-B behavior and profile the current production Quervant sort-processing path on **100K medium/common at K10 and K100**. Retain absent/rare and 10K cases as cheap contextual/regression guards. Use uninstrumented end-to-end warm latency as the performance reference, not a target for general profiling. Preserve the production default: K10 linear duplicate detection, K100 P2 prefilter.
2. **One focused profiling campaign.** Attribute the path's approximate **exclusive CPU share of whole-query execution** and count candidates examined, path eligibility, borrowed-view usage, legacy fallbacks, rejected-before-materialization candidates, owned sort tuples, and relevant comparisons. Profile at subsystem/function level using sampling and low-overhead aggregate counters; distinguish inclusive/exclusive costs and mandatory validation from plausibly removable work. No per-candidate nanosecond timers or attempt to reconcile every instruction.
3. **At most one consequential diagnostic follow-up.** If the first profile reveals a *material* sort-path hotspot but leaves two plausible causes unresolved, authorize **one narrowly targeted** additional measurement. Criterion microbenchmarks are optional and only when they can resolve that bounded engineering decision. Do not iterate through speculative small changes, repeated microbenchmarks, assembly inspection, branch-predictor tuning, instruction scheduling, or nanosecond-level savings.
4. **Apply a materiality gate before designing code.** Pursue an optimization only if a specific, bounded change has a credible opportunity for **approximately 5% or greater improvement in whole-query warm latency**, preferably more, on representative primary lanes without unacceptable guardrail risk. This ~5% is an *investigation heuristic*, **not** an automatic adoption threshold or a fabricated measured benefit. Predeclare actual statistical acceptance/guardrail criteria separately before any candidate A/B acquisition. A function's high local percentage alone does not prove a removable end-to-end benefit.
5. **Terminate deliberately.** End this investigation with exactly one of `OPTIMIZE` (one named, bounded candidate plus separate design and authorization for implementation), `NO-OPTIMIZATION-REQUIRED` (sort path is no longer material or savings do not justify cost/risk), or `BLOCKED` (precise missing evidence). **Do not implement speculative optimizations to complete the PR.** If a later approved candidate is implemented, evaluate it with the independent, **uninstrumented** `perf-02/warm` A/B study; accept or reject on predeclared whole-query warm performance, not microbenchmark wins. An unsuccessful candidate does not authorize an unbounded series of alternate variants.

**Explicit stop rule:** One focused baseline profile, at most one diagnostic follow-up, and one defensible optimization decision. Stop rather than chasing diminishing nanosecond-scale effects. With PERF-02-B now reporting `BLOCKED`, the next prioritized **new investigation** is PERF-05 physical execution; do not turn PERF-02-B attribution recovery into another campaign.

**Tantivy architectural comparison (source-only; conditional future option).** Tantivy 0.25.0 selects segment-local top-K string-sort candidates by numeric fast-field term ordinal and defers decoding retained strings until segment harvest. Quervant's current `COLUMNS` v1 Keyword representation is per-document variable-length UTF-8 with offset lookup and per-candidate validation; it has no verified equivalent doc-to-ordinal FAST mapping. A Tantivy-style representation is **not a drop-in PERF-02-B comparator fix** and may require a separately approved representation/format, validation and compatibility design. The single qualified 11.6% sampled sort-path CPU lane does not establish removable CPU time or a material warm-query gain; the three remaining lanes are attribution-blocked. Preserve `PERF02B_BLOCKED`, perform no further profiling under this PR, and treat ordinal-based ranking only as a **source-evidenced future hypothesis**, subject to new authorization and evidence. See [PERF-02-B architecture evidence](pr-artifacts/perf-02-b/PROFILE_REPORT.md#11-architecture-evidence-only--tantivy-ordinal-sorting).

Any eventual PERF-02 optimization must preserve byte-exact sort semantics, null/missing/multivalue handling, ties, return scores, ordered keys, cursor/PIT consistency, snapshot immutability, corruption detection, error precedence, work/memory accounting and cancellation. A segment-format change is outside PERF-02 unless separately approved.

## PERF-03 — Heap and remaining candidate processing [DEFERRED — EVIDENCE REQUIRED]

**Hypothesis.** Heap comparisons, worst-candidate checks, replacements and ownership transitions may remain expensive after PERF-01/02. D3-A-F2 recorded heap compare/update steady-child shares of 3.71%, 4.21% and 6.40% in the same three 100K primary lanes. Its separate intermediate matched/scored collection region was below the original materiality gate, and steady candidate materialization was often zero; **do not promote those regions to a major hotspot without fresh evidence**. [Attribution report](pr-artifacts/pr-15i-d3a/fixup-f2-five-run-performance.md).

**Deferred investigation, only if reactivated:** number of candidates examined versus admitted, replacement frequency, key/sort allocation and retention, heap comparison cost, candidate/segment work counters, and any interaction with the prefilter and PERF-02 changes. Use source-observed, non-overlapping cost buckets. **Do not launch profiling or replace the heap based on the historical 3.71–6.40% steady-candidate-child shares alone**: these are not end-to-end percentages, and the cost may already be too small to warrant a change. Reopen only after new credible whole-query evidence supports material potential benefit.

**Guardrails:** no duplicate bypass; preserve complete `total_hits`, exact ordering and ties, failed-admission atomicity, budget/peak accounting, cancellation, and corruption detection. Earlier candidate/materialization and DOC_KEYS-borrowing attempts failed important gates; do not relaunch them unchanged. If the marginal improvement is not material relative to measurement uncertainty and engineering risk, record `NO-OPTIMIZATION-REQUIRED`.

## PERF-04 — Reusable query state and reader access [HISTORICAL; FOLLOW-UPS IN PERF-07]

**Current ownership:** the remaining selective-projection and snapshot-live opportunities are now PERF-07-A and PERF-07-C. The original investigation rationale below is retained; it does not authorize an additional PERF-04 implementation series.

**Hypothesis.** Recreating validated geometry, per-query metadata and selected-document access structures, or expensive reopen/mutation-state work, may be avoidable in a source- and snapshot-safe way. This requires a clear lifetime/ownership model rather than simply widening a cache.

**Reuse and previous evidence:** PR 15G-A explored immutable column geometry caching; PR 15G-B explored validated lazy STORED/DOC_KEYS offsets, both with recorded favorable local performance evidence and separate completion gates. First inspect which pieces actually exist in the accepted production source and which are test-only or unmerged; **do not duplicate an already delivered cache or assume its historical status is current acceptance**. [Column geometry](pr-artifacts/pr-15g-a/performance-qualification.md) · [reader offsets](pr-artifacts/pr-15g-b/performance-qualification.md).

**Short source audit first; no broad profiling by default:** verify in the accepted baseline that retained `ColumnGeometry` and lazy validated STORED/DOC_KEYS offset directories are already implemented; distinguish query-local from shared immutable state. Then inspect only remaining repeated column/dictionary/record setup, selected-document access, snapshot open/refresh and relevant local/remote cache behavior. State one demonstrably unaddressed, material candidate or terminate with `NO-OPTIMIZATION-REQUIRED`. Do not rebuild previously delivered PR 15G-A/B optimizations or assume their historical speedups recur. Only a separately justified material source finding can authorize one targeted follow-up measurement.

**Required design before any optimization:** specify source/segment/generation/format trust roots, immutable cache ownership, exact resource charging/eviction, safe fallback, corruption of **unselected** records, legacy-format parity, remote RustFS compatibility, and error-order/cancellation behavior. Changes to persistent offsets or segment formats require their own versioned compatibility approval. No silent validation short circuit.

## PERF-05 — Physical execution and postings work [MERGED — PR #117; HISTORICAL RECORD]

**PERF-05-A whole-pipeline reassessment (complete):** [Initial source audit](pr-artifacts/perf-05/PERF05A_SOURCE_AUDIT.md) established the active `UnifiedSearcher` path, and [the authoritative Tantivy/ownership/complexity comparison](pr-artifacts/perf-05/PERF05A_PIPELINE_COMPARISON.md) identifies demonstrable redundancy. A strict one-term posting iterator repeatedly binary-searches the very same postings list through `evaluate_unified` → `LeafData::matches`, and the pipeline constructs full-M `BTreeSet`/`BTreeMap`/`Vec` intermediates and re-traverses postings for scores. Separately, snapshot live metadata is scanned O(N) several times. **The next objective is to remove these proven sources of waste through small, correctness-preserving changes**, not to obtain a pre-change CPU-cost estimate. The historic D3-A-F2 intermediate-region measurements (0.230869 ms/1.23% medium/K100, 0.987877 ms/2.21% common/K100) cover only one disjoint region, cannot dismiss all pipeline inefficiency, and are not estimates of future gain.

**PERF-05 executed disposition (supersedes the original plan):** All **B1–B5** implementations were completed with focused, correctness-first testing and independent review on [PR #117](https://github.com/yduchesne/quervant/pull/117), now merged. **PERF-05-C** used a final **B-only warm acquisition with historical, unpaired A comparisons**, not the originally described contemporaneous A/B or CPU profiling. The first B/B attempt failed one stability lane and remains immutable `INCOMPLETE` ([result `001`](../benchmarks/studies/perf-05/warm/results/quervant-perf05-b-only-warm-2026-11-23-001.json)); a separately authorized second run qualified **16/16 B/B lanes, 4/4 primary improvement targets, 12/12 guardrails** ([result `002`](../benchmarks/studies/perf-05/warm/results/quervant-perf05-b-only-warm-2026-11-23-002.json)). These are between-session descriptive improvements without paired intervals. No profiling or RustFS acquisition was required for PERF-05-C. The original investigation questions and negative-evidence notes below are retained as **historical design context**, not still-pending PERF-05 work.

**Original investigation question (now audited):** Does the present high-hit exact-term execution pipeline perform materially avoidable intermediate work? Inspect `crates/quervant-core/src/search/execute.rs` (`TermPostings`, `match_set`, `score_segment`, `evaluate_lexical_with`) and `search/unified.rs::collect_mixed`, especially postings → matched `BTreeSet` → scored `BTreeMap` → result `Vec` → final candidate retention. Separate exact-count/predicate/validation/budget work that must continue from avoidable intermediate allocations or traversals. The goal is a **bounded, source-evidenced physical execution opportunity affecting end-to-end warm latency**, not general profiling of the search engine.

**Mandatory negative-evidence reconciliation before proposing anything:** The historical [architecture/evidence index](PERF_OPTIMIZATION_PLAN.md) records rejected/rolled-back PR 15G-C/D, PR 15H-A/A2 streaming/linear candidate work, and PR 15I-C physical executor. Read their concrete acceptance failures (notably low-hit regressions and correctness/resource gates) and state **what substantially different mechanism** would avoid repeating them. No existing candidate can be revived unchanged, and no "try a different collection type" implementation is authorized by source inspection. If a proposed refactor cannot preserve correctness, logical work/memory budgets, error precedence or low-hit behavior, stop and redesign or reject **that refactor**; absence of an estimated ≥5% gain is not itself a reason to retain source-proven duplication.

**Hard invariants:** exact `total_hits`, sorted results/ties, complete predicate evaluation, corruption detection even in unselected data as required, duplicate-key checks, budgets and logical resource charging, cancellation, scoring returned hits, cursor/PIT and snapshot stability, low-hit guards, and safe fallback for other query shapes. **Do not assume** that a scoring shortcut (including block-max/WAND) applies to an exact-count, explicit-string-sort workload.

**Deferred PERF-05 subproblems (not part of the first investigation):** block-oriented postings/skips, compression/SIMD, new fast-field/dictionary layouts (including ordinal keyword sorting), index footprint and local/RustFS access strategy. These are **independent architectural questions**, not a single rewrite. Any index-format change, mmap assumption, remote-range strategy or migration requires separate validation, compatibility, correctness and RustFS portability approvals. Historical compact-dictionary/persistent-offset approaches that failed whole-index or sparse-query gates cannot be reused without a materially new design.

**Standalone conditional feasibility — ordinal sorting (third in priority):** Tantivy 0.25.0 ranks per-segment string fast-field values by numeric ordinals and decodes retained strings later. Quervant currently uses variable-length UTF-8 keyword values with per-candidate validation; no matching ordinal mapping is proven. A later **source-only** study must consider ordered dictionary representation, per-document lookup, byte-exact cross-segment semantics, null/missing/multivalue handling, corruption/error precedence for unselected records, work/memory budgets and legacy-segment/remote compatibility. This is *not* an approved PERF-02-B optimization, nor an approval to change any persistent format. See [PERF-02-B source comparison](pr-artifacts/perf-02-b/PROFILE_REPORT.md#11-architecture-evidence-only--tantivy-ordinal-sorting).

## Measurement and decision contract for PERF-02 onward

**PERF-06 interpretation:** the prospective paired-A/B rules below apply when an A/B study is explicitly chosen; PERF-06's default resource-conscious qualification is the separate B-only/B-B-with-verified-historical-A approach defined above. Do not blend estimators or infer causality from cross-run medians.

1. **Use BM-10's direct methodology, not abandoned BM-09 acceptance.** Use the current production default as A (including PERF-01), a properly versioned prospective candidate study and controlled source/build/workload/host context. Ensure the needed benchmarking implementation and actual qualification evidence are available for this particular study before any adoption; BM-09 archival receipts/attestations or a BM-09 completion gate are **not** prerequisites. Do not alter an earlier benchmark configuration or claim synthetic data are real evidence.
2. **Define each warm optimization experiment before timing.** PERF-02-A provides a **prospective paired A/B** facility, while PERF-05-C demonstrated a dedicated **B-only + B/B stability + immutable historical A** facility. PERF-06-A4/B4/C4 must each select and document one legitimate methodology and create a new named/versioned configuration with pinned source identities; never reuse an unrelated study's name/UUID or imply an old baseline still matches a new workload. Freeze target lanes, guardrails, estimator, controls and STOP rules before acquisition.
3. **Predeclare the warm selection contract before timing.** A is the latest accepted source immediately before the particular change (including all earlier accepted PERF subseries); B adds only the new candidate. Record exact Git SHAs, compiler/build options, host, corpus, warm lanes, selectivity/Top-K guards, schedule, estimator, statistical/stability thresholds and readiness/stop rules. Require an independent correctness oracle and **appropriate equivalent-build controls**: A/A for prospective paired A/B; B/B for candidate-only runs against historical A. Only qualified warm-query observations enter the decision, and a historical decision is explicitly descriptive.
4. **Use the estimator belonging to the approved experiment.** For prospective, contemporaneous A/B, randomize and position-balance both arms in the same blocks and use paired block ratios/bootstrap intervals; never manufacture pairing or apply selective pruning. For **B-only** historical reference, qualify independently measured B using B/B controls, preserve every attempt, and compute historical-relative ratios from independently validated absolute medians **only for comparable workloads**; label them unpaired and report **no historical paired CI or causal attribution**. Document context differences and any comparability blocker, and stop when it fails.
5. **Protect correctness and negative cases.** Test absent/rare/medium/common selectivity, K boundaries, missing and duplicate keys, corruption in selected/**unselected** records, tombstones, refresh/merge/reopen, PIT/cursor pagination, typed/JSON/geo/aggregate fallbacks, saturation, overflow, cancellation and memory budget release. Reject a faster result that violates any nonnegotiable semantic boundary.
6. **Preserve versioned configuration and result JSON.** Store each immutable configuration at `benchmarks/studies/<family>/<regime>/configurations/` and its non-overwriting result JSON in the sibling `results/` directory, following the [permanent naming convention](BENCHMARKING.md#permanent-study-directory-hierarchy). Preserve raw samples, arm/source/host context, A/A outcomes, the warm analysis, uncertainty and acceptance decision. Read-only `analyze` may recalculate statistics from the stored sample data; `report`/`replay` only render saved analysis. No repeated independent certification replay, sealed evidence, third result artifact or fresh timing is required for this presentation/reanalysis. Never overwrite existing evidence or substitute synthetic controls for a real campaign.
7. **Choose query optimizations solely by qualified warm effects.** Each PERF query-optimization PR must end with `ACCEPTED`, `REJECTED_ROLLED_BACK`, `INCONCLUSIVE`, `NO_OPTIMIZATION_REQUIRED`, or `BLOCKED`, grounded in correctness, resource/safety checks and **predeclared warm query improvement/guardrail criteria**. Cold-start latency and `index_open_ns` are **separate diagnostics**, not tie-breakers, compensating benefits or positive evidence of warm optimization value. Report any cold regression or explicit operational limit breach for separate review; do not silently suppress it. A project targeting startup/reader-initialization overhead specifically must define a **different** measurement/acceptance contract; it cannot be relabeled a query optimization. Include actual commands, tested revision and proof of restoration where relevant. Do not auto-promote or selectively rerun to seek a favorable outcome.

The [benchmark methodology](BENCHMARKING.md) is normative for terms such as lane, arm, block, slot and sample, balanced scheduling, failure classification and symmetric pruning. **Its previous experiment's number of blocks, samples and arms is not automatically the new PERF protocol.** The current design and acceptance standards also follow [TESTING.md](TESTING.md) and [DETAILED_PR_PLAN_AUTHORING_GUIDE.md](DETAILED_PR_PLAN_AUTHORING_GUIDE.md).

## Historical findings and non-duplication index

| Earlier work | Relevance to this milestone | Constraint |
| --- | --- | --- |
| [PR 15I-D3-A-F2 attribution](pr-artifacts/pr-15i-d3a/fixup-f2-five-run-performance.md) | Candidate duplicate and sort/heap subcosts localized | Old source and sampled child shares; remeasure after PERF-01 |
| [PR 15I-D3-B history](ROADMAP.md) | Prefilter experiments, control requalifications and early negative results | PERF-01 DONE is an implementation status, **not** a rewrite of the earlier verdicts |
| [PR 15H-B borrowed sort key](pr-artifacts/pr-15h-b/qualification.md) | Prior sort-value optimization with local qualification | Reuse/audit; do not repeat unmodified |
| [PR 15I-D1-F DOC_KEYS borrow](pr-artifacts/pr-15i-d1-f/execution-status.md) | Candidate ownership approach rejected and rolled back | Do not retry unchanged |
| [PR 15I-D2-A late scoring](pr-artifacts/pr-15i-d2a/execution-status.md) | Measured scoring cost low priority | Do not schedule late scoring without new evidence |
| [PR 15I-C physical executor](pr-artifacts/pr-15i-c/closeout.md) | Rejected and retired | Materially new design + explicit approval required |
| [PR 15G-A/B reader-state work](PERF_OPTIMIZATION_PLAN.md) | Favorable earlier cache/offset investigations | Audit accepted source and remaining gates before reuse |
| [PR 15H-E compact dictionary](pr-artifacts/pr-15h-e/decision.md) | Section-level size reduction failed whole-index gates | Whole-index and low-hit acceptance required |

## Milestone exit and documentation rules

`v0.1-perf` is **not DONE** merely because PERF-01 and PERF-05 have been merged. An approved set of remaining investigations must receive reviewable dispositions. Each adopted A/B/C subseries must satisfy independent correctness, **same-run stability controls and the chosen approved warm qualification methodology**, applicable pinned-toolchain/coverage/CI and relevant storage tests, immutable data, and read-only reanalysis. A qualified **historical B-only** comparison does not equal a same-session paired A/B result. RustFS is required only for work whose affected storage/remote contracts justify it, not automatically for unrelated query or documentation changes. Cold-start and index build metrics are separate diagnostics. Preserve failures and no-change outcomes without relabeling them.

Advance each table status only after its required gate and human review. Keep `docs/ROADMAP.md` and this register aligned at milestone boundaries; leave earlier immutable qualification and historical PR reports unchanged.

## PERF-06-B1 amendment (current status, 2026-11-24)

> **Superseding status note.** A6 is user-accepted and merged (PR #125); the A6
> numerical misses recorded above remain unchanged and are not relabelled. An
> approved B1 execution plan now exists
> ([detailed plan](pr-artifacts/perf-06-b/PERF06B1_DETAILED_PLAN.md)) and the
> implementation is recorded in
> [the B1 execution report](pr-artifacts/perf-06-b/PERF06B1_EXECUTION_REPORT.md).
> B1 now delivers the persistent segment representation, bounded local access and
> the snapshot-wide numeric map foundation; **B2 owns collector adoption**, B3
> owns document/duplicate identity and B4 owns the warm qualification. B1 is not
> an accepted or measured performance win.

B1 does not run or re-label any A6 acquisition, does not change the benchmark
framework, thresholds or configurations, and does not claim latency, RSS or
whole-index size improvements. Its evidence is correctness, exact wire bytes,
structural size formulas and real local/remote lifecycle integration.

## PERF-06-B2 amendment (current status, 2026-11-25)

> **Superseding status note.** B1 is accepted and merged (PR #126, merge commit
> `3cb1cbdff4c3bc7bbc1cae1c4e92c5cb44ca95cc`; the reviewed B1 executable source
> `ad66e5e833616bafaaa97e15d89cdc511d715868` is an ancestor). Its unfavorable or
> structural-only evidence is unchanged. B2 implements the collector adoption of
> the B1 foundation per
> [the B2 detailed plan](pr-artifacts/perf-06-b/PERF06B2_DETAILED_PLAN.md) and
> records results in
> [the B2 execution report](pr-artifacts/perf-06-b/PERF06B2_EXECUTION_REPORT.md).

B2 ranks eligible strict single-term single-field `Keyword` sorts by
snapshot-wide numeric ordinals in the existing global Top-K heap, with raw-UTF-8
value order, missing/null placement, logical-key ties, exact `total_hits`, score
bits, projections, duplicate checks, resource admission and owned string cursor
tuples preserved. Ineligible shapes and B1 `NotAvailable` outcomes keep the
original string/typed path; B1 corruption/cancellation errors remain typed. B2
changes no index bytes, storage, public query/cursor contract, CI topology or
benchmark configuration, and performs no timing acquisition. **B2 is not a warm
performance, footprint or RSS result.** B3 (document identity) and B4 (cumulative
correctness plus separately approved warm qualification) remain pending; the A6
remote-compaction publication residual is unchanged.

## PERF-06-B4 amendment (current status, 2026-11-25)

> **Superseding status note.** B2 is accepted and merged (PR #127, merge commit
> `ce7dea12c0f8f84fdc3a80306083e38c8df30ce2`), and B3 is accepted and merged
> (PR #128, merge commit `d660ca9f487d5c54363d790a240abb7da30af245`; the reviewed
> B3 executable source `52d7e69f40759f27be79434118c47171b06702b7` reaches `main`
> unchanged, with only documentation/evidence commits after it). Their evidence is
> unchanged. B4 then ran **one** paired cumulative warm qualification of B1+B2+B3
> against the last accepted pre-B1 source, per
> [the B4 detailed plan](pr-artifacts/perf-06-b/PERF06B4_DETAILED_PLAN.md), with
> results in [the B4 execution report](pr-artifacts/perf-06-b/PERF06B4_EXECUTION_REPORT.md).

B4 is a **measurement/qualification** PR: it adds no engine optimization. Its only
product change is a narrow, PERF-06-only benchmark-tool capability that preserves
real host-load observations (`policy.readiness.mode="advisory"`, creation-only
`prepare --readiness-advisory`) while leaving the original 25%/2% ceilings, the
structural host prerequisites and the A/A equivalence control fully binding for
every other family and every historical configuration.

Acquisition identity: configuration
`quervant-perf06b4-paired-warm-2026-11-25.json` (`4608c79a-c5a3-4d24-bec9-4ad61cd7bd94`),
A `480a77e78c6897e05cb7ceb76b01434974b82ec6` vs B `d660ca9f487d5c54363d790a240abb7da30af245`,
16 warm lanes, 12 randomized paired blocks × 2 slots × 5+20, seed `20261122`,
10,000 whole-block bootstrap, `exclude_blocks={}`; one result
`quervant-perf06b4-paired-warm-2026-11-25-001.json` (`run_id`
`86fe9601-2574-4335-a673-63de7d0dcc26`), status `COMPLETE`, 16/16 A/A PASS, all
per-sample oracles exact, host readiness observed `clear` at every checkpoint
(informational).

Frozen B4 policy applied to the stored, unrounded values: **4/4 primaries** passed
(`100000/{common,medium}/k{10,100}`: +24.873% to +35.819%, each `IMPROVED` with a
positive lower CI bound) and **12/12 guards** passed (worst point −2.685%, worst
lower bound −3.570%, all inside the −10% bound). Disposition:
`PERF06_B4_QUALIFIED_TARGETS_MET_REVIEW_REQUIRED`.

The observed effect is **cumulative B1+B2+B3 on this host/configuration**, per
lane; it is not a universal Quervant speedup, not a cross-engine ranking and not a
per-stage causal attribution. The small absent/rare regressions (within ~2.7%) stay
reported. Writer/commit/reopen/byte differences are descriptive untimed
diagnostics, not warm latency and not a compaction or RSS result. **G10 remains
maintainer-owned:** B4 does not merge, does not promote the B-series baseline, does
not start PERF-06-C1, and leaves the historical 15H-C / 15I-D1-F rejections and the
A-series outcomes intact.


## PERF-06-C1 documentation-only handoff (2026-11-25)

B4 is **accepted and merged** in [PR #129](https://github.com/yduchesne/quervant/pull/129) at `main@8c9f51f311afa5b327f70432e32c0f6f5c205eab`. Historical B4 execution notes above retain their original contemporaneous `G10 OPEN` wording and are not rewritten as if acceptance preceded review.

The maintainer selected a **documentation-only C1 PR**, rather than a coding-agent plan for a non-implementation stage. [The C1 physical-execution contract](architecture/PERF06C_PHYSICAL_EXECUTION_CONTRACT.md) freezes strict-term/keyword Top-K eligibility, request-local dispatch, B1–B3 reuse, exact-count and score obligations, virtual accounting/error ordering, optional-fallback rules, and the safe-deferred-scoring proof boundary. [The C1 source audit](pr-artifacts/perf-06-c/PERF06C1_SOURCE_AUDIT.md) reconciles the current accepted strict-postings path against rejected PR 15H-A/A2 and 15I-C. **No C1 runtime/test change or warm benchmark is claimed.**

C2 remains the first executor implementation PR, C3 is a separate guarded scoring implementation, and C4 is the next performance qualification. C1 approval/merge is maintainer-owned; the C1 draft does not authorize a coding agent to implement C2 or C3 without separate detailed plans and acceptance.

## PERF-06-C2 implementation status (2026-11-25)

C2 is **implemented on a draft branch** (`dev/perf06-c2-physical-executor`) from
the approved plan [PERF06C2_DETAILED_PLAN.md](pr-artifacts/perf-06-c/PERF06C2_DETAILED_PLAN.md),
with the executed evidence in
[PERF06C2_EXECUTION_REPORT.md](pr-artifacts/perf-06-c/PERF06C2_EXECUTION_REPORT.md).
The strict-term physical route, the in-place scored-posting handoff, the preserved
virtual memory admissions, the B1/B2/B3 reuse and the K+1 cursor behavior are
implemented and covered by new crate unit tests, a new `FsDirectory`
integration suite and the retained B1/B2/B3 regressions.

C2 is **not merged**, **not performance-qualified** and makes no claim about warm
latency or low-hit codegen neutrality. C3 has not started; C4 remains the only
stage authorized to run the incremental warm qualification against the accepted
A+B baseline. Independent review and maintainer merge remain open (G10).

## PERF-06-C2-F1 test/evidence fixup (2026-11-26)

C2 remains **implemented on draft PR [#131](https://github.com/yduchesne/quervant/pull/131)**
(branch `dev/perf06-c2`), unmerged. The independent-review follow-up
[PERF06C2F1_DETAILED_FIXUP_PLAN.md](pr-artifacts/perf-06-c/PERF06C2F1_DETAILED_FIXUP_PLAN.md)
was executed and its results are in
[PERF06C2F1_EXECUTION_REPORT.md](pr-artifacts/perf-06-c/PERF06C2F1_EXECUTION_REPORT.md):
the actual B3 allocation refusal, the exact P05/I08 resource boundaries, the new
C2-U12 corruption/precedence test and the corrected test inventory are verified,
while three prescribed fixtures are contradicted by the accepted source (physical
segment order is content-addressed; `grp/common` postings are compact-short
positional), so the C2-U21 boundary table, the U17 no-eager-binding refinement and
the U12 posting-mutation rows are blocked pending a maintainer fixture amendment.
Disposition: `PERF06_C2_F1_STOPPED_PLAN_AMENDMENT_REQUIRED`.

Production execution semantics are unchanged, local stable/MSRV QA and both
coverage gates pass, and **no performance claim** is made. C3 has not started; C4
remains the only stage authorized to run the incremental warm qualification against
the accepted A+B baseline. Independent review and maintainer merge remain open.

## PERF-06-C2-F1-A2 closeout (2026-11-26)

C2 remains **implemented on PR [#131](https://github.com/yduchesne/quervant/pull/131)**
(branch `dev/perf06-c2`), open and unmerged. The approved
[A2 closeout plan](pr-artifacts/perf-06-c/PERF06C2F1_A2_CLOSEOUT_PLAN.md) finished the
F1/A1 closeout: the pre-existing certificate test-counter interference is **closed by
repair** (thread-local test observation with a deterministic sibling-thread regression,
red-first proof retained), and every frozen C2 acceptance case was re-executed on
immutable source — U17, U21, U12 (nine rows), P05 and I08 — together with the retained
inventories (24/5/9/39, nine reader tests) and all local QA, with coverage at
93.33 % / 92.91 % lines. Results:
[PERF06C2F1_A2_EXECUTION_REPORT.md](pr-artifacts/perf-06-c/PERF06C2F1_A2_EXECUTION_REPORT.md).

Normal-build runtime source is unchanged. **G7 remains blocked** solely on the human
decision about exactly 81 whitespace diagnostics in 41 unchanged frozen artifacts
(A2's own range is 0); disposition
`PERF06_C2_F1_A2_ACCEPTANCE_EXECUTED_G7_BLOCKED_WHITESPACE_DECISION`. No performance
claim is made: C3 has not started and C4 remains the only stage authorized to run the
incremental warm qualification against the accepted A+B baseline. Independent review
and maintainer merge remain open.

## PERF-06-C2 merged and PERF-06-C3 implemented (2026-11-26)

**C2 is merged.** PR [#131](https://github.com/yduchesne/quervant/pull/131) is
`MERGED` at `main@6bc977e6a26c183609b7ca53eca51d3ab09ce337` (merged
2026-11-26T23:00:00Z, reviewed head `da033ff19b3facd4f0a5319506a64e658156e93f`).
The earlier sections in this file that describe C2 as open/unmerged, and the
pre-merge G10/whitespace wording in the C2 artifacts, are retained verbatim as
contemporaneous history; they are not current PR-state assertions.

**C3 is implemented on a draft, unmerged branch** `dev/perf06-c3`, built from
`B` exactly. Plan:
[PERF06C3_DETAILED_IMPLEMENTATION_PLAN.md](pr-artifacts/perf-06-c/PERF06C3_DETAILED_IMPLEMENTATION_PLAN.md);
report and evidence:
[PERF06C3_EXECUTION_REPORT.md](pr-artifacts/perf-06-c/PERF06C3_EXECUTION_REPORT.md).

- **Proof boundary.** C3 defers BM25 only under a request-local, read-only
  certificate over immutable prepared statistics: `n > 0`, `df > 0`, `df <= n`,
  finite `avgdl` in `[2^-64, 2^64]`, finite prepared IDF in `[0, 64]`. Under
  those (sufficient, not necessary) bounds every valid decoded positive posting
  yields a finite nonnegative score, so only the `K` returned hits are scored —
  through the unchanged `FieldStats::bm25_score` and the same `+ 0.0`
  accumulator, bit-equal to eager. C2 eligibility and the `M > K + 1` guard are
  byte-identical; an unproven statistic keeps eager C2 and every originally
  ineligible shape keeps Legacy.
- **Unchanged.** Full posting validation, exact `total_hits`, `N`/scanned work
  charges, virtual matched/scored admissions and release order, B1/B2/B3
  validation, duplicate policy, fallible key/sort materialization for every
  competitive provisional entry, cursor and projection. No new format, public
  API, dependency or runtime telemetry. The physical heap entry grows by one
  `u64` word (136 → 144 bytes); the logical charge formulas are unchanged.
- **Evidence.** Red-first proof (40 → 3 scorer calls), 17 new unit tests and 3
  real `FsDirectory` integration tests, exact old C2 eager regressions retained
  (24/5/9), broader inventories 52 (`--lib c2_`) and 12 (`perf06_c2_physical`),
  stable 1.98.1 and MSRV 1.85.0 format/clippy/tests in both feature regimes, and
  coverage 93.85 % / 93.54 % lines against the 85 % floor.
- **No performance sample.** **C4 has not started.** C4 remains the only stage
  authorized to run the integrated incremental A+B→C warm qualification
  (including absent/rare lanes and the entry-layout/codegen guard) and to report
  the cumulative series. C3 must not be marked DONE and no baseline may be
  promoted before G10 maintainer acceptance.

## PERF-06-C3-F1 acceptance repair (2026-11-26)

Acceptance repair and evidence closeout for PR
[#132](https://github.com/yduchesne/quervant/pull/132). Plan:
[PERF06C3F1_DETAILED_FIXUP_PLAN.md](pr-artifacts/perf-06-c/PERF06C3F1_DETAILED_FIXUP_PLAN.md);
report:
[PERF06C3F1_EXECUTION_REPORT.md](pr-artifacts/perf-06-c/PERF06C3F1_EXECUTION_REPORT.md).

- **Production source is byte-frozen.** Every normal-build byte and every
  unrelated test byte is identical to the reviewed C3 head
  `ee77917d303b060b0d38ab88e5d9ae73625f6676`; only six existing test functions
  plus the I02 paging helper changed, each verified by the supplied function-only
  freeze checker.
- **Repaired acceptance:** S01 isolates the two df guards with a valid prepared
  IDF; U02 executes the literal 25-tuple `M ∈ {0,1,K,K+1,K+2}` domain and asserts
  the six previously discarded sort/batch/aggregation responses; U04 validates
  nine literal fault descriptors with an isolated `C29` and a same-snapshot
  unarmed C3 check; U05 binds normal, eager and Legacy results to the literal
  scanned-cap errors; U09 asserts twelve literal resource outcomes, seven
  recoveries and the documented projection-after-finalization
  `{13056,13160}` refusal with 100 private scores; I02 verifies every hit of all
  five view phases (198 checks).
- **Corrected reporting.** Historical region coverage had been labelled as line
  coverage: the actual historical line figures were `93.50 %` / `93.09 %`. The
  `U02` split diagnostic, the `C29` descriptor, the I02 later-page oracle scope,
  the S01 guard independence, the U09 expectation, the U04 execution classes, the
  parent/child test-count scopes and the `c3_` 26-vs-17 inventory are corrected by
  dated errata in the original report.
- **C4 has not started.** No performance sample, profiler, timing run or baseline
  promotion. G10 remains maintainer-owned and open.

## PERF-06-C3-F2 test-only conformance repair (2026-11-27)

Continuation of C3/F1 on the existing PR
[#132](https://github.com/yduchesne/quervant/pull/132). **Test-only.** Production
source, the public API, codecs, accounting, projection order and every runtime
branch are unchanged from the reviewed head
`051104724125ba95d49a6d94b61500f974a3599f`.

- **F2-01:** removed the F1-added `#[allow(clippy::too_many_arguments)]` and its
  nested `recover_at` helper in `c3_u09_logical_budget_edges`, inlining the
  identical recovery operations at the single call site. No lint suppression
  remains.
- **F2-02:** added explicit `aggregation.is_none()` assertions to the plain batch
  response and its forced-Legacy reference, and corrected the nearby
  average-length comment (`n = df = 24`, `avgdl = 1`).
- **F2-03:** the historical F1 terminal archive was recovered and fully validated
  (archive and Markdown hashes, archive integrity, member manifest and every
  member digest) and is delivered unchanged; a complete new terminal package is
  produced for the F2 head.
- **Evidence:** 45 fresh final receipts (not relabelled historical results), 51
  historical F1 receipts re-verified read-only, exact Appendix A source proof,
  Lines coverage `93.53 %` / `93.13 %`, unchanged inventories `24/5/52/26/12`.
  Report: [PERF06C3F2_EXECUTION_REPORT.md](pr-artifacts/perf-06-c/PERF06C3F2_EXECUTION_REPORT.md).
- **Status:** current final-head CI and terminal closeout are supplied in the
  live PR body and the external handoff. G10 remains maintainer-owned and open;
  C4 is unstarted; nothing merged, no readiness change, no performance claim or
  baseline promotion.

## PERF-06-C4 integrated C-series warm qualification (2026-11-27)

C2 and C3 merged at `f169fbba93e10d174cad8ab3bca55cdb7ae6aa03`.
C4 executed **COMPLETE** using A=`8c9f51f311afa5b327f70432e32c0f6f5c205eab`
(merged B4, accepted A+B) and B=`f169fbba93e10d174cad8ab3bca55cdb7ae6aa03`
(merged C3) with `policy.readiness.mode="advisory"` and a binding native A/A
control (16/16 PASS). Result
[`quervant-perf06c4-paired-warm-2026-11-27-001.json`](../benchmarks/studies/perf-06/warm/results/quervant-perf06c4-paired-warm-2026-11-27-001.json),
configuration
[`quervant-perf06c4-paired-warm-2026-11-27.json`](../benchmarks/studies/perf-06/warm/configurations/quervant-perf06c4-paired-warm-2026-11-27.json),
run `1331bb4d-fdd9-47e2-8784-fd4b94470bed`.
Disposition **`PERF06_C4_QUALIFIED_TARGETS_NOT_MET_REVIEW_REQUIRED`**: 1/4 primary
lanes met (`100000/common/k10/warm` +5.723%), 12/12 guards within the −10% bound
and low-hit 8/8; medium K10 +2.675%, medium K100 +1.370% and common K100 +4.194%
missed the +5% primary threshold. Unit/integration/quality checks were **not rerun**
by explicit maintainer instruction; native benchmark correctness and the A/A control
passed. Report: [PERF06C4_EXECUTION_REPORT.md](pr-artifacts/perf-06-c/PERF06C4_EXECUTION_REPORT.md).
Independent acceptance/promotion pending. No automatic rollback, no baseline
promotion, and no performance claim beyond the measured lanes; the cumulative
pre-A1→C effect remains unmeasured.

## PERF06_C4_CROSS_ENGINE separate Q/T/J comparison (2026-11-27)

A separate post-C4 cross-engine comparison of production Quervant against
Tantivy 0.25.0 and Lucene 9.12.3 was executed on the existing C4 branch at
execution source `0148aaaa922c398a0b8b33581e72918ad212e67f` (the only executable
change is the advisory host-observation extension to `cross-engine`). Native
Quervant/Tantivy/Lucene exact-keyword string-sort warm
(`quervant-perf06c4-tantivy-lucene-lexical-sort-warm`, UUID
`0c67e2ea-f2be-4dc6-8a31-ef4f892f8008`) published **`INCOMPLETE`**: the binding
native A/A control failed one of sixteen lanes
(`10000/absent/k10/warm`, gain -1.140%, CI [-24.702, +0.434]%), so no warm
comparison is claimed and the single warm invocation is exhausted. The separate
process-cold study (`quervant-perf06c4-tantivy-lucene-lexical-sort-cold-start`,
UUID `13cb8e69-0855-4239-b8ad-e78ef0ad62e0`) published **`COMPLETE`**:
`10000/medium/k100/process-cold` T/Q ratio 0.049416 [0.048871, 0.050003]
(native gain +95.06%, Tantivy faster) and J/Q ratio 15.331842 [15.295242,
15.408109] (native gain -1433.18%, Lucene slower). Overall disposition
**`PERF06_CROSS_ENGINE_PARTIAL`**. Results:
[`warm`](../benchmarks/studies/cross-engine/warm/results/quervant-perf06c4-tantivy-lucene-lexical-sort-warm-2026-11-27-001.json),
[`cold`](../benchmarks/studies/cross-engine/cold-start/results/quervant-perf06c4-tantivy-lucene-lexical-sort-cold-start-2026-11-27-001.json);
report: [PERF06C4_CROSS_ENGINE_EXECUTION_REPORT.md](pr-artifacts/perf-06-c/PERF06C4_CROSS_ENGINE_EXECUTION_REPORT.md).
General QA suites were not rerun by explicit maintainer instruction. This adds no
optimization, no baseline promotion and no change to the earlier C4
incremental-qualification verdict.

## PERF06_C4_CROSS_ENGINE autonomous warm acquisition (2026-11-28)

A prospectively authorized full warm Quervant/Tantivy 0.25.0/Lucene 9.12.3 acquisition
ran at execution source `4a0d3b6f915ef8b756e023b0004bf2edf4804625` under configuration
`quervant-perf06c4-tantivy-lucene-lexical-sort-warm-aa-advisory` (UUID
`f56c9e49-2e38-4834-941b-1019877565dd`) with host observations and statistical A/A
continuation both declared advisory in advance. Result
[`quervant-perf06c4-tantivy-lucene-lexical-sort-warm-aa-advisory-2026-11-28-001.json`](../benchmarks/studies/cross-engine/warm/results/quervant-perf06c4-tantivy-lucene-lexical-sort-warm-aa-advisory-2026-11-28-001.json),
run `efde9d26-4e00-4b5c-85b8-104d03ae0f54`.
Native status **`INCONCLUSIVE`**: the full 32 warm comparisons and three serial-throughput
windows were captured, but A/A was 15 PASS / 1 FAIL (`10000/absent/k10/warm`, gain
+1.864%, CI [-5.733, +19.529]%). Under the predeclared policy the acquisition completed
and every treatment ratio/classification is **exploratory and statistically unqualified**
(Tantivy faster than Quervant in all 16 lanes; Lucene faster in 4, inconclusive in 1,
slower in 11). Disposition **`PERF06_CROSS_ENGINE_WARM_ACQUIRED_AA_FAIL_DESCRIPTIVE`**.
Report: [PERF06C4_CROSS_ENGINE_AUTONOMOUS_EXECUTION_REPORT.md](pr-artifacts/perf-06-c/PERF06C4_CROSS_ENGINE_AUTONOMOUS_EXECUTION_REPORT.md).
The earlier warm `INCOMPLETE`, cold `COMPLETE`, `PERF06_CROSS_ENGINE_PARTIAL` and the C4
incremental verdict are unchanged. This adds no optimization, no baseline promotion and
no adoption decision.

## PERF-07-A implementation status (2026-11-28)

Selective multi-hit physical document-key verification is implemented on `dev/perf-07-a`, tested revision `29fe4a2d596b3df43cd29f18722983098d664a47`; local acceptance PASS; hosted CI pending at documentation closeout. The existing verified DOC_KEYS offsets are reused; the one-scan borrowed fallback preserves complete validation and original selected-key error precedence without reconstructing N owned keys. The existing STORED projection, scores, exact counts, ordering, reader admission and logical budgets are unchanged. Plan: [PERF07A_DETAILED_IMPLEMENTATION_PLAN.md](pr-artifacts/perf-07-a/PERF07A_DETAILED_IMPLEMENTATION_PLAN.md); report: [PERF07A_EXECUTION_REPORT.md](pr-artifacts/perf-07-a/PERF07A_EXECUTION_REPORT.md). Independent acceptance remains pending. No real benchmark or measured speedup claim; B–I are not started.

## PERF-07-B-F1 review-fixup status (2026-11-28)

Review findings F1–F4 on PR #136 are closed on `dev/perf-07-b`. F1 releases the
optional postings-validation cache lock before joining a blocked contention
worker in both R12 cases, proven by two disposable bounded rejecting controls
that each fail with the intended Timeout diagnostic and exit 101. F2 completes
Q04's observations: exact positional/proof counters per attempt (including D0's
published-then-hit and forced `F=1/I=0/A=0` states), healthy 30-callback
witnesses on the same route that reports zero callbacks for every primary error,
one independent unmetered Full-reader probe reaching the late doc-29 fault, and
unchanged 22-search accounting (15 primaries + 7 controls). F3 adds RF01's
complete singleton literal projection and the singleton/absent snapshot metadata.
F4 corrects three stale API comments.

Tested revision `05d6cc78ffb0b5b03a0c1c6c2305ec3cb4c06fd5`; only four Rust paths
changed, with the complete diff byte-identical to the supplied canonical patch;
test registrations, ignore attributes and query counts are unchanged. Local
acceptance passed on that revision (stable/MSRV, both feature regimes, real
filesystem, real pinned RustFS, coverage 93.85% / 93.47% lines). Status:
**IMPLEMENTED — local acceptance passed; hosted CI pending.** Report:
[PERF07B_F1_EXECUTION_REPORT.md](pr-artifacts/perf-07-b/PERF07B_F1_EXECUTION_REPORT.md).
Independent re-review remains pending; no performance claim, and PERF-07-I owns
timing.

## PERF-07-B implementation status (2026-11-28)

Non-positional postings reuse is implemented on `dev/perf-07-b`. A verified segment
owner retains at most 64 exact completed postings validations under its existing
optional metadata budget; a later document/frequency cursor whose single
non-blocking lookup matches reads no positional payload, while first use, every
miss, allocation refusal, contention, poison and all full/phrase reads still
validate in full. Document/frequency validation, cancellation ordering, logical
work/scanned charges, scores, formats and public APIs are unchanged; a proof never
implies query success and complete remote segment materialization is unchanged.
The 64-entry FIFO is a fixed bounded design limit, not a measured optimum.

Status: **IMPLEMENTED — local acceptance passed; hosted CI and independent review
pending.** No measured speedup, cross-engine claim or baseline promotion; PERF-07-I
owns performance qualification, and C–I are not started. Plan:
[PERF07B_DETAILED_IMPLEMENTATION_PLAN.md](pr-artifacts/perf-07-b/PERF07B_DETAILED_IMPLEMENTATION_PLAN.md);
report: [PERF07B_EXECUTION_REPORT.md](pr-artifacts/perf-07-b/PERF07B_EXECUTION_REPORT.md);
contract: [architecture/PERF07B_POSTINGS_VALIDATION_CONTRACT.md](architecture/PERF07B_POSTINGS_VALIDATION_CONTRACT.md).

## PERF-07-A-F1 acceptance continuation status (2026-11-28)

F1 closes the reviewed acceptance/evidence gaps on the existing branch. Tested revision `1f9940844f6219cf31586ebfd6e470abcca74599`; only five existing test-function bodies changed (R05, R07, U02, U03, RF01), with production code byte-frozen and source-freeze verified. Local acceptance PASS on that revision (stable/MSRV, both feature regimes, real filesystem, real pinned RustFS; coverage 93.66% / 93.27% lines); hosted CI and independent review pending at documentation closeout. Report: [PERF07A_F1_EXECUTION_REPORT.md](pr-artifacts/perf-07-a/PERF07A_F1_EXECUTION_REPORT.md). No performance acquisition, measured speedup claim, baseline promotion or stage advance; PERF-07-I remains the qualification owner.

### PERF-07-C status — snapshot-prepared effective-live membership (2026-11-29)

**Implemented on `dev/perf-07-c`.** A and B (including B-F1) are merged through
PR #136. C retains validated physical live flags at the existing verified
segment owner and the effective membership, exact count and constant-time
all-live predicate at the requesting immutable snapshot. An admitted repeated
same-snapshot request, including one that opens fresh query-local guards,
performs zero live-bit decoding, zero mask-intersection and zero initial
summary recount; the four query producers (lexical execute, unified
`select_keys`, unified `collect_mixed`, typed scan) all use the prepared path.
Public reader/search APIs, score bits, error timing, cancellation, logical work
and resource payloads are unchanged. Optional refusal/contention/poison use
complete local preparation with sticky decline and no waiting.

Acceptance included the fourteen prescribed R/Q library bodies, real
`FsDirectory` mutation/PIT/compaction I01 and real pinned RustFS mutation/PIT
RF01 (compacted-segment coverage was added later by C-F1), the full local QA
matrix on both Rust 1.98.1 and MSRV 1.85.0, and historical **line** coverage of
94.01% without features and 93.64% with all features. The original report's
"94.32%/88.84% lines/branches" wording was a column mislabel: 94.32% and 88.84%
were regions and functions; branch coverage was not measured (`0/0`, displayed
`-`). C adds **no** speedup claim; PERF-07-I owns timing. D (score-demand
planning) may reuse C's owner/summary mechanism only after C is merged and
accepted; C does not preauthorize D's API or scoring-omission changes. Evidence:
[PERF07C_EXECUTION_REPORT.md](pr-artifacts/perf-07-c/PERF07C_EXECUTION_REPORT.md).


### PERF-07-C-F1 acceptance repair status (2026-11-29)

F1 closes the review's acceptance/evidence gaps without changing executable
production behavior: R03 now captures metadata usage before each rejected
binding/index call; R04/R05/R09 emit the measured owner/payload/capacity/admission
records and assert per-owner release; Q01 validates warm/forced key selection,
literal batch scores/projection/identity and per-attempt routes, and literal PIT
old-first keys; Q04 validates pruned-success hits/generation/view; I01 and RF01
walks enforce literal page schedules and 12/4 cursor-field checks. RF01 now
performs real local compaction (g3), one absent-key tombstone publication (g4),
and a genuinely cold one-segment/three-document remote reopen. Measured final
line coverage is 94.01% default / 93.64% all features; branch coverage remains
unmeasured. Standalone remote `compact()` followed by a mutation-free
`commit()` is still a separately deferred lifecycle issue. See
[PERF07C_F1_EXECUTION_REPORT.md](pr-artifacts/perf-07-c-f1/PERF07C_F1_EXECUTION_REPORT.md).

### PERF-07-E status — explicit per-field postings detail (2026-12-01, REVIEW PASS; DELIVERY CI PENDING)

**PR #140 on `dev/perf-07-e` is unmerged; corrected-source qualification and independent source/evidence review have passed.**
`PostingsDetail::{Docs, DocsAndFreqs, Positions}` is implemented end-to-end
through the contract schema, canonical descriptor v2, required feature
`0x0011/1`, the true document-only wire format, ordinary build, compaction,
manifest/committed admission, reader admission and the `DocIdPostingsReader`
facade, the shared compiled-leaf capability validator and its three entry
points, the `LeafData::DocsOnly` generic membership path, route decline,
query-mutation selection, and the reduced-schema cursor fingerprint. The frozen
pre-E default segment/schema byte witness is captured and asserted byte-identical.

All **27** required library bodies and all three real-boundary bodies
(I01, I02, RF01) exist. The earlier source `TESTED_E =
6773eb583d1a8d74ef7a58d50775520f301a27d6` (tree
`b92f903cb090dc6245bacacb68f0686118d000bc`) passed its reported T01–T07,
QA01–QA19 and hosted CI runs. Independent review of delivered head
`e19d53e65f541e7b977fbba0dc9600d0d178e971` subsequently found missing
assertions and incorrect acceptance-test topologies. Those earlier executions
remain historical evidence for their source; they do not qualify the corrected
tests or establish all prescribed semantics.

The review correction set strengthens complete response/error oracles,
score and resource accounting, same-owner recovery, mutation atomicity,
compaction and reconstruction, actual persisted-object immutability, held-PIT
response equality, and genuinely empty remote bootstrap. The production engine
is unchanged by this review amendment; the only visibility adjustment is to an
existing `#[cfg(test)]` writer-state snapshot. Earlier production fixes for
compaction liveness, encoder restart ordering and decoder semantic precedence
remain in place.

The coding agent qualified the unchanged review correction source
`TESTED_F1 = ca04b2d5f5348f2ce99f66cefcecac04bae35d03` (tree
`7251fed9f48ee8792318458adad335065bd3f877`) through all T01–T07 and QA01–QA19
gates, including both pinned toolchains, feature regimes and real RustFS
sessions. Independent review checked the full source relation and archived
receipts. Workspace **Lines** coverage is **94.19% default / 93.84% all-features**,
above the unchanged 85% floor; Regions are 94.50% / 94.23%, Functions are
88.80% / 88.63%, and branches were not measured.

The original F1 evidence delivery left this roadmap subsection unchanged and
mislabeled the coverage columns in its report. The current F1-R1/F1-R2 review
corrections repair those reporting defects without changing source, tests,
fixtures or archived evidence. Prior delivered-source CI run `46797733790`
passed; the final reporting-only delivery's CI is tracked separately.
Disposition: `PERF07_E_F1_REVIEW_PASS_CI_PENDING`. No timing or performance claim
is made. See the current
[acceptance inventory](pr-artifacts/perf-07-e/acceptance-inventory.md),
[execution report](pr-artifacts/perf-07-e/PERF07E_EXECUTION_REPORT.md), and
[F1 verification report](pr-artifacts/perf-07-e/PERF07E_F1_VERIFICATION_REPORT.md).

### PERF-07-D status — explicit query demand and scoreless execution (2026-11-29)

**Implemented on `dev/perf-07-d`; A, B (including B-F1) and C/C-F1 are merged
through PR #137.** D adds `QueryDemand::{Legacy, NoScores, CountOnly}` with
Legacy defaults, canonical count factories, demand-bound cursor fingerprints,
an independent request-local live summary, an exact effective-live strict-term
cardinality proof, compile-time scored/unscored generic and strict evaluators,
and a CountOnly membership branch. Ordinary and pinned batch slots propagate
demand and preserve `None` scores and the existing retention accounting.

Local acceptance passes all sixteen D library bodies (serial and parallel), the
existing B/C regressions, the 18-body real filesystem target (including I01) and
the 5-body real pinned RustFS target (including RF01 with exact schedules and
provider pairs). The full local QA matrix passes on Rust 1.98.1 and MSRV 1.85.0,
including both workspace feature regimes and line coverage 94.11% default /
93.75% all features (branches unmeasured). QA18 is a deterministic pre-existing
standalone-probe lockfile drift that also fails on BASE_D; see the execution
report. Hosted CI and independent review remain pending. D makes no speedup
claim; PERF-07-I owns timing. Report:
[PERF07D_EXECUTION_REPORT.md](pr-artifacts/perf-07-d/PERF07D_EXECUTION_REPORT.md).

### PERF-07-F status — bounded block execution (verified; two nondeterministic infrastructure gates reported)

**Implemented on `dev/perf-07-f` on top of the merged PERF-07-E base** (`91359db`,
tree `ad4e2eb49529eb2936b1ab0d80fdf4ae1352263c`). F adds two admitted producers and
keeps every existing fallback:

- **Bounded CountOnly** (`execute::count_single_term_bounded_with`) for the
  approved standalone single-analyzed-term shape, across every supported
  persisted postings family and detail (legacy/split/adaptive × frequency/
  positional, plus the PERF-07-E document-only and reduced-detail families). One
  decoder traversal to authoritative terminal EOF, one fixed block of at most
  128 live rows, no candidate callback, no key access, no scorer, no projection
  and no matched/scored tree. Search order verifies it returns only an exact
  count after the complete accounting barrier.
- **Bounded strict numeric Top-K** (`execute::visit_strict_term_bounded_with`)
  inside the already-selected PERF-06-C2/C3 strict ordinal route, only with a
  `Ready` B3 key identity and a genuinely certified positional postings proof.
  Full 128-physical-row blocks feed the unchanged compact ordinal candidate body
  as tentative candidates; the first candidate-side error is held until the
  primary barrier and the authoritative `bind_key_identity` binder succeed, and
  the held partial tail is processed last. The primary phase uses a private
  accounting copy that preserves the incoming global candidate bytes, so no
  accepted request is admitted or rejected differently. Every refusal keeps the
  accepted materialized wrapper for that segment.

Physical posting scratch is therefore bounded by the fixed block plus retained
candidates on the admitted paths; results, error precedence, logical resource
limits, cancellation membership polls and the `Docs` capability contract are
preserved. No format, storage, cursor, public-capability or dependency change is
introduced. No timing campaign and no speedup claim: PERF-07-I owns timing, G
owns seeking/visible counts and H owns layout pruning.

Current disposition: **`QA12_QA17_REPAIRED_TARGETED_QA_VERIFIED_PENDING_CI`** for
the user-scoped QA12/QA17 amendment. Tested source
`003d9a5477fa88dfd78d9f2e9bd8a6b0f45d09eb` (tree
`63cb180d85ec4287980472558aa7848c6bfc2eeb`): the STORED-blocks fault injection is
thread-local with a restoring, thread-bound guard and a new deterministic
isolation/unwind regression; the fake-profiler fixture is isolated with strict
command-contract validation and five literal cases. QA01/QA02, focused stable+MSRV
core lints, QA12 (Lines 94.24%, zero failures) and QA17 (108/0 with HF01-HF05
diagnostics) pass. Per instruction the broad/service campaigns were not rerun and
remain historical evidence at `5fbae28`. Hosted CI remains unobserved.

TESTED_F_REVIEW_FIX `5fbae2866bd6cc608b5ee023aed8eeca54c131ea` (tree
`86d084cdfa1979b043173de93af7b6551197b55e`) passes T01/T02/T03, the RF01
construction session, T04/T05/T06, QA01-QA11 and QA13-QA19, with whole-workspace
Lines coverage 94.56% default and 94.55% all features. QA12 and QA17 each failed
once in **pre-existing non-F** test infrastructure (a process-global
`FAIL_STORED_BLOCKS_BUILD` window in an unrelated reader test, and a fake-profiler
benchmark fixture) and pass on every repeat and on the `af6b7fa` baseline. Both
failures are preserved and a decision is requested rather than waived; see
`decisions.md` D29-D31. Hosted CI was not polled, and this stage is not DONE.

The prior reports and published output excerpts are preserved byte-for-byte in
[the historical archive](pr-artifacts/perf-07-f/history/README.md). Its checksums
establish preservation integrity, not acceptance provenance. Required current
qualification still includes the twelve F bodies in both thread regimes, real
filesystem and pinned RustFS lifecycles, both toolchains and feature regimes,
whole-workspace line coverage, and the remaining repository QA gates. All of those
now have current receipts except the two nondeterministic infrastructure
observations above. No new hosted CI observation is claimed here.

See
[implementation and verification](pr-artifacts/perf-07-f/implementation-and-verification.md),
[decisions](pr-artifacts/perf-07-f/decisions.md) and
[command receipts](pr-artifacts/perf-07-f/commands.tsv).

### PERF-07-G status — certified block seeking and conservative exact counting (reviewer fixes verified locally; hosted CI pending)

**Implemented on `dev/perf-07-g` on top of `3f0fa2d` (merged PERF-07-F).**
G adds one additive low-level capability and validates the existing conservative
exact-count path; it does not integrate skipping into counting or Top-K:

- **Certified block seek.** `DocFreqPostingsReader::advance`/`advance_with` are
  admitted only for a clean cursor frozen in `CertifiedDocFreq` mode over
  positional split framing. A rightmost-floor binary search over the existing
  validated block directory selects a later block; prepared copies of the borrowed
  document/frequency readers are advanced with checked arithmetic and committed
  atomically, so the skipped prefix is never decoded. Every other legal cursor
  state — legacy, frequency-only, compact, unbound/limited, cold, refused,
  contended, poisoned, evicted-before-conversion or interrupted — keeps checked
  sequential decoding. The only relaxed terminal check is the split frequency-sum
  comparison, and only for a certified cursor that actually committed a jump.
- **Exact counting.** Production query counting is unchanged: G retains the
  PERF-07-F bounded traversal and validates exact visible counts for all-live,
  masked and filtered views, the literal resource boundaries, and held/current
  snapshot differences. The PERF-06-D dictionary cardinality stays an admission
  fact, never a corruption-complete public answer.

After opening (full directory validation) and first-use certification (complete
extent traversal), one admitted seek costs `O(log B)` borrowed directory probes and
at most 129 decoded document/frequency pairs, and retains no postings-sized
structure. No timing, latency or public-query speedup claim is made: PERF-07-H owns
query-level candidate pruning/layout and logical accounting integration, and
PERF-07-I owns qualification.

Current disposition: **`PERF07_G_LOCAL_ACCEPTANCE_COMPLETE_PENDING_CI`** for the
reviewer-fix amendment.
Historical tested source `a5a58deadc03b09e9965b6627bbcc389101b85cd` (tree
`287e5f20d99a75aaf1c732a93361cab7f0f1f64b`), `BASE_G`
`3f0fa2d6d330e2091c64d7463a9fc2251281e8aa`. All twenty-four historical terminal
command gates passed:
ten G bodies serial and parallel, 20 PERF-07-B bodies, 12 PERF-07-F bodies, the
existing real-filesystem F lifecycle (`48/1260/32/4/1`), both formatting and all
four Clippy toolchain/feature regimes, four whole-workspace test regimes
(2883/2928/2883/2928 passed, zero failures), whole-workspace Lines coverage
**94.62%** default and **94.30%** all features, both doc builds, `bench --no-run`,
the 108-test script suite and a clean `BASE_G..TESTED_G` diff check. Those passing
commands did not establish that every required test assertion was implemented.
Review of `fe08dd0548d2323670360aeb1f03802858a49a29` identified the missing work;
the reviewer fixes and current pending verification are tracked in
[the correction record](pr-artifacts/perf-07-g/reviewer-fixes.md). Historical
preterminal G focused receipts were not retained and their claims are UNVERIFIED.

The reviewer-fix amendment (`FIX_SOURCE`
`3160f9954e7445d22336cf8cfc5cd43800ffc573`, parent `fe08dd0…`) is now verified on
`fc5a628bc6ef970e83ae319e634e26bf4a05e84b` (tree
`5769314ac33609132434b69d5df0c2d7ca2bdce1`): C02 recovers on the same owner
immediately after each of six refusals (`arms=18 recovery=6`), S04 exercises the
real `Unavailable` owners through the new advance and keeps one contended cursor
across the cache-lock release (129 then 128 rows), S06 establishes independent
healthy 769/770/767 baselines with exact cancellation polls, Q01/I01 use their
distinct real mutation reasons and assert the full warm-G1 pair, and the helper
lint suppression is replaced by the `SeekAdmission` grouping. Focused gates,
twenty-four terminal-style gates, both coverage regimes (Lines **94.62%** /
**94.31%**), the real-filesystem G and F markers and a fresh 108/0 script suite all
pass; see the
[reviewer-fix verification report](pr-artifacts/perf-07-g/review-fix-verification.md).
Only `#[cfg(test)]` assertions changed: production source remains byte-identical to
the reviewed head. Hosted CI is unobserved in this amendment.
One earlier attempt failed only DOC01 on plan-copy whitespace; both attempts are
preserved. Restarting the complete unchanged campaign for that documentation-only
repair was unnecessary under the plan; future documentation-only follow-ups use
equivalence and documentation checks. Hosted CI remains unobserved; PERF-07-H and
PERF-07-I keep their ownership unchanged. Historical evidence lives in
[the G artifacts](pr-artifacts/perf-07-g/README.md).
