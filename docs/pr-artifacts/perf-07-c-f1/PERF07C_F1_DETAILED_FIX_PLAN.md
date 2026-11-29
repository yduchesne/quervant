# PERF-07-C-F1 — Complete acceptance and repair evidence on PR #137

**Detailed fix execution plan**  
**Plan date:** 2026-11-29 (America/Los_Angeles)  
**Repository:** `yduchesne/quervant`  
**Existing branch / PR:** `dev/perf-07-c` / [draft PR #137](https://github.com/yduchesne/quervant/pull/137)  
**FIX_BASE:** `564c2d1d54d84bcf33638018f8eec5804f423967`  
**FIX_BASE tree:** `cfbd5e07461eac1536c12062b748884eaee2253b`  
**Fresh main / BASE_C:** `fdb04e41077feb9151e9dfb335297d2d25ef9dfc`  
**BASE_C tree:** `3d47d49f2f59e0a50b51b89fd787936be03dd9fe`  
**Original TESTED_C:** `5cdba7cf2f30079c972d61e316f0199584ce8c3c`, tree `434814ab3dfcb0f242b8393dff607a1700a849df`  
**Repository artifact destination:** `docs/pr-artifacts/perf-07-c-f1/PERF07C_F1_DETAILED_FIX_PLAN.md`

## 1. Execution contract

Complete the specific C acceptance and evidence repairs in this document on the existing PR. The reviewed production cache and query design is retained. The independent review found no demonstrated production cache/query correctness defect; it found a missing real-boundary case, incomplete assertions, incomplete evidence linkage, and incorrectly labeled coverage figures. Those findings do not justify rewriting the working implementation.

This plan is an explicit amendment to the original C execution plan. It fixes the previously unspecified remote test topology and accepts the indexed primary-timestamp fixture. The coding agent must implement these exact decisions, not choose a replacement architecture or weaken an oracle.

> **Continuous execution authorization:** Once assigned this plan, execute its prescribed source/test changes, verification, documentation, evidence, commits, push, and update of the existing draft PR without routine reconfirmation. Continue after successful preflight, stage completion, and an applicable AUTO-RESOLVE decision. Stop only the affected work for an applicable HARD STOP, missing essential dependency, or genuinely unresolved human decision. Record an isolated blocker and continue every independent safe task. A progress checkpoint is not an approval request.

This plan authorizes updating PR #137 in place. It does not authorize merging it, marking it ready, changing CI triggers/protection, posting a separate review on behalf of a human, changing production behavior, or implementing D–I. The present plan-authoring/review turn performs none of those repository mutations.

Use `FIX_BASE` for the reviewed starting head, `FIX_TESTED` for the final immutable commit containing all source/test/script changes, and `H_FIX` for the delivered head after documentation/evidence-only updates. Never call an unexecuted check PASS or reuse a superseded source revision as final local QA.

## 2. Review findings and current-source reconciliation

### 2.1 Verified source and hosted CI facts

Fresh main still points to BASE_C. PR #137 is open, draft, unmerged, and its head equals FIX_BASE. The ten original C source/test blobs are identical between TESTED_C and FIX_BASE; that range changes only `docs/`. All four marked B witness regions remain byte-identical to BASE_C. The committed original C plan is byte-identical to the supplied plan artifact.

Hosted [run 46265748606](https://github.com/yduchesne/quervant/actions/runs/46265748606) has completed successfully. Its five required jobs—`rust`, `msrv`, `rustfs`, `python-benchmark-framework`, and `benchmark-adapter-contract`—are green. The RustFS log contains the exact C and B named acceptance bodies and `4 passed; 0 failed; 0 ignored`. CI checked out synthetic merge `8bac4465f1dc1f650e7a40ca31b319726c0487fb`, whose parents are BASE_C and FIX_BASE and whose tree equals FIX_BASE's tree. This closes the old CI-pending observation; it does not prove an omitted test scenario or validate a mislabeled metric.

The original evidence manifest contains 106 artifacts; their byte lengths/hashes match the committed files. The command raw files also match their receipts. The gaps below concern missing or insufficiently linked material and incorrect interpretation of valid logs, not a general allegation that the logs are false.

### 2.2 Findings to close

| ID | Finding and impact | Required treatment |
| --- | --- | --- |
| F1 — real boundary | RF01 phases 6/7 cold-open unchanged remote g2 and expect two segments; the required compacted remote segment is never exercised. The decision register marks the subcase HARD STOP/partial, while the report marks correctness passed. | Replace that substitution with the exact local-compaction plus tombstone-only remote-publication sequence in §7. Preserve production lifecycle code. Correct acceptance disposition until the amended case actually passes. |
| F2 — assertions | R03's budget check reads both values after the rejected call. Q01 discards warm/forced key-selection results and incompletely checks batch results/routes. Q04's pruned success omits hits and metadata. Both real-boundary walks lack literal cursor assertions and follow unbounded production-provided cursor loops. | Strengthen only the existing bodies/helpers in §§5–7. Preserve literals, operation counts and expected production behavior. |
| F3 — evidence | Recorded R08 build/run receipts refer to `build2.json`/`target2`, but the archive contains the older `build.json`/`target`. The isolated R07 receipt lacks source/argv linkage. Required actual metadata capacities/charges and provider pairs were not printed. The original detached RED commit cannot be retrieved from the delivered GitHub history. | Recover exact existing material where possible, produce complete fresh isolated R07 evidence, capture the prescribed measured diagnostics, and archive the original RED source as specified in §8. Rerun only a control whose exact historical compiler output cannot be recovered and validated. |
| F4 — reporting | Coverage regions were labeled as lines and executed functions as branches. Actual line coverage is 94.01% / 93.64%; branches are unmeasured. The roadmap describes C as merged before merge. | Add explicit corrections and accurately derive new coverage/status from final logs. Preserve historical raw evidence; no coverage threshold or instrumentation change. |

F1 prevents accepting the original real-boundary contract. F2 and F3 are acceptance/evidence repairs; they are not demonstrated production result or memory-leak failures. F4 does not invalidate the existing 85% line-coverage pass, but its published labels must be corrected.

### 2.3 Existing work classification

| Capability | Classification at FIX_BASE | Reuse / remaining delta |
| --- | --- | --- |
| Physical/effective cache ownership, borrowed views, optional nonblocking fallback, accounting, public API compatibility | DONE + VERIFIED by source audit and recorded test execution | Preserve production behavior. Only the two inaccurate cache comment passages are corrected. |
| Four query integrations, prepared counts, cancellation/work/resource semantics | DONE + VERIFIED by source audit and recorded tests | Preserve; strengthen the explicitly incomplete acceptance oracles. |
| R01 structural RED and 14 C test bodies | Implemented; original test execution recorded | Keep all names and R01 bytes. Complete original RED source linkage and the listed assertion repairs. |
| I01 physical mutations, held PIT and actual filesystem compaction | DONE + VERIFIED | Add bounded page/cursor assertions to the existing walk. |
| RF01 cold bootstrap/mutation/PIT/stale cursor | DONE + VERIFIED | Preserve. |
| RF01 compacted-segment remote cold bootstrap | NOT STARTED in delivered RF01 | Implement §7's fixed test-only topology. |
| R08 blocking controls | Execution recorded; compiler-output chain incomplete | Recover exact original compiler output or use prescribed targeted rerun. |
| Isolated R07 | Run recorded; attribution incomplete | Fresh recorded build and isolated run on FIX_TESTED. |
| Original local QA | Executed and passing; coverage labels wrong | Reuse as baseline evidence. Rerun required final QA after the fix's test edits. |
| Original hosted CI | DONE + VERIFIED at FIX_BASE-equivalent merge tree | Record as historical CI; observe new final-head CI after delivery. |
| Standalone remote compaction publication | Pre-existing lifecycle gap | Deferred to a separately planned remote-lifecycle change. C-F1 neither repairs nor certifies it. |

### 2.4 Authoritative references

Read the current repository copies of `AGENTS.md`, `docs/DETAILED_PR_PLAN_AUTHORING_GUIDE.md`, `docs/TESTING.md`, `docs/architecture/VERIFIED_SEGMENT_READER_REUSE.md`, and the original C plan/report before editing. This fix plan implements the guide's narrow-fixup and in-progress reconciliation rules.

Useful immutable review anchors:

- [RF01 delivered substitution](https://github.com/yduchesne/quervant/blob/564c2d1d54d84bcf33638018f8eec5804f423967/crates/quervant-core/tests/pr15g_b_rustfs.rs#L1061-L1085).
- [Remote compact and commit paths](https://github.com/yduchesne/quervant/blob/564c2d1d54d84bcf33638018f8eec5804f423967/crates/quervant-core/src/remote/mod.rs#L465-L541).
- [Absent-key delete admission](https://github.com/yduchesne/quervant/blob/564c2d1d54d84bcf33638018f8eec5804f423967/crates/quervant-core/src/index/writer.rs#L371-L418).
- [R03 rejected-binding assertions](https://github.com/yduchesne/quervant/blob/564c2d1d54d84bcf33638018f8eec5804f423967/crates/quervant-core/src/index/snapshot.rs#L3407-L3447).
- [Q01 key-selection/batch assertions](https://github.com/yduchesne/quervant/blob/564c2d1d54d84bcf33638018f8eec5804f423967/crates/quervant-core/src/search/unified.rs#L20405-L20471).
- [Default coverage log](https://github.com/yduchesne/quervant/blob/564c2d1d54d84bcf33638018f8eec5804f423967/docs/pr-artifacts/perf-07-c/evidence/commands/qa11.raw#L3913-L4028) and [all-features log](https://github.com/yduchesne/quervant/blob/564c2d1d54d84bcf33638018f8eec5804f423967/docs/pr-artifacts/perf-07-c/evidence/commands/qa12.raw#L4045-L4161).
- [Original decision register](https://github.com/yduchesne/quervant/blob/564c2d1d54d84bcf33638018f8eec5804f423967/docs/pr-artifacts/perf-07-c/evidence/decision-register.md) and [execution report](https://github.com/yduchesne/quervant/blob/564c2d1d54d84bcf33638018f8eec5804f423967/docs/pr-artifacts/perf-07-c/PERF07C_EXECUTION_REPORT.md).

Line numbers describe FIX_BASE only. Locate edits by the named symbol and exact surrounding code after earlier edits shift lines.

## 3. Exact scope and protected work

### 3.1 Allowed Rust changes

| File | Allowed edits only |
| --- | --- |
| `crates/quervant-core/src/index/snapshot.rs` | Existing R03, R04, R05 and Q04 bodies in `verified_state_cache`. No helper/constructor/production edits. |
| `crates/quervant-core/src/segment/live_docs.rs` | Existing R09 body in `tests`; exactly two comment passages prescribed in §5. No executable code outside that test body. |
| `crates/quervant-core/src/search/unified.rs` | Existing Q01 body in `c2_tests`. Reuse existing helpers unchanged. |
| `crates/quervant-core/tests/perf06_c2_physical.rs` | C-owned `i01_walk` and existing C I01 body, including only the prescribed cursor counter arguments/imports. |
| `crates/quervant-core/tests/pr15g_b_rustfs.rs` | C-owned `perf07c_rf01_walk` and existing C RF01 body, including prescribed local imports, lifecycle sequence, cursor arguments, diagnostics and cleanup. |

Exactly **eight existing test bodies** may change: six library bodies R03/R04/R05/R09/Q01/Q04 and two integration bodies I01/RF01. Two C-only integration helpers may change. No new body, renamed test, new `ignore`, new feature gate, or changed inventory is authorized.

### 3.2 Allowed documentation and evidence

Create `docs/pr-artifacts/perf-07-c-f1/` with this plan, `PERF07C_F1_EXECUTION_REPORT.md`, and a new `evidence/` directory containing the decision register, receipts, source comparisons, measured values, recovered original artifacts, original RED source material and final evidence manifest. Keep new script copies under this new directory; ignored build trees and intermediate evidence belong in a uniquely named task `target/` directory.

In `docs/PERF_OPTIMIZATION_ROADMAP.md`, correct only the current C subsection's coverage labels and premature merged/dependency wording, and append one dated F1 status subsection. In `docs/TESTING.md`, amend only C's current test description to mention bounded literal cursor checks and compacted remote data published via the prescribed tombstone-only commit. The original C artifact subtree is historical and remains byte-unchanged; a new correction report links to it and states exactly what is superseded.

### 3.3 Protected surfaces

Freeze all executable production Rust, public APIs, formats, dependencies, lockfiles, manifests, toolchains, workflows, benchmarks, source budgets, scorer arithmetic and resource/cancellation contracts. Preserve all old A/B evidence and the user's waiver of B's nonblocking notes. Preserve the four B marked regions and the C R01 marked witness byte-for-byte.

Keep R07, R08 and their supporting C-only helpers unchanged; their evidence repair does not require modifying their test logic. Keep the corrected Q04 primary timestamp `FieldOptions::new(true, true, true)`. Do not add an allocator/cache abstraction, force a route, alter production to satisfy an incomplete test, or repair remote commit publication in this PR.

## 4. Correctness contract and pre-edit challenge

Before source edits, create a short `evidence/correctness-worksheet.md` that maps the following invariants to the prescribed edits and tests. Use the counterexamples already supplied; do not design a new test inventory. If source inspection contradicts a prescribed precondition, apply the decision matrix before dependent edits.

| Invariant | Observable contract | Proof / source scope |
| --- | --- | --- |
| INV-01 | Executable production behavior is unchanged by F1. | Scoped production diff verification with only the two prescribed comment substitutions allowed; full regression QA. |
| INV-02 | Bad guard/index calls preserve exact error, zero C work and before/after metadata usage. | R03 six existing rejection attempts. |
| INV-03 | Cache payload evidence uses actual measured capacities/charges; releasing each R04 owner returns its budget to zero. | R04/R09 records and assertions; R05 separately labeled reader admission. |
| INV-04 | Every first/warm/forced query consumer has complete prescribed results and route observations. | Q01; Q04 successful pruning metadata/hits. |
| INV-05 | Pagination terminates at a literal page bound and validates every cursor field without asking production to define the expected schedule. | I01/RF01 helpers, 12/4 cursor checks. |
| INV-06 | A fresh RustFS opener reads one genuinely compacted segment in remote g4, while visible rows/scores and held g1 PIT remain correct. | RF01 exact g2→local g3→remote g4 sequence. |
| INV-07 | Provider reuse pairs and retained-memory observations are actual reported numbers, not inferred counts. | Nine cache/admission diagnostic records and three RF01 pairs. |
| INV-08 | Source-linked compiler output identifies the exact binary run for controls and isolated R07. | Exact original compiler recovery or prescribed control rerun; fresh R07 receipts. |
| INV-09 | Historical RED source is inspectable and its witness matches delivered/final source; missing history is never reconstructed as if original. | Original RED raw commit/full-index patch/tree reconstruction and witness comparison. |
| INV-10 | Coverage fields and completion states say exactly what the underlying source-linked evidence proves. | Header-aware coverage extraction; report/PR/roadmap review. |

### 4.1 Boundary, failure and cross-component rules

| Boundary / state | Required behavior | Forbidden response |
| --- | --- | --- |
| First/warm/forced-local, Ready/Declined/Empty, held/poisoned initializer | Existing production and test semantics remain unchanged. | New cache behavior or changed work/charge oracle. |
| Rejected guard, wrong slot, out-of-range | Existing exact error before preparation; no metadata delta. | Capture the baseline after the call or accept an alternate error. |
| Empty page / singleton / multiple pages / unwanted cursor | One literal empty page when applicable; exact page sizes; final cursor None; bounded failure. | Follow returned cursors until they happen to stop. |
| Compaction or publication outcome differs from fixed g3/g4 design | Record complete outcome, stop dependent RF01 repair; continue independent assertions/evidence work. | Additional mutations, manual uploads, weaker segment count, production lifecycle edits. |
| Original control compiler log missing | One bounded recovery search, then targeted rerun of that control only. | Rename old target paths or manufacture compiler JSON. |
| Original RED object missing from originating checkout | Mark RED provenance blocked, preserve available receipt, continue independent safe work. | Backdate/recreate a historical RED commit or assert byte equality without source. |
| Tool/service unavailable | Attempt prescribed ordinary setup, then record affected gate blocked. | Use a fake service, skipped test, or hosted result as local service acceptance. |
| Failing strengthened assertion | Classify and preserve the actual failure; stop the affected source change. | Change expected result, add a production fix, or omit the row. |
| Cleanup failure | Report exact task-owned path and failure; preserve passing test facts separately. | Broad cleanup, destroying held-owner paths, or repeating successful service work silently. |

Production owners/readers, all four consumers, scalar scoring and public cursor APIs are unchanged. Only test consumers of those APIs gain stronger observations. Remote filesystem/ObjectStore commit code remains the actual implementation under test. No mocked storage, synthetic prepared data, fake service or new observer can substitute for the real boundaries in §7.

No new fuzzing/property framework is needed for this narrow fixup. Existing literal/scalar oracles, complete result comparisons, bounded page schedules and the retained concurrency controls distinguish the concrete counterexamples. Do not invent baseline RED failures for assertion or documentation defects whose original tests correctly pass with weaker assertions.
## 5. Cache assertions, measured evidence and comment corrections

This section is based on PR #137 head `564c2d1d54d84bcf33638018f8eec5804f423967`. It specifies test assertions, test-only evidence output, and two comment corrections. It does not authorize production algorithm, allocation, ownership, cache-state, cancellation, budget, or public-API changes.

### Findings and classification

1. **R03 assertion defect:** `crates/quervant-core/src/index/snapshot.rs:3419–3420` samples metadata usage after the rejected foreign-guard operation, then compares another sample immediately afterward. That assertion cannot prove rejection preserved accounting. The sibling wrong-slot and out-of-range attempts omit that comparison. Production validation order is correct; this is a test-evidence defect, not a demonstrated leak.
2. **Missing measured accounting receipt:** original plan §14.1 requires actual M/P/E charges and allocator capacities. The original execution report explicitly says the values were asserted but not printed. Passing assertions prove the relationships; they do not supply the requested numeric observations. Preserve those historical receipts and add new observations on the fix's immutable tested source.
3. **Comment inaccuracies:** `LiveDocsCache` is described as two-state despite Empty/Declined/Ready, and its accessor says `build(true)` runs at most once per cache despite required retries after returned build errors. The implementation already has the correct behavior.

### Fixed invariants and traceability

| ID | Required invariant | Existing test / verification |
| --- | --- | --- |
| CF-I01 | A foreign guard, wrong segment index, or out-of-range index returns its existing exact error, performs zero C slot work, and leaves retained metadata usage unchanged. | R03; three existing attempts in both normal and Force-C-local regimes, six attempts total. |
| CF-I02 | The evidence records measured owner bytes, actual physical/effective capacities and payload bytes, and actual retained totals; no allocator capacity is invented from the requested length. | R04 setup and four pressure rows; two R09 finalizer rows; new raw receipts and report table. |
| CF-I03 | Retained metadata and active-reader admission remain separate accounts. The encoded-byte charge and the `2 * encoded - 1` admission ceiling are labeled explicitly. | Existing R05 admission subcase; one diagnostic on its already-required refusal. |
| CF-I04 | Releasing each R04 snapshot after releasing pressure returns its metadata budget to zero. | Existing R04 rows B0–B4, with the specified final assertions. |
| CF-I05 | Comments describe successful publication, returned-error retry, and poisoned-Empty fallback accurately. | Source comparison plus normal documentation build; existing R06/R09 continue to exercise those semantics. |

### 1. R03: replace the false accounting assertion

Edit only `perf07c_r03_owner_binding_and_mask_validation` in `crates/quervant-core/src/index/snapshot.rs`.

Inside its existing `for force in [false, true]` loop:

1. Immediately after `reset_work_counts()` and before the foreign-guard call, insert:

```rust
let foreign_metadata_before = b.metadata_used();
```

2. Preserve the call, exact error check, and zero-work assertion. Replace the existing after/after comparison with:

```rust
assert_eq!(
    b.metadata_used(),
    foreign_metadata_before,
    "foreign guard force={force}: metadata usage changed"
);
```

3. Immediately before the existing wrong-slot call, after its work-count reset, insert:

```rust
let wrong_slot_metadata_before = two.metadata_used();
```

After that attempt's existing error/work assertions, insert:

```rust
assert_eq!(
    two.metadata_used(),
    wrong_slot_metadata_before,
    "wrong slot force={force}: metadata usage changed"
);
```

4. Immediately before the existing out-of-range call, after its work-count reset, insert:

```rust
let out_of_range_metadata_before = c.metadata_used();
```

After the existing `SegmentOutOfRange { index: 1, count: 1 }` and zero-work checks, insert:

```rust
assert_eq!(
    c.metadata_used(),
    out_of_range_metadata_before,
    "out of range force={force}: metadata usage changed"
);
```

Do not move the existing cache-warming setup, add a preparation call, change an error oracle, or modify binding validation. The repaired assertion must observe the budget both before and after the operation under test. A source-level tautology is the baseline finding; do not fabricate a failing baseline production test or inject a leak merely to create a RED claim.

### 2. R04: emit actual capacities and charge observations

Edit only `perf07c_r04_metadata_admission_and_sticky_refusal` in the same file. Use `eprintln!` inside this existing cfg(test) body; introduce no production logging, tracing, observer, serialization dependency, or new test body.

#### 2.1 Setup record

In the existing setup block, immediately after opening `guard` and before `prepared_effective_live_docs`, capture:

```rust
let owner_bytes = setup.metadata_used();
```

Keep the actual `physical` and `effective` capacity reads and existing capacity-equality assertion. Immediately after the existing `charge >= 9` assertion and before returning `charge`, insert:

```rust
let effective_payload_bytes = capacity_bytes::<bool>(effective).expect("effective charge");
let used_after_prepare_bytes = setup.metadata_used();
assert_eq!(
    used_after_prepare_bytes,
    owner_bytes + charge + effective_payload_bytes,
    "R04 setup: measured owner and payload charges"
);
eprintln!(
    "PERF07C_F1_R04_SETUP owner_bytes={owner_bytes} physical_capacity_slots={physical} effective_capacity_slots={effective} physical_payload_bytes={charge} effective_payload_bytes={effective_payload_bytes} used_after_prepare_bytes={used_after_prepare_bytes}"
);
```

Do not replace actual capacities with 9, or rename the local `charge` used by the existing pressure construction. This is the report's actual M/P/E observation: `owner_bytes` is M, `physical_payload_bytes` is P, and `effective_payload_bytes` is the effective payload charge. The requested physical length remains nine; actual capacities are measured.

#### 2.2 B0: preserve three calls, assert release, emit one record

After constructing the metadata-cap-zero snapshot and before its existing three-call loop, add:

```rust
let budget = snapshot.metadata_budget_handle();
```

Leave all three preparations and their current state, membership, count, and work assertions unchanged. Immediately after the loop, still inside the B0 scope, add:

```rust
let used_before_drop_bytes = snapshot.metadata_used();
drop(snapshot);
let used_after_drop_bytes = budget.used();
assert_eq!(used_after_drop_bytes, 0, "B0: metadata released after snapshot drop");
eprintln!(
    "PERF07C_F1_R04_ROW row=B0 preparations=3 metadata_limit_bytes=0 used_before_drop_bytes={used_before_drop_bytes} used_after_drop_bytes={used_after_drop_bytes}"
);
```

#### 2.3 B1–B4: preserve pressure schedule and emit one record per row

Do not change the existing values `c - 1`, `c`, `2 * c - 1`, `2 * c`, the order of preparation calls, or the point at which `hold` is dropped.

After the first call's current state assertions, capture:

```rust
let used_after_first_bytes = snapshot.metadata_used();
```

After the repeat call's current sticky-state assertion and before `drop(hold)`, capture:

```rust
let used_after_repeat_bytes = snapshot.metadata_used();
```

After the third call's current membership/work assertions, capture:

```rust
let used_after_pressure_release_bytes = snapshot.metadata_used();
```

Use that value in the existing final equality to `owner_charge + row.retained`. Keep the existing `drop(snapshot)`, then add:

```rust
let used_after_drop_bytes = budget.used();
assert_eq!(
    used_after_drop_bytes,
    0,
    "{}: metadata released after snapshot drop",
    row.label
);
eprintln!(
    "PERF07C_F1_R04_ROW row={} preparations=3 metadata_limit_bytes={ROOMY} owner_bytes={owner_charge} residual_bytes={} pressure_bytes={pressure} used_after_first_bytes={used_after_first_bytes} used_after_repeat_bytes={used_after_repeat_bytes} used_after_pressure_release_bytes={used_after_pressure_release_bytes} expected_retained_payload_bytes={} used_after_drop_bytes={used_after_drop_bytes}",
    row.label, row.residual, row.retained
);
```

`used_after_first_bytes` and `used_after_repeat_bytes` include the deliberately held pressure reservation. `used_after_pressure_release_bytes` excludes it. The final field with `expected_` in its name is an oracle; it must not be relabeled a measured charge. The preceding setup record supplies separate actual P/E measurements.

Exactly **six** R04 evidence lines are expected from one successful exact-name invocation: one setup line and five row lines. The test still performs **15 measured preparations**, with aggregate D81/I117/S0. No new live preparation or extra reader acquisition is required by these diagnostics.

### 3. R05: distinguish encoded-reader admission from effective payload

Edit only the existing admission subcase of `perf07c_r05_lifetime_and_reader_admission` in `snapshot.rs`.

Within its existing `Err(IndexError::ResourceLimit { limit, requested })` match arm, preserve both equality assertions and append:

```rust
eprintln!(
    "PERF07C_F1_R05_ADMISSION encoded_reader_bytes={encoded} reader_limit_bytes={limit} refused_requested_reader_bytes={requested} reader_used_with_first_guard_bytes={}",
    snapshot.reader_copy_used()
);
```

This one record uses the actual encoded length, returned refusal payload, and current reader-admission account. The checked relationships remain:

- `reader_limit_bytes = 2 * encoded_reader_bytes - 1`;
- `refused_requested_reader_bytes = 2 * encoded_reader_bytes`;
- `reader_used_with_first_guard_bytes = encoded_reader_bytes` while the first guard remains alive;
- existing guard-drop and reacquisition checks remain unchanged.

Do not use a bare `E` column in the new report. Use **encoded reader bytes** for this admission quantity and **effective payload bytes** for C's retained effective vector. They are different accounts with different lifetimes. No additional admission attempt or R05 test body is needed.

### 4. R09: emit real actual-capacity top-up/refusal values

Edit only the two existing reconciliation rows in `perf07c_r09_refusal_capacity_topup_and_unwind` in `crates/quervant-core/src/segment/live_docs.rs`. Leave all six fault rows and the impossible-local-capacity row unchanged.

After `meter.charge_vec::<bool>(9).expect("charge")` and before calling `finish_live_candidate`, add:

```rust
let used_before_finalize_bytes = budget.used();
```

Immediately after the existing finalizer call, before either outcome branch, add:

```rust
let used_after_finalize_bytes = budget.used();
```

Preserve all current success/refusal assertions and reservation drop. After the existing `if limit == 0 { ... } else { ... }`, append this common record:

```rust
let used_after_release_bytes = budget.used();
eprintln!(
    "PERF07C_F1_R09_CAPACITY row={label} requested_capacity_slots=16 flag_count=9 actual_capacity_slots={actual} actual_capacity_bytes={c} allowance_bytes=9 budget_limit_bytes={} used_before_finalize_bytes={used_before_finalize_bytes} used_after_finalize_bytes={used_after_finalize_bytes} used_after_release_bytes={used_after_release_bytes}",
    budget.limit()
);
```

One successful exact-name invocation emits exactly **two** such lines. Their required relationships are:

| Field | `row=topup` | `row=refuse` |
| --- | --- | --- |
| Actual capacity | Measured Cslots >=16 | Measured Cslots >=16 |
| Actual capacity bytes | `capacity_bytes::<bool>(Cslots)` = C | Same calculation for this row's actual vector |
| Budget limit | C | C−1 |
| Usage before finalizer | 9 | 9 |
| Usage after finalizer | C | 0 |
| Usage after release/refusal | 0 | 0 |

Do not assume the two independently allocated rows have the same actual capacity. Do not print the variable named `limit` as the budget limit: in the existing loop that variable is an offset of zero or one. The authoritative value is `budget.limit()`.

The test remains **nine prescribed rows** with unchanged allocation-attempt oracles. Diagnostics must not iterate flags or modify counters.

### 5. Correct exactly two cache comment passages

In `segment/live_docs.rs`, replace:

```rust
/// Optional, nonblocking, sticky two-state cache of prepared live data.
```

with:

```rust
/// Optional, nonblocking three-state cache of prepared live data.
```

Keep the following paragraph defining Empty, Declined and Ready and sticky Declined unchanged.

Replace only the inaccurate `build(true)` paragraph in the accessor comment with:

```rust
/// Each call invokes `build(true)` at most once, while holding this cache's
/// initializer after rechecking Empty. A complete candidate publishes Ready
/// or Declined and prevents later retained attempts. A returned build error
/// leaves Empty, so a later call may retry; an unwind can poison the
/// initializer, after which an Empty cache uses local fallback.
/// `build(false)` performs fused local construction.
```

Retain the separate Ready-before-initializer paragraph. Do not change `prepare`, `publish`, the builder, the finalizer, or any production call site to make the old comment true.

### 6. Evidence and unchanged counts

Run the four exact-name commands in §10.2 for R03, R04, R05 and R09 on immutable FIX_TESTED with `--nocapture --test-threads=1`, in addition to the final mandatory regression/QA commands. The four fully qualified test names are:

```text
index::snapshot::verified_state_cache::perf07c_r03_owner_binding_and_mask_validation
index::snapshot::verified_state_cache::perf07c_r04_metadata_admission_and_sticky_refusal
index::snapshot::verified_state_cache::perf07c_r05_lifetime_and_reader_admission
segment::live_docs::tests::perf07c_r09_refusal_capacity_topup_and_unwind
```

Require one selected and one passed in each exact-name invocation. Across those four invocations, preserve **nine new diagnostic records**: six R04, one R05 and two R09. Do not count duplicate emissions from subsequent whole-suite reruns as additional cases.

Populate a new measured-values table directly from the new raw logs. Include R04 setup M/P/E and capacities, B0–B4 pressure/retained/release values, both R09 finalizer rows, and the separately labeled reader-admission quantities. Include the actual source commit/tree and receipt links; do not infer numeric capacities from source or rewrite the historical report to pretend these values were captured during TESTED_C.

Expected inventories remain **1268 library / 17 filesystem-target / 4 RustFS-target**, with exactly **14 named C library bodies**. R03 still has twelve logical rows; R04 still has fifteen measured preparations and D81/I117/S0; R05 retains its three existing subcases; R09 retains nine rows. R01 and all B frozen witnesses remain byte-identical.

If adding these assertions exposes a nonzero post-drop budget, changed error, changed C work, or any other production discrepancy, stop the affected fix work and report the exact case. This section authorizes assertion/evidence repair and comment correction only; it does not authorize a new production remedy.
## 6. Query acceptance corrections

### Purpose, source identity, and scope

Close concrete assertion omissions in the existing C acceptance bodies. These findings concern incomplete test oracles; this review did not identify a production query defect. Preserve the implemented prepared-live design and all production Rust. Do not change requests, fixtures, budgets, expected memberships, scoring arithmetic, search counts, or existing B witnesses.

The source anchors below refer to PR #137 head `564c2d1d54d84bcf33638018f8eec5804f423967`. Locate by symbol after preceding fixup edits shift line numbers.

| Item | Existing symbol/path | Reviewed location | Allowed change |
| --- | --- | --- | --- |
| Q01 | `search::unified::c2_tests::perf07c_q01_consumers_and_pit_masks`, `crates/quervant-core/src/search/unified.rs` | Starts at line20279 | Add the prescribed assertions and replace comparisons inside this body only. |
| Q01 K | Same body, `// K — complete key selection.` | Lines20405–20427 | Retain and validate warm/forced results. |
| Q01 B | Same body, `// B — batch execution.` | Lines20430–20471 | Complete literal response and per-attempt route checks. |
| Q01 U/P/U-T | Same body, `// U, P, U-T` | Lines20342–20402 | Require the complete route pair on every attempt and use the existing full-response comparator. |
| Q01 PIT | Same body, `// PIT` | Old first at20591; repeats at20643 | Check old first keys and use the full-response comparator for repeats. |
| Q04 | `index::snapshot::verified_state_cache::perf07c_q04_validation_precedence_and_pruning`, `crates/quervant-core/src/index/snapshot.rs` | Starts at4453; P4 assertions at4566–4578 | Assert empty hits and exact generation/view in the existing successful pruning case. |

Reuse these existing helpers/types without editing them: `measure_unified`, `reset_witnesses`, `assert_doc_id_projection`, `c3_assert_full_response`, `CompleteKeySelection`, `c2_observation::{strict_routes,legacy_routes}`, and the existing `s40` scalar. `CompleteKeySelection` derives `PartialEq, Eq` at `unified.rs:1726`; `c3_assert_full_response` at `unified.rs:15207` compares projected rows including score bits, total, generation, view, cursor and aggregation. `reset_witnesses` at `unified.rs:12267` resets observations and does not clear caches.

### Fixed invariants and counterexamples

| ID | Required invariant | Existing gap / counterexample | Prescribed proof |
| --- | --- | --- | --- |
| QF-I01 | First, warm and forced-local key selection return exactly the same complete ordered set of 40 literal keys. | Q01 discards the second and third result. An `Ok(Complete([]))` or `Ok(LimitExceeded { limit:1000, matched:1001 })` on a later attempt can escape the result assertions while work counts still pass. | Retain first by reference; compare both later enum values to the independently checked first value. |
| QF-I02 | Batch execution returns the literal expected scores, projection and snapshot identity, and takes the existing legacy route. | A wrong nonempty score, projection or metadata repeated consistently on all three batch attempts can pass the current partial baseline plus equality checks. Route counts are not asserted. | Complete the first literal oracle, require route `(0,1)` every attempt, then use the existing comparator for both repeats. |
| QF-I03 | U/P/U-T take their prescribed routes on each of the three attempts, with identical complete responses. | Only the first strict-route scalar is checked; later route changes or unexpected legacy entry are not observed by this test. | Reset only observations inside each existing run, assert the exact pair, and compare complete responses through the existing helper. |
| QF-I04 | The old PIT first page contains keys0,1,2 in order; old/new repeats preserve complete responses. | The old first checks total and relative projection consistency but not its literal keys. A consistent wrong first page could become the repeat oracle. | Add the literal key assertion and retain all existing scalar score and metadata checks. |
| QF-I05 | A time-pruned typed request returns no hits, total0, no cursor, generation None, view0, unchanged diagnostics and no reader verification. | Q04 P4 omits hit-vector and snapshot metadata assertions. | Add all three assertions in the existing P4 block, executed in both normal and forced-local regimes. |

These counterexamples explain assertion admissibility. They are not claims that production currently returns those results. Do not fabricate a baseline RED failure: the original tests are expected to pass before these additions, and the strengthened tests are expected to pass against correct production code. Do not add synthetic production faults or new named tests merely to create RED evidence.

### QF-01 — Retain Q01 K results

In the existing K block, change `match first` to `match &first`. Keep its exact literal sorted-key assertion and its `LimitExceeded` rejection unchanged. Capture the two later values and add equality checks immediately after their existing work assertions:

```rust
let (warm, warm_work) = measure_unified(run, false);
assert_eq!(warm_work, (0, 0, 0), "K warm");
assert_eq!(warm, first, "K warm complete key set");
let (forced, forced_work) = measure_unified(run, true);
assert_eq!(forced_work, (40, 40, 0), "K forced");
assert_eq!(forced, first, "K forced complete key set");
```

Do not convert the enum to a length, count or subset. The exact enum comparison rejects `LimitExceeded`, wrong keys, missing keys, duplicates and wrong ordering. Do not add another selection as an oracle. This block retains exactly three selections.

### QF-02 — Complete Q01 B response and route oracles

Inside the existing batch `run` closure, call `reset_witnesses()` before creating its fresh `BatchExecutionMeter` and before executing `search_with_batch`. After the existing search returns and before returning the tuple, add:

```rust
assert_eq!(
    (
        c2_observation::strict_routes(),
        c2_observation::legacy_routes()
    ),
    (0, 1),
    "B batch route"
);
```

Keep `memory.current()==0`, `work.used()>0`, and the returned `(response, work.used(), memory.peak())`. The route assertion executes on first, warm and forced attempts because it is inside the existing closure. Do not force the legacy route; prove that ordinary batch execution selects it.

After the existing first-response key assertion, replace the score-presence-only assertion with the complete literal checks:

```rust
for hit in &first_response.hits {
    assert_eq!(
        hit.score.expect("B scored").to_bits(),
        s40.to_bits(),
        "B score bits"
    );
    assert_doc_id_projection(&hit.fields, hit.key.as_str());
}
assert_eq!(first_response.generation, Some(1), "B generation");
assert_eq!(first_response.view_ordinal, 0, "B view");
```

The existing scalar `s40` is the oracle. Keep its arithmetic exactly:

```rust
let term = (1.0_f64 + 0.5 / 40.5).ln() * 2.2 / 2.2;
let s40 = 0.0_f64 + term;
```

Do not call the production scorer to generate the expected score. The fixture has N=df40 and tf=dl=avgdl1 for this query. Preserve total40; ordered keys `doc000000`, `doc000001`, `doc000002`; cursor Some; aggregation None. `assert_doc_id_projection` requires exactly one ordered field pair named `doc_id` whose Keyword value equals the key.

Replace only the two batch whole-response comparisons with:

```rust
c3_assert_full_response(&warm.0, &first_response, "B warm");
c3_assert_full_response(&forced.0, &first_response, "B forced");
```

Keep both later work-used and peak-memory equality checks and all three C work tuples: first `(40,40,0)`, warm `(0,0,0)`, forced `(40,40,0)`. This block retains exactly three searches with a fresh batch meter for each.

### QF-03 — Finish Q01 route and PIT assertions

For the existing U/P/U-T table, replace its final `strict` scalar with the explicit pair `expected_routes`:

| Row | Final tuple value |
| --- | --- |
| U | `(1usize, 0usize)` |
| P | `(0, 1)` |
| U-T | `(0, 1)` |

Preserve every other tuple element, fixture and request. Replace the existing `run` closure with this sequence, keeping the same search:

```rust
let run = || {
    reset_witnesses();
    let response = fixture
        .searcher(SearchLimits::default(), config)
        .search(&request, &Budgets::new(), &NeverCancel)
        .expect("unified");
    assert_eq!(
        (
            c2_observation::strict_routes(),
            c2_observation::legacy_routes()
        ),
        expected_routes,
        "{label} route"
    );
    response
};
```

Remove the now-redundant `reset_witnesses()` immediately outside that closure and the obsolete first-only strict-count assertion. Do not reset C cache state. `measure_unified` already resets C work observations before each operation, and `reset_witnesses` does not touch them.

Keep every literal first-response assertion. Replace the warm and forced whole-response comparisons with:

```rust
c3_assert_full_response(&warm, &first, &format!("{label} warm"));
c3_assert_full_response(&forced, &first, &format!("{label} forced"));
```

In the existing PIT block, immediately after the old-first total12 assertion, add:

```rust
assert_eq!(
    keys(&old_first),
    vec![
        "doc000000".to_owned(),
        "doc000001".to_owned(),
        "doc000002".to_owned()
    ],
    "PIT old first keys"
);
```

Keep the old-first generation Some(2), view0, literal n12 score bits, exact projections, cursor Some and aggregation None. Keep the existing delete0/4/9 plus insert500 mutation and all new-first assertions. Replace the two repeat-response comparisons with:

```rust
c3_assert_full_response(&new_repeat, &new_first, "PIT new repeat");
c3_assert_full_response(&old_repeat, &old_first, "PIT old repeat");
```

Retain old first work `(12,12,0)`, new first `(13,13,0)`, and both repeats `(0,0,0)`. The PIT block remains four searches. Do not add preparation calls or priming searches.

### QF-04 — Complete Q04 P4

After `let response = result.expect("P4 pruned success");`, add these assertions alongside the current P4 assertions:

```rust
assert!(response.hits.is_empty(), "P4 empty hits");
assert_eq!(response.generation, None, "P4 generation");
assert_eq!(response.view_ordinal, 0, "P4 view");
```

The exact metadata are derived from this fixture's actual constructor: `q04_snapshot` calls `ReaderSnapshot::for_test_with_masks`; that constructor calls `new_with_masks(None, 0, ...)` at `snapshot.rs:919–939`. Use these literals, not whatever metadata the response happens to return.

Preserve total0, cursor None, diagnostics `(1,1,0,0)`, `verification_count()==0`, and work `(0,0,0)`. Both existing regimes execute the additions. Do not change P1–P3 or P5–P7, the LIVE_DOCS corruption, time range `[2000,2001)`, or pruning controls.

The indexed primary-timestamp fixture is accepted as implemented. Preserve `FieldOptions::new(true,true,true)` at `snapshot.rs:4381`: `Schema::new` at `contract/schema.rs:136–150` requires an indexed primary timestamp. The original plan's `(false,true,true)` recipe was invalid. Record this as a plan correction, not a production schema relaxation. Preserve the historical plan and original decision entry; put the ratification in the fixup report.

### Query-fix acceptance and evidence

Before editing, record the existing source locations and current passing-test state. After editing, inspect the diff to establish that all query changes are inside the two existing test bodies and that the source fixtures, requests and expected values outside the explicitly completed oracles are unchanged.

Run these focused commands through the fixup's prescribed evidence recorder:

```sh
cargo +1.98.1 test -p quervant-core --lib search::unified::c2_tests::perf07c_q01_consumers_and_pit_masks -- --exact --nocapture --test-threads=1
cargo +1.98.1 test -p quervant-core --lib index::snapshot::verified_state_cache::perf07c_q04_validation_precedence_and_pruning -- --exact --nocapture --test-threads=1
```

Each must select exactly one named body, pass it, and exit0. These focused checks supplement the parent fixup plan's full regression, real-boundary and QA requirements; they do not waive them.

| Inventory or oracle | Required result after correction |
| --- | --- |
| Q01 operations | 28 =22 searches +3 selections +3 aggregations; no new request or preparation call. |
| Q01 K | All three exact complete ordered40-key results; first/warm/forced work unchanged. |
| Q01 B | Complete literal first response; both full repeat responses; route0/1 on all three; unchanged work and peak memory comparisons. |
| Q01 U/P/U-T | Complete literal first responses; full warm/forced comparisons; exact route pair on all nine operations. |
| Q01 PIT | Literal old and new first pages; complete repeat equality; exactly four searches. |
| Q04 | 14 attempts =12 errors +2 fully asserted empty successes; all measured work zero. |
| Test names | Same14 `perf07c_` library bodies; no new test body. |
| Overall inventories | Library1268, physical17, RustFS4, unless the separately authorized parent fixup section expressly changes an inventory. |
| Production and protected witnesses | Byte-identical to the accepted fixup base for this query subtask. |

An unexpected result is a failed invariant, not permission to replace a literal oracle, add a priming request, alter the fixture, force an execution route, or modify production. Preserve the failing command and output, report the exact assertion and source state, and stop the affected subtask under the parent decision matrix. Continue independently safe work only as that matrix permits.
## 7. Fixed real-boundary acceptance repair

This section is based on PR #137 head `564c2d1d54d84bcf33638018f8eec5804f423967`. It supplies a test-only amendment to original C plan §11. No production file changes are authorized by this section. Preserve the existing test-body names, corpus, scalar score oracles, old B witness regions, request totals, per-hit totals, stale-cursor check and pinned RustFS topology.

### A. Exact scope and current classification

| Existing item | Classification | Required treatment |
| --- | --- | --- |
| I01 real filesystem mutations, held PIT and real compaction | DONE + VERIFIED by source and recorded execution | Preserve; strengthen the existing walk's cursor/page oracle. |
| RF01 real cold bootstrap, mutations, old PIT, stale-cursor rejection | DONE + VERIFIED by source and recorded execution | Preserve exact fixtures and phase 1–5 behavior. |
| RF01 remote compacted-segment cold bootstrap | NOT IMPLEMENTED by delivered RF01 | Replace the second unchanged-g2 reopen with the fixed publication recipe below. |
| Actual provider-repeat equality assertions | DONE + VERIFIED by source and recorded execution | Preserve all three comparisons; print their actual measured numbers. |
| Literal cursor fields and bounded walk termination | PARTIAL | Add the checks below in the two C-owned walk helpers. |
| Standalone `RemoteIndexWriter::compact(); commit().await` publication | Pre-existing lifecycle gap, deferred | Do not repair remote production code or claim the amended test fixes this API behavior. |

Authorized Rust paths are only:

- `crates/quervant-core/tests/perf06_c2_physical.rs`, within the C-owned `i01_walk` helper and `perf07c_i01_real_fs_effective_live_masks_and_pit` body.
- `crates/quervant-core/tests/pr15g_b_rustfs.rs`, within the C-owned `perf07c_rf01_walk` helper and `perf07c_rf01_real_rustfs_effective_live_pit_mutations` body.

No new test body or production test seam is needed. Both test target inventories remain unchanged: filesystem 17 and RustFS 4. Library inventory remains 1268 with the same 14 C library bodies.

### B. RF01: real compaction followed by a tombstone-only remote publication

#### B1. Why this sequence is fixed

`remote/mod.rs:466–468` delegates compaction to the local writer. `index/merge.rs:822–837` already advances the local CURRENT during successful compaction. A subsequent mutation-free local `commit()` returns `no_op` (`index/writer.rs:1507–1514`), and `remote/mod.rs:508–509` skips remote publication for that result. The delivered second cold reopen therefore reads unchanged remote generation 2 and two segments.

The amended test will compact g2 into local g3, admit one fixed absent-key delete, and perform an ordinary remote commit of g4. Deleting an absent key allocates revision 1 and appends a tombstone journal row without adding a document (`index/writer.rs:371–418`). The next commit retains the compacted segment references, adds no segment/document, and advances generation 3 to 4 (`index/writer.rs:1587–1602`). Remote publication uses CAS against observed remote CURRENT bytes (`remote/publication.rs:240–278`); it does not require consecutive remotely visible generation numbers.

This tests cold bootstrap and C membership/score behavior from a genuinely compacted segment published through the real remote path. It is not proof that the standalone compaction publication gap has been repaired.

#### B2. Prescribed source change

1. Keep RF01's current initial g1 corpus, g2 mutations, cold g1/g2 workspaces, phase 1–5 requests, actual `old_pit`, and stale-cursor rejection unchanged.
2. Extend the existing function-local document import to include `MutationIntent`:

   ```rust
   use quervant_core::contract::document::{MutationIntent, MutationRequest};
   ```

3. Immediately after the existing stale-cursor assertion and before constructing `compacted_config`, replace the explanatory second-reopen substitution with this exact semantic sequence:

   ```rust
   {
       let mut writer = g2.writer().await.expect("compaction writer");
       assert_eq!(writer.generation(), Some(2));
       assert_eq!(writer.reader().segment_count(), 2);
       assert_eq!(writer.reader().document_count(), 3);

       let merged = writer.compact().expect("real local compaction");
       assert!(!merged.no_op, "RF01 compaction must execute");
       assert_eq!(merged.generation, 3);
       assert_eq!(merged.documents, 3);
       assert_eq!(merged.segments_merged, 2);
       assert_eq!(writer.reader().segment_count(), 1);
       assert_eq!(writer.reader().document_count(), 3);

       let sentinel_key =
           DocumentKey::new("perf07c-rf01-absent-publish").expect("sentinel key");
       let deleted = writer
           .apply(MutationRequest::delete(sentinel_key.clone()))
           .expect("admit absent-key publication tombstone");
       assert_eq!(deleted.key, sentinel_key);
       assert_eq!(deleted.intent, MutationIntent::Delete);
       assert_eq!(deleted.revision, Some(1));
       assert!(!deleted.replayed);

       let published = writer.commit().await.expect("publish compacted segment");
       assert!(!published.no_op, "RF01 remote publication must execute");
       assert_eq!(published.generation, 4);
       assert_eq!(published.documents, 0);
       assert_eq!(published.segments_added, 0);
       assert_eq!(writer.reader().segment_count(), 1);
       assert_eq!(writer.reader().document_count(), 3);
   }
   ```

   The fixed sentinel is absent from both literal corpora, whose complete key sets are `{a,b,c}` and `{a,c,d}`. Do not add a search for it, insert it first, substitute an upsert, choose a different key dynamically, or add more mutations. The tombstone has no live document and leaves every existing search oracle unchanged.

4. Keep `config_for("compacted")` and the existing separate task-owned workspace. Before `RemoteIndex::open_existing`, assert that this workspace does not exist; the run-specific name makes that a valid cold-open precondition. Do not delete an unexpected pre-existing path to make the assertion pass.
5. Reuse the existing actual `RemoteIndex::open_existing` call against the same store and prefix. Change its expectation text to `"cold reopen published compacted generation"`.
6. Assert `compacted.generation() == Some(4)`, `compacted_snapshot.generation() == Some(4)`, `compacted_snapshot.segment_count() == 1`, and `compacted_snapshot.document_count() == 3`. Remove the delivered assertion that expects two segments.
7. Retain the existing `new_alpha_expect` and `new_beta_expect` literal arrays for phases 6/7. They still specify d on alpha and a,c on beta with the same title/n/tag projections and exact score bits. Do not change any score input, total, key or document value.
8. Retain phase 8 against the actual original `old_pit` snapshot and exact equality with the phase 1 responses.
9. Explain the phase as **real compaction followed by a tombstone-only remote publication**, not as a repaired standalone `compact()`→`commit()` lifecycle.

#### B3. Failure and counterexample rules

If any prescribed generation, segment count, merge outcome, mutation response, publication outcome, cold-open result, projection, score, cursor, or held-PIT assertion fails, preserve the exact failure and stop this dependent integration repair. No production lifecycle fix, oracle change, extra mutation, retry loop, alternate publication API, manual remote object upload or fake store is authorized.

The new one-segment/generation-4 assertions reject the delivered unchanged-g2 substitution directly. The merge's `!no_op`, `segments_merged == 2` and writer-reader one-segment assertions reject an omitted/no-op compaction. The remote cold-open assertions reject publication that leaves the new compacted data local only. These are direct production-path acceptance checks; no extra disposable compaction control or additional test body is necessary.

### C. Both real-boundary walks: fixed page schedule and literal cursor assertions

#### C1. Common mechanics

Only change the two C-owned walk helpers. Preserve their current requests, expected-row inputs, projection/score checks, return type and caller comparison semantics.

1. Add `use quervant_core::search::SortValue;` inside each helper (or use that fully qualified public path). Do not modify shared B helpers.
2. Add a final parameter `checked_cursors: &mut usize` to both helper signatures. In each enclosing C test body initialize `let mut checked_cursors = 0usize;` before phase 1 and pass `&mut checked_cursors` to its 16 helper calls. Increment it only after a nonempty cursor's full assertions pass.
3. Replace each unbounded `loop` with a bounded `for page_index in 0..expected_pages` schedule determined from the literal expected rows:

   - I01 fixed page size: 3; `expected_pages = expected_keys.len().div_ceil(3).max(1)`.
   - RF01 supplied `top_k`; first assert `top_k > 0`, then `expected_pages = expected.len().div_ceil(top_k).max(1)`.

   Zero matches still require one empty response. No extra terminal empty request is made.
4. Let `start = page_index * top_k` and `end = (start + top_k).min(expected_len)`, using fixed `top_k = 3` in I01. All fixture lengths are at most nine, so this arithmetic is bounded by the literal fixture. Assert `response.hits.len() == end - start` on every page.
5. Compare the current page's ordered actual keys with the literal expected key slice `[start..end]` before accepting that page. Keep the existing full walked-key equality after the loop as a second check.
6. Preserve current total, actual response generation/view, aggregation None, complete ordered projection, score presence and exact scalar score-bit assertions. In I01 additionally assert `expected_total == expected_keys.len() as u64` before the loop so the two literal oracle inputs cannot disagree.
7. Set `has_more = page_index + 1 < expected_pages` and assert `response.next_cursor.is_some() == has_more` before using it. If present, obtain its expected last row from `end - 1` in the literal input, and apply the backend-specific checks below.
8. Assign `after = response.next_cursor.clone()` and push the response exactly as today. Remove the old `if after.is_none() { break; }` branch; termination is owned by the fixed schedule. At loop end assert `after.is_none()` and `pages.len() == expected_pages`.

This bounds request execution by the expected literal schedule. An early cursor omission, unwanted final cursor, wrong page size, repeated cursor, skipped row or duplicated row becomes an assertion failure before an unbounded walk can occur.

#### C2. I01 cursor oracle

For every nonempty continuation cursor:

- `snapshot_binding() == snapshot.binding_id()`.
- `last_key().as_str() == expected_keys[end - 1]`.
- `last_sort_values()` equals exactly one `SortValue::Value(FieldValue::Keyword(expected_keys[end - 1].to_owned()))`.
- `last_score() == None`, because the query uses explicit doc_id ordering even though hits contain lexical scores.
- Increment `*checked_cursors` by one after these assertions.

The fixed nonempty cursor rows are:

| View/query | Expected pages | Nonempty cursor last keys |
| --- | ---: | --- |
| Old alpha, each of phases 1/2/5/8 | 3 | s0002, s0005 |
| New or compacted alpha, each of phases 3/4/6/7 | 2 | s0005 |
| Every beta request | 1 | none |

Assert `checked_cursors == 12` before the final I01 receipt. Add `cursor-checks={checked_cursors}` to that receipt while retaining its original prefix and existing counts.

#### C3. RF01 cursor oracle

For every nonempty continuation cursor:

- `snapshot_binding() == snapshot.binding_id()`.
- `last_key().as_str() == expected[end - 1].0`.
- `last_sort_values()` equals exactly one `SortValue::Value(FieldValue::I64(expected[end - 1].2))`.
- `last_score() == None`, because the query uses explicit n ordering.
- Increment `*checked_cursors` by one after these assertions.

Only old alpha page 1 has a continuation, once each in phases 1/2/5/8. Its literal last key is `a`, last sort value is I64(1), and last score is None. Every other request has no continuation.

Assert `checked_cursors == 4` before the final RF01 receipt. Add `cursor-checks={checked_cursors}` to that receipt while retaining its original prefix and existing counts.

### D. RF01 provider measurements and cleanup

The delivered test has all three equality assertions but prints only `provider-pairs=3`; it does not report actual before/after values. Preserve the assertions and expose the measured values as follows:

1. Keep `provider_p1`, `provider_p3`, `provider_p6` immediately after first phases 1,3,6.
2. Immediately after repeat phases 2,4,7, respectively save `provider_p2 = reopened.transfer_stats().requests()`, `provider_p4 = g2.transfer_stats().requests()`, and `provider_p7 = compacted.transfer_stats().requests()`.
3. Assert p2==p1, p4==p3, p7==p6 in their existing positions; increment the same `comparisons` counter once per pair.
4. Append these actual values to the final named receipt:

   ```text
   provider-old=<p1>-><p2> provider-new=<p3>-><p4> provider-compacted=<p6>-><p7>
   ```

   Substitute measured variables, not hardcoded absolute values. Preserve `comparisons == 3`. Do not compare counters across writes, different openers, or different cold generations.

5. After phase 8, all final assertions and the receipt, drop every owner before its workspace is removed. Preserve the original old-view drop order and add the missing g2 owners. The explicit order is:

   ```rust
   drop(old);
   drop(old_pit);
   drop(reopened);
   drop(new_snapshot);
   drop(g2);
   drop(compacted_snapshot);
   drop(compacted);
   drop(store);
   ```

6. Remove only the three exact task-owned g1/g2/compacted workspace paths. Change ignored `remove_dir_all` results to `expect` with path-specific diagnostics so cleanup failure is visible. Never broaden cleanup to the remote prefix, temp root, other test paths, or a workspace still owned by the held PIT. A cleanup failure is an environment/cleanup failure to report, not permission to alter query oracles or repeat the service run.

### E. Unchanged acceptance inventory

| Test | Phases | Successful search requests | Stale-cursor rejected attempts | Total attempts | Per-hit checks | Provider equality pairs | Full cursor checks |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| I01 | 8 | 28 | 1 | 29 | 64 | not applicable | 12 |
| RF01 | 8 | 20 | 1 | 21 | 24 | 3 | 4 |

The compaction, one tombstone mutation, commit and cold opens are lifecycle operations, not search requests. Do not inflate search counts with them. No new comparison searches are authorized. Keep all existing full-response first/repeat and held-old equalities, exact stale-cursor error matching, scalar score-bit oracles, old B regions, and the named completion lines.

Run the existing complete filesystem target and complete real pinned RustFS targets under §10's recorded-command procedure. Run the required full QA after final test edits. This section provides no exemption from those gates and makes no timing claim.
## 8. Evidence and reporting repairs

### 8.1 Preserve historical bytes and name new evidence accurately

The entire existing `docs/pr-artifacts/perf-07-c/` subtree is historical evidence and remains byte-unchanged. Do not overwrite its reports, receipts, logs, plan, manifest or decision register. Put corrections and newly recovered material under `docs/pr-artifacts/perf-07-c-f1/`. The new report must explicitly supersede the original correctness/status claim where necessary and distinguish original execution from F1 execution.

Keep the original C structural RED, old control attempts, existing positive test results and original QA records as baseline/historical evidence. F1's strengthened assertions and new RF01 topology need final-source execution. Compilation, source inspection, a green sibling test or a previous weaker oracle cannot establish that acceptance.

Use standard Git and Python `hashlib` for source records and hashes. Add no cryptography, attestation service, signing requirement or benchmark acquisition.

### 8.2 Recover the original R08 compiler stdout or rerun only the affected control

The recorded source-linked control build receipts are:

- `docs/pr-artifacts/perf-07-c/evidence/commands/c-control-build-empty.json`.
- `docs/pr-artifacts/perf-07-c/evidence/commands/c-control-build-ready.json`.

They name stdout paths ending in `control-empty/build2.json` and `control-ready/build2.json`, and distinct `target2` directories. The matching recorded runner receipts consume those files, and their raw JSON outputs name the `target2` binaries. The committed older `control-*/build.json` files identify binaries under `target`, so they cannot stand in for the missing output. The older `run.receipt.json` files also describe those earlier target runs.

For each control independently:

1. Read the exact stdout path from the existing build receipt's argument list. Check that path in the originating task evidence directory. The historical root recorded by the agent is `/home/yduchesne/Dev/Github/yduchesne/quervant/target/perf07c-evidence-wqmYhv1Z`; use the receipt as authority if the exact path differs.
2. If that exact original file is unavailable, check only an already-recorded task-owned archive location, if one exists. Do not search unrelated user directories or silently substitute another run. This is a bounded recovery attempt, not an open-ended hunt.
3. If recovered, preserve the file's bytes. Parse its nonempty JSON lines. Require exactly one distinct `compiler-artifact` executable for target name `quervant_core`, target kind `["lib"]`, and `profile.test == true`. Require a final successful `build-finished` event. Its executable must equal the binary at argv index4 in the matching `commands/c-control-run-<case>.raw` receipt, after the timeout executable and its three options. Check the selector/timeout arguments and exit101/one-selected/one-failed flags as well.
4. Archive the exact recovered stdout as `evidence/recovered-original/control-<case>/build2.json`, with original path, byte length, SHA-256, matched original build/run receipt paths, executable and original control source commit/tree in `recovery.json`. Retain the matching original stderr and run2 log links. Never edit the executable path inside a log.
5. If original bytes are missing, malformed, unsuccessful, ambiguous or refer to another executable, classify that historical compiler linkage as incomplete and execute only that control using §10.4 on FIX_TESTED. Preserve the old evidence and explain why the new source-linked run supersedes it for acceptance.

Successful recovery can reuse the old R08 negative result because F1 preserves all R08 code/helpers and executable production behavior. Prove that preservation in the source comparison. If either R08 or its required helpers changes, this plan has been exceeded; stop rather than silently extending the reuse rule.

No old failed/superseded run is deleted. A repaired evidence chain is not a new claim that the control ran at FIX_TESTED; label the exact original source or the exact fresh control parent, whichever actually applies.

### 8.3 Produce complete isolated R07 evidence

Always produce a fresh isolated R07 receipt on FIX_TESTED. This is the existing required deadlock-bound execution with missing attribution repaired, not a new concurrency scenario.

Copy the existing C scripts into the new F1 script directory. Preserve `record_command.py`, `capture_stdout_stderr.py` and `run_c_control.py` byte-for-byte. In the F1 copy of `run_c_r07.py`, change only the `receipt` dictionary to include the existing computed `"argv": argv` value. Keep its exact test name, unique binary selection, timeout and one-selected/one-passed/exit0 checks. Do not modify the historical script.

Run both build and runner through the immutable-source recorder. Archive complete compiler stdout, stderr, outer command receipts/raw output and the binary log. Validate the unique executable and final successful build event before running, as for controls. The runner receipt must expose the actual already-compiled binary argv under `timeout --signal=TERM --kill-after=5s 30s`. A compilation duration is not this timeout.

### 8.4 Make the original RED source independently inspectable

The original RED identity is `7f1da7a76542ae9ecf658521211eb6856e6f51f6`, tree `64e008e00178127959a4ebf58d160a78f6f1311e`. The GitHub commit API returned “No commit found” for that SHA during review, and the PR has only TESTED_C plus its documentation commit after BASE_C. The existing RED raw test log is present, but a log cannot prove which source edits produced the historical RED or establish the claimed frozen-body equality by itself.

Check the original object in the current shared Git object database and, if distinct and accessible, the originating repository named in the RED command receipt. Use `git cat-file -e <RED_C>^{commit}`. No new branch push is required. If the exact original object exists, preserve:

- Raw output bytes of `git cat-file commit <RED_C>` as `evidence/original-red/commit.raw`.
- `git diff --binary --full-index BASE_C RED_C` as `evidence/original-red/base-to-red.patch`.
- Raw `git show RED_C:crates/quervant-core/src/index/snapshot.rs` as `evidence/original-red/snapshot.rs.raw`.
- `git rev-parse RED_C RED_C^{tree}`, `git show --no-patch --format=%P RED_C`, the BASE_C-ancestry result and the source file list as text evidence. Use the exact identities stated above in these commands.

Archive the actual RED parent header(s) unchanged. Require BASE_C ancestry using `git merge-base --is-ancestor BASE_C RED_C` with the exact recorded SHAs. Intervening documentation or preparation commits are permitted only when the cumulative BASE_C→RED_C executable changes remain exactly the approved observations, fixture/bridge helpers and R01, and any documentation changes were authorized. The original plan did not require an immediate BASE_C parent. Missing ancestry or a cumulative diff outside that contract stops RED provenance reconciliation; do not select another baseline or rewrite history.

Verify the archived material using a task-owned disposable Git index, without changing any branch or checked-out files:

1. Compute `git hash-object -t commit --stdin` over `commit.raw` and require the exact RED_C SHA. Check its raw `tree` against the recorded RED tree and its `parent` header(s) against the actual archived parent list, without substituting BASE_C for an intervening parent.
2. Set a task-specific `GIT_INDEX_FILE` pointing to a **nonexistent** file in the ignored task evidence directory. Run `git read-tree BASE_C`, then `git apply --cached --binary --check base-to-red.patch`, then `git apply --cached --binary base-to-red.patch`, then `git write-tree`. Require the recorded RED tree exactly. Restore/unset only this task-created index variable afterward.
3. Inspect the patch against original plan §8.2: only observations, the R01 bridge/fixture helpers and R01 may affect executable source. It must not already contain C's optimized preparation. Any conflicting source is a hard stop for the historical RED claim.
4. Extract the bytes from `PERF07C_RED_WITNESS_BEGIN` through `PERF07C_RED_WITNESS_END` exactly once in each snapshot source: archived RED, original TESTED_C, FIX_BASE and FIX_TESTED. Compare byte-for-byte without whitespace normalization. Preserve the comparison and each fragment's SHA-256.
5. Link the original exact-name RED command receipt and raw failure to this source material. It must remain one selected/one failed, binary exit101, with the intended warm `(9,9,0)` versus `(0,0,0)` assertion.

If the original object is unavailable or any required identity/witness check fails, stop the RED-provenance gate and record the smallest missing evidence. Continue independent fixes and QA. Do not create a replacement commit and label it as the historical RED, reconstruct a compiler/test transcript, claim equality from the current test alone, or launch a new historical RED campaign without a separate amendment. The new fix report must remain explicit about the open gate.

### 8.5 Correct coverage interpretation

The original raw coverage values are:

| Original source / command | Regions | Functions executed | Lines | Branches |
| --- | ---: | ---: | ---: | --- |
| TESTED_C / QA11 default | 94.32% (142922 regions; 8115 missed) | 88.84% (6665 functions; 744 missed) | **94.01%** (85817 lines; 5143 missed) | `0 / 0`, displayed `-`; not measured |
| TESTED_C / QA12 all features | 94.03% (145680 regions; 8690 missed) | 88.66% (6779 functions; 769 missed) | **93.64%** (87327 lines; 5558 missed) | `0 / 0`, displayed `-`; not measured |

Both measured line results pass 85%. The original report/PR/roadmap misidentified columns; this is not a branch-coverage result and not a failing line-coverage gate. Preserve original logs and report the correction explicitly.

After final QA11/QA12, extract metrics from the actual table header and `TOTAL` row. Do not copy the first percentage into a line column. Use this exact small parser as `evidence/scripts/read_coverage_totals.py` in the new artifact directory; it reads existing logs and does not run coverage or add a new acceptance threshold:

```python
import json
from pathlib import Path
import sys

expected_header = (
    "Filename Regions Missed Regions Cover Functions Missed Functions Executed "
    "Lines Missed Lines Cover Branches Missed Branches Cover"
)
results = []
for arg in sys.argv[1:]:
    path = Path(arg)
    rows = path.read_text(encoding="utf-8").splitlines()
    headers = [" ".join(row.split()) for row in rows if row.startswith("Filename")]
    totals = [row.split() for row in rows if row.startswith("TOTAL ")]
    if headers != [expected_header] or len(totals) != 1 or len(totals[0]) != 13:
        raise SystemExit(f"STOP: unexpected coverage table: {path}")
    row = totals[0]
    def metric(start):
        total, missed, reported = int(row[start]), int(row[start + 1]), row[start + 2]
        if total <= 0 or not 0 <= missed <= total or not reported.endswith("%"):
            raise SystemExit(f"STOP: invalid metric in {path}")
        percent = float(reported[:-1])
        if abs(percent - 100.0 * (total - missed) / total) > 0.0051:
            raise SystemExit(f"STOP: inconsistent metric in {path}")
        return {"total": total, "missed": missed, "percent": percent}
    regions, functions, lines = metric(1), metric(4), metric(7)
    if row[10:] != ["0", "0", "-"]:
        raise SystemExit(f"STOP: branch mode changed; request interpretation amendment: {path}")
    if lines["percent"] < 85.0:
        raise SystemExit(f"FAIL: line coverage below 85: {path}")
    results.append({"path": str(path), "regions": regions, "functions": functions,
                    "lines": lines, "branches": {"measured": False}})
if len(results) != 2:
    raise SystemExit("usage: read_coverage_totals.py DEFAULT_RAW ALL_FEATURES_RAW")
print(json.dumps(results, indent=2))
```

Archive the output and cite it in the new report. Preserve `--fail-under-lines 85`; do not add branch instrumentation, change toolchains, exclude production code, or weaken the floor. If the prescribed tool's table differs, record the exact header and stop metric interpretation; do not guess column meanings. Independent noncoverage work may continue.

### 8.6 Correct current documentation and PR description

The new F1 report must include the findings, exact fixes, unchanged production behavior, corrected historical coverage table, new measured coverage, actual metadata/capacity/admission records, real lifecycle/cursor/provider receipts, source linkage, applied decisions and every open gate.

Ratify the Q04 indexed-primary-timestamp fixture as an original planning correction. Explain that the original RF01 compact→commit sequence also omitted the current no-op publication behavior; the new test topology is now explicitly designed by this plan. Do not attribute the planning error to a production C regression.

In the roadmap's existing C subsection, replace the incorrect historical coverage sentence with the corrected historical line values and the statement that branch coverage was not measured. Replace “D … may now reuse the merged C” with a conditional statement: D may reuse C only after C is merged and accepted. Add a dated F1 subsection showing actual implementation/local/hosted/delivery/review status and linking the new report. Do not mark C merged or D started before that is true.

Update the PR body in place after delivery: correct the historical coverage labels, replace the unqualified old correctness disposition with the actual F1 disposition, describe the precise new RF01 topology and its residual standalone remote-compaction limitation, and link new evidence. Preserve open/draft/base status. Historical run 46265748606 was green; the new H_FIX needs its own observed run.

## 9. Ordered execution

### 9.1 Inspect and establish FIX_BASE

1. Read the current instructions/guide/testing contracts, this plan and the original C plan/report. Fetch `origin/main` and `origin/dev/perf-07-c`; inspect PR #137's live head/base/state. Record hashes, trees, tracked/untracked status and tool versions.
2. Require main=BASE_C and branch/PR head=FIX_BASE as stated above. A documentation-only advance may be accepted only under decision D01 after proving all five editable Rust files, all other source/build inputs and the relevant instructions equal the reviewed revisions. A source/contract change requires an amendment; do not rebase silently.
3. Preserve foreign edits and the existing unrelated untracked perf-06-b file. Work in a clean task-owned worktree on the existing branch when possible; if the branch is checked out elsewhere, use a clean detached task worktree from FIX_BASE and later push its descendant to the same branch with the exact-head condition in §12. Do not reset or clean another checkout.
4. Set task variables from actual local paths. The names below are fixed interfaces, not paths to guess:

   ```sh
   PERF07CF1_ROOT="$(git rev-parse --show-toplevel)"
   mkdir -p "$PERF07CF1_ROOT/target"
   PERF07CF1_EVIDENCE="$(mktemp -d "$PERF07CF1_ROOT/target/perf07c-f1-evidence-XXXXXXXX")"
   PERF07CF1_ARTIFACT="$PERF07CF1_ROOT/docs/pr-artifacts/perf-07-c-f1"
   ```

   Ensure the root `target/` directory exists before `mktemp`; creation of that ignored directory is authorized. Never reuse `HOME`, `home` or `CODEX_HOME` as task variables.
5. Copy this plan and the four prescribed recorder/capture/runner scripts into the new artifact directory. Make the one R07 receipt change and add the exact coverage parser. Evidence logs/build trees initially go to the ignored task evidence directory. Source copies of scripts are committed before acceptance commands.
6. Begin the decision register and correctness worksheet. Verify all existing test names and source preconditions. Start original RED/control evidence recovery; an isolated historical-evidence blocker does not stop independent source/test repairs.

The original green local/CI records are reusable **baseline** evidence. Do not rerun all 17 commands on FIX_BASE merely to restate them. Development failures or fixture mistakes encountered during this fix are preserved and classified; they cannot be removed from the final report by a later green rerun.

### 9.2 Apply only the fixed delta

1. Apply §5's R03/R04/R05/R09 assertions/diagnostics and the exact two comment corrections.
2. Apply §6's Q01/Q04 assertions, retaining the current corrected timestamp schema.
3. Apply §7's bounded I01/RF01 walkers, counter checks, RF01 compaction/publication sequence, provider diagnostics and owner-safe cleanup.
4. Inspect the complete diff against the allowed table. Check that no expected score/key/error/budget/work tuple was weakened, no existing body was renamed/ignored, and no historical evidence changed.
5. Complete the pre-edit worksheet with actual symbols/tests. Run the named development tests needed to correct mechanical compilation or assertion placement mistakes. The matrix permits those narrow corrections only; it does not permit an unplanned production fix or changed oracle.
6. Commit all final Rust/test/script changes as FIX_TESTED. Record its complete commit/tree and set `PERF07CF1_TESTED` to the actual `git rev-parse HEAD` result in that clean treatment worktree. Acceptance runs start from a clean immutable FIX_TESTED checkout; do not mix pending code with accepted logs.

### 9.3 Execute final verification and evidence repair

Run the exact inventories, focused assertions/regressions, isolated R07, necessary R08 control reruns, complete real targets and full QA in §10. Use one recorder receipt per command. Inspect actual selected test counts and inner completion receipts, not merely command exit codes. Execute Cargo commands serially to avoid instrumented coverage/build interference and preserve interpretable receipts.

If a final Rust/test/script edit is necessary after these runs, create a new FIX_TESTED identity, mark earlier results superseded, and rerun affected feature checks, both real boundaries touched by the fix, and the mandatory final QA matrix. Do not expand testing without a concrete failed gate or changed source. Successful historical R08 control reuse remains allowed only under §8.2's exact preservation rule.

### 9.4 Freeze source, document, deliver

After final verification, copy lossless raw receipts and required compiler/stdout/stderr artifacts to the new evidence directory, leaving generated binaries/build trees out. Generate a manifest of byte lengths/SHA-256 and the actual source/test/blob identities. Complete the report, documentation corrections and PR description from those results.

Commit only documentation/evidence after FIX_TESTED to produce H_FIX. Require `FIX_TESTED..H_FIX` to contain only `docs/`; compare all original ten C source/test blobs and the new verification script blobs between those identities. Compare FIX_BASE→FIX_TESTED separately to prove only the authorized test/helper/comment changes occurred.

Run whitespace and link checks on the final documentation and `git diff --check` on the relevant ranges. Do not edit raw evidence merely to satisfy whitespace tooling; use one lossless Base64 representation only when necessary and verify decoded bytes/hash. Inspect disk utilization and follow the repository cleanup rule only if its threshold is reached; do not delete foreign files, an unrecovered evidence source or another task's container/worktree.

Push/update the same draft PR, observe matching hosted CI, write the terminal receipt outside the committed source, and report every status dimension separately. No routine approval question is needed between these authorized stages.
## 10. Exact validation commands and topology

### 10.1 Recorder and inventory

After FIX_TESTED is committed and the treatment checkout is clean, define this shell function. Its arguments are passed directly; do not use `eval` or turn the command into a shell string inside the Python recorder.

```sh
record_fix() {
    local perf07cf1_label="$1"
    shift
    python3 "$PERF07CF1_ARTIFACT/evidence/scripts/record_command.py" \
      --root "$PERF07CF1_ROOT" \
      --out "$PERF07CF1_EVIDENCE/commands" \
      --label "$perf07cf1_label" -- "$@"
}
```

Every table command below is invoked through `record_fix` with its stated unique lowercase label. Inspect each receipt before dependent work. Logs are never overwritten; an authorized retry uses a new suffix and preserves the failed attempt.

| Label | Exact command | Expected inventory |
| --- | --- | --- |
| `f1-inventory-lib` | `cargo +1.98.1 test -p quervant-core --lib -- --list` | 1268 library names; exactly the same 14 C names. |
| `f1-inventory-fs` | `cargo +1.98.1 test -p quervant-core --test perf06_c2_physical -- --list` | 17 names. |
| `f1-inventory-rf` | `cargo +1.98.1 test -p quervant-core --all-features --test pr15g_b_rustfs -- --list` | 4 names. |

Compare sorted full names with the original source-linked inventories and `c-test-names.txt`. Preserve the original library ignored test: an inventory of1268 is not a claim that all 1268 nonignored bodies ran. Original normal library execution was1267 passed plus one ignored. Check actual current summaries without removing or changing ignored status.

### 10.2 Feature acceptance and focused regression

| Label | Exact command | Acceptance |
| --- | --- | --- |
| `f1-r03` | `cargo +1.98.1 test -p quervant-core --lib index::snapshot::verified_state_cache::perf07c_r03_owner_binding_and_mask_validation -- --exact --nocapture --test-threads=1` | One selected/one passed; six meaningful rejected-call before/after checks. |
| `f1-r04` | `cargo +1.98.1 test -p quervant-core --lib index::snapshot::verified_state_cache::perf07c_r04_metadata_admission_and_sticky_refusal -- --exact --nocapture --test-threads=1` | One passed; six prescribed diagnostic records;15 preparations D81/I117/S0; all five release checks. |
| `f1-r05` | `cargo +1.98.1 test -p quervant-core --lib index::snapshot::verified_state_cache::perf07c_r05_lifetime_and_reader_admission -- --exact --nocapture --test-threads=1` | One passed; one encoded-reader admission record. |
| `f1-r09` | `cargo +1.98.1 test -p quervant-core --lib segment::live_docs::tests::perf07c_r09_refusal_capacity_topup_and_unwind -- --exact --nocapture --test-threads=1` | One passed; two actual-capacity records; nine original rows unchanged. |
| `f1-q01` | `cargo +1.98.1 test -p quervant-core --lib search::unified::c2_tests::perf07c_q01_consumers_and_pit_masks -- --exact --nocapture --test-threads=1` | One passed;22 searches +3 selections +3 aggregations, with all specified response/route assertions. |
| `f1-q04` | `cargo +1.98.1 test -p quervant-core --lib index::snapshot::verified_state_cache::perf07c_q04_validation_precedence_and_pruning -- --exact --nocapture --test-threads=1` | One passed;14 attempts,12 errors and2 empty successes with exact metadata. |
| `f1-c-serial` | `cargo +1.98.1 test -p quervant-core --lib perf07c_ -- --nocapture --test-threads=1` | Exactly14 selected/passed; all R/Q bodies. |
| `f1-c-parallel` | `cargo +1.98.1 test -p quervant-core --lib perf07c_ -- --nocapture --test-threads=8` | Same14 passed; TLS/control isolation. |
| `f1-b-regression` | `cargo +1.98.1 test -p quervant-core --lib perf07b_ -- --nocapture --test-threads=8` | Existing20 B bodies passed unchanged. |
| `f1-physical` | `cargo +1.98.1 test -p quervant-core --test perf06_c2_physical -- --nocapture --test-threads=1` | All17 passed; I01 28 successful +1 stale attempt,64 hits,12 cursor checks. |

The unaffected original focused A/C2/C3/reader/score suites remain baseline evidence and are also included in final workspace QA. This fix's final focused matrix is the table above; do not run additional filters solely to inflate evidence volume.

### 10.3 Fresh isolated R07

Use a new `r07-isolated/` evidence directory. Compile separately through the recorder and capture wrapper:

```sh
record_fix f1-r07-build \
  python3 "$PERF07CF1_ARTIFACT/evidence/scripts/capture_stdout_stderr.py" \
    "$PERF07CF1_EVIDENCE/r07-isolated/build.json" \
    "$PERF07CF1_EVIDENCE/r07-isolated/build.stderr" -- \
  cargo +1.98.1 test --locked -p quervant-core --lib \
    --no-run --message-format=json
```

Require command/wrapper exit0, final `build-finished.success == true`, and one library-test executable. Then:

```sh
record_fix f1-r07-run \
  python3 "$PERF07CF1_ARTIFACT/evidence/scripts/run_c_r07.py" \
    --build-json "$PERF07CF1_EVIDENCE/r07-isolated/build.json" \
    --log "$PERF07CF1_EVIDENCE/r07-isolated/run.log"
```

Require runner/wrapper exit0, binary exit0, one selected/one passed, and actual argv showing the external 30-second bound. Archive both command receipts, both outer raw files, complete compiler stdout/stderr, and the binary log. The new runner includes actual argv as specified in §8.3.

### 10.4 Conditional R08 control reruns

Run this subsection only for an `empty` or `ready` control whose original `build2.json` could not be recovered and verified under §8.2. If both recover successfully, do not rerun them just to obtain newer timestamps.

For each required case:

1. Create a distinct clean detached worktree from the recorded `PERF07CF1_TESTED` commit under a task-owned path. Record its path and parent. Do not place the injection on the delivery branch.
2. Apply exactly the original corresponding `evidence/control-<case>/injected.patch` to the disposable worktree, first using `git apply --check`. Its code is a blocking initializer lock inserted at the beginning of `LiveDocsCache::prepare`, before the ForceCLocal check. Empty uses `self.value.get().is_none()`; Ready uses `self.value.get().is_some_and(|value| value.is_some())`. Both use the existing fully qualified `std::sync::PoisonError::into_inner`.
3. Offset-only application is acceptable. If the historical hunk no longer locates solely because the two approved comments shifted lines, insert the exact same seven-line block at that exact function opening, then inspect the full diff. No other source change or alternate injection is authorized.
4. Commit the one-file injection in the disposable worktree. Require its sole parent to be FIX_TESTED. Record actual commit/tree/parent and a new `git diff --binary --full-index FIX_TESTED <control-commit>` patch. Do not reuse the old control SHA for a new commit.
5. Set `PERF07CF1_CONTROL_ROOT` to that worktree; `PERF07CF1_CONTROL_CASE` to exactly `empty` or `ready`; `PERF07CF1_CONTROL_DIR` to its own new evidence subdirectory. Create that evidence directory. Use a distinct target directory inside it.
6. Build with this exact pattern, substituting only those established task variables:

   ```sh
   python3 "$PERF07CF1_ARTIFACT/evidence/scripts/record_command.py" \
     --root "$PERF07CF1_CONTROL_ROOT" \
     --out "$PERF07CF1_EVIDENCE/commands" \
     --label "f1-control-build-$PERF07CF1_CONTROL_CASE" -- \
     python3 "$PERF07CF1_ARTIFACT/evidence/scripts/capture_stdout_stderr.py" \
       "$PERF07CF1_CONTROL_DIR/build.json" \
       "$PERF07CF1_CONTROL_DIR/build.stderr" -- \
     env CARGO_TARGET_DIR="$PERF07CF1_CONTROL_DIR/target" \
     cargo +1.98.1 test --locked -p quervant-core --lib \
       --no-run --message-format=json
   ```

7. Validate build exit0, the successful final compiler event and unique executable. Set `PERF07CF1_CONTROL_MARKER` to the exact applicable text:

   - Empty: `PERF07C R08 physical-empty-held: worker did not finish while the cache lock was held: Timeout`.
   - Ready: `PERF07C R08 physical-ready-held: worker did not finish while the cache lock was held: Timeout`.

8. Run through the same recorder root:

   ```sh
   python3 "$PERF07CF1_ARTIFACT/evidence/scripts/record_command.py" \
     --root "$PERF07CF1_CONTROL_ROOT" \
     --out "$PERF07CF1_EVIDENCE/commands" \
     --label "f1-control-run-$PERF07CF1_CONTROL_CASE" -- \
     python3 "$PERF07CF1_ARTIFACT/evidence/scripts/run_c_control.py" \
       --build-json "$PERF07CF1_CONTROL_DIR/build.json" \
       --log "$PERF07CF1_CONTROL_DIR/run.log" \
       --marker "$PERF07CF1_CONTROL_MARKER"
   ```

9. Require runner/wrapper exit0, **binary exit101**, one selected/one failed, the exact intended diagnostic and normal test completion inside the outer timeout. GNU timeout exit124/137, a build error, a worker setup panic, zero selected tests, or a different assertion is failure of the control evidence.
10. Archive complete build JSON/stderr, patch/identities, outer command receipts/raw runner JSON and binary log before removing the exact disposable worktree and its owned build target. The delivered source must contain neither injection.

Do not force an R08 code change to repair the evidence. Its receiver-lifetime implementation is accepted by review because the lock is released before join, the receive result is retained, and the worker ignores late send failure.

### 10.5 Real pinned RustFS setup and commands

Reuse the original real topology with a new unique task-owned container/bucket. Prefer installed Podman; otherwise installed Docker. A normal permitted installation of a missing prerequisite is allowed. Do not change image pin or port, stop another service, use a fake adapter, or make an unbounded setup retry.

```sh
PERF07CF1_SERVICE_ID="$(date -u +%s)-$$"
PERF07CF1_CONTAINER="quervant-perf07c-f1-$PERF07CF1_SERVICE_ID"
PERF07CF1_BUCKET="quervant-perf07c-f1-$PERF07CF1_SERVICE_ID"
if command -v podman >/dev/null 2>&1; then
    PERF07CF1_RUNTIME=podman
elif command -v docker >/dev/null 2>&1; then
    PERF07CF1_RUNTIME=docker
else
    printf '%s\n' 'BLOCKED: prescribed container runtime unavailable'
fi
```

If runtime selection is blocked, stop dependent service commands and continue independent work. Otherwise, first check port availability with an ordinary Python socket bind to `127.0.0.1:19007`; preserve the result. A foreign process on that port is a service-setup blocker, not permission to kill it. Launch:

```sh
"$PERF07CF1_RUNTIME" run --detach \
  --name "$PERF07CF1_CONTAINER" \
  --publish 127.0.0.1:19007:9000 \
  --env RUSTFS_ACCESS_KEY=quervanttest \
  --env RUSTFS_SECRET_KEY=quervantsecret \
  rustfs/rustfs@sha256:1803faef57627e2d9c2e7d89d655d712ddded5389040054987163043fecb6a3c
```

Save runtime version, launch output, container identity and actual image digest. Probe `http://127.0.0.1:19007/health` with `curl --fail --silent --show-error --max-time 2` at most 30 times, two seconds between attempts; stop at the first success. Preserve attempt count and final health output. Yield during setup/polls so progress remains visible.

After health succeeds, run these two commands through the recorder. The harness creates the unique bucket; the fixture credentials below are local test values, not production credentials.

```sh
record_fix f1-rustfs-c \
  env QUERVANT_RUSTFS_ENDPOINT=http://127.0.0.1:19007 \
      QUERVANT_RUSTFS_REGION=us-east-1 \
      QUERVANT_RUSTFS_BUCKET="$PERF07CF1_BUCKET" \
      QUERVANT_RUSTFS_ACCESS_KEY=quervanttest \
      QUERVANT_RUSTFS_SECRET_KEY=quervantsecret \
  cargo +1.98.1 test -p quervant-core --all-features \
    --test pr15g_b_rustfs -- --ignored --nocapture --test-threads=1

record_fix f1-rustfs-regression \
  env QUERVANT_RUSTFS_ENDPOINT=http://127.0.0.1:19007 \
      QUERVANT_RUSTFS_REGION=us-east-1 \
      QUERVANT_RUSTFS_BUCKET="$PERF07CF1_BUCKET" \
      QUERVANT_RUSTFS_ACCESS_KEY=quervanttest \
      QUERVANT_RUSTFS_SECRET_KEY=quervantsecret \
  cargo +1.98.1 test -p quervant-core --all-features \
    --test perf06_b1_rustfs -- --ignored --nocapture --test-threads=1
```

The first target must report four actual passes, including unchanged A/B bodies and amended C RF01. Require RF01's20 successful requests, one stale rejection,24 hits,4 cursor checks,3 measured provider pairs, g3 local merge and cold remote g4/one-segment assertions. The second target must report its one actual pass. A default workspace run that skips these ignored bodies is not equivalent.

After preserving service evidence, remove only the container with the exact task-owned recorded name. If a service command fails, preserve container diagnostics before cleanup. Keep the failure and classify it; do not silently rerun the same request path or change the corpus to obtain a pass.

### 10.6 Mandatory local QA on FIX_TESTED

Run all 17 commands below through `record_fix` using labels `f1-qa01` … `f1-qa17`. They are the repository/original C final QA requirements applied after the changed test source. Full QA is required for this code/test-bearing fix; a green hosted run is separate evidence.

| ID | Exact command | Required result |
| --- | --- | --- |
| QA01 | `cargo +1.98.1 fmt --all -- --check` | Exit0. |
| QA02 | `cargo +1.85.0 fmt --all -- --check` | Exit0. |
| QA03 | `cargo +1.98.1 clippy --workspace --all-targets -- -D warnings` | Exit0, no warnings. |
| QA04 | `cargo +1.98.1 clippy --workspace --all-targets --all-features -- -D warnings` | Same with all features. |
| QA05 | `cargo +1.85.0 clippy --workspace --all-targets -- -D warnings` | Same on MSRV. |
| QA06 | `cargo +1.85.0 clippy --workspace --all-targets --all-features -- -D warnings` | Same on MSRV/all features. |
| QA07 | `cargo +1.98.1 test --workspace --all-targets` | Actual workspace bodies pass. |
| QA08 | `cargo +1.98.1 test --workspace --all-targets --all-features` | Same with all features. |
| QA09 | `cargo +1.85.0 test --workspace --all-targets` | Same on MSRV. |
| QA10 | `cargo +1.85.0 test --workspace --all-targets --all-features` | Same on MSRV/all features. |
| QA11 | `cargo +1.98.1 llvm-cov --workspace --all-targets --fail-under-lines 85` | Actual line coverage >=85%; correct header/column interpretation. |
| QA12 | `cargo +1.98.1 llvm-cov --workspace --all-targets --all-features --fail-under-lines 85` | Separate all-features line coverage >=85%. |
| QA13 | `cargo +1.98.1 doc --workspace --no-deps` | Exit0. |
| QA14 | `cargo +1.98.1 doc --workspace --all-features --no-deps` | Exit0. |
| QA15 | `cargo +1.98.1 bench --workspace --no-run` | Compile only; no timing acquisition. |
| QA16 | `cargo +1.98.1 test --locked --manifest-path benchmarks/pr15d/adapters/quervant/Cargo.toml` | Existing adapter tests pass; report actual count. |
| QA17 | `bash benchmarks/scripts/test-scripts.sh` | Existing script suite passes; report actual count. |

Run `read_coverage_totals.py` on the two new raw QA11/QA12 logs through a separate source-linked `f1-coverage-summary` receipt. Report the actual percentages and counts from that result; do not require the historical percentages to remain numerically identical. Inspect coverage for any newly uncovered applicable production branch, preserving the85% gate and existing exclusions. This narrow fix does not authorize changing coverage configuration.

Classify every failure as introduced regression, feature/test implementation defect, deterministically reproduced pre-existing failure, evidenced nondeterminism, or environment/harness failure. “Unrelated” alone is not a classification. A source-evident planning error may be corrected only by an exact row in the decision matrix; otherwise stop affected work. Retain failed and superseded command receipts.

## 11. Preauthorized decisions and exception-handling matrix

Apply the row before acting. If multiple rows apply, choose the most restrictive. Every record includes the row ID, concrete observation/source, permitted action taken, evidence path, affected gate and disposition. AUTO-RESOLVE is an instruction to continue, not a request for approval. DEFER AND CONTINUE leaves the affected gate open. The last row prohibits improvising on any unlisted condition.

| ID | Observable trigger / source check | Category | Authorized action | Prohibited action | Evidence / affected gate / escalation |
| --- | --- | --- | --- | --- | --- |
| D01 | Current main/PR head exactly match pins, or an advance changes only documentation unrelated to these contracts and all reviewed source/build/instruction blobs remain identical | AUTO-RESOLVE | Record exact advance/diff and use that accepted docs-only starting head. Keep the fixed design and existing PR. | Treat source or relevant contract changes as docs-only; silently rebase. | Head/tree/blob comparisons; source gate; plan author if not exact. |
| D02 | Any applicable source, build input, guide, testing policy or architecture differs substantively from the pinned basis | HARD STOP for dependent work | Preserve diff; continue read-only diagnosis and independent historical evidence recovery. | Implement stale design, rewrite contracts or select another baseline. | Exact paths/symbols; source/design gates; user/plan author. |
| D03 | Foreign tracked/untracked files or another checkout owns the branch | AUTO-RESOLVE | Preserve them; create an isolated worktree from accepted FIX_BASE, retaining existing PR target. | Reset, clean or commit another task's files. | Before/after status and path map; source isolation. |
| D04 | The primary timestamp's current indexed/stored/columnar options match `(true,true,true)` | AUTO-RESOLVE | Preserve and ratify this exact original-plan correction. | Restore the invalid false-indexed fixture or relax schema validation. | Schema check and Q04; correctness gate. |
| D05 | Source supports the exact g2→local g3→tombstone-only remote g4 recipe | AUTO-RESOLVE | Implement precisely §7 with the fixed never-present key and one physical segment. | Extra mutations, alternate topology, manual upload, production remote fix. | Merge/mutation/commit/open outcomes and RF01; correctness/real-boundary gate. |
| D06 | Any expected generation, count, score, route, budget, cursor, error or held-PIT result differs after the fixed test change | HARD STOP for affected fix | Preserve failure; report smallest counterexample and source cause; continue independent safe tasks. | Change expected values, waive the case or repair production autonomously. | Raw failure plus exact assertion; correctness; plan author. |
| D07 | Mechanical Rust formatting, type inference or assertion placement error, with expected semantic behavior unchanged | AUTO-RESOLVE | Correct only syntax/import/borrow/formatting within the allowed body/helper. Preserve all fixed literals and APIs. | New helper architecture, broader refactor or changed fixture/oracle. | Compiler/diff and focused rerun; implementation gate. |
| D08 | Required tool/runtime/service missing or port 19007 occupied by foreign process | DEFER AND CONTINUE after prescribed setup attempt | Attempt normal permitted installation/setup; preserve blocker and continue independent work. | Kill foreign process, change pins/port, fake service, claim skipped body passed. | Setup commands/errors; affected QA/service gate; environment owner. |
| D09 | Original control `build2.json` exists and satisfies exact source/executable/success checks | AUTO-RESOLVE | Archive original bytes and recovery linkage; reuse that original control result with its actual source. | Rewrite paths, call it a new run, or rerun merely for a newer date. | Recovery manifest plus old receipts; evidence gate. |
| D10 | Original control compiler stdout absent or inconsistent after bounded recovery | AUTO-RESOLVE | Rerun only the affected prescribed control from FIX_TESTED with complete new evidence. | Substitute old `build.json`, invent compiler output or alter R08. | Missing/inconsistent original plus fresh control receipts; evidence gate. |
| D11 | Original RED object exists and commit/parent/tree/patch/witness checks all hold | AUTO-RESOLVE | Archive exact raw commit, full-index patch, source and comparisons; retain original RED receipt. | Recreate/backdate history or change frozen R01 bytes. | Original-source archive; source/evidence gates. |
| D12 | Original RED object missing or a required historical identity/witness check fails | HARD STOP for RED provenance | Record precise missing/mismatched evidence; continue independent test fixes/QA; mark acceptance blocked. | Manufacture a replacement historical RED, silently waive it or run a new design. | Actual Git/API/error output; evidence gate; user/plan author. |
| D13 | New metadata observations differ from expected relationships or post-drop usage is nonzero | HARD STOP for that correctness gate | Preserve actual values and diagnostic; identify the failing account/lifetime. | Invent capacities, relax zero-release, alter meter behavior. | R04/R05/R09 raw values; correctness; plan author. |
| D14 | New coverage table has the exact prescribed header, totals and line value >=85 | AUTO-RESOLVE | Record regions/functions/lines under correct labels; branch coverage remains unmeasured. | Relabel first/second percentages, invent branch coverage. | Parser output plus raw table; coverage/report gate. |
| D15 | Coverage header/branch mode changes, or line gate fails | HARD STOP for coverage interpretation/acceptance | Preserve exact output; perform only an already-prescribed mechanical correction; otherwise request amendment. | Guess columns, change tools/instrumentation, add exclusions or reduce 85%. | Header/totals/failure; QA gate; plan author. |
| D16 | Historical control patch needs only line-offset relocation after the two comment edits | AUTO-RESOLVE | Apply identical blocking block at the specified prepare-function opening in disposable control only. | Three-way merge, new control logic, changed test or delivered injection. | New one-file patch and sole FIX_TESTED parent; control gate. |
| D17 | R07 times out, or control does not produce exact binary status/diagnostic/count | HARD STOP for affected proof | Preserve build/runner/binary logs and distinguish outer timeout from intended receive assertion. | Treat timeout/build failure as expected RED or extend timeout to hide a hang. | Exact argv, exits, logs; concurrency/evidence; plan author. |
| D18 | Main/remote branch advances before push, or push is rejected | DEFER AND CONTINUE | Fetch once, record difference; finish local report. Accept only D01's exact docs-only case; otherwise stop delivery for amendment. | Force-push, overwrite changes, merge/rebase source without review. | Remote head/diff; delivery/source gate; maintainer. |
| D19 | Matching final-head CI is still pending or named-body log inaccessible after 20 observations 30s apart | DEFER AND CONTINUE | Record CI_PENDING or CI_EVIDENCE_PENDING accurately; finish draft delivery. | Rerun/cancel workflows or change triggers to manufacture green evidence. | Run/attempt/jobs/last observation; hosted gate. |
| D20 | Hosted synthetic merge checkout differs from FIX_TESTED | AUTO-RESOLVE only for docs/evidence-only differences with identical source/build inputs; otherwise HARD STOP for hosted acceptance | Record parents, tree/input comparison and actual source attribution. | Call merge SHA the PR head or accept changed source against old local QA. | Checkout/blob comparison; hosted/source; maintainer. |
| D21 | Task-owned cleanup fails | DEFER AND CONTINUE | Report exact path/container and error; preserve completed verification facts separately. | Delete broader paths, drop old PIT early or silently repeat the service run. | Cleanup receipt; delivery hygiene; environment owner. |
| D22 | Any edit changes B/R01 frozen bytes, test inventory or executable production code | HARD STOP for that edit | Restore unintended bytes; retain failed diff and report if the fixed change cannot be made within scope. | Broaden scope, add ignores, change expected values or use blanket formatting skips. | Exact diff/name set; source/correctness; plan author. |
| D23 | Proposed work repairs standalone remote publication, starts D–I, changes format/public API, or acquires timings | HARD STOP for expansion | Record separate follow-up need; complete the authorized C acceptance repair only. | Treat a convenient adjacent fix as implied authority. | Scope delta; design gate; user/plan author. |
| D24 | Condition is not covered, or two instructions conflict | HARD STOP for affected work | Record file/symbol, observation, blocked tasks and smallest required amendment. Continue only demonstrably independent safe work. | Improvise, weaken an oracle, silently reinterpret or claim completion. | Concrete counterexample; affected gate; user/plan author. |

## 12. Delivery and acceptance derivation

### 12.1 Concrete delivery

Use the same branch/PR. Immediately before pushing, verify the remote branch still equals the accepted starting head, and that H_FIX is a descendant of that head. Push with an ordinary non-force update to `dev/perf-07-c`; a race/rejection follows D18. Update the PR description in place while preserving draft/open/base state. Do not open another PR, mark it ready, merge, post an unsolicited review, or modify CI configuration.

Observe the `pull_request` run associated with H_FIX. Record repository/event/head/base/run/attempt, all five required job IDs/conclusions, actual checkout revision/parents and applicable source/build comparison against FIX_TESTED. Fetch the RustFS job log and require both named C and B acceptance lines plus the complete `4 passed; 0 failed; 0 ignored` target summary. The previously verified run 46265748606 is baseline evidence only for the old head.

Use at most 20 status observations,30 seconds apart with yielding waits. The bound is an observation limit, not a new workflow timeout. Pending/unavailable CI evidence does not prevent delivering a truthful draft with an explicit open hosted gate.

### 12.2 Gates

| Gate | PASS requires |
| --- | --- |
| G1 — source/scope | Accepted FIX_BASE; only five allowed Rust paths/eight bodies/two helpers/two comment passages changed; executable production and old B/R01 witnesses preserved; inventories unchanged. |
| G2 — fixed assertions | R03/R04/R05/R09/Q01/Q04 exact requirements pass, all 14 C tests pass serial/parallel, original B regression passes. |
| G3 — real boundaries | I01 actual filesystem compaction and bounded cursor schedule pass; RF01 genuinely cold-opens remote g4/one compacted segment; all original rows/scores/PIT/error/counter receipts pass. |
| G4 — concurrency/evidence | Fresh isolated R07 source/argv linkage; both R08 control chains recovered or rerun as prescribed; original RED source/patch/tree/witness proof complete; all required numeric observations archived. |
| G5 — final local QA | All17 final QA commands passed on FIX_TESTED; correct line coverage >=85% in both regimes; no undisclosed failed mandatory command. |
| G6 — docs/evidence | Lossless raw artifacts and manifest; explicit historical coverage/status correction; exact final counts/values; FIX_TESTED→H_FIX documentation-only freeze; no claim that standalone remote compaction is repaired. |
| G7 — hosted | All five required jobs pass for matching source; actual checkout understood; named C/B RustFS bodies and full target pass are verified. |
| G8 — delivery | Existing PR #137 open/draft/unmerged; remote and PR head equal H_FIX; updated report/body truthfully state every status. |

Keep implementation, correctness, local QA, evidence, hosted CI, delivery and independent-review statuses distinct. Use:

- `PERF07_C_F1_BLOCKED_NOT_VERIFIED` if any mandatory G1–G6 requirement is failed, unavailable or unexecuted. A draft can still be `DELIVERY_STATUS=DELIVERED` if G8 holds; this does not close the blocked gate.
- `PERF07_C_F1_LOCAL_ACCEPTANCE_PASS_CI_PENDING` only if G1–G6 pass and matching hosted execution is pending.
- `PERF07_C_F1_LOCAL_ACCEPTANCE_PASS_CI_EVIDENCE_PENDING` only if G1–G6 pass and hosted jobs are green but required source/named-body proof is unavailable.
- `PERF07_C_F1_LOCAL_ACCEPTANCE_PASS_CI_FAILED` only if G1–G6 pass and hosted failure remains unresolved without demonstrating a new correctness defect; otherwise reopen correctness and use BLOCKED_NOT_VERIFIED.
- `PERF07_C_F1_ACCEPTANCE_PASS_REVIEW_PENDING` only if G1–G7 pass. Independent review remains a separate disposition; coding-agent self-review does not grant merge approval.
- `DELIVERY_STATUS=DELIVERED` only if G8 holds; otherwise `LOCAL_ONLY` or `BLOCKED` with the precise cause.

Write `PERF07C_F1_TERMINAL_RECEIPT.md` in the task evidence directory after H_FIX is fixed. Include all identities/trees, source freeze, per-gate/per-command disposition, CI observation, PR state, changed test inventory, measured diagnostics, original-evidence recovery choices, remaining failures and cleanup state. Include its standard SHA-256 in the final chat report. Do not add another commit merely to embed its own head SHA.

## 13. Required report and PR description

The new report must stand on its own and contain:

1. The reviewed starting identities, fresh-main reconciliation and exact permitted delta.
2. F1–F4 closure table with actual evidence links; each partial item remains explicitly open.
3. The production-preservation proof and exact unchanged test-name set.
4. R03 six-call assertion proof; nine measured cache/admission records; unchanged R04/R09 counts; Q01/Q04 operation totals and complete oracle checks.
5. I01/RF01 phase/request/hit/cursor totals, actual provider numbers and the exact g2/g3/g4 lifecycle outcomes.
6. Original RED source/witness verification, both control recovery/rerun dispositions, and fresh isolated R07 attribution.
7. Per-command PASS/FAIL/BLOCKED table with actual executed source, counts and final header-correct coverage values; all failed/superseded attempts disclosed.
8. Historical reporting correction, final CI/source identity, terminal/delivery status and residual standalone remote-publication issue.

Use this PR-description structure, replacing the indicated prose with actual recorded values only after execution:

> PERF-07-C-F1 closes acceptance and reporting gaps in the existing prepared-live implementation. RF01 now exercises a genuinely compacted segment through local compaction, one absent-key tombstone and ordinary remote publication, followed by a fresh cold opener. Existing unit/query checks now validate the prescribed results and metadata, and both real-boundary walks enforce literal page/cursor schedules.
>
> Executable production behavior is unchanged. The fix also completes compiler/binary linkage for the blocking controls and isolated R07, preserves measured cache/provider observations, and corrects historical coverage labels: the original line coverage was 94.01% default / 93.64% all features; branch coverage was not measured. The new report supplies current measured values and all source identities.
>
> Standalone remote `compact()` followed by a mutation-free `commit()` remains a separately deferred lifecycle issue. No speedup claim or performance acquisition is included. Local, hosted, delivery and review dispositions are reported separately in the linked F1 report.

Do not leave prose such as “current measured values” as a substitute for actual values in the final report. The short PR body may link the detailed tables, but its headline disposition and claimed coverage must match them.

## 14. Final adversarial checklist and residual risks

Before claiming local acceptance, answer each with evidence or an explicit unresolved gate:

- Could a bad guard mutate accounting and still pass R03? The captured value must precede each actual rejected call.
- Could key selection return the wrong enum/keys only on warm or forced execution? Both later values must be compared, not discarded.
- Could all three batch executions agree on the same wrong score/projection/identity or take an unobserved route? The first has a literal oracle and every attempt has its route pair.
- Could a time-pruned success return stray hits or wrong identity? Q04 checks all three omitted fields in both regimes.
- Could a bad cursor loop forever, have a wrong tie-break key or wrong binding, yet produce the same aggregate rows? The fixed page bound and every cursor-field assertion reject it.
- Could RF01 still read the unmodified two-segment g2? Merge/non-no-op/g3/tombstone/non-no-op/g4/one-segment assertions and the empty-workspace remote opener distinguish that case.
- Could the old PIT be dropped before the lifecycle it claims to survive? Its actual handle remains through phase8; cleanup occurs after all owners are dropped.
- Could a control receipt describe a different binary from the archived compiler output? The exact executable, successful compiler event and source-linked runner argv must agree.
- Could the historical RED claim be checked only against today's test? The original raw commit/patch/tree and RED source fragment are preserved and compared.
- Could a report call function or region coverage “branch” or “line” again? The exact header-aware parser and raw totals are attached.
- Could a documentation-only final head actually contain untested source/script edits? Compare the frozen inputs before delivery and evaluate actual CI checkout parents/tree.

Residual limits are explicit: these fixes do not prove throughput/latency or total RSS; PERF-07-I owns integrated timing. They do not repair standalone remote-compaction publication, provide distributed/vector features or change the C cache architecture. Exact allocator capacities are host observations, not hard-coded portable constants. Historical evidence recovery can remain blocked if original bytes were lost; the coding agent cannot waive that gate. Full production behavior still depends on execution of the prescribed QA and real service tests.

## 15. Plan-author verification and handoff

The plan was authored from freshly fetched main and PR #137's actual head, the original plan and current source/records. Three focused reviews covered cache ownership/accounting, query semantics/oracles and real-boundary lifecycle/evidence. Review verified the original 106 artifact hashes, command raw hashes, original ten-source-blob freeze, four B frozen regions, live CI job conclusions, named hosted RustFS bodies and synthetic-merge tree equality. It identified and corrected the coverage-column interpretation using the actual raw table headers.

The author checked this document's source links, symbols, numerical schedules, Markdown, embedded shell syntax and Python parser against the original coverage logs. The Rust snippets were source-reviewed; Rust is unavailable in the authoring environment, so no F1 code was compiled, no F1 tests/services were executed and no PR was modified while preparing this plan. Those are the coding agent's explicit execution requirements above.

**Final instruction:** execute the fixed test/evidence/comment/documentation delta continuously. Preserve the working production implementation and literal oracles. Use the decision matrix before resolving exceptions. For any uncovered condition, stop affected work and request a plan amendment; do not improvise.
