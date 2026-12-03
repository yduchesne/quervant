# PERF-07-G — Certified block seeking with conservative exact visible counts

## Execution plan

**Project:** Quervant
**Prepared:** 2026-12-03
**Intended executor:** a coding agent working with a fixed design and explicit exception rules
**Plan status:** design and implementation instructions; implementation and G acceptance have not been performed
**Proposed branch:** dev/perf-07-g
**Predecessors:** PERF-07-C and the reviewed PERF-07-F implementation
**Next consumers:** PERF-07-H; cumulative performance qualification remains PERF-07-I

This document is the implementation contract. The coding agent implements the design below, supplies the prescribed evidence, and makes only the narrow repairs authorized in §13. It must not choose another seek algorithm, count shortcut, cache, format, query integration, or acceptance standard.

---

## 0. Continuous execution and the stopping rule

Once the user authorizes execution of this plan, that authorization covers every prescribed implementation, focused verification, readiness, terminal verification, evidence, and documentation stage.

### Unlimited task budget and no time limit — explicit user instruction

**Assume an unlimited budget for completing this task and no time limit.** The coding agent must not impose its own effort, elapsed-time, token-usage, investigation, implementation, or verification budget as a reason to stop, reduce scope, omit prescribed work, or hand back a partial result. Continue until all authorized work is complete or a concrete, evidence-backed decision-matrix condition requires a scoped stop.

In particular, statements such as “this will take too long,” “the remaining work is too large,” “I have spent enough effort,” “the implementation budget is exhausted,” or “I will leave the rest for a later task” are not valid stopping conditions. A time-consuming required body remains implementation work to finish; it does not become BLOCKED because of its estimated cost. Do not ask the user to renew the budget or extend a self-imposed deadline.

If the platform forces a context, session, or execution-window boundary, preserve a durable checkpoint with exact source identity, completed/remaining rows, retained receipts, and the next command; resume from that checkpoint when execution continues. That boundary does not change scope, revoke existing authorization, satisfy acceptance, or justify an invented completion/blocker status. Do not voluntarily end work merely to create such a boundary.

This instruction concerns the agent's **task effort and duration**. Quervant's SegmentLimits, SearchLimits, candidate/work/metadata budgets, exact resource-refusal assertions, the deterministic contention-test timeout, disk controls, and actual tool/environment constraints retain their specified meanings. Preserve them; do not confuse a correctness limit with a limit on the agent's willingness to finish the task.

### Checkpoints and scoped stops

**A successful checkpoint is a record-and-continue point. It is not a request for approval.** Continue automatically after successful preflight, a completed implementation step, an implemented test body, a passing focused check, a satisfied readiness predicate, or an AUTO-RESOLVE decision. Do not stop merely to report progress, because a stage is lengthy, or because another stage remains.

Apply these rules throughout:

1. Finish required implementation and acceptance bodies before terminal QA. A missing body or assertion means **IMPLEMENTATION_INCOMPLETE**; it is not an external blocker.
2. Use the exact decision matrix in §13 before pausing. Record its rule ID, observed trigger, action, and verification.
3. AUTO-RESOLVE means apply the specified action and continue.
4. DEFER AND CONTINUE means stop the dependent choice and complete independently safe authorized work.
5. HARD STOP means stop the affected work. Halt the whole task only if the blocker cannot safely be isolated.
6. An unforeseen case is not permission to improvise. Stop the affected implementation, retain the reproduction, and request the smallest design amendment. Independent work may continue only where it assumes nothing about that decision.
7. A failed gate followed by a successful retry remains a failure requiring classification; do not overwrite it or silently call it flaky.
8. No CI polling or waiting for CI is required. Do not merge, force-push, change branch protection, suppress CI, or start a benchmark/profiling campaign.
9. No local RustFS session or ignored service-test run is part of this G plan. The applicability decision is in §11. Existing hosted CI remains unchanged.
10. Source inspection and ordinary compiler/lint corrections within this plan are authorized. Replacing the design or weakening an oracle is not.

A completion report is an outcome report, not a request for permission to perform the next already-authorized step.

---

## 1. Baseline, predecessor status, and source reconciliation

### 1.1 Inspected identities

The author inspected fresh main, the reviewed F source, the authoring guide, applicable architecture/testing policy, and the concrete decoder, visibility, execution, and test seams.

| Identity | Value | Meaning |
|---|---|---|
| Fresh main / PR #141 base | 91359dbabbb4d815920fb9c1d3d6308fe91eddcf | Post-E main; F is not yet merged at authoring |
| Reviewed F head | ecca79f6e45cf3679a4991b8de8e56cb1567fa88 | Design baseline for G |
| Reviewed F head tree | 0c9f86b1c8fb995e767b2921245a7c396df9095a | Documentation/evidence head |
| Latest tested F amendment source | 003d9a5477fa88dfd78d9f2e9bd8a6b0f45d09eb | QA12/QA17 source used by the preceding scoped review |
| That tested source tree | 63cb180d85ec4287980472558aa7848c6bfc2eeb | Preserve its evidence attribution |
| PR #141 at authoring | Open, unmerged; live head ecca79f6… | No assumption that hosted CI or merging completed |

The local Git transport's named F ref lagged at 7b6788743dccdd11f67086c245d77c720f2246f6. Live PR metadata confirmed ecca79f6…; the inspected local checkout was pinned to that full reviewed commit. Do not substitute the stale named ref for the reviewed source. This is an identity issue, not evidence of a new source regression.

Source links and symbols are listed in §17. Historical F results remain historical; this plan does not relabel them as G verification.

### 1.2 Starting without unnecessary waiting

Select and record **BASE_G** before changing code:

| Observed starting condition | Required action |
|---|---|
| Main contains the reviewed F source, through a normal merge or a verified source-equivalent squash | Start G from that main commit. Record how F inclusion/equivalence was established. |
| F remains unmerged and the reviewed full commit is available | Start a stacked G branch/worktree from ecca79f6e45cf3679a4991b8de8e56cb1567fa88. Continue implementation and local acceptance; do not wait for CI or merge. |
| A named remote ref lags, but live PR metadata identifies the reviewed full commit and that object is locally present | Use the full commit, record both observations, and continue. Do not reset the reviewed source to the older ref. |
| The branch contains newer changes only in documentation/evidence | Verify the complete path list, record source equivalence, and continue from that head. |
| New changes affect the contracts or source files in §3 | Apply D03: stop dependent implementation for reconciliation. Do not overwrite them or assume they are equivalent. |
| The user's checkout has unrelated edits | Preserve it and create an isolated worktree from BASE_G. Do not stash, reset, clean, or delete someone else's work. |

A stacked G diff is measured against BASE_G, not against post-E main. Report the prerequisite honestly. If F is later merged without relevant source differences, retargeting the PR is metadata work; it does not require another implementation campaign. Any rebase that changes source or test inputs follows §12.

### 1.3 Reconciled work inventory

| Capability | Baseline classification | G decision |
|---|---|---|
| B complete immutable-extent validation fact, frozen doc/frequency detail, 64-slot optional FIFO | Existing; previously accepted | Reuse unchanged |
| C complete physical/effective live views and snapshot ownership | Existing; previously accepted | Reuse unchanged |
| D all-live admission cardinality and masked exact posting pass | Existing | Retain; do not mistake admission cardinality for completed query acceptance |
| F fixed-128 physical-row execution, exact public counts, accounting and fallbacks | Existing reviewed predecessor | Preserve production behavior |
| Full and DocId cursor advance | Existing sequential behavior | Preserve unchanged |
| DocFreq cursor advance using validated split-directory jumps | NOT STARTED | Implement the additive API in this plan |
| Sparse/masked/filtered G count oracles and direct persisted seek acceptance | NOT STARTED | Add the ten bodies in §8–§9 |
| Sort layout, per-block sort bounds, winner pruning | Not G | H owns design and integration |
| Timing and cross-engine qualification | Not G | I owns qualification |

The dominant new production concern is **safe omission of document/frequency prefix decoding under an already completed exact-extent proof**. The count half of G selects the roadmap's permitted conservative exact-count path; it does not need another retained count cache.

---

## 2. Objective, scope, and invariants

### 2.1 Required outcome

Add forward-only advance methods to the existing public DocFreqPostingsReader. On a clean cursor already frozen in CertifiedDocFreq mode over positional Split streams, use the existing directory to reach a later physical block without decoding the skipped prefix. Every other legal DocFreq cursor continues by checked sequential decoding.

Public query execution keeps its current exact counting and accounting. G supplies a low-level seek foundation for H; G does not silently integrate skipping into CountOnly or Top-K.

### 2.2 Explicit exclusions

Do not add or change:

- Persisted headers, markers, features, directory fields, format versions, writer layout, compaction, manifests, or mutation publication.
- A validation cache, visible-count cache, prefix-frequency table, block-summary allocation, or retained directory vector.
- Search request modes, selectors, sorts, scoring, duplicate handling, K+1 behavior, projection, aggregation, batch, or cursor/PIT contracts.
- The existing full-posting or DocId advance methods.
- Production C/D/F counting, scanned-work charging, candidate reservations, or polling schedules.
- S3/RustFS/provider/cache APIs, network operations, distributed/vector work, dependencies, or unsafe code.
- Timing measurements, profiling, or a query speedup claim.

The new two-method DocFreq API is explicitly authorized. No other new public surface is authorized.

### 2.3 Falsifiable invariant map

| ID | Invariant | Required evidence |
|---|---|---|
| G01 | Only a clean, already-frozen CertifiedDocFreq Split cursor may jump | S03, S04, S06 |
| G02 | Jump authority is the same immutable owner and exact extent; directory geometry alone is insufficient | S04, S05 |
| G03 | The returned pair is the first unread pair at/after target, or the cached current where allowed | S01, S02 |
| G04 | Skipped rows cause no doc/frequency decoding or occurrence materialization | S01 structural counters; I01 persisted-reader witness |
| G05 | Every fallible jump preparation completes before live cursor mutation | S02, S05, S06; source audit |
| G06 | Existing cancellation poll precedes planning/commit; no extra poll is inserted | S06 exact counts; B/F regressions |
| G07 | Skipping never fabricates observed frequencies or publishes a new validation fact | S01, S04, S05 |
| G08 | Only certified Split traversal with an actual prior jump may reuse the full proof for its terminal frequency sum | S02, S05, S06 |
| G09 | Cache refusal/contention/poison/eviction at conversion gives a conservative frozen mode | S04 |
| G10 | A captured proof remains valid after cache eviction; no seek-time cache lookup is introduced | S04 |
| G11 | Visible/filtered counts come from the current effective view and actual membership | C01, C02, Q01, I01 |
| G12 | F's physical row work, limits, ledgers, errors, and public results remain intact | C01, C02, Q01, B/F regression gates, existing F I01 |
| G13 | New state is constant-size and borrowed; no new retained metadata ownership | Source audit, S04 budget observations |
| G14 | Persisted bytes and a held old snapshot remain valid across later deletes/reopen | I01 and existing F I01 |
| G15 | Terminal acceptance refers to a frozen complete candidate and actual retained receipts | Readiness audit, command ledger, evidence manifest |

---

## 3. Fixed file map and reuse requirements

Paths below are relative to the repository root. Proposed new paths are explicitly marked.

| Path | Authorized change |
|---|---|
| crates/quervant-core/src/segment/postings.rs | The only production implementation changes: new lean current, monotonic skip flag, private seek helpers, two public methods, narrow Split EOF exception, API documentation; cfg(test) observations and child-module declaration |
| crates/quervant-core/src/segment/postings/perf07g_tests.rs — NEW | S01–S06; child module can inspect private cursor state |
| crates/quervant-core/src/search/perf07g_support.rs — NEW | cfg(test)-only sparse fixtures and literal input helpers |
| crates/quervant-core/src/search/mod.rs | One cfg(test) declaration for perf07g_support |
| crates/quervant-core/src/search/execute.rs | Append a cfg(test) perf07g_tests module containing C01/C02 and their thin execution harness; no production changes |
| crates/quervant-core/src/search/unified.rs | Append a cfg(test) perf07g_tests module containing Q01/I01 and fixture adapters; no production changes |
| docs/ARCHITECTURE.md | Document the additive seek contract, precise proof reuse, limits, and unchanged query accounting |
| docs/PERF_OPTIMIZATION_ROADMAP.md | Record the selected G admission/count scope and honest implementation/verification status |
| docs/TESTING.md | Add the G test map and local real-boundary applicability note |
| docs/pr-artifacts/perf-07-g/ — NEW | Plan copy, README, decisions, checklist, command ledger, evidence manifest/archive, and the narrowly copied local receipt runner |

Normally unchanged: reader.rs, format.rs, docs_postings.rs, live_docs.rs, stored_blocks.rs, score.rs, index/*, all storage/objectstore code, all existing F acceptance bodies/helpers, benchmarks/scripts/*, Cargo manifests/lockfile, AGENTS.md, CI workflows.

A compiler-driven import adjustment or cfg(test) module declaration in a listed file is allowed. Moving existing bodies, widening production visibility for tests, renaming F helpers, or refactoring neighboring code is not.

Reuse these actual components:

- PostingsReader's shared checked decoder and interruption/publication guard.
- ByteReader, already Copy, and its checked bytes method; no new byte-reader seek primitive.
- Borrowed SplitStreams::block_entry; no directory materialization.
- B's existing consuming conversion and exact validation fact.
- Existing SegmentReader checked openers and real metered verified owners.
- Existing B/E/F test observations and proof/fault controls where specified.
- perf07f_support::segment_with_postings and install_terms_container for codec-boundary fixtures.
- CandidateBudget, MixedWorkMeter, count_single_term_bounded_with, and existing F ledger witnesses for direct count tests.
- Real AnalyzerRegistry, Index writer, FsDirectory, ReaderSnapshot, GuardedSegmentReader, and UnifiedSearcher for the vertical slice.

Do not create a generic new execution or fixture framework.

---

## 4. Public API and state contract

### 4.1 Authorized additive API

~~~rust
impl DocFreqPostingsReader<'_> {
    pub fn advance(
        &mut self,
        target: u64,
    ) -> SegmentResult<Option<DocFreqPosting>>;

    pub fn advance_with(
        &mut self,
        target: u64,
        cancel: &dyn Cancellation,
    ) -> SegmentResult<Option<DocFreqPosting>>;
}
~~~

The type is already public through segment::postings and returned by into_doc_freq. No re-export or SegmentReader public method is needed. advance delegates to advance_with with NeverCancel.

These methods operate on **physical document IDs**. They do not apply effective visibility, query filters, query work budgets, or candidate accounting.

### 4.2 New fields and initialization

Add to DocFreqPostingsReader:

~~~rust
current: Option<DocFreqPosting>
~~~

Initialize to None in into_doc_freq. Do not copy the full reader's previous/current posting. Conversion continues at the NEXT unread row, as before.

Add to PostingsReader:

~~~rust
certified_prefix_skipped: bool
~~~

Initialize to false in every constructor: legacy, split, and compact/adaptive. The adaptive long path delegates to split and inherits that initialization.

The flag is monotonic. Set it only when a real forward Split jump is committed. Do not set it on cache admission, conversion, directory search, a zero-distance candidate, cancellation, or an unsuccessful adjustment. Do not reset it after a later cancellation.

No field is public. No production heap allocation accompanies these fields.

### 4.3 Lean current semantics

The new API uses this fixed policy:

| Event | current after event | Poll/decode behavior |
|---|---|---|
| Successful Some(pair) from next or advance | Some(pair) | Existing decoder behavior |
| Successful None / EOF | None | Existing EOF poll remains |
| Cancelled | Last successfully decoded pair, if any | Cancellation occurs before that read's planning/decoding |
| Any other error | None | Existing typed error returned |
| Unwind | Last successfully decoded pair, if any | Early clean-history guard remains disarmed |
| advance with target <= current.doc_id | Unchanged | Return current; zero polls, directory probes, or decoding |
| advance after successful EOF, even with a smaller target | None | One existing EOF poll; return None |

The old DocId wrapper has its own current field. Its existing EOF/current behavior stays unchanged. Do not route its advance method through the new lean advance method.

If advance consumes several below-target rows and then cancellation occurs, current is the last successfully decoded row from that call. Retrying is forward-only; it does not restore a prior cursor position.

After a non-cancellation decoder error, the caller should use a fresh checked cursor for recovery. This plan does not invent recovery guarantees for a partly decoded corrupt record.

### 4.4 Admission matrix

| Actual frozen state at the read | Jump? | Required behavior |
|---|---|---|
| CertifiedDocFreq + clean + Split, with selected ordinal > docs_read | Yes | Prepare, commit, and decode using §5 |
| Same state, selected ordinal <= docs_read, or no floor entry | No | Continue checked sequentially |
| CertifiedDocFreq + Compact | No | Existing certified sequential decoding; positions may remain omitted under B |
| Ordinary positional Split | No | Sequentially validate positions as before |
| Legacy, frequency-only Split/Compact, raw/unbound reader | No | Existing checked sequential behavior |
| Converted before another cursor publishes the proof | No | Remain ordinary for this cursor's entire life |
| Proof absent/refused/contended/poisoned/evicted at conversion | No | Existing frozen ordinary mode |
| Captured certified Split proof later evicted or cache later poisoned | Yes, while clean | Proof remains valid; no seek-time relookup |
| Any cancellation/error/unwind has made history unclean | No new jumps | Retain frozen detail; an earlier legitimate skip flag remains usable at EOF |
| True E Docs field | Not a legal DocFreq cursor | Preserve existing capability rejection; DocId API remains sequential |

Do not infer admission from marker bytes, term spelling, a cache occupancy count, a dictionary count, or a new best-effort probe. The frozen DecodeDetail plus actual Split variant are authoritative.

---

## 5. Fixed seek algorithm and decoder integration

### 5.1 Shared read structure

Keep read_one_with as the existing entry for ordinary full/lean reads, delegating to a private target-aware wrapper with None:

~~~rust
fn read_one_with_seek_target(
    &mut self,
    cancel: &dyn Cancellation,
    detail: DecodeDetail,
    seek_target: Option<u64>,
) -> SegmentResult<Option<(DocFreqPosting, Vec<Occurrence>)>>;
~~~

The wrapper must:

1. Capture prior_clean and was_finished.
2. Set validation_clean = false immediately, exactly as the current wrapper does.
3. Retain the supplied target only when prior_clean is true and detail is CertifiedDocFreq. The body checks the Split variant.
4. Execute the shared body under this guard.
5. Keep the existing successful-return restoration and ordinary successful-EOF publication logic.
6. Never publish for CertifiedDocFreq, whether or not it skipped.

Use prior_clean for admission. Testing inner.validation_clean after clearing it would incorrectly disable every jump.

The shared body's order is frozen:

~~~text
existing ReadBody fault
existing cancellation poll
existing finished check
existing docs_read == posting_doc_count / finish handling
optional split jump preparation and atomic commit
existing check_entries(docs_read + 1)
existing document, frequency, occurrence/limit checks
existing docs_read / previous_doc / observed frequency updates
return the actual decoded pair
~~~

Do not move the fault, cancellation, finished, or terminal checks. Do not introduce a second pre-jump poll, poll per skipped row, NeverCancel decoder shim, or cancellation rollback.

### 5.2 One target offer per advance call

Factor lean result/current handling into one private helper shared by next_with and advance_with.

- next_with invokes the target-aware shared read with None.
- advance_with first handles the cached-current shortcut.
- Its first actual read offers Some(target).
- Subsequent reads in that same advance call offer None.
- Each successfully decoded pair updates lean current before deciding whether its ID reaches target.
- Return the first qualifying pair or the authoritative EOF/error.

Only one binary search is permitted per advance call. Do not repeatedly search for every below-target row.

### 5.3 Upper-bound search of the existing directory

Use the following algorithm, with u32 bounds and the existing checked block_entry parser:

~~~text
lo = 0
hi = split.block_count
candidate = None

while lo < hi:
    mid = lo + (hi - lo) / 2
    entry = split.block_entry(mid)
    if entry.first_doc_id <= target:
        candidate = Some(entry)
        lo = mid + 1
    else:
        hi = mid

if candidate is None:
    no jump
else if candidate.first_posting_ordinal <= docs_read:
    no jump
else:
    prepare the forward jump
~~~

Retain the candidate entry when probing it; do not read it again after the search. This selects the rightmost block start at/below target. Selecting the first block start at/above target is incorrect for targets inside a block.

For three blocks this algorithm makes exactly two seek-directory probes. For any u32 block count it makes at most 32. Constructor validation and the decoder's ordinary block-boundary checks are separate work.

### 5.4 Checked preparation and atomic commit

Use a small private value holding copied document/frequency ByteReaders and the selected posting ordinal. A private SplitSeekJump is authorized; it must contain no Vec, Arc, retained reservation, or directory copy.

Preparation:

1. Copy split.docs and split.freqs.
2. Convert both directory offsets to usize with checked conversion.
3. Compute each forward byte delta with checked subtraction against the corresponding current reader position.
4. Call bytes(delta, context) on the copies. ByteReader advances over a borrowed slice; it does not decode skipped varints.
5. Finish both checks before modifying any live cursor field.

Use existing split_corrupt("length overflow") for failed conversion. Use split_corrupt("certified seek doc offset precedes cursor") or split_corrupt("certified seek frequency offset precedes cursor") for a failed forward subtraction. Use checked bytes contexts "certified seek doc offset" and "certified seek frequency offset". These are fail-closed internal-invariant errors; valid fully certified immutable input cannot reach them.

Commit only after all preparation succeeds:

~~~text
split.docs = prepared.docs
split.freqs = prepared.freqs
docs_read = prepared.first_posting_ordinal
certified_prefix_skipped = true
~~~

No fallible operation or cancellation callback may occur between these assignments. Test observations are non-failing scalar updates.

Keep previous_doc unchanged. The completed proof establishes that the chosen block starts after all previously decoded physical IDs; the normal block decoder still checks the absolute first ID and monotonicity.

Do not alter positional stream state, current, observed_freq_total, the cache, or the proof key during the jump. The next real decoded pair updates current normally.

### 5.5 Terminal frequency proof

The directory has no prefix frequency sums. Therefore after a jump, observed_freq_total is the sum of frequencies actually decoded by this cursor, not the whole term.

In the Split arm of finish:

- Keep document stream exhaustion.
- Keep frequency stream exhaustion.
- Keep the existing conditional positional exhaustion rule.
- Keep the ordinary frequency-total comparison, except when detail is CertifiedDocFreq **and** certified_prefix_skipped is true.
- Keep successful finished/current transitions.

Compact and legacy behavior remains unchanged. Full traversal and ordinary Split traversal retain all prior checks. A certified Split cursor that never actually jumped must still compare its observed total.

Do not set observed_freq_total to the header value, derive a fake prefix sum, waive all certified EOF checks, or tie the allowed terminal reuse to current validation_clean. A cancellation after a completed legitimate jump disarms future jumps, but cannot invalidate the already captured immutable proof.

A concrete acceptance row is mandatory: seek to ID 769, observe actual sum 2 versus header 513, then reach successful EOF with the skip flag true.

### 5.6 Complexity and ownership claims

The accurate structural claim is:

> After opening, a clean admitted seek uses O(log B) borrowed directory probes and at most 129 decoded doc/frequency pairs, where B is the physical block count. It allocates no postings-sized structure.

The maximum is 129, because a target between a block's actual last ID and the next block's first ID can require 128 rows plus the next first row.

Opening still validates every directory entry. First-use certification still traverses the complete posting extent. No end-to-end sublinear-open claim, latency claim, or public-query speedup claim is authorized.

Owner lifetime, byte immutability, complete SegmentLimits, feature interpretation, exact extent identity, FIFO/accounting, and proof publication remain B's existing responsibilities.

---

## 6. Exact visible counting: selected conservative design

### 6.1 Production count changes: none

Retain these existing paths:

| Situation | Authoritative behavior |
|---|---|
| Standalone admitted one-term CountOnly, all-live or masked | F bounded traversal through actual EOF with current effective-live flags |
| Strict NoScores admission, all-live | D dictionary cardinality for admission, followed by authoritative query execution |
| Strict NoScores admission, masked | D checked full posting pass with actual frequencies and visibility |
| Term plus numeric filter | Existing generic lexical/typed membership intersection |
| Boolean, phrase, multi-term, aggregation, batch, continuation | Existing shape-specific fallback |
| Proof refusal or unavailable cache state | Existing complete checked traversal |

D's all-live dictionary result is **not** a corruption-complete public result. A plausible dictionary declaration can still fail the later checked opener or traversal. Do not use it as permission to return a public count.

### 6.2 Visibility ownership

Reuse LiveDocsView and ReaderSnapshot::prepared_effective_live_docs. Physical flags belong to a verified segment owner; effective masks belong to the snapshot/segment binding. The same immutable postings can be used with different effective masks.

Do not retain a visible count under a physical B proof key. Do not compare visibility solely by bitmap length. Do not weaken existing guard/snapshot/index binding checks.

### 6.3 Why G does not substitute a scalar

F still owes physical frequency scanning, live-dependent leaf reservations, exact error/resource prefix behavior, authoritative EOF, and the final effective-live examination phase. A scalar count or block frequency sum does not reproduce those obligations.

No call to the new advance methods may be added to production search/count execution in G. H must design any future integration, including exact total hits, logical accounting, cancellation, and corrupt unvisited tails.

The count work item is complete when the existing conservative implementation passes the fixed G oracles below. It is not an unfinished optimization to be improvised later in this PR.

---

## 7. Fixed fixtures and independent oracles

### 7.1 Sparse codec fixture

Use these literal inputs:

~~~text
N = 771 physical document slots, IDs 0 through 770
P = 257 physical term postings
posting ordinal q = 0 through 256
doc_id(q) = 3*q + 1
freq(q) = 1 + (q % 3)
~~~

For positional codec fixtures, occurrence k in 0..freq(q) is:

~~~rust
Occurrence {
    position: k,
    position_length: 1,
    value_index: 0,
    start_offset: k,
    end_offset: k + 1,
}
~~~

Construct through the actual selected encoder and a real container using existing F fixture helpers. The oracle is the literal input formula and tables in this plan, never output from a decoder, candidate directory, or another call to advance.

For LegacyFreq, SplitFreq, AdaptiveFreq, and EFreq, use the same sparse IDs/frequencies with occurrences = Vec::new(). The real encoder infers positional framing from the supplied occurrences; the family label alone does not strip them. Positional families use the occurrence formula above. True EDocs fixtures use the sparse IDs through the existing Docs encoder/helper, with its established freq=0/empty-occurrence input convention; do not invent a frequency for Docs.

Codec fixture containers may use the existing helper that replaces the dictionary/postings pair of a built container. Label those as codec fixtures. They are not evidence that a real writer generated matching field norms. Q01/I01 use real documents and the real writer instead.

### 7.2 Literal Split bytes and directory

All fixture occurrence components fit in one-byte varints.

| Quantity | Exact value |
|---|---:|
| Header bytes | 56 |
| Document bytes | 259 |
| Frequency bytes | 257 |
| Position bytes | 2565 |
| Directory bytes | 120 |
| Complete payload bytes | 3257 |
| Header frequency total | 513 |
| Frequency totals by physical block | 255, 256, 2 |

Directory tuples are (first_doc_id, first_posting_ordinal, doc_byte_offset, freq_byte_offset, pos_byte_offset):

~~~text
(1,     0,   0,   0,    0)
(385, 128, 128, 128, 1275)
(769, 256, 257, 256, 2555)
~~~

Assert these framing literals using fixed byte offsets and little-endian reads in the test fixture. Do not use the candidate seek helper to compute them.

### 7.3 Visibility and count literals

The masked view removes physical IDs:

~~~text
0, 1, 382, 385, 766, 769, 770
~~~

The matching deleted ordinals are 0, 127, 128, 255, 256; IDs 0 and 770 do not match the term.

| Quantity | All-live | Masked |
|---|---:|---:|
| Physical slots | 771 | 771 |
| Effective-live slots | 771 | 764 |
| Physical term postings | 257 | 257 |
| Exact visible term matches | 257 | 252 |
| Live matches per physical block | 128, 128, 1 | 126, 126, 0 |
| Actual scanned frequencies | 513 | 513 |
| Posting work, sum(1 + freq) | 770 | 770 |
| Final live-examination work | 771 | 764 |
| Direct bounded-count total meter | 1541 | 1534 |
| Peak live leaf entries | 257 | 252 |
| Peak leaf bytes, 16 per live entry | 4112 | 4032 |

The direct meter literals apply to count_single_term_bounded_with with a fresh zero-consumed meter. Public query planning adds other work; do not attach these private-layer values to a complete public request.

### 7.4 Real query documents

For Q01/I01, use 771 real documents with keys doc-0000 through doc-0770:

- Field p: indexed/stored Text, Positions, standard_folded analyzer.
- Field n: I64, indexed/stored/columnar, value equal to the physical insertion ordinal.
- Matching IDs 3*q+1 carry "common" repeated 1+(q%3) times.
- Every other document carries "other".
- Use ascending keys/insertion order and no declared sort layout.
- Verify the resulting physical IDs/keys at the boundary points; do not assume an unverified remap.
- Set sufficient existing pending limits to obtain one committed segment; use IndexLimits::new().with_max_pending_docs(100_000).with_max_pending_bytes(64 * 1024 * 1024).

The filtered query is the real existing API:

~~~rust
// Bound is the project type, not std::ops::Bound.
use crate::contract::query::Bound;

Query::And(vec![
    Query::Term {
        field: "p".to_owned(),
        value: FieldValue::Text("common".to_owned()),
    },
    Query::Range {
        field: "n".to_owned(),
        lower: Bound::Included(FieldValue::I64(0)),
        upper: Bound::Excluded(FieldValue::I64(385)),
    },
])
~~~

Use UnifiedRequest::count_only for both standalone and filtered cases.

| Query | All-live | Masked |
|---|---:|---:|
| p:common | 257 | 252 |
| p:common AND n in [0,385) | 128 | 126 |

The four distinct totals protect against confusing physical frequency, visible term count, effective population, and filtered membership.

---

## 8. Required observations and ten registered test bodies

### 8.1 Test-only observations

Add a cfg(test) perf07g_observation module in postings.rs. It records actual production sites, not a predicted work model:

| Observation | Exact site |
|---|---|
| seek_directory_probes | Immediately before each block_entry(mid) in the new binary search |
| doc_id_calls | Entry to the existing read_doc_id |
| successful_pairs | Immediately before the shared body returns a successfully validated pair |
| committed_jumps | The non-failing jump commit |
| skipped_physical_rows | Selected ordinal minus pre-commit docs_read, recorded at commit |
| terminal_finishes | Successful first finish transition, not repeated already-finished reads |

Reuse E's actual frequency-call witness, B's positional-varint/publication/cache witnesses, and existing occurrence-materialization observations. Do not add a second frequency counter.

Make new observation state thread-local. Provide a thread-bound RAII scope that enables/reset observations and restores the previous state/counts on Drop, including unwinding; use the established PhantomData<Rc<()>> pattern if needed. No process-global fault flag, sleep-based schedule, production metric, or heap vector in the decoder is authorized.

Counters are reset/armed **after** warmup and cursor construction/conversion for the measured operation. Report opener validation separately. Counters alone are insufficient: each row must also assert the literal result or typed failure.

### 8.2 Fixed inventory

Exactly these ten new registered test bodies are required. Helpers and table rows are not extra registered bodies.

| ID | Registered name | Location |
|---|---|---|
| S01 | perf07g_s01_sparse_seek_results_and_decode_bounds | postings/perf07g_tests.rs |
| S02 | perf07g_s02_current_conversion_and_terminal_state | postings/perf07g_tests.rs |
| S03 | perf07g_s03_family_geometry_and_sibling_fallbacks | postings/perf07g_tests.rs |
| S04 | perf07g_s04_real_proof_histories_and_identity | postings/perf07g_tests.rs |
| S05 | perf07g_s05_corrupt_prefix_tail_and_proof_refusal | postings/perf07g_tests.rs |
| S06 | perf07g_s06_cancellation_unwind_and_resume | postings/perf07g_tests.rs |
| C01 | perf07g_c01_conservative_visible_counts_and_work | execute.rs, new cfg(test) perf07g_tests |
| C02 | perf07g_c02_count_limits_and_same_owner_recovery | execute.rs, new cfg(test) perf07g_tests |
| Q01 | perf07g_q01_filtered_count_fallback | unified.rs, new cfg(test) perf07g_tests |
| I01 | perf07g_i01_real_fs_seek_and_visibility_lifecycle | unified.rs, same new cfg(test) module |

I01 is an in-crate integration body using real FsDirectory/Index objects. Its location permits the necessary private structural witnesses without widening the public API. It is not a fake integration test.

Do not replace a body with a compile-only test, print-only marker, ignored test, helper invocation without assertions, or a smaller subset. Extra assertions inside these bodies are allowed when they implement the fixed contract. Additional registered bodies require a concrete uncovered contract, not a coverage-number target.

### 8.3 S01 — fresh seek results and actual decode work

For each of SplitPos, AdaptivePos, and EPos at P=257:

1. Build the real encoded sparse fixture.
2. Open a real metered verified owner.
3. Drain one ordinary doc/frequency cursor through actual successful None. This is the only warmup authority.
4. For every row below, create a fresh cursor and freeze certification before observations.
5. Assert returned pair, actual decoder/frequency calls, positional reads zero, seek probes, committed jump count, skipped rows, and cancellation polls.
6. Compare output with a manual next_with loop on a separate cursor over the same owner. The reference loop must not call the new advance implementation. Literal results remain the primary oracle.

| Target | Expected pair/result | Skipped rows | Decoded pairs | Seek probes | Polls |
|---:|---|---:|---:|---:|---:|
| 0 | (1,1) | 0 | 1 | 2 | 1 |
| 1 | (1,1) | 0 | 1 | 2 | 1 |
| 2 | (4,2) | 0 | 2 | 2 | 2 |
| 379 | (379,1) | 0 | 127 | 2 | 127 |
| 380 | (382,2) | 0 | 128 | 2 | 128 |
| 382 | (382,2) | 0 | 128 | 2 | 128 |
| 383 | (385,3) | 0 | 129 | 2 | 129 |
| 384 | (385,3) | 0 | 129 | 2 | 129 |
| 385 | (385,3) | 128 | 1 | 2 | 1 |
| 386 | (388,1) | 128 | 2 | 2 | 2 |
| 766 | (766,1) | 128 | 128 | 2 | 128 |
| 767 | (769,2) | 128 | 129 | 2 | 129 |
| 768 | (769,2) | 128 | 129 | 2 | 129 |
| 769 | (769,2) | 256 | 1 | 2 | 1 |
| 770 | None | 256 | 1 | 2 | 2 |
| u64::MAX | None | 256 | 1 | 2 | 2 |

Committed jumps are one exactly when skipped rows are nonzero. Successful terminal finishes are one exactly for the two None rows; other rows have not yet reached EOF. No full occurrence reserve or cached full-posting clone occurs in the measured lean operation.

### 8.4 S02 — current, conversion, interleaving, and terminal proof

Use the sparse certified owner. Assert complete state/result transitions:

1. next -> (1,1).
2. advance(385) -> (385,3), skipping 127 unread rows.
3. advance(384) and advance(385) return cached (385,3), with a cancellation object that would fail if polled; zero work.
4. next -> (388,1).
5. advance(769) -> (769,2), skipping 126 unread rows.
6. Before the next EOF operation, advance(0) returns cached (769,2) without polling.
7. next -> None and current clears. An additional advance(0) returns None with one EOF poll and no search/decode.
8. Assert observed_freq_total is the sum actually read in this sequence: 1+3+1+2 = 7, not 513. The Split terminal success is justified only by the actual skip flag.
9. Repeat a fresh advance(769) then EOF: observed sum 2, header 513, skip flag true; B inserted-key/fully-validated-finish deltas remain zero.

Conversion rows:

- Read one full posting, consume into_doc_freq, then advance(0): return (4,2), never re-emit (1,1).
- Convert after a partial clean full history with a previously completed same-owner fact; a later jump remains eligible.
- Convert a full cursor that already finished: advance(0) yields None, no jump.
- Assert conversion drops the full current and initializes lean current to None.
- Read a fully sequential certified cursor through EOF: skip flag stays false and actual sum equals 513.

Check existing full/DocId current behavior through S03; do not “normalize” those sibling APIs to the new lean policy.

### 8.5 S03 — families, lengths, raw readers, and sibling preservation

Use lengths 1, 2, 127, 128, 129, 255, 256, 257, 513. For each length P use N=3*P physical slots and the same input formula.

Run new DocFreq advance over these eight legal families:

- LegacyFreq, LegacyPos.
- SplitFreq, SplitPos.
- AdaptiveFreq, AdaptivePos.
- EFreq, EPos.

For each family/length, test cold owner and completed-warm owner with exactly these four fresh-cursor targets: 0, 2, 3*P-2 (the final ID), and 3*P-1 (beyond the final ID). Target2 is the first gap; at P=1 it is already beyond the only posting and must return None. Derive expected pairs from the input list, not candidate code.

Required admission assertions:

- Warm SplitPos can use directories even at P<=128, but cannot commit a forward jump if no later block exists.
- Warm AdaptivePos/EPos use Split only for P>128; compact forms remain sequential.
- Frequency-only, legacy, and cold histories make zero seek probes/jumps.
- Every eligible committed jump obeys the <=129 decoded-pair bound after opening.
- Raw/unbound positional Split and Adaptive readers at P=257 remain sequential even when an unrelated owner was warmed.
- An absent term returns None from the existing opener; do not serialize a zero-posting extent.

True Docs sibling rows:

- Preserve PostingsCapabilityUnavailable { required: DocsAndFreqs, available: Docs } for the full/doc-frequency opener, including an absent term.
- Use doc_ids for true Docs and prove its existing advance remains sequential.
- At P=257, verify existing warm positional DocId advance also remains sequential and does not use G seek probes/jumps.

Full sibling rows:

- Existing full advance to 769 still decodes the prefix and returns real occurrences.
- Its existing cache/poll/EOF behavior remains intact.
- No production call site for full or DocId advance is rewritten.

Limit rows use raw checked Split cursors with SegmentLimits, independently of owner metadata accounting:

- max_decoded_entries=257: advance beyond last reaches valid EOF.
- max_decoded_entries=256: target beyond last returns LimitExceeded { limit: 256, requested: 257 }; zero G jumps.
- A default-limit owner warmed elsewhere does not authorize skipping in this different unbound/limited cursor.
- Existing B owner/feature/whole-limit identity regressions must also pass under REG-B.

### 8.6 S04 — genuine proof histories

Use actual owner cursors and authoritative successful EOF to publish. Do not call a proof publisher directly, insert fake keys, mutate a cache to Ready, or assign a certified mode in the test.

Each row checks the literal pair/result plus B/G work and publication observations:

| History | Required new advance behavior |
|---|---|
| Empty cache | Sequential; no G probes/jumps |
| Warm traversal stopped after the final Some, before None | Still no completed fact |
| Warm traversal cancelled at its terminal poll | No fact; fresh conversion ordinary |
| Completed clean ordinary traversal through None | Fresh eligible Split cursor can jump |
| Cursor converted while cold, then another cursor completes proof | Original cursor remains ordinary |
| No owner access budget | Sequential |
| Real proof-table budget with 0, C-1, and C available bytes | First two refuse; C follows B's exact-capacity policy described below; C is existing fixed table_bytes, not a guessed size |
| Real TableAllocate/TableFinalize refusal fault | Existing sticky refusal; sequential fallback |
| Same owner, same length/df but a different term extent | No reuse until that exact extent is completed |
| Another immutable owner with identical bytes | No transferred proof; its cold cursor is ordinary |
| Genuine 65-extent FIFO eviction before conversion | New cursor for evicted extent is ordinary |
| Genuine FIFO eviction after certified conversion | Captured clean cursor still jumps; no seek-time cache activity |
| Ready cache contended during conversion | Conversion completes nonblocking; ordinary mode remains frozen after release |
| Ready cache poisoned before conversion | Ordinary fallback |
| Certified cursor captured before poison | It still uses its valid captured proof while clean |

For capacity tests, reuse open_with_test_access_budget or real MetadataBudget/MetadataMeter owner construction. The full validation and optional reserve must be real. Releasing capacity does not unstick Unavailable.

At C, normal capacity=64 admits and retains exactly C bytes. Preserve B R08's existing exact-capacity refusal branch: a real allocation/reconciliation may instead leave the table Unavailable. Assert that real state, the refusal observation, zero retained table charge, and sequential fallback; report C_EXACT_CAPACITY_REFUSAL with actual_capacity=unobserved unless existing evidence measures it. Do not invent a measured allocation size or diagnose its cause from Unavailable alone. Do not alter B accounting or waive the row. Use a separate generous-budget owner for mandatory positive admission/seek assertions. D09 authorizes only this pre-existing branch.

For FIFO, encode 65 distinct ordered term extents with actual sparse positional payloads. Warm t000..t063, capture t000, warm t064 to cause real eviction, and compare captured versus fresh t000 cursors. Assert real occupancy/eviction observations.

For contention, use the existing B R12 worker/channel pattern with recv_timeout(5 seconds). Release the held lock before joining or reporting failure. Never hold the lock and call the potentially regressed conversion synchronously on the same thread, which could hang the suite.

Observe that G creates no additional metadata reservation. The only retained proof storage is B's unchanged fixed table, released with its existing owner lifetime.

### 8.7 S05 — corrupt prefixes/tails cannot acquire skip authority

Use independent copies of the literal P257 Split payload and rebuild outer container integrity with existing ContainerBuilder. The test is about lazy postings validation, not an intentionally broken outer checksum.

The canonical stream starts are doc=56, freq=315, positions=572, directory=3137. Assert the literal framing before mutation.

| Fault ID | Mutation | Expected authoritative error |
|---|---|---|
| K01 | Payload byte 57, second doc delta, becomes 0 | NonMonotoneDocId { previous: 1, next: 1 } |
| K02 | Payload byte 570, frequency at ordinal 255, becomes 0 | ZeroFrequency { doc_id: 766 } |
| K03 | Payload byte 3128, first position_length of ordinal 256, becomes 0 | Corrupt { context: "postings", detail: "zero position length" } |
| K04 | Header u64 at bytes 24..32 becomes 512 instead of 513 | Corrupt { context: "split postings", detail: "frequency total mismatch" } at EOF |
| K05 | Directory block 1 doc offset, bytes 3193..3201, becomes 129 instead of 128 | Corrupt { context: "split postings", detail: "block doc offset mismatch" } |
| K06 | Directory block 1 first ID, bytes 3177..3185, becomes 386 instead of 385 | Corrupt { context: "split postings", detail: "block first doc id mismatch" } |

K04 deliberately reduces the header total: increasing it would fail the constructor's minimum-position-length check and would not test the intended EOF boundary. K05/K06 retain valid directory geometry but fail actual stream correspondence.

For each row:

1. Build a fresh bad owner and attempt ordinary warmup through EOF; assert the exact error and no fact publication.
2. Create a fresh bad-owner cursor and advance(u64::MAX); assert the same typed error, zero jumps, and no proof publication.
3. Warm an independent valid owner with matching extent geometry; the bad owner must still remain ordinary.
4. Recover on a fresh valid owner/cursor and assert the full literal result, actual eligible jump, and EOF.

Also test K03 with an early target 385: an ordinary cursor may return that early valid pair without yet seeing the corrupt tail. It must have made no jump and published no fact. Draining that same cursor fails at the tail; a later fresh conversion remains ordinary. Do not incorrectly require ordinary advance to validate an unvisited tail before returning an earlier row.

Verify that full and forced-ordinary traversal retain the frequency mismatch check, and that a certified Split cursor with no actual jump retains the normal sum comparison. Do not forge a certified bad owner to manufacture these tests.

### 8.8 S06 — exact cancellation, unwind, and retry

Use a counting cancellation adapter that returns true at a prescribed poll ordinal, with no sleeps or external state. Use fresh certified cursors for independent arms.

| Operation / cancellation | Exact first-attempt outcome |
|---|---|
| advance(769), cancel at 1 | Cancelled; polls=1, probes=0, jumps=0, rows=0, docs_read=0, current=None, clean=false |
| Same cursor, cancellation disabled | Sequential retry reads 257 rows to (769,2); no new probes/jumps; frozen certified detail still omits positions |
| advance(770), cancel at 2 | First poll jumps/skips256 and reads (769,2); second poll cancels before EOF; docs_read=257, current=769, skip=true, clean=false |
| Previous cursor, advance(769) | Cached pair; zero polls |
| Previous cursor, cancellation disabled, advance(770) | One EOF poll; None; current clears; captured proof still permits terminal sum reuse |
| Previous cursor, advance(0) | None after one EOF poll; no cached resurrection |
| advance(767), cancel at 2 | One decoded row (385,3), docs_read=129, skip128, probes2; retry reads128 rows, no new jump |
| advance(767), cancel at 129 | 128 decoded rows through (766,1), docs_read=256, skip128; retry reads1 row |
| advance(767), cancel at 130 | Cancellation never fires: 129 polls/rows, result (769,2), skip128 |

For the successful/cancelled boundary cases, also record the successful healthy poll count before the refusal arms and assert it equals the literals.

Reuse FaultGuard::panic_before_read_body inside catch_unwind on a cursor with a prior current. Assert no new poll/probe/jump, unchanged last current/stream position for that failed read, clean=false, then sequential same-cursor continuation. Follow with a fresh same-owner certified cursor proving normal jump recovery.

Do not demand sequential-query cancellation parity from the new seek API: skipped physical rows intentionally cause no decoder polls. Instead prove its new explicit contract and the unchanged existing B/F public-query contracts.

### 8.9 C01 — conservative counts and actual work

In execute.rs's new test module, invoke the unchanged count_single_term_bounded_with using the sparse positional owner and all-live/masked slices. Warm the actual owner once before paired arms; use fresh budget/meter instances for each arm.

Assert every literal in §7.3, including:

- 257 actual physical rows and one authoritative EOF.
- Physical blocks 128/128/1.
- Live block counts 128/128/1 versus 126/126/0.
- Scanned frequencies 513 in both arms.
- Work totals 1541/1534.
- Peak leaf entries/bytes and complete RAII/explicit release.
- Existing F count route, no materialized leaf, no occurrence materialization.
- G seek_directory_probes=0 and committed_jumps=0.

Use actual F block/ledger witnesses. Do not infer cleanup merely from a successful result, and do not create a second count implementation as the oracle.

### 8.10 C02 — exact refusal values and same-owner recovery

Use the same prepared owner, fresh zero-consumed meter/budget per arm, and generous unrelated caps.

| Arm | Exact-at limit | One-under failure |
|---|---:|---|
| Scanned occurrences, both masks | 513 succeeds | limit512, requested513 |
| Total work, all-live | 1541 succeeds | limit1540, requested1541 |
| Total work, masked | 1534 succeeds | limit1533, requested1534 |
| Candidate bytes, all-live | 4112 succeeds | limit4111, requested4112 |
| Candidate bytes, masked | 4032 succeeds | limit4031, requested4032 |

Require SearchError::ResourceLimit with both literal fields, no returned partial count, exact ledger release, and zero G jumps. The masked scanned-limit row must still fail on the last physical posting even though it is dead.

After every failed arm, rerun on the SAME immutable owner and prepared live input with fresh generous limits and no cancellation. Require the complete count/work/ledger result. Do not “recover” only by rebuilding a different fixture.

### 8.11 Q01 — filtered public CountOnly

Use the real writer fixture on MemoryDirectory, then the seven real key deletions and a committed masked snapshot. Obtain both committed views through Index::open_with_limits after closing their writer/index. Require G1 response generation=Some(1), view_ordinal=0 and G2 generation=Some(2), view_ordinal=0. Delete the seven fixed keys through writer.delete_keys_for_retention(&keys, "perf07g-q01"), then commit.

For all-live and masked snapshots:

1. Standalone CountOnly returns 257/252 and enters the existing F bounded-count route.
2. Term+range CountOnly returns 128/126 and refuses that standalone shape, using existing generic lexical/typed membership.
3. Assert the complete UnifiedResponse: exact total, empty hits, no continuation, no aggregation, correct generation and view ordinal.
4. Compare with the existing scoped ForceMaterializedGuard reference over the SAME snapshot, without changing expected literals. Arm it only around the reference call, drop it, then rerun the standalone request and assert the bounded route has been restored.
5. Assert zero G seek probes/jumps for every public request.
6. Verify that the counted masked view came from the real snapshot preparation path, not merely an equal-length hand-built bitmap.

No change to bounded_count_target or generic execution is authorized if these tests already pass.

---

## 9. I01 — real filesystem seek and visibility lifecycle

Implement this body in the new unified.rs test module using real production components.

### 9.1 Topology and owned resources

Pass the literal real documents through AnalyzerRegistry and the Index writer into an immutable segment and a durable FsDirectory commit. Drop the writer/index, reopen a real guarded segment reader, complete the ordinary proof traversal, and exercise the new DocFreq advance with structural witnesses. Verify exact public counts through UnifiedSearcher on the same committed views.

Use one task-owned temporary root with process ID, monotonic test counter, and unique suffix. Create it only when absent; do not delete a pre-existing path to make setup succeed. Use an RAII fallback for failure cleanup plus explicit successful cleanup and absence assertion.

This is a close/reopen lifecycle, not a claim of process-crash or power-loss testing.

### 9.2 Exact schedule

1. Create 771 documents from §7.4. Commit G1. Assert generation1, one segment, 771 physical slots.
2. Drop writer and Index. Reopen through FsDirectory and the public Index API.
3. Pin/retain the G1 snapshot and a guarded reader. Obtain the exact effective-live view through prepared_effective_live_docs. Assert the real writer's common payload is positional Split: use the existing checked dictionary entry and parse_container(reader.bytes(), limits).body(SectionKind::Postings), then check the entry's first payload byte is marker 3 and posting count 257. Do not add a public introspection method. Reopened G1/G2 responses have generation Some(1)/Some(2) respectively and view_ordinal 0.
4. Before any query warmup, use a cold direct DocFreq cursor: advance(769) returns (769,2) after 257 sequential pairs and zero jumps. Call next to actual None to publish the complete proof.
5. Open a fresh cursor on the same retained owner: advance(769) returns (769,2) after 1 decoded pair,2 probes, 1 jump, 256 skipped rows; next reaches EOF. Also test gap target767 ->129 decoded pairs/skip128 on a fresh cursor.
6. Query standalone and term+range counts through UnifiedSearcher: 257 and 128. Save the complete responses.
7. Save the original segment's object key/descriptor from the real snapshot and read its bytes from std::fs::read(root.join(object_key)). Assert those actual disk bytes equal segment.bytes() and the descriptor.matches(&bytes) check succeeds. Retaining the snapshot's Arc alone is insufficient.
8. Obtain a new writer from the reopened G1 Index. Build exactly the seven DocumentKeys for physical IDs 0,1,382,385,766,769,770, then call writer.delete_keys_for_retention(&keys, "perf07g-i01"). Commit G2 without inserts, layout changes, or compaction. Require commit outcome (generation=2, documents=0, segments_added=0, no_op=false). Assert G2 has the same one physical segment and 771 physical slots, but 764 effective-live documents.
9. Drop the mutable writer/index and reopen G2 while retaining the G1 PIT/guard. Read the original object again from its actual filesystem path; compare to the saved disk bytes and verify its unchanged descriptor. Do not compare only two retained in-memory references.
10. Prepare G2's real effective-live view. Assert exact false positions and true elsewhere; slot/live counts are 771/764.
11. Warm G2's checked physical postings through actual EOF if its owner is cold. A new physical seek to769 must still return (769,2), even though G2 marks that document dead. This explicitly proves physical seek does not silently become a visible seek.
12. G2 public counts are 252 and 126; G1 held counts remain 257 and 128. Assert full response equality for held-G1 replay against its saved responses.
13. Exercise the original held G1 reader after the new commit/reopen: its eligible physical seek and complete EOF still succeed.
14. Drop all cursors, guards, snapshots, PIT/index/directory handles. Remove only the exact task root and assert absence.

Required pass marker, printed only after assertions and cleanup:

~~~text
PERF07G_I01_PASS physical=771 g1_live=771 g2_live=764 term=257,252 range=128,126 held=257,128 seek_last_rows=1 seek_gap_rows=129 root_removed=true
~~~

The existing F real-Fs I01 remains the separate semantic regression for its larger mutation/compaction/cursor/projection schedule. Do not duplicate its entire corpus or service campaign in G.

## 10. Ordered implementation and checkpoint schedule

### 10.1 Phase P0 — source and environment preflight

1. Read this plan, AGENTS.md, docs/DETAILED_PR_PLAN_AUTHORING_GUIDE.md, docs/TESTING.md, and the G/B/C/D/F sections of the architecture and performance roadmap.
2. Fetch main and the predecessor branch where available. Record full commit/tree identities, clean/dirty status, and live PR head if the transport ref lags.
3. Select BASE_G under §1.2. Create/use an isolated G worktree. Do not change a user's unrelated worktree.
4. Record exact tools before acceptance: rustc/cargo/rustfmt/clippy for 1.98.1 and 1.85.0; cargo-llvm-cov; Git; Bash; Python; OS/architecture; relevant target-directory and feature settings.
5. Verify the existing F QA12/QA17 repair source is present in the selected base. Do not reopen those repairs or recreate their historical tests/evidence.
6. Run the three small baseline bodies below. No full baseline workspace campaign is required.
7. Record the pre-implementation invariant audit: directory geometry versus complete proof, current/EOF/cancellation order, no prefix sum, actual API availability, and exact count ownership. This is a source inspection with a written checklist, not a manual approval meeting.

If all checks pass, **continue to P1 immediately**.

### 10.2 Phase P1 — test scaffolding and receipt runner

1. Add the cfg(test) module declarations and sparse fixture helpers with family-specific inputs.
2. Add the test-only G observation scope and counters at the real production sites.
3. Copy the existing local gate runner into the G artifact directory using only the allowed substitutions in §11.2.
4. Create the ten-row implementation/test checklist, initially NOT_STARTED.
5. Build the literal framing and independent expected-pair/count tables. Assert their internal constants before writing the optimized path.
6. Add S01/S02 skeletons only as an intermediate editing step; they are not implemented acceptance until every required assertion exists and executes.

A compiler error is an implementation issue; make the listed mechanical repairs and continue. Do not run terminal QA at this phase.

### 10.3 Phase P2 — implement the fixed cursor design

In this order:

1. Add/initialize the two private state fields.
2. Add shared lean result/current handling, preserving existing next output and polling.
3. Add the target-aware shared read wrapper/body integration.
4. Add upper-bound directory search and copied-reader preparation.
5. Add the atomic commit and narrow Split terminal-sum exception.
6. Add public advance/advance_with and their complete API documentation.
7. Complete and run S01/S02; correct only implementation deviations from §§4–5.
8. Inspect the diff to confirm no existing full/DocId advance, cache, format, or production search path was changed.

Continue to P3 after the focused checks pass.

### 10.4 Phase P3 — finish all adversarial and fallback rows

1. Complete S03 family/length/raw/sibling/limit rows.
2. Complete S04 actual proof histories, including real FIFO, refusal, contention, and poison.
3. Complete all six S05 literal corruption rows and the early-target corrupt-tail case.
4. Complete every S06 cancellation/unwind/retry row.
5. Run the seek-focused filter and REG-B/REG-F as relevant while fixing concrete defects.
6. Preserve failing attempts; do not replace a required fault case with a less demanding one.

Proceed once these bodies and their actual assertions are complete.

### 10.5 Phase P4 — exact counts and the real boundary

1. Complete C01/C02 with fresh meters and same-owner recovery.
2. Complete Q01 using real writer/deletion/snapshot paths and scoped reference controls.
3. Complete I01 using the exact FsDirectory lifecycle and cleanup.
4. Run all ten G bodies serially and with 8 threads; run the existing exact F I01.
5. Complete initial architecture/testing/roadmap documentation describing the implemented scope, still marked local verification pending.
6. Perform the source-level inventory audit in §12.1. Resolve implementation/focused prerequisites first, then proceed to P5's candidate-freeze steps. If anything is missing, continue implementation/focused diagnosis. Do not enter terminal QA.

### 10.6 Phase P5 — freeze and terminal acceptance

Complete the freeze requirements before admitting terminal gates:

1. After P4's implementation/focused inventory passes, commit completed implementation, tests, and verification inputs.
2. Record TESTED_G and its full tree in the external evidence directory.
3. Establish the clean-source receipt environment, finish the readiness record, and assert every READY_G condition is true. During the campaign, write progress/checklist/command-ledger drafts outside the repository so the frozen source remains clean. Import final documentation/evidence only in P6.
4. Only then run the terminal gates in §11.4 sequentially.
5. Classify failures under §13/§14.4; apply only authorized repairs and the exact rerun rule.
6. Preserve all attempts and source identities.

A passing terminal gate is an automatic continuation point to the next gate.

### 10.7 Phase P6 — evidence and closeout

1. Reconcile every checklist row against actual receipts and source.
2. Package evidence, verify the archive/member checksums, and resolve every cited path.
3. Apply documentation-only status updates. Establish source equivalence to TESTED_G.
4. Run final documentation/diff checks.
5. Prepare the PR description and final report in §16.
6. If the user's execution authorization includes publishing, push the G branch without force and open/update its own PR. For a still-unmerged F predecessor, target the F branch and explain the stacked dependency; once source-equivalent F reaches main, retarget to main. Do not mix the F diff into the claimed G delta.
7. If publishing was not requested, leave the committed branch and prepared PR text ready and report that outcome; do not ask for design confirmation or claim a push.
8. Do not poll CI or merge. Final local status is PERF07_G_LOCAL_ACCEPTANCE_COMPLETE_PENDING_CI when all local mandatory gates pass.

### 10.8 Checkpoint behavior

| Checkpoint | Normal successful action |
|---|---|
| P0 source/preflight complete | Record BASE_G; start P1 |
| Fixture/source invariant audit complete | Record; implement the fixed design |
| S01/S02 pass | Complete adversarial rows |
| Any other focused body passes | Continue remaining bodies |
| Missing body discovered | Implement it; readiness remains false |
| READY_G true | Freeze candidate and start terminal gates |
| A terminal gate passes | Record; run the next gate |
| Docs-only evidence correction | Verify equivalence and docs; do not restart code QA |
| Local acceptance complete | Prepare/publish as authorized and report; no CI wait |

There is no routine checkpoint requiring the coding agent to stop for permission.

---

## 11. Verification commands, topology, and evidence runner

### 11.1 Supported tools and environment

Use the source-inspected versions:

- Rust 1.98.1, explicitly pinned in current CI.
- Rust 1.85.0, the workspace MSRV.
- cargo-llvm-cov 0.9.1, the predecessor's recorded tool, with the 1.98.1 llvm-tools-preview component.
- Bash and Python3 for the existing receipt/fixture tooling.

Do not rely on an unverified moving stable alias. A local alias is acceptable only if rustc reports the exact prescribed 1.98.1 identity; the ledger records the actual command and version.

If a required tool is missing, install the named supported version/components using the normal project tool manager in task-owned/user space. Do not upgrade project dependencies, CI, or the toolchain policy. If setup is externally blocked, record the actual failure and continue independent implementation under D18.

Use one task-owned external working directory. Example initialization, executed from the G repository root:

~~~bash
G_WORK_ROOT="$(mktemp -d "$(dirname "$PWD")/perf07g-work.XXXXXX")"
G_EVIDENCE_ROOT="$G_WORK_ROOT/evidence"
export CARGO_TARGET_DIR="$G_WORK_ROOT/target"
mkdir -p "$G_EVIDENCE_ROOT"
~~~

Capture those resolved absolute paths. Preserve the same owned target directory through normal sequential gates; do not run two Cargo/coverage commands against it concurrently.

Record df -P . and the owned target filesystem before the campaign. If usage reaches 60%, inspect only task-owned generated outputs and apply D19. Never delete evidence, source, other worktrees, shared caches, or containers to satisfy a cleanup target.

No experimental execution overrides are allowed. The inherited runner already checks QUERVANT_PR15I_D3C_STRATEGY and QUERVANT_PR15I_D3C_PREFILTER_PROFILE are absent.

### 11.2 Reuse the existing local receipt runner

Source:

~~~text
docs/pr-artifacts/perf-07-f/run-local.sh
~~~

Destination:

~~~text
docs/pr-artifacts/perf-07-g/run-local.sh
~~~

Copy byte-for-byte, then make only these literal substitutions:

- PERF07F -> PERF07G
- perf07f -> perf07g
- perf-07-f -> perf-07-g
- The usage comment's illustrative +stable -> +1.98.1

Do not change runner behavior, status handling, source checks, external-evidence requirement, unique-label rule, or experiment-override checks. Validate with bash -n before committing.

For baseline P0 checks, use the original F runner on the clean BASE_G with PERF07F_EXPECTED_HEAD and an external baseline directory. Its F prefix identifies the reused harness, not ownership of the new baseline result.

For terminal checks:

~~~bash
TESTED_G="$(git rev-parse HEAD)"
TESTED_G_TREE="$(git rev-parse HEAD^{tree})"
export PERF07G_EXPECTED_HEAD="$TESTED_G"
export PERF07G_EVIDENCE="$G_EVIDENCE_ROOT/terminal-001"
G_RUN="docs/pr-artifacts/perf-07-g/run-local.sh"
~~~

Before admitting this environment, assert source status is clean and READY_G is recorded.

The runner captures argv, cwd, UTC times, before/after full source identities and cleanliness, combined output, command/tee/source/metadata statuses. Retain every file. A command exit0 is insufficient if tee or source verification failed.

Give retries unique labels and attempts their own directories. Never reuse a label or overwrite failed output.

### 11.3 Baseline and incremental gates

The baseline consists of these exact existing bodies, one each:

~~~bash
cargo +1.98.1 test -p quervant-core --all-features --lib \
  segment::reader::perf07b_tests::perf07b_r06_conversion_and_proof_timing \
  -- --exact --nocapture --test-threads=1

cargo +1.98.1 test -p quervant-core --all-features --lib \
  segment::reader::perf07b_tests::perf07b_r07_owner_extent_feature_and_limit_identity \
  -- --exact --nocapture --test-threads=1

cargo +1.98.1 test -p quervant-core --all-features --lib \
  search::execute::perf07f_tests::perf07f_x01_exact_count_all_details_and_masks \
  -- --exact --nocapture --test-threads=1
~~~

Record B01/B02/B03 and require exactly one executed test each. If an expected name is absent, list the registered names and apply D04/D20; zero tests is not PASS.

Incremental commands, executed when their bodies exist:

~~~bash
cargo +1.98.1 test -p quervant-core --all-features --lib perf07g_s \
  -- --nocapture --test-threads=1

cargo +1.98.1 test -p quervant-core --all-features --lib perf07g_c \
  -- --nocapture --test-threads=1

cargo +1.98.1 test -p quervant-core --all-features --lib perf07g_q01_ \
  -- --nocapture --test-threads=1

cargo +1.98.1 test -p quervant-core --all-features --lib perf07g_i01_ \
  -- --nocapture --test-threads=1
~~~

Expected body counts are6,2,1,1. A narrower individual body filter is authorized during diagnosis, with its expected count recorded.

Relevant existing regression commands:

~~~bash
cargo +1.98.1 test -p quervant-core --all-features --lib perf07b_ \
  -- --nocapture --test-threads=8

cargo +1.98.1 test -p quervant-core --all-features --lib perf07f_ \
  -- --nocapture --test-threads=8

cargo +1.98.1 test -p quervant-core --all-features \
  --test perf06_c2_physical perf07f_i01_real_fs_bounded_execution_lifecycle \
  -- --exact --nocapture --test-threads=1
~~~

REG-B must execute exactly 20 existing bodies: reader R01–R15, execute P01, and unified Q01–Q04. Verify the registered inventory rather than counting source helper functions. REG-F must execute the existing 12 F library bodies. Existing F I01 must retain its 48/1260/32/4/1 marker and cleanup assertion.

During implementation, repeat only gates affected by the last change or needed to diagnose a concrete failure. Do not run the complete terminal matrix after each partial body.

### 11.4 Terminal gate table

Run from the clean frozen G worktree, with the receipt environment above. Commands are shown literally; shell variables are those established in §11.2.

| ID | Command | Acceptance |
|---|---|---|
| G-LIST | bash "$G_RUN" G-LIST cargo +1.98.1 test -p quervant-core --all-features --lib perf07g_ -- --list | Exactly the ten named registered bodies |
| G-SERIAL | bash "$G_RUN" G-SERIAL cargo +1.98.1 test -p quervant-core --all-features --lib perf07g_ -- --nocapture --test-threads=1 | 10 passed; all literal rows/assertions implemented |
| G-PARALLEL | bash "$G_RUN" G-PARALLEL cargo +1.98.1 test -p quervant-core --all-features --lib perf07g_ -- --nocapture --test-threads=8 | 10 passed; thread-local observation/cleanup behavior |
| REG-B | bash "$G_RUN" REG-B cargo +1.98.1 test -p quervant-core --all-features --lib perf07b_ -- --nocapture --test-threads=8 | Exactly20 existing B bodies, zero failures |
| REG-F | bash "$G_RUN" REG-F cargo +1.98.1 test -p quervant-core --all-features --lib perf07f_ -- --nocapture --test-threads=8 | Existing12 F bodies pass |
| REG-FS | bash "$G_RUN" REG-FS cargo +1.98.1 test -p quervant-core --all-features --test perf06_c2_physical perf07f_i01_real_fs_bounded_execution_lifecycle -- --exact --nocapture --test-threads=1 | Existing real-Fs lifecycle and exact marker pass |
| QA01 | bash "$G_RUN" QA01 cargo +1.98.1 fmt --all -- --check | Exit0 |
| QA02 | bash "$G_RUN" QA02 cargo +1.85.0 fmt --all -- --check | Exit0 |
| QA03 | bash "$G_RUN" QA03 cargo +1.98.1 clippy --workspace --all-targets -- -D warnings | Exit0, warnings denied |
| QA04 | bash "$G_RUN" QA04 cargo +1.98.1 clippy --workspace --all-targets --all-features -- -D warnings | Exit0 |
| QA05 | bash "$G_RUN" QA05 cargo +1.85.0 clippy --workspace --all-targets -- -D warnings | Exit0 |
| QA06 | bash "$G_RUN" QA06 cargo +1.85.0 clippy --workspace --all-targets --all-features -- -D warnings | Exit0 |
| QA07 | bash "$G_RUN" QA07 cargo +1.98.1 test --workspace --all-targets | Zero failures |
| QA08 | bash "$G_RUN" QA08 cargo +1.98.1 test --workspace --all-targets --all-features | Zero failures |
| QA09 | bash "$G_RUN" QA09 cargo +1.85.0 test --workspace --all-targets | Zero failures |
| QA10 | bash "$G_RUN" QA10 cargo +1.85.0 test --workspace --all-targets --all-features | Zero failures |
| QA11 | bash "$G_RUN" QA11 cargo +1.98.1 llvm-cov --workspace --all-targets --fail-under-lines 85 | Zero test failures; workspace Lines >=85% |
| QA12 | bash "$G_RUN" QA12 cargo +1.98.1 llvm-cov --workspace --all-targets --all-features --fail-under-lines 85 | Zero test failures; workspace Lines >=85% |
| QA13 | bash "$G_RUN" QA13 cargo +1.98.1 doc --workspace --no-deps | Exit0 |
| QA14 | bash "$G_RUN" QA14 cargo +1.98.1 doc --workspace --all-features --no-deps | Exit0 |
| QA15 | bash "$G_RUN" QA15 cargo +1.98.1 bench --workspace --no-run | Compilation only; no timing claim |
| QA17 | bash "$G_RUN" QA17 env RUSTUP_TOOLCHAIN=1.98.1 bash benchmarks/scripts/test-scripts.sh | Existing script suite, zero failures; preserve QA17 fixture diagnostics |
| DOC01 | bash "$G_RUN" DOC01 git diff --check "$BASE_G" "$TESTED_G" | Clean complete G delta |
| DISK | bash "$G_RUN" DISK df -P . | Recorded actual use; apply owned-cleanup rule if needed |

Keep the familiar QA numbering; QA16 and QA18/QA19 are explicitly NOT_APPLICABLE to this scope. Do not invent missing commands to fill numeric gaps.

All coverage is applicable production Rust workspace coverage. No new exclusions, per-file substitute percentage, selectively omitted crate, or reduced threshold is authorized. Record **Lines** as Lines; do not transcribe Regions into that field. Inspect coverage of the new production branches as well as the aggregate floor.

The explicit G/B/F receipts supply scoped mechanism and regression evidence; the workspace gates supply the mandatory compatibility/coverage configurations. They are not substitute evidence for each other.

### 11.5 Applicability and deliberate exclusions

| Gate/topology | G disposition and reason |
|---|---|
| New G unit/contract cases | Mandatory; changed cursor behavior and proof state |
| New G real-Fs I01 | Mandatory; direct persisted-reader seek plus masks/held view |
| Existing F real-Fs I01 | Mandatory; existing public query lifecycle remains unchanged |
| Ordinary workspace QA, both supported toolchains/features | Mandatory for this new production feature under AGENTS/CI |
| Additional local RustFS / F T04–T06 / --ignored campaign | NOT_APPLICABLE: G changes no remote adapter, materialization, cache identity, persisted format, publication or remote query integration |
| Standalone benchmark adapter builds (old QA16) | NOT_APPLICABLE: no adapter/dependency/public-query signature change |
| F-specific external probe commands (old QA18/QA19) | NOT_APPLICABLE: no probe implementation change |
| Timing, profiling, cross-engine comparison | NOT_APPLICABLE; PERF-07-I |
| Hosted CI | Unobserved; do not poll, suppress, or claim pass |
| Merge/release | Outside execution authorization |

The prior user restriction to relevant QA for the QA12/QA17 amendment remains respected as historical scope; this plan does not rerun that amendment campaign. G is a new production feature, so its applicable repository QA runs once after G readiness. It adds no local RustFS campaign.

If a proposed implementation would make a currently excluded topology necessary, the proposal exceeds this design. Apply D15; do not quietly expand the source and then invent a verification waiver.

---

## 12. Readiness and invalidation rules

### 12.1 READY_G — all conditions required

Write a readiness record with one explicit boolean/evidence reference for each condition:

1. Every production item in §§4–5 exists, and the source diff remains within §3.
2. Every one of the ten bodies exists and is registered; every mandatory table row and assertion is implemented.
3. The six corruption mutations and their exact errors are present, not replaced by a generic checksum failure.
4. The same-owner recovery, actual cache histories, contention cleanup, cancellation/EOF states, physical-seek-versus-visibility distinction, and real-Fs cleanup are implemented.
5. Source-level checks confirm no production count/query call to new advance, no old advance rewrite, no new persisted/cache metadata, and no weakened assertions.
6. Current focused G serial/parallel runs and relevant B/F checks pass.
7. New G real-Fs I01 and existing F real-Fs I01 pass on the completed implementation.
8. No failed focused gate remains unclassified or unresolved.
9. Both Rust toolchains, required components, cargo-llvm-cov, receipt runner, disk space, and local filesystem topology are available.
10. Implementation/tests/configuration/runner are committed; TESTED_G and tree are recorded; source status is clean.
11. The tool-version manifest was captured before this terminal campaign and the evidence destination is external.
12. The invariant-to-test checklist has no NOT_STARTED, PARTIAL, or unapproved exception.

If any condition is false, continue implementation or narrow diagnosis. An effort estimate, long body, missing receipt, or unfinished fixture does not justify pretending readiness is true.

No human sign-off is required when this predicate becomes true. Record it and proceed.

### 12.2 Changes and required reruns

| Change after a gate | Required action |
|---|---|
| Production cursor/helper/EOF/API change | Refreeze. Rerun all G/B/F/real-Fs affected acceptance and the complete applicable Rust terminal matrix QA01–QA15, plus DOC. Existing QA17 may be reused only under the exact equivalence rule below. |
| Any G Rust test/fixture/observation change | Refreeze. Rerun its focused body/group and G serial/parallel; rerun all Rust gates affected by changed compilation/tests, including both workspace coverage regimes. Do not cite old test output as new acceptance. |
| Pure compiler/lint repair in the changed Rust code | Same source-change rule; make all such repairs before the normal terminal campaign where possible. |
| Verification runner behavior or invocation changes | Old affected receipts no longer establish that gate. Refreeze the runner and rerun every gate whose execution/identity/status capture changed. |
| Manifest, feature, CI, or dependency change | Outside normal scope; stop for design reconciliation. If separately authorized, refreeze and rerun every affected configuration. |
| Prose, status, receipt-link, archive-index correction only | Verify the entire changed path list and source equivalence. Run docs/link/diff checks. No code/coverage/service rerun. |
| Rustdoc/API comment change | Rerun affected doc builds and formatting; determine whether doctest inputs changed. If executable examples changed, rerun their affected tests/coverage. |
| Stack retarget only, same source/test/configuration tree | Record equivalence; no local code rerun. |
| Rebase/merge changes actual source/test/configuration inputs | Apply the relevant source/test rule; never relabel prior receipts as the new tree. |

Do not restart an unrelated script gate after a Rust-only repair if all of these are recorded: byte-identical benchmarks/scripts and profile example inputs, same script runner/command, same Bash/Python/tool versions and relevant availability, same environment, and no dependency from the changed Rust code to that fixture. Keep the successful script receipt attributed to its original tested source and write the explicit equivalence rationale. Otherwise rerun QA17.

QA17 is not entirely simulated tooling: test-scripts.sh runs the real pr07_report_metadata example through nested Cargo. The fixed RUSTUP_TOOLCHAIN environment above pins that call. Any production postings/decoder change invalidates QA17 and requires its rerun. A cfg(test)-only repair or semantics-preserving type alias may reuse it only when the preceding equivalence conditions are explicitly demonstrated.

Conversely, source equivalence is not established merely because a commit message says “docs only.” Inspect the complete path list and the actual changed verification inputs.

---

## 13. Preauthorized decisions and exception matrix

**Escalation owner is the human reviewer/user.** AUTO-RESOLVE rows require no approval; the recorded evidence demonstrates that the fixed preconditions held. DEFER/HARD STOP rows require an amendment only for the dependent unresolved choice.

The matrix is deliberately finite. Do not generalize a row to a superficially similar architectural change.

| ID | Observable trigger / source check | Category | Authorized action | Prohibited action | Evidence and affected gates |
|---|---|---|---|---|---|
| D00 | Successful stage/checkpoint or satisfied READY_G | AUTO-RESOLVE | Record outcome and execute the next prescribed unblocked step | Stop to ask whether to continue | Checklist/gate receipt; all stages |
| D01 | F unmerged; reviewed full source is available | AUTO-RESOLVE | Develop/test a stacked G branch from that exact source | Wait for CI/merge; reimplement F | BASE_G, predecessor mapping; P0 |
| D02 | Transport ref lags live PR, reviewed object is locally present | AUTO-RESOLVE | Verify full identity against live metadata and use the pinned object | Reset to a stale named ref; infer source from branch name | Both observations/full hashes; P0 |
| D03 | New source differs in G's proof/decoder/count/snapshot contracts | DEFER AND CONTINUE | Preserve new work; document exact delta; continue independent plan/tests investigation | Overwrite changes or redesign to accommodate them | Diff, affected invariants; dependent implementation blocked for reviewer |
| D04 | Unrelated dirty worktree or compatible existing G work | AUTO-RESOLVE | Preserve unrelated edits; use isolated worktree or continue verified compatible G implementation | Destructive reset/clean/stash, duplicate conflicting implementation | Status and worktree/base identity; P0 |
| D05 | Import, borrow/lifetime, formatting, unused-binding, or lint error in prescribed new code | AUTO-RESOLVE | Mechanical import/qualification/lifetime/type-alias/format correction preserving exact fields, values, order, ownership, assertions, and API | New public API, allow(dead_code), suppress warning, weakened check | Compiler diagnostic, narrow diff, focused rerun; applicable QA |
| D06 | New implementation selects ceiling block, mishandles current, adds a poll, or violates copied-reader/EOF rules | AUTO-RESOLVE | Correct it to the exact algorithm and state tables in §§4–5 | Choose another algorithm or relax the failing test | Reproduction, corrected line/site, S01/S02/S06 and affected gates |
| D07 | Missing mandatory body, fixture row, assertion, or recovery arm | AUTO-RESOLVE | Implement the specified missing work; keep readiness false until done | Label effort as external BLOCKED; run terminal QA to declare progress | Inventory row and focused result; READY_G |
| D08 | Ordinary/compact/legacy/frequency-only/unbound/dirty cursor | AUTO-RESOLVE | Use specified sequential fallback and preserve frozen detail | Broaden certification or add a new proof | S03/S04/S06 observations |
| D09 | At C, real B table creation/reconciliation refuses despite valid complete warmup and no injected fault | AUTO-RESOLVE | Preserve B R08 policy; record Unavailable/refusal, zero retained table charge, and any actually observable capacity; use generous owner for required positive path | Invent allocation measurements, change accounting, fake Ready, or skip positive tests | Exact C/refusal evidence, fallback and separate positive proof; S04 |
| D10 | Cache miss/refusal/contention/poison or genuine eviction | AUTO-RESOLVE | Apply §4.4/S04 frozen-mode rules; never wait/retry in production | Blocking cache lookup, seek-time recertification, added retained cache | Real history and work witnesses; S04 |
| D11 | Test expected value/input transcription differs from the literal plan | AUTO-RESOLVE | Correct only that transcription to the plan; verify fixture framing/input formula | Recompute expected values from candidate output or alter plan literals | Before/after fixture/assertion diff; relevant body |
| D12 | Real count behavior contradicts §7 after independent fixture verification | HARD STOP affected count work | Preserve complete reproduction and limits/ledger output; continue independent seek work only | Edit production C/D/F counting or redefine budgets to make it pass | Source/fixture identity and exact mismatch; C01/C02/Q01/I01 open |
| D13 | Required positive certification cannot be obtained even with valid full traversal and generous supported budget | HARD STOP affected seek acceptance | Diagnose with existing B receipts and report precise unmet condition | Install fake keys, disable proof checks, waive positive seek | B state/history and source; S01/S04/I01 open |
| D14 | A malformed owner fails before certification or during ordinary advance | AUTO-RESOLVE | Preserve exact typed failure and no publication; recover with specified valid owner | Treat corruption as empty list or certify geometry alone | K01–K06 receipts; S05 |
| D15 | Proposed fix requires format/cache/writer/query integration, H pruning/layout, another public API, unsafe, or dependency change | HARD STOP affected proposal | Retain fixed scope; request a design amendment if actually necessary | Implement it under “narrow fix” authority | Exact need and affected contract; reviewer decision |
| D16 | Contention test timeout | AUTO-RESOLVE limited diagnosis | Release held lock first, join/collect worker evidence, diagnose new blocking behavior against fixed nonblocking contract | Hang indefinitely, sleep/retry until green, omit row | Timeout/worker log; S04 and implementation fix under D06 if applicable |
| D17 | Mandatory test fails, then passes on retry | DEFER AND CONTINUE | Preserve all attempts; use the bounded diagnosis in §14.4; continue independent checks | Run-until-green, mark flaky without evidence, waive failure, replace failed receipt | Failure taxonomy; affected acceptance remains open |
| D18 | Required supported tool/component unavailable or setup denied | DEFER AND CONTINUE | Attempt ordinary task/user-space setup; record exact blocker; continue independent work | Change project versions, use unapproved substitutes, fabricate pass | Setup command/error, impacted gates; reviewer if unresolved |
| D19 | Disk use >=60% or owned build output exhausts space | AUTO-RESOLVE within owned paths | Record usage, stop active build safely, remove only reproducible generated output in the recorded G target directory, rebuild affected gate | Remove evidence/source/shared caches/other worktrees or broad container prune | Owned paths, before/after disk, rerun record |
| D20 | Expected test name/count absent after inventory | AUTO-RESOLVE only for verified module-path transcription | Confirm the same body/symbol in source and correct only the command's module qualification; otherwise use D03/D07 | Accept zero tests, choose another test, shrink inventory | Registered names/source mapping; G-LIST or baseline |
| D21 | Documentation/evidence-only follow-up | AUTO-RESOLVE | Establish full path/source equivalence and run docs/diff validation | Restart unchanged full campaign; attribute old receipts to new source without mapping | Path list, full hashes, DOC receipts |
| D22 | Legitimate same-source terminal result already passed but a narrow failure caused a later repair | AUTO-RESOLVE only under §12.2 | Reuse only explicitly equivalent unaffected inputs; otherwise rerun affected mandatory gates | Broad “already tested” assertion, unrecorded waiver | Dependency/equivalence table and actual tested identities |
| D23 | Hosted CI not observed or predecessor still unmerged after local acceptance | AUTO-RESOLVE | Finish local report as pending CI/dependency; publish only as authorized | Poll/wait, claim CI pass, merge | Honest final disposition |
| D24 | Agent estimates that remaining work is lengthy, costly, token-intensive, or beyond a self-imposed budget/deadline | AUTO-RESOLVE | Apply the user's unlimited-task-budget/no-time-limit instruction; continue all prescribed work and verification; checkpoint only if the platform actually forces a boundary | Stop arbitrarily, reduce scope, omit tests, call effort BLOCKED, request a new budget, or hand back optional unfinished work | Remaining-item checklist and continued execution; all phases |
| D25 | Case absent from this matrix, conflicting rules, or uncertain safety-critical proof assumption | HARD STOP affected work; DEFER independent work only | Preserve exact evidence and ask reviewer for the smallest amendment; continue only demonstrably independent tasks | Improvise architecture, choose a new contract, reduce tests or silently waive a gate | Symbol/line, reproduction, invariant, dependency map, decision requested |

When multiple rows apply, the stricter rule governs. A narrow compiler fix cannot authorize the architectural change prohibited by D15.

---

## 14. Evidence, documentation, and failure handling

### 14.1 Required artifact files

Under docs/pr-artifacts/perf-07-g/:

| File | Required content |
|---|---|
| plan.md | Approved/frozen copy of this plan, with any explicitly approved amendments separately identified |
| README.md | Scope, BASE_G/TESTED_G/tree/final evidence head, local status, residual limits, links |
| implementation-and-verification.md | Implementation and correctness inventories, actual work bounds, real topology, source equivalence, failure classifications |
| decisions.md | Only exercised matrix decisions and actual deferred/hard-stop cases, with evidence |
| checklist.tsv | Ten body rows plus production/design/readiness/integration/documentation rows; implemented, focused, terminal, disposition, and real receipt columns |
| commands.tsv | Every attempted gate, exact argv/tool regime/source/tree, exit statuses, test counts, coverage metrics, receipt path |
| run-local.sh | Narrowly copied receipt runner |
| evidence/README.md | Archive/member layout, extraction/check instructions, source attribution |
| evidence/tool-versions.txt | Actual pre-campaign version capture, timestamp, environment details that affect gates |
| evidence/terminal-<TESTED_G-short>.tar.gz | Raw terminal and relevant focused/baseline receipts, preserving failed attempts |
| evidence/terminal-<TESTED_G-short>-members.sha256 | Exact regular-file member checksums |
| evidence/SHA256SUMS | Archive and manifest checksums |

Do not fabricate a file that was never retained. If a diagnostic was performed but its receipt is missing, mark it unverified and exclude it from acceptance support.

### 14.2 Ledger fields

The checklist must keep these separate:

~~~text
item_id
required_contract_or_rows
implemented_status
focused_status
focused_receipt
terminal_status
terminal_receipt
disposition
notes_or_decision_id
~~~

A body existing is not execution evidence. A related regression test is not new feature acceptance. A whole-workspace pass does not prove that every prescribed table row was implemented.

The command ledger must include actual Lines, Regions, and Functions in distinct fields where emitted. Preserve skipped/ignored counts and the exact reason; an ignored required body is not PASS.

### 14.3 Packaging and final source mapping

1. Preserve raw receipt directories with their actual names.
2. Build the archive from a known task-owned staging directory. Do not include credentials, whole environment dumps, build targets, or unrelated data.
3. Hash every regular file using standard SHA-256 tooling. Use exact archive-relative names.
4. Extract into a fresh task-owned directory; verify member hashes, expected member count, and absence of extra unexpected files.
5. Verify every checklist/README/ledger link resolves to a real file or an exact archive member. No invented path such as a body-named directory when the runner actually stored a group log.
6. Preserve failed attempts alongside passes and attribute each to its own source.
7. If the final head differs from TESTED_G only by documentation/evidence, record the complete git diff --name-status result and source-equivalence determination.
8. Run both final delta checks:

~~~bash
git diff --check "$BASE_G" HEAD
git diff --check "$TESTED_G" HEAD
~~~

Also check the working tree diff before the final documentation commit. Validate repository-relative Markdown links against real targets; source references in this standalone plan may remain immutable external links.

### 14.4 Failure taxonomy and authorized diagnosis

Classify every mandatory failure as one of:

1. Introduced regression.
2. Feature implementation defect.
3. Deterministic pre-existing failure.
4. Nondeterministic/flaky failure.
5. Environment/harness failure.

For categories3/4, retain actual reproduction evidence. A failure message in a neighboring module or a successful retry is not enough.

Permitted diagnosis is narrow: rerun the failed body/command with identical inputs, or reproduce that exact failure on BASE_G in an isolated worktree. Do not start another full baseline campaign merely to label one failure pre-existing.

When a broad gate names one failing test body, diagnose that body with the same toolchain/features instead of repeating the entire broad gate. Repeat a whole coverage/tool command only when its own command-level failure or metric is the object of diagnosis. This does not waive the affected final gate after a repair.

Before an authorized corrective patch, permit at most one identical-input diagnostic repeat and one exact BASE_G reproduction of that failing body/command. A previous repeat already counts toward that limit. More diagnostic repeats require a specific amendment. A prescribed rerun after an actual authorized repair is verification of changed inputs and follows §12.2; it is not permission to keep retrying unchanged failures.

Fixes to new G implementation that restore this fixed design are authorized. Unrelated test infrastructure changes, new hook semantics, or acceptance waivers are not. If one is necessary, record the smallest proposed patch/decision and apply the scoped stop rule; do not repeat the F pattern of accumulating green reruns around an unresolved failure.

### 14.5 Documentation content

ARCHITECTURE must state:

- The new API and physical-ID/current/EOF/cancellation behavior.
- B's complete fact now authorizes this narrow Split prefix omission.
- Why directory geometry alone is insufficient.
- The atomic copied-reader commit and exact terminal frequency exception.
- The unchanged existing full/DocId advance methods and public query accounting.
- O(log B)+<=129 decoded pairs per admitted seek after opening, with opener/first-use costs stated.
- No format/storage/cache-policy change and no timing claim.

The performance roadmap must state:

- G seek is admitted only for clean frozen certified positional Split cursors.
- G exact counting uses the existing conservative implementation and is validated for all-live/masked/filtered/held views.
- H still owns query-level candidate pruning/layout and logical accounting integration.
- I still owns timing/qualification.
- Local completion remains pending hosted CI while CI is unobserved; do not mark unconditional DONE.

TESTING must map the ten bodies and identify the real-Fs topology plus the relevant existing F I01. Explain why no new local RustFS run was required; do not suggest that unit tests proved remote S3 behavior.

---

## 15. Acceptance criteria and reviewer checklist

### 15.1 Implementation gate

All must be true:

- The two public DocFreq methods exist and follow the fixed state contract.
- Every constructor initializes the skip flag; conversion initializes lean current correctly.
- Only the new target-aware path can commit a jump.
- Every jump is based on the rightmost validated floor block and moves both copied byte readers before atomic commit.
- The ordinary decoder remains the single decoder.
- The only relaxed terminal check is the prescribed Split certified-actual-skip frequency comparison.
- No new retained metadata/allocation, persisted format, query integration, or sibling advance behavior.
- Production changes are limited to postings.rs.

### 15.2 Correctness gate

All must be true:

- Ten bodies and all mandatory rows are implemented and executed.
- Literal outputs, work bounds, cancellation states, corruption errors, visibility/count limits, and same-owner recovery pass.
- Cold/refused/contended/poisoned/evicted histories exercise real mechanisms.
- Captured proof survives real eviction; unsupported/cold histories never jump.
- Real persisted reader exercises the jump; held/current snapshot count differences are correct.
- Existing B/F regressions and the existing real-Fs F lifecycle pass.
- Source-level adversarial review addresses each high-risk invariant below.

### 15.3 Required final adversarial self-review

Answer each with a code site and a test/receipt, or an unresolved disposition:

| Counterexample | What must prevent it |
|---|---|
| Target383 incorrectly skips to a block after385 | Floor search plus S01's129-row gap case |
| Geometry-valid wrong offset becomes skip authority | Full B proof and K05 |
| A later cache publication upgrades a cold cursor | Frozen conversion plus S04 |
| Cancellation commits a jump without a decoded current | Existing poll before preparation/commit plus S06 |
| EOF falsely compares observed 2 to header 513 after a legitimate jump | Narrow actual-skip proof reuse plus S02 |
| Blanket certified EOF waiver hides corruption on a non-skipping path | Flag false without commit, unchanged ordinary/compact checks, S05 and REG-B |
| Cache eviction causes relookup/failure during an already certified seek | Captured immutable fact plus S04 |
| Dead last block causes counting to stop early or erase scanned work | C01/C02 masked block and last-row refusal |
| Dictionary257 is returned as masked252 or filtered126 | Unchanged membership execution plus Q01 |
| New lean current changes old DocId behavior | Separate current fields and S03 sibling rows |
| In-memory retained bytes are mistaken for persisted immutability | Real disk reads in I01 |
| Successful retry hides a failed mandatory gate | Failure taxonomy, unique receipts, unresolved-gate rule |

Do not treat this self-review as an opportunity to design additional features.

### 15.4 Repository/evidence gate

- All applicable local terminal gates pass with exact tested identities.
- Both coverage regimes meet 85% whole-workspace Lines with zero test failures.
- Evidence hashes/member references verify.
- No unclassified failure or reduced-scope acceptance row remains.
- Documentation accurately limits structural and performance claims.
- Hosted CI is reported unobserved; no merge is performed.

---

## 16. Final report and suggested PR description

### 16.1 Required final coding-agent report

Lead with the actual disposition, then provide:

1. BASE_G, predecessor relationship, TESTED_G, full tree, final evidence head, and source-equivalence mapping.
2. The concrete new API and the exact admitted/fallback cases.
3. Source changes by file, separating production from cfg(test) and documentation.
4. Ten-body inventory and actual results; describe missing work plainly if any.
5. Literal structural evidence, including last-block1-row and gap129-row cases.
6. Exact all-live/masked/filtered counts and direct work/limit results.
7. Real-Fs topology, held-view/immutable-byte assertions, and exact-root cleanup.
8. Complete per-gate table, actual tool versions, test counts and Lines coverage.
9. Exercised decision IDs, failed attempts, classifications, unresolved conditions and authorized exceptions.
10. Evidence locations/hashes and honest CI/publishing status.

Permitted status strings:

| Status | Meaning |
|---|---|
| PERF07_G_IMPLEMENTATION_INCOMPLETE | Required source/body/row still missing |
| PERF07_G_IMPLEMENTED_FOCUSED_VERIFIED | Implementation and focused acceptance pass; terminal campaign not complete |
| PERF07_G_VERIFICATION_INCOMPLETE | A mandatory gate is failed, blocked, or unverified |
| PERF07_G_LOCAL_ACCEPTANCE_COMPLETE_PENDING_CI | All required local acceptance/evidence complete; hosted CI unobserved |

Do not use unconditional DONE while required hosted acceptance is unobserved.

### 16.2 Ready-to-adapt PR description

~~~markdown
## Problem

Existing Split postings contain 128-row directory entries, but the available
document/frequency cursor has no real seek operation. Directory geometry alone
does not prove that skipped records and offsets are valid. Public exact counts
also have visibility and accounting obligations that a physical term count
cannot replace.

## Change

Adds forward-only advance/advance_with to DocFreqPostingsReader. A clean cursor
already frozen in certified positional Split mode binary-searches the existing
borrowed directory and atomically advances copied doc/frequency byte readers.
The existing complete owner/extent proof authorizes skipped-prefix validation
reuse. Every other legal cursor state uses checked sequential decoding.

The new lean current, cancellation, and EOF contract is explicit. The terminal
frequency-total exception requires both certified mode and an actual committed
Split jump. Existing full/DocId advance and all production query counting,
budgeting, scoring, and selection remain unchanged.

G retains the existing conservative exact-count path and adds sparse all-live,
masked, filtered, resource-boundary, and held-snapshot acceptance.

## Validation

Fill only with actual TESTED_G/tree, command results, Lines coverage, ten-body
inventory, structural counters, real-Fs lifecycle, and retained evidence links.
State baseline/regression/feature evidence separately.

## Scope and limits

No persisted format, cache policy, writer/compaction, remote adapter, or query
pruning change. Admitted seek work after opening is O(log B) directory probes
and at most 129 decoded pairs; opener validation and first-use certification
remain. No timing or query-latency claim. H owns query integration/pruning;
I owns performance qualification. Hosted CI is unobserved; no merge requested.
~~~

Replace the validation instruction with actual results before publication. Do not publish unfilled template claims.

---

## 17. Source reference map

All links below point to inspected immutable source. Symbols are the authoritative lookup anchors; line numbers may move during implementation.

1. [Detailed PR Plan Authoring Guide](https://github.com/yduchesne/quervant/blob/ecca79f6e45cf3679a4991b8de8e56cb1567fa88/docs/DETAILED_PR_PLAN_AUTHORING_GUIDE.md) — especially §§3B–3G,17–20,27–33,40.
2. [AGENTS.md](https://github.com/yduchesne/quervant/blob/ecca79f6e45cf3679a4991b8de8e56cb1567fa88/AGENTS.md) — mandatory local verification, final reruns, real-boundary applicability.
3. [Testing policy](https://github.com/yduchesne/quervant/blob/ecca79f6e45cf3679a4991b8de8e56cb1567fa88/docs/TESTING.md) — required layers, coverage, meaningful integration.
4. [Fresh-main performance roadmap](https://github.com/yduchesne/quervant/blob/91359dbabbb4d815920fb9c1d3d6308fe91eddcf/docs/PERF_OPTIMIZATION_ROADMAP.md) — G/H scope and common acceptance.
5. [Reviewed-F architecture](https://github.com/yduchesne/quervant/blob/ecca79f6e45cf3679a4991b8de8e56cb1567fa88/docs/ARCHITECTURE.md) — Split/B proof, C visibility, D/F execution contracts.
6. [Postings implementation](https://github.com/yduchesne/quervant/blob/ecca79f6e45cf3679a4991b8de8e56cb1567fa88/crates/quervant-core/src/segment/postings.rs) — DocFreqPostingsReader; SplitStreams; PostingsValidationKey/Cache; into_doc_freq; read_one_with/body; read_doc_id; finish; existing advance methods.
7. [Primitive format reader](https://github.com/yduchesne/quervant/blob/ecca79f6e45cf3679a4991b8de8e56cb1567fa88/crates/quervant-core/src/segment/format.rs) — Copy ByteReader, checked bytes and position.
8. [Verified reader and B tests](https://github.com/yduchesne/quervant/blob/ecca79f6e45cf3679a4991b8de8e56cb1567fa88/crates/quervant-core/src/segment/reader.rs) — checked open_postings_entry; metered owner helpers; B R06/R07/R08/R10/R12; true Docs capability rejection.
9. [Live views](https://github.com/yduchesne/quervant/blob/ecca79f6e45cf3679a4991b8de8e56cb1567fa88/crates/quervant-core/src/segment/live_docs.rs) and [snapshot binding](https://github.com/yduchesne/quervant/blob/ecca79f6e45cf3679a4991b8de8e56cb1567fa88/crates/quervant-core/src/index/snapshot.rs) — prepared_effective_live_docs and owner identity.
10. [Count admission](https://github.com/yduchesne/quervant/blob/ecca79f6e45cf3679a4991b8de8e56cb1567fa88/crates/quervant-core/src/search/score.rs) — prepare_live_summary and exact_term_doc_frequency.
11. [Execution and ledger](https://github.com/yduchesne/quervant/blob/ecca79f6e45cf3679a4991b8de8e56cb1567fa88/crates/quervant-core/src/search/execute.rs) — count_single_term_bounded_with, MixedWorkMeter, CandidateBudget and F tests/witnesses.
12. [Unified execution](https://github.com/yduchesne/quervant/blob/ecca79f6e45cf3679a4991b8de8e56cb1567fa88/crates/quervant-core/src/search/unified.rs) — bounded_count_target, UnifiedRequest::count_only, complete response and scoped reference controls.
13. [Existing F fixture support](https://github.com/yduchesne/quervant/blob/ecca79f6e45cf3679a4991b8de8e56cb1567fa88/crates/quervant-core/src/search/perf07f_support.rs) — Family, segment_with_postings, install_terms_container, observation/reference helpers.
14. [Existing real-Fs acceptance](https://github.com/yduchesne/quervant/blob/ecca79f6e45cf3679a4991b8de8e56cb1567fa88/crates/quervant-core/tests/perf06_c2_physical.rs) — perf07f_i01_real_fs_bounded_execution_lifecycle and actual-object byte checks.
15. [CI workflow](https://github.com/yduchesne/quervant/blob/ecca79f6e45cf3679a4991b8de8e56cb1567fa88/.github/workflows/ci.yml) and [workspace manifest](https://github.com/yduchesne/quervant/blob/ecca79f6e45cf3679a4991b8de8e56cb1567fa88/Cargo.toml) — pinned 1.98.1, MSRV 1.85, actual workspace commands.
16. [Existing local receipt runner](https://github.com/yduchesne/quervant/blob/ecca79f6e45cf3679a4991b8de8e56cb1567fa88/docs/pr-artifacts/perf-07-f/run-local.sh) — source-qualified raw receipts.
17. [PR #141](https://github.com/yduchesne/quervant/pull/141) — live predecessor metadata at authoring; not a hosted-CI result.

---

## Final coding-agent instruction

Assume an unlimited task budget and no time limit. Implement the specified design, complete every mandatory row, verify incrementally, then run the terminal campaign only after READY_G. Do not stop because of estimated effort, elapsed time, token use, or a self-imposed deadline. Record successful checkpoints and keep going. Make the narrow authorized fixes without reconfirmation. For an unlisted case or a required architectural change, stop only the affected work, preserve exact evidence, continue independent work where safe, and request a specific amendment. Never fill a gap with an invented design, weakened oracle, fabricated receipt, or acceptance waiver.
