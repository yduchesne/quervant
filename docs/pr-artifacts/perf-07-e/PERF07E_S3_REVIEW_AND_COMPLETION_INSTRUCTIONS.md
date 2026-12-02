# PERF-07-E: S3 review corrections and continuous completion instructions

| Item | Value |
| --- | --- |
| Repository | `yduchesne/quervant` |
| Existing PR | [#140](https://github.com/yduchesne/quervant/pull/140), branch `dev/perf-07-e` |
| Review date | 2026-12-01 |
| Purpose | Correct the remaining assertion and reporting gaps at checkpoint `578c53a`, then complete every remaining authorized PERF-07-E stage. |
| Current disposition | `PERF07_E_BLOCKED`; implementation and correctness acceptance remain incomplete. |

## 0. Execution contract, authority, and fixed inputs

Read this file and the repository's `AGENTS.md` before editing. This is a narrow continuation of the existing E design, authored against `docs/DETAILED_PR_PLAN_AUTHORING_GUIDE.md`, including its in-progress reconciliation, correctness, continuous-execution, and verification-readiness requirements. It does not replace the original design with a new design.

The following committed specifications remain binding, in this precedence order for their explicitly addressed deltas:

1. This continuation for the exact corrections below.
2. `docs/pr-artifacts/perf-07-e/PERF07E_CHECKPOINT_REVIEW_AND_CONTINUATION.md` for the earlier RV corrections and decisions N01–N15.
3. `docs/pr-artifacts/perf-07-e/PERF07E_REPAIR_AND_COMPLETION_PLAN.md` for the repaired design, all remaining acceptance rows, decisions C01–C27, exact terminal commands, and pinned service script.
4. `docs/pr-artifacts/perf-07-e/PERF07E_DETAILED_IMPLEMENTATION_PLAN.md` for unchanged E contracts, fixtures, algorithms, and original acceptance schedules.

Do not reinterpret historical “current state” tables in older plans as a fresh instruction to redo completed work. Their contracts remain binding; this document supplies the reconciled current state. A contradiction not expressly resolved here requires the decision matrix in section 11, not an invented exception.

### 0.1 Inspected identities

| Identity | Commit | Tree |
| --- | --- | --- |
| `BASE_E`, current main at review | `d9982633058e30f7a9e8be0a4432e6fb408f69cf` | `804de447759adac0350ac763564e8564104cbe96` |
| Previous reviewed checkpoint | `e6541c27766ae9823138755a8e1e11f365edf89f` | `6f92b585c971e632db9226cfdda1855409bf93a9` |
| `S3_HEAD`, reviewed PR head | `578c53ac65c02376ae42f25122b18afeb717d448` | `a9a3d4fa4210ed9484734e0dc811707e5a4f695f` |
| Last executable-source checkpoint before `S3_HEAD` | `88d5dd089d0415244bb983671f875f2003f8bc11` | `4faf051781a6bdf2ac58eed33f4a07b344fb938b` |

The last row is an incremental checkpoint, **not** final `TESTED_E`. Its successor through `S3_HEAD` changes only the roadmap, execution report, and acceptance inventory. At review, PR #140 remained open, draft, and unmerged, with this exact head. Rust CI run [46709123548](https://github.com/yduchesne/quervant/actions/runs/46709123548) completed successfully for this head. That is hosted regression evidence for the incomplete candidate; it does not supply absent E assertions or final acceptance.

The authoring guide blob was `20764e1df2205584b3e2513d4c8f0ca6bab28697`. The repair plan's SHA-256 is `3d087d8b34c9252935e4507e393b7f1cfff0eb4a5e62283fd96ee73581d95045`; the previous continuation's is `97c3af63c93f9af786241e846815ccbd958278b2dc6d735cb083870708f5fd29`. Preserve these historical specifications; copy this new file into the existing E artifact directory.

Re-verify the unchanged frozen fixtures; do not recapture them:

| Path relative to `crates/quervant-core/tests/fixtures/perf07e/` | Bytes | SHA-256 |
| --- | ---: | --- |
| `default-text.segment` | 1006 | `d448d8b2d0aa2729a8bc4f3bc9be587e4ef5c4ee0bf4f2b36b2c492ebf8af234` |
| `default-text.schema` | 80 | `47393ac1d9e4f649e1590a9c5a4eb6cc0e1e58f8b5e0771e3d0a43e85b659e79` |

### 0.2 Continuous execution and bounded autonomy

Execute all remaining prescribed stages without routine reconfirmation. A successful preflight, focused test, checkpoint correction, or completed stage is permission to proceed to the next authorized step. Completing sections 3–6 is **not** the task's stopping point: continue through the fourteen missing library bodies, three integrations, final qualification, documentation, and delivery on the same draft PR.

Stop affected work only for an applicable HARD STOP, a genuinely missing design decision, or an essential external dependency. Record the exact trigger and continue demonstrably independent authorized work. An actual platform interruption is C15: preserve an exact resume checkpoint and the next action. Do not manufacture a work-period boundary, call missing implementation a design blocker, or treat an interim report as acceptance.

Do not start the terminal matrix while required source or assertions are missing. Implement and run focused checks first. Freeze final `TESTED_E` only after the source-level completeness audit and readiness admission in section 9. No repeated complete QA campaign after each small correction; no log-only rerun to repair a historical wording claim.

## 1. Review findings and reconciled status

This review inspected the actual source, previous changes, binding plans, records, PR identity, and hosted run. It did **not** execute Rust locally; the review environment has no Rust toolchain. Existing local pass counts remain attributed to the coding agent's executions. Source completeness, reported execution, and acceptance are separate fields.

| ID | Finding and observable consequence | Required disposition |
| --- | --- | --- |
| E-S3-01 | F08 lacks partial/drop/cancel/error certificate histories, real sibling/independent-owner isolation, and several per-attempt operation/preflight checks. Incorrect certificate publication or omitted frequency work could pass the present body. | P2 acceptance gap; complete section 4 inside the existing F08 body. |
| E-S3-02 | W01 never verifies stored/projection values for the six-document corpora, omits U's numeric values, checks only part of five-state Source, and omits DF empty-occurrence/P frequency and complete Docs-payload checks. Postings could be right while stored values are wrong. | P2 acceptance gap; complete section 5 inside W01. |
| E-S3-03 | M06 discards every CountOnly response field except totals, wildcards capability errors, weakens feature-list comparison, and omits prescribed persisted/reopen/identity checks. | P2 acceptance gap; complete section 6 without changing compaction production code. |
| E-S3-04 | M06 is registered as two tests. Current 14 plus the fourteen genuinely missing bodies would produce 28, violating the fixed 27-body inventory. | Fold both schedules into the one canonical M06 body; preserve all assertions and historical counts. |
| E-S3-05 | Current records contain conflicting inventories, remaining-work lists, R1 status, and docs-command attribution. These can send the next execution down the wrong path or overstate acceptance. | P2 reporting/continuation gap; reconcile section 7 from existing evidence. |
| E-S3-06 | F06's semantic negative families are present, but several literal fixture/outer-parse checks are implicit or applied to the wrong reader. | Narrow explicit-oracle completion in section 3; no new negative family or production defect is alleged. |

### 1.1 Work to preserve

RV1–RV4 are closed by source inspection: the literal paired faults, both public-facade post-error schedules, complete DF values in F02, and the F05 full-accessor/recovery/cancellation/real-latch corrections are present. Do not rewrite them or run an extra archival campaign for them.

F06 now contains all S01–S21 mutations and all twelve marker-family rejections with the correct semantic errors. Preserve those exact inputs and errors. The three earlier production corrections remain intact; the additional decoder observations are `cfg(test)` and thread-local. No new production defect was established in this checkpoint review.

The three M06-PD cases now exercise the real R1 counterexample through the writer, deletion, and compactor. Their absent Dictionary/Postings assertions and complete-byte comparison with an ordinary builder provide meaningful distinguishing evidence. Preserve that result. “R1's distinguishing regression exists and was reported executed” is compatible with “the complete M06 acceptance body remains PARTIAL.” Do not reinject the old compaction defect solely to manufacture another RED run.

### 1.2 Correct inventory

At `S3_HEAD`, there are 14 actual E library tests: A01–A03, F01–F08, W01, and two M06 registrations. After the required consolidation there will be **13 prescribed bodies present and 14 prescribed bodies absent**. The missing set is exactly Q01–Q08, M01–M05, and P01. Final required library count stays **27**. There are also three missing E integration additions: I01, I02, RF01.

A body being present does not mean every subrow is complete. Keep F08, W01, and M06 PARTIAL until the corrected rows have executed successfully. Record F06's narrowly missing explicit checks separately. Historical executions selecting 14 or two M06 bodies must retain those actual historical counts.

## 2. Scope, ownership, and correctness boundaries

For the new review corrections, edit only E test bodies/helpers in:

- `crates/quervant-core/src/segment/perf07e_tests.rs`;
- `crates/quervant-core/src/index/perf07e_tests.rs`;
- the existing E execution report, acceptance inventory, decision register, and narrowly corresponding roadmap/PR wording;
- this new artifact file in `docs/pr-artifacts/perf-07-e/`.

The later remaining work uses the already authorized files/modules in repair-plan section 9.1 and original-plan section 13.2: new E search tests, private E execute/batch test submodules, the index E module, `tests/common/perf07e.rs`, and the named additions to the three existing integration targets. Do not broaden this into changes to historical helper behavior, B/C/D witnesses, fixtures, dependencies, lockfiles, workflows, or unrelated production code. Existing specifically prescribed production algorithms remain authorized; an unforeseen semantic failure requires the matrix before any new production correction.

| Invariant | State/boundary to prove | Consumer or component | Acceptance |
| --- | --- | --- | --- |
| Only an ordinary clean terminal traversal can publish a Positions fact | First posting, all postings without EOF, cancelled then resumed EOF, corruption, successful EOF, warm repeat | Segment owner, doc-ID facade, old postings reader, metadata meter | F08 section 4 |
| A fact belongs to its exact extent and owner | Different field-qualified extents; identical bytes in two live owners; last shared owner release | VerifiedSegmentState and existing cache | F08 sections 4.3–4.4 |
| Representation choice preserves original values and true frequencies | Text/Keyword duplicates, value order, Absent/Null/Empty, DF/P siblings | Writer, stored reader, projection, all detail modes | W01 section 5 |
| Compaction preserves logical identity/visibility and canonical empty output | Delete sole term-bearing doc, real output, no-op, cold reopen, old PIT, zero segments | Writer, compactor, CURRENT, manifest/ref/segment, search | M06 section 6 |
| Every negative mutation targets the intended valid container | Healthy identity, exact offsets, outer integrity, precise reader error | F06 helper and admission | Section 3 |
| Completion is derived from existing assertions and executed gates | Incomplete source, focused pass, frozen final source, docs successor | Records and delivery | Sections 7–12 |

The new corrections use the actual readers, owners, snapshots, and persisted objects. They do not create mock caches, use full-reader behavior as an oracle for the Docs codec, or compute expected stored values from decoded output. Fixed literals, real operation counters, ordinary-producer differential bytes, and original data tables are the designated oracles. New fuzz infrastructure or dependencies are unnecessary for these finite gaps.

## 3. Complete F06's explicit fixture checks

Keep `perf07e_f06_segment_detail_metadata_admission` as one body. Preserve all S01–S21 and marker inputs/errors.

1. Inside **each** no-term loop iteration, immediately after its own reader opens, assert `schema_descriptor_version(&reader) == 2` and literal document count 0 for `empty`, 1 for `absent-only`. The existing v2 assertion after the loop checks the populated outer reader and does not substitute for these two checks.
2. On populated control C, compare the full dictionary projection `(field_id, [(term, doc_freq)])` to `[(0, [("alpha",1)]), (1, [("alpha",1)]), (3, [("alpha",1)])]`. Retain existing payload, norm, and traversal checks.
3. Rewrite only the private `schema_offsets` helper as a checked walk with `crate::segment::format::ByteReader`. Require descriptor version 2, count 5, and these exact ID/name/detail-byte triples: `(0,"d",0)`, `(1,"f",1)`, `(2,"n",2)`, `(3,"p",2)`, `(4,"u",2)`. Record `type_at`, `options_at`, `detail_at`, and analyzer binding span from `position()`. Consume both binding presence bytes; for a present binding consume its u16-length ID, u16-length version, and 32-byte fingerprint. Check the actual control's absent normalizer. Require each reserved u16 zero, primary-timestamp presence byte zero, and exact end. Keep the existing `FieldOffsets` outputs so all mutations continue to target the same fields. Do not use a search for matching byte values or change the production parser.
4. In `open_err_or_reader`, first require `parse_container(&bytes, &limits)` to succeed, then call ordinary `SegmentReader::open`. Do **not** negotiate features in the preliminary check: S08 must reach the reader's normal unsupported-feature path. This distinguishes outer-integrity failure from the intended semantic failure.

Run the focused F06 command in section 9 after these edits. This is a diagnostic/oracle completion, not a reason for an immediate full QA sweep.

## 4. Complete F08 using fixed histories and observations

Keep all subrows inside `perf07e_f08_detail_limits_certificates_and_owners`. Preserve existing successful/refused/limit rows. Add no top-level test and no new cache architecture or global allocator.

### 4.1 Observation vocabulary and reset boundary

Use the existing scoped observers. Reset `perf07b_observation`, `docs_postings::perf07e_observation`, and `postings::decode_observation` **before constructing each measured cursor**, because conversion performs the cache lookup. Read observations before any recovery or unrelated reader changes them.

- `E = (new Docs ID-varint calls, frequency calls)`.
- `B = (position_varints, position_bytes, cache_hits, fully_validated_finishes, inserted_keys, cache_admissions, cache_refusals, cache_evictions)`.
- For document-ID facade traversals, the existing occurrence reserve/clone observation must be `(0,0)`. This observes the existing allocation/materialization sites; do not invent a process-wide allocation metric.

Use a fresh real admitted owner for each independent history, with `MetadataBudget::new(256 * 1024 * 1024)`, `VerifiedSegmentState::build_cached`, and `SegmentReader::from_shared`. `MetadataBudget::new` already returns an `Arc`; do not wrap it in another `Arc`. Assert budget 0 before admission and record admitted baseline `M > 0`. Interrupted histories must leave the charge at M. Release reaches 0 only after every cursor, reader, and retained shared-state handle is dropped.

The existing `frequency_fixture(Positions)` is fixed: physical doc0/key a is `alpha alpha alpha`, physical doc1/key b is `alpha`. Frequencies are 3 and 1; four occurrences contain twenty one-byte positional components. Do not change this fixture to fit observed counts.

### 4.2 Partial/drop/cancellation histories and same-owner recovery

Use a separate fresh healthy admitted Positions owner for each table row. Calls use the public document-ID facade. All calls without an explicit cancellation token use `NeverCancel`.

| Row | Exact history on the original cursor | Exact observations before recovery |
| --- | --- | --- |
| F08/partial-drop | next → ID0; inspect; drop without another next | E `(0,1)`; B `(15,15,0,0,0,0,0,0)`; budget M |
| F08/all-postings-no-eof | next → ID0; next → ID1; inspect; drop without the third next | E `(0,2)`; B `(20,20,0,0,0,0,0,0)`; budget M |
| F08/cancel-resume | next → ID0; next with `AlwaysCancelled` → exact `Cancelled`; inspect; next with `NeverCancel` → ID1; next with `NeverCancel` → None; inspect | Immediately after cancellation E `(0,1)`, B `(15,15,0,0,0,0,0,0)`; after resumed EOF E `(0,2)`, B `(20,20,0,0,0,0,0,0)`; budget M |

Cancellation consumes no posting and permanently disarms that cursor's certification. Resumed successful EOF must **not** restore clean-finish publication eligibility. These are same-cursor transitions; a fresh cursor is used only for the following explicit recovery.

After each history, drop the original cursor, reset all observations, and open a fresh cursor on that **same owner**. Drain exactly IDs `[0,1]` plus terminal None. Require E `(0,2)`, B `(20,20,0,1,1,1,0,0)`, occurrence observations `(0,0)`. This proves ordinary revalidation and publication after a clean traversal. Drop all handles and require budget 0. The next independent history must not inherit this now-warm owner.

### 4.3 Real late-error fixture and retry behavior

Obtain the actual alpha dictionary extent from a healthy `frequency_fixture(Positions)` container. Assert `doc_freq == 2`, `postings_length == 31`, and its **entire** extent equals the independent literal:

```rust
const P_ALPHA: [u8; 31] = [
    7, 1, 2, 4, 2, 2, 20,
    0, 1,
    3, 1,
    0, 1, 0, 0, 5,
    1, 1, 0, 6, 11,
    1, 1, 0, 12, 17,
    0, 1, 0, 0, 5,
];
```

The header is bytes 0..7, doc stream 7..9, frequency stream 9..11, and position stream 11..31. Through `rebuild_preserving`, change only `postings_body[entry.postings_offset as usize + 10]` from 1 to 0. Preserve schema, declared total frequency 4, extents, dictionary, section flags/aux, and feature lists; recompute outer integrity. Preliminary container parse must succeed. Admit the real modified container normally.

After resetting before facade construction:

1. First next is exactly ID0. E `(0,1)`; positional counters 15/15; no finish or cache action.
2. Second next is exactly `SegmentError::ZeroFrequency { doc_id: 1 }`. Accepted prefix is `[0]`. E `(0,2)`; B `(15,15,0,0,0,0,0,0)`; occurrence observation `(0,0)`; budget M.
3. A further ordinary next on this same cursor is exactly `SegmentError::Truncated { context: "doc id delta", needed: 1, available: 0 }`, with counters unchanged. This is the adaptive Positions facade: the consumed document delta and unadvanced successful-document count make successful EOF impossible here. Do not substitute the true-Docs persistent latch or expect `Ok(None)`.
4. Drop the failed cursor. Reset, open another cursor on the **same corrupted owner**, and again require ID0 then exact ZeroFrequency1, with E `(0,2)` and B `(15,15,0,0,0,0,0,0)`. This demonstrates that the failed traversal did not certify its extent. Drop all handles; budget 0.
5. Admit a separate healthy owner from the pristine bytes. Reset and drain IDs `[0,1]` plus EOF. Require E `(0,2)`, B `(20,20,0,1,1,1,0,0)`, occurrence `(0,0)`, and eventual budget 0.

This error history and the cancellation-to-successful-EOF history prove different transitions. Do not redesign the error fixture to force a successful EOF after an error.

### 4.4 Same-owner sibling, identical-bytes independent owner, and last-owner release

Build one fixed real two-document container with the existing `control_schema(ControlDetail::Reduced)`: d0 is Docs, f1 is DF, p3 is Positions; n/u are absent. Key a has Single Text `alpha alpha alpha` in d/f/p; key b has Single Text `alpha` in d/f/p. Use insertion layout and the builtin registry. Retain the exact built bytes.

On admitted owner A, reset before each facade construction. Every row drains literal IDs `[0,1]` plus EOF and has occurrence `(0,0)`:

| Attempt | E | B | Purpose |
| --- | --- | --- | --- |
| A.d/alpha | `(2,0)` | `(0,0,0,0,0,0,0,0)` | Real Docs never certifies Positions |
| A.f/alpha | `(0,2)` | `(0,0,0,1,0,0,0,0)` | DF performs frequency validation; its ordinary finish does not publish a positional fact |
| A.p/alpha first | `(0,2)` | `(20,20,0,1,1,1,0,0)` | Different real field-qualified extent remains cold |
| A.p/alpha repeat | `(0,2)` | `(0,0,1,0,0,0,0,0)` | Establish an actually warm fact |
| B.p/alpha first, while A remains alive | `(0,2)` | `(20,20,0,1,1,1,0,0)` | Independently admitted owner B from **identical container bytes** cannot borrow A's fact |

Use separate 256 MiB budgets for A and B. Their pre-admission balances are 0. A's Docs/DF traversals leave its admitted baseline unchanged. Drop all A handles and assert budget A 0 while B is still alive, then drop B and assert its budget 0. Do not use a changed offset, changed term, fake dictionary entry, or a global cache reset as the independent-owner test.

Strengthen the existing healthy P owner-release row without adding another top-level test. Start this row with fresh `bytes = frequency_fixture(PostingsDetail::Positions)` and a separate new 256 MiB budget at balance0. Do not reuse either mixed-field owner, a warmed fixture, or its budget from the preceding isolation rows:

1. Retain the `Arc<VerifiedSegmentState>` returned by `build_cached(Arc::new(bytes), limits, &budget)`; require `Some`. Create two readers with `SegmentReader::from_shared(Arc::clone(&state))`.
2. Record admitted charge M. Complete the first reader's ordinary doc-ID traversal and drop its cursor. Require the normal first-traversal counters and charge `A > M`, with exactly one table admission.
3. Drop the first reader: charge remains A. Drop the retained state Arc: charge remains A because the second reader remains.
4. Reset and drain through the second reader: exact IDs `[0,1]`, E `(0,2)`, B `(0,0,1,0,0,0,0,0)`. Drop its cursor; charge still A.
5. Drop the second reader; charge is exactly 0. M/A are measured owner charges, not new hardcoded allocation constants.

### 4.5 Complete existing quantitative and limit siblings

- Reset E for the existing same-owner P repeat and require `(0,2)`, alongside its warm B observations. A cache hit removes only the prescribed positional operations, never frequency validation.
- On the existing full P read after warming, reset B/E and retain complete occurrences. Require E `(0,2)` and B `(20,20,0,1,0,0,0,0)`: full mode reads all positions; duplicate fact insertion is not a new insertion/admission.
- On first refused P admission require E `(0,2)` and B `(20,20,0,1,0,0,1,0)`; on sticky repeat require E `(0,2)` and B `(20,20,0,1,0,0,0,0)`. Assert both positional counters, not only varints. Preserve actual budget-refusal setup and release checks.
- For each Docs facade first/repeat, reset/read the existing occurrence observer and require `(0,0)`, alongside E `(2,0)` and all-zero B.
- Standalone Docs payload `[9,1,2,2,0,1]` has N2. At decoded-entry limit2, require IDs0,1,EOF and E `(2,0)`. At limit1, first ID0 succeeds, next is exact `LimitExceeded { limit:1, requested:2 }`, and E stays `(1,0)`: the second ID varint was not decoded. Keep this on the public facade.
- Preserve exact encoder allocation-bound success/failure and bounded per-term maximum rows; do not change their expected limits or encode a huge fixture.
- Replace the DF/P preflight rows' direct `.into_doc_freq()` calls with `DocIdPostingsReader::from_full(PostingsReader::new_adaptive(...).expect(...))`. Keep their standalone payloads and limits so metadata admission cannot mask the intended failure. DF's first frequency3 with entry cap2 must return exact `(limit:2, requested:3)`. P's first frequency3 must return exact `(limit:element_bytes::<Occurrence>(3)-1, requested:element_bytes::<Occurrence>(3))`. Reset before facade construction; both require E `(0,1)`, positional 0/0 and no occurrence reserve/clone. No fabricated Docs frequency is introduced.

## 5. Complete W01's independent values, posting, and physical oracles

Keep `perf07e_w01_writer_omission_norms_and_values` as one body. Preserve the existing independent occurrence tables, exact norms `[3,2,3,4,0,0]`, memberships, and detail loops. Do not regenerate the historical F01 fixtures.

### 5.1 Six-document Text and Keyword stored/projection oracle

In `build_corpus`, supply n from the literal `[30,10,20,10,40,50]` for keys a–f. The d value is 10. Use this same numeric table for both lexical corpora.

The current private `keyword_schema(detail)` has only d/f/p. Make its collected fields a mutable `Vec<FieldDefinition>` and append the same n definition as the Text schema **before** `Schema::new`: `FieldDefinition::new("n", FieldType::I64, Cardinality::Single, FieldOptions::new(false, true, true))`. Preserve all Keyword lexical definitions and detail selection. This explicitly makes both schemas' canonical IDs d0/f1/n2/p3 and enables the shared numeric/projection oracle. Do not insert an undeclared n or assume the old Keyword pID2 survives this fixture change.

Keep d/f/p values as follows; duplicate values and order are mandatory:

| Key / ID | Text d/f/p `FieldValues` | Keyword d/f/p `FieldValues` | n |
| --- | --- | --- | ---: |
| a / 0 | Multi `[Text("alpha alpha beta")]` | Multi `[Keyword("alpha"), Keyword("alpha"), Keyword("beta")]` | 30 |
| b / 1 | Multi `[Text("alpha gamma")]` | Multi `[Keyword("alpha"), Keyword("gamma")]` | 10 |
| c / 2 | Multi `[Text("beta gamma gamma")]` | Multi `[Keyword("beta"), Keyword("gamma"), Keyword("gamma")]` | 20 |
| d / 3 | Multi `[Text("alpha beta"), Text("gamma alpha")]` | Multi `[Keyword("alpha"), Keyword("beta"), Keyword("gamma"), Keyword("alpha")]` | 10 |
| e / 4 | Absent | Absent | 40 |
| f / 5 | Empty | Empty | 50 |

For each actual corpus/detail reader, create the matching contract schema using the same **fixed schema helper and arguments** used by its builder (`unit_schema_with(detail)` or `keyword_schema(detail)`). Compile the public `crate::search::ProjectionPlan` for `Projection::Fields(["d","f","n","p"])` and `Projection::Source`. Do not infer expected values from the decoded stored record or its projection.

Read all six actual StoredRecords. Assert literal key, exact lexical states at field IDs d0/f1/p3, n2 as `Single(I64(n))`, and the entire stored field map. For e, the field map contains only n; for the others it contains exactly d/f/n/p, including f's Empty entries. Compare full ordered Fields results against this table, with Absent entries retained. Compare full ordered Source results: e is exactly `[("n", Single(I64(40)))]`; every other key is exactly the four d/f/n/p tuples with its original states. Cloning a literal expected `FieldValues` is allowed; deriving it from actual output is not.

### 5.2 Five-state and absent-only controls

The existing b0–b4 fixture remains Absent, ExplicitNull, Empty, Single Text alpha, Multi Text alpha/beta, with n0–4. Retain full Fields assertions. Replace the Source length/n-only check with complete ordered vectors:

- b0: exactly `[("n", Single(I64(0)))]`.
- b1–b4: exactly d/f/n/p with that row's lexical state in d/f/p and its literal n value; ExplicitNull and Empty remain distinct and present.

For the no-term absent-only key e, also assert stored key e, d/f/p Absent, stored map containing only n40, Fields exactly `[d:Absent, f:Absent, n:Single(I64(40)), p:Absent]`, and Source exactly `[n:Single(I64(40))]`. Retain its no-dictionary, no-postings, zero-norm, and detail assertions.

### 5.3 DF/P posting fields and complete Docs extents

For each DF Posting, assert `occurrences.is_empty()` in addition to its existing `(doc_id,freq)`. For each P Posting, assert the literal `(doc_id,freq)` as well as every existing occurrence tuple. Both lexical corpora use:

| Term | Exact `(doc_id, freq)` sequence | Complete short Docs payload |
| --- | --- | --- |
| alpha | `[(0,2),(1,1),(3,2)]` | `[9,1,3,3,0,1,2]` |
| beta | `[(0,1),(2,1),(3,1)]` | `[9,1,3,3,0,2,1]` |
| gamma | `[(1,1),(2,2),(3,1)]` | `[9,1,3,3,1,1,1]` |

For **each field actually declared Docs** in each corpus/detail schema, resolve its ID by name, look up every real term extent, and compare all extent bytes with the corresponding literal above. Keep the complete ID traversal and terminal EOF. A marker plus payload length cannot replace the whole literal. Do not call the encoder under test to generate expected payloads. DF/P keep their own representation and capability assertions; do not force a Docs literal onto another detail.

## 6. Complete M06 without changing production compaction

### 6.1 Restore the sole prescribed test body

Retain exactly one `#[test] fn perf07e_m06_empty_deleted_and_noop_generations()` in the index E module. It must first execute the original mixed reduced-schema g1–g4 schedule, then the three independent PD fixtures in Positions, Docs, DocsAndFreqs order. Move the original schedule into a private non-test helper named `assert_reduced_empty_deleted_generations` and call it first. Remove the second test registration/name `perf07e_m06_reduced_empty_deleted_generations`; preserve its assertions.

Do not share writers, generation counters, or directories between the original schedule and PD fixtures. Do not add a new M06 test to preserve the old runner count. After consolidation and before later bodies are added, the E inventory is 13; after all remaining work it is 27.

### 6.2 Assert complete CountOnly responses and exact capability errors

Replace the total-only `count` helper with an assertion helper taking `expected_generation: u64` and `expected_total: u64` explicitly. Use canonical `UnifiedRequest::count_only`. Every call must assert:

- snapshot generation `Some(expected_generation)` and literal snapshot view 0;
- response total equal to the supplied literal;
- empty hits, no next cursor, no aggregation;
- response generation `Some(expected_generation)` and view equal to both 0 and the snapshot view.

Keep existing logical query calls; no extra search is needed to check a discarded response field. Use these exact values:

| Stage | Generation | MatchAll total | alpha total |
| --- | ---: | ---: | ---: |
| Original g1 | 1 | 1 | 0 |
| Original g2 | 2 | 2 | 0 |
| Original g3 | 3 | 0 | 0 |
| Original g4 / fresh g4 reopen | 4 | 0 | 0 |
| Each PD1 | 1 | 2 | 1 |
| Each PD2 | 2 | 1 | 0 |
| Each PD3 / PD5 fresh reopen | 3 | 1 | 0 |
| Each PD6 held g1 PIT | 1 | 2 | 1 |

Original alpha is the existing p-field query; each PD alpha is title. Do not derive expected totals from another search or from `snapshot.document_count()`.

Replace both empty-generation wildcard errors with complete `SearchError::Query(QueryError::InvalidQuery(InvalidQueryReason::UnsupportedPostingsDetail { ... }))` matches:

| Existing request | field | required | available |
| --- | --- | --- | --- |
| Legacy Term(d, alpha) | `"d"` | DocsAndFreqs | Docs |
| NoScores Phrase(f, alpha beta) | `"f"` | Positions | DocsAndFreqs |

No new production error or query shape is authorized.

### 6.3 Exact persisted representation, including one source-backed plan clarification

Refactor the existing representation assertions into one private helper accepting the **actual** `&SegmentReader` from the snapshot guard and the detail. Call it on PD3 and again on the actual freshly reopened PD5 reader. Do not return a separately opened replacement reader as the proof for the reopened snapshot.

Require all repair-plan section 4.3.3 checks on both readers: one physical document; key b at ID0; live flags `[true]`; title field ID0/detail; actual norm `[0]`; stored key b, title Absent, and `stored.fields.is_empty()`; dictionary `None`; absent Dictionary/Postings sections; empty optional features; exact sorted sections `[Schema, DocKeys, VersionRefs, LiveDocs, Stored, FieldNorms]`; actual segment Schema-section descriptor version; absent alpha/beta doc-ID readers; and the detail-specific full-reader behavior. Docs full alpha must return exact `PostingsCapabilityUnavailable { required: DocsAndFreqs, available: Docs }`; DF/P full alpha must return `Ok(None)`.

**Explicit correction to the earlier feature-list specification:** the repair plan's unique feature list omitted the existing raw container's duplicate baseline entry. `ContainerBuilder::new` seeds BASELINE, and both the ordinary builder and compactor add it again. The encoder sorts but does not deduplicate. Preserve this existing format and the historical bytes. The exact **raw segment** oracle is therefore:

| Detail | Exact sorted raw required features, including multiplicity | Segment schema descriptor |
| --- | --- | ---: |
| Positions | `[(0x0001,1),(0x0001,1),(0x0002,1),(0x0007,1),(0x000D,1)]` | 1 |
| Docs | `[(0x0001,1),(0x0001,1),(0x0002,1),(0x0007,1),(0x000D,1),(0x0011,1)]` | 2 |
| DocsAndFreqs | `[(0x0001,1),(0x0001,1),(0x0002,1),(0x0007,1),(0x000D,1),(0x0011,1)]` | 2 |

Compare the actual list directly or sort a copy **without deduplication**. This explicitly supersedes only the unique-raw-list interpretation of repair section 4.3.3. The original unique list remains the correct canonical feature-set/reference oracle. Do not normalize production output, remove the existing baseline duplicate, or update historical fixtures. Do not deduplicate the observation and thereby hide an extra E/norm/stored feature. There must be exactly one E tuple for each reduced mode and none for Positions. This plan clarification is preauthorized; it requires no further user confirmation.

Preserve whole-byte equality between PD3 and the ordinary `SegmentBuilder` result for the same title schema, builtin registry, insertion layout, and exactly `SegmentDocument::new(key("b")).with_revision(1)` with no fields. Also preserve PD3/PD5 byte equality, held-PIT byte equality, and CURRENT preservation. A differential byte comparison supplements the independent literal representation checks.

### 6.4 Read actual persisted manifests through existing APIs

Use existing index test access, without a production getter. A manifest has a **Manifest section containing an embedded schema**, whereas a segment has a separate Schema section. The manifest payload version and embedded schema descriptor version are different fields.

Create a private assertion helper taking directory, expected contract schema, expected generation, expected segment count, and expected descriptor version/reduced flag. Its read sequence is fixed:

```rust
let limits = crate::index::IndexLimits::default();
let pointer = super::support::read_current(directory)
    .expect("read CURRENT")
    .expect("committed CURRENT");
assert_eq!(pointer.generation(), expected_generation);
let bytes = super::support::read_verified(
    directory,
    pointer.manifest_key(),
    quervant_objectstore::ContentDescriptor::new(
        pointer.manifest_length(),
        pointer.manifest_digest(),
    ),
    limits.max_manifest_bytes(),
).expect("verified persisted manifest");
let container = crate::segment::format::parse_container(
    &bytes, limits.segment_limits(),
).expect("manifest container");
let mut payload = crate::segment::format::ByteReader::new(
    container.body(crate::segment::format::SectionKind::Manifest)
        .expect("Manifest section"),
);
assert_eq!(payload.u16("manifest payload version").expect("version"), 2);
let schema_len = usize::try_from(
    payload.u32("manifest schema length").expect("length"),
).expect("usize length");
let schema_bytes = payload.bytes(schema_len, "manifest schema bytes")
    .expect("embedded schema bytes");
let mut descriptor = crate::segment::format::ByteReader::new(schema_bytes);
assert_eq!(
    descriptor.u16("schema descriptor version").expect("schema version"),
    expected_schema_descriptor_version,
);
let embedded_schema = crate::segment::CodecSchema::decode(
    schema_bytes, limits.segment_limits(),
).expect("embedded schema");
let manifest = crate::segment::Manifest::decode(&bytes, limits.segment_limits())
    .expect("persisted manifest");
let expected_schema = super::support::expected_codec_schema(schema, &registry())
    .expect("canonical expected schema");
assert_eq!(manifest.schema, embedded_schema);
assert_eq!(manifest.schema, expected_schema);
assert_eq!(manifest.segments.len(), expected_segment_count);
```

The helper may return the decoded manifest for subsequent assertions. It must additionally compare exact filtered E tuples, preserving version and multiplicity, on both `container.required_features()` and `manifest.required_features`, and on every actual reference: exactly `[(FEATURE_FIELD_POSTINGS_DETAIL,1)]` for a reduced schema, empty for all Positions. While the writer owns the current generation, compare the persisted decoded manifest to `writer.committed_manifest().expect(...)`. At zero-segment g4, explicitly assert the reference list empty.

Apply this helper after original g1/g2/g3/g4 publication and after fresh g4 reopen: embedded descriptor2, E present, payload version2 throughout. At PD3 and PD5: payload version2 in every mode; embedded descriptor1/E absent for Positions, descriptor2/E present for Docs/DF; exactly one reference.

For each PD3/PD5 reference, compare against `snapshot.segments()[0].meta()` using existing accessors: segment ID, object key, content algorithm0 (sha256-v1), descriptor length/digest, time bounds, canonical required/optional features; require the descriptor to match the segment bytes. Compare `manifest.schema` to `guard.reader().schema()` and the canonical expected schema. A ManifestSegmentRef has **no schema field**; do not invent one.

`SegmentMeta` and manifest-reference feature lists deliberately canonicalize duplicate baseline entries. Compare those lists to each other; do not require equality to the complete raw segment list. The raw segment list uses section 6.3's literal multiplicities. Do not equate the manifest container's complete feature list with a segment's list.

At PD6 the current CURRENT points to g3. Prove held g1 through its held snapshot and saved bytes/metadata; do not expect a current-manifest read to describe the old PIT.

### 6.5 Literal visibility, identities, and no-op boundaries

Use `snapshot.segments().iter().map(|s| s.doc_count()).sum::<u64>()` for physical documents and `snapshot.document_count()` for effective documents. They intentionally differ after deletion. Every snapshot below has literal view0; do not introduce refresh calls.

| Original stage | Generation | Segments | Physical docs | Effective docs |
| --- | ---: | ---: | ---: | ---: |
| g1 commit / first no-op compact | 1 | 1 | 1 | 1 |
| g2 commit | 2 | 2 | 2 | 2 |
| g3 after deleting a/b | 3 | 2 | 2 | 0 |
| g4 compact / repeat no-op / reopen | 4 | 0 | 0 | 0 |

| PD stage, independently per detail | Generation | Segments | Physical docs | Effective docs |
| --- | ---: | ---: | ---: | ---: |
| PD1 | 1 | 1 | 2 | 2 |
| PD2 | 2 | 1 | 2 | 1 |
| PD3 / PD4 / PD5 | 3 | 1 | 1 | 1 |
| PD6 held PIT | 1 | 1 | 2 | 2 |

Capture the actual `SegmentMeta` clone and owned bytes at PD1; require equality at PD2 and PD6. Capture the compacted meta/bytes at PD3; require equality at PD4 and PD5. Keep every existing exact operation outcome, adding the currently omitted `no_op:false` field to original g1/g2/g3 commit tuples: `(1,1,1,false)`, `(2,1,1,false)`, `(3,0,0,false)` respectively. Original compact tuples remain `(1,0,1,true)`, `(4,0,2,false)`, `(4,0,0,true)`.

Use the existing `super::support::read_bounded` with `StorageKey::parse(crate::index::CURRENT_KEY)` and `crate::index::CURRENT_MAX_BYTES as u64` for the private CURRENT byte helper. This rejects a short read; the current helper's break-and-truncate behavior does not. Compare actual persisted bytes before/after original g1 no-op, original g4 repeated no-op, and PD4. Do not parse and re-encode CURRENT for the equality oracle.

## 7. Reconcile records from evidence and one current inventory

Update the existing `acceptance-inventory.md`; do not create a competing acceptance ledger. Each row records its fixed contract, actual source assertion/helper/case, distinguishing wrong behavior, implementation state, exact execution input/result or NOT RUN, and acceptance state. A named test and passing count alone do not close all its subrows.

Perform these concrete repairs:

1. Replace conflicting current counts (15/12, 14/13, 14/16, or 14/12) with actual prescribed-name counts. After M06 consolidation and before later additions: 13 present, 14 absent. Final:27. Current PARTIAL states follow actual assertions, not merely body existence.
2. Retain historical 14/14, two-M06, 1297-library, and workspace146-binary results with their original source/argv. They are incremental results. Do not relabel them as executions of the consolidated or final candidate.
3. Remove or clearly label superseded the stale current-action paragraphs saying M06-PD is absent immediately after R1 PASS, or requiring already implemented bodies as wholly absent. State the distinction between R1's reported distinguishing regression and incomplete broader M06 qualification.
4. Reconcile the execution report's docs/fmt attribution: the claim of a docs run on `0aa94cd` with a nonexistent section reference conflicts with the statement that docs was not rerun. Use an existing attributable receipt/raw result if one exists. Otherwise label the claim historical or unverified. Do not invent a command or rerun only to rescue prose. The mandatory final QA commands will execute at their normal boundary.
5. Keep D29 closed. Retain earlier source/patch/fixture evidence unchanged. Record section 6.3's raw-feature clarification explicitly as a source-reviewed plan correction, not an agent-selected oracle change.
6. Maintain one authoritative current remaining-work table. The execution report, roadmap and PR body must reference it or agree with it; older checkpoint lists must be labeled historical. Correct T01 readiness wording, which still references an earlier 11-body checkpoint.
7. Keep `LOCAL_READY=false`, `REMOTE_READY=false`, and `PERF07_E_BLOCKED` until the actual prerequisites change. Hosted green may be reported accurately but cannot change those predicates.

## 8. Continue all remaining original work immediately

After the bounded corrections and their focused checks, proceed through this fixed order. The original and repair specifications supply the exact fixtures and detailed steps; they are mandatory implementation inputs, not optional suggestions. Do not redesign them from these summaries.

### 8.1 Fourteen missing library bodies

Paths below are relative to `crates/quervant-core/`. Every row must be implemented with all original subrows and the repair amendment's clarifications, then run with its focused exact name before final qualification.

| Order / ID | Exact body and location | Binding design and non-negotiable closure |
| --- | --- | --- |
| Q01 | `perf07e_q01_request_operator_detail_matrix`, `src/search/perf07e_tests.rs` | Original 9.1/10.6, repair8.3: 45 main operator/detail/demand cases plus absent, genuinely empty, four phrases, zero analyzed tokens, and real all-alpha-deleted cases. Complete independent values, scores, demand, metadata, and exact errors. |
| Q02 | `perf07e_q02_boolean_polarity_and_typed_siblings`, same | Repair8.3's six Boolean rows under all three demands; odd/even negative polarity and always-matching sibling do not waive declared capability checks. Retain direct TypedSearcher numeric/Keyword/group rows and lexical Keyword siblings. |
| Q03 | `perf07e_q03_validation_precedence_before_io`, `src/index/perf07e_tests.rs` | Original10.6: fresh cold not-Ready slots, Drop-restored BuildFault::Panic, exact earlier errors/cursor precedence and healthy recoveries. A warm slot is not the I/O tripwire. |
| Q04 | `perf07e_q04_docs_executor_limits_cancel_and_corruption`, private E tests in `src/search/execute.rs` | Original10.7 + repair8.5: generic all-live scanned3/work12/peak9 entries and384 bytes; count scanned3/work12/peak3 and48. Masked rows work11/peaks6 and256 or2 and32. Exact one-under caps, real three corruption variants, no callback, zero balances, and every actual cancellation ordinal1..P with 0<P<=256. |
| Q05 | `perf07e_q05_query_mutation_selection`, `src/search/perf07e_tests.rs` | Original10.8 + repair8.6: limit2 and reduced-phrase atomic failures; exact a/b/d update at limit3, n7/revision2, unchanged originals/unaffected docs, refresh/commit/reopen/old PIT; independent real idempotency replay. |
| Q06 | `perf07e_q06_batch_detail_errors_and_aggregation`, private E tests in `src/search/batch.rs` | Exactly six public slots and six real private execute_slot checks; full f32 bits/fields, local errors, CountOnly count3/sum50; retained amounts1103+12F for hit slots,137 for count, total3446+36F, exact release to zero. |
| Q07 | `perf07e_q07_detail_pagination_and_binding`, `src/search/perf07e_tests.rs` | Exactly three K1 pages b/d/a, total3, first two tokens only; literal sort tuple and binding; reuse first token for demand/detail/new-PIT mismatches and same-PIT recovery. CountOnly+cursor cannot substitute for a demand-mismatch row. |
| Q08 | `perf07e_q08_lexical_api_and_route_preservation`, same | Direct legacy API and negative-only score convention; independent DF/P scores; reduced phrases; separate24-doc route fixture, five exact unified executions, k00/k01 outputs and token, strict/deferred/scoring/generic observations from repair8.6. |
| M01 | `perf07e_m01_compact_detail_and_norms`, `src/index/perf07e_tests.rs` | Original10.9 + repair8.7: two physical segments/three live, real compaction, all details/norms/frequencies/occurrences remapped by key, complete queries/projections/counts, immutable bytes and old PIT. |
| M02 | `perf07e_m02_compact_without_stored_lexical_values`, same | Actual indexed-only values, real two-segment compaction, exact norms/frequencies/occurrences and phrase membership; no stored-source reanalysis substitute. |
| M03 | `perf07e_m03_compaction_cancel_and_retry`, same | Three fresh fixtures; occurrence1 of DuringPostings/BeforeEncode/BeforePublish; exact Cancelled and unchanged CURRENT/gen/visibility/PIT; Drop-reset hook, one clear-and-retry to correct output. |
| M04 | `perf07e_m04_existing_index_detail_change_rejected`, same | Six ordered detail transitions plus genuine default-legacy→reduced; exact SchemaMismatch, unchanged bytes/state and original-schema recovery. |
| M05 | `perf07e_m05_committed_segment_schema_and_feature_mismatch`, same | Digest-valid Docs↔DF mismatch exact SchemaMismatch; DF manifest→non-E P segment exact CorruptCommittedState first; correct replacement length/digest, no snapshot, corrected recovery. |
| P01 | `perf07e_p01_patch_reconstruction_preserves_detail`, same | Both reduced modes; exact stored patch through flush/commit/reopen; pending indexed-only success, flushed UnrecoverableField with atomic preservation; detail-only schema mismatch is SourceMismatch/fieldNone before unrecoverable check. |

The remaining implementation is fully specified by the cited committed sections. If their exact fixture/API preconditions do not hold after mechanical setup is checked, apply section 11. Do not choose another fixture, reduce a schedule, change an expected bit/limit, add an extra request to fixed integration counts, or turn mandatory assertions into comments.

### 8.2 Three real integrations and shared helper

Create `tests/common/perf07e.rs` with the repair-plan8.8/original11.1–11.2 fixed helper responsibilities: `schema`, `document`, `walk_docs_alpha`, `verify_view`, `bm25_oracle`, `ViewCase::{G1,EffectiveG2}`, and the five prescribed Counts fields. Import it only into I01/RF01 via the specified path. Do not change historical common helpers.

| Body / target | Mandatory topology and exact result |
| --- | --- |
| `perf07e_i01_real_fs_postings_detail_lifecycle`, `tests/perf06_c2_physical.rs` | Real FsDirectory; fixed V fixture and seven phases; actual g1/g2/g3 reopen, compact, old PIT, token checks, immutable original bytes, explicit teardown. Exactly30 successes/26 full hit checks/3 tokens/12 capability errors/1 stale rejection. |
| `perf07e_i02_legacy_mixed_default_capabilities_compact`, `tests/pr07_compatibility.rs` | Genuine unchanged pre-norms fixture plus modern default; verify original object lengths/hashes, three views, real compaction to one segment, complete independent scores/values, old PIT, teardown. Exactly21 successes/87 hit checks/0 tokens. |
| `perf07e_rf01_real_rustfs_postings_detail_lifecycle`, `tests/pr15g_b_rustfs.rs` | Existing real pinned RustFS/S3/RemoteIndex runtime, cold absent workspaces, fixed V phases, local compactg3 then prescribed absent-key tombstone publishg4, old PIT and teardown. Exactly30/26/3/12/1 and provider pairs1→1,2→2,1→1 on their respective owners. |

Use repair-plan Appendix A's existing complete service script. Construction mode selects only the new RF01 after its full body exists; this focused pass is a terminal readiness prerequisite. Terminal mode runs the prescribed remote terminal group after readiness. Do not start service merely to report a passing historical target while RF01 is absent. No mutation-free remote compaction publication redesign, fake provider, changed image, or invented remote lifecycle is authorized.

## 9. Ordered execution, focused checks, and final qualification

### 9.1 Resume without overwriting existing work

Fetch and inspect the current branch/main identities. If unchanged, continue from `S3_HEAD`. If a same-task descendant already contains some rows, inspect and preserve them, updating only the missing delta under C01–C05/J01 below. Do not hard reset, recreate the branch, force-push, delete the foreign untracked artifact, or replay completed work. Use the existing isolated E worktree or the established safe worktree procedure when the original checkout has unrelated work.

First update the current inventory with this review's reopened rows, then implement sections3–6. Preserve the three already repaired production algorithms. Run each changed body once after its edits, with affected reruns only for failures or subsequent relevant edits:

```bash
cargo +1.98.1 test -p quervant-core --lib segment::perf07e_tests::perf07e_f06_segment_detail_metadata_admission -- --exact --nocapture --test-threads=1
cargo +1.98.1 test -p quervant-core --lib segment::perf07e_tests::perf07e_f08_detail_limits_certificates_and_owners -- --exact --nocapture --test-threads=1
cargo +1.98.1 test -p quervant-core --lib segment::perf07e_tests::perf07e_w01_writer_omission_norms_and_values -- --exact --nocapture --test-threads=1
cargo +1.98.1 test -p quervant-core --lib index::perf07e_tests::perf07e_m06_empty_deleted_and_noop_generations -- --exact --nocapture --test-threads=1
```

Each command must actually select and pass exactly1 test, exit0, with no ignored/failing row. Zero selected is failure. Run commands directly or through the existing faithful recorder; a successful `tail` or wrapper is not the child's exit status. Inspect assertions, not just runner totals. Correct mechanical imports/borrows/setup within the fixed contract; do not alter literal oracles to turn a failure green.

Use `cargo +1.98.1 test -p quervant-core --lib perf07e_ -- --list` to capture the actual names after consolidation, and again before final admission. The first should list13 if no remaining body has yet been added; the final exact name set must equal repair-plan8.2's27 names, not merely have length27. This is inventory, not a new full test campaign.

Proceed directly through section8 in order, using focused checks for the newly completed bodies and the real construction integrations. Mechanical formatting/lint checks needed to make current work build are incremental; their pass must not be relabeled final QA on a different source.

### 9.2 Readiness predicates

`LOCAL_READY` may become true only after all of the following hold:

1. Every prescribed A/F/W/Q/M/P subrow and I01/I02/RF01 source body exists with complete assertions; sections3–7 are closed; no known missing mandatory behavior remains.
2. The exact library name set is27; the three integration additions have their exact names; scoped observers are reset and protected historical bodies/fixtures are intact.
3. The affected focused tests and I01/I02 construction checks pass on equivalent current inputs. The RF01 construction source is complete; any isolated real-service unavailability is explicitly classified and leaves its dependent gate blocked.
4. Source-level adversarial review checks wrong-but-plausible behavior against actual assertions: premature certification, owner aliasing, dropped/normalized values, wrong response metadata, empty dictionary retention, no-op publication, stale PIT and schema/feature mismatch. Every applicable invariant has its named assertion and execution disposition.
5. All final source/test/configuration inputs are committed as a fixed candidate `TESTED_E` and its tree is recorded. Required local toolchains/dependencies are available. The candidate contains no pending known correction.

`REMOTE_READY` additionally requires the full RF01 source, a successful focused real RF01 construction run on equivalent source, and the exact pinned service/topology/health prerequisites from Appendix A. Do not treat a service session that predates RF01 as its proof. If only the external service is unavailable, complete independent local work under C/N/J decisions while leaving remote acceptance blocked.

### 9.3 Mandatory gate schedule

| Group and purpose | Timing / exact invocation source | Required outcome | Invalidation / next action |
| --- | --- | --- | --- |
| Reconciliation and frozen fixtures | Before edits; section0 + existing C01–C05 | Identities attributable; unrelated work preserved; frozen bytes match | Unknown ownership or baseline change: scoped STOP; admitted newer rows preserved |
| F06/F08/W01/M06 correction checks | Once each affected body is complete; commands9.1 | Exactly1 each, exit0, full row assertions | Relevant test/helper/source edit reruns affected focused body; success continues section8 |
| Remaining library and real construction checks | Incrementally after each complete body/topology; original/repair focused schedule | Fixed oracles pass; complete rows mapped in existing inventory | Fix under matrix; do not freeze or start complete QA with missing rows |
| Source and adversarial admission | After every required implementation/assertion is complete | Exact27 names,3 integrations; readiness recorded; immutable TESTED_E | Missing row returns to implementation, not a terminal campaign |
| T01–T04 local E correctness | After LOCAL_READY; repair11.1 commands unchanged | T01/T02 exactly27 each, serial/8 threads; T03/T04 exactly1 each and fixed I01/I02 counters | Source/test change invalidates final qualification as specified below |
| T05–T07 real service | After REMOTE_READY in one Appendix A terminal session | T05 RustFS6, T06 B1=1, T07 proxy7, all real ignored bodies executed; RF01 exact counters and provider pairs | Runtime failure classified; no fake/partial substitute; do not duplicate terminal script commands outside its session |
| QA01–QA19 | After LOCAL_READY on TESTED_E; repair11.2 exact nineteen commands | Stable1.98.1/MSRV1.85.0, default/all-features, fmt/clippy/workspace/docs/bench/adapter/scripts/locked probes; both Lines coverage>=85% | Mandatory gates cannot be weakened; finalize known fixes before qualifying a replacement candidate |
| Docs/evidence successor | After final source acceptance | All non-doc inputs equal TESTED_E; faithful evidence/status | Pure prose correction does not cause a Rust rerun; changed test/config input does |
| Hosted CI and delivery | Existing PR/push; original bounded observation | Report observed green/pending/red accurately against exact SHA | CI pending is not local acceptance; source acceptance remains incomplete until its required gates pass |

Execute all exact terminal commands from repair11.1 and11.2; do not substitute abbreviated groups. The final T selections remain27/27/1/1/6/1/7. QA11/12 use the existing full-workspace Lines floor85 under both feature regimes; read the `Lines` header and report branches unmeasured unless measured. QA18/19 check the existing selected probe with `--locked` under stable/MSRV. The D lock repair is already in main; E authorizes no lockfile rewrite. Bench compilation is not a timing benchmark or performance claim.

Run `git diff --check BASE_E..TESTED_E` with measured full commits, and inspect the whole PR diff against both allowlists. No separate evidence-only archival campaign for B/C/D is added; the terminal workspace gates preserve and exercise their existing bodies. Do not invent complete suite counts from substring matches.

### 9.4 Failure classification and rerun policy

Record command execution failure, product/test assertion failure, infrastructure failure, or genuinely pre-existing baseline failure distinctly. A green partial suite does not waive an absent assertion. A red mandatory gate is not “nonblocking” merely because it is old; follow the existing baseline-comparison and exception rules without modifying the gate.

After final qualification starts, an E source/test/fixture/manifest/feature/workflow input correction invalidates the terminal qualification under the original contract. Finish all known corrections, pass relevant focused checks, audit again, commit a new complete candidate, and run all affected original T01–T07/QA01–QA19 gates on it. Do not run a full campaign after each intermediate correction. A docs-only successor may reuse results only when it changes no verification input and the source/configuration equality is demonstrated. Preserve qualifying receipts; never relabel them as a different run or SHA.

## 10. Evidence proportional to the work

Use the current evidence/report machinery. For each actual focused or final command, retain exact argv, working input commit/tree or explicit precommit diff identity, toolchain/features, child exit status, selected/passed/failed counts, and available raw output with the existing lossless archive convention. Keep historical evidence byte-unchanged. Do not create another recorder framework or require a second execution just to obtain prettier logs.

Update the one acceptance inventory with assertion-level references and actual receipt linkage. Measure only values the binding plan deliberately designates as observations (such as Q04 cancellation count P or actual owner charges); literal memberships, bytes, score bits, error fields and fixed request totals are not replaceable by measured outputs.

Record real-service image/topology/health and cleanup when those stages actually run. Never claim real RF01, coverage figures, or full local qualification before their gates execute. The named integration summary is printed only after assertions and explicit teardown succeed. The existing actual run evidence is enough; no evidence-only rerun is introduced by this continuation.

## 11. Preauthorized decision and exception matrix

Existing C01–C27 and N01–N15 continue to apply. These rows add only the source-reviewed decisions needed here. For every applied row, record trigger/source, rule ID, action, result, affected work and evidence. If several rows apply, the most restrictive governs. The human plan author/user owns any new semantic or architectural decision.

| ID | Observable trigger | Category | Exact authorized action | Prohibited action | Evidence / gate / escalation |
| --- | --- | --- | --- | --- | --- |
| J01 | Head is S3_HEAD or a provably same-task descendant | AUTO-RESOLVE | Record head/tree; inspect descendant diff; preserve already correct rows and implement only missing delta | Reset, replay, overwrite unknown edits, or assume a changed main is equivalent | Identity/diff and current inventory; ambiguous lineage invokes J17 |
| J02 | Two M06 test registrations remain | AUTO-RESOLVE | Execute original schedule first as private non-test helper, then PD cases inside the sole canonical body | Change final27, drop assertions, retain a second registered M06 | Actual name list and exact1 focused M06; historical14 remains historical |
| J03 | F06 explicit helper/control checks are missing, while semantic rows match | AUTO-RESOLVE | Apply only section3; keep every negative payload/error | Redesign parser or add a full QA campaign | F06 exact1 and row references |
| J04 | F08 interrupted/isolation/limit rows are missing | AUTO-RESOLVE | Add exact section4 real owners, bytes, schedules, counters and facade wrappers | Fake cache state, substitute another cursor, change publication semantics or observations | F08 assertions and exact1; any genuine semantic mismatch invokes J10 |
| J05 | The fixed corrupted P cursor returns ZeroFrequency1 then truncated doc delta | AUTO-RESOLVE | Assert section4.3's exact errors and no certificate; use cancellation row for resumed successful EOF | Demand successful EOF, apply true-Docs latch to P, or weaken the error | Literal31-byte precondition, mutation offset10, exact counters |
| J06 | Raw PD feature list includes two baseline tuples from existing producers | AUTO-RESOLVE | Use section6.3's exact raw multiplicity; canonical reference lists retain one baseline; record prior-plan clarification | Normalize producer bytes, deduplicate the observation, change fixtures | Existing producer/format source plus raw literal and differential equality |
| J07 | Manifest has no Schema section | AUTO-RESOLVE | Read verified CURRENT→Manifest payload→embedded schema as6.4, distinguishing payload and descriptor versions | Look for a segment-style Schema section, invent a getter, or compare unrelated complete feature lists | Persisted bytes/schema/ref assertions; descriptor version1/2 fixed by mode |
| J08 | W01/M06 complete values, metadata, identity or reopen assertions are absent | AUTO-RESOLVE | Apply literal sections5/6 with existing public/crate-private seams | Generate oracle from actual response, wildcard errors or replace actual reopened reader | Focused exact1 bodies plus per-row inventory |
| J09 | Compilation/lint failure is a mechanical import, borrow, type or formatting issue | AUTO-RESOLVE within fixed design | Correct mechanical code and rerun affected focused check | Change semantic expected values, widen production visibility, suppress warning or ignore test | Exact failure/correction; any contract ambiguity invokes J10/J17 |
| J10 | After exact setup is verified, a fixed semantic assertion disagrees with production | HARD STOP affected behavior, unless its precise correction is already specified in a binding plan | Preserve actual/expected/input/source; identify minimal missing decision; continue provably independent rows | Invent production design, weaken oracle, treat source failure as only missing evidence | Affected gate BLOCKED; human plan author/user decides before dependent implementation |
| J11 | Old docs/fmt/source attribution cannot be substantiated by retained evidence | AUTO-RESOLVE reporting | Label historical/unverified; correct current claims; execute required final gate at normal readiness | Fabricate receipt, count old execution as new, log-only rerun | Existing evidence references or explicit absence; acceptance remains unaffected until final gate |
| J12 | A required Q/M/P/integration body or subrow is still absent | AUTO-RESOLVE by continuation | Implement its fixed section8/original schedule and run focused check | Freeze TESTED_E, stop after small review closure, mark body complete from a pass count | Current remaining-work inventory; readiness false |
| J13 | External service unavailable after all its source is complete | DEFER AND CONTINUE | Use original bounded runtime/port/health decisions; retain concrete remote blocker and complete independent local work | Fake topology, changed image, claim real acceptance, global pause without dependency reason | Real blocker and remote gates BLOCKED; original escalation owner if preauthorized recovery exhausted |
| J14 | Hosted green arrives while acceptance rows are incomplete | AUTO-RESOLVE classification | Report exact run/SHA as regression success; retain E BLOCKED/readiness false | Treat green CI as implementation completeness | Hosted result plus missing-row table |
| J15 | Source changes after final gate start | AUTO-RESOLVE scheduling within fixed scope | Finish all corrections, focused verify, audit/freeze replacement candidate, apply9.4 invalidation | Reuse stale qualification, repeated full sweeps on knowingly partial candidates | New input identity and affected terminal receipts |
| J16 | Actual interruption/context boundary occurs with known authorized work left | AUTO-RESOLVE continuation checkpoint | Save exact last complete row, pending edit, source, failures, next command and readiness; resume automatically | Reframe interruption as a design decision, waived acceptance or voluntary stage endpoint | C15 checkpoint; task remains incomplete |
| J17 | Unlisted condition, changed contract, ambiguous ownership, protected-file change, unsafe action or new design needed | HARD STOP affected work; DEFER AND CONTINUE only demonstrably independent work | Report concrete source/condition, invariant, impact and smallest required decision | Generalize an AUTO-RESOLVE row or improvise | Human plan author/user; no acceptance of affected rows until resolved |

## 12. Completion, delivery, and exact handoff

Only after all implementation and correctness gates pass may the existing artifact/roadmap status reflect completion. The final report must identify final source commit/tree, docs-only successor/head, real source equality, each terminal result, actual coverage headers, fixed integration counters, hosted status and all remaining limitations. Preserve the draft/readiness setting and update PR #140 in place using the previously authorized delivery workflow; no second PR, merge, release or benchmark campaign is part of this instruction.

Final checklist:

- [ ] Earlier RV1–RV4 correct source is preserved; D29 stays closed.
- [ ] F06's four explicit checks are complete without changed semantic oracles.
- [ ] F08 contains all interrupted, error, sibling, owner, release, preflight and quantitative rows with independent resets.
- [ ] W01 proves complete Text/Keyword/five-state stored and projected values, true posting fields and whole Docs extents.
- [ ] One canonical M06 covers the original schedule followed by three PD fixtures, with complete responses, exact errors, actual reopened oracles, persistence and identity.
- [ ] The raw-feature plan clarification is recorded; production byte encoding is unchanged by these review corrections.
- [ ] Q01–Q08, M01–M05 and P01 are implemented and assertion-complete; exact final library inventory27.
- [ ] I01/I02/RF01 are complete in their actual topology with fixed counters and explicit teardown.
- [ ] Readiness audit and immutable TESTED_E precede all final T/QA commands.
- [ ] T01–T07 and QA01–QA19 pass on final source; both full-workspace Lines floors pass; no fabricated branch coverage or performance claim.
- [ ] One truthful current inventory agrees with execution report/roadmap/PR; historical results retain their original input identity and counts.
- [ ] Source/verification inputs remain identical through final docs successor, or were correctly requalified after invalidation.
- [ ] Existing PR head is verified after non-force delivery; actual hosted disposition is recorded separately.
- [ ] Only task-owned temporary resources are removed under existing cleanup rules; unrelated untracked files survive. Disk below the existing cleanup trigger is not a reason for cleanup.

**Instruction to begin execution:** Reconcile the existing branch, copy this file into the E artifact directory, update the current partial-row inventory, apply sections3–6 and their focused checks, then proceed immediately through section8 and final qualification/delivery. Do not stop after the four focused bodies pass. Do not redesign, weaken an assertion, or improvise an unforeseen case; apply section11 and preserve independent progress.

## 13. Primary review references

All source references below are pinned to the reviewed head. Line positions may move during execution; use the named symbols as the implementation anchors.

- [Segment E tests: F06, F08, W01 and prior RV repairs](https://github.com/yduchesne/quervant/blob/578c53ac65c02376ae42f25122b18afeb717d448/crates/quervant-core/src/segment/perf07e_tests.rs).
- [Index E tests: M06 helpers and both current registrations](https://github.com/yduchesne/quervant/blob/578c53ac65c02376ae42f25122b18afeb717d448/crates/quervant-core/src/index/perf07e_tests.rs).
- [ContainerBuilder feature accumulation/encoding and ByteReader](https://github.com/yduchesne/quervant/blob/578c53ac65c02376ae42f25122b18afeb717d448/crates/quervant-core/src/segment/format.rs).
- [Ordinary segment producer](https://github.com/yduchesne/quervant/blob/578c53ac65c02376ae42f25122b18afeb717d448/crates/quervant-core/src/segment/build.rs) and [compaction producer](https://github.com/yduchesne/quervant/blob/578c53ac65c02376ae42f25122b18afeb717d448/crates/quervant-core/src/index/merge.rs).
- [Persisted manifest format](https://github.com/yduchesne/quervant/blob/578c53ac65c02376ae42f25122b18afeb717d448/crates/quervant-core/src/segment/manifest.rs), [verified index reads and canonical feature metadata](https://github.com/yduchesne/quervant/blob/578c53ac65c02376ae42f25122b18afeb717d448/crates/quervant-core/src/index/support.rs), and [snapshot identities/counts](https://github.com/yduchesne/quervant/blob/578c53ac65c02376ae42f25122b18afeb717d448/crates/quervant-core/src/index/snapshot.rs).
- [Current acceptance inventory](https://github.com/yduchesne/quervant/blob/578c53ac65c02376ae42f25122b18afeb717d448/docs/pr-artifacts/perf-07-e/acceptance-inventory.md) and [execution report](https://github.com/yduchesne/quervant/blob/578c53ac65c02376ae42f25122b18afeb717d448/docs/pr-artifacts/perf-07-e/PERF07E_EXECUTION_REPORT.md).
- [Binding repair and completion plan](https://github.com/yduchesne/quervant/blob/578c53ac65c02376ae42f25122b18afeb717d448/docs/pr-artifacts/perf-07-e/PERF07E_REPAIR_AND_COMPLETION_PLAN.md), [previous continuation](https://github.com/yduchesne/quervant/blob/578c53ac65c02376ae42f25122b18afeb717d448/docs/pr-artifacts/perf-07-e/PERF07E_CHECKPOINT_REVIEW_AND_CONTINUATION.md), and [authoring guide](https://github.com/yduchesne/quervant/blob/578c53ac65c02376ae42f25122b18afeb717d448/docs/DETAILED_PR_PLAN_AUTHORING_GUIDE.md).
