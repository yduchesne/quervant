# PERF-07-E — Repair and completion instructions for PR #140

**Planning date:** 2026-12-01, America/Los_Angeles.

**Repository / branch / PR:** `yduchesne/quervant` / `dev/perf-07-e` / [draft PR #140](https://github.com/yduchesne/quervant/pull/140).

**Purpose:** Repair the reviewed production defects, finish the prescribed assertions and missing E bodies, and qualify the completed implementation. Resume the existing work; do not implement E again or open another PR.

**Audience:** A coding agent executing a fixed design. This document supplies decisions, implementation steps, distinguishing regressions, readiness conditions, and exception handling. It does not authorize architectural improvisation.

## 0. Execution contract

### 0.1 Binding specification and precedence

Read this amendment completely, then the committed original plan at:

`docs/pr-artifacts/perf-07-e/PERF07E_DETAILED_IMPLEMENTATION_PLAN.md`

The original plan at reviewed commit `cb0c8ce4837f6938ced87a0fd97753a59e518e69` is the binding specification for E's existing API, wire layout, ownership, query semantics, literal corpora, expected results, test names, and real-boundary schedules. This amendment changes the starting point from new implementation to continuation, fixes the reviewed defects, supplies additional adversarial subrows, and corrects inaccurate completion reporting. It does not replace or weaken the original behavioral contract.

Use the original plan's sections 4–11 for the already fixed implementation and test oracles, its section 13.2 for the bounded source map, and the explicit instructions below for resuming, repairing, qualifying, and delivering. Where this amendment explicitly changes execution procedure or adds a test subrow, follow this amendment. All unchanged original assertions remain mandatory. A conflict not resolved here enters the decision matrix; do not select whichever instruction makes the current code pass.

The original plan's first four metadata lines contain Markdown hard-break trailing spaces that fail `git diff --check`. This amendment permits removing only those trailing spaces; the plan's contract text remains unchanged. Their presence originated in the supplied plan, not an implementation decision. Do not use this formatting allowance to rewrite an expected result.

### 0.2 Continuous execution authorization

Once instructed to execute this amendment, continue through every prescribed repair, unfinished test, focused verification, readiness audit, terminal gate, documentation update, branch push, and existing-PR update without routine reconfirmation. A successful checkpoint means continue. A missing test is an instruction to implement that test, not a reason to end the task.

Stop affected work only for a matrix-defined HARD STOP, a genuinely unresolved human decision, or an essential unavailable external dependency. Continue all provably independent safe work. A context limit or interrupted session is not an architectural blocker: save a concise continuation checkpoint and resume the same plan. Do not report completion while required rows remain open.

The authorized delivery is a non-force push to `dev/perf-07-e` and an update of the existing draft PR #140. Preserve draft/open/unmerged state. This amendment does not authorize merge, release, a second implementation PR, changing repository policy, or sending separate review comments/messages to others.

### 0.3 Verification and evidence discipline

Use focused checks while implementing. Finish all mandatory source changes, fixtures, assertions, negative cases, and test bodies before starting a comprehensive acceptance campaign. Perform the source-level inventory audit before freezing `TESTED_E`.

Record command, tested revision, actual selected/passed/failed/ignored counts, exit status, coverage Lines percentages, and real-service topology. Keep useful failure diagnostics. Passing logs may remain under a task-specific `target/` directory or in CI. Do not create a Base64 archive campaign, a log-hash manifest, a RED commit chain, or a second test campaign solely to obtain a missing transcript. Existing pre-E fixture hashes remain necessary because byte identity is their assertion.

An assertion-bearing body being present, that body having executed, and complete feature acceptance are separate facts. Neither a matching function name nor green CI proves an omitted subrow.

## 1. Reviewed starting state and work to preserve

### 1.1 Identities inspected during authoring

| Role | Exact identity | Treatment |
| --- | --- | --- |
| `BASE_E`, current inspected main | `d9982633058e30f7a9e8be0a4432e6fb408f69cf` | Includes merged D; remains the base for E's whole-change review. |
| Base tree | `804de447759adac0350ac763564e8564104cbe96` | Recorded baseline, not a new fixture-generation instruction. |
| `REVIEWED_E` | `cb0c8ce4837f6938ced87a0fd97753a59e518e69` | Existing pushed partial E implementation. |
| Reviewed tree | `b8ce1eeb740a508d88a82ad385b546c1b6ccc2ba` | Source inspected for this amendment. |
| Authoring guide blob on current main | `20764e1df2205584b3e2513d4c8f0ca6bab28697` | Includes in-progress reconciliation, continuous execution, and cost-aware terminal readiness. |
| Original E plan SHA-256 at `REVIEWED_E` | `232610d56325951789889677e55fa4fa1aa46ccf9caf91fc1e1b449127b504e7` | Identifies the reviewed specification; only the explicit metadata whitespace normalization above is permitted. |
| Hosted Rust CI observed | run `46579736022`, all five jobs successful | Historical regression evidence for partial source; not acceptance of unfinished E rows. |

The current PR head and main were checked again during authoring and still matched these identities. At execution fetch the actual branch and apply section 3 if either moved. Do not overwrite newer work.

### 1.2 Reconciliation, rather than restarting

| Work item | Classification at reviewed head | Required treatment |
| --- | --- | --- |
| Pre-E default byte fixtures | DONE + VERIFIED for file identity and recorded baseline provenance; F01 is already present and reported passing | Preserve and reuse. Do not reacquire merely for a new receipt. |
| Public detail API, canonical schema, feature negotiation, query validator, cursor extension, manifests, reconstruction wiring | DONE, NOT VERIFIED for complete E acceptance | Preserve the working implementation. Audit its prescribed assertions and qualify it through the missing bodies. Make only a contract-required correction under the matrix. |
| Docs encoder/decoder | PARTIAL | Repair global ordering and semantic validation precedence in sections 5–6. |
| Compaction | PARTIAL | Repair empty-term retention/empty fields and use the prescribed mode-specific traversal in section 4. |
| A01–A03, F01, F07 | Present; reported focused pass | Preserve correct assertions; audit every original subrow. Do not equate their pass with public-query or lifecycle acceptance. |
| F02–F06 and W01 | PARTIAL despite earlier PASS labels | Complete the missing or incorrect controls in section 7. |
| F08, Q01–Q08, M01–M06, P01 | NOT STARTED | Implement all original fixed rows; do not design substitutes. |
| I01, I02, RF01 and shared E integration helper | NOT STARTED | Implement and execute the original real-boundary schedules. |
| T01–T07 / QA01–QA19 / E coverage | NOT STARTED as terminal E acceptance | Run only after the readiness predicates below. |
| D29 purported design questions | Resolved by this amendment and the existing specification | Use `document-only postings`; restore the specified validation order. No confirmation is needed. |

The original report says 11 bodies exist and 16 library bodies plus three integration bodies are absent. The stronger finding is that several of those 11 are themselves partial. Start the inventory from actual assertions, not `11 PASS / 16 OPEN`.

### 1.3 Frozen fixtures

Preserve these existing files byte-for-byte:

| File under `crates/quervant-core/tests/fixtures/perf07e/` | Bytes | SHA-256 |
| --- | ---: | --- |
| `default-text.segment` | 1006 | `d448d8b2d0aa2729a8bc4f3bc9be587e4ef5c4ee0bf4f2b36b2c492ebf8af234` |
| `default-text.schema` | 80 | `47393ac1d9e4f649e1590a9c5a4eb6cc0e1e58f8b5e0771e3d0a43e85b659e79` |

Their README records acquisition from admitted pre-E `BASE_E`. If the files match, reuse them. Never regenerate an expected default byte sequence from the E implementation. A mismatch or lost fixture enters the matrix rather than silently changing the reference.

## 2. Correctness contract and traceability

The dominant E invariant remains: a field's declared postings capability agrees across every producer and consumer; omitted information is rejected when needed, never fabricated or reconstructed from STORED.

| ID | Required invariant | Positive / adversarial proof | Repair or acceptance body |
| --- | --- | --- | --- |
| R1 | Compaction retains only terms with surviving mapped postings and emits no empty dictionary fields | Real retained-term merges; delete all term-bearing documents while retaining an absent-field document | M01/M02, M06 additions; section 4 |
| R2 | Every nonfirst encoder input ID is strictly greater than its predecessor, including restart boundaries | Healthy 129/257 lists; equal/decreasing IDs at ordinals 128/256 | F03 additions; section 5 |
| R3 | Malformed payloads return the prescribed first semantic error | Single-fault F04 table plus paired-fault precedence cases | F04; section 6 |
| R4 | A failed public Docs cursor cannot return a formerly cached ID | Real later traversal/limit/terminal failures followed by `next` and backward-target `advance`; cancellation priority and preserved latch | F04/F05; section 7 |
| R5 | Only a verified E owner treats markers 8/9/10 as Docs | Valid E reader; forged one-byte adaptive-family entry selecting actual byte 8 returns the old error | F05 |
| R6 | Persisted detail agrees with schema/features/norms/dictionary fields/markers | Real checksummed positive and mutated containers; independent manifest copies; committed mismatches | F06/F07, M04/M05 |
| R7 | Reduced detail preserves true norms, original values, and all retained occurrence fields | Text Multi, Keyword Multi, five-state values, exact f/p frequencies and positional tuples | W01/M01/M02/P01 |
| R8 | Capability errors precede admission and remain independent of matching data or Boolean shortcuts | Cold-slot panic tripwire, absent/empty/deleted terms, first failing leaf, sibling APIs | A02, Q01–Q03/Q05/Q08 |
| R9 | Supported queries preserve exact membership, projection, scores, counts, cursor binding, and resource cleanup | Literal corpora and independent arithmetic; one-under caps; late corruption; same-token recovery | Q01–Q08, F08 |
| R10 | Persisted detail survives ordinary lifecycle and real boundaries without a publication redesign | Real compact/reopen, held PITs, historical fixture, pinned RustFS cold bootstrap | M01–M06/P01, I01/I02/RF01 |
| R11 | Existing default behavior and B/C/D witnesses remain unchanged | Pre-E byte witness, genuine legacy compatibility, unchanged historical test bodies and full workspace regression | A01/A03/F01/I02, QA07–QA12 |

**Ownership and state:** retain the existing `VerifiedSegmentState`, B cache, C live-state owner, snapshot slots, request ledgers, writer/manifest publisher, Directory and ObjectStore adapters. Each Docs cursor owns only its cursor position/current/error state over immutable bytes. Compaction owns temporary per-term collections and the eventual output; it does not alter source segments. Logical keys/revisions survive remapping; physical document IDs may change. The existing generation/publication boundary determines visibility, and held snapshots keep the old immutable view.

**Failure behavior:** malformed input fails at the specified open/traversal/EOF phase; non-cancellation Docs traversal errors latch; cancellation consumes no next item and cannot clear a failure; query errors produce no partial response or abandoned reservations; merge cancellation before publication preserves CURRENT and permits the original single retry; unavailable service infrastructure blocks only dependent real-service work. Keep all original section 8 failure and sibling-path requirements.

**Oracle strategy:** use the original literal bytes/corpora, exact typed errors, independent BM25 arithmetic, real builder/reader/query APIs, and real storage boundaries. A roundtrip or two calls to the same production function cannot be the sole oracle. Negative fixtures must reach their intended failure rather than an earlier unrelated rejection. Test helpers may rebuild checksummed containers; they may not mock the codec, scorer, executor, or mutation logic being validated.

Before production edits, map R1–R11 and E01–E12 to implementation symbols and exact assertion subrows in `acceptance-inventory.md`. Record the counterexamples in sections 4–7. This is a focused source audit, not a baseline full-QA campaign.

## 3. Resume the correct source safely

Work from the existing task checkout if it is clean and belongs to `dev/perf-07-e`; otherwise isolate without cleaning or overwriting foreign work. The earlier agent used `/home/yduchesne/Dev/Github/yduchesne/quervant-e`; verify the actual checkout rather than assuming that path exists.

From the repository root, perform these read-only checks first:

```bash
git fetch origin main dev/perf-07-e
git status --short
git branch --show-current
git rev-parse HEAD origin/main origin/dev/perf-07-e
git rev-parse 'origin/dev/perf-07-e^{tree}'
git log --oneline -5 origin/dev/perf-07-e
git diff --name-only cb0c8ce4837f6938ced87a0fd97753a59e518e69 origin/dev/perf-07-e
```

Then apply the matrix. A clean local branch behind the admitted remote may be fast-forwarded using `git merge --ff-only origin/dev/perf-07-e`. A source-bearing descendant from this same E task must be reconciled, not reset. Preserve any correctly completed repair or assertion and execute only the remaining delta. If origin/main changed only in documentation, retain E's existing base and read the current policies; do not rebase simply to move its identity. Changed shared executable behavior or conflicting ownership needs a scoped decision before dependent work.

Record actual starting head as `START_E`, retain historical `BASE_E`, and copy this amendment to `docs/pr-artifacts/perf-07-e/PERF07E_REPAIR_AND_COMPLETION_PLAN.md`. Do not recreate the branch, redo D, replay the original initial implementation steps, or reacquire a matching F01 witness.

Use the actual available Rust 1.98.1 / 1.85.0 toolchains and existing test tooling. Record versions. Normal supported user-level tool setup is allowed; altering checked-in dependencies, locks, toolchain policy, or workflows is not.


## 4. Repair R1 — live-only compaction accumulation and canonical empty output

### 4.1 Defect and fixed invariants

At the reviewed head, `compact` inserts `terms[field_id][term]` before decoding its postings and applying the live-document map (`merge.rs:421–430`). Later, it allocates entries capacity for every such term, skips zero-length buffers, and unconditionally pushes a dictionary field (`merge.rs:483–516`). An all-dead lexical field therefore remains as an empty dictionary field. `has_postings` becomes true even though there is no output posting. On the default schema this also changes historical positional/adaptive feature emission. All-deleted compaction unnecessarily retains the deleted vocabulary until the accumulation phase ends.

| ID | Required invariant | Acceptance/evidence |
| --- | --- | --- |
| ME1 | The merged term map contains a term only after at least one successfully decoded source occurrence maps to a live output document. | Source audit of insertion after nonempty collection; M01/M02 correct output; M06 added partial-deletion rows. |
| ME2 | Every selected source term is traversed through terminal EOF even when all its documents are deleted. Corruption or cancellation is not bypassed by liveness. | Exact loop shape below; existing F04/F05 cursor semantics; M03 cancellation/retry. No zero-live shortcut. |
| ME3 | Mode-specific accumulation stores only document IDs for Docs, real frequencies for DF, and every original occurrence field for Positions. | M01/M02, W01, F08 and the fixed cursor calls below. |
| ME4 | Empty output terms and fields are omitted. A segment with no remaining terms has neither Dictionary nor Postings. | M06 added exact section/feature/byte assertions for all three modes. |
| ME5 | Default no-term output preserves its historical schema version and feature set. Reduced no-term output keeps schema v2, E and real norms. | Three added M06 cases; W01/F06 no-term assertions. |
| ME6 | CURRENT, generation, held readers and immutable source bytes change only through the existing successful publication path. | Original M03; added M06 held g1 reader, source-byte and fresh-reopen assertions. |

The concrete counterexample is one source segment containing `a: title="alpha alpha beta"` and `b: title=Absent`; delete a, then compact. The surviving b must not carry an empty dictionary/postings pair.

### 4.2 Fixed merge algorithm

#### 4.2.1 Preserve the existing outer traversal and cancellation sites

Keep the following order and existing operations:

1. `cancel.stage(MergeStage::DuringPostings)?` once at the existing location.
2. For each source reader, keep its existing `cancel.step(1)?`.
3. Visit the existing sorted dictionary fields and entries in their existing order.
4. Resolve the field's declared detail through its admitted source schema. Preserve the existing missing-field error.
5. For each entry, keep its existing `cancel.step(1)?` before opening its cursor.
6. Within each cursor loop, keep `cancel.step(1)?` immediately after a successfully decoded posting and before inspecting its live mapping.
7. Keep the existing `mappings[source_index].get(posting.doc_id as usize)` and `Some(Some(new_doc_id))` test. Nonlive rows are decoded and charged, then omitted from output.

Do not pass a different cancellation adapter to the posting cursor. The current merge contract uses `next_with(&NeverCancel)` and the existing merge cancellation checks around it. Do not move checks to just the live branch, remove dead-posting work, add a per-term early exit, or return early solely because `new_doc_count == 0`.

#### 4.2.2 Build one temporary buffer for one source term

Remove the current destination-map `entry(...).or_insert_with(...)` operation from before the decode loop. Instead, choose the cursor and one local temporary buffer once, by `PostingsDetail`:

| Detail | Cursor construction | Temporary buffer | Append after successful decode and live mapping |
| --- | --- | --- | --- |
| Docs | `reader.doc_ids_for_entry(entry)?` | `Vec<u64>` | Append `*new_doc_id`. Never construct a frequency or occurrence vector. |
| DocsAndFreqs | `reader.postings_for_entry(entry)?.into_doc_freq()` | `Vec<Posting>` | Append `Posting { doc_id: *new_doc_id, freq: posting.freq, occurrences: Vec::new() }`. |
| Positions | `reader.postings_for_entry(entry)?` | `Vec<Posting>` | Append `Posting { doc_id: *new_doc_id, freq: posting.freq, occurrences: posting.occurrences }`; move the occurrences, do not clone or rebuild them. |

The DF branch deliberately follows original plan §7.2's real doc-frequency cursor. The reviewed head uses a full Posting cursor for both DF and Positions; split those branches here. There must be exactly one `into_doc_freq()` conversion in the DF branch. Keep the existing decoder/count/extent/certificate checks reached by that accessor. Do not introduce a marker-sniff shortcut.

Each loop is `while let Some(posting) = cursor.next_with(&NeverCancel)? { ... }`. Exiting this loop successfully means the cursor actually returned terminal `Ok(None)`. A non-cancellation error or terminal tail error propagates through `?` before destination-map insertion. Do not use `take(doc_freq)`, a fixed number of `next` calls, or dictionary cardinality as a substitute for EOF.

After successful EOF, wrap the temporary vector in the matching existing `TermPostingsBuffer` variant. If `collected.doc_count() == 0`, continue to the next source term. This check is the only liveness-dependent skip in the accumulation stage, and it occurs after the entire source traversal.

#### 4.2.3 Merge only nonempty temporary buffers

Only after the nonempty check may the code call `terms.entry(*field_id).or_default().entry(entry.term.clone())`.

- Vacant destination term: move the complete collected `TermPostingsBuffer` into the entry. Do not clone the vector, IDs, frequencies or occurrences.
- Occupied Docs destination plus Docs source: append/move the source ID vector into the destination using `Vec::append`.
- Occupied WithFreqs destination plus WithFreqs source: append/move the source Posting vector using `Vec::append`.
- Any variant mismatch: preserve the current `IndexError::CorruptCommittedState { detail: "conflicting postings detail within one field".to_owned() }` and abort before publication.

Use an explicit `std::collections::btree_map::Entry` match; no new helper trait or generic accumulation framework is needed. Source readers/dictionaries remain immutably borrowed during traversal. Temporary vectors and destination buffers own only output data. Drop the cursor and temporary-borrow scope before mutably borrowing the destination entry, rather than cloning a source owner to satisfy the borrow checker.

Do not sort or deduplicate output posting vectors. The existing physical-ID mapping already assigns new IDs in source-segment/old-document order. Preserve that order and the existing dictionary ordering. The equal admitted schema prevents the same field from choosing different modes across sources.

The retained map now contains only live terms. Keep the existing final `try_reserve_exact(field_terms.len())`: its count now describes live output terms. No new capacity policy or allocation-accounting subsystem is authorized.

#### 4.2.4 Emit only nonempty dictionary fields

Keep the encoder selection and output `doc_freq` rules already specified in the original plan. The existing zero-count check in the output loop may remain as a defensive omission, but it must no longer be the first place empty terms are eliminated.

After encoding a field, push `(field_id, entries)` into `dictionary_fields` only if `!entries.is_empty()`. Compute both booleans after this filtering:

- `has_postings = !dictionary_fields.is_empty()`;
- `has_positional` is true only if an actual emitted term extent belongs to a Positions field, using the existing schema lookup and nonempty-entry check.

Retain `build_merged_segment`'s existing separation: `has_postings` controls Dictionary/Postings emission and the default adaptive-family choice; `has_positional` controls `FEATURE_POSITIONAL` only inside E. Do not change `source_field_lengths`, stored reconstruction, document mapping, manifest publication, source segment identity, or the all-default format algorithm to solve this defect.

### 4.3 Additional M06 regression — three isolated partial-deletion cases

Implement these additional subrows inside the existing planned `perf07e_m06_empty_deleted_and_noop_generations` body. Keep the original M06 reduced d/f/p g1→g4 schedule, all its no-op/all-deleted/empty-generation assertions, and its public capability assertions intact. Append three independent fresh fixtures after it; do not reuse its writer or generation counter. The total library inventory remains exactly 27 `perf07e_` bodies.

#### 4.3.1 Fixed fixture

Loop in the literal order `[PostingsDetail::Positions, PostingsDetail::Docs, PostingsDetail::DocsAndFreqs]`. Each iteration owns a fresh real `MemoryDirectory` and ordinary public `Index`/`IndexWriter`. This is a unit fixture over the actual engine; I01/I02/RF01 remain required real-boundary acceptance and are not replaced.

Use one field only:

```rust
FieldDefinition::new(
    "title",
    FieldType::Text,
    Cardinality::Single,
    FieldOptions::new(true, true, false),
)
.with_analyzer("standard_folded")
.with_postings_detail(detail)
```

No primary timestamp, columnar field, custom analyzer, sort, remap or optional feature is involved. Use the builtin registry and default Index/Segment/Search limits. The canonical title field ID is 0 in this one-field fixture; also assert `reader.schema().field_id("title") == Some(0)`.

Insert in order:

- key `a`, title `Single(Text("alpha alpha beta"))`;
- key `b`, title absent: construct the document with no title insertion.

#### 4.3.2 Fixed generation and visibility schedule

| Subphase | Operation and exact outcome | Snapshot and query oracles |
| --- | --- | --- |
| PD1 | One `commit()` after both inserts: `{ generation:1, documents:2, segments_added:1, no_op:false }`. | One segment, two visible documents. MatchAll CountOnly=2; title alpha CountOnly=1. Save an owned copy of original segment bytes and its identity, and hold `writer.pin()` on this g1 snapshot. |
| PD2 | `delete_keys_for_retention(&[key("a")], "perf07e-partial-delete")` returns reason `"perf07e-partial-delete"` and deleted keys `[a]`; then `commit()` returns `{ generation:2, documents:0, segments_added:0, no_op:false }`. | Still one referenced physical segment with two physical documents, one visible document. MatchAll CountOnly=1; alpha CountOnly=0. Original segment bytes/identity are unchanged. |
| PD3 | One `compact()`: `{ generation:3, documents:1, segments_merged:1, no_op:false }`. | One segment with one physical and one visible document, key b at physical ID0. Apply every exact representation assertion below. MatchAll CountOnly=1; alpha CountOnly=0. |
| PD4 | Repeat `compact()`: `{ generation:3, documents:0, segments_merged:1, no_op:true }`. | CURRENT bytes, generation and output segment bytes/identity equal their PD3 snapshots. No extra generation. |
| PD5 | Fresh `Index::open_existing` against the same directory, schema and registry. | Generation3, one physical/visible b; same exact output bytes, no-term representation, MatchAll CountOnly=1 and alpha CountOnly=0. |
| PD6 | Query the held g1 PIT after PD3–PD5. | Generation1, two visible documents, original segment identity/bytes unchanged; MatchAll CountOnly=2, alpha CountOnly=1. Drop the pin/reader owners and close the writer normally. |

Use `UnifiedRequest::count_only` for both count requests. Each successful response must have the literal total, empty hits, `next_cursor == None`, no aggregation, the specified snapshot generation, and `view_ordinal == snapshot.view_ordinal()`. These extra unit requests are separately labeled M06-PD; do not alter original I01/RF01 fixed request/hit/cursor counters.

Accessors and visibility assertions must use the actual committed snapshots, not a manually assembled replacement segment. Obtain CURRENT bytes using the existing directory/read helper available to the index test module; do not add a production getter. Preserve the borrowed reader while inspecting it rather than opening a different schema or inventing a dictionary cache.

#### 4.3.3 Exact output representation

For the PD3 reader, and again the fresh-reopen PD5 reader, assert:

1. `doc_count() == 1`, `doc_key(0) == key("b")`, `live_docs() == [true]`.
2. The only field retains the selected `postings_detail` and title field ID0.
3. Persisted title norm vector is exactly `[0]`.
4. `stored_doc(0).key == key("b")`; `stored_doc(0).get(0) == FieldValues::Absent`; its stored field map is empty.
5. `dictionary().is_none()`. An empty dictionary object is not an accepted substitute.
6. Exact sorted section-kind list is `[Schema, DocKeys, VersionRefs, LiveDocs, Stored, FieldNorms]`. Dictionary and Postings are both absent.
7. Optional feature list is empty. Exact sorted required feature list is:

| Detail | Required `(id, version)` pairs | Schema descriptor version |
| --- | --- | --- |
| Positions | `[(0x0001,1),(0x0002,1),(0x0007,1),(0x000D,1)]` | 1 |
| Docs | `[(0x0001,1),(0x0002,1),(0x0007,1),(0x000D,1),(0x0011,1)]` | 2 |
| DocsAndFreqs | `[(0x0001,1),(0x0002,1),(0x0007,1),(0x000D,1),(0x0011,1)]` | 2 |

Use the repository feature constants for assertions, with these literal values as the reviewed oracle. All three omit positional `0x0003`, split `0x000E` and adaptive `0x000F`. Obtain the actual Schema section through `parse_container` and read its first little-endian u16. Do not infer the serialized version solely from an in-memory enum.

8. `reader.doc_ids(0, "alpha")` and `reader.doc_ids(0, "beta")` both return `Ok(None)`. For Docs, `reader.postings(0, "alpha")` returns the exact `PostingsCapabilityUnavailable { required: DocsAndFreqs, available: Docs }` even though no dictionary remains. For DF/Positions the same accessor returns `Ok(None)`.
9. The committed manifest and its sole reference declare E iff the detail is reduced; their canonical schema matches the actual segment. Do not assert arbitrary equality of unrelated feature lists across container types.

#### 4.3.4 Byte-for-byte differential producer oracle

After PD3, independently build the specified output document through the ordinary existing builder:

- same one-field schema and builtin registry;
- default limits and default insertion layout;
- exactly `SegmentDocument::new(key("b")).with_revision(1)` with no fields;
- call `add_document`, then `build`.

Assert the complete resulting segment bytes equal PD3's compacted segment bytes for every detail. The revision 1 is fixed by b's first successful insertion; do not derive it from decoded output. No timestamps, sort-remap choices or custom block size exist in this fixture. This is an ordinary-producer/compactor differential check; it is not presented as a newly acquired historical baseline witness. The independent literal section/feature/norm assertions above remain mandatory so two paths cannot share an unnoticed wrong oracle.

If the empty-term defect is still present, demonstrate the counterexample once before repairing it by a focused run of the added PD subrows or completed M06 body. Record the actual failing assertion and exit status. If reconciled newer work already contains this repair and the same assertions, preserve it and reuse qualifying evidence; otherwise run the assertions on the corrected source. Do not revert or reinject broken production solely to manufacture a RED run. Do not require a frozen RED commit if the overall continuation plan does not otherwise require one. After the fix, run the unchanged assertions successfully.


This repair establishes the structural memory invariant that retained term maps contain only live terms. Do not add allocation instrumentation or claim measured peak-memory or timing improvement. Original M01–M03/M06, W01 and all real boundaries still apply.

## 5. Repair R2 — global encoder ordering at every block restart

### 5.1 Separate global ordering from encoding width

In encode_doc_id_postings_block, preserve the existing count/empty/count-versus-N guards, error strings, range guard, checked size arithmetic, one fallible final allocation, and second directory scan.

Inside the first input loop, use this exact ordering:

1. Reject doc_id >= segment_doc_count as Corrupt("document-only postings", "doc id out of range").
2. If previous exists and doc_id <= previous, immediately return NonMonotoneDocId { previous, next: doc_id }. This check applies at every nonfirst ordinal.
3. Determine at_block_start exactly as now: blocked && ordinal % 128 == 0.
4. For ordinal 0 or a block start, the encoded value whose width is measured is doc_id.
5. Otherwise it is doc_id - previous. The independent strict-order guard makes this subtraction safe.
6. Add compact_varint_len(value) using the current checked arithmetic.
7. Assign previous = Some(doc_id).

Pseudocode for the affected logic:

    if doc_id >= segment_doc_count {
        return Err(docs_corrupt("doc id out of range"));
    }
    if let Some(previous) = previous {
        if doc_id <= previous {
            return Err(SegmentError::NonMonotoneDocId {
                previous,
                next: doc_id,
            });
        }
    }
    let at_block_start =
        blocked && (index as u64) % DOCS_BLOCK_DOCS_U64 == 0;
    let encoded_value = match previous {
        None => doc_id,
        Some(_) if at_block_start => doc_id,
        Some(previous) => doc_id - previous,
    };
    // Existing checked width accumulation and previous assignment follow.

Do not sort, deduplicate, clamp, or silently repair the caller's IDs. Do not change the emitted bytes for valid input.

### 5.2 F03 boundary and canonicality additions

Keep perf07e_f03_docs_framing_boundaries and every original healthy size/directory oracle.

#### 5.2.1 Required encoder order subrows

For each boundary ordinal b in [128,256], construct a healthy vector of b+1 IDs [0,1,...,b], with supplied N=b+1. Verify encoding succeeds and decoding yields all IDs and clean terminal EOF. For each subsequent row, start again from that healthy vector:

| Row | Mutation | Exact expected encoder result |
| --- | --- | --- |
| O128-equal | IDs[128]=127 | NonMonotoneDocId { previous:127, next:127 } |
| O128-lower | IDs[128]=126 | NonMonotoneDocId { previous:127, next:126 } |
| O256-equal | IDs[256]=255 | NonMonotoneDocId { previous:255, next:255 } |
| O256-lower | IDs[256]=254 | NonMonotoneDocId { previous:255, next:254 } |

All IDs remain in range and counts remain <=N; an unrelated bound must not mask these failures. Each call must return Err, never bytes. Retain existing short duplicate/decrease/range/empty controls. These four controls distinguish the observed defect from a validator that only checks within blocks.

If the ordering defect is still present, add O128-equal and run this named F03 body once before the production repair, preserving its focused failing result. If a reconciled successor already contains the correct repair, preserve it and run the complete assertions; do not revert or reinject the defect to manufacture a RED result. The expected distinguishing failure is that encode returns Ok instead of the exact structured error. Do not change the expectation to match the old implementation. No full workspace or separate RED infrastructure is required.

#### 5.2.2 Canonical-count and size rows

Keep the original literal size table for counts 1,2,127,128,129,255,256,257.

Add/retain:

- marker 9 count 1: Corrupt("document-only postings", "noncanonical compact posting count");
- marker 9 count 129: the same error, independent of N129 and a short supplied extent;
- marker 10 count 128: Corrupt("document-only postings", "noncanonical blocked posting count");
- empty encoder input: Corrupt("document-only postings", "empty term postings");
- ID==N: Corrupt("document-only postings", "doc id out of range");
- input count>N: Corrupt("document-only postings", "posting count exceeds segment doc count").

For the required bounded checked-size-overflow witness, call the decoder on a raw blocked 32-byte header with count 129, block_count2, block_docs128, flags/reserved 0, stream length u64::MAX, N129, and no appended body. The expected open error is "length overflow". Do not allocate an enormous ID vector or add a production size-fault hook. Encoder output-allocation exact B/B-1 remains the original F08 row; this overflow witness is explicitly a raw-header arithmetic boundary, not a claim of executing an unreachable giant encoder allocation.


## 6. Repair R3 — semantic error precedence and complete F04 controls

### 6.1 Parse in wire order; validate in semantic order

The existing context "document-only postings" is correct. Original-plan §10.3 supplies that common Corrupt context and its encoder empty-input detail. There is no context selection for the agent to make.

The byte layout is also unchanged. It determines when values can be read, not the order of semantic checks on values already stored in locals.

Implement DocIdPostingsDecoder::new with the following closed sequence:

1. Read marker using "document-only marker"; reject any value outside 8/9/10 with the existing invalid-occurrence-marker error.
2. Read version using "document-only version"; reject any value other than 1 with the existing unsupported-payload-version error.
3. Obtain the count:
   - marker 8: implicit count 1;
   - marker 9: read canonical varint with "document-only count", then require 2..=128;
   - marker 10: read flags u16, block_docs u32, block_count u32, reserved u32 in wire order using "document-only header", then read count u64 using "document-only count". Save flags/reserved/block_docs/block_count without validating them yet. Require count>128.
4. Check count against max_postings_per_term. Exact exceeded result is LimitExceeded { limit: 1<<32, requested: actual_count } for default limits.
5. Check count <= supplied segment_doc_count. Do not add a global max_docs guard to this standalone decoder.
6. For marker 10 only, check stored fields in this order:
   - flags==0, otherwise UnknownFlags { context: "document-only postings", flags: u64::from(flags) };
   - reserved==0, otherwise Corrupt detail "reserved field nonzero";
   - block_docs==128, otherwise Corrupt detail "invalid block_docs";
   - u64::from(block_count)==count.div_ceil(128), otherwise Corrupt detail "block count mismatch".
7. Read doc_stream_len, fixed u64 for blocked and canonical varint for compact, using "document-only stream length".
8. Compute header-end, block_count*24, header+stream+directory, usize conversions and slice endpoints with checked arithmetic. Any failed conversion/addition/multiplication returns Corrupt detail "length overflow". Keep arithmetic before slicing.
9. Require the checked declared total and checked directory end to equal the exact supplied bytes length. Otherwise return Corrupt detail "extent length mismatch".
10. Require doc_stream_len>=count. Otherwise return Corrupt detail "doc stream too short".
11. Only then form borrowed stream/directory slices, construct state, and run the existing directory validation without changing its rules.

Truncated primitive reads retain their existing exact contexts/needed/available. If an early wire field is physically unavailable, the primitive read must return Truncated; do not invent a count or skip absent bytes to manufacture a later semantic error. All paired-fault fixtures below contain the complete primitives needed for their intended semantic decision.

Do not fully decode the document stream at open. Late corruption remains late. Do not change the failure latch, cancellation behavior, or add a second decoder/cache.

### 6.2 F04 precedence, actual-stream corruption, and public failure latch

Keep perf07e_f04_docs_corruption_and_terminal_validation. Retain the original single-condition error table. Add these subrows; they do not replace single-condition rows.

#### 6.2.1 Bounded paired-fault headers

Reuse the existing raw_blocked helper. Its32-byte header order remains marker 10/version 1/flags/block_docs/block_count/reserved/count/stream_len. Unless stated otherwise, append no stream or directory: header-only bytes are intentional because the required semantic decision precedes extent validation. N is explicitly supplied.

All Corrupt entries below use context "document-only postings".

| ID | Header/input | Supplied N | Exact first result |
| --- | --- | ---: | --- |
| PF01 | count 128, flags 1, reserved 1, block_docs64, block_count0, stream_len 0 | 128 | Corrupt "noncanonical blocked posting count" |
| PF02 | count=(1<<32)+1, flags 1, reserved 1, block_docs64, block_count0, stream_len 0 | (1<<32)+1 | LimitExceeded { limit:1<<32, requested:(1<<32)+1 } |
| PF03 | count 129, flags 1, reserved 1, block_docs64, block_count0, stream_len 0 | 128 | Corrupt "posting count exceeds segment doc count" |
| PF04 | count 129, flags 1, reserved 1, block_docs64, block_count0, stream_len 0 | 129 | UnknownFlags { context:"document-only postings", flags:1 } |
| PF05 | count 129, flags 0, reserved 1, block_docs64, block_count0, stream_len 0 | 129 | Corrupt "reserved field nonzero" |
| PF06 | count 129, flags 0, reserved 0, block_docs64, block_count0, stream_len 0 | 129 | Corrupt "invalid block_docs" |
| PF07 | count 129, flags 0, reserved 0, block_docs128, block_count1, stream_len=u64::MAX | 129 | Corrupt "block count mismatch" |
| PF08 | Exact raw compact bytes [9,1,2,1], with no body | 2 | Corrupt "extent length mismatch"; declared total 5 versus supplied 4 precedes the minimum-stream check |
| PF09 | count 129, flags/reserved 0, block_docs128, block_count2, stream_len=u64::MAX | 129 | Corrupt "length overflow" |
| PF10 | count 129, flags/reserved 0, block_docs128, block_count2, stream_len 1; append one 0 byte and exactly 48 zero directory bytes, total 81 | 129 | Corrupt "doc stream too short"; extent is exactly correct, so this reaches the minimum-stream check before directory validation |
| PF11 | Exact compact bytes [9,1,1,0], no body | 0 | Corrupt "noncanonical compact posting count", before count>N |

For the retained original single-condition stream-short row, use raw_blocked(129,2,1,&[0],&pristine_directory_48_bytes,0,128,0): trim the actual stream to exactly one byte while retaining exactly 48 directory bytes, for total 81. Do not merely change the healthy header's declared stream length 130->1 while keeping its 130 actual stream bytes; after the precedence repair that different fixture correctly fails earlier with "extent length mismatch". The intended stream-short condition is reached only after declared and supplied extents match.

All three original-plan blocked corruption oracles in section 6.2.2 below are reachable as written. The reviewed implementation's alternate 254/254 mutation is a fixture substitution, not evidence that the prescribed 256/256 oracle is impossible.

Add a marker 9 count=(1<<32)+1 bounded varint header as a second PF11 variant: use existing raw_short(count,0,&[]) with N=count; expected "noncanonical compact posting count", not the fixed-limit error. This is marker canonicality, not an enormous allocation.

Header truncation controls assert all structured fields:

| Bytes | N | Exact Truncated |
| --- | ---: | --- |
| [] | 1 | context "document-only marker", needed 1, available 0 |
| [8] | 1 | context "document-only version", needed 1, available 0 |
| [10,1,0] | 129 | context "document-only header", needed 2, available 1 |
| [9,1] | 2 | context "document-only count", needed 1, available 0 |
| first 16 bytes of a pristine blocked header | 129 | context "document-only count", needed 8, available 0 |
| [9,1,2] | 2 | context "document-only stream length", needed 1, available 0 |
| first 24 bytes of a pristine blocked header with count 129/block_count2 | 129 | context "document-only stream length", needed 8, available 0 |

Do not fabricate a "directory truncated" traversal case by bypassing open validation. A truncated supplied directory is rejected by exact extent admission before a reader is exposed. Preserve the existing internal "document-only directory" primitive context without claiming that an impossible public-constructor path was executed.

#### 6.2.2 Use the original exact blocked stream controls

Start each row from the healthy n129 even-ID fixture: IDs 0,2,...,256, N=258,32-byte header,130-byte document stream,48-byte directory,210 total bytes. Assert these dimensions before mutation.

| ID | Exact mutation of pristine bytes | Expected valid prefix and first error |
| --- | --- | --- |
| C-block-order | Change absolute byte offset 159, the final delta 2 of the first block, to 4; keep directory unchanged | First 127 values 0..252 step 2, then 256; next call: NonMonotoneDocId { previous:256, next:256 } |
| C-block-first | Change second-block absolute 256 at offsets 160..162 from [0x80,0x02] to [0x81,0x02]; keep directory first-ID256 unchanged |128 values 0..254 step 2; next call: Corrupt "block first doc id mismatch" |
| C-block-offset | Replace byte 159's one-byte delta 2 with [0x80,0x01] (delta 128); increase header stream_len 130->131; retain the directory's second relative offset 128; supply N=512 | First 127 values 0..252 step 2, then 380; next call: Corrupt "block doc offset mismatch" at actual relative offset 129 |

The directory moves one byte later in C-block-offset because the actual stream grew; copy its content unchanged. Do not change its second offset to 129. Do not use N=258 for that row, because the valid preceding ID380 would then cause an unrelated range error.

Keep independently useful directory-mutation controls already present. They supplement, not replace, these actual encoded-stream controls.

#### 6.2.3 Test the public facade after every opened-cursor error

Replace the misleading healthy-facade/private-decoder sequence. The failure must occur on a real DocIdPostingsReader, constructed with DocIdPostingsReader::from_docs(DocIdPostingsDecoder::new(...)?). This private constructor already exists; do not expose a new public constructor or mutate fields directly.

Use a private test helper that takes a literal expected accepted prefix and an expected first error. It opens the real decoder/facade, asserts each prefix item, triggers the intended error, and then performs the post-error schedule below. It must not derive the expected prefix by decoding the same fixture first. Route every F04 traversal and terminal row through that helper. Open/header errors cannot test a cursor latch and remain separate.

Minimum explicit error representatives:

| ID | Exact bytes / limits | Prefix | First error |
| --- | --- | --- | --- |
| L-corrupt | [9,1,2,2,0,0], N3, default limits | [0] | NonMonotoneDocId { previous:0, next:0 } |
| L-entry | [9,1,2,2,0,2], N3, default.with_max_decoded_entries(1) | [0] | LimitExceeded { limit:1, requested:2 } |
| L-terminal | [9,1,2,3,0,2,9], N3, default limits | [0,2] | Corrupt("document-only postings","doc stream trailing bytes") on the call after both declared postings |

Run each representative twice on fresh cursors: first-error trigger next(), and first-error trigger advance(old_current+1). For L-terminal the advance target is 3; for the other rows it is 1. The advance call must reach the real body/EOF error, not use a cached target.

After the first error, on the same facade:

1. advance(old_current) returns Corrupt("document-only postings","cursor previously failed"), never the old successful ID.
2. next() returns the same exact latch error.
3. next_with(AlwaysCancelled) returns Cancelled.
4. advance_with(old_current, AlwaysCancelled) returns Cancelled. Since current was cleared by the actual prior error, this must poll rather than return an old item.
5. next_with(NeverCancel) and advance(old_current) both return the exact latch error again.

For traversal rows that fail before any valid ID, use target 0 in the post-error schedule. Retain the original exact error first, then assert the latch; never substitute the latch for the original corruption/limit error.

A test-local cancellation implementation is allowed. It implements the existing Cancellation trait and returns true; it does not replace any core decoder or owner.


## 7. Repair R4 — complete the existing assertion bodies

A passing body remains PARTIAL until all original and amendment subrows exist and execute. Keep the useful existing controls, but correct inaccurate comments and references to nonexistent negative tests.

### 7.1 F02: independent bytes, then encoder comparison

Keep perf07e_f02_literal_docs_and_frequency_bytes and its correct existing inputs.

First decode literal arrays, not encoder-produced variables:

| Row | Literal bytes | Exact values |
| --- | --- | --- |
| Docs singleton | [8,1,1,0] | ID0 then EOF |
| Docs short | [9,1,2,2,0,2] | IDs 0,2 then EOF |
| DocsAndFreqs short | [6,1,2,4,2,2,0,0,2,3,1] | Posting(0,3,[]), Posting(2,1,[]), then EOF |
| Existing adaptive positional singleton | [5,1,1,1,1,5,0,1,0,1,0,0,1] | Posting doc 0/freq 1, occurrence(0,1,0,0,1), then EOF |
| Existing F02 two-occurrence positional input | [5,1,2,1,1,10,0,2,0,1,0,0,5,1,2,0,6,11] | Posting doc 0/freq 2, occurrences(0,1,0,0,5),(1,2,0,6,11), then EOF |

Occurrence tuple order is position, position_length, value_index, start_offset, end_offset. The13-byte singleton positional oracle is already present in segment/tests.rs::a5_u02_literal_wire_fixtures_and_absolute_ids. Preserve that historical test unchanged. The18-byte second oracle follows the unchanged compact framing: six-byte header, one document byte, one frequency byte, ten occurrence bytes.

For each literal, separately encode the corresponding genuine source IDs/Posting values and assert exact equality to the literal. For DF and Positions compare complete Posting values, not only occurrence lengths; preserve the existing doc/frequency-view check as a sibling check. Assert all stated IDs/frequencies and terminal EOF. No synthetic frequency is allowed for Docs.

### 7.2 F05: actual public access, forged entries, and cursor states

Keep perf07e_f05_reader_capabilities_and_cursor_states.

#### 7.2.1 Fixed three-document access fixture

For each of Docs, DocsAndFreqs and Positions, use the real existing build_single_field helper with insertion order:

- a: "alpha alpha beta";
- b: "gamma";
- c: "alpha".

For every mode, doc_ids(t,alpha) yields exactly IDs[0,2] and count 2, followed by EOF; doc_ids(t,absent) is None. Unknown field ID1 yields None for both field/term accessors, preserving the existing lookup behavior.

Docs full access for both alpha and absent returns PostingsCapabilityUnavailable { required: DocsAndFreqs, available: Docs }. The no-document real Docs SegmentBuilder also returns that exact error for postings(t,alpha) while doc_ids is None. Do not match this variant with ".."; assert both detail fields.

DF full traversal is exactly [(doc 0,freq 2,occurrences[]),(doc 2,freq 1,occurrences[])].
Positions full traversal is:

- doc 0/freq 2: occurrences(0,1,0,0,5),(1,1,0,6,11);
- doc 2/freq 1: occurrence(0,1,0,0,5).

Assert complete tuples and clean EOF.

Clone the real alpha DictionaryEntry for each forged-entry row; preserve the owner and dictionary:

| Row | Mutation | Accessors and exact result |
| --- | --- | --- |
| X-range | postings_offset = actual POSTINGS body length; postings_length=1 | Both entry accessors in all modes: Corrupt("postings","posting extent out of range") |
| X-overflow | postings_offset=usize::MAX as u64; postings_length=1 | Both entry accessors in all modes: Corrupt("postings","posting extent overflow") |
| X-count | Only doc_freq 2->3 | Docs doc_ids_for_entry: Corrupt("postings","dictionary doc_freq does not match posting count"); DF/P both entry accessors: same exact error |
| X-Docs-cap | Same Docs entry with doc_freq 3 | postings_for_entry remains the exact Docs capability error: it does not promise to parse a Docs frequency payload |

The X-Docs-cap row makes the distinction explicit: do not alter full-entry Docs capability rejection to manufacture a count error. Wrong-entry/count rejection occurs before B cache binding on the supported full/frequency path; F08 supplies quantitative owner/cache observations. An unmetered F05 reader is not proof of a cache counter.

#### 7.2.2 Required actual forged-adaptive byte 8 control

Use a real all-default Positions Text field t with standard_folded and Layout::Insertion. Add ten documents with keys "00" through "09"; document 8 has text "alpha", all others "beta". Build/open through normal SegmentBuilder/SegmentReader. Assert the owner has ADAPTIVE_POSTINGS and not FIELD_POSTINGS_DETAIL.

Resolve alpha's actual DictionaryEntry. Its doc_freq is 1. Select its exact payload from the real POSTINGS section. Assert its literal bytes:

    [5,1,1,1,1,5,8,1,0,1,0,0,5]

The absolute document-ID8 is at relative payload byte 6. Clone the entry and set only:

    postings_offset = original.postings_offset + 6
    postings_length = 1
    doc_freq = 1

Assert the selected one-byte slice is exactly [8]. Call both postings_for_entry and doc_ids_for_entry with that forged entry. Each must return:

    SegmentError::Corrupt {
        context: "adaptive postings",
        detail: "invalid occurrence marker".to_owned(),
    }

No successful cursor or E capability error is acceptable. This is the exact feature-first regression control. Retain an equality assertion that the actual dictionary entry is unchanged, then open the original entry normally again and prove doc 8/freq 1/full occurrence and doc-ID8 access still work.

Do not alter the container marker, features, owner, or dictionary to make the forged extent. A valid adaptive entry returning Ok is not this control.

#### 7.2.3 Cancellation at all four cursor phases

On the real Docs three-document fixture, use two fresh doc-ID cursors, one for the next schedule and one for the advance schedule:

| Phase | Next schedule | Advance schedule | Expected cancelled result, then NeverCancel result |
| --- | --- | --- | --- |
| Before first | next_with(cancelled) | advance_with(0,cancelled) | Cancelled; then Some(ID0) |
| Middle | next_with(cancelled) | advance_with(2,cancelled) | Cancelled; then Some(ID2) |
| Before terminal EOF | next_with(cancelled) | advance_with(3,cancelled) | Cancelled; then None |
| After terminal EOF | next_with(cancelled) | advance_with(3,cancelled) | Cancelled; then None |

For each phase use a test-local cancellation object that is true for the cancelled call and NeverCancel for the following call. Do not add reset functionality to the production CancellationFlag.

On a third fresh cursor, obtain current ID0. Call advance_with(0, a counted cancellation object that would return true). Assert ID0 is returned and the cancellation call count is 0. This preserves the explicitly approved forward-only cached-current convention.

#### 7.2.4 Real-segment failed-current control

Clone the real Docs fixture's bytes through the integrity-preserving reconstruction helper in section 7.3.2. Its alpha payload is exactly [9,1,2,2,0,2]. Change only its final delta 2 to 0 inside the POSTINGS body and recompute the outer container integrity. Keep dictionary count/extent and schema/features unchanged.

Normal SegmentReader::open must succeed: late document corruption is not an eager-admission error. Open alpha through doc_ids, read ID0, require exact NonMonotoneDocId { previous:0, next:0 }, then apply the section 6.2.3 post-error schedule on that same public cursor. This supplements the standalone facade controls and proves normal entry access reaches the same failure behavior.

### 7.3 F06: checked metadata mutations with fixed oracles

Keep perf07e_f06_segment_detail_metadata_admission. Do not fake SegmentReader, ContainerView, norms, or dictionary admission.

#### 7.3.1 Real control fixture C

Create a private test fixture builder, using the real SegmentBuilder, Layout::Insertion and AnalyzerRegistry::builtin(), for this canonically ordered single-cardinality schema:

| ID/name | Type | Options(indexed,stored,columnar) | Detail / binding |
| --- | --- | --- | --- |
| 0 d | Text | (true,true,false) | Docs / standard_folded |
| 1 f | Text | (true,true,false) | DocsAndFreqs / standard_folded |
| 2 n | U64 | (false,true,false) | default Positions / no lexical binding |
| 3 p | Text | (true,true,false) | Positions / standard_folded |
| 4 u | Text | (false,true,false) | default Positions / no explicit analyzer |

Insert one document key a: d/f/p each Single(Text("alpha")), n Single(U64(7)), u Single(Text("omega")).

Before mutations, assert:

- Normal reader open succeeds; schema detail tags are [0,1,2,2,2].
- Required E1, FIELD_NORMS1 and POSITIONAL1 are present; ADAPTIVE/SPLIT are absent.
- Dictionary fields are exactly 0,1,3, each with one term alpha/doc_freq 1.
- First payload markers are d8, f4, p5.
- Norms for fields 0,1,3 are exactly[1].
- Normal document views for d/f/p each yield ID0 and EOF.
- Preserve the actual required and optional feature lists and all section flags/aux.

Create a separate all-Positions counterpart with the same fields/values but d/f detail Positions. This is a real v1/adaptive control. Also use the real one-field Docs fixture and real empty Docs builder where named below.

#### 7.3.2 One test-only integrity-preserving mutation helper

Copy the real reader/container's doc_count, required features, optional features and section tuples (kind,flags,aux,body bytes). Start every row from an untouched control, never the previous corrupt row. Apply only that row's specified mutation, then use ContainerBuilder::new(ContainerKind::Segment,doc_count), require_feature/optional_feature, and section(kind,flags,aux,body) to rebuild integrity. Do not hardcode a shortened feature list or reset all flags/aux.

The rebuilt bytes must pass parse_container before SegmentReader::open is invoked. That verifies outer integrity was repaired and the intended semantic decoder is being tested. Do not call ensure_supported_features in this preliminary parse, because the E-version 2 row deliberately reaches that check through SegmentReader.

For schema-byte mutations, locate offsets by a test-only walk of the healthy schema-v2 descriptor with ByteReader: version, field count, field ID, u16 name, type/cardinality/options/detail bytes, optional analyzer and normalizer presence plus their u16 ID/u16 version/32-byte fingerprint, reserved u16, primary timestamp flag. Record offsets and assert the expected field IDs/names/detail values. Do not infer offsets from searching for a byte value. This locator handles a known-good fixture only; it is not a replacement production schema decoder.

For dictionary-field mutations, clone dictionary.fields(), change the specified field ID, sort by field ID, and use the existing encode_dictionary on the valid entries. This keeps field-order validation from masking the intended schema lookup. Zero extent is the one deliberately invalid dictionary row: encode_dictionary rejects it early, so patch the already encoded dictionary's length field as specified below instead.

#### 7.3.3 Exact negative segment rows

All rows below expect SegmentReader::open to return the exact stated error after repaired outer integrity.

Abbreviations are expanded here so no expected error is left to the agent:
- SP(detail): SegmentError::Corrupt { context:"schema postings detail", detail:detail.to_owned() }.
- FP(detail): SegmentError::Corrupt { context:"field postings detail", detail:detail.to_owned() }.
- FN: SegmentError::Corrupt { context:"field norms", detail:"section/feature presence mismatch".to_owned() }.

| ID | Starting control and sole semantic mutation | Exact result |
| --- | --- | --- |
| S01 | C: d detail tag 0->3 | SP("unknown detail tag") |
| S02 | C: d options0b011->0b010 (stored remains true) | SP("reduced detail requires indexed text or keyword") |
| S03 | C: d type Text->U64 tag 5; remove only d's present analyzer binding bytes and replace presence with 0; keep reduced detail 0 and usable options | SP("reduced detail requires indexed text or keyword") |
| S04 | C: d/f detail tags 0/1->2; every field is now Positions while descriptor version stays 2 | SP("version 2 requires reduced detail") |
| S05 | C: remove required E1 | FP("schema/feature presence mismatch") |
| S06 | Real all-Positions counterpart: replace required ADAPTIVE1 with required E1, retain descriptor v1 | FP("schema/feature presence mismatch") |
| S07 | C: remove required E1 and add only optional E1 | FP("schema/feature presence mismatch") |
| S08 | C: replace required E1 with E2 | UnsupportedFeature { feature_id:FEATURE_FIELD_POSTINGS_DETAIL, version:2 } |
| S09 | C: add required ADAPTIVE1 while E1 remains | FP("conflicting postings features") |
| S10 | C: add required SPLIT1 while E1 remains | FP("conflicting postings features") |
| S11 | C: move dictionary d field ID0 to 5 and sort dictionary fields | UnknownFieldId { field_id:5 } |
| S12 | C: move dictionary d field ID0 to numeric n ID2 and sort | FP("dictionary field is not indexed text or keyword") |
| S13 | C: move dictionary d field ID0 to nonindexed Text u ID4 and sort | FP("dictionary field is not indexed text or keyword") |
| S14 | C: d/alpha dictionary postings_length 4->0, change no payload bytes | Corrupt { context:"dictionary", detail:"zero doc_freq or posting length".to_owned() } |
| S15 | C: remove FieldNorms section, retain required FIELD_NORMS1 | FN |
| S16 | C: remove required FIELD_NORMS1, retain FieldNorms section | FN |
| S17 | C: remove both FIELD_NORMS1 and its section | FP("reduced-detail segment requires field norms") |
| S18 | C: remove required POSITIONAL1, retain p's actual positional extent | FP("positional feature does not match field detail") |
| S19 | Real one-field Docs/alpha segment: add required POSITIONAL1 although no Positions extent exists | FP("positional feature does not match field detail") |
| S20 | C: remove Dictionary section only | MissingSection { kind:SectionKind::Dictionary as u16 } |
| S21 | C: remove Postings section only | MissingSection { kind:SectionKind::Postings as u16 } |

S03 is intentionally a schema-validity test before norms interpretation. Removing the d analyzer binding is required so the unrelated old "analyzer on non-text field" error does not mask the new reduced-detail invariant. All other fields and bindings remain intact.

For S14, C's first dictionary field is d0 with one alpha entry. The length u64 is at dictionary-body offset 41: header 6 + field header 12 + term length 2 + "alpha"5 + doc_freq 8 + offset 8. Assert that the eight bytes at 41..49 decode to 4 before replacing them with 0. Do not call encode_dictionary with an invalid length and count its encoder error as reader admission.

#### 7.3.4 All three field marker-family rejections

Use a fresh C for each row. Patch only the selected term's first POSTINGS byte, locating its real offset through the dictionary. Leave count/extent/schema/features unchanged and rebuild outer integrity.

| Target | Original marker | Replacement markers, separate rows |
| --- | ---: | --- |
| d Docs | 8 | 4,5,0,1 |
| f DocsAndFreqs | 4 | 8,5,0,1 |
| p Positions | 5 | 8,4,0,1 |

Every one of these 12 rows returns FP("posting marker does not match field detail") at normal reader open. The markers 0/1 rows prove that E does not silently accept historical unsplit families. Do not attempt full traversal to detect these mismatches; admission must reject them before publishing a verified owner.

#### 7.3.5 Legal no-term controls

Use real builders, not manual deletion of populated terms:

1. An empty no-document builder with schema C must admit with descriptor v2, required E1, required FIELD_NORMS1, no Dictionary or Postings section, and no POSITIONAL feature.
2. A one-document absent-only builder with schema C must admit with the same feature/section behavior; d/f/p norm vectors are[0].
3. The unchanged default all-Positions control still has descriptor v1, no E feature, and its historical family decisions. F01's captured default bytes remain the authoritative default-byte fixture.

These controls demonstrate that E follows schema capability even with no terms, and POSITIONAL follows actual extents. Missing-section errors are tested only for one-sided pairs; the legal both-absent state is exercised by actual empty/absent data.


### 7.4 W01: complete values, real norms, and physical omission

Mark W01 PARTIAL until every item in original plan §10.5 exists and has executed. Preserve already useful assertions; replace the three-document subset with the prescribed U corpus rather than presenting it as the whole body.

| Required subrow | Fixed oracle and implementation instruction |
| --- | --- |
| Text Multi U | Six documents a–f, exact original section 9.1 strings/states; lexical norms `[3,2,3,4,0,0]`; alpha IDs `[0,1,3]`, beta `[0,2,3]`, gamma `[1,2,3]`; f/p frequencies `[2,1,2]`, `[1,1,1]`, `[1,2,1]` respectively; every p occurrence tuple from the original literal table. |
| Keyword counterpart | Use original §10.5's exact repeated values, keyword normalizer, Absent/Empty e/f; same memberships/frequencies/norms; separate fixed positional tuples with value gaps 0/100/200/300 and local offsets. Do not reuse Text offsets as Keyword expectations. |
| Five-state boundary | b0–b4: Absent, ExplicitNull, Empty, Single alpha, Multi alpha/beta; n0–4; norms `[0,0,0,1,2]`; alpha `[3,4]`; beta `[4]`; exact stored, Fields and Source results including source omission of Absent only. |
| Physical omission | Inspect actual dictionary extents and Docs framing/stream geometry, together with full EOF traversal. Frequencies and positions must not be encoded in Docs; DF retains real frequency and no occurrence values. A short byte length or marker assertion alone does not close this row. |
| Default compatibility | Retain the existing F01 pre-E frozen schema/segment fixture and compare the original all-default build exactly. Never regenerate the historical expected bytes from E. |
| No documents | New builder using the mixed reduced d/f/p/n U schema, add zero documents, build/open; doc_count 0; schema v2/E/norms remain; d/f/p norm vectors all empty; neither Dictionary nor Postings nor positional/adaptive/split feature; all term doc-id lookups return None. Other sections/features mandated by this actual schema, such as columns, remain. |
| Absent-only | Same U schema, one key `e` with no lexical values and n40, build/open; doc_count 1; schema v2/E/norms remain; d/f/p norm vectors all `[0]`; neither Dictionary nor Postings nor positional/adaptive/split feature. Stored lexical states are Absent; Fields includes each Absent and n40; Source has n40 and omits d/f/p. |

Resolve d/f/p field IDs through `reader.schema().field_id(name)`: CodecSchema uses canonical field ordering; do not assume the construction order assigns p ID2. Read each actual `StoredRecord` through `reader.stored_doc(doc_id)`. Compile `Projection::Fields` with the fixed field list and `Projection::Source` against the contract `Schema` using the public re-export `crate::search::ProjectionPlan::compile`, then call each plan's `project(&record)` and compare complete literal values/order. The `search::projection` module itself is private; no production visibility change, new source type, or projection bypass is authorized.


For Text U, the full additional literal occurrence table is below; retain the original Keyword table separately. Tuples are `(position, position_length, value_index, start_offset, end_offset)`. Documents e/f have no occurrences.

| Key | alpha | beta | gamma |
| --- | --- | --- | --- |
| a | `(0,1,0,0,5)`, `(1,1,0,6,11)` | `(2,1,0,12,16)` | none |
| b | `(0,1,0,0,5)` | none | `(1,1,0,6,11)` |
| c | none | `(0,1,0,0,4)` | `(1,1,0,5,10)`, `(2,1,0,11,16)` |
| d | `(0,1,0,0,5)`, `(102,1,1,6,11)` | `(1,1,0,6,10)` | `(101,1,1,0,5)` |

The existing three-document W01 subset may remain as an extra local subrow if useful, but it cannot stand in for these fixed corpora. Do not add another top-level test to preserve that subset.

### 7.5 F01/F07 and historical witness audit

Keep F01's valid pre-E bytes and all A01–A03 assertions. Audit F07 against the original full manifest-copy table: schema versus outer and embedded features, both directions of required-copy disagreement, references, optional-only E, unknown required version, valid default/reduced manifests, and zero-segment reduced manifest. If a subrow is absent, add it to the existing F07 body with the original literal InvalidManifest/UnsupportedFeature oracle. Do not equate successful manifest serialization with committed actual-segment admission; M05 remains mandatory.

Preserve the B/C/D bodies and expectations. New E modules, imports, observations at the specified E sites, and private helpers may be added without changing those witnesses. Do not change existing counts structs or broaden visibility for a test that the prescribed module placement can already reach.

## 8. Complete the remaining original E work

### 8.1 One semantic assertion inventory

Update the existing `acceptance-inventory.md`; do not create competing checklists with independent PASS labels. Retain historical command results with their original source identity, but distinguish them from present completion.

For every prescribed original or amendment subrow, record:

| Field | Required content |
| --- | --- |
| Stable row ID | Body ID plus a descriptive subrow, such as F04/PF03, F05/forged-adaptive/doc-ids, or M06/PD/Docs/reopen |
| Fixed contract | Literal expected result/error and the original/amendment section supplying it |
| Source assertion | Actual path, body/helper, and distinguishable assertion or table row; a body name alone is insufficient |
| Distinguishing failure | The plausible wrong behavior this assertion rejects |
| Implementation state | NOT STARTED, PARTIAL, or PRESENT; complete means every required row exists |
| Execution | Actual command/result/source identity, or NOT RUN/BLOCKED with a concrete cause |
| Acceptance state | PASS only after the exact path and all required assertions executed successfully |

A table-driven helper may cover several rows only when its case table supplies their literal independent expected values and every case is executed. A comment, an `is_ok`/`is_err` smoke check, or a test that uses a different object from the failing one does not close a semantic row.

### 8.2 Exact named-body and module inventory

The library inventory remains exactly 27 named `perf07e_` bodies. There are exactly three E integration additions. New regression controls in this amendment are subrows inside those bodies, not extra top-level tests. Paths in this table are relative to `crates/quervant-core/`; `same` means the immediately preceding explicit module in that group.

| ID | Exact body | Source module | Current body exists? |
| --- | --- | --- | --- |
| A01 | `perf07e_a01_field_detail_schema_contract` | `src/contract/schema.rs` existing tests | yes |
| A02 | `perf07e_a02_compiled_capability_requirements` | `src/search/plan.rs` E submodule | yes |
| A03 | `perf07e_a03_cursor_detail_fingerprint` | `src/search/unified_cursor.rs` E submodule | yes |
| F01 | `perf07e_f01_schema_versions_and_default_bytes` | `src/segment/perf07e_tests.rs` | yes |
| F02 | `perf07e_f02_literal_docs_and_frequency_bytes` | same | yes |
| F03 | `perf07e_f03_docs_framing_boundaries` | same | yes |
| F04 | `perf07e_f04_docs_corruption_and_terminal_validation` | same | yes |
| F05 | `perf07e_f05_reader_capabilities_and_cursor_states` | same | yes |
| F06 | `perf07e_f06_segment_detail_metadata_admission` | same | yes, incomplete prescribed subrows |
| F07 | `perf07e_f07_manifest_feature_correspondence` | same | yes |
| F08 | `perf07e_f08_detail_limits_certificates_and_owners` | same | no |
| W01 | `perf07e_w01_writer_omission_norms_and_values` | same | yes, incomplete prescribed corpus/oracles |
| Q01 | `perf07e_q01_request_operator_detail_matrix` | new `src/search/perf07e_tests.rs` | no |
| Q02 | `perf07e_q02_boolean_polarity_and_typed_siblings` | same | no |
| Q03 | `perf07e_q03_validation_precedence_before_io` | new `src/index/perf07e_tests.rs` | no |
| Q04 | `perf07e_q04_docs_executor_limits_cancel_and_corruption` | new E submodule in `src/search/execute.rs` | no |
| Q05 | `perf07e_q05_query_mutation_selection` | new `src/search/perf07e_tests.rs` | no |
| Q06 | `perf07e_q06_batch_detail_errors_and_aggregation` | new E submodule in `src/search/batch.rs` | no |
| Q07 | `perf07e_q07_detail_pagination_and_binding` | new `src/search/perf07e_tests.rs` | no |
| Q08 | `perf07e_q08_lexical_api_and_route_preservation` | same | no |
| M01 | `perf07e_m01_compact_detail_and_norms` | new `src/index/perf07e_tests.rs` | no |
| M02 | `perf07e_m02_compact_without_stored_lexical_values` | same | no |
| M03 | `perf07e_m03_compaction_cancel_and_retry` | same | no |
| M04 | `perf07e_m04_existing_index_detail_change_rejected` | same | no |
| M05 | `perf07e_m05_committed_segment_schema_and_feature_mismatch` | same | no |
| M06 | `perf07e_m06_empty_deleted_and_noop_generations` | same | no |
| P01 | `perf07e_p01_patch_reconstruction_preserves_detail` | same | no |
| I01 | `perf07e_i01_real_fs_postings_detail_lifecycle` | `tests/perf06_c2_physical.rs` | no |
| I02 | `perf07e_i02_legacy_mixed_default_capabilities_compact` | `tests/pr07_compatibility.rs` | no |
| RF01 | `perf07e_rf01_real_rustfs_postings_detail_lifecycle` | `tests/pr15g_b_rustfs.rs` | no |


Use the full `perf07e_rf01_real_rustfs_postings_detail_lifecycle` name; the existing inventory's shortened RF01 label is not an executable name. Put Q03 in the index module, Q04 in the executor's E test submodule, and Q06 in the batch module's E test submodule. Those locations expose the existing private seams without new production exports.

### 8.3 Public-query case expansion and independent expectations

Use U, the independent BM25 expression, exact fields, sort, demand validation, and error variants in original sections 9.1 and 10.6–10.8. Q01/Q02 completion is evaluated by the following semantic rows, not an invented aggregate request-count oracle. Report actual command/test counts; do not manufacture a planned total from observed search calls.

**Q01 mandatory finite rows:**

- Main operator matrix: each of Term alpha, Prefix `al`, Glob `a*ha`, Regex `a(lpha)`, and Fuzzy `alphi` (max_edits 1, transpositions false), on each d/f/p, under each Legacy/NoScores/CountOnly demand. These are exactly 45 main cases. Supported membership is b/d/a, total 3; Legacy d rejects; f/p Legacy uses independent exact f64 bits; NoScores/CountOnly has zero score activity.
- Absent term: `Term(field,"absent")`, each d/f/p and each of the three demands. Supported requests return zero, no hits/cursor; d Legacy still rejects.
- Genuinely empty snapshot: create a new public Index with U schema and no documents/commit; use `Index::snapshot()`, assert zero segments, generation None and view ordinal 0. Run Term alpha and Phrase `["alpha","beta"]` on each d/f/p under all three demands. Supported requests return zero, and capability errors remain declaration-based.
- Populated phrase cases: alpha-beta, beta-gamma, alpha-alpha, and single-token alpha on each d/f/p under all three demands. P supports them with the original exact memberships and retained scoring semantics; d/f reject required Positions under every demand. Single-token Phrase is not converted into Term by the test.
- Zero analyzed tokens: otherwise identical real english-analyzed d/f/p schema; use Term `the` and Phrase `["the"]`, each field and each demand. Prove the real compiler's empty analyzed leaf and public capability behavior. Supported empty leaves return no matches; literal `terms:[]` remains the separate earlier-error Q03 row.
- All physical alpha matches deleted: fresh committed U, delete a/b/d through the ordinary writer and commit, retaining c/e/f and the physical source segment. Run Term alpha and Phrase alpha-beta on each field under each demand. Supported requests return zero; positive Docs scoring and reduced Phrase still return their exact capability errors. Do not replace this with a fresh empty index.

Every successful hit-bearing request asserts complete ordered projection, exact total, generation/view, score presence and exact independent score bits where applicable, aggregation absence, and cursor presence/absence appropriate to the fixed K. Canonical CountOnly uses request projection `Projection::Fields(vec![])` and asserts response hits empty, no cursor, exact total and metadata; `UnifiedResponse` has no projection field. Use the same fixed numeric sort and K10 for nonpagination hit-bearing U checks; CountOnly retains the canonical factory shape. Do not introduce an extra terminal-page probe. For the supported P Legacy phrase cases, use the following independent literal inputs. Let `C(tf,dl)` be the original scalar BM25 contribution with df 3, N6, total_length 12; accumulate from `0.0_f64` in the listed term order and compare final `to_bits()`. Do not read production stats or decoded frequency values to construct expected inputs.

| Phrase | Ordered matching keys | Exact contributions per key |
| --- | --- | --- |
| alpha beta | d,a | d: `0.0 + C(2,4) + C(1,4)`; a: `0.0 + C(2,3) + C(1,3)`; alpha then beta |
| beta gamma | c | c: `0.0 + C(1,3) + C(2,3)`; beta then gamma |
| alpha alpha | a | a: `0.0 + C(2,3)` once; a distinct term contributes once even when repeated in the phrase |
| alpha | b,d,a | b: `0.0 + C(1,2)`; d: `0.0 + C(2,4)`; a: `0.0 + C(2,3)` |

These are scalar calculations from literal source data, not a second call to the production scorer. The existing phrase matcher collects distinct constituent term frequencies; do not multiply the alpha-alpha score by two.

**Q02 mandatory finite rows:**

For the first six Unified-query Boolean rows of original section 10.6, execute Legacy, NoScores, and CountOnly with these explicit decisions. NoScores returns the original literal order and no scores; CountOnly returns its length and no hits. Legacy uses the table below. The direct TypedSearcher I64 row remains a typed call, not an invented QueryDemand API.

| Shape | Supported result order | Legacy behavior |
| --- | --- | --- |
| And(f:alpha, Not(d:gamma)) | a | Only f's independent alpha contribution |
| Not(d:alpha) | c,e,f | Existing unified score absence; do not use LexicalSearcher's numeric-zero convention here |
| Or(p:beta, Not(d:alpha)) | d,c,a,e,f | Exact p-beta contribution for d/c/a; positive-leaf convention +0.0 for e/f |
| Not(Not(d:alpha)) | b,d,a | Exact capability rejection for d, required DocsAndFreqs |
| Or(MatchAll, d:absent) | b,d,c,a,e,f | Exact capability rejection for d despite the always-matching sibling |
| And(d:alpha, n inclusive [10,20]) | b,d | Exact capability rejection for d; supported scoreless/count requests return two |

Keep direct TypedSearcher n-range order b/d/c. Use the separate original Keyword fixture k=blue/red/blue for typed In, NotIn, and group count with the exact original value/order oracles; these typed rows retain their existing API shape. Also run lexical k:blue Legacy (exact rejection), NoScores (a/c, complete values, score None), and canonical CountOnly (total 2, empty hits/no cursor). Do not add typed-evaluator production behavior.

Q03's cold-reader tripwire, earlier-error controls, real cursor precedence, and recovery remain exactly original section 10.6. Every cold rejection uses a fresh not-Ready slot and Drop-restored BuildFault::Panic. A warmed cached reader cannot prove that validation preceded first reader admission.

### 8.4 F08: quantitative reader, resource, and cache closure

Keep each row on a fresh real owner where stated, isolate each observation scope, and read counters at actual operation sites. The existing B Counts type and old test witnesses are frozen.

| Attempt | Exact observations required |
| --- | --- |
| Docs document-ID view, first and repeat | 2 ID decodes; 0 frequency calls; positional varints/bytes 0/0; B hits/inserts/admissions all 0; no occurrence Vec allocation |
| DF document-ID view, first and repeat | 2 frequency calls; positional 0/0; B hit/insert/admission 0; existing ordinary `fully_validated_finishes`=1 for each completed ordinary traversal |
| P first document-ID view on admitted owner | 2 frequency calls; positional 20/20; clean finish 1; inserted identity 1; table admission 1 |
| Same-owner P repeat | 2 frequency calls; positional 0/0; B hit 1; no insertion/admission |
| Full P traversal | All 20 positional components still read |
| Fresh P refusal first | positional 20/20; clean finish 1; refusal 1; insert/admission 0 |
| Sticky refused repeat | positional 20/20; clean finish 1; new refusals 0; insert/admission 0 |

Additionally: actual MetadataBudget256MiB + `VerifiedSegmentState::build_cached` + `SegmentReader::from_shared`; owner budget returns to pre-owner 0 only after every reader/shared-state handle is dropped; partial/drop/cancel/error cannot certify P; Docs/DF cannot certify another term/owner. Standalone Docs decoded-entry n passes, n−1 rejects `(limit=n−1,requested=n)` before nth decode. Encoder exact allocation B passes/B−1 rejects. Bounded raw count beyond existing fixed term maximum rejects. DF/P thin wrappers preserve true frequency/occurrence preflights using standalone old cursors so earlier metadata allocations do not mask the intended result.


### 8.5 Q04: exact executor accounting

Setup/compilation/expansion happen before the measured meter; force the genuine generic evaluator eligibility false.

| Path | Mask | Scanned | Work | Candidate peak | Result |
| --- | --- | ---: | ---: | --- | --- |
| Generic NoScores | all six live | 3 | 12 | 9 entries / 384 bytes | IDs 0/1/3 |
| Count visitor | all six live | 3 | 12 | 3 / 48 | count 3 |
| Generic NoScores | doc 1 false | 3 | 11 | 6 / 256 | IDs 0/3 |
| Count visitor | doc 1 false | 3 | 11 | 2 / 32 | count 2 |

Boundary rows: generic 9/384 pass, entry 8 rejects requested 9, bytes 383 rejects 384; count 3/48 pass, each separate one-under refuses; scanned 3 passes, scanned 2 rejects 3 before callback. Every success after output release and every failure has zero outstanding candidate/memory reservations and zero score calls.

Corruption rows: final alpha delta 2→0 produces exact NonMonotone1→1; separate delta 2→5 produces ID6 outside N6; separate trailing byte fails only terminal. Each has recomputed outer integrity, exact codec error, no callback, no incomplete B state, zero balances, and a healthy fresh-owner recovery. Measure actual cancellation count P once (record its value), require 0<P≤256, then schedule each ordinal 1..P with Cancelled/no retained output/balances and healthy recovery. P is an observation by design; it is not an oracle to overwrite. P>256 is an amendment trigger.

### 8.6 Q05–Q08: sibling obligations

| Body | Fixed rows and invariants |
| --- | --- |
| Q05 | Fresh committed U revisions 1. Before success, match limit 2 fails `(2,3)`, d-Phrase and f-Phrase fail typed capability; each preserves generation/view/revision/overlay. Update d:alpha at limit 3 sets n7 only for a/b/d, outcome index 0/matched 3/ascending a,b,d/Upsert/revisions 2/replayedfalse; complete unaffected and lexical originals. Refresh/commit/reopen detail and held-old-snapshot assertions. Second fresh U: real idempotent equivalent batch plus exact replay using original expected generation; replayedtrue without new revision. |
| Q06 | Exactly six ordered public slots specified in original plan; slots 1/3/6 hit b/d/a; slots 2/5 fail locally; slot 4 count 3/sum 50 and no hits/cursor. Complete f32 score bits and Fields payload. Six separate real private `execute_slot` checks: per hit b=`314+4F`, d=`428+4F`, a=`329+4F`; slot 1/3/6 retained and meter delta=`1103+12F`; slot 4=137; failures=0; all success total=`3446+36F`. Drop then explicitly release prescribed retained amount, balance 0. Public responses do not own the meter. |
| Q07 | Exactly three ordinary K1 pages b,d,a; total 3; first two tokens only; single sort I64(10), keyb/d, actual binding, scoreNone, complete generation/view. Reuse first token for demand-only mismatch, detail-only mismatch, new-PIT mismatch, and unchanged same-PIT recovery. CountOnly+cursor is forbidden as a substitute for demand mismatch. |
| Q08 | Direct legacy API positive Docs reject, odd-negative membership with numeric zero, independent DF/P f64 scores, reduced Phrase reject. Separate 24-document keyword-sort fixture: five unified executions (DF/P Legacy, DF/P NoScores, Docs NoScores). DF/P Legacy strict 1/deferred 1/final scoring 2; DF/P NoScores strict 1/score activity 0; Docs generic 1/strict 0/moves 0/score activity 0. Every response k00/k01,total 24, full four-field projection and continuation token at k01 with only Keyword(k01), scoreNone. |

### 8.7 M01–M06/P01: persistence obligations

| Body | Required finite topology and assertions |
| --- | --- |
| M01 | Lifecycle V at g2: two physical segments, three visible docs. Real compact→one output/three docs; all details, actual norms, f/p frequencies, p occurrences remapped by key, complete queries/projection/counts; old PIT still correct; immutable original bytes unchanged. |
| M02 | Two committed indexed-only lexical segments: a values `[alpha alpha,beta]`, n2; b `[alpha beta]`,n1. Compact to two docs; orderb/a; alpha freqa2/b1, beta 1/1; normsa 3/b2; phrase p alpha-beta onlyb; every occurrence tuple by key before/after. No STORED reanalysis. |
| M03 | Three fresh two-segment fixtures, one cancellation at occurrence 1 of each DuringPostings/BeforeEncode/BeforePublish. Exact Cancelled; unchanged CURRENT bytes/gen/visibility/PIT; Drop-reset hook; clear and retry once to correct one-segment output. |
| M04 | Six ordered distinct detail transitions. Public reopen rejects exact SchemaMismatch; original bytes/state unchanged; original-schema recovery. Plus genuine default legacy→reduced rejection, with no old fixture rewrite. |
| M05 | Two digest-valid mismatches: E Docs manifest/reference→E DF segment => exact SchemaMismatch; E DF manifest/reference→non-E default P segment => exact CorruptCommittedState first. Hashes/lengths match replacement bytes; no snapshot; corrected recoveries. |
| M06 | g1 absent a,n1 one segment; first compact noop(g1,docs 0,merged 1). g2 empty-string b,n2 two segments. Delete both→g3 two referenced physical segments/zero visible. Compact→g4,docs 0,merged 2,no_opfalse,zero segments. Repeat noop(g4,docs 0,merged 0). MatchAll totals 1/2/0/0; alpha count 0 throughout; schema 2/E survives including no segments; empty capability rejects; fresh g4 reopen. |
| P01 | Both reduced modes: stored text patch n1→n2 retains exact alpha-alpha-beta/detail through flush/commit/reopen. Indexed-only pending patch n2 succeeds; after flush patch n3 rejects typed UnrecoverableField at text and preserves n2/text/detail/gen/revision atomically. Real reader + contract schema differing only detail yields SourceMismatch/fieldNone before unrecoverable check. |


The M06 row above is the unchanged original schedule. Also execute all three M06-PD additions in section 4.3. Their counts are separate from the fixed I01/RF01 counters. Every M/P body must preserve the original exact error wrappers, immutable-byte checks, and recovery assertions.

### 8.8 I01/I02/RF01: real boundaries and exact lifecycle counts

Shared helper `tests/common/perf07e.rs` is imported only by I01/RF01 with the prescribed `#[path = "common/perf07e.rs"] mod perf07e;`. Do not modify historical common helpers. Required helper responsibilities/names: `schema`, `document`, `walk_docs_alpha`, `verify_view`, `bm25_oracle`, `ViewCase::{G1, EffectiveG2}`, and Counts fields successful_searches/per_hit_checks/cursor_checks/capability_errors/stale_errors.

Fixture V: d/f/p Single Text indexed+stored, standard_folded, Docs/DF/P; n Single I64 stored+columnar. Exact projected order `[d,f,p,n]`. g1 a=`alpha beta`,n10; b=`alpha alpha`,n20; c=`beta gamma`,n30. g2 replacesb=`gamma beta`,n5; deletesa; insertsd=`alpha beta alpha`,n15. g1 commit generation 1/docs 3/segments_added 1/no_opfalse. g2 generation 2/docs 2/segments_added 1/no_opfalse, two segments/five physical docs/three effective. All committed snapshots view 0.

Per view run V1–V9 in order. V1 d-alpha NoScores K1 walk; V2 d-alpha count; V3 d-beta count; V4 f-alpha Legacy K2 numeric; V5 p-alpha Legacy same; V6 p phrase alpha-beta NoScores; V7 Legacy d-alpha typed error; V8 f phrase typed error; V9 d phrase typed error. Full ordered projection/value/variant/score f64 bits/metadata/no-aggregation and actual cursor assertions are mandatory.

| Bundle | Successes | Hit checks | Token checks | Capability errors |
| --- | ---: | ---: | ---: | ---: |
| G1 | 7 | 7 | 1 | 3 |
| EffectiveG2 / compacted | 6 | 4 | 0 | 3 |

The seven phases are frozen; no exploratory requests or terminal-page probe:

| Phase | Operation | Successes / hits / tokens added |
| --- | --- | --- |
| 1 | Create/commit g1, drop creator, fresh reopen, held g1/PIT; full bundle | 7/7/1 |
| 2 | Same-g1 repeat of only full two-page Docs walk, full response equality | 2/2/1 |
| 3 | Real g2 mutations/commit, fresh reopen, full effective bundle | 6/4/0 |
| 4 | Repeat only g2 single Docs page; separate saved-g1-token exact stale error | 1/1/0 |
| 5 | Real compact→g3, publication as below, fresh reopen compacted, bundle | 6/4/0 |
| 6 | Same-compacted repeat of only single Docs page | 1/1/0 |
| 7 | Original held-g1 full bundle again; all seven successful responses equal phase 1 | 7/7/1 |

Each I01/RF01 totals **30 successes / 26 complete hit checks / 3 token checks / 12 capability errors / 1 stale-PIT error**. Assert totals and print actual named summary only after teardown succeeds.

**I01:** real FsDirectory and existing TempDir; a genuinely new FsDirectory/Index for every reopen. Compact g3 returns no_opfalse/docs 3/merged 2/one output. Following local commit noop=true,generation 3,docs 0,segments_added 0. Reopen g3 one segment/three effective. Original immutable manifests/segments unchanged; CURRENT may advance. Drop all owners/PITs/handles; explicit remove task root with propagated error and assert absent.

**RF01:** existing `run(async {...})` owns a 32MiB thread stack/current-thread Tokio runtime; use existing require_env and real S3 store/RemoteIndex. Unique prefix `perf07e/rf01-<pid>-<run_id>`. Distinct absent workspace suffixes initial/g1/g2/compacted; assert absent before opens. Remove initial after dropping creator; retain old workspaces until old owners drop. Real local compact g2→g3, then delete exact absent key `perf07e-rf01-absent-publish`; assert Delete, revisionSome1, replayedfalse. Remote commit is generation 4,no_opfalse,docs 0,segments_added 0. Cold g4 reopen observes one segment/three live and unchanged g2 logical results. Repeat provider pairs must be **1→1, 2→2, 1→1** on their respective owners; no resets, seed data, owner mixing or fake provider. Explicit owner/workspace teardown and absence checks before summary. No mutation-free remote compact publication repair.

**I02:** genuine `pr07_pre_norms_v1` fixture, unchanged `stage_fixture/open_fixture/append_and_reopen` and literal score helpers. Verify frozen object lengths/hashes before mutation. g2 three segments/ten docs (two old normless plus one modern default with norms), all fields normalized Positions/noE. Seven oracle rows per view: title rust NoScores/CountOnly, body rust NoScores/CountOnly, title/body rust Legacy using independent score ordering, body phrase memory-safety NoScores. NoScores title keys n1,n2,d1,d2,d5,d6; body n1,n2,d1,d2,d4,d5,d6,d7; phrase d1. Title/body legacy exact independent f64 bits/order. K100, no cursors, full `[title,body,n]` projected values and metadata. Compact g3 docs 10/merged 3/one output; following noop local commit; fresh reopen g3 plus held-g2 replay. Totals **21 successes / 87 complete hit checks / 0 tokens** across three views. Preserve original immutable fixture objects. Explicit root teardown before summary.


### 8.9 Correctness limits and residual scope

Keep existing B20/C14/D16 as regression coverage. Preserve their source assertions and use the full workspace gates for final regression; a separate standalone archival campaign is not required. Existing remote fault tests remain real-provider regression and do not replace the named new RF01.

This task does not add bounded-block query execution, seek/pruning, schema migration, stored-source reconstruction of omitted postings, a new cache, or a remote mutation-free compaction publication fix. F, G/H, and I retain their roadmap responsibilities. Representation and correctness tests establish omission and semantics; they do not establish a speedup, RSS bound, or allocation-throughput improvement.

## 9. Allowed changes and documentation

### 9.1 Production and test boundaries

The three known production repairs are in `src/index/merge.rs` and `src/segment/docs_postings.rs`. Do not rewrite the already implemented E architecture merely to follow the original creation sequence.

The original plan's section 13.2 remains the complete bounded source map for any contract-required E completion correction. In particular:

- New E test bodies belong only in their specified modules, plus their necessary `cfg(test)` module declarations/imports.
- `search/batch.rs` remains test-only for E; reuse production batch ownership/demand behavior.
- E observations belong at the actual scoped sites already authorized by the original plan. Do not add global counters or alter frozen B observation structs.
- Add only the named E bodies/imports to `tests/perf06_c2_physical.rs`, `tests/pr07_compatibility.rs`, and `tests/pr15g_b_rustfs.rs`; create `tests/common/perf07e.rs`. Leave `tests/common/mod.rs` and historical helper behavior unchanged.
- Preserve existing B/C/D witness statements, old serialized fixtures, and the captured E default fixture pair.

No changes are authorized to AGENTS, the authoring guide, workflows/triggers, manifests/dependency locks/toolchain policy, benchmark source/configuration, objectstore/distributed production, storage/provider/publication implementations, analyzers, `segment/live_docs.rs`, or existing cache ownership. A compiler-identified mechanical default initializer remains limited by original D06; it cannot alter a protected witness. Any necessary change outside the named seams requires a scoped amendment.

### 9.2 Update the existing E records truthfully

Use the existing E artifact directory; add this amendment and a dated repair/completion section to `PERF07E_EXECUTION_REPORT.md`. Keep earlier command results identified as historical partial-source results. Correct the current inventory and annotate superseded statements instead of relabeling old runs as new execution.

Required corrections:

1. Replace the current PASS definition/use with separate implementation, assertion-completeness, execution, and acceptance state from section 8.1.
2. D29: state that the common context was already fixed and semantic order is now implemented as specified. Remove the request for confirmation from the current PR body/report.
3. D13: cite the actual forged adaptive-byte 8 control only after it exists and runs.
4. D14: cite the same public facade's failure/current-clearing/cancellation assertions, not the former healthy facade plus unrelated decoder.
5. F04 reporting: the original stream-mutation boundary oracle is 256/256. The previous 254/254 directory mutation may remain as a separately named useful control, but it cannot replace that required row.
6. D31: record the earlier checkpoint as partial delivery caused by an interrupted work period. Do not present the remaining ordinary implementation as an unresolved design decision or waived acceptance work.
7. Correct `18-command` wording to QA01–QA19, nineteen commands. Use the exact prefixed RF01 name and actual selected target counts.
8. Architecture and roadmap headings must distinguish implemented from locally accepted/reviewed. Until acceptance passes, do not call the whole capability complete. Retain historical D and benchmark outcomes unchanged.

Complete concise E API/compatibility examples in `README.md`, E contract documentation in `docs/ARCHITECTURE.md`, and the E test-harness/capability note in `docs/TESTING.md` before freezing source. Preserve the original scope and fixed wire definitions. The inspected TESTING document contains unrelated historical merge-marker text; do not clean or reinterpret that material as part of E. Append the narrow E note outside those historical blocks. No policy change is authorized.

Update only the current E status subsection, or add one dated completion subsection, in `docs/PERF_OPTIMIZATION_ROADMAP.md`. Record actual local/CI/review status and the deferred performance qualification. Do not rewrite historical evidence or mark the whole PERF-07 series DONE.

The original plan metadata's four trailing-space lines may be normalized as section 0.1 permits. This closes the known `git diff --check BASE_E..TESTED_E` formatting failure without changing the contract.

## 10. Ordered execution, readiness, and verification cost

### 10.1 Execute the remaining delta in this order

| Phase | Required action | Exit condition and automatic next action |
| --- | --- | --- |
| 1 — Reconcile | Fetch/check the existing branch, preserve foreign work and matching fixtures, classify actual bodies/subrows, copy this amendment, resolve D29 as specified | Exact starting source and incomplete inventory recorded; continue without a new permission request |
| 2 — Codec and reader repairs | Add the still-needed F03 distinguishing boundary assertion before repairing its production defect; implement sections 5–7; complete F02–F07 and scoped F08 observations | Each affected named body passes focused execution with all its prescribed subrows; proceed to remaining producer/query/lifecycle work |
| 3 — Compaction and writer values | Implement the still-missing M06 body and additional partial-deletion assertions; if the defect remains, observe its focused failure, then apply section 4. Complete W01 | Correct compaction accumulation and complete writer values/norms/omission controls pass focused tests; no terminal sweep |
| 4 — Query and lifecycle completion | Complete Q01–Q08 and M01–M06/P01 using the existing production implementation and original fixtures; correct only violations of their already fixed contract within the source map | All prescribed public/private siblings, ledger/cap/cancellation/error/recovery rows pass focused execution |
| 5 — Real boundaries and user docs | Implement the shared helper and all three integration bodies; run each complete body individually in its required topology; finish README/architecture/testing notes | I01/I02 pass; RF01 passes when its real service is available, otherwise the isolated infrastructure blocker is recorded; all source assertions exist |
| 6 — Completeness audit and immutable candidate | Audit every subrow, protected witness, fixture, and allowed file; resolve known local defects; commit the complete source/tests/docs inputs, record `TESTED_E` and its tree; evaluate final readiness on that commit | LOCAL_READY is true before local terminal checks. Source-complete but service-blocked remote work follows section 10.3 |
| 7 — Terminal qualification | Run T01–T04 and QA01–QA19 on that immutable candidate; run T05–T07 once the real-service predicate holds | Every required gate has an actual PASS/FAIL/BLOCKED disposition; a source correction returns to focused repair and a new complete candidate, not an immediate repeated campaign |
| 8 — Report and deliver | Correct records, verify docs-only finalization, push the same branch, update/read back PR #140, observe hosted checks within the bound, perform scoped teardown | Deliver accurate local/CI/review status; no merge or F–I work |

Independent test fixtures may be authored before their phase when dependencies already exist, but do not skip a phase's obligations or move full QA ahead of completeness. The initial E production query/lifecycle wiring already exists; use it rather than creating a second implementation. If an exact prescribed test exposes a defect in that wiring, apply the decision matrix before changing production.

Pre-fix failure observations are incremental diagnostics, not new source-freeze/RED protocols. If a reconciled successor already contains the correct repair or a qualifying exact-source reproduction, preserve it. Do not revert or inject defective production merely to manufacture a new failure receipt.

### 10.2 Focused invocation and inventory audit

For a single library body, run:

```bash
cargo +1.98.1 test -p quervant-core --lib perf07e_f03_docs_framing_boundaries -- --nocapture --test-threads=1
```

Substitute only the exact body name from section 8.2. Require exactly one selected/passed body for a normal focused pass. If a substring collision occurs, list the compiled tests and invoke the intended fully qualified name with `--exact`. A zero-test result is a failed selection, not a pass. Use the named integration command in section 11 for I01/I02, and the construction mode of original section 11.4 for the single RF01.

List the final E library inventory with:

```bash
cargo +1.98.1 test -p quervant-core --lib perf07e_ -- --list
```

Compare the exact suffix set with the 27 library rows in section 8.2. List the three integration targets with their E filter and `-- --list`, using `--all-features` for the RustFS target. Verify exactly one E addition in each. The old capture helper must be absent. A list command establishes inventory only; it is not an executed test gate.

Before freezing, inspect all assertion sites for each inventory row. In particular reject these false closures: a healthy object tested instead of the failed one; a comment claiming a mutation that was never applied; expected values computed from production output; unchanged input instead of the real forged extent; metadata failures masked by a checksum; a loop bound adjusted to observed output; missing cleanup hidden by a destructor; or one green subset substituted for an absent body.

### 10.3 Deterministic readiness predicates

Perform a preliminary source audit, commit the complete candidate, then verify the following on the committed identity. This resolves the original plan's audit/commit ordering: there is only one final tested source, and the final readiness record includes its actual commit and tree.

**LOCAL_READY is true only if all are true:**

1. Every original implementation item and every original/amendment assertion subrow is present, including all 27 library and three integration bodies, shared helper, literal fixtures, metadata/negative/recovery/teardown checks. No required row is TODO, PARTIAL, skipped, ignored without its prescribed real-service execution path, or replaced by a green sibling.
2. The R1–R11/E01–E12 traceability audit is complete; protected B/C/D bodies and old/default fixtures remain unchanged; the file map is respected; all known local semantic, setup, compile, and lint defects are resolved.
3. Current-source focused library checks and I01/I02 have passed. RF01 is implemented and compiled; any missing focused RF01 execution is attributable only to a recorded essential service dependency, not unfinished code or a failing real test.
4. The complete candidate is committed as measured `TESTED_E`, its full tree is recorded, and tracked files are clean. No source, test, fixture, manifest, workflow, doctest, executable script, or benchmark input is being edited during qualification.
5. Rust 1.98.1 and 1.85.0 plus required rustfmt/clippy, llvm-tools-preview, cargo-llvm-cov, and the existing script/adapter prerequisites are available. Record versions; do not change checked-in locks/toolchain policy to force readiness.

**REMOTE_READY adds:**

- LOCAL_READY is true.
- The complete named RF01 has passed a focused execution on equivalent current source before the full remote group. If infrastructure first becomes available after local qualification, run RF01 alone first; a real defect sends the candidate back to repair, not directly to T05.
- The service session is the pinned image on the specified loopback endpoint, with real S3 adapter credentials, a task-unique lowercase bucket/prefix, and successful health probe.

The terminal service script is allowed to create/start the service after source/static prerequisites are satisfied **and a successful current-source focused RF01 execution is already recorded**. Establish health inside that session immediately before T05. Health alone does not satisfy REMOTE_READY. If the service first becomes available after local QA, run the complete script in construction mode first, require the named RF01 to pass, then run terminal mode. Do not require the terminal container to exist before running its creation script.

Missing remote source/assertions makes LOCAL_READY false. A genuinely unavailable service with all source/assertions complete may leave LOCAL_READY true and REMOTE_READY false: run the local terminal group once, retain its valid results, and execute only the remaining service work when available. Do not call the whole PR locally accepted until all required local and real-service gates pass.

### 10.4 Invalidation and failure classification

| Event | Required action | Evidence/rerun rule |
| --- | --- | --- |
| Known prescribed row still missing | Continue its implementation and focused checks | Terminal readiness is false regardless of green CI or a BLOCKED label |
| Product/test/fixture/input correction after terminal start | Finish all known corrections, run focused checks, audit and commit a new complete candidate | Original E contract treats all T01–T07 and QA01–QA19 as affected by E source/test changes; run them on the final candidate. Do not rerun the full matrix after every small intermediate fix |
| Identical-source environment or service failure | Record exact failure and use only the bounded retry/setup matrix | Successful unaffected gates remain valid. Execute the blocked command/group after recovery; do not repeat already valid local QA merely because the service was unavailable |
| Required failure reproduces on untouched BASE_E with same command/environment | Classify deterministic pre-existing failure and request the smallest scoped decision | Required gate remains open; no unrelated repair, lockfile edit, or blanket waiver is authorized |
| Pass/fail varies on identical input | Retain both results and investigate as demonstrated nondeterminism | A passing retry does not erase the failure; diagnose/fix or stop the affected gate under the matrix |
| Reports/status only under docs change after qualification, without changing any verification input | Verify exact input equivalence and preserve `TESTED_E` | No source-QA rerun for report wording or missing log archives. Doctests/fixtures/scripts/configuration are inputs even if stored under docs |
| Unknown observed result or contradictory prescribed literal | Stop dependent work and report the exact fixture/input/error and relevant source | Never adjust expected results, counts, resource limits, or the test to fit the implementation |

Every failed required command must be classified as introduced regression, E implementation defect, deterministic pre-existing failure, demonstrated nondeterminism, or environment/harness failure. `Unrelated` and `session limit` are not failure classifications. The final report must retain every unresolved failure and its consequence.

An immediately preceding focused run may satisfy T01/T03/T04 only when it already used the exact terminal argv/configuration, every required assertion was complete at execution, and all relevant source/test/configuration inputs equal `TESTED_E`. A partial-source pass is never promoted retrospectively. No additional run is required solely for a more polished receipt.



## 11. Exact terminal commands and real-service topology

### 11.1 Completed E correctness group

Run T01–T04 only after LOCAL_READY. T05–T07 execute once inside the terminal service session after REMOTE_READY; their table entries specify the same commands, not additional executions. Every command must exit 0 with the prescribed selection and assertions.

| ID | Command | Required selection/result |
| --- | --- | --- |
| T01 | `cargo +1.98.1 test -p quervant-core --lib perf07e_ -- --nocapture --test-threads=1` | 27 selected/passed,0 failed/ignored |
| T02 | `cargo +1.98.1 test -p quervant-core --lib perf07e_ -- --nocapture --test-threads=8` | Identical exact 27; scoped observations isolated |
| T03 | `cargo +1.98.1 test -p quervant-core --test perf06_c2_physical perf07e_i01_real_fs_postings_detail_lifecycle -- --exact --nocapture --test-threads=1` | 1 passed; I01 fixed counters |
| T04 | `cargo +1.98.1 test -p quervant-core --test pr07_compatibility perf07e_i02_legacy_mixed_default_capabilities_compact -- --exact --nocapture --test-threads=1` | 1 passed; I02 fixed counters |
| T05 | `cargo +1.98.1 test -p quervant-core --all-features --test pr15g_b_rustfs -- --ignored --nocapture --test-threads=1` | **6** passed: existing 5 plus exact RF01, explicitly observed |
| T06 | `cargo +1.98.1 test -p quervant-core --all-features --test perf06_b1_rustfs -- --ignored --nocapture --test-threads=1` | **1** passed: `b1_r01_cold_shared_ordinals_and_pit` |
| T07 | `cargo +1.98.1 test -p quervant-core --all-features --test pr13_remote_proxy -- --ignored --nocapture --test-threads=1` | **7** passed: current macro-generated real-service bodies below |

T07 current source bodies are `h06_segment_transient_503_is_retried`, `h07_persistent_503_exhausts_attempts`, `h08_nontransient_403_is_not_retried`, `h09_cancel_during_delayed_get_publishes_nothing`, `h10_cas_applied_response_dropped_reconciles`, `h11_cas_blocked_then_timeout_requires_recovery`, `h12_concurrent_stale_writers_one_winner`. Preserve them, their runtime and fault topology. T07 is not a three/four-test suite inferred from adjacent H labels.


I01 and RF01 each assert **30 successful searches / 26 complete hit checks / 3 token checks / 12 capability errors / 1 stale-PIT rejection**. I02 asserts **21 successful requests / 87 complete hit checks / 0 tokens**. A changed count is not automatically a harmless fixture repair; the schedule is fixed. Do not add exploratory requests to these three bodies.

Each integration prints its `PERF07E_I01_PASS`, `PERF07E_I02_PASS`, or `PERF07E_RF01_PASS` line only after every assertion and explicit teardown succeeds. RF01 also prints its three real provider pairs. The named runner result and asserted summary supply evidence; no second logging-only run is required.

### 11.2 Full local QA group

After LOCAL_READY, execute the following nineteen commands on immutable `TESTED_E`. Each must exit 0. A shell wrapper/pipe/`tail` exit 0 does not substitute for the child's exit status. Run commands directly or use the existing faithful recorder; do not build a new recording framework.

| ID | Command |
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


Also run `git diff --check BASE_E..TESTED_E`, substituting the measured full SHAs, and inspect the complete diff against section 9 and original section 13.2. Preserve the actual B20/C14/D16 bodies in workspace results; report actual full runner totals rather than inventing a total from a broad substring filter.

Read coverage by the `Lines` header: at least 85% across all applicable production workspace code in both feature regimes. No new exclusions, lowered threshold, selectively omitted crate, or unit-only replacement is authorized. Report branches as unmeasured unless they were actually measured. Inspect uncovered changed behavior; an omitted required behavior returns to implementation even above 85%. QA15 compiles benchmarks and makes no timing claim. The accepted D probe lock fix is already present; E does not authorize another lockfile repair.

### 11.3 Pinned service and focused versus terminal selection

Use the complete original section 11.4 script, reproduced in Appendix A, in a single shell so its EXIT trap covers failure. Set `PERF07E_SERVICE_MODE=construction` to select only the complete new RF01 during integration development. Set `PERF07E_SERVICE_MODE=terminal` only after the source/static readiness conditions **and a recorded focused RF01 PASS on equivalent current source**. If that pass is missing because the service was previously unavailable, use construction mode first. The terminal script does not perform this prerequisite for you; it establishes the fresh service health condition before T05–T07.

| Setting | Fixed value or decision |
| --- | --- |
| Runtime | Working Podman preferred; working Docker only if Podman is unavailable/inaccessible |
| Image | `rustfs/rustfs@sha256:1803faef57627e2d9c2e7d89d655d712ddded5389040054987163043fecb6a3c` |
| Port binding | `127.0.0.1:19007:9000`; verify unbound before startup |
| Image command | Preserve default entrypoint and command; append no guessed arguments |
| Health | `/health`, max-time 5 per request, at most 30 probes spaced 1s |
| Region | `us-east-1` |
| Bucket | Lowercase task-unique `quervant-perf07e-<epoch-seconds>-<pid>` |
| Credentials | Existing disposable repository test credentials; do not use production credentials |
| RF01 production path | Actual S3ObjectStore + RemoteIndex, genuinely absent workspaces, real compact→absent-key tombstone→remote publish→cold reopen |
| Repeated-query provider pairs | Exactly `1→1`, `2→2`, `1→1`, each on its own corresponding existing owner |
| Cleanup | Exact captured task container ID, `rm --force --volumes`, inspect confirms absence; test-owned workspaces removed after all owners drop |

Record runtime, actual image/container identity, endpoint, region, bucket, successful probe number, executed target/body results, and cleanup outcome. Do not dump the full environment or credentials. Missing runtime/occupied port/health failure is an infrastructure problem; finish independent work and leave real acceptance open. Never stop a foreign container, seed a supposedly cold workspace, reset provider counters, select a different image/port, substitute a fake adapter, or claim mutation-free remote publication works.

## 12. Preauthorized decisions and exception-handling matrix

Apply this matrix before acting on an obstacle. AUTO-RESOLVE means execute the exact rule and continue. DEFER AND CONTINUE leaves its dependent gate open while independent safe work proceeds. HARD STOP stops the dependent work; halt the entire task only when isolation is not possible. Unforeseen conditions do not authorize an inferred design.

The approval owner for every escalation is the user/plan author. For routine AUTO-RESOLVE rows, the coding agent executes without reconfirmation. Record rule ID, observable trigger, exact source/command, action, result, affected gates, and any remaining decision in the existing `decision-register.md`. A progress report is not an approval checkpoint.

| ID | Observable trigger | Category | Authorized action | Prohibited action | Evidence / affected work / escalation |
| --- | --- | --- | --- | --- | --- |
| C01 | Remote E head equals REVIEWED_E; current main equals BASE_E or differs only in documentation without a policy conflict | AUTO-RESOLVE | Record current identities, resume existing branch, read current policies | Recreate E, merge D again, reset, or rebase just for a newer identity | Source comparison; phase 1; continue |
| C02 | Clean local task branch is behind the admitted remote E branch | AUTO-RESOLVE | Fast-forward only; preserve local work if it is not fast-forwardable | Force-push, discard or overwrite commits | HEAD/remote ancestry; phase 1; non-fast-forward ambiguity invokes C04 |
| C03 | Newer descendant is attributable to this same E task and contains only changes within the fixed contract/source map | AUTO-RESOLVE within that contract | Reconcile new hunks/assertions and existing evidence; preserve correct completed repairs; implement only remaining rows | Treat descendant identity as evidence of correctness, revert a repair to create RED, overwrite newer work | Actual diff/subrow status/source results; affected phases; ambiguity invokes C04 |
| C04 | Unexpected executable changes on main, foreign changes on E, divergent histories, changed protected files, or uncertain ownership | DEFER AND CONTINUE if isolation is proven; otherwise HARD STOP | Record exact differences/impact; continue only independent safe work at an unambiguous source | Assume API/contract equivalence, reset/rebase/transplant code without a source decision | Diff/symbols/dependencies; affected source/readiness; user decides smallest amendment |
| C05 | Checkout contains foreign dirty or untracked content | AUTO-RESOLVE | Use an isolated task worktree at the admitted E source or the existing clean E task worktree; leave foreign files untouched | Clean, reset, stash or delete foreign work | Before/after status; setup; if isolation cannot be established, HARD STOP |
| C06 | Known reviewed defects remain: empty-term retention, restart monotonicity, semantic precedence | AUTO-RESOLVE | Implement only sections 4–6 and their fixed regressions; preserve healthy bytes/behavior | Sort/deduplicate IDs, invent a new accumulator/cache/format, weaken errors | Distinguishing assertions and focused pass; R1–R3 |
| C07 | A fixed original/amendment assertion exposes an E implementation error and the required correction is already fully specified by its algorithm/contract within allowed seams | AUTO-RESOLVE only to that specified correction | Restore the prescribed behavior with the smallest relevant change, add/retain the distinguishing assertion, run focused checks | Invent a route, format, resource contract, ownership model, API, or new fallback; change the oracle | Exact expected/actual and source delta; affected body; an unstated choice invokes C27 |
| C08 | Fixture fails before intended assertion solely due to wrong local API setup/import/type/borrow scope | AUTO-RESOLVE with unchanged oracle | Correct setup against the inspected APIs and fixed fixture; end borrows before moving buffers; rerun affected body | Change expected values/generations/counts, clone source owners to create a new lifetime design, widen production visibility | Compiler/failure diagnostic, setup delta, unchanged expected result; affected focused gate |
| C09 | Corrupt-container row fails checksum or unrelated field ordering/binding first | AUTO-RESOLVE only for a specified mutation | Preserve flags/aux/features, rebuild outer integrity; sort mutated dictionary fields; remove only the analyzer binding specified for S03 | Disable integrity, fake verified metadata, change the targeted error, mutate committed production objects | Valid outer parse plus intended typed error; F04–F06/M05 |
| C10 | D29 claims context/order needs confirmation | AUTO-RESOLVE | Use the already fixed context and section 6 semantic order; correct the register and PR wording | Seek a choice between compliant and existing incorrect behavior; reinterpret wire layout | F04 paired-fault table and current source; D29 closed after execution |
| C11 | Existing body is green but a required assertion/subrow is absent | AUTO-RESOLVE | Mark PARTIAL, add the prescribed row, run focused checks, continue | Mark complete from a name/count/comment, waive it, start another full campaign | Semantic inventory; LOCAL_READY remains false |
| C12 | A broad test filter selects zero or extra bodies | AUTO-RESOLVE | Inspect compiled listing and use the intended fully qualified exact name; preserve true counts | Claim nominal counts or a zero-test pass; rename/drop required bodies | Listing/actual argv; relevant focused or terminal gate |
| C13 | Prescribed original F04 stream mutation has been replaced by the current 254/254 directory case, or stream-short is masked after repair | AUTO-RESOLVE | Keep useful separate controls but add original 256/256 stream mutation; supply exactly 81 bytes for PF10 as specified | Change the original error or its phase, silently retain the wrong fixture as equivalent | Literal mutation and exact first error; F04 |
| C14 | M06 differential bytes differ despite passing literal shape checks, or another fixed literal remains contradicted after exact setup/precedence checks | HARD STOP affected row | Preserve both actual inputs/outputs, identify first differing section/operation and smallest missing decision | Drop equality, normalize unapproved differences, copy actual bytes to expected, alter generation or error | Minimal counterexample and source; M06/affected body; user decides |
| C15 | Required implementation or tests remain unfinished at a reporting/context boundary | AUTO-RESOLVE by continuation | Record precise next subrow and resume all authorized work; use checkpoint commits if needed without claiming acceptance | Rename work quantity as architecture/environment failure, end after a passing intermediate checkpoint, launch full QA for progress | Accurate PARTIAL state and remaining delta; all completion phases |
| C16 | Rust/tool/download dependency unavailable | DEFER AND CONTINUE | Attempt existing supported user-level setup; for transient fetch failure allow one identical-command retry; retain diagnostic and finish independent source work | Change locks/dependencies/toolchain policy, unsafe host reconfiguration, unbounded retries, claim CI substitutes for local QA | Exact attempts/prerequisite; affected gates remain BLOCKED |
| C17 | Podman unavailable/inaccessible; working Docker exists | AUTO-RESOLVE | Use Docker with identical image/default command/endpoint/environment | Change image, port, service behavior, or use a fake provider | Runtime/topology; remote focused/terminal group |
| C18 | Neither runtime works, port 19007 belongs to another process, or fixed health bound expires | DEFER AND CONTINUE | Record owner/probe/diagnostic with read-only checks; finish independent work; retry only after the prerequisite actually changes or an explicit topology amendment | Kill foreign processes, select another port/image, treat health failure as an engine pass | Infrastructure cause; RF01/REMOTE_READY open; user only for unresolved external decision |
| C19 | RF01 code is complete but the only obstacle is unavailable service | DEFER AND CONTINUE | Complete the one valid local terminal group when LOCAL_READY holds; retain its results; run RF01 focused and then remote group when available | Skip RF01, claim whole local acceptance, rerun valid local QA just because service later starts | Source complete versus topology blocked recorded separately |
| C20 | All source/static prerequisites and complete candidate identity are fixed | AUTO-RESOLVE | Run the prescribed terminal local group; for remote work require the recorded current-source focused RF01 PASS, then start terminal service mode and establish health before its commands | Ask routine permission, use an unfinished row to satisfy readiness, run duplicate terminal groups | TESTED_E/tree/readiness and per-command results; continue to delivery |
| C21 | Source/test/fixture/input change needed after terminal checks begin | AUTO-RESOLVE only within fixed design | Finish all known repairs with focused checks, commit one new complete candidate, repeat the affected full E matrix | Relabel old results, edit source during a run, repeat the matrix after each intermediate edit | Invalidation reason and final identity; section 10.4 |
| C22 | Required failure reproduces on untouched BASE_E | DEFER AND CONTINUE | Keep minimal same-command baseline/candidate evidence and propose smallest bounded repair/exception | Silently fix unrelated code, lower coverage, change lockfile, declare gate passed | Proven pre-existing failure; required gate remains open pending user decision |
| C23 | One unchanged-source retry passes after a real test/assertion failure | DEFER AND CONTINUE diagnosis | Keep both results; investigate the demonstrated nondeterminism and apply only a specified correction | Erase failure, label flaky from speculation, accept until-green runs, weaken scheduling assertions | Exact inputs/results; affected gate not accepted until resolved |
| C24 | Only report/status docs changed after qualification and every verification input is identical | AUTO-RESOLVE | Reuse qualified source results, check docs diff/whitespace, report latest CI separately | Another raw-log-only/evidence-only campaign, claim new source qualification, edit hidden doctest/script inputs | Exact input-equivalence check; final docs head H_E |
| C25 | Hosted conclusions are incomplete, a required hosted check fails, or named-log text is unavailable | AUTO-RESOLVE classification | Incomplete required conclusions: CI_PENDING after complete local acceptance. Every required conclusion green: CI_PASS if all local gates pass, even when a named body log is unavailable; disclose that log limitation. A required hosted failure: BLOCKED and classify/remediate under section 10.4. Distinguish source run from docs-only push and deliver the draft with accurate status | Invent green status, ignore red jobs, make a missing named log an extra gate, dispatch duplicates, edit workflows for printable evidence | Run/event/head/job outcomes and actual local qualification; delivery/CI remains accurately stated |
| C26 | Task cleanup fails or a repository maintenance command would touch foreign resources | DEFER AND CONTINUE for independent reporting; HARD STOP destructive cleanup | Preserve exact remaining task IDs/paths, retry only scoped task-owned removal when safe; report cleanup open | Kill/delete foreign resources, broad reset/clean as a shortcut | Cleanup diagnostic and owned resources; affected real-boundary/delivery cleanup remains open |
| C27 | Needed change touches protected architecture/witnesses or any condition is not covered by an exact rule | HARD STOP dependent work | Record file/symbol, input/command, invariant, affected gates, attempted checks, smallest decision; continue only provably independent safe work | Generalize AUTO-RESOLVE, change an oracle, approve own exception, silently omit a row | User/plan author must amend the dependent contract before implementation continues |

When multiple rows apply, obey the most restrictive relevant invariant. No row waives required real storage acceptance, coverage, exact errors, atomicity, default compatibility, or the complete assertion inventory. If escalation is needed, name this plan's exact rule and the source fact that triggered it; do not ask a generic “may I continue?” question.

## 13. Final report, existing-PR update, and cleanup

### 13.1 Source and evidence closeout

After final qualification, preserve `TESTED_E` and its tree as the source identity. A final `H_E` may follow it only for report/status edits under docs that change no verification input. Check:

```bash
git diff --name-only TESTED_E H_E
git diff --name-only TESTED_E H_E -- . ':!docs/**'
git diff --check TESTED_E..H_E
```

Substitute measured full SHAs. The second output must be empty for a docs-only successor; inspect the first list to ensure that docs scripts, fixtures, doctests, or other executable/test inputs did not change. If they did, treat this as an input-changing candidate under C21. Do not claim a filename-prefix check alone proves equivalence.

The report must include:

- Historical BASE_E and reviewed head; actual START_E, final TESTED_E/tree, and delivered H_E.
- R1–R4 finding closure with the actual implementing symbols and distinguishing assertions, including M06-PD, encoder boundary cases, paired-fault precedence, failed-public-cursor state, and real forged-adaptive extent.
- Complete body/subrow inventory and exact selected E names, including all formerly missing Q/M/P/I/RF bodies.
- One result row for every T/QA command with actual input identity, exit/result/counts, relevant topology, and failure classification where applicable. Do not fabricate skipped receipts.
- Actual default/all-features Lines coverage, tool versions, unchanged scope/floor, and branch-measurement status.
- I01/RF01 30/26/3/12/1, I02 21/87/0, RF01 provider pairs, actual runtime/image/endpoint, cold workspaces, and explicit teardown outcomes.
- Applied matrix decisions, historical partial results clearly distinguished, every unresolved gate, and the next concrete dependency if blocked.
- Residual scope boundaries: field detail immutable for an existing index; old binaries reject required E; Docs still uses the existing budget-bounded materialized generic membership path; advance is sequential; remote mutation-free compaction publication is deferred; timing remains PERF-07-I.

Use original terminal disposition names:

| Disposition | Exact condition |
| --- | --- |
| `PERF07_E_LOCAL_ACCEPTANCE_PASS_CI_PASS` | All required local and real-service gates pass on qualified final source; applicable hosted checks are observed green; independent review still pending |
| `PERF07_E_LOCAL_ACCEPTANCE_PASS_CI_PENDING` | Same complete local/real-service acceptance, but hosted conclusions are not all observed complete |
| `PERF07_E_BLOCKED` | Any mandatory implementation/assertion/local gate/real-boundary/required hosted check/cleanup/decision remains unresolved or failed; name it precisely |
| `DELIVERY_STATUS=DELIVERED` | A read-back confirms the intended head is on the branch and PR #140 with its accurate body and draft/open/unmerged state |

Required hosted failure is explicitly reported as failed and blocking; it is not relabeled pending. If a valid source run is green and a report-only push starts another run, identify the two facts separately. No disposition permits the agent to self-approve or merge.

### 13.2 Update PR #140 in place

Push the existing branch without force. Update its description with the concrete need, the field modes, preserved defaults, query rejection, actual lifecycle support, final verification, and any genuine blockers. Preserve draft state. If local acceptance is complete, remove the obsolete “partial, blocked” title suffix; otherwise retain accurate partial/blocked wording. Do not replace the PR, create a separate fix branch/PR, or send a separate review message.

Use this description structure, replacing bracketed fields with actual results before publication:

```text
## Need
Applications that choose membership-only or frequency-only lexical fields need
the stored postings capability to match that choice throughout the index lifecycle.

## Changes
- Explicit Docs / DocsAndFreqs / Positions with unchanged default behavior.
- Reviewed codec ordering and malformed-input precedence repaired.
- Compaction drops empty output terms/fields after complete source validation.
- Complete reader, writer, query, mutation, lifecycle and real-boundary assertions.

## Verification
Qualified source: [full TESTED_E and tree]
E library: [actual serial/parallel result]
Filesystem / legacy / RustFS: [actual counts and topology]
QA01–QA19: [actual result table/reference]
Lines coverage: [default] / [all-features]; branches [measured status]
Hosted: [actual runs/jobs and latest-head status]

## Disposition
[actual disposition]; independent review pending; draft and unmerged.
[Every remaining blocker, or an explicit statement that none remain locally.]
PERF-07-F/G/H/I remain separate; no performance claim is made.
```

Observe ordinary pull_request workflows at most 20 times, approximately 30 seconds apart, stopping early when terminal. No blocking wait exceeds 60 seconds. Record run/event/head or merge-ref identity and job conclusions. Do not suppress required CI, add overlapping triggers, force an exact-head workflow, or rerun valid tests solely because hosted logs omit a named body line.

### 13.3 Teardown

Drop owners and remove test-owned integration directories as asserted by their bodies. The service-session trap removes only its exact captured task container and confirms absence. Remove only disposable task worktrees created for this continuation; keep the implementation checkout. Preserve the foreign untracked PERF-06-B artifact and every unrelated resource.

Check disk usage after work. Below the repository's 60% threshold, report that cleanup was unnecessary. At or above the threshold, inspect and follow the repository's existing maintenance instruction only when it can be applied without destroying foreign state; otherwise report the exact cleanup limitation under C26. Do not invent broad cleanup commands or let cleanup failure erase the qualification report.

## 14. Final acceptance checklist for the coding agent

- [ ] Existing PR/branch resumed; measured identities recorded; foreign work and the exact pre-E fixtures preserved.
- [ ] Compaction fully drains selected source terms before any empty-term omission; only nonempty buffers/fields are retained; DF uses one real doc-frequency conversion; cancellation and publication behavior preserved.
- [ ] M06's original schedule and all three M06-PD fixtures pass, including exact features/sections/norms/bytes, original PIT, no-op and fresh reopen.
- [ ] Encoder order rejects equal/decreasing IDs at both restart boundaries while valid bytes remain unchanged.
- [ ] Decoder checks canonicality/limits/N/flags/geometry/extent/minimum bytes in the fixed order; paired-fault and single-fault rows return their literal errors.
- [ ] Public facade actually fails before cached-current/latch assertions; cancel and backward advance use the same failed cursor.
- [ ] F05 actually forges one byte 8 extent in a verified adaptive owner and both entry accessors return the exact old-family error.
- [ ] F06 completes every specified real-container mutation and all marker-family pairs with recomputed outer integrity and unmasked intended errors.
- [ ] W01 executes Text Multi, Keyword Multi, five-state values, complete occurrences, no-term cases and frozen default-byte assertions.
- [ ] All27 library bodies and three real-boundary bodies exist with every original/amendment subrow; all Q/M/P resource, semantic, recovery, projection, cursor and lifecycle requirements are covered.
- [ ] Readiness became true only after inventory closure and immutable source identification; current focused checks and required real topology actually ran.
- [ ] T01–T07 and QA01–QA19 passed on final source, including both ≥85% Lines gates; old B/C/D witnesses and genuine legacy fixtures remain unchanged.
- [ ] No source-bearing change followed qualification without required requalification; report-only changes are input-equivalent and do not cause an archive-only rerun.
- [ ] Current inventory/decision/report/roadmap/PR wording matches actual implementation, executed assertions, local acceptance, CI, independent review, and delivery state.
- [ ] No unapproved scope, waiver, changed oracle, fabricated receipt, performance claim, or merge occurred; task-owned cleanup and branch/PR read-back completed.

An unchecked mandatory item keeps its affected gate open. Do not mark these boxes from intention or a passing aggregate count. Follow the matrix and continue the next safe authorized action.

## 15. Copyable execution instruction

> Execute this PERF-07-E repair-and-completion amendment on the existing `dev/perf-07-e` branch and draft PR #140. Reconcile and preserve current work, repair the three production defects, complete every original and amendment assertion—including partial existing bodies and all missing bodies—and use focused checks until the complete candidate is ready. Then execute the full prescribed local and real-service matrix, correct the records, push the branch, and update/read back the same draft PR. Continue through all authorized stages without routine reconfirmation. Apply only the explicit decision rules; stop dependent work and report the exact missing decision for any unlisted condition. Do not merge, weaken an oracle, waive a required row, or conduct an evidence-only rerun campaign.

## Appendix A. Exact service-session script

This is the original plan's section 11.4 script, reproduced unchanged. Run it from the qualified repository root in one shell. First export exactly one mode: `PERF07E_SERVICE_MODE=construction` for the complete new RF01's focused development run, or `PERF07E_SERVICE_MODE=terminal` after section 10.3's source/static readiness conditions and a recorded current-source focused RF01 PASS. If that pass does not yet exist, run construction mode first. Terminal mode performs no prerequisite focused run: its health check completes only the remaining service-health condition before T05–T07. Its three test commands are the remote terminal group, not additional executions of that group.

Keep the default image entrypoint and command. The credentials are the repository's disposable local test credentials. The generated bucket name is lowercase and task-unique. Record the actual runtime, image/container identity, successful health probe, command results and exact-container cleanup; never dump arbitrary environment variables. If startup or cleanup fails, use C17/C18/C26 and preserve the nonzero result.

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

## Appendix B. Authoring references and scope of verification

The following primary repository sources were inspected to author this amendment. The pinned links identify the source contract, not a claim that this planning session executed Rust tests.

- [Detailed PR plan authoring guide at the inspected main](https://github.com/yduchesne/quervant/blob/d9982633058e30f7a9e8be0a4432e6fb408f69cf/docs/DETAILED_PR_PLAN_AUTHORING_GUIDE.md).
- [Repository instructions at the inspected main](https://github.com/yduchesne/quervant/blob/d9982633058e30f7a9e8be0a4432e6fb408f69cf/AGENTS.md) and [testing policy](https://github.com/yduchesne/quervant/blob/d9982633058e30f7a9e8be0a4432e6fb408f69cf/docs/TESTING.md).
- [Binding original PERF-07-E plan at REVIEWED_E](https://github.com/yduchesne/quervant/blob/cb0c8ce4837f6938ced87a0fd97753a59e518e69/docs/pr-artifacts/perf-07-e/PERF07E_DETAILED_IMPLEMENTATION_PLAN.md).
- [Reviewed compaction implementation](https://github.com/yduchesne/quervant/blob/cb0c8ce4837f6938ced87a0fd97753a59e518e69/crates/quervant-core/src/index/merge.rs).
- [Reviewed Docs codec](https://github.com/yduchesne/quervant/blob/cb0c8ce4837f6938ced87a0fd97753a59e518e69/crates/quervant-core/src/segment/docs_postings.rs).
- [Reviewed segment implementation and facade](https://github.com/yduchesne/quervant/blob/cb0c8ce4837f6938ced87a0fd97753a59e518e69/crates/quervant-core/src/segment/mod.rs).
- [Reviewed E segment tests](https://github.com/yduchesne/quervant/blob/cb0c8ce4837f6938ced87a0fd97753a59e518e69/crates/quervant-core/src/segment/perf07e_tests.rs).
- [Reviewed E execution report](https://github.com/yduchesne/quervant/blob/cb0c8ce4837f6938ced87a0fd97753a59e518e69/docs/pr-artifacts/perf-07-e/PERF07E_EXECUTION_REPORT.md).
- [Existing PR #140](https://github.com/yduchesne/quervant/pull/140) and [historical partial-source Rust CI run](https://github.com/yduchesne/quervant/actions/runs/46579736022).

Authoring checks consisted of source, specification, repository-policy, branch/PR identity, fixture identity, and consistency review. A Rust toolchain was unavailable in the review environment. No new Rust execution, local acceptance, performance measurement, or merge is claimed by this document. The coding agent must execute the prescribed checks on the completed candidate and report the observed results.
