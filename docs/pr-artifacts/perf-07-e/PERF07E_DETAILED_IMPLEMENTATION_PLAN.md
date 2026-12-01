# PERF-07-E — Explicit per-field postings detail

**Execution contract for a coding agent.** This document fixes the design; it does not delegate format, query, compatibility, or test-oracle decisions to the implementer.

**Planning date:** 2026-11-30, America/Los_Angeles.  
**Repository:** `yduchesne/quervant`.  
**Prerequisite assumption supplied by the user:** PERF-07-D is merged and accepted.  
**Proposed implementation branch:** `dev/perf-07-e`.  
**Proposed draft PR title:** `PERF-07-E: explicit per-field postings detail`.

## 0. Read this execution contract first

Implement three explicit storage capabilities for indexed Text and Keyword fields: `Docs`, `DocsAndFreqs`, and `Positions`. Defaults remain `Positions`. A field that omits frequencies must never manufacture a frequency to satisfy scoring; a field that omits positions must never manufacture occurrences to satisfy a phrase. The new capability must survive schema encoding, segment writing, reader admission, query planning, mutation reconstruction, merge, commit, local reopen, and cold RustFS recovery.

**Continuous execution authorization:** Once the user authorizes execution of this plan, execute all its prescribed implementation, focused verification, terminal verification, documentation, branch-push, and draft-PR delivery stages without asking for routine reconfirmation. A successful checkpoint is an instruction to continue. Stop affected work only under an applicable HARD STOP, an unresolved human decision, or an essential external blocker. Record an isolated blocker and continue independent safe work. This plan does not authorize merging, releasing, changing repository policy, or approving an unresolved architectural exception.

**Verification cadence is mandatory.** Finish all required implementation, fixtures, assertions, and negative cases while running focused checks. Audit that inventory before freezing `TESTED_E`. Only then run the comprehensive local acceptance matrix. An unfinished mandatory test row prevents terminal readiness; a green partial suite or a `BLOCKED` label does not close that row. Do not run another comprehensive campaign just to demonstrate progress.

**Evidence is proportionate.** Record the tested revision, actual command, result, test count, coverage totals, and real-service topology. Preserve useful failure diagnostics and the structural observations specified here. Full passing logs may remain in `target/` or CI artifacts. This plan does not require Base64 archives, a second evidence-only test campaign, byte-frozen RED commits, or a manifest of every passing log. Never rerun a passing test solely to manufacture a missing raw-output archive.

**Unknown cases:** the decision matrix in §14 is exhaustive authorization, not a set of examples to generalize. An unforeseen condition stops its dependent implementation until the plan author supplies an amendment. Safe independent work may continue; the agent may not choose a new architecture, change an oracle to match its implementation, or waive an acceptance gate.

### 0.1 Starting identities and source admission

Two independently inspected sources ground this plan:

| Role | Exact identity | Use |
| --- | --- | --- |
| Accepted D executable source | `5624c039df0181f748652f3f6acf9ecd6064f4ee`, tree `a07f06cda385ee9510843e20725f852c9aea7047` | Accepted prerequisite; do not reopen D's completed review. |
| D final documentation head inspected | `540f24f37c74900bb3341ed169a179a27090bda4`, tree `d41e733c6eea6427dfe6c6f706b2b43716f8a44c` | Source paths and existing behavior described below. Its non-documentation files equal accepted D. |
| Fresh `main` inspected for policy | `42f74aeb68d7a10542484352393bc54c72fd909e` | Includes PR #139 and the authoring guide's new §3G terminal-readiness requirements. |
| Authoring guide blob used | `20764e1df2205584b3e2513d4c8f0ca6bab28697` | Governs this plan's staged verification schedule. |

The fetched planning-time `main` did not yet contain D. The user's assumption is intentionally honored: implementation starts from the actual post-D `origin/main`, not from the older fetched branch, and no D merge is part of this task.

At execution, fetch `origin/main`, record its full commit and tree as `BASE_E`, and compare its non-documentation files with `540f24f37c74900bb3341ed169a179a27090bda4`. The ordinary admitted case is identical non-documentation content, with D merged by merge commit, rebase, or squash and with documentation changes allowed. Do not require D's historical commit to be an ancestor when identical content proves a squash merge. If executable source, tests, manifests, lockfiles, workflows, or benchmark source differ, apply D02 before implementation. Never reset or clean a dirty user checkout to obtain this condition; create a separate worktree from admitted `BASE_E`.

Use these read-only checks from the repository root:

```bash
git fetch origin main
git rev-parse origin/main 'origin/main^{tree}'
git diff --name-only 540f24f37c74900bb3341ed169a179a27090bda4 origin/main -- . ':!docs/**'
git show origin/main:docs/DETAILED_PR_PLAN_AUTHORING_GUIDE.md
git status --short
```

`BASE_E` and later `TESTED_E` are measured identities, not values to invent in advance. Preserve foreign untracked files. Do not copy old D evidence into E or relabel it as E acceptance.

## 1. Purpose, scope, and explicit non-goals

PERF-07-B retained completed positional validation for immutable postings. D separated score demand from membership and counting. Neither changed what an indexed field stores: the production writer still constructs positional occurrences for indexed Text and Keyword values. E adds explicit field capabilities so data that an application deliberately does not require can be absent from the index.

The dominant invariant is:

> A field's declared postings capability is the same contract at every producer and consumer, and omitted information is rejected when required rather than reconstructed or fabricated.

### 1.1 In scope

- A public field-level `PostingsDetail` with legacy-compatible defaults and schema validation.
- Canonical schema descriptor v2 and one required container feature for explicitly reduced detail.
- True document-ID-only payloads with no frequency or positional stream, while reusing the existing frequency and positional encoders.
- A dedicated document-ID cursor and a separate document-only query-leaf representation.
- Typed query and direct-reader capability rejection, including absent terms and empty indexes.
- Correct writing, metadata admission, merge/remapping, mutation reconstruction compatibility, manifest propagation, PIT isolation, and local/remote reopen.
- Deterministic tests, one real filesystem E lifecycle, one real RustFS E lifecycle, applicable existing fault/regression suites, and repository QA.

### 1.2 Out of scope

- PERF-07-F bounded query blocks, elimination of all M-sized query buffers, or a new strict fast path for `Docs`.
- PERF-07-G/H seek, exact block counts, sort-aligned layout, sort pruning, or heap tuning.
- Timing, throughput, speedup claims, cross-engine campaigns, benchmark configuration changes, or baseline promotion. PERF-07-I owns those.
- Schema evolution in an existing index, live downgrade/upgrade of a field, automatic reindexing, or migration utilities.
- A new local/remote storage abstraction, provider change, publication protocol, or fix for mutation-free remote `compact()` publication.
- Changes to analyzer token semantics, stored-source retention, field norms, scoring mathematics, logical key identity, existing/default cursor bytes or public cursor representation, duplicate policy, or existing request defaults. The reduced-schema fingerprint extension in §6.4 is the sole authorized cursor change.
- Distributed services, vectors, additional dependencies, custom cryptography, global counters, unsafe code, or repository policy amendments.

## 2. Source-grounded facts and mandatory reuse

| Existing component | Verified location | Consequence for E |
| --- | --- | --- |
| Field definitions and three Boolean options | `crates/quervant-core/src/contract/schema.rs`, `FieldDefinition`, `FieldOptions` | Add detail to the definition; preserve the existing three-argument `FieldOptions::new` and all constructors' defaults. |
| Canonical schema and descriptor v1 | `segment/schema.rs`, `CodecSchema::{from_contract,encode,decode_metered}` | Extend the existing descriptor. Do not introduce a second schema owner. |
| Required features and container integrity | `segment/format.rs`, `SUPPORTED_FEATURES`, `ContainerBuilder`, `parse_container` | Use the existing versioned required-feature mechanism and vetted SHA-256 implementation. |
| Adaptive postings | `segment/postings.rs`, `encode_adaptive_postings_block`, split/compact reader paths | Reuse unchanged frequency/positional wire layouts. Existing constants named `DOC_ONLY` actually include frequencies. Never reinterpret those markers as true `Docs`. |
| Shared verified metadata and B certificate cache | `segment/reader.rs`, `VerifiedSegmentState`; `segment/postings.rs`, `PostingsValidationCache` | Retain ownership, metadata metering, nonblocking behavior, ordinary validation, and owner/extent binding. No additional cache. |
| Real builder | `segment/build.rs`, `SegmentBuilder::build`, `analyze_document` | Split accumulation by selected detail after the existing analyzer; do not mock or replace the analysis path. |
| Persistent norms | `segment/norms.rs`, `scoring_field_ids`, `encode_field_norms` | Keep actual token-length norms for every indexed Text/Keyword field, including `Docs`. Omitting a term's frequency is not permission to falsify a field's length. |
| D demand and membership execution | `search/unified.rs`, `search/execute.rs`, `search/plan.rs`, `search/unified_plan.rs` | Preserve D defaults and use its scoreless membership machinery. `Docs` takes the generic path in E. |
| Mutation query selection and reconstruction | `search/unified.rs::select_keys`, `index/query_selection.rs`, `index/reconstruct.rs` | Apply capability checks to selection; preserve stored/columnar reconstruction rules. |
| Commit and merge | `index/writer.rs`, `index/merge.rs`, `index/mod.rs::load_committed_at`, `segment/manifest.rs` | Propagate exact schema/features; preserve publication and immutable snapshots. |
| Production real-boundary harnesses | `tests/perf06_c2_physical.rs`, `tests/pr15g_b_rustfs.rs`, `tests/pr07_compatibility.rs`, `tests/pr13_remote_proxy.rs` | Extend the named harnesses with E cases and reuse existing lifecycle/fault paths. |

Paths in this table are relative to `crates/quervant-core/src/` except where a full prefix or `tests/` is shown. The source/reference appendix provides immutable links.

## 3. Invariants, adversarial checks, and boundaries

| ID | Falsifiable invariant | Required acceptance |
| --- | --- | --- |
| E01 | An unmodified/default field remains `Positions`; old schema bytes and accepted default behavior remain unchanged. | A01, F01, I02, B/C/D regression. |
| E02 | `Docs` payloads contain only document identity/framing; no frequency total, frequency stream, positions, offsets, or hidden occurrence array is encoded. | F02–F04, W01, Q01. |
| E03 | `DocsAndFreqs` stores exact positive term frequencies and no positional values; `Positions` preserves all five occurrence values. | F02, F05, W01, Q01, M01–M02. |
| E04 | Unsupported scoring/phrase requirements fail with the prescribed typed error independently of term existence, corpus size, or a Boolean branch's chance of matching. | A02, Q01–Q03, Q05–Q06, I01, RF01. |
| E05 | Metadata, schema, feature, field, and payload-kind disagreement is rejected before an incompatible verified owner or committed snapshot becomes usable. | F06–F07, M05. |
| E06 | For supported requests, exact membership, totals, order, score bits, projection, aggregation, and cursor/PIT binding agree with the specified oracle. | Q01–Q02, Q06–Q08, I01, RF01. |
| E07 | Corrupt selected postings fail before candidate callbacks/results; resource/cancellation failure leaves no retained query ledger or poisoned cache state. | F04, F08, Q04, Q06. |
| E08 | Merge copies only available detail, carries real norms, remaps live identities correctly, and leaves held readers/old bytes unchanged. | M01–M03, I02, I01, RF01. |
| E09 | Changing a field's detail on reopen is a schema mismatch; no silent schema evolution or loss of stored information occurs. | A01, M04–M05, P01. |
| E10 | Reduced-detail data survives actual local durability and remote cold bootstrap using the existing publication/cache machinery. | I01, RF01, existing local/remote fault suites. |
| E11 | Default B certification and C live-state lifetimes are preserved; true `Docs` needs neither a fake positional validation pass nor a certificate-cache entry. | F08, Q04, B/C/D regression. |
| E12 | E's new path has a fixed logical budget/cancellation contract, without claiming bounded-block execution or a speedup. | F08, Q04, terminal report. |

### 3.1 State and boundary coverage

Cover: absent and empty fields; an empty committed index; one posting; 2, 127, 128, 129, and 256 postings; one-byte and multi-byte document deltas; repeated terms within a value and across values; distinct fields sharing the same term; default and explicitly reduced schemas; all-live and masked snapshots; cold, repeat, and fresh-owner reads; complete EOF, early drop, error, cancellation, and unwind; generation changes, old PITs, compaction, and cold reopen. Numeric arithmetic uses checked operations; invalid counts must be rejected before allocation.

### 3.2 Oracle strategy

Use literal document IDs, frequencies, field lengths, positions, complete projected values, and sort tuples from the fixed corpora below. Use hand-specified byte layouts for the new `Docs` format. Compare supported `DocsAndFreqs` scores with the positional copy of the same logical field and with the existing independent BM25 reference arithmetic; a second call to the production scorer is not the sole oracle. Reuse the genuine pre-norms legacy index fixture for backward compatibility. Production encoders may construct valid setup containers, but corruption tests must alter actual bytes and recompute only outer integrity; they may not replace the real reader/evaluator with mocks.

### 3.3 Pre-implementation correctness gate

Before production edits, create the implementation/test inventory from §§4–12 and the matrix in §14. For every E01–E12 invariant, identify the implementing symbols and named assertions. Challenge it with at least these counterexamples: a scored absent term on `Docs`; a negated phrase on a frequency-only field; `Or(MatchAll, positive Docs term)`; a reduced schema with no postings; marker 4 mistakenly treated as frequency-free; a final corrupt document after earlier valid documents; a changed-detail manifest referencing otherwise valid old bytes; all-deleted compaction; and an old cursor used with a new PIT. Apply only preauthorized rules. This gate is a source/contract audit, not a requirement to run the entire QA matrix before implementation.

## 4. Frozen public capability and schema design

### 4.1 Public field API

In `contract/schema.rs`, add and re-export through `contract/mod.rs`:

```rust
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PostingsDetail {
    Docs,
    DocsAndFreqs,
    #[default]
    Positions,
}
```

Add `pub postings_detail: PostingsDetail` to `FieldDefinition`. Its existing `new` constructor always initializes `Positions`. Add the builder `with_postings_detail(mut self, detail: PostingsDetail) -> Self`. Add the same semantic field to `segment/schema.rs::CodecField`; copy it in `from_contract`. Do not change `FieldOptions`, its constructors, existing method signatures, or the meaning of `indexed`, `stored`, or `columnar`.

Reduced detail is legal only when `options.indexed` is true and `field_type` is Text or Keyword. Reject every other reduced declaration with the new exact typed variant:

```rust
SchemaError::InvalidPostingsDetail {
    field: String,
    detail: PostingsDetail,
}
```

Run this check after the existing field-definition validation checks so earlier invalid-option/type errors retain their precedence. `Positions` on a nonlexical or nonindexed field remains the inert existing default; it does not turn that field into a lexical/phrase field. Implement capability comparison with an explicit match table, not enum ordinal comparison.

| Operation | Docs | DocsAndFreqs | Positions |
| --- | --- | --- | --- |
| Lexical term/pattern membership | Supported | Supported | Supported |
| Exact count over supported membership | Supported | Supported | Supported |
| True per-document term frequency | Unavailable | Supported | Supported |
| Positive lexical BM25 contribution | Typed rejection | Supported | Supported |
| Phrase matching on Text, any demand/polarity | Typed rejection | Typed rejection | Supported; Keyword Phrase remains unsupported |
| Stored projection and column-based operators | Existing independent field flags govern | Same | Same |

### 4.2 Canonical schema bytes

Keep `CodecSchema` semantic, without a retained wire-version field or a new schema-compatibility layer.

- If every field is `Positions`, encode descriptor `u16=1` and exactly the old bytes.
- Otherwise encode descriptor `u16=2`. Each field uses the v1 layout with one `u8` immediately after its options byte and before the analyzer-presence byte: `0=Docs`, `1=DocsAndFreqs`, `2=Positions`. Include the byte for every field. Leave the existing reserved `u16` at zero.
- Decode v1 by assigning `Positions` to every field. Never infer a schema capability from a historical payload marker.
- Decode v2 with the same schema-validity rules as the public API. The per-field minimum encoded size is 14 bytes, versus 13 for v1; perform the matching `count_min_bytes` check before vector allocation. Existing `DecodeBudget`/`MetadataMeter` charging and fallible allocation remain mandatory. Keep `reader.rs::SCHEMA_MIN_FIELD_BYTES = 13` and its conservative `decode_allowance` bound unchanged: that still safely bounds v2 and must remain correct for v1. Only the schema decoder’s version-selected `count_min_bytes` uses13/14.
- Reject an unknown detail tag with `SegmentError::Corrupt { context: "schema postings detail", detail: "unknown detail tag".to_owned() }`.
- Reject an illegal persisted field/detail combination with the same context and detail `"reduced detail requires indexed text or keyword"`.
- Reject v2 containing only `Positions` with the same context and detail `"version 2 requires reduced detail"`. A default schema has one canonical encoding; no force-v2 switch is authorized.

Add the private helpers `CodecSchema::has_reduced_postings_detail()` and a stable detail-to-wire-tag function reused by schema and cursor code. Do not serialize Debug strings or Rust enum discriminants. Because the new field is inline, existing actual-capacity accounting for `CodecField` charges its real layout automatically; do not invent a separate retained table.

### 4.3 Required feature and compatibility rule

Reserve **`FEATURE_FIELD_POSTINGS_DETAIL = 0x0011`, version 1** in `segment/format.rs`; add it to `SUPPORTED_FEATURES`. The feature namespace is separate from the section-kind namespace. If that feature ID is occupied on the admitted execution base, stop under D29; do not choose another number.

This required feature must be present if and only if the schema uses canonical descriptor v2. Enforce this in both segment and manifest encode/admission paths. An optional declaration does not satisfy a required capability. An unknown required E feature version uses the existing `UnsupportedFeature { feature_id, version }` before payload interpretation.

The E feature selects an extended adaptive postings family and is mutually exclusive with both `FEATURE_SPLIT_POSTINGS` and `FEATURE_ADAPTIVE_POSTINGS` in a segment. It is not combined with the old adaptive feature merely because some term payload bytes are reused. No container major/minor, section ID, manifest payload version, checksum algorithm, or mutation-state format changes.

An E segment always requires valid `FIELD_NORMS` feature and section, including no-term/zero-document segments. Keep the exact current norm format and field-ID set. `Docs` norms remain true analyzed token counts. Dictionary and postings sections remain a pair; both may be absent when there are no terms. E remains declared regardless of whether there are postings.

## 5. Frozen wire formats, writing, and reader behavior

### 5.1 Module and representation map

Create **`crates/quervant-core/src/segment/docs_postings.rs`**, crate-private, for the true Docs encoder/decoder. Declare it in `segment/mod.rs`. Keep the thin public `DocIdPosting`/`DocIdPostingsReader` facade in `segment/postings.rs`, and re-export it at the segment root beside the existing postings types. Do not add `PostingsReader::into_doc_ids`; it is unnecessary for this design.

Define one crate-private `TermPostingsBuffer` in `segment/postings.rs`:

```rust
pub(crate) enum TermPostingsBuffer {
    Docs(Vec<u64>),
    WithFreqs(Vec<Posting>),
}
```

Use this closed representation in both builder and merge. No trait-object abstraction, duplicate per-module enum, second full copy of a term's postings, or new cache is authorized. Existing `Posting`, `DocFreqPosting`, B decoder states, and strict query pair-vector types remain unchanged.

### 5.2 Frequency and positional payloads

`Positions` uses the existing adaptive encoder with genuine `Posting` values and occurrence vectors. Preserve every occurrence's `position`, `position_length`, `value_index`, `start_offset`, and `end_offset`.

`DocsAndFreqs` uses that same encoder with genuine frequencies and empty occurrence vectors. Existing markers 4/6/2 remain frequency-bearing. Existing markers 5/7/3 remain positional. Lists above 128 continue to use the existing split-v1 representation. Do not change the existing encoder or wire bytes to accommodate true Docs.

### 5.3 True Docs payload, version 1

All fixed integers are little-endian; all varints use the existing canonical unsigned LEB128 implementation. A true Docs payload has **no** frequency total, frequency value, frequency-stream length, positional-stream length, or frequency/position directory offset.

| Count | Marker | Exact header before document stream |
| --- | --- | --- |
| 1 | `8` | `marker:u8, version:u8=1, doc_stream_len:varint` |
| 2–128 | `9` | `marker:u8, version:u8=1, posting_doc_count:varint, doc_stream_len:varint` |
| >128 | `10` | The 32-byte header below, followed by document stream and directory. |

| Blocked header offset | Width | Required value |
| ---: | ---: | --- |
| 0 | 1 | Marker 10 |
| 1 | 1 | Version 1 |
| 2 | 2 | Flags 0 |
| 4 | 4 | `block_docs=128` |
| 8 | 4 | `block_count=ceil(posting_doc_count/128)` |
| 12 | 4 | Reserved 0 |
| 16 | 8 | Posting document count |
| 24 | 8 | Document stream length |

For a singleton/short list, the first ID is absolute and later IDs are strictly positive deltas. For blocked lists, each 128-document block begins with an absolute ID and later IDs in that block are positive deltas. Global document order remains strictly increasing across block boundaries. After the document stream, the directory contains exactly `block_count` entries of 24 bytes: `(first_doc_id:u64, first_posting_ordinal:u64, document_stream_offset:u64)`. Offsets are relative to the document stream. `advance` stays sequential; this metadata does not authorize block skipping.

Implement the crate-private encoder:

```rust
encode_doc_id_postings_block(
    segment_doc_count: u64,
    doc_ids: &[u64],
    limits: &SegmentLimits,
) -> SegmentResult<Vec<u8>>
```

Validate/sum sizes before output allocation. Reject empty term lists, count above `max_postings_per_term`, count above segment document count, out-of-range IDs, duplicate/decreasing IDs, and checked-arithmetic overflow. Do not sort or repair input. Check the exact output allocation with the existing limit helper, reserve one final buffer fallibly using `ByteWriter::try_with_capacity`, then emit header and stream. For blocked output, make a bounded second scan of the supplied IDs to emit the directory and calculate offsets; do not allocate a directory scratch vector. Check the final encoded length equals the precomputed size.

Reuse `ByteReader::varint`, `ByteWriter::varint`, and `postings::compact_varint_len`. A narrow change of that sizing helper's visibility to `pub(super)` is authorized; copying its algorithm into a second helper is not. Its existing test-only width observation remains intact.

### 5.4 Builder algorithm

Retain `analyze_document`, registry binding, tokenization, physical remapping, and norm accumulation. Compute each field's norm from the original analyzed token count before mode-specific grouping.

For each document/field, branch once:

1. **Positions:** keep the existing ordered `term -> Vec<Occurrence>` grouping and `Posting` construction.
2. **DocsAndFreqs:** group `term -> checked u64 count`; construct `Posting { doc_id, freq: exact_count, occurrences: Vec::new() }`. Do not allocate occurrence vectors.
3. **Docs:** deduplicate terms with an ordered set; append the physical ID once to each term's Docs buffer. Do not retain per-term counts or construct a `Posting` with a placeholder frequency.

Keep canonical field/term order. Dictionary `doc_freq` is the vector's document count, never a token sum. Emit Docs with the new encoder, other modes with the existing adaptive encoder. Separate `has_postings = !dictionary_fields.is_empty()` from `has_positional_postings` after mode selection. The first controls Dictionary/Postings section emission and the old default adaptive-family decision; the second controls only `FEATURE_POSITIONAL` in E and means an actual dictionary extent belongs to a Positions field. E's family flag follows the reduced schema even with no postings. Apply this same separation to `build_merged_segment`; changing the meaning of the old shared Boolean without splitting these uses would incorrectly omit Docs-only/DF-only postings. For all-default segments, preserve the old feature decisions and deterministic bytes exactly.

### 5.5 Reader admission and ownership

Extend the existing `decode_metadata` dictionary extent walk; do not add a per-query dictionary scan. Preserve existing-family validation order. For an E segment, after outer integrity/required-feature support and schema/norm validation:

- Check the existing dictionary/postings pair and checked extents.
- Reject conflicting family features.
- Require every dictionary field to identify an indexed Text/Keyword field.
- Reject an empty term extent before reading its marker.
- Check the first byte against the field: Docs permits 8/9/10; DocsAndFreqs permits 2/4/6; Positions permits 3/5/7. No 0/1 markers in E.
- Check exact `FEATURE_POSITIONAL` presence for E from actual Positions extents.

Do not fully decode bodies at admission; late corruption stays a cursor/traversal error. Do not relax the existing container integrity, dictionary-count, extent, column, stored-data, or norm checks. New schema metadata belongs to the existing verified owner; the new document cursor borrows its immutable byte slices. There is no extra retained postings cache or synchronization.

### 5.6 Public document-ID access and capability rejection

Add:

```rust
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DocIdPosting { pub doc_id: u64 }

pub struct DocIdPostingsReader<'a> { /* private state */ }

// SegmentReader methods:
pub fn doc_ids(&self, field_id: u32, term: &str)
    -> SegmentResult<Option<DocIdPostingsReader<'_>>>;
pub fn doc_ids_for_entry(&self, entry: &DictionaryEntry)
    -> SegmentResult<DocIdPostingsReader<'_>>;
```

The public cursor provides `posting_doc_count`, `next`, `next_with`, `advance`, and `advance_with` with the existing analogous signatures and cancellation type. Internally choose once between the new borrowed Docs decoder and an existing `DocFreqPostingsReader`. Dispatch by the verified segment family first: only an E-family segment may interpret markers8/9/10 as true Docs. Legacy/split/adaptive families always use their existing feature-selected accessor, even when a forged entry selects bytes beginning with8/9/10; no cross-family marker-sniff fallback is permitted. For existing families and E frequency/positional payloads, construct the doc-frequency view through that existing checked accessor and exactly one `into_doc_freq()` conversion, then discard only its returned frequency. Preserve all validation, limits, EOF, and B certificate behavior of that path.

True Docs opens the new decoder, checks payload count against `DictionaryEntry.doc_freq`, and carries no B binding. The field-free `doc_ids_for_entry` retains O(1) checked extent selection: admission already established each actual extent's field/marker relationship. Do not scan the dictionary to rediscover the field. Forged or mismatched entries must still hit the existing extent/count checks, and may never obtain a certificate before those checks.

Add exactly:

```rust
SegmentError::PostingsCapabilityUnavailable {
    required: PostingsDetail,
    available: PostingsDetail,
}
```

Existing `postings(field_id, term)` on a known Docs field returns required `DocsAndFreqs`, available `Docs` **before term lookup**, including absent terms/no dictionary. Preserve existing unknown-field lookup behavior. Existing `postings_for_entry` checks its section/extent and rejects a true Docs marker with that capability error only inside the E family; old-family malformed-marker errors remain unchanged. Otherwise it retains the old parsing/count/cache path. DocsAndFreqs full `Posting` access remains legal and returns real frequencies with empty occurrence vectors. The query planner, not an invented occurrence, enforces phrase requirements.

### 5.7 New Docs cursor validation and state

At open, validate the known marker/version; canonical count range for its marker; count against the existing fixed per-term maximum; count against the supplied segment document count; zero flags/reserved; exact block geometry; checked total extent length; and minimum one encoded byte per posting, in that order. Do not add a global segment-document-limit check to this standalone cursor. Keep the directory as a borrowed slice. Validate each entry's ordinal equals its index times 128, first offset is zero, later IDs/offsets strictly increase, IDs are in range, and offsets remain within the document stream. The private decoder type and constructor are `pub(super)` for the segment facade and segment test module; they are not public crate API.

At `next_with`, poll cancellation first, including after EOF. A cancellation returns without consuming data. If already finished, return `None`. Otherwise, if the declared count was consumed, require stream exhaustion before setting finished and returning `None`. Before the next decode, apply the existing decoded-entry limit to `docs_read+1`. At block starts, check actual byte offset against the directory, decode an absolute ID, check it against the directory's first ID, and enforce global order. Else decode a canonical positive delta, checked-add it, and enforce range/order. Update state only after successful semantic checks.

`advance(target <= current)` returns the current item using the existing forward-only convention, with no extra poll; otherwise repeatedly call `next_with` until the target or terminal EOF. No random seek. A successful last posting is not terminal validation: the following EOF call is required.

For the new Docs decoder only, latch every non-cancellation traversal/limit/terminal error as `failed=true`. Subsequent `next_with` orders its checks as cancellation first, failed second, then ordinary EOF/body state; a latched cursor returns `Corrupt { context: "document-only postings", detail: "cursor previously failed".to_owned() }`. Cancellation does not consume bytes or set/reset the latch. The DocId facade clears its cached current ID on every non-cancellation error so `advance` cannot return an old successful ID after failure. Higher-capability wrappers continue to delegate their original decoder semantics. Query execution propagates the first error immediately; no partial response or cached proof may result.

True Docs has no frequency-specific or occurrence-allocation preflight because those values do not exist. Analyzer/token limits still apply during writing. Higher-capability document-ID views retain their existing real-frequency and occurrence-validation preflights.

### 5.8 B/C interaction and exact scope

Docs never looks up, publishes, or allocates a postings-validation certificate. DocsAndFreqs remains ineligible for positional certification, as existing nonpositional payloads are. E Positions uses B's unchanged owner-bound cache, ordinary-first traversal, terminal-only publication, single conversion lookup, try-lock behavior, refusal behavior, and error/cancellation/unwind disarming. Full positional reads keep reading positions even after certification. C's physical/effective live ownership, masks, count, and all-live summary are unchanged.

## 6. Frozen query planning and execution design

### 6.1 Requirement matrix and typed error

Add this variant to `contract/error.rs::InvalidQueryReason`:

```rust
UnsupportedPostingsDetail {
    field: String,
    required: PostingsDetail,
    available: PostingsDetail,
}
```

The public error is `SearchError::Query(QueryError::InvalidQuery(...))`. Existing batch and mutation conversions already preserve this family; do not add an `ExecutionFailure` substitute.

| Compiled leaf | `needs_scores` and polarity | Required detail |
| --- | --- | --- |
| Term / MultiTerm | Scores required and leaf occurs positively under existing even-Not policy | DocsAndFreqs |
| Term / MultiTerm | No scores required, or only negative occurrences | Docs |
| Phrase | Every demand, every polarity, including zero/one analyzed tokens | Positions |

Prefix, Glob, Regex, and Fuzzy use MultiTerm. A lexical Keyword Term remains lexical; a columnar Keyword `In`/`NotIn` remains typed. Do not reroute a lexical request to a typed operator to avoid a capability error. This matrix applies only to operators already executable on the field type. Keyword Phrase retains the earlier `SearchError::UnsupportedOperator { operator: "phrase_on_non_text_field" }` compilation error for every detail; Positions does not newly enable it.

Implement `search/plan.rs::validate_postings_requirements(leaves, positive_indices, codec, needs_scores)`. Walk interned leaves in their existing vector order, read the explicit field ID even if analyzed terms are empty, resolve the field, derive the requirement from the table, and return the first unsupported leaf. A missing compiled field is an internal corrupt-index error. Use the explicit capability table, never enum-order arithmetic.

Call it after successful full compilation and before segment opening:

- `LexicalSearcher::search`: `needs_scores=true`.
- Unified search: `needs_scores = request.demand == QueryDemand::Legacy`.
- `UnifiedSearcher::select_keys`: `needs_scores=false`.

Preserve the existing earlier ordering of query/sort/top-K/projection/demand validation, cursor validation, analyzer/automaton compilation, compilation cancellation, and compilation limits. Do not move this check into demand-agnostic `Query::validate`, or skip validation of nonmatching Boolean branches. An unsupported scored Docs term rejects even when absent, all-deleted, analyzed to no terms, or masked by `Or(MatchAll, ...)`. A negated phrase still needs positions. A Docs term reached only through odd Not parity remains a legal membership exclusion.

### 6.2 Separate Docs membership representation

Add to `search/execute.rs`:

```rust
// Existing LeafData variants remain intact.
DocsOnly { field_id: u32, terms: Vec<DocTermPostings> }

struct DocTermPostings {
    term: String,
    doc_ids: Vec<u64>,
}
```

In `build_leaf_data`, branch once for each Term/MultiTerm leaf. Docs uses the dedicated document-ID accessors; frequency/positional fields retain their existing doc-frequency path. For each decoded Docs row, charge one physical presence record with `work.charge_scanned(1)`, use the existing live-mask bounds check, and retain only live IDs. Reserve the existing logical one entry/16 bytes before each live append and reserve actual vector memory fallibly. The accounting `1` represents one stored presence record; it is never assigned to a term-frequency field.

Extend membership tests, upper-bound calculation, and result-set construction with the Docs IDs. Fully traverse and validate all required term postings, including terminal EOF, before any candidate callback for the segment. Do not use `doc_freq` as a substitute for actual masked membership. Add a defensive scoring arm returning `CorruptIndex { detail: "document-only leaf reached scoring".to_owned() }` if a positive Docs leaf bypasses public preflight. Negative leaves retain the existing no-scoring behavior.

The new mode's logical contract is explicit: scanned posting occurrences count one physical document-term presence record for Docs; existing DocsAndFreqs/Positions count actual frequency, including dead documents. Do not change the existing budget names or lower existing-mode charges.

### 6.3 Conservative routing and mutation selection

Make the shared `single_term_postings_eligible` predicate return false for Docs. This excludes both the older pair-vector candidate shortcut and the newer strict route; changing only `strict_term_static_target` is insufficient. Docs uses generic scoreless/membership execution in E. CountOnly uses its existing membership visitor. Do not invoke strict cardinality preparation for a statically declined Docs target. DocsAndFreqs and Positions keep their existing eligible routes.

`select_keys` deliberately retains statistics work in the accepted source. Preserve that call unchanged for all existing fields. If its scoring-field list includes Docs, pass a filtered list excluding only those IDs; keep the same expansion positive-term map and live-summary preparation. Do not remove the old fields' statistics/cancellation work as an incidental optimization. Positive Docs search under Legacy has already rejected; no broad scoring rewrite is needed.

### 6.4 Cursor identity

Keep every all-default schema fingerprint byte-for-byte unchanged, including D's golden values. In `search/unified_cursor.rs::fingerprint`, first calculate the existing base digest exactly as today. If every field is Positions, return it. Otherwise hash these bytes with the existing `sha2` code, in order:

1. ASCII `quervant-unified-cursor-postings-detail-v1` with no terminator.
2. The 32-byte existing base digest.
3. Canonical field count as little-endian `u64`.
4. For each canonical field: ID as little-endian `u32`, followed by its stable detail tag from §4.2.

Then apply the existing demand-domain wrapper exactly as D does. No cursor serialization/version, custom hash, query AST byte encoding, typed cursor, or mutation-idempotency encoding change. Wrong PIT retains its existing precedence over a fingerprint mismatch. A same-query/sort/schema with a different detail produces a different unified fingerprint; this does not authorize schema changes within an index.

## 7. Merge, manifest, reconstruction, and compatibility

### 7.1 Manifest and committed admission

Add E to writer and merge candidate manifests iff the semantic schema has reduced detail, before their existing canonical feature sort/dedup. `Manifest::{encode,decode}` enforces the same equivalence and requires every segment reference's E feature bit to agree with that schema. Decode must check **both** copies of manifest features: the outer container's required features and the embedded manifest payload's required features. Neither copy can substitute for the other. This includes tombstone-only and zero-segment generations. Default manifests retain their existing bytes. Scope the extra correspondence check to E; do not incidentally redefine unrelated historical feature precedence.

Immediately after `SegmentReader::open` in `index/mod.rs::load_committed_at`, before adding it to candidate vectors, perform these checks in this exact order. First require the opened segment's E feature bit to equal its manifest reference's E bit. On mismatch return `IndexError::CorruptCommittedState { detail: "segment postings-detail feature differs from manifest reference".to_owned() }`. Then require normalized `reader.schema() == &manifest.schema`. On schema mismatch return:

```rust
IndexError::SchemaMismatch {
    detail: "committed segment schema differs from manifest schema".to_owned(),
}
```

Read the already-opened reader's `required_features()` directly for the first check; do not clone its bytes or open it again. Retain the existing `support::meta_from_bytes` reuse where writer/merge construct metadata. Do not build another feature registry. Remote bootstrap already compares the manifest schema and later reaches local committed loading; preserve that path and its download/publication ownership. Checking the E bit first makes the actual-feature mismatch observable; checking schema first would mask that case because each valid E segment already binds its feature to its own schema.

### 7.2 Compaction algorithm

Keep source admission, exact schema equality, visibility selection, deterministic remapping, existing no-op rules, cancellation stages, columns/STORED/JSON/spatial processing, mutation state, generation allocation, and publication ordering. Change postings accumulation/encoding only:

1. Iterate source dictionaries in the existing deterministic order.
2. For Docs, use `doc_ids_for_entry`, retain remapped live IDs in the Docs buffer, and encode with the new Docs encoder.
3. For DocsAndFreqs, use the real doc-frequency cursor, retain remapped IDs and true frequencies with empty occurrences, and use the existing adaptive encoder.
4. For Positions, retain the existing full traversal and every occurrence field, changing only physical document IDs through the existing map.
5. Output dictionary `doc_freq` is surviving document count. Omit an output term only when that count is zero. Do not sort by requested search order or reanalyze STORED text.
6. Copy/remap true persisted norms for all three modes. Before the legacy norm-reconstruction fallback, reject a Docs field without persisted norms using `SegmentError::Corrupt { context: "field norms", detail: "document-only field requires persisted norms".to_owned() }`. Valid E admission already prevents this; the guard prevents future fallback misuse. Genuine v1 normless fallback remains unchanged.
7. `build_merged_segment` uses the same schema/family/position-feature rules as the ordinary builder, including no-term output.

All original immutable objects and held PIT owners remain intact. A cancellation before publication leaves CURRENT, committed generation, visibility, and held-reader responses unchanged; retry uses the existing operation, not a new recovery protocol.

### 7.3 Reconstruction and schema changes

Add `postings_detail` to the existing schema mismatch predicate in `index/reconstruct.rs::reconstruct_from_segment`. Preserve its `SourceMismatch` rejection family. Reconstruction continues to use original stored/columnar values, never postings. A stored reduced-detail field can be patched and reanalyzed normally. An indexed-only physical field remains `ReconstructionUnavailable { reason: UnrecoverableField, ... }`; a pending original document remains reconstructible under the existing pending-document rule.

Changing a field's detail on reopen/append is the existing typed `SchemaMismatch`. No capability floor, richest/poorest-field selection, automatic downgrade, or in-place upgrade is authorized. Reindex original documents into a new index to change capability.

“Mixed format” in E means genuine older interleaved/split/adaptive segment formats with one equal default schema, or multiple declared field capabilities and generations in the new E family. It does not permit the same field to have different capabilities in different segments. Reuse the genuine checked-in `pr07_pre_norms_v1` committed fixture; never regenerate it with the new writer and label it legacy.

## 8. Failure behavior and cross-component obligations

### 8.1 Failure and recovery matrix

| Trigger | Required result and timing | State after failure / recovery |
| --- | --- | --- |
| Invalid public field/detail combination | Exact `SchemaError::InvalidPostingsDetail`, after earlier existing field validation | No index/schema accepted. Correct declaration succeeds. |
| Unsupported positive scoring / phrase | Exact query capability error after full compilation, before reader access | No partial response or mutation. Next supported request succeeds. |
| Unknown required E version | Existing `UnsupportedFeature` at outer feature negotiation | No owner/snapshot admitted; no fallback to legacy parser. |
| Schema/feature/marker disagreement | Exact metadata corruption/manifest error | No compatible owner published. Valid repaired test fixture opens normally. |
| Late malformed Docs body / terminal tail | Exact codec error at traversal/EOF, before candidate callbacks | New Docs cursor latches failed; request ledger released. Fresh healthy bytes recover. |
| Corrupt positional body | Existing exact B/positional error, with ordinary validation and publication rules | No incomplete certificate. Full/ordinary recovery follows existing behavior. |
| Docs read cancellation | `Cancelled` before consumption, including post-EOF poll | Same cursor can resume at the exact unread ID after cancellation clears. No proof/cache created. |
| Query cancellation or work/memory cap | Existing typed search/budget error at the specified operation | No successful partial result; zero abandoned query reservations. A fresh healthy attempt succeeds. |
| Metadata optional-cache refusal | Existing verified uncached fallback under the same limits | Same capabilities and errors; no bypass of required schema/norm validation. |
| Merge cancellation before publication | Existing `IndexError::Cancelled` | CURRENT/generation/visible state/PIT responses unchanged; one ordinary retry succeeds. |
| Different field mode on reopen | Existing `IndexError::SchemaMismatch` | Original committed objects remain untouched; original schema still opens. |
| Indexed-only physical-source patch | Existing reconstruction `UnrecoverableField` | Atomic no-change; do not reconstruct from postings. |
| Local write / remote partial transfer | Existing typed I/O/publication/cache behavior | Existing real-boundary fault suites prove no incomplete exposed generation and recovery. |
| Concurrent readers | Independent borrowed cursors over immutable owner; existing B/C ownership rules | No new locks or shared mutable per-cursor offsets. |

Timeout/retry policy is unchanged in production. A test-service readiness timeout is an environment failure, not an engine result. No new network retry logic, crash protocol, garbage collection rule, or background task is needed.

### 8.2 Producers, consumers, and siblings

| Path | Required treatment | Acceptance |
| --- | --- | --- |
| Field/schema construction and analyzer bindings | Add/retain semantic detail; analyzer binding stays unchanged | A01, F01, W01 |
| Segment writer and compactor | Emit only configured detail; carry genuine norms | F02–F03, W01, M01–M03/M06 |
| Public full/doc-frequency readers | Reject Docs; preserve frequency/positional behavior | F05, F08 |
| New document-ID reader | All capabilities supported without fabricated data | F02–F05/F08 |
| LexicalSearcher | Scoring-positive Docs reject; negative membership remains legal | A02, Q08 |
| Unified generic/strict planning | New preflight; generic Docs, unchanged eligible DF/P routes | Q01–Q04 |
| CountOnly and aggregate visitor | Exact membership/count/aggregates without scoring | Q01–Q02/Q06 |
| Query mutation selection | Docs membership; only new Docs statistics fields excluded | Q05 |
| Typed-only execution, columns, STORED | Behavior unchanged under reduced schema | Q02, W01 |
| Batch | Preserve per-slot error family, order, score absence, and actual f32 result contract | Q06 |
| Cursors and held snapshots | Conditional detail identity; existing default bytes and PIT mismatch precedence | A03, Q07, I01/I02/RF01 |
| Manifest/open/bootstrap | Match schema plus E features across actual referenced objects | F07, M04–M05, I01/RF01 |
| Explicit-key patch/reconstruction | Retain original-value requirement and atomicity | P01 |

## 9. Exact acceptance inventory and fixtures

The plan requires **27 new library test bodies and three new integration bodies**. Use exactly the names below so an inventory audit can detect missing bodies. A body can table-drive its prescribed rows; a passing body with missing rows is incomplete. Assertions and subrows matter more than the count. Do not add a generic “smoke” test in place of a required body.

Place A01 in the existing schema test module; A02 in `search/plan.rs`; A03 in `search/unified_cursor.rs`. Add new test-only modules `segment/perf07e_tests.rs`, `search/perf07e_tests.rs`, and `index/perf07e_tests.rs`, declared with `#[cfg(test)]` in their parent modules. Put F01–F08/W01 in the segment module, Q01–Q02/Q05/Q07–Q08 in the search module, and Q03/M01–M06/P01 in the index module. Q03 belongs there to access the existing private snapshot fault seam without adding a visibility reexport. Put Q04 in a new E test submodule of `search/execute.rs` and Q06 in a new E test submodule of `search/batch.rs`, so they can exercise private executor/slot accounting without widening production visibility. Reuse existing public/crate-private test helpers where available; do not edit historical witness bodies to make reuse easier.

| ID | Exact test function suffix after `perf07e_` |
| --- | --- |
| A01 | `a01_field_detail_schema_contract` |
| A02 | `a02_compiled_capability_requirements` |
| A03 | `a03_cursor_detail_fingerprint` |
| F01 | `f01_schema_versions_and_default_bytes` |
| F02 | `f02_literal_docs_and_frequency_bytes` |
| F03 | `f03_docs_framing_boundaries` |
| F04 | `f04_docs_corruption_and_terminal_validation` |
| F05 | `f05_reader_capabilities_and_cursor_states` |
| F06 | `f06_segment_detail_metadata_admission` |
| F07 | `f07_manifest_feature_correspondence` |
| F08 | `f08_detail_limits_certificates_and_owners` |
| W01 | `w01_writer_omission_norms_and_values` |
| Q01 | `q01_request_operator_detail_matrix` |
| Q02 | `q02_boolean_polarity_and_typed_siblings` |
| Q03 | `q03_validation_precedence_before_io` |
| Q04 | `q04_docs_executor_limits_cancel_and_corruption` |
| Q05 | `q05_query_mutation_selection` |
| Q06 | `q06_batch_detail_errors_and_aggregation` |
| Q07 | `q07_detail_pagination_and_binding` |
| Q08 | `q08_lexical_api_and_route_preservation` |
| M01 | `m01_compact_detail_and_norms` |
| M02 | `m02_compact_without_stored_lexical_values` |
| M03 | `m03_compaction_cancel_and_retry` |
| M04 | `m04_existing_index_detail_change_rejected` |
| M05 | `m05_committed_segment_schema_and_feature_mismatch` |
| M06 | `m06_empty_deleted_and_noop_generations` |
| P01 | `p01_patch_reconstruction_preserves_detail` |
| I01 | `i01_real_fs_postings_detail_lifecycle` in `tests/perf06_c2_physical.rs` |
| I02 | `i02_legacy_mixed_default_capabilities_compact` in `tests/pr07_compatibility.rs` |
| RF01 | `rf01_real_rustfs_postings_detail_lifecycle` in `tests/pr15g_b_rustfs.rs` |

### 9.1 Common unit-query corpus U

Use the production builtin `standard_folded` analyzer. Fields `d`, `f`, `p` are Text, Multi, `FieldOptions::new(true, true, false)` and detail Docs/DocsAndFreqs/Positions respectively. Field `n` is I64, Single, `FieldOptions::new(false, true, true)`. No primary timestamp. Use insertion layout and keys in this order:

| Physical ID | Key | Identical value state for d/f/p | n |
| ---: | --- | --- | ---: |
| 0 | a | Multi `["alpha alpha beta"]` | 30 |
| 1 | b | Multi `["alpha gamma"]` | 10 |
| 2 | c | Multi `["beta gamma gamma"]` | 20 |
| 3 | d | Multi `["alpha beta", "gamma alpha"]` | 10 |
| 4 | e | Absent | 40 |
| 5 | f | Empty | 50 |

Use explicit numeric `n ASC` with the existing logical-key tie-break for every positive scoreless lexical request. Unless a row specifies pagination, use K=10. Use `Projection::Fields(["d","f","n","p"])` and assert this exact field order and all values. With Fields projection, Absent is returned as `FieldValues::Absent`; Source projection omits absent fields. Preserve Empty and Multi order/duplicates in either applicable projection. CountOnly uses the existing canonical factory and its empty projection/sort/hits/cursor.

| Term | Physical IDs | Actual f/p frequencies in that order | n-ascending key order |
| --- | --- | --- | --- |
| alpha | `[0,1,3]` | `[2,1,2]` | `[b,d,a]` |
| beta | `[0,2,3]` | `[1,1,1]` | `[d,c,a]` |
| gamma | `[1,2,3]` | `[1,2,1]` | `[b,d,c]` |
| absent | `[]` | `[]` | `[]` |

Every lexical field's actual norm vector is `[3,2,3,4,0,0]`, total 12, live N=6, average length=2. For alpha, independent score inputs are a=(tf2,dl3), b=(tf1,dl2), d=(tf2,dl4), df=3. Compute the scalar reference with the established exact expression:

```rust
let avgdl = total_length as f64 / n as f64;
let idf = (1.0 + (n as f64 - df as f64 + 0.5) / (df as f64 + 0.5)).ln();
let tf = tf as f64;
let dl = dl as f64;
let expected = 0.0_f64
    + idf * (tf * (1.2 + 1.0)) / (tf + 1.2 * (1.0 - 0.75 + 0.75 * dl / avgdl));
```

The independent inputs must come from this literal table, never production statistics or decoded frequencies used as expected values. Direct Unified/Lexical results are f64: assert `to_bits()` equality with the independent expression and between corresponding f/p queries. Only the batch API narrows to f32; there compare `(expected as f32).to_bits()`. Do not weaken a direct f64 contract by checking only a narrowed f32.

Phrase p `alpha beta` matches IDs `[0,3]`, n-order `[d,a]`; `beta gamma` matches only `[2]` (never across doc3's two values); `alpha alpha` matches only `[0]`. Assert literal occurrence tuples in `(position,position_length,value_index,start_offset,end_offset)` order. In doc3: alpha=`[(0,1,0,0,5),(102,1,1,6,11)]`, beta=`[(1,1,0,6,10)]`, gamma=`[(101,1,1,0,5)]`. The existing 100-position multivalue gap is unchanged.

### 9.2 Baseline default-byte witness for F01

Before production edits, add a temporary ignored segment test named `perf07e_capture_default_baseline` using only existing APIs to build a fixed one-field default Text schema (`text`, Single, indexed+stored, `standard_folded`) with insertion-layout documents a=`"alpha alpha beta"`, b=`"beta"`, and default limits. Use `SegmentBuilder::new(schema, AnalyzerRegistry::builtin()).expect("builder").with_layout(Layout::Insertion)`, `SegmentDocument::new`, `insert`, `add_document`, and `build`; save `built.bytes` and `built.schema.encode()`. Run `cargo +1.98.1 test -p quervant-core --lib perf07e_capture_default_baseline -- --ignored --nocapture --test-threads=1` and require exactly one selected/passed. Capture the complete deterministic bytes into `crates/quervant-core/tests/fixtures/perf07e/default-text.segment` and `default-text.schema`. Use a fixture path rooted at `env!("CARGO_MANIFEST_DIR")`, not an assumed shell CWD. Record `BASE_E`, the temporary helper diff, exact command, and both byte hashes in that directory's `README.md`. Remove the acquisition-only helper before enforcing the final 27-body inventory. Both feature sets use the existing stored-lz4 path, so this one frozen fixture pair is used in both. The capture is a baseline acquisition step, not E acceptance.

Then make F01 compare the final default build with those exact captured bytes and compare implicit/default/explicit Positions schema encoding. The fixture capture may run once on the unchanged base source plus test-only capture code. If the capture did not occur before production changes, recover it using an isolated worktree at `BASE_E`; never generate the expected bytes from the E implementation. No historical fixture is rewritten, and no RED commit/patch archive is required.

## 10. Required unit, codec, query, and mutation assertions

### 10.1 A01–A03: contracts before data access

**A01:** Test all12 valid combinations (three modes × Text/Keyword × Single/Multi), with options `(true,true,false)` and the corresponding builtin analyzer/normalizer. Test both reduced modes on nonindexed Text/Keyword in both cardinalities using options `(false,true,false)` (8 rejections), and on each of Bool, I64, U64, F64, Timestamp, Json, GeoPoint, IpAddress, IpNetwork using Single, options `(true,true,false)`, no analyzer/normalizer and no primary timestamp (18 rejections). Check `QueryError::InvalidSchema(SchemaError::InvalidPostingsDetail { field, detail })` with literal values. Default Positions remains valid for each otherwise-identical field. Also preserve earlier errors on a reduced field with useless `(false,false,false)` options (`UselessField`) and reduced Text with `(true,true,true)` (`ColumnarTypeUnsupported`). Changing detail changes semantic schema equality; definition order does not change canonical IDs/bytes.

**A02:** Compile the real queries and invoke the shared requirements validator. Cover all three demands, positive/odd-negative/even-double-negative leaves, duplicated leaves with both polarities, and first-failing compiled-leaf order. Include an always-matching Or sibling and an impossible And sibling. For zero analyzed tokens use the builtin `english` analyzer, Term `"the"`, and Phrase `["the"]`; assert the real compiler retains an empty analyzed leaf, then enforce capability from its explicit field ID. Literal `Phrase { terms: [] }` is an earlier invalid-query case and is separate. Single-token Phrase still requires Positions. Fix the polarity/branch shapes as `Term(d,alpha)`, `Not(Term(d,alpha))`, `Not(Not(Term(d,alpha)))`, `And(Term(d,alpha),Not(Term(d,alpha)))`, `Or(MatchAll,Term(d,absent))`, and `And(Term(d,alpha),Term(p,absent))`. For first-failing order use two Phrase leaves on d/f with terms `["alpha","beta"]`, test each AST order, and require the corresponding first field. Use U for these shapes and otherwise-identical english-analyzed d/f/p fields for the zero-token rows.

**A03:** Retain all existing D golden default fingerprints unchanged. Build otherwise-identical valid schemas with the selected field's detail at each mode and independently assemble the prescribed extension bytes using the stable tags and existing SHA-256 library. Assert exact digests and demand separation. Check the extension's canonical field order, and that adding no reduced field returns the original base digest.

### 10.2 F01–F03: canonical bytes and framing

**F01:** Apply §9.2. Also assert v1 roundtrip defaults, v2 detail tags at the prescribed byte offsets, order-independent canonical encoding, and deterministic accepted-schema decode/reencode. Do not accept redundant all-Positions v2.

**F02:** Use handwritten expected bytes:

- Docs `[0]`, segment N=1: `[8,1,1,0]`.
- Docs `[0,2]`, segment N=3: `[9,1,2,2,0,2]`.
- DocsAndFreqs IDs `[0,2]`, frequencies `[3,1]`: `[6,1,2,4,2,2,0,0,2,3,1]`.

Decode those independent literals, then compare encoder output to them. For Positions supply literal real occurrences and retain the existing adaptive encoding's established byte oracle; never use a self-roundtrip as the only proof. Assert complete IDs, frequencies, and all occurrence fields where available.

**F03:** For each n in `[1,2,127,128,129,255,256,257]`, use IDs `2*i` for `i=0..n`, segment N=`2*n`. Assert exactly:

| n | Marker | Encoded bytes |
| ---: | ---: | ---: |
| 1 | 8 | 4 |
| 2 | 9 | 6 |
| 127 | 9 | 131 |
| 128 | 9 | 134 |
| 129 | 10 | 210 |
| 255 | 10 | 336 |
| 256 | 10 | 337 |
| 257 | 10 | 363 |

At n129, directory entry2 is `(256,128,128)`. At n257, entries are `(0,0,0),(256,128,128),(512,256,257)` and stream length259. Decode all IDs plus terminal EOF. Reject short count1/129 and blocked count128. Reject empty source, duplicates/decrease, ID==N, and checked-size overflow without producing partial output. Size-overflow tests use bounded malformed headers/internal arithmetic inputs, never an enormous allocation.

### 10.3 F04: exact Docs corruption table

Use one independently altered condition per valid payload. The following Corrupt details all use context **`"document-only postings"`**; structured variants retain their fields. Verify the specified phase and that no earlier unrelated check masks the intended failure.

| Condition | Phase | Exact error/detail |
| --- | --- | --- |
| Unknown marker | Open | Corrupt `invalid occurrence marker` |
| Version !=1 | Open | Corrupt `unsupported payload version` |
| Short count outside 2..128 | Open | Corrupt `noncanonical compact posting count` |
| Blocked count <=128 | Open | Corrupt `noncanonical blocked posting count` |
| Count > segment N | Open | Corrupt `posting count exceeds segment doc count` |
| Count > fixed per-term maximum | Open | `LimitExceeded` with exact maximum `1<<32` and requested `(1<<32)+1`; use a bounded blocked raw header and supplied N equal to requested so N does not mask it |
| Nonzero flags | Open | `UnknownFlags { context: "document-only postings", flags }` |
| Nonzero reserved | Open | Corrupt `reserved field nonzero` |
| block_docs !=128 | Open | Corrupt `invalid block_docs` |
| Wrong block count | Open | Corrupt `block count mismatch` |
| Stream shorter than one byte per posting | Open | Corrupt `doc stream too short` |
| Checked length/offset/usize overflow | Open | Corrupt `length overflow` |
| Declared extent != exact supplied slice | Open | Corrupt `extent length mismatch` |
| Wrong directory ordinal | Open | Corrupt `block ordinal mismatch` |
| Directory first ID >=N | Open | Corrupt `block first doc id out of range` |
| First directory offset !=0 | Open | Corrupt `block doc offset not canonical` |
| Nonascending directory first IDs | Open | Corrupt `block first doc id not ascending` |
| Nonascending directory offsets | Open | Corrupt `block doc offset not ascending` |
| Directory offset >=stream length | Open | Corrupt `block doc offset out of range` |
| Actual block byte offset differs | Traversal | Corrupt `block doc offset mismatch` |
| Actual first ID differs from directory | Traversal | Corrupt `block first doc id mismatch` |
| Overlong/overflowing varint | Traversal | `InvalidVarint { context: "document-only doc id" }` |
| Zero delta / nonascending block boundary | Traversal | `NonMonotoneDocId { previous, next }` with literal values |
| Previous+delta overflow | Traversal | Corrupt `doc id overflow` |
| Decoded ID >=N | Traversal | Corrupt `doc id out of range` |
| Extra document-stream byte after declared count | Terminal EOF | Corrupt `doc stream trailing bytes` |

Truncated primitive reads use the existing `Truncated` variant. Use bounded contexts `"document-only marker"`, `"document-only version"`, `"document-only header"`, `"document-only count"`, `"document-only stream length"`, and `"document-only directory"` at their respective operations. Encoder empty input is Corrupt `empty term postings`; encoder ordering/range errors use the same structured/range errors as traversal. Validate marker count canonicality, fixed per-term maximum, then count-versus-N before other body checks.

At least one case must return a valid first ID and then fail on a later actual encoded ID. Another must consume all declared IDs and fail only at the following EOF call. After each non-cancellation traversal, decoded-entry-limit, or terminal error on a successfully opened cursor, next and backward-target advance return `cursor previously failed`; no cached valid ID may escape. Header/open errors return no reader and cannot exercise the latch. Container-level semantic cases must recompute outer integrity to reach these checks.

Use these unmasked blocked controls on the n129 even-ID fixture: change block1's final delta2 to4 to produce `NonMonotoneDocId { previous:256, next:256 }` at block2; change block2's absolute256 to257 at the same varint width to produce `block first doc id mismatch`; widen block1's final delta2 to128, increase the header stream length by1, retain block2's directory offset128, and supply N512 to produce `block doc offset mismatch` at actual offset129. Each control is separate and restores the pristine fixture before the next.

### 10.4 F05–F08: public access, metadata, resource and cache boundaries

**F05:** All three modes' `doc_ids` return exact present IDs and `None` for an absent term. Docs full/frequency access rejects present and absent terms and a no-term segment. Frequency fields return real positive frequencies/empty occurrence vectors; positional fields return complete occurrences. Preserve unknown-field lookup behavior. Forged extents and wrong `doc_freq` retain the existing exact errors before cache binding. For the feature-first control, build an all-default adaptive segment with ten insertion-layout documents, only document8 containing alpha. In its valid postings body find the byte8 for that absolute document ID; forge a one-byte entry extent selecting it, with doc_freq1. Both `postings_for_entry` and `doc_ids_for_entry` must return `Corrupt { context:"adaptive postings", detail:"invalid occurrence marker" }`, never parse it as E or return E's capability error. Preserve the owner and real dictionary unchanged. Exercise next/advance/current reuse/exhaustion, cancellation before first/middle/terminal/post-EOF, resume on the same Docs cursor by supplying `NeverCancel` after a cancelled call, and the failed latch; no new reset API on CancellationFlag is required. Cancelled failed cursors report Cancelled first and remain failed afterward.

**F06:** Mutate real checksummed E segments for: unknown tag3; reduced nonindexed field; reduced numeric field; redundant all-Positions v2; v2 missing required E; v1 with E; E only optional; E version2; E+old adaptive; E+old split; unknown dictionary field; nonlexical dictionary field; each of Docs/DF/P carrying another mode's marker; empty term extent; norms feature without section; norms section without feature; both missing; missing positional feature with a P extent; extra positional feature with no P extent. Preserve `MissingSection` precedence when only one of dictionary/postings exists. Both absent is legal in a correctly declared no-term E segment.

New segment mismatch diagnostics are fixed: context `"field postings detail"`, with details `"schema/feature presence mismatch"`, `"conflicting postings features"`, `"dictionary field is not indexed text or keyword"`, `"posting marker does not match field detail"`, `"positional feature does not match field detail"`, or `"reduced-detail segment requires field norms"`. A zero posting length is rejected earlier by the existing dictionary decoder as `Corrupt { context: "dictionary", detail: "zero doc_freq or posting length".to_owned() }`; retain that precedence and use it as the empty-extent test oracle. For a completely unknown field ID use existing `UnknownFieldId`; existing norms one-sided mismatch retains `"field norms" / "section/feature presence mismatch"`. The new “requires norms” detail covers the both-absent E case. Unsupported E version retains `UnsupportedFeature`.

**F07:** Exercise independent schema/outer-feature/embedded-feature/ref-feature disagreements, including a zero-segment E manifest. Fix `InvalidManifest.detail` strings to `"schema and postings-detail feature disagree"` for schema versus outer/embedded mismatch and `"segment reference postings-detail feature disagrees with schema"` for a reference mismatch. Reject required E only in one of the two manifest copies, E placed only in optional features, and an unknown required version. Valid default and reduced manifests roundtrip with the existing payload version and correct feature lists. No arbitrary whole-feature-list equivalence change.

**F08:** Use fresh real owners for capacity/refusal/retention rows and isolated per-attempt counters. For the literal two-document frequency fixture `[3,1]` with one-byte occurrence components, compare first and repeated document-ID views:

- Docs: two actual ID decodes, zero frequency calls, zero positional varints/bytes, zero B hits/inserts/admissions, no occurrence-vector allocation.
- DocsAndFreqs: two real frequency calls, zero positional operations, zero B hit/insert/admission. Its ordinary EOF **does** record one existing `fully_validated_finishes`; do not incorrectly assert all B observations are zero.
- Positions first document view: two frequency calls, 20 positional varints/20 positional bytes, one clean finish, one inserted identity and one table admission on a fresh admitted owner. Same-owner repeated document view: two frequency calls, zero positional operations, one B hit, no new insert/admission. Full positional traversal still reads all20 positional components.

Add only scoped `cfg(test)` observations at the actual new Docs varint site and existing `read_frequency` call site; a standalone E observation can count certificate lookup entry if needed without adding fields to the frozen B Counts struct. Do not infer reads from hit counts, and do not install global counters.

Use `MetadataBudget::new(256 * 1024 * 1024)`, `VerifiedSegmentState::build_cached`, and `SegmentReader::from_shared` for a genuinely admitted cache owner; `SegmentReader::open` alone is unmetered and cannot prove admission. Test partial/drop/cancel/error prevents a Positions certificate and fresh ordinary access still validates. Docs/DF must never make another term/owner certified. Drop the reader and every shared-state handle and assert `MetadataBudget::used()` returns to its pre-owner value0. For refusal, use `perf07b_observation::FaultGuard::refuse_before_table_allocate()` on a fresh Positions owner: first traversal has20 positional reads, one clean finish, one refusal, zero inserts/admissions; sticky repeat has20 positional reads, one clean finish, zero new refusals/inserts/admissions. Preserve the existing scoped reset-on-drop behavior.

For decoded-entry limits use the existing `with_max_decoded_entries(n)` and `(n-1)` on standalone Docs cursors: n passes; n-1 fails before decoding the nth ID with exact `limit=n-1, requested=n`. There is no new public per-term-limit setter. Test the encoder's exact byte allocation B versus B-1 using `with_max_single_allocation`, and test excessive per-term raw headers against the existing fixed limit. DF/P wrappers must still reject excessive true frequency/occurrence preflights; construct standalone old `PostingsReader::new_adaptive` cursors through the new private facade constructor so a tiny allocation limit is not masked by earlier schema/metadata admission. New Docs has no fictitious frequency-bound failure.

### 10.5 W01: writer omission and complete values

Use U and a Keyword counterpart with the same repeated-value distribution. Check the same exact term memberships and real norm vectors across modes, true f/p frequencies, literal p occurrence tuples, actual Docs markers/stream geometry, and absence of frequency/position bytes in Docs. For Keyword, use the builtin `keyword` normalizer and values `["alpha","alpha","beta"]`, `["alpha","gamma"]`, `["beta","gamma","gamma"]`, `["alpha","beta","gamma","alpha"]`; documents e/f are Absent/Empty. This keeps membership/frequency/norm oracles identical to U while exercising repeated multivalues.

Keyword occurrences use a separate literal oracle; each value has one token, with positions0/100/200/300 and local offsets. In tuple order `(position, position_length, value_index, start_offset, end_offset)`:

| Key | Alpha occurrences | Beta occurrences | Gamma occurrences |
| --- | --- | --- | --- |
| a | `(0,1,0,0,5)`, `(100,1,1,0,5)` | `(200,1,2,0,4)` | none |
| b | `(0,1,0,0,5)` | none | `(100,1,1,0,5)` |
| c | none | `(0,1,0,0,4)` | `(100,1,1,0,5)`, `(200,1,2,0,5)` |
| d | `(0,1,0,0,5)`, `(300,1,3,0,5)` | `(100,1,1,0,4)` | `(200,1,2,0,5)` |

For a separate five-document Multi-schema boundary fixture, keys b0–b4 have d/f/p states respectively Absent, ExplicitNull, Empty, Single(Text("alpha")), and Multi([Text("alpha"),Text("beta")]); n is0–4. These states are all valid under the existing Multi contract. Assert norms `[0,0,0,1,2]`, alpha IDs `[3,4]`, beta ID `[4]`, and exact stored/Fields/Source states: Fields includes Absent, Source omits only Absent. Use `FieldValues::Empty`, not a separate empty-vector alias. Both reduced modes retain original strings and duplicates in STORED. Validate a no-document SegmentBuilder and an absent-only segment: schema2/E/norms remain; no manufactured dictionary terms. Assert all-default output equals F01's pre-E bytes.

### 10.6 Q01–Q03: complete public query matrix

**Q01:** On U, for each d/f/p, execute Term alpha, Prefix `al`, Glob `a*ha`, Regex `a(lpha)`, and Fuzzy value `alphi`, max_edits1, transpositions false. All five identify alpha. Run NoScores and CountOnly with literal membership/order/complete projection/metadata and zero existing D score-activity observations. Legacy d rejects required DocsAndFreqs; Legacy f/p returns the independent exact f64 scores. Add absent Term and genuinely empty-snapshot cases. Phrase p rows are the three literal phrases from §9.1 plus a single-token Phrase; f/d reject required Positions in all demands. Repeat zero-analyzed-token cases from A02 at the public API, not just the validator. Test declaration/data-independent rejection when all physical matches are deleted.

**Q02:** Use these exact Boolean oracles (list shown in n ASC order):

| Query | Expected keys / behavior |
| --- | --- |
| And(f:alpha, Not(d:gamma)) | `[a]`, with only f's exact Legacy score |
| Not(d:alpha) | `[c,e,f]`; unified Legacy has no positive lexical contribution and preserves its existing score-absence behavior |
| Or(p:beta, Not(d:alpha)) | `[d,c,a,e,f]`; Legacy p scores for d/c/a, +0.0 for e/f under the existing positive-leaf policy |
| Not(Not(d:alpha)) | Legacy capability rejection; NoScores/CountOnly exact alpha membership |
| Or(MatchAll, d:absent) | Legacy capability rejection even though the term never matches |
| And(d:alpha, n in inclusive [10,20]) | `[b,d]`, exact count2 |
| TypedSearcher n in inclusive [10,20] | `[b,d,c]`, no lexical data required |

For typed Keyword siblings, use a separate three-document schema: `k` Keyword Single with `FieldOptions::new(true,true,true)`, Docs, normalizer `keyword`; keys a/b/c have k=`blue/red/blue`. Typed In `[blue]` yields `[a,c]`, NotIn `[blue]` yields `[b]`; sort k ASC with the existing key tie-break. Group count is blue2/red1. Lexical Term k:blue still rejects Legacy and accepts explicit NoScores. No new typed-evaluator behavior is authorized.

**Q03:** Place this body in `index/perf07e_tests.rs` so it can use existing `snapshot::BuildFault` without any visibility change. Divide it into these two fixed subsets:

- **A — fresh reader tripwire.** For every capability, invalid-sort, NoScores-empty-sort, malformed-regex, Keyword-Phrase, pre-cancelled-compilation, literal-empty-Phrase, and two-failure leaf-order row, construct a new real-byte U `ReaderSnapshot::for_test` with 256MiB reader/metadata caps. The Keyword-Phrase row instead uses the exact reduced Keyword k fixture from Q02, since U has no Keyword field. Before each attempt assert `slot_is_ready(0)==false`; install existing `BuildFault::Panic` with a local Drop guard that restores `BuildFault::None`. Require the specified exact error, `verification_count()==0`, slot still not Ready, `reader_copy_used()==0`, and metadata account used0. These assertions plus the panic tripwire prove no verification/open attempt reached the cold slot. Clear the guard, run the supported d-alpha NoScores recovery and verify its full U result. For the Keyword row, recover with k:blue NoScores, sort k ASC, K10 and Fields(["k"]), expecting a/c with complete blue values and score None. Never reuse that now-warm snapshot for another tripwire row. Repeat missing-capability rows on a genuinely empty snapshot; no nonexistent slot is inspected there.
- **B — genuine cursor precedence.** On a healthy public committed-U snapshot obtain d-alpha NoScores/n-ascending/K1 page1 (key b) and save its real token unchanged. Reuse it with only demand changed to Legacy and assert `CursorSortMismatch`. Publicly reopen the same committed index, assert its snapshot binding differs, warm it with its own valid first page, then submit the original token and assert `CursorPitMismatch`. Before/after each rejection require unchanged generation/view, verification_count and metadata usage, and reader_copy_used0. Call this no additional verification or retained state, not zero reader opens: the counter does not count cached accessor calls. The original same-PIT token still yields d on page2; a fresh no-cursor request on the new snapshot yields b. Never fabricate or rewrite a token binding.

The ordinary subset-A controls are fixed as follows; use otherwise valid K10/projection/n-ascending shapes so no unlisted failure masks the intended one:

| Control | Exact earlier outcome |
| --- | --- |
| Legacy d:alpha, sort on absent field `missing_sort` | `SearchError::Query(QueryError::InvalidQuery(InvalidSortField { field:"missing_sort" }))` |
| NoScores d:alpha, empty sort | Same wrapper, `InvalidDemandCombination { reason:"no-scores requires an explicit sort for positive lexical queries" }` |
| Legacy Regex on d, pattern `[` | `SearchError::Analysis(AnalysisError::UnsupportedPattern { reason })`, with reason starting `invalid regex:`; do not freeze regex-syntax’s formatted diagnostic beyond this existing prefix |
| Phrase on reduced Keyword k, terms `["blue"]`, valid k sort/projection | `SearchError::UnsupportedOperator { operator:"phrase_on_non_text_field" }` |
| Pre-cancelled otherwise-valid Legacy d:alpha | `SearchError::Cancelled` |
| Phrase on d with literal empty terms vector | Query/InvalidQuery wrapper, `EmptyInValues { field:"d" }` |
| NoScores And of d/f Phrase alpha-beta, each AST order | Exact UnsupportedPostingsDetail for the first compiled field, required Positions |

All errors use the existing typed variants and precedence; a capability failure names the exact field/required/available details, and the two-failure query names the first failing compiled leaf. An unexpected panic is test failure, not an accepted error. Recoveries compare complete output and unchanged persisted state; `is_err`/formatted-string checks alone are insufficient.

### 10.7 Q04: direct executor and resource oracles

Build U with actual Docs bytes, compile/expand normally **before** creating the measured work meter, then call the real generic unscored evaluator with `postings_candidate_eligible=false`, one alpha leaf, six all-live documents, and a fresh meter. Do not include setup/expansion work in these exact constants.

| Path / mask | Physical scanned units | Work | Logical candidate peak | Exact result |
| --- | ---: | ---: | --- | --- |
| Generic NoScores, all live | 3 | 12 | 9 entries / 384 bytes | IDs `[0,1,3]` |
| Count membership visitor, all live | 3 | 12 | 3 entries / 48 bytes | count3 |
| Generic NoScores with doc1 masked | 3 | 11 | 6 entries / 256 bytes | IDs `[0,3]` |
| Count membership visitor with doc1 masked | 3 | 11 | 2 entries / 32 bytes | count2 |

`charge_scanned(1)` already contributes two work units; do not add another charge. The remaining work is the existing six/five live examinations. Limits9/384 pass; entries8 rejects requested9; bytes383 rejects requested384. Count-only3/48 passes; exercise each one-under limit. Scanned3 passes; scanned2 rejects requested3 before any callback. Assert zero score calls and zero outstanding candidate/memory reservations after every failure and after dropping successful output.

On U alpha IDs `[0,1,3]`, change the final encoded delta2 to0 for `NonMonotoneDocId { previous:1, next:1 }`, and separately to5 for decoded ID6 outside N6 (`Corrupt { context:"document-only postings", detail:"doc id out of range" }`); rebuild outer integrity and assert the exact codec error, zero callbacks, zero ledger balances, and no incomplete B state. Add a trailing-byte terminal failure with the same callback prohibition. Run a healthy new owner after each error. Measure the healthy direct execution's cancellation callback count once as P, require `0<P<=256`, and execute the finite cancellation schedule1..P. Every interrupted attempt returns Cancelled and no retained output/ledger; after clearing cancellation a healthy attempt succeeds. If P exceeds256, stop; do not silently extend stress work or weaken the bound.

### 10.8 Q05–Q08: siblings, batch, cursor and route preservation

**Q05:** Use a disposable real writer containing committed U, populated by ordinary insert calls so all six current revisions start at1. Invoke `IndexWriter::update_by_query` with `QueryMutationSelector { query: d:alpha, max_matches: 3, expected_generation: Some(g) }` and `DocumentPatch { operations: [PatchOperation::Set { field: "n", values: Single(I64(7)) }] }`. Exactly a/b/d change; c/e/f and every lexical original value remain unchanged. Assert the one command outcome at index0: matched3, ascending keys `[a,b,d]`, intent Upsert, revisions `[Some(2),Some(2),Some(2)]`, replayed=false; also assert refresh/commit metadata, persisted capability after reopen, and old held snapshot values. Before the successful update, run max_matches2 and phrase selectors on d/f: the first returns `IndexError::MutationRejected { rejection: MutationRejection::MatchLimitExceeded { limit:2, matched:3 } }`; each phrase returns `IndexError::Contract(QueryError::InvalidQuery(UnsupportedPostingsDetail{...}))` with its literal field/detail. All three preserve generation/view/revisions/overlay atomically. On a second fresh committed U writer, execute an idempotency-keyed equivalent real batch and replay the identical request once, retaining its original expected_generation. Assert the identical result with replayed=true and no new revisions on replay. Do not accidentally reuse a stale generation from the first fixture, or add a selector/result cache.

**Q06:** Hit-bearing slots1/2/3/6 use K3, n ascending, `Projection::Fields(["d","f","n","p"])`, no aggregation, and no PIT/cursor. Count slots4/5 use `QueryRequest::count_only`; slot4 alone adds `Aggregation { aggregates: vec![Aggregate::sum("n")], ..Aggregation::default() }` (this API has no alias field). One public batch has six ordered slots: (1) d NoScores alpha; (2) d Legacy alpha; (3) f Legacy alpha; (4) d CountOnly alpha plus sum(n); (5) f Phrase `alpha beta` CountOnly; (6) p NoScores alpha. Successful totals are3, sum(n)=50; slots2/5 have exact InvalidQuery capability errors. Check full projection, slot count/order, None score preservation, and slot3's public f32 score bits against the independent oracle. `BatchQueryResponse`/`SearchResponse` have no generation/view fields; assert the bound snapshot’s generation and view ordinal are unchanged before/after public batch and private slot checks, without adding response fields. Slot4’s sole group is key `[0]`, components `[]`, metrics `[Sum(NumericAggregate::Signed(50))]`, frequencies None; its hits are empty, total3, cursor None. A slot error cannot become an envelope error or cancel later healthy slots. In this same body, within the new `search/batch.rs` E test submodule, exercise each corresponding real `execute_slot` on a fresh high meter as the existing D B01 seam does. Let `F = size_of::<FieldValues>() as u64`. The independent ordered b/d/a hit charges are `314+4F`, `428+4F`, `329+4F`; including slot overhead32, slots1/3/6 each retain exactly `1103+12F`, slot4 exactly137, and failed slots2/5 exactly0. All successful slots combined are `3446+36F`. Assert both returned retained and actual meter delta equal these independently specified values, then drop each response, explicitly release that expected amount, and assert zero; failures leave pre/post current0. This proves scratch release without allowing an inflated returned-retained value to mask it. Public batch responses do not own the meter and have no automatic drop-release contract; do not invent one or change production ownership.

**Q07:** d NoScores alpha, n ASC, K1 gives pages `[b]`, `[d]`, `[a]`, total3 each, cursors after first two only. Each cursor's `snapshot_binding()` equals `snapshot.binding_id()`, `last_key()` is b/d, `last_sort_values()` is the exact one-field numeric tuple10, and `last_score()` is None. Key tie-breaking is not an extra sort-value component. Check generation/view on the response. Save and reuse the **first** token for all negative controls. Wrong-demand changes only NoScores to Legacy while keeping sort/K/projection valid and expects `CursorSortMismatch`; CountOnly plus cursor is not this control because it fails demand validation earlier. Alternate-capability changes only the supplied schema d:Docs to d:DocsAndFreqs on the same PIT and expects `CursorSortMismatch` before compilation/reader admission. New-PIT changes only the bound snapshot and expects exact `CursorPitMismatch`. The unchanged same-PIT token succeeds.

**Q08:** Exercise the legacy `LexicalSearcher` directly: positive Docs Term rejects, odd-negative Docs membership succeeds with its existing numeric zero-score convention, DocsAndFreqs/Positions scores match independent f64 oracles, and reduced Phrase rejects. On unified search assert Docs declines both pair-based routes and uses generic membership. Use a separate all-live24-document single-term fixture: keys `k00` through `k23`, d/f/p each Single text `alpha`, and `s` Keyword Single stored+columnar (options `false,true,true`) with distinct values `k00` through `k23`; sort s ASC, K2, no input cursor/aggregation/batch. DF/P Legacy each selects strict1/deferred1 and scores only the two returned hits (`c3_score_observation::calls()==2`, two final scores). DF/P NoScores each selects strict1 and zero score activity. Docs NoScores selects legacy/generic1, strict0, zero score activity. Reset `execute::test_observation::reset_postings_handoff()` before each call and also require `postings_moves()==0` for Docs, since route counters alone would not exclude the older pair shortcut inside the legacy arm. Exact results are k00/k01, total24, Fields(["d","f","p","s"]) with each original alpha/keyword value, and independent f64 score bits where scores exist. The response has a continuation token at k01, bound to that snapshot, with sole sort value Keyword("k01") and last_score None; "no input cursor" does not mean no output token. A U64 sort would not enter the existing keyword-ordinal strict route and is not an admissible substitute. Do not add a new Docs strict specialization. Protect every existing B/C/D test body and expected value.

### 10.9 M01–M06 and P01: persistence and mutation

**M01:** Use the lifecycle fixture in §11. Compact its two g2 segments, asserting one output segment, three visible documents, all detail modes, true norms, true f/p frequencies, all p occurrence tuples mapped by logical key, complete projection, counts and old PIT results. Compare original source object bytes before/after; do not assume compaction assigns IDs by numeric sort.

**M02:** Two committed segments, d/f/p Text Multi indexed but **not stored**; n columnar. a has values `["alpha alpha","beta"]`, n2; b has `["alpha beta"]`, n1. Compact to two documents. Alpha f/p frequencies a2/b1; beta1/1; norms a3/b2; numeric order b/a. Phrase p `alpha beta` matches b only. Compare all occurrence tuples by key before/after. This proves merge uses encoded indexes rather than STORED reanalysis. Capability failures remain unchanged.

**M03:** Three fresh two-segment fixtures, each with one existing deterministic hook at occurrence1: `MergeStage::DuringPostings`, `BeforeEncode`, `BeforePublish`. Assert exact Cancelled, unchanged CURRENT bytes/generation/committed visibility/PIT outputs; clear the hook and retry once to a correct one-segment generation. Hooks must reset on panic/drop using the existing test idiom.

**M04:** For each ordered pair of distinct details (six pairs), commit with one and attempt public reopen with the other, keeping every other schema property identical. Assert exact SchemaMismatch family and untouched original bytes/state; original-schema reopen succeeds. Include default legacy schema→reduced rejection, without rewriting the legacy fixture.

**M05:** Construct two digest-valid committed mismatch fixtures. (1) A valid Docs manifest/reference points to a valid DocsAndFreqs segment: both carry E, so the first admission check passes and the exact §7.1 `SchemaMismatch` follows. (2) A valid DocsAndFreqs manifest/reference carrying E points to a valid all-Positions segment without E: the first admission check returns the exact §7.1 `CorruptCommittedState`. Set the referenced length/hash and all outer descriptors/checksums to match the actual replacement bytes so integrity does not mask either comparison. Assert no snapshot is returned, and corrected fixtures recover. A corruption builder may replace test bytes; production committed objects remain immutable.

**M06:** Start with the reduced d/f/p schema. Commit a with all lexical fields Absent and n1: g1, one segment; compact returns `{ generation:1, documents:0, segments_merged:1, no_op:true }`. Commit b with literal empty string `""` in each lexical field and n2: g2, two segments. Delete a and b and commit: g3, two referenced physical segments and zero visible docs. Compact returns `{ generation:4, documents:0, segments_merged:2, no_op:false }` and zero segments. Repeat compact returns `{ generation:4, documents:0, segments_merged:0, no_op:true }`. Alpha CountOnly is0 at every stage; MatchAll CountOnly is1 at g1,2 at g2,0 at g3/g4. Preserve schema2/E manifest features, reject unsupported scoring/phrases even at zero visible documents, and never invent postings. Fresh reopen at g4 gives the same empty state.

**P01:** Table-drive Docs and DocsAndFreqs using key a, a Text field named `text`, original value `alpha alpha beta`, and stored+columnar n initially1. With stored text, Set n2 preserves the exact original text/detail through flush/commit/reopen. With indexed-only text, Set n2 succeeds while the original document is pending; after flush, Set n3 rejects with exact `ReconstructionUnavailable { key:a, field:Some("text"), reason:UnrecoverableField }` in the existing typed rejection envelope and atomically preserves n2/text/detail/generation/revision. In this same new P01 body, call `reconstruct_from_segment` with a real reader and an otherwise identical contract schema differing only in detail; assert the existing `SourceMismatch` reason with field=None before an unrecoverable-field check. Do not alter a historical test body. No postings-based reconstruction, new revision policy, or replay behavior is authorized.


## 11. Real filesystem, genuine legacy, and real RustFS boundaries

### 11.1 Shared fixture and public assertions

Create `crates/quervant-core/tests/common/perf07e.rs`. Import that exact file from `perf06_c2_physical.rs` and `pr15g_b_rustfs.rs` using `#[path = "common/perf07e.rs"] mod perf07e;`. The existing `tests/common/mod.rs` does not need modification. The new helper module contains only the schema/document constructors, request constructors, independent score arithmetic, fixed response oracles, and counters described here. Real filesystem/service creation, mutation, publication, reopen, provider observation, and teardown remain in the two integration bodies. Do not edit the historical B/C/D helper functions or add a replacement provider.

Use fixture **V**, distinct from multi-value unit corpus U:

| Field | Type/cardinality | Options | Analysis/detail |
| --- | --- | --- | --- |
| d | Text / Single | indexed and stored, not columnar | `standard_folded` / Docs |
| f | Text / Single | indexed and stored, not columnar | `standard_folded` / DocsAndFreqs |
| p | Text / Single | indexed and stored, not columnar | `standard_folded` / Positions |
| n | I64 / Single | not indexed, stored and columnar | default detail option; no analyzer |

All three lexical fields receive the same literal text for a document. Create schema fields in table order; request projection order is exactly `Fields(["d", "f", "p", "n"])`. Use the existing builtin registry and default public index/search budgets. Every numeric-order request explicitly constructs `Sort` on n ascending. Do not rely on empty-sort fallback.

| Generation/state | Operation/key | Literal d/f/p text | n |
| --- | --- | --- | ---: |
| g1, first commit | insert a | `alpha beta` | 10 |
| g1, first commit | insert b | `alpha alpha` | 20 |
| g1, first commit | insert c | `beta gamma` | 30 |
| g2, second commit | upsert b | `gamma beta` | 5 |
| g2, second commit | delete a | — | — |
| g2, second commit | insert d | `alpha beta alpha` | 15 |

Commit all three initial documents together: require generation1, no_op=false, documents3, segments_added1. Commit all three g2 mutations together: require generation2, no_op=false, documents2, segments_added1. g1 has one physical segment/three live documents. g2 has two physical segments/five physical documents/three live documents. The effective g2 rows in numeric order are b,d,c. Compaction retains those three rows.

The frozen per-view oracle is:

| Observation | G1 view | Effective G2/compacted view |
| --- | --- | --- |
| alpha, n ascending | a,b | d |
| beta, n ascending | a,c | b,d,c |
| `Phrase(p,"alpha beta")` | a | d |
| effective document count N | 3 | 3 |
| total field length for each d/f/p | 6 | 7 |
| alpha document frequency | 2 | 1 |
| alpha `(tf,dl)` in output order | a=(1,2), b=(2,2) | d=(2,3) |

Implement these helper responsibilities with fixed names: `schema`, `document`, `walk_docs_alpha`, `verify_view`, and `bm25_oracle`; a `ViewCase::{G1, EffectiveG2}` enum; and a `Counts` struct with `successful_searches`, `per_hit_checks`, `cursor_checks`, `capability_errors`, and `stale_errors`. `verify_view` receives the public snapshot, ViewCase, the expected numeric generation, and mutable Counts. Return its successful responses in request order so the retained g1 bundle can be compared in full at the end. The first one/two responses are the document-only alpha walk.

`bm25_oracle(tf, dl, df, n, total_length)` must copy the independent arithmetic already present in `perf06_c2_physical.rs::scoring_oracle` and `pr15g_b_rustfs.rs::perf07b_oracle`, not call production scoring/statistics. Preserve expression order:

```rust
let avgdl = total_length as f64 / n as f64;
let idf = (1.0_f64 + (n as f64 - df as f64 + 0.5)
    / (df as f64 + 0.5)).ln();
let tf = tf as f64;
let dl = dl as f64;
0.0_f64 + (idf * (tf * (1.2 + 1.0))
    / (tf + 1.2 * (1.0 - 0.75 + 0.75 * dl / avgdl)))
```

Direct `UnifiedResponse` hit scores are `Option<f64>`. Compare `f64::to_bits` with this independent oracle for both f and p, and compare their score bits to each other. Do not narrow to f32 in these integrations.

Every snapshot in this integration schedule is a committed view: assert `snapshot.generation() == Some(expected_generation)` and `snapshot.view_ordinal() == 0`. For every successful response assert exact ordered keys, exact total, that expected generation, view_ordinal0, and `aggregation == None`. For every hit assert its complete ordered projected field list, including exact field names, `FieldValues::Single` variants, all three literal strings, exact n, and exact score presence/bits. NoScores hits have `None`. CountOnly uses `UnifiedRequest::count_only` and must have empty hits, no cursor, no aggregation, and complete generation/view assertions. Do not replace full assertions with total-only comparisons.

For pagination, g1 alpha uses exactly two K=1 calls; g2/compacted alpha uses exactly one. No extra terminal probe is allowed. Assert the expected presence/absence of `next_cursor` on each prescribed page. The only nonterminal token ends at a with n10. Assert these actual public methods:

```rust
cursor.snapshot_binding() == snapshot.binding_id()
cursor.last_key().as_str() == "a"
cursor.last_sort_values() == &[SortValue::Value(FieldValue::I64(10))]
cursor.last_score() == None
```

Generation/view are response properties; do not invent cursor getters for them. Save the first g1 token before consuming page two.

### 11.2 Fixed `verify_view` bundle and lifecycle schedule

Each `verify_view` executes the following rows in order, with default budgets and a fresh uncancelled flag per request:

| Row | Request | Window/sort | Exact purpose |
| --- | --- | --- | --- |
| V1 | NoScores `Term(d,alpha)` | K1, n ascending, fixed complete walk | Docs membership, projection, and token |
| V2 | CountOnly `Term(d,alpha)` | canonical count factory | total2 at g1 / total1 afterward |
| V3 | CountOnly `Term(d,beta)` | canonical count factory | total2 at g1 / total3 afterward |
| V4 | Legacy `Term(f,alpha)` | K2, n ascending | true-frequency scores and complete projection |
| V5 | Legacy `Term(p,alpha)` | K2, n ascending | independent positional-field scored control |
| V6 | NoScores `Phrase(p,"alpha beta")` | K2, n ascending | exact positional capability/result |
| V7 | Legacy `Term(d,alpha)` | K2, n ascending | exact UnsupportedPostingsDetail: field d, required DocsAndFreqs, available Docs |
| V8 | NoScores `Phrase(f,"alpha beta")` | K2, n ascending | same typed family: field f, required Positions, available DocsAndFreqs |
| V9 | NoScores `Phrase(d,"alpha beta")` | K2, n ascending | same typed family: field d, required Positions, available Docs |

V7–V9 are error calls, excluded from successful-search/hit counts. Assert their complete `SearchError::Query(QueryError::InvalidQuery(...))` variant and fields. A g1 bundle produces **7 successes, 7 hit checks, 1 token check, 3 capability errors**. A g2/compacted bundle produces **6 successes, 4 hit checks, 0 token checks, 3 capability errors**.

Execute exactly this schedule in both I01 and RF01:

| Phase | Required operation and checks | Added successes / hits / cursor checks |
| --- | --- | --- |
| 1 | Create/commit g1; drop the creating index/writer; fresh reopen. Assert g1 and one segment; pin g1, retain its snapshot. Run g1 `verify_view`, retain all seven responses and the first token. | 7 / 7 / 1 |
| 2 | Repeat only the complete two-page Docs alpha walk on that same held snapshot. Assert both full responses equal phase1's first two. RF01 records first provider pair around this repeat. | 2 / 2 / 1 |
| 3 | Apply the g2 mutation table and commit. Assert generation2, two segments, three effective documents. Fresh reopen; run effective-g2 `verify_view` and retain its first response. | 6 / 4 / 0 |
| 4 | Repeat only the single Docs alpha page on the same g2 snapshot and compare the full response. RF01 records its second provider pair. Submit a separate NoScores d-alpha K1/n-ascending request on g2 with the saved phase1 token: assert exactly `CursorPitMismatch` and increment stale_errors once. | 1 / 1 / 0 |
| 5 | Compact g2 through the real writer. Assert `no_op=false`, generation3, documents3, segments_merged2 and one output segment. Perform the publication procedure below; fresh reopen the compacted generation; run effective-g2 `verify_view`. | 6 / 4 / 0 |
| 6 | Repeat only the single Docs alpha page on the same compacted snapshot; assert full response equality. RF01 records its third provider pair. | 1 / 1 / 0 |
| 7 | Run the g1 bundle again on the original held PIT/snapshot. Assert all seven successful responses equal phase1, including generation1/view, payloads and token. | 7 / 7 / 1 |

The totals in **each** I01/RF01 body must be exactly **30 successful searches, 26 hit checks, 3 cursor checks, 12 capability errors, and 1 stale-PIT error**. Assert them, then print one named summary line containing those actual counters. Do not increase the counts by adding exploratory requests inside these bodies.

For I01 use a real `FsDirectory` and the file's existing `TempDir`; obtain a new `FsDirectory::open` and `Index::open_existing` for each fresh reopen. After real compact g3, the following local `commit()` is an explicit no-op at g3: assert `no_op=true`, `generation=3`, `documents=0`, `segments_added=0`. Fresh reopen observes g3/one segment/three live documents. Capture source immutable manifest/segment bytes before compaction and assert the original objects remain byte-identical afterward; CURRENT is expected to advance. Drop all writers, guards, snapshots, PITs, index/directory handles, explicitly remove the test-owned root and assert it no longer exists; do not rely solely on a Drop implementation that ignores errors.

For RF01 use the existing `run(async { ... })` helper (32MiB worker stack/current-thread Tokio runtime), `require_env`, `S3ObjectStore::new(S3Config::rustfs(...))`, `create_bucket_if_absent`, and public `RemoteIndex`. Its prefix is `perf07e/rf01-<pid>-<run_id>` and each reopen uses a distinct absent workspace suffix `initial`, `g1`, `g2`, or `compacted`. Assert the workspace does not exist before that `RemoteIndex::open_existing`. Remove the initial creation workspace after dropping its creating index; retain g1/g2 workspaces until their handles are dropped at final teardown.

RF01 must use the already accepted D publication topology: real local compact g2→g3, then `MutationRequest::delete(DocumentKey::new("perf07e-rf01-absent-publish"))`. Assert the exact sentinel key, `MutationIntent::Delete`, `revision=Some(1)`, `replayed=false`; remote `commit().await` is non-no-op generation4 with documents0/segments_added0. Cold reopen g4 must have one segment/three effective documents and unchanged logical g2 results. This tests real remote publication of compaction; it does not repair or claim support for mutation-free remote compact→commit publication.

Read `RemoteIndex::transfer_stats().requests()` immediately before and after only the repeat walks in phases2/4/6. Assert and print exact pairs **1→1, 2→2, 1→1**, respectively. Preserve real cold bootstraps; do not seed a workspace, substitute a fake provider, reset the provider counter, or compare counters belonging to different RemoteIndex owners. Drop all snapshots/PITs/index/store handles, remove each task-owned workspace with errors propagated, and assert each is absent. Removing the disposable container at the harness level removes its test bucket; never delete a shared bucket when an independently supplied service is in use.

### 11.3 I02 genuine legacy plus current-default compaction

Add `perf07e_i02_legacy_mixed_default_capabilities_compact` to `tests/pr07_compatibility.rs`. Reuse `stage_fixture`, `open_fixture`, `append_and_reopen`, `LEGACY_DOCS`, `APPENDED_DOCS`, the literal length/tf functions, and `expected_rust_scores`. Never rewrite checked-in fixture bytes or its historical provenance. Its two normless segments were produced by the historical writer recorded in the fixture README.

1. Stage the genuine fixture. Check every `FIXTURE_OBJECTS` byte length/hash before mutation. Save original immutable manifest/segment bytes separately from CURRENT.
2. Use `append_and_reopen` unchanged: g2 has three segments/ten documents, exactly two normless legacy segments and one current default-format segment. Assert all decoded fields normalize to Positions, no segment requires E, and the current segment has real norms. Pin g2.
3. Execute the seven-row oracle below on held g2. Then compact through the actual writer: assert non-no-op generation3, documents10, segments_merged3 and one output segment. Assert the subsequent local commit is no-op g3/documents0/segments_added0. Drop writer/index, freshly open a new FsDirectory/index at g3, assert one segment/ten live documents/default schema/no E and persisted norms, and execute the same oracle on its snapshot.
4. Execute the same oracle once more on held g2; compare its successful responses to its original g2 responses. Assert original immutable fixture objects remain byte-identical. After dropping every owner, explicitly remove the staged root and assert absence.

The per-view oracle uses public UnifiedSearcher, `Projection::Fields(["title","body","n"])`, exact metadata/no-aggregation assertions, and no cursor (K100). Assert exact projection values from the literal corpus: body is Multi with two values for d1, Absent for d3, and Single Text for every other legacy/appended document; title and n are Single. Frozen legacy d1..d8 have n1..8; appended n1/n2 have n0 because the existing document helper explicitly writes zero. These legacy state/n literals were checked against the frozen STORED/COLUMNS bytes during plan authoring; do not substitute the appending helper's n0 for legacy documents.

| Row | Query/demand | Exact ordered result or count |
| --- | --- | --- |
| L1 | title rust / NoScores, explicit n ascending | n1,n2,d1,d2,d5,d6; all scores None |
| L2 | title rust / CountOnly | total6, empty hits/no cursor |
| L3 | body rust / NoScores, explicit n ascending | n1,n2,d1,d2,d4,d5,d6,d7; all scores None |
| L4 | body rust / CountOnly | total8, empty hits/no cursor |
| L5 | title rust / Legacy, empty sort | exact ordered key/f64 score-bit pairs from `expected_rust_scores(LEGACY_DOCS + APPENDED_DOCS, title_len, title_rust_tf)` |
| L6 | body rust / Legacy, empty sort | same independent oracle with body_len/body_rust_tf |
| L7 | body phrase `memory safety` / NoScores, explicit n ascending | d1 only; score None |

This is exactly **21 successful requests and 87 complete per-hit checks across three views**, with no continuation tokens. Assert these counters. Legacy relevance order comes from the independent score oracle, not the n sort used by NoScores. Do not change any historical expected score, norm, feature or fixture-hash assertion.

### 11.4 Pinned RustFS harness and bounded service decisions

The pinned image and startup environment below are the existing `.github/workflows/ci.yml` contract. Keep the image's default entrypoint/command; append no guessed server arguments. Create then start the task container so its captured identity is available for cleanup even if startup fails. The existing workflow already executes the whole `pr15g_b_rustfs` target with `--ignored`, so RF01 needs the same `#[ignore = "requires a running pinned RustFS instance"]` attribute and requires no workflow change.

Use one task-owned local service session. Prefer a working Podman; if Podman is unavailable or its daemon is inaccessible and a working Docker is available, use Docker. If neither works, mark the real-service gate BLOCKED and finish independent local work. Never stop a foreign container or choose another image/port to improvise around a conflict. Before startup, verify 127.0.0.1:19007 is unbound; if occupied, record the conflict and stop that gate.

The following is the complete service-session script. Before invoking it, export `PERF07E_SERVICE_MODE=construction` for a focused construction check, or `PERF07E_SERVICE_MODE=terminal` only after §12's readiness gate on immutable TESTED_E. No other mode is allowed. Execute the complete block in one shell so its EXIT trap covers failures. Use ordinary tool yielding while waiting; do not leave the user without progress during a slow pull/build. Shell variables are task-specific and do not replace HOME or other system variables.

```bash
set -euo pipefail
case "${PERF07E_SERVICE_MODE:-}" in
  construction|terminal) ;;
  *) echo 'PERF07_E_BLOCKED: service mode must be construction or terminal' >&2; exit 2 ;;
esac
if command -v podman >/dev/null 2>&1 && podman info >/dev/null 2>&1; then
  PERF07E_RUNTIME=podman
elif command -v docker >/dev/null 2>&1 && docker info >/dev/null 2>&1; then
  PERF07E_RUNTIME=docker
else
  echo 'PERF07_E_BLOCKED: no working container runtime' >&2
  exit 2
fi
python3 - <<'PY'
import socket
with socket.socket() as probe:
    probe.bind(('127.0.0.1', 19007))
PY
PERF07E_IMAGE='rustfs/rustfs@sha256:1803faef57627e2d9c2e7d89d655d712ddded5389040054987163043fecb6a3c'
PERF07E_RUN="$(date +%s)-$$"
PERF07E_CONTAINER="quervant-perf07e-${PERF07E_RUN}"
PERF07E_CONTAINER_ID=''
perf07e_cleanup() {
  PERF07E_EXIT_STATUS=$?
  trap - EXIT
  if test -n "$PERF07E_CONTAINER_ID"; then
    if ! "$PERF07E_RUNTIME" rm --force --volumes "$PERF07E_CONTAINER_ID"; then
      echo 'PERF07_E_BLOCKED: task container cleanup failed' >&2
      if test "$PERF07E_EXIT_STATUS" -eq 0; then PERF07E_EXIT_STATUS=2; fi
    fi
    if "$PERF07E_RUNTIME" inspect "$PERF07E_CONTAINER_ID" >/dev/null 2>&1; then
      echo 'PERF07_E_BLOCKED: task container still exists' >&2
      if test "$PERF07E_EXIT_STATUS" -eq 0; then PERF07E_EXIT_STATUS=2; fi
    fi
  fi
  exit "$PERF07E_EXIT_STATUS"
}
trap perf07e_cleanup EXIT
PERF07E_CONTAINER_ID="$("$PERF07E_RUNTIME" create \
  --name "$PERF07E_CONTAINER" \
  --publish 127.0.0.1:19007:9000 \
  --env RUSTFS_ACCESS_KEY=quervanttest \
  --env RUSTFS_SECRET_KEY=quervantsecret \
  "$PERF07E_IMAGE")"
"$PERF07E_RUNTIME" start "$PERF07E_CONTAINER_ID"
"$PERF07E_RUNTIME" inspect --format '{{.Id}} {{.Image}}' "$PERF07E_CONTAINER_ID"
PERF07E_HEALTHY=0
for PERF07E_PROBE in $(seq 1 30); do
  if curl --fail --silent --show-error --max-time 5 \
      http://127.0.0.1:19007/health >/dev/null 2>&1; then
    PERF07E_HEALTHY=1
    break
  fi
  sleep 1
done
test "$PERF07E_HEALTHY" -eq 1
export QUERVANT_RUSTFS_ENDPOINT=http://127.0.0.1:19007
export QUERVANT_RUSTFS_REGION=us-east-1
export QUERVANT_RUSTFS_BUCKET="quervant-perf07e-${PERF07E_RUN}"
export QUERVANT_RUSTFS_ACCESS_KEY=quervanttest
export QUERVANT_RUSTFS_SECRET_KEY=quervantsecret
printf 'PERF07E_TOPOLOGY runtime=%s image=%s container=%s endpoint=%s region=%s bucket=%s health_probe=%s\n' \
  "$PERF07E_RUNTIME" "$PERF07E_IMAGE" "$PERF07E_CONTAINER_ID" \
  "$QUERVANT_RUSTFS_ENDPOINT" "$QUERVANT_RUSTFS_REGION" "$QUERVANT_RUSTFS_BUCKET" \
  "$PERF07E_PROBE"
case "$PERF07E_SERVICE_MODE" in
  construction)
    cargo +1.98.1 test -p quervant-core --all-features --test pr15g_b_rustfs \
      perf07e_rf01_real_rustfs_postings_detail_lifecycle \
      -- --ignored --exact --nocapture --test-threads=1
    ;;
  terminal)
    cargo +1.98.1 test -p quervant-core --all-features --test pr15g_b_rustfs \
      -- --ignored --nocapture --test-threads=1
    cargo +1.98.1 test -p quervant-core --all-features --test perf06_b1_rustfs \
      -- --ignored --nocapture --test-threads=1
    cargo +1.98.1 test -p quervant-core --all-features --test pr13_remote_proxy \
      -- --ignored --nocapture --test-threads=1
    ;;
esac
```

The bucket is lowercase and task-unique; the credentials are the repository's disposable CI test credentials. Record runtime, pinned image reference, actual image/container IDs, endpoint, region, bucket, successful probe number, selected argv, test exit/result and cleanup outcome. Do not archive a full environment dump. A failed startup is diagnostic, never passing service evidence. Cleanup must remove the exact captured task container, and confirm that its inspect command reports it absent; preserve a nonzero cleanup failure as a blocked cleanup result.

The construction branch selects only the named new RF01. The terminal branch runs the three required service targets once against immutable TESTED_E; these are the service commands referenced by §12, not additional duplicate executions.

The third target covers the existing real-provider proxy/failure sibling; do not substitute its absence with a fake transport. If it is absent on an otherwise admitted source base, stop and report the unexpected source difference. Do not change service/workflow/transfer behavior to manufacture a passing receipt. Hosted RustFS success and local named RF01 execution are separately identified evidence; an unavailable hosted body log does not erase a valid exact-source local run or justify a workflow-only repair.

## 12. Verification schedule, readiness, and evidence reuse

This section implements the current authoring guide's §3G. A test body, an executed command, and acceptance in the required topology are three different facts. Track all three. The normal sequence is focused diagnosis while implementing, one admitted final candidate, then the required terminal matrix. A mandatory unfinished row forbids starting a comprehensive campaign merely to report progress.

### 12.1 Deterministic readiness predicates

**LOCAL_READY** is true only when all the following facts are recorded in `acceptance-inventory.md`:

1. Every implementing item in §§4–7 and every assertion/subrow in §§9–11 is present, including the 27 library bodies and all three real-boundary bodies. No required fixture, negative control, literal oracle, lifecycle phase, or teardown assertion is marked TODO, deferred, or “covered elsewhere” without the explicit mapping prescribed here.
2. A source audit maps E01–E12 to the implementing symbols and assertions, confirms all historical B/C/D bodies and their oracles are unchanged, and confirms every new test has the actual assertions listed in this plan. The count of test names alone does not satisfy this audit.
3. The affected E library bodies and I01/I02 have passed focused execution on the current source. Any known local semantic, fixture, lint, or compilation error is repaired under §14. If no source changed after a focused pass, its identity is reusable; do not repeat it for a transcript.
4. The branch contains the complete implementation and test changes, all permitted dependency/configuration inputs are fixed, and they are committed. Record full commit `TESTED_E`, its tree, and a clean tracked working tree. The F01 reference bytes are immutable and attributable to `BASE_E`.
5. Rust 1.98.1 and 1.85.0, their required rustfmt/clippy components, llvm-tools-preview, cargo-llvm-cov, and the existing script/adapter prerequisites are available. Record exact versions. Do not change a checked-in toolchain or lockfile to bypass setup failure.

**REMOTE_READY** requires LOCAL_READY plus the prescribed pinned RustFS service, endpoint, isolated lowercase bucket/prefix, real S3 adapter credentials, and successful health check from §11. RF01 must already have passed a focused first execution during integration development, unless the only outstanding obstacle is a recorded unavailable service. When that service becomes available, run RF01 alone first; repair any defect before admitting the full remote terminal group. All other implementation inventory must already be closed.

An isolated external service blocker can leave REMOTE_READY false while LOCAL_READY is true. Complete the local terminal group once, preserve its valid results, and finish the remote group when available. It cannot turn remote acceptance into PASS or justify repeated local sweeps. A known incomplete remote test body also prevents LOCAL_READY: missing code is different from unavailable infrastructure.

### 12.2 Stage and gate schedule

| Group | Class / purpose | Ready-to-run condition and invocation | Evidence, invalidation, and next action |
| --- | --- | --- | --- |
| G0 | Baseline: admit the actual post-D base | §0.1 source/policy checks; check tool versions; acquire the one F01 reference fixture before E production edits | Record BASE_E/tree, source comparison and fixture hashes. No baseline full QA campaign. A non-doc source divergence uses D02. |
| G1 | Incremental: contract and codec correctness | After the corresponding A/F/W bodies are implemented, use the exact named test filter on Rust1.98.1; run the relevant module/target compilation only | Repair the failing implementation or a demonstrably erroneous fixture under D06/D16; preserve prescribed oracles. These checks do not certify unfinished modules. |
| G2 | Incremental: query, merge, and reconstruction correctness | After each related Q/M/P group, run its focused E bodies. Run the existing narrowly relevant regression if the edited symbol serves it | Resolve concrete defects before moving to the next dependent step. Do not run all toolchains/coverage after each row. |
| G3 | Incremental: real format boundaries | Once the lifecycle code and assertions are complete, run I01, I02, and RF01 individually; RF01 requires its actual service | Record selected body/pass and useful diagnostics. A real-boundary bug returns to focused implementation. A fake or an ignored test is not a pass. |
| G4 | Admission: implementation completeness | Audit LOCAL_READY and REMOTE_READY; commit TESTED_E/tree; record exact source/test inputs | False readiness means continue implementation/diagnosis or classify a concrete blocker. Never waive a row to start G5. |
| G5 | Terminal local: completed source correctness and QA | LOCAL_READY; run T01–T04 and QA01–QA19 in the order below, grouping compatible builds | One result row per command, fixed source identity, actual counts, exact coverage. Any invalidating fix creates a new candidate and follows §12.5. |
| G6 | Terminal remote: service and fault integration | REMOTE_READY; run T05–T07 once each on the same TESTED_E | Record image/topology and actual body results, including RF01 structural counters. Preserve service failure diagnostics. |
| G7 | Delivery and hosted validation | G5/G6 have recorded PASS/FAIL/BLOCKED dispositions, source freeze and diff audit pass; finish documentation and deliver one draft PR with every unresolved gate disclosed. Local acceptance requires both groups PASS | Normal pull_request CI only. Observe current required runs under §12.6. Pending CI is reported as pending, never inferred green. |

**Focused invocation rule:** use `cargo +1.98.1 test -p quervant-core --lib perf07e_<exact_suffix> -- --nocapture --test-threads=1` for a single library body, with the exact suffix from §9. Before relying on a filter, check the runner selected the intended count. Use the full fully-qualified name with `--exact` if a substring collision occurs; record the actual selection. No passing zero-test selection is acceptance. Do not invent a new test name that silently drops a required inventory row.

### 12.3 Fixed terminal correctness commands

Run from the admitted repository worktree. For T01–T04, an immediately preceding focused execution is reusable only if it used the exact command/configuration, every required row was already complete, and the full relevant source/test/configuration state equals TESTED_E. A run on partial code is not retroactively terminal evidence.

| ID | Command | Required result |
| --- | --- | --- |
| T01 | `cargo +1.98.1 test -p quervant-core --lib perf07e_ -- --nocapture --test-threads=1` | Exactly27 selected,27 passed,0 failed,0 ignored. |
| T02 | `cargo +1.98.1 test -p quervant-core --lib perf07e_ -- --nocapture --test-threads=8` | The same27 bodies pass; scoped observations cannot contaminate one another. |
| T03 | `cargo +1.98.1 test -p quervant-core --test perf06_c2_physical perf07e_i01_real_fs_postings_detail_lifecycle -- --exact --nocapture --test-threads=1` | Exactly1 passed; 30 successful searches,26 hit checks,3 cursor checks,12 capability rejections,1 stale-token rejection. |
| T04 | `cargo +1.98.1 test -p quervant-core --test pr07_compatibility perf07e_i02_legacy_mixed_default_capabilities_compact -- --exact --nocapture --test-threads=1` | Exactly1 passed; 21 successful requests,87 complete hit checks,0 cursors; genuine old fixture plus modern default segments, merge/reopen/held-PIT oracles all asserted. |
| T05 | `cargo +1.98.1 test -p quervant-core --all-features --test pr15g_b_rustfs -- --ignored --nocapture --test-threads=1` | All existing bodies plus RF01 pass against the real service; RF01 is explicitly observed. With the inspected D inventory this is6 bodies, not5. |
| T06 | `cargo +1.98.1 test -p quervant-core --all-features --test perf06_b1_rustfs -- --ignored --nocapture --test-threads=1` | Existing provider/access regression passes on the same pinned real service. |
| T07 | `cargo +1.98.1 test -p quervant-core --all-features --test pr13_remote_proxy -- --ignored --nocapture --test-threads=1` | Existing deterministic real-service transfer/failure/recovery bodies all pass; no fake substitute. |

Before T01, list `perf07e_` library tests and compare the exact suffix set with §9. Inventory the three integration targets and confirm exactly one E addition per target. The temporary baseline capture test must be gone. Preserve all existing test names. Use the existing full workspace gates below for the complete B/C/D regression and full filesystem/legacy suites; an extra standalone B/C/D archive campaign is not required. Verify the existing B20/C14/D16 bodies are included and green, while reporting actual runner totals for each feature set. Do not reinterpret an existing broad-filter substring count as an exact prefix count.

Each integration body prints one concise summary only after every assertion and its explicit teardown has passed. Use `PERF07E_I01_PASS` / `PERF07E_RF01_PASS` with the fixed lifecycle counts and `PERF07E_I02_PASS` with21 requests/87 hit checks/0 cursors; RF01 also prints the three provider before/after pairs. Print no credentials. The test runner's named body success plus these assertions supplies the local acceptance result; do not add a second evidence-only execution.

### 12.4 Exact local QA matrix

These gates apply to the final source. Execute them only after LOCAL_READY, not while mandatory bodies remain unfinished. All commands must exit0. Commands are literal; run each directly or through an existing faithful recorder that preserves argv and the child's exit code. A `tail`, logging pipe, or wrapper's exit0 cannot replace the cargo/script exit status.

| ID | Exact command |
| --- | --- |
| QA01 | `cargo +1.98.1 fmt --all -- --check` |
| QA02 | `cargo +1.85.0 fmt --all -- --check` |
| QA03 | `cargo +1.98.1 clippy --workspace --all-targets -- -D warnings` |
| QA04 | `cargo +1.98.1 clippy --workspace --all-targets --all-features -- -D warnings` |
| QA05 | `cargo +1.85.0 clippy --workspace --all-targets -- -D warnings` |
| QA06 | `cargo +1.85.0 clippy --workspace --all-targets --all-features -- -D warnings` |
| QA07 | `cargo +1.98.1 test --workspace --all-targets` |
| QA08 | `cargo +1.98.1 test --workspace --all-targets --all-features` |
| QA09 | `cargo +1.85.0 test --workspace --all-targets` |
| QA10 | `cargo +1.85.0 test --workspace --all-targets --all-features` |
| QA11 | `cargo +1.98.1 llvm-cov --workspace --all-targets --fail-under-lines 85` |
| QA12 | `cargo +1.98.1 llvm-cov --workspace --all-targets --all-features --fail-under-lines 85` |
| QA13 | `cargo +1.98.1 doc --workspace --no-deps` |
| QA14 | `cargo +1.98.1 doc --workspace --all-features --no-deps` |
| QA15 | `cargo +1.98.1 bench --workspace --no-run` |
| QA16 | `cargo +1.98.1 test --locked --manifest-path benchmarks/pr15d/adapters/quervant/Cargo.toml` |
| QA17 | `bash benchmarks/scripts/test-scripts.sh` |
| QA18 | `cargo +1.98.1 check --locked --manifest-path benchmarks/pr15i_b/selected_probe/Cargo.toml` |
| QA19 | `cargo +1.85.0 check --locked --manifest-path benchmarks/pr15i_b/selected_probe/Cargo.toml` |

Also run `git diff --check BASE_E..TESTED_E`, substituting the measured full SHA values, and inspect the final diff against §13.2. Documentation finalization gets `git diff --check TESTED_E..H_E` and the source-freeze check in §13.3. The already accepted D probe lockfile fix is part of the prerequisite; E does not authorize another lockfile repair.

Coverage is combined line coverage for **all applicable production Rust workspace code**, with at least85% under each listed feature regime. No new exclusions, selectively omitted crates, lowered threshold, fabricated unit-only threshold, or branch-percentage claim. Read the `Lines` column by its header, report its actual percentage for default/all-features, and report branches as unmeasured unless the tool actually measured them. Inspect uncovered changed branches; a missing behavior test returns to focused work and a new candidate even when the aggregate exceeds85%. Bench `--no-run` is a compilation check, never a timing experiment.

The existing workflow additionally covers its unchanged Python framework, comparative adapters, crash/restart and repeated fault jobs. Do not copy those into a new local benchmark campaign. They remain required hosted checks where configured; no E workflow/trigger edit is needed because the new RF01 is in an already-selected RustFS target. Existing ignored tests skipped by ordinary workspace execution are not included in its real-service acceptance count.

### 12.5 Failure classification and invalidation

Every nonzero result is classified before further action:

| Observed condition | Classification and fixed response | Evidence validity |
| --- | --- | --- |
| New source violates this plan's exact behavior | Product defect: repair only to the frozen contract under §14, add/complete the prescribed distinguishing assertion, run focused affected checks, audit readiness again | Create a new TESTED_E. Because E's contract/codec/query/merge paths are shared, all T01–T07 and QA01–QA19 are affected by E production/test changes and must pass on that final candidate. Do not rerun until all known repairs are finished. |
| Fixture setup, import, type, or lint error with a demonstrably unchanged prescribed oracle | Test/implementation mistake: make the bounded mechanical correction under D06/D16 and record why no expectation changed | Source/test change creates a new candidate and the same affected terminal rerun. A wrong planned literal or API contract requires an amendment instead. |
| Tool/service unavailable, health timeout, dependency fetch/network outage | Environment blocker: bounded setup/retry under D20–D22; retain diagnostic and continue independent work | Existing successful gates remain valid if their inputs are unchanged. Only the blocked command/group needs execution once available. |
| Failure reproduced on admitted BASE_E with the same command/environment and unmodified base | Pre-existing defect: record minimal reproduction, impact, and smallest proposed repair for human decision; do not silently edit unrelated source/lockfiles | Its required E gate remains BLOCKED until an explicit exception or authorized repair. Complete independent focused work; no full baseline sweep. |
| Required assertions or real boundary omitted although executed subset is green | Incomplete implementation/verification | LOCAL_READY is false. Finish the omitted rows before another comprehensive run. Neither PASS nor BLOCKED closes them. |
| Documentation-only successor changes no verification input | Report-only closeout | Keep the already qualified TESTED_E source. Verify exact non-doc equality and no edited fixture, test input, executable script, workflow, manifest, lockfile, doctest, or benchmark configuration. No source QA rerun for missing logs alone. |
| Contradictory literal, unreachable prescribed error, new scope needed, or unidentified failure | Plan gap / decision required | Stop dependent implementation under D29–D31. Do not alter expectations to fit actual results. |

A format/lint failure discovered at terminal gates is still a source change if corrected. Accumulate all known necessary fixes, run focused checks, then freeze one new completed candidate. The “one normal terminal campaign” objective never waives a required final rerun after an invalidating change. Do not salvage an old pass by relabeling its revision.

### 12.6 Hosted observation and completion states

Use the repository's ordinary pull_request workflows; do not add a feature-branch push trigger, duplicate dispatch, or cancellation of a distinct required run. Inspect current PR head, run event, head SHA/merge-ref identity, job conclusions and any available named RF01 result. A pull_request merge-ref run is a merge-integration result; do not rename it an exact-head run.

Observe at most20 times at approximately30-second intervals while execution is otherwise complete; stop early when all required jobs are terminal. No one blocking wait may exceed60 seconds. Use the API/CLI read-only checks already available in the coding environment. Do not hold completion indefinitely or manufacture an exact-head run just to satisfy reporting. If a docs-only push starts a fresh run, distinguish accepted TESTED_E source results from the still-pending latest run. Required red checks always remain disclosed.

Allowed terminal reports are:

- `PERF07_E_LOCAL_ACCEPTANCE_PASS_CI_PENDING`: all local mandatory gates passed on TESTED_E, required hosted checks are not all observed complete; implementation can be delivered as draft with CI pending and independent review pending.
- `PERF07_E_LOCAL_ACCEPTANCE_PASS_CI_PASS`: all local gates passed and all required applicable hosted checks are green for the delivered source/merge integration. Independent review remains pending; the agent does not self-approve the PR.
- `PERF07_E_BLOCKED`: at least one required local gate, contract decision, or acceptance row remains unresolved. Name each open item and its exact dependency. Delivery of a draft is distinct from acceptance.
- `DELIVERY_STATUS=DELIVERED` only after a read-back confirms the branch and existing/new draft PR contain the intended head; otherwise `DELIVERY_STATUS=BLOCKED` with the concrete cause.

No status authorizes merge, marks the series DONE, starts F–I, or claims a speedup. A failed mandatory gate is never a nonblocking note unless the human has explicitly accepted that precise exception.

## 13. Ordered implementation and delivery instructions

### 13.1 Execute in this order

1. **Admit and isolate.** Read the repository instructions and current guide; perform G0; record actual post-D BASE_E and toolchains. Use a clean task worktree and branch `dev/perf-07-e`. Preserve every foreign dirty/untracked file. Copy this plan unchanged into `docs/pr-artifacts/perf-07-e/PERF07E_DETAILED_IMPLEMENTATION_PLAN.md`, and start the two small inventory/decision records. Existing E branch work is classified under D03 before any change.
2. **Acquire the default witness.** Before E production edits, capture the exact F01 schema/segment fixtures using §9.2, record hashes/base, remove the acquisition-only helper. Do not wait until E is implemented to invent a legacy baseline.
3. **Implement contract and canonical identity.** Add PostingsDetail/default/builder, schema validation, CodecField and schema v2, feature support, exact typed errors, and the pure shared `validate_postings_requirements` helper. Complete A01/A02/F01 plus F07 codec-level manifest encode/decode validation and its assertions here; entry-point wiring and writer/merge feature propagation come later. Implement the reduced-schema cursor fingerprint and A03. Preserve v1/default bytes and earlier compilation/validation precedence. Run focused contract/schema checks.
4. **Implement true Docs codec and access.** Add the private Docs module, frozen framing/limits/state machine, public doc-ID facade and entry/field accessors. Extend reader metadata admission. Finish and run direct-codec F02–F04, including unmasked corruption and the terminal latch. Add the F05/F06/F08 reader assertions, but execute their real E-segment cases after the step5 writer is available; do not fabricate a replacement segment builder to bypass that dependency. Keep all B/C internals and historical witnesses outside the named seams unchanged.
5. **Adapt the two producers.** Change ordinary writer accumulation and compactor dispatch to the specified buffers; retain real norms and original values. Add manifest feature construction and committed schema/feature admission. Finish and run F05/F06/F08 against actual E writer output, then finish W01/M04/M05/P01 and run those dependency-ready focused bodies. Implement the producer/merge setup for M01–M03/M06 now, but complete and execute their public Docs-query assertions immediately after step6 wires the consumers; do not treat the known missing step6 as an unexpected defect. Stage the genuine legacy fixture without altering it. No on-the-fly schema conversion.
6. **Adapt all query consumers.** Wire the step3 shared compiled requirement validator into its three prescribed entry points; add the true Docs leaf and generic/count matching, negative-only behavior, route decline and select_keys stats filtering. Finish Q01–Q08 with every fixed subrow; use test-only modules in the prescribed locations for private seams. Complete and run M01–M03/M06 after the query consumers pass, then run all focused Q bodies and affected existing regressions. Do not prematurely enter the comprehensive matrix while a Q subrow remains unfinished.
7. **Complete real boundaries and user documentation.** Add the shared test helper and the three integration bodies under §11; run them individually once when their complete assertions and real topology exist. Document the field API, capability table, new wire layouts, backward-read rules, schema-change rejection, and deferred streaming/timing scope. Update README/architecture/format-test notes before source freeze. A remote unavailable service is classified, not replaced with a fake.
8. **Audit inventory, then freeze.** Review every implementing symbol, each of the27+3 body names and all its listed assertions, the cross-component matrix, historical test protection, actual serialized omission, required enum matches, and file allowlist. Close all source-dependent open rows. Apply LOCAL_READY/REMOTE_READY and commit TESTED_E/tree. A table with empty cells or an outstanding prescribed fixture fails this audit.
9. **Run terminal gates once the candidate qualifies.** Execute G5/G6 exactly as scheduled. When a failure requires changes, complete all known repairs with focused checks before admitting the next candidate. Source stays immutable during each acceptance run. Do not claim environment alternatives, zero selections, ignored tests, or passing wrapper exit codes as acceptance.
10. **Review and write accurate status.** Inspect the complete BASE_E..TESTED_E diff, coverage uncovered changed behavior, expected wire lengths, query/route counts, and lifecycle observations. Fill the execution report and inventory with actual results. Add one dated PERF-07-E roadmap status subsection reflecting local/CI/review state; do not rewrite historical results or claim timing. Commit permitted report-only closeout as H_E if necessary.
11. **Deliver continuously.** Verify source equivalence, push `dev/perf-07-e` without force, and create/update exactly one draft PR against main. Read back head SHA, base branch, draft/open/unmerged state and body. Observe normal CI within §12.6. Report the correct status and concrete remaining blockers. Do not stop after a successful intermediate checkpoint to ask whether to continue work already authorized by this plan.
12. **Teardown.** Remove only task-owned service containers/temp integration directories/disposable worktrees, preserving the implementation worktree and foreign files. Check disk use; apply the repository's maintenance rule only when its stated threshold applies and without deleting foreign state. Report cleanup and any remaining task-owned resource. Never perform a broad reset or clean as a substitute for scoped teardown.

### 13.2 File and symbol allowlist

Paths below start at the repository root. Within a row, a bare sibling filename shares the directory of that row’s first full path. This is a bounded modification map, not permission to refactor each file.

| Path(s) | Authorized delta |
| --- | --- |
| `crates/quervant-core/src/contract/schema.rs`, `crates/quervant-core/src/contract/error.rs`, `crates/quervant-core/src/contract/mod.rs` | Public detail/default/builder/reexport, validation/error variant, corresponding Display handling and A01. Preserve FieldOptions and existing validation precedence. |
| `crates/quervant-core/src/segment/schema.rs`, `format.rs`, `error.rs`, `mod.rs` | CodecField/schema v2, E feature support/tag sharing, capability error, private module and public facade reexports. No new section IDs or major/minor bump. |
| `crates/quervant-core/src/segment/docs_postings.rs` (new) | Only the private Docs v1 encoder/borrowed decoder/state machine. |
| `crates/quervant-core/src/segment/postings.rs` | Shared buffer enum, thin doc-ID facade, only the narrow helper visibility and scoped observation sites prescribed here; existing full/doc-frequency codec and B cache semantics unchanged. |
| `crates/quervant-core/src/segment/build.rs`, `reader.rs`, `manifest.rs` | Capability-directed accumulation, family emission/admission and required-feature/schema correspondence. |
| `crates/quervant-core/src/search/plan.rs`, `mod.rs`, `unified.rs` | Shared capability validation and its three entry points; conservative Docs routing and select_keys stats filtering; A02 and necessary enum exhaustiveness. |
| `crates/quervant-core/src/search/execute.rs`, `unified_plan.rs`, `unified_cursor.rs` | Docs membership representation, matching/set/upper-bound plumbing, defensive score rejection, unchanged logical reservations, reduced-schema fingerprint, Q04/A03. Do not redesign typed plans. |
| `crates/quervant-core/src/search/batch.rs` | New Q06 test-only module and fixture imports only. Existing production batch demand/error/accounting behavior is reused. |
| `crates/quervant-core/src/index/writer.rs`, `merge.rs`, `mod.rs`, `reconstruct.rs` | E feature propagation, mode-specific merge, committed actual feature/schema check, reconstruction mismatch predicate, test-module wiring. No publication or mutation-revision change. |
| New `crates/quervant-core/src/{segment,search,index}/perf07e_tests.rs` | Prescribed unit bodies and local fixture helpers only, wired under `cfg(test)`. |
| `crates/quervant-core/tests/perf06_c2_physical.rs`, `pr07_compatibility.rs`, `pr15g_b_rustfs.rs`; new `crates/quervant-core/tests/common/perf07e.rs` | Only new E bodies/imports/shared E helper; preserve every existing body and oracle. The new remote body is ignored by default and selected by the current real-service job. |
| New `crates/quervant-core/tests/fixtures/perf07e/{default-text.segment,default-text.schema,README.md}` | The exact pre-E capture from §9.2. No existing fixture update. |
| `README.md`, `docs/ARCHITECTURE.md`, `docs/TESTING.md`, `docs/PERF_OPTIMIZATION_ROADMAP.md` | Concise E API/format/compatibility/test/status documentation. No unrelated historical rewrite or policy amendment. |
| `docs/pr-artifacts/perf-07-e/` | This plan; `PERF07E_EXECUTION_REPORT.md`; `acceptance-inventory.md`; `decision-register.md`. Optional small failure diagnostics when they materially explain a decision. |

Mechanical additions of `postings_detail: PostingsDetail::Positions` to pre-existing `FieldDefinition`/`CodecField` struct literals elsewhere in `crates/quervant-core` are the sole extra-file allowance (D06). Such edits may only restore the old default in compiler-identified initializers; no existing test expectation or behavior changes. Record each path and why the compiler required it. Do not use this allowance to alter old witnesses or serialized fixtures; a literal inside a protected historical witness requires an amendment instead.

**Protected:** all existing PERF-07-B/C/D body statements and expected values; old byte fixtures; `AGENTS.md`; the authoring guide; Cargo manifests/locks/toolchain file; `.github/workflows/`; `benchmarks/`; objectstore/distributed production; storage/cache/provider/publication implementations; `segment/live_docs.rs`; cache-slot ownership; analyzer/token/normalizer implementations; and old postings encoders/decoders outside the explicitly named facade/visibility/observation seams. Import formatting and new module wiring cannot change historical body semantics. A required change outside this map uses D27/D31.

### 13.3 Source freeze, report, and PR body

Record `BASE_E`, `TESTED_E`, tested tree, `H_E` and PR head as full identities. Use `git diff --name-only TESTED_E..H_E` and require only report/roadmap documentation under `docs/`; all Rust, fixture binaries, fixture README, executable scripts, manifests, lockfiles, workflows, benchmark inputs and root README must equal the tested candidate. If any verification input changed, return to §12.5. Do not claim non-doc equivalence based only on a short list of handpicked blobs.

The report must stand alone and contain:

- Implemented contract, exact source identities, actual new test inventory, independent oracle strategy and any authorized decisions.
- A per-command table of argv/toolchain/features, source identity, selected/passed/failed/ignored counts where applicable, exit status, PASS/FAIL/BLOCKED/NOT APPLICABLE, and concise failure detail. Consolidate common source identity once when every row uses it; do not repeat meaningless hashes for each line.
- Default/all-feature line coverage with correctly identified headers; branch status; no numeric speedup claim.
- Actual local and remote lifecycle results, cold-cache topology, pinned image/container identity, provider before/after counts, teardown result, and classification of infrastructure attempts that did not execute acceptance.
- Test-oracle traceability: one row per A/F/W/Q/M/P/I/RF body, plus subrow completion checkmarks referencing the actual source symbols. Reuse `acceptance-inventory.md`; do not create another independent matrix with drifting claims.
- Open decisions/blockers, exact CI run/event/identity/job observations, and separate implementation/local acceptance/CI/review/delivery states.

Passing raw logs may stay under a task-specific `target/perf07e/` directory or in CI. Retain a useful failed-run excerpt and actual command when it explains a correction. **No mandatory Base64 encoding, raw-output manifest, detached rerun solely for missing archives, RED commit protocol, or source-freeze chain longer than needed to identify the tested input.** The baseline byte fixture needs hashes because byte identity is the assertion; ordinary command logs do not need a second integrity project.

The draft PR body must lead with the concrete need: applications explicitly choosing membership-only or frequency-only fields currently still pay to retain positions. Explain the three field modes, backward-compatible defaults, strict query rejection and immutable schema rule, actual storage/merge/cold-reopen support, and the conservative generic Docs route. Include test/QA/real-boundary results and unresolved CI/decisions. State that F's bounded execution and I's timing qualification remain separate. Draft/open/unmerged is preserved until a human directs otherwise. Do not send a separate review comment/message to others without explicit authorization.

## 14. Preauthorized decisions and exception-handling matrix

Apply the exact trigger before acting. If multiple rows apply, choose the most restrictive. AUTO-RESOLVE permits only the stated bounded action. DEFER AND CONTINUE permits independent work without assuming the unresolved answer. HARD STOP stops dependent work immediately. The human plan author/user is the approval owner for every escalation below; the coding agent cannot approve its own architectural exception. Record decision ID, observed file/symbol/command, action, evidence and affected gates in the single decision register.

| ID | Observable trigger / source check | Category | Exact authorized action | Prohibited action | Evidence / affected gate / escalation |
| --- | --- | --- | --- | --- | --- |
| D01 | Post-D main's non-doc files equal inspected accepted D, including squash/rebase merge; only documentation differs | AUTO-RESOLVE | Record actual BASE_E/tree, read current policies, proceed from it | Require an historical commit ancestor despite exact content equivalence; merge D again | Source diff + identities; G0. Escalate only if a current policy contradicts this plan. |
| D02 | Main has different executable/test/configuration content or lacks accepted D behavior | DEFER AND CONTINUE | Identify exact changed symbols and affected plan sections; continue isolated read-only analysis and unaffected fixture planning | Implement against assumed APIs or transplant D into main | Diff and impact; G0 plus all dependent gates BLOCKED; ask for base/plan amendment. |
| D03 | `dev/perf-07-e` already exists | AUTO-RESOLVE only when it equals BASE_E or contains solely this plan's verified prior work; otherwise DEFER AND CONTINUE | Reconcile each item as verified/implemented-unverified/partial/not-started; preserve qualifying completed work and resume remaining steps | Reset, force-push, discard foreign work, or redo valid evidence by default | Branch/source/inventory reconciliation; affected steps. Ambiguous ownership requires user decision. |
| D04 | User checkout is dirty or has foreign untracked files | AUTO-RESOLVE | Create a separate task worktree at admitted BASE_E; leave original files untouched | Clean/reset/stash/delete another task's content | Before/after status; G0. If isolation cannot be established, HARD STOP setup. |
| D05 | F01 capture was not made before E changes | AUTO-RESOLVE | Create a clean detached BASE_E worktree, add only §9.2 capture helper, capture exact files, remove task helper/worktree after use | Capture expected bytes from E or rewrite old fixtures | BASE_E/helper diff/command/hashes; F01. Failure to recover the admitted base is BLOCKED. |
| D06 | New field/enum causes a compiler diagnostic at an existing initializer or match within the permitted paths | AUTO-RESOLVE | Add explicit old default Positions to only the identified struct literal, or handle exactly the new variant per this design; routine import/borrow/lifetime fixes may preserve identical specified behavior | Broad refactor, changed historical oracle, new fallback/default, edits to protected witness statements | Compiler diagnostic + minimal diff; affected focused tests. A protected witness change requires amendment. |
| D07 | Schema has all default/explicit Positions fields | AUTO-RESOLVE | Emit canonical v1 and old required-feature family; require F01 exact bytes | Emit v2 unconditionally, add E unconditionally, bump format major/minor | F01/A01; default compatibility gate. |
| D08 | At least one valid indexed Text/Keyword field is reduced, even with zero terms/docs/segments | AUTO-RESOLVE | Emit canonical v2/E and required norms; apply both manifest feature-copy checks and exact segment marker rules | Drop E on empty data, optional-only feature, omitted norms, synthetic term | F06/F07/M06; format/admission gates. |
| D09 | Requested detail is reduced on a nonindexed or nonlexical field | AUTO-RESOLVE | Return exact InvalidPostingsDetail after existing earlier validations | Ignore detail, reinterpret numeric storage, silently coerce to Positions | A01; contract gate. |
| D10 | Positive scoring requires a Docs field, or a Text Phrase requires Docs/DF | AUTO-RESOLVE | Reject the first unsupported compiled leaf with exact typed capability error before segment reads | Fake tf=1/empty phrase data, scan stored source, reroute to typed evaluation, ignore absent term | A02/Q01–Q03; query gate. |
| D11 | Keyword Phrase or another already-unsupported operator fails earlier compilation | AUTO-RESOLVE | Preserve existing earlier error and ordering; capability validation only after successful compile | Newly enable operator or replace earlier error | Q03; compatibility gate. |
| D12 | A negative-only Docs term, NoScores membership, CountOnly, or query-mutation selection is supported | AUTO-RESOLVE | Use true IDs, existing generic/visitor membership and prescribed logical charges; preserve typed siblings | Manufacture pair data, add strict Docs path, perform BM25 prep for Docs | Q01–Q08; behavior/resource gates. |
| D13 | Old markers named DOC_ONLY are encountered | AUTO-RESOLVE | Treat them as real frequency-bearing legacy formats; keep old parsing and validation | Relabel markers0/2/4/6 as frequency-free | F02/F05/I02; codec compatibility. |
| D14 | New Docs corrupted traversal/limit/terminal error occurs after open | AUTO-RESOLVE | Return exact first error, clear current, latch failed; cancellation remains first and resumable if no real error | Return partial output, cached old ID, successful EOF after corruption, publish certificate | F04/F05/Q04; integrity gate. |
| D15 | Optional B cache allocation/refusal/contention/poison exists | AUTO-RESOLVE | Reuse B's original fallback/disarming/nonblocking rules; Docs never accesses B; use fresh real admitted owners for tests | Block on optional lock, edit B witnesses, relax required validation | F08 plus existing B regression; ownership gate. |
| D16 | An added fixture fails before its intended assertion due only to a wrong setup/API use, and this plan already fixes the intended bytes/oracle | AUTO-RESOLVE | Correct setup to the prescribed literal/source API, recompute outer integrity when specified, rerun focused body | Change expected result/count/error, add a test-only production bypass, mask corruption with an earlier failure | Record diagnostic, setup delta and same oracle; affected body. If the prescribed oracle itself is impossible, D29. |
| D17 | A broad cargo filter selects collisions or zero tests | AUTO-RESOLVE | Use listed fully-qualified exact name with `--exact`; preserve actual inventory and counts | Claim the nominal selection or treat0 as pass | Runner listing + exact argv; applicable test gate. Unexpected inventory drift invokes D29. |
| D18 | Real remote compact advances local CURRENT but mutation-free commit would not publish it | AUTO-RESOLVE | Use exactly §11's absent-key tombstone revision1 then real commit g4 and cold reopen | Fix remote publication, claim a mutation-free commit worked, replace compaction with another reopen | RF01 literal topology; remote acceptance. Unexpected lifecycle outcome invokes D29. |
| D19 | A mode change is requested for an existing persisted index or same field across segments | AUTO-RESOLVE | Reject SchemaMismatch/feature mismatch in the prescribed admission order; document reindex into a new index | Choose richest/poorest mode, migrate silently, reanalyze STORED during merge | M04/M05/I02; compatibility gate. |
| D20 | Pinned container runtime is missing but the alternate installed runtime can launch the identical digest on the prescribed loopback endpoint | AUTO-RESOLVE | Use Podman, otherwise Docker, with the same image/env/health/topology; record runtime | Substitute an unpinned image, remote production service, or fake ObjectStore | §11 topology; REMOTE_READY. Neither available => DEFER AND CONTINUE local work, remote BLOCKED. |
| D21 | Endpoint19007 is occupied or service health fails the fixed probe bound | DEFER AND CONTINUE | Read-only identify owner; preserve the blocker and finish independent local work until the task endpoint is free or the user supplies an explicit topology amendment | Kill foreign containers, silently use arbitrary ports/image, call health failure PASS | Probe/ownership evidence; G6 BLOCKED until infrastructure decision/setup. |
| D22 | Tool/download/network prerequisite is unavailable | DEFER AND CONTINUE | Try existing user-level supported tool installation or one identical-command retry for a transient fetch failure; record cause; continue independent source work | Dependency/toolchain/lockfile change, unsafe host reconfiguration, repeated unbounded retry | Exact diagnostic + attempts; affected readiness/gate BLOCKED. Unknown persistent cause => user decision. |
| D23 | Mandatory body/subrow is known unfinished | AUTO-RESOLVE | Finish it using this plan, run focused checks, and repeat the readiness audit | Start another full QA sweep, declare the row closed from other green tests, waive it as nonblocking | Inventory shows NOT READY; G5/G6 cannot start. |
| D24 | All input code/tests/configuration are frozen and the applicable readiness predicate is true | AUTO-RESOLVE | Execute the corresponding terminal group and continue to closeout/delivery | Pause for routine stage approval; launch duplicate acceptance campaigns | TESTED_E/tree + readiness record; G5/G6. |
| D25 | A source/test correction is necessary after terminal execution began | AUTO-RESOLVE only within the frozen design | Complete all known focused fixes, create new TESTED_E, rerun affected terminal gates under §12.5 | Relabel old evidence, change source during tests, rerun repeatedly before all known fixes close | Invalidation reason + new identity; final acceptance remains open. |
| D26 | Passing source is followed only by report/roadmap edits under docs with no verification-input change | AUTO-RESOLVE | Prove exact source/input equivalence and reuse qualified results | Rerun solely to obtain logs, require latest docs head as a second source qualification, hide latest CI state | Non-doc/fixture/input diff; closeout. Relevant docs/doctest/script change => D25. |
| D27 | Needed change touches workflows/locks/dependencies/provider/publication/analyzers/old witnesses or other protected architecture | HARD STOP dependent work | Report exact symbol, reason, smallest extension and independent safe remaining work | Expand scope or edit the protected path without an amendment | Affected gates BLOCKED; plan-author approval required. |
| D28 | Required failure reproduces on untouched BASE_E | DEFER AND CONTINUE | Retain minimal same-command reproduction and classify pre-existing failure; propose the smallest fix/exception | Claim a green E gate, silently fix unrelated code, run an entire baseline matrix | Base/candidate diagnostics; required gate remains BLOCKED pending human decision. |
| D29 | Prescribed literal/error/count cannot be reached as written, changed source contradicts the architecture, or new correctness issue requires an unstated choice | HARD STOP dependent implementation | Isolate/reproduce, identify invariant and exact missing decision, continue only provably independent work | Change oracle, invent serializer/algorithm, infer user approval, silently skip a subrow | Concrete counterexample + proposed amendment; affected gate BLOCKED. |
| D30 | Local gates pass; hosted jobs remain running at the bound, or logs unavailable | AUTO-RESOLVE | Preserve CI_PENDING and exact observed jobs/identity; deliver draft and report independent review pending | Call pending green, skip a red job, duplicate a workflow to obtain a faster receipt | Run/event/head/job observation; G7. |
| D31 | Any condition not explicitly covered above, or multiple rules conflict | HARD STOP affected work | Apply the stricter invariant, document the unknown condition, request an amendment; continue isolated read-only/safe independent tasks only | Generalize an AUTO-RESOLVE row, improvise a new design, waive acceptance | Exact source/command/impact and smallest needed decision; human plan author/user. |

No matrix row waives required coverage, real storage acceptance, exact identities, or correctness. The agent may recommend a changed design in an escalation; it cannot implement or approve that recommendation before authorization.

## 15. Final acceptance checklist and reviewer handoff

The coding agent must explicitly mark each item PASS or identify its still-open blocking decision/gate:

- [ ] Actual post-D BASE_E admitted; default-byte witness acquired from pre-E source; foreign workspace content preserved.
- [ ] Frozen API/schema/feature/marker assignments match §§4–5. Old defaults, schema v1, full default segment bytes and old reader families are preserved.
- [ ] True Docs physically lacks frequency and occurrence data; DF retains true frequency and no positions; Positions retains complete occurrences; real norms/stored values remain correct.
- [ ] All required query entry points and typed/negative/batch/mutation siblings follow the fixed requirement and error-precedence rules. Generic Docs execution has the exact resource/cancellation contract; no unauthorized strict/streaming path exists.
- [ ] Manifest copies/references/actual segments are checked in the specified order; compaction, reconstruction, empty generations and immutable schema behavior satisfy all M/P bodies.
- [ ] Exactly27 named E library bodies and3 named E integration bodies exist with **every prescribed assertion/subrow**, and prior B/C/D and old legacy fixtures remain protected.
- [ ] The implementation audit made readiness true before terminal gates. T01–T07 and QA01–QA19 actually passed on the final qualified source/topology; coverage is at least85% in both modes with the correct Lines figures.
- [ ] I01 and RF01 each execute the complete fixed schedule and teardown; I02 uses genuinely historical bytes. RF01 used real cold bootstrap and the pinned image, with literal provider counts and real compact→tombstone→publish behavior.
- [ ] Code-bearing fixes after qualification triggered the required new-candidate reruns. Any docs-only H_E is mechanically input-equivalent; reporting does not demand redundant raw-log reruns.
- [ ] Report and decision register contain no invented completion, silently weakened oracle, unresolved row marked PASS, or unsupported timing claim. Local acceptance, hosted state, independent review and delivery are separate.
- [ ] Branch and draft PR read-back equal H_E, correct base main, open/draft/unmerged; all required hosted observations are accurately recorded; task-owned resources are cleaned up.

**Residual limitations to state accurately:** a field mode is immutable for an existing index; reduced detail is unreadable to older binaries that do not support required feature0x0011; Docs takes generic membership and still materializes its bounded-by-existing-budget full selected posting vector; sequential advance does not seek blocks; analyzer token production and real field norms remain; remote mutation-free compaction publication is a separate existing lifecycle issue. These are deliberate scope boundaries, not waived failures. PERF-07-F owns bounded query-block execution, G/H own seeking/pruning, and I owns performance qualification.

### Source and policy references

The following primary repository sources were inspected while preparing this plan. Execution still performs the actual post-D base admission in §0.1.

- [Current detailed-plan authoring guide, including §3G](https://github.com/yduchesne/quervant/blob/42f74aeb68d7a10542484352393bc54c72fd909e/docs/DETAILED_PR_PLAN_AUTHORING_GUIDE.md).
- [PERF roadmap and E/F boundary](https://github.com/yduchesne/quervant/blob/540f24f37c74900bb3341ed169a179a27090bda4/docs/PERF_OPTIMIZATION_ROADMAP.md).
- [Repository execution/testing policies](https://github.com/yduchesne/quervant/blob/540f24f37c74900bb3341ed169a179a27090bda4/AGENTS.md) and [testing philosophy](https://github.com/yduchesne/quervant/blob/540f24f37c74900bb3341ed169a179a27090bda4/docs/TESTING.md).
- [Public field schema](https://github.com/yduchesne/quervant/blob/540f24f37c74900bb3341ed169a179a27090bda4/crates/quervant-core/src/contract/schema.rs), [canonical codec schema](https://github.com/yduchesne/quervant/blob/540f24f37c74900bb3341ed169a179a27090bda4/crates/quervant-core/src/segment/schema.rs), and [feature/container format](https://github.com/yduchesne/quervant/blob/540f24f37c74900bb3341ed169a179a27090bda4/crates/quervant-core/src/segment/format.rs).
- [Existing postings codecs and B validation cache](https://github.com/yduchesne/quervant/blob/540f24f37c74900bb3341ed169a179a27090bda4/crates/quervant-core/src/segment/postings.rs), [segment admission](https://github.com/yduchesne/quervant/blob/540f24f37c74900bb3341ed169a179a27090bda4/crates/quervant-core/src/segment/reader.rs), and [builder](https://github.com/yduchesne/quervant/blob/540f24f37c74900bb3341ed169a179a27090bda4/crates/quervant-core/src/segment/build.rs).
- [Unified search and D routing](https://github.com/yduchesne/quervant/blob/540f24f37c74900bb3341ed169a179a27090bda4/crates/quervant-core/src/search/unified.rs), [executor](https://github.com/yduchesne/quervant/blob/540f24f37c74900bb3341ed169a179a27090bda4/crates/quervant-core/src/search/execute.rs), and [compiled query plan](https://github.com/yduchesne/quervant/blob/540f24f37c74900bb3341ed169a179a27090bda4/crates/quervant-core/src/search/plan.rs).
- [Compaction](https://github.com/yduchesne/quervant/blob/540f24f37c74900bb3341ed169a179a27090bda4/crates/quervant-core/src/index/merge.rs), [reconstruction](https://github.com/yduchesne/quervant/blob/540f24f37c74900bb3341ed169a179a27090bda4/crates/quervant-core/src/index/reconstruct.rs), and [manifest](https://github.com/yduchesne/quervant/blob/540f24f37c74900bb3341ed169a179a27090bda4/crates/quervant-core/src/segment/manifest.rs).
- [Real filesystem harness](https://github.com/yduchesne/quervant/blob/540f24f37c74900bb3341ed169a179a27090bda4/crates/quervant-core/tests/perf06_c2_physical.rs), [genuine legacy compatibility harness](https://github.com/yduchesne/quervant/blob/540f24f37c74900bb3341ed169a179a27090bda4/crates/quervant-core/tests/pr07_compatibility.rs), [real RustFS harness](https://github.com/yduchesne/quervant/blob/540f24f37c74900bb3341ed169a179a27090bda4/crates/quervant-core/tests/pr15g_b_rustfs.rs), and [actual hosted toolchain/topology/target selections](https://github.com/yduchesne/quervant/blob/540f24f37c74900bb3341ed169a179a27090bda4/.github/workflows/ci.yml).

The plan prescribes future work. Its exact byte sizes, expected test outcomes and lifecycle counts are acceptance oracles derived from the specified design/fixtures, not claims that PERF-07-E has already been implemented or executed.
