# PERF-07-E checkpoint review and continuation instructions

**Date:** 2026-12-01 (America/Los_Angeles).

**Purpose:** Complete the missing assertion rows found in the delivered repair checkpoint, correct its completion records, and then finish all remaining work under the existing PERF-07-E amendment. This is a continuation instruction, not a replacement architecture or a waiver of the original acceptance contract.

**Disposition:** PERF07_E_BLOCKED — implementation and acceptance remain incomplete. Preserve the existing draft PR; do not merge.

## 0. Authority, source identity and execution contract

Read this file, the current repository instructions, docs/DETAILED_PR_PLAN_AUTHORING_GUIDE.md, and both committed E plans:

1. docs/pr-artifacts/perf-07-e/PERF07E_DETAILED_IMPLEMENTATION_PLAN.md
2. docs/pr-artifacts/perf-07-e/PERF07E_REPAIR_AND_COMPLETION_PLAN.md

The two committed plans retain every unchanged API, algorithm, fixture, literal oracle, named body, source boundary, command and real-service schedule. This continuation supplies the exact remaining corrections found in the new checkpoint and the order for resuming. Where it clarifies a reported completion state, this review supersedes that state. It does not authorize a changed expected result.

| Identity | Inspected value |
| --- | --- |
| Repository / branch / PR | yduchesne/quervant / dev/perf-07-e / [draft PR #140](https://github.com/yduchesne/quervant/pull/140) |
| Main / BASE_E | d9982633058e30f7a9e8be0a4432e6fb408f69cf |
| Prior reviewed E head | cb0c8ce4837f6938ced87a0fd97753a59e518e69 |
| Current reviewed checkpoint, CHECKPOINT_E | e6541c27766ae9823138755a8e1e11f365edf89f |
| Current reviewed tree | 6f92b585c971e632db9226cfdda1855409bf93a9 |
| Last executable checkpoint | 0aa94cd0dfba32f0e0892d60d7a5d42ddc584399 |
| Executable checkpoint tree | 5f72dea3ec4658779635a5f9f0a9b93c7c02926d |
| Authoring-guide blob on inspected main | 20764e1df2205584b3e2513d4c8f0ca6bab28697 |
| Copied repair amendment SHA-256 | 3d087d8b34c9252935e4507e393b7f1cfff0eb4a5e62283fd96ee73581d95045 |

The difference from the executable checkpoint to CHECKPOINT_E is exactly five documentation paths; no executable source changed. Neither commit is the final TESTED_E: terminal readiness remains false. A check run on the earlier partial source must not be promoted to completed E acceptance.

Resume the existing task branch. Fetch/read its current identity and apply the repair amendment's C01–C05 reconciliation rules if it moved. Do not reset newer work or recreate the branch. Copy this file into the existing E artifact directory using its filename.

**Continuous execution remains authorized.** Complete the bounded corrections below, then continue directly through F06/F08/W01, all remaining Q/M/P bodies, the three real integrations, final source qualification and existing-PR delivery. Closing this review's small findings is not a stopping milestone. C15 records an actual interruption; it does not replace the requirement to continue known, authorized work. Use a precise continuation checkpoint if the platform interrupts execution.

Unknown conditions stop dependent work under the existing HARD STOP rules. Do not invent a design, change a literal, omit a required subrow, treat a green sibling as equivalent, or ask again for D29 decisions already supplied.

## 1. Review result and work to preserve

This review inspected the pushed changes and their assertions. No Rust toolchain was available in the review environment; the review did not independently execute the reported Rust commands. Passing runtime results remain the coding agent's reported results. Source checks did verify the PR head/state, current main, clean reviewed worktree, documentation-only successor, unchanged pre-E fixtures, exact copied amendment, and clean whole-E whitespace diff.

**No additional production defect was found in the three delivered production repairs within this review's scope.**

| Repair | Source assessment | Remaining acceptance |
| --- | --- | --- |
| Encoder restart order | The strict-order guard now precedes absolute/delta width selection. The four F03 equal/decrease controls at ordinals 128/256 are present and use the specified errors. Preserve this repair. | Existing full E qualification still required. |
| Decoder semantic precedence | Count canonicality/maximum/N precede flags and geometry; exact extent precedes minimum-stream length. Preserve this repair. | F04's claimed paired-fault and facade completeness is overstated; finish RV1/RV2. |
| Compaction liveness | Every source term uses a temporary mode-specific buffer drained to EOF before liveness omission/map insertion; one DF conversion; Positions moves occurrences; empty output fields are omitted. Preserve this repair. | M06, all three M06-PD fixtures, and lifecycle siblings are still mandatory and unimplemented. |

**New review findings concern incomplete acceptance and inaccurate completion labels:**

| ID | Severity / finding | Required treatment |
| --- | --- | --- |
| RV1 | P2: F04 substitutes weaker inputs for three paired-fault rows. | Restore literal PF04/PF06/PF07; include exact F04/PF09 mapping. |
| RV2 | P2: F04 stops after the first advance-triggered error and retains eight private-decoder-only traversal controls. | Complete the public-facade schedule on both trigger paths and all required opened-cursor errors. |
| RV3 | P2: F02 reads the DF literal only through the lean view. | Add complete full Posting values, empty occurrence vectors and EOF; retain the lean sibling. |
| RV4 | P2: F05 omits full-accessor/recovery/state-continuity assertions. | Complete the exact siblings and same-cursor transitions in section 3. |
| RV5 | P2: current records mark incomplete bodies complete and mix historical/current command provenance; the report still asks for D29 confirmation. | Correct states and provenance without an evidence-only rerun. |

Until those assertions exist and execute, F02, F04 and F05 are PARTIAL alongside F06 and W01. The known present-body classification is six not newly flagged by this review, five partial, and sixteen absent; this is not a fresh certification of the other six. Preserve their valid work and perform the original complete subrow audit before final readiness.

## 2. Fixed codec assertion corrections: RV1–RV3

Make these changes only in the existing segment/perf07e_tests.rs bodies and private test helpers. Keep the production codec repair, all independent literals and the existing top-level test names. Source line references below refer to CHECKPOINT_E and are navigational anchors, not stable edit coordinates.

### 2.1 RV1 — P2: F04 paired-fault completeness is overstated

Source: crates/quervant-core/src/segment/perf07e_tests.rs:1043,1071–1085.
Claims: docs/pr-artifacts/perf-07-e/acceptance-inventory.md:34,50; execution report:125.

The committed amendment requires simultaneous faults to distinguish semantic precedence. Current PF04 has only bad flags; reserved and geometry are valid. Current PF06 has bad block_docs but a correct block_count. PF07 uses stream_len0 rather than the prescribed u64::MAX. Consequently a regression checking reserved before flags, block count before block_docs, or checked length overflow before block count can escape the corresponding claimed paired-fault row.

Use the existing helper's actual parameter order:

    raw_blocked(count, block_count, stream_len, stream, directory,
                flags, block_docs, reserved)

Inside the existing F04 body, restore these exact inputs (all supplied N129):

| ID | Exact helper invocation | Exact first error |
| --- | --- | --- |
| PF04 | raw_blocked(129, 0, 0, &[], &[], 1, 64, 1) | UnknownFlags { context:"document-only postings", flags:1 } |
| PF06 | raw_blocked(129, 0, 0, &[], &[], 0, 64, 0) | Corrupt { context:"document-only postings", detail:"invalid block_docs" } |
| PF07 | raw_blocked(129, 1, u64::MAX, &[], &[], 0, 128, 0) | Corrupt { context:"document-only postings", detail:"block count mismatch" } |

The earlier single-fault cases already cover the current simpler inputs; preserve those. Do not weaken the paired-fault table to label them equivalent.

PF09's exact header-only invocation is raw_blocked(129,2,u64::MAX,&[],&[],0,128,0), N129, expected Corrupt("document-only postings","length overflow"). It currently exists in F03:631–640; F04 also has the same length-overflow branch exercised with a populated payload at856–870. To map the claimed F04/PF09 subrow literally, include the exact header-only input in F04 as prescribed, while preserving the existing single-fault overflow case.

PF11 is implemented: [9,1,1,0] at N0 is at1099; raw_short((1<<32)+1,0,&[]) with N=count and expected noncanonical compact posting count is at1100–1105. No correction is needed to PF11. The seven truncation rows at1126–1132 and three exact blocked actual-stream mutations at1140–1188 are correct by inspection.

### 2.2 RV2 — P2: F04 stops checking the state after an advance-triggered error and leaves older errors outside the facade

Source: crates/quervant-core/src/segment/perf07e_tests.rs:748–761,920–1006,2338–2358.
Claims: acceptance-inventory.md:35,50,110; committed amendment §6.2.3.

The first cursor in assert_facade_latch checks its post-error state. The second cursor triggers the first error via advance and returns immediately at2358; it never runs the required latch/cancellation/resume checks. Eight old calls still use traversal_err, which drives only the private decoder and returns immediately on the first error. These cannot substantiate the complete public-facade claim.

Exact repair:

1. Factor the existing post-error assertions at2311–2336 into a private helper accepting a mutable DocIdPostingsReader and the literal prior current ID.
2. Call it after the first error on both fresh cursors in assert_facade_latch.
3. Preserve the schedule: backward advance=>exact latch, next=>exact latch, cancelled next=>Cancelled, cancelled backward advance=>Cancelled, NeverCancel next=>exact latch, ordinary backward advance=>exact latch.
4. Extend test-only Expect with InvalidVarint(&'static str), matching SegmentError::InvalidVarint and its exact context. Extend the diagnostic formatting match as well. No production variant change.
5. Route each remaining traversal_err fixture through the real facade helper with these fixed prefixes/targets; retain all existing first-error expectations:

| Existing fixture/call | Literal accepted prefix | Exact first error | First-error advance target |
| --- | --- | --- | ---: |
| mismatched_offset, line925; directory second offset128->129 |128 IDs0,2,...,254 | Corrupt("document-only postings","block doc offset mismatch") |255 |
| mismatched_first, line933; directory second first ID256->257 |128 IDs0,2,...,254 | Corrupt("document-only postings","block first doc id mismatch") |255 |
| zero_delta, line941 |[0] | NonMonotoneDocId { previous:0,next:0 } |1 |
| descending_boundary, line953; actual/directory second ID254 |128 IDs0,2,...,254 | NonMonotoneDocId { previous:254,next:254 } |255 |
| checked doc-ID overflow, line977 |[u64::MAX-1] | Corrupt("document-only postings","doc id overflow") |u64::MAX |
| good payload opened with N2, line983 |[0] | Corrupt("document-only postings","doc id out of range") |1 |
| overlong document varint, line995 |[0] | InvalidVarint { context:"document-only doc id" } |1 |
| trailing stream byte, line1004 |[0,2] | Corrupt("document-only postings","doc stream trailing bytes") |3 |

The step2 prefix generator is a closed fixture expression; it is not derived from production output. With these replacements the private traversal_err helper becomes unused and can be removed. Do not add top-level tests or change the required27-body inventory.

#### Zero-prefix interpretation

No explicit additional zero-prefix failing input is required by the reviewed F04 amendment: its instruction says *if* a traversal row fails before any valid ID, use target0. Every existing required traversal row above has a nonempty literal prefix. The helper's current.unwrap_or(0) fallback is not executed by those rows.

Therefore remove the inventory's implication that a zero-prefix case executed unless another concrete prescribed case actually does so. Do not add a new synthetic first-posting corruption or zero-entry-cap row merely to turn this conditional instruction into an extra acceptance requirement. Existing header/open failures cannot test the cursor latch.

### 2.3 RV3 — P2 acceptance gap: F02 does not read complete DF Posting values

Source: crates/quervant-core/src/segment/perf07e_tests.rs:326–342.
Claim: acceptance-inventory.md:48.
Contract: committed amendment §7.1, especially line506.

The DF literal is decoded exclusively through into_doc_freq, so F02 checks IDs/frequencies but cannot assert empty occurrence vectors on the full reader. The amendment explicitly requires complete DF Posting values, with the lean view preserved as a sibling check. Independent positional literals and full positional tuple assertions are otherwise present and correct.

Before the encoder-comparison portion at402, add a fresh PostingsReader::new_adaptive(&DF_SHORT,3,&limits) without into_doc_freq. Read its complete Posting values and compare exactly with:

    [
        Posting { doc_id:0, freq:3, occurrences:Vec::new() },
        Posting { doc_id:2, freq:1, occurrences:Vec::new() },
    ]

Require the following next call to return None. Keep the current into_doc_freq traversal as the independent sibling accessor check. Keep all five independent literal arrays and encoder equality assertions unchanged.

The assertions at467–469 about a literal array not containing the number3 and another literal having length6 do not establish the absent-frequency contract; they must not be cited as a substitute for full-reader/value or quantitative F08 evidence. Removing those trivial assertions is optional and unnecessary to close RV3.

## 3. Fixed F05 assertion corrections: RV4

Keep perf07e_f05_reader_capabilities_and_cursor_states. Its three-mode membership, typed capability errors, actual adaptive byte-8 forgery, early cancellation phases and initial real-segment corruption behavior are useful and must be retained. Apply all four corrections below inside this same body.

### 3.1 Full-accessor siblings

Source: `crates/quervant-core/src/segment/perf07e_tests.rs:1703–1725`.

The loop builds X-range and X-overflow for Docs, DocsAndFreqs and Positions, but invokes only `doc_ids_for_entry`. Binding amendment §7.2.1 requires **both** entry accessors for both mutations in all three modes. Six required `postings_for_entry` assertions are absent.

This is a real sibling-path gap: the full accessor also has Docs capability rejection and family dispatch, so proving the doc-ID accessor's extent checks alone does not pin the full accessor's precedence.

The expected behavior is source-grounded:

- `segment/reader.rs:2138–2152`: `postings_for_entry` first calls `postings_extent`, then examines an E Docs marker and may return capability rejection.
- `reader.rs:2162–2172`: checked addition reports `Corrupt { context: "postings", detail: "posting extent overflow" }`; out-of-range slicing reports `Corrupt { context: "postings", detail: "posting extent out of range" }`.
- Therefore malformed extent errors precede Docs capability rejection for the entry accessor. Do not change production to make the missing assertions pass.

Exact repair: immediately beside each existing doc-ID assertion, call `postings_for_entry` on the same cloned forged entry and require the same exact context/detail. Restore the plan's X-overflow literal `usize::MAX as u64` at line1718; `u64::MAX` is equivalent for the current64-bit run, but the specified fixture is expressed in host-index width. Keep X-count's current Docs full capability error; it is correct.

### 3.2 Forged adaptive recovery proves only the document-ID view

Source: `segment/perf07e_tests.rs:1828–1830`.

The feature-first negative control is now genuine and correct: the valid adaptive payload is asserted, a one-byte extent really selects the absolute-ID byte8, both accessors return the old adaptive error, and the actual dictionary entry is unchanged. That important repair should be preserved.

Its required recovery is incomplete. Amendment §7.2.2 also requires normal full access on the unchanged original entry with exact doc8/freq1/full occurrence and clean EOF. The implementation checks only ID8 and EOF through `doc_ids_for_entry`.

Exact repair: retain the existing recovery and additionally open `postings_for_entry(&entry)` on that same owner; assert first posting doc_id8/freq1/one occurrence `(position0, position_length1, value_index0, start_offset0, end_offset5)`; next returns None. Do not obtain expected values from decoding the forged extent or from the ID-only result.

### 3.3 The real-segment failed cursor does not complete the post-error schedule

Source: `segment/perf07e_tests.rs:1968–2011`, especially2005–2010.

The test now correctly rebuilds a real Docs segment, opens it normally, reads ID0, and produces exact `NonMonotoneDocId { previous:0, next:0 }` on the public `SegmentReader::doc_ids` cursor. It checks backward advance and next latch errors. It then stops after `next_with(AlwaysCancelled)`.

Amendment §7.2.4 imports the full §6.2.3 post-error schedule for **that same failed cursor**. The missing assertions are:

1. `advance_with(0, &AlwaysCancelled)` returns `Cancelled`, proving cleared current cannot bypass cancellation through cached advance.
2. `next_with(&NeverCancel)` returns exact `Corrupt("document-only postings", "cursor previously failed")`.
3. `advance(0)` returns that exact latch again, proving cancellation did not clear failure.

Add those exact calls after the existing cancelled-next call. A new healthy cursor or the standalone helper cannot substitute for the real-entry cursor. Also pin the pristine alpha payload `[9,1,2,2,0,2]` before changing its final byte, instead of asserting only length6; this makes the prescribed single-condition mutation explicit.

The shared F04 helper separately omits the post-error schedule after its **second**, advance-triggered cursor fails (`2338–2358`). Section 2.2 supplies the shared F04 correction; do not duplicate it as a new production defect.

### 3.4 Post-EOF cancellation switches to a fresh object

Source: `segment/perf07e_tests.rs:1921–1949`.

The before-first/middle/before-EOF phases correctly use the original `next_cursor` and `advance_cursor`. The after-EOF phase abandons both and creates an unrelated freshly exhausted cursor. This does exercise cancellation on an exhausted cursor, but not the prescribed four-phase sequences on the two original cursors, including their prior cancellations and resumed EOF transitions.

Amendment §7.2.3 explicitly uses two fresh cursors, one per entire schedule, then a third fresh cursor only for cached-current/no-poll behavior.

Exact repair: execute after-EOF cancelled/resume next calls on the existing `next_cursor`, and after-EOF cancelled/resume `advance_with(3)` calls on the existing `advance_cursor`. Both resumed results are None. Remove the redundant fresh-exhausted substitution. Preserve the separate counted-cancellation cached-current row; it correctly pins ID0 and zero polls.

This is an acceptance-path continuity requirement, not proof that the current decoder is broken.

## 4. Record and provenance corrections: RV5

Perform these corrections in the existing records; do not create a second acceptance database.

### 4.1 Correct completion state before resuming

In acceptance-inventory.md, mark F02/F04/F05 PARTIAL until the exact missing subrows run successfully. Retain the reported 11/11 aggregate execution result as a result of the then-existing assertions; it cannot prove the missing assertions.

Add individual semantic rows for RV1/PF04, PF06, PF07, PF09; the two F04 trigger paths and each retained traversal fixture; F02 full DF; the six full-accessor F05 extent assertions; full adaptive recovery; both complete cancellation sequences; and the real-segment post-error schedule. Each row records its fixed expected result, actual source assertion/helper, distinguishing wrong behavior, implementation state, actual execution input/result and acceptance state. Use the existing inventory and the amendment's section 8.1 format.

Update R3/R4 acceptance descriptions and D14 so they do not claim the unfinished second-cursor or complete post-cancellation schedule. Preserve the implemented production state separately. Remove any implication that a zero-prefix failure was executed merely because a helper has a fallback target of zero.

The previous total of nine assertion-complete bodies and two partial bodies is not valid at CHECKPOINT_E. Incorporate the three reopened bodies; do not relabel them PASS until execution. Do not change a reported runner count to manufacture correspondence with semantic completion.

### 4.2 Separate historical runs from current amendment inputs

In PERF07E_EXECUTION_REPORT.md:

1. Rename section 3's original command table as historical pre-amendment evidence for cb0c8ce4837f6938ced87a0fd97753a59e518e69. Keep its command/result rows, including fixture acquisition, but explicitly say they are not current-amendment or final E qualification.
2. Replace the false current-tense statement that BASE_E is the report commit's parent and all those old commands ran on the present report source. The current executable checkpoint is 0aa94cd0dfba32f0e0892d60d7a5d42ddc584399; e6541c27766ae9823138755a8e1e11f365edf89f follows with documentation only.
3. Mark old traceability text, including the substituted 254/254 row and earlier weaker bodies, historical/superseded. Retain truthful historical observations; current completion must point to the current actual assertions.
4. Resolve the docs/fmt reporting contradiction from existing evidence. The report says docs were not rerun in the amendment, while the PR/chat summary lists docs PASS and fmt --check. If an existing result is attributable to the exact relevant input and argv, record that identity/command accurately. If not, describe that statement as historical or unverified. Do not rerun merely to rescue a wording claim. The final required QA13/QA14/QA01/QA02 will run at their proper readiness boundary.
5. Replace the current open-item request for D29 confirmation with an explicit superseded/closed entry referring to the amendment's section 6.1/C10. No new decision is needed on context or semantic ordering.
6. Label the old “PR is opened after this report / CI pending by construction” text historical. Report current hosted observations separately without pretending an old run qualifies unfinished source.
7. Change “Bodies completed” and “exact remaining delta” so F02/F04/F05's required corrections are included until closed. Update roadmap and PR wording consistently.

The review observed Rust CI run 46699352700 in progress at CHECKPOINT_E. Recheck at delivery under the original bounded observation rules; do not infer its eventual result from this note. Hosted status remains separate from incomplete E acceptance.

### 4.3 Preserve valid work and frozen references

The reviewed default fixture identities still match:

| File | Bytes | SHA-256 |
| --- | ---: | --- |
| default-text.segment | 1006 | d448d8b2d0aa2729a8bc4f3bc9be587e4ef5c4ee0bf4f2b36b2c492ebf8af234 |
| default-text.schema | 80 | 47393ac1d9e4f649e1590a9c5a4eb6cc0e1e58f8b5e0771e3d0a43e85b659e79 |

Do not reacquire them or reproduce the original defects to create RED evidence. Preserve B/C/D witnesses, original fixture files, the corrected production algorithms, and the approved original-plan whitespace normalization. These review corrections need no production redesign.

## 5. Continue the complete authorized task

The following order is mandatory for the continuation. It is a schedule for the remaining delta, not a new subset that may be delivered as final acceptance.

| Stage | Exact required work | Advance condition |
| --- | --- | --- |
| S1 | Reconcile CHECKPOINT_E or a valid descendant, correct PARTIAL states, complete RV1–RV4 in F02/F04/F05, and correct RV5 records. | Actual one-body focused checks pass with every specified correction. Continue immediately. |
| S2 | Complete F06 S01–S21, all twelve marker-family rows and legal no-term controls; implement F08's quantitative limits/cache/owner rows. | Every literal row from amendment 7.3 and 8.4 exists and passes its focused body. |
| S3 | Complete W01 Text Multi, Keyword Multi, five-state values, real norms, full positional tuples, physical omission, no-document and absent-only controls. Implement original M06 and all three independent M06-PD fixtures. | Correct producer/no-term/partial-deletion assertions pass. R1 remains open until its prescribed assertions execute. |
| S4 | Complete Q01–Q08, M01–M05, remaining M06 obligations, and P01 at their original private-module locations. | Exact membership/projection/scores/cursors, validation order, budgets, cancellation, corruption, lifecycle, immutability and recovery rows pass. |
| S5 | Create tests/common/perf07e.rs and I01/I02/RF01. Complete the fixed filesystem, genuine legacy and pinned RustFS schedules, including teardown. Complete required API/architecture/testing notes. | I01/I02 focused passes; RF01 focused pass on its real topology when available. Missing assertions always prevent readiness. |
| S6 | Audit all 27 library bodies and all three integration bodies at subrow level; check allowed paths, frozen fixtures, protected witnesses and source completeness. Commit the complete candidate and record final TESTED_E/tree. | The amendment's deterministic LOCAL_READY predicate is true. |
| S7 | Run the original terminal local group T01–T04 and QA01–QA19. Run T05–T07 under REMOTE_READY using the exact pinned service script. | All mandatory final-source local and real-boundary gates actually pass, with any failure resolved under the matrix. |
| S8 | Complete source/evidence status, verify input-equivalent documentation-only finalization if used, push non-force, update/read back the existing draft PR #140, observe CI within the bound and complete scoped cleanup. | Accurate final disposition and delivery; independent review pending. Do not merge. |

Use every original/amendment literal rather than deriving expected values from production output. The detailed schedules, physical feature lists, generation/revision assertions, cancellation bounds, full projections and independent scoring expressions are already provided in the two binding plans. There is no missing architecture decision for the sixteen absent library bodies.

The final library inventory remains exactly 27; each new assertion above is a subrow, not another top-level test. Integration acceptance remains exactly:

- I01: 30 successful searches, 26 complete hit checks, 3 token checks, 12 capability errors and 1 stale-PIT rejection.
- RF01: the same 30/26/3/12/1 counts, plus actual provider pairs 1→1, 2→2, 1→1 and the prescribed compact→absent-key tombstone→remote publication→cold reopen.
- I02: 21 successful requests, 87 complete hit checks and zero tokens.

No mutation-free remote compaction publication repair, schema migration, seek/pruning, new cache, F–I implementation, or performance claim is authorized.

## 6. Verification schedule and evidence rules

### 6.1 Immediate focused checks

After S1 assertions are complete, run the existing three bodies:

~~~bash
cargo +1.98.1 test -p quervant-core --lib perf07e_f02_literal_docs_and_frequency_bytes -- --nocapture --test-threads=1
cargo +1.98.1 test -p quervant-core --lib perf07e_f04_docs_corruption_and_terminal_validation -- --nocapture --test-threads=1
cargo +1.98.1 test -p quervant-core --lib perf07e_f05_reader_capabilities_and_cursor_states -- --nocapture --test-threads=1
~~~

Each invocation must select exactly one body and pass. If a substring collision appears, inspect the compiled listing and select the intended fully qualified name with --exact; do not silently use a different test or report zero tests as success.

Run appropriate local formatting/compile/lint checks needed for the edits, then proceed to S2. Continue with one-body focused checks as each remaining body becomes complete. Do not run another full library/workspace/coverage campaign merely to report that these three small corrections are green.

### 6.2 Terminal admission remains unchanged

LOCAL_READY is false while any original or amendment source/assertion row is missing. It requires all code and tests present, the complete semantic audit, successful current-source focused library and I01/I02 checks, required toolchains/prerequisites, a committed immutable final source and clean tracked state. RF01 must at least be complete and compiled; only a genuine external service dependency may isolate its execution from otherwise-ready local gates.

REMOTE_READY additionally requires a recorded current-source focused RF01 PASS and the exact pinned healthy service topology. If the service first becomes available after local qualification, use construction mode first; a health check alone cannot replace the focused RF01 prerequisite. Then execute terminal service mode. No premature service run can stand in for an absent RF01 body.

The terminal selections remain T01/T02=27 each, T03/T04=1 each, T05=6, T06=1 and T07=7. Execute all nineteen QA commands from the repair amendment section 11.2 on final source, including default and all-features workspace Lines coverage at or above 85%, both toolchains, both feature regimes, docs, benchmark compilation, scripts, adapter and locked probe checks. No new exclusions or lower floors.

Source/test/fixture/input changes after terminal qualification begins invalidate the affected full E matrix as the amendment specifies. Aggregate all known repairs into a new complete candidate before requalification. Report-only successors may reuse valid source results after explicit input-equivalence checks. Missing raw archives, polished receipts, or hosted named-body text alone do not justify another execution campaign.

Record source identity, actual argv, actual result/counts, coverage headings and required topology. Preserve useful diagnostics; do not create a Base64/hash-manifest campaign or rerun tests solely for a transcript.

## 7. Continuation decision matrix

The repair amendment's C01–C27 remains binding. The following rows resolve the concrete cases found in this checkpoint; no row authorizes a broader exception. The user/plan author owns any genuinely missing decision.

| ID | Observable condition | Category | Exact action | Prohibited action / affected gate |
| --- | --- | --- | --- | --- |
| N01 | Branch still at CHECKPOINT_E, or an admitted same-task descendant has already completed some rows | AUTO-RESOLVE | Record source, inspect newer changes if any, preserve correct rows and implement only missing delta. | No reset/restart/reinjection. Ambiguous ownership invokes C04. |
| N02 | RV1 inputs are still the weaker single-fault substitutes | AUTO-RESOLVE | Use the exact helper arguments and errors in section 2.1. Preserve original single-fault controls. | Do not accept weaker input as proof of precedence or alter production ordering. F04 stays partial. |
| N03 | RV2 stops after first advance error or routes a required traversal only through the private decoder | AUTO-RESOLVE | Use the fixed public helper, literal prefix/error/target and same post-error schedule on both cursors. | No healthy replacement cursor, private-current mutation, altered prefix or new public API. |
| N04 | F02 full DF / F05 full siblings or same-cursor transitions are missing | AUTO-RESOLVE | Add the exact values and accessors in sections 2.3/3, using current real owners and fixtures. | No weaker occurrence-length-only or ID-only substitute. |
| N05 | Prescribed focused assertion fails from a mechanical import/borrow/setup mistake | AUTO-RESOLVE with unchanged oracle | Correct the setup against the existing API, then rerun that body. | No changed expected result, hidden ignored row or production visibility widening. |
| N06 | A fixed assertion returns a genuinely different semantic result after exact setup is verified | HARD STOP dependent change unless a correction is already fully specified by the binding plan | Record input, expected/actual, symbol, invariant and smallest missing decision. Continue only provably independent work. | Do not infer a new contract, fix out-of-scope production or change an oracle. |
| N07 | Existing evidence resolves a docs/fmt/source attribution discrepancy | AUTO-RESOLVE | Correct the report with its actual command and input identity. | Do not promote historical results to current/final qualification. |
| N08 | No existing result can substantiate the current docs/fmt claim | AUTO-RESOLVE reporting; gate remains unverified | Label it historical/unverified; run its final mandatory command at the normal readiness boundary. | No fabricated receipt or immediate evidence-only rerun. |
| N09 | D29 confirmation appears in a current blocker list | AUTO-RESOLVE | Mark it superseded/closed under amendment C10 and proceed with its fixed context/order. | Do not request renewed permission or revive the old incorrect ordering. |
| N10 | A required body/subrow is still absent after S1 | AUTO-RESOLVE by continuation | Implement the next prescribed S2–S5 row and run its focused check. | Do not freeze TESTED_E, stop at this review's closure, or start terminal QA for progress. |
| N11 | Service unavailable but every source/assertion prerequisite is complete | DEFER AND CONTINUE | Apply original runtime/port/health rules, finish independent local work; retain valid results until service is available. | No fake provider, changed pinned topology, or whole-local-acceptance claim while real acceptance is open. |
| N12 | Source changes after terminal start | AUTO-RESOLVE only within fixed design | Finish corrections, commit a new complete candidate and requalify as original invalidation rules require. | No relabeling older results or repeated full campaigns after each intermediate edit. |
| N13 | Complete local acceptance; hosted incomplete / all required green / required red | AUTO-RESOLVE classification | Incomplete→CI_PENDING; all required green→CI_PASS; required red→BLOCKED and classify/remediate under original failure rules. Missing named-log text alone is a disclosed limitation. | No unobserved green, skipped red, duplicate workflow or log-only gate. |
| N14 | Context/reporting boundary arrives while ordinary authorized work remains | AUTO-RESOLVE by continuation | Save exact current row, source, failures and next action; resume the same task. | C15 is not acceptance or a planned stop after each small group. |
| N15 | Any unlisted condition, protected-file change, unknown ownership or unsafe resource action | HARD STOP dependent work | Apply C27 and request the smallest concrete scoped decision after preserving independent safe progress. | Do not generalize a preauthorization or improvise. |

Record only triggered rules and their concrete evidence in the existing decision register. Routine completion requires no new permission. Do not manufacture a blocking question where this matrix or the binding amendment already decides the next action.

## 8. Final acceptance and delivery checklist

- [ ] RV1 exact paired faults and all original F04 rows are present and executed.
- [ ] Every required opened-cursor F04 error uses the real facade; both next-triggered and advance-triggered errors have the complete post-error schedule.
- [ ] F02 independently checks full DF Posting values plus its lean sibling, all five byte literals and encoder equality.
- [ ] F05 checks both entry accessors for each forged extent/mode, full adaptive recovery, both continuous four-phase cancellation sequences, exact pristine corruptible bytes, and the complete real-entry failure latch.
- [ ] Historical/source identities and D29 are corrected without inventing fresh executions.
- [ ] The original F06/F08/W01/Q01–Q08/M01–M06/P01 and I01/I02/RF01 obligations, including every M06-PD subrow, are complete.
- [ ] Full 27+3 semantic inventory and protected-witness/source audit passed before immutable TESTED_E and terminal admission.
- [ ] T01–T07 and QA01–QA19 actually pass on final qualified source with both ≥85% Lines regimes and real storage boundaries.
- [ ] Any documentation-only final head changes no verification input; reports and PR distinguish source qualification, hosted status, independent review and delivery.
- [ ] Existing branch pushed non-force, same PR #140 updated/read back as draft/open/unmerged, task-owned cleanup complete, foreign work preserved.
- [ ] No waived acceptance, self-approval, merge, performance claim, unrelated production repair or transcript-only rerun occurred.

Once S1 is fixed, continue S2 immediately. Final acceptance is determined by the complete checklist and the original gates, not by the number of commits or work periods.

## 9. Primary review references

All source references are pinned to CHECKPOINT_E; line references in the findings refer to that revision.

- [Delivered checkpoint](https://github.com/yduchesne/quervant/commit/e6541c27766ae9823138755a8e1e11f365edf89f)
- [Codec tests and helpers](https://github.com/yduchesne/quervant/blob/e6541c27766ae9823138755a8e1e11f365edf89f/crates/quervant-core/src/segment/perf07e_tests.rs)
- [Docs codec](https://github.com/yduchesne/quervant/blob/e6541c27766ae9823138755a8e1e11f365edf89f/crates/quervant-core/src/segment/docs_postings.rs)
- [Reader entry accessors and extent checks](https://github.com/yduchesne/quervant/blob/e6541c27766ae9823138755a8e1e11f365edf89f/crates/quervant-core/src/segment/reader.rs)
- [Compaction](https://github.com/yduchesne/quervant/blob/e6541c27766ae9823138755a8e1e11f365edf89f/crates/quervant-core/src/index/merge.rs)
- [Acceptance inventory](https://github.com/yduchesne/quervant/blob/e6541c27766ae9823138755a8e1e11f365edf89f/docs/pr-artifacts/perf-07-e/acceptance-inventory.md)
- [Execution report](https://github.com/yduchesne/quervant/blob/e6541c27766ae9823138755a8e1e11f365edf89f/docs/pr-artifacts/perf-07-e/PERF07E_EXECUTION_REPORT.md)
- [Binding repair amendment](https://github.com/yduchesne/quervant/blob/e6541c27766ae9823138755a8e1e11f365edf89f/docs/pr-artifacts/perf-07-e/PERF07E_REPAIR_AND_COMPLETION_PLAN.md)
- [Authoring guide on inspected main](https://github.com/yduchesne/quervant/blob/d9982633058e30f7a9e8be0a4432e6fb408f69cf/docs/DETAILED_PR_PLAN_AUTHORING_GUIDE.md)

## 10. Instruction to accompany this file

> Resume dev/perf-07-e and draft PR #140 from the current admitted checkpoint. Read this continuation and both committed E plans. Complete the exact F02/F04/F05 assertion corrections and truthful records, then continue every remaining F06/F08/W01/Q/M/P/integration obligation through final source qualification and delivery. Preserve the implemented production repairs. Use focused checks until readiness, apply the fixed matrices, and stop only dependent work for a concrete unresolved condition. Do not end at the small review fixes, rerun solely for evidence, waive a row, or merge.
